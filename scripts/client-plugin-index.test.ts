// Covers release:client-plugin-index (scripts/client-plugin-index.ts): the pure
// merge rules, the fetch/merge/upload/check loop with a mocked release store,
// and one end-to-end run of the CLI against a fake `gh` first on PATH with a
// real minisign key.
import { describe, expect, setDefaultTimeout, test } from "bun:test";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  INDEX_TAG,
  type Index,
  type IndexIo,
  type Package,
  EXPIRES_DAYS,
  blockEntry,
  blockInIndex,
  emptyIndex,
  hasEntry,
  isPrerelease,
  mergePackage,
  trim,
  parseIndex,
  parseCommand,
  parseTag,
  reconcileTags,
  resignIndex,
  trustedComment,
  unblockEntry,
  unblockInIndex,
  updateIndex,
} from "./client-plugin-index";

setDefaultTimeout(60_000);

const root = join(import.meta.dir, "..");

function pkg(id: string, version: string, api = "0.2", extra: Partial<Package> = {}): Package {
  const file = `${id}-${version}.parlaclientplugin`;
  return {
    id,
    version,
    tag: `client-plugin-${id}-v${version}`,
    file,
    sha256: `${id}${version}`.padEnd(64, "0"),
    size: 100,
    api,
    min_app: null,
    manifest: `id = "${id}"\nversion = "${version}"\napi = "${api}"\n`,
    ...extra,
  };
}

function indexWith(sequence: number, ...pkgs: Package[]): Index {
  let index = { ...emptyIndex(), sequence };
  for (const p of pkgs) index = mergePackage(index, p).index;
  return index;
}

describe("merge rules", () => {
  test("a new index starts at sequence 0 with no plugins", () => {
    const i = emptyIndex();
    expect(i.schema).toBe(1);
    expect(i.sequence).toBe(0);
    expect(i.plugins).toEqual({});
    expect(i.blocked).toEqual([]);
  });

  test("adds a plugin's entry without its id field", () => {
    const { index, changed } = mergePackage(emptyIndex(), pkg("giphy", "0.2.0"));
    expect(changed).toBe(true);
    expect(index.plugins.giphy).toHaveLength(1);
    expect(index.plugins.giphy[0]).toMatchObject({ version: "0.2.0", tag: "client-plugin-giphy-v0.2.0", api: "0.2" });
    expect("id" in index.plugins.giphy[0]).toBe(false);
  });

  test("keeps history across api lines, newest first", () => {
    let i = indexWith(3, pkg("giphy", "0.2.0", "0.2"));
    i = mergePackage(i, pkg("giphy", "0.3.0", "0.2")).index;
    i = mergePackage(i, pkg("giphy", "1.0.0", "0.3")).index;
    expect(i.plugins.giphy.map((e) => `${e.api}@${e.version}`)).toEqual(["0.3@1.0.0", "0.2@0.3.0", "0.2@0.2.0"]);
  });

  test("the same entry again changes nothing", () => {
    const i = indexWith(3, pkg("giphy", "0.3.0"));
    expect(mergePackage(i, pkg("giphy", "0.3.0")).changed).toBe(false);
    expect(hasEntry(i, pkg("giphy", "0.3.0"))).toBe(true);
    expect(hasEntry(i, pkg("giphy", "0.3.0", "0.2", { sha256: "f".repeat(64) }))).toBe(false);
  });

  test("does not mutate its input", () => {
    const i = indexWith(1, pkg("giphy", "0.2.0"));
    const before = JSON.stringify(i);
    mergePackage(i, pkg("giphy", "0.3.0"));
    mergePackage(i, pkg("klipy", "0.1.0"));
    mergePackage(i, pkg("giphy", "0.3.0-beta.1"));
    expect(JSON.stringify(i)).toBe(before);
  });

  test("parses only client-plugin tags with a semver", () => {
    expect(parseTag("client-plugin-giphy-v0.2.0")).toEqual({ id: "giphy", version: "0.2.0" });
    expect(parseTag("client-plugin-my-plugin-v1.0.0-rc.1")).toEqual({ id: "my-plugin", version: "1.0.0-rc.1" });
    for (const bad of ["desktop-v0.2.0", "client-plugin-giphy-0.2.0", "client-plugin-../x-v1.0.0", INDEX_TAG]) {
      expect(parseTag(bad), bad).toBeNull();
    }
  });

  test("reconcile picks published releases the index lacks and trim would keep", () => {
    const i = indexWith(4, pkg("giphy", "0.2.0"));
    const tags = reconcileTags(
      i,
      [
        { tagName: "client-plugin-giphy-v0.1.0", isDraft: false },
        { tagName: "client-plugin-giphy-v0.2.0", isDraft: false },
        { tagName: "client-plugin-giphy-v0.2.1", isDraft: false },
        { tagName: "client-plugin-giphy-v0.2.2", isDraft: true },
        { tagName: "client-plugin-klipy-v0.1.0", isDraft: false },
        { tagName: "client-plugin-github-v0.1.0", isDraft: false },
        { tagName: "desktop-v0.0.8", isDraft: false },
        { tagName: INDEX_TAG, isDraft: false },
      ],
      "client-plugin-github-v0.1.0",
    );
    expect(tags.sort()).toEqual([
      "client-plugin-giphy-v0.1.0",
      "client-plugin-giphy-v0.2.1",
      "client-plugin-klipy-v0.1.0",
    ]);
  });

  test("isPrerelease sees a semver pre-release part only", () => {
    expect(isPrerelease("0.3.0-beta.1")).toBe(true);
    expect(isPrerelease("1.0.0-rc.1")).toBe(true);
    expect(isPrerelease("0.3.0")).toBe(false);
    expect(isPrerelease("0.3.0+build-5")).toBe(false);
  });

  test("updateIndex lists a prerelease tag in prereleases, not plugins", async () => {
    const m = memoryIo({ index: indexWith(2, pkg("giphy", "0.2.0")), packages: [pkg("giphy", "0.3.0-beta.1")] });
    const out = await updateIndex(m.io, "client-plugin-giphy-v0.3.0-beta.1", { now: NOW });
    expect(m.uploads).toHaveLength(1);
    expect(out.prereleases.giphy.map((e) => e.version)).toEqual(["0.3.0-beta.1"]);
    expect(out.plugins.giphy.map((e) => e.version)).toEqual(["0.2.0"]);
  });

  test("updateIndex still lists a stable tag in plugins and leaves prereleases", async () => {
    const m = memoryIo({ index: indexWith(2, pkg("giphy", "0.3.0-beta.1")), packages: [pkg("giphy", "0.3.0")] });
    const out = await updateIndex(m.io, "client-plugin-giphy-v0.3.0", { now: NOW });
    expect(out.plugins.giphy.map((e) => e.version)).toEqual(["0.3.0"]);
    expect(out.prereleases.giphy.map((e) => e.version)).toEqual(["0.3.0-beta.1"]);
  });

  test("parseIndex rejects a malformed index", () => {
    expect(parseIndex(JSON.stringify(indexWith(2, pkg("giphy", "0.2.0")))).sequence).toBe(2);
    expect(() => parseIndex("{}")).toThrow();
    expect(() => parseIndex(JSON.stringify({ ...emptyIndex(), schema: 2 }))).toThrow();
    expect(() => parseIndex(JSON.stringify({ ...emptyIndex(), sequence: -1 }))).toThrow();
    expect(() => parseIndex("not json")).toThrow();
  });

  test("the trusted comment names the sequence", () => {
    expect(trustedComment(7)).toBe("parla-client-plugin-index 7");
  });
});

describe("history", () => {
  const vers = (es: { version: string }[] | undefined) => (es ?? []).map((e) => e.version);

  test("mergePackage adds an older stable version as history", () => {
    const i = indexWith(1, pkg("x", "1.2.0"));
    const r = mergePackage(i, pkg("x", "1.1.0"));
    expect(r.changed).toBe(true);
    expect(vers(r.index.plugins.x)).toEqual(["1.2.0", "1.1.0"]);
  });

  test("prerelease goes to prereleases", () => {
    const i = indexWith(1, pkg("x", "1.2.0"));
    const r = mergePackage(i, pkg("x", "1.3.0-beta.1"));
    expect(r.changed).toBe(true);
    expect(vers(r.index.plugins.x)).toEqual(["1.2.0"]);
    expect(r.index.prereleases.x[0].version).toBe("1.3.0-beta.1");
  });

  test("trim keeps 10 stable plus the newest per api line", () => {
    const es = [];
    for (let n = 12; n >= 1; n--) es.push(toEntryOf(pkg("x", `0.3.${n}`, "0.3")));
    es.push(toEntryOf(pkg("x", "0.1.0", "0.2")));
    const kept = trim(es, false);
    expect(kept).toHaveLength(11);
    expect(vers(kept)).toContain("0.1.0");
    expect(vers(kept)).not.toContain("0.3.1");
    expect(vers(kept)).not.toContain("0.3.2");
    expect(vers(kept)[0]).toBe("0.3.12");
  });

  test("trim keeps 10 betas", () => {
    const es = [];
    for (let n = 12; n >= 1; n--) es.push(toEntryOf(pkg("x", `1.3.0-beta.${n}`)));
    const kept = trim(es, true);
    expect(vers(kept)).toEqual(es.slice(0, 10).map((e) => e.version));
  });

  test("same version, same entry is unchanged", () => {
    const i = indexWith(1, pkg("x", "1.2.0"), pkg("x", "1.3.0-beta.1"));
    expect(mergePackage(i, pkg("x", "1.2.0")).changed).toBe(false);
    expect(mergePackage(i, pkg("x", "1.3.0-beta.1")).changed).toBe(false);
  });

  test("same version, different sha replaces", () => {
    const i = indexWith(1, pkg("x", "1.2.0"), pkg("x", "1.1.0"));
    const r = mergePackage(i, pkg("x", "1.1.0", "0.2", { sha256: "f".repeat(64) }));
    expect(r.changed).toBe(true);
    expect(vers(r.index.plugins.x)).toEqual(["1.2.0", "1.1.0"]);
    expect(r.index.plugins.x[1].sha256).toBe("f".repeat(64));
  });

  test("old readers pick the same newest entry", () => {
    // The old merge kept one entry per api line (the newest); an old reader
    // picks the newest entry it supports. History must not change that.
    const releases = [
      pkg("x", "0.2.0", "0.2"),
      pkg("x", "0.2.1", "0.2"),
      pkg("x", "0.3.0", "0.3"),
      pkg("x", "0.3.1", "0.3"),
      pkg("x", "0.2.2", "0.2"),
      pkg("x", "0.4.0-beta.1", "0.3"),
    ];
    const index = indexWith(1, ...releases);
    for (const api of ["0.2", "0.3"]) {
      const stable = releases.filter((p) => !isPrerelease(p.version) && p.api === api);
      const oldPick = stable.map((p) => p.version).sort((a, b) => Bun.semver.order(b, a))[0];
      const newPick = index.plugins.x.filter((e) => e.api === api).sort((a, b) => Bun.semver.order(b.version, a.version))[0];
      expect(newPick.version).toBe(oldPick);
    }
  });

  test("parseIndex accepts a missing prereleases key", () => {
    const { prereleases: _drop, ...rest } = indexWith(2, pkg("x", "1.0.0"));
    expect(parseIndex(JSON.stringify(rest)).prereleases).toEqual({});
  });

  test("parseIndex rejects a prerelease in plugins and a stable version in prereleases", () => {
    const e = toEntryOf(pkg("x", "1.0.0-beta.1"));
    const s = toEntryOf(pkg("x", "1.0.0"));
    expect(() => parseIndex(JSON.stringify({ ...emptyIndex(), plugins: { x: [e] } }))).toThrow();
    expect(() => parseIndex(JSON.stringify({ ...emptyIndex(), prereleases: { x: [s] } }))).toThrow();
  });

  test("reconcileTags heals a missing beta tag", () => {
    const tags = reconcileTags(
      emptyIndex(),
      [
        { tagName: "client-plugin-giphy-v0.3.0-beta.1", isDraft: false },
        { tagName: "client-plugin-giphy-v0.2.0", isDraft: false },
      ],
      "client-plugin-klipy-v0.1.0",
    );
    expect(tags.sort()).toEqual(["client-plugin-giphy-v0.2.0", "client-plugin-giphy-v0.3.0-beta.1"]);
  });

  test("reconcileTags heals a missing stable tag that trim would keep", () => {
    const i = indexWith(1, pkg("x", "1.2.0"));
    const tags = reconcileTags(i, [{ tagName: "client-plugin-x-v1.1.0", isDraft: false }], "client-plugin-y-v1.0.0");
    expect(tags).toEqual(["client-plugin-x-v1.1.0"]);
  });

  test("reconcileTags skips a tag trim would drop", () => {
    const pk: Package[] = [];
    for (let n = 12; n >= 3; n--) pk.push(pkg("x", `0.3.${n}`, "0.3"));
    pk.push(pkg("x", "0.2.5", "0.2"));
    const i = indexWith(1, ...pk);
    expect(i.plugins.x).toHaveLength(11);
    const tags = reconcileTags(i, [{ tagName: "client-plugin-x-v0.3.1", isDraft: false }], "client-plugin-y-v1.0.0");
    expect(tags).toEqual([]);
    const betas = indexWith(1, ...Array.from({ length: 10 }, (_, n) => pkg("x", `1.0.0-beta.${n + 5}`)));
    expect(
      reconcileTags(betas, [{ tagName: "client-plugin-x-v1.0.0-beta.1", isDraft: false }], "client-plugin-y-v1.0.0"),
    ).toEqual([]);
  });

  test("hasEntry finds a prerelease entry", () => {
    const i = indexWith(1, pkg("x", "1.3.0-beta.1"));
    expect(hasEntry(i, pkg("x", "1.3.0-beta.1"))).toBe(true);
    expect(hasEntry(i, pkg("x", "1.3.0-beta.2"))).toBe(false);
  });
});

function toEntryOf(p: Package) {
  const { id: _id, ...e } = p;
  return e;
}

/** An in-memory release store; `onUpload` lets a test inject a racing writer. */
function memoryIo(opts: {
  index?: Index | null;
  packages?: Package[];
  releases?: { tagName: string; isDraft: boolean }[];
  onUpload?: (written: Index, store: { index: Index | null }) => void;
}) {
  const store = { index: opts.index ?? null };
  const uploads: Index[] = [];
  const packages = new Map((opts.packages ?? []).map((p) => [p.tag, p]));
  const io: IndexIo = {
    fetchIndex: async () => (store.index ? structuredClone(store.index) : null),
    listReleases: async () =>
      opts.releases ?? [...packages.keys()].map((tagName) => ({ tagName, isDraft: false })),
    loadPackage: async (tag) => {
      const p = packages.get(tag);
      if (!p) throw new Error(`no package on ${tag}`);
      return p;
    },
    upload: async (index) => {
      uploads.push(structuredClone(index));
      store.index = structuredClone(index);
      opts.onUpload?.(index, store);
    },
    sleep: async () => {},
    log: () => {},
  };
  return { io, store, uploads };
}

const NOW = () => "2026-12-04T00:00:00.000Z";

describe("updateIndex", () => {
  test("bootstraps a missing index at sequence 1", async () => {
    const m = memoryIo({ packages: [pkg("giphy", "0.2.0")] });
    const out = await updateIndex(m.io, "client-plugin-giphy-v0.2.0", { now: NOW });
    expect(out.sequence).toBe(1);
    expect(out.generated_at).toBe(NOW());
    expect(m.uploads).toHaveLength(1);
    expect(hasEntry(out, pkg("giphy", "0.2.0"))).toBe(true);
  });

  test("bumps the sequence by one and keeps other plugins", async () => {
    const m = memoryIo({
      index: indexWith(5, pkg("klipy", "0.1.0")),
      packages: [pkg("giphy", "0.2.0"), pkg("klipy", "0.1.0")],
    });
    const out = await updateIndex(m.io, "client-plugin-giphy-v0.2.0", { now: NOW });
    expect(out.sequence).toBe(6);
    expect(Object.keys(out.plugins).sort()).toEqual(["giphy", "klipy"]);
  });

  test("uploads nothing when the index already has the entry", async () => {
    const m = memoryIo({ index: indexWith(5, pkg("giphy", "0.2.0")), packages: [pkg("giphy", "0.2.0")] });
    const out = await updateIndex(m.io, "client-plugin-giphy-v0.2.0", { now: NOW });
    expect(out.sequence).toBe(5);
    expect(m.uploads).toHaveLength(0);
  });

  test("reconciles a published release a cancelled run never indexed", async () => {
    const m = memoryIo({
      index: indexWith(2, pkg("giphy", "0.1.0")),
      packages: [pkg("giphy", "0.1.0"), pkg("klipy", "0.3.0"), pkg("giphy", "0.2.0")],
    });
    const out = await updateIndex(m.io, "client-plugin-giphy-v0.2.0", { now: NOW });
    expect(out.sequence).toBe(3);
    expect(hasEntry(out, pkg("klipy", "0.3.0"))).toBe(true);
    expect(hasEntry(out, pkg("giphy", "0.2.0"))).toBe(true);
  });

  test("a reconcile package that fails to load is skipped, not fatal", async () => {
    const m = memoryIo({
      index: indexWith(2),
      packages: [pkg("giphy", "0.2.0")],
      releases: [
        { tagName: "client-plugin-giphy-v0.2.0", isDraft: false },
        { tagName: "client-plugin-klipy-v0.3.0", isDraft: false },
      ],
    });
    const out = await updateIndex(m.io, "client-plugin-giphy-v0.2.0", { now: NOW });
    expect(out.plugins.klipy).toBeUndefined();
    expect(hasEntry(out, pkg("giphy", "0.2.0"))).toBe(true);
  });

  test("the released package failing to load is fatal", async () => {
    const m = memoryIo({ index: indexWith(2) });
    await expect(updateIndex(m.io, "client-plugin-giphy-v0.2.0", { now: NOW })).rejects.toThrow();
    expect(m.uploads).toHaveLength(0);
  });

  test("a racing writer that drops our entry triggers a retry from the fetch", async () => {
    let raced = false;
    const m = memoryIo({
      index: indexWith(4),
      packages: [pkg("giphy", "0.2.0")],
      releases: [{ tagName: "client-plugin-giphy-v0.2.0", isDraft: false }],
      onUpload: (_written, store) => {
        if (raced) return;
        raced = true;
        // Another run read sequence 4 too and uploaded right after us.
        store.index = indexWith(5, pkg("klipy", "0.1.0"));
      },
    });
    const out = await updateIndex(m.io, "client-plugin-giphy-v0.2.0", { now: NOW });
    expect(m.uploads.map((u) => u.sequence)).toEqual([5, 6]);
    expect(out.sequence).toBe(6);
    expect(hasEntry(out, pkg("giphy", "0.2.0"))).toBe(true);
    expect(hasEntry(out, pkg("klipy", "0.1.0"))).toBe(true);
  });

  test("a racing writer that bumps the sequence also triggers a retry", async () => {
    let raced = false;
    const m = memoryIo({
      index: indexWith(4),
      packages: [pkg("giphy", "0.2.0")],
      releases: [{ tagName: "client-plugin-giphy-v0.2.0", isDraft: false }],
      onUpload: (written, store) => {
        if (raced) return;
        raced = true;
        store.index = { ...structuredClone(written), sequence: written.sequence + 1 };
      },
    });
    const out = await updateIndex(m.io, "client-plugin-giphy-v0.2.0", { now: NOW });
    expect(m.uploads).toHaveLength(1);
    expect(out.sequence).toBe(6);
  });

  test("gives up loudly after five lost races", async () => {
    const m = memoryIo({
      index: indexWith(4),
      packages: [pkg("giphy", "0.2.0")],
      releases: [{ tagName: "client-plugin-giphy-v0.2.0", isDraft: false }],
      onUpload: (written, store) => {
        store.index = { ...emptyIndex(), sequence: written.sequence };
      },
    });
    await expect(updateIndex(m.io, "client-plugin-giphy-v0.2.0", { now: NOW })).rejects.toThrow(/5 attempts/);
    expect(m.uploads).toHaveLength(5);
  });
});

// ---------------------------------------------------------------------------
// End to end: the CLI against a fake `gh` (releases are directories) and a
// real minisign key.

const FAKE_GH = `#!/usr/bin/env bun
import { cpSync, existsSync, mkdirSync, readdirSync, writeFileSync, appendFileSync } from "node:fs";
import { basename, join } from "node:path";
const store = process.env.FAKE_GH_STORE;
const args = process.argv.slice(2).filter((a, i, all) => a !== "--repo" && all[i - 1] !== "--repo");
appendFileSync(join(store, "calls.log"), args.join(" ") + "\\n");
const [group, cmd, ...rest] = args;
const rel = (tag) => join(store, "releases", tag);
const opt = (name) => { const out = []; rest.forEach((a, i) => { if (a === name) out.push(rest[i + 1]); }); return out; };
const notFound = () => { console.error("release not found"); process.exit(1); };
if (group !== "release") process.exit(2);
if (cmd === "view") {
  const dir = rel(rest[0]); if (!existsSync(dir)) notFound();
  console.log(JSON.stringify({ assets: readdirSync(dir).filter((f) => f !== ".meta").map((name) => ({ name })) }));
} else if (cmd === "download") {
  const dir = rel(rest[0]); if (!existsSync(dir)) notFound();
  const to = opt("-D")[0]; mkdirSync(to, { recursive: true });
  let n = 0;
  for (const p of opt("-p")) if (existsSync(join(dir, p))) { cpSync(join(dir, p), join(to, p)); n++; }
  if (n === 0) { console.error("no assets match the file pattern"); process.exit(1); }
} else if (cmd === "upload") {
  const dir = rel(rest[0]); if (!existsSync(dir)) notFound();
  for (const f of rest.slice(1).filter((a) => !a.startsWith("--"))) cpSync(f, join(dir, basename(f)));
} else if (cmd === "create") {
  mkdirSync(rel(rest[0]), { recursive: true });
  writeFileSync(join(rel(rest[0]), ".meta"), JSON.stringify(rest));
} else if (cmd === "list") {
  const dir = join(store, "releases");
  console.log(JSON.stringify(readdirSync(dir).map((tagName) => ({ tagName, isDraft: existsSync(join(dir, tagName, ".draft")) }))));
} else process.exit(2);
`;

describe("release:client-plugin-index CLI", () => {
  const minisign = Bun.which("minisign");
  if (!minisign) throw new Error("minisign is not installed; run `mise install` first");
  const dir = mkdtempSync(join(tmpdir(), "client-plugin-index-"));
  const bin = join(dir, "bin");
  mkdirSync(bin);
  writeFileSync(join(bin, "gh"), FAKE_GH);
  chmodSync(join(bin, "gh"), 0o755);
  const keys = join(dir, "keys");
  mkdirSync(keys);
  const keyPair = (name: string) => {
    const pub = join(keys, `${name}.pub`);
    const sec = join(keys, `${name}.sec`);
    expect(Bun.spawnSync([minisign, "-G", "-E", "-W", "-p", pub, "-s", sec, "-f"]).exitCode).toBe(0);
    return { pub: readFileSync(pub, "utf8").trim().split("\n").pop()!, sec: readFileSync(sec, "utf8"), secPath: sec };
  };
  const key = keyPair("index");
  const other = keyPair("other");

  /** Publishes a signed plugin release into a fresh fake store. */
  function publish(store: string, id: string, version: string, api = "0.2", signWith = key.secPath) {
    const tag = `client-plugin-${id}-v${version}`;
    const out = join(store, "releases", tag);
    mkdirSync(out, { recursive: true });
    const src = mkdtempSync(join(dir, "src-"));
    writeFileSync(join(src, "plugin.toml"), `id = "${id}"\nversion = "${version}"\napi = "${api}"\nmin_app = "0.0.8"\n`);
    const file = `${id}-${version}.parlaclientplugin`;
    expect(Bun.spawnSync(["tar", "-czf", join(out, file), "-C", src, "plugin.toml"]).exitCode).toBe(0);
    const t = `parla-client-plugin ${id} ${version} ${file}`;
    expect(Bun.spawnSync([minisign, "-S", "-s", signWith, "-m", join(out, file), "-x", join(out, `${file}.minisig`), "-t", t]).exitCode).toBe(0);
    return tag;
  }

  function cli(store: string, tag: string | string[], env: Record<string, string> = {}) {
    const p = Bun.spawnSync(["bun", join(root, "scripts/client-plugin-index.ts"), "--", ...(Array.isArray(tag) ? tag : [tag])], {
      cwd: root,
      env: {
        PATH: `${bin}:${process.env.PATH}`,
        HOME: process.env.HOME ?? "",
        FAKE_GH_STORE: store,
        PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY: key.sec,
        PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY: key.pub,
        PARLA_CLIENT_PLUGIN_INDEX_BACKOFF_MS: "1",
        ...env,
      },
      stdout: "pipe",
      stderr: "pipe",
    });
    return { code: p.exitCode, stdout: p.stdout.toString(), stderr: p.stderr.toString() };
  }

  function newStore() {
    const store = mkdtempSync(join(dir, "store-"));
    mkdirSync(join(store, "releases"));
    return store;
  }

  const indexDir = (store: string) => join(store, "releases", INDEX_TAG);
  const verify = (store: string, pub = key.pub) =>
    Bun.spawnSync([minisign, "-V", "-P", pub, "-m", join(indexDir(store), "index.json"), "-x", join(indexDir(store), "index.json.minisig")]);

  test("creates the index release, signs sequence 1 and records the package", () => {
    const store = newStore();
    const tag = publish(store, "giphy", "0.2.0");
    const r = cli(store, tag);
    expect(r.stderr).not.toContain(key.sec.split("\n")[1]);
    expect(r.code, r.stderr).toBe(0);
    const meta = JSON.parse(readFileSync(join(indexDir(store), ".meta"), "utf8"));
    expect(meta).toContain("--latest=false");
    const index = JSON.parse(readFileSync(join(indexDir(store), "index.json"), "utf8"));
    expect(index.sequence).toBe(1);
    const bytes = readFileSync(join(store, "releases", tag, "giphy-0.2.0.parlaclientplugin"));
    const entry = index.plugins.giphy[0];
    expect(entry).toMatchObject({ version: "0.2.0", tag, file: "giphy-0.2.0.parlaclientplugin", api: "0.2", min_app: "0.0.8", size: bytes.length });
    expect(entry.sha256).toBe(new Bun.CryptoHasher("sha256").update(bytes).digest("hex"));
    expect(entry.manifest).toContain('id = "giphy"');
    const v = verify(store);
    expect(v.exitCode).toBe(0);
    expect(v.stdout.toString()).toContain("Trusted comment: parla-client-plugin-index 1");
  });

  test("a second release bumps the sequence and reconciles a missed one", () => {
    const store = newStore();
    expect(cli(store, publish(store, "giphy", "0.2.0")).code).toBe(0);
    publish(store, "klipy", "0.1.0");
    const r = cli(store, publish(store, "giphy", "0.3.0"));
    expect(r.code, r.stderr).toBe(0);
    const index = JSON.parse(readFileSync(join(indexDir(store), "index.json"), "utf8"));
    expect(index.sequence).toBe(2);
    expect(index.plugins.giphy.map((e: any) => e.version)).toEqual(["0.3.0", "0.2.0"]);
    expect(index.plugins.klipy.map((e: any) => e.version)).toEqual(["0.1.0"]);
  });

  test("refuses an existing index whose signature does not verify", () => {
    const store = newStore();
    expect(cli(store, publish(store, "giphy", "0.2.0")).code).toBe(0);
    const before = readFileSync(join(indexDir(store), "index.json"), "utf8");
    const r = cli(store, publish(store, "giphy", "0.3.0"), { PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY: other.pub });
    expect(r.code).not.toBe(0);
    expect(r.stderr).toMatch(/signature/i);
    expect(readFileSync(join(indexDir(store), "index.json"), "utf8")).toBe(before);
  });

  test("refuses a released package whose signature does not verify", () => {
    const store = newStore();
    const r = cli(store, publish(store, "giphy", "0.2.0", "0.2", other.secPath));
    expect(r.code).not.toBe(0);
    expect(existsSync(indexDir(store))).toBe(false);
  });

  test("fails without the secret key and leaves no key file behind", () => {
    const store = newStore();
    const tmp = mkdtempSync(join(dir, "tmp-"));
    const r = cli(store, publish(store, "giphy", "0.2.0"), { PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY: "", TMPDIR: tmp });
    expect(r.code).not.toBe(0);
    expect(r.stderr).toContain("PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY");
    expect(readdirSync(tmp)).toEqual([]);
  });

  test("reads the secret key from a file and deletes its own temp files", () => {
    const store = newStore();
    const tmp = mkdtempSync(join(dir, "tmp-"));
    const r = cli(store, publish(store, "giphy", "0.2.0"), {
      PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY: "",
      PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY_FILE: key.secPath,
      TMPDIR: tmp,
    });
    expect(r.code, r.stderr).toBe(0);
    expect(verify(store).exitCode).toBe(0);
    expect(readdirSync(tmp)).toEqual([]);
  });

  test("resign, block and unblock re-sign the index through the CLI", () => {
    const store = newStore();
    expect(cli(store, publish(store, "giphy", "0.2.0")).code).toBe(0);
    const read = () => JSON.parse(readFileSync(join(indexDir(store), "index.json"), "utf8"));
    expect(cli(store, ["resign"]).code).toBe(0);
    expect(read().sequence).toBe(2);
    expect(Date.parse(read().expires) - Date.parse(read().generated_at)).toBe(EXPIRES_DAYS * 86_400_000);
    expect(verify(store).stdout.toString()).toContain("Trusted comment: parla-client-plugin-index 2");
    const b = cli(store, ["block", "giphy", "--version", "0.2.0", "--reason", "bad", "--advisory", "https://example.com/a", "--malicious"]);
    expect(b.code, b.stderr).toBe(0);
    expect(read().blocked).toEqual([{ id: "giphy", version: "0.2.0", reason: "bad", advisory: "https://example.com/a", malicious: true }]);
    expect(read().sequence).toBe(3);
    expect(cli(store, ["unblock", "giphy", "--version", "0.2.0"]).code).toBe(0);
    expect(read().blocked).toEqual([]);
    expect(read().sequence).toBe(4);
    expect(verify(store).exitCode).toBe(0);
  });

  test("a bad block never reaches the network or the key", () => {
    const store = newStore();
    const r = cli(store, ["block", "giphy", "--reason", ""], { PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY: "" });
    expect(r.code).toBe(2);
    expect(r.stderr).toContain("reason");
  });

  test("resign, block and unblock refuse without a public key, before using the secret", () => {
    const store = newStore();
    expect(cli(store, publish(store, "giphy", "0.2.0")).code).toBe(0);
    const before = readFileSync(join(indexDir(store), "index.json"), "utf8");
    for (const args of [["resign"], ["block", "giphy", "--reason", "r"], ["unblock", "giphy"]]) {
      const tmp = mkdtempSync(join(dir, "tmp-"));
      const r = cli(store, args, { PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY: "", TMPDIR: tmp });
      expect(r.code).toBe(1);
      expect(r.stderr).toContain("PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY");
      expect(readdirSync(tmp)).toEqual([]);
    }
    expect(readFileSync(join(indexDir(store), "index.json"), "utf8")).toBe(before);
  });

  test("resign refuses when there is no index", () => {
    const store = newStore();
    const r = cli(store, ["resign"]);
    expect(r.code).toBe(1);
    expect(r.stderr).toContain("no client-plugins-index index");
  });
});

const DAY = 86_400_000;
const T0 = "2026-12-04T00:00:00.000Z";
const T1 = "2026-12-11T00:00:00.000Z";

describe("expiry, re-sign and block list", () => {
  test("every update sets generated_at and expires 30 days later", async () => {
    const m = memoryIo({ packages: [pkg("giphy", "0.2.0")] });
    const out = await updateIndex(m.io, "client-plugin-giphy-v0.2.0", { now: NOW });
    expect(EXPIRES_DAYS).toBe(30);
    expect(out.generated_at).toBe(T0);
    expect(Date.parse(out.expires) - Date.parse(T0)).toBe(30 * DAY);
  });

  test("an old index without expires parses and gets one on the next write", async () => {
    const old = JSON.stringify({ schema: 1, sequence: 3, generated_at: T0, plugins: {}, blocked: [] });
    const parsed = parseIndex(old);
    expect(parsed.expires).toBe("");
    const m = memoryIo({ index: parsed });
    const out = await resignIndex(m.io, { now: () => T1 });
    expect(out.expires).not.toBe("");
  });

  test("resign changes only sequence, generated_at and expires", async () => {
    const start = { ...indexWith(7, pkg("giphy", "0.2.0")), generated_at: T0, expires: "2027-01-03T00:00:00.000Z" };
    const m = memoryIo({ index: start });
    const out = await resignIndex(m.io, { now: () => T1 });
    expect(out.sequence).toBe(8);
    expect(out.generated_at).toBe(T1);
    expect(Date.parse(out.expires) - Date.parse(T1)).toBe(30 * DAY);
    expect({ ...out, sequence: 0, generated_at: "", expires: "" }).toEqual({ ...start, sequence: 0, generated_at: "", expires: "" });
    expect(m.uploads).toHaveLength(1);
  });

  test("resign needs an existing index", async () => {
    await expect(resignIndex(memoryIo({}).io)).rejects.toThrow(/no client-plugins-index index/);
  });

  test("block adds, replaces the same id and version, and keeps others", () => {
    let i = blockEntry(emptyIndex(), { id: "giphy", version: "0.2.0", reason: "one" });
    i = blockEntry(i, { id: "giphy", reason: "all" });
    i = blockEntry(i, { id: "giphy", version: "0.2.0", reason: "two", advisory: "https://example.com/x", malicious: true });
    expect(i.blocked).toEqual([
      { id: "giphy", reason: "all" },
      { id: "giphy", version: "0.2.0", reason: "two", advisory: "https://example.com/x", malicious: true },
    ]);
  });

  test("unblock removes the matching entry only", () => {
    let i = blockEntry(emptyIndex(), { id: "giphy", version: "0.2.0", reason: "a" });
    i = blockEntry(i, { id: "giphy", reason: "b" });
    expect(unblockEntry(i, "giphy", "0.2.0").blocked).toEqual([{ id: "giphy", reason: "b" }]);
    expect(unblockEntry(i, "giphy").blocked).toEqual([{ id: "giphy", version: "0.2.0", reason: "a" }]);
    expect(() => unblockEntry(i, "klipy")).toThrow(/no block/);
  });

  test("validation errors", () => {
    const b = (x: object) => () => blockEntry(emptyIndex(), { id: "giphy", reason: "r", ...x });
    expect(b({ reason: "" })).toThrow(/reason/);
    expect(b({ reason: "  " })).toThrow(/reason/);
    expect(b({ id: "Bad Id" })).toThrow(/plugin id/);
    expect(b({ version: "1.x" })).toThrow(/version/);
    expect(b({ advisory: "http://example.com/a" })).toThrow(/https/);
    expect(b({ advisory: "not a url" })).toThrow(/URL/);
    expect(() => unblockEntry(emptyIndex(), "x y")).toThrow(/plugin id/);
  });

  test("block and unblock write through the store with a new sequence", async () => {
    const m = memoryIo({ index: indexWith(2, pkg("giphy", "0.2.0")) });
    const a = await blockInIndex(m.io, { id: "giphy", version: "0.2.0", reason: "bad" }, { now: () => T1 });
    expect(a.sequence).toBe(3);
    expect(a.blocked).toHaveLength(1);
    const b = await unblockInIndex(m.io, "giphy", "0.2.0", { now: () => T1 });
    expect(b.sequence).toBe(4);
    expect(b.blocked).toEqual([]);
  });

  test("a racing writer makes the block retry from the fetch", async () => {
    let raced = false;
    const m = memoryIo({
      index: indexWith(2, pkg("giphy", "0.2.0")),
      onUpload: (written, store) => {
        if (raced) return;
        raced = true;
        store.index = { ...written, sequence: written.sequence + 1, blocked: [] };
      },
    });
    const out = await blockInIndex(m.io, { id: "giphy", reason: "bad" }, { now: () => T1, attempts: 3 });
    expect(out.sequence).toBe(5);
    expect(out.blocked).toHaveLength(1);
  });

  test("block versions follow Rust semver", () => {
    const b = (version: string) => () => blockEntry(emptyIndex(), { id: "giphy", reason: "r", version });
    expect(b("01.2.3")).toThrow(/version/);
    expect(b("1.2.3+b")).toThrow(/version/);
    expect(b("1.2.3-beta.01")).toThrow(/version/);
    expect(b("1.2.3-beta.1")).not.toThrow();
    expect(() => unblockEntry(emptyIndex(), "giphy", "1.02.3")).toThrow(/version/);
  });

  test("parseIndex keeps unknown keys and drops malformed blocked elements", () => {
    const text = JSON.stringify({
      schema: 1,
      sequence: 1,
      plugins: {},
      future: { a: 1 },
      blocked: [null, 3, "x", [], {}, { id: "" }, { id: 4 }, { id: "ok", reason: "r" }, { id: "v", version: 2 }],
    });
    const i = parseIndex(text);
    expect(i.blocked).toEqual([{ id: "ok", reason: "r" }]);
    expect(i.future).toEqual({ a: 1 });
    expect(() => blockEntry(i, { id: "ok", reason: "r2" })).not.toThrow();
  });

  test("a rewrite keeps unknown keys and read-back compares the timestamps", async () => {
    const m = memoryIo({ index: { ...indexWith(1, pkg("giphy", "0.2.0")), future: 7 } });
    const out = await resignIndex(m.io, { now: () => T1 });
    expect(out.future).toBe(7);
    let hit = false;
    const racy = memoryIo({
      index: indexWith(1, pkg("giphy", "0.2.0")),
      onUpload: (w, store) => {
        if (hit) return;
        hit = true;
        store.index = { ...w, generated_at: "2026-12-12T00:00:00.000Z" };
      },
    });
    await resignIndex(racy.io, { now: () => T1, attempts: 3 });
    expect(racy.uploads).toHaveLength(2);
  });

  test("parses the command line", () => {
    expect(parseCommand(["--", "resign"])).toEqual({ kind: "resign" });
    expect(parseCommand(["client-plugin-giphy-v0.2.0"])).toEqual({ kind: "update", tag: "client-plugin-giphy-v0.2.0" });
    expect(parseCommand(["block", "giphy", "--version", "0.2.0", "--reason", "r", "--malicious"])).toEqual({
      kind: "block",
      input: { id: "giphy", version: "0.2.0", reason: "r", advisory: undefined, malicious: true },
    });
    expect(parseCommand(["unblock", "giphy"])).toEqual({ kind: "unblock", id: "giphy", version: undefined });
    expect(() => parseCommand(["block"])).toThrow();
    expect(() => parseCommand(["block", "a", "--nope"])).toThrow(/unknown option/);
    expect(() => parseCommand(["unblock", "a", "--reason", "x"])).toThrow();
  });
});
