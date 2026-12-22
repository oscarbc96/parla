import { describe, expect, test } from "bun:test";
import {
  belongsTo,
  compareMarkdown,
  parseArgs,
  parseMem,
  parseNettop,
  parsePs,
  parseTopBlock,
  splitTopBlocks,
  stat,
  summarizeApp,
  type AppResult,
  type Sample,
} from "./perf-compare";

describe("args", () => {
  test("sample with two apps", () => {
    const a = parseArgs(["sample", "--app", "com.example.a", "--app", "b", "--seconds", "30", "--label", "idle"]);
    expect(a.cmd).toBe("sample");
    expect(a.apps).toEqual(["com.example.a", "b"]);
    expect(a.seconds).toBe(30);
    expect(a.interval).toBe(1);
    expect(a.label).toBe("idle");
    expect(a.out).toBe("target/perf/compare");
  });
  test("start needs --restart-ok to quit an app", () => {
    const a = parseArgs(["start", "--app", "com.example.a", "--runs", "2", "--restart-ok"]);
    expect(a.cmd).toBe("start");
    expect(a.runs).toBe(2);
    expect(a.restartOk).toBe(true);
  });
  test("unknown flag and missing app fail", () => {
    expect(() => parseArgs(["sample", "--nope", "1"])).toThrow();
    expect(() => parseArgs(["sample", "--seconds", "1"])).toThrow();
    expect(() => parseArgs(["dance"])).toThrow();
  });
});

describe("parsers", () => {
  test("memory units with top's +/- marks", () => {
    expect(parseMem("128M")).toBe(128 * 1024 * 1024);
    expect(parseMem("64273K")).toBe(64273 * 1024);
    expect(parseMem("45M-")).toBe(45 * 1024 * 1024);
    expect(parseMem("1.5G+")).toBe(1.5 * 1024 ** 3);
    expect(parseMem("0B")).toBe(0);
  });
  test("top blocks split on the timestamp line", () => {
    const text = [
      "Processes: 1 total",
      "2026/12/21 13:06:01",
      "PID    %CPU #TH IDLEW POWER MEM  CSW",
      "76068  0.0  19  206   0.0   46M   398219",
      "Processes: 1 total",
      "2026/12/21 13:06:03",
      "PID    %CPU #TH IDLEW POWER MEM  CSW",
      "76068  1.5  20  210   2.5   47M+  398229+",
    ].join("\n");
    const blocks = splitTopBlocks(text);
    expect(blocks.length).toBe(2);
    const rows = parseTopBlock(blocks[1]);
    expect(rows.get(76068)).toEqual({ cpu: 1.5, threads: 20, idlew: 210, power: 2.5, mem: 47 * 1024 * 1024, csw: 398229 });
  });
  test("ps lines keep paths with spaces", () => {
    const m = parsePs("  76070 121408 /Applications/X.app/Contents/Frameworks/X Helper (Renderer).app/Contents/MacOS/X Helper (Renderer)\n");
    expect(m.get(76070)).toEqual({
      rss: 121408 * 1024,
      comm: "/Applications/X.app/Contents/Frameworks/X Helper (Renderer).app/Contents/MacOS/X Helper (Renderer)",
    });
  });
  test("nettop totals per pid, names with dots", () => {
    const m = parseNettop(",bytes_in,bytes_out,\nlaunchd.1,656,0,\nX Helper.v2.4242,100,50,\n");
    expect(m.get(1)).toEqual({ rx: 656, tx: 0 });
    expect(m.get(4242)).toEqual({ rx: 100, tx: 50 });
  });
});

describe("attribution", () => {
  test("bundle path prefix or process name", () => {
    const app = { path: "/Applications/X.app", name: "x" };
    expect(belongsTo("/Applications/X.app/Contents/MacOS/x", app)).toBe(true);
    expect(belongsTo("/Applications/X.application/Contents/MacOS/y", app)).toBe(false);
    expect(belongsTo("/usr/bin/x", { name: "x" })).toBe(true);
    expect(belongsTo("/usr/bin/xy", { name: "x" })).toBe(false);
  });
});

describe("stats", () => {
  test("mean, p95 and max", () => {
    const s = stat(Array.from({ length: 20 }, (_, i) => i + 1));
    expect(s.mean).toBe(10.5);
    expect(s.p95).toBe(19);
    expect(s.max).toBe(20);
    expect(stat([]).mean).toBe(0);
  });
  test("summarizeApp sums processes per sample and counts wakeups as a rate", () => {
    const samples: Sample[] = [
      { t: 0, procs: new Map([[1, { cpu: 0, threads: 10, idlew: 100, power: 0, mem: 100, csw: 1000, rss: 200 }]]) },
      {
        t: 1,
        procs: new Map([
          [1, { cpu: 2, threads: 10, idlew: 110, power: 1, mem: 100, csw: 0, rss: 200 }],
          [2, { cpu: 1, threads: 5, idlew: 4, power: 1, mem: 50, csw: 0, rss: 60 }],
        ]),
      },
      {
        t: 3,
        procs: new Map([
          [1, { cpu: 4, threads: 11, idlew: 120, power: 3, mem: 110, csw: 1030, rss: 210 }],
          [2, { cpu: 1, threads: 5, idlew: 6, power: 1, mem: 50, csw: 3, rss: 60 }],
        ]),
      },
    ];
    const r = summarizeApp(samples);
    expect(r.cpu.mean).toBe(4); // (3 + 5) / 2, the first sample has no delta
    expect(r.power.mean).toBe(3);
    expect(r.rssMax).toBe(270);
    expect(r.footprintMax).toBe(160);
    expect(r.threadsMax).toBe(16);
    expect(r.processesMax).toBe(2);
    expect(r.wakeupsPerSec).toBeCloseTo((20 + 6) / 3);
    expect(r.cswPerSec).toBeCloseTo((30 + 3) / 3);
  });
});

describe("markdown", () => {
  test("one column per app, rows per metric", () => {
    const base: AppResult = {
      app: "A",
      version: "1.0",
      bundleBytes: 10 * 1024 * 1024,
      dataBytes: 5 * 1024 * 1024,
      cpu: { mean: 0.5, p95: 1, max: 2 },
      power: { mean: 0.4, p95: 1, max: 1 },
      rssMean: 100 * 1024 * 1024,
      rssMax: 120 * 1024 * 1024,
      footprintMean: 80 * 1024 * 1024,
      footprintMax: 90 * 1024 * 1024,
      threadsMax: 20,
      processesMax: 1,
      wakeupsPerSec: 3.25,
      cswPerSec: 12.4,
      netRx: 2048,
      netTx: 1024,
    };
    const md = compareMarkdown("idle", 600, [base, { ...base, app: "B", version: "2.0" }]);
    expect(md).toContain("| Metric | A 1.0 | B 2.0 |");
    expect(md).toContain("| CPU % mean | 0.5 | 0.5 |");
    expect(md).toContain("| RSS max (MB) | 120 | 120 |");
    expect(md).toContain("| Idle wakeups / s | 3.3 | 3.3 |");
    expect(md).toContain("| Network in (KB) | 2.0 | 2.0 |");
    expect(md).toContain("| Context switches / s | 12 | 12 |");
  });
});
