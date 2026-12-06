// Enforces apps/web/tests/perf_budget.toml against a built dist
// (apps/web/dist): the wasm, the JavaScript, the CSS and the fonts must stay
// under their ceilings. `web:build` runs it; `bun scripts/web/check-budget.ts
// [dist] [budget.toml]` runs it alone.

import { readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";

export type Totals = { wasm: number; js: number; css: number; fonts: number };

const UNITS: Record<string, number> = { B: 1, KB: 1000, MB: 1_000_000, GB: 1_000_000_000 };

/** `"<= 14 MB"` as bytes. */
export function parseCeiling(value: string): number {
  const m = /^<=\s*(\d+(?:\.\d+)?)\s*(B|KB|MB|GB)$/.exec(value.trim());
  if (!m) throw new Error(`not a size ceiling: ${value}`);
  return Math.round(Number(m[1]) * UNITS[m[2]]);
}

/** What the files of `assets/` add up to, by kind. */
export function totals(files: { name: string; size: number }[]): Totals {
  const t: Totals = { wasm: 0, js: 0, css: 0, fonts: 0 };
  for (const { name, size } of files) {
    if (name.endsWith(".wasm")) t.wasm += size;
    else if (name.endsWith(".js")) t.js += size;
    else if (name.endsWith(".css")) t.css += size;
    else if (name.endsWith(".ttf") || name.endsWith(".woff2")) t.fonts += size;
  }
  return t;
}

/** The ceilings the totals break, as messages; empty when within budget. */
export function overBudget(t: Totals, budgets: Record<string, string>): string[] {
  const out: string[] = [];
  for (const kind of ["wasm", "js", "css", "fonts"] as const) {
    const id = `web.${kind}`;
    const raw = budgets[id];
    if (raw === undefined) {
      out.push(`${id}: no ceiling in perf_budget.toml`);
      continue;
    }
    const ceiling = parseCeiling(raw);
    if (t[kind] > ceiling) out.push(`${id}: ${t[kind]} bytes is over the ceiling ${raw}`);
  }
  return out;
}

if (import.meta.main) {
  const dist = process.argv[2] ?? "apps/web/dist";
  const file = process.argv[3] ?? "apps/web/tests/perf_budget.toml";
  const dir = join(dist, "assets");
  const files = readdirSync(dir).map((name) => ({ name, size: statSync(join(dir, name)).size }));
  const budgets = (Bun.TOML.parse(readFileSync(file, "utf8")) as { budgets: Record<string, string> })
    .budgets;
  const t = totals(files);
  const problems = overBudget(t, budgets);
  if (problems.length > 0) {
    console.error(`web budget: ${problems.join("\n")}`);
    process.exit(1);
  }
  console.log(`web budget: ok (wasm ${t.wasm}, js ${t.js}, css ${t.css}, fonts ${t.fonts} bytes)`);
}
