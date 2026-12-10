#!/usr/bin/env bun
/**
 * The browser app's release inputs stamp. release-please counts only the files
 * under a package's own path (apps/web), but the wasm build compiles the
 * workspace crates it depends on, third-party crates from Cargo.lock, and
 * reads assets, the design tokens and the build script from elsewhere.
 * `apps/web/inputs.sha256` is a hash of all of them, so a change to any input
 * changes a file under apps/web and release-please releases the web app.
 * The stamp is written on main by the stamps workflow (scripts/release-stamps.ts),
 * never in a pull request.
 *
 *   bun scripts/web-input-stamp.ts            rewrite the stamp
 *   bun scripts/web-input-stamp.ts --list     print the inputs
 *
 * The crates are derived, not listed: `cargo metadata` for wasm32-unknown-unknown
 * (normal and build dependencies of parla_web, transitively; the dev
 * dependencies of the host tests are no input). Third-party crates enter as
 * their locked name, version and checksum, never the whole Cargo.lock, whose
 * root workspace versions a desktop release bumps. The root manifest's profiles, patches and
 * shared dependency declarations and the mise toolchain pins are hashed as data. Beyond crates, EXTRA lists what
 * the build reads (the include_str!/include_bytes! assets of those crates, kept
 * honest by scripts/web-input-stamp.test.ts). Never apps/web/dist or target.
 * Tested by scripts/web-input-stamp.test.ts.
 */
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, normalize, relative } from "node:path";
import { rejectUnknownFlags } from "./lib";
import { WEB_STAMP } from "./stamp-files";
import { hashFiles, pathDeps, tracked, workspacePaths } from "./server-input-stamp";

const ROOT = join(import.meta.dir, "..");
export const APP = "apps/web";
export const STAMP = WEB_STAMP;
const PACKAGE = "parla_web";
/** The call module: its own cargo workspace under the app, with path dependencies of its own. */
const CALL = `${APP}/call`;
const TARGET = "wasm32-unknown-unknown";

/** What the build reads outside the crates, repo-relative (a directory or a file). */
const EXTRA = [
  "mise-tasks/web/build",
  "mise-tasks/web/release",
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
      // Forward slashes on every OS (Windows paths use backslashes).
      const norm = (x: string) => x.replace(/\\/g, "/");
      const dir = norm(relative(norm(m.workspace_root), dirname(norm(p.manifest_path))));
      // A crate inside the app (apps/web/a11y_dom) is under release-please's path already.
      if (!dir.startsWith(`${APP}/`)) dirs.push(dir);
    } else {
      external.push(`${p.name} ${p.version}`);
    }
  }
  return { dirs: dirs.sort(), external: external.sort() };
}

// One `cargo metadata` per process and root: on a cold machine it downloads every crate.
const cache = new Map<string, Meta>();
function metadata(root: string): Meta {
  const hit = cache.get(root);
  if (hit) return hit;
  const m = runMetadata(root);
  cache.set(root, m);
  return m;
}

function runMetadata(root: string): Meta {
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

/**
 * The root manifest's build-affecting tables (profiles, patches, the shared
 * dependency declarations and their features), never the workspace version, and
 * the toolchain mise installs for the build (rust, wasm-bindgen, binaryen).
 */
export function buildConfig(root: string): string {
  const m = Bun.TOML.parse(readFileSync(join(root, "Cargo.toml"), "utf8")) as any;
  const mise = Bun.TOML.parse(readFileSync(join(root, "mise.toml"), "utf8")) as any;
  // web:build is a file task: its tool pins are the `#MISE tools=` header.
  const header = readFileSync(join(root, "mise-tasks/web/build"), "utf8").match(/^#MISE (tools=\{.*\})$/m);
  if (!header) throw new Error("mise-tasks/web/build has no `#MISE tools={...}` header");
  const task = (Bun.TOML.parse(header[1]) as any).tools ?? {};
  return JSON.stringify({
    profile: m.profile ?? {},
    patch: m.patch ?? {},
    deps: m.workspace?.dependencies ?? {},
    rust: mise.tools?.rust ?? null,
    task,
  });
}

/**
 * The crates outside the app that the call module builds from, repo-relative: its path
 * dependencies, transitively, read from the manifests (its `cargo metadata` needs the fetched
 * upstream source, which a lint run does not have). Its third-party crates are locked in
 * apps/web/call/Cargo.lock, under the app, so release-please sees them already.
 */
export function callInputDirs(root = ROOT): string[] {
  const seen = new Set<string>();
  const visit = (dir: string) => {
    dir = normalize(dir);
    if (seen.has(dir)) return;
    const file = join(root, dir, "Cargo.toml");
    if (!existsSync(file)) throw new Error(`no ${dir}/Cargo.toml`);
    seen.add(dir);
    const m = Bun.TOML.parse(readFileSync(file, "utf8")) as any;
    for (const p of [...pathDeps(m), ...workspacePaths(m)]) visit(join(dir, p));
  };
  visit(CALL);
  seen.delete(CALL);
  return [...seen].sort();
}

/** Input crate directories, repo-relative: the app's graph and the call module's. */
export function inputDirs(root = ROOT): string[] {
  return [...new Set([...graphFromMetadata(metadata(root)).dirs, ...callInputDirs(root)])].sort();
}

/** sha256 over the crates' files, the extra files, the locked third-party crates and the profiles. */
export function stamp(root = ROOT): string {
  const g = graphFromMetadata(metadata(root));
  const dirs = inputDirs(root);
  const files = tracked(root, [...dirs, ...extraPaths(root)]);
  // A crate directory with no tracked file means the paths are wrong, not that nothing changed.
  for (const d of [...dirs, ...extraPaths(root)]) {
    if (!files.some((f) => f === d || f.startsWith(`${d}/`))) throw new Error(`no tracked file under input ${d}`);
  }
  const h = hashFiles(root, files);
  const lock = readFileSync(join(root, "Cargo.lock"), "utf8");
  h.update(`lock\0${lockEntries(lock, g.external).join("\n")}\n`);
  h.update(`config\0${buildConfig(root)}\n`);
  return h.digest("hex");
}

if (import.meta.main) {
  rejectUnknownFlags(process.argv.slice(2), ["--list"], "web-input-stamp");
  const arg = process.argv[2];
  if (arg === "--list") {
    const g = graphFromMetadata(metadata(ROOT));
    console.log([...inputDirs(), ...extraPaths(), ...g.external.map((e) => `crate ${e}`)].join("\n"));
  } else {
    writeFileSync(join(ROOT, STAMP), `${stamp()}\n`);
    console.log(`wrote ${STAMP}`);
  }
}
