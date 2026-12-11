import { describe, expect, test } from "bun:test";
import {
  desktopReleasePr,
  desktopReleaseBranch,
  compareBase,
  toEntry,
} from "../src/lib/github";

describe("toEntry (GitHub API shape)", () => {
  test("an unnamed release falls back to its tag", () => {
    const e = toEntry({
      tag_name: "v0.1.0",
      name: "",
      body: "notes",
      html_url: "https://example.test/r/1",
      published_at: "2026-11-01T00:00:00Z",
    });
    expect(e?.title).toBe("v0.1.0");
    expect(e?.id).toBe("v0.1.0");
    expect(e?.date.toISOString()).toBe("2026-11-01T00:00:00.000Z");
  });

  test("a desktop-v release is listed by its version", () => {
    const e = toEntry({
      tag_name: "desktop-v0.0.8",
      name: "desktop: v0.0.8",
      body: "notes",
      published_at: "2031-01-01T00:00:00Z",
    });
    expect(e?.id).toBe("v0.0.8");
    expect(e?.title).toBe("v0.0.8");
    expect(toEntry({ tag_name: "desktop-v0.0.8", name: "" })?.title).toBe(
      "v0.0.8",
    );
  });

  test("drafts are dropped", () => {
    expect(
      toEntry({ tag_name: "v0.2.0", name: "x", draft: true }),
    ).toBeUndefined();
  });

  test("prereleases (the desktop betas) are dropped", () => {
    expect(
      toEntry({
        tag_name: "desktop-v0.0.9-beta.3",
        name: "desktop: v0.0.9-beta.3",
        prerelease: true,
      }),
    ).toBeUndefined();
  });

  test("the compare base skips a prerelease entry", () => {
    const stable = toEntry({
      tag_name: "desktop-v0.0.8",
      name: "desktop: v0.0.8",
    });
    expect(
      compareBase([
        {
          id: "v0.0.9-beta.3",
          tag: "desktop-v0.0.9-beta.3",
          prerelease: true,
        } as never,
        stable!,
      ]),
    ).toBe("desktop-v0.0.8");
  });

  test("plugin, SDK and index releases are dropped", () => {
    for (const tag_name of [
      "giphy-v0.2.0",
      "klipy-v0.1.1",
      "github-v0.1.0",
      "plugin-sdk-v0.1.0",
      "client-plugins-index",
      "client-plugin-giphy-v1.0.0",
    ]) {
      expect(toEntry({ tag_name, name: tag_name })).toBeUndefined();
    }
  });

  test("a fixture entry with a plugin id is dropped", () => {
    expect(
      toEntry({ id: "giphy-v0.2.0", title: "giphy 0.2.0", content: "x" }),
    ).toBeUndefined();
    expect(toEntry({ id: "v0.1.0", title: "Parla 0.1.0" })?.title).toBe(
      "Parla 0.1.0",
    );
  });
});

describe("unreleased sources", () => {
  const pending = { name: "autorelease: pending" };

  test("only the desktop Release PR is the unreleased source", () => {
    const plugin = {
      title: "chore(main): release client-plugin-giphy 1.1.0",
      body: "plugin notes",
      labels: [pending],
      head: {
        ref: "release-please--branches--main--components--client-plugin-giphy",
      },
    };
    const desktop = {
      title: "chore(main): release desktop 0.0.9",
      body: "desktop notes",
      labels: [pending],
      head: { ref: desktopReleaseBranch },
    };
    expect(desktopReleasePr([plugin])).toBeUndefined();
    expect(desktopReleasePr([plugin, desktop])).toBe(desktop);
  });

  test("a desktop PR without the pending label is ignored", () => {
    expect(
      desktopReleasePr([{ labels: [], head: { ref: desktopReleaseBranch } }]),
    ).toBeUndefined();
  });

  test("the compare base is the raw tag, the id stays the version", () => {
    const e = toEntry({ tag_name: "desktop-v0.0.8", name: "desktop: v0.0.8" });
    expect(e?.id).toBe("v0.0.8");
    expect(e?.tag).toBe("desktop-v0.0.8");
    expect(compareBase([e!])).toBe("desktop-v0.0.8");
    const old = toEntry({ tag_name: "v0.0.7", name: "v0.0.7" });
    expect(compareBase([old!])).toBe("v0.0.7");
    expect(compareBase([])).toBeUndefined();
  });
});
