// minisign 2.0.0 makes `-G` create an SLH-DSA key by default. Parla's updater
// and plugin index verify Ed25519 signatures only (minisign-verify), so every
// place that generates a key must force Ed25519 with `-E`.
import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dir, "..");
const self = "scripts/minisign-keygen.test.ts";
const files = Bun.spawnSync(["git", "ls-files"], { cwd: root })
  .stdout.toString()
  .split("\n")
  .filter((f) => f && f !== self && /\.(ts|yml|yaml|md|mdx|toml|sh)$|^mise-tasks\//.test(f));

describe("minisign key generation", () => {
  test("every `minisign -G` passes -E (Ed25519)", () => {
    const bad: string[] = [];
    for (const f of files) {
      readFileSync(join(root, f), "utf8")
        .split("\n")
        .forEach((line, i) => {
          const shell = /minisign\s+-G\b/.test(line);
          const argv = /minisign\w*\(?\)?,\s*"-G"/.test(line) || /\["minisign",\s*"-G"/.test(line);
          if ((shell || argv) && !/\s-E\b|"-E"/.test(line)) bad.push(`${f}:${i + 1}`);
        });
    }
    expect(bad).toEqual([]);
  });
});
