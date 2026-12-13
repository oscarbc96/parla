/**
 * Updates the signed client plugin index after a plugin release:
 * `mise run release:client-plugin-index -- client-plugin-<id>-vX.Y.Z`.
 * Also `resign`, `block` and `unblock` (see rewriteIndex): they re-sign the
 * current index with sequence + 1 and a fresh `expires` (EXPIRES_DAYS ahead;
 * every upload sets it), the weekly workflow client-plugin-index.yml.
 *
 * The index lives on the permanent release `client-plugins-index` as
 * `index.json` + `index.json.minisig` (trusted comment
 * `parla-client-plugin-index <sequence>`). One run:
 *
 * 1. fetches the current index (none: sequence 0, no plugins) and verifies
 *    its signature against PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY when set;
 * 2. merges the released package (downloaded from its release, its own
 *    signature verified) and reconciles any published plugin release newer
 *    than what the index holds for that plugin, so a cancelled or lost
 *    update heals on the next run;
 * 3. keeps release history per plugin (newest KEEP_STABLE plus the newest of
 *    each api line) and betas in `prereleases` (newest KEEP_BETA);
 * 4. signs sequence + 1 with PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY (or the
 *    file PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY_FILE) and uploads it;
 * 5. re-fetches and checks the sequence and its entries; another writer in
 *    between means a retry from the fetch, up to five attempts.
 *
 * The merge rules are pure and separate from the `gh`/minisign I/O.
 */
import { mkdtempSync, readFileSync, rmSync, writeFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

export const INDEX_TAG = "client-plugins-index";
export const SCHEMA = 1;
export const ATTEMPTS = 5;
export const KEEP_STABLE = 10;
export const KEEP_BETA = 10;
/** Every upload sets `expires` this many days after `generated_at`; the weekly re-sign keeps it ahead. */
export const EXPIRES_DAYS = 30;
const INDEX_FILE = "index.json";
const SIG_FILE = "index.json.minisig";
const RELEASE_BODY =
  "The signed index of official Parla client plugins (index.json, signed with minisign). " +
  "Updated by release-client-plugin.yml after each plugin release; do not edit or delete.";

export interface Entry {
  version: string;
  tag: string;
  file: string;
  sha256: string;
  size: number;
  api: string;
  min_app: string | null;
  /** The package's plugin.toml, verbatim. */
  manifest: string;
}

export interface Package extends Entry {
  id: string;
}

export interface Index {
  schema: number;
  sequence: number;
  generated_at: string;
  /** ISO time after which clients will treat the index as stale (checked from phase 8B); "" in an index written before expiry existed. */
  expires: string;
  plugins: Record<string, Entry[]>;
  /** Beta entries (`X.Y.Z-<pre>`), newest first; old apps ignore the key. */
  prereleases: Record<string, Entry[]>;
  blocked: Blocked[];
  /** Unknown top-level keys survive a rewrite. */
  [key: string]: unknown;
}

/** A block-list entry: one version of a plugin, or every version when `version` is absent. */
export interface Blocked {
  id: string;
  version?: string;
  reason: string;
  advisory?: string;
  malicious?: boolean;
}

export interface Release {
  tagName: string;
  isDraft: boolean;
}

export interface IndexIo {
  /** The current index, verified; null when there is none yet. */
  fetchIndex(): Promise<Index | null>;
  listReleases(): Promise<Release[]>;
  /** Downloads, verifies and describes the package released on `tag`. */
  loadPackage(tag: string): Promise<Package>;
  /** Signs and uploads `index`, creating the index release if missing. */
  upload(index: Index): Promise<void>;
  sleep(ms: number): Promise<void>;
  log(line: string): void;
}

// ---------------------------------------------------------------------------
// Pure rules

const SEMVER = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;
const TAG = /^client-plugin-([a-z0-9]+(?:-[a-z0-9]+)*)-v(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)$/;

export function emptyIndex(): Index {
  return { schema: SCHEMA, sequence: 0, generated_at: "", expires: "", plugins: {}, prereleases: {}, blocked: [] };
}

export function trustedComment(sequence: number): string {
  return `parla-client-plugin-index ${sequence}`;
}

export function packageComment(id: string, version: string, file: string): string {
  return `parla-client-plugin ${id} ${version} ${file}`;
}

export function parseTag(tag: string): { id: string; version: string } | null {
  const m = TAG.exec(tag);
  if (!m) return null;
  return { id: m[1], version: m[2] };
}

/** A semver with a pre-release part (`0.3.0-beta.1`): the beta channel's: listed in `prereleases`, never in `plugins`. */
export const isPrerelease = (version: string) => /^\d+\.\d+\.\d+-/.test(version);

const order = (a: string, b: string) => Bun.semver.order(a, b);

function toEntry(p: Package): Entry {
  return {
    version: p.version,
    tag: p.tag,
    file: p.file,
    sha256: p.sha256,
    size: p.size,
    api: p.api,
    min_app: p.min_app,
    manifest: p.manifest,
  };
}

const ENTRY_KEYS = ["version", "tag", "file", "sha256", "size", "api", "min_app", "manifest"] as const;
const sameEntry = (a: Entry, b: Entry) => ENTRY_KEYS.every((k) => (a[k] ?? null) === (b[k] ?? null));

/**
 * Newest first, cut to the keep rules: stable keeps the newest KEEP_STABLE
 * entries across api lines plus the newest of every api line (so an old app
 * keeps an entry it can run); prereleases keep the newest KEEP_BETA.
 */
export function trim(entries: Entry[], prerelease: boolean): Entry[] {
  const sorted = [...entries].sort((a, b) => order(b.version, a.version));
  if (prerelease) return sorted.slice(0, KEEP_BETA);
  const lines = new Set<string>();
  return sorted.filter((e, i) => {
    const newestOfLine = !lines.has(e.api);
    lines.add(e.api);
    return i < KEEP_STABLE || newestOfLine;
  });
}

/**
 * Adds `p` to its plugin's stable list or, for a prerelease, to its
 * prereleases list (replacing the same version), then trims. Unchanged when
 * the very same entry is already there or the trim drops the new entry.
 * Returns a new index; the input is not changed.
 */
export function mergePackage(index: Index, p: Package): { index: Index; changed: boolean } {
  const key = isPrerelease(p.version) ? "prereleases" : "plugins";
  const entries = index[key][p.id] ?? [];
  const same = entries.find((e) => e.version === p.version);
  if (same && sameEntry(same, toEntry(p))) return { index, changed: false };
  const next = trim([...entries.filter((e) => e.version !== p.version), toEntry(p)], key === "prereleases");
  if (!next.some((e) => e.version === p.version)) return { index, changed: false };
  return { index: { ...index, [key]: { ...index[key], [p.id]: next } }, changed: true };
}

export function hasEntry(index: Index, p: Package): boolean {
  const want = toEntry(p);
  const map = isPrerelease(p.version) ? index.prereleases : index.plugins;
  return (map[p.id] ?? []).some((e) => sameEntry(e, want));
}

/**
 * Published (non-draft) plugin releases the index lacks and that trim would
 * keep (the version ranks within the keep count of the map plus it), except
 * `skip` (the release being indexed). An unloaded tag has no api line yet, so
 * only the count rule is applied; the merge decides the rest.
 */
export function reconcileTags(index: Index, releases: Release[], skip: string): string[] {
  const out: string[] = [];
  for (const r of releases) {
    if (r.isDraft || r.tagName === skip) continue;
    const t = parseTag(r.tagName);
    if (!t) continue;
    const pre = isPrerelease(t.version);
    const entries = (pre ? index.prereleases : index.plugins)[t.id] ?? [];
    if (entries.some((e) => e.tag === r.tagName)) continue;
    const newer = entries.filter((e) => order(e.version, t.version) > 0).length;
    if (newer < (pre ? KEEP_BETA : KEEP_STABLE)) out.push(r.tagName);
  }
  return out;
}

/** The index stamped for an upload: sequence + 1, `generated_at` = now, `expires` = now + EXPIRES_DAYS. */
export function stamp(index: Index, sequence: number, now: string): Index {
  const expires = new Date(new Date(now).getTime() + EXPIRES_DAYS * 86_400_000).toISOString();
  return { ...index, sequence, generated_at: now, expires };
}

/** Rust semver: no leading zeros, no build metadata. */
const STRICT_SEMVER =
  /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*)(?:\.(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*))*)?$/;

const ID = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;

export interface BlockInput {
  id: string;
  version?: string;
  reason: string;
  advisory?: string;
  malicious?: boolean;
}

function checkTarget(id: string, version?: string) {
  if (!ID.test(id)) throw new Error(`bad plugin id: ${JSON.stringify(id)}`);
  if (version !== undefined && !STRICT_SEMVER.test(version)) throw new Error(`bad version: ${JSON.stringify(version)}`);
}

const sameTarget = (b: Blocked, id: string, version?: string) => b.id === id && (b.version ?? null) === (version ?? null);

/** Adds a block, replacing an entry for the same id and version. Validates every field. */
export function blockEntry(index: Index, input: BlockInput): Index {
  checkTarget(input.id, input.version);
  const reason = input.reason?.trim() ?? "";
  if (!reason) throw new Error("a block needs a non-empty reason");
  const entry: Blocked = { id: input.id, reason };
  if (input.version !== undefined) entry.version = input.version;
  if (input.advisory) {
    let url: URL;
    try {
      url = new URL(input.advisory);
    } catch {
      throw new Error(`advisory is not a URL: ${input.advisory}`);
    }
    if (url.protocol !== "https:") throw new Error(`advisory must be an https URL: ${input.advisory}`);
    entry.advisory = input.advisory;
  }
  if (input.malicious) entry.malicious = true;
  const rest = index.blocked.filter((b) => !sameTarget(b, input.id, input.version));
  return { ...index, blocked: [...rest, entry] };
}

/** Removes the block for id and version; an error when there is none. */
export function unblockEntry(index: Index, id: string, version?: string): Index {
  checkTarget(id, version);
  const rest = index.blocked.filter((b) => !sameTarget(b, id, version));
  if (rest.length === index.blocked.length) {
    throw new Error(`no block for ${id}${version ? ` ${version}` : ""} in the index`);
  }
  return { ...index, blocked: rest };
}

export function parseIndex(text: string): Index {
  const v = JSON.parse(text);
  if (typeof v !== "object" || v === null) throw new Error("index.json is not an object");
  if (v.schema !== SCHEMA) throw new Error(`index.json has schema ${v.schema}, expected ${SCHEMA}`);
  if (!Number.isSafeInteger(v.sequence) || v.sequence < 0) throw new Error("index.json has no valid sequence");
  if (typeof v.plugins !== "object" || v.plugins === null || Array.isArray(v.plugins)) {
    throw new Error("index.json has no plugins map");
  }
  const checkMap = (name: string, map: unknown, prerelease: boolean) => {
    if (typeof map !== "object" || map === null || Array.isArray(map)) throw new Error(`index.json has no ${name} map`);
    for (const [id, entries] of Object.entries(map)) {
      if (!Array.isArray(entries)) throw new Error(`index.json: ${name}.${id} is not a list`);
      for (const e of entries as Entry[]) {
        if (typeof e?.version !== "string" || !SEMVER.test(e.version) || typeof e.api !== "string") {
          throw new Error(`index.json: ${name}.${id} has a malformed entry`);
        }
        if (isPrerelease(e.version) !== prerelease) {
          throw new Error(`index.json: ${name}.${id} has ${e.version}, a ${prerelease ? "stable" : "pre-release"} version`);
        }
      }
    }
  };
  checkMap("plugins", v.plugins, false);
  const prereleases = v.prereleases ?? {};
  checkMap("prereleases", prereleases, true);
  const blocked = (Array.isArray(v.blocked) ? v.blocked : []).filter(
    (b: unknown): b is Blocked =>
      typeof b === "object" &&
      b !== null &&
      !Array.isArray(b) &&
      typeof (b as Blocked).id === "string" &&
      (b as Blocked).id !== "" &&
      ((b as Blocked).version === undefined || typeof (b as Blocked).version === "string"),
  );
  return {
    ...v,
    schema: v.schema,
    sequence: v.sequence,
    generated_at: typeof v.generated_at === "string" ? v.generated_at : "",
    expires: typeof v.expires === "string" ? v.expires : "",
    plugins: v.plugins,
    prereleases,
    blocked,
  };
}

// ---------------------------------------------------------------------------
// The update loop

export interface UpdateOptions {
  now?: () => string;
  attempts?: number;
  backoffMs?: number;
}

export async function updateIndex(io: IndexIo, tag: string, opts: UpdateOptions = {}): Promise<Index> {
  const now = opts.now ?? (() => new Date().toISOString());
  const attempts = opts.attempts ?? ATTEMPTS;
  const backoff = opts.backoffMs ?? 2000;
  const parsed = parseTag(tag);
  if (!parsed) throw new Error(`not a client plugin release tag: ${tag}`);

  const loaded = new Map<string, Package>();
  const released = await io.loadPackage(tag);
  loaded.set(tag, released);

  for (let attempt = 1; attempt <= attempts; attempt++) {
    const current = (await io.fetchIndex()) ?? emptyIndex();
    const extra: Package[] = [];
    for (const t of reconcileTags(current, await io.listReleases(), tag)) {
      try {
        if (!loaded.has(t)) loaded.set(t, await io.loadPackage(t));
        extra.push(loaded.get(t)!);
        io.log(`reconcile: adding ${t}, published but missing from the index`);
      } catch (e) {
        io.log(`::warning::reconcile: skipping ${t}: ${(e as Error).message}`);
      }
    }

    let next = current;
    const wrote: Package[] = [];
    for (const p of [released, ...extra]) {
      const r = mergePackage(next, p);
      next = r.index;
      if (r.changed) wrote.push(p);
    }
    if (wrote.length === 0) {
      io.log(`the index (sequence ${current.sequence}) already has ${tag} or a newer version; nothing to upload`);
      return current;
    }
    next = stamp(next, current.sequence + 1, now());
    await io.upload(next);

    const check = await io.fetchIndex();
    if (check && check.sequence === next.sequence && wrote.every((p) => hasEntry(check, p))) {
      io.log(`published index sequence ${next.sequence} (${wrote.map((p) => p.tag).join(", ")})`);
      return check;
    }
    io.log(
      `another run changed the index (wrote sequence ${next.sequence}, read back ${check?.sequence ?? "none"}); ` +
        `retrying (${attempt}/${attempts})`,
    );
    if (attempt < attempts) await io.sleep(backoff * attempt);
  }
  throw new Error(`could not publish the plugin index for ${tag} after ${attempts} attempts; another run kept racing`);
}

/**
 * Re-signs the current index with `change` applied (none: unchanged), with
 * sequence + 1 and fresh `generated_at` / `expires`. The current index must
 * exist and verify (fetchIndex does that); read back and retried like
 * updateIndex.
 */
export async function rewriteIndex(
  io: IndexIo,
  what: string,
  change: (index: Index) => Index,
  opts: UpdateOptions = {},
): Promise<Index> {
  const now = opts.now ?? (() => new Date().toISOString());
  const attempts = opts.attempts ?? ATTEMPTS;
  const backoff = opts.backoffMs ?? 2000;
  for (let attempt = 1; attempt <= attempts; attempt++) {
    const current = await io.fetchIndex();
    if (!current) throw new Error(`there is no ${INDEX_TAG} index to ${what}`);
    const next = stamp(change(current), current.sequence + 1, now());
    await io.upload(next);
    const check = await io.fetchIndex();
    if (
      check &&
      check.sequence === next.sequence &&
      check.generated_at === next.generated_at &&
      check.expires === next.expires &&
      JSON.stringify(check.blocked) === JSON.stringify(next.blocked)
    ) {
      io.log(`published index sequence ${next.sequence} (${what}), expires ${next.expires}`);
      return check;
    }
    io.log(
      `another run changed the index (wrote sequence ${next.sequence}, read back ${check?.sequence ?? "none"}); ` +
        `retrying (${attempt}/${attempts})`,
    );
    if (attempt < attempts) await io.sleep(backoff * attempt);
  }
  throw new Error(`could not ${what} after ${attempts} attempts; another run kept racing`);
}

export const resignIndex = (io: IndexIo, opts?: UpdateOptions) => rewriteIndex(io, "re-sign the index", (i) => i, opts);
export const blockInIndex = (io: IndexIo, input: BlockInput, opts?: UpdateOptions) =>
  rewriteIndex(io, `block ${input.id}${input.version ? ` ${input.version}` : ""}`, (i) => blockEntry(i, input), opts);
export const unblockInIndex = (io: IndexIo, id: string, version?: string, opts?: UpdateOptions) =>
  rewriteIndex(io, `unblock ${id}${version ? ` ${version}` : ""}`, (i) => unblockEntry(i, id, version), opts);

// ---------------------------------------------------------------------------
// gh + minisign I/O

function exec(cmd: string[], opts: { allowFail?: boolean } = {}) {
  const p = Bun.spawnSync(cmd, { stdout: "pipe", stderr: "pipe", env: process.env });
  const r = { code: p.exitCode, stdout: p.stdout.toString(), stderr: p.stderr.toString() };
  if (r.code !== 0 && !opts.allowFail) {
    // Never echo argv: a minisign call carries only a key path, but keep the
    // error to the tool and its stderr.
    throw new Error(`${cmd[0]} ${cmd[1] ?? ""} failed (exit ${r.code}): ${r.stderr.trim()}`);
  }
  return r;
}

/** Verifies `file` against any of the `;`-separated public keys and the exact trusted comment. */
export function verifySignature(file: string, sig: string, publicKeys: string, comment: string): void {
  const keys = publicKeys
    .split(";")
    .map((k) => k.trim())
    .filter(Boolean);
  for (const k of keys) {
    const r = exec(["minisign", "-V", "-P", k, "-m", file, "-x", sig], { allowFail: true });
    if (r.code !== 0) continue;
    const lines = r.stdout.split("\n").map((l) => l.trim());
    if (lines.includes(`Trusted comment: ${comment}`)) return;
    throw new Error(`minisign trusted comment mismatch on ${file}: expected "${comment}"`);
  }
  throw new Error(`minisign signature does not verify: ${file}`);
}

export function ghIo(opts: { keyFile: string; publicKeys: string; repo?: string; work: string }): IndexIo {
  const repo = opts.repo ? ["--repo", opts.repo] : [];
  let n = 0;
  const scratch = () => mkdtempSync(join(opts.work, `d${n++}-`));

  return {
    async fetchIndex() {
      const view = exec(["gh", "release", "view", INDEX_TAG, "--json", "assets", ...repo], { allowFail: true });
      if (view.code !== 0) {
        if (/release not found/i.test(view.stderr)) return null;
        throw new Error(`gh release view ${INDEX_TAG} failed: ${view.stderr.trim()}`);
      }
      const names: string[] = JSON.parse(view.stdout).assets.map((a: { name: string }) => a.name);
      if (!names.includes(INDEX_FILE)) return null;
      if (!names.includes(SIG_FILE)) throw new Error(`${INDEX_TAG} has ${INDEX_FILE} without ${SIG_FILE}`);
      const dir = scratch();
      exec(["gh", "release", "download", INDEX_TAG, "-p", INDEX_FILE, "-p", SIG_FILE, "-D", dir, "--clobber", ...repo]);
      const index = parseIndex(readFileSync(join(dir, INDEX_FILE), "utf8"));
      if (opts.publicKeys) {
        verifySignature(join(dir, INDEX_FILE), join(dir, SIG_FILE), opts.publicKeys, trustedComment(index.sequence));
      } else {
        console.error("::warning::PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY is not set; the current index is not verified");
      }
      return index;
    },

    async listReleases() {
      const r = exec(["gh", "release", "list", "--limit", "1000", "--json", "tagName,isDraft", ...repo]);
      return JSON.parse(r.stdout) as Release[];
    },

    async loadPackage(tag) {
      const t = parseTag(tag);
      if (!t) throw new Error(`not a client plugin release tag: ${tag}`);
      const file = `${t.id}-${t.version}.parlaclientplugin`;
      const dir = scratch();
      exec(["gh", "release", "download", tag, "-p", file, "-p", `${file}.minisig`, "-D", dir, "--clobber", ...repo]);
      const path = join(dir, file);
      if (!existsSync(path)) throw new Error(`${tag} has no ${file}`);
      if (opts.publicKeys) {
        if (!existsSync(`${path}.minisig`)) throw new Error(`${tag} has no ${file}.minisig`);
        verifySignature(path, `${path}.minisig`, opts.publicKeys, packageComment(t.id, t.version, file));
      }
      const bytes = readFileSync(path);
      const manifest = exec(["tar", "-xzOf", path, "plugin.toml"]).stdout;
      const m = Bun.TOML.parse(manifest) as Record<string, unknown>;
      if (m.id !== t.id || m.version !== t.version) {
        throw new Error(`${file}: plugin.toml says ${m.id} ${m.version}, the tag says ${t.id} ${t.version}`);
      }
      if (typeof m.api !== "string") throw new Error(`${file}: plugin.toml has no api`);
      return {
        id: t.id,
        version: t.version,
        tag,
        file,
        sha256: new Bun.CryptoHasher("sha256").update(bytes).digest("hex"),
        size: bytes.length,
        api: m.api,
        min_app: typeof m.min_app === "string" ? m.min_app : null,
        manifest,
      };
    },

    async upload(index) {
      const dir = scratch();
      const file = join(dir, INDEX_FILE);
      const sig = join(dir, SIG_FILE);
      writeFileSync(file, `${JSON.stringify(index, null, 2)}\n`);
      const comment = trustedComment(index.sequence);
      exec(["minisign", "-S", "-s", opts.keyFile, "-m", file, "-x", sig, "-t", comment, "-c", `Parla client plugin index ${index.sequence}`]);
      if (opts.publicKeys) verifySignature(file, sig, opts.publicKeys, comment);
      const view = exec(["gh", "release", "view", INDEX_TAG, "--json", "tagName", ...repo], { allowFail: true });
      if (view.code !== 0) {
        if (!/release not found/i.test(view.stderr)) throw new Error(`gh release view ${INDEX_TAG} failed: ${view.stderr.trim()}`);
        exec(["gh", "release", "create", INDEX_TAG, "--latest=false", "--title", "Client plugin index", "--notes", RELEASE_BODY, ...repo]);
      }
      exec(["gh", "release", "upload", INDEX_TAG, file, sig, "--clobber", ...repo]);
    },

    sleep: (ms) => Bun.sleep(ms),
    log: (line) => console.log(line),
  };
}

// ---------------------------------------------------------------------------
// CLI

const USAGE =
  "usage: mise run release:client-plugin-index -- client-plugin-<id>-vX.Y.Z\n" +
  "       mise run release:client-plugin-index-resign\n" +
  "       mise run release:client-plugin-index-block -- <id> [--version V] --reason R [--advisory URL] [--malicious]\n" +
  "       mise run release:client-plugin-index-unblock -- <id> [--version V]";

type Command =
  | { kind: "update"; tag: string }
  | { kind: "resign" }
  | { kind: "block"; input: BlockInput }
  | { kind: "unblock"; id: string; version?: string };

/** Parses the command line; throws a usage error. */
export function parseCommand(argv: string[]): Command {
  const args = argv.filter((a) => a !== "--");
  const [head, ...rest] = args;
  if (head === "resign") {
    if (rest.length) throw new Error("resign takes no arguments");
    return { kind: "resign" };
  }
  if (head === "block" || head === "unblock") {
    const flags: Record<string, string> = {};
    let malicious = false;
    const pos: string[] = [];
    for (let n = 0; n < rest.length; n++) {
      const a = rest[n];
      if (a === "--malicious") malicious = true;
      else if (a === "--version" || a === "--reason" || a === "--advisory") {
        const v = rest[++n];
        if (v === undefined) throw new Error(`${a} needs a value`);
        flags[a.slice(2)] = v;
      } else if (a.startsWith("--")) throw new Error(`unknown option ${a}`);
      else pos.push(a);
    }
    if (pos.length !== 1) throw new Error(`${head} needs exactly one plugin id`);
    if (head === "unblock") {
      if (malicious || flags.reason !== undefined || flags.advisory !== undefined) {
        throw new Error("unblock takes only an id and --version");
      }
      return { kind: "unblock", id: pos[0], version: flags.version };
    }
    return {
      kind: "block",
      input: { id: pos[0], version: flags.version, reason: flags.reason ?? "", advisory: flags.advisory, malicious },
    };
  }
  if (args.length !== 1) throw new Error("expected one release tag or a command");
  return { kind: "update", tag: args[0] };
}

async function main(argv: string[]): Promise<number> {
  let cmd: Command;
  try {
    cmd = parseCommand(argv);
    // Validate before any key or network work.
    if (cmd.kind === "block") blockEntry(emptyIndex(), cmd.input);
    if (cmd.kind === "unblock") checkTarget(cmd.id, cmd.version);
  } catch (e) {
    console.error(`${(e as Error).message}\n${USAGE}`);
    return 2;
  }
  if (cmd.kind !== "update" && !process.env.PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY) {
    console.error(
      "PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY is not set; re-sign, block and unblock never run without verifying the current index",
    );
    return 1;
  }
  const work = mkdtempSync(join(process.env.TMPDIR || tmpdir(), "client-plugin-index-"));
  try {
    let keyFile = process.env.PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY_FILE ?? "";
    if (!keyFile) {
      const secret = process.env.PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY ?? "";
      if (!secret) {
        console.error(
          "PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY (or PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY_FILE) is not set; the index is never published unsigned",
        );
        return 1;
      }
      keyFile = join(work, "key");
      writeFileSync(keyFile, secret, { mode: 0o600 });
    }
    const backoff = Number(process.env.PARLA_CLIENT_PLUGIN_INDEX_BACKOFF_MS ?? "2000");
    const opts = { backoffMs: Number.isFinite(backoff) ? backoff : 2000 };
    const io = ghIo({
      keyFile,
      publicKeys: process.env.PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY ?? "",
      repo: process.env.GITHUB_REPOSITORY,
      work,
    });
    if (cmd.kind === "update") await updateIndex(io, cmd.tag, opts);
    else if (cmd.kind === "resign") await resignIndex(io, opts);
    else if (cmd.kind === "block") await blockInIndex(io, cmd.input, opts);
    else await unblockInIndex(io, cmd.id, cmd.version, opts);
    return 0;
  } catch (e) {
    console.error(`release:client-plugin-index: ${(e as Error).message}`);
    return 1;
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

if (import.meta.main) process.exit(await main(process.argv.slice(2)));
