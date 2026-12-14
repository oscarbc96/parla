/**
 * Generate the Android launch-screen logo drawables from the brand SVGs:
 * `assets/brand/logo-light.svg` -> `drawable/parla_logo.xml` and
 * `assets/brand/logo-dark.svg` -> `drawable-night/parla_logo.xml`. The
 * background rect is dropped so the screen's `bgApp` shows. `--check` fails on
 * drift.
 */
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { inRepo } from "./lib";

const RES = "apps/android/app/src/main/res";
export const TARGETS = [
  { svg: "assets/brand/logo-light.svg", output: `${RES}/drawable/parla_logo.xml` },
  { svg: "assets/brand/logo-dark.svg", output: `${RES}/drawable-night/parla_logo.xml` },
];

interface SvgPath {
  d: string;
  fill: string;
  stroke?: string;
  strokeWidth?: string;
  evenOdd: boolean;
}

function attrs(tag: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const m of tag.matchAll(/([\w-]+)="([^"]*)"/g)) out[m[1]!] = m[2]!;
  return out;
}

/** The viewport and the `<path>` elements of a brand SVG; `<rect>` (the background) is ignored. */
export function parseSvg(svg: string): { viewport: [number, number]; paths: SvgPath[] } {
  const box = /<svg[^>]*viewBox="0 0 ([\d.]+) ([\d.]+)"/.exec(svg);
  if (!box) throw new Error("svg lacks a `0 0 w h` viewBox");
  const paths: SvgPath[] = [];
  for (const m of svg.matchAll(/<path\b[^>]*>/g)) {
    const a = attrs(m[0]);
    if (!a.d || !a.fill) throw new Error("path lacks d or fill");
    const stroke = a.stroke && a.stroke !== "none" ? a.stroke : undefined;
    paths.push({
      d: a.d,
      fill: a.fill,
      stroke,
      strokeWidth: stroke ? a["stroke-width"] : undefined,
      evenOdd: a["fill-rule"] === "evenodd",
    });
  }
  return { viewport: [Number(box[1]), Number(box[2])], paths };
}

export function toVector(svg: string, source: string): string {
  const { viewport, paths } = parseSvg(svg);
  const out = [
    '<?xml version="1.0" encoding="utf-8"?>',
    `<!-- Generated from ${source}: do not edit. Run \`mise run mobile:logo\` after changing the brand logo. No background: the screen's bgApp shows. -->`,
    '<vector xmlns:android="http://schemas.android.com/apk/res/android"',
    '    android:width="64dp"',
    '    android:height="64dp"',
    `    android:viewportWidth="${viewport[0]}"`,
    `    android:viewportHeight="${viewport[1]}">`,
  ];
  for (const p of paths) {
    const head = [`android:fillColor="${p.fill}"`];
    if (p.stroke) head.push(`android:strokeColor="${p.stroke}"`);
    if (p.stroke && p.strokeWidth) head.push(`android:strokeWidth="${p.strokeWidth}"`);
    if (p.evenOdd) head.push('android:fillType="evenOdd"');
    out.push(`    <path ${head.join(" ")}`, `        android:pathData="${p.d}" />`);
  }
  out.push("</vector>");
  return `${out.join("\n")}\n`;
}

/** The exact bytes each drawable should hold, keyed by repo-relative path. */
export function expectedFiles(): Map<string, string> {
  return new Map(TARGETS.map((t) => [t.output, toVector(readFileSync(inRepo(t.svg), "utf8"), t.svg)]));
}

function main(argv: string[]): number {
  const check = argv.includes("--check");
  let stale = 0;
  for (const [path, body] of expectedFiles()) {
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
