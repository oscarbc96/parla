import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

// Inline alert ratchet. A transient failure ("couldn't start the call", "no
// microphone", "download failed") is a toast (components::Toasts), not a bar or
// line inside a view. Inline alerts are for field validation, per-item states
// and persistent conditions (offline, expired session). Files that draw one
// today are listed with their count in scripts/inline-alerts.txt; a count may
// only shrink, and a new entry needs a reviewed reason in the pull request.
const root = join(import.meta.dir, "..");
const LIST = "scripts/inline-alerts.txt";
const pattern =
  /error_strip\(|\b(?:danger|warning)_soft\b|Role::Alert\b|FileNotice::Error/g;

export const count = (source: string) => source.match(pattern)?.length ?? 0;

function actual(): Map<string, number> {
  const tracked = Buffer.from(
    Bun.spawnSync(
      ["git", "ls-files", "-z", "--", "apps/*/src/*.rs", "crates/desktop/*/src/*.rs"],
      { cwd: root },
    ).stdout,
  )
    .toString()
    .split("\0")
    // Themes only define the colours.
    .filter((p) => p && !p.startsWith("crates/desktop/themes/"));
  const found = new Map<string, number>();
  for (const p of tracked.sort()) {
    const n = count(readFileSync(join(root, p), "utf8"));
    if (n) found.set(p, n);
  }
  return found;
}

describe("inline alerts", () => {
  test("the pattern sees a new banner", () => {
    expect(count("div().bg(tokens.danger_soft)")).toBe(1);
    expect(count(".child(error_strip(c, g, &t))")).toBe(1);
    expect(count("Toasts::push(cx, toast)")).toBe(0);
  });

  test("no file draws more inline alerts than listed", () => {
    const listed = new Map(
      readFileSync(join(root, LIST), "utf8")
        .split("\n")
        .filter((l) => l && !l.startsWith("#"))
        .map((l) => {
          const [path, n] = l.split(" ");
          return [path, Number(n)] as const;
        }),
    );
    const found = actual();
    const changed = [...new Set([...listed.keys(), ...found.keys()])]
      .filter((p) => listed.get(p) !== found.get(p))
      .map((p) => `${p}: listed ${listed.get(p) ?? 0}, found ${found.get(p) ?? 0}`);
    expect(
      changed,
      "Show a transient failure with components::Toasts. If fewer were found, lower the count in scripts/inline-alerts.txt.",
    ).toEqual([]);
  });
});
