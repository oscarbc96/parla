/**
 * Runs the real scripts/perf-ab.ts in a throwaway repository with a fake cargo
 * on PATH and a fake mise-tasks/perf/measure.
 */
import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { run } from "./lib";

/** "Builds" the checkout it runs in: the binary is the checkout's src.txt. */
const FAKE_CARGO = `#!/bin/sh
case $PWD in */perf-ab/base) side=base ;; *) side=head ;; esac
target=\${CARGO_TARGET_DIR:-$PWD/target}
echo "build $side $target" >>"$FAKE_LOG"
[ "$FAKE_BUILD_FAIL" = "$side" ] && exit 1
mkdir -p "$target/release"
if [ -n "$FAKE_SAME_BINARY" ]; then echo same >"$target/release/parla"; else cat src.txt >"$target/release/parla"; fi
`;

/** Reports 10 for the first run of a side and one more for each later run. */
const FAKE_MEASURE = `#!/bin/sh
case $PWD in */perf-ab/base) side=base ;; *) side=head ;; esac
echo "run $side $1 \${PARLA_PERF_BIN:--}" >>"$FAKE_LOG"
[ "$FAKE_RUN_FAIL" = "$side" ] && exit 1
# What the driver prints for a scenario this binary does not have.
if [ "$FAKE_UNKNOWN" = "$1" ] || [ "$FAKE_UNKNOWN_BASE $side" = "$1 base" ]; then
  echo "perf scenario $1 failed: unknown scenario $1; one of [\\"scroll\\"]" >&2
  exit 1
fi
n=$(grep -c "^run $side $1 " "$FAKE_LOG")
value=$((9 + n))
[ "$FAKE_OVER" = "$side" ] && value=$((29 + n))
mkdir -p target/perf
metrics="\\"cpu_pct\\":$value"
[ "$FAKE_NEW" = "$side" ] && metrics="$metrics,\\"frames\\":5"
[ -n "$FAKE_EMPTY" ] && metrics=
[ "$FAKE_EMPTY_SCENARIO" = "$1" ] && metrics=
echo "{\\"metrics\\":{$metrics}}" >"target/perf/$1.json"
`;

let dir: string;
let repo: string;

const git = (...a: string[]) =>
  run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", ...a], { cwd: repo });

beforeAll(() => {
  dir = mkdtempSync(join(tmpdir(), "perf-ab-"));
  repo = join(dir, "repo");
  for (const d of ["scripts", "apps/desktop/tests", "mise-tasks/perf"]) mkdirSync(join(repo, d), { recursive: true });
  mkdirSync(join(dir, "bin"));
  for (const f of ["perf-ab.ts", "perf-suite.ts", "lib.ts"]) cpSync(join(import.meta.dir, f), join(repo, "scripts", f));
  for (const [path, body] of [[join(dir, "bin/cargo"), FAKE_CARGO], [join(repo, "mise-tasks/perf/measure"), FAKE_MEASURE]]) {
    writeFileSync(path, body);
    chmodSync(path, 0o755);
  }
  writeFileSync(join(repo, "apps/desktop/tests/perf_budget.toml"), '[limits]\n"scroll.cpu_pct" = 20\n"added.cpu_pct" = 5\n');
  writeFileSync(join(repo, ".gitignore"), "target/\n");
  writeFileSync(join(repo, "src.txt"), "one\n");
  git("init", "-q");
  git("add", ".");
  git("commit", "-qm", "base");
  writeFileSync(join(repo, "src.txt"), "two\n");
  git("commit", "-qam", "head");
});

afterAll(() => rmSync(dir, { recursive: true, force: true }));

const ARGS = ["--scenarios", "scroll", "--runs", "3"];

function perfAb(env: Record<string, string> = {}, base = "HEAD~1", args = ARGS) {
  const log = join(dir, "fake.log");
  writeFileSync(log, "");
  rmSync(join(repo, "target"), { recursive: true, force: true });
  const childEnv: Record<string, string | undefined> = {
    ...process.env,
    PATH: `${join(dir, "bin")}${delimiter}${process.env.PATH}`,
    FAKE_LOG: log,
    PARLA_PERF_ASSUME_QUIET: "1",
  };
  delete childEnv.CARGO_TARGET_DIR;
  Object.assign(childEnv, env);
  const p = Bun.spawnSync(
    ["bun", "scripts/perf-ab.ts", "--base", base, "--wait-quiet", "0", ...args],
    { cwd: repo, env: childEnv },
  );
  const lines = readFileSync(log, "utf8").trim().split("\n").map((l) => l.split(" "));
  const md = join(repo, "target/perf/ab.md");
  return {
    code: p.exitCode,
    out: p.stdout.toString(),
    err: p.stderr.toString(),
    report: existsSync(md) ? readFileSync(md, "utf8") : null,
    targets: Object.fromEntries(lines.filter((l) => l[0] === "build").map((l) => [l[1], l[2]])) as { base: string; head: string },
    runs: lines.filter((l) => l[0] === "run"),
  };
}

describe.skipIf(process.platform === "win32")("perf:ab run", () => {
  const cases: [string, () => Record<string, string>][] = [
    ["unset", () => ({})],
    ["absolute", () => ({ CARGO_TARGET_DIR: join(dir, "shared-target") })],
    ["relative", () => ({ CARGO_TARGET_DIR: "../shared-target" })],
  ];
  for (const [name, env] of cases) {
    test(`the two sides never share a target folder (CARGO_TARGET_DIR ${name})`, () => {
      const r = perfAb(env());
      expect(r.code).toBe(0);
      expect(r.targets.base).not.toBe(r.targets.head);
      for (const t of [r.targets.base, r.targets.head]) {
        expect(t).toContain(join("target", "perf-ab"));
        expect(existsSync(t)).toBe(false);
      }
    });
  }

  test("runs alternate, each on its own side's binary", () => {
    const r = perfAb();
    expect(r.runs.map((l) => l[1])).toEqual(["base", "head", "base", "head", "base", "head"]);
    expect(r.runs[0][3]).toContain("release/parla");
    expect(r.runs[0][3]).not.toBe(r.runs[1][3]);
  });

  test("the table shows min to max of each side", () => {
    const r = perfAb({ FAKE_OVER: "head" });
    expect(r.code).toBe(0);
    expect(r.report).toContain("| scroll | cpu_pct | 11.00 | 10.00 to 12.00 | 31.00 | 30.00 to 32.00 |");
    expect(r.report).toContain("OVER BUDGET");
  });

  test("the same binary for different sources is an error with both checksums", () => {
    const r = perfAb({ FAKE_SAME_BINARY: "1" });
    expect(r.code).toBe(1);
    expect(r.err).toContain("same checksum");
    expect(r.report?.match(/[0-9a-f]{64}/g)?.length).toBe(2);
    expect(r.runs).toEqual([]);
  });

  test("the same binary for the same sources is measured, and the checksums are printed", () => {
    const r = perfAb({}, "HEAD");
    expect(r.code).toBe(0);
    expect(r.report?.match(/[0-9a-f]{64}/g)?.length).toBe(2);
    expect(r.report).not.toContain("REGRESSION");
  });

  for (const [name, runs] of [["x", ["--runs", "x"]], ["no value", ["--runs"]], ["0", ["--runs", "0"]]] as const) {
    test(`--runs ${name} stops with an error before anything runs`, () => {
      const r = perfAb({}, "HEAD~1", ["--scenarios", "scroll", ...runs]);
      expect(r.code).toBe(2);
      expect(r.err).toContain("--runs needs a positive whole number");
      expect(r.report).toBe(null);
      expect(r.runs).toEqual([]);
    });
  }

  test("a run that measures nothing is an error, never No regression", () => {
    const r = perfAb({ FAKE_EMPTY: "1" });
    expect(r.code).toBe(1);
    expect(r.err).toContain("nothing was compared");
    expect(r.report).toContain("ERROR: nothing was compared");
    expect(r.report).not.toContain("No regression");
  });

  test("a scenario without any metric is an error even when others have some", () => {
    const r = perfAb({ FAKE_EMPTY_SCENARIO: "idle" }, "HEAD~1", ["--scenarios", "scroll,idle", "--runs", "1"]);
    expect(r.code).toBe(1);
    expect(r.err).toContain("no metric measured for idle");
    expect(r.report ?? "").not.toContain("No regression");
  });

  test("a metric only HEAD has is listed as not compared", () => {
    const r = perfAb({ FAKE_NEW: "head" });
    expect(r.code).toBe(0);
    expect(r.report).toContain("| scroll | frames | HEAD only | 5.00 |");
  });

  test("a scenario only HEAD knows is checked against its budget, the others still compared", () => {
    const r = perfAb({ FAKE_UNKNOWN_BASE: "added" }, "HEAD~1", ["--scenarios", "added,scroll", "--runs", "3"]);
    expect(r.code).toBe(0);
    expect(r.report).toContain("| added | cpu_pct | HEAD only | 11.00 | <= 5.00 | OVER BUDGET |");
    expect(r.report).toContain("| scroll | cpu_pct | 11.00 |");
    // The base is asked once, then left alone.
    expect(r.runs.filter((l) => l[2] === "added").map((l) => l[1])).toEqual(["base", "head", "head", "head"]);
  });

  test("a scenario neither side knows is an error", () => {
    const r = perfAb({ FAKE_UNKNOWN: "added" }, "HEAD~1", ["--scenarios", "added,scroll", "--runs", "3"]);
    expect(r.code).toBe(1);
    expect(r.err).toContain("neither side knows scenario added");
    expect(r.report).toBe(null);
  });

  for (const [what, env] of [["build", "FAKE_BUILD_FAIL"], ["run", "FAKE_RUN_FAIL"]]) {
    for (const side of ["base", "head"]) {
      test(`a failed ${side} ${what} gives exit 1 and no table`, () => {
        const r = perfAb({ [env]: side });
        expect(r.code).toBe(1);
        expect(r.report).toBe(null);
        expect(r.err).toContain(`${side === "head" ? "HEAD" : "base"} ${what} failed`);
      });
    }
  }
});
