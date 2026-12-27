import { describe, expect, test } from "bun:test";

/** The site's focus, hover and active colours equal the design tokens. */
const tokens = await Bun.file("../docs/design/parla.tokens.json").json();
const css = await Bun.file("src/styles/global.css").text();

function at(path: string): string {
  const node = path.split(".").reduce((value, key) => value?.[key], tokens);
  const value: string = node?.$value;
  if (value === undefined) throw new Error(`no token ${path}`);
  return value.startsWith("{") ? at(value.slice(1, -1)) : value;
}

/** The custom property as the `:root` or `.dark` block declares it. */
function cssValue(selector: ":root" | ".dark", name: string): string {
  const start = css.indexOf(`\n${selector} {`);
  const block = css.slice(start, css.indexOf("\n}", start));
  const value = block.match(new RegExp(`${name}:\\s*([^;]+);`))?.[1];
  return value?.trim().toLowerCase() ?? "";
}

describe.each([
  [":root" as const, "theme.light"],
  [".dark" as const, "theme.dark"],
])("%s colours", (selector, theme) => {
  test.each([
    ["--parla-focus", "border.focus"],
    ["--parla-hover", "bg.hover"],
    ["--parla-active", "bg.active"],
    ["--parla-accent-hover", "accent.hover"],
    ["--parla-sidebar-active", "sidebar.active"],
  ])("%s equals %s", (name, token) => {
    expect(cssValue(selector, name)).toBe(
      at(`${theme}.${token}`).toLowerCase(),
    );
  });
});
