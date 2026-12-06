import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dir, "..");
const read = (f: string) => readFileSync(join(root, f), "utf8");

describe("guest page bundle", () => {
  const mise = Bun.TOML.parse(read("mise.toml")) as any;
  const script = read("scripts/server/guest-page.sh");

  test("binaryen comes from mise with an exact version", () => {
    const tools = mise.tasks["server:guest-page"].tools ?? {};
    expect(tools["aqua:WebAssembly/binaryen"]).toMatch(/^\d+(\.\d+){0,3}$/);
    // Not a Homebrew or system install.
    expect(script).toContain("wasm-opt --version");
  });

  test("every wasm the script emits gets a wasm-opt -Oz pass", () => {
    expect(script).toContain("wasm-opt -Oz");
    expect(script).toMatch(/for f in "\$work"\/bg\/\*\.wasm/);
  });

  test("the pass enables the features wasm-bindgen emits", () => {
    for (const flag of [
      "--enable-bulk-memory",
      "--enable-bulk-memory-opt",
      "--enable-call-indirect-overlong",
      "--enable-multivalue",
      "--enable-mutable-globals",
      "--enable-nontrapping-float-to-int",
      "--enable-reference-types",
      "--enable-sign-ext",
    ]) {
      expect(script, flag).toContain(flag);
    }
  });
});
