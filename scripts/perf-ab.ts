#!/usr/bin/env bun
/**
 * A/B perf run: builds and measures the merge base and HEAD, same arguments,
 * and writes target/perf/ab.md with before, after and delta per metric.
 *
 *   mise run perf:ab -- [--runs n] [--scenarios a,b] [--seconds n] [--wait-quiet <min>] [--base <ref>]
 *
 * The merge base (versus --base, default origin/main) is checked out as a git
 * worktree in target/perf-ab/base, measured with its own perf-suite, and the
 * worktree is removed afterwards. Each side runs scripts/perf-suite.ts, so
 * every argument but --base passes through. A metric is flagged REGRESSION when
 * it is more than 10% worse than before and the delta reaches the metric's
 * absolute floor, OVER BUDGET when it exceeds the
 * apps/desktop/tests/perf_budget.toml limit. A side whose median comes only
 * from noisy runs is "noisy, not judged": no REGRESSION, and no OVER BUDGET
 * when it is the after side. Lower is better for every metric.
 * Each side's suite.json is removed before its run and must exist after it, so
 * a side that fails to build or run exits 1 (perf-suite's own exit code is also
 * 1 when a metric is over budget, so it cannot tell the two apart). With
 * CARGO_TARGET_DIR set, the base side builds in its perf-ab-base subdirectory.
 * Pure parts are tested by scripts/perf-ab.test.ts, the run (with a fake
 * perf-suite) by scripts/perf-ab-run.test.ts.
 */
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { run } from "./lib";
import { basisOf, type ScenarioSummary } from "./perf-suite";

export const REGRESSION_PCT = 10;

/** Absolute deltas too small to tell from noise, per metric name, in its unit. */
export const FLOORS: Record<string, number> = {
  cpu_pct: 0.05,
  wakeups_per_s: 0.1,
  frames: 1,
  frames_after_input: 1,
  frames_per_s: 1,
  dropped_pct: 0.5,
  mem_mb: 1,
  mem_delta_mb: 1,
  mem_drift_mb: 1,
  cpu_ms_per_frame: 0.1,
};
/** Floor for the other `_ms` metrics (frame times, latencies). */
export const MS_FLOOR = 0.5;

const floorOf = (metric: string) => FLOORS[metric] ?? (metric.endsWith("_ms") ? MS_FLOOR : 0);

export type MetricMap = Record<string, Record<string, number>>;

export interface Row {
  key: string;
  scenario: string;
  metric: string;
  before: number;
  after: number;
  delta: number;
  pct: number;
  limit?: number;
  regression: boolean;
  overBudget: boolean;
  noisy: boolean;
}

export function flagRegression(
  before: number,
  after: number,
  limit: number | undefined,
  floor = 0,
): { regression: boolean; overBudget: boolean } {
  const worse = before === 0 ? after > 0 : ((after - before) / Math.abs(before)) * 100 > REGRESSION_PCT;
  const regression = worse && after - before >= floor;
  return { regression, overBudget: limit !== undefined && after > limit };
}

export function diffMetrics(
  before: MetricMap,
  after: MetricMap,
  limits: Record<string, number>,
  noisyOnly: { before: Set<string>; after: Set<string> } = { before: new Set(), after: new Set() },
): Row[] {
  const rows: Row[] = [];
  for (const [scenario, ms] of Object.entries(after)) {
    for (const [metric, a] of Object.entries(ms)) {
      const b = before[scenario]?.[metric];
      if (b === undefined) continue;
      const key = `${scenario}.${metric}`;
      const limit = limits[key];
      const flags = flagRegression(b, a, limit, floorOf(metric));
      const noisy = noisyOnly.before.has(key) || noisyOnly.after.has(key);
      rows.push({
        key,
        scenario,
        metric,
        before: b,
        after: a,
        delta: a - b,
        pct: b === 0 ? (a === 0 ? 0 : Infinity) : ((a - b) / Math.abs(b)) * 100,
        limit,
        regression: flags.regression && !noisy,
        overBudget: flags.overBudget && !noisyOnly.after.has(key),
        noisy,
      });
    }
  }
  return rows;
}

const f = (n: number) => (Math.abs(n) >= 100 ? n.toFixed(0) : n.toFixed(2));
const signed = (n: number) => (n >= 0 ? "+" : "-") + f(Math.abs(n));

export function abMarkdown(rows: Row[], baseSha: string, headSha: string): string {
  const lines = rows.map((r) => {
    const flags = [r.regression && "REGRESSION", r.overBudget && "OVER BUDGET", r.noisy && "noisy, not judged"].filter(Boolean).join(", ");
    const pct = Number.isFinite(r.pct) ? `${r.pct >= 0 ? "+" : "-"}${Math.abs(r.pct).toFixed(1)}%` : "new";
    return `| ${r.scenario} | ${r.metric} | ${f(r.before)} | ${f(r.after)} | ${signed(r.delta)} (${pct}) | ${r.limit === undefined ? "-" : `<= ${f(r.limit)}`} | ${flags || "-"} |`;
  });
  const bad = rows.filter((r) => r.regression || r.overBudget).length;
  const noisy = rows.filter((r) => r.noisy).length;
  const skipped = noisy ? ` ${noisy} metric(s) noisy, not judged.` : "";
  return [
    `Before: merge base \`${baseSha}\`. After: \`${headSha}\`. Medians from perf:suite; lower is better.`,
    "",
    "| Scenario | Metric | Before | After | Delta | Budget | Flag |",
    "| --- | --- | --- | --- | --- | --- | --- |",
    ...lines,
    "",
    (bad
      ? `${bad} metric(s) flagged: REGRESSION is more than ${REGRESSION_PCT}% worse than before (and past the metric's absolute floor), OVER BUDGET exceeds the budget.`
      : `No regression beyond ${REGRESSION_PCT}% and nothing over budget${noisy ? " among judged metrics" : ""}.`) + skipped,
    "",
  ].join("\n");
}

/** Per scenario and metric, the median perf:suite would judge, and which come only from noisy runs. */
export function medians(summary: Record<string, ScenarioSummary>): { values: MetricMap; noisyOnly: Set<string> } {
  const values: MetricMap = {};
  const noisyOnly = new Set<string>();
  for (const [sc, sum] of Object.entries(summary)) {
    values[sc] = {};
    for (const [m, st] of Object.entries(sum.metrics)) {
      const basis = basisOf(st);
      values[sc][m] = basis.stat.median;
      if (basis.noisyOnly) noisyOnly.add(`${sc}.${m}`);
    }
  }
  return { values, noisyOnly };
}

const readSummary = (suiteJson: string) =>
  JSON.parse(readFileSync(suiteJson, "utf8")).summary as Record<string, ScenarioSummary>;

const sh = (cmd: string[]) => run(cmd).trim();

function main(): number {
  const raw = process.argv.slice(2);
  const bi = raw.indexOf("--base");
  const baseRef = bi >= 0 ? raw[bi + 1] : "origin/main";
  const pass = bi >= 0 ? [...raw.slice(0, bi), ...raw.slice(bi + 2)] : raw;
  const root = resolve(import.meta.dir, "..");
  process.chdir(root);
  const baseSha = sh(["git", "merge-base", baseRef, "HEAD"]);
  const headSha = sh(["git", "rev-parse", "HEAD"]);
  const wt = join(root, "target/perf-ab/base");
  mkdirSync(join(root, "target/perf-ab"), { recursive: true });
  if (existsSync(wt)) {
    Bun.spawnSync(["git", "worktree", "remove", "--force", wt]);
    rmSync(wt, { recursive: true, force: true });
  }
  // The two sides must not share a target dir: cargo would reuse one side's builds for the other.
  const targetDir = process.env.CARGO_TARGET_DIR;
  const baseEnv = targetDir ? { CARGO_TARGET_DIR: join(resolve(root, targetDir), "perf-ab-base") } : {};
  const suite = (side: string, cwd: string, env: Record<string, string> = {}) => {
    const json = join(cwd, "target/perf/suite.json");
    rmSync(json, { force: true });
    Bun.spawnSync(["bun", "scripts/perf-suite.ts", ...pass], {
      cwd,
      env: { ...process.env, ...env },
      stdout: "inherit",
      stderr: "inherit",
    });
    if (!existsSync(json)) throw new Error(`${side} run produced no suite.json`);
    return medians(readSummary(json));
  };
  try {
    sh(["git", "worktree", "add", "--detach", wt, baseSha]);
    console.log(`perf:ab: measuring base ${baseSha.slice(0, 12)}`);
    const before = suite("base", wt, baseEnv);
    console.log(`perf:ab: measuring HEAD ${headSha.slice(0, 12)}`);
    const after = suite("HEAD", root);
    const limits = (Bun.TOML.parse(readFileSync(join(root, "apps/desktop/tests/perf_budget.toml"), "utf8")) as {
      limits: Record<string, number>;
    }).limits;
    const rows = diffMetrics(before.values, after.values, limits, { before: before.noisyOnly, after: after.noisyOnly });
    const md = abMarkdown(rows, baseSha.slice(0, 12), headSha.slice(0, 12));
    writeFileSync(join(root, "target/perf/ab.md"), md);
    console.log("\n" + md);
    return 0;
  } catch (e) {
    console.error((e as Error).message);
    return 1;
  } finally {
    Bun.spawnSync(["git", "worktree", "remove", "--force", wt]);
    rmSync(wt, { recursive: true, force: true });
  }
}

if (import.meta.main) process.exit(main());
