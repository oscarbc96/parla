/**
 * The site used to live under `/parla/`. Frozen docs snapshots
 * (`content/versions`) still link there and are never edited, so their links
 * are rewritten to the root while the site builds: in the rendered pages by
 * the mdast plugin, and in the Markdown outputs, which keep the source links,
 * by `stripLegacyBase`.
 */
import type { MdastPluginDefinition } from "satteri";

export const legacyBaseLinks: MdastPluginDefinition = {
  name: "parla-legacy-base-links",
  link(node, ctx) {
    if (node.url.startsWith("/parla/")) {
      ctx.setField(node, "url", node.url.slice("/parla".length));
    }
  },
};

/** Rewrites the old-base link targets of a Markdown document. */
export function stripLegacyBase(markdown: string): string {
  return markdown.replaceAll("](/parla/", "](/");
}
