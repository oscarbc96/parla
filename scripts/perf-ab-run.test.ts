/** Runs the real scripts/perf-ab.ts in a throwaway repository with a fake perf-suite.ts. */
import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { run } from "./lib";

const FAKE_SUITE = `
import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";
export { basisOf } from ${JSON.stringify(join(import.meta.dir, "perf-suite.ts"))};

if (import.meta.main) {
  const side = process.cwd().replaceAll("\\\\", "/").endsWith("perf-ab/base") ? "base" : "head";
  appendFileSync(process.env.FAKE_LOG!, side + " " + (process.env.CARGO_TARGET_DIR ?? "-") + "\\n");
  const mode = process.env["FAKE_" + side.toUpperCase()];
  if (mode === "fail") process.exit(1);
  const st = { n: 1, median: mode === "over" ? 30 : 10, min: 10, max: 30 };
  mkdirSync("target/perf", { recursive: true });
  writeFileSync("target/perf/suite.json", JSON.stringify({ summary: { scroll: { runs: 1, noisyRuns: 0, metrics: { cpu_pct: { quiet: st, all: st } } } } }));
  process.exit(mode === "over" ? 1 : 0);
}
`;

let dir: string;
let repo: string;

beforeAll(() => {
  dir = mkdtempSync(join(tmpdir(), "perf-ab-"));
  repo = join(dir, "repo");
  mkdirSync(join(repo, "scripts"), { recursive: true });
  mkdirSync(join(repo, "apps/desktop/tests"), { recursive: true });
  for (const f of ["perf-ab.ts", "lib.ts"]) cpSync(join(import.meta.dir, f), join(repo, "scripts", f));
  writeFileSync(join(repo, "scripts/perf-suite.ts"), FAKE_SUITE);
  writeFileSync(join(repo, "apps/desktop/tests/perf_budget.toml"), '[limits]\n"scroll.cpu_pct" = 20\n');
  writeFileSync(join(repo, ".gitignore"), "target/\n");
  const git = (...a: string[]) =>
    run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", ...a], { cwd: repo });
  git("init", "-q");
  git("add", ".");
  git("commit", "-qm", "base");
});

afterAll(() => rmSync(dir, { recursive: true, force: true }));

function perfAb(env: Record<string, string>, targetDir?: string) {
  const log = join(dir, "suite.log");
  rmSync(log, { force: true });
  rmSync(join(repo, "target"), { recursive: true, force: true });
  // What an earlier perf:suite run leaves behind.
  mkdirSync(join(repo, "target/perf"), { recursive: true });
  const stale = { n: 1, median: 99, min: 99, max: 99 };
  writeFileSync(
    join(repo, "target/perf/suite.json"),
    JSON.stringify({ summary: { scroll: { runs: 1, noisyRuns: 0, metrics: { cpu_pct: { quiet: stale, all: stale } } } } }),
  );
  const childEnv: Record<string, string | undefined> = { ...process.env, FAKE_LOG: log, ...env };
  delete childEnv.CARGO_TARGET_DIR;
  if (targetDir !== undefined) childEnv.CARGO_TARGET_DIR = targetDir;
  const p = Bun.spawnSync(["bun", "scripts/perf-ab.ts", "--base", "HEAD"], { cwd: repo, env: childEnv });
  const sides = Object.fromEntries(
    readFileSync(log, "utf8").trim().split("\n").map((l) => [l.slice(0, l.indexOf(" ")), l.slice(l.indexOf(" ") + 1)]),
  );
  return {
    code: p.exitCode,
    out: p.stdout.toString(),
    err: p.stderr.toString(),
    report: existsSync(join(repo, "target/perf/ab.md")),
    sides: sides as { base: string; head: string },
  };
}

describe.skipIf(process.platform === "win32")("perf:ab run", () => {
  for (const side of ["head", "base"]) {
    test(`a failed ${side} run with an old suite.json present gives exit 1 and no table`, () => {
      const r = perfAb({ [`FAKE_${side.toUpperCase()}`]: "fail" });
      expect(r.code).toBe(1);
      expect(r.out).not.toContain("| Scenario |");
      expect(r.report).toBe(false);
      expect(r.err).toContain(`${side === "head" ? "HEAD" : "base"} run produced no suite.json`);
    });
  }

  test("an over-budget run still gives the table", () => {
    const r = perfAb({ FAKE_HEAD: "over" });
    expect(r.code).toBe(0);
    expect(r.out).toContain("| scroll | cpu_pct | 10.00 | 30.00 |");
    expect(r.out).toContain("OVER BUDGET");
    expect(r.report).toBe(true);
  });

  test("with CARGO_TARGET_DIR set, the two sides build into different target dirs", () => {
    const shared = join(dir, "shared-target");
    const r = perfAb({}, shared);
    expect(r.code).toBe(0);
    expect(r.sides.head).toBe(shared);
    expect(r.sides.base).not.toBe(shared);
    expect(r.sides.base.startsWith(shared)).toBe(true);
  });

  test("a relative CARGO_TARGET_DIR still gives each side its own dir", () => {
    const r = perfAb({}, "../shared-target");
    expect(r.code).toBe(0);
    expect(r.sides.base).not.toBe(r.sides.head);
  });

  test("without CARGO_TARGET_DIR neither side gets one", () => {
    const r = perfAb({});
    expect(r.sides).toEqual({ base: "-", head: "-" });
  });
});
