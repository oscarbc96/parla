import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync } from "node:fs";
import { join, relative } from "node:path";
import { loader, type VirtualFile } from "fumadocs-core/source";
import { getLayoutTabs, isLayoutTabActive } from "fumadocs-ui/layouts/shared";
import config from "@/i18n/config.json";

// The site's i18n settings (`@/i18n` needs Astro's `import.meta.env`).
const locales = config.locales.map((l) => l.code);
const i18n = {
  languages: locales,
  defaultLanguage: config.defaultLocale,
  hideLocale: "default-locale" as const,
  parser: "dot" as const,
};

const root = join(import.meta.dir, "../content/docs");

function walk(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
    e.isDirectory() ? walk(join(dir, e.name)) : [join(dir, e.name)],
  );
}

/** The working docs through Fumadocs' own loader, as the site builds them. */
const docs = loader({
  baseUrl: "/docs",
  i18n,
  source: {
    files: walk(root).flatMap((file): VirtualFile[] => {
      const path = relative(root, file);
      if (path.endsWith(".json")) {
        return [
          {
            type: "meta",
            path,
            data: JSON.parse(readFileSync(file, "utf8")),
          },
        ];
      }
      if (!path.endsWith(".mdx")) return [];
      const title = /^title:\s*(.+)$/m.exec(readFileSync(file, "utf8"))?.[1];
      return [{ type: "page", path, data: { title: title ?? path } }];
    }),
  },
});

const sections = {
  en: ["Desktop", "Mobile", "Plugins", "Server", "Protocol"],
  es: ["Escritorio", "Móvil", "Complementos", "Servidor", "Protocolo"],
  ca: ["Escriptori", "Mòbil", "Connectors", "Servidor", "Protocol"],
} as Record<string, string[]>;

/** URL folder of each section, in switcher order; Desktop has none. */
const folders = ["", "mobile", "plugins", "server", "protocol"];

describe("docs section switcher", () => {
  test("covers every locale", () => {
    expect(Object.keys(sections).sort()).toEqual([...locales].sort());
  });

  for (const locale of locales) {
    const tabs = getLayoutTabs(docs.getPageTree(locale));
    const titles = sections[locale]!;
    const docsRoot = docs.getPage([], locale)!.url;

    test(`${locale}: Desktop, the default section, comes first and opens the docs root`, () => {
      expect(tabs.map((t) => t.title)).toEqual(titles);
      expect(tabs[0]!.url).toBe(docsRoot);
    });

    test(`${locale}: every page selects exactly its own section`, () => {
      for (const page of docs.getPages(locale)) {
        const at = folders.indexOf(page.slugs[0] ?? "");
        const expected = titles[at === -1 ? 0 : at];
        for (const pathname of [page.url, `${page.url}/`]) {
          const active = tabs.filter((t) => isLayoutTabActive(t, pathname));
          expect(
            active.map((t) => t.title),
            pathname,
          ).toEqual([expected]);
        }
      }
    });
  }

  test("Desktop pages keep their URLs (the folder group adds no segment)", () => {
    expect(docs.getPage([])?.url).toBe("/docs");
    expect(docs.getPage(["install"])?.url).toBe("/docs/install");
    expect(docs.getPage(["install"], "es")?.url).toBe("/es/docs/install");
  });

  test("the plugin page left Desktop for Plugins in every locale", () => {
    for (const locale of locales) {
      expect(docs.getPage(["github-previews"], locale)).toBeUndefined();
      expect(
        docs.getPage(["plugins", "github-previews"], locale),
      ).toBeDefined();
    }
  });
});
