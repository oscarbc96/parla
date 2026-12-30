/**
 * The beta channel's helpers (.github/workflows/beta.yml, CONTRIBUTING.md "Releases").
 * One beta per release-please component (release-please-config.json), each cut
 * only when its own build inputs changed since its last beta. ios is the one
 * exception to the tag: its betas are TestFlight uploads (ios-beta.yml), with no
 * tag or GitHub prerelease, so only `changed` knows it.
 *
 *   bun scripts/release-beta.ts plan --component <c> [--pr-title <t>]   print version= and tag= for the next beta
 *   bun scripts/release-beta.ts version --component <c> <x.y.z-beta.n>  rewrite the component's version files, print their paths
 *   bun scripts/release-beta.ts changed --sha <sha> [--before <sha>] [--component <c>]
 *                                                       print the components whose build inputs changed, one per line
 *   bun scripts/release-beta.ts prune --component <c> --releases <json> [--tags <file>] [--keep 10] [--current <tag>] [--runs <json>]
 *                                                       print the beta tags to delete, one per line
 *   bun scripts/release-beta.ts notes --component <c> [--sha <sha>]     print the release notes for the next beta
 *
 * What counts as a build input (`belongsTo`): desktop, android and ios have an
 * allowlist (their crates, assets, manifests, release or mobile tasks, and in
 * mise.toml only the [tools] entries their build uses); every other component
 * is its path minus its release-please exclude-paths. For all of them tests,
 * benches, visual baselines, `*.test.ts`, Markdown and licences never count, so
 * tooling, CI config, docs and test-only changes cut no beta.
 *
 * Beta tags are `<component>-v<X.Y.Z>-beta.<N>`, X.Y.Z being the version
 * release-please is about to cut (its open release PR, titled
 * `chore(main): release <component> X.Y.Z`) or the manifest version plus a
 * patch bump.
 */
import { readFileSync, writeFileSync } from "node:fs";
import { arg, git, repoRoot } from "./lib";

const esc = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
/** `<component>-v<X.Y.Z>-beta.<N>`, groups 1 to 4. */
export const betaRegex = (component: string) => new RegExp(`^${esc(component)}-v(\\d+)\\.(\\d+)\\.(\\d+)-beta\\.(\\d+)$`);
const stableRegex = (component: string) => new RegExp(`^${esc(component)}-v(\\d+)\\.(\\d+)\\.(\\d+)$`);
const prTitleRegex = (component: string) => new RegExp(`^chore(?:\\([^)]*\\))?: release ${esc(component)} (\\d+)\\.(\\d+)\\.(\\d+)$`);
export const BETA_TAG = betaRegex("desktop");

type Triple = [number, number, number];
const cmp = (a: number[], b: number[]) => {
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    const d = (a[i] ?? 0) - (b[i] ?? 0);
    if (d !== 0) return d;
  }
  return 0;
};
const triple = (v: string): Triple => v.split(".").map(Number) as Triple;

// ---------------------------------------------------------------------------
// Components, read from release-please-config.json

export interface ExtraFile {
  type: string;
  path: string;
  jsonpath?: string;
}
export interface Component {
  name: string;
  /** The package path, also the key in .release-please-manifest.json. */
  path: string;
  excludes: string[];
  versionFile?: string;
  extraFiles: ExtraFile[];
}

/**
 * Components whose beta is not a tag: iOS betas are TestFlight uploads only (ios-beta.yml).
 * An XCFramework or IPA attached to a GitHub release is not installable, so there is no
 * tag, prerelease or notes for them.
 */
const UNTAGGED = new Set(["ios"]);

function toComponent(path: string, pkg: any): Component {
  return {
    name: pkg.component,
    path,
    excludes: pkg["exclude-paths"] ?? [],
    versionFile: pkg["version-file"],
    extraFiles: pkg["extra-files"] ?? [],
  };
}

/** Every component that gets a beta, in config order (ios included: see UNTAGGED). */
export function betaComponents(config: any): Component[] {
  return Object.entries<any>(config.packages).map(([path, pkg]) => toComponent(path, pkg));
}

export function getComponent(config: any, name: string): Component {
  const c = betaComponents(config).find((x) => x.name === name);
  if (!c) throw new Error(`unknown component ${name}`);
  return c;
}

/** A component with a beta tag (plan, version, notes, prune): everything but ios. */
export function getTaggedComponent(config: any, name: string): Component {
  if (UNTAGGED.has(name)) throw new Error(`component ${name} has no beta tag: its betas are TestFlight uploads only (ios-beta.yml), no tag or GitHub prerelease`);
  return getComponent(config, name);
}

/** X.Y.Z of the next beta: the open release PR's version of this component, else the manifest version plus a patch bump. */
export function nextBase(manifestVersion: string, releasePrTitle?: string, component = "desktop"): string {
  const current = triple(manifestVersion);
  const bumped: Triple = [current[0], current[1], current[2] + 1];
  const m = (releasePrTitle ?? "").trim().match(prTitleRegex(component));
  if (m) {
    const fromPr: Triple = [Number(m[1]), Number(m[2]), Number(m[3])];
    if (cmp(fromPr, current) > 0) return fromPr.join(".");
  }
  return bumped.join(".");
}

/** `<component>-v<base>-beta.<N>`, N one above the highest existing for that base (malformed tags ignored). */
export function nextBeta(base: string, existingTags: string[], component = "desktop"): string {
  const re = betaRegex(component);
  let max = 0;
  for (const t of existingTags) {
    const m = t.match(re);
    if (m && `${m[1]}.${m[2]}.${m[3]}` === base) max = Math.max(max, Number(m[4]));
  }
  return `${component}-v${base}-beta.${max + 1}`;
}

// ---------------------------------------------------------------------------
// Version rewrite

export interface VersionFile {
  path: string;
  kind: "text" | "toml";
  jsonpath?: string;
}

/** The files release-please updates for a component, repo-relative: its version-file, then each extra-file. */
export function versionFiles(c: Component): VersionFile[] {
  const rel = (p: string) => (p.startsWith("/") ? p.slice(1) : c.path === "." ? p : `${c.path}/${p}`);
  const out: VersionFile[] = [];
  if (c.versionFile) out.push({ path: rel(c.versionFile), kind: "text" });
  for (const f of c.extraFiles) {
    if (f.type !== "toml") throw new Error(`${c.name}: extra-file type ${f.type} is not supported`);
    out.push({ path: rel(f.path), kind: "toml", jsonpath: f.jsonpath });
  }
  return out;
}

/** Sets `version = "..."` in `[section]` (null: the top level, before any table). */
function setTomlKey(toml: string, section: string | null, version: string): string {
  const lines = toml.split("\n");
  let inSection = section === null;
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i]!;
    if (/^\[.*\]\s*$/.test(line)) {
      inSection = section !== null && line.trim() === `[${section}]`;
      if (section === null) break;
    } else if (inSection && /^version\s*=\s*"[^"]*"/.test(line)) {
      lines[i] = line.replace(/^(version\s*=\s*)"[^"]*"/, `$1"${version}"`);
      return lines.join("\n");
    }
  }
  throw new Error(`no ${section ? `[${section}]` : "top-level"} version in the toml file`);
}

type LockCond = (p: { name: string; version: string; source: boolean }) => boolean;

/** The conditions of `$.package[?(<a> && <b>)].version` that release-please configs here use. */
function parseLockFilter(jsonpath: string): LockCond {
  const m = jsonpath.match(/^\$\.package\[\?\((.*)\)\]\.version$/);
  if (!m) throw new Error(`unsupported jsonpath ${jsonpath}`);
  const conds = m[1]!.split("&&").map((raw) => {
    const c = raw.trim();
    if (c === "!@.source") return ((p) => !p.source) as LockCond;
    const q = c.match(/^@\.(version|name)\.value (==|!=) '([^']*)'$/);
    if (!q) throw new Error(`unsupported jsonpath condition ${c} in ${jsonpath}`);
    const [, field, op, value] = q as unknown as [string, "version" | "name", string, string];
    return ((p) => (op === "==" ? p[field] === value : p[field] !== value)) as LockCond;
  });
  return (p) => conds.every((f) => f(p));
}

/** Sets the version of every `[[package]]` of a Cargo.lock the filter selects; throws when none matches. */
function setLockVersions(lock: string, match: LockCond, version: string): string {
  const ll = lock.split("\n");
  let hits = 0;
  const flush = (start: number, end: number) => {
    let name = "";
    let vi = -1;
    let ver = "";
    let source = false;
    for (let i = start; i < end; i++) {
      const l = ll[i]!;
      let m: RegExpMatchArray | null;
      if ((m = l.match(/^name = "(.*)"$/))) name = m[1]!;
      else if ((m = l.match(/^version = "(.*)"$/))) {
        vi = i;
        ver = m[1]!;
      } else if (l.startsWith("source = ")) source = true;
    }
    if (vi >= 0 && match({ name, version: ver, source })) {
      ll[vi] = `version = "${version}"`;
      hits++;
    }
  };
  let start = -1;
  for (let i = 0; i < ll.length; i++) {
    if (ll[i] === "[[package]]") {
      if (start >= 0) flush(start, i);
      start = i;
    }
  }
  if (start >= 0) flush(start, ll.length);
  if (hits === 0) throw new Error("no [[package]] in the lock file matches the jsonpath filter");
  return ll.join("\n");
}

/** The new text of one version file. Unknown jsonpath shapes throw. */
export function rewriteFile(f: VersionFile, text: string, version: string): string {
  if (f.kind === "text") return version + (text.endsWith("\n") ? "\n" : "");
  const jp = f.jsonpath ?? "";
  switch (jp) {
    case "$.workspace.package.version":
      return setTomlKey(text, "workspace.package", version);
    case "$.package.version":
      return setTomlKey(text, "package", version);
    case "$.version":
      return setTomlKey(text, null, version);
  }
  if (jp.startsWith("$.package[?(")) return setLockVersions(text, parseLockFilter(jp), version);
  throw new Error(`unsupported jsonpath ${jp} for ${f.path}`);
}

/**
 * The desktop's workspace version in Cargo.toml and every source-less
 * `[[package]]` in Cargo.lock whose version is not 0.0.0, except gpui-fast,
 * gpui-fast-web and gpui-fast-macos (release-please-config.json for "."). Everything else is byte-identical.
 */
export function setVersion(cargoToml: string, cargoLock: string, version: string): { cargoToml: string; cargoLock: string } {
  const filter = "$.package[?(!@.source && @.version.value != '0.0.0' && @.name.value != 'gpui-fast' && @.name.value != 'gpui-fast-web' && @.name.value != 'gpui-fast-macos')].version";
  return {
    cargoToml: rewriteFile({ path: "Cargo.toml", kind: "toml", jsonpath: "$.workspace.package.version" }, cargoToml, version),
    cargoLock: rewriteFile({ path: "Cargo.lock", kind: "toml", jsonpath: filter }, cargoLock, version),
  };
}

// ---------------------------------------------------------------------------
// Which components a push changed

/**
 * The local crates the `parla` binary links through [dependencies] and
 * [build-dependencies] (never dev-dependencies), plus the patched gpui crates.
 * Reviewed list: scripts/release-beta.test.ts derives it from the manifests and
 * fails when a newly linked crate is missing.
 */
export const DESKTOP_CRATES = [
  "apps/desktop",
  "apps/web/a11y_dom",
  "crates/core/ai",
  "crates/core/call_crypto",
  "crates/core/domain",
  "crates/core/effects",
  "crates/core/i18n",
  "crates/core/protocol",
  "crates/core/redact",
  "crates/core/settings",
  "crates/core/sign_in",
  "crates/core/store",
  "crates/core/store_sqlite",
  "crates/core/theme_file",
  "crates/core/write_confirm",
  "crates/desktop/app_core",
  "crates/desktop/call_dock",
  "crates/desktop/calls",
  "crates/desktop/chime_signal",
  "crates/desktop/components",
  "crates/desktop/mcp",
  "crates/desktop/media",
  "crates/desktop/plugin_runtime",
  "crates/desktop/settings_window",
  "crates/desktop/sign_in_api",
  "crates/desktop/sounds",
  "crates/desktop/themes",
  "crates/desktop/vaapi",
  "crates/desktop/web_view",
  "crates/plugins/client_plugin_host",
  "crates/plugins/client_plugin_view",
  "crates/plugins/parla_client_plugin_api",
  "crates/providers/native/call_member",
  "crates/providers/native/provider",
  "crates/providers/slack/api",
  "crates/providers/slack/auth",
  "crates/providers/slack/markup",
  "crates/providers/slack/provider",
  "crates/providers/slack/realtime",
  "crates/providers/slack/redact",
  "third_party/gpui-base/gpui-base",
  "third_party/gpui/gpui-fast",
  "third_party/gpui/gpui-fast-macos",
  "third_party/gpui/gpui-fast-web",
  "third_party/notify/notify",
];

/** The crates the android and ios builds link: the ffi crate and what it depends on (derived like DESKTOP_CRATES). */
export const FFI_CRATES = [
  "crates/mobile/ffi",
  "crates/core/settings",
  "crates/core/i18n",
  "crates/core/call_crypto",
  "crates/core/domain",
  "crates/core/effects",
  "crates/core/protocol",
  "crates/core/redact",
  "crates/core/sign_in",
  "crates/core/store",
  "crates/core/theme_file",
  "crates/desktop/web_view",
  "crates/providers/native/call_member",
  "crates/providers/native/provider",
  "crates/providers/slack/api",
  "crates/providers/slack/auth",
  "crates/providers/slack/markup",
  "crates/providers/slack/provider",
  "crates/providers/slack/realtime",
  "crates/providers/slack/redact",
  "third_party/gpui/gpui-fast",
  "third_party/notify/notify",
];

interface Inputs {
  /** Prefixes (a file or directory); a trailing `*` matches any path starting with the text before it. */
  paths: string[];
  /** The [tools] entries of mise.toml whose change counts. */
  tools: string[];
}

const INPUTS: Record<string, Inputs> = {
  desktop: {
    paths: [...DESKTOP_CRATES, "assets", "i18n/locales.toml", "Cargo.toml", "Cargo.lock", "about.toml", "about.hbs", "NOTICE", "mise-tasks/release"],
    tools: ["rust", "cargo:cargo-packager", "github:EmbarkStudios/cargo-about", "github:CycloneDX/cyclonedx-rust-cargo", "aqua:Kitware/CMake"],
  },
  android: {
    paths: ["apps/android", ...FFI_CRATES, "assets/settings", "i18n/locales.toml", "Cargo.toml", "Cargo.lock", "mise-tasks/mobile/android*"],
    tools: ["rust", "java", "android-sdk", "aqua:gradle/gradle"],
  },
  ios: {
    paths: ["apps/ios", ...FFI_CRATES, "assets/settings", "i18n/locales.toml", "Cargo.toml", "Cargo.lock", "mise-tasks/mobile/ios*"],
    tools: ["rust", "aqua:yonaskolb/XcodeGen"],
  },
};

/** The [tools] keys of mise.toml whose value differs between the two texts (added, removed or edited), sorted. */
export function changedTools(beforeToml: string, afterToml: string): string[] {
  const tools = (t: string) => ((Bun.TOML.parse(t) as any).tools ?? {}) as Record<string, unknown>;
  const a = tools(beforeToml);
  const b = tools(afterToml);
  return [...new Set([...Object.keys(a), ...Object.keys(b)])].filter((k) => JSON.stringify(a[k]) !== JSON.stringify(b[k])).sort();
}

/**
 * The files changed in `base..sha`, except those of release-please merge commits
 * (`chore(main): release <component> X.Y.Z`): a stable release's version bump must not
 * cut a beta of a component that did not otherwise change.
 */
export function changedFiles(cwd: string, base: string, sha: string): string[] {
  const marker = "\u0001";
  const out = git(["log", `--format=${marker}%s`, "--name-only", `${base}..${sha}`], { cwd });
  const files: string[] = [];
  let skip = false;
  for (const line of out.split("\n")) {
    if (line.startsWith(marker)) skip = /^chore(\([^)]*\))?: release /.test(line.slice(1));
    else if (line && !skip) files.push(line);
  }
  return files;
}

const under = (file: string, dir: string) => dir === "." || file === dir || file.startsWith(`${dir}/`);

const TEST_DIRS = new Set(["tests", "benches", "examples", "androidTest"]);
const NON_INPUT_FILES = ["crates/desktop/ui_testing", "apps/ios/bridge.sha256", "apps/android/bridge.sha256"];

/** Files no build reads, for every component: Markdown, licences, tests, benches, examples, test targets, visual baselines, generated stamps. */
function isNonInput(file: string): boolean {
  const parts = file.split("/");
  const base = parts[parts.length - 1]!;
  if (file.endsWith(".md") || base.startsWith("LICENSE") || base.endsWith(".test.ts")) return true;
  if (parts.slice(0, -1).some((s) => TEST_DIRS.has(s) || s.endsWith("Tests"))) return true;
  // Gradle's unit tests (`src/test`); a bare `test` dir elsewhere can be source (gpui-fast's platform/test).
  if (file.startsWith("apps/android/") && parts.some((s, i) => s === "test" && parts[i - 1] === "src")) return true;
  return NON_INPUT_FILES.some((d) => under(file, d));
}

const prefixMatch = (file: string, p: string) => (p.endsWith("*") ? file.startsWith(p.slice(0, -1)) : under(file, p));

/**
 * Whether a changed file can change the component's build. `mise.toml#<tool>` stands for a
 * change of that [tools] entry (the `changed` command expands mise.toml into these).
 * Desktop, android and ios match an allowlist of inputs; other components their path minus excludes.
 */
export function belongsTo(file: string, c: Component): boolean {
  if (isNonInput(file)) return false;
  const inputs = INPUTS[c.name];
  if (inputs) {
    if (file.startsWith("mise.toml#")) return inputs.tools.includes(file.slice("mise.toml#".length));
    return inputs.paths.some((p) => prefixMatch(file, p));
  }
  if (file.startsWith("mise.toml#")) return false;
  return under(file, c.path) && !c.excludes.some((d) => under(file, d));
}

/** The newest beta tag of the component by semver, or undefined. */
export function newestBeta(tags: string[], component: string): string | undefined {
  const re = betaRegex(component);
  const key = (t: string) => t.match(re)!.slice(1).map(Number);
  return tags
    .filter((t) => re.test(t))
    .sort((a, b) => cmp(key(a), key(b)))
    .pop();
}

export interface ReleaseRef {
  tag_name: string;
  created_at: string;
  draft: boolean;
  prerelease: boolean;
}

/**
 * The component's beta tags to delete: every beta (from the releases and from `tags`, the
 * orphans a failed run left without a release) except the newest `keep` by semver
 * and `current`, the tag just created, which is never pruned even if it sorts low.
 * Other components' tags are never listed.
 */
export function pruneList(releases: ReleaseRef[], keep = 10, tags: string[] = [], current?: string, component = "desktop"): string[] {
  const re = betaRegex(component);
  const betas = new Set<string>();
  for (const t of [...releases.map((r) => r.tag_name), ...tags]) if (re.test(t)) betas.add(t);
  const key = (t: string) => t.match(re)!.slice(1).map(Number);
  return [...betas]
    .sort((a, b) => cmp(key(b), key(a)))
    .slice(Math.max(0, keep))
    .filter((t) => t !== current);
}

export interface BuildRun {
  head_branch: string;
  status: string;
  conclusion: string | null;
}

/**
 * Draft betas of the component that will never publish: every build run of the tag
 * (from the component's own workflow) finished, none succeeded (a superseded pending
 * run ends cancelled). A draft with no run yet or a run still going is kept, and so is `current`.
 */
export function deadDrafts(releases: ReleaseRef[], runs: BuildRun[], current?: string, component = "desktop"): string[] {
  const re = betaRegex(component);
  return releases
    .filter((r) => r.draft && re.test(r.tag_name) && r.tag_name !== current)
    .map((r) => r.tag_name)
    .filter((tag) => {
      const mine = runs.filter((run) => run.head_branch === tag);
      return mine.length > 0 && mine.every((run) => run.status === "completed" && run.conclusion !== "success");
    });
}

/** The tag the next beta's notes start from: the component's newest beta, else its newest stable tag. */
export function previousTag(tags: string[], component = "desktop"): string | undefined {
  const re = stableRegex(component);
  const stable = tags
    .filter((t) => re.test(t))
    .sort((a, b) => cmp(a.match(re)!.slice(1).map(Number), b.match(re)!.slice(1).map(Number)))
    .pop();
  return newestBeta(tags, component) ?? stable;
}

export function notes(subjects: string[], since: string | undefined): string {
  const kept = subjects.filter((s) => s.trim() && !/^chore(\([^)]*\))?: (release |version )/.test(s) && !s.startsWith("chore(beta):"));
  const head = "Beta build of the latest `main`. It may be unstable; stable releases are on the latest release.";
  const range = since ? `Changes since ${since}:` : "Recent changes:";
  return [head, "", kept.length ? range : "No user-facing changes since the previous beta.", ...kept.map((s) => `- ${s}`), ""].join("\n");
}

/** Replaces mise.toml in `files` by one `mise.toml#<tool>` entry per [tools] entry that changed between base and sha. */
function withTools(root: string, base: string, sha: string, files: string[]): string[] {
  if (!files.includes("mise.toml")) return files;
  const at = (rev: string) => {
    const r = Bun.spawnSync(["git", "show", `${rev}:mise.toml`], { cwd: root, stdout: "pipe", stderr: "ignore" });
    return r.exitCode === 0 ? r.stdout.toString() : "";
  };
  return [...files.filter((f) => f !== "mise.toml"), ...changedTools(at(base), at(sha)).map((t) => `mise.toml#${t}`)];
}

function main(argv: string[]) {
  const [cmd, ...rest] = argv;
  const root = repoRoot();
  const config = JSON.parse(readFileSync(`${root}/release-please-config.json`, "utf8"));
  const need = (untagged = false) => {
    const name = arg(rest, "--component");
    if (!name) throw new Error(`usage: ${cmd} --component <c> ...`);
    return untagged ? getComponent(config, name) : getTaggedComponent(config, name);
  };
  const tags = (c: Component) => git(["tag", "--list", `${c.name}-v*`], { cwd: root }).split("\n").filter(Boolean);
  const ok = (args: string[]) => Bun.spawnSync(["git", ...args], { cwd: root, stdout: "ignore", stderr: "ignore" }).exitCode === 0;
  switch (cmd) {
    case "plan": {
      const c = need();
      const manifest = JSON.parse(readFileSync(`${root}/.release-please-manifest.json`, "utf8"));
      const base = nextBase(manifest[c.path], arg(rest, "--pr-title"), c.name);
      const tag = nextBeta(base, tags(c), c.name);
      console.log(`version=${tag.slice(c.name.length + 2)}`);
      console.log(`tag=${tag}`);
      return;
    }
    case "version": {
      const c = need();
      const v = rest.filter((a, i) => a !== "--" && a !== "--component" && rest[i - 1] !== "--component")[0];
      if (!v || !/^\d+\.\d+\.\d+-beta\.\d+$/.test(v)) throw new Error("usage: version --component <c> <x.y.z-beta.n>");
      for (const f of versionFiles(c)) {
        const before = readFileSync(`${root}/${f.path}`, "utf8");
        const after = rewriteFile(f, before, v);
        if (after === before) continue;
        writeFileSync(`${root}/${f.path}`, after);
        console.log(f.path);
      }
      return;
    }
    case "changed": {
      const sha = arg(rest, "--sha");
      if (!sha) throw new Error("usage: changed --sha <sha> [--before <sha>] [--component <c>]");
      const only = arg(rest, "--component");
      const before = arg(rest, "--before");
      for (const c of only ? [need(true)] : betaComponents(config)) {
        const beta = newestBeta(tags(c), c.name);
        let base: string;
        if (beta) {
          const subject = git(["log", "-1", "--format=%s", beta], { cwd: root }).trim();
          base = git(["rev-parse", subject.startsWith("chore(beta): version") ? `${beta}^` : `${beta}^{commit}`], { cwd: root }).trim();
          // A newer beta already covers this sha (a concurrent run cut it).
          if (base === sha || ok(["merge-base", "--is-ancestor", sha, base])) continue;
        } else if (before && !/^0+$/.test(before) && ok(["cat-file", "-e", `${before}^{commit}`])) {
          base = before;
        } else {
          base = `${sha}^`;
        }
        const files = withTools(root, base, sha, changedFiles(root, base, sha));
        if (files.some((f) => belongsTo(f, c))) console.log(c.name);
      }
      return;
    }
    case "prune": {
      const c = need();
      const file = arg(rest, "--releases");
      if (!file) throw new Error("usage: prune --component <c> --releases <json> [--tags <file>] [--keep 10] [--current <tag>] [--runs <json>]");
      const releases = JSON.parse(readFileSync(file, "utf8")) as ReleaseRef[];
      const tf = arg(rest, "--tags");
      const orphans = tf ? readFileSync(tf, "utf8").split("\n").filter(Boolean) : [];
      const rf = arg(rest, "--runs");
      const runs = rf ? (JSON.parse(readFileSync(rf, "utf8")) as BuildRun[]) : [];
      const current = arg(rest, "--current");
      const old = pruneList(releases, Number(arg(rest, "--keep") ?? 10), orphans, current, c.name);
      for (const t of new Set([...old, ...deadDrafts(releases, runs, current, c.name)])) console.log(t);
      return;
    }
    case "notes": {
      const c = need();
      const prev = previousTag(tags(c), c.name);
      const sha = arg(rest, "--sha") ?? "HEAD";
      const range = prev ? [`${prev}..${sha}`] : ["-n", "20", sha];
      const subjects = git(["log", "--no-merges", "--format=%s", ...range, "--", c.path, ...c.excludes.map((e) => `:(exclude)${e}`)], { cwd: root }).split("\n");
      process.stdout.write(notes(subjects, prev));
      return;
    }
    default:
      throw new Error("usage: release-beta.ts plan|version|changed|prune|notes");
  }
}

if (import.meta.main) {
  try {
    main(process.argv.slice(2));
  } catch (e) {
    console.error(String((e as Error).message ?? e));
    process.exit(1);
  }
}
