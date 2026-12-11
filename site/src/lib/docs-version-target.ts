/**
 * Where the docs version switcher sends a reader: pure, no Astro imports, so
 * tests can import it.
 */
import moves from "../../content/docs-moves.json" with { type: "json" };

/**
 * Pages that moved, old slug path to new slug path (`a/b`, no locale or
 * version). The switcher follows a move in both directions between versions;
 * old URLs get no redirect page.
 */
export const docsMoves: Record<string, string> = moves;

/**
 * Slugs of the page to open in a target version of the same section, from the
 * slugs of the page being read: the same page; else where it moved (either
 * way); else the section root, else the docs root. `exists` accepts only pages of that section
 * in the target version, so a move that leaves the section is not followed.
 * `sectionRoot` is `[]` for Desktop (its pages sit in the `(desktop)` group)
 * and `[section]` for the others.
 */
export function versionTargetSlugs(
  slugs: string[],
  exists: (slugs: string[]) => boolean,
  sectionRoot: string[],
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
  // The section root may not exist in an old line: fall back to the docs root.
  return exists(sectionRoot) || !exists([]) ? sectionRoot : [];
}
