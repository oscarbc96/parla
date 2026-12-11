import { describe, expect, test } from "bun:test";
import { searchSegment } from "../src/lib/docs-search-scope";

describe("searchSegment", () => {
  const base = "/parla";
  const prefixes = ["mobile", "plugins", "server", "protocol"];

  test.each([
    ["/parla/docs/next/install/", "desktop-next"],
    ["/parla/docs/next", "desktop-next"],
    ["/parla/es/docs/v0.1/old-only/", "desktop-v0.1"],
    ["/parla/ca/docs/v0.10/", "desktop-v0.10"],
    ["/parla/docs/v12.3/a/b/", "desktop-v12.3"],
    ["/docs/next/", "desktop-next"],
    ["/parla/docs/server/next/", "server-next"],
    ["/parla/es/docs/server/v0.1/backup/", "server-v0.1"],
    ["/parla/ca/docs/protocol/v1/realtime/", "protocol-v1"],
    ["/parla/docs/plugins/next/github-previews/", "plugins-next"],
  ])("%s -> %s", (pathname, expected) => {
    expect(searchSegment(pathname, base, prefixes)).toBe(expected);
  });

  test.each([
    "/parla/",
    "/parla/downloads/",
    "/parla/changelog/",
    "/parla/docs/",
    "/parla/docs/install/",
    "/parla/es/docs/install/",
    "/parla/docs/nextish/",
    "/parla/docs/vision/",
    "/parla/docs/install/next/",
    "/parla/es/",
    "/parla/docs/server/",
    "/parla/docs/server/backup/",
    "/parla/docs/protocol/versions/",
    "/parla/docs/server/nextish/",
    // A Desktop page under a folder named like a segment is not a version.
    "/parla/docs/guides/next/",
  ])("%s -> default", (pathname) => {
    expect(searchSegment(pathname, base, prefixes)).toBeNull();
  });

  test("without section prefixes only Desktop keys are found", () => {
    expect(searchSegment("/parla/docs/next/", base)).toBe("desktop-next");
    expect(searchSegment("/parla/docs/server/next/", base)).toBeNull();
  });
});
