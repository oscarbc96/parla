#!/usr/bin/env bun
/**
 * A/B perf run: builds the merge base and HEAD, runs their scenarios in turn
 * and writes target/perf/ab.md with before, after and delta per metric.
 *
 *   mise run perf:ab -- [--runs n] [--scenarios a,b] [--seconds n] [--wait-quiet <min>] [--base <ref>]
 *
 * The merge base (versus --base, default origin/main) is checked out as a git
 * worktree in target/perf-ab/base. Each side is built into its own folder,
 * target/perf-ab/{base,head}-build, whatever CARGO_TARGET_DIR says, so Cargo
 * never reuses one side's work for the other. Worktree and folders are removed
 * afterwards. Equal binary checksums for different sources are an error.
 * Runs alternate (base, head, base, head) so that machine drift hits both
 * alike; both sides are measured by this checkout's mise-tasks/perf/measure.
 * A metric is flagged REGRESSION when it is more than 10% worse than before
 * and the delta reaches the metric's absolute floor, OVER BUDGET when it
 * exceeds the apps/desktop/tests/perf_budget.toml limit. A side whose median
 * comes only from noisy runs is "noisy, not judged": no REGRESSION, and no
 * OVER BUDGET when it is the after side. Lower is better for every metric.
 * A metric or scenario that only one side measured is listed as not compared;
 * one only HEAD has is still flagged OVER BUDGET. A side that answers
 * "unknown scenario" is not measured on it and not asked again; a scenario
 * neither side knows is an error.
 * A failed build or run exits 1 and leaves no table. So does a scenario with no
 * metric on either side; a comparison with no metric on both sides exits 1
 * with an ERROR report. A --runs that is not a positive whole number exits 2.
 * Pure parts are tested by scripts/perf-ab.test.ts, the run (with a fake
 * cargo and measure) by scripts/perf-ab-run.test.ts.
 */
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { run } from "./lib";
import { basisOf, DEFAULT_SECONDS, parseArgs, summarize, waitQuiet, type Run, type ScenarioSummary } from "./perf-suite";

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

export type Range = [min: number, max: number];
export type RangeMap = Record<string, Record<string, Range>>;

export interface Row {
  key: string;
  scenario: string;
  metric: string;
  before: number;
  after: number;
  beforeRange?: Range;
  afterRange?: Range;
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
  ranges: { before?: RangeMap; after?: RangeMap } = {},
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
        beforeRange: ranges.before?.[scenario]?.[metric],
        afterRange: ranges.after?.[scenario]?.[metric],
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

/** A metric only one side measured: it has no delta, only a budget for HEAD's. */
export interface OneSided {
  scenario: string;
  metric: string;
  side: Side;
  value: number;
  limit?: number;
  overBudget: boolean;
  noisy: boolean;
}

export function oneSided(
  before: MetricMap,
  after: MetricMap,
  limits: Record<string, number>,
  noisyOnly: { before: Set<string>; after: Set<string> } = { before: new Set(), after: new Set() },
): OneSided[] {
  const out: OneSided[] = [];
  const add = (side: Side, has: MetricMap, other: MetricMap, noisyKeys: Set<string>) => {
    for (const [scenario, ms] of Object.entries(has)) {
      for (const [metric, value] of Object.entries(ms)) {
        if (other[scenario]?.[metric] !== undefined) continue;
        const key = `${scenario}.${metric}`;
        const limit = limits[key];
        const noisy = noisyKeys.has(key);
        // Only HEAD's value can break a budget.
        const overBudget = side === "head" && !noisy && limit !== undefined && value > limit;
        out.push({ scenario, metric, side, value, limit, overBudget, noisy });
      }
    }
  };
  add("base", before, after, noisyOnly.before);
  add("head", after, before, noisyOnly.after);
  return out;
}

const f = (n: number) => (Math.abs(n) >= 100 ? n.toFixed(0) : n.toFixed(2));
const signed = (n: number) => (n >= 0 ? "+" : "-") + f(Math.abs(n));

const range = (r?: Range) => (r ? `${f(r[0])} to ${f(r[1])}` : "-");

export interface Checksums {
  base: string;
  head: string;
}

const checksumLine = (c: Checksums) => `Binary sha256: base \`${c.base}\`, head \`${c.head}\`.`;

const budget = (limit?: number) => (limit === undefined ? "-" : `<= ${f(limit)}`);

function oneSidedLines(metrics: OneSided[]): string[] {
  if (!metrics.length) return [];
  return [
    "Not compared (measured on one side only):",
    "",
    "| Scenario | Metric | Side | Value | Budget | Flag |",
    "| --- | --- | --- | --- | --- | --- |",
    ...metrics.map((m) => {
      const flags = [m.overBudget && "OVER BUDGET", m.noisy && "noisy, not judged"].filter(Boolean).join(", ");
      return `| ${m.scenario} | ${m.metric} | ${sideName(m.side)} only | ${f(m.value)} | ${budget(m.limit)} | ${flags || "-"} |`;
    }),
    "",
  ];
}

export function abMarkdown(rows: Row[], baseSha: string, headSha: string, checksums?: Checksums, alone: OneSided[] = []): string {
  const lines = rows.map((r) => {
    const flags = [r.regression && "REGRESSION", r.overBudget && "OVER BUDGET", r.noisy && "noisy, not judged"].filter(Boolean).join(", ");
    const pct = Number.isFinite(r.pct) ? `${r.pct >= 0 ? "+" : "-"}${Math.abs(r.pct).toFixed(1)}%` : "new";
    return `| ${r.scenario} | ${r.metric} | ${f(r.before)} | ${range(r.beforeRange)} | ${f(r.after)} | ${range(r.afterRange)} | ${signed(r.delta)} (${pct}) | ${budget(r.limit)} | ${flags || "-"} |`;
  });
  const header = [
    `Before: merge base \`${baseSha}\`. After: \`${headSha}\`. Medians of alternating runs; lower is better.`,
    ...(checksums ? ["", checksumLine(checksums)] : []),
    "",
  ];
  if (!rows.length) {
    return [...header, "ERROR: nothing was compared: no metric was measured on both sides.", "", ...oneSidedLines(alone)].join("\n");
  }
  const bad = [...rows.filter((r) => r.regression || r.overBudget), ...alone.filter((m) => m.overBudget)].length;
  const noisy = [...rows, ...alone].filter((r) => r.noisy).length;
  const skipped = (noisy ? ` ${noisy} metric(s) noisy, not judged.` : "") + (alone.length ? ` ${alone.length} metric(s) not compared.` : "");
  return [
    ...header,
    "| Scenario | Metric | Before | Before min to max | After | After min to max | Delta | Budget | Flag |",
    "| --- | --- | --- | --- | --- | --- | --- | --- | --- |",
    ...lines,
    "",
    ...oneSidedLines(alone),
    (bad
      ? `${bad} metric(s) flagged: REGRESSION is more than ${REGRESSION_PCT}% worse than before (and past the metric's absolute floor), OVER BUDGET exceeds the budget.`
      : `No regression beyond ${REGRESSION_PCT}% and nothing over budget${noisy ? " among judged metrics" : ""}.`) + skipped,
    "",
  ].join("\n");
}

/** Per scenario and metric, the median perf:suite would judge, its min and max, and which come only from noisy runs. */
export function medians(summary: Record<string, ScenarioSummary>): { values: MetricMap; ranges: RangeMap; noisyOnly: Set<string> } {
  const values: MetricMap = {};
  const ranges: RangeMap = {};
  const noisyOnly = new Set<string>();
  for (const [sc, sum] of Object.entries(summary)) {
    values[sc] = {};
    ranges[sc] = {};
    for (const [m, st] of Object.entries(sum.metrics)) {
      const basis = basisOf(st);
      values[sc][m] = basis.stat.median;
      ranges[sc][m] = [basis.stat.min, basis.stat.max];
      if (basis.noisyOnly) noisyOnly.add(`${sc}.${m}`);
    }
  }
  return { values, ranges, noisyOnly };
}

const sh = (cmd: string[]) => run(cmd).trim();

type Side = "base" | "head";
const sideName = (side: Side) => (side === "head" ? "HEAD" : "base");

/** Builds the checkout in `cwd` into `buildDir` and returns the binary. */
function build(side: Side, cwd: string, buildDir: string): string {
  const p = Bun.spawnSync(["cargo", "build", "--release", "-p", "parla", "--features", "fixture"], {
    cwd,
    // The build dir too: intermediates must not be shared either.
    env: { ...process.env, CARGO_TARGET_DIR: buildDir, CARGO_BUILD_BUILD_DIR: buildDir },
    stdout: "inherit",
    stderr: "inherit",
  });
  const bin = join(buildDir, "release", process.platform === "win32" ? "parla.exe" : "parla");
  if (p.exitCode !== 0 || !existsSync(bin)) throw new Error(`${sideName(side)} build failed`);
  return bin;
}

const sha256 = (file: string) => new Bun.CryptoHasher("sha256").update(readFileSync(file)).digest("hex");

/** One scenario run of `bin` in its checkout; returns its metrics, or null when this side has no such scenario. */
function measure(root: string, side: Side, cwd: string, bin: string, scenario: string, seconds: number): Run["metrics"] | null {
  const report = join(cwd, "target/perf", `${scenario}.json`);
  rmSync(report, { force: true });
  const p = Bun.spawnSync([join(root, "mise-tasks/perf/measure"), scenario, "--seconds", String(seconds)], {
    cwd,
    env: { ...process.env, PARLA_PERF_BIN: bin },
    stdout: "inherit",
    stderr: "pipe",
  });
  const err = p.stderr.toString();
  process.stderr.write(err);
  // The driver's answer (apps/desktop/src/perf/driver.rs); any other failure is an error.
  if (p.exitCode !== 0 && err.includes(`unknown scenario ${scenario};`)) return null;
  if (p.exitCode !== 0 || !existsSync(report)) throw new Error(`${sideName(side)} run failed (${scenario})`);
  return (JSON.parse(readFileSync(report, "utf8")) as { metrics: Run["metrics"] }).metrics;
}

async function main(): Promise<number> {
  const raw = process.argv.slice(2);
  const bi = raw.indexOf("--base");
  const baseRef = bi >= 0 ? raw[bi + 1] : "origin/main";
  let args: ReturnType<typeof parseArgs>;
  try {
    args = parseArgs(bi >= 0 ? [...raw.slice(0, bi), ...raw.slice(bi + 2)] : raw);
  } catch (e) {
    console.error((e as Error).message);
    return 2;
  }
  const root = resolve(import.meta.dir, "..");
  process.chdir(root);
  const baseSha = sh(["git", "merge-base", baseRef, "HEAD"]);
  const headSha = sh(["git", "rev-parse", "HEAD"]);
  const work = join(root, "target/perf-ab");
  const wt = join(work, "base");
  const buildDirs = { base: join(work, "base-build"), head: join(work, "head-build") };
  const report = join(root, "target/perf/ab.md");
  const cleanup = () => {
    Bun.spawnSync(["git", "worktree", "remove", "--force", wt]);
    for (const d of [wt, buildDirs.base, buildDirs.head]) rmSync(d, { recursive: true, force: true });
  };
  cleanup();
  mkdirSync(work, { recursive: true });
  mkdirSync(join(root, "target/perf"), { recursive: true });
  rmSync(report, { force: true });
  try {
    sh(["git", "worktree", "add", "--detach", wt, baseSha]);
    console.log(`perf:ab: building base ${baseSha.slice(0, 12)}`);
    const baseBin = build("base", wt, buildDirs.base);
    console.log(`perf:ab: building HEAD ${headSha.slice(0, 12)}`);
    const headBin = build("head", root, buildDirs.head);
    const checksums = { base: sha256(baseBin), head: sha256(headBin) };
    console.log(checksumLine(checksums));
    // Against the working tree: an uncommitted edit is built too.
    const differ = Bun.spawnSync(["git", "diff", "--quiet", baseSha, "--"]).exitCode !== 0;
    if (checksums.base === checksums.head && differ) {
      const why = "base and head binaries have the same checksum but the sources differ: one build reused the other's work";
      writeFileSync(report, `ERROR: ${why}.\n\n${checksumLine(checksums)}\n`);
      throw new Error(why);
    }
    const sides = [
      { side: "base" as Side, cwd: wt, bin: baseBin, runs: [] as Run[] },
      { side: "head" as Side, cwd: root, bin: headBin, runs: [] as Run[] },
    ];
    for (const scenario of args.scenarios) {
      const seconds = args.seconds ?? DEFAULT_SECONDS[scenario] ?? 10;
      const unknown = new Set<Side>();
      for (let i = 1; i <= args.runs; i++) {
        for (const s of sides) {
          if (unknown.has(s.side)) continue;
          const why = await waitQuiet(args.waitQuietMin);
          const noisy = why.length > 0;
          console.log(`${scenario} run ${i}/${args.runs} ${sideName(s.side)} (${seconds} s)${noisy ? ` NOISY: ${why.join("; ")}` : ""}`);
          const metrics = measure(root, s.side, s.cwd, s.bin, scenario, seconds);
          if (metrics) s.runs.push({ scenario, noisy, metrics });
          else unknown.add(s.side);
        }
        if (unknown.size === sides.length) throw new Error(`neither side knows scenario ${scenario}`);
      }
    }
    const [before, after] = sides.map((s) => medians(summarize(s.runs)));
    const has = (m: MetricMap, scenario: string) => Object.keys(m[scenario] ?? {}).length > 0;
    const limits = (Bun.TOML.parse(readFileSync(join(root, "apps/desktop/tests/perf_budget.toml"), "utf8")) as {
      limits: Record<string, number>;
    }).limits;
    const rows = diffMetrics(
      before.values,
      after.values,
      limits,
      { before: before.noisyOnly, after: after.noisyOnly },
      { before: before.ranges, after: after.ranges },
    );
    const empty = args.scenarios.filter((sc) => !has(before.values, sc) && !has(after.values, sc));
    // Checked before the table: it must not say "No regression" about the others.
    if (rows.length && empty.length) throw new Error(`no metric measured for ${empty.join(", ")}`);
    const alone = oneSided(before.values, after.values, limits, { before: before.noisyOnly, after: after.noisyOnly });
    const md = abMarkdown(rows, baseSha.slice(0, 12), headSha.slice(0, 12), checksums, alone);
    writeFileSync(report, md);
    console.log("\n" + md);
    if (!rows.length) throw new Error("nothing was compared: no metric was measured on both sides");
    return 0;
  } catch (e) {
    console.error((e as Error).message);
    return 1;
  } finally {
    cleanup();
  }
}

if (import.meta.main) process.exit(await main());
