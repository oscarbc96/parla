/**
 * Samples the resource use of running desktop apps side by side (macOS).
 *
 *   mise run perf:compare -- sample --app <bundle id | .app path | process name> [--app ...]
 *                            [--seconds 60] [--interval 1] [--label idle] [--out target/perf/compare]
 *   mise run perf:compare -- start --app <bundle id> [--runs 3] --restart-ok
 *   mise run perf:compare -- report [--out target/perf/compare]
 *
 * `sample` runs one `top -l` over every process for the window and, at each
 * top sample, one `ps` to map processes to apps: a process belongs to an app
 * when its executable lies inside the app bundle (every helper of an Electron
 * app), or, for a process name, when its executable is called that. Per app
 * it sums all its processes per sample and reports CPU % (mean, p95), energy
 * impact (top POWER, the Activity Monitor number), RSS and physical footprint
 * (top MEM), threads, processes, idle wakeups and context switches per second, network bytes over
 * the window (nettop), the bundle size and its data and caches on disk.
 * Writes `<label>.json` and `<label>.md` under the out directory.
 *
 * `start` quits the app, relaunches it with `open -b` and times how long the
 * first window takes to appear (System Events). It quits a running app, so it
 * refuses without `--restart-ok`. Writes `start.json`.
 *
 * `report` joins every `<label>.json` and `start.json` there into `summary.md`.
 *
 * Guide: docs/perf/compare.md. This is a manual measurement tool, not app code,
 * so it may poll and sleep where the app never would.
 */
import { cpus, homedir, loadavg } from "node:os";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join, resolve } from "node:path";

export interface Args {
  cmd: "sample" | "start" | "report";
  apps: string[];
  seconds: number;
  interval: number;
  label: string;
  out: string;
  runs: number;
  restartOk: boolean;
}

export function parseArgs(argv: string[]): Args {
  const cmd = argv[0];
  if (cmd !== "sample" && cmd !== "start" && cmd !== "report") {
    throw new Error(`usage: perf:compare -- sample|start|report [flags] (got ${cmd ?? "nothing"})`);
  }
  const a: Args = { cmd, apps: [], seconds: 60, interval: 1, label: "sample", out: "target/perf/compare", runs: 3, restartOk: false };
  for (let i = 1; i < argv.length; i++) {
    const f = argv[i];
    if (f === "--restart-ok") {
      a.restartOk = true;
      continue;
    }
    const v = argv[++i];
    if (v === undefined) throw new Error(`${f} needs a value`);
    if (f === "--app") a.apps.push(v);
    else if (f === "--seconds") a.seconds = Number(v);
    else if (f === "--interval") a.interval = Number(v);
    else if (f === "--label") a.label = v;
    else if (f === "--out") a.out = v;
    else if (f === "--runs") a.runs = Number(v);
    else throw new Error(`unknown argument ${f}`);
  }
  if (cmd !== "report" && a.apps.length === 0) throw new Error("give at least one --app");
  return a;
}

// ---------- parsers ----------

/** top's memory column: `128M`, `64273K`, `1.5G+`, `45M-`, `0B`. */
export function parseMem(s: string): number {
  const m = /^(-?[\d.]+)([BKMG])?[+-]?$/.exec(s.trim());
  if (!m) return 0;
  const mult = { B: 1, K: 1024, M: 1024 ** 2, G: 1024 ** 3 }[(m[2] ?? "B") as "B"];
  return Number(m[1]) * mult;
}

const TOP_STAMP = /^\d{4}\/\d\d\/\d\d \d\d:\d\d:\d\d$/;

/** Splits `top -l` output into one block per sample, each starting at its timestamp line. */
export function splitTopBlocks(text: string): string[][] {
  const blocks: string[][] = [];
  for (const line of text.split("\n")) {
    if (TOP_STAMP.test(line.trim())) blocks.push([]);
    else if (blocks.length) blocks[blocks.length - 1].push(line);
  }
  return blocks;
}

export interface TopRow {
  cpu: number;
  threads: number;
  idlew: number;
  power: number;
  mem: number;
  csw: number;
}

/** Rows of one sample for `-stats pid,cpu,th,idlew,power,mem,csw`. */
export function parseTopBlock(lines: string[]): Map<number, TopRow> {
  const rows = new Map<number, TopRow>();
  for (const line of lines) {
    const c = line.trim().split(/\s+/);
    if (c.length < 7 || !/^\d+$/.test(c[0])) continue;
    const n = (s: string) => Number(s.replace(/[+-]$/, "").replace(/\/.*$/, "")) || 0;
    rows.set(Number(c[0]), {
      cpu: n(c[1]),
      threads: n(c[2]),
      idlew: n(c[3]),
      power: n(c[4]),
      mem: parseMem(c[5]),
      csw: n(c[6]),
    });
  }
  return rows;
}

/** `ps -axo pid=,rss=,comm=`: rss in bytes and the full executable path. */
export function parsePs(text: string): Map<number, { rss: number; comm: string }> {
  const m = new Map<number, { rss: number; comm: string }>();
  for (const line of text.split("\n")) {
    const r = /^\s*(\d+)\s+(\d+)\s+(.+)$/.exec(line);
    if (r) m.set(Number(r[1]), { rss: Number(r[2]) * 1024, comm: r[3] });
  }
  return m;
}

/** `nettop -P -L 1 -x -J bytes_in,bytes_out`: `name.pid,in,out,` per process. */
export function parseNettop(text: string): Map<number, { rx: number; tx: number }> {
  const m = new Map<number, { rx: number; tx: number }>();
  for (const line of text.split("\n")) {
    const r = /^(.*)\.(\d+),(\d+),(\d+),?$/.exec(line.trim());
    if (r) m.set(Number(r[2]), { rx: Number(r[3]), tx: Number(r[4]) });
  }
  return m;
}

export interface AppRef {
  /** The .app bundle; every process whose executable lies inside belongs to the app. */
  path?: string;
  /** Executable name, used when there is no bundle. */
  name: string;
}

export function belongsTo(comm: string, app: AppRef): boolean {
  if (app.path) return comm.startsWith(app.path.replace(/\/$/, "") + "/");
  return basename(comm) === app.name;
}

// ---------- stats ----------

export interface Stat {
  mean: number;
  p95: number;
  max: number;
}

/** Mean, nearest-rank p95 and max. */
export function stat(v: number[]): Stat {
  if (!v.length) return { mean: 0, p95: 0, max: 0 };
  const s = [...v].sort((a, b) => a - b);
  return {
    mean: v.reduce((a, b) => a + b, 0) / v.length,
    p95: s[Math.max(0, Math.ceil(0.95 * s.length) - 1)],
    max: s[s.length - 1],
  };
}

export interface Proc extends TopRow {
  rss: number;
}

/** One top sample, restricted to one app's processes; `t` in seconds from the first. */
export interface Sample {
  t: number;
  procs: Map<number, Proc>;
}

export interface Summary {
  cpu: Stat;
  power: Stat;
  rssMean: number;
  rssMax: number;
  footprintMean: number;
  footprintMax: number;
  threadsMax: number;
  processesMax: number;
  wakeupsPerSec: number;
  cswPerSec: number;
}

/**
 * Sums processes per sample. CPU and energy skip the first sample (top has no
 * delta for it yet). Idle wakeups are cumulative in top: the rate is the rise
 * per process from its first sample (from 0 for a process started during the
 * window) over the window.
 */
export function summarizeApp(samples: Sample[]): Summary {
  const sum = (s: Sample, k: keyof Proc) => [...s.procs.values()].reduce((a, p) => a + p[k], 0);
  const timed = samples.slice(1);
  const rss = samples.map((s) => sum(s, "rss"));
  const fp = samples.map((s) => sum(s, "mem"));
  const rise = (k: "idlew" | "csw") => {
    const first = new Map<number, number>();
    const last = new Map<number, number>();
    samples.forEach((s, i) => {
      for (const [pid, p] of s.procs) {
        if (!first.has(pid)) first.set(pid, i === 0 ? p[k] : 0);
        last.set(pid, p[k]);
      }
    });
    let total = 0;
    for (const [pid, l] of last) total += Math.max(0, l - (first.get(pid) ?? 0));
    return total;
  };
  const span = samples.length > 1 ? samples[samples.length - 1].t - samples[0].t : 0;
  const mean = (v: number[]) => (v.length ? v.reduce((a, b) => a + b, 0) / v.length : 0);
  return {
    cpu: stat(timed.map((s) => sum(s, "cpu"))),
    power: stat(timed.map((s) => sum(s, "power"))),
    rssMean: mean(rss),
    rssMax: Math.max(0, ...rss),
    footprintMean: mean(fp),
    footprintMax: Math.max(0, ...fp),
    threadsMax: Math.max(0, ...samples.map((s) => sum(s, "threads"))),
    processesMax: Math.max(0, ...samples.map((s) => s.procs.size)),
    wakeupsPerSec: span > 0 ? rise("idlew") / span : 0,
    cswPerSec: span > 0 ? rise("csw") / span : 0,
  };
}

export interface AppResult extends Summary {
  app: string;
  version: string;
  bundleBytes: number;
  dataBytes: number;
  netRx: number;
  netTx: number;
}

// ---------- markdown ----------

const MB = 1024 * 1024;
const f1 = (n: number) => n.toFixed(1);
const f0 = (n: number) => Math.round(n).toString();

const ROWS: [string, (r: AppResult) => string][] = [
  ["CPU % mean", (r) => f1(r.cpu.mean)],
  ["CPU % p95", (r) => f1(r.cpu.p95)],
  ["Energy impact mean", (r) => f1(r.power.mean)],
  ["Energy impact p95", (r) => f1(r.power.p95)],
  ["RSS mean (MB)", (r) => f0(r.rssMean / MB)],
  ["RSS max (MB)", (r) => f0(r.rssMax / MB)],
  ["Footprint mean (MB)", (r) => f0(r.footprintMean / MB)],
  ["Footprint max (MB)", (r) => f0(r.footprintMax / MB)],
  ["Threads max", (r) => f0(r.threadsMax)],
  ["Processes", (r) => f0(r.processesMax)],
  ["Idle wakeups / s", (r) => f1(r.wakeupsPerSec)],
  ["Context switches / s", (r) => f0(r.cswPerSec)],
  ["Network in (KB)", (r) => f1(r.netRx / 1024)],
  ["Network out (KB)", (r) => f1(r.netTx / 1024)],
  ["App bundle (MB)", (r) => f0(r.bundleBytes / MB)],
  ["Data and caches (MB)", (r) => f0(r.dataBytes / MB)],
];

export function compareMarkdown(label: string, seconds: number, apps: AppResult[]): string {
  const head = `| Metric | ${apps.map((a) => `${a.app} ${a.version}`).join(" | ")} |`;
  const sep = `|---|${apps.map(() => "---:").join("|")}|`;
  const body = ROWS.map(([k, fn]) => `| ${k} | ${apps.map(fn).join(" | ")} |`);
  return [`### ${label} (${seconds} s)`, "", head, sep, ...body, ""].join("\n");
}

// ---------- system ----------

function run(cmd: string[]): string {
  const p = Bun.spawnSync(cmd, { stdout: "pipe", stderr: "pipe" });
  return p.stdout.toString();
}

export interface ResolvedApp extends AppRef {
  bundleId?: string;
  version: string;
}

function plist(path: string, key: string): string {
  return run(["defaults", "read", join(path, "Contents/Info"), key]).trim();
}

export function resolveApp(spec: string): ResolvedApp {
  let path: string | undefined;
  if (spec.endsWith(".app")) path = resolve(spec);
  else if (spec.includes(".") && !spec.includes("/")) {
    path = run(["osascript", "-e", `POSIX path of (path to application id "${spec}")`]).trim().replace(/\/$/, "");
    if (!path) throw new Error(`no app with bundle id ${spec}`);
  }
  if (!path) return { name: spec, version: "" };
  return {
    path,
    bundleId: plist(path, "CFBundleIdentifier"),
    name: plist(path, "CFBundleName") || basename(path, ".app"),
    version: plist(path, "CFBundleShortVersionString"),
  };
}

function du(path: string): number {
  const out = run(["du", "-sk", path]).trim();
  return (Number(out.split(/\s/)[0]) || 0) * 1024;
}

/** Folders under ~/Library where the app keeps data and caches, by bundle id or name. */
export function dataDirs(app: ResolvedApp): string[] {
  const lib = join(homedir(), "Library");
  const keys = [...new Set([app.bundleId, app.name, app.name.toLowerCase()].filter(Boolean) as string[])];
  const dirs: string[] = [];
  for (const d of ["Application Support", "Caches", "Containers", "HTTPStorages", "WebKit", "Logs", "Saved Application State"]) {
    for (const k of keys) {
      for (const p of [join(lib, d, k), join(lib, d, `${k}.savedState`)]) if (existsSync(p) && !dirs.includes(p)) dirs.push(p);
    }
  }
  const gc = join(lib, "Group Containers");
  if (app.bundleId && existsSync(gc)) {
    for (const e of readdirSync(gc)) if (e.endsWith(app.bundleId)) dirs.push(join(gc, e));
  }
  return dirs;
}

function machine() {
  return {
    date: new Date().toISOString(),
    cpu: run(["sysctl", "-n", "machdep.cpu.brand_string"]).trim(),
    memGB: Math.round(Number(run(["sysctl", "-n", "hw.memsize"])) / 1024 ** 3),
    cpus: cpus().length,
    macos: run(["sw_vers", "-productVersion"]).trim(),
    load1: Number(loadavg()[0].toFixed(2)),
  };
}

async function sample(a: Args): Promise<number> {
  const apps = a.apps.map(resolveApp);
  const m = machine();
  if (m.load1 > m.cpus / 2) console.error(`warning: load ${m.load1} on ${m.cpus} CPUs, the machine is not quiet`);
  const net0 = parseNettop(run(["nettop", "-P", "-L", "1", "-x", "-J", "bytes_in,bytes_out"]));
  const samples: Sample[][] = apps.map(() => []);
  let t0 = 0;
  const take = (block: string[]) => {
    const now = performance.now() / 1000;
    if (!t0) t0 = now;
    const rows = parseTopBlock(block);
    const ps = parsePs(run(["ps", "-axo", "pid=,rss=,comm="]));
    apps.forEach((app, i) => {
      const procs = new Map<number, Proc>();
      for (const [pid, p] of ps) {
        const r = rows.get(pid);
        if (r && belongsTo(p.comm, app)) procs.set(pid, { ...r, rss: p.rss });
      }
      samples[i].push({ t: now - t0, procs });
    });
  };
  console.log(`sampling ${apps.map((x) => x.name).join(", ")} for ${a.seconds} s`);
  // top takes longer than the interval per sample on a busy machine, so the
  // window ends on the wall clock, not on a sample count.
  const top = Bun.spawn(["top", "-l", "0", "-s", String(a.interval), "-stats", "pid,cpu,th,idlew,power,mem,csw"], {
    stdout: "pipe",
  });
  const stop = setTimeout(() => top.kill(), (a.seconds + a.interval) * 1000);
  const dec = new TextDecoder();
  let buf = "";
  let cur: string[] | null = null;
  for await (const chunk of top.stdout) {
    buf += dec.decode(chunk, { stream: true });
    const lines = buf.split("\n");
    buf = lines.pop() ?? "";
    for (const line of lines) {
      if (TOP_STAMP.test(line.trim())) {
        if (cur) take(cur);
        cur = [];
      } else if (cur) cur.push(line);
    }
  }
  await top.exited;
  clearTimeout(stop);
  const net1 = parseNettop(run(["nettop", "-P", "-L", "1", "-x", "-J", "bytes_in,bytes_out"]));
  const results: AppResult[] = apps.map((app, i) => {
    const pids = new Set(samples[i].flatMap((s) => [...s.procs.keys()]));
    let rx = 0;
    let tx = 0;
    for (const pid of pids) {
      const b = net1.get(pid);
      if (!b) continue;
      const s = net0.get(pid) ?? { rx: 0, tx: 0 };
      rx += Math.max(0, b.rx - s.rx);
      tx += Math.max(0, b.tx - s.tx);
    }
    return {
      app: app.name,
      version: app.version,
      ...summarizeApp(samples[i]),
      bundleBytes: app.path ? du(app.path) : 0,
      dataBytes: dataDirs(app).reduce((s, d) => s + du(d), 0),
      netRx: rx,
      netTx: tx,
    };
  });
  const out = resolve(a.out);
  mkdirSync(out, { recursive: true });
  const span = Math.round(samples[0].length > 1 ? samples[0][samples[0].length - 1].t : 0);
  const md = compareMarkdown(a.label, span, results);
  writeFileSync(join(out, `${a.label}.md`), md);
  writeFileSync(
    join(out, `${a.label}.json`),
    JSON.stringify({ label: a.label, seconds: span, samples: samples[0].length, machine: m, loadEnd: loadavg()[0], results }, null, 2) + "\n",
  );
  console.log("\n" + md);
  return 0;
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

function windowCount(bundleId: string): number {
  const out = run([
    "osascript",
    "-e",
    `tell application "System Events" to count windows of (first process whose bundle identifier is "${bundleId}")`,
  ]).trim();
  return Number(out) || 0;
}

async function start(a: Args): Promise<number> {
  if (!a.restartOk) {
    console.error("start quits and relaunches the app; pass --restart-ok if that is fine");
    return 2;
  }
  const res: { app: string; version: string; runsMs: number[]; median: number }[] = [];
  for (const spec of a.apps) {
    const app = resolveApp(spec);
    if (!app.bundleId || !app.path) throw new Error(`start needs a bundle id or .app path, got ${spec}`);
    const pids = () => parsePs(run(["ps", "-axo", "pid=,rss=,comm="]));
    const mine = () => [...pids()].filter(([, p]) => belongsTo(p.comm, app)).map(([pid]) => pid);
    const runsMs: number[] = [];
    for (let i = 0; i < a.runs; i++) {
      run(["osascript", "-e", `tell application id "${app.bundleId}" to quit`]);
      for (let w = 0; mine().length && w < 150; w++) await sleep(100);
      for (const pid of mine()) process.kill(pid, "SIGTERM");
      await sleep(2000);
      const t0 = performance.now();
      run(["open", "-b", app.bundleId]);
      while (windowCount(app.bundleId) === 0) {
        if (performance.now() - t0 > 60_000) throw new Error(`${app.name}: no window after 60 s`);
        await sleep(25);
      }
      const ms = Math.round(performance.now() - t0);
      runsMs.push(ms);
      console.log(`${app.name} run ${i + 1}: first window after ${ms} ms`);
      await sleep(5000);
    }
    const s = [...runsMs].sort((x, y) => x - y);
    res.push({ app: app.name, version: app.version, runsMs, median: s[s.length >> 1] });
  }
  const out = resolve(a.out);
  mkdirSync(out, { recursive: true });
  writeFileSync(join(out, "start.json"), JSON.stringify({ machine: machine(), results: res }, null, 2) + "\n");
  return 0;
}

function report(a: Args): number {
  const out = resolve(a.out);
  const parts: string[] = ["# Resource comparison", ""];
  const files = existsSync(out) ? readdirSync(out).filter((f) => f.endsWith(".json")) : [];
  const first = files.find((f) => f !== "start.json");
  if (first) {
    const m = JSON.parse(readFileSync(join(out, first), "utf8")).machine;
    parts.push(`${m.date.slice(0, 10)}, ${m.cpu}, ${m.memGB} GB, macOS ${m.macos}.`, "");
  }
  for (const f of files.filter((x) => x !== "start.json").sort()) {
    const j = JSON.parse(readFileSync(join(out, f), "utf8"));
    parts.push(compareMarkdown(j.label, j.seconds, j.results), `Load average at start ${j.machine.load1}, end ${Number(j.loadEnd).toFixed(2)}.`, "");
  }
  if (files.includes("start.json")) {
    const j = JSON.parse(readFileSync(join(out, "start.json"), "utf8"));
    parts.push("### Start to first window (ms)", "", "| App | Runs | Median |", "|---|---|---:|");
    for (const r of j.results) parts.push(`| ${r.app} ${r.version} | ${r.runsMs.join(", ")} | ${r.median} |`);
    parts.push("");
  }
  writeFileSync(join(out, "summary.md"), parts.join("\n"));
  console.log(parts.join("\n"));
  return 0;
}

export async function main(argv: string[]): Promise<number> {
  if (process.platform !== "darwin") {
    console.error("perf:compare reads top, ps and nettop on macOS only");
    return 1;
  }
  const a = parseArgs(argv);
  if (a.cmd === "sample") return sample(a);
  if (a.cmd === "start") return start(a);
  return report(a);
}

if (import.meta.main) process.exit(await main(process.argv.slice(2)));
