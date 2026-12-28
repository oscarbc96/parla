import { describe, expect, test } from "bun:test";
import { abMarkdown, diffMetrics, flagRegression, medians, oneSided } from "./perf-ab";
import { parseArgs, summarize, type Run } from "./perf-suite";

describe("flagRegression", () => {
  test("more than 10 percent worse is a regression", () => {
    expect(flagRegression(100, 111, undefined).regression).toBe(true);
    expect(flagRegression(100, 110, undefined).regression).toBe(false);
    expect(flagRegression(100, 90, undefined).regression).toBe(false);
  });
  test("over budget is flagged whatever the delta", () => {
    expect(flagRegression(100, 100, 90).overBudget).toBe(true);
    expect(flagRegression(100, 80, 90).overBudget).toBe(false);
    expect(flagRegression(100, 80, undefined).overBudget).toBe(false);
  });
  test("a zero baseline only regresses when the value grows", () => {
    expect(flagRegression(0, 0, undefined).regression).toBe(false);
    expect(flagRegression(0, 5, undefined).regression).toBe(true);
  });
});

describe("diffMetrics", () => {
  const base = { idle: { cpu: 1, rss: 100 }, scroll: { fps: 60 } };
  const head = { idle: { cpu: 1.5, rss: 95 }, scroll: { fps: 60 } };
  test("one row per metric with delta and percent", () => {
    const rows = diffMetrics(base, head, { "idle.cpu": 2, "idle.rss": 90 });
    const cpu = rows.find((r) => r.key === "idle.cpu")!;
    expect(cpu.delta).toBeCloseTo(0.5);
    expect(cpu.pct).toBeCloseTo(50);
    expect(cpu.regression).toBe(true);
    expect(cpu.overBudget).toBe(false);
    expect(rows.find((r) => r.key === "idle.rss")!.overBudget).toBe(true);
    expect(rows.find((r) => r.key === "scroll.fps")!.delta).toBe(0);
  });
  test("a metric missing on one side gets no before and after row", () => {
    expect(diffMetrics({ a: { m: 1 } }, { b: { m: 1 } }, {})).toEqual([]);
  });
});

describe("abMarkdown", () => {
  test("renders the table and flags", () => {
    const rows = diffMetrics({ idle: { cpu: 1 } }, { idle: { cpu: 2 } }, { "idle.cpu": 1.5 });
    const md = abMarkdown(rows, "abc", "def");
    expect(md).toContain("| Scenario | Metric | Before | Before min to max | After | After min to max | Delta | Budget | Flag |");
    expect(md).toContain("| idle | cpu | 1.00 | - | 2.00 | - | +1.00 (+100.0%) | <= 1.50 | REGRESSION, OVER BUDGET |");
    expect(md).toContain("abc");
  });
  test("says so when nothing is flagged", () => {
    const rows = diffMetrics({ idle: { cpu: 1 } }, { idle: { cpu: 1 } }, {});
    expect(abMarkdown(rows, "a", "b")).toContain("No regression");
  });
});

describe("absolute floor", () => {
  test("a delta below the floor is never a regression", () => {
    const cases = [
      ["cpu_pct", 0.008, 0.013],
      ["wakeups_per_s", 0.1, 0.15],
      ["frames", 0, 0.5],
    ] as const;
    for (const [metric, b, a] of cases) {
      const [row] = diffMetrics({ idle: { [metric]: b } }, { idle: { [metric]: a } }, {});
      expect(row.regression).toBe(false);
    }
  });
  test("a delta at or above the floor is still judged", () => {
    const [frames] = diffMetrics({ idle: { frames: 0 } }, { idle: { frames: 1 } }, {});
    expect(frames.regression).toBe(true);
    const [cpu] = diffMetrics({ idle: { cpu_pct: 1 } }, { idle: { cpu_pct: 1.2 } }, {});
    expect(cpu.regression).toBe(true);
  });
  test("the floor does not hide a value over budget", () => {
    const [row] = diffMetrics({ idle: { frames: 0 } }, { idle: { frames: 0.5 } }, { "idle.frames": 0 });
    expect(row.overBudget).toBe(true);
  });
});

describe("noisy runs", () => {
  const run = (cpu_pct: number, noisy: boolean): Run => ({ scenario: "scroll", noisy, metrics: { cpu_pct } });
  const quiet = medians(summarize([run(10, false), run(99, true)]));
  const noisy = medians(summarize([run(20, true)]));

  test("medians use quiet runs and record the noisy-only ones", () => {
    expect(quiet.values.scroll.cpu_pct).toBe(10);
    expect(quiet.noisyOnly.has("scroll.cpu_pct")).toBe(false);
    expect(noisy.values.scroll.cpu_pct).toBe(20);
    expect(noisy.noisyOnly.has("scroll.cpu_pct")).toBe(true);
  });
  test("a noisy side is not judged as a regression", () => {
    for (const [b, a] of [[quiet, noisy], [noisy, quiet]]) {
      const [row] = diffMetrics(b.values, a.values, {}, { before: b.noisyOnly, after: a.noisyOnly });
      expect(row.regression).toBe(false);
      const md = abMarkdown([row], "a", "b");
      expect(md).toContain("noisy, not judged");
      expect(md).not.toContain("No regression beyond 10% and nothing over budget.");
    }
  });
  test("the budget is only judged on a quiet after side", () => {
    const limits = { "scroll.cpu_pct": 5 };
    const [bad] = diffMetrics(quiet.values, noisy.values, limits, { before: quiet.noisyOnly, after: noisy.noisyOnly });
    expect(bad.overBudget).toBe(false);
    const [over] = diffMetrics(noisy.values, quiet.values, limits, { before: noisy.noisyOnly, after: quiet.noisyOnly });
    expect(over.overBudget).toBe(true);
    expect(abMarkdown([over], "a", "b")).toContain("| OVER BUDGET, noisy, not judged |");
  });
});

describe("--runs", () => {
  test("a positive whole number is taken", () => {
    expect(parseArgs(["--runs", "5"]).runs).toBe(5);
  });
  for (const argv of [["--runs"], ["--runs", "x"], ["--runs", "0"], ["--runs", "-1"], ["--runs", "1.5"], ["--runs", ""]]) {
    test(`${JSON.stringify(argv)} is an error`, () => {
      expect(() => parseArgs(argv)).toThrow("--runs needs a positive whole number");
    });
  }
});

describe("empty comparison", () => {
  test("is an error, never No regression", () => {
    const md = abMarkdown([], "a", "b");
    expect(md).toContain("ERROR: nothing was compared");
    expect(md).not.toContain("No regression");
  });
});

describe("one side only", () => {
  const before = { idle: { cpu: 1, old: 7 }, gone: { m: 1 } };
  const after = { idle: { cpu: 1, fresh: 9 }, added: { m: 3 } };
  const limits = { "idle.fresh": 5, "added.m": 5, "idle.old": 5 };
  const rows = diffMetrics(before, after, limits);
  const md = (noisy?: Set<string>) =>
    abMarkdown(rows, "a", "b", undefined, oneSided(before, after, limits, noisy && { before: new Set(), after: noisy }));

  test("metrics and scenarios are listed as not compared", () => {
    const t = md();
    expect(t).toContain("Not compared");
    expect(t).toContain("| idle | old | base only | 7.00 | <= 5.00 | - |");
    expect(t).toContain("| gone | m | base only | 1.00 | - | - |");
    expect(t).toContain("| added | m | HEAD only | 3.00 | <= 5.00 | - |");
    expect(t).toContain("4 metric(s) not compared");
  });
  test("a new metric over its budget is flagged", () => {
    const t = md();
    expect(t).toContain("| idle | fresh | HEAD only | 9.00 | <= 5.00 | OVER BUDGET |");
    expect(t).toContain("1 metric(s) flagged");
    expect(t).not.toContain("No regression");
  });
  test("a noisy new metric is not judged", () => {
    const t = md(new Set(["idle.fresh"]));
    expect(t).toContain("| idle | fresh | HEAD only | 9.00 | <= 5.00 | noisy, not judged |");
    expect(t).not.toContain("metric(s) flagged");
  });
});
