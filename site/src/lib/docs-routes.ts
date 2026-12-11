import { localePath } from "@/i18n";
import { docsMoves } from "@/lib/docs-version-target";
import {
  docsVersions,
  getVersionSource,
  versionedDocsPath,
  type DocsVersion,
} from "@/lib/source";

/** A docs page of one version in one locale, with its `[...slug]` route param. */
export interface DocsEntry {
  version: DocsVersion;
  locale: string;
  page: ReturnType<ReturnType<typeof getVersionSource>["getPages"]>[number];
  /** Value of the `slug` param: version segment plus page slugs, `undefined` for `/docs/`. */
  slug: string | undefined;
  /** Same, for the `.md` routes, where the index page is `index`. */
  mdSlug: string;
}

/** Every docs page of every version in `locales`, for the static routes. */
export function docsEntries(locales: string[]): DocsEntry[] {
  return docsVersions.flatMap((version) =>
    locales.flatMap((locale) =>
      getVersionSource(version)
        .getPages(locale)
        .map((page) => {
          const parts = [
            ...(version.segment ? [version.segment] : []),
            ...page.slugs.map((s) => decodeURI(s)),
          ];
          return {
            version,
            locale,
            page,
            slug: parts.join("/") || undefined,
            mdSlug:
              page.slugs.length > 0
                ? parts.join("/")
                : [...parts, "index"].join("/"),
          };
        }),
    ),
  );
}

/** The old URL of a moved docs page, with the `[...slug]` param and its new URL. */
export interface DocsRedirect {
  locale: string;
  slug: string;
  /** Full site path of the page it moved to, ending in `/`. */
  href: string;
}

/**
 * One redirect per moved page (`content/docs-moves.json`), version and locale
 * where the old URL holds no page and the new one does.
 */
export function docsRedirects(locales: string[]): DocsRedirect[] {
  return docsVersions.flatMap((version) => {
    const src = getVersionSource(version);
    return locales.flatMap((locale) =>
      Object.entries(docsMoves).flatMap(([from, to]) => {
        const old = from.split("/");
        const next = to.split("/");
        if (src.getPage(old, locale) || !src.getPage(next, locale)) return [];
        return [
          {
            locale,
            slug: [...(version.segment ? [version.segment] : []), ...old].join(
              "/",
            ),
            href: localePath(locale, versionedDocsPath(version, next)),
          },
        ];
      }),
    );
  });
}
