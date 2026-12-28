// Covers release-please-config.json, the release manifest and the workspace versions.
import { describe, expect, test } from "bun:test";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { belongsTo, getComponent } from "./release-beta";

const root = join(import.meta.dir, "..");
const read = (p: string) => readFileSync(join(root, p), "utf8");
const config = JSON.parse(read("release-please-config.json"));
const manifest = JSON.parse(read(".release-please-manifest.json"));
const cargo = Bun.TOML.parse(read("Cargo.toml")) as any;
const lock = Bun.TOML.parse(read("Cargo.lock")) as any;

describe("release-please config", () => {
  test("changelog sections show feat, fix, perf and docs and hide the rest", () => {
    const visible = config["changelog-sections"]
      .filter((s: any) => !s.hidden)
      .map((s: any) => s.type)
      .sort();
    expect(visible).toEqual(["docs", "feat", "fix", "perf", "revert"]);
    const hidden = config["changelog-sections"]
      .filter((s: any) => s.hidden)
      .map((s: any) => s.type)
      .sort();
    expect(hidden).toEqual(["build", "chore", "ci", "refactor", "test"]);
  });
  test("app tags are desktop-vX.Y.Z; draft and force-tag-creation are on", () => {
    expect(config["release-type"]).toBe("simple");
    expect(config["include-v-in-tag"]).toBe(true);
    expect(config["include-component-in-tag"]).toBeUndefined();
    const app = config.packages["."];
    expect(app.component).toBe("desktop");
    expect(app["include-component-in-tag"]).toBe(true);
    expect(config["tag-separator"] ?? "-").toBe("-");
    expect(config.draft).toBe(true);
    expect(config["force-tag-creation"]).toBe(true);
  });
  test("every release is a patch: no breaking change or feat bumps the minor", () => {
    // Owner decisions 2026-12-02 and 2026-12-12 (PAR-052): release everything
    // as a patch until the final release. `always-bump-patch` holds even for a
    // `!` commit, which `bump-minor-pre-major` turned into 0.1.0 (#509).
    expect(config.versioning).toBe("always-bump-patch");
    expect(config["bump-minor-pre-major"]).toBeUndefined();
    expect(config["bump-patch-for-minor-pre-major"]).toBeUndefined();
    for (const [path, pkg] of Object.entries(config.packages) as [string, any][]) {
      expect(pkg.versioning, path).toBeUndefined();
    }
  });
  test("every component stays on 0.0.x, except klipy on 0.1.x", () => {
    // Owner decision 2026-12-12 (PAR-052): klipy shipped 0.1.1 and continues
    // on 0.1.x; every other component stays on 0.0.x.
    const line: Record<string, string> = { "plugins/client/klipy": "0.1" };
    for (const path of Object.keys(config.packages)) {
      const want = line[path] ?? "0.0";
      const shipped: string | undefined = manifest[path];
      if (shipped !== undefined) expect(shipped.startsWith(`${want}.`), `${path} ${shipped}`).toBe(true);
      const pin: string | undefined = config.packages[path]["release-as"];
      if (pin !== undefined) expect(pin.startsWith(`${want}.`), `${path} release-as ${pin}`).toBe(true);
    }
  });
  test("stable phase: no prerelease keys", () => {
    for (const k of ["prerelease", "prerelease-type", "release-as"]) {
      expect(config[k]).toBeUndefined();
    }
  });
  test("a release-as pin is only ever for a version not shipped yet", () => {
    expect(config.packages["."]["initial-version"]).toBe("0.0.1");
    const parts = (v: string) => v.split(".").map(Number);
    const cmp = (x: string, y: string) => {
      const [a, b] = [parts(x), parts(y)];
      return a[0] - b[0] || a[1] - b[1] || a[2] - b[2];
    };
    // The manifest moves with every release: it holds a plain x.y.z version
    // no lower than the initial one.
    expect(manifest["."]).toMatch(/^\d+\.\d+\.\d+$/);
    expect(cmp(manifest["."], "0.0.1")).toBeGreaterThanOrEqual(0);
    // A pin chooses the next version, and beats a commit's `Release-As:`
    // footer. The component's own Release PR sets the manifest to the pin, so
    // equal is allowed there; once that version ships the pin is stale and
    // must go in the next change, or every later release would propose it
    // again. Lower is always stale.
    for (const [path, pkg] of Object.entries(config.packages) as [string, any][]) {
      const pin: string | undefined = pkg["release-as"];
      if (pin === undefined) continue;
      expect(pin, path).toMatch(/^\d+\.\d+\.\d+$/);
      if (manifest[path] !== undefined) expect(cmp(pin, manifest[path]), path).toBeGreaterThanOrEqual(0);
    }
  });
  test("no bootstrap-sha: the repo has no earlier release history to skip", () => {
    expect(config["bootstrap-sha"]).toBeUndefined();
  });
  test("no last-release-sha: the desktop-v0.0.7 tag on the v0.0.7 commit starts the changelog", () => {
    // release-please falls back to the tag desktop-v<manifest version> when no
    // GitHub release matches, so the changelog starts after
    // chore(main): release 0.0.7 (#299) without a pin.
    expect(config["last-release-sha"]).toBeUndefined();
  });
});

const VENDORED = new Set(["gpui-fast", "gpui-fast-web", "gpui-fast-macos", "gpui-base", "notify"]);

describe("versions", () => {
  test("manifest version equals the workspace version and every Cargo.lock workspace member", () => {
    const v = cargo.workspace.package.version;
    expect(manifest["."]).toBe(v);
    // The vendored crates (third_party/gpui, third_party/gpui-base, third_party/notify) are sourceless but keep upstream versions.
    const members = lock.package.filter((p: any) => !p.source && !VENDORED.has(p.name));
    expect(members.length).toBeGreaterThan(0);
    // Crates shared with other workspaces are unversioned (0.0.0); the rest follow the workspace.
    for (const p of members) expect([v, UNVERSIONED], p.name).toContain(p.version);
  });
  test("a crate that is a path dependency of more than one workspace is unversioned", () => {
    const shared = sharedCrates();
    // Guard: the derivation finds the known shared crates, so the loop below is not vacuous.
    expect(shared).toEqual(
      expect.arrayContaining(["protocol", "call_crypto", "native_call_guest", "native_call_member"]),
    );
    for (const name of shared) {
      const manifestPath = crateManifest(name);
      expect(manifestPath, `${name} has a fixed version in its Cargo.toml`).toMatch(/^version = "0\.0\.0"$/m);
      for (const [lockPath, packages] of locks()) {
        for (const p of packages.filter((x: any) => !x.source && x.name === name)) {
          expect(p.version, `${lockPath} ${name}`).toBe(UNVERSIONED);
        }
      }
    }
  });
  test("extra-files target the workspace version and sourceless lock packages, skipping unversioned ones", () => {
    // `@.name.value` and `@.version.value` are the tagged TOML parser form release-please evaluates;
    // the vendored GPUI Fast crates keep their upstream versions.
    const files = config.packages["."]["extra-files"];
    expect(files).toContainEqual({
      type: "toml",
      path: "Cargo.toml",
      jsonpath: "$.workspace.package.version",
    });
    expect(files).toContainEqual({
      type: "toml",
      path: "Cargo.lock",
      jsonpath:
        "$.package[?(!@.source && @.version.value != '0.0.0' && @.name.value != 'gpui-fast' && @.name.value != 'gpui-fast-web' && @.name.value != 'gpui-fast-macos' && @.name.value != 'gpui-base' && @.name.value != 'notify')].version",
    });
  });
  test("a lock entry that matches by missing source names every vendored crate in that lock", () => {
    // A vendored crate is sourceless too: a release that rewrites its version leaves a lock file
    // cargo refuses with --locked, so the release pull request cannot build.
    let checked = 0;
    for (const [id, pkg] of Object.entries<any>(config.packages)) {
      for (const f of pkg["extra-files"] ?? []) {
        if (typeof f === "string" || !f.path?.endsWith("Cargo.lock") || !f.jsonpath?.includes("!@.source")) continue;
        const lockPath = f.path.startsWith("/") ? f.path.slice(1) : id === "." ? f.path : `${id}/${f.path}`;
        const packages = (Bun.TOML.parse(read(lockPath)) as any).package;
        for (const p of packages.filter((x: any) => !x.source && VENDORED.has(x.name))) {
          expect(f.jsonpath, `${id}: ${lockPath} ${p.name}`).toContain(`@.name.value != '${p.name}'`);
          checked++;
        }
      }
    }
    expect(checked).toBeGreaterThan(0);
  });
  test("no extra-files entry reaches into another workspace's Cargo.lock for a shared crate", () => {
    // A shared crate is unversioned, so no release bumps it; an entry for one would rewrite 0.0.0.
    const shared = new Set(sharedCrates());
    for (const [id, pkg] of Object.entries<any>(config.packages)) {
      for (const f of pkg["extra-files"] ?? []) {
        if (typeof f === "string" || !f.path?.endsWith("Cargo.lock")) continue;
        const name = /@\.name\.value == '([^']+)'/.exec(f.jsonpath ?? "")?.[1];
        expect(name !== undefined && shared.has(name), `${id}: ${f.path} ${f.jsonpath}`).toBe(false);
      }
    }
    // The app package touches only the root lock: every other lock's own crates belong to their packages.
    const own = config.packages["."]["extra-files"].filter((f: any) => f.path?.endsWith("Cargo.lock"));
    expect(own.map((f: any) => f.path)).toEqual(["Cargo.lock"]);
  });
});

const UNVERSIONED = "0.0.0";

const sh = (args: string[]) =>
  Bun.spawnSync(args, { cwd: root, stdout: "pipe" }).stdout.toString().split("\n").filter(Boolean);

/** Every tracked Cargo.lock with its packages. */
function locks(): [string, any[]][] {
  return sh(["git", "ls-files", "--", "Cargo.lock", "*/Cargo.lock"]).map((f) => [f, (Bun.TOML.parse(read(f)) as any).package]);
}

/** Sourceless packages that appear in more than one Cargo.lock: path dependencies of several workspaces. */
function sharedCrates(): string[] {
  const seen = new Map<string, number>();
  for (const [, packages] of locks()) {
    for (const n of new Set(packages.filter((p: any) => !p.source && !VENDORED.has(p.name)).map((p: any) => p.name as string))) {
      seen.set(n, (seen.get(n) ?? 0) + 1);
    }
  }
  return [...seen].filter(([, n]) => n > 1).map(([n]) => n).sort();
}

/** The Cargo.toml text of a workspace crate, found by its name. */
function crateManifest(name: string): string {
  for (const f of sh(["git", "ls-files", "--", "crates/**/Cargo.toml"])) {
    const t = read(f);
    if (new RegExp(`^name = "${name}"$`, "m").test(t)) return t;
  }
  throw new Error(`no crate ${name}`);
}

describe("beta channel", () => {
  const beta = Bun.YAML.parse(read(".github/workflows/beta.yml")) as any;
  const ignored: string[] = beta.on.push["paths-ignore"];
  const changedStep = (job: any) => job.steps.find((st: any) => st.id === "changed");
  const MOBILE = ["apps/ios", "apps/android", "crates/mobile", "mise-tasks/mobile"];

  test("beta.yml's coarse paths-ignore holds only what no component builds from; the fine rules are in the script", () => {
    for (const g of [".github/**", "**/*.md", "LICENSE*", "docs/**", "site/**"]) expect(ignored, g).toContain(g);
    for (const g of ignored) for (const m of MOBILE) expect(g.startsWith(m), g).toBe(false);
  });

  test("beta.yml's paths-ignore also skips tooling, CI config, tests and baselines", () => {
    for (const g of ["scripts/**", ".config/**", ".agents/**", ".claude/**", "hk.pkl", "renovate.json", "release-please-config.json", ".release-please-manifest.json", "**/tests/**", "**/*.test.ts", "crates/desktop/ui_testing/**"]) {
      expect(ignored, g).toContain(g);
    }
  });

  test("beta.yml runs on main only: detect reads, tag runs per changed component in its own non-cancelling group, in the app token environment", () => {
    expect(beta.on.push.branches).toEqual(["main"]);
    expect(beta.on.push.tags).toBeUndefined();
    expect(beta.concurrency).toBeUndefined();
    expect(Object.keys(beta.jobs)).toEqual(["detect", "tag", "ios"]);
    const { detect, tag } = beta.jobs;
    expect(detect.if).toContain("github.repository == 'oscarbc96/parla'");
    expect(detect.if).toContain("!startsWith(github.event.head_commit.message, 'chore(main): release ')");
    expect(detect.environment).toBeUndefined();
    expect(detect.permissions).toEqual({ contents: "read" });
    expect(JSON.stringify(detect)).not.toContain("secrets.");
    expect(detect.outputs.components).toBe("${{ steps.changed.outputs.components }}");
    expect(detect.outputs.tagged).toBe("${{ steps.changed.outputs.tagged }}");
    expect(changedStep(detect).run).toContain('select(. != "ios")');
    // Event values reach the script through env, never inline.
    const changed = detect.steps.find((st: any) => st.id === "changed");
    expect(changed.env.BEFORE).toBe("${{ github.event.before }}");
    expect(changed.run).not.toContain("github.event");
    expect(changed.run).toContain("release:beta-changed");
    expect(tag.needs).toBe("detect");
    expect(tag.if).toBe("needs.detect.outputs.tagged != '[]'");
    expect(tag.strategy["fail-fast"]).toBe(false);
    expect(tag.strategy.matrix.component).toBe("${{ fromJSON(needs.detect.outputs.tagged) }}");
    expect(tag.concurrency).toEqual({ group: "beta-${{ matrix.component }}", "cancel-in-progress": false });
    expect(tag.environment).toBe("ci-app");
    expect(tag.permissions).toEqual({ contents: "read" });
    // The task's re-check uses the same base as detect, from env.
    expect(tag.env.BEFORE).toBe("${{ github.event.before }}");
    expect(read("mise-tasks/release/beta")).toContain('--before "${BEFORE:-}"');
  });

  test("the tag job ends with a notice, not a failure, when the app key is missing, and runs nothing else then", () => {
    const steps = beta.jobs.tag.steps;
    expect(steps[0].id).toBe("secrets");
    expect(steps[0].run).toContain("::notice::");
    expect(steps[0].run).not.toContain("exit 1");
    for (const st of steps.slice(1)) expect(st.if, st.name).toBe("steps.secrets.outputs.ready == 'true'");
    const run = steps.find((st: any) => st.id === "beta");
    expect(run.env.GH_TOKEN).toBe("${{ steps.app.outputs.token }}");
    expect(run.run).toBe('mise run release:beta -- "$COMPONENT"');
  });

  test("beta tags never reach release-please: it reads the manifest and the beta task never touches main or the manifest", () => {
    const task = read("mise-tasks/release/beta");
    expect(task).not.toContain("heads/main");
    expect(task).not.toContain(".release-please-manifest.json");
    expect(task).toContain('refs/heads/$branch');
    expect(task).toContain("--draft --prerelease");
    expect(task).toContain("createCommitOnBranch");
    expect(read("scripts/release-beta.ts")).toContain("release-please-manifest.json");
  });

  // Runs detect's real script with a fake `mise` that reports every component changed.
  const detectOutputs = (mobileBetas: string | undefined) => {
    const dir = mkdtempSync(join(tmpdir(), "parla-beta-detect-"));
    try {
      writeFileSync(join(dir, "mise"), "#!/bin/sh\nprintf '%s\\n' desktop server web android ios client-plugin-giphy\n", { mode: 0o755 });
      const output = join(dir, "output");
      const env: Record<string, string> = { PATH: `${dir}:${process.env.PATH}`, GITHUB_SHA: "abc", BEFORE: "def", GITHUB_OUTPUT: output };
      if (mobileBetas !== undefined) env.MOBILE_BETAS = mobileBetas;
      const run = Bun.spawnSync(["bash", "-eo", "pipefail", "-c", changedStep(beta.jobs.detect).run], { env, stdout: "pipe", stderr: "pipe" });
      expect(run.stderr.toString()).toBe("");
      expect(run.exitCode).toBe(0);
      const lines = readFileSync(output, "utf8").trim().split("\n");
      return Object.fromEntries(lines.map((l) => [l.slice(0, l.indexOf("=")), JSON.parse(l.slice(l.indexOf("=") + 1))]));
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  };

  test("mobile betas are off unless the repository variable PARLA_MOBILE_BETAS is true: no android tag, no iOS build", () => {
    expect(changedStep(beta.jobs.detect).env.MOBILE_BETAS).toBe("${{ vars.PARLA_MOBILE_BETAS }}");
    for (const off of [undefined, "", "false", "1"]) {
      expect(detectOutputs(off), String(off)).toEqual({
        components: ["desktop", "server", "web", "client-plugin-giphy"],
        tagged: ["desktop", "server", "web", "client-plugin-giphy"],
      });
    }
    expect(detectOutputs("true")).toEqual({
      components: ["desktop", "server", "web", "android", "ios", "client-plugin-giphy"],
      tagged: ["desktop", "server", "web", "android", "client-plugin-giphy"],
    });
  });

  test("the iOS beta needs only detect, calls ios-beta.yml with read permission only, and is TestFlight only", () => {
    expect(beta.jobs.ios.needs).toBe("detect");
    expect(beta.jobs.ios.if).toBe("contains(fromJSON(needs.detect.outputs.components), 'ios')");
    expect(beta.jobs.ios.uses).toBe("./.github/workflows/ios-beta.yml");
    expect(beta.jobs.ios.permissions).toEqual({ contents: "read" });
    expect(existsSync(join(root, ".github/workflows/mobile-beta.yml"))).toBe(false);
    const ios = Bun.YAML.parse(read(".github/workflows/ios-beta.yml")) as any;
    expect(Object.keys(ios.on)).toEqual(["workflow_call"]);
    expect(ios.permissions).toEqual({ contents: "read" });
    expect(ios.concurrency).toEqual({ group: "beta-ios", "cancel-in-progress": false });
    expect(Object.keys(ios.jobs)).toEqual(["ios-store-beta"]);
    for (const j of Object.values<any>(ios.jobs)) expect(j.permissions).toBeUndefined();
    expect(ios.jobs["ios-store-beta"].environment).toBe("beta-ios");
    const steps = ios.jobs["ios-store-beta"].steps;
    expect(steps[0].id).toBe("secrets");
    for (const st of steps.slice(1)) expect(st.if, st.name).toBe("steps.secrets.outputs.ready == 'true'");
    // Secrets are tested for presence, never printed.
    expect(steps[0].run).not.toMatch(/echo[^\n]*\$\{?[A-Z_]*(KEY|PASSWORD|JSON|BASE64)\b/);
    expect(steps[0].run).toContain("::notice::");
    const iosUpload = steps.find((st: any) => st.name?.startsWith("Archive"));
    expect(iosUpload.env.PARLA_IOS_BETA).toBe("1");
    expect(read("mise-tasks/mobile/ios-store")).toContain("PARLA_IOS_BETA");
    // ios-release.yml no longer knows the beta, and ios has no beta task.
    const t = read(".github/workflows/ios-release.yml");
    expect(t).not.toContain("inputs.beta");
    expect(t).not.toContain("workflow_call");
    expect(read("mise-tasks/release/beta")).toContain("ios) echo");
    expect(read("mise-tasks/release/beta")).not.toMatch(/ios\) workflow=/);
  });

  test("the Android beta builds in android-release.yml: signed in release-android, published by a job with no secrets", () => {
    const w = Bun.YAML.parse(read(".github/workflows/android-release.yml")) as any;
    const { android, publish } = w.jobs;
    const ab = w.jobs["android-beta"];
    expect(w.on.push.tags).toEqual(["android-v*"]);
    expect(w.concurrency.group).toContain("contains(github.ref_name, '-beta.') && 'android-release-beta'");
    expect(w.concurrency["cancel-in-progress"]).toBe(false);
    // The unsigned build check skips betas; the signed one runs on betas only.
    expect(android.if).toContain("!contains(github.ref_name, '-beta.')");
    expect(ab.if).toContain("contains(github.ref_name, '-beta.')");
    expect(ab.environment).toBe("release-android");
    expect(ab.permissions).toEqual({ contents: "read" });
    expect(ab.env.TRACK).toBe("${{ vars.PARLA_ANDROID_BETA_TRACK || 'internal' }}");
    expect(ab.outputs.ready).toBe("${{ steps.secrets.outputs.ready }}");
    expect(ab.steps[0].id).toBe("secrets");
    expect(ab.steps[0].run).toContain("::notice::");
    expect(ab.steps[0].run).not.toMatch(/echo[^\n]*\$\{?[A-Z_]*(KEY|PASSWORD|JSON|BASE64)\b/);
    for (const st of ab.steps.slice(1)) expect(st.if, st.name).toBe("steps.secrets.outputs.ready == 'true'");
    const apk = ab.steps.find((st: any) => st.name === "Upload the signed APK");
    expect(apk.with.path).toBe("apps/android/app/build/outputs/apk/release/app-release.apk");
    expect(read("apps/android/app/build.gradle.kts")).toContain("signingConfig = signingConfigs.getByName(\"release\")");
    expect(ab.steps.find((st: any) => st.name === "Upload to Google Play").with.track).toBe("${{ env.TRACK }}");
    // publish holds no secrets and no environment, only contents: write.
    expect(publish.needs).toEqual(["android", "android-beta"]);
    expect(publish.permissions).toEqual({ contents: "write" });
    expect(publish.environment).toBeUndefined();
    expect(JSON.stringify(publish)).not.toContain("secrets.");
    expect(publish.if).toContain("!cancelled()");
    const text = read(".github/workflows/android-release.yml");
    expect(text).toContain("--draft=false --prerelease --latest=false");
    expect(text).toContain("parla-android-");
    const drop = publish.steps.find((st: any) => st.name.startsWith("Drop the beta"));
    expect(drop.run).toContain("gh release delete");
    expect(drop.run).toContain("::notice::");
    expect(w.jobs.pages.needs).toBe("publish");
    expect(w.jobs["android-store"].needs).toBe("android");
  });

  test("the tag job installs no tools on mise run and the token may read pull requests", () => {
    for (const j of [beta.jobs.detect, beta.jobs.tag]) {
      expect(j.env.MISE_TASK_RUN_AUTO_INSTALL).toBe("false");
      expect(j.env.MISE_AUTO_INSTALL).toBe("false");
    }
    const mint = beta.jobs.tag.steps.find((st: any) => (st.uses ?? "").startsWith("actions/create-github-app-token@"));
    expect(mint.with["permission-pull-requests"]).toBe("read");
  });

  test("the beta task creates the draft before the tag and never prunes the tag it just made", () => {
    const task = read("mise-tasks/release/beta");
    expect(task.indexOf("gh release create")).toBeLessThan(task.indexOf("refs/tags/$tag"));
    expect(task).toContain('--current "$tag"');
    // Only this component's tags, releases' runs and temporary branches are listed.
    expect(task).toContain('matching-refs/heads/beta/$component-v');
    expect(task).toContain('matching-refs/tags/$component-v');
    expect(task).not.toContain("matching-refs/heads/beta/\"");
    expect(task).toContain('--component "$component"');
    expect(task).toContain('--title "$component: v$version"');
    // It re-checks what changed before cutting anything.
    expect(task.indexOf("release:beta-changed")).toBeLessThan(task.indexOf("release:beta-plan"));
    // Each component's builds come from its own stable workflow.
    for (const [c, w] of [["desktop", "release-build.yml"], ["server", "release-server.yml"], ["web", "release-web.yml"], ["android", "android-release.yml"], ["client-plugin-*", "release-client-plugin.yml"]]) {
      expect(task).toMatch(new RegExp(`${c.replace("*", "\\*")}\\) workflow=${w.replace(".", "\\.")} ;;`));
    }
  });

  test("every stable workflow publishes a beta tag as a prerelease and never as latest; beta groups never cancel", () => {
    const wf = (f: string) => read(`.github/workflows/${f}`);
    for (const f of ["release-server.yml", "release-web.yml", "release-client-plugin.yml", "android-release.yml"]) {
      const t = wf(f);
      const w = Bun.YAML.parse(t) as any;
      expect(t, f).toContain("--prerelease");
      expect(t, f).not.toMatch(/--latest(?!=false)/);
      for (const line of t.split("\n").filter((l) => /gh release (edit|create)/.test(l))) expect(line, f).toContain("--latest=false");
      // Only a pull request run is ever cancelled (or nothing), never a beta tag.
      expect(["false", "${{ github.event_name == 'pull_request' }}"], f).toContain(String(w.concurrency["cancel-in-progress"]));
    }
    for (const [f, g] of [["release-server.yml", "release-server-beta"], ["release-web.yml", "release-web-beta"], ["android-release.yml", "android-release-beta"]]) {
      expect((Bun.YAML.parse(wf(f)) as any).concurrency.group, f).toContain(`contains(github.ref_name, '-beta.') && '${g}'`);
    }
  });

  test("a plugin beta skips the changelog notes, is indexed, and drops itself without the signing key", () => {
    const w = Bun.YAML.parse(read(".github/workflows/release-client-plugin.yml")) as any;
    expect(w.jobs["update-index"].if).not.toContain("-beta.");
    expect(w.jobs["update-index"].if).toContain("needs.publish.outputs.ready == 'true'");
    expect(w.jobs.publish.outputs.ready).toBe("${{ steps.key.outputs.ready }}");
    const notesStep = w.jobs.publish.steps.find((st: any) => st.name === "Release notes");
    expect(notesStep.if).toContain("!contains(github.ref_name, '-beta.')");
    const key = w.jobs.publish.steps.find((st: any) => st.id === "key");
    expect(key.run).toContain("gh release delete");
    expect(key.run).toContain("::notice::");
    const after = w.jobs.publish.steps.slice(w.jobs.publish.steps.indexOf(key) + 1);
    for (const st of after) expect(st.if, st.name).toContain("steps.key.outputs.ready == 'true'");
  });

  test("the iOS release workflow never starts on a beta tag", () => {
    const w = Bun.YAML.parse(read(".github/workflows/ios-release.yml")) as any;
    expect(w.on.push.tags).toEqual(["ios-v*", "!ios-v*-beta.*"]);
  });

  test("stable and beta store builds number from the minutes since the epoch, so they grow together", () => {
    for (const [f, n] of [["android-release.yml", 2], ["ios-release.yml", 1], ["ios-beta.yml", 1]] as const) {
      const t = read(`.github/workflows/${f}`);
      expect(t).not.toContain("github.run_number");
      expect(t.match(/PARLA_BUILD_NUMBER=\$\(\( \$\(date \+%s\) \/ 60 \)\)/g)!.length, f).toBe(n);
    }
  });
});

describe("stable release scope of the desktop package", () => {
  // release-please exclude-paths are directory prefixes (`file.indexOf(path + "/") === 0`), so a file
  // cannot be excluded. Every directory that holds no desktop build input must be excluded, so a
  // change there opens no desktop Release PR; no exclude-path may hide a desktop input.
  const desktop = getComponent(config, "desktop");
  const excludes: string[] = config.packages["."]["exclude-paths"];
  const files = Bun.spawnSync(["git", "ls-files"], { cwd: root }).stdout.toString().split("\n").filter(Boolean);
  const under = (d: string, e: string) => d === e || d.startsWith(`${e}/`);
  const inputs = files.filter((f) => belongsTo(f, desktop));
  const holdsInput = (d: string) => inputs.some((f) => f.startsWith(`${d}/`));
  /** Known exception: apps/web is excluded, yet apps/web/a11y_dom (linked through gpui-fast-web) is a desktop input. */
  const KNOWN = ["apps/web"];

  test("every directory with no desktop input is excluded", () => {
    const dirs = new Set<string>();
    for (const f of files) {
      const parts = f.split("/");
      if (parts.length > 1) dirs.add(parts[0]!);
      if (parts.length > 2 && ["apps", "mise-tasks"].includes(parts[0]!)) dirs.add(parts.slice(0, 2).join("/"));
      if (parts.length > 3 && parts[0] === "third_party") dirs.add(parts.slice(0, 3).join("/"));
      if (parts[parts.length - 1] === "Cargo.toml" && parts.length > 1) dirs.add(parts.slice(0, -1).join("/"));
    }
    const missing = [...dirs].filter((d) => !holdsInput(d) && !excludes.some((e) => under(d, e))).sort();
    expect(missing).toEqual([]);
  });
  test("no exclude-path hides a desktop input, except the known apps/web", () => {
    const hidden = inputs.filter((f) => excludes.some((e) => under(f, e) && !KNOWN.includes(e)));
    expect(hidden).toEqual([]);
    expect(inputs.filter((f) => excludes.some((e) => under(f, e))).every((f) => f.startsWith("apps/web/a11y_dom/"))).toBe(true);
  });
});
