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
const banner =
  /error_strip\(|\b(?:danger|warning)_soft\b|Role::Alert\b|FileNotice::Error/g;
// Error-coloured text: `text_color(..)` naming `status().error`, or a local bound
// to it. A plain text scan: borders, backgrounds and icon `.color(..)` are not
// counted, nor is a colour that arrives through a parameter or a field.
// `[^;()]|\(\)` stays inside one statement, past `theme()` and `status()`.
const direct = /text_color\((?:[^;()]|\(\))*?\bstatus\(\)\.error\b/g;
const local =
  /\blet\s+(?:mut\s+)?(\w+)\s*=(?:[^;()]|\(\))*?\bstatus\(\)\.error\b/g;

export function count(source: string): number {
  const names = [...new Set([...source.matchAll(local)].map((m) => m[1]))];
  const through = names.length
    ? new RegExp(`text_color\\(\\s*(?:${names.join("|")})\\s*\\)`, "g")
    : null;
  return [banner, direct, through].reduce(
    (n, p) => n + (p ? (source.match(p)?.length ?? 0) : 0),
    0,
  );
}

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

  test("the pattern sees red text", () => {
    expect(count("div().text_color(cx.theme().status().error).child(n)")).toBe(1);
    expect(count(".text_color(\n    theme.status().error,\n)")).toBe(1);
    // The attach refusal line the timeline drew before it became a toast.
    expect(
      count(`let error = cx.theme().status().error;
        notice.map(|n| div().px_4().text_color(error).child(n))`),
    ).toBe(1);
    expect(count("div().border_color(cx.theme().status().error)")).toBe(0);
    expect(count("let error = theme.status().error; Icon::new(i).color(error)")).toBe(0);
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
