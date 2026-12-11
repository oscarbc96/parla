/**
 * Docs versions: pure, no Astro imports, so the Astro config, the content
 * config, `src/lib`, scripts and tests can all import it.
 *
 * `content/docs` is the working docs ("next"). The docs have sections (the
 * folders of `content/docs/meta.json`: `(desktop)`, `mobile`, `plugins`,
 * `server`, `protocol`), and each section has its own version line.
 * `content/versions.json` lists them, newest first:
 *
 *     { "sections": { "desktop": ["0.2", "0.1"], "protocol": ["1"] } }
 *
 * and each line is snapshotted in `content/versions/<section>/<id>/`, which
 * holds the section's folder. A section with lines serves its newest line at
 * its usual URL (`/docs/...`, `/docs/server/...`), the working docs under
 * `next` and older lines under `v<id>`; the segment goes right after the
 * section prefix (`/docs/next/...` for Desktop, `/docs/server/next/...`).
 * A section without lines serves its working docs and has no switcher.
 */
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

/** Env var that points (relative to `site/`) at a fixture dir for tests. */
export const FIXTURE_ENV = "PARLA_DOCS_VERSIONS_FIXTURE";

/** Working docs, relative to `site/`. */
export const WORKING_DIR = "content/docs";
/** Where snapshots live, relative to `site/`. */
export const SNAPSHOT_DIR = "content/versions";
/** The version lists, relative to `site/`. */
export const VERSIONS_FILE = "content/versions.json";

/** A docs section, from the root `meta.json`. */
export interface DocsSection {
  /** `desktop`, `server`, ...: keys of `versions.json`. */
  id: string;
  /** Folder under `content/docs`: `(desktop)`, `server`, ... */
  folder: string;
  /** URL prefix after `/docs/`; `null` for Desktop, which has none. */
  prefix: string | null;
}

/** One version of one section: the working docs ("next") or a frozen line. */
export interface SectionVersion {
  /** Id of the section. */
  section: string;
  /** `"next"`, or the line id (`0.2`, `1`). */
  id: string;
  /** Shown name of a line: `0.2`, or `v1` for Protocol (`next` for the working docs). */
  label: string;
  /** URL segment after the section prefix; `null` = the section's default URL. */
  segment: string | null;
  /** Search index key `<section>-<segment>`; `null` for the default. */
  key: string | null;
  /** Fumadocs collection name. */
  collection: string;
  /** Content directory, relative to `site/`. */
  dir: string;
  /** The newest release line of its section. */
  latest: boolean;
  /** The working docs next to released lines. */
  unreleased: boolean;
}

export interface DocsVersions {
  sections: DocsSection[];
  /** Per section id: `[]` without lines, else `next` first, then the lines. */
  versions: Record<string, SectionVersion[]>;
}

/** Sections from the `pages` of the root `meta.json`: folders and `(group)`s. */
export function sectionsFromPages(pages: string[]): DocsSection[] {
  const out: DocsSection[] = [];
  for (const entry of pages) {
    const group = /^\(([a-z0-9-]+)\)$/.exec(entry);
    if (group) {
      out.push({ id: group[1]!, folder: entry, prefix: null });
    } else if (/^[a-z0-9-]+$/.test(entry)) {
      out.push({ id: entry, folder: entry, prefix: entry });
    }
  }
  return out;
}

/** Reads the sections of the working docs of the site at `root`. */
export function readSections(root: string = process.cwd()): DocsSection[] {
  const file = join(root, WORKING_DIR, "meta.json");
  let data: { pages?: unknown };
  try {
    data = JSON.parse(readFileSync(file, "utf8"));
  } catch (error) {
    throw new Error(
      `${file}: cannot read the docs sections (${(error as Error).message})`,
    );
  }
  if (!Array.isArray(data.pages)) {
    throw new Error(`${file}: expected "pages" to list the docs sections`);
  }
  return sectionsFromPages(data.pages.filter((p) => typeof p === "string"));
}

/** Valid line ids of a section: `X.Y`, or the integer protocol version. */
export function idPattern(section: string): RegExp {
  return section === "protocol"
    ? /^(0|[1-9]\d*)$/
    : /^(0|[1-9]\d*)\.(0|[1-9]\d*)$/;
}

/** Text shown for a line: `0.2`, `v1` for Protocol. */
export function lineLabel(section: string, id: string): string {
  return section === "protocol" ? `v${id}` : id;
}

/** Compares two line ids of one section numerically: negative when `a` is older. */
export function compareIds(a: string, b: string): number {
  const pa = a.split(".").map(Number);
  const pb = b.split(".").map(Number);
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    const d = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (d !== 0) return d;
  }
  return 0;
}

/** Collection name of a snapshot: `server_v0_1`, `protocol_v1`. */
export function snapshotCollection(section: string, id: string): string {
  return `${section.replaceAll("-", "_")}_v${id.replace(".", "_")}`;
}

/** Name of the Astro content collection that holds a collection's meta files. */
export function metaCollectionName(collection: string): string {
  return collection === "docs" ? "meta" : `${collection}_meta`;
}

/**
 * Validates `versions.json` data against the sections and returns the lines
 * of each section that has some. A missing file or the legacy `{ versions:
 * [] }` means no lines; a legacy list with lines is an error.
 */
export function resolveLines(
  data: unknown,
  sections: DocsSection[],
): Record<string, string[]> {
  if (data === undefined || data === null) return {};
  const object = data as { sections?: unknown; versions?: unknown };
  const legacy = Array.isArray(data)
    ? data
    : object.sections === undefined && Array.isArray(object.versions)
      ? object.versions
      : undefined;
  if (legacy) {
    if (legacy.length === 0) return {};
    throw new Error(
      `legacy docs version list with lines: expected { "sections": { "<section>": ["X.Y", ...] } }`,
    );
  }
  const lists = object.sections;
  if (typeof lists !== "object" || lists === null || Array.isArray(lists)) {
    throw new Error('expected { "sections": { "<section>": ["X.Y", ...] } }');
  }
  const out: Record<string, string[]> = {};
  for (const [section, ids] of Object.entries(lists)) {
    if (!sections.some((s) => s.id === section)) {
      throw new Error(
        `unknown docs section "${section}": expected one of ${sections.map((s) => s.id).join(", ")}`,
      );
    }
    if (!Array.isArray(ids)) {
      throw new Error(`docs section "${section}": expected a list of versions`);
    }
    const pattern = idPattern(section);
    const seen = new Set<string>();
    ids.forEach((id, i) => {
      if (typeof id !== "string" || !pattern.test(id)) {
        throw new Error(
          `invalid docs version ${JSON.stringify(id)} for section "${section}": expected ${
            section === "protocol"
              ? '"N" (for example "1")'
              : '"X.Y" (for example "0.2")'
          }`,
        );
      }
      if (seen.has(id)) {
        throw new Error(
          `duplicate docs version "${id}" in section "${section}"`,
        );
      }
      seen.add(id);
      if (i > 0 && compareIds(id, ids[i - 1] as string) >= 0) {
        throw new Error(
          `docs versions of section "${section}" must be sorted newest first: "${id}" comes after "${ids[i - 1]}"`,
        );
      }
    });
    if (ids.length > 0) out[section] = ids as string[];
  }
  return out;
}

/**
 * Resolves every version of every section. `lines` come from `resolveLines`;
 * `fixtureDir` (relative to `site/`) replaces the snapshot root.
 */
export function resolveVersions(
  sections: DocsSection[],
  lines: Record<string, string[]>,
  fixtureDir?: string,
): DocsVersions {
  const root = fixtureDir ? fixtureDir.replace(/\/+$/, "") : SNAPSHOT_DIR;
  const versions: Record<string, SectionVersion[]> = {};
  for (const { id: section } of sections) {
    const ids = lines[section] ?? [];
    if (ids.length === 0) {
      versions[section] = [];
      continue;
    }
    const next: SectionVersion = {
      section,
      id: "next",
      label: "next",
      segment: "next",
      key: `${section}-next`,
      collection: "docs",
      dir: WORKING_DIR,
      latest: false,
      unreleased: true,
    };
    versions[section] = [
      next,
      ...ids.map((id, i) => {
        const segment = i === 0 ? null : `v${id}`;
        return {
          section,
          id,
          label: lineLabel(section, id),
          segment,
          key: segment === null ? null : `${section}-${segment}`,
          collection: snapshotCollection(section, id),
          dir: `${root}/${section}/${id}`,
          latest: i === 0,
          unreleased: false,
        };
      }),
    ];
  }
  return { sections, versions };
}

/** Every content collection: the working docs, then each snapshot. */
export function allCollections(
  v: DocsVersions,
): { collection: string; dir: string }[] {
  return [
    { collection: "docs", dir: WORKING_DIR },
    ...Object.values(v.versions)
      .flat()
      .filter((x) => x.collection !== "docs")
      .map(({ collection, dir }) => ({ collection, dir })),
  ];
}

/**
 * Reads the sections and the version lists (from the fixture dir when the env
 * var is set) and resolves them. `root` is the `site/` directory.
 */
export function loadVersions(
  root: string = process.cwd(),
  env: Record<string, string | undefined> = process.env,
): DocsVersions {
  const fixture = env[FIXTURE_ENV] || undefined;
  const file = fixture
    ? join(root, fixture, "versions.json")
    : join(root, VERSIONS_FILE);
  const sections = readSections(root);
  let data: unknown;
  if (existsSync(file)) {
    try {
      data = JSON.parse(readFileSync(file, "utf8"));
    } catch (error) {
      throw new Error(`${file}: invalid JSON (${(error as Error).message})`);
    }
  }
  try {
    return resolveVersions(sections, resolveLines(data, sections), fixture);
  } catch (error) {
    throw new Error(`${file}: ${(error as Error).message}`);
  }
}

/** The section a docs page belongs to, from its slugs: a section prefix, else Desktop. */
export function sectionOf(
  slugs: string[],
  sections: DocsSection[],
): DocsSection {
  return (
    sections.find((s) => s.prefix !== null && s.prefix === slugs[0]) ??
    sections.find((s) => s.prefix === null) ??
    sections[0]!
  );
}

/**
 * URL parts after `/docs/` of a page of `section`, with the version segment
 * after the section prefix: `[seg, ...slugs]` for Desktop, `[prefix, seg,
 * ...rest]` for the others. No segment: the slugs.
 */
export function docsParts(
  slugs: string[],
  section: DocsSection,
  segment: string | null,
): string[] {
  if (segment === null) return slugs;
  return section.prefix === null
    ? [segment, ...slugs]
    : [slugs[0]!, segment, ...slugs.slice(1)];
}

/** Locale-free path of a docs page, ending in `/`. */
export function docsPath(
  slugs: string[],
  section: DocsSection,
  segment: string | null,
): string {
  const parts = docsParts(slugs, section, segment);
  return parts.length > 0 ? `/docs/${parts.join("/")}/` : "/docs/";
}

/** True for a URL segment of a version: `next`, `v<digit>...`. */
export function isVersionSegment(segment: string | undefined): boolean {
  return segment === "next" || (segment !== undefined && /^v\d/.test(segment));
}

/**
 * The slug of a page that a version segment would shadow: a Desktop
 * top-level slug or the second slug of another section that is `next` or
 * `v<digit>...`, else `undefined`.
 */
export function reservedSlug(
  slugs: string[],
  sections: DocsSection[],
): string | undefined {
  const section = sectionOf(slugs, sections);
  const slug = section.prefix === null ? slugs[0] : slugs[1];
  return slug !== undefined && isVersionSegment(slug) ? slug : undefined;
}
