// Covers release-please-config.json, the release manifest and the workspace versions.
import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { DESKTOP_IGNORE } from "./release-beta";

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
  test("before 1.0 every release is a patch: a feat bumps 0.0.x, a breaking change bumps 0.x.0", () => {
    // Owner decision 2026-12-02: release everything as patch 0.0.X until the
    // final release.
    expect(config["bump-minor-pre-major"]).toBe(true);
    expect(config["bump-patch-for-minor-pre-major"]).toBe(true);
  });
  test("stable phase: no prerelease keys", () => {
    for (const k of ["prerelease", "versioning", "prerelease-type", "release-as"]) {
      expect(config[k]).toBeUndefined();
    }
  });
  test("a release-as pin is only ever for a version not shipped yet", () => {
    expect(config.packages["."]["initial-version"]).toBe("0.0.1");
    // The manifest moves with every release: it holds a plain x.y.z version
    // no lower than the initial one.
    const shipped = (JSON.parse(readFileSync(join(root, ".release-please-manifest.json"), "utf8")) as any)["."];
    expect(shipped).toMatch(/^\d+\.\d+\.\d+$/);
    const parts = (v: string) => v.split(".").map(Number);
    const cmp = (x: string, y: string) => {
      const [a, b] = [parts(x), parts(y)];
      return a[0] - b[0] || a[1] - b[1] || a[2] - b[2];
    };
    expect(cmp(shipped, "0.0.1")).toBeGreaterThanOrEqual(0);
    // A pin chooses the next version (pre-1.0 a feat would otherwise bump the
    // minor). Once that version ships the pin is stale and must go, or every
    // later release would propose it again.
    const pin = config.packages["."]["release-as"];
    if (pin !== undefined) {
      expect(pin).toMatch(/^\d+\.\d+\.\d+$/);
      expect(cmp(pin, shipped)).toBeGreaterThan(0);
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

const VENDORED = new Set(["gpui-fast", "gpui-fast-web"]);

describe("versions", () => {
  test("manifest version equals the workspace version and every Cargo.lock workspace member", () => {
    const v = cargo.workspace.package.version;
    expect(manifest["."]).toBe(v);
    // The vendored GPUI Fast crates (third_party/gpui) are sourceless but keep upstream versions.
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
        "$.package[?(!@.source && @.version.value != '0.0.0' && @.name.value != 'gpui-fast' && @.name.value != 'gpui-fast-web')].version",
    });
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
  const MOBILE = ["apps/ios", "apps/android", "crates/mobile", "mise-tasks/mobile"];

  test("beta.yml's coarse paths-ignore holds only what no component builds from; the fine rules are in the script", () => {
    expect([...ignored].sort()).toEqual([".github/**", "**/*.md", "LICENSE*", "docs/**", "site/**"].sort());
    for (const g of ignored) for (const m of MOBILE) expect(g.startsWith(m), g).toBe(false);
  });

  test("the desktop ignore constant covers every exclude-path that no beta builds from, and none that the mobile betas build from", () => {
    for (const p of config.packages["."]["exclude-paths"] as string[]) {
      const covered = DESKTOP_IGNORE.includes(`${p}/**`);
      if (MOBILE.includes(p)) expect(covered, p).toBe(false);
      else expect(covered, p).toBe(true);
    }
    for (const g of DESKTOP_IGNORE) for (const m of MOBILE) expect(g.startsWith(m), g).toBe(false);
  });

  test("beta.yml runs on main only: detect reads, tag runs per changed component in its own non-cancelling group, in the app token environment", () => {
    expect(beta.on.push.branches).toEqual(["main"]);
    expect(beta.on.push.tags).toBeUndefined();
    expect(beta.concurrency).toBeUndefined();
    expect(Object.keys(beta.jobs)).toEqual(["detect", "tag", "mobile"]);
    const { detect, tag } = beta.jobs;
    expect(detect.if).toContain("github.repository == 'oscarbc96/parla'");
    expect(detect.if).toContain("!startsWith(github.event.head_commit.message, 'chore(main): release ')");
    expect(detect.environment).toBeUndefined();
    expect(detect.permissions).toEqual({ contents: "read" });
    expect(JSON.stringify(detect)).not.toContain("secrets.");
    expect(detect.outputs.components).toBe("${{ steps.changed.outputs.components }}");
    // Event values reach the script through env, never inline.
    const changed = detect.steps.find((st: any) => st.id === "changed");
    expect(changed.env.BEFORE).toBe("${{ github.event.before }}");
    expect(changed.run).not.toContain("github.event");
    expect(changed.run).toContain("release:beta-changed");
    expect(tag.needs).toBe("detect");
    expect(tag.if).toBe("needs.detect.outputs.components != '[]'");
    expect(tag.strategy["fail-fast"]).toBe(false);
    expect(tag.strategy.matrix.component).toBe("${{ fromJSON(needs.detect.outputs.components) }}");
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

  test("the mobile betas run after the tag job through mobile-beta.yml, with read permission only, in their own environments", () => {
    expect(beta.jobs.mobile.needs).toEqual(["detect", "tag"]);
    // Only after a successful desktop-changing run, under an explicit !cancelled().
    expect(beta.jobs.mobile.if).toContain("!cancelled()");
    expect(beta.jobs.mobile.if).toContain("needs.tag.result == 'success'");
    expect(beta.jobs.mobile.if).toContain("contains(fromJSON(needs.detect.outputs.components), 'desktop')");
    expect(beta.jobs.mobile.uses).toBe("./.github/workflows/mobile-beta.yml");
    expect(beta.jobs.mobile.permissions).toEqual({ contents: "read" });
    const mobile = Bun.YAML.parse(read(".github/workflows/mobile-beta.yml")) as any;
    expect(Object.keys(mobile.on)).toEqual(["workflow_call"]);
    expect(mobile.permissions).toEqual({ contents: "read" });
    for (const j of Object.values<any>(mobile.jobs)) expect(j.permissions).toBeUndefined();
    expect(mobile.jobs["android-store-beta"].environment).toBe("beta-android");
    expect(mobile.jobs["ios-store-beta"].environment).toBe("beta-ios");
    for (const job of ["android-store-beta", "ios-store-beta"]) {
      const steps = mobile.jobs[job].steps;
      expect(steps[0].id).toBe("secrets");
      for (const st of steps.slice(1)) expect(st.if, st.name).toBe("steps.secrets.outputs.ready == 'true'");
      // Secrets are tested for presence, never printed.
      expect(steps[0].run).not.toMatch(/echo[^\n]*\$\{?[A-Z_]*(KEY|PASSWORD|JSON|BASE64)\b/);
      expect(steps[0].run).toContain("::notice::");
    }
    expect(mobile.jobs["android-store-beta"].env.TRACK).toBe("${{ vars.PARLA_ANDROID_BETA_TRACK || 'internal' }}");
    const iosUpload = mobile.jobs["ios-store-beta"].steps.find((st: any) => st.name?.startsWith("Archive"));
    expect(iosUpload.env.PARLA_IOS_BETA).toBe("1");
    expect(read("mise-tasks/mobile/ios-store")).toContain("PARLA_IOS_BETA");
    // The release workflows no longer know the beta.
    for (const f of ["android-release.yml", "ios-release.yml"]) {
      const t = read(`.github/workflows/${f}`);
      expect(t, f).not.toContain("inputs.beta");
      expect(t, f).not.toContain("workflow_call");
      expect(t, f).not.toContain("-store-beta");
    }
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
    for (const [c, w] of [["desktop", "release-build.yml"], ["server", "release-server.yml"], ["web", "release-web.yml"], ["client-plugin-*", "release-client-plugin.yml"]]) {
      expect(task).toMatch(new RegExp(`${c.replace("*", "\\*")}\\) workflow=${w.replace(".", "\\.")} ;;`));
    }
  });

  test("every stable workflow publishes a beta tag as a prerelease and never as latest; beta groups never cancel", () => {
    const wf = (f: string) => read(`.github/workflows/${f}`);
    for (const f of ["release-server.yml", "release-web.yml", "release-client-plugin.yml"]) {
      const t = wf(f);
      const w = Bun.YAML.parse(t) as any;
      expect(t, f).toContain("--prerelease");
      expect(t, f).not.toMatch(/--latest(?!=false)/);
      for (const line of t.split("\n").filter((l) => /gh release (edit|create)/.test(l))) expect(line, f).toContain("--latest=false");
      // Only a pull request run is ever cancelled (or nothing), never a beta tag.
      expect(["false", "${{ github.event_name == 'pull_request' }}"], f).toContain(String(w.concurrency["cancel-in-progress"]));
    }
    for (const [f, g] of [["release-server.yml", "release-server-beta"], ["release-web.yml", "release-web-beta"]]) {
      expect((Bun.YAML.parse(wf(f)) as any).concurrency.group, f).toContain(`contains(github.ref_name, '-beta.') && '${g}'`);
    }
  });

  test("a plugin beta skips the changelog notes and the index, and drops itself without the signing key", () => {
    const w = Bun.YAML.parse(read(".github/workflows/release-client-plugin.yml")) as any;
    expect(w.jobs["update-index"].if).toContain("!contains(github.ref_name, '-beta.')");
    const notesStep = w.jobs.publish.steps.find((st: any) => st.name === "Release notes");
    expect(notesStep.if).toContain("!contains(github.ref_name, '-beta.')");
    const key = w.jobs.publish.steps.find((st: any) => st.id === "key");
    expect(key.run).toContain("gh release delete");
    expect(key.run).toContain("::notice::");
    const after = w.jobs.publish.steps.slice(w.jobs.publish.steps.indexOf(key) + 1);
    for (const st of after) expect(st.if, st.name).toContain("steps.key.outputs.ready == 'true'");
  });

  test("the mobile release workflows never start on a beta tag", () => {
    for (const [f, p] of [["android-release.yml", "android"], ["ios-release.yml", "ios"]]) {
      const w = Bun.YAML.parse(read(`.github/workflows/${f}`)) as any;
      expect(w.on.push.tags, f).toEqual([`${p}-v*`, `!${p}-v*-beta.*`]);
    }
  });

  test("stable and beta store builds number from the minutes since the epoch, so they grow together", () => {
    for (const [f, n] of [["android-release.yml", 1], ["ios-release.yml", 1], ["mobile-beta.yml", 2]] as const) {
      const t = read(`.github/workflows/${f}`);
      expect(t).not.toContain("github.run_number");
      expect(t.match(/PARLA_BUILD_NUMBER=\$\(\( \$\(date \+%s\) \/ 60 \)\)/g)!.length, f).toBe(n);
    }
  });
});
