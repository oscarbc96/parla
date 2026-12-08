import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";

// One integration test binary per crate: `tests/it.rs` declares every test
// file as a module, and `autotests = false` turns cargo's discovery off. A
// `tests/<name>.rs` that is neither a module of it.rs nor a `[[test]]` target
// of its own would be compiled by nothing, and its tests would silently stop
// running.
const root = join(import.meta.dir, "..");

const crates = ["crates/**/tests/it.rs", "apps/*/tests/it.rs"]
  .flatMap((pattern) => [...new Bun.Glob(pattern).scanSync({ cwd: root })])
  .filter((f) => !f.includes("/target/"))
  .map((f) => dirname(dirname(f)))
  .sort();

type Target = { name?: string; path?: string };

// The server workspace (`apps/server`, `crates/server/*`) is its own Cargo
// workspace, but the rule is the same: a crate whose tests/ holds more than
// one test file has a tests/it.rs, never one binary per file.
const manifests = ["apps/server/Cargo.toml", "crates/server/*/Cargo.toml"]
  .flatMap((pattern) => [...new Bun.Glob(pattern).scanSync({ cwd: root })])
  .filter((f) => !f.includes("/target/") && !f.includes("node_modules"))
  .map((f) => dirname(f))
  .filter((dir) => {
    try {
      return readdirSync(join(root, dir, "tests")).some((f) => f.endsWith(".rs"));
    } catch {
      return false;
    }
  })
  .sort();

describe("integration test binaries", () => {
  test("the crates with a tests/it.rs are found", () => {
    expect(crates.length).toBeGreaterThan(0);
    expect(crates).toContain("apps/desktop");
  });

  test("the server workspace is covered", () => {
    expect(crates).toContain("apps/server");
  });

  test("every server crate with more than one tests/*.rs has a tests/it.rs", () => {
    const missing = manifests.filter((dir) => {
      const files = readdirSync(join(root, dir, "tests")).filter((f) => f.endsWith(".rs"));
      return files.length > 1 && !crates.includes(dir);
    });
    expect(missing).toEqual([]);
  });

  for (const crate of crates) {
    describe(crate, () => {
      const manifest = Bun.TOML.parse(readFileSync(join(root, crate, "Cargo.toml"), "utf8")) as {
        package: { autotests?: boolean };
        test?: Target[];
      };
      const targets = manifest.test ?? [];
      const it = readFileSync(join(root, crate, "tests", "it.rs"), "utf8");
      const mods = new Set([...it.matchAll(/^\s*(?:pub )?mod (\w+);/gm)].map((m) => m[1]));
      const files = readdirSync(join(root, crate, "tests"))
        .filter((f) => f.endsWith(".rs") && f !== "it.rs")
        .sort();

      test("cargo builds tests/it.rs and discovers nothing else", () => {
        expect(manifest.package.autotests).toBe(false);
        expect(targets).toContainEqual({ name: "it", path: "tests/it.rs" });
      });

      test("every tests/*.rs is a module of it.rs or a [[test]] target of its own", () => {
        const orphans = files.filter((f) => {
          const own = targets.some((t) => t.path === `tests/${f}`);
          return !own && !mods.has(f.slice(0, -".rs".length));
        });
        expect(orphans).toEqual([]);
      });

      test("no file is both a module of it.rs and a target of its own", () => {
        const twice = files.filter(
          (f) => mods.has(f.slice(0, -".rs".length)) && targets.some((t) => t.path === `tests/${f}`),
        );
        expect(twice).toEqual([]);
      });

      test("every [[test]] target and every module of it.rs has its file", () => {
        for (const t of targets) {
          expect(t.path, t.name).toMatch(/^tests\/\w+\.rs$/);
          expect([...files, "it.rs"], t.path).toContain(t.path!.slice("tests/".length));
        }
      });
    });
  }
});
