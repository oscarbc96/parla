import { getCollection } from "astro:content";
import { llms, loader } from "fumadocs-core/source";
import {
  toFumadocsSource,
  type MetaEntry,
  type PageEntry,
} from "@fumadocs/astro/source";
import { defaultLocale, i18n, localePath } from "@/i18n";
import { docsIcon } from "@/lib/docs-icon";
import { stripLegacyBase } from "@/lib/legacy-base-links";
import { nextDocsLinks } from "@/lib/next-links";
import {
  allCollections,
  docsParts,
  docsPath,
  loadVersions,
  metaCollectionName,
  reservedSlug,
  sectionOf,
  type DocsSection,
  type SectionVersion,
} from "@/lib/docs-versions";

export type { DocsSection, SectionVersion };
export { docsPath };

const docsVersions = loadVersions();
const nextLinks = nextDocsLinks(process.cwd());

/** The docs sections, in sidebar order. */
export const sections: DocsSection[] = docsVersions.sections;

/** True when any section has frozen lines, so switchers and search tags apply. */
export const hasVersions = Object.values(docsVersions.versions).some(
  (list) => list.length > 0,
);

/** A section from its id. */
export function getSection(id: string): DocsSection {
  return sections.find((s) => s.id === id)!;
}

/** The section a docs page belongs to. */
export function pageSection(slugs: string[]): DocsSection {
  return sectionOf(slugs, sections);
}

/**
 * The versions of a section, `next` first then its lines newest first; empty
 * when it has no lines (no switcher).
 */
export function sectionVersions(section: DocsSection): SectionVersion[] {
  return docsVersions.versions[section.id] ?? [];
}

/** The version a section serves at its usual URLs, `undefined` without lines. */
export function defaultSectionVersion(
  section: DocsSection,
): SectionVersion | undefined {
  return sectionVersions(section).find((v) => v.segment === null);
}

/** A docs page entry; the collection schema makes `title` required. */
type DocsPageEntry = PageEntry & { data: { title: string } };

interface Entries {
  pages: DocsPageEntry[];
  metas: MetaEntry[];
}

function createSource(
  { pages, metas }: Entries,
  /** The section whose page URLs carry a version segment, and that segment. */
  rewrite?: { section: DocsSection; segment: string },
) {
  return loader({
    source: toFumadocsSource(pages, metas),
    baseUrl: localePath(defaultLocale, "/docs"),
    i18n,
    icon: docsIcon,
    url: (slugs, locale) => {
      const section = sectionOf(slugs, sections);
      const segment =
        rewrite && rewrite.section.id === section.id ? rewrite.segment : null;
      return (
        localePath(
          locale ?? i18n.defaultLanguage,
          docsPath(slugs, section, segment),
        ).replace(/\/$/, "") || "/"
      );
    },
  });
}

type DocsSource = ReturnType<typeof createSource>;

/**
 * A set of docs pages served together: the default view (every section at its
 * default version) or one section at one non-default version, with the other
 * sections at their defaults so its sidebar links to them.
 */
export interface DocsView {
  /** `default`, or the search index key `<section>-<segment>`. */
  key: string;
  /** The section at a non-default version; `null` for the default view. */
  section: DocsSection | null;
  version: SectionVersion | null;
  source: DocsSource;
  entries: Entries;
}

const entriesByCollection = new Map<string, Entries>(
  await Promise.all(
    allCollections(docsVersions).map(async ({ collection }) => {
      // Collections are built at runtime, so Astro cannot type them; they are
      // page and meta entries by construction (content.config.ts).
      const pages = (await getCollection(
        collection as never,
      )) as unknown as DocsPageEntry[];
      const metas = (await getCollection(
        metaCollectionName(collection) as never,
      )) as unknown as MetaEntry[];
      return [collection, { pages, metas }] as const;
    }),
  ),
);

const inFolder = (id: string, section: DocsSection) =>
  id.startsWith(`${section.folder}/`);
const inAnySection = (id: string) => sections.some((s) => inFolder(id, s));

/** The entries of one section at one version (`undefined`: its working docs). */
function sectionEntries(
  section: DocsSection,
  version: SectionVersion | undefined,
): Entries {
  const all = entriesByCollection.get(version?.collection ?? "docs")!;
  return {
    pages: all.pages.filter((e) => inFolder(e.id, section)),
    metas: all.metas.filter((e) => inFolder(e.id, section)),
  };
}

/** Entries outside every section folder (the root meta), always from the working docs. */
const rootEntries: Entries = (() => {
  const all = entriesByCollection.get("docs")!;
  return {
    pages: all.pages.filter((e) => !inAnySection(e.id)),
    metas: all.metas.filter((e) => !inAnySection(e.id)),
  };
})();

function buildView(
  section: DocsSection | null,
  version: SectionVersion | null,
): DocsView {
  const parts = [
    rootEntries,
    ...sections.map((s) =>
      section && version && s.id === section.id
        ? sectionEntries(s, version)
        : sectionEntries(s, defaultSectionVersion(s)),
    ),
  ];
  const entries: Entries = {
    pages: parts.flatMap((p) => p.pages),
    metas: parts.flatMap((p) => p.metas),
  };
  return {
    key: version?.key ?? "default",
    section,
    version,
    source: createSource(
      entries,
      section && version?.segment
        ? { section, segment: version.segment }
        : undefined,
    ),
    entries,
  };
}

/** Every section at its default version, served at the usual `/docs/` URLs. */
export const defaultView: DocsView = buildView(null, null);

/** One view per non-default version of a section with lines. */
export const extraViews: DocsView[] = sections.flatMap((section) =>
  sectionVersions(section)
    .filter((v) => v.segment !== null)
    .map((v) => buildView(section, v)),
);

/** The default view and every non-default one. */
export const docsViews: DocsView[] = [defaultView, ...extraViews];

/** The view that serves a version of a section (the default view for its default). */
export function viewFor(version: SectionVersion | undefined): DocsView {
  if (!version || version.segment === null) return defaultView;
  return extraViews.find((v) => v.key === version.key)!;
}

/**
 * The version of its section a page is at in a view: the view's version for
 * pages of its section, else the section's default (`undefined` when the
 * section has no lines).
 */
export function pageVersion(
  slugs: string[],
  view: DocsView,
): { section: DocsSection; version: SectionVersion | undefined } {
  const section = pageSection(slugs);
  const version =
    view.section?.id === section.id
      ? (view.version ?? undefined)
      : defaultSectionVersion(section);
  return { section, version };
}

/** Locale-free path (ending in `/`) of a page as served in `view`. */
export function viewPagePath(slugs: string[], view: DocsView): string {
  const { section, version } = pageVersion(slugs, view);
  return docsPath(slugs, section, version?.segment ?? null);
}

/** Localised title of a section, from its meta file in `view`. */
export function sectionTitle(
  view: DocsView,
  section: DocsSection,
  locale: string,
): string {
  const metas = view.entries.metas;
  const pick = (name: string) =>
    metas.find((m) => m.id === `${section.folder}/${name}`)?.data.title;
  return pick(`meta.${locale}.json`) ?? pick("meta.json") ?? section.id;
}

// `next` and `v<digit>...` are URL segments of the versions, not page slugs.
for (const view of docsViews) {
  for (const page of view.source.getPages(defaultLocale)) {
    const reserved = reservedSlug(page.slugs, sections);
    if (reserved !== undefined) {
      throw new Error(
        `docs page "${page.path}" has the reserved slug "${reserved}" ` +
          `("next" and "v<digit>..." are docs version URL segments)`,
      );
    }
  }
}

/**
 * Source of the default view (served at `/docs/`). Search, `llms*.txt`, the
 * sitemap and Open Graph images cover only this view.
 */
export const source = defaultView.source;

/** URL of the Markdown form of a docs page, served next to its HTML page. */
export function getPageMarkdownUrl(
  page: { slugs: string[]; locale?: string },
  view: DocsView = defaultView,
) {
  const { section, version } = pageVersion(page.slugs, view);
  const parts = docsParts(page.slugs, section, version?.segment ?? null);
  const segments = page.slugs.length > 0 ? [...parts] : [...parts, "index"];
  segments[segments.length - 1] += ".md";
  return localePath(
    page.locale ?? defaultLocale,
    `/docs/${segments.join("/")}`,
  );
}

function createLlms(view: DocsView) {
  const src = view.source;
  return llms(src, {
    renderUrl: (item, { lang }) => {
      const page = src.getNodePage(item, lang);
      return page ? getPageMarkdownUrl(page, view) : item.url;
    },
    renderPage: async (page) => {
      let text = stripLegacyBase(await page.data.getText("processed"));
      if (page.absolutePath) {
        text = nextLinks.markdown(text, page.absolutePath);
      }
      return `# ${page.data.title} (${page.url})

${page.data.description ? `${page.data.description}\n\n` : ""}${text}`;
    },
  });
}

const llmsByView = new Map(docsViews.map((v) => [v.key, createLlms(v)]));

/** `llms.txt` helpers of one view. */
export function getDocsLlms(view: DocsView) {
  return llmsByView.get(view.key)!;
}

/** `llms.txt` helpers of the default view. */
export const docsLlms = getDocsLlms(defaultView);
