/**
 * Freezes a section of the working docs as one of its release lines.
 *
 *   mise run site:docs-version -- <section> <id> [--ref <git-ref>]
 *
 * `<section>` is `desktop`, `mobile`, `plugins`, `server` or `protocol` (the
 * folders of `content/docs/meta.json`), `<id>` the line: `X.Y`, or the integer
 * wire version for `protocol`. Copies the section's folder from
 * `content/docs` (or, with `--ref`, from the docs of that git ref) into
 * `content/versions/<section>/<id>/`, replacing an existing snapshot of the
 * same line, and inserts the id into that section's list in
 * `content/versions.json`, newest first. The Docs freeze workflow
 * (`scripts/docs-freeze.ts`) runs it for every new release line; a refresh
 * of an existing line is a manual dispatch of that workflow (or this task
 * by hand), for stable releases only.
 */
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { run } from "../../scripts/lib";
import {
  compareIds,
  idPattern,
  readSections,
  resolveLines,
  SNAPSHOT_DIR,
  VERSIONS_FILE,
  WORKING_DIR,
} from "../src/lib/docs-versions";

const DOCS_FILE = /\.mdx$|^meta(\.[A-Za-z-]+)?\.json$/;

function checkId(section: string, id: string): void {
  if (!idPattern(section).test(id)) {
    throw new Error(
      `invalid docs version "${id}" for section "${section}": expected ${
        section === "protocol"
          ? '"N" (for example "1")'
          : '"X.Y" (for example "0.2")'
      }`,
    );
  }
}

/** Inserts `id` into the `section`'s `ids` (newest first) unless it is already listed. */
export function insertVersion(
  ids: string[],
  id: string,
  section: string,
): string[] {
  checkId(section, id);
  if (ids.includes(id)) return [...ids];
  const out = [...ids];
  const at = out.findIndex((other) => compareIds(other, id) < 0);
  out.splice(at === -1 ? out.length : at, 0, id);
  return out;
}

/**
 * Reads the version lists of the site at `root` (empty when absent). A
 * legacy `{ "versions": [] }` reads as no lines; a legacy list with lines is
 * an error.
 */
export function readVersionLists(root: string): Record<string, string[]> {
  const file = join(root, VERSIONS_FILE);
  if (!existsSync(file)) return {};
  return resolveLines(
    JSON.parse(readFileSync(file, "utf8")),
    readSections(root),
  );
}

/**
 * Snapshots the `section` folder found in `docsDir` as line `id` of the site
 * at `root` and records the line. Returns the section's updated list.
 */
export function createSnapshot(
  root: string,
  section: string,
  id: string,
  docsDir: string = join(root, WORKING_DIR),
): string[] {
  const sections = readSections(root);
  const found = sections.find((s) => s.id === section);
  if (!found) {
    throw new Error(
      `unknown docs section "${section}": expected one of ${sections.map((s) => s.id).join(", ")}`,
    );
  }
  checkId(section, id);
  const source = join(docsDir, found.folder);
  if (!existsSync(source)) throw new Error(`${source}: no docs to snapshot`);
  const lists = readVersionLists(root);
  const ids = insertVersion(lists[section] ?? [], id, section);
  // The same validation the build applies, run before anything is written.
  resolveLines({ sections: { ...lists, [section]: ids } }, sections);
  const target = join(root, SNAPSHOT_DIR, section, id);
  rmSync(target, { recursive: true, force: true });
  mkdirSync(join(target, found.folder), { recursive: true });
  cpSync(source, join(target, found.folder), {
    recursive: true,
    // Folders are kept; inside them, only docs files.
    filter: (src) =>
      !existsSync(src) ||
      statSync(src).isDirectory() ||
      DOCS_FILE.test(basename(src)),
  });
  const next: Record<string, string[]> = {};
  for (const { id: key } of sections) {
    const list = key === section ? ids : lists[key];
    if (list && list.length > 0) next[key] = list;
  }
  const file = join(root, VERSIONS_FILE);
  writeFileSync(
    file,
    `${JSON.stringify({ sections: next }, null, 2)}\n`,
    "utf8",
  );
  // The site lint runs `bun fmt --check` on the committed file.
  run([process.execPath, "fmt", file], { cwd: root });
  return ids;
}

/**
 * Extracts `site/content/docs` of a git ref into a temp dir and returns the
 * path of the extracted docs. `root` is the site directory inside a checkout.
 */
export function docsFromRef(root: string, ref: string): string {
  const top = run(["git", "rev-parse", "--show-toplevel"], {
    cwd: root,
  }).trim();
  const dir = mkdtempSync(join(tmpdir(), "parla-docs-ref-"));
  const archive = join(dir, "docs.tar");
  run(["git", "archive", "-o", archive, ref, `site/${WORKING_DIR}`], {
    cwd: top,
  });
  run(["tar", "-xf", archive, "-C", dir], { cwd: dir });
  return join(dir, "site", WORKING_DIR);
}

export function main(argv: string[], root: string = process.cwd()): number {
  const args = [...argv];
  let ref: string | undefined;
  const at = args.indexOf("--ref");
  if (at !== -1) {
    ref = args[at + 1];
    if (!ref) {
      console.error("--ref needs a git ref");
      return 2;
    }
    args.splice(at, 2);
  }
  const [section, id, ...rest] = args;
  const sections = readSections(root).map((s) => s.id);
  const usage = `usage: docs-version <${sections.join("|")}> <id> [--ref <git-ref>]`;
  if (!section || !id || rest.length > 0 || !sections.includes(section)) {
    console.error(usage);
    return 2;
  }
  if (!idPattern(section).test(id)) {
    console.error(
      `invalid docs version "${id}" for section "${section}": expected ${
        section === "protocol" ? "N (for example 1)" : "X.Y (for example 0.2)"
      }\n${usage}`,
    );
    return 2;
  }
  try {
    const docsDir = ref ? docsFromRef(root, ref) : undefined;
    const ids = createSnapshot(root, section, id, docsDir);
    console.log(
      `docs ${section} ${id} frozen${ref ? ` from ${ref}` : ""}; ${section} versions: ${ids.join(", ")}`,
    );
    return 0;
  } catch (error) {
    console.error((error as Error).message);
    return 1;
  }
}

if (import.meta.main) process.exit(main(process.argv.slice(2)));
