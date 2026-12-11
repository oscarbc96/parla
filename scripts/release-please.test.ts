// Covers release-please-config.json, the release manifest and the workspace versions.
import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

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

  test("beta.yml ignores every desktop exclude-path that no beta build uses, and none that the mobile betas build from", () => {
    for (const p of config.packages["."]["exclude-paths"] as string[]) {
      const covered = ignored.some((g) => g === `${p}/**` || (g.endsWith("/**") && p.startsWith(g.slice(0, -2))));
      if (MOBILE.includes(p)) expect(covered, p).toBe(false);
      else expect(covered, p).toBe(true);
    }
    for (const g of ignored) for (const m of MOBILE) expect(g.startsWith(m), g).toBe(false);
  });

  test("beta.yml runs on main only, one non-cancelling group, skips the release PR merge, in the app token environment", () => {
    expect(beta.on.push.branches).toEqual(["main"]);
    expect(beta.on.push.tags).toBeUndefined();
    expect(beta.concurrency).toEqual({ group: "beta", "cancel-in-progress": false });
    expect(beta.jobs.tag.if).toContain("github.repository == 'oscarbc96/parla'");
    expect(beta.jobs.tag.if).toContain("!startsWith(github.event.head_commit.message, 'chore(main): release ')");
    expect(beta.jobs.tag.environment).toBe("ci-app");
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
    expect(beta.jobs.mobile.needs).toBe("tag");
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
    expect(beta.jobs.tag.env.MISE_TASK_RUN_AUTO_INSTALL).toBe("false");
    expect(beta.jobs.tag.env.MISE_AUTO_INSTALL).toBe("false");
    const mint = beta.jobs.tag.steps.find((st: any) => (st.uses ?? "").startsWith("actions/create-github-app-token@"));
    expect(mint.with["permission-pull-requests"]).toBe("read");
  });

  test("the beta task creates the draft before the tag and never prunes the tag it just made", () => {
    const task = read("mise-tasks/release/beta");
    expect(task.indexOf("gh release create")).toBeLessThan(task.indexOf("refs/tags/$tag"));
    expect(task).toContain('--current "$tag"');
    expect(task).toContain("matching-refs/heads/beta/");
  });

  test("stable and beta store builds number from the minutes since the epoch, so they grow together", () => {
    for (const [f, n] of [["android-release.yml", 1], ["ios-release.yml", 1], ["mobile-beta.yml", 2]] as const) {
      const t = read(`.github/workflows/${f}`);
      expect(t).not.toContain("github.run_number");
      expect(t.match(/PARLA_BUILD_NUMBER=\$\(\( \$\(date \+%s\) \/ 60 \)\)/g)!.length, f).toBe(n);
    }
  });
});
