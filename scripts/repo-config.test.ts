import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

// Repo configuration and tooling: the mise pins, the nextest profiles and the
// hk hooks. Read from the source, as hk does not expose its resolved config
// offline.
const root = join(import.meta.dir, "..");
const read = (f: string) => readFileSync(join(root, f), "utf8");
const hk = read("hk.pkl");

describe("tooling pins", () => {
  const tools = (Bun.TOML.parse(read("mise.toml")) as any).tools as Record<string, string | { version: string }>;
  test("every mise tool has an exact version", () => {
    for (const [name, v] of Object.entries(tools)) {
      const version = typeof v === "string" ? v : v.version;
      expect(version, name).toMatch(/^\d+(\.\d+){1,3}$/);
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
      if (["rust", "bun", "cargo-binstall"].includes(k)) continue;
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
    expect(read(".github/workflows/ci.yml")).toContain("mise run test -- --profile ci --locked");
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
    expect(stepGlob("visual_baselines")).toContain("crates/ui_testing/baselines/**");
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
    expect(steps[mise].with.cache).toBe("${{ inputs.tools == '' }}");
  });

  test("it runs after mise installs the tools and before the Cargo cache", () => {
    expect(mise).toBeGreaterThan(-1);
    expect(cache).toBeGreaterThan(-1);
    expect(prune).toBeGreaterThan(mise);
    expect(prune).toBeLessThan(cache);
  });
});

describe("ci package job", () => {
  const ci = Bun.YAML.parse(read(".github/workflows/ci.yml")) as any;
  const pkg = ci.jobs.package;
  const variants = pkg.strategy.matrix.variant as string;

  test("the universal release build runs only on dispatch, not on every main push or the release PR", () => {
    expect(ci.on.workflow_dispatch === null || typeof ci.on.workflow_dispatch === "object").toBe(true);
    expect(variants).not.toContain("release-please--");
    expect(variants).toContain("github.event_name == 'workflow_dispatch'");
    expect(variants).not.toContain("github.event_name == 'pull_request'");
    // Exactly one fast-only and one release+fast list, chosen by that condition.
    expect(variants).toMatch(/&& '\["release","fast"\]' \|\| '\["fast"\]'/);
  });

  test("a dispatch runs every part, like a push to main", () => {
    const map = ci.jobs.changes.steps.find((s: any) => s.id === "map");
    expect(map.run).toMatch(/\[ "\$EVENT" != pull_request \]/);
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
