/**
 * Copy the Parla brand intro Lottie into both native apps and derive the dark
 * theme variant: the same animation, recoloured with the dark brand palette and
 * the rim that separates the bubble from the dark background.
 */
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { inRepo } from "./lib";

export const SOURCE = "assets/brand/parla-logo-intro.json";
export const LIGHT = "parla-logo-intro.json";
export const DARK = "parla-logo-intro-dark.json";
export const TARGETS = [
  "apps/ios/ParlaApp/Resources",
  "apps/android/app/src/main/assets",
] as const;

type RGBA = [number, number, number, number];
interface Shape {
  ty?: string;
  c?: { a: number; k: RGBA };
  w?: { a: number; k: number };
  [key: string]: unknown;
}
interface Group {
  ty?: string;
  nm?: string;
  it?: Shape[];
  [key: string]: unknown;
}
interface Layer {
  nm?: string;
  shapes?: Group[];
  [key: string]: unknown;
}
export interface Animation {
  layers: Layer[];
  [key: string]: unknown;
}

const DARK_PALETTE = {
  accent1: "#FEA604",
  accent2: "#F85E22",
  accent3: "#FD2E57",
  bubble: "#211F47",
  rim: "#3A3A78",
} as const;

const RIM_WIDTH = 4;

function rgba(hex: string): RGBA {
  const n = Number.parseInt(hex.replace("#", ""), 16);
  return [((n >> 16) & 0xff) / 255, ((n >> 8) & 0xff) / 255, (n & 0xff) / 255, 1];
}

function fill(group: Group): Shape | undefined {
  return group.it?.find((shape) => shape.ty === "fl");
}

/** Recolour a copy of the light animation for the dark theme. */
export function darkVariant(source: Animation): Animation {
  const animation = structuredClone(source);
  for (const layer of animation.layers) {
    const group = layer.shapes?.[0];
    if (!group) continue;
    const name = layer.nm ?? "";
    if (name.startsWith("accent-1")) {
      setFill(group, DARK_PALETTE.accent1);
    } else if (name.startsWith("accent-2")) {
      setFill(group, DARK_PALETTE.accent2);
    } else if (name.startsWith("accent-3")) {
      setFill(group, DARK_PALETTE.accent3);
    } else if (name === "outer bubble") {
      setFill(group, DARK_PALETTE.bubble);
      setRim(group);
    }
  }
  return animation;
}

function setFill(group: Group, color: string) {
  const shape = fill(group);
  if (shape) shape.c = { a: 0, k: rgba(color) };
}

function setRim(group: Group) {
  const it = (group.it ??= []);
  let rim = it.find((shape) => shape.ty === "st");
  if (!rim) {
    rim = { ty: "st", nm: "rim" };
    const transform = it.findIndex((shape) => shape.ty === "tr");
    it.splice(transform >= 0 ? transform : it.length, 0, rim);
  }
  rim.c = { a: 0, k: rgba(DARK_PALETTE.rim) };
  rim.o = { a: 0, k: 100 };
  rim.w = { a: 0, k: RIM_WIDTH };
  rim.lc = 2;
  rim.lj = 1;
  rim.ml = 4;
  rim.bm = 0;
}

/** The exact bytes each target should hold, keyed by repo-relative path. */
export function expectedFiles(sourceText: string): Map<string, string> {
  const animation = JSON.parse(sourceText) as Animation;
  const light = sourceText.endsWith("\n") ? sourceText : `${sourceText}\n`;
  const bodies: [string, string][] = [
    [LIGHT, light],
    [DARK, `${JSON.stringify(darkVariant(animation))}\n`],
  ];
  const files = new Map<string, string>();
  for (const [name, body] of bodies) {
    for (const target of TARGETS) files.set(join(target, name), body);
  }
  return files;
}

function main(argv: string[]): number {
  const check = argv.includes("--check");
  const sourceText = readFileSync(inRepo(SOURCE), "utf8");
  let stale = 0;
  for (const [path, body] of expectedFiles(sourceText)) {
    const absolute = inRepo(path);
    if (check) {
      let current = "";
      try {
        current = readFileSync(absolute, "utf8");
      } catch {
        // Missing counts as stale.
      }
      if (current !== body) {
        console.error(`stale: ${path}`);
        stale += 1;
      }
      continue;
    }
    mkdirSync(dirname(absolute), { recursive: true });
    writeFileSync(absolute, body);
    console.log(`wrote ${path}`);
  }
  return stale === 0 ? 0 : 1;
}

if (import.meta.main) process.exit(main(process.argv.slice(2)));
