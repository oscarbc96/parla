import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";

// The guest call page cannot read the tokens file, so its style.css holds the
// values of `guest.*`. Those are aliases of `theme.*`, so the palette has one
// source; this keeps the copy in step and readable.
const tokens = JSON.parse(readFileSync("docs/design/parla.tokens.json", "utf8"));
const css = readFileSync("apps/web/call/web/style.css", "utf8");

const names = ["bg", "card", "line", "control", "fg", "muted", "accent", "accent-fg", "bad", "ok", "focus", "tile"];
// What only the call room has: the colours laid over a video tile.
const tileNames = ["caption", "on-tile", "avatar"];
const modes = ["light", "dark"] as const;

const at = (path: string) => path.split(".").reduce((node, key) => node?.[key], tokens);
const resolve = (path: string): string => {
  const value = at(path)?.$value;
  if (typeof value !== "string") throw new Error(`no token ${path}`);
  const alias = value.match(/^\{(.+)\}$/);
  return alias ? resolve(alias[1]) : value.toLowerCase();
};

/** The variables of the first `:root` rule after `marker`. */
const vars = (marker: string): Record<string, string> => {
  const from = css.indexOf(marker);
  if (from < 0) throw new Error(`no ${marker}`);
  const open = css.indexOf(":root{", from) + ":root{".length;
  const body = css.slice(open, css.indexOf("}", open));
  return Object.fromEntries(
    [...body.matchAll(/--([a-z-]+):([^;]+)/g)].map((m) => [m[1], m[2].trim().toLowerCase()]),
  );
};

const sheet = {
  light: () => vars("/*"),
  dark: () => vars("@media (prefers-color-scheme:dark)"),
};

const luminance = (hex: string) => {
  const [r, g, b] = [1, 3, 5].map((i) => {
    const c = parseInt(hex.slice(i, i + 2), 16) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const contrast = (a: string, b: string) => {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
};

describe("guest palette", () => {
  for (const mode of modes) {
    test(`guest.${mode} only aliases theme.${mode}`, () => {
      for (const name of names) {
        expect(at(`guest.${mode}.${name}`)?.$value).toStartWith(`{theme.${mode}.`);
      }
    });

    test(`style.css ${mode} matches guest.${mode}`, () => {
      const got = sheet[mode]();
      expect(Object.keys(got).sort()).toEqual([...names].sort());
      for (const name of names) expect([name, got[name]]).toEqual([name, resolve(`guest.${mode}.${name}`)]);
    });

    test(`${mode} text and buttons reach 4.5:1, the focus ring 3:1`, () => {
      const c = (name: string) => resolve(`guest.${mode}.${name}`);
      for (const [text, ground] of [
        ["fg", "bg"],
        ["fg", "card"],
        ["muted", "bg"],
        ["muted", "card"],
        ["accent-fg", "accent"],
        ["accent-fg", "bad"],
        ["accent", "card"],
        ["bad", "card"],
      ]) {
        expect([text, ground, contrast(c(text), c(ground)) >= 4.5]).toEqual([text, ground, true]);
      }
      for (const ground of ["bg", "card"]) expect(contrast(c("focus"), c(ground))).toBeGreaterThanOrEqual(3);
    });
  }

  // The call itself is a dark room in both appearances; its page is the ground.
  test("the call room matches guest.dark and guest.tile", () => {
    const from = css.indexOf("main:has(#s-call");
    const body = css.slice(css.indexOf("{", from) + 1, css.indexOf("}", from));
    const got = Object.fromEntries([...body.matchAll(/--([a-z-]+):([^;]+)/g)].map((m) => [m[1], m[2].trim()]));
    const room = [...names.filter((name) => name !== "tile"), ...tileNames];
    expect(Object.keys(got).sort()).toEqual(room.sort());
    // 65% black, or the mute mark loses contrast over a bright video.
    expect(resolve("guest.tile.caption")).toBe("#000000a6");
    for (const name of room) {
      const path = tileNames.includes(name) ? `guest.tile.${name}` : `guest.dark.${name === "card" ? "bg" : name}`;
      expect([name, got[name]]).toEqual([name, resolve(path)]);
    }
  });

  test("no colour outside the variables", () => {
    const rules = css
      .replace(/\/\*[\s\S]*?\*\//g, "")
      .replace(/--[a-z-]+:[^;}]+/g, "");
    expect(rules.match(/#[0-9a-f]{3,8}\b|(rgb|hsl)a?\(|:(white|black)\b/gi)).toBeNull();
  });

  test("keyboard focus shows a ring", () => {
    expect(css).toContain(":focus-visible{outline:2px solid var(--focus);outline-offset:2px}");
  });
});
