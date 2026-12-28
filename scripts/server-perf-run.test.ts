/** Runs the real mise-tasks/server/perf in a throwaway folder with a fake cargo on PATH. */
import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join, resolve } from "node:path";

/**
 * "Builds" into the target folder as cargo does; "tests" by running the binary
 * and writing the report where apps/server/tests/perf.rs does, whatever the
 * target folder is.
 */
const FAKE_CARGO = `#!/bin/sh
target=\${CARGO_TARGET_DIR:-target}
if [ "$1" = build ]; then
  mkdir -p "$target/perf"
  printf '#!/bin/sh\\necho report\\n' >"$target/perf/parla-server"
  chmod +x "$target/perf/parla-server"
else
  mkdir -p target/perf
  "$PARLA_PERF_BIN" >target/perf/summary.md
fi
`;

let dir: string;
let server: string;

beforeAll(() => {
  dir = realpathSync(mkdtempSync(join(tmpdir(), "server-perf-")));
  server = join(dir, "repo/apps/server");
  for (const d of [server, join(dir, "repo/mise-tasks/server"), join(dir, "bin")]) mkdirSync(d, { recursive: true });
  cpSync(join(import.meta.dir, "../mise-tasks/server/perf"), join(dir, "repo/mise-tasks/server/perf"));
  writeFileSync(join(dir, "bin/cargo"), FAKE_CARGO);
  chmodSync(join(dir, "bin/cargo"), 0o755);
});

afterAll(() => rmSync(dir, { recursive: true, force: true }));

describe.skipIf(process.platform === "win32")("server:perf", () => {
  const cases: [string, () => string | undefined][] = [
    ["unset", () => undefined],
    ["absolute", () => join(dir, "shared-target")],
    ["relative", () => "../shared-target"],
  ];
  for (const [name, target] of cases) {
    test(`runs the binary it built and keeps the report (CARGO_TARGET_DIR ${name})`, () => {
      rmSync(join(server, "target"), { recursive: true, force: true });
      const env: Record<string, string | undefined> = {
        ...process.env,
        PATH: `${join(dir, "bin")}${delimiter}${process.env.PATH}`,
      };
      delete env.PARLA_PERF_KEEP;
      delete env.CARGO_TARGET_DIR;
      const t = target();
      if (t) env.CARGO_TARGET_DIR = t;
      const p = Bun.spawnSync([join(dir, "repo/mise-tasks/server/perf")], { cwd: dir, env });
      expect(p.stderr.toString()).toBe("");
      expect(p.exitCode).toBe(0);
      expect(readFileSync(join(server, "target/perf-summary.md"), "utf8")).toBe("report\n");
      expect(existsSync(join(server, "target/perf"))).toBe(false);
      expect(existsSync(join(resolve(server, t ?? "target"), "perf"))).toBe(false);
    });
  }
});
