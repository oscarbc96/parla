import { describe, expect, test } from "bun:test";
import { existsSync, readFileSync, writeFileSync, mkdirSync, mkdtempSync, cpSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  CRATES,
  formatUpstream,
  hashTree,
  indexPath,
  lockPackage,
  parseUpstream,
  patchesFor,
  readUpstream,
  upstreamTree,
  vendorDir,
  workspacePin,
} from "./vendor-gpui";

const root = join(import.meta.dir, "..");
const read = (p: string) => readFileSync(join(root, p), "utf8");

describe("vendored GPUI Fast crates (third_party/gpui)", () => {
  test("every file equals the upstream hash in UPSTREAM.toml after reversing the patches", () => {
    const upstream = readUpstream(root);
    for (const name of CRATES) {
      const tree = upstreamTree(name, root);
      try {
        expect(hashTree(tree.dir), name).toEqual(upstream[name].files);
      } finally {
        tree.cleanup();
      }
    }
  });

  test("a patched file or a stray file is caught", () => {
    const upstream = readUpstream(root);
    const tmp = mkdtempSync(join(tmpdir(), "vendor-gpui-test-"));
    try {
      cpSync(join(vendorDir(root), "gpui-fast-web"), tmp, { recursive: true });
      expect(hashTree(tmp)).toEqual(upstream["gpui-fast-web"].files);
      writeFileSync(join(tmp, "README.md"), "edited\n");
      expect(hashTree(tmp)).not.toEqual(upstream["gpui-fast-web"].files);
      rmSync(join(tmp, "README.md"));
      expect(hashTree(tmp)).not.toEqual(upstream["gpui-fast-web"].files);
      writeFileSync(join(tmp, "stray.rs"), "");
      expect(hashTree(tmp)).not.toEqual(upstream["gpui-fast-web"].files);
    } finally {
      rmSync(tmp, { recursive: true, force: true });
    }
  });

  test("versions equal the workspace pin and both lockfile entries are path crates", () => {
    const upstream = readUpstream(root);
    expect(workspacePin(read("Cargo.toml"), "gpui-fast")).toBe(upstream["gpui-fast"].version);
    const lock = read("Cargo.lock");
    for (const name of CRATES) {
      const pkg = lockPackage(lock, name);
      expect(pkg, name).toBeDefined();
      expect(pkg!.version, name).toBe(upstream[name].version);
      // A `source` means cargo resolved crates.io and silently ignores the vendored copy.
      expect(pkg!.source, name).toBeUndefined();
      expect(pkg!.checksum, name).toBeUndefined();
    }
  });

  test("the manifests carry the pinned version and the root manifest patches both crates", () => {
    const upstream = readUpstream(root);
    for (const name of CRATES) {
      const manifest = read(`third_party/gpui/${name}/Cargo.toml`);
      expect(manifest).toMatch(new RegExp(`^name = "${name}"$`, "m"));
      expect(manifest).toContain(`version = "${upstream[name].version}"`);
      expect(read("Cargo.toml")).toContain(`${name} = { path = "third_party/gpui/${name}" }`);
    }
    expect(read("Cargo.toml")).toMatch(/^exclude = \["third_party"\]$/m);
  });

  test("each crate keeps its Apache-2.0 licence text and every patch is a numbered .patch file", () => {
    for (const name of CRATES) {
      expect(read(`third_party/gpui/${name}/LICENSE`)).toContain("Apache License");
      for (const p of patchesFor(name, root)) expect(p).toMatch(/\/\d{4}-[a-z0-9-]+\.patch$/);
    }
    expect(existsSync(join(vendorDir(root), "patches"))).toBe(true);
  });

  test("UPSTREAM.toml round-trips through the writer", () => {
    const text = read("third_party/gpui/UPSTREAM.toml");
    expect(formatUpstream(parseUpstream(text))).toBe(text);
  });

  test("the crates.io sparse index path follows the name length", () => {
    expect(indexPath("gpui-fast")).toBe("gp/ui/gpui-fast");
    expect(indexPath("abc")).toBe("3/a/abc");
    expect(indexPath("ab")).toBe("2/ab");
  });

  test("a patch series applies forward and reverses to the upstream tree", () => {
    const tmp = mkdtempSync(join(tmpdir(), "vendor-gpui-test-"));
    try {
      const fake = join(tmp, "third_party", "gpui");
      mkdirSync(join(fake, "gpui-fast-web", "src"), { recursive: true });
      mkdirSync(join(fake, "patches", "gpui-fast-web"), { recursive: true });
      writeFileSync(join(fake, "gpui-fast-web", "src", "a.rs"), "one\ntwo\n");
      const before = hashTree(join(fake, "gpui-fast-web"));
      writeFileSync(join(fake, "gpui-fast-web", "src", "a.rs"), "one\nTWO\n");
      writeFileSync(
        join(fake, "patches", "gpui-fast-web", "0001-edit.patch"),
        "--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,2 @@\n one\n-two\n+TWO\n",
      );
      const tree = upstreamTree("gpui-fast-web", tmp);
      try {
        expect(hashTree(tree.dir)).toEqual(before);
      } finally {
        tree.cleanup();
      }
    } finally {
      rmSync(tmp, { recursive: true, force: true });
    }
  });
});
