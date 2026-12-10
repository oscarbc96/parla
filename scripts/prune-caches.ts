// Deletes superseded Actions caches on main: of the entries that share a prefix
// (same job and toolchain, a different lock file hash), only the newest stays.
// Superseded entries otherwise sit in the 10 GB repo quota until GitHub evicts
// the least recently used ones, which are the rarely used mobile entries.
// Only main's entries (refs/heads/main) of the Cargo (rust-cache), mise and Bun
// download families are considered; every other key and ref is left alone.
//
//   bun scripts/prune-caches.ts [--dry-run]     (needs gh, GH_TOKEN, GH_REPO)
export type CacheEntry = { id: number; key: string; ref: string; createdAt: string };

const MAIN = "refs/heads/main";
const FAMILIES = [
  /^(v0-rust-.+)-[0-9a-f]{8}$/, // Swatinem/rust-cache: ...-<env hash>-<Cargo.lock hash>
  /^(mise-v1-.+)-[0-9a-f]{64}$/, // jdx/mise-action: ...-<mise.toml hash>
  /^(bun-[A-Za-z]+)-[0-9a-f]{64}$/, // the setup action's Bun downloads: ...-<bun.lock hash>
];

/** The key without its trailing lock hash, or null for a key this script never touches. */
export function cachePrefix(key: string): string | null {
  for (const re of FAMILIES) {
    const m = re.exec(key);
    if (m) return m[1]!;
  }
  return null;
}

/** The entries to delete: on main, per prefix, all but the newest. */
export function planPrune(entries: CacheEntry[]): CacheEntry[] {
  const groups = new Map<string, CacheEntry[]>();
  for (const e of entries) {
    if (e.ref !== MAIN) continue;
    const prefix = cachePrefix(e.key);
    if (prefix === null) continue;
    groups.set(prefix, [...(groups.get(prefix) ?? []), e]);
  }
  const doomed: CacheEntry[] = [];
  for (const group of groups.values()) {
    group.sort((a, b) => Date.parse(b.createdAt) - Date.parse(a.createdAt));
    doomed.push(...group.slice(1));
  }
  return doomed;
}

function gh(args: string[]): string {
  const p = Bun.spawnSync(["gh", ...args], { stdout: "pipe", stderr: "inherit" });
  if (p.exitCode !== 0) throw new Error(`gh ${args.join(" ")} failed (${p.exitCode})`);
  return p.stdout.toString();
}

if (import.meta.main) {
  const dryRun = process.argv.includes("--dry-run");
  const listed = JSON.parse(
    gh(["cache", "list", "--ref", MAIN, "--limit", "1000", "--json", "id,key,ref,createdAt,sizeInBytes"]),
  ) as (CacheEntry & { sizeInBytes: number })[];
  const doomed = planPrune(listed);
  let freed = 0;
  for (const e of doomed) {
    const size = listed.find((l) => l.id === e.id)!.sizeInBytes;
    console.log(`${dryRun ? "would delete" : "delete"} ${e.key} (${Math.round(size / 1048576)} MB)`);
    if (!dryRun) gh(["cache", "delete", String(e.id)]);
    freed += size;
  }
  console.log(`${doomed.length} superseded entries, ${Math.round(freed / 1048576)} MB`);
}
