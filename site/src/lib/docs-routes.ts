import { docsParts } from "@/lib/docs-versions";
import { docsViews, pageSection, type DocsView } from "@/lib/source";

/** A docs page of one view in one locale, with its `[...slug]` route param. */
export interface DocsEntry {
  view: DocsView;
  locale: string;
  page: ReturnType<DocsView["source"]["getPages"]>[number];
  /** Value of the `slug` param: the URL parts after `/docs/`, `undefined` for `/docs/`. */
  slug: string | undefined;
  /** Same, for the `.md` routes, where the index page is `index`. */
  mdSlug: string;
}

/**
 * Every docs page to serve in `locales`, for the static routes: all pages of
 * the default view, and only the pages of the section at that version for
 * each non-default one.
 */
export function docsEntries(locales: string[]): DocsEntry[] {
  return docsViews.flatMap((view) =>
    locales.flatMap((locale) =>
      view.source
        .getPages(locale)
        .filter(
          (page) =>
            view.section === null ||
            pageSection(page.slugs).id === view.section.id,
        )
        .map((page) => {
          const parts = docsParts(
            page.slugs.map((s) => decodeURI(s)),
            pageSection(page.slugs),
            view.version?.segment ?? null,
          );
          return {
            view,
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
