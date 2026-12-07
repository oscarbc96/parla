import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";

const root = join(import.meta.dir, "..");
// The server workspace and its client-independent crates. Its crates under
// crates/server and apps/server may depend only on each other and on the two
// shared core crates (wire types, call crypto). The one other path is the guest page's
// dependency on the shared guest call logic, which the browser app uses too.
const dirs = ["apps/server", "crates/server"];
const roots = dirs.map((d) => join(root, d) + "/");

// Files git tracks or would track under server/ (ignored build output such
// as target/, the guest page's fetched .upstream/ and its dist/ is skipped).
const files = Bun.spawnSync(
  ["git", "ls-files", "--cached", "--others", "--exclude-standard", ...dirs],
  { cwd: root },
)
  .stdout.toString()
  .split("\n")
  .filter((p) => p.length > 0)
  .map((p) => join(root, p));

function paths(value: unknown, out: string[] = []): string[] {
  if (Array.isArray(value)) {
    for (const v of value) paths(v, out);
  } else if (value && typeof value === "object") {
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
      if (k === "path" && typeof v === "string") out.push(v);
      else paths(v, out);
    }
  }
  return out;
}

describe("server boundary", () => {
  test("no source file of the server names a path under crates/ outside crates/server and crates/core", () => {
    const offenders: string[] = [];
    for (const path of files) {
      if (path.endsWith(".md") || path.endsWith("Cargo.toml") || path.endsWith(".lock")) continue;
      let text: string;
      try {
        text = readFileSync(path, "utf8");
      } catch {
        continue;
      }
      // A crates.io address is not a path under crates/.
      const t = text.replaceAll("crates.io/crates/", "");
      if (/crates\/(desktop|mobile|plugins|providers|tools)\//.test(t)) {
        offenders.push(relative(root, path));
      }
    }
    expect(offenders).toEqual([]);
  });

  test("no server Cargo.toml has a path dependency outside the server dirs except the shared protocol and call_crypto crates and the guest page's call_guest", () => {
    const protocol = join(root, "crates/core/protocol");
    const callCrypto = join(root, "crates/core/call_crypto");
    const callGuest = join(root, "crates/providers/native/call_guest");
    const guestPage = join(root, "apps/server/guest-page/Cargo.toml");
    const offenders: string[] = [];
    for (const path of files.filter((p) => p.endsWith("Cargo.toml"))) {
      const manifest = Bun.TOML.parse(readFileSync(path, "utf8")) as unknown;
      for (const dep of paths(manifest)) {
        const target = resolve(path, "..", dep);
        const inside = roots.some((r) => (target + "/").startsWith(r));
        // The guest page's fetched upstream checkout is ignored build input.
        const guestLogic = path === guestPage && target === callGuest;
        if (target !== protocol && target !== callCrypto && !guestLogic && !inside) {
          offenders.push(`${relative(root, path)}: path = "${dep}"`);
        }
      }
    }
    expect(offenders).toEqual([]);
  });
});
