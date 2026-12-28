import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import {
  appendFileSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { OUTSIDE_FILES, STAMP, runThrough, writeStamp } from "../site/scripts/turbo";

// Turborepo only hashes files inside site/, its root. site/scripts/turbo.ts
// puts the hashes of the files the site reads outside it in a stamp that the
// tasks list as an input.
const root = join(import.meta.dir, "..");
const read = (f: string) => readFileSync(join(root, f), "utf8");
const git = (cwd: string, ...args: string[]) => {
  const r = Bun.spawnSync(["git", ...args], { cwd });
  if (r.exitCode !== 0) throw new Error(r.stderr.toString());
  return r.stdout.toString();
};
const tracked = (...paths: string[]) => git(root, "ls-files", "-z", ...paths).split("\0").filter(Boolean);

// Read by the cached tasks, listed here on its own so a file dropped from the
// wrapper's list fails. .editorconfig and .gitignore steer `bun fmt --check`.
const READ_OUTSIDE = [
  ".editorconfig",
  ".gitignore",
  "CONTRIBUTING.md",
  "apps/desktop/tests/snapshots/actions.json",
  "assets/brand/logo.svg",
  "crates/core/settings/tests/snapshots/settings.schema.json",
  "docs/design/parla.tokens.json",
  "i18n/locales.toml",
  "scripts/lib.ts",
];

const temps: string[] = [];
afterAll(() => temps.forEach((d) => rmSync(d, { recursive: true, force: true })));

/** A git repo holding the tracked site and the files it reads outside itself. */
function copyRepo(): string {
  const dir = mkdtempSync(join(tmpdir(), "parla-site-turbo-"));
  temps.push(dir);
  for (const f of new Set([...tracked("site"), ...READ_OUTSIDE, ...OUTSIDE_FILES])) {
    mkdirSync(dirname(join(dir, f)), { recursive: true });
    copyFileSync(join(root, f), join(dir, f));
  }
  git(dir, "init", "-q");
  git(dir, "add", "-A");
  return dir;
}

describe("stamp", () => {
  test("lists every outside file the cached tasks read", () => {
    expect([...OUTSIDE_FILES].sort()).toEqual([...READ_OUTSIDE].sort());
  });

  test("is the same in every checkout and only rewritten when contents change", () => {
    const a = copyRepo();
    const b = copyRepo();
    writeStamp(a);
    writeStamp(b);
    const stamp = () => readFileSync(join(a, STAMP), "utf8");
    expect(stamp()).toBe(readFileSync(join(b, STAMP), "utf8"));
    expect(stamp()).not.toContain(a);
    const before = statSync(join(a, STAMP)).mtimeMs;
    Bun.sleepSync(20);
    writeStamp(a);
    expect(statSync(join(a, STAMP)).mtimeMs).toBe(before);
  });

  test("a missing file is an error", () => {
    const dir = copyRepo();
    rmSync(join(dir, OUTSIDE_FILES[0]!));
    expect(() => writeStamp(dir)).toThrow(OUTSIDE_FILES[0]!);
  });

  test("is ignored by git", () => {
    expect(read(".gitignore").split("\n")).toContain(`/${STAMP}`);
  });
});

describe("running through the wrapper", () => {
  test("passes arguments and the exit code through", async () => {
    const dir = mkdtempSync(join(tmpdir(), "parla-site-turbo-"));
    temps.push(dir);
    const out = join(dir, "args");
    expect(await runThrough(["sh", "-c", 'echo "$@" > "$0"; exit 7', out, "a b", "--c"])).toBe(7);
    expect(readFileSync(out, "utf8")).toBe("a b --c\n");
  });

  test("forwards signals to the child", async () => {
    const module = JSON.stringify(join(root, "site/scripts/turbo.ts"));
    const code = `const { runThrough } = await import(${module});
      process.exit(await runThrough(["sh", "-c", "trap 'exit 42' TERM; echo up; while :; do sleep 0.05; done"]));`;
    const p = Bun.spawn([process.execPath, "-e", code], { stdout: "pipe" });
    await p.stdout.getReader().read();
    p.kill("SIGTERM");
    expect(await p.exited).toBe(42);
  });
});

// The Rust test jobs run these tests without the site's packages; the site job
// installs them and must not skip.
const modules = join(root, "site/node_modules");
const skip = !existsSync(join(modules, ".bin/turbo")) && process.env.GITHUB_JOB !== "site";

describe.skipIf(skip)("turbo hashes the outside files", () => {
  const tasks = ["build", "test", "lint", "lighthouse"];
  let repo: string;
  let env: Record<string, string>;
  beforeAll(() => {
    repo = copyRepo();
    symlinkSync(modules, join(repo, "site/node_modules"));
    env = {
      ...(process.env as Record<string, string>),
      PATH: `${join(modules, ".bin")}:${process.env.PATH}`,
      TURBO_TELEMETRY_DISABLED: "1",
    };
  });

  const turbo = (...args: string[]) => {
    const r = Bun.spawnSync([process.execPath, "scripts/turbo.ts", ...args], { cwd: join(repo, "site"), env });
    if (r.exitCode !== 0) throw new Error(r.stderr.toString() + r.stdout.toString());
    return r.stdout.toString();
  };
  const hashes = () =>
    Object.fromEntries(
      (JSON.parse(turbo("run", ...tasks, "--dry=json")).tasks as { taskId: string; hash: string }[]).map((t) => [
        t.taskId,
        t.hash,
      ]),
    );

  test.each(READ_OUTSIDE)("changing %s changes the task hashes", (file) => {
    const before = hashes();
    appendFileSync(join(repo, file), "\n");
    const after = hashes();
    for (const t of tasks) expect(after[t], t).not.toBe(before[t]);
  }, 30_000);

  test("changing a site script the tests import changes the test hash", () => {
    const before = hashes();
    appendFileSync(join(repo, "site/scripts/docs-version.ts"), "\n");
    expect(hashes().test).not.toBe(before.test);
  }, 30_000);

  test("an unchanged tree hits the cache on the second build", () => {
    // Stand in for Astro: only the caching is under test.
    const pkg = join(repo, "site/package.json");
    const json = JSON.parse(readFileSync(pkg, "utf8"));
    json.scripts.build = "mkdir -p dist && echo built > dist/index.html";
    writeFileSync(pkg, JSON.stringify(json));
    expect(turbo("run", "build")).toContain("cache miss");
    expect(turbo("run", "build")).toContain("cache hit");
    appendFileSync(join(repo, "crates/core/settings/tests/snapshots/settings.schema.json"), "\n");
    expect(turbo("run", "build")).toContain("cache miss");
  }, 30_000);
});

describe("guards", () => {
  test("nothing runs turbo without the wrapper", () => {
    const files = [
      "site/package.json",
      "mise.toml",
      ...tracked("mise-tasks", ".github"),
    ];
    const bare = /\bturbo\s+(run|build|test|lint|verify|lighthouse)\b/;
    const bad = files.flatMap((f) =>
      read(f)
        .split("\n")
        .filter((l) => !l.trimStart().startsWith("#") && bare.test(l))
        .map((l) => `${f}: ${l.trim()}`),
    );
    expect(bad).toEqual([]);
  });

  // A simple search: "../..." literals. Paths built from a repo root
  // (`join(root, "x")` after `git rev-parse` or `".."`) are not detected.
  test("every ../ path the site sources read outside site/ is listed", () => {
    const site = join(root, "site");
    const files = tracked("site/src", "site/tests", "site/scripts", "site/astro.config.mjs", "site/lighthouserc.cjs")
      .filter((f) => /\.(ts|tsx|mjs|cjs|js|astro|css)$/.test(f) && !f.includes("/fixtures/"));
    const unlisted: string[] = [];
    for (const f of files) {
      for (const [, spec] of read(f).matchAll(/["'`](\.\.\/[^"'`\n$*]*)["'`]/g)) {
        const path = spec!.replace(/\?.*$/, "");
        // Imports resolve from the file, fs calls from site/.
        for (const base of [join(root, dirname(f)), site]) {
          const target = ["", ".ts"]
            .map((ext) => resolve(base, path + ext))
            .find((p) => existsSync(p) && statSync(p).isFile());
          if (!target || !relative(site, target).startsWith("..")) continue;
          const rel = relative(root, target);
          if (!rel.startsWith("..") && !OUTSIDE_FILES.includes(rel)) unlisted.push(`${f}: ${rel}`);
        }
      }
    }
    expect(unlisted).toEqual([]);
  });
});
