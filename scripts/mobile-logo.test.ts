import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { inRepo } from "./lib";
import { TARGETS, expectedFiles, parseSvg, toVector } from "./mobile-logo";

describe("mobile logo", () => {
  test("the committed drawables match the brand SVGs", () => {
    for (const [path, body] of expectedFiles()) {
      expect(readFileSync(inRepo(path), "utf8")).toBe(body);
    }
  });

  test("the vector drops the background rect and keeps paths, fills, strokes and fill rule", () => {
    const svg = `<svg viewBox="0 0 100 50"><rect class="bg" width="100" height="50" fill="#112233"/>
<path fill="#AABBCC" stroke="#010203" stroke-width="4" fill-rule="evenodd" d="M0 0L1 1Z"/>
<path fill="#DDEEFF" d="M2 2Z"/></svg>`;
    const xml = toVector(svg, "assets/brand/x.svg");
    expect(xml).not.toContain("#112233");
    expect(xml).toContain('android:viewportWidth="100"');
    expect(xml).toContain('android:viewportHeight="50"');
    expect(xml).toContain('android:fillColor="#AABBCC"');
    expect(xml).toContain('android:strokeColor="#010203"');
    expect(xml).toContain('android:strokeWidth="4"');
    expect(xml).toContain('android:fillType="evenOdd"');
    expect(xml).toContain('android:pathData="M2 2Z"');
    expect(xml).toContain("assets/brand/x.svg");
    expect(xml).toContain("mise run mobile:logo");
  });

  test("the real SVGs have a background rect and only the handled constructs", () => {
    for (const { svg } of TARGETS) {
      const parsed = parseSvg(readFileSync(inRepo(svg), "utf8"));
      expect(parsed.paths.length).toBe(4);
      expect(parsed.viewport).toEqual([1024, 1024]);
    }
  });
});
