import { describe, expect, test } from "bun:test";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dir, "..");
const pathOf = (base: string) =>
  Bun.spawnSync(["sh", join(root, "scripts/web/base-path.sh"), base]).stdout.toString().trim();

describe("web build base", () => {
  test("a base without a trailing slash is still a path, never /https://host", () => {
    expect(pathOf("https://chat.example.org")).toBe("/");
    expect(pathOf("https://chat.example.org/")).toBe("/");
    expect(pathOf("https://chat.example.org/app")).toBe("/app/");
    expect(pathOf("https://chat.example.org/app/")).toBe("/app/");
    expect(pathOf("/app")).toBe("/app/");
  });

  test("every asset of the page is a path under @PATH@", () => {
    const html = readFileSync(join(root, "apps/web/web/index.html"), "utf8");
    const urls = [...html.matchAll(/(?:src|href|content)="(@[A-Z]+@assets\/[^"]*)"/g)];
    expect(urls.length).toBeGreaterThan(4);
    for (const [, u] of urls) expect(u.startsWith("@PATH@")).toBe(true);
  });
});

describe("web build fonts", () => {
  const build = readFileSync(join(root, "mise-tasks/web/build"), "utf8");
  const defaults = readFileSync(join(root, "assets/settings/default.json"), "utf8");

  test("the dist ships a monospace face for the default code font", () => {
    // The browser has no system fonts; a family nobody loaded panics the text system.
    expect(defaults).toContain("JetBrains Mono");
    expect(build).toContain("assets/fonts/JetBrainsMono-Regular.ttf");
    expect(existsSync(join(root, "assets/fonts/JetBrainsMono-Regular.ttf"))).toBe(true);
    expect(existsSync(join(root, "assets/fonts/JetBrainsMono-OFL.txt"))).toBe(true);
  });

  test("the web text system falls back to a loaded family instead of failing", () => {
    const sys = readFileSync(
      join(root, "third_party/gpui/gpui-fast-web/src/text_system.rs"),
      "utf8",
    );
    // The fallback is wired into the lookup itself, not only defined.
    expect(sys).toMatch(
      /match self\.native\.font_id\(font\) \{[^}]*Err\(error\) => self\.loaded_family_fallback\(font\)/s,
    );
    // The resolved font, not the requested one, describes the id.
    expect(sys).toContain("fn loaded_family_fallback(&self, font: &Font) -> Option<(FontId, Font)>");
    expect(sys).toContain("fn looks_like_code_font");
    expect(sys).toContain("is not loaded; using");
  });
});
