// The server's inputs stamp (scripts/server-input-stamp.ts): the inputs are
// derived from apps/server's Cargo path dependencies plus the call guest
// page, the hash follows the content, and the committed stamp is current.
import { describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { inputDirs, stamp, STAMP } from "./server-input-stamp";

const root = join(import.meta.dir, "..");

function fixture(): string {
  const dir = mkdtempSync(join(tmpdir(), "stamp-"));
  const w = (p: string, c: string) => {
    mkdirSync(join(dir, p, ".."), { recursive: true });
    writeFileSync(join(dir, p), c);
  };
  w("apps/server/Cargo.toml", '[package]\nname="s"\n[dependencies]\nlib={path="../../crates/lib"}\n');
  w("crates/lib/Cargo.toml", '[package]\nname="lib"\n[dependencies]\ndeep={path="../deep"}\n');
  w("crates/deep/Cargo.toml", '[package]\nname="deep"\n');
  w("crates/deep/src/lib.rs", "// one\n");
  w("crates/other/Cargo.toml", '[package]\nname="other"\n');
  const git = (...a: string[]) => Bun.spawnSync(["git", "-C", dir, ...a]);
  git("init", "-q");
  git("add", "-A");
  return dir;
}

describe("server input stamp", () => {
  test("inputs are the transitive path dependencies ", () => {
    expect(inputDirs(fixture())).toEqual(["crates/deep", "crates/lib"]);
  });
  test("the guest page's path dependencies are inputs too, the page itself is not", () => {
    const dir = fixture();
    const w = (p: string, c: string) => {
      mkdirSync(join(dir, p, ".."), { recursive: true });
      writeFileSync(join(dir, p), c);
    };
    w("apps/server/guest-page/Cargo.toml", '[package]\nname="g"\n[dependencies]\nshared={path="../../../crates/shared"}\n');
    w("crates/shared/Cargo.toml", '[package]\nname="shared"\n');
    expect(inputDirs(dir)).toEqual(["crates/deep", "crates/lib", "crates/shared"]);
  });
  test("the hash follows an input's content and ignores other crates", () => {
    const dir = fixture();
    const before = stamp(dir);
    writeFileSync(join(dir, "crates/other/Cargo.toml"), '[package]\nname="changed"\n');
    Bun.spawnSync(["git", "-C", dir, "add", "-A"]);
    expect(stamp(dir)).toBe(before);
    writeFileSync(join(dir, "crates/deep/src/lib.rs"), "// two\n");
    Bun.spawnSync(["git", "-C", dir, "add", "-A"]);
    expect(stamp(dir)).not.toBe(before);
  });
  test("the real inputs include the shared crates and the server libraries", () => {
    expect(inputDirs(root)).toEqual([
      "crates/core/call_crypto",
      "crates/core/protocol",
      "crates/providers/native/call_guest",
      "crates/server/conformance",
      "crates/server/ext",
    ]);
  });
  test("the committed stamp is current (run scripts/server-input-stamp.ts to refresh)", () => {
    const have = Bun.file(join(root, STAMP));
    expect(have.size).toBeGreaterThan(0);
    return have.text().then((t) => expect(t).toBe(`${stamp(root)}\n`));
  });
});
