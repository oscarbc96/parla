import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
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
