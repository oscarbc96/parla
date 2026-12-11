/**
 * Where the docs version switcher sends a reader: pure, no Astro imports, so
 * tests can import it.
 */
import moves from "../../content/docs-moves.json" with { type: "json" };

/**
 * Pages that moved, old slug path to new slug path (`a/b`, no locale or
 * version). Each old URL redirects to the new one wherever no page holds it,
 * and the switcher follows a move in both directions between versions.
 */
export const docsMoves: Record<string, string> = moves;

/**
 * Slugs of the page to open in a target version, from the slugs of the page
 * being read: the same page; else where it moved (either way); else its
 * section root (`server`, `protocol`, ...); else the version root. Desktop
 * pages sit in the `(desktop)` group, so their section root is the root.
 */
export function versionTargetSlugs(
  slugs: string[],
  exists: (slugs: string[]) => boolean,
  moved: Record<string, string> = docsMoves,
): string[] {
  if (exists(slugs)) return slugs;
  const path = slugs.join("/");
  const candidates = [
    moved[path],
    ...Object.entries(moved)
      .filter(([, to]) => to === path)
      .map(([from]) => from),
  ];
  for (const candidate of candidates) {
    if (candidate === undefined) continue;
    const target = candidate.split("/");
    if (exists(target)) return target;
  }
  if (slugs.length > 1 && exists([slugs[0]!])) return [slugs[0]!];
  return [];
}
