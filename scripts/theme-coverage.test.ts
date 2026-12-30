import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import {
  codeLines,
  count,
  formatList,
  type Gap,
  inScope,
  LIST,
  lowered,
  parseList,
  problems,
  scanFile,
  scanRepo,
  unkeyed,
} from "./theme-coverage";

const VIEW = "crates/desktop/components/src/view.rs";
const rules = (src: string) => scanFile(VIEW, src).map((g) => g.rule as string);

/** A GPUI corner helper, which a theme file cannot change. */
const isFixedCorner = (g: Gap) => g.rule === "helper" && /\.rounded[a-z0-9_]*\(\)/.test(g.text);

describe("theme coverage rules", () => {
  test.each(["div().rounded_md()", "div()\n    .rounded_tl_full()"])("is a fixed corner: %s", (src) => {
    expect(scanFile(VIEW, src).filter(isFixedCorner)).toHaveLength(1);
  });

  test.each([
    ["colour", "div().bg(gpui::rgb(0x112233))"],
    ["colour", "const ACCENTS: [u32; 1] = [0xFE6129];"],
    ["alpha", "div().opacity(0.5)"],
    ["alpha", "let c = colors.text.alpha(0.3);"],
    ["alpha", "let c = faded(colors.text, colors.background(cx), 0.9);"],
    ["alpha", "let c = themes::color::faded(\n    colors.text,\n    ground,\n    0.9,\n);"],
    ["alpha", "const THUMB_DIM: f32 = 0.6;"],
    ["font", "div().font_family(crate::rich_text::DEFAULT_CODE_FONT)"],
    ["size", "div().w(px(13.0))"],
    ["size", "div().w(px(\n    13.0,\n))"],
    ["size", "div().w(rems(1.5))"],
    ["helper", "div().p_2()"],
    ["helper", "div().gap_x_0p5()"],
    ["helper", "div().text_sm()"],
    ["helper", "div().rounded_full()"],
    ["helper", "div().rounded_tl_md()"],
    ["helper", "div().border_2()"],
    ["helper", "div().border_1()"],
    ["helper", "div().border_b_1()"],
    ["shadow", "div().shadow_md()"],
    ["shadow", "let ring = BoxShadow {"],
    ["font", "div().font_weight(FontWeight::BOLD)"],
    ["font", 'div().font_family("JetBrains Mono")'],
    ["font", "div().line_height(relative(1.55))"],
    ["font", "const LINE_HEIGHT_BODY: f32 = 1.5;"],
    ["motion", "Animation::new(Duration::from_millis(150))"],
    ["motion", "x.with_easing(ease_in_out)"],
    ["motion", "Animation::new(metrics::DURATION_BASE)"],
  ])("%s is counted once: %s", (rule, src) => {
    expect(rules(src)).toEqual([rule]);
  });

  test.each([
    "div().bg(theme.colors().background)",
    "div().p(SPACE_4).rounded(radius_md()).text_size(font_size_sm())",
    "div().w(px(0.)).h(px(1.0)).mt(px(-1.))",
    "div().opacity(0.0).opacity(1.0)",
    "div().size_full().p_0().border_0().flex_1().w_1_2()",
    "fn hue(name: &str) -> Hsla {",
    "Animation::new(DURATION_FAST)",
    "// div().p_2()",
    "/* div().p_2()\n   .opacity(0.5) */",
    "div().w(px(13.0)) // design: allow the image's own width",
    "// design: allow the image's own width\ndiv().w(px(13.0))",
  ])("is not a gap: %s", (src) => {
    expect(rules(src)).toEqual([]);
  });

  test("an allow without a reason does not count", () => {
    expect(rules("div().w(px(13.0)) // design: allow")).toEqual(["size"]);
  });

  test("test modules are skipped and the code after them is not", () => {
    const src = [
      "#[cfg(test)]",
      "mod tests {",
      '    fn a() { let s = "}"; div().p_2(); }',
      "}",
      "#[cfg(test)]",
      "use foo::bar;",
      "div().p_3()",
    ].join("\n");
    expect(scanFile(VIEW, src)).toEqual([
      { file: VIEW, line: 7, rule: "helper", text: "div().p_3()" },
    ]);
  });

  test("a comment sign in a string hides nothing after it", () => {
    for (const s of ['"https://x.test"', '"image/*"', 'r#"a "/*" b"#', "'\"', '/', '*'"]) {
      expect(rules(`a(${s});\ndiv().p_2()`)).toEqual(["helper"]);
    }
    expect(codeLines('a("https://x.test") // b')[0]!.trimEnd()).toBe('a("https://x.test")');
  });

  test("nested block comments end where they should", () => {
    expect(rules("/* a /* b */ .p_2() */ div().p_3()")).toEqual(["helper"]);
  });

  test("a test-only field or statement skips only itself", () => {
    const src = [
      "struct A {",
      "    #[cfg(test)]",
      "    seen: Vec<(u8, u8)>,",
      "    #[cfg(test)] last: u8",
      "}",
      "fn a() { div().p_3() }",
    ].join("\n");
    expect(scanFile(VIEW, src).map((g) => g.line)).toEqual([6]);
  });

  test("a metrics constant is one gap, its value is not counted again", () => {
    const src =
      "pub const SPACE_4: Pixels = px(8.0);\npub const EASING_IN: [f32; 4] = [0., 0., 1., 1.];";
    const gaps = scanFile("crates/desktop/themes/src/metrics.rs", src);
    expect(gaps.map((g) => `${g.rule} ${g.text}`)).toEqual(["token SPACE_4", "token EASING_IN"]);
  });

  test("a model colour without a theme key is a gap", () => {
    const model = "pub struct ThemeColors {\n    pub text: Hsla,\n    pub scrim: Hsla,\n}";
    const json = 'pub fn color_entries() {\n    ("text", c.text),\n}\n';
    expect(unkeyed({ "model.rs": model }, json).map((g) => `${g.line} ${g.text}`)).toEqual([
      "3 ThemeColors.scrim",
    ]);
  });

  test("scope is the UI source without its tests", () => {
    expect(inScope(VIEW)).toBe(true);
    expect(inScope("apps/web/src/shell/files.rs")).toBe(true);
    expect(inScope("crates/desktop/calls/src/helper/window.rs")).toBe(true);
    expect(inScope("crates/desktop/components/tests/it.rs")).toBe(false);
    expect(inScope("crates/desktop/components/src/header_tests.rs")).toBe(false);
    expect(inScope("crates/core/domain/src/lib.rs")).toBe(false);
  });
});

describe("theme coverage ratchet", () => {
  const gap = (line: number): Gap => ({ file: VIEW, line, rule: "helper", text: ".p_2()" });
  const listed = (n: number) => new Map([[`${VIEW} helper`, n]]);

  test("holds at the listed count", () => {
    expect(problems([gap(1), gap(2)], listed(2))).toEqual([]);
  });

  test("a new fixed value fails and names its line", () => {
    const [p] = problems([gap(1), gap(2)], listed(1));
    expect(p).toContain("the ratchet allows 1");
    expect(p).toContain(`${VIEW}:2: .p_2()`);
  });

  test("a fix that is not recorded fails", () => {
    expect(problems([], listed(1))[0]).toContain("lint:theme-coverage -- --update");
  });

  test("--update lowers, never raises and never adds", () => {
    const now = new Map([
      ["a.rs size", 1],
      ["b.rs size", 5],
      ["c.rs size", 2],
    ]);
    const was = new Map([
      ["a.rs size", 3],
      ["b.rs size", 4],
      ["d.rs size", 1],
    ]);
    expect(formatList(lowered(now, was))).toBe("a.rs size 1\nb.rs size 4\n");
  });
});

describe("theme coverage of the repo", () => {
  const gaps = scanRepo();
  const text = () => readFileSync(join(import.meta.dir, "..", LIST), "utf8");

  test("no new value outside the theme, no stale entry", () => {
    expect(problems(gaps, parseList(text()))).toEqual([]);
  });

  test("the list is sorted and has nothing else in it", () => {
    expect(text()).toBe(formatList(parseList(text())));
  });

  test("the scan reads the app", () => {
    // A view (the skin tone swatches are content colours) and the metrics file.
    expect(count(gaps).get("crates/desktop/components/src/emoji_picker.rs colour")).toBeGreaterThan(0);
    expect(count(gaps).get("crates/desktop/themes/src/metrics.rs token")).toBeGreaterThan(0);
  });

  test("no view names a font family, so the code font setting applies", () => {
    const named = gaps.filter((g) => g.rule === "font" && g.text.includes("font_family("));
    expect(named.map((g) => `${g.file}:${g.line}`)).toEqual([]);
  });

  test("no view uses a fixed corner radius helper, so a theme's radii apply", () => {
    const fixed = gaps.filter(isFixedCorner);
    expect(fixed.map((g) => `${g.file}:${g.line}`)).toEqual([]);
  });

  test("every colour of the model has a theme key", () => {
    expect(gaps.filter((g) => g.rule === "unkeyed")).toEqual([]);
  });
});

// Shadows and rings have one home, so a theme file reaches every one of them.
test("only components::controls builds a shadow", () => {
  const home = "crates/desktop/components/src/controls.rs";
  const elsewhere = scanRepo().filter((g) => g.rule === "shadow" && g.file !== home);
  expect(elsewhere.map((g) => `${g.file}:${g.line}`)).toEqual([]);
});
