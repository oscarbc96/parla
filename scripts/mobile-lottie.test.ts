import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { inRepo } from "./lib";
import {
  DARK,
  LIGHT,
  SOURCE,
  darkVariant,
  expectedFiles,
  type Animation,
} from "./mobile-lottie";

const sourceText = readFileSync(inRepo(SOURCE), "utf8");
const source = JSON.parse(sourceText) as Animation;

function hex([red, green, blue]: number[]): string {
  return `#${[red, green, blue]
    .map((value) => Math.round(value * 255).toString(16).padStart(2, "0"))
    .join("")
    .toUpperCase()}`;
}

function layer(animation: Animation, name: string) {
  const found = animation.layers.find((item) => item.nm === name);
  if (!found) throw new Error(`missing layer ${name}`);
  return found;
}

function group(animation: Animation, name: string) {
  const found = layer(animation, name).shapes?.[0];
  if (!found) throw new Error(`missing group ${name}`);
  return found;
}

describe("mobile Lottie", () => {
  test("the dark variant uses the dark brand palette", () => {
    const dark = darkVariant(source);
    const bubble = group(dark, "outer bubble");
    const bubbleFill = bubble.it?.find((shape) => shape.ty === "fl");
    const rim = bubble.it?.find((shape) => shape.ty === "st");
    expect(bubbleFill?.c?.k).toBeDefined();
    expect(hex(bubbleFill!.c!.k as number[])).toBe("#211F47");
    expect(hex(rim!.c!.k as number[])).toBe("#3A3A78");
    expect(rim!.w?.k).toBe(4);
    const types = bubble.it?.map((shape) => shape.ty);
    expect(types?.at(-1)).toBe("tr");
    expect(types?.indexOf("st")).toBe((types?.length ?? 0) - 2);

    for (const [name, color] of [
      ["accent-1-1", "#FEA604"],
      ["accent-2-1", "#F85E22"],
      ["accent-3-1", "#FD2E57"],
    ]) {
      const shape = group(dark, name).it?.find((item) => item.ty === "fl");
      expect(hex(shape!.c!.k as number[])).toBe(color);
    }
  });

  test("the light variant is the source unchanged", () => {
    expect(darkVariant(source)).not.toEqual(source);
    expect(JSON.parse(expectedFiles(sourceText).get(`apps/ios/ParlaApp/Resources/${LIGHT}`)!)).toEqual(source);
  });

  test("both apps carry the committed light and dark assets", () => {
    for (const [path, body] of expectedFiles(sourceText)) {
      expect(readFileSync(inRepo(path), "utf8")).toBe(body);
    }
    for (const target of ["apps/ios/ParlaApp/Resources", "apps/android/app/src/main/assets"]) {
      expect(readFileSync(inRepo(`${target}/${DARK}`), "utf8")).toContain("outer bubble");
    }
  });
});
