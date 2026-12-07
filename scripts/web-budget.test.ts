import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { callTotals, missingCallFiles, overBudget, overCallBudget, parseCeiling, totals } from "./web/check-budget.ts";

const budgets = {
  "web.wasm": "<= 14 MB",
  "web.js": "<= 400 KB",
  "web.css": "<= 60 KB",
  "web.fonts": "<= 3 MB",
};

test("a ceiling reads as bytes", () => {
  expect(parseCeiling("<= 14 MB")).toBe(14_000_000);
  expect(parseCeiling("<= 400 KB")).toBe(400_000);
  expect(() => parseCeiling("lots")).toThrow();
});

test("sizes are summed by kind", () => {
  const t = totals([
    { name: "parla_web_bg-1.wasm", size: 10 },
    { name: "parla_web-1.js", size: 3 },
    { name: "boot-1.js", size: 2 },
    { name: "boot-1.css", size: 4 },
    { name: "Inter-Regular-1.ttf", size: 5 },
    { name: "Inter-Bold-1.ttf", size: 6 },
  ]);
  expect(t).toEqual({ wasm: 10, js: 5, css: 4, fonts: 11 });
});

test("a dist over a ceiling fails and one within passes", () => {
  expect(overBudget({ wasm: 9_000_000, js: 200_000, css: 20_000, fonts: 2_000_000 }, budgets)).toEqual([]);
  const over = overBudget({ wasm: 15_000_000, js: 500_000, css: 1, fonts: 1 }, budgets);
  expect(over.length).toBe(2);
  expect(over[0]).toContain("web.wasm");
  expect(over[1]).toContain("web.js");
});

test("a missing ceiling is a failure, so a rename cannot switch the check off", () => {
  expect(overBudget({ wasm: 1, js: 1, css: 1, fonts: 1 }, {})).toHaveLength(4);
});

test("the committed budget file has every ceiling", () => {
  const raw = readFileSync("apps/web/tests/perf_budget.toml", "utf8");
  const parsed = (Bun.TOML.parse(raw) as { budgets: Record<string, string> }).budgets;
  expect(overBudget({ wasm: 0, js: 0, css: 0, fonts: 0 }, parsed)).toEqual([]);
});

const callBudgets = {
  "web.call.wasm": "<= 3 MB",
  "web.call.js": "<= 150 KB",
  "web.call.css": "<= 20 KB",
  "web.call.workers": "<= 2 MB",
};

test("the call module's sizes are summed by role: the page, and every worker file apart", () => {
  const t = callTotals([
    { path: "assets/parla_web_call_bg-1.wasm", size: 100 },
    { path: "assets/parla_web_call-1.js", size: 10 },
    { path: "assets/main-1.js", size: 1 },
    { path: "assets/style-1.css", size: 4 },
    { path: "assets/neteq_worker_bg-1.wasm", size: 20 },
    { path: "assets/neteq_worker-1.js", size: 2 },
    { path: "assets/neteq_worker_loader-1.js", size: 1 },
    { path: "assets/worker_decoder_bg-1.wasm", size: 30 },
    { path: "assets/worker_decoder-1.js", size: 3 },
    { path: "assets/worker_decoder_loader-1.js", size: 1 },
    { path: "assets/track-processor-1.js", size: 5 },
    { path: "root/mic_encoder_bg.wasm", size: 40 },
    { path: "root/mic_encoder_worklet.js", size: 6 },
    { path: "index.html", size: 999 },
  ]);
  expect(t).toEqual({ wasm: 100, js: 11, css: 4, workers: 20 + 2 + 1 + 30 + 3 + 1 + 5 + 40 + 6 });
});

test("a call module over a ceiling fails, a missing ceiling fails, one within passes", () => {
  expect(overCallBudget({ wasm: 2_200_000, js: 90_000, css: 5_000, workers: 1_300_000 }, callBudgets)).toEqual([]);
  const over = overCallBudget({ wasm: 4_000_000, js: 1, css: 1, workers: 3_000_000 }, callBudgets);
  expect(over.length).toBe(2);
  expect(over[0]).toContain("web.call.wasm");
  expect(over[1]).toContain("web.call.workers");
  expect(overCallBudget({ wasm: 1, js: 1, css: 1, workers: 1 }, {})).toHaveLength(4);
});

test("the app's wasm ceiling is the one the app had before the call module: the call module is a separate file", () => {
  const raw = readFileSync("apps/web/tests/perf_budget.toml", "utf8");
  const parsed = (Bun.TOML.parse(raw) as { budgets: Record<string, string> }).budgets;
  expect(parsed["web.wasm"]).toBe("<= 16 MB");
  expect(overCallBudget({ wasm: 0, js: 0, css: 0, workers: 0 }, parsed)).toEqual([]);
});

const COMPLETE = [
  "index.html",
  "assets/main-1.js",
  "assets/parla_web_call-1.js",
  "assets/parla_web_call_bg-1.wasm",
  "assets/style-1.css",
  "assets/track-processor-1.js",
  "assets/neteq_worker-1.js",
  "assets/neteq_worker_bg-1.wasm",
  "assets/neteq_worker_loader-1.js",
  "assets/worker_decoder-1.js",
  "assets/worker_decoder_bg-1.wasm",
  "assets/worker_decoder_loader-1.js",
  "root/mic_encoder_bg.wasm",
  "root/mic_encoder_worklet.js",
];

test("a complete call module misses nothing, and each missing piece is named", () => {
  expect(missingCallFiles(COMPLETE)).toEqual([]);
  expect(missingCallFiles(["index.html"]).length).toBeGreaterThan(5);
  for (const gone of COMPLETE) {
    const m = missingCallFiles(COMPLETE.filter((f) => f !== gone));
    expect(m, gone).toHaveLength(1);
  }
});

describe("the command line", () => {
  const run = (callFiles: string[] | null) => {
    const dist = mkdtempSync(join(tmpdir(), "web-budget-"));
    mkdirSync(join(dist, "assets"), { recursive: true });
    writeFileSync(join(dist, "assets/a.wasm"), "a");
    for (const f of callFiles ?? []) {
      mkdirSync(join(dist, "call", f.split("/").slice(0, -1).join("/")), { recursive: true });
      writeFileSync(join(dist, "call", f), "x");
    }
    const p = Bun.spawnSync(["bun", join(import.meta.dir, "web/check-budget.ts"), dist, "apps/web/tests/perf_budget.toml"], {
      cwd: join(import.meta.dir, ".."),
      stdout: "pipe",
      stderr: "pipe",
    });
    return { code: p.exitCode, err: p.stderr.toString() };
  };
  test("a missing dist/call fails", () => {
    const r = run(null);
    expect(r.code).toBe(1);
    expect(r.err).toContain("call module is missing");
  });
  test("a dist/call with only index.html fails and names what is missing", () => {
    const r = run(["index.html"]);
    expect(r.code).toBe(1);
    expect(r.err).toContain("mic_encoder_worklet.js");
    expect(r.err).toContain("neteq_worker");
  });
  test("a complete dist/call passes", () => {
    expect(run(COMPLETE).code).toBe(0);
  });
});
