import { describe, expect, test } from "bun:test";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { ignoredTests } from "./ignored-tests";

// Repo configuration and tooling: the mise pins, the nextest profiles and the
// hk hooks. Read from the source, as hk does not expose its resolved config
// offline.
const root = join(import.meta.dir, "..");
const read = (f: string) => readFileSync(join(root, f), "utf8");
const hk = read("hk.pkl");
// The wasm-bindgen release the browser app is pinned to; everything else follows it.
const WASM_BINDGEN = (Bun.TOML.parse(read("apps/web/Cargo.toml")) as any).target['cfg(target_arch = "wasm32")'].dependencies["wasm-bindgen"].slice(1) as string;

describe("tooling pins", () => {
  const tools = (Bun.TOML.parse(read("mise.toml")) as any).tools as Record<string, string | { version: string }>;
  test("every mise tool has an exact version", () => {
    for (const [name, v] of Object.entries(tools)) {
      const version = typeof v === "string" ? v : v.version;
      // Java pins include build metadata (`17.0.21+9`); still exact.
      expect(version, name).toMatch(/^\d+(\.\d+){1,3}([+-][0-9A-Za-z.+]+)?$/);
    }
  });
  test("rust is pinned to an exact patch version, so the CI caches keep their key", () => {
    // A floating patch (`1.100`) lets mise install a new patch the day it is
    // released: the mise tool cache then misses and Swatinem/rust-cache, which
    // hashes the installed Rust versions, stops matching what main saved.
    const rust = tools.rust as { version: string };
    expect(rust.version).toMatch(/^\d+\.\d+\.\d+$/);
  });
  test("nextest, cargo-deny and cargo-about come from release binaries, not cargo builds", () => {
    for (const n of ["nextest", "cargo-deny", "cargo-about"]) {
      const key = Object.keys(tools).find((k) => k.includes(n));
      expect(key, n).toBeDefined();
      expect(key!.startsWith("cargo:"), n).toBe(false);
    }
  });
  test("every tool installs a release binary, never a source build", () => {
    for (const k of Object.keys(tools)) {
      // core/vfox backends that also install prebuilt release archives.
      if (["rust", "bun", "cargo-binstall", "java", "android-sdk"].includes(k)) continue;
      // npm: only for JavaScript tools with no binary release (installed with Bun).
      expect(k, k).toMatch(/^(aqua|github|cargo|npm):/);
    }
    // cargo: tools resolve through cargo-binstall's prebuilt binaries.
    if (Object.keys(tools).some((k) => k.startsWith("cargo:"))) {
      expect(Object.keys(tools)).toContain("cargo-binstall");
      const settings = (Bun.TOML.parse(read("mise.toml")) as any).settings.cargo;
      expect(settings).toMatchObject({ binstall_quickinstall: true, binstall_only: true });
    }
    if (Object.keys(tools).some((k) => k.startsWith("npm:"))) {
      expect((Bun.TOML.parse(read("mise.toml")) as any).settings.npm.package_manager).toBe("bun");
    }
  });
});

describe("nextest profiles", () => {
  const cfg = Bun.TOML.parse(read(".config/nextest.toml")) as any;
  test("a hung test is killed in every profile", () => {
    for (const p of ["default", "ci", "perf"]) {
      expect(cfg.profile[p]["slow-timeout"]["terminate-after"], p).toBeGreaterThan(0);
    }
  });
  test("ci reports every failure and perf runs one test at a time", () => {
    expect(cfg.profile.ci["fail-fast"]).toBe(false);
    expect(cfg.profile.perf["test-threads"]).toBe(1);
    expect(read("mise.toml")).toContain("--profile perf --run-ignored ignored-only");
    expect(read(".github/workflows/ci.yml")).toContain(`mise run test -- --profile "$TEST_PROFILE" --locked`);
  });
});

describe("web view tests", () => {
  // Each `preview_probe` test starts a web view with its own GPU process.
  const cfg = Bun.TOML.parse(read(".config/nextest.toml")) as any;
  test("run one at a time in every profile", () => {
    expect(cfg["test-groups"]?.["web-views"]?.["max-threads"]).toBe(1);
    // Every profile inherits the overrides of `default`, after its own.
    expect(cfg.profile.default.overrides?.[0]).toEqual({ filter: "binary(preview_probe)", "test-group": "web-views" });
    for (const [name, profile] of Object.entries<any>(cfg.profile)) {
      const own = name === "default" ? profile.overrides.slice(1) : (profile.overrides ?? []);
      expect(own.filter((o: any) => "test-group" in o), name).toEqual([]);
    }
  });
});

describe("test:perf selection", () => {
  // `--run-ignored ignored-only` alone would run every ignored test, hand-run
  // and platform-ignored ones too. An ignore reason starting with "perf:" is
  // what puts a test in test:perf, and the perf profile's filter must list
  // exactly those.
  const cfg = Bun.TOML.parse(read(".config/nextest.toml")) as any;
  const sources = ["apps/desktop", "apps/web", "crates/{core,desktop,plugins,mobile,tools,providers}"]
    .flatMap((dir) => [...new Bun.Glob(`${dir}/**/*.rs`).scanSync({ cwd: root })])
    .filter((file) => !file.split(/[\\/]/).includes("target"));
  const ignored = sources.flatMap((file) => ignoredTests(read(file)).map((t) => ({ ...t, file })));

  const packageOf = (file: string): string => {
    let dir = dirname(file);
    while (!existsSync(join(root, dir, "Cargo.toml"))) dir = dirname(dir);
    return (Bun.TOML.parse(read(join(dir, "Cargo.toml"))) as any).package.name;
  };

  test("every ignored test says why", () => {
    expect(ignored.filter((t) => t.reason === null).map((t) => `${t.file}:${t.line}`)).toEqual([]);
  });

  test("the filter selects exactly the ignored tests whose reason starts with perf:", () => {
    const marked = ignored.filter((t) => t.reason?.startsWith("perf:")).map((t) => `${packageOf(t.file)} ${t.fn}`);
    const filter = String(cfg.profile.perf["default-filter"]);
    const term = /\(package\((\w+)\) & test\(\/\(\^\|::\)(\w+)\$\/\)\)/g;
    const listed = [...filter.matchAll(term)].map((m) => `${m[1]} ${m[2]}`);
    expect(marked.length).toBeGreaterThan(0);
    expect(listed.sort()).toEqual(marked.sort());
    // Nothing else may widen the filter: only those terms, joined by `|`.
    expect(filter.replace(term, "").replace(/[|\s]/g, "")).toBe("");
  });

  test("perf reports every failure", () => {
    expect(cfg.profile.perf["fail-fast"]).toBe(false);
  });
});

describe("repo tooling tests", () => {
  // The repo scripts are Unix tooling (fake `gh` shebang scripts, `:`-joined
  // PATHs, GNU tar, the macOS release tasks), and the Linux job runs them, so
  // the Windows test job skips them instead of failing on them.
  test("test:repo runs bun test and skips itself on Windows", () => {
    const task = (Bun.TOML.parse(read("mise.toml")) as any).tasks["test:repo"];
    expect(task.run).toBe("bun test ./scripts");
    expect(task.run_windows).toMatch(/^echo /);
  });
});

describe("hooks", () => {
  test("lint leaves clippy to its own gate; the pre-commit clippy stays", () => {
    expect(read("mise.toml")).toContain('"hk check --all --skip-step cargo_clippy"');
    expect(read("mise.toml")).toContain('"gitleaks git --redact --no-banner"');
    expect(hk).toContain('["cargo_clippy"] = (Builtins.cargo_clippy) { glob = List("**/*.rs"');
    expect(hk).toContain('["gitleaks"] = (Builtins.gitleaks) { scan = "staged" }');
  });
  test("shellcheck, jq, commit-msg and the denylist are wired", () => {
    for (const s of ["Builtins.shellcheck", "jq empty {{files}}", "SHELLCHECK_OPTS", '["commit-msg"]', "scripts/commit-msg.ts", "scripts/denylist-check.sh"]) {
      expect(hk, s).toContain(s);
    }
  });
  test("pre-push steps go through the ref filter, and no script disables hooks", () => {
    const pre = hk.slice(hk.indexOf('["pre-push"]'), hk.indexOf('["check"]'));
    expect(pre.match(/scripts\/push-refs\.ts/g)?.length).toBe(2);
    for (const f of ["scripts/push-refs.ts", "scripts/changes.ts"]) {
      expect(read(f), f).not.toMatch(/HK\s*:/);
    }
  });
});

const stepGlob = (name: string) => {
  const i = hk.indexOf(`["${name}"]`);
  expect(i, `${name} step exists`).toBeGreaterThan(-1);
  const line = hk.slice(i, hk.indexOf("\n", i + 1) + 400);
  const m = line.match(/glob\s*=\s*(List\([^)]*\)|"[^"]*")/);
  return m ? m[1] : "";
};

describe("hk globs", () => {
  test("Rust steps only see Rust inputs", () => {
    for (const s of ["cargo_fmt", "cargo_clippy"]) {
      const g = stepGlob(s);
      expect(g, s).toContain("**/*.rs");
      expect(g, s).toContain("Cargo.toml");
      expect(g, s).toContain("Cargo.lock");
      expect(g, s).not.toContain("site");
    }
  });
  test("taplo and actionlint have precise globs", () => {
    expect(stepGlob("taplo")).toContain("**/*.toml");
    expect(stepGlob("actionlint")).toContain(".github/workflows/");
  });
  test("site and translation steps only see their paths", () => {
    expect(stepGlob("site")).toContain("site/**");
    expect(stepGlob("site_translations")).toContain("i18n/**");
    expect(stepGlob("recon_check")).toContain("docs/providers/");
    expect(stepGlob("visual_baselines")).toContain("crates/desktop/ui_testing/baselines/**");
  });
  test("the image steps see PNGs", () => {
    // hk drops binary files unless a step allows them, so without this a change
    // that only touches PNGs skips the size and freshness checks.
    for (const name of ["site_shots", "visual_baselines"]) {
      const from = hk.indexOf(`["${name}"]`);
      const step = hk.slice(from, hk.indexOf("\n  }", from));
      expect(step, name).toContain("allow_binary = true");
    }
  });
  test("pre-push goes through the change mapping, not a blanket test run", () => {
    const pre = hk.slice(hk.indexOf('["pre-push"]'), hk.indexOf('["check"]'));
    expect(pre).toContain("bun scripts/changes.ts --base origin/main --head {sha} --run");
    expect(pre).not.toContain('check = "mise run test"');
  });
});

describe("workflow tool installs", () => {
  test("every mise-action install_args names a tool exactly as mise.toml pins it", () => {
    // A short name (`minisign`) installs a tool mise.toml does not activate
    // (it pins `aqua:jedisct1/minisign`), so the task then cannot find it.
    const { readdirSync, readFileSync } = require("node:fs") as typeof import("node:fs");
    const { join } = require("node:path") as typeof import("node:path");
    const root = join(import.meta.dir, "..");
    const tools = Object.keys((Bun.TOML.parse(readFileSync(join(root, "mise.toml"), "utf8")) as any).tools);
    const dir = join(root, ".github", "workflows");
    const bad: string[] = [];
    for (const f of readdirSync(dir)) {
      for (const m of readFileSync(join(dir, f), "utf8").matchAll(/install_args:\s*([^\n#]+)/g)) {
        for (const name of m[1].trim().split(/\s+/)) {
          if (name.startsWith("$")) continue;
          if (!tools.includes(name)) bad.push(`${f}: ${name}`);
        }
      }
    }
    expect(bad).toEqual([]);
  });
});

describe("setup action", () => {
  // Swatinem/rust-cache keys on `rustup toolchain list`, so a toolchain the
  // runner image ships beside mise's pin would join the Cargo cache key and
  // change it whenever the image is updated.
  const action = Bun.YAML.parse(read(".github/actions/setup/action.yml")) as any;
  const steps: any[] = action.runs.steps;
  const at = (pred: (s: any) => boolean) => steps.findIndex(pred);
  const mise = at((s) => (s.uses ?? "").startsWith("jdx/mise-action"));
  const cache = at((s) => (s.uses ?? "").startsWith("Swatinem/rust-cache"));
  const prune = at((s) => /rustup toolchain uninstall/.test(s.run ?? ""));

  test("a step uninstalls every toolchain but the pinned one", () => {
    expect(prune).toBeGreaterThan(-1);
    expect(steps[prune].name).toBe("Keep only the pinned Rust toolchain");
    expect(steps[prune].if).toBe("inputs.rust == 'true'");
    expect(steps[prune].shell).toBe("bash");
    // An empty active toolchain must fail the step, not uninstall them all.
    expect(steps[prune].run).toContain("::error::");
    expect(steps[prune].run).toMatch(/\[ -z "\$keep" \]/);
  });

  test("only full installs use the mise cache, so each runner image has one entry", () => {
    // mise-action hashes install_args into its key: a `tools: bun` job used to
    // save a second, bun-only entry per OS beside the full one.
    expect(steps[mise].with.install_args).toBe("${{ inputs.tools }}");
    // Rust jobs skip it too: the entry is mostly the toolchain (700 MB per
    // image), and downloading that is as fast as restoring it.
    expect(steps[mise].with.cache).toBe("${{ inputs.tools == '' && inputs.rust != 'true' }}");
  });

  test("it runs after mise installs the tools and before the Cargo cache", () => {
    expect(mise).toBeGreaterThan(-1);
    expect(cache).toBeGreaterThan(-1);
    expect(prune).toBeGreaterThan(mise);
    expect(prune).toBeLessThan(cache);
  });
});

describe("Cargo cache quota", () => {
  const ci = Bun.YAML.parse(read(".github/workflows/ci.yml")) as any;
  const action = Bun.YAML.parse(read(".github/actions/setup/action.yml")) as any;
  const setupWith = (job: string) => ci.jobs[job].steps.find((s: any) => s.uses === "./.github/actions/setup").with;

  test("the plugins workspaces are cached by default and skipped by the jobs that never build them", () => {
    expect(action.inputs["rust-cache-plugins"].default).toBe("true");
    const rustCaches: any[] = action.runs.steps.filter((s: any) => s.name?.startsWith("Cache Cargo"));
    const withPlugins = rustCaches.filter((s) => String(s.with.workspaces).includes("plugins/client"));
    expect(withPlugins).toHaveLength(1);
    expect(withPlugins[0].if).toContain("inputs.rust-cache-plugins == 'true'");
    const lean = rustCaches.find((s) => s.name === "Cache Cargo (without the client plugins)");
    expect(lean.if).toContain("inputs.rust-cache-plugins != 'true'");
    expect(String(lean.with.workspaces)).not.toContain("plugins/client");
    for (const job of ["web-check", "web-test-browser", "web-build"]) {
      expect(setupWith(job)["rust-cache-plugins"], job).toBe("false");
    }
    expect(setupWith("test")["rust-cache-plugins"]).toBeUndefined();
    expect(setupWith("ui")["rust-cache-plugins"]).toBeUndefined();
  });

  test("web-check, web-test-browser and web-build share one cache key and only web-build saves it", () => {
    // web-dist.yml restores the same `web-build` key.
    for (const job of ["web-check", "web-test-browser", "web-build"]) {
      expect(setupWith(job)["rust-cache-key"], job).toBe("web-build");
    }
    expect(setupWith("web-build")["rust-cache-save"]).toBeUndefined();
    expect(setupWith("web-check")["rust-cache-save"]).toBe("false");
    expect(setupWith("web-test-browser")["rust-cache-save"]).toBe("false");
  });
});

describe("cache quota: no entry nobody restores", () => {
  const action = Bun.YAML.parse(read(".github/actions/setup/action.yml")) as any;
  const wfSetup = (file: string, job: string) =>
    (Bun.YAML.parse(read(`.github/workflows/${file}`)) as any).jobs[job].steps.find(
      (s: any) => s.uses === "./.github/actions/setup",
    ).with;

  test("the setup action can skip saving the mise cache, and only main saves it", () => {
    expect(action.inputs["mise-cache-save"].default).toBe("true");
    const mise = action.runs.steps.find((s: any) => (s.uses ?? "").startsWith("jdx/mise-action"));
    expect(mise.with.cache_save).toBe("${{ github.ref == 'refs/heads/main' && inputs.mise-cache-save == 'true' }}");
  });

  test("the release Linux and Windows legs restore the mise cache but never save one (1.7 GB of entries only releases read)", () => {
    expect(wfSetup("release-build.yml", "linux-build")["mise-cache-save"]).toBe("false");
    expect(wfSetup("release-build.yml", "windows-build")["mise-cache-save"]).toBe("false");
  });

  test("the bridge job restores the android job's Cargo entry instead of saving its own 581 MB one", () => {
    const b = wfSetup("mobile-bindings.yml", Object.keys((Bun.YAML.parse(read(".github/workflows/mobile-bindings.yml")) as any).jobs)[0]);
    const a = wfSetup("android.yml", "android");
    expect(b["rust-cache-key"]).toBe(a["rust-cache-key"]);
    expect(b["rust-cache-save"]).toBe("false");
    expect(a["rust-cache-save"]).toBeUndefined();
  });

  test("the stamps workflow does not save a mise cache: its rust+bun entry (715 MB) is read by nobody else", () => {
    const steps = (Bun.YAML.parse(read(".github/workflows/stamps.yml")) as any).jobs.stamps.steps as any[];
    const mise = steps.find((s) => (s.uses ?? "").startsWith("jdx/mise-action"));
    expect(mise.with.cache).toBe(false);
  });

  test("no job saves a mise cache: the lint job's full install (714 MB) took the repo past its 10 GB quota", () => {
    const wfs = new Bun.Glob("*.yml").scanSync(".github/workflows");
    for (const f of wfs) {
      const jobs = (Bun.YAML.parse(read(`.github/workflows/${f}`)) as any).jobs ?? {};
      for (const [name, j] of Object.entries(jobs) as [string, any][]) {
        for (const s of j.steps ?? []) {
          if (s.uses !== "./.github/actions/setup") continue;
          const w = s.with ?? {};
          const caches = (w.tools ?? "") === "" && w.rust !== "true";
          if (caches) expect(w["mise-cache-save"], `${f} ${name}`).toBe("false");
        }
      }
    }
  });

  test("every job builds without debug info: it was most of the server entry (1226 to 491 MB) and the quota is full", () => {
    expect(action.inputs["debug-info"].default).toBe("0");
    const settings = action.runs.steps.find((s: any) => s.name === "Cargo settings");
    expect(settings.env.DEBUG_INFO).toBe("${{ inputs.debug-info }}");
    expect(settings.run).toContain('CARGO_PROFILE_DEV_DEBUG=$DEBUG_INFO');
    expect(settings.run).toContain('CARGO_PROFILE_TEST_DEBUG=$DEBUG_INFO');
    expect(wfSetup("server.yml", "server")["debug-info"]).toBeUndefined();
  });

  test("release-build.yml never saves a mise cache: the package and publish jobs saved 712 MB entries on main", () => {
    const steps = Object.values((Bun.YAML.parse(read(".github/workflows/release-build.yml")) as any).jobs).flatMap(
      (j: any) => j.steps ?? [],
    ) as any[];
    const mises = steps.filter((s) => (s.uses ?? "").startsWith("jdx/mise-action"));
    expect(mises.length).toBeGreaterThan(0);
    for (const s of mises) expect(s.with.cache, s.name).toBe(false);
  });

  test("the server job skips the root workspace Cargo cache: it builds only apps/server, whose own entry stays", () => {
    const w = wfSetup("server.yml", "server");
    expect(w["rust-cache"]).toBe("false");
    expect(w["rust-cache-server"]).toBe("true");
    const server = action.runs.steps.find((s: any) => s.name === "Cache Cargo (server)");
    expect(server.if).not.toContain("inputs.rust-cache ==");
  });
});

describe("the server job tests PostgreSQL as well as SQLite", () => {
  const job = (Bun.YAML.parse(read(".github/workflows/server.yml")) as any).jobs.server;

  test("a PostgreSQL service pinned by digest, named to the tests by its URL", () => {
    expect(job.services.postgres.image).toMatch(/^postgres:15@sha256:[0-9a-f]{64}$/);
    expect(job.env.PARLA_TEST_POSTGRES_URL).toContain(`:${job.services.postgres.env.POSTGRES_PASSWORD}@`);
  });

  test("the suite runs once per backend", () => {
    const runs = job.steps.filter((s: any) => s.run === "mise run server:test");
    expect(runs.map((s: any) => s.env?.PARLA_TEST_BACKEND)).toEqual([undefined, "postgres"]);
  });
});

describe("packaging runs in release-build.yml, not ci.yml", () => {
  const ci = Bun.YAML.parse(read(".github/workflows/ci.yml")) as any;
  const setup = Bun.YAML.parse(read(".github/actions/setup/action.yml")) as any;
  const release = Bun.YAML.parse(read(".github/workflows/release-build.yml")) as any;

  test("ci.yml has no package job, output or cache entry", () => {
    expect(ci.jobs.package).toBeUndefined();
    expect(ci.jobs["ci-ok"].needs).not.toContain("package");
    expect(ci.jobs.changes.outputs.package).toBeUndefined();
    expect(read(".github/workflows/ci.yml")).not.toContain("package-fast");
    expect(setup.inputs["release-profile"]).toBeUndefined();
    expect(read(".github/actions/setup/action.yml")).not.toContain("CARGO_PROFILE_RELEASE");
  });

  test("a pull request that changes a packaging input runs the release build", () => {
    const paths = release.on.pull_request.paths as string[];
    for (const p of [
      "apps/desktop/macos/**",
      "assets/icons/app/**",
      "mise-tasks/release/**",
      ".github/actions/**",
      "apps/desktop/Cargo.toml",
      "apps/desktop/build.rs",
      "crates/desktop/plugin_runtime/Cargo.toml",
      "crates/desktop/plugin_runtime/build.rs",
      ".github/workflows/release.yml",
      ".github/workflows/release-build.yml",
    ]) {
      expect(paths, p).toContain(p);
    }
    // The root manifests are exercised by CI's own builds; the packaging path
    // filter lists the app's manifest only.
    for (const p of ["Cargo.toml", "Cargo.lock", "mise.toml"]) expect(paths, p).not.toContain(p);
  });

  test("a dispatch runs every part, like a push to main", () => {
    const map = ci.jobs.changes.steps.find((s: any) => s.id === "map");
    expect(map.run).toMatch(/\[ "\$EVENT" != pull_request \]/);
    expect(map.run).toMatch(/\[ "\$EVENT" = push \]/);
    expect(map.run).toContain("--all-unless-stamps");
    expect(map.run).toMatch(/elif[^\n]*\n\s*bun scripts\/changes.ts --base "\$BASE_SHA" --all --github-output/);
  });
});

describe("nightly CI and release PRs", () => {
  const ci = Bun.YAML.parse(read(".github/workflows/ci.yml")) as any;

  test("a nightly run does everything, in its own queue", () => {
    // Not a push or a pull request, so `changes` passes --all.
    expect(ci.on.schedule).toEqual([{ cron: "23 2 * * *" }]);
    // A group keeps one pending run: a nightly in the main queue would replace a pending push run.
    expect(ci.concurrency.group).toContain("github.event_name == 'schedule' && '-nightly'");
  });

  test("changes exports version_only and reads the branch only for same-repository pull requests", () => {
    expect(ci.jobs.changes.outputs.version_only).toBe("${{ steps.map.outputs.version_only }}");
    const map = ci.jobs.changes.steps.find((s: any) => s.id === "map");
    expect(map.env.HEAD_REF).toBe("${{ github.event.pull_request.head.repo.full_name == github.repository && github.head_ref || '' }}");
    expect(map.run).toContain('--head-ref "$HEAD_REF"');
  });

  test("a pull request is diffed against the base its merge commit was built on", () => {
    // `pull_request.base.sha` can be older than the main that was merged, which
    // would count main's own commits as the pull request's changes.
    const map = ci.jobs.changes.steps.find((s: any) => s.id === "map");
    expect(map.run).toContain("bun scripts/changes.ts --base 'HEAD^1' --head-ref \"$HEAD_REF\" --github-output");
  });
});

describe("lean pushes to main", () => {
  const ci = Bun.YAML.parse(read(".github/workflows/ci.yml")) as any;

  test("changes exports lean, and the PR-only jobs skip when it is true", () => {
    expect(ci.jobs.changes.outputs.lean).toBe("${{ steps.map.outputs.lean }}");
    expect(ci.jobs.lint.if).toBe("needs.changes.outputs.lean != 'true'");
    for (const job of ["ui", "web-check", "web-test-browser"]) {
      expect(ci.jobs[job].if, job).toBe("needs.changes.outputs.rust == 'true' && needs.changes.outputs.lean != 'true'");
    }
  });

  test("the jobs that save caches on main are not gated on lean", () => {
    // test (the per-OS `rust` entries), web-build (the shared web entry), site
    // (Turborepo and Bun downloads). deps runs through its empty matrix.
    expect(ci.jobs.test.if).toBe("needs.changes.outputs.rust == 'true'");
    expect(ci.jobs["web-build"].if).toBe("needs.changes.outputs.rust == 'true'");
    expect(ci.jobs.site.if).toBe("needs.changes.outputs.site == 'true'");
  });
});

describe("site turbo tasks", () => {
  // turbo.json is JSONC: drop the comment lines before parsing.
  const turbo = JSON.parse(
    read("site/turbo.json")
      .split("\n")
      .filter((l) => !l.trimStart().startsWith("//"))
      .join("\n"),
  ) as { tasks: Record<string, { cache?: boolean; inputs?: string[]; env?: string[]; outputs?: string[]; dependsOn?: string[] }> };
  const { build, lighthouse } = turbo.tasks;

  test("verify is never replayed from the cache", () => {
    // A fresh type and link check every time.
    expect(turbo.tasks.verify!.cache).toBe(false);
  });

  test("lighthouse is cached, so an unchanged site skips the audits", () => {
    expect(lighthouse.cache).not.toBe(false);
    expect(lighthouse.dependsOn).toEqual(["build"]);
    expect(lighthouse.outputs).toEqual([]);
  });

  test("lighthouse hashes everything the build does, plus its own config and server", () => {
    // A cached pass must not survive a change to the built site or the budgets.
    const inputs = lighthouse.inputs ?? [];
    expect(build.inputs!.filter((i) => !inputs.includes(i))).toEqual([]);
    expect(inputs).toContain("lighthouserc.cjs");
    expect(inputs).toContain("scripts/serve-dist.ts");
    expect(lighthouse.env).toEqual(build.env);
  });

  test("the CI turbo cache key covers the lighthouse config and server", () => {
    const key = read(".github/workflows/ci.yml").match(/key: turbo-.*/)![0];
    expect(key).toContain("'site/lighthouserc.cjs'");
    expect(key).toContain("'site/scripts/serve-dist.ts'");
  });
});

describe("ci matrices", () => {
  // `fromJSON(version_only == 'true' && '<Linux legs>' || '<all legs>')`.
  const legsOf = (job: any): any[][] => {
    const expr = String(job.strategy.matrix.include);
    expect(expr).toContain("needs.changes.outputs.version_only == 'true'");
    return expr.match(/'(\[[^']*\])'/g)!.map((x) => JSON.parse(x.slice(1, -1)));
  };
  const ci = Bun.YAML.parse(read(".github/workflows/ci.yml")) as any;
  const nextest = Bun.TOML.parse(read(".config/nextest.toml")) as any;
  const setupOf = (job: any) => job.steps.find((s: any) => s.uses === "./.github/actions/setup");

  test("the Rust job is `test` (legs test-<os>) and the dependency job is `deps`", () => {
    expect(ci.jobs.rust).toBeUndefined();
    expect(ci.jobs.deny).toBeUndefined();
    expect(ci.jobs.test.name).toBe("test-${{ matrix.os }}");
    expect(ci.jobs.deps.name).toBe("deps-${{ matrix.ecosystem }}");
    expect(ci.jobs["ci-ok"].needs).toEqual(["changes", "lint", "deps", "test", "ui", "site", "web-check", "web-test-browser", "web-build"]);
    expect(read(".github/workflows/ci.yml")).not.toContain("cargo-deny");
  });

  test("deps runs one leg per changed ecosystem, listed by changes", () => {
    expect(ci.jobs.changes.outputs.deps).toBe("${{ steps.map.outputs.deps }}");
    expect(ci.jobs.deps.strategy.matrix.ecosystem).toBe("${{ fromJSON(needs.changes.outputs.deps) }}");
    // An empty matrix is an error, so no leg means no job.
    expect(ci.jobs.deps.if).toBe("needs.changes.outputs.deps != '[]'");
    const step = (n: string) => ci.jobs.deps.steps.find((s: any) => s.name === n);
    expect(step("Cargo deny").if).toBe("matrix.ecosystem == 'rust'");
    expect(step("Cargo deny").run).toBe("mise exec -- cargo deny check");
    expect(step("Site audit and licenses").if).toBe("matrix.ecosystem == 'site'");
    expect(step("Site audit and licenses").run).toBe("mise run deny:site");
  });

  test("deny:site audits, installs and checks every npm license against deny.toml", () => {
    const tasks = (Bun.TOML.parse(read("mise.toml")) as any).tasks;
    expect(tasks["deny:site"].depends).toEqual(["site:install"]);
    expect(tasks["deny:site"].run[0]).toMatch(/^bun audit/);
    expect(tasks["deny:site"].run[1]).toBe("bun pm licenses --json | bun ../scripts/site-licenses.ts");
    expect(tasks["deny:rust"].run).toBe("cargo deny check");
    expect(tasks.deny.depends).toEqual(["deny:rust", "deny:site"]);
  });

  test("test runs the full suite on Linux, and only the OS-specific crates on macOS and Windows", () => {
    const [versionOnly, include] = legsOf(ci.jobs.test);
    expect(ci.jobs.test.strategy.matrix.os).toBeUndefined();
    expect(include).toEqual([
      { os: "ubuntu-latest", "test-profile": "ci", visual: false },
      { os: "macos-latest", "test-profile": "ci-macos", visual: true },
      { os: "windows-latest", "test-profile": "ci-windows", visual: false },
    ]);
    // A version-only release PR runs Linux alone.
    expect(versionOnly).toEqual([include[0]]);
    const steps = ci.jobs.test.steps.map((s: any) => s.run ?? "");
    expect(steps).toContain("mise run clippy");
    const test = ci.jobs.test.steps.find((s: any) => s.name === "Test");
    expect(test.env.TEST_PROFILE).toBe("${{ matrix.test-profile }}");
    expect(test.run).toBe('mise run test -- --profile "$TEST_PROFILE" --locked');
    // Windows runs steps in PowerShell, where "$TEST_PROFILE" is an empty
    // PowerShell variable, not the env var: nextest then gets `--profile ''`.
    expect(test.shell).toBe("bash");
  });

  test("macOS renders inside its test job, Linux and Windows in their own ui job", () => {
    // macOS runners are scarce, so one job compiles the tree once there. Only `ci-ok` is required.
    // The partitions of one OS must cover the whole suite: 1/n to n/n.
    const [versionOnly, legs] = legsOf(ci.jobs.ui);
    expect(versionOnly.map((l: any) => l.os)).toEqual(["ubuntu-latest"]);
    expect(legs.map((l) => `${l.os} ${l.partition}`)).toEqual([
      "ubuntu-latest count:1/1",
      "windows-latest count:1/2",
      "windows-latest count:2/2",
    ]);
    expect(ci.jobs.ui.steps.find((s: any) => s.name === "Visual tests").run).toBe('mise run test:visual -- --partition "$PARTITION"');
    for (const s of ci.jobs.ui.steps.filter((s: any) => /test:(visual|e2e)/.test(s.run ?? ""))) expect(s.shell).toBe("bash");
    const include = legsOf(ci.jobs.test)[1];
    expect(include.filter((e: any) => e.visual).map((e: any) => e.os)).toEqual(["macos-latest"]);
    const steps: any[] = ci.jobs.test.steps;
    const names = steps.map((s) => s.name);
    expect(names.indexOf("Test")).toBeLessThan(names.indexOf("Visual tests"));
    expect(names.indexOf("Visual tests")).toBeLessThan(names.indexOf("E2E tests"));
    for (const [name, run] of [["Visual tests", "mise run test:visual"], ["E2E tests", "mise run test:e2e"]]) {
      const step = steps.find((s) => s.name === name);
      expect(step.run).toBe(run);
      // Windows' default shell is PowerShell.
      expect(step.shell).toBe("bash");
      // Pushes to main only save caches (lean), and a failed test must not hide them.
      expect(step.if).toBe("${{ !cancelled() && matrix.visual && needs.changes.outputs.lean != 'true' }}");
    }
    expect(setupOf(ci.jobs.test).with.vulkan).toBeUndefined();
  });

  test("the jobs that share the `rust` cache entry use the same test build settings", () => {
    const baselines = Bun.YAML.parse(read(".github/workflows/visual-baselines.yml")) as any;
    for (const job of [ci.jobs.test, ci.jobs.ui, baselines.jobs.render]) {
      expect(setupOf(job).with["rust-cache-key"]).toBe("rust");
      expect(setupOf(job).with["test-build"]).toBe("true");
    }
    // The settings live in a config file rust-cache does not hash: a CARGO_* variable stands for it in the key.
    const action = Bun.YAML.parse(read(".github/actions/setup/action.yml")) as any;
    const steps: any[] = action.runs.steps;
    const at = steps.findIndex((s) => s.name === "Cargo settings for test builds");
    expect(steps[at].if).toBe("inputs.rust == 'true' && inputs.test-build == 'true'");
    expect(steps[at].run).toContain("CARGO_TEST_BUILD=");
    expect(at).toBeLessThan(steps.findIndex((s) => (s.uses ?? "").startsWith("Swatinem/rust-cache")));
  });

  test("the visual tasks resolve the same dependency features as `test`", () => {
    // `-p ui_testing` resolves fewer features, so Cargo built the GPUI stack a second time.
    const tasks = (Bun.TOML.parse(read("mise.toml")) as any).tasks;
    for (const t of ["test:visual", "test:visual:update", "test:visual:shots", "test:e2e"]) {
      expect(tasks[t].run, t).toContain("nextest run --workspace --features ui_testing/");
      expect(tasks[t].run, t).toContain(" --test ");
    }
  });

  test("ui restores the test job's Cargo cache for its OS and never saves its own", () => {
    // One debug entry per OS: test (a superset of what ui builds) saves it,
    // under the key `rust` (the job's old id) so main's entries still serve.
    expect(setupOf(ci.jobs.test).with["rust-cache-key"]).toBe("rust");
    expect(setupOf(ci.jobs.ui).with["rust-cache-key"]).toBe("rust");
    expect(setupOf(ci.jobs.ui).with["rust-cache-save"]).toBe("false");
  });

  test("ci-macos reports every failure and is killed when hung, like ci", () => {
    const p = nextest.profile["ci-macos"];
    expect(p["fail-fast"]).toBe(false);
    expect(p["slow-timeout"]).toEqual(nextest.profile.ci["slow-timeout"]);
  });

  // The packages whose source or Cargo.toml matches `code`.
  // The server crates (crates/server) are a separate workspace, never built by the root CI.
  const packagesWith = (code: RegExp) => {
    const { execSync } = require("node:child_process") as typeof import("node:child_process");
    const files = execSync(`git ls-files 'crates/**/*.rs' 'crates/**/Cargo.toml' 'apps/desktop/**/*.rs' 'apps/desktop/Cargo.toml' ':!crates/server'`, { cwd: root, encoding: "utf8" })
      .split("\n")
      .filter(Boolean)
      .filter((f) => code.test(read(f)));
    const crateOf = (f: string) => f.match(/^(crates\/(?:providers\/[^/]+|core|desktop|plugins|mobile|tools)\/[^/]+|apps\/desktop)\//)![1];
    return [...new Set(files.map(crateOf))].map(
      (dir) => (Bun.TOML.parse(read(`${dir}/Cargo.toml`)) as any).package.name as string,
    );
  };
  const missingFrom = (profile: string, packages: string[]) => {
    const filter: string = nextest.profile[profile]["default-filter"];
    return packages.filter((p) => !filter.includes(`package(${p})`));
  };

  test("ci-macos runs every crate with macOS-only code, so no test runs nowhere", () => {
    const packages = packagesWith(/target_os = "macos"/);
    expect(packages.length).toBeGreaterThan(0);
    expect(missingFrom("ci-macos", packages)).toEqual([]);
  });

  test("ci-windows reports every failure and is killed when hung, like ci", () => {
    const p = nextest.profile["ci-windows"];
    expect(p["fail-fast"]).toBe(false);
    expect(p["slow-timeout"]).toEqual(nextest.profile.ci["slow-timeout"]);
  });

  // Code gated on Windows, or on Unix (Windows takes the other branch), and
  // Windows-only dependencies: `cfg(windows)`, `cfg!(unix)`, `cfg_attr(windows, ..)`,
  // `cfg(not(unix))`, `target_os = "windows"`, `target_family = "unix"`.
  test("ci-windows runs every crate with Windows- or Unix-gated code, so no test runs nowhere", () => {
    const packages = packagesWith(
      /cfg(?:_attr)?!?\(\s*(?:(?:all|any|not)\(\s*)*(?:windows|unix)\b|target_os = "windows"|target_family = "(?:windows|unix)"/,
    );
    expect(packages.length).toBeGreaterThan(0);
    expect(missingFrom("ci-windows", packages)).toEqual([]);
  });
});

// Only runs on main save a cache, like the Cargo cache: pull requests and tags
// restore main's entries. A PR used to save its own mise, Bun and Turborepo
// entries, which only served that PR and pushed main's out of the repo quota.
describe("only main saves the mise, Bun and Turborepo caches", () => {
  const MAIN = "${{ github.ref == 'refs/heads/main' }}";
  const files = [".github/actions/setup/action.yml", ...readdirSync(join(root, ".github/workflows")).map((f) => `.github/workflows/${f}`)];
  const stepsOf = (doc: any): any[] =>
    doc.runs ? doc.runs.steps : Object.values(doc.jobs ?? {}).flatMap((j: any) => j.steps ?? []);
  const all = files.flatMap((f) => stepsOf(Bun.YAML.parse(read(f))).map((s: any) => [f, s] as const));
  const uses = (prefix: string) => all.filter(([, s]) => (s.uses ?? "").startsWith(prefix));

  test("no step uses actions/cache, which saves on every run", () => {
    expect(uses("actions/cache@").map(([f, s]) => `${f}: ${s.name}`)).toEqual([]);
  });

  test("every cache save runs only on main", () => {
    const saves = uses("actions/cache/save@");
    expect(saves.length).toBe(3);
    for (const [f, s] of saves) expect(`${f}: ${s.if}`).toContain("github.ref == 'refs/heads/main'");
  });

  test("Bun downloads and Turborepo restore before they save", () => {
    const keyed = (path: string) => all.filter(([, s]) => s.with?.path === path).map(([, s]) => s.uses.split("@")[0]);
    expect(keyed("~/.bun/install/cache")).toEqual(["actions/cache/restore", "actions/cache/save"]);
    expect(keyed("site/.turbo/cache")).toEqual(["actions/cache/restore", "actions/cache/save"]);
  });

  test("mise-action saves its tool cache only on main", () => {
    for (const [f, s] of uses("jdx/mise-action@")) {
      if (s.with?.cache === false || s.with?.cache === "false") continue;
      // The setup action also honours its `mise-cache-save` opt-out.
      const ok = [MAIN, "${{ github.ref == 'refs/heads/main' && inputs.mise-cache-save == 'true' }}"];
      expect(ok, `${f}: ${s.with?.cache_save}`).toContain(s.with?.cache_save);
    }
  });
});

describe("setup action cache and packages", () => {
  const action = Bun.YAML.parse(read(".github/actions/setup/action.yml")) as any;
  const step = (pred: (s: any) => boolean) => action.runs.steps.find(pred);

  test("only main saves, and a job can opt out to restore another job's entry", () => {
    expect(action.inputs["rust-cache-save"].default).toBe("true");
    const cache = step((s) => (s.uses ?? "").startsWith("Swatinem/rust-cache"));
    expect(cache.with["save-if"]).toBe("${{ github.ref == 'refs/heads/main' && inputs.rust-cache-save == 'true' }}");
  });

  test("Linux gets a software Vulkan driver only when a job asks for it", () => {
    const apt = step((s) => s.name === "Install Linux system packages");
    expect(apt.run).toContain("mesa-vulkan-drivers");
    expect(action.inputs.vulkan.default).toBe("false");
    expect(apt.env.VULKAN).toBe("${{ inputs.vulkan }}");
  });

  test("Windows gets a pinned, checksummed Vulkan loader and lavapipe only when a job asks for it", () => {
    const win = step((s) => s.name === "Install Windows software Vulkan driver");
    expect(win).toBeDefined();
    expect(win.if).toBe("inputs.rust == 'true' && inputs.vulkan == 'true' && runner.os == 'Windows'");
    expect(win.shell).toBe("bash");
    // Exact versions and a SHA-256 for each download, checked before use.
    expect(win.env.MESA_VERSION).toMatch(/^\d+\.\d+\.\d+$/);
    expect(win.env.MESA_SHA256).toMatch(/^[0-9a-f]{64}$/);
    expect(win.env.VULKAN_RT_VERSION).toMatch(/^\d+\.\d+\.\d+\.\d+$/);
    expect(win.env.VULKAN_RT_SHA256).toMatch(/^[0-9a-f]{64}$/);
    expect(win.run).toContain("github.com/pal1000/mesa-dist-win/releases/download/$MESA_VERSION/");
    expect(win.run).toContain("sdk.lunarg.com/sdk/download/$VULKAN_RT_VERSION/windows/");
    expect(win.run).toContain("sha256sum -c");
    expect(win.run.indexOf("sha256sum -c")).toBeLessThan(win.run.indexOf("7z e "));
    // The runner is elevated, and an elevated loader ignores VK_DRIVER_FILES and
    // VK_ICD_FILENAMES: the ICD is registered where an installed driver would be.
    expect(win.run).toContain("reg add 'HKLM\\SOFTWARE\\Khronos\\Vulkan\\Drivers'");
    expect(win.run).not.toContain("GITHUB_ENV");
    // The loader goes where LoadLibrary finds it without a GITHUB_PATH write (zizmor github-env).
    expect(win.run).toMatch(/System32[\s\S]*cp vulkan-1\.dll/);
    expect(win.run).not.toContain("GITHUB_PATH");
    // Fails the job when the loader cannot see lavapipe, rather than at the first visual test.
    expect(win.run).toContain("vulkaninfo");
  });

  test("only the jobs that render install the Vulkan driver", () => {
    const ci = Bun.YAML.parse(read(".github/workflows/ci.yml")) as any;
    const visual = Bun.YAML.parse(read(".github/workflows/visual-baselines.yml")) as any;
    const setups = (wf: any) =>
      Object.entries(wf.jobs).flatMap(([name, job]: [string, any]) =>
        (job.steps ?? []).filter((s: any) => s.uses === "./.github/actions/setup").map((s: any) => [name, s.with?.vulkan]),
      );
    const vulkan = [...setups(ci), ...setups(visual)].filter(([, v]) => v === "true").map(([n]) => n);
    expect(vulkan.sort()).toEqual(["render", "ui"]);
  });

  test("Windows runs mise file tasks with bash and builds OpenSSL with a native Perl", () => {
    const win = step((s) => s.name === "Windows settings");
    expect(win.if).toBe("inputs.rust == 'true' && runner.os == 'Windows'");
    expect(win.run).toContain("MISE_WINDOWS_DEFAULT_FILE_SHELL_ARGS=bash");
    // Inline tasks too: cmd keeps single quotes, so clippy's
    // `--exclude 'test-guest-*'` matched nothing on Windows.
    expect(win.run).toContain("MISE_WINDOWS_DEFAULT_INLINE_SHELL_ARGS=bash -c -o errexit");
    expect(win.run).toContain("OPENSSL_SRC_PERL=");
  });
});

describe("visual baselines workflow", () => {
  const wf = Bun.YAML.parse(read(".github/workflows/visual-baselines.yml")) as any;
  const render = wf.jobs.render;

  test("renders each OS in one matrix, one OS when the dispatch names it", () => {
    expect(wf.on.workflow_dispatch.inputs.os.options).toEqual(["all", "macos-latest", "ubuntu-latest", "windows-latest"]);
    expect(render["runs-on"]).toBe("${{ matrix.os }}");
    expect(render.strategy.matrix.os).toContain("fromJSON(");
    expect(render.strategy.matrix.os).toContain('["macos-latest","ubuntu-latest","windows-latest"]');
  });

  test("site shots come from the macOS baselines only, and each OS uploads its own artifact", () => {
    const shots = render.steps.find((s: any) => s.name === "Render site shots");
    expect(shots.if).toBe("runner.os == 'macOS'");
    const upload = render.steps.find((s: any) => s.name === "Upload changed baselines");
    expect(upload.with.name).toBe("baselines-${{ github.run_id }}-${{ runner.os }}");
  });

  test("changed files come from git: modified and new baselines and shots, nothing else", () => {
    // A third-party action listed them and ran out of memory on macOS.
    expect(render.steps.some((s: any) => String(s.uses ?? "").includes("verify-changed-files"))).toBe(false);
    const collect = render.steps.find((s: any) => s.name === "Collect changed files");
    const dir = mkdtempSync(join(tmpdir(), "collect-"));
    const temp = join(dir, "temp");
    const base = "crates/desktop/ui_testing/baselines/macos/components";
    const git = (...args: string[]) => Bun.spawnSync(["git", "-c", "user.name=t", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false", ...args], { cwd: dir });
    mkdirSync(join(dir, base), { recursive: true });
    mkdirSync(join(dir, "site/public/shots"), { recursive: true });
    mkdirSync(join(dir, "src"), { recursive: true });
    writeFileSync(join(dir, base, "one.png"), "1");
    writeFileSync(join(dir, "src/code.rs"), "1");
    writeFileSync(join(dir, ".gitignore"), "temp/\nout\nsummary\n");
    git("init", "-q");
    git("add", "-A");
    git("commit", "-q", "-m", "base");
    writeFileSync(join(dir, base, "one.png"), "changed");
    writeFileSync(join(dir, base, "two.png"), "new");
    writeFileSync(join(dir, "site/public/shots/shot.webp"), "new");
    writeFileSync(join(dir, "src/code.rs"), "changed");
    const env = { ...process.env, RUNNER_TEMP: temp, GITHUB_OUTPUT: join(dir, "out"), GITHUB_STEP_SUMMARY: join(dir, "summary") };
    const r = Bun.spawnSync(["bash", "-c", collect.run], { cwd: dir, env });
    expect(r.exitCode).toBe(0);
    expect(readFileSync(join(temp, "baselines/CHANGED.txt"), "utf8").trim().split("\n").sort()).toEqual([`${base}/one.png`, `${base}/two.png`, "site/public/shots/shot.webp"]);
    expect(existsSync(join(temp, "baselines", base, "one.png"))).toBe(true);
    expect(existsSync(join(temp, "baselines", base, "two.png"))).toBe(true);
    expect(existsSync(join(temp, "baselines/site/public/shots/shot.webp"))).toBe(true);
    expect(readFileSync(join(dir, "out"), "utf8")).toBe("files_changed=true\ncount=3\n");
  });

  test("no changed baseline: the step says so and uploads nothing", () => {
    const collect = render.steps.find((s: any) => s.name === "Collect changed files");
    const dir = mkdtempSync(join(tmpdir(), "collect-none-"));
    Bun.spawnSync(["git", "init", "-q"], { cwd: dir });
    const env = { ...process.env, RUNNER_TEMP: join(dir, "temp"), GITHUB_OUTPUT: join(dir, "out"), GITHUB_STEP_SUMMARY: join(dir, "summary") };
    const r = Bun.spawnSync(["bash", "-c", collect.run], { cwd: dir, env });
    expect(r.exitCode).toBe(0);
    expect(readFileSync(join(dir, "out"), "utf8")).toBe("files_changed=false\n");
    const upload = render.steps.find((s: any) => s.name === "Upload changed baselines");
    expect(upload.if).toBe("steps.changed.outputs.files_changed == 'true'");
  });

  test("it restores the test job's cache for its OS and never saves", () => {
    const setup = render.steps.find((s: any) => s.uses === "./.github/actions/setup");
    expect(setup.with["rust-cache-key"]).toBe("rust");
    expect(setup.with["rust-cache-save"]).toBe("false");
  });
});

describe("release build cache warming", () => {
  const wf = Bun.YAML.parse(read(".github/workflows/release-build.yml")) as any;

  test("no branch push trigger: a dispatch on main warms the release caches; a tag starts a release", () => {
    expect(wf.on.push).toEqual({ tags: ["desktop-v*"] });
    expect(wf.on).toHaveProperty("workflow_dispatch");
    // Cold fat-LTO builds need the headroom when nothing warmed the cache.
    expect(wf.jobs["macos-build"]["timeout-minutes"]).toBe(90);
  });

  test("no job branches on a push event", () => {
    const text = read(".github/workflows/release-build.yml");
    expect(text).not.toContain("github.event_name != 'push'");
    expect(wf.jobs.plugins).toBeUndefined();
    expect(wf.jobs["macos-package"].needs).toEqual(["preflight", "macos-bundle"]);
    expect(wf.jobs.publish.if).toContain("refs/tags/desktop-v");
  });

  test("one Cargo cache entry, macOS arm64, the same key on main and tags", () => {
    // The matrix is built from the preflight scope: both targets in a full run, arm64 alone otherwise.
    const include = wf.jobs["macos-build"].strategy.matrix.include as string;
    expect(include).toContain("needs.preflight.outputs.full == 'true'");
    expect(include.match(/"target":"([a-z0-9_-]+)"/g)).toEqual([
      '"target":"aarch64-apple-darwin"',
      '"target":"x86_64-apple-darwin"',
      '"target":"aarch64-apple-darwin"',
    ]);
    const setup = wf.jobs["macos-build"].steps.find((s: any) => s.uses === "./.github/actions/setup");
    expect(setup.with["rust-cache-key"]).toBe("release-${{ matrix.target }}");
    expect(setup.with["rust-cache"]).toBe("${{ matrix.target == 'aarch64-apple-darwin' }}");
    // Linux and Windows build both architectures and cache neither (quota).
    for (const job of ["linux-build", "windows-build"]) {
      const targets = wf.jobs[job].strategy.matrix.include.map((m: any) => m.target);
      expect(targets.length, job).toBe(2);
      const s = wf.jobs[job].steps.find((x: any) => x.uses === "./.github/actions/setup");
      expect(s.with["rust-cache"], job).toBe("false");
    }
  });
});

describe("release build scope on pull requests", () => {
  const wf = Bun.YAML.parse(read(".github/workflows/release-build.yml")) as any;
  const FULL = "needs.preflight.outputs.full == 'true'";

  test("labelling a pull request starts the run; only release-build-full does any work", () => {
    expect(wf.on.pull_request.types).toEqual(["opened", "synchronize", "reopened", "labeled"]);
    expect(wf.jobs.preflight.if).toContain("github.event.label.name == 'release-build-full'");
    expect(wf.jobs.preflight.if).toContain("github.event.action != 'labeled'");
    // An unrelated label run never cancels a real run of the same ref.
    expect(wf.concurrency.group).toContain("github.event.label.name != 'release-build-full'");
  });

  test("full is true on tags, dispatches and a release-build-full pull request", () => {
    const full = wf.jobs.preflight.outputs.full as string;
    expect(full).toContain("github.event_name != 'pull_request'");
    expect(full).toContain("contains(github.event.pull_request.labels.*.name, 'release-build-full')");
  });

  test("a reduced run builds and packages the macOS arm64 app only", () => {
    expect(wf.jobs["macos-build"].strategy.matrix.include).toContain(FULL);
    expect(wf.jobs["macos-package"].strategy.matrix.variant).toContain(FULL);
    expect(wf.jobs["macos-package"].strategy.matrix.variant).toContain('["arm64"]');
    expect(wf.jobs["macos-bundle"].env.PARLA_RELEASE_TARGETS).toContain(FULL);
    for (const name of ["Download x86_64 binary", "Upload unsigned x86_64 app", "Upload unsigned universal app"]) {
      expect(wf.jobs["macos-bundle"].steps.find((s: any) => s.name === name).if, name).toBe(FULL);
    }
    for (const job of ["linux-build", "windows-build"]) {
      expect(wf.jobs[job].if, job).toBe(FULL);
      expect(wf.jobs[job].needs, job).toBe("preflight");
    }
    expect(wf.jobs["package-sign"].if).toContain(FULL);
  });

  test("publish stays tag-only", () => {
    expect(wf.jobs.publish.if).toContain("startsWith(github.ref, 'refs/tags/desktop-v')");
  });
});

describe("web build (wasm32-unknown-unknown)", () => {
  const mise = Bun.TOML.parse(read("mise.toml")) as any;
  const task = { run: read("mise-tasks/web/check").replace(/^\s*#.*$/gm, "") }; // a file task, comments dropped
  const crates = [
    "protocol",
    "call_crypto",
    "domain",
    "store",
    "store_indexeddb",
    "effects",
    "settings",
    "i18n",
    "themes",
    "write_confirm",
    "sign_in",
    "sign_in_api",
    "components",
    "native",
    "native_web",
    "native_call_guest",
    "native_call_member",
  ];

  test("rust installs the wasm32-unknown-unknown target", () => {
    expect(mise.tools.rust.targets.split(",")).toContain("wasm32-unknown-unknown");
  });

  test("web:check checks every shared crate for wasm32, locked, in its own target dir", () => {
    const run = Array.isArray(task.run) ? task.run.join("\n") : task.run;
    expect(run).toContain("CARGO_TARGET_DIR=target/wasm-check");
    expect(run).toContain("cargo check --locked --target wasm32-unknown-unknown");
    for (const c of crates) expect(run, c).toMatch(new RegExp(`(^|[\\s"'])${c}([\\s"':]|$)`));
    // The native provider builds without its desktop feature, next to its browser transport.
    expect(run).toContain("native --no-default-features");
    // Never the SQLite store: it is not part of the web build.
    expect(run).not.toMatch(/store_sqlite/);
  });

  test("ci.yml runs web:check as a job gated on Rust changes, saving its cache only through the setup action", () => {
    const ci = Bun.YAML.parse(read(".github/workflows/ci.yml")) as any;
    const job = ci.jobs["web-check"];
    expect(job.needs).toBe("changes");
    expect(job.if).toBe("needs.changes.outputs.rust == 'true' && needs.changes.outputs.lean != 'true'");
    expect(job.steps.some((s: any) => s.run === "mise run web:check")).toBe(true);
    const setup = job.steps.find((s: any) => s.uses === "./.github/actions/setup");
    expect(setup.with.rust).toBe("true");
    expect(setup.with["rust-cache-key"]).toBe("web-build");
    for (const s of job.steps) if (s.uses) expect(s.uses, s.uses).toMatch(/^(\.\/|[^@]+@[0-9a-f]{40}$)/);
  });

  test("web:test-browser runs the wasm tests in headless Chrome with the pinned runner; ci.yml gates a job on it", () => {
    expect(mise.tasks["web:test-browser"]).toBeUndefined(); // a file task
    expect(read("mise-tasks/web/test-browser")).toContain(`#MISE tools={"github:wasm-bindgen/wasm-bindgen"="${WASM_BINDGEN}"}`);
    const script = read("mise-tasks/web/test-browser");
    expect(script).toContain(`WASM_BINDGEN=${WASM_BINDGEN}`);
    expect(script).toContain("CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner");
    expect(script).toContain("cargo test --locked --target");
    // The runner gives one test binary 20 s in all by default, and reports a
    // suite that is still passing at that point as "Failed to detect test as
    // having been run". The store suite takes 13 to 19 s on a CI runner.
    const budget = script.match(/^export WASM_BINDGEN_TEST_TIMEOUT="\$\{WASM_BINDGEN_TEST_TIMEOUT:-(\d+)\}"$/m);
    expect(budget, "the script sets the runner's time budget").not.toBeNull();
    expect(Number(budget![1])).toBeGreaterThanOrEqual(120);
    const ci = Bun.YAML.parse(read(".github/workflows/ci.yml")) as any;
    const job = ci.jobs["web-test-browser"];
    expect(job.needs).toBe("changes");
    expect(job.if).toBe("needs.changes.outputs.rust == 'true' && needs.changes.outputs.lean != 'true'");
    expect(job.steps.some((s: any) => s.run === "mise run web:test-browser")).toBe(true);
    const setup = job.steps.find((s: any) => s.uses === "./.github/actions/setup");
    expect(setup.with["rust-cache-key"]).toBe("web-build");
    for (const s of job.steps) if (s.uses) expect(s.uses, s.uses).toMatch(/^(\.\/|[^@]+@[0-9a-f]{40}$)/);
    // The wasm-bindgen-test crate is the release that goes with the pinned wasm-bindgen.
    const cargo = read("crates/providers/native/web/Cargo.toml");
    expect(cargo).toMatch(/^wasm-bindgen-test = "=\d+\.\d+\.\d+"$/m);
  });

  test("default features of the gated crates stay what the desktop app expects", () => {
    const features = (p: string) => (Bun.TOML.parse(read(p)) as any).features;
    expect(features("crates/core/settings/Cargo.toml").default).toEqual(["gpui", "fs"]);
    expect(features("crates/core/settings/Cargo.toml").fs).toEqual(["dep:dirs", "dep:notify"]);
    expect(features("crates/desktop/components/Cargo.toml").default).toEqual(["native"]);
  });
});

describe("vendored GPUI Fast (third_party/gpui)", () => {
  test("renovate ignores third_party and keeps the preset's default ignored paths", () => {
    const ignore = (JSON.parse(read("renovate.json")) as { ignorePaths: string[] }).ignorePaths;
    // ignorePaths replaces the preset list, so the defaults are repeated here.
    for (const p of ["**/node_modules/**", "**/vendor/**", "**/examples/**", "**/test/**", "**/tests/**", "third_party/**"]) {
      expect(ignore).toContain(p);
    }
  });
  test("renovate runs its custom regex managers (enabledManagers filters them too)", () => {
    const cfg = JSON.parse(read("renovate.json")) as { enabledManagers: string[]; customManagers: unknown[] };
    expect(cfg.customManagers.length).toBeGreaterThan(0);
    expect(cfg.enabledManagers).toContain("custom.regex");
  });
  test("one version of each wasm-bindgen family crate in every lockfile and manifest", () => {
    const family = /^(wasm-bindgen(-futures|-test)?|js-sys|web-sys)$/;
    const found = new Map<string, Set<string>>();
    const add = (name: string, version: string) => found.set(name, (found.get(name) ?? new Set()).add(version));
    for (const lock of ["Cargo.lock", "apps/server/Cargo.lock", "apps/web/call/Cargo.lock"])
      for (const p of (Bun.TOML.parse(read(lock)) as any).package) if (family.test(p.name)) add(p.name, p.version);
    for (const manifest of [
      "apps/web/Cargo.toml",
      "apps/web/a11y_dom/Cargo.toml",
      "apps/web/call/Cargo.toml",
      "crates/core/store_indexeddb/Cargo.toml",
      "crates/providers/native/web/Cargo.toml",
    ])
      for (const m of read(manifest).matchAll(/^([a-z0-9-]+) = (?:\{ version = )?"=([^"]+)"/gm)) if (family.test(m[1]!)) add(m[1]!, m[2]!);
    expect([...found.get("wasm-bindgen")!]).toEqual([WASM_BINDGEN]);
    for (const [name, versions] of found) expect([...versions], name).toHaveLength(1);
  });
  test("renovate moves the wasm-bindgen family in its own PR, the script pins included", () => {
    const cfg = JSON.parse(read("renovate.json")) as {
      customManagers: { matchStrings: string[]; managerFilePatterns: string[]; depNameTemplate?: string }[];
      packageRules: { matchPackageNames?: string[]; groupName?: string; allowedVersions?: string }[];
    };
    // Held until governor has a release after 0.10.4 (it does not compile on wasm32 with wasm-bindgen 0.2.131).
    const holds = cfg.packageRules.filter((r) => r.allowedVersions && r.matchPackageNames?.some((n) => /^(wasm-bindgen|js-sys|web-sys)/.test(n)));
    expect(holds.map((r) => [r.matchPackageNames, r.allowedVersions])).toEqual([
      [["wasm-bindgen"], "<0.2.131"],
      [["js-sys", "web-sys"], "<0.3.108"],
      [["wasm-bindgen-futures"], "<0.4.81"],
      [["wasm-bindgen-test"], "<0.3.81"],
    ]);
    const group = cfg.packageRules.findIndex((r) => r.groupName === "wasm-bindgen family");
    expect(cfg.packageRules[group]?.matchPackageNames).toEqual(["wasm-bindgen", "wasm-bindgen-*", "js-sys", "web-sys"]);
    // Later rules win: the family has to leave "cargo minor and patch".
    expect(group).toBeGreaterThan(cfg.packageRules.findIndex((r) => r.groupName === "cargo minor and patch"));
    const manager = cfg.customManagers.find((m) => m.depNameTemplate === "wasm-bindgen")!;
    const files = new RegExp(manager.managerFilePatterns[0]!.slice(1, -1));
    for (const script of ["mise-tasks/web/build", "mise-tasks/web/test-browser"]) {
      expect(files.test(script), script).toBe(true);
      const found = manager.matchStrings.flatMap((p) => [...read(script).matchAll(new RegExp(p, "g"))].map((m) => m.groups!.currentValue));
      expect(found, script).toEqual([WASM_BINDGEN, WASM_BINDGEN]);
    }
  });
  test("renovate leaves bun alone in every manager (mise, setup-bun, package.json)", () => {
    const rules = (JSON.parse(read("renovate.json")) as { packageRules: any[] }).packageRules;
    expect(rules.some((r) => r.enabled === false && !r.matchManagers && r.matchDepNames?.includes("bun"))).toBe(true);
  });
  test("site's packageManager bun pin matches mise's bun (both bumped by hand together)", () => {
    const mise = read("mise.toml").match(/^bun = "([^"]+)"/m)![1];
    expect((JSON.parse(read("site/package.json")) as { packageManager: string }).packageManager).toBe(`bun@${mise}`);
  });
  test("apps/web/a11y_dom uses the accesskit minor of the vendored gpui-fast", () => {
    const vendored = read("third_party/gpui/gpui-fast/Cargo.toml").match(/\[dependencies\.accesskit\]\nversion = "(\d+\.\d+)/)![1];
    const a11y = read("apps/web/a11y_dom/Cargo.toml").match(/^accesskit = "([^"]+)"/m)![1];
    expect(a11y).toBe(vendored);
    // The web platform hands the same TreeUpdate type to a11y_dom.
    const web = read("third_party/gpui/gpui-fast-web/Cargo.toml").match(/dependencies\.accesskit\]\nversion = "(\d+\.\d+)/)![1];
    expect(web).toBe(vendored);
  });
  test("renovate looks up gradle dependencies in Google's repository and its Maven Central mirror only", () => {
    const rules = (JSON.parse(read("renovate.json")) as { packageRules: any[] }).packageRules;
    const rule = rules.find((r) => r.matchDatasources?.includes("maven"));
    // Maven Central rate limits the hosted runner, and the Gradle plugin portal redirects to it.
    expect(rule?.registryUrls).toEqual([
      "https://dl.google.com/android/maven2/",
      "https://maven-central.storage-download.googleapis.com/maven2",
    ]);
    expect(rule?.description).toBeTruthy();
  });
  test("renovate titles are chore(deps), not the preset's fix(deps), except ci(deps) for actions", () => {
    const rules = (JSON.parse(read("renovate.json")) as { packageRules: any[] }).packageRules;
    const all = rules.findIndex((r) => r.matchPackageNames?.includes("*") && r.semanticCommitType === "chore");
    const ci = rules.findIndex((r) => r.matchManagers?.includes("github-actions") && r.semanticCommitType === "ci");
    expect(all).toBe(0);
    expect(ci).toBeGreaterThan(all);
  });
  test("the cargo-deny leg of ci.yml checks the vendored files against crates.io", () => {
    const ci = Bun.YAML.parse(read(".github/workflows/ci.yml")) as any;
    const step = ci.jobs.deps.steps.find((s: any) => s.run === "mise run vendor:gpui -- --check");
    expect(step?.if).toBe("matrix.ecosystem == 'rust'");
  });
  test("vendored crates are marked -text so a checkout keeps their bytes", () => {
    const attrs = read(".gitattributes");
    expect(attrs).toContain("third_party/gpui/gpui-fast/** -text");
    expect(attrs).toContain("third_party/gpui/gpui-fast-web/** -text");
    expect(attrs).toContain("third_party/gpui/gpui-fast-macos/** -text");
    expect(attrs).toContain("third_party/gpui-base/gpui-base/** -text");
  });
});

describe("pipeline cost invariants", () => {
  const wfs = (f: string) => Bun.YAML.parse(read(`.github/workflows/${f}`)) as any;
  const { STAMP_FILES, STAMP_MARKER } = require("./stamp-files");

  test("ci.yml queues the stamps workflow's pushes apart from real main runs", () => {
    const ci = wfs("ci.yml");
    // A group keeps one pending run: a stamp push in the main queue would replace a pending real run.
    expect(ci.concurrency.group).toContain(`contains(github.event.head_commit.message, '${STAMP_MARKER}')`);
    expect(ci.concurrency.group).toContain("github.event_name == 'push'");
    expect(ci.concurrency.group).toContain("'-stamp'");
    expect(ci.concurrency["cancel-in-progress"]).toBe("${{ github.event_name == 'pull_request' }}");
    // The same marker the commit message carries (release-stamps.ts re-exports it).
    expect(require("./release-stamps").STAMP_MARKER).toBe(STAMP_MARKER);
  });

  test("the stamp files are listed once: the stamp scripts and the workflows read stamp-files.ts", () => {
    for (const f of ["web-input-stamp", "server-input-stamp", "mobile-bridge-stamp", "release-stamps", "changes"]) {
      expect(read(`scripts/${f}.ts`), f).toContain('"./stamp-files"');
      expect(read(`scripts/${f}.ts`), f).not.toMatch(/(inputs|bridge)\.sha256"/);
    }
  });

  test("a stamp-only commit starts no path-filtered workflow", () => {
    const owner: Record<string, string[]> = {
      "apps/server/inputs.sha256": ["server.yml", "release-server.yml"],
      "apps/ios/bridge.sha256": ["ios.yml"],
      "apps/android/bridge.sha256": ["android.yml"],
      "apps/web/inputs.sha256": ["release-server.yml"],
    };
    expect(Object.keys(owner).sort()).toEqual([...STAMP_FILES].sort());
    for (const file of ["server.yml", "release-server.yml", "ios.yml", "android.yml", "release-web.yml", "release-build.yml", "mobile-bindings.yml", "pages.yml"]) {
      const on = wfs(file).on;
      for (const [event, cfg] of Object.entries<any>(on)) {
        const paths: string[] | undefined = cfg?.paths;
        if (!paths) continue;
        for (const stamp of STAMP_FILES) {
          // GitHub: the last matching pattern wins; only the app's own glob can match a stamp.
          const hit = paths.reduce((acc, p) => {
            const neg = p.startsWith("!");
            const glob = neg ? p.slice(1) : p;
            const re = new RegExp("^" + glob.replace(/[.+]/g, "\\$&").replace(/\*\*/g, "\u0000").replace(/\*/g, "[^/]*").replace(/\u0000/g, ".*") + "$");
            return re.test(stamp) ? !neg : acc;
          }, false);
          expect(hit, `${file} ${event} ${stamp}`).toBe(false);
        }
      }
    }
  });

  test("preflight's checks are tag-only, so every step is: a pull request run takes seconds", () => {
    for (const st of wfs("release-build.yml").jobs.preflight.steps) expect(st.if, st.name).toBe("startsWith(github.ref, 'refs/tags/desktop-v')");
  });

  test("release workflows cancel only superseded pull request runs", () => {
    for (const f of ["release-server.yml", "release-web.yml"]) {
      expect(wfs(f).concurrency["cancel-in-progress"], f).toBe("${{ github.event_name == 'pull_request' }}");
    }
    // A running beta build is never cancelled (macOS signing takes up to 80 min, so
    // a cancelling group never published one); the group keeps only the newest pending.
    expect(wfs("release-build.yml").concurrency["cancel-in-progress"]).toBe("${{ github.event_name == 'pull_request' }}");
  });

  test("root manifests no longer start the packaging or mobile app builds on a pull request", () => {
    for (const f of ["release-build.yml", "ios.yml", "android.yml"]) {
      const pr: string[] = wfs(f).on.pull_request.paths;
      for (const p of ["Cargo.toml", "Cargo.lock", "mise.toml"]) expect(pr, `${f} ${p}`).not.toContain(p);
    }
    for (const f of ["ios.yml", "android.yml", "mobile-bindings.yml"]) {
      const push: string[] = wfs(f).on.push.paths;
      for (const p of ["Cargo.toml", "Cargo.lock", "mise.toml"]) expect(push, `${f} push ${p}`).toContain(p);
    }
    expect(wfs("mobile-bindings.yml").on.pull_request.paths).toContain("Cargo.lock");
  });

  test("the setup action can cache the server workspace by its own lock, and only server.yml writes it", () => {
    const setup = wfs("../actions/setup/action.yml");
    expect(setup.inputs["rust-cache-server"].default).toBe("false");
    const step = setup.runs.steps.find((s: any) => s.name === "Cache Cargo (server)");
    expect(step.if).toBe("inputs.rust == 'true' && inputs.rust-cache-server == 'true'");
    expect(step.with.workspaces).toBe("apps/server -> target");
    expect(step.with["shared-key"]).toBe("${{ inputs.rust-cache-key }}-server");
    const asking = readdirSync(join(root, ".github/workflows")).filter((f) => read(`.github/workflows/${f}`).includes("rust-cache-server")).sort();
    expect(asking).toEqual(["server-perf.yml", "server.yml"]);
    // The weekly speed test restores main's entry and saves nothing: no extra quota.
    const perf = wfs("server-perf.yml").jobs.perf.steps.find((s: any) => s.uses === "./.github/actions/setup");
    expect(perf.with["rust-cache-save"]).toBe("false");
  });

  test("the browser app's release build lives in web-dist.yml, called by both release workflows", () => {
    const dist = wfs("web-dist.yml");
    expect(Object.keys(dist.on)).toEqual(["workflow_call"]);
    expect(dist.permissions).toEqual({});
    expect(dist.jobs.build.permissions).toEqual({ contents: "read" });
    expect(dist.jobs.build.environment).toBeUndefined();
    const setup = dist.jobs.build.steps.find((s: any) => s.uses === "./.github/actions/setup");
    // The same inputs as ci.yml's web-build job: its Cargo cache entries, restored and never saved.
    expect(setup.with).toEqual({ rust: "true", "rust-cache-key": "web-build", "rust-cache-web-call": "true", "rust-cache-save": "false" });
    const ciSetup = wfs("ci.yml").jobs["web-build"].steps.find((s: any) => s.uses === "./.github/actions/setup");
    expect(ciSetup.with["rust-cache-key"]).toBe(setup.with["rust-cache-key"]);
    expect(JSON.stringify(dist)).not.toContain("secrets.");
    for (const st of dist.jobs.build.steps) {
      if (st.uses) expect(st.uses, st.uses).toMatch(/^(\.\/|[^@]+@[0-9a-f]{40}$)/);
      if (st.run) expect(st.run, st.run).not.toContain("${{");
    }
    for (const [file, job, artifact] of [["release-web.yml", "build", "release-web"], ["release-server.yml", "web", "release-server-web"]]) {
      const w = wfs(file);
      expect(w.jobs[job].uses, file).toBe("./.github/workflows/web-dist.yml");
      expect(w.jobs[job].with.artifact, file).toBe(artifact);
      expect(w.jobs[job].permissions, file).toEqual({ contents: "read" });
      expect(w.on.pull_request.paths, file).toContain(".github/workflows/web-dist.yml");
      expect(JSON.stringify(w.jobs).match(/mise run web:build/g), file).toBeNull();
      // Only a publish job requests a tag-gated environment.
      for (const [name, j] of Object.entries<any>(w.jobs)) if (j.environment) expect(name, file).toBe("publish");
    }
    // The server dry run starts on packaging inputs only; the sources it embeds are built by server.yml and CI.
    const serverPaths: string[] = wfs("release-server.yml").on.pull_request.paths;
    expect(serverPaths).toContain("mise-tasks/server/release*");
    expect(serverPaths).toContain("mise-tasks/web/release");
    expect(serverPaths).toContain("release-please-config.json");
    for (const p of serverPaths) expect(p, p).not.toMatch(/^(!?apps\/(web|server)|crates\/|scripts\/web|mise-tasks\/web\/\*\*|mise\.toml)/);
    for (const f of ["release-web.yml", "release-server.yml"])
      expect(wfs(f).on.pull_request.paths, f).toContain(".github/actions/setup/**");
    // The embed layout web-dist stages is the one the server build jobs read.
    const dl = wfs("release-server.yml").jobs.build.steps.find((s: any) => s.uses?.startsWith("actions/download-artifact"));
    const srv = wfs("release-server.yml").jobs.build.steps.find((s: any) => s.run?.includes("server:release --"));
    const stage = wfs("web-dist.yml").jobs.build.steps.find((s: any) => s.name === "Stage the upload");
    const up = wfs("web-dist.yml").jobs.build.steps.find((s: any) => s.uses?.startsWith("actions/upload-artifact"));
    expect(dl.with.name).toBe(wfs("release-server.yml").jobs.web.with.artifact);
    const embedBranch = stage.run.slice(stage.run.indexOf("then"), stage.run.indexOf("else"));
    const root = up.with.path; // staged folder, the artifact root
    const staged = [...embedBranch.matchAll(/ (?:cp -R \S+|cp \S+) (\S+)/g)].map((m) => m[1].replace(`${root}/`, ""));
    const rel = (v: string) => v.replace("${{ github.workspace }}/", "").replace(`${dl.with.path}/`, "");
    expect(staged.sort()).toEqual([rel(srv.env.PARLA_WEB_DIST), rel(srv.env.PARLA_WEB_SBOM)].sort());
    expect(srv.env.PARLA_WEB_DIST.startsWith(`\${{ github.workspace }}/${dl.with.path}/`)).toBe(true);
    expect(srv.env.PARLA_WEB_SBOM.startsWith(`\${{ github.workspace }}/${dl.with.path}/`)).toBe(true);
  });

  test("visual baselines: the concurrency group is on the labelled job, one group per runner", () => {
    const wf = wfs("visual-baselines.yml");
    expect(wf.concurrency).toBeUndefined();
    expect(wf.jobs.render.concurrency["cancel-in-progress"]).toBe(true);
    expect(wf.jobs.render.concurrency.group).toContain("${{ matrix.os }}");
    expect(wf.jobs.render.if).toContain("update-baselines");
    expect(read(".github/workflows/visual-baselines.yml")).toContain("macOS, Linux and Windows");
  });
});

describe("Pages dispatch", () => {
  const dir = join(import.meta.dir, "..", ".github/workflows");
  const parse = (f: string) => Bun.YAML.parse(readFileSync(join(dir, f), "utf8")) as any;
  const RELEASES = [
    "release-build.yml",
    "release-server.yml",
    "release-web.yml",
    "ios-release.yml",
    "android-release.yml",
    "release-client-plugin.yml",
  ];
  const dispatches = (j: any) => (j.steps ?? []).filter((st: any) => /gh workflow run pages\.yml/.test(st.run ?? ""));

  test("each release workflow dispatches Pages from its own tiny job after publish", () => {
    for (const f of RELEASES) {
      const jobs = parse(f).jobs;
      const owners = Object.entries<any>(jobs).filter(([, j]) => dispatches(j).length > 0);
      expect(owners.map(([n]) => n), f).toEqual(["pages"]);
      const pages = jobs.pages;
      expect(pages.needs, f).toBe("publish");
      expect(pages.permissions, f).toEqual({ actions: "write" });
      expect(pages.environment, f).toBeUndefined();
      expect(pages.steps.length, f).toBe(1);
      expect(JSON.stringify(pages), f).not.toContain("secrets.");
    }
  });

  test("no job holds actions: write next to release secrets", () => {
    for (const f of RELEASES) {
      for (const [name, j] of Object.entries<any>(parse(f).jobs)) {
        if (name === "pages") continue;
        expect(j.permissions?.actions, `${f} ${name}`).not.toBe("write");
      }
    }
  });
});

describe("app token scoping", () => {
  const dir = join(import.meta.dir, "..", ".github/workflows");
  const files = readdirSync(dir).filter((f) => f.endsWith(".yml"));
  const text = (f: string) => readFileSync(join(dir, f), "utf8");
  const parse = (f: string) => Bun.YAML.parse(text(f)) as any;
  const steps = (w: any) => Object.entries<any>(w.jobs).flatMap(([job, j]) => (j.steps ?? []).map((st: any) => ({ job, st })));
  const MINT = "actions/create-github-app-token@";
  const APP_FILES = ["release.yml", "stamps.yml", "beta.yml", "docs-freeze.yml"];
  const TAGS: Record<string, string> = {
    "release-build.yml": "desktop-v*",
    "release-client-plugin.yml": "client-plugin-*-v*",
    "release-server.yml": "server-v*",
    "release-web.yml": "web-v*",
    "ios-release.yml": "ios-v*",
    "android-release.yml": "android-v*",
  };
  const NEGATED = ["ios-release.yml"];
  const glob = (g: string) => new RegExp("^" + g.replace(/[.+]/g, "\\$&").replace(/\*/g, "[^/]*") + "$");

  test("only release.yml, stamps.yml, beta.yml and docs-freeze.yml hold the app key or mint a token; none inherit secrets", () => {
    for (const f of files) {
      const t = text(f);
      if (APP_FILES.includes(f)) continue;
      expect(t, f).not.toContain("create-github-app-token");
      expect(t, f).not.toContain("PARLA_CI_APP_PRIVATE_KEY");
      expect(t, f).not.toContain("PARLA_CI_APP_ID");
    }
    for (const f of files) expect(text(f), f).not.toMatch(/secrets:\s*inherit/);
  });

  test("every minted token names its permissions; only release.yml and docs-freeze.yml may write pull requests (beta.yml reads them)", () => {
    let minted = 0;
    for (const f of APP_FILES) {
      for (const { job, st } of steps(parse(f))) {
        if (!(st.uses ?? "").startsWith(MINT)) continue;
        minted++;
        const perms = Object.keys(st.with).filter((k) => k.startsWith("permission-"));
        expect(perms.length, `${f} ${job}`).toBeGreaterThan(0);
        if (f !== "release.yml" && f !== "docs-freeze.yml") {
          if (f === "beta.yml") expect(st.with["permission-pull-requests"], `${f} ${job}`).toBe("read");
          else expect(perms, `${f} ${job}`).not.toContain("permission-pull-requests");
        }
        expect(st.with["permission-contents"], `${f} ${job}`).toBe("write");
      }
    }
    expect(minted).toBe(4);
  });

  test("every minted token is limited to this repository", () => {
    for (const f of APP_FILES) {
      for (const { job, st } of steps(parse(f))) {
        if (!(st.uses ?? "").startsWith(MINT)) continue;
        expect(st.with.repositories, `${f} ${job}`).toBe("parla");
      }
    }
  });

  test("a job that mints a token runs in the ci-app environment, where the key lives", () => {
    for (const f of APP_FILES) {
      const w = parse(f);
      for (const { job, st } of steps(w)) {
        if (!(st.uses ?? "").startsWith(MINT)) continue;
        expect(w.jobs[job].environment, `${f} ${job}`).toBe("ci-app");
      }
    }
  });

  test("only the mint step references the app private key", () => {
    for (const f of APP_FILES) {
      const w = parse(f);
      expect(JSON.stringify({ ...w, jobs: undefined }), f).not.toContain("PARLA_CI_APP_PRIVATE_KEY");
      for (const { job, st } of steps(w)) {
        if ((st.uses ?? "").startsWith(MINT)) continue;
        // The one other reader: beta.yml's presence check, which only tests it for emptiness
        // (a step `if` cannot see the secrets context) and must never print it.
        if (f === "beta.yml" && st.id === "secrets") {
          expect(Object.keys(st.env), `${f} ${job}`).toEqual(["PARLA_CI_APP_PRIVATE_KEY"]);
          expect(st.run, `${f} ${job}`).not.toMatch(/echo[^\n]*\$\{?PARLA_CI_APP_PRIVATE_KEY/);
          continue;
        }
        expect(JSON.stringify(st), `${f} ${job}`).not.toContain("PARLA_CI_APP_PRIVATE_KEY");
      }
      for (const [job, j] of Object.entries<any>(w.jobs)) {
        expect(JSON.stringify({ ...j, steps: undefined }), `${f} ${job}`).not.toContain("PARLA_CI_APP_PRIVATE_KEY");
      }
    }
  });

  test("the token output is referenced by exactly one step per job, in with.token or env, never job or workflow env", () => {
    for (const f of APP_FILES) {
      const w = parse(f);
      expect(JSON.stringify(w.env ?? {}), f).not.toContain("steps.");
      for (const [job, j] of Object.entries<any>(w.jobs)) {
        // A job that calls a reusable workflow (`uses:`) has no steps and no token.
        if (j.uses) {
          expect(JSON.stringify(j), `${f} ${job}`).not.toMatch(/outputs\.token/);
          continue;
        }
        expect(JSON.stringify({ ...j, steps: undefined }), `${f} ${job}`).not.toMatch(/outputs\.token/);
        const users = (j.steps ?? []).filter((st: any) => /outputs\.token/.test(JSON.stringify(st)));
        // A job that mints no token (beta.yml's detect) has none to use.
        const mints = (j.steps ?? []).some((st: any) => (st.uses ?? "").startsWith(MINT));
        expect(users.length, `${f} ${job}`).toBe(mints ? 1 : 0);
        if (!mints) continue;
        const st = users[0];
        expect(st.run ?? "", `${f} ${job}`).not.toMatch(/outputs\.token/);
        expect(JSON.stringify({ with: st.with, env: st.env }).match(/outputs\.token/g)!.length, `${f} ${job}`).toBe(1);
      }
    }
  });

  test("release.yml has no dispatch job", () => {
    expect(parse("release.yml").jobs.dispatch).toBeUndefined();
  });

  // `on: push` or `on: [push]` starts on every branch and tag push.
  const pushOf = (on: any) => {
    if (typeof on === "string") return on === "push" ? {} : undefined;
    if (Array.isArray(on)) return on.includes("push") ? {} : undefined;
    return on?.push === null ? {} : on?.push;
  };
  const pushes = (f: string) => pushOf(parse(f).on);

  test("no workflow starts on a tag push except each release workflow on its own tag", () => {
    expect(files.length).toBeGreaterThan(10);
    for (const f of files) {
      const push = pushes(f);
      if (!push) continue;
      if (TAGS[f]) {
        // The iOS release also refuses its own beta tags: an iOS beta is a TestFlight upload, not a tag.
        expect(push.tags, f).toEqual(NEGATED.includes(f) ? [TAGS[f], `!${TAGS[f].replace("*", "*-beta.*")}`] : [TAGS[f]]);
        expect(push.branches, f).toBeUndefined();
      } else {
        expect(push.tags, f).toBeUndefined();
        expect(push["tags-ignore"], f).toBeUndefined();
        expect(push.branches, f).toEqual(["main"]);
      }
    }
    for (const f of Object.keys(TAGS)) expect(pushes(f), f).toBeDefined();
  });

  test("the shorthand push triggers are caught", () => {
    expect(pushOf("push")).toEqual({});
    expect(pushOf(["push", "pull_request"])).toEqual({});
    expect(pushOf({ push: null })).toEqual({});
    expect(pushOf({ push: { branches: ["main"] } })).toEqual({ branches: ["main"] });
    expect(pushOf("pull_request")).toBeUndefined();
    // A bare push has no branch filter, so the rule above rejects it.
    expect((pushOf("push") as any).branches).not.toEqual(["main"]);
  });

  test("each release-please component tag matches exactly one workflow's tag pattern", () => {
    const patterns = files.flatMap((f) => ((pushes(f) as any)?.tags ?? []).map((t: string) => ({ f, t })));
    const config = JSON.parse(read("release-please-config.json"));
    for (const pkg of Object.values<any>(config.packages)) {
      const tag = `${pkg.component}-v1.2.3`;
      const hits = patterns.filter(({ t }: any) => glob(t).test(tag));
      expect(hits.length, `${tag}: ${JSON.stringify(hits)}`).toBe(1);
    }
  });

  test("a beta tag starts its component's release workflow, except ios, whose stable build refuses it and whose betas have no tag", () => {
    const config = JSON.parse(read("release-please-config.json"));
    const starts = (tag: string) =>
      files.filter((f) => {
        const tags: string[] = (pushes(f) as any)?.tags ?? [];
        const yes = tags.filter((t) => !t.startsWith("!")).some((t) => glob(t).test(tag));
        const no = tags.filter((t) => t.startsWith("!")).some((t) => glob(t.slice(1)).test(tag));
        return yes && !no;
      });
    for (const pkg of Object.values<any>(config.packages)) {
      const hits = starts(`${pkg.component}-v1.2.3-beta.4`);
      const chained = pkg.component === "ios";
      expect(hits.length, `${pkg.component}: ${JSON.stringify(hits)}`).toBe(chained ? 0 : 1);
    }
  });

  // A release published by GITHUB_TOKEN fires no `release` event, and one that
  // did would run Pages on the tag, which the github-pages environment refuses.
  // So each publish job dispatches Pages on main itself.
  test("pages.yml has no release trigger and can be dispatched", () => {
    const on = parse("pages.yml").on;
    expect(on.release).toBeUndefined();
    expect(on).toHaveProperty("workflow_dispatch");
    expect(text("pages.yml")).not.toMatch(/\n  release:/);
  });

  // The home page links to /demo/: a site without it would have broken links,
  // and a demo that does not build must not hold back the rest of the site.
  test("pages.yml deploys the site with the last demo that built when the demo does not build", () => {
    const { demo, build, deploy, "demo-built": built } = parse("pages.yml").jobs;
    const at = (test: (s: any) => boolean) => demo.steps.findIndex(test);
    const make = at((s) => s.run === "mise run web:demo");
    const save = at((s) => String(s.uses).startsWith("actions/cache/save@"));
    const restore = at((s) => String(s.uses).startsWith("actions/cache/restore@"));
    const upload = at((s) => String(s.uses).startsWith("actions/upload-artifact@"));
    expect(demo.steps[make].id).toBe("build");
    expect(demo.steps[make]["continue-on-error"]).toBe(true);
    // The job's own limit would fail it: the step gives up first.
    expect(demo.steps[make]["timeout-minutes"]).toBeLessThan(demo["timeout-minutes"]);
    expect(make).toBeLessThan(save);
    expect(save).toBeLessThan(restore);
    expect(restore).toBeLessThan(upload);
    expect(demo.steps[save].if).toContain("steps.build.outcome == 'success'");
    const last = demo.steps[restore];
    expect(last.if).toBe("${{ steps.build.outcome != 'success' }}");
    // No demo at all: the deploy stops, the live site keeps the one it has.
    expect(last.with["fail-on-cache-miss"]).toBe(true);
    expect(demo.steps[save].with.key).toStartWith(last.with["restore-keys"]);
    expect(last.with.path).toBe(demo.steps[upload].with.path);
    expect(demo.steps[save].with.path).toBe(last.with.path);
    // The failure still shows: after the deploy, the run turns red.
    expect(demo.outputs.built).toBe("${{ steps.build.outcome }}");
    expect([build.needs, deploy.needs]).toEqual(["demo", "build"]);
    expect(built.needs).toEqual(["demo", "deploy"]);
    expect(built.if).toBe("${{ needs.demo.outputs.built != 'success' }}");
    expect(built.steps[0].run).toMatch(/exit 1\n$/);
  });

  test("pages.yml rebuilds the demo when the markup its messages use changes", () => {
    expect(parse("pages.yml").on.push.paths).toContain("crates/providers/slack/markup/**");
  });

  for (const f of Object.keys(TAGS)) {
    test(`${f}: the pages job dispatches Pages on main after publish, with the job token`, () => {
      const w = parse(f);
      const job = w.jobs.pages;
      expect(w.jobs.publish.steps.some((s: any) => /pages\.yml/.test(s.run ?? ""))).toBe(false);
      expect(job.needs).toBe("publish");
      const next = job.steps[0];
      expect(next.name).toBe("Dispatch Pages deploy");
      expect(next.run).toBe('gh workflow run pages.yml --repo "$GITHUB_REPOSITORY" --ref main');
      expect(next.env.GH_TOKEN).toBe("${{ github.token }}");
      expect(job.permissions).toEqual({ actions: "write" });
      expect(text(f)).not.toContain("create-github-app-token");
    });
  }

  test("release-build.yml dispatches Pages once", () => {
    expect(text("release-build.yml").match(/gh workflow run pages\.yml/g)!.length).toBe(1);
  });
});

// PAR-370: cargo-packager downloads through cargo-binstall from QuickInstall,
// no job caches it, and a refused download turned jobs red that never package.
describe("jobs that do not package leave cargo-packager out", () => {
  const PACKAGER = "cargo:cargo-packager";
  const action = Bun.YAML.parse(read(".github/actions/setup/action.yml")) as any;
  const disables = (env: any) => String(env?.MISE_DISABLE_TOOLS ?? "").split(",").includes(PACKAGER);
  // `release:app -- --binary` only compiles; the packager runs in the other modes.
  const packages = (job: any) =>
    job.steps.some((s: any) => /release:(app|linux|windows)\b(?! -- --binary\b)/.test(s.run ?? ""));
  // A full install (no tool list) installs everything mise.toml pins, and so
  // does a later `mise run` or `mise exec` unless the tool is disabled.
  const installs = (step: any) => {
    const isSetup = step.uses === "./.github/actions/setup";
    if (!isSetup && !String(step.uses ?? "").startsWith("jdx/mise-action@")) return false;
    const list = String((isSetup ? step.with?.tools : step.with?.install_args) ?? "").trim();
    return list === "" || list.split(/\s+/).includes(PACKAGER);
  };

  // The workflows whose jobs never package.
  for (const file of ["ci.yml", "visual-baselines.yml", "web-dist.yml", "release-client-plugin.yml"]) {
    test(`${file} never installs it`, () => {
      const wf = Bun.YAML.parse(read(`.github/workflows/${file}`)) as any;
      const bad: string[] = [];
      for (const [name, job] of Object.entries(wf.jobs) as [string, any][]) {
        if (!job.steps) continue;
        expect(packages(job), `${file} ${name} packages`).toBe(false);
        const off = disables({ ...wf.env, ...job.env });
        for (const step of job.steps) {
          if (installs(step) && !(off && !("MISE_DISABLE_TOOLS" in (step.env ?? {})))) bad.push(name);
        }
      }
      expect(bad).toEqual([]);
    });
  }

  test("release-build.yml macos-build, which only compiles, never installs it", () => {
    const wf = Bun.YAML.parse(read(".github/workflows/release-build.yml")) as any;
    const job = wf.jobs["macos-build"];
    expect(packages(job)).toBe(false);
    expect(job.steps.some(installs)).toBe(true);
    expect(disables({ ...wf.env, ...job.env })).toBe(true);
  });

  test("the packaging jobs still install it", () => {
    const wf = Bun.YAML.parse(read(".github/workflows/release-build.yml")) as any;
    const packaging = Object.entries(wf.jobs as Record<string, any>).filter(([, job]) => job.steps && packages(job));
    expect(packaging.map(([name]) => name).sort()).toEqual(["linux-build", "macos-bundle", "windows-build"]);
    for (const [name, job] of packaging) {
      expect(disables({ ...wf.env, ...job.env }), name).toBe(false);
      expect(job.steps.some(installs), name).toBe(true);
    }
  });

  test("the setup action retries a failed tool install once, with the same inputs", () => {
    const steps: any[] = action.runs.steps;
    const mise = steps.filter((s) => String(s.uses ?? "").startsWith("jdx/mise-action@"));
    expect(mise).toHaveLength(2);
    const [first, retry] = mise;
    expect(first.id).toBe("tools");
    expect(first["continue-on-error"]).toBe(true);
    expect(retry.if).toBe("steps.tools.outcome == 'failure'");
    expect(retry["continue-on-error"]).toBeUndefined();
    expect(retry.uses).toBe(first.uses);
    expect(retry.with).toEqual(first.with);
    const wait = steps[steps.indexOf(retry) - 1];
    expect(wait.if).toBe(retry.if);
    expect(wait.run).toMatch(/^sleep \d+$/);
  });
});

// npm serving Renovate's dependencies in part turned every job with a full
// install red, though only the lint job runs `lint:renovate`.
describe("only the lint job installs Renovate", () => {
  const RENOVATE = "npm:renovate";
  const list = (env: any) => String(env?.MISE_DISABLE_TOOLS ?? "").split(",");
  // A full install, or any install followed by a `mise run` or `mise exec` that
  // may install the rest of mise.toml.
  const mayInstall = (wf: any, job: any) => {
    const sets = (job.steps ?? []).filter(
      (s: any) => s.uses === "./.github/actions/setup" || String(s.uses ?? "").startsWith("jdx/mise-action@"),
    );
    const full = sets.some((s: any) => {
      if (s.with?.install === false) return false;
      const tools = String((s.uses.startsWith("./") ? s.with?.tools : s.with?.install_args) ?? "").trim();
      return tools === "" || tools.split(/\s+/).includes(RENOVATE);
    });
    const later = (job.steps ?? []).some(
      (s: any) => /\bmise (run|exec)\b/.test(s.run ?? "") && { ...wf.env, ...job.env, ...s.env }.MISE_AUTO_INSTALL !== "false",
    );
    return full || (sets.length > 0 && later);
  };

  test("every other job leaves it out", () => {
    const bad: string[] = [];
    for (const file of readdirSync(join(root, ".github/workflows"))) {
      const wf = Bun.YAML.parse(read(`.github/workflows/${file}`)) as any;
      for (const [name, job] of Object.entries(wf.jobs ?? {}) as [string, any][]) {
        if ((file === "ci.yml" && name === "lint") || !mayInstall(wf, job)) continue;
        const overrides = (job.steps ?? []).some((s: any) => "MISE_DISABLE_TOOLS" in (s.env ?? {}));
        if (overrides || !list({ ...wf.env, ...job.env }).includes(RENOVATE)) bad.push(`${file} ${name}`);
      }
    }
    expect(bad).toEqual([]);
  });

  test("the lint job and a local install keep it", () => {
    const wf = Bun.YAML.parse(read(".github/workflows/ci.yml")) as any;
    expect(list({ ...wf.env, ...wf.jobs.lint.env })).not.toContain(RENOVATE);
    expect((Bun.TOML.parse(read("mise.toml")) as any).tools[RENOVATE]).toBeDefined();
  });
});
