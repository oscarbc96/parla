import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";

// The loader paints the last theme's colours, which the app left in
// localStorage. boot.js runs before the app, so its reader is tested as text.
const boot = readFileSync("apps/web/web/boot.js", "utf8");

type Reader = (raw: unknown, scheme: "light" | "dark") => Record<string, string> | null;

const reader = (): Reader => {
  const source = boot.match(/^function loaderColors\([^)]*\) \{\n[\s\S]*?^\}/m)?.[0];
  if (!source) throw new Error("boot.js has no loaderColors()");
  return new Function(`${source}\nreturn loaderColors;`)();
};

const good = { background: "#101820", text: "#f0f0f0", textMuted: "#a0a0a0", accent: "#22aa88", scheme: "any" };
const variables = { "--bg-app": "#101820", "--text": "#f0f0f0", "--text-muted": "#a0a0a0", "--accent": "#22aa88" };

describe("loader colours", () => {
  test("reads the four colours as CSS variables", () => {
    expect(reader()(JSON.stringify(good), "light")).toEqual(variables);
    expect(reader()(JSON.stringify({ ...good, accent: "#22aa8880" }), "dark")?.["--accent"]).toBe("#22aa8880");
  });

  for (const [saved, now] of [
    ["light", "dark"],
    ["dark", "light"],
  ] as const) {
    test(`following the system, colours saved in ${saved} are not used in ${now}`, () => {
      const raw = JSON.stringify({ ...good, scheme: saved });
      expect(reader()(raw, now)).toBeNull();
      expect(reader()(raw, saved)).toEqual(variables);
    });
  }

  test("a missing or bad value keeps the built-in theme", () => {
    const { textMuted: _muted, scheme: _scheme, ...three } = good;
    const bad = [
      null,
      "",
      "{",
      "null",
      "42",
      // What an earlier version stored.
      JSON.stringify(three),
      JSON.stringify({ ...three, scheme: "any" }),
      JSON.stringify({ ...three, textMuted: "#a0a0a0" }),
      JSON.stringify({ ...good, scheme: "system" }),
      JSON.stringify({ ...good, scheme: ["dark"] }),
      JSON.stringify({ ...good, accent: "red" }),
      JSON.stringify({ ...good, accent: "#12345" }),
      JSON.stringify({ ...good, text: "#f0f0f0;background:url(x)" }),
      JSON.stringify({ ...good, textMuted: "var(--x)" }),
      JSON.stringify({ ...good, background: "url(https://example.org/x)" }),
      JSON.stringify({ ...good, background: 101820 }),
    ];
    for (const raw of bad) expect([raw, reader()(raw, "dark")]).toEqual([raw, null]);
  });

  test("boot.js reads the key the app writes", () => {
    const rust = readFileSync("apps/web/src/loader_colors.rs", "utf8");
    const key = rust.match(/STORAGE_KEY: &str = "([^"]+)"/)?.[1];
    expect(key).toBeDefined();
    expect(boot).toContain(`localStorage.getItem("${key}")`);
  });
});
