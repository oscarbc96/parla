import { describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  FIXTURE_ENV,
  docsPath,
  idPattern,
  lineLabel,
  loadVersions,
  metaCollectionName,
  reservedSlug,
  resolveLines,
  resolveVersions,
  sectionOf,
  sectionsFromPages,
  snapshotCollection,
} from "../src/lib/docs-versions";

const sections = sectionsFromPages([
  "(desktop)",
  "mobile",
  "plugins",
  "server",
  "protocol",
]);

describe("sectionsFromPages", () => {
  test("the (desktop) group has no URL prefix, folders prefix their pages", () => {
    expect(sections.map((s) => [s.id, s.folder, s.prefix])).toEqual([
      ["desktop", "(desktop)", null],
      ["mobile", "mobile", "mobile"],
      ["plugins", "plugins", "plugins"],
      ["server", "server", "server"],
      ["protocol", "protocol", "protocol"],
    ]);
  });
});

describe("ids", () => {
  test("X.Y for every section but protocol, which has the integer version", () => {
    expect(idPattern("server").test("0.1")).toBe(true);
    expect(idPattern("server").test("1")).toBe(false);
    expect(idPattern("protocol").test("1")).toBe(true);
    expect(idPattern("protocol").test("1.2")).toBe(false);
    expect(lineLabel("server", "0.1")).toBe("0.1");
    expect(lineLabel("protocol", "1")).toBe("v1");
  });

  test("snapshot collection names are valid identifiers", () => {
    expect(snapshotCollection("server", "0.10")).toBe("server_v0_10");
    expect(snapshotCollection("protocol", "1")).toBe("protocol_v1");
    expect(metaCollectionName("protocol_v1")).toBe("protocol_v1_meta");
    expect(metaCollectionName("docs")).toBe("meta");
  });
});

describe("resolveLines", () => {
  test("a missing or legacy empty list means no lines", () => {
    expect(resolveLines(undefined, sections)).toEqual({});
    expect(resolveLines({ versions: [] }, sections)).toEqual({});
    expect(resolveLines([], sections)).toEqual({});
    expect(resolveLines({ sections: {} }, sections)).toEqual({});
  });

  test("a legacy list with lines is a clear error", () => {
    expect(() => resolveLines({ versions: ["0.1"] }, sections)).toThrow(
      /legacy/,
    );
    expect(() => resolveLines(["0.1"], sections)).toThrow(/legacy/);
  });

  test("reads the lines of each section", () => {
    expect(
      resolveLines(
        { sections: { desktop: ["0.2", "0.1"], protocol: ["1"], server: [] } },
        sections,
      ),
    ).toEqual({ desktop: ["0.2", "0.1"], protocol: ["1"] });
  });

  test("an unknown section is an error", () => {
    expect(() =>
      resolveLines({ sections: { nope: ["0.1"] } }, sections),
    ).toThrow(/unknown docs section "nope"/);
  });

  test("rejects malformed ids per section", () => {
    for (const bad of ["1", "1.2.3", "v1.2", "next", "a.b", ""]) {
      expect(() =>
        resolveLines({ sections: { server: [bad] } }, sections),
      ).toThrow(/invalid docs version/);
    }
    expect(() =>
      resolveLines({ sections: { protocol: ["0.1"] } }, sections),
    ).toThrow(/invalid docs version/);
  });

  test("rejects duplicates and wrong order per section", () => {
    expect(() =>
      resolveLines({ sections: { server: ["0.2", "0.2"] } }, sections),
    ).toThrow(/duplicate/);
    expect(() =>
      resolveLines({ sections: { server: ["0.1", "0.2"] } }, sections),
    ).toThrow(/newest first/);
    expect(() =>
      resolveLines({ sections: { server: ["0.2", "0.10"] } }, sections),
    ).toThrow(/newest first/);
    expect(() =>
      resolveLines({ sections: { protocol: ["1", "2"] } }, sections),
    ).toThrow(/newest first/);
    // The same id in two sections is fine.
    expect(
      resolveLines(
        { sections: { server: ["0.1"], desktop: ["0.1"] } },
        sections,
      ),
    ).toEqual({ server: ["0.1"], desktop: ["0.1"] });
  });
});

describe("resolveVersions", () => {
  test("a section without lines has no versions", () => {
    const v = resolveVersions(sections, {});
    for (const s of sections) expect(v.versions[s.id]).toEqual([]);
  });

  test("with lines: next, newest at the default URL, older under v<id>", () => {
    const v = resolveVersions(sections, { desktop: ["0.10", "0.2", "0.1"] });
    const list = v.versions.desktop!;
    expect(list.map((x) => [x.id, x.segment, x.key])).toEqual([
      ["next", "next", "desktop-next"],
      ["0.10", null, null],
      ["0.2", "v0.2", "desktop-v0.2"],
      ["0.1", "v0.1", "desktop-v0.1"],
    ]);
    expect(list[0]).toMatchObject({
      collection: "docs",
      dir: "content/docs",
      latest: false,
      unreleased: true,
      label: "next",
    });
    expect(list[1]).toMatchObject({
      collection: "desktop_v0_10",
      dir: "content/versions/desktop/0.10",
      latest: true,
      unreleased: false,
      label: "0.10",
    });
    expect(v.versions.server).toEqual([]);
  });

  test("protocol lines are labelled v<id> and keyed protocol-v<id>", () => {
    const v = resolveVersions(sections, { protocol: ["2", "1"] });
    expect(
      v.versions.protocol!.map((x) => [x.segment, x.key, x.label]),
    ).toEqual([
      ["next", "protocol-next", "next"],
      [null, null, "v2"],
      ["v1", "protocol-v1", "v1"],
    ]);
  });

  test("a fixture dir replaces the snapshot root", () => {
    const v = resolveVersions(
      sections,
      { server: ["0.2"] },
      "tests/fixtures/versions/",
    );
    expect(v.versions.server![1]!.dir).toBe(
      "tests/fixtures/versions/server/0.2",
    );
    expect(v.versions.server![0]!.dir).toBe("content/docs");
  });
});

describe("loadVersions", () => {
  const root = mkdtempSync(join(tmpdir(), "parla-versions-"));
  mkdirSync(join(root, "content/docs"), { recursive: true });
  writeFileSync(
    join(root, "content/docs/meta.json"),
    JSON.stringify({ pages: ["(desktop)", "server", "protocol"] }),
  );

  test("missing versions.json means no lines", () => {
    const v = loadVersions(root, {});
    expect(v.sections.map((s) => s.id)).toEqual([
      "desktop",
      "server",
      "protocol",
    ]);
    expect(v.versions.server).toEqual([]);
  });

  test("reads content/versions.json", () => {
    writeFileSync(
      join(root, "content/versions.json"),
      JSON.stringify({ sections: { server: ["0.2", "0.1"] } }),
    );
    expect(loadVersions(root, {}).versions.server!.map((x) => x.id)).toEqual([
      "next",
      "0.2",
      "0.1",
    ]);
  });

  test("honours the fixture env", () => {
    mkdirSync(join(root, "fx"), { recursive: true });
    writeFileSync(
      join(root, "fx/versions.json"),
      JSON.stringify({ sections: { protocol: ["1"] } }),
    );
    const v = loadVersions(root, { [FIXTURE_ENV]: "fx" });
    expect(v.versions.protocol!.map((x) => x.id)).toEqual(["next", "1"]);
    expect(v.versions.protocol![1]!.dir).toBe("fx/protocol/1");
  });

  test("invalid json and a legacy list throw clear errors", () => {
    writeFileSync(join(root, "content/versions.json"), "{ nope");
    expect(() => loadVersions(root, {})).toThrow(/versions\.json/);
    writeFileSync(
      join(root, "content/versions.json"),
      JSON.stringify({ versions: ["0.1"] }),
    );
    expect(() => loadVersions(root, {})).toThrow(/legacy/);
  });
});

describe("section URLs", () => {
  test("sectionOf: a section prefix, else Desktop", () => {
    expect(sectionOf(["server", "backup"], sections).id).toBe("server");
    expect(sectionOf(["protocol"], sections).id).toBe("protocol");
    expect(sectionOf(["install"], sections).id).toBe("desktop");
    expect(sectionOf([], sections).id).toBe("desktop");
  });

  test("docsPath inserts the version segment after the section prefix", () => {
    const [desktop, , , server] = sections;
    expect(docsPath([], desktop!, null)).toBe("/docs/");
    expect(docsPath(["install"], desktop!, null)).toBe("/docs/install/");
    expect(docsPath([], desktop!, "next")).toBe("/docs/next/");
    expect(docsPath(["install"], desktop!, "v0.1")).toBe("/docs/v0.1/install/");
    expect(docsPath(["server"], server!, null)).toBe("/docs/server/");
    expect(docsPath(["server"], server!, "next")).toBe("/docs/server/next/");
    expect(docsPath(["server", "backup"], server!, "v0.1")).toBe(
      "/docs/server/v0.1/backup/",
    );
  });
});

describe("reservedSlug", () => {
  test("a Desktop top-level slug or a section's second slug cannot be a version segment", () => {
    expect(reservedSlug(["next"], sections)).toBe("next");
    expect(reservedSlug(["v1"], sections)).toBe("v1");
    expect(reservedSlug(["v0.1", "x"], sections)).toBe("v0.1");
    expect(reservedSlug(["server", "next"], sections)).toBe("next");
    expect(reservedSlug(["protocol", "v2"], sections)).toBe("v2");
    expect(reservedSlug(["install"], sections)).toBeUndefined();
    expect(reservedSlug(["vision"], sections)).toBeUndefined();
    expect(reservedSlug(["server"], sections)).toBeUndefined();
    expect(reservedSlug(["server", "backup"], sections)).toBeUndefined();
    // Deeper Desktop slugs are not at the top level.
    expect(reservedSlug(["guides", "next"], sections)).toBeUndefined();
    expect(reservedSlug([], sections)).toBeUndefined();
  });
});
