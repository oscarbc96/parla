import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { overBudget, parseCeiling, totals } from "./web/check-budget.ts";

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
