import { createElement, type ReactElement } from "react";
import { icons } from "lucide-react";

/**
 * Resolves the `icon` of a docs `meta.json` (a lucide icon name such as
 * `"Server"`) to its element. Unknown names give no icon, so the loader never
 * shows the raw name in the icon slot.
 */
export function docsIcon(name: string | undefined): ReactElement | undefined {
  if (!name || !Object.hasOwn(icons, name)) return undefined;
  return createElement(icons[name as keyof typeof icons]);
}
