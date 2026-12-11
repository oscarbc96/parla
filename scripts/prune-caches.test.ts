// Covers scripts/prune-caches.ts and .github/workflows/prune-caches.yml.
import { describe, expect, test } from "bun:test";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { cachePrefix, planPrune, type CacheEntry } from "./prune-caches.ts";

const root = join(import.meta.dir, "..");
const MAIN = "refs/heads/main";
const h8 = (c: string) => c.repeat(8);
const h64 = (c: string) => c.repeat(64);

function entry(key: string, createdAt: string, ref = MAIN, id = Math.floor(Math.random() * 1e9)): CacheEntry {
  return { id, key, ref, createdAt };
}

describe("cachePrefix", () => {
  test("a Cargo entry loses only its Cargo.lock hash", () => {
    expect(cachePrefix(`v0-rust-rust-Linux-x64-40e3b249-${h8("a")}`)).toBe("v0-rust-rust-Linux-x64-40e3b249");
  });
  test("web-build and web-build-call stay separate prefixes", () => {
    const a = cachePrefix(`v0-rust-web-build-Linux-x64-40e3b249-${h8("a")}`);
    const b = cachePrefix(`v0-rust-web-build-call-Linux-x64-40e3b249-${h8("a")}`);
    expect(a).not.toBe(b);
  });
  test("mise and bun download entries lose their lock hash", () => {
    expect(cachePrefix(`mise-v1-linux-x64-ubuntu26-p693-${h64("a")}`)).toBe("mise-v1-linux-x64-ubuntu26-p693");
    expect(cachePrefix(`bun-Linux-${h64("b")}`)).toBe("bun-Linux");
  });
  test("keys of other families are never touched", () => {
    expect(cachePrefix("bun-vyrKTwhw5PEh6pGRz1Zgyle11uQ=")).toBeNull();
    expect(cachePrefix(`turbo-Linux-${h64("a")}-${h64("b")}`)).toBeNull();
    expect(cachePrefix("something-else")).toBeNull();
    expect(cachePrefix("v0-rust-rust-Linux-x64-short")).toBeNull();
  });
});

describe("planPrune", () => {
  test("release entries are their own prefix: a superseded one goes, the rest stay", () => {
    const rel = "v0-rust-release-aarch64-apple-darwin-macOS-arm64-21413282";
    const mobile = "v0-rust-mobile-ios-macOS-arm64-21413282";
    const old = entry(`${rel}-${h8("1")}`, "2026-12-01T00:00:00Z", MAIN, 1);
    const fresh = entry(`${rel}-${h8("2")}`, "2026-12-05T00:00:00Z", MAIN, 2);
    const other = entry(`${mobile}-${h8("3")}`, "2026-11-01T00:00:00Z", MAIN, 3);
    expect(planPrune([old, fresh, other]).map((e) => e.id)).toEqual([1]);
  });
  const p = "v0-rust-mobile-ios-macOS-arm64-21413282";
  test("keeps the newest entry per prefix and deletes the older ones", () => {
    const old = entry(`${p}-${h8("1")}`, "2026-12-01T00:00:00Z", MAIN, 1);
    const mid = entry(`${p}-${h8("2")}`, "2026-12-05T00:00:00Z", MAIN, 2);
    const cur = entry(`${p}-${h8("3")}`, "2026-12-10T00:00:00Z", MAIN, 3);
    expect(planPrune([mid, cur, old]).map((e) => e.id).sort()).toEqual([1, 2]);
  });
  test("never deletes across prefixes", () => {
    const a = entry(`v0-rust-mobile-ios-macOS-arm64-21413282-${h8("1")}`, "2026-12-01T00:00:00Z");
    const b = entry(`v0-rust-mobile-android-Linux-x64-21413282-${h8("2")}`, "2026-12-10T00:00:00Z");
    const c = entry(`v0-rust-mobile-ios-macOS-arm64-99999999-${h8("3")}`, "2026-12-10T00:00:00Z");
    expect(planPrune([a, b, c])).toEqual([]);
  });
  test("only entries of main are pruned; pull request and tag entries are left", () => {
    const old = entry(`${p}-${h8("1")}`, "2026-12-01T00:00:00Z", "refs/pull/7/merge");
    const cur = entry(`${p}-${h8("2")}`, "2026-12-10T00:00:00Z", MAIN);
    const tag = entry(`${p}-${h8("3")}`, "2026-12-02T00:00:00Z", "refs/tags/desktop-v1.0.0");
    expect(planPrune([old, cur, tag])).toEqual([]);
  });
  test("a lone entry and unmanaged keys are kept", () => {
    const lone = entry(`${p}-${h8("1")}`, "2026-12-01T00:00:00Z");
    const t1 = entry(`turbo-Linux-${h64("a")}-${h64("b")}`, "2026-12-01T00:00:00Z");
    const t2 = entry(`turbo-Linux-${h64("a")}-${h64("c")}`, "2026-12-02T00:00:00Z");
    expect(planPrune([lone, t1, t2])).toEqual([]);
  });
});

describe("prune-caches workflow", () => {
  const wf = Bun.YAML.parse(readFileSync(join(root, ".github/workflows/prune-caches.yml"), "utf8")) as any;
  const job = Object.values(wf.jobs)[0] as any;

  test("runs after the workflows that save caches, and only for main", () => {
    expect(Object.keys(wf.on)).toEqual(["workflow_run"]);
    expect(wf.on.workflow_run.types).toEqual(["completed"]);
    const names = new Set<string>();
    for (const f of readdirSync(join(root, ".github/workflows")).filter((f) => f.endsWith(".yml"))) {
      const w = Bun.YAML.parse(readFileSync(join(root, ".github/workflows", f), "utf8")) as any;
      names.add(w.name);
    }
    for (const n of wf.on.workflow_run.workflows) expect(names.has(n)).toBe(true);
    for (const n of ["CI", "Mobile bindings", "Android", "iOS", "Release build"]) {
      expect(wf.on.workflow_run.workflows).toContain(n);
    }
    expect(job.if).toContain("github.event.workflow_run.head_branch == 'main'");
    expect(job.if).toContain("github.event.workflow_run.event != 'pull_request'");
  });

  test("actions: write is scoped to the one job, nothing wider", () => {
    expect(wf.permissions).toEqual({});
    expect(job.permissions).toEqual({ actions: "write", contents: "read" });
  });

  test("the script only lists and deletes main's entries", () => {
    const run = (job.steps as any[]).map((s) => s.run ?? "").join("\n");
    expect(run).toContain("scripts/prune-caches.ts");
    const src = readFileSync(join(root, "scripts/prune-caches.ts"), "utf8");
    expect(src).toContain('"refs/heads/main"');
    expect(src).not.toMatch(/--all|cache.*delete.*--succeed-on-no-caches/);
  });
});

describe("cargo cache reset", () => {
  const wfDir = join(root, ".github/workflows");
  const reset = Bun.YAML.parse(readFileSync(join(wfDir, "cargo-cache-reset.yml"), "utf8")) as any;
  const resetStep = reset.jobs.reset.steps[0];
  const workflows = readdirSync(wfDir)
    .filter((f) => f.endsWith(".yml"))
    .map((f) => ({ file: f, wf: Bun.YAML.parse(readFileSync(join(wfDir, f), "utf8")) as any }));

  // A job that saves a root Cargo entry on main: the setup step runs Rust, the
  // key is set, and neither the save nor both caches are switched off.
  function savers() {
    const out: { file: string; job: string; key: string; needs: string[]; wf: any }[] = [];
    for (const { file, wf } of workflows) {
      const on = wf.on ?? {};
      const branches = on.push?.branches;
      if (!Array.isArray(branches) || !branches.includes("main")) continue;
      for (const [job, def] of Object.entries<any>(wf.jobs ?? {})) {
        for (const step of def.steps ?? []) {
          if (!String(step.uses ?? "").includes("./.github/actions/setup")) continue;
          const w = step.with ?? {};
          const rust = w.rust === "true" || /\brust\b/.test(String(w.tools ?? ""));
          const cached = String(w["rust-cache"]) !== "false" || String(w["rust-cache-server"]) === "true";
          if (!rust || !w["rust-cache-key"] || !cached || String(w["rust-cache-save"]) === "false") continue;
          out.push({ file, job, key: String(w["rust-cache-key"]), needs: [def.needs ?? []].flat(), wf });
        }
      }
    }
    return out;
  }

  test("the derivation finds the known savers", () => {
    const names = savers().map((s) => `${s.file}:${s.job}`);
    for (const n of ["ci.yml:test", "ci.yml:web-build", "server.yml:server", "android.yml:android", "ios.yml:ios"]) {
      expect(names).toContain(n);
    }
    // visual-baselines is label-only and release-build never pushes a branch: no save on a push to main.
    expect(names.filter((n) => n.startsWith("visual-baselines.yml"))).toEqual([]);
  });

  test("every job that saves a Cargo entry on main needs a reset job with its prefix", () => {
    for (const s of savers()) {
      const resets = s.needs
        .map((n) => s.wf.jobs[n])
        .filter((j) => j && String(j.uses ?? "") === "./.github/workflows/cargo-cache-reset.yml");
      expect(resets.length, `${s.file}:${s.job} needs a cargo-cache-reset job`).toBeGreaterThan(0);
      const staticKey = "v0-rust-" + s.key.split("${{")[0];
      const prefixes = resets.flatMap((j) => String(j.with.prefixes).split(/\s+/));
      expect(
        prefixes.some((p) => p.startsWith(staticKey)),
        `${s.file}:${s.job} prefix for ${staticKey}`,
      ).toBe(true);
      for (const j of resets) expect(j.permissions).toEqual({ actions: "write", contents: "read" });
    }
  });

  test("the reset workflow runs no repo code and only on a push to main", () => {
    expect(reset.permissions).toEqual({});
    expect(reset.jobs.reset.permissions).toEqual({ actions: "write", contents: "read" });
    expect(Object.keys(reset.jobs)).toEqual(["reset"]);
    expect(reset.jobs.reset.steps.length).toBe(1);
    expect(JSON.stringify(reset.jobs.reset.steps)).not.toContain("actions/checkout");
    expect(resetStep.if).toBe("github.event_name == 'push' && github.ref == 'refs/heads/main'");
    expect(resetStep.run).not.toContain("${{");
    expect(resetStep.run).toContain("--ref refs/heads/main");
  });

  test("the pattern covers every cache key input", () => {
    const m = /^\s*pattern='(.*)'$/m.exec(resetStep.run);
    expect(m).not.toBeNull();
    const matches = (path: string) => Bun.spawnSync(["grep", "-Eq", m![1], "-"], { stdin: new TextEncoder().encode(path + "\n") }).exitCode === 0;
    for (const yes of [
      "Cargo.toml", "Cargo.lock", "apps/server/Cargo.lock", "crates/core/domain/Cargo.toml", "mise.toml",
      "rust-toolchain.toml", "rust-toolchain", ".cargo/config.toml", ".github/actions/setup/action.yml",
    ]) expect(matches(yes), yes).toBe(true);
    for (const no of ["README.md", "crates/core/domain/src/lib.rs", "site/mise.toml", ".github/workflows/ci.yml", "my-Cargo.lock"]) {
      expect(matches(no), no).toBe(false);
    }
  });
});
