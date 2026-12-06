#!/usr/bin/env bun
/**
 * The browser app's release inputs stamp. release-please counts only the files
 * under a package's own path (apps/web), but the wasm build compiles the
 * workspace crates it depends on, third-party crates from Cargo.lock, and
 * reads assets, the design tokens and the build script from elsewhere.
 * `apps/web/inputs.sha256` is a hash of all of them, so a change to any input
 * changes a file under apps/web and release-please releases the web app.
 *
 *   bun scripts/web-input-stamp.ts            rewrite the stamp
 *   bun scripts/web-input-stamp.ts --check    fail when the stamp is stale
 *   bun scripts/web-input-stamp.ts --list     print the inputs
 *
 * The crates are derived, not listed: `cargo metadata` for wasm32-unknown-unknown
 * (normal and build dependencies of parla_web, transitively; the dev
 * dependencies of the host tests are no input). Third-party crates enter as
 * their locked name, version and checksum, never the whole Cargo.lock, whose
 * workspace versions a desktop release bumps. Beyond crates, EXTRA lists what
 * the build reads (the include_str!/include_bytes! assets of those crates, kept
 * honest by scripts/web-input-stamp.test.ts). Never apps/web/dist or target.
 * Tested by scripts/web-input-stamp.test.ts.
 */
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join, relative } from "node:path";
import { hashFiles, tracked } from "./server-input-stamp";

const ROOT = join(import.meta.dir, "..");
export const APP = "apps/web";
export const STAMP = `${APP}/inputs.sha256`;
const PACKAGE = "parla_web";
const TARGET = "wasm32-unknown-unknown";

/** What the build reads outside the crates, repo-relative (a directory or a file). */
const EXTRA = [
  "scripts/web/build.sh",
  "scripts/web/base-path.sh",
  "scripts/web/check-budget.ts",
  "docs/design/tokens.css",
  "assets/fonts",
  "assets/themes",
  "assets/icons/ui",
  "assets/brand",
  "assets/settings",
  "i18n/locales.toml",
];

export function extraPaths(_root = ROOT): string[] {
  return [...EXTRA];
}

type Meta = {
  workspace_root: string;
  packages: { id: string; name: string; version: string; source: string | null; manifest_path: string }[];
  resolve: { nodes: { id: string; deps: { pkg: string; dep_kinds: { kind: string | null }[] }[] }[] };
};

/** The workspace crate directories and third-party `name version` ids parla_web compiles. */
export function graphFromMetadata(m: Meta): { dirs: string[]; external: string[] } {
  const byId = new Map(m.packages.map((p) => [p.id, p]));
  const nodes = new Map(m.resolve.nodes.map((n) => [n.id, n]));
  const start = m.packages.find((p) => p.name === PACKAGE && p.source === null);
  if (!start) throw new Error(`no ${PACKAGE} in cargo metadata`);
  const seen = new Set<string>([start.id]);
  const queue = [start.id];
  while (queue.length) {
    for (const d of nodes.get(queue.pop()!)?.deps ?? []) {
      if (d.dep_kinds.every((k) => k.kind === "dev")) continue;
      if (!seen.has(d.pkg)) {
        seen.add(d.pkg);
        queue.push(d.pkg);
      }
    }
  }
  seen.delete(start.id);
  const dirs: string[] = [];
  const external: string[] = [];
  for (const id of seen) {
    const p = byId.get(id)!;
    if (p.source === null) {
      const dir = relative(m.workspace_root, p.manifest_path.replace(/\/Cargo\.toml$/, ""));
      dirs.push(dir);
    } else {
      external.push(`${p.name} ${p.version}`);
    }
  }
  return { dirs: dirs.sort(), external: external.sort() };
}

function metadata(root: string): Meta {
  const r = Bun.spawnSync(
    ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", TARGET],
    { cwd: root, maxBuffer: 1 << 28 },
  );
  if (r.exitCode !== 0) throw new Error(`cargo metadata failed: ${r.stderr.toString()}`);
  return JSON.parse(r.stdout.toString());
}

/** Cargo.lock lines `name version checksum-or-source` (a git crate pins its rev in the source) for the given third-party ids. */
export function lockEntries(lock: string, external: string[]): string[] {
  const want = new Set(external);
  const pkgs = (Bun.TOML.parse(lock) as any).package as { name: string; version: string; source?: string; checksum?: string }[];
  return pkgs
    .filter((p) => want.has(`${p.name} ${p.version}`))
    .map((p) => `${p.name} ${p.version} ${p.checksum ?? p.source ?? ""}`.trimEnd())
    .sort();
}

/** The root manifest's build-affecting tables (profiles, patches), never its versions. */
function profiles(root: string): string {
  const m = Bun.TOML.parse(readFileSync(join(root, "Cargo.toml"), "utf8")) as any;
  return JSON.stringify({ profile: m.profile ?? {}, patch: m.patch ?? {} });
}

/** Input crate directories, repo-relative. */
export function inputDirs(root = ROOT): string[] {
  return graphFromMetadata(metadata(root)).dirs;
}

/** sha256 over the crates' files, the extra files, the locked third-party crates and the profiles. */
export function stamp(root = ROOT): string {
  const g = graphFromMetadata(metadata(root));
  const h = hashFiles(root, tracked(root, [...g.dirs, ...extraPaths(root)]));
  const lock = readFileSync(join(root, "Cargo.lock"), "utf8");
  h.update(`lock\0${lockEntries(lock, g.external).join("\n")}\n`);
  h.update(`profiles\0${profiles(root)}\n`);
  return h.digest("hex");
}

if (import.meta.main) {
  const arg = process.argv[2];
  if (arg === "--list") {
    const g = graphFromMetadata(metadata(ROOT));
    console.log([...g.dirs, ...extraPaths(), ...g.external.map((e) => `crate ${e}`)].join("\n"));
  } else {
    const want = `${stamp()}\n`;
    const file = join(ROOT, STAMP);
    if (arg === "--check") {
      const have = existsSync(file) ? readFileSync(file, "utf8") : "";
      if (have !== want) {
        console.error(`${STAMP} is stale: run \`mise run web:stamp\` and commit it`);
        process.exit(1);
      }
      console.log(`${STAMP} is current`);
    } else {
      writeFileSync(file, want);
      console.log(`wrote ${relative(process.cwd(), file) || STAMP}`);
    }
  }
}
