#!/usr/bin/env bun
/**
 * Decides what a change touches, so CI jobs and the pre-push hook run only
 * the checks that can be affected. One mapping serves both; it is tested by
 * scripts/changes.test.ts.
 *
 *   bun scripts/changes.ts --base <ref> [--head HEAD] [--head-ref <branch>] [--all | --all-unless-stamps] --github-output
 *   bun scripts/changes.ts --base origin/main --run     (pre-push)
 *
 * `--all` marks every part changed (CI uses it for manual dispatches).
 * `--all-unless-stamps` is for pushes to main: a pending main run can be
 * replaced by a newer one, so each main run does not depend on the diff. It
 * runs the lean set (MAIN: the jobs that save caches, since pull requests ran
 * the whole suite before the squash merge), except a push
 * whose diff is only the release input stamp files (scripts/stamp-files.ts),
 * which no job reads. ci.yml queues those pushes apart from real ones, so a
 * stamp run never replaces a pending real run.
 *
 * Outputs: rust, site, lean ("true" or "false"; lean skips the PR-only jobs),
 * version_only ("true" for a release-please PR that only bumps versions and
 * changelogs: CI then runs the Linux legs alone) and deps, the JSON list of deps
 * job legs whose inputs changed (`["rust","site"]`, or `[]`). Packaging is not here:
 * release-build.yml's pull_request path filter runs it. An empty or
 * unreadable diff, or a path nobody claims, runs the Rust checks (fail safe).
 */
import { appendFileSync } from "node:fs";
import { git as libGit } from "./lib";
import { STAMP_FILES } from "./stamp-files";

/** A leg of the CI `deps` job: cargo-deny, or the site's npm audit and licenses. */
export type DepsLeg = "rust" | "site";

export type Changes = {
  rust: boolean;
  site: boolean;
  deps: DepsLeg[];
  /** A push to main: run only the jobs that save caches (see MAIN). */
  lean?: boolean;
  /** A release PR that only bumps versions: skip the macOS and Windows legs. */
  versionOnly?: boolean;
};

export const ALL: Changes = { rust: true, site: true, deps: ["rust", "site"] };

/**
 * A push to main. Every change reached main through a pull request that ran
 * the whole suite, so main runs only what keeps its caches warm for the next
 * pull requests: the Rust `test` job per OS (the `rust` entries), `web-build`
 * (the shared web entry) and `site` (Turborepo and Bun downloads). lint, deps
 * (empty here), ui, web-check and web-test-browser skip on `lean`.
 */
export const MAIN: Changes = { rust: true, site: true, deps: [], lean: true };

const starts = (f: string, ...p: string[]) => p.some((x) => f.startsWith(x));
const isMarkdown = (f: string) => f.endsWith(".md");

/** Files whose content cannot change the Rust build or its tests. */
const NOT_RUST_EXACT = new Set([
  "hk.pkl",
  "release-please-config.json",
  ".release-please-manifest.json",
  "LICENSE",
  ".gitignore",
  ".gitattributes",
  "CODEOWNERS",
  "renovate.json",
]);
const isRust = (f: string) => {
  if (isMarkdown(f) || NOT_RUST_EXACT.has(f)) return false;
  // The native apps and their bridge have their own workflows and jobs.
  if (starts(f, "apps/ios/", "apps/android/", "crates/mobile/")) return false;
  // The server is its own workspace, checked by server.yml.
  if (starts(f, "apps/server/", "crates/server/")) return false;
  if (starts(f, "site/", "docs/", ".agents/", ".claude/")) return false;
  if (starts(f, "scripts/web/")) return true;
  if (starts(f, "scripts/")) return f.endsWith(".sh") || f.endsWith(".swift");
  if (starts(f, ".github/actions/")) return true;
  if (starts(f, ".github/")) return f === ".github/workflows/ci.yml";
  return true;
};

const isSite = (f: string) =>
  starts(f, "site/", "scripts/", ".github/", "mise-tasks/", "release-please") ||
  f === ".release-please-manifest.json" ||
  f === "mise.toml" ||
  f === "hk.pkl" ||
  f === "renovate.json" ||
  /^(crates|apps)\/.*\/i18n\//.test(f) ||
  starts(f, "i18n/");

// deny.toml holds the license allowlist both legs check.
const isRustDeps = (f: string) =>
  /(^|\/)(Cargo\.toml|Cargo\.lock)$/.test(f) || f === "deny.toml" || f === "scripts/vendor-gpui.ts" || starts(f, "third_party/");
const SITE_DEPS = new Set([
  "site/bun.lock",
  "site/package.json",
  "site/license-exceptions.json",
  "scripts/site-licenses.ts",
  "deny.toml",
]);

/**
 * `[tools]` entries whose version bump cannot change the Rust build or tests:
 * linters that only the lint job and the git hooks run. Left out on purpose
 * (a Rust job, `mise run test`/`build`, packaging or the mobile builds may
 * use them): rust, bun, hk and pkl (hooks run tasks), nextest, cargo-deny,
 * cargo-binstall, cargo:*, cyclonedx, cargo-about, cmake (libopus), minisign,
 * java, android-sdk, XcodeGen, gradle, ripgrep and jq (scripts call them).
 */
const NON_RUST_TOOLS = new Set([
  "npm:renovate", // only lint:renovate validates renovate.json
  "aqua:rhysd/actionlint", // workflow linter
  "aqua:zizmorcore/zizmor", // workflow security linter
  "aqua:koalaman/shellcheck", // shell linter
  "aqua:tamasfe/taplo", // TOML formatter and linter
  "aqua:gitleaks/gitleaks", // secret scan
]);

/**
 * True when every added or removed line of a `git diff -U0 -- mise.toml` is
 * a `[tools]` entry of NON_RUST_TOOLS. Anything else (other keys, tasks, env,
 * a tool off the list, no lines at all) is false: fail safe.
 */
export function miseDiffIsNonRustTools(diff: string[]): boolean {
  const changed = diff.filter((l) => /^[+-]/.test(l) && !/^(\+\+\+|---)/.test(l));
  if (changed.length === 0) return false;
  return changed.every((l) => {
    const m = /^[+-]\s*(?:"([^"]+)"|([A-Za-z0-9_:./-]+))\s*=/.exec(l);
    const tool = m?.[1] ?? m?.[2];
    return tool !== undefined && NON_RUST_TOOLS.has(tool);
  });
}

/** `miseDiff`: the changed lines of mise.toml, when known; it lets a bump of a non-Rust tool skip the Rust jobs. */
export function classify(files: string[], miseDiff?: string[] | null): Changes {
  if (files.length === 0) return { ...ALL };
  const miseSkipsRust = !!miseDiff && miseDiffIsNonRustTools(miseDiff);
  let rust = false;
  let site = false;
  let rustDeps = false;
  let siteDeps = false;
  for (const f of files) {
    if (isRust(f) && !(f === "mise.toml" && miseSkipsRust)) rust = true;
    if (isSite(f)) site = true;
    if (isRustDeps(f)) rustDeps = true;
    if (SITE_DEPS.has(f)) siteDeps = true;
  }
  const deps: DepsLeg[] = [];
  if (rustDeps) deps.push("rust");
  if (siteDeps) deps.push("site");
  return { rust, site, deps };
}

/** `key=value` lines for $GITHUB_OUTPUT; deps is JSON, read by the deps job's matrix. */
export function githubOutput(c: Changes): string[] {
  return [`rust=${c.rust}`, `site=${c.site}`, `deps=${JSON.stringify(c.deps)}`, `lean=${c.lean === true}`, `version_only=${c.versionOnly === true}`];
}

/** Files release-please writes whose content no job builds from differently per OS. */
const isReleaseNote = (f: string) => /(^|\/)(CHANGELOG\.md|version\.txt)$/.test(f) || f === ".release-please-manifest.json";
const isVersionManifest = (f: string) => /(^|\/)(Cargo\.toml|Cargo\.lock|plugin\.toml)$/.test(f);

/**
 * True for a release-please PR (by branch) whose diff is only changelogs,
 * version files and `version = "X.Y.Z"` lines in manifests and lock files.
 * `diff`: the changed lines of those manifests. Anything unknown is false.
 */
export function isVersionOnlyRelease(headRef: string, files: string[] | null, diff: string[] | null): boolean {
  if (!headRef.startsWith("release-please--") || !files || files.length === 0) return false;
  if (!files.every((f) => isReleaseNote(f) || isVersionManifest(f))) return false;
  if (!files.some(isVersionManifest)) return true;
  const changed = (diff ?? []).filter((l) => /^[+-]/.test(l) && !/^(\+\+\+|---)/.test(l));
  return changed.length > 0 && changed.every((l) => /^[+-]version = "\d+\.\d+\.\d+"$/.test(l));
}

/** The mise tasks a push must run for these changes, in order. */
export function prePushTasks(c: Changes, files: string[]): string[] {
  const tasks: string[] = [];
  if (c.rust) tasks.push("test");
  if (c.site && files.some((f) => starts(f, "site/"))) tasks.push("site:verify");
  if (files.some((f) => starts(f, "scripts/", "mise-tasks/", "third_party/") || /^apps\/web\/call\/patches\//.test(f)))
    tasks.push("test:repo");
  return tasks;
}

function git(args: string[]): string | null {
  try {
    return libGit(args);
  } catch {
    return null;
  }
}

/** What CI runs: `--all` or an unreadable diff runs everything; `allUnlessStamps` (a push to main) runs the lean main set (MAIN) unless the diff is only stamp files, which runs nothing; otherwise the diff decides. */
export function decide(files: string[] | null, all: boolean, allUnlessStamps = false, miseDiff?: string[] | null): Changes {
  if (all) return { ...ALL };
  if (allUnlessStamps) {
    const stamps = new Set(STAMP_FILES);
    return files && files.length > 0 && files.every((f) => stamps.has(f)) ? { rust: false, site: false, deps: [] } : { ...MAIN };
  }
  if (!files) return { ...ALL };
  return classify(files, miseDiff);
}

/** The changed lines of `paths` between base and head, or null when unreadable. */
export function diffLines(base: string, head: string, paths: string[]): string[] | null {
  const out = git(["diff", "-U0", `${base}...${head}`, "--", ...paths]) ?? git(["diff", "-U0", base, head, "--", ...paths]);
  return out === null ? null : out.split("\n").filter(Boolean);
}

export function changedFiles(base: string, head: string): string[] | null {
  const out = git(["diff", "--name-only", `${base}...${head}`]) ?? git(["diff", "--name-only", base, head]);
  return out === null ? null : out.split("\n").filter(Boolean);
}

function main() {
  const a = process.argv.slice(2);
  const opt = (n: string) => (a.includes(n) ? a[a.indexOf(n) + 1] : undefined);
  const base = opt("--base");
  if (!base) {
    console.error("usage: changes.ts --base <ref> [--head <ref>] [--github-output | --run]");
    process.exit(2);
  }
  const files = changedFiles(base, opt("--head") ?? "HEAD");
  const head = opt("--head") ?? "HEAD";
  const miseDiff = files?.includes("mise.toml") ? diffLines(base, head, ["mise.toml"]) : null;
  const c = decide(files, a.includes("--all"), a.includes("--all-unless-stamps"), miseDiff);
  const manifests = files?.filter(isVersionManifest) ?? [];
  c.versionOnly = isVersionOnlyRelease(opt("--head-ref") ?? "", files, manifests.length ? diffLines(base, head, manifests) : null);
  if (a.includes("--github-output")) {
    const lines = githubOutput(c);
    console.log(lines.join("\n"));
    if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, lines.join("\n") + "\n");
    return;
  }
  if (a.includes("--run")) {
    const tasks = files ? prePushTasks(c, files) : ["test", "site:verify", "test:repo"];
    if (tasks.length === 0) {
      console.log("pre-push: no code, site or tooling changes versus " + base + "; nothing to run");
      return;
    }
    for (const t of tasks) {
      console.log(`pre-push: mise run ${t}`);
      const r = Bun.spawnSync(["mise", "run", t], { stdout: "inherit", stderr: "inherit" });
      if (r.exitCode !== 0) process.exit(r.exitCode ?? 1);
    }
    return;
  }
  console.log(JSON.stringify(c));
}

if (import.meta.main) main();
