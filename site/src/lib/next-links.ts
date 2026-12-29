/**
 * The working docs link to each other with the usual URLs (`/docs/...`), which
 * serve the newest released line. A page that line does not have yet exists
 * only under `next`, so inside `next` a link to it goes there: in the rendered
 * pages by the mdast plugin, and in the Markdown outputs by `markdown`. The
 * marketing pages use `link`, so their cards reach such a page too.
 */
import { existsSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";
import type { MdastPluginDefinition } from "satteri";
import {
  docsPath,
  isVersionSegment,
  loadVersions,
  sectionOf,
  WORKING_DIR,
  type DocsSection,
} from "./docs-versions.ts";

/** `/docs/...` links, with an optional locale and `?query` or `#fragment`. */
const DOCS_LINK = /^(\/(?!docs\/)[A-Za-z-]+)?\/docs\/([^?#]*)(.*)$/;

export function nextDocsLinks(
  root: string,
  env: Record<string, string | undefined> = process.env,
) {
  const { sections, versions } = loadVersions(root, env);
  const released = (section: DocsSection) =>
    versions[section.id]?.find((v) => v.latest);
  const has = (dir: string, section: DocsSection, slugs: string[]) => {
    const rest = section.prefix === null ? slugs : slugs.slice(1);
    const base = join(root, dir, section.folder, ...rest);
    return existsSync(`${base}.mdx`) || existsSync(join(base, "index.mdx"));
  };
  /** True for a working page served under `next` (its section has lines). */
  const inNext = (file: string) => {
    const path = relative(join(root, WORKING_DIR), file).split(sep);
    if (path[0] === "..") return false;
    const section = sections.find((s) => s.folder === path[0]);
    return section !== undefined && released(section) !== undefined;
  };

  /** The target of a site link from outside the released docs. */
  function link(target: string): string {
    const match = DOCS_LINK.exec(target);
    if (!match) return target;
    const [, locale = "", path = "", suffix = ""] = match;
    const slugs = path.split("/").filter(Boolean);
    const section = sectionOf(slugs, sections);
    const line = released(section);
    if (!line) return target;
    if (isVersionSegment(slugs[section.prefix === null ? 0 : 1])) return target;
    if (has(line.dir, section, slugs) || !has(WORKING_DIR, section, slugs)) {
      return target;
    }
    return `${locale}${docsPath(slugs, section, "next")}${suffix}`;
  }

  /** The target of a link written in `file`. */
  const url = (target: string, file: string) =>
    inNext(file) ? link(target) : target;

  const plugin: MdastPluginDefinition = {
    name: "parla-next-docs-links",
    link(node, ctx) {
      if (!ctx.fileURL) return;
      const next = url(node.url, fileURLToPath(ctx.fileURL));
      if (next !== node.url) ctx.setField(node, "url", next);
    },
  };

  return {
    url,
    link,
    plugin,
    /** Rewrites the link targets of the Markdown of `file`. */
    markdown: (markdown: string, file: string) =>
      markdown.replace(
        /\]\((\/[^)\s]*)\)/g,
        (_, target: string) => `](${url(target, file)})`,
      ),
  };
}
