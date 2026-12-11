/**
 * The beta channel's helpers (.github/workflows/beta.yml, CONTRIBUTING.md "Releases").
 *
 *   bun scripts/release-beta.ts plan [--pr-title <t>]   print version= and tag= for the next beta
 *   bun scripts/release-beta.ts version <x.y.z-beta.n>  rewrite Cargo.toml and Cargo.lock in place
 *   bun scripts/release-beta.ts prune --releases <json> [--tags <file>] [--keep 10] [--current <tag>] [--runs <json>]
 *                                                       print the beta tags to delete, one per line
 *   bun scripts/release-beta.ts notes [--sha <sha>]     print the release notes for the next beta
 *
 * Beta tags are `desktop-v<X.Y.Z>-beta.<N>`, X.Y.Z being the version
 * release-please is about to cut (its open release PR) or the manifest version
 * plus a patch bump.
 */
import { readFileSync, writeFileSync } from "node:fs";
import { arg, git, repoRoot } from "./lib";

export const BETA_TAG = /^desktop-v(\d+)\.(\d+)\.(\d+)-beta\.(\d+)$/;
const STABLE_TAG = /^desktop-v(\d+)\.(\d+)\.(\d+)$/;
const PR_TITLE = /^chore(?:\([^)]*\))?: release desktop (\d+)\.(\d+)\.(\d+)$/;

type Triple = [number, number, number];
const cmp = (a: number[], b: number[]) => {
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    const d = (a[i] ?? 0) - (b[i] ?? 0);
    if (d !== 0) return d;
  }
  return 0;
};
const triple = (v: string): Triple => v.split(".").map(Number) as Triple;

/** X.Y.Z of the next beta: the open desktop release PR's version, else the manifest version plus a patch bump. */
export function nextBase(manifestVersion: string, releasePrTitle?: string): string {
  const current = triple(manifestVersion);
  const bumped: Triple = [current[0], current[1], current[2] + 1];
  const m = (releasePrTitle ?? "").trim().match(PR_TITLE);
  if (m) {
    const fromPr: Triple = [Number(m[1]), Number(m[2]), Number(m[3])];
    if (cmp(fromPr, current) > 0) return fromPr.join(".");
  }
  return bumped.join(".");
}

/** `desktop-v<base>-beta.<N>`, N one above the highest existing for that base (malformed tags ignored). */
export function nextBeta(base: string, existingTags: string[]): string {
  let max = 0;
  for (const t of existingTags) {
    const m = t.match(BETA_TAG);
    if (m && `${m[1]}.${m[2]}.${m[3]}` === base) max = Math.max(max, Number(m[4]));
  }
  return `desktop-v${base}-beta.${max + 1}`;
}

/**
 * Mirrors release-please-config.json for ".": `[workspace.package] version` in
 * Cargo.toml and every source-less `[[package]]` in Cargo.lock whose version is
 * not 0.0.0, except gpui-fast and gpui-fast-web. Everything else is byte-identical.
 */
export function setVersion(cargoToml: string, cargoLock: string, version: string): { cargoToml: string; cargoLock: string } {
  const tl = cargoToml.split("\n");
  let inSection = false;
  let done = false;
  for (let i = 0; i < tl.length && !done; i++) {
    const line = tl[i]!;
    if (/^\[.*\]\s*$/.test(line)) inSection = line.trim() === "[workspace.package]";
    else if (inSection && /^version\s*=\s*"[^"]*"/.test(line)) {
      tl[i] = line.replace(/^(version\s*=\s*)"[^"]*"/, `$1"${version}"`);
      done = true;
    }
  }
  if (!done) throw new Error("no [workspace.package] version in Cargo.toml");

  const ll = cargoLock.split("\n");
  const flush = (start: number, end: number) => {
    let name = "";
    let vi = -1;
    let ver = "";
    let source = false;
    for (let i = start; i < end; i++) {
      const l = ll[i]!;
      let m: RegExpMatchArray | null;
      if ((m = l.match(/^name = "(.*)"$/))) name = m[1]!;
      else if ((m = l.match(/^version = "(.*)"$/))) {
        vi = i;
        ver = m[1]!;
      } else if (l.startsWith("source = ")) source = true;
    }
    if (vi >= 0 && !source && ver !== "0.0.0" && name !== "gpui-fast" && name !== "gpui-fast-web") {
      ll[vi] = `version = "${version}"`;
    }
  };
  let start = -1;
  for (let i = 0; i < ll.length; i++) {
    if (ll[i] === "[[package]]") {
      if (start >= 0) flush(start, i);
      start = i;
    }
  }
  if (start >= 0) flush(start, ll.length);
  return { cargoToml: tl.join("\n"), cargoLock: ll.join("\n") };
}

export interface ReleaseRef {
  tag_name: string;
  created_at: string;
  draft: boolean;
  prerelease: boolean;
}

/**
 * The beta tags to delete: every beta (from the releases and from `tags`, the
 * orphans a failed run left without a release) except the newest `keep` by semver
 * and `current`, the tag just created, which is never pruned even if it sorts low.
 */
export function pruneList(releases: ReleaseRef[], keep = 10, tags: string[] = [], current?: string): string[] {
  const betas = new Set<string>();
  for (const t of [...releases.map((r) => r.tag_name), ...tags]) if (BETA_TAG.test(t)) betas.add(t);
  const key = (t: string) => t.match(BETA_TAG)!.slice(1).map(Number);
  return [...betas]
    .sort((a, b) => cmp(key(b), key(a)))
    .slice(Math.max(0, keep))
    .filter((t) => t !== current);
}

export interface BuildRun {
  head_branch: string;
  status: string;
  conclusion: string | null;
}

/**
 * Draft betas that will never publish: every release-build run of the tag
 * finished, none succeeded (a superseded pending run ends cancelled). A draft
 * with no run yet or a run still going is kept, and so is `current`.
 */
export function deadDrafts(releases: ReleaseRef[], runs: BuildRun[], current?: string): string[] {
  return releases
    .filter((r) => r.draft && BETA_TAG.test(r.tag_name) && r.tag_name !== current)
    .map((r) => r.tag_name)
    .filter((tag) => {
      const mine = runs.filter((run) => run.head_branch === tag);
      return mine.length > 0 && mine.every((run) => run.status === "completed" && run.conclusion !== "success");
    });
}

/** The tag the next beta's notes start from: the newest beta, else the newest stable desktop tag. */
export function previousTag(tags: string[]): string | undefined {
  const betas = tags.filter((t) => BETA_TAG.test(t));
  const pick = (list: string[], re: RegExp) =>
    list.sort((a, b) => cmp(a.match(re)!.slice(1).map(Number), b.match(re)!.slice(1).map(Number))).pop();
  return pick(betas, BETA_TAG) ?? pick(tags.filter((t) => STABLE_TAG.test(t)), STABLE_TAG);
}

export function notes(subjects: string[], since: string | undefined): string {
  const kept = subjects.filter((s) => s.trim() && !/^chore(\([^)]*\))?: (release |version )/.test(s) && !s.startsWith("chore(beta):"));
  const head = "Beta build of the latest `main`. It may be unstable; stable releases are on the latest release.";
  const range = since ? `Changes since ${since}:` : "Recent changes:";
  return [head, "", kept.length ? range : "No user-facing changes since the previous beta.", ...kept.map((s) => `- ${s}`), ""].join("\n");
}

function main(argv: string[]) {
  const [cmd, ...rest] = argv;
  const root = repoRoot();
  const tags = () => git(["tag", "--list", "desktop-v*"], { cwd: root }).split("\n").filter(Boolean);
  switch (cmd) {
    case "plan": {
      const manifest = JSON.parse(readFileSync(`${root}/.release-please-manifest.json`, "utf8"));
      const base = nextBase(manifest["."], arg(rest, "--pr-title"));
      const tag = nextBeta(base, tags());
      console.log(`version=${tag.replace(/^desktop-v/, "")}`);
      console.log(`tag=${tag}`);
      return;
    }
    case "version": {
      const v = rest[0];
      if (!v || !/^\d+\.\d+\.\d+-beta\.\d+$/.test(v)) throw new Error("usage: version <x.y.z-beta.n>");
      const t = `${root}/Cargo.toml`;
      const l = `${root}/Cargo.lock`;
      const out = setVersion(readFileSync(t, "utf8"), readFileSync(l, "utf8"), v);
      writeFileSync(t, out.cargoToml);
      writeFileSync(l, out.cargoLock);
      return;
    }
    case "prune": {
      const file = arg(rest, "--releases");
      if (!file) throw new Error("usage: prune --releases <json> [--tags <file>] [--keep 10] [--current <tag>] [--runs <json>]");
      const releases = JSON.parse(readFileSync(file, "utf8")) as ReleaseRef[];
      const tf = arg(rest, "--tags");
      const orphans = tf ? readFileSync(tf, "utf8").split("\n").filter(Boolean) : [];
      const rf = arg(rest, "--runs");
      const runs = rf ? (JSON.parse(readFileSync(rf, "utf8")) as BuildRun[]) : [];
      const current = arg(rest, "--current");
      const old = pruneList(releases, Number(arg(rest, "--keep") ?? 10), orphans, current);
      for (const t of new Set([...old, ...deadDrafts(releases, runs, current)])) console.log(t);
      return;
    }
    case "notes": {
      const prev = previousTag(tags());
      const sha = arg(rest, "--sha") ?? "HEAD";
      const range = prev ? [`${prev}..${sha}`] : ["-n", "20", sha];
      const subjects = git(["log", "--no-merges", "--format=%s", ...range], { cwd: root }).split("\n");
      process.stdout.write(notes(subjects, prev));
      return;
    }
    default:
      throw new Error("usage: release-beta.ts plan|version|prune|notes");
  }
}

if (import.meta.main) {
  try {
    main(process.argv.slice(2));
  } catch (e) {
    console.error(String((e as Error).message ?? e));
    process.exit(1);
  }
}
