import { describe, expect, test } from "bun:test";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import {
  createSnapshot,
  docsFromRef,
  insertVersion,
  main,
  readVersionLists,
} from "../scripts/docs-version";

const PAGES = ["(desktop)", "mobile", "server", "protocol"];

/** A site with working docs: `files` are paths under `content/docs`. */
function site(
  files: Record<string, string> = {},
  versions = '{ "sections": {} }',
) {
  const root = mkdtempSync(join(tmpdir(), "parla-docs-version-"));
  const docs = join(root, "content/docs");
  mkdirSync(docs, { recursive: true });
  writeFileSync(join(docs, "meta.json"), JSON.stringify({ pages: PAGES }));
  for (const [name, text] of Object.entries(files)) {
    mkdirSync(dirname(join(docs, name)), { recursive: true });
    writeFileSync(join(docs, name), text);
  }
  writeFileSync(join(root, "content/versions.json"), `${versions}\n`);
  return root;
}

describe("insertVersion", () => {
  test("keeps newest first, numerically", () => {
    expect(insertVersion([], "0.1", "server")).toEqual(["0.1"]);
    expect(insertVersion(["0.2", "0.1"], "0.10", "server")).toEqual([
      "0.10",
      "0.2",
      "0.1",
    ]);
    expect(insertVersion(["0.10", "0.1"], "0.2", "desktop")).toEqual([
      "0.10",
      "0.2",
      "0.1",
    ]);
    expect(insertVersion(["0.2"], "0.1", "server")).toEqual(["0.2", "0.1"]);
    expect(insertVersion(["1.0", "0.9"], "0.9", "server")).toEqual([
      "1.0",
      "0.9",
    ]);
  });

  test("protocol lines are integers", () => {
    expect(insertVersion(["2"], "10", "protocol")).toEqual(["10", "2"]);
    expect(() => insertVersion([], "0.1", "protocol")).toThrow(
      /invalid docs version/,
    );
    expect(() => insertVersion([], "1", "server")).toThrow(
      /invalid docs version/,
    );
  });

  test("rejects malformed ids", () => {
    expect(() => insertVersion([], "0.1.2", "server")).toThrow(
      /invalid docs version/,
    );
  });
});

describe("createSnapshot", () => {
  const files = {
    "server/index.mdx": "a",
    "server/index.es.mdx": "b",
    "server/meta.json": "{}",
    "server/meta.es.json": "{}",
    "server/notes.txt": "skip",
    "server/deep/page.mdx": "deep",
    "(desktop)/index.mdx": "desktop",
    "protocol/index.mdx": "p",
  };

  test("copies only the section folder, filtered, and records the line", () => {
    const root = site(files);
    expect(createSnapshot(root, "server", "0.1")).toEqual(["0.1"]);
    const dir = join(root, "content/versions/server/0.1");
    expect(readdirSync(dir)).toEqual(["server"]);
    expect(readdirSync(join(dir, "server")).sort()).toEqual([
      "deep",
      "index.es.mdx",
      "index.mdx",
      "meta.es.json",
      "meta.json",
    ]);
    expect(existsSync(join(dir, "server/deep/page.mdx"))).toBe(true);
    expect(readVersionLists(root)).toEqual({ server: ["0.1"] });
    expect(existsSync(join(root, "content/versions/desktop"))).toBe(false);
  });

  test("the Desktop section copies the (desktop) group", () => {
    const root = site(files);
    createSnapshot(root, "desktop", "0.2");
    expect(readdirSync(join(root, "content/versions/desktop/0.2"))).toEqual([
      "(desktop)",
    ]);
    expect(readVersionLists(root)).toEqual({ desktop: ["0.2"] });
  });

  test("a second run for the same line replaces the snapshot", () => {
    const root = site({ "server/index.mdx": "old", "server/gone.mdx": "x" });
    createSnapshot(root, "server", "0.1");
    writeFileSync(join(root, "content/docs/server/index.mdx"), "new");
    rmSync(join(root, "content/docs/server/gone.mdx"));
    expect(createSnapshot(root, "server", "0.1")).toEqual(["0.1"]);
    const dir = join(root, "content/versions/server/0.1/server");
    expect(readFileSync(join(dir, "index.mdx"), "utf8")).toBe("new");
    expect(existsSync(join(dir, "gone.mdx"))).toBe(false);
  });

  test("a new line goes first, and sections keep their own lists", () => {
    const root = site(files);
    createSnapshot(root, "server", "0.1");
    createSnapshot(root, "protocol", "1");
    expect(createSnapshot(root, "server", "0.2")).toEqual(["0.2", "0.1"]);
    expect(readVersionLists(root)).toEqual({
      server: ["0.2", "0.1"],
      protocol: ["1"],
    });
    expect(
      JSON.parse(readFileSync(join(root, "content/versions.json"), "utf8")),
    ).toEqual({ sections: { server: ["0.2", "0.1"], protocol: ["1"] } });
  });

  test("versions.json is written the way the site lint formats it", () => {
    const root = site(files);
    createSnapshot(root, "server", "0.1");
    expect(readFileSync(join(root, "content/versions.json"), "utf8")).toBe(
      '{\n  "sections": {\n    "server": ["0.1"]\n  }\n}\n',
    );
  });

  test("an empty list gets its first line, a list without sections is an error", () => {
    const root = site(files);
    expect(readVersionLists(root)).toEqual({});
    createSnapshot(root, "server", "0.1");
    expect(
      JSON.parse(readFileSync(join(root, "content/versions.json"), "utf8")),
    ).toEqual({ sections: { server: ["0.1"] } });

    const bad = site(files, '{ "versions": ["0.1"] }');
    expect(() => readVersionLists(bad)).toThrow(/expected .*sections/);
    expect(() => createSnapshot(bad, "server", "0.2")).toThrow(
      /expected .*sections/,
    );
    expect(existsSync(join(bad, "content/versions"))).toBe(false);
  });

  test("a section that is not in the docs, or a bad id, writes nothing", () => {
    const root = site(files);
    expect(() => createSnapshot(root, "nope", "0.1")).toThrow(
      /unknown docs section/,
    );
    expect(() => createSnapshot(root, "protocol", "0.1")).toThrow(
      /invalid docs version/,
    );
    expect(() => createSnapshot(root, "mobile", "0.1")).toThrow(/no docs/);
    expect(existsSync(join(root, "content/versions"))).toBe(false);
  });

  test("leading zeros are rejected and write nothing", () => {
    const root = site(files);
    for (const [section, id] of [
      ["server", "01.1"],
      ["server", "0.01"],
      ["server", "00.1"],
      ["protocol", "01"],
    ] as const) {
      expect(() => createSnapshot(root, section, id)).toThrow(
        /invalid docs version/,
      );
    }
    expect(existsSync(join(root, "content/versions"))).toBe(false);
  });

  test("a leading zero fails the command with a nonzero exit and writes nothing", () => {
    const root = site(files);
    writeFileSync(
      join(root, "content/versions.json"),
      '{ "sections": { "server": ["0.1"], "protocol": ["1"] } }\n',
    );
    const before = readFileSync(join(root, "content/versions.json"), "utf8");
    const quiet = console.error;
    console.error = () => {};
    try {
      expect(main(["protocol", "01"], root)).not.toBe(0);
      expect(main(["server", "0.01"], root)).not.toBe(0);
    } finally {
      console.error = quiet;
    }
    expect(readFileSync(join(root, "content/versions.json"), "utf8")).toBe(
      before,
    );
    expect(existsSync(join(root, "content/versions"))).toBe(false);
  });

  test("a stored list that is invalid blocks the snapshot, nothing written", () => {
    const root = site(files);
    writeFileSync(
      join(root, "content/versions.json"),
      '{ "sections": { "server": ["0.01"] } }\n',
    );
    expect(() => createSnapshot(root, "server", "0.2")).toThrow(
      /invalid docs version/,
    );
    expect(existsSync(join(root, "content/versions"))).toBe(false);
  });

  test("main reports usage errors", () => {
    const root = site(files);
    const quiet = console.error;
    console.error = () => {};
    try {
      expect(main([], root)).toBe(2);
      expect(main(["0.1"], root)).toBe(2);
      expect(main(["server"], root)).toBe(2);
      expect(main(["nope", "0.1"], root)).toBe(2);
      expect(main(["server", "x"], root)).toBe(2);
      expect(main(["protocol", "0.1"], root)).toBe(2);
      expect(main(["server", "0.1", "extra"], root)).toBe(2);
      expect(main(["server", "0.1", "--ref"], root)).toBe(2);
      expect(main(["server", "0.1"], root)).toBe(0);
      expect(main(["protocol", "1"], root)).toBe(0);
    } finally {
      console.error = quiet;
    }
    expect(readVersionLists(root)).toEqual({
      server: ["0.1"],
      protocol: ["1"],
    });
  });
});

describe("docsFromRef", () => {
  test("takes the docs of a git ref, not the working tree", () => {
    const repo = mkdtempSync(join(tmpdir(), "parla-docs-ref-repo-"));
    const run = (...cmd: string[]) => {
      const proc = Bun.spawnSync(cmd, {
        cwd: repo,
        stdout: "pipe",
        stderr: "pipe",
      });
      expect(proc.exitCode).toBe(0);
    };
    const root = join(repo, "site");
    mkdirSync(join(root, "content/docs"), { recursive: true });
    mkdirSync(join(root, "content/docs/server"), { recursive: true });
    writeFileSync(
      join(root, "content/docs/meta.json"),
      JSON.stringify({ pages: ["(desktop)", "server"] }),
    );
    writeFileSync(join(root, "content/docs/server/index.mdx"), "released");
    run("git", "init", "-q");
    run("git", "add", ".");
    run(
      "git",
      "-c",
      "user.name=t",
      "-c",
      "user.email=t@example.com",
      "-c",
      "commit.gpgsign=false",
      "commit",
      "-q",
      "-m",
      "docs",
    );
    run("git", "tag", "v0.1.0");
    writeFileSync(join(root, "content/docs/server/index.mdx"), "unreleased");

    const dir = docsFromRef(root, "v0.1.0");
    expect(readFileSync(join(dir, "server/index.mdx"), "utf8")).toBe(
      "released",
    );
    writeFileSync(join(root, "content/versions.json"), '{ "sections": {} }\n');
    createSnapshot(root, "server", "0.1", dir);
    expect(
      readFileSync(
        join(root, "content/versions/server/0.1/server/index.mdx"),
        "utf8",
      ),
    ).toBe("released");
  });

  test("an unknown ref is a clear error", () => {
    const repo = mkdtempSync(join(tmpdir(), "parla-docs-ref-bad-"));
    Bun.spawnSync(["git", "init", "-q"], { cwd: repo });
    expect(() => docsFromRef(repo, "nope")).toThrow();
  });
});
