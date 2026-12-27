import { describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { nextDocsLinks } from "../src/lib/next-links";

/** A site with a released line of Plugins that lacks `notion-previews`. */
function site(): string {
  const root = mkdtempSync(join(tmpdir(), "parla-next-links-"));
  const files = [
    "content/docs/(desktop)/settings.mdx",
    "content/docs/plugins/index.mdx",
    "content/docs/plugins/install-and-manage.mdx",
    "content/docs/plugins/notion-previews.mdx",
    "content/versions/plugins/0.1/plugins/index.mdx",
    "content/versions/plugins/0.1/plugins/install-and-manage.mdx",
  ];
  for (const file of files) {
    mkdirSync(dirname(join(root, file)), { recursive: true });
    writeFileSync(join(root, file), "---\ntitle: t\n---\n");
  }
  writeFileSync(
    join(root, "content/docs/meta.json"),
    JSON.stringify({ pages: ["(desktop)", "plugins"] }),
  );
  writeFileSync(
    join(root, "content/versions.json"),
    JSON.stringify({ sections: { plugins: ["0.1"] } }),
  );
  return root;
}

describe("nextDocsLinks", () => {
  const root = site();
  const links = nextDocsLinks(root, {});
  const next = join(root, "content/docs/plugins/index.es.mdx");

  test("a page the released line lacks is linked in next, in every language", () => {
    for (const locale of ["", "/es", "/ca"]) {
      expect(links.url(`${locale}/docs/plugins/notion-previews/`, next)).toBe(
        `${locale}/docs/plugins/next/notion-previews/`,
      );
    }
    expect(links.url("/docs/plugins/notion-previews/#setup", next)).toBe(
      "/docs/plugins/next/notion-previews/#setup",
    );
  });

  test("other links stay as written", () => {
    for (const url of [
      // Released, already versioned, in no line, missing, or not the docs.
      "/docs/plugins/",
      "/docs/plugins/install-and-manage/",
      "/docs/plugins/next/notion-previews/",
      "/docs/settings/",
      "/docs/plugins/no-such-page/",
      "https://example.com/docs/plugins/notion-previews/",
      "#setup",
    ]) {
      expect(links.url(url, next)).toBe(url);
    }
  });

  test("only the working docs of a section with lines are rewritten", () => {
    const url = "/docs/plugins/notion-previews/";
    for (const file of [
      "content/versions/plugins/0.1/plugins/index.mdx",
      "content/docs/(desktop)/settings.mdx",
    ]) {
      expect(links.url(url, join(root, file))).toBe(url);
    }
  });

  test("a page outside the docs links such a page in next too", () => {
    for (const locale of ["", "/es", "/ca"]) {
      expect(links.link(`${locale}/docs/plugins/notion-previews/`)).toBe(
        `${locale}/docs/plugins/next/notion-previews/`,
      );
    }
    for (const url of ["/docs/plugins/", "/docs/settings/", "/downloads/"]) {
      expect(links.link(url)).toBe(url);
    }
  });

  test("Markdown outputs are rewritten too", () => {
    expect(
      links.markdown("[n](/docs/plugins/notion-previews/) [s](/docs/x/)", next),
    ).toBe("[n](/docs/plugins/next/notion-previews/) [s](/docs/x/)");
  });
});
