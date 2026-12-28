import { expect, test } from "bun:test";
import { pickLatest } from "../src/lib/products";

const release = (tag_name: string, day: number, extra = {}) => ({
  tag_name,
  html_url: `https://example.org/${tag_name}`,
  published_at: `2031-01-0${day}T00:00:00Z`,
  ...extra,
});

test("picks the newest stable release of each product", () => {
  const latest = pickLatest([
    release("desktop-v0.0.2", 2),
    release("desktop-v0.0.3-beta.1", 5, { prerelease: true }),
    release("desktop-v0.0.1", 1),
    release("server-v0.0.4", 3),
    release("server-v0.0.5", 4, { draft: true }),
    release("client-plugin-x-v1.0.0", 6),
  ]);
  expect(latest.map((r) => [r.product, r.version])).toEqual([
    ["desktop", "v0.0.2"],
    ["server", "v0.0.4"],
  ]);
});
