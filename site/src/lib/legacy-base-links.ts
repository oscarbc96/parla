/**
 * The site used to live under `/parla/`. Frozen docs snapshots
 * (`content/versions`) still link there and are never edited, so their links
 * are rewritten to the root while the site builds.
 */
import { defineMdastPlugin } from "satteri";

export const legacyBaseLinks = defineMdastPlugin({
  name: "parla-legacy-base-links",
  link(node, ctx) {
    if (node.url.startsWith("/parla/")) {
      ctx.setField(node, "url", node.url.slice("/parla".length));
    }
  },
});
