import { describe, expect, test } from "bun:test";
import {
  clientReleasePr,
  clientReleaseBranch,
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

  test("a client-v release is listed by its version", () => {
    const e = toEntry({
      tag_name: "client-v0.0.8",
      name: "client: v0.0.8",
      body: "notes",
      published_at: "2031-01-01T00:00:00Z",
    });
    expect(e?.id).toBe("v0.0.8");
    expect(e?.title).toBe("v0.0.8");
    expect(toEntry({ tag_name: "client-v0.0.8", name: "" })?.title).toBe(
      "v0.0.8",
    );
  });

  test("drafts are dropped", () => {
    expect(
      toEntry({ tag_name: "v0.2.0", name: "x", draft: true }),
    ).toBeUndefined();
  });

  test("prerelease flag is kept", () => {
    expect(
      toEntry({ tag_name: "v0.2.0-rc.1", prerelease: true })?.prerelease,
    ).toBe(true);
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

  test("only the client Release PR is the unreleased source", () => {
    const plugin = {
      title: "chore(main): release client-plugin-giphy 1.1.0",
      body: "plugin notes",
      labels: [pending],
      head: { ref: `${clientReleaseBranch}-plugin-giphy` },
    };
    const client = {
      title: "chore(main): release client 0.0.9",
      body: "client notes",
      labels: [pending],
      head: { ref: clientReleaseBranch },
    };
    expect(clientReleasePr([plugin])).toBeUndefined();
    expect(clientReleasePr([plugin, client])).toBe(client);
  });

  test("a client PR without the pending label is ignored", () => {
    expect(
      clientReleasePr([{ labels: [], head: { ref: clientReleaseBranch } }]),
    ).toBeUndefined();
  });

  test("the compare base is the raw tag, the id stays the version", () => {
    const e = toEntry({ tag_name: "client-v0.0.8", name: "client: v0.0.8" });
    expect(e?.id).toBe("v0.0.8");
    expect(e?.tag).toBe("client-v0.0.8");
    expect(compareBase([e!])).toBe("client-v0.0.8");
    const old = toEntry({ tag_name: "v0.0.7", name: "v0.0.7" });
    expect(compareBase([old!])).toBe("v0.0.7");
    expect(compareBase([])).toBeUndefined();
  });
});
