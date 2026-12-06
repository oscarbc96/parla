import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";

// The loader (boot.js and the <noscript> note) cannot use the app's catalogs:
// it runs before the app. This keeps its languages in step with the app's.
const locales = [...readFileSync("i18n/locales.toml", "utf8").matchAll(/^code = "([^"]+)"/gm)].map(
  (m) => m[1],
);
const boot = readFileSync("apps/web/web/boot.js", "utf8");
const block = boot.slice(boot.indexOf("const text = {"), boot.indexOf("const lang ="));

test("boot.js has every locale of the app", () => {
  const codes = [...block.matchAll(/^ {2}([a-z]{2}): \{/gm)].map((m) => m[1]);
  expect(codes.sort()).toEqual([...locales].sort());
});

test("every locale of boot.js says the same things", () => {
  const keys = (code: string) => {
    const start = block.indexOf(`  ${code}: {`);
    const rest = block.slice(start + 1);
    const end = rest.search(/^ {2}[a-z]{2}: \{|^\};/m);
    return [...rest.slice(0, end < 0 ? undefined : end).matchAll(/^ {4}([a-z]+):/gm)]
      .map((m) => m[1])
      .sort();
  };
  const en = keys("en");
  expect(en.length).toBeGreaterThan(2);
  for (const code of locales) expect(keys(code)).toEqual(en);
});

test("the noscript note exists in every locale", () => {
  const html = readFileSync("apps/web/web/index.html", "utf8");
  const note = html.slice(html.indexOf("<noscript>"), html.indexOf("</noscript>"));
  for (const code of locales) expect(note).toContain(`lang="${code}"`);
});

test("the app catalogs of the web crate have every locale", () => {
  for (const code of locales) {
    expect(() => readFileSync(`apps/web/i18n/${code}.ftl`, "utf8")).not.toThrow();
  }
});
