#!/usr/bin/env bun
/**
 * Theme coverage ratchet: every UI value a theme file cannot change.
 *
 *   bun scripts/theme-coverage.ts            check against the ratchet
 *   bun scripts/theme-coverage.ts --list     print every gap as file:line
 *   bun scripts/theme-coverage.ts --update   lower the ratchet after a fix
 *
 * A theme file sets colours, typography, layout sizes, corner radii, shadows, rings and
 * motion (crates/desktop/themes/src/theme_json.rs). This scans the whole UI source, not
 * a diff, and counts per file and rule:
 *
 *   colour   a colour literal
 *   alpha    an opacity or fade strength written in code
 *   size     `px(N)` or `rems(N)` other than 0 and the 1 px hairline
 *   helper   a GPUI size helper with a built-in value (`.p_2()`, `.text_sm()`)
 *   shadow   a GPUI shadow preset or a `BoxShadow` built in place
 *   font     a font weight, family or line height that is not a token
 *   motion   an animation length or easing that is not a token
 *   token    a constant of `themes::metrics`: named, but fixed at compile time
 *   unkeyed  a colour of the theme model that no theme key sets
 *
 * scripts/theme-coverage-offenders.txt holds today's counts and may only
 * shrink. `design: allow <reason>` (as in design-check.ts) exempts a line that
 * is content or geometry and not chrome.
 *
 * It reads text, not types: a number that reaches the call through a variable
 * (`let dim = 0.5; .opacity(dim)`) is not seen, and nor are fractions such as
 * `relative(0.5)`. Reviewers check those. Counts also cannot tell one value
 * swapped for another in the same file. docs/design/theme-coverage.md has the
 * reviewed list with the token each gap needs.
 */
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { ALLOW, COLOUR_RULES } from "./design-check";
import { git, has } from "./lib";

const ROOT = join(import.meta.dir, "..");
export const LIST = "scripts/theme-coverage-offenders.txt";
const THEMES = "crates/desktop/themes/src";
const METRICS = `${THEMES}/metrics.rs`;
const TOKEN_FILES = [`${THEMES}/model.rs`, `${THEMES}/parla_tokens.rs`];

export type Rule =
  | "colour"
  | "alpha"
  | "size"
  | "helper"
  | "shadow"
  | "font"
  | "motion"
  | "token"
  | "unkeyed";

export interface Gap {
  file: string;
  line: number;
  rule: Rule;
  text: string;
}

/** UI source: the desktop and browser app code, without its test modules. */
export function inScope(file: string): boolean {
  if (/(^|\/)tests?\/|(^|\/|_)tests\.rs$/.test(file)) return false;
  if (["metrics", "accent", "base_theme", "lib"].some((f) => file === `${THEMES}/${f}.rs`)) {
    return true;
  }
  return /^(crates\/desktop\/(components|media|app_core|plugin_runtime|settings_window|calls|web_view|sign_in_api)|apps\/desktop|apps\/web)\/src\/.*\.rs$/.test(
    file,
  );
}

/** A bare `0xRRGGBB`, as in a table of colours. */
const HEX = { re: /\b0x[0-9a-fA-F]{6}\b/ };
const NUM = String.raw`-?\d[\d_]*\.?\d*(?:_?f32)?`;

const RULES: [Exclude<Rule, "colour" | "token" | "unkeyed">, RegExp][] = [
  ["alpha", new RegExp(String.raw`\.(?:opacity|alpha)\(\s*(${NUM})\s*,?\s*\)`, "g")],
  // `faded(colour, 0.6)`; the colour may hold one level of calls.
  ["alpha", new RegExp(String.raw`\bfaded\((?:[^();]|\([^();]*\))*,\s*(${NUM})\s*,?\s*\)`, "g")],
  ["alpha", new RegExp(String.raw`\ba:\s*(${NUM})\s*[,}]`, "g")],
  ["alpha", /\bconst [A-Z_]*(?:DIM|FADE|OPACITY|ALPHA|DISABLED)[A-Z_]*: f32/g],
  ["size", new RegExp(String.raw`\b(?:px|rems)\(\s*(${NUM})\s*,?\s*\)`, "g")],
  ["helper", /\.text_(?:xs|sm|base|lg|xl|[23]xl)\(\)/g],
  ["helper", /\.rounded(?:_[a-z]{1,2})?_(?:xs|sm|md|lg|xl|[23]xl|full)\(\)/g],
  ["helper", /\.(?:p|m|gap|w|h|size|min_w|min_h|max_w|max_h|top|bottom|left|right|inset)(?:[xytblr]|_[xy])?_(?:[1-9]\d*(?:p5)?|0p5)\(\)/g],
  ["helper", /\.border(?:_[xytblr])?_[2-9]\(\)/g],
  ["shadow", /\.shadow_(?:2xs|xs|sm|md|lg|xl|2xl)\(\)/g],
  ["shadow", /\bBoxShadow\s*\{/g],
  ["font", /\bFontWeight(?:::[A-Z_]+|\(\s*[\d.]+\s*\))/g],
  ["font", /\bfont_family\(\s*(?:"|(?:\w+::)*DEFAULT_CODE_FONT\b)/g],
  ["font", new RegExp(String.raw`\bline_height\(\s*(?:gpui::)?(?:relative\(\s*)?${NUM}`, "g")],
  ["font", /\bconst [A-Z_]*LINE_HEIGHT[A-Z_]*: f32/g],
  ["motion", /\bAnimation::new\(\s*(?:[a-z_]+::)*Duration::/g],
  ["motion", /\b(?:ease_in_out|ease_out_quint|bounce|pulsating_between)\b/g],
  // The default, which ignores the theme: call `metrics::duration_*()`.
  ["motion", /\bmetrics::(?:DURATION|EASING)_[A-Z_]+\b/g],
];

/** An alpha of 0 or 1 hides or shows; a size of 0 or 1 is nothing or a hairline. */
function neutral(rule: Rule, value: string | undefined): boolean {
  if (rule !== "alpha" && rule !== "size") return false;
  const n = Math.abs(Number.parseFloat((value ?? "").replace(/_?f32$/, "")));
  return n === 0 || n === 1;
}

/**
 * `src` with comments blanked (`code`), and also with what strings hold blanked
 * (`bare`, for counting braces). Offsets and lines stay as they were.
 */
function lex(src: string): { code: string; bare: string } {
  const blank = (t: string) => t.replace(/[^\n]/g, " ");
  let code = "";
  let bare = "";
  // Line comment, block comment, raw string, string, char (a lifetime has no
  // closing quote), then anything else.
  const token =
    /\/\/[^\n]*|\/\*|\bb?r(#*)"[\s\S]*?"\1|"(?:\\[\s\S]|[^"\\])*"|'(?:\\[^\n']+|\\'|[^\\'\n])'/g;
  let at = 0;
  for (let m = token.exec(src); m; m = token.exec(src)) {
    const plain = src.slice(at, m.index);
    let text = m[0];
    let comment = text.startsWith("//");
    if (text === "/*") {
      // Rust block comments nest.
      comment = true;
      const edge = /\/\*|\*\//g;
      edge.lastIndex = m.index;
      let depth = 0;
      let end = src.length;
      for (let e = edge.exec(src); e; e = edge.exec(src)) {
        depth += e[0] === "/*" ? 1 : -1;
        if (depth === 0) {
          end = edge.lastIndex;
          break;
        }
      }
      text = src.slice(m.index, end);
    }
    code += plain + (comment ? blank(text) : text);
    bare += plain + blank(text);
    at = m.index + text.length;
    token.lastIndex = at;
  }
  return { code: code + src.slice(at), bare: bare + src.slice(at) };
}

/** Where the item that starts at `from` ends: its block, or its `;` or `,`. */
function itemEnd(bare: string, from: number): number {
  let depth = 0;
  for (let i = from; i < bare.length; i++) {
    const ch = bare[i]!;
    if ("([{".includes(ch)) depth++;
    else if (")]}".includes(ch)) {
      depth--;
      // The end of what holds a last field without a comma.
      if (depth < 0) return i;
      if (depth === 0 && ch === "}") return i + 1;
    } else if (depth === 0 && (ch === ";" || ch === ",")) return i + 1;
  }
  return bare.length;
}

/** The lines of `src` with comments, and `#[cfg(test)]` items, blanked. */
export function codeLines(src: string): string[] {
  const { code, bare } = lex(src);
  let out = "";
  let at = 0;
  const attr = /#\[cfg\((?:test|all\(test\b[^\]]*)\)\]/g;
  for (let m = attr.exec(bare); m; m = attr.exec(bare)) {
    const end = itemEnd(bare, attr.lastIndex);
    out += code.slice(at, m.index) + code.slice(m.index, end).replace(/[^\n]/g, " ");
    at = end;
    attr.lastIndex = end;
  }
  return (out + code.slice(at)).split("\n");
}

/** The gaps of one UI file. */
export function scanFile(file: string, src: string): Gap[] {
  const raw = src.split("\n");
  const code = codeLines(src);
  const out: Gap[] = [];
  code.forEach((line, i) => {
    if (!line.trim()) return;
    if (ALLOW.test(raw[i]!) || ALLOW.test(raw[i - 1] ?? "")) return;
    const add = (rule: Rule, text: string) =>
      out.push({ file, line: i + 1, rule, text });
    if (file === METRICS) {
      const m = line.match(/^pub const ([A-Z0-9_]+):/);
      if (m) add("token", m[1]!);
      return;
    }
    for (const { re } of [...COLOUR_RULES, HEX]) {
      const m = line.match(re);
      // `-> Hsla {` is a return type, not a literal.
      if (m && !/->[^{]*\bHsla\s*\{\s*$/.test(line)) {
        add("colour", line.trim());
        break;
      }
    }
  });
  if (file === METRICS) return out;
  // Over the whole text, since rustfmt splits long calls over lines.
  const text = code.join("\n");
  const allowed = (i: number) => ALLOW.test(raw[i] ?? "") || ALLOW.test(raw[i - 1] ?? "");
  for (const [rule, re] of RULES) {
    for (const m of text.matchAll(re)) {
      const first = text.slice(0, m.index).split("\n").length - 1;
      const last = first + m[0].trimEnd().split("\n").length - 1;
      if (neutral(rule, m[1]) || allowed(first) || allowed(last)) continue;
      out.push({ file, line: first + 1, rule, text: code[first]!.trim() });
    }
  }
  return out.sort((a, b) => a.line - b.line);
}

/** Colour fields of the theme model that `color_entries` gives no theme key. */
export function unkeyed(model: Record<string, string>, json: string): Gap[] {
  const entries = json.slice(json.indexOf("pub fn color_entries"));
  const body = entries.slice(0, entries.indexOf("\n}\n"));
  const keyed = new Set(
    [...body.matchAll(/\b[cst]\.((?:logo\.)?[a-z0-9_]+)\b/g)].map((m) => m[1]!),
  );
  const out: Gap[] = [];
  for (const [file, src] of Object.entries(model)) {
    let owner = "";
    src.split("\n").forEach((line, i) => {
      owner = line.match(/^pub struct (\w+)/)?.[1] ?? owner;
      const field = line.match(/^ {4}pub (\w+): Hsla,/)?.[1];
      if (!field) return;
      const name = owner === "LogoTokens" ? `logo.${field}` : field;
      if (!keyed.has(name)) {
        out.push({ file, line: i + 1, rule: "unkeyed", text: `${owner}.${field}` });
      }
    });
  }
  return out;
}

export function scanRepo(root = ROOT): Gap[] {
  const read = (f: string) => readFileSync(join(root, f), "utf8");
  // Tracked plus new files, so an unstaged view is checked too.
  const files = git(
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "crates/desktop", "apps/desktop", "apps/web"],
    { cwd: root },
  )
    .split("\0")
    .filter((f) => f && inScope(f))
    .sort();
  const gaps = files.flatMap((f) => {
    try {
      return scanFile(f, read(f));
    } catch (e) {
      // Deleted in the working tree but still in the index.
      if ((e as NodeJS.ErrnoException).code === "ENOENT") return [];
      throw e;
    }
  });
  const model = Object.fromEntries(TOKEN_FILES.map((f) => [f, read(f)]));
  return [...gaps, ...unkeyed(model, read(`${THEMES}/theme_json.rs`))];
}

export type Counts = Map<string, number>;

/** `<file> <rule>` to its number of gaps. */
export function count(gaps: Gap[]): Counts {
  const out: Counts = new Map();
  for (const g of gaps) {
    const k = `${g.file} ${g.rule}`;
    out.set(k, (out.get(k) ?? 0) + 1);
  }
  return out;
}

export function parseList(text: string): Counts {
  const out: Counts = new Map();
  for (const line of text.split("\n")) {
    const m = line.match(/^(\S+ \S+) (\d+)$/);
    if (m) out.set(m[1]!, Number(m[2]));
  }
  return out;
}

export function formatList(counts: Counts): string {
  return [...counts]
    .filter(([, n]) => n > 0)
    .sort(([a], [b]) => (a < b ? -1 : 1))
    .map(([k, n]) => `${k} ${n}\n`)
    .join("");
}

/** Grown entries (a new fixed value) and stale ones (a fix not recorded). */
export function compare(now: Counts, listed: Counts) {
  const row = (k: string) => ({ key: k, now: now.get(k) ?? 0, listed: listed.get(k) ?? 0 });
  const all = [...new Set([...now.keys(), ...listed.keys()])].sort().map(row);
  return {
    grown: all.filter((r) => r.now > r.listed),
    stale: all.filter((r) => r.now < r.listed),
  };
}

/** The listed counts lowered to today's; never raised, never a new entry. */
export function lowered(now: Counts, listed: Counts): Counts {
  return new Map([...listed].map(([k, n]) => [k, Math.min(n, now.get(k) ?? 0)]));
}

/** Failure messages; empty when the ratchet holds. */
export function problems(gaps: Gap[], listed: Counts): string[] {
  const { grown, stale } = compare(count(gaps), listed);
  return [
    ...grown.map((r) => {
      const where = gaps
        .filter((g) => `${g.file} ${g.rule}` === r.key)
        .map((g) => `    ${g.file}:${g.line}: ${g.text.slice(0, 100)}`)
        .slice(r.key.endsWith(" token") ? -5 : 0);
      return `${r.key}: ${r.now} values a theme file cannot change, the ratchet allows ${r.listed}. Read the value from the theme, or add \`// design: allow <reason>\` when it is not chrome:\n${where.join("\n")}`;
    }),
    ...stale.map(
      (r) =>
        `${r.key}: ${r.now} left, the ratchet says ${r.listed}. Lower it: mise run lint:theme-coverage -- --update`,
    ),
  ];
}

/** Checks the repo; returns whether the ratchet holds. */
export function checkRepo(): boolean {
  const bad = problems(scanRepo(), parseList(readFileSync(join(ROOT, LIST), "utf8")));
  for (const p of bad) console.error(p);
  if (bad.length) console.error(`theme-coverage: ${bad.length} problem(s)`);
  return bad.length === 0;
}

if (import.meta.main) {
  const argv = process.argv.slice(2);
  if (has(argv, "--list")) {
    for (const g of scanRepo()) console.log(`${g.file}:${g.line}: [${g.rule}] ${g.text}`);
  } else if (has(argv, "--update")) {
    const listed = parseList(readFileSync(join(ROOT, LIST), "utf8"));
    writeFileSync(join(ROOT, LIST), formatList(lowered(count(scanRepo()), listed)));
  }
  if (!has(argv, "--list") && !checkRepo()) process.exit(1);
}
