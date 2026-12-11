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
    expect(
      versionTargetSlugs(["server", "backup"], target, ["server"], moves),
    ).toEqual(["server", "backup"]);
    expect(versionTargetSlugs([], target, [], moves)).toEqual([]);
  });

  test("a moved page lands on its place in the target version, both ways", () => {
    // A move inside one section (here Desktop: `exists` only accepts its
    // pages, which the caller guarantees).
    const mv = { "old-name": "guides/new-name" };
    const old = has("", "old-name");
    const current = has("", "guides", "guides/new-name");
    expect(versionTargetSlugs(["guides", "new-name"], old, [], mv)).toEqual([
      "old-name",
    ]);
    expect(versionTargetSlugs(["old-name"], current, [], mv)).toEqual([
      "guides",
      "new-name",
    ]);
  });

  test("a move into another section is not followed", () => {
    // github-previews moved from Desktop to Plugins: the Desktop version only
    // sees Desktop pages, so the move target does not exist there.
    const desktop = has("", "install");
    expect(versionTargetSlugs(["github-previews"], desktop, [], moves)).toEqual(
      [],
    );
    const plugins = has("plugins", "plugins/other");
    expect(
      versionTargetSlugs(
        ["plugins", "github-previews"],
        plugins,
        ["plugins"],
        moves,
      ),
    ).toEqual(["plugins"]);
  });

  test("a missing section root falls back to the docs root when it exists", () => {
    expect(versionTargetSlugs(["x", "y"], has(""), ["x"], moves)).toEqual([]);
    expect(versionTargetSlugs(["x", "y"], has("z"), ["x"], moves)).toEqual([
      "x",
    ]);
  });

  test("a page missing from the target version lands on its section root", () => {
    const target = has("", "server", "protocol");
    expect(
      versionTargetSlugs(["server", "backup"], target, ["server"], moves),
    ).toEqual(["server"]);
    expect(
      versionTargetSlugs(
        ["protocol", "conformance"],
        target,
        ["protocol"],
        moves,
      ),
    ).toEqual(["protocol"]);
  });

  test("the section root of Desktop is the docs root", () => {
    const target = has("", "install");
    expect(versionTargetSlugs(["keymap"], target, [], moves)).toEqual([]);
    expect(versionTargetSlugs(["only-here"], target, [], moves)).toEqual([]);
  });

  test("never leaves the section: the fallback is the given section root", () => {
    // `exists` accepts only the section's slugs, so a page of another
    // section is never a target.
    const server = (slugs: string[]) =>
      slugs[0] === "server" && slugs.join("/") === "server";
    expect(
      versionTargetSlugs(["server", "backup"], server, ["server"], moves),
    ).toEqual(["server"]);
    expect(versionTargetSlugs(["install"], server, ["server"], moves)).toEqual([
      "server",
    ]);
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
