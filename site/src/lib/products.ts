/**
 * The newest stable release of each product, for the changelog page. Reads the
 * same releases file as the changelog (`.releases.json`, written by the Pages
 * workflow), which carries every component's releases.
 */
import { readFile } from "node:fs/promises";
import { join } from "node:path";

export const products = ["desktop", "web", "server"] as const;
export type Product = (typeof products)[number];

export interface ProductRelease {
  product: Product;
  version: string;
  url: string;
  date: Date;
}

interface Raw {
  tag_name?: string | null;
  html_url?: string | null;
  published_at?: string | null;
  draft?: boolean;
  prerelease?: boolean;
}

/** Latest stable release per product, in `products` order; unreleased ones are left out. */
export function pickLatest(raw: Raw[]): ProductRelease[] {
  return products.flatMap((product) => {
    const releases = raw.flatMap((r) => {
      const prefix = `${product}-v`;
      if (r.draft || r.prerelease || !r.tag_name?.startsWith(prefix)) return [];
      if (!r.html_url || !r.published_at) return [];
      return [
        {
          product,
          version: `v${r.tag_name.slice(prefix.length)}`,
          url: r.html_url,
          date: new Date(r.published_at),
        },
      ];
    });
    releases.sort((a, b) => b.date.getTime() - a.date.getTime());
    return releases.slice(0, 1);
  });
}

export async function latestByProduct(): Promise<ProductRelease[]> {
  const file =
    process.env.PARLA_CHANGELOG_FIXTURE ??
    process.env.PARLA_RELEASES_FILE ??
    join(process.cwd(), ".releases.json");
  try {
    return pickLatest(
      (JSON.parse(await readFile(file, "utf8")) as Raw[]).flat(),
    );
  } catch {
    return [];
  }
}
