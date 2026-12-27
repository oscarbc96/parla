/** The marketing pages, the header and the provider-neutral home (PAR-257). Needs a build. */
import { describe, expect, test } from "bun:test";
import { ca } from "../src/i18n/ca";
import { ca as caPages } from "../src/i18n/marketing/ca";
import { en } from "../src/i18n/en";
import { en as enPages } from "../src/i18n/marketing/en";
import { es } from "../src/i18n/es";
import { es as esPages } from "../src/i18n/marketing/es";
import {
  marketingKeys,
  marketingLinks,
  marketingSlugs,
} from "../src/lib/marketing";

const locales = [
  { code: "en", dir: "dist", ui: en, pages: enPages },
  { code: "es", dir: "dist/es", ui: es, pages: esPages },
  { code: "ca", dir: "dist/ca", ui: ca, pages: caPages },
];

const read = (file: string) => Bun.file(file).text();

describe("marketing pages", () => {
  test("every card has a link slot in every locale", () => {
    for (const { pages } of locales)
      for (const key of marketingKeys)
        expect(pages[key].sections.map((s) => s.items.length)).toEqual(
          marketingLinks[key].map((section) => section.length),
        );
  });

  test("each page builds in every locale", async () => {
    for (const { code, dir } of locales)
      for (const key of marketingKeys) {
        const html = await read(`${dir}/${marketingSlugs[key]}/index.html`);
        expect(html).toContain(`<html lang="${code}"`);
      }
  });

  test("header and mobile menu link the pages", async () => {
    for (const { code, dir } of locales) {
      const html = await read(`${dir}/index.html`);
      const prefix = code === "en" ? "" : `/${code}`;
      for (const slug of Object.values(marketingSlugs))
        expect(html.split(`href="${prefix}/${slug}/"`).length).toBeGreaterThan(
          2,
        );
      expect(html).toContain('id="providers"');
    }
  });

  test("home does not say the project runs no server at all", async () => {
    const html = await read("dist/index.html");
    expect(html).not.toContain("No server in between");
    expect(html).toContain("Parla Server");
  });

  test("downloads say what exists for phones, server and web", async () => {
    for (const { dir } of locales) {
      const html = await read(`${dir}/downloads/index.html`);
      for (const id of ["mobile", "server-web"])
        expect(html).toContain(`id="${id}"`);
      expect(html).toContain("releases?q=server-v");
      expect(html).toContain("releases?q=web-v");
    }
  });

  // No Android or iOS pre-release exists (PAR-398). Drop this when one does.
  test("downloads and update docs offer no mobile beta", async () => {
    for (const { code, ui } of locales) {
      for (const text of [ui.downloads.betaText, ui.downloads.betaOthersText])
        expect(text).not.toMatch(/android|\bios\b/i);
      const suffix = code === "en" ? "" : `.${code}`;
      const doc = await read(`content/docs/(desktop)/updates${suffix}.mdx`);
      expect(doc).not.toMatch(/\.apk|testflight|android-v|ios-v/i);
    }
  });

  for (const { code, ui } of locales) {
    test(`${code}: the downloads mobile note offers no beta track`, () => {
      expect(ui.downloads.betaMobileText).not.toMatch(
        /testflight|\bplay\b|\.apk/i,
      );
    });

    test(`${code}: the other-components betas name no mobile app`, async () => {
      const suffix = code === "en" ? "" : `.${code}`;
      const doc = await read(`content/docs/(desktop)/updates${suffix}.mdx`);
      const intro = doc.match(/\n### Bet[ae]s [^\n]*\n\n([\s\S]*?)\n\n/)?.[1];
      expect(intro).toBeDefined();
      expect(intro).not.toMatch(/android|\bios\b/i);
    });
  }
});
