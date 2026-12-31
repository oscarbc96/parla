import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";

// One home for task code: mise.toml holds one-line tasks (a single command plus
// depends, env, description), shell logic lives in mise-tasks/<group>/<name>
// file tasks, and scripts/ holds Bun tools, their tests and support files.
const root = join(import.meta.dir, "..");

/** Shell scripts that stay under scripts/ because no task is their name: sourced, or called by a task, a hook or a test. */
const SUPPORT_SH = [
  "scripts/call-dock-bundle.sh", // called by dev-bundle.sh, the `bundle` task and mise-tasks/release/app
  "scripts/denylist-check.sh", // hk pre-push hook, through push-refs.ts
  "scripts/dev-bundle.sh", // called by the `run` task and tested by apps/desktop/tests/bundle.rs
  "scripts/dev-sign.sh", // called by the `run` and `bundle` tasks
  "scripts/perf-size.sh", // called by the `perf:size` task
  "scripts/sccache-env.sh", // sourced by mise.toml [env]
  "scripts/web/base-path.sh", // sourced by mise-tasks/web/build
];

function walk(dir: string): string[] {
  const out: string[] = [];
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    if (e.name === "node_modules" || e.name === ".upstream") continue;
    const p = join(dir, e.name);
    if (e.isDirectory()) out.push(...walk(p));
    else out.push(p);
  }
  return out;
}

const mise = Bun.TOML.parse(readFileSync(join(root, "mise.toml"), "utf8")) as any;

describe("task layout", () => {
  test("every mise.toml run is one command: no newline, set -e, sh scripts/ or &&", () => {
    const bad: string[] = [];
    for (const [name, t] of Object.entries<any>(mise.tasks)) {
      for (const key of ["run", "run_windows", "run_linux", "run_macos"]) {
        const v = t[key];
        if (v === undefined) continue;
        for (const cmd of Array.isArray(v) ? v : [v]) {
          const c = typeof cmd === "string" ? cmd : (cmd.task ?? "");
          if (/\n|\bset -[eu]|\bsh \S*scripts\/|\.\.\/scripts\/\S*\.sh|&&/.test(c)) bad.push(`${name}.${key}: ${c.slice(0, 60)}`);
        }
      }
    }
    expect(bad).toEqual([]);
  });

  test("scripts/ holds no shell script but the listed support files", () => {
    const found = walk(join(root, "scripts"))
      .filter((f) => f.endsWith(".sh"))
      .map((f) => relative(root, f))
      .sort();
    expect(found).toEqual([...SUPPORT_SH].sort());
  });

  test("every mise-tasks file is executable and has a #MISE description", () => {
    const files = walk(join(root, "mise-tasks"));
    expect(files.length).toBeGreaterThan(0);
    for (const f of files) {
      const rel = relative(root, f);
      expect(statSync(f).mode & 0o111, `${rel} is not executable`).not.toBe(0);
      const head = readFileSync(f, "utf8").split("\n").slice(0, 8).join("\n");
      expect(head, `${rel} header`).toMatch(/^#MISE description="[^"]+"/m);
      expect(head.startsWith("#!/"), `${rel} shebang`).toBe(true);
    }
  });

  test("a file task and a mise.toml task never share a name", () => {
    const fileTasks = walk(join(root, "mise-tasks")).map((f) => relative(join(root, "mise-tasks"), f).split("/").join(":"));
    for (const n of fileTasks) expect(mise.tasks[n], n).toBeUndefined();
  });

  test("every cargo example a task names exists", () => {
    const sources = Bun.spawnSync(["git", "ls-files", "*/examples/*.rs"], { cwd: root }).stdout.toString().split("\n");
    const examples = new Set(sources.map((f) => /\/examples\/([^/]+?)(\.rs|\/main\.rs)$/.exec(f)?.[1]));
    const missing: string[] = [];
    for (const f of [join(root, "mise.toml"), ...walk(join(root, "mise-tasks"))]) {
      for (const [, name] of readFileSync(f, "utf8").matchAll(/--example[ =]([A-Za-z0-9_-]+)/g)) {
        if (!examples.has(name)) missing.push(`${relative(root, f)}: ${name}`);
      }
    }
    expect(missing).toEqual([]);
  });
});
