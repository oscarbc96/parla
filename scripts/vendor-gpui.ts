#!/usr/bin/env bun
/**
 * Vendors the GPUI Fast crates that Parla patches (third_party/gpui): `gpui-fast` and
 * `gpui-fast-web`, unpacked from their crates.io packages. Root Cargo.toml points
 * `[patch.crates-io]` at the copies, so the `=` pins and the lockfile versions stay.
 *
 *   mise run vendor:gpui -- <version>   download both crates, check them against the
 *                                       crates.io index, unpack, apply third_party/gpui/patches,
 *                                       rewrite third_party/gpui/UPSTREAM.toml
 *   mise run vendor:gpui -- --check     re-download the pinned version and compare it with
 *                                       UPSTREAM.toml (nothing is written)
 *
 * Only crates.io is contacted (index.crates.io for the checksum, static.crates.io for the
 * package). After a bump, set the `=` pins in Cargo.toml to the new version and run
 * `cargo update -p gpui-fast -p gpui-fast-platform ...`; scripts/vendor-gpui.test.ts checks
 * that the pins, the lockfile and UPSTREAM.toml agree. Tested offline there.
 */
import { createHash } from "node:crypto";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";
import { repoRoot, run } from "./lib";

export const CRATES = ["gpui-fast", "gpui-fast-web"] as const;
export type CrateName = (typeof CRATES)[number];

export interface UpstreamCrate {
  version: string;
  /** sha256 of the `.crate` package, as crates.io lists it. */
  sha256: string;
  /** Upstream file path (relative to the crate) to sha256, before any patch. */
  files: Record<string, string>;
}
export type Upstream = Record<CrateName, UpstreamCrate>;

const sha256 = (data: Uint8Array | string) => createHash("sha256").update(data).digest("hex");

export const vendorDir = (root = repoRoot()) => join(root, "third_party", "gpui");

/** Every file under `dir` as a sorted, `/`-separated relative path. */
export function listFiles(dir: string): string[] {
  const out: string[] = [];
  const walk = (d: string) => {
    for (const e of readdirSync(d)) {
      const p = join(d, e);
      if (statSync(p).isDirectory()) walk(p);
      else out.push(relative(dir, p).split("\\").join("/"));
    }
  };
  walk(dir);
  return out.sort();
}

export function hashTree(dir: string): Record<string, string> {
  return Object.fromEntries(listFiles(dir).map((f) => [f, sha256(readFileSync(join(dir, f)))]));
}

/** The patch files of one crate, in apply order. */
export function patchesFor(crate: string, root = repoRoot()): string[] {
  const dir = join(vendorDir(root), "patches", crate);
  if (!existsSync(dir)) return [];
  return readdirSync(dir)
    .filter((f) => f.endsWith(".patch"))
    .sort()
    .map((f) => join(dir, f));
}

function applyPatch(dir: string, patch: string, reverse: boolean) {
  run(["git", "apply", ...(reverse ? ["-R"] : []), "-p1", patch], { cwd: dir });
}

/** Copies the vendored crate to a temp dir and reverse-applies its patches: the upstream tree. */
export function upstreamTree(crate: CrateName, root = repoRoot()): { dir: string; cleanup: () => void } {
  const tmp = mkdtempSync(join(tmpdir(), `vendor-gpui-${crate}-`));
  cpSync(join(vendorDir(root), crate), tmp, { recursive: true });
  for (const p of patchesFor(crate, root).reverse()) applyPatch(tmp, p, true);
  return { dir: tmp, cleanup: () => rmSync(tmp, { recursive: true, force: true }) };
}

export function parseUpstream(text: string): Upstream {
  return (Bun.TOML.parse(text) as { crates: Upstream }).crates;
}

export function readUpstream(root = repoRoot()): Upstream {
  return parseUpstream(readFileSync(join(vendorDir(root), "UPSTREAM.toml"), "utf8"));
}

export function formatUpstream(u: Upstream): string {
  const q = (s: string) => JSON.stringify(s);
  let out =
    "# Written by `mise run vendor:gpui`; do not edit by hand.\n" +
    "# Per crate: the crates.io package sha256 and the sha256 of every file as upstream\n" +
    "# ships it (before third_party/gpui/patches). scripts/vendor-gpui.test.ts checks them.\n";
  for (const name of CRATES) {
    const c = u[name];
    out += `\n[crates.${q(name)}]\nversion = ${q(c.version)}\nsha256 = ${q(c.sha256)}\n`;
    out += `\n[crates.${q(name)}.files]\n`;
    for (const f of Object.keys(c.files).sort()) out += `${q(f)} = ${q(c.files[f])}\n`;
  }
  return out;
}

/** `[workspace.dependencies]` pin of the `gpui-fast` package in the root Cargo.toml. */
export function workspacePin(cargoToml: string, pkg: string): string | undefined {
  const re = new RegExp(`package\\s*=\\s*"${pkg}"[^}\\n]*version\\s*=\\s*"=([^"]+)"`);
  return cargoToml.match(re)?.[1];
}

export interface LockPackage {
  name: string;
  version: string;
  source?: string;
  checksum?: string;
}
export function lockPackage(lock: string, name: string): LockPackage | undefined {
  return ((Bun.TOML.parse(lock) as { package: LockPackage[] }).package).find((p) => p.name === name);
}

async function fetchBytes(url: string): Promise<Uint8Array> {
  const r = await fetch(url);
  if (!r.ok) throw new Error(`${url}: HTTP ${r.status}`);
  return new Uint8Array(await r.arrayBuffer());
}

/** crates.io sparse index path: 3+ letter names live under `<2>/<2>/`. */
export function indexPath(name: string): string {
  return name.length >= 4 ? `${name.slice(0, 2)}/${name.slice(2, 4)}/${name}` : name.length === 3 ? `3/${name[0]}/${name}` : `${name.length}/${name}`;
}

async function indexChecksum(name: string, version: string): Promise<string> {
  const text = new TextDecoder().decode(await fetchBytes(`https://index.crates.io/${indexPath(name)}`));
  for (const line of text.split("\n").filter(Boolean)) {
    const e = JSON.parse(line) as { vers: string; cksum: string };
    if (e.vers === version) return e.cksum;
  }
  throw new Error(`${name} ${version} is not in the crates.io index`);
}

/** Downloads one crate, checks its sha256 against the index, and unpacks it into a fresh dir. */
async function download(name: string, version: string, into: string): Promise<{ sha256: string; dir: string }> {
  const bytes = await fetchBytes(`https://static.crates.io/crates/${name}/${name}-${version}.crate`);
  const got = sha256(bytes);
  const want = await indexChecksum(name, version);
  if (got !== want) throw new Error(`${name} ${version}: sha256 ${got} differs from the crates.io index ${want}`);
  const file = join(into, `${name}.crate`);
  writeFileSync(file, bytes);
  const dir = join(into, name);
  mkdirSync(dir);
  run(["tar", "-xzf", file, "-C", dir, "--strip-components=1"]);
  return { sha256: got, dir };
}

async function main(argv: string[]) {
  const root = repoRoot();
  const check = argv.includes("--check");
  const version = argv.find((a) => !a.startsWith("-"));
  if (check === (version !== undefined) || argv.some((a) => a.startsWith("-") && a !== "--check")) {
    console.error("usage: vendor-gpui.ts <version> | --check");
    process.exit(2);
  }
  const work = mkdtempSync(join(tmpdir(), "vendor-gpui-"));
  try {
    const current = check ? readUpstream(root) : undefined;
    const next = {} as Upstream;
    for (const name of CRATES) {
      const v = check ? current![name].version : version!;
      const got = await download(name, v, work);
      next[name] = { version: v, sha256: got.sha256, files: hashTree(got.dir) };
      if (check) {
        const want = current![name];
        if (want.sha256 !== got.sha256) throw new Error(`${name} ${v}: UPSTREAM.toml sha256 differs from crates.io`);
        if (JSON.stringify(want.files) !== JSON.stringify(next[name].files)) {
          throw new Error(`${name} ${v}: UPSTREAM.toml file hashes differ from the crates.io package`);
        }
        console.log(`${name} ${v}: matches crates.io`);
      } else {
        const dest = join(vendorDir(root), name);
        rmSync(dest, { recursive: true, force: true });
        cpSync(got.dir, dest, { recursive: true });
        for (const p of patchesFor(name, root)) applyPatch(dest, p, false);
        console.log(`${name} ${v}: vendored (${patchesFor(name, root).length} patches applied)`);
      }
    }
    if (!check) {
      writeFileSync(join(vendorDir(root), "UPSTREAM.toml"), formatUpstream(next));
      console.log("Set the `=` pins in Cargo.toml to the new version, then `cargo update` the gpui crates and run `mise run test:repo`.");
    }
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

if (import.meta.main) await main(process.argv.slice(2));
