import { beforeAll, describe, expect, test } from "bun:test";
import { buildSite } from "./build";

const out = "dist-tests/versions";

beforeAll(async () => {
  await buildSite(out, {
    PARLA_CHANGELOG_FIXTURE: "tests/fixtures/no-releases.json",
    PARLA_STARS_FIXTURE: "none",
    PARLA_DOCS_VERSIONS_FIXTURE: "tests/fixtures/versions",
  });
}, 240_000);

const read = (file: string) => Bun.file(`${out}/${file}`).text();
const exists = (file: string) => Bun.file(`${out}/${file}`).exists();

/** The version switcher markup of a page (its links, with the no-JS list). */
function switcher(html: string): string | undefined {
  return html.match(/<nav[^>]*parla-version-switcher[\s\S]*?<\/nav>/)?.[0];
}

/** The hrefs of the version switcher, in order, without the locale prefix noise. */
function switcherHrefs(html: string): string[] {
  const nav = switcher(html);
  if (!nav) return [];
  // The popover list is only rendered once open; the no-JS list always is.
  const noscript = nav.match(/<noscript>[\s\S]*?<\/noscript>/)?.[0] ?? nav;
  return [...noscript.matchAll(/href="([^"]+)"/g)].map((m) => m[1]!);
}

const prefixes = ["", "es/", "ca/"];
const base = "/parla";

describe("each section serves its newest line at its usual URL", () => {
  test("Desktop /docs/ is its newest line, Server and Protocol theirs", async () => {
    const html = await read("docs/index.html");
    expect(html).toContain("version zero point two landing page");
    expect(html).toContain(
      '<link rel="canonical" href="https://oscarbc96.github.io/parla/docs/"',
    );
    expect(await read("docs/server/index.html")).toContain(
      "server version zero point one root",
    );
    expect(await read("docs/protocol/index.html")).toContain(
      "protocol version one root",
    );
    expect(await read("docs/protocol/versions/index.html")).toContain(
      "protocol version one versions",
    );
  });

  test("a page only the working docs have is not at the usual URL", async () => {
    expect(await exists("docs/server/backup/index.html")).toBe(false);
    expect(await exists("docs/protocol/realtime/index.html")).toBe(false);
  });

  test("sections without lines are served from the working docs, as before", async () => {
    expect(await exists("docs/mobile/ios/index.html")).toBe(true);
    expect(await exists("docs/plugins/github-previews/index.html")).toBe(true);
    expect(await exists("docs/next/mobile/ios/index.html")).toBe(false);
    expect(await exists("docs/mobile/next/ios/index.html")).toBe(false);
    expect(await exists("docs/plugins/next/index.html")).toBe(false);
  });
});

describe("non-default versions live under their section", () => {
  test("Desktop: /docs/next/ and /docs/v<X.Y>/", async () => {
    expect(await read("docs/next/install/index.html")).toContain(
      "<title>Install | Parla</title>",
    );
    expect(await exists("docs/next/index.html")).toBe(true);
    expect(await read("docs/v0.1/index.html")).toContain(
      "version zero point one landing page",
    );
    expect(await read("docs/v0.1/old-only/index.html")).toContain(
      "only in version zero point one",
    );
    expect(await exists("docs/v0.1/install/index.html")).toBe(false);
  });

  test("other sections: /docs/<section>/next/...", async () => {
    expect(await exists("docs/server/next/index.html")).toBe(true);
    expect(await exists("docs/server/next/backup/index.html")).toBe(true);
    expect(await exists("docs/protocol/next/index.html")).toBe(true);
    expect(await exists("docs/protocol/next/realtime/index.html")).toBe(true);
  });

  test("a version holds only its own section's pages", async () => {
    expect(await exists("docs/next/server/index.html")).toBe(false);
    expect(await exists("docs/next/protocol/index.html")).toBe(false);
    expect(await exists("docs/next/plugins/index.html")).toBe(false);
    expect(await exists("docs/server/next/keymap/index.html")).toBe(false);
    expect(await exists("docs/protocol/next/server/index.html")).toBe(false);
    // The newest line is the default: no second copy under its segment.
    expect(await exists("docs/server/v0.1/index.html")).toBe(false);
    expect(await exists("docs/protocol/v1/index.html")).toBe(false);
    expect(await exists("docs/v0.2/index.html")).toBe(false);
  });

  test("a translated old line renders in that language", async () => {
    const html = await read("es/docs/v0.1/index.html");
    expect(html).toContain('<html lang="es"');
    expect(html).toContain("cero punto uno");
  });

  test("a locale missing from a snapshot falls back to English", async () => {
    const html = await read("ca/docs/v0.1/index.html");
    expect(html).toContain('<html lang="ca"');
    expect(html).toContain("version zero point one landing page");
    expect(await exists("ca/docs/v0.1/old-only/index.html")).toBe(true);
  });

  test("non-default pages are noindex without a canonical, defaults are indexed", async () => {
    for (const file of [
      "docs/next/index.html",
      "docs/v0.1/index.html",
      "es/docs/v0.1/index.html",
      "ca/docs/next/install/index.html",
      "docs/server/next/backup/index.html",
      "es/docs/protocol/next/realtime/index.html",
    ]) {
      const html = await read(file);
      expect(html).toContain('<meta name="robots" content="noindex"');
      expect(html).not.toContain('rel="canonical"');
    }
    for (const file of [
      "docs/index.html",
      "docs/server/index.html",
      "docs/protocol/index.html",
    ]) {
      expect(await read(file)).not.toContain("noindex");
    }
  });

  test("the sitemap lists only the default pages", async () => {
    const xml = await read("sitemap.xml");
    expect(xml).toContain("/parla/docs/");
    expect(xml).toContain("/parla/docs/server/");
    expect(xml).toContain("/parla/docs/protocol/versions/");
    expect(xml).not.toContain("/docs/next/");
    expect(xml).not.toContain("/docs/v0.1/");
    expect(xml).not.toContain("/docs/server/next/");
    expect(xml).not.toContain("/docs/protocol/next/");
    expect(xml).not.toContain("/docs/server/backup/");
  });
});

describe("the version switcher lists only its section's versions", () => {
  test("Desktop: next, 0.2, 0.1, in every locale", async () => {
    for (const p of prefixes) {
      const html = await read(`${p}docs/install/index.html`);
      expect(html).toContain("parla-version-switcher");
      expect(switcherHrefs(html)).toEqual([
        `${base}/${p}docs/next/install/`,
        `${base}/${p}docs/install/`,
        `${base}/${p}docs/v0.1/`,
      ]);
      expect(html).toContain(
        `href="${base}/${p}docs/install/" aria-current="page"`,
      );
    }
    const en = await read("docs/install/index.html");
    expect(en).toContain("Unreleased");
    expect(en).toContain("latest");
  });

  test("Server: next and its one line, nothing of Desktop or Protocol", async () => {
    for (const p of prefixes) {
      const html = await read(`${p}docs/server/index.html`);
      expect(switcherHrefs(html)).toEqual([
        `${base}/${p}docs/server/next/`,
        `${base}/${p}docs/server/`,
      ]);
    }
  });

  test("Protocol keeps its versions with its own selector", async () => {
    for (const p of prefixes) {
      const html = await read(`${p}docs/protocol/versions/index.html`);
      expect(switcherHrefs(html)).toEqual([
        `${base}/${p}docs/protocol/next/versions/`,
        `${base}/${p}docs/protocol/versions/`,
      ]);
      expect(html).toContain(
        `href="${base}/${p}docs/protocol/versions/" aria-current="page"`,
      );
    }
    // The protocol line is named v<id>.
    const en = await read("docs/protocol/versions/index.html");
    expect(switcher(en)).toContain("v1");
  });

  test("Mobile and Plugins pages have no selector", async () => {
    for (const p of prefixes) {
      for (const file of [
        "docs/mobile/ios",
        "docs/mobile",
        "docs/plugins",
        "docs/plugins/github-previews",
      ]) {
        const html = await read(`${p}${file}/index.html`);
        expect(html).not.toContain("parla-version-switcher");
        expect(html).not.toContain("These docs are for");
        expect(html).not.toContain("unreleased");
      }
    }
  });

  test("a frozen snapshot of one section does not change the other sections", async () => {
    // Server's 0.1 snapshot is not part of Desktop or Protocol pages.
    for (const file of ["docs/install", "docs/protocol/versions"]) {
      const html = await read(`${file}/index.html`);
      expect(html).not.toContain("server version zero point one");
    }
    // Desktop pages link Server and Protocol to their defaults only.
    const desktopNext = await read("docs/next/install/index.html");
    // The sidebar tree travels as island props: a JSON string inside JSON, so
    // its quotes are backslash-escaped.
    expect(desktopNext).toContain(`\\&quot;${base}/docs/server\\&quot;`);
    expect(desktopNext).not.toContain("/docs/server/next/");
    expect(desktopNext).not.toContain("/docs/protocol/next/");
    // A frozen Server page links the other sections to their defaults.
    const serverNext = await read("docs/server/next/backup/index.html");
    expect(serverNext).toContain(`\\&quot;${base}/docs/protocol\\&quot;`);
    expect(serverNext).not.toContain("/docs/next/");
    expect(serverNext).not.toContain("/docs/protocol/next/");
  });
});

describe("landing rules stay within the section", () => {
  test("the same page, or the section root when the target lacks it", async () => {
    for (const p of prefixes) {
      // Desktop: install exists in next and 0.2, not in 0.1.
      expect(
        switcherHrefs(await read(`${p}docs/next/install/index.html`)),
      ).toEqual([
        `${base}/${p}docs/next/install/`,
        `${base}/${p}docs/install/`,
        `${base}/${p}docs/v0.1/`,
      ]);
      // Desktop old-only exists only in 0.1: the others open their root.
      expect(
        switcherHrefs(await read(`${p}docs/v0.1/old-only/index.html`)),
      ).toEqual([
        `${base}/${p}docs/next/`,
        `${base}/${p}docs/`,
        `${base}/${p}docs/v0.1/old-only/`,
      ]);
      // Server: backup is only in next; its line opens the Server root.
      expect(
        switcherHrefs(await read(`${p}docs/server/next/backup/index.html`)),
      ).toEqual([
        `${base}/${p}docs/server/next/backup/`,
        `${base}/${p}docs/server/`,
      ]);
      // Protocol: realtime is only in next.
      expect(
        switcherHrefs(await read(`${p}docs/protocol/next/realtime/index.html`)),
      ).toEqual([
        `${base}/${p}docs/protocol/next/realtime/`,
        `${base}/${p}docs/protocol/`,
      ]);
    }
  });

  test("a moved page lands on the Desktop root: the move leaves the section", async () => {
    for (const p of prefixes) {
      // 0.2 has github-previews in Desktop; the working docs moved it to Plugins.
      const old = await read(`${p}docs/github-previews/index.html`);
      expect(switcherHrefs(old)).toEqual([
        `${base}/${p}docs/next/`,
        `${base}/${p}docs/github-previews/`,
        `${base}/${p}docs/v0.1/`,
      ]);
      // The Plugins page has no selector and lives at its new URL.
      expect(await exists(`${p}docs/plugins/github-previews/index.html`)).toBe(
        true,
      );
    }
  });

  test("a moved page's old URL has no redirect page", async () => {
    for (const p of prefixes) {
      expect(await exists(`${p}docs/next/github-previews/index.html`)).toBe(
        false,
      );
      // 0.2 still has the page at the old URL: a real page.
      expect(await read(`${p}docs/github-previews/index.html`)).toContain(
        "version zero point two github previews",
      );
    }
  });
});

describe("Markdown routes", () => {
  test("every served page has one", async () => {
    expect(await read("docs/install.md")).toContain(
      "version zero point two install",
    );
    expect(await exists("docs/index.md")).toBe(true);
    expect(await exists("docs/next/install.md")).toBe(true);
    expect(await exists("docs/next/index.md")).toBe(true);
    expect(await read("docs/v0.1/old-only.md")).toContain(
      "only in version zero point one",
    );
    expect(await exists("es/docs/v0.1/index.md")).toBe(true);
    expect(await read("docs/server.md")).toContain(
      "server version zero point one root",
    );
    expect(await exists("docs/server/next/backup.md")).toBe(true);
    expect(await exists("docs/server/next.md")).toBe(true);
    expect(await exists("docs/protocol/next/realtime.md")).toBe(true);
    expect(await exists("ca/docs/protocol/next/realtime.md")).toBe(true);
    expect(await exists("docs/server/backup.md")).toBe(false);
  });
});

describe("banners name the section", () => {
  test("the working docs of each section, in every locale", async () => {
    const cases: [string, string[]][] = [
      [
        "docs/next/index.html",
        [
          "These docs describe unreleased Desktop changes.",
          "Esta documentación describe cambios de Escritorio sin publicar.",
          "Aquesta documentació descriu canvis sense publicar (Escriptori).",
        ],
      ],
      [
        "docs/server/next/index.html",
        [
          "These docs describe unreleased Server changes.",
          "Esta documentación describe cambios de Servidor sin publicar.",
          "Aquesta documentació descriu canvis sense publicar (Servidor).",
        ],
      ],
      [
        "docs/protocol/next/realtime/index.html",
        [
          "These docs describe unreleased Protocol changes.",
          "Esta documentación describe cambios de Protocolo sin publicar.",
          "Aquesta documentació descriu canvis sense publicar (Protocol).",
        ],
      ],
    ];
    for (const [file, texts] of cases) {
      for (const [i, p] of prefixes.entries()) {
        expect(await read(`${p}${file}`)).toContain(texts[i]!);
      }
    }
  });

  test("an old Desktop line names Desktop and its version", async () => {
    const en = await read("docs/v0.1/index.html");
    expect(en).toContain("These docs are for Desktop 0.1.");
    expect(en).toContain(`href="${base}/docs/"`);
    expect(await read("es/docs/v0.1/index.html")).toContain(
      "Esta documentación es de Escritorio 0.1.",
    );
    expect(await read("ca/docs/v0.1/index.html")).toContain(
      "Aquesta documentació és per a la versió 0.1 (Escriptori).",
    );
  });

  test("the banner links to the section's default, by the landing rules", async () => {
    expect(await read("docs/server/next/backup/index.html")).toContain(
      `href="${base}/docs/server/"`,
    );
    const old = await read("docs/v0.1/old-only/index.html");
    expect(old).toContain(`href="${base}/docs/"`);
  });

  test("default pages have no banner", async () => {
    for (const file of [
      "docs/index.html",
      "docs/server/index.html",
      "docs/protocol/index.html",
      "docs/install/index.html",
    ]) {
      const html = await read(file);
      expect(html).not.toContain("These docs are for");
      expect(html).not.toContain("unreleased");
    }
  });
});

describe("llms.txt, search and links", () => {
  test("llms.txt and llms-full.txt cover only the default pages", async () => {
    for (const file of ["llms.txt", "llms-full.txt"]) {
      const llms = await read(file);
      expect(llms).toContain("Install 0.2");
      expect(llms).toContain("Server 0.1");
      expect(llms).not.toContain("/docs/next/");
      expect(llms).not.toContain("/docs/v0.1/");
      expect(llms).not.toContain("/docs/server/next/");
      expect(llms).not.toContain("/docs/protocol/next/");
    }
  });

  test("search has one index per non-default composite, keyed section-segment", async () => {
    const def = await read("api/search.json");
    expect(def).toContain("/parla/docs/install");
    expect(def).toContain("/parla/docs/server");
    expect(def).not.toContain("old-only");
    expect(def).not.toContain("/docs/next/");
    expect(def).not.toContain("/docs/server/next");
    expect(def).not.toContain("/docs/protocol/next");
    expect(def).not.toContain("/docs/server/backup");

    const desktopNext = await read("api/search/desktop-next.json");
    expect(desktopNext).toContain("/parla/docs/next/install");
    // The other sections keep their default pages and URLs.
    expect(desktopNext).toContain("/parla/docs/server");
    expect(desktopNext).not.toContain("/docs/server/next");
    expect(desktopNext).not.toContain("old-only");
    expect(desktopNext).not.toContain('"/parla/docs/install"');

    const desktopOld = await read("api/search/desktop-v0.1.json");
    expect(desktopOld).toContain("/parla/docs/v0.1/old-only");
    expect(desktopOld).not.toContain("/parla/docs/install");
    expect(desktopOld).not.toContain("/docs/next/");

    const serverNext = await read("api/search/server-next.json");
    expect(serverNext).toContain("/parla/docs/server/next/backup");
    expect(serverNext).toContain("/parla/docs/install");
    expect(serverNext).not.toContain("/parla/docs/server/backup");
    expect(serverNext).not.toContain("/docs/next/");

    const protocolNext = await read("api/search/protocol-next.json");
    expect(protocolNext).toContain("/parla/docs/protocol/next/realtime");
    expect(protocolNext).toContain("/parla/docs/install");

    // The default lines have no index of their own.
    for (const key of ["desktop-v0.2", "server-v0.1", "protocol-v1"]) {
      expect(await exists(`api/search/${key}.json`)).toBe(false);
    }
    for (const old of ["next", "v0.1"]) {
      expect(await exists(`api/search/${old}.json`)).toBe(false);
    }
  });

  test("the search dialog gets the labels per key and the section prefixes", async () => {
    const html = await read("docs/v0.1/index.html");
    expect(html).toContain("Searching {version}");
    expect(html).toContain("Unreleased");
    for (const key of [
      "desktop-next",
      "desktop-v0.1",
      "server-next",
      "protocol-next",
    ]) {
      expect(html).toContain(key);
    }
    expect(await read("es/docs/v0.1/index.html")).toContain(
      "Buscando en {version}",
    );
    expect(await read("ca/docs/server/next/index.html")).toContain(
      "Cercant a {version}",
    );
    // Pages of a section without lines carry them too: the dialog is per page.
    expect(await read("docs/mobile/ios/index.html")).not.toContain(
      "These docs are for",
    );
  });

  test("the GitHub link points at the working docs or the section snapshot", async () => {
    const blob = "https://github.com/oscarbc96/parla/blob/main";
    expect(await read("docs/next/install/index.html")).toContain(
      `${blob}/site/content/docs/(desktop)/install.mdx`,
    );
    expect(await read("docs/install/index.html")).toContain(
      `${blob}/site/content/versions/desktop/0.2/(desktop)/install.mdx`,
    );
    expect(await read("docs/v0.1/old-only/index.html")).toContain(
      `${blob}/site/content/versions/desktop/0.1/(desktop)/old-only.mdx`,
    );
    expect(await read("docs/server/index.html")).toContain(
      `${blob}/site/content/versions/server/0.1/server/index.mdx`,
    );
    expect(await read("docs/server/next/backup/index.html")).toContain(
      `${blob}/site/content/docs/server/backup.mdx`,
    );
    expect(await read("docs/protocol/index.html")).toContain(
      `${blob}/site/content/versions/protocol/1/protocol/index.mdx`,
    );
    expect(await read("docs/mobile/ios/index.html")).toContain(
      `${blob}/site/content/docs/mobile/ios.mdx`,
    );
  });
});

describe("plain build without versions", () => {
  // Its own build with an empty version list: the repository's may have lines.
  const plain = "dist-tests/plain";
  beforeAll(async () => {
    await buildSite(plain, {
      PARLA_CHANGELOG_FIXTURE: "tests/fixtures/no-releases.json",
      PARLA_STARS_FIXTURE: "none",
      PARLA_DOCS_VERSIONS_FIXTURE: "tests/fixtures/no-versions",
    });
  }, 300_000);

  test("the moved plugin page's old URL has no redirect page", async () => {
    for (const p of ["", "es/", "ca/"]) {
      expect(
        await Bun.file(`${plain}/${p}docs/github-previews/index.html`).exists(),
      ).toBe(false);
    }
  });

  test("has no switcher, banner or /docs/next/", async () => {
    const html = await Bun.file(`${plain}/docs/install/index.html`).text();
    expect(html).not.toContain("parla-version-switcher");
    expect(html).not.toContain("Searching {version}");
    expect(html).not.toContain("These docs describe unreleased");
    expect(html).not.toContain('content="noindex"');
    expect(await Bun.file(`${plain}/docs/next/index.html`).exists()).toBe(
      false,
    );
    expect(
      await Bun.file(`${plain}/docs/server/next/index.html`).exists(),
    ).toBe(false);
  });
});
