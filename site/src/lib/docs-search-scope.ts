/**
 * Which docs search index the dialog covers, from the page pathname. Pure,
 * no Astro imports, so the client bundle and the tests can both use it.
 */

/** Locale codes that prefix a path (`/es/docs/...`), besides the default. */
const LOCALE = /^[a-z]{2,3}(?:-[A-Za-z0-9]+)?$/;

/** Section id of the section without a URL prefix (the `(desktop)` group). */
const UNPREFIXED = "desktop";

const isSegment = (part: string | undefined): part is string =>
  part === "next" || (part !== undefined && /^v\d/.test(part));

/**
 * The search index key of a docs page, `<section>-<segment>` (`desktop-next`,
 * `server-v0.1`), or `null` for pages served at their default URL and pages
 * outside the docs. `base` is the site base path without a trailing slash
 * (empty at the root); `prefixes` are the URL prefixes of the sections other than
 * Desktop (`server`, `protocol`, ...).
 */
export function searchSegment(
  pathname: string,
  base = "",
  prefixes: string[] = [],
): string | null {
  const rest =
    base && pathname.startsWith(base) ? pathname.slice(base.length) : pathname;
  const parts = rest.split("/").filter(Boolean);
  if (parts[0] !== "docs" && parts[0] !== undefined && LOCALE.test(parts[0])) {
    parts.shift();
  }
  if (parts[0] !== "docs") return null;
  const first = parts[1];
  if (isSegment(first)) return `${UNPREFIXED}-${first}`;
  if (first !== undefined && prefixes.includes(first) && isSegment(parts[2])) {
    return `${first}-${parts[2]}`;
  }
  return null;
}
