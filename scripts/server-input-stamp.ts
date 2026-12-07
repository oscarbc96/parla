#!/usr/bin/env bun
/**
 * The server's release inputs stamp. release-please counts only the files under
 * a package's own path (apps/server), but the server also builds from crates
 * outside it: the crates it depends on by path (crates/server/*, the shared
 * crates/core/protocol and crates/core/call_crypto), and the call guest page it
 * embeds (apps/server/guest-page, under apps/server) builds from crates outside
 * it too (crates/providers/native/call_guest), so its path dependencies count.
 * `apps/server/inputs.sha256` is a hash of the
 * git-tracked content of all of them, so a change to any input changes a file
 * under apps/server and release-please releases the server.
 *
 *   bun scripts/server-input-stamp.ts            rewrite the stamp
 *   bun scripts/server-input-stamp.ts --check    fail when the stamp is stale
 *   bun scripts/server-input-stamp.ts --list     print the input directories
 *
 * The inputs are derived, not listed: the path dependencies of apps/server's
 * Cargo.toml (transitively). Tested by
 * scripts/server-input-stamp.test.ts.
 */
import { createHash } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join, normalize, relative } from "node:path";

const ROOT = join(import.meta.dir, "..");
export const APP = "apps/server";
export const STAMP = `${APP}/inputs.sha256`;

type Manifest = {
  dependencies?: Record<string, unknown>;
  "dev-dependencies"?: Record<string, unknown>;
  "build-dependencies"?: Record<string, unknown>;
  target?: Record<string, Manifest>;
};

export function pathDeps(m: Manifest): string[] {
  const out: string[] = [];
  const tables = [m.dependencies, m["dev-dependencies"], m["build-dependencies"]];
  for (const t of Object.values(m.target ?? {})) {
    tables.push(t.dependencies, t["dev-dependencies"], t["build-dependencies"]);
  }
  for (const t of tables) {
    for (const d of Object.values(t ?? {})) {
      if (d && typeof d === "object" && typeof (d as any).path === "string") out.push((d as any).path);
    }
  }
  return out;
}

/** The workspace's `[workspace.dependencies]` path entries and its members. */
export function workspacePaths(m: any): string[] {
  const out: string[] = [];
  for (const d of Object.values<any>(m.workspace?.dependencies ?? {})) {
    if (d && typeof d === "object" && typeof d.path === "string") out.push(d.path);
  }
  return out;
}

/** The embedded call guest page: its own workspace under the app, with path dependencies of its own. */
const GUEST_PAGE = `${APP}/guest-page`;

/** Input directories, repo-relative: the app's and the guest page's path dependencies (transitively). */
export function inputDirs(root = ROOT): string[] {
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
  visit(APP);
  if (existsSync(join(root, GUEST_PAGE, "Cargo.toml"))) visit(GUEST_PAGE);
  seen.delete(APP);
  seen.delete(GUEST_PAGE);
  return [...seen].sort();
}

export function tracked(root: string, dirs: string[]): string[] {
  const r = Bun.spawnSync(["git", "-C", root, "ls-files", "-z", "--", ...dirs]);
  if (r.exitCode !== 0) throw new Error(`git ls-files failed: ${r.stderr.toString()}`);
  return r.stdout
    .toString()
    .split("\0")
    .filter((f) => f && existsSync(join(root, f)))
    .sort();
}

/** sha256 over each file's path and content hash, in the order given. */
export function hashFiles(root: string, files: string[], h = createHash("sha256")) {
  for (const f of files) {
    const c = createHash("sha256").update(readFileSync(join(root, f))).digest("hex");
    h.update(`${f}\0${c}\n`);
  }
  return h;
}

/** sha256 over each input file's path and content hash, in path order. */
export function stamp(root = ROOT): string {
  return hashFiles(root, tracked(root, inputDirs(root))).digest("hex");
}

if (import.meta.main) {
  const arg = process.argv[2];
  if (arg === "--list") {
    console.log(inputDirs().join("\n"));
  } else {
    const want = `${stamp()}\n`;
    const file = join(ROOT, STAMP);
    if (arg === "--check") {
      const have = existsSync(file) ? readFileSync(file, "utf8") : "";
      if (have !== want) {
        console.error(`${STAMP} is stale: run \`bun scripts/server-input-stamp.ts\` and commit it`);
        process.exit(1);
      }
      console.log(`${STAMP} is current`);
    } else {
      writeFileSync(file, want);
      console.log(`wrote ${relative(process.cwd(), file) || STAMP}`);
    }
  }
}
