import { describe, expect, test } from "bun:test";
import { docsMoves, versionTargetSlugs } from "@/lib/docs-version-target";

/** A version that has exactly these pages (slug paths, "" is the root). */
const has = (...paths: string[]) => {
  const set = new Set(paths);
  return (slugs: string[]) => set.has(slugs.join("/"));
};

const moves = { "github-previews": "plugins/github-previews" };

describe("versionTargetSlugs", () => {
  test("the same page when the target version has it", () => {
    const target = has("", "install", "server", "server/backup");
    expect(versionTargetSlugs(["server", "backup"], target, moves)).toEqual([
      "server",
      "backup",
    ]);
    expect(versionTargetSlugs([], target, moves)).toEqual([]);
  });

  test("a moved page lands on its place in the target version, both ways", () => {
    const old = has("", "github-previews");
    const current = has("", "plugins", "plugins/github-previews");
    expect(
      versionTargetSlugs(["plugins", "github-previews"], old, moves),
    ).toEqual(["github-previews"]);
    expect(versionTargetSlugs(["github-previews"], current, moves)).toEqual([
      "plugins",
      "github-previews",
    ]);
  });

  test("a page missing from the target version lands on its section root", () => {
    const target = has("", "server", "protocol");
    expect(versionTargetSlugs(["server", "backup"], target, moves)).toEqual([
      "server",
    ]);
    expect(
      versionTargetSlugs(["protocol", "conformance"], target, moves),
    ).toEqual(["protocol"]);
  });

  test("otherwise the version root", () => {
    const target = has("", "install");
    expect(versionTargetSlugs(["mobile", "ios"], target, moves)).toEqual([]);
    expect(versionTargetSlugs(["only-here"], target, moves)).toEqual([]);
    // A Desktop page sits in the (desktop) group: its section root is the docs root.
    expect(versionTargetSlugs(["keymap"], target, moves)).toEqual([]);
  });
});

describe("docsMoves", () => {
  test("lists the plugin page that left Desktop", () => {
    expect(docsMoves["github-previews"]).toBe("plugins/github-previews");
  });

  test("never maps a page onto itself or onto another moved page", () => {
    for (const [from, to] of Object.entries(docsMoves)) {
      expect(to).not.toBe(from);
      expect(Object.hasOwn(docsMoves, to)).toBe(false);
    }
  });
});
