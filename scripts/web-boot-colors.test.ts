import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";

// The loader paints the last theme's colours, which the app left in
// localStorage. boot.js runs before the app, so its reader is tested as text.
const boot = readFileSync("apps/web/web/boot.js", "utf8");

const reader = (): ((raw: unknown) => Record<string, string> | null) => {
  const source = boot.match(/^function loaderColors\(raw\) \{\n[\s\S]*?^\}/m)?.[0];
  if (!source) throw new Error("boot.js has no loaderColors(raw)");
  return new Function(`${source}\nreturn loaderColors;`)();
};

const good = { background: "#101820", text: "#f0f0f0", accent: "#22aa88" };

describe("loader colours", () => {
  test("reads the three colours as CSS variables", () => {
    expect(reader()(JSON.stringify(good))).toEqual({
      "--bg-app": "#101820",
      "--text": "#f0f0f0",
      "--text-muted": "#f0f0f0",
      "--accent": "#22aa88",
    });
    expect(reader()(JSON.stringify({ ...good, accent: "#22aa8880" }))?.["--accent"]).toBe("#22aa8880");
  });

  test("a missing or bad value keeps the built-in theme", () => {
    const bad = [
      null,
      "",
      "{",
      "null",
      "42",
      JSON.stringify({ background: "#101820", text: "#f0f0f0" }),
      JSON.stringify({ ...good, accent: "red" }),
      JSON.stringify({ ...good, accent: "#12345" }),
      JSON.stringify({ ...good, text: "#f0f0f0;background:url(x)" }),
      JSON.stringify({ ...good, background: "url(https://example.org/x)" }),
      JSON.stringify({ ...good, background: 101820 }),
    ];
    for (const raw of bad) expect([raw, reader()(raw)]).toEqual([raw, null]);
  });

  test("boot.js reads the key the app writes", () => {
    const rust = readFileSync("apps/web/src/loader_colors.rs", "utf8");
    const key = rust.match(/STORAGE_KEY: &str = "([^"]+)"/)?.[1];
    expect(key).toBeDefined();
    expect(boot).toContain(`localStorage.getItem("${key}")`);
  });
});
