import { describe, expect, test } from "bun:test";
import { ALL, classify, decide, githubOutput, isVersionOnlyRelease, MAIN, miseDiffIsNonRustTools, prePushTasks } from "./changes";
import { STAMP_FILES } from "./stamp-files";

const tasks = (files: string[]) => prePushTasks(classify(files), files);

describe("classify", () => {
  test("a site-only change runs no Rust work", () => {
    const c = classify(["site/src/components/Home.astro", "site/content/docs/index.mdx"]);
    expect(c).toEqual({ rust: false, site: true, deps: [] });
  });
  test("a Rust-only change runs no site work", () => {
    const c = classify(["crates/core/store/src/lib.rs", "apps/desktop/src/main.rs"]);
    expect(c.rust).toBe(true);
    expect(c.site).toBe(false);
  });
  test("a docs-only change runs neither", () => {
    const c = classify(["docs/licensing.md", "README.md"]);
    expect(c).toEqual({ rust: false, site: false, deps: [] });
  });
  test("native app and bridge source changes run the mobile workflows only", () => {
    for (const f of [
      "apps/ios/ParlaApp/ParlaApp.swift",
      "apps/android/app/src/main/java/com/justparla/parla/MainActivity.kt",
      "apps/ios/CHANGELOG.md",
      "crates/mobile/ffi/src/lib.rs",
    ]) {
      expect(classify([f]), f).toEqual({ rust: false, site: false, deps: [] });
    }
  });
  test("server changes run the server workflow only", () => {
    for (const f of ["apps/server/src/main.rs", "crates/server/ext/src/lib.rs"]) {
      expect(classify([f]), f).toEqual({ rust: false, site: false, deps: [] });
    }
  });
  test("a patch-only edit under the call module patches runs the Rust tests and the repo tests", () => {
    for (const f of ["apps/web/call/patches/0001-frame-crypto-hook.patch"]) {
      expect(classify([f]).rust, f).toBe(true);
      expect(tasks([f]), f).toEqual(["test", "test:repo"]);
    }
  });
  test("catalogs and the lockfile reach both sides", () => {
    expect(classify(["crates/desktop/components/i18n/en.ftl"])).toMatchObject({ rust: true, site: true });
    expect(classify(["Cargo.lock"])).toMatchObject({ rust: true, deps: ["rust"] });
    expect(classify(["site/bun.lock"])).toMatchObject({ rust: false, deps: ["site"] });
  });
  test("packaging is not a CI output: release-build.yml's path filter runs it", () => {
    expect(Object.keys(classify(["apps/desktop/macos/Info.plist"])).sort()).toEqual(["deps", "rust", "site"]);
    expect(classify(["mise-tasks/release/app"])).toMatchObject({ rust: true });
    expect(classify(["Cargo.toml"])).toMatchObject({ rust: true, deps: ["rust"] });
    expect(classify(["mise.toml"])).toMatchObject({ rust: true, site: true });
  });
  test("renovate.json runs the repo checks, not the Rust jobs", () => {
    expect(classify(["renovate.json"])).toMatchObject({ rust: false, site: true });
  });
  test("the shared setup action reruns every job that uses it", () => {
    expect(classify([".github/actions/setup/action.yml"])).toMatchObject({ rust: true, site: true });
  });
  test("only ci.yml is a Rust input among the workflows", () => {
    expect(classify([".github/workflows/pages.yml"])).toMatchObject({ rust: false });
    expect(classify([".github/workflows/ci.yml"])).toMatchObject({ rust: true, site: true });
    expect(classify([".github/workflows/release.yml"])).toMatchObject({ rust: false });
  });
  test("vendored GPUI Fast changes run the Rust checks and the vendor test", () => {
    const files = ["third_party/gpui/gpui-fast/src/window.rs", "third_party/gpui/UPSTREAM.toml"];
    expect(classify(files)).toMatchObject({ rust: true });
    expect(tasks(files)).toEqual(["test", "test:repo"]);
    for (const f of files) expect(classify([f]).deps).toContain("rust");
  });
  test("repo tooling tests run with the site job, not the Rust jobs", () => {
    expect(classify(["scripts/changes.test.ts", "scripts/changes.ts"])).toMatchObject({ rust: false, site: true });
    expect(classify(["scripts/changes.test.ts"])).toMatchObject({ rust: false, site: true });
    expect(classify(["mise-tasks/perf/measure"])).toMatchObject({ rust: true });
    // The web build and its budget check run from scripts/web, in TypeScript too.
    expect(classify(["scripts/web/check-budget.ts"])).toMatchObject({ rust: true });
  });
  test("workflow, release config and mise task changes run the repo guard tests", () => {
    for (const f of [
      ".github/workflows/release.yml",
      ".github/workflows/pages.yml",
      ".github/workflows/pr-template.yml",
      ".github/pull_request_template.md",
      "renovate.json",
      "release-please-config.json",
      ".release-please-manifest.json",
      "mise-tasks/release/sums",
    ]) expect(classify([f]).site).toBe(true);
  });
  test("an unknown path or an empty diff fails safe to the Rust checks", () => {
    expect(classify(["somewhere/new.bin"]).rust).toBe(true);
    expect(classify([])).toEqual(ALL);
  });
});

describe("deps legs", () => {
  // The deps job is a matrix over these legs; each runs only when its inputs change.
  test("Rust manifests and deny.toml run the rust leg", () => {
    for (const f of ["Cargo.lock", "Cargo.toml", "crates/core/store/Cargo.toml", "plugins/client/Cargo.lock"]) {
      expect(classify([f]).deps, f).toEqual(["rust"]);
    }
  });
  test("the site lock file, manifest, exceptions and checker run the site leg", () => {
    for (const f of ["site/bun.lock", "site/package.json", "site/license-exceptions.json", "scripts/site-licenses.ts"]) {
      expect(classify([f]).deps, f).toEqual(["site"]);
    }
  });
  test("deny.toml holds both allowlists, so it runs both legs", () => {
    expect(classify(["deny.toml"]).deps).toEqual(["rust", "site"]);
  });
  test("other changes run no leg", () => {
    expect(classify(["crates/core/store/src/lib.rs", "site/src/a.ts", "scripts/changes.ts"]).deps).toEqual([]);
  });
  test("everything runs both legs", () => {
    expect(ALL.deps).toEqual(["rust", "site"]);
  });
  test("the GitHub output is a JSON list for the matrix", () => {
    expect(githubOutput({ rust: true, site: false, deps: ["site"] })).toEqual(["rust=true", "site=false", 'deps=["site"]', "lean=false", "version_only=false"]);
    expect(githubOutput({ rust: false, site: false, deps: [] })).toEqual(["rust=false", "site=false", "deps=[]", "lean=false", "version_only=false"]);
    expect(githubOutput(MAIN)).toEqual(["rust=true", "site=true", "deps=[]", "lean=true", "version_only=false"]);
  });
});

describe("pre-push tasks", () => {
  test("docs-only pushes run nothing", () => {
    expect(tasks(["docs/licensing.md", "CONTRIBUTING.md"])).toEqual([]);
  });
  test("site-only pushes run the site check only", () => {
    expect(tasks(["site/src/i18n/en.ts"])).toEqual(["site:verify"]);
  });
  test("Rust-only pushes run the tests only", () => {
    expect(tasks(["crates/core/store/src/lib.rs"])).toEqual(["test"]);
  });
  test("tooling pushes run the repo tests; workflow pushes rely on lint (actionlint, zizmor)", () => {
    expect(tasks(["scripts/pr-body.ts"])).toEqual(["test:repo"]);
    expect(tasks([".github/workflows/pages.yml"])).toEqual([]);
    // Release task scripts are Rust inputs too, so they run the tests as well.
    expect(tasks(["mise-tasks/release/app"])).toEqual(["test", "test:repo"]);
  });
  test("mixed pushes run each affected task once, in order", () => {
    expect(tasks(["apps/desktop/src/a.rs", "site/src/a.ts", "scripts/changes.test.ts"])).toEqual([
      "test",
      "site:verify",
      "test:repo",
    ]);
  });
});

describe("mise.toml tool bumps", () => {
  const bump = (tool: string) => [`-${tool} = "1.0.0"`, `+${tool} = "1.0.1"`];
  const renovate = bump('"npm:renovate"');
  test("a bump of a non-Rust tool skips Rust but still runs the repo checks", () => {
    expect(classify(["mise.toml"], renovate)).toEqual({ rust: false, site: true, deps: [] });
    const withHeaders = ["--- a/mise.toml", "+++ b/mise.toml", "@@ -41 +41 @@", ...renovate];
    expect(classify(["mise.toml"], withHeaders)).toMatchObject({ rust: false, site: true });
  });
  test("a bump of the Rust toolchain or a cargo tool runs Rust", () => {
    expect(classify(["mise.toml"], bump("rust")).rust).toBe(true);
    expect(classify(["mise.toml"], bump('"github:nextest-rs/nextest"')).rust).toBe(true);
    expect(classify(["mise.toml"], bump('"cargo:cargo-packager"')).rust).toBe(true);
  });
  test("a mix of allowed and Rust tools runs Rust", () => {
    expect(classify(["mise.toml"], [...renovate, ...bump("rust")]).rust).toBe(true);
  });
  test("a task or env edit runs Rust", () => {
    expect(classify(["mise.toml"], ['+run = "cargo build"']).rust).toBe(true);
    expect(classify(["mise.toml"], [...renovate, '+[tasks.foo]']).rust).toBe(true);
  });
  test("no or unreadable diff runs Rust", () => {
    expect(classify(["mise.toml"]).rust).toBe(true);
    expect(classify(["mise.toml"], null).rust).toBe(true);
    expect(classify(["mise.toml"], []).rust).toBe(true);
    expect(miseDiffIsNonRustTools(["garbage"])).toBe(false);
  });
  test("other changed files still decide", () => {
    expect(classify(["mise.toml", "crates/core/store/src/lib.rs"], renovate).rust).toBe(true);
    expect(decide(["mise.toml"], false, false, renovate)).toMatchObject({ rust: false, site: true });
  });
});

describe("decide", () => {
  test("--all runs everything, even for a site-only diff (CI passes it for pushes to main)", () => {
    const site = ["site/src/a.ts"];
    expect(decide(site, false)).toMatchObject({ rust: false, site: true });
    expect(decide(site, true)).toEqual({ ...ALL });
  });
  test("an unreadable diff runs everything", () => {
    expect(decide(null, false)).toEqual({ ...ALL });
  });
});

describe("decide with --all-unless-stamps (pushes to main)", () => {
  const none = { rust: false, site: false, deps: [] };
  test("a diff of only stamp files runs nothing heavy", () => {
    expect(decide([STAMP_FILES[0]], false, true)).toEqual(none);
    expect(decide([...STAMP_FILES], false, true)).toEqual(none);
  });
  test("every stamp file the stamps workflow writes counts", () => {
    expect(STAMP_FILES).toEqual([
      "apps/web/inputs.sha256",
      "apps/server/inputs.sha256",
      "apps/ios/bridge.sha256",
      "apps/android/bridge.sha256",
    ]);
  });
  test("one other file beside the stamps runs everything", () => {
    expect(decide([STAMP_FILES[0], "crates/core/store/src/lib.rs"], false, true)).toEqual({ ...MAIN });
    expect(decide([STAMP_FILES[1], "README.md"], false, true)).toEqual({ ...MAIN });
  });
  test("a push to main is lean: the jobs that save caches, not the PR-only suite", () => {
    // PRs ran the whole suite before the squash merge; main keeps its caches
    // warm (test, web-build, site) and skips lint, deps, ui and the wasm
    // check and browser tests.
    expect(MAIN).toEqual({ rust: true, site: true, deps: [], lean: true });
    expect(ALL.lean).toBeUndefined();
    expect(decide(["crates/core/store/src/lib.rs"], false, true).lean).toBe(true);
    expect(decide(["crates/core/store/src/lib.rs"], true, false).lean).toBeUndefined();
  });
  test("a non-stamp diff runs the lean set, whatever it touches", () => {
    expect(decide(["site/src/a.ts"], false, true)).toEqual({ ...MAIN });
  });
  test("an empty or unreadable diff runs everything", () => {
    expect(decide([], false, true)).toEqual({ ...MAIN });
    expect(decide(null, false, true)).toEqual({ ...MAIN });
  });
  test("a file that only looks like a stamp runs everything", () => {
    expect(decide(["apps/web/inputs.sha256.bak", "apps/ios/other.sha256"], false, true)).toEqual({ ...MAIN });
  });
  test("--all still wins", () => {
    expect(decide([STAMP_FILES[0]], true, true)).toEqual({ ...ALL });
  });
});

describe("version-only release PRs", () => {
  const branch = "release-please--branches--main--components--desktop";
  const desktop = [".release-please-manifest.json", "CHANGELOG.md", "Cargo.lock", "Cargo.toml"];
  const bumps = ['-version = "0.0.30"', '+version = "0.0.31"'];
  test("release-please's own bumps and changelogs count", () => {
    expect(isVersionOnlyRelease(branch, desktop, bumps)).toBe(true);
    const plugin = ["plugins/client/Cargo.lock", "plugins/client/github/Cargo.toml", "plugins/client/github/plugin.toml", "plugins/client/github/CHANGELOG.md"];
    expect(isVersionOnlyRelease(branch, plugin, bumps)).toBe(true);
    expect(isVersionOnlyRelease(branch, ["apps/web/version.txt", "apps/web/CHANGELOG.md"], [])).toBe(true);
  });
  test("only on a release-please branch", () => {
    expect(isVersionOnlyRelease("chore/bump", desktop, bumps)).toBe(false);
    expect(isVersionOnlyRelease("", desktop, bumps)).toBe(false);
  });
  test("any other file or manifest line runs everything", () => {
    expect(isVersionOnlyRelease(branch, [...desktop, "crates/core/store/src/lib.rs"], bumps)).toBe(false);
    expect(isVersionOnlyRelease(branch, desktop, [...bumps, '+checksum = "abc"'])).toBe(false);
    expect(isVersionOnlyRelease(branch, desktop, ['+serde = { version = "1.0.0" }'])).toBe(false);
  });
  test("an unreadable or empty diff runs everything", () => {
    expect(isVersionOnlyRelease(branch, null, bumps)).toBe(false);
    expect(isVersionOnlyRelease(branch, [], bumps)).toBe(false);
    expect(isVersionOnlyRelease(branch, desktop, null)).toBe(false);
    expect(isVersionOnlyRelease(branch, desktop, [])).toBe(false);
  });
  test("the output CI reads", () => {
    expect(githubOutput({ rust: true, site: true, deps: ["rust"], versionOnly: true })).toContain("version_only=true");
  });
});
