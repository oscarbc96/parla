/**
 * Generate the Android Compose design tokens (colours, accent presets, space,
 * radius, font sizes) from docs/design/parla.tokens.json into one committed
 * Kotlin file and one SwiftUI file. `--check` fails on drift.
 */
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { inRepo } from "./lib";

export const SOURCE = "docs/design/parla.tokens.json";
export const SWIFT_OUTPUT = "apps/ios/ParlaApp/Theme/ParlaTokens.swift";
export const OUTPUT = "apps/android/app/src/main/java/com/justparla/parla/theme/ParlaTokens.kt";

interface Leaf {
  $value: unknown;
}
// biome-ignore lint/suspicious/noExplicitAny: W3C token tree
type Tree = { [key: string]: any };
export interface Tokens {
  color: Tree;
  space: Tree;
  radius: Tree;
  font: Tree;
  theme: Record<string, Tree>;
  "accent-presets": Tree;
  /** Optional mobile screen metrics (dimensions or `{space.N}`-style aliases). */
  mobile?: Tree;
  /** Optional unitless opacities (numbers or `{opacity.x}` aliases). */
  opacity?: Tree;
}

/** The platform a generated file is for. */
export type Platform = "android" | "ios";

const THEMES: [string, string][] = [
  ["light", "ParlaLight"],
  ["dark", "ParlaDark"],
  ["high-contrast-light", "ParlaHighContrastLight"],
  ["high-contrast-dark", "ParlaHighContrastDark"],
];

/** Resolve `{color.x.y}` aliases (recursively) to a `#RRGGBB[AA]` string. */
export function resolveAlias(tokens: Tokens, value: string): string {
  const match = /^\{(.+)\}$/.exec(value);
  if (!match) return value;
  let node: unknown = tokens;
  for (const part of match[1]!.split(".")) {
    node = (node as Tree)?.[part];
  }
  const next = (node as Leaf | undefined)?.$value;
  if (typeof next !== "string") throw new Error(`unresolved alias ${value}`);
  return resolveAlias(tokens, next);
}

/** CSS `#RRGGBB` or `#RRGGBBAA` to a Kotlin `0xAARRGGBB` literal. */
export function argb(hex: string): string {
  const h = hex.replace("#", "").toUpperCase();
  if (h.length === 6) return `0xFF${h}`;
  if (h.length === 8) return `0x${h.slice(6)}${h.slice(0, 6)}`;
  throw new Error(`bad colour ${hex}`);
}

/** `status.success-soft` -> `statusSuccessSoft`. */
export function camel(path: string): string {
  return path
    .split(/[.\-]/)
    .map((part, i) => (i === 0 ? part : part[0]!.toUpperCase() + part.slice(1)))
    .join("");
}

function colorLeaves(tree: Tree, prefix = ""): [string, string][] {
  const out: [string, string][] = [];
  for (const [key, value] of Object.entries(tree)) {
    if (key.startsWith("$")) continue;
    if (value && typeof value === "object" && "$value" in value) {
      out.push([`${prefix}${key}`, value.$value as string]);
    } else if (value && typeof value === "object") {
      // Shadows are CSS strings, not colours.
      if ((value as Tree).$type === "shadow") continue;
      out.push(...colorLeaves(value as Tree, `${prefix}${key}.`));
    }
  }
  return out;
}

/** Size tokens shared by both platforms: `[name, pixels]`, named by token path. A `mobile` group (screen metrics) is emitted as `mobile*`, except that `mobile.android.*` goes only to Kotlin and `mobile.ios.*` only to Swift (pass `target`); Kotlin uses `sp` for names with `font`. */
export function sizes(tokens: Tokens, target?: Platform): [string, number][] {
  const groups: [string, Tree][] = [
    ["space", tokens.space],
    ["radius", tokens.radius],
    ["font.size", tokens.font.size],
  ];
  const out: [string, number][] = [];
  for (const [prefix, tree] of groups) {
    for (const [key, value] of Object.entries(tree)) {
      if (key.startsWith("$")) continue;
      out.push([camel(`${prefix}.${key}`), dimension(tokens, (value as Leaf).$value, `${prefix}.${key}`)]);
    }
  }
  if (tokens.mobile) {
    const other = target === "android" ? "ios" : target === "ios" ? "android" : undefined;
    const mobile = Object.fromEntries(Object.entries(tokens.mobile).filter(([key]) => key !== other));
    out.push(...dimensionLeaves(tokens, mobile, "mobile"));
  }
  return out;
}

/** Unitless number tokens (the optional `opacity` group): `[name, value]`, named by token path. */
export function numbers(tokens: Tokens): [string, number][] {
  if (!tokens.opacity) return [];
  const out: [string, number][] = [];
  const walk = (tree: Tree, prefix: string) => {
    for (const [key, value] of Object.entries(tree)) {
      if (key.startsWith("$")) continue;
      const path = `${prefix}.${key}`;
      if (value && typeof value === "object" && "$value" in value) out.push([camel(path), unitless(tokens, value.$value, path)]);
      else walk(value as Tree, path);
    }
  };
  walk(tokens.opacity, "opacity");
  return out;
}

function unitless(tokens: Tokens, value: unknown, path: string): number {
  if (typeof value === "number") return value;
  if (typeof value === "string" && value.startsWith("{") && value.endsWith("}")) {
    // biome-ignore lint/suspicious/noExplicitAny: W3C token tree
    const leaf = value.slice(1, -1).split(".").reduce((node: any, part) => node?.[part], tokens);
    if (!leaf || !("$value" in leaf)) throw new Error(`unknown alias ${value} at ${path}`);
    return unitless(tokens, leaf.$value, path);
  }
  throw new Error(`bad number ${path}`);
}

/** Pixels of a `Npx` value or a `{group.key}` alias to one. */
function dimension(tokens: Tokens, value: unknown, path: string): number {
  if (typeof value === "string" && value.startsWith("{") && value.endsWith("}")) {
    // biome-ignore lint/suspicious/noExplicitAny: W3C token tree
    const leaf = value.slice(1, -1).split(".").reduce((node: any, part) => node?.[part], tokens);
    if (!leaf || !("$value" in leaf)) throw new Error(`unknown alias ${value} at ${path}`);
    return dimension(tokens, leaf.$value, path);
  }
  const m = /^(-?[\d.]+)px$/.exec(value as string);
  if (!m) throw new Error(`bad dimension ${path}`);
  return Number(m[1]);
}

function dimensionLeaves(tokens: Tokens, tree: Tree, prefix: string): [string, number][] {
  const out: [string, number][] = [];
  for (const [key, value] of Object.entries(tree)) {
    if (key.startsWith("$")) continue;
    const path = `${prefix}.${key}`;
    if (value && typeof value === "object" && "$value" in value) {
      out.push([camel(path), dimension(tokens, value.$value, path)]);
    } else {
      out.push(...dimensionLeaves(tokens, value as Tree, path));
    }
  }
  return out;
}

export function generate(tokens: Tokens): string {
  const light = colorLeaves(tokens.theme.light!);
  const fields = light.map(([key]) => key);
  const out: string[] = [
    "// Generated from docs/design/parla.tokens.json: do not edit.",
    "// Run `mise run mobile:tokens` after changing the design tokens.",
    "@file:Suppress(\"unused\")",
    "",
    "package com.justparla.parla.theme",
    "",
    "import androidx.compose.ui.graphics.Color",
    "import androidx.compose.ui.unit.dp",
    "import androidx.compose.ui.unit.sp",
    "",
    "/** Every semantic colour of a Parla theme (tokens `theme.<name>.*`). */",
    "data class ParlaColors(",
    ...fields.map((key) => `    val ${camel(key)}: Color,`),
    ")",
    "",
    "/** These colours with a picked theme's overrides, by token name, as 0xAARRGGBB. */",
    "fun ParlaColors.withOverrides(overrides: Map<String, UInt>): ParlaColors {",
    "    if (overrides.isEmpty()) return this",
    "    fun pick(name: String, base: Color) = overrides[name]?.let { Color(it.toInt()) } ?: base",
    "    return ParlaColors(",
    ...fields.map((key) => `        ${camel(key)} = pick("${camel(key)}", ${camel(key)}),`),
    "    )",
    "}",
    "",
  ];
  for (const [theme, name] of THEMES) {
    const leaves = new Map(colorLeaves(tokens.theme[theme]!));
    out.push(`val ${name} = ParlaColors(`);
    for (const key of fields) {
      const raw = leaves.get(key);
      if (raw === undefined) throw new Error(`${theme} lacks ${key}`);
      out.push(`    ${camel(key)} = Color(${argb(resolveAlias(tokens, raw))}),`);
    }
    out.push(")", "");
  }

  out.push("/** One-click accent overrides (`accent-presets`): the accent colour per scheme. */");
  out.push("enum class ParlaAccent(val light: Color, val dark: Color) {");
  const presets = Object.entries(tokens["accent-presets"]).filter(([k]) => !k.startsWith("$"));
  presets.forEach(([key, value], i) => {
    const v = value as { light: string; dark: string };
    const end = i === presets.length - 1 ? ";" : ",";
    out.push(
      `    ${key.toUpperCase()}(Color(${argb(resolveAlias(tokens, v.light))}), Color(${argb(resolveAlias(tokens, v.dark))}))${end}`,
    );
  });
  out.push("}", "");

  out.push("/** Space, radius and font-size tokens, named by token path (`space6`, `radiusLg`, `fontSizeMd`). */");
  out.push("object ParlaTokens {");
  for (const [name, px] of sizes(tokens, "android")) {
    out.push(`    val ${name} = ${px}.${/font/i.test(name) ? "sp" : "dp"}`);
  }
  for (const [name, value] of numbers(tokens)) out.push(`    const val ${name} = ${value}f`);
  out.push("}");
  return `${out.join("\n")}\n`;
}

export function generateSwift(tokens: Tokens): string {
  const fields = colorLeaves(tokens.theme.light!).map(([key]) => key);
  const maps = THEMES.map(([theme]) => new Map(colorLeaves(tokens.theme[theme]!)));
  const out: string[] = [
    "// Generated from docs/design/parla.tokens.json: do not edit.",
    "// Run `mise run mobile:tokens` after changing the design tokens.",
    "import SwiftUI",
    "import UIKit",
    "",
    "/// Design tokens, named like the Android `ParlaTokens`/`ParlaColors` (camelCase of the token path).",
    "/// Colours follow the light/dark appearance and the increased-contrast setting;",
    "/// a picked theme's colours (`ThemeOverrides`) win over both.",
    "enum ParlaTokens {",
    "    /// Light, dark, high-contrast light and high-contrast dark, as 0xAARRGGBB.",
    "    private static func dynamic(_ name: String, _ light: UInt32, _ dark: UInt32, _ highLight: UInt32, _ highDark: UInt32) -> Color {",
    "        Color(UIColor { traits in",
    "            let isDark = traits.userInterfaceStyle == .dark",
    "            let isHigh = traits.accessibilityContrast == .high",
    "            let value = ThemeOverrides.value(name, dark: isDark)",
    "                ?? (isHigh ? (isDark ? highDark : highLight) : (isDark ? dark : light))",
    "            return UIColor(",
    "                red: CGFloat((value >> 16) & 0xFF) / 255,",
    "                green: CGFloat((value >> 8) & 0xFF) / 255,",
    "                blue: CGFloat(value & 0xFF) / 255,",
    "                alpha: CGFloat((value >> 24) & 0xFF) / 255",
    "            )",
    "        })",
    "    }",
    "",
    "    // MARK: Colours",
    "",
  ];
  for (const key of fields) {
    const values = maps.map((m) => {
      const raw = m.get(key);
      if (raw === undefined) throw new Error(`theme lacks ${key}`);
      return argb(resolveAlias(tokens, raw));
    });
    out.push(`    static var ${camel(key)}: Color { dynamic("${camel(key)}", ${values.join(", ")}) }`);
  }
  out.push("", "    // MARK: Accent presets", "");
  for (const [key, value] of Object.entries(tokens["accent-presets"])) {
    if (key.startsWith("$")) continue;
    const v = value as { light: string; dark: string };
    const l = argb(resolveAlias(tokens, v.light));
    const d = argb(resolveAlias(tokens, v.dark));
    const name = `accentPreset${key[0]!.toUpperCase()}${key.slice(1)}`;
    out.push(`    static var ${name}: Color { dynamic("${name}", ${l}, ${d}, ${l}, ${d}) }`);
  }
  out.push("", "    // MARK: Space, radius and font size (points)", "");
  for (const [name, px] of sizes(tokens, "ios")) out.push(`    static let ${name}: CGFloat = ${px}`);
  const opacities = numbers(tokens);
  if (opacities.length) out.push("", "    // MARK: Opacity", "");
  for (const [name, value] of opacities) out.push(`    static let ${name}: Double = ${value}`);
  out.push("}");
  return `${out.join("\n")}\n`;
}

/** The exact bytes each target should hold, keyed by repo-relative path. */
export function expectedFiles(tokens: Tokens): Map<string, string> {
  return new Map([
    [OUTPUT, generate(tokens)],
    [SWIFT_OUTPUT, generateSwift(tokens)],
  ]);
}

function main(argv: string[]): number {
  const check = argv.includes("--check");
  const tokens = JSON.parse(readFileSync(inRepo(SOURCE), "utf8")) as Tokens;
  let stale = 0;
  for (const [path, body] of expectedFiles(tokens)) {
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
