import { describe, expect, test } from "bun:test";
import { existsSync, lstatSync, readFileSync } from "node:fs";
import { join } from "node:path";

// Vocabulary ratchet. Neutral code says "live call" (LiveCall), never the
// provider's word for it. The word may live in the Slack provider, in wire and
// import fixtures and in frozen history; everywhere else it may not spread.
// Files that still use it today are listed in scripts/vocabulary-offenders.txt;
// that list may only shrink.
const root = join(import.meta.dir, "..");
const LIST = "scripts/vocabulary-offenders.txt";
// Built piecewise so this file does not match itself.
const needle = ["hud", "dle"].join("");

const allow = [
  "crates/providers/slack/**",
  "docs/providers/**",
  "CHANGELOG.md",
  "apps/*/CHANGELOG.md",
  "site/content/versions/**",
  "docs/specs/**",
  "docs/superpowers/**",
  // Wire or import files that carry the provider's word as data.
  "crates/providers/native/provider/src/richtext.rs",
  "crates/server/conformance/src/checks/messages.rs",
  "crates/core/protocol/src/tests.rs",
  "apps/server/tests/import_channel_json.rs",
].map((g) => new Bun.Glob(g));

const allowed = (p: string) => allow.some((g) => g.match(p));

const tracked = Buffer.from(
  Bun.spawnSync(["git", "ls-files", "-z"], { cwd: root }).stdout,
)
  .toString()
  .split("\0")
  .filter(Boolean)
  .filter((p) => p !== LIST);

// Does the file match: by lowercased path, or by lowercased text content.
// Symlinks and binary files (a NUL byte in the first 8 KB) only match by path.
function matches(p: string): boolean {
  if (p.toLowerCase().includes(needle)) return true;
  const full = join(root, p);
  try {
    if (!lstatSync(full).isFile()) return false;
    const buf = readFileSync(full);
    if (buf.subarray(0, 8000).includes(0)) return false;
    return buf.toString("utf8").toLowerCase().includes(needle);
  } catch {
    return false;
  }
}

const hits = tracked.filter(matches);
const listed = existsSync(join(root, LIST))
  ? readFileSync(join(root, LIST), "utf8").split("\n").map((l) => l.trim()).filter(Boolean)
  : [];

describe("vocabulary ratchet", () => {
  test("the provider word does not spread into neutral code", () => {
    const known = new Set(listed);
    const fresh = hits.filter((p) => !allowed(p) && !known.has(p));
    expect(
      fresh,
      `these files use the provider's word for a call outside the allowlist; use live call / LiveCall in neutral code:\n${fresh.join("\n")}`,
    ).toEqual([]);
  });

  test("every listed offender still exists and still matches, so the list only shrinks", () => {
    const hitSet = new Set(hits);
    const stale = listed.filter((p) => !hitSet.has(p));
    expect(
      stale,
      `these files no longer match (or are gone); remove it from ${LIST}:\n${stale.join("\n")}`,
    ).toEqual([]);
  });

  test("the offender list is sorted and has no duplicates", () => {
    const sorted = [...new Set(listed)].sort();
    expect(listed).toEqual(sorted);
  });

  test("the scan is not vacuous", () => {
    expect(tracked.length).toBeGreaterThan(1000);
    // Relax or drop this once the rename empties the list.
    expect(listed.length).toBeGreaterThan(0);
  });
});
