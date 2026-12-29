// Enforces apps/web/tests/perf_budget.toml against a built dist
// (apps/web/dist): the wasm, the JavaScript, the CSS and the fonts must stay
// under their ceilings, and so must the call module (dist/call: its page wasm,
// JavaScript and CSS, and every worker file apart). `web:build` runs it; `bun scripts/web/check-budget.ts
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

export type CallTotals = { wasm: number; js: number; css: number; workers: number };

/** Files of the call module the page loads inside workers and worklets (their glue, loaders and wasm). */
const WORKER = /^(?:assets|root)\/(?:neteq_worker|worker_decoder|track-processor|mic_encoder)/;

/** What the files of `dist/call` (paths relative to it) add up to, by role. */
export function callTotals(files: { path: string; size: number }[]): CallTotals {
  const t: CallTotals = { wasm: 0, js: 0, css: 0, workers: 0 };
  for (const { path, size } of files) {
    if (WORKER.test(path)) t.workers += size;
    else if (path.endsWith(".wasm")) t.wasm += size;
    else if (path.endsWith(".js")) t.js += size;
    else if (path.endsWith(".css")) t.css += size;
  }
  return t;
}

/** The ceilings the call module's totals break, as messages; empty when within budget. */
export function overCallBudget(t: CallTotals, budgets: Record<string, string>): string[] {
  const out: string[] = [];
  for (const kind of ["wasm", "js", "css", "workers"] as const) {
    const id = `web.call.${kind}`;
    const raw = budgets[id];
    if (raw === undefined) {
      out.push(`${id}: no ceiling in perf_budget.toml`);
      continue;
    }
    if (t[kind] > parseCeiling(raw)) out.push(`${id}: ${t[kind]} bytes is over the ceiling ${raw}`);
  }
  return out;
}

/** What a complete call module holds: a pattern per file the page needs (paths relative to dist/call). */
const CALL_REQUIRED: [string, RegExp][] = [
  ["index.html", /^index\.html$/],
  ["assets/main-*.js", /^assets\/main-[^/]+\.js$/],
  ["assets/parla_web_call-*.js", /^assets\/parla_web_call-[^/]+\.js$/],
  ["assets/parla_web_call_bg-*.wasm", /^assets\/parla_web_call_bg-[^/]+\.wasm$/],
  ["assets/style-*.css", /^assets\/style-[^/]+\.css$/],
  ["assets/track-processor-*.js", /^assets\/track-processor-[^/]+\.js$/],
  ["assets/neteq_worker-*.js", /^assets\/neteq_worker-[^/]+\.js$/],
  ["assets/neteq_worker_bg-*.wasm", /^assets\/neteq_worker_bg-[^/]+\.wasm$/],
  ["assets/neteq_worker_loader-*.js", /^assets\/neteq_worker_loader-[^/]+\.js$/],
  ["assets/worker_decoder-*.js", /^assets\/worker_decoder-[^/]+\.js$/],
  ["assets/worker_decoder_bg-*.wasm", /^assets\/worker_decoder_bg-[^/]+\.wasm$/],
  ["assets/worker_decoder_loader-*.js", /^assets\/worker_decoder_loader-[^/]+\.js$/],
  ["root/mic_encoder_bg.wasm", /^root\/mic_encoder_bg\.wasm$/],
  ["root/mic_encoder_worklet.js", /^root\/mic_encoder_worklet\.js$/],
];

/** The files a complete call module has and `paths` lacks; empty when nothing is missing. */
export function missingCallFiles(paths: string[]): string[] {
  return CALL_REQUIRED.filter(([, re]) => !paths.some((p) => re.test(p))).map(([name]) => name);
}

/** Every file under `dir`, as paths relative to it with forward slashes. */
function listFiles(dir: string, prefix = ""): { path: string; size: number }[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
    e.isDirectory()
      ? listFiles(join(dir, e.name), `${prefix}${e.name}/`)
      : [{ path: `${prefix}${e.name}`, size: statSync(join(dir, e.name)).size }],
  );
}

if (import.meta.main) {
  // `--no-call`: the demo build ships no call module.
  const args = process.argv.slice(2).filter((a) => a !== "--no-call");
  const withCall = !process.argv.includes("--no-call");
  const dist = args[0] ?? "apps/web/dist";
  const file = args[1] ?? "apps/web/tests/perf_budget.toml";
  const dir = join(dist, "assets");
  const files = readdirSync(dir).map((name) => ({ name, size: statSync(join(dir, name)).size }));
  const budgets = (Bun.TOML.parse(readFileSync(file, "utf8")) as { budgets: Record<string, string> })
    .budgets;
  const t = totals(files);
  const problems = overBudget(t, budgets);
  // The call module is part of every build: its absence is a failure, not a pass.
  const callDir = join(dist, "call");
  let c: CallTotals | undefined;
  if (withCall) {
    try {
      c = callTotals(listFiles(callDir));
    } catch {
      problems.push(`${callDir}: the call module is missing`);
    }
  }
  if (c) {
    const missing = missingCallFiles(listFiles(callDir).map((f) => f.path));
    if (missing.length > 0) problems.push(`${callDir}: the call module is incomplete, missing ${missing.join(", ")}`);
    problems.push(...overCallBudget(c, budgets));
  }
  if (problems.length > 0) {
    console.error(`web budget: ${problems.join("\n")}`);
    process.exit(1);
  }
  console.log(`web budget: ok (wasm ${t.wasm}, js ${t.js}, css ${t.css}, fonts ${t.fonts} bytes)`);
  if (c) console.log(`web budget: call ok (wasm ${c.wasm}, js ${c.js}, css ${c.css}, workers ${c.workers} bytes)`);
}
