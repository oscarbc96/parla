import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { inRepo } from "./lib";
import { OUTPUT, SWIFT_OUTPUT, argb, expectedFiles, numbers, resolveAlias, sizes, type Tokens } from "./mobile-tokens";

const tokens = JSON.parse(readFileSync(inRepo("docs/design/parla.tokens.json"), "utf8")) as Tokens;

describe("mobile tokens", () => {
  test("the committed Kotlin and Swift files match the generator", () => {
    for (const path of [OUTPUT, SWIFT_OUTPUT]) {
      expect(readFileSync(inRepo(path), "utf8")).toBe(expectedFiles(tokens).get(path)!);
    }
  });

  test("Swift and Kotlin share names", () => {
    const swift = expectedFiles(tokens).get(SWIFT_OUTPUT)!;
    const kt = expectedFiles(tokens).get(OUTPUT)!;
    for (const name of ["bgSurface", "textMuted", "signalSoft", "statusSuccessSoft"]) {
      expect(swift).toContain(`static let ${name}: Color = dynamic("${name}", `);
      expect(kt).toContain(`val ${name}: Color`);
    }
    for (const name of ["space6", "radiusLg", "radiusAvatar", "fontSizeMd"]) {
      expect(swift).toContain(`static let ${name}: CGFloat`);
      expect(kt).toContain(`val ${name} = `);
    }
    expect(swift).toContain("static let space6: CGFloat = 16");
    expect(swift).toContain("accessibilityContrast");
  });

  test("a picked theme overrides every colour by token name", () => {
    const files = expectedFiles(tokens);
    expect(files.get(SWIFT_OUTPUT)!).toContain("ThemeOverrides.value(name, dark: isDark)");
    expect(files.get(OUTPUT)!).toContain('bgApp = pick("bgApp", bgApp),');
  });

  test("an optional mobile group emits screen metrics, aliases resolved", () => {
    const withMobile = {
      ...tokens,
      mobile: {
        $type: "dimension",
        welcome: { "top-padding": { $value: "88px" }, gap: { $value: "{space.6}" } },
        card: { radius: { $value: "{radius.lg}" } },
        font: { body: { $value: "16px" } },
      },
    } as Tokens;
    const named = new Map(sizes(withMobile));
    expect(named.get("mobileWelcomeTopPadding")).toBe(88);
    expect(named.get("mobileWelcomeGap")).toBe(16);
    expect(named.get("mobileCardRadius")).toBe(new Map(sizes(tokens)).get("radiusLg")!);
    expect(expectedFiles(withMobile).get(OUTPUT)!).toContain("val mobileFontBody = 16.sp");
    expect(new Map(sizes(tokens)).has("mobileWelcomeGap")).toBe(Boolean(tokens.mobile));
  });

  test("mobile.android tokens reach only Kotlin and mobile.ios only Swift", () => {
    const scoped = {
      ...tokens,
      mobile: {
        $type: "dimension",
        shared: { $value: "10px" },
        android: { "only-droid": { $value: "11px" } },
        ios: { "only-apple": { $value: "12px" } },
      },
    } as Tokens;
    const files = expectedFiles(scoped);
    const kt = files.get(OUTPUT)!;
    const swift = files.get(SWIFT_OUTPUT)!;
    expect(kt).toContain("val mobileShared = 10.dp");
    expect(swift).toContain("static let mobileShared: CGFloat = 10");
    expect(kt).toContain("val mobileAndroidOnlyDroid = 11.dp");
    expect(swift).not.toContain("mobileAndroidOnlyDroid");
    expect(swift).toContain("static let mobileIosOnlyApple: CGFloat = 12");
    expect(kt).not.toContain("mobileIosOnlyApple");
  });

  test("an optional opacity group emits unitless numbers on both platforms", () => {
    const withOpacity = {
      ...tokens,
      opacity: { $type: "number", dimmed: { $value: 0.5 }, planned: { $value: "{opacity.dimmed}" } },
    } as Tokens;
    expect(numbers(withOpacity)).toEqual([
      ["opacityDimmed", 0.5],
      ["opacityPlanned", 0.5],
    ]);
    const files = expectedFiles(withOpacity);
    expect(files.get(SWIFT_OUTPUT)!).toContain("static let opacityDimmed: Double = 0.5");
    expect(files.get(OUTPUT)!).toContain("const val opacityDimmed = 0.5f");
  });

  test("aliases resolve through the colour primitives", () => {
    expect(resolveAlias(tokens, "{color.sand.50}")).toBe("#F8F7F5");
    expect(resolveAlias(tokens, "#1210276B")).toBe("#1210276B");
  });

  test("hex converts to ARGB", () => {
    expect(argb("#F8F7F5")).toBe("0xFFF8F7F5");
    expect(argb("#1210276B")).toBe("0x6B121027");
  });

  test("known values", () => {
    const kt = expectedFiles(tokens).get(OUTPUT)!;
    expect(kt).toContain("Run `mise run mobile:tokens`");
    expect(kt).toMatch(/val ParlaLight = ParlaColors\([\s\S]*?bgApp = Color\(0xFFF8F7F5\)/);
    expect(kt).toMatch(/val ParlaLight = ParlaColors\([\s\S]*?accentDefault = Color\(0xFF211E4C\)/);
    expect(kt).toContain("val ParlaHighContrastDark");
    expect(kt).toContain("statusSuccessSoft");
    expect(kt).toContain("val space6 = 16.dp");
    expect(kt).toContain("enum class ParlaAccent");
  });

  test("the Android resource backgrounds follow the tokens", () => {
    const light = readFileSync(inRepo("apps/android/app/src/main/res/values/colors.xml"), "utf8");
    const dark = readFileSync(inRepo("apps/android/app/src/main/res/values-night/colors.xml"), "utf8");
    expect(light).toContain(`>${resolveAlias(tokens, tokens.theme.light.bg.app.$value)}<`);
    expect(dark).toContain(`>${resolveAlias(tokens, tokens.theme.dark.bg.app.$value)}<`);
  });
});
