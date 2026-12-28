import { describe, expect, test } from "bun:test";
import { searchSegment } from "../src/lib/docs-search-scope";

describe("searchSegment", () => {
  const base = "";
  const prefixes = ["mobile", "plugins", "server", "protocol"];

  test.each([
    ["/docs/next/install/", "desktop-next"],
    ["/docs/next", "desktop-next"],
    ["/es/docs/v0.1/old-only/", "desktop-v0.1"],
    ["/ca/docs/v0.10/", "desktop-v0.10"],
    ["/docs/v12.3/a/b/", "desktop-v12.3"],
    ["/docs/next/", "desktop-next"],
    ["/docs/server/next/", "server-next"],
    ["/es/docs/server/v0.1/backup/", "server-v0.1"],
    ["/ca/docs/protocol/v1/realtime/", "protocol-v1"],
    ["/docs/plugins/next/github-previews/", "plugins-next"],
  ])("%s -> %s", (pathname, expected) => {
    expect(searchSegment(pathname, base, prefixes)).toBe(expected);
  });

  test.each([
    "/",
    "/downloads/",
    "/changelog/",
    "/docs/",
    "/docs/install/",
    "/es/docs/install/",
    "/docs/nextish/",
    "/docs/vision/",
    "/docs/install/next/",
    "/es/",
    "/docs/server/",
    "/docs/server/backup/",
    "/docs/protocol/versions/",
    "/docs/server/nextish/",
    // A Desktop page under a folder named like a segment is not a version.
    "/docs/guides/next/",
  ])("%s -> default", (pathname) => {
    expect(searchSegment(pathname, base, prefixes)).toBeNull();
  });

  test("without section prefixes only Desktop keys are found", () => {
    expect(searchSegment("/docs/next/", base)).toBe("desktop-next");
    expect(searchSegment("/docs/server/next/", base)).toBeNull();
  });
});
