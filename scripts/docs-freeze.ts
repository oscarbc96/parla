#!/usr/bin/env bun
/**
 * Freezes the docs of a new release line without a human step
 * (.github/workflows/docs-freeze.yml runs this on a push to main that touches
 * the release manifest or the protocol version).
 *
 *   bun scripts/docs-freeze.ts plan --before <sha> --after <sha> [--out <file>]
 *       compare the release manifest and PROTOCOL_VERSION at the two commits
 *       and print (or write) the lines to freeze, as JSON
 *   bun scripts/docs-freeze.ts plan --section <s> --id <i> --ref <r> [--refresh] [--out <file>]
 *       the manual form (workflow_dispatch): validate the line and plan it
 *   bun scripts/docs-freeze.ts apply --plan <file> --repo <owner/name> --base <oid>
 *       one pull request per freeze, through the GitHub API (the commit is
 *       made with createCommitOnBranch, so GitHub signs it); the token comes
 *       from GITHUB_TOKEN. Never merges.
 *
 * A component starts a new line when its version changes to a plain X.Y.0
 * (no pre-release suffix; a patch release or a beta never freezes):
 *   "."                        -> desktop  X.Y
 *   "apps/server"              -> server   X.Y
 *   "apps/ios", "apps/android" -> mobile   the higher X.Y of the two apps
 *   "plugins/client/<id>"      -> plugins  the highest X.Y of all client plugins
 *   "apps/web"                 -> skipped: its page is part of the Desktop
 *                                 section, which follows the desktop line
 * and a PROTOCOL_VERSION bump freezes `protocol` at the new number. The
 * snapshot is taken from the `after` commit (the Release PR merge commit that
 * release-please tags). A line already listed in versions.json is skipped,
 * unless a manual run passes --refresh. Tested by scripts/docs-freeze.test.ts.
 */
import { cpSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";
import { createSnapshot, docsFromRef, readVersionLists } from "../site/scripts/docs-version";
import { compareIds, idPattern, lineLabel, readSections } from "../site/src/lib/docs-versions";
import { arg, git, has, rejectUnknownFlags } from "./lib";

export interface Freeze {
  section: string;
  id: string;
  /** Git ref whose docs are snapshotted. */
  ref: string;
}

export interface DecideInput {
  /** Manifest before the push; null when there is no before (a new branch). */
  before: Record<string, string> | null;
  after: Record<string, string>;
  beforeProtocol: number;
  afterProtocol: number;
  /** Lines already listed in versions.json, per section. */
  existing: Record<string, string[]>;
  ref: string;
  refresh?: boolean;
}

const PLAIN = /^(\d+)\.(\d+)\.(\d+)$/;
const xy = (v: string) => v.split(".").slice(0, 2).join(".");
const highest = (ids: string[]) => ids.reduce((a, b) => (compareIds(a, b) >= 0 ? a : b));

export function parseProtocolVersion(src: string): number {
  const m = /pub const PROTOCOL_VERSION: u32 = (\d+);/.exec(src);
  return m ? Number(m[1]) : 0;
}

/** The lines a push starts, with a reason for every component that did not. */
export function decide(i: DecideInput): { freezes: Freeze[]; skips: string[] } {
  const freezes: Freeze[] = [];
  const skips: string[] = [];
  if (i.before === null) return { freezes, skips: ["no before commit: nothing to compare"] };
  const add = (section: string, id: string, why: string) => {
    if (freezes.some((f) => f.section === section && f.id === id)) return;
    if (!i.refresh && i.existing[section]?.includes(id)) {
      skips.push(`${section} ${id}: already frozen (${why})`);
      return;
    }
    freezes.push({ section, id, ref: i.ref });
  };
  const lineOf = (names: string[]): string =>
    highest(names.map((n) => i.after[n]).filter((v): v is string => !!v && PLAIN.test(v)).map(xy));
  for (const [name, version] of Object.entries(i.after)) {
    if (i.before[name] === version) continue;
    const m = PLAIN.exec(version);
    if (!m) {
      skips.push(`${name} ${version}: pre-release or not X.Y.Z`);
      continue;
    }
    if (m[3] !== "0") {
      skips.push(`${name} ${version}: patch release`);
      continue;
    }
    if (name === ".") add("desktop", xy(version), name);
    else if (name === "apps/server") add("server", xy(version), name);
    else if (name === "apps/ios" || name === "apps/android") {
      add("mobile", lineOf(["apps/ios", "apps/android"]), name);
    } else if (name.startsWith("plugins/client/")) {
      const plugins = Object.keys(i.after).filter((n) => n.startsWith("plugins/client/"));
      add("plugins", lineOf(plugins), name);
    } else if (name === "apps/web") {
      skips.push(`${name} ${version}: no docs section of its own (part of Desktop)`);
    } else skips.push(`${name} ${version}: no docs section`);
  }
  if (i.afterProtocol > i.beforeProtocol) add("protocol", String(i.afterProtocol), "PROTOCOL_VERSION");
  return { freezes, skips };
}

const ZEROS = /^0+$/;
const show = (root: string, sha: string, path: string): string | null => {
  try {
    return git(["show", `${sha}:${path}`], { cwd: root });
  } catch {
    return null;
  }
};
const MANIFEST = ".release-please-manifest.json";
const PROTOCOL_SRC = "crates/core/protocol/src/lib.rs";

/** Plan a push: the manifest and protocol version at `before` against `after`. */
export function planPush(root: string, before: string, after: string) {
  const siteRoot = join(root, "site");
  const existing = readVersionLists(siteRoot);
  if (ZEROS.test(before)) return decide({ before: null, after: {}, beforeProtocol: 0, afterProtocol: 0, existing, ref: after });
  const read = (sha: string) => JSON.parse(show(root, sha, MANIFEST) ?? "{}") as Record<string, string>;
  const proto = (sha: string) => parseProtocolVersion(show(root, sha, PROTOCOL_SRC) ?? "");
  return decide({
    before: read(before),
    after: read(after),
    beforeProtocol: proto(before),
    afterProtocol: proto(after),
    existing,
    ref: after,
  });
}

/** Plan a manual run: validate the line; an already frozen line needs `refresh`. */
export function planManual(
  root: string,
  o: { section: string; id: string; ref: string; refresh?: boolean },
): { freezes: Freeze[]; skips: string[] } {
  const siteRoot = join(root, "site");
  const sections = readSections(siteRoot).map((s) => s.id);
  if (!sections.includes(o.section)) throw new Error(`unknown docs section "${o.section}": expected one of ${sections.join(", ")}`);
  if (!idPattern(o.section).test(o.id)) throw new Error(`invalid docs version "${o.id}" for section "${o.section}"`);
  if (!o.ref) throw new Error("a manual freeze needs a ref");
  if (!o.refresh && readVersionLists(siteRoot)[o.section]?.includes(o.id)) {
    return { freezes: [], skips: [`${o.section} ${o.id}: already frozen (pass refresh to redo it)`] };
  }
  return { freezes: [{ section: o.section, id: o.id, ref: o.ref }], skips: [] };
}

const SNAPSHOTS = "site/content/versions/";
const VERSIONS = "site/content/versions.json";

/** The CI app may write only snapshots and the version list. */
export function assertFreezePaths(paths: string[]): void {
  const bad = paths.filter(
    (p) => p !== VERSIONS && !(p.startsWith(SNAPSHOTS) && !p.split("/").some((s) => s === ".." || s === "." || s === "")),
  );
  if (bad.length) throw new Error(`a docs freeze may write only ${SNAPSHOTS}* and ${VERSIONS}; refused: ${bad.join(", ")}`);
}

function walk(dir: string): string[] {
  return readdirSync(dir).flatMap((n) => {
    const p = join(dir, n);
    return statSync(p).isDirectory() ? walk(p) : [p];
  });
}

/**
 * The files a freeze writes, repo path to content, built in a temp copy of
 * `site/content` so the checkout is untouched. `docsDir` overrides the docs
 * taken from the freeze's git ref (tests).
 */
export function buildFiles(siteRoot: string, f: Freeze, docsDir?: string): Record<string, string> {
  const tmp = mkdtempSync(join(tmpdir(), "parla-docs-freeze-"));
  try {
    cpSync(join(siteRoot, "content"), join(tmp, "content"), { recursive: true });
    const docs = docsDir ?? docsFromRef(siteRoot, f.ref);
    createSnapshot(tmp, f.section, f.id, docs);
    const out: Record<string, string> = {};
    for (const p of [...walk(join(tmp, "content/versions", f.section, f.id)), join(tmp, "content/versions.json")]) {
      out[`site/${relative(tmp, p).split("\\").join("/")}`] = readFileSync(p, "utf8");
    }
    return out;
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
}

export const title = (f: Freeze) => `chore(docs): freeze the ${f.section} ${lineLabel(f.section, f.id)} docs`;

/** A body that fills every section of .github/pull_request_template.md. */
export function prBody(f: Freeze): string {
  const label = lineLabel(f.section, f.id);
  const na = (r: string) => `N/A: ${r}`;
  return `## Summary

Freezes the ${f.section} ${label} docs as a snapshot under \`site/content/versions/${f.section}/${f.id}/\` and lists the line in \`site/content/versions.json\`. Made by the Docs freeze workflow from \`${f.ref}\`, the commit that started the line. Review the snapshot, then squash merge.

## Plan task or issue

${na("opened by the Docs freeze workflow")}

## Type of change (pick one)

- [ ] \`feat\`: new user-facing feature
- [ ] \`fix\`: bug fix
- [ ] \`perf\`: performance improvement
- [ ] \`docs\`: user docs (site)
- [ ] \`refactor\`: no behaviour change
- [ ] \`test\`: tests only
- [ ] \`ci\`: CI and workflows
- [ ] \`build\`: build, packaging, dependencies
- [x] \`chore\`: research, tooling
- [ ] \`revert\`: reverts an earlier change

## User-visible change

The docs site gains the ${f.section} ${label} line, served beside the working docs.

## Screenshots and visual diff

${na("no UI files, a docs snapshot under site/content")}

## Performance

${na("no hot path changes, a docs snapshot")}

## Tests

- [ ] Tests added or updated for every behaviour change ${na("a generated docs snapshot")}
- [ ] Failing-first evidence (link or paste): ${na("a generated docs snapshot")}
- [ ] UI change: view test, \`ui_testing\` scenario with visual baselines for every platform, e2e step for a user flow ${na("no UI change")}
- [ ] Hot path: \`perf_budget.toml\` ceilings kept or deliberately changed (say why in Performance) ${na("no hot path change")}

## Docs and translations

- [ ] User docs: \`site/content/docs/*.mdx\` **and** every translation (\`*.<locale>.mdx\`, \`meta.<locale>.json\`, \`src/i18n\`) ${na("a snapshot of existing docs, already translated")}
- [ ] App catalogs (\`crates/**/i18n/*.ftl\`, \`apps/desktop/i18n/*.ftl\`) updated in every locale ${na("no app text change")}
- [ ] Docs updated (\`docs/\`, \`site/content/docs/\`) if behaviour, design or a budget changed ${na("no behaviour change")}
- [ ] Provider docs (\`docs/providers/<codename>/\`) if endpoints, events or fixtures changed ${na("no provider change")}
- [ ] \`AGENTS.md\` and \`CONTRIBUTING.md\` if the workflow changed ${na("no workflow change")}

## Checks run locally

- [ ] \`mise run build\` ${na("generated by the Docs freeze workflow; CI runs the checks")}
- [ ] \`mise run lint\` ${na("generated by the Docs freeze workflow; CI runs the checks")}
- [ ] \`mise run test\` ${na("generated by the Docs freeze workflow; CI runs the checks")}
- [ ] \`mise run test:repo\` (repo tooling tests) ${na("no tooling change")}
- [ ] \`mise run test:perf\` (hot paths or budgets) ${na("no hot path change")}
- [ ] \`mise run test:visual\` and \`mise run test:e2e\` (UI changes) ${na("no UI change")}
- [ ] \`mise run site:verify\` and \`bun run format\` in \`site/\` (site or docs) ${na("generated by the Docs freeze workflow; CI runs the checks")}
- [ ] \`mise run site:check-translations -- --base origin/main\` (site or docs) ${na("a snapshot of existing docs, already translated")}
- [ ] \`mise run recon:check -- <dir>\` clean (captures or fixtures) ${na("no captures or fixtures")}

## Security, privacy and confidentiality

- [x] No tokens, cookies, real IDs, real names or unredacted captures
- [x] Core stays provider-agnostic (no provider names or types outside \`crates/providers/\` and the \`parla\` registry)
- [x] No employer, its products or internal tools named anywhere (code, docs, commits, this PR)
- [x] No Slack branding, colours, icons, fonts, sounds or screenshots; a provider logo only inside its own crate, to identify it

## Breaking changes and migrations

${na("none, a docs snapshot")}

## Release note

- [x] The title is a Conventional Commit written for users and its type matches the box above
`;
}

export interface ApplyOptions {
  repo: string;
  /** Head oid of main: the new branch starts here and the commit expects it. */
  base: string;
  token: string;
  fetch?: typeof fetch;
  /** The files of a freeze; defaults to buildFiles on this checkout. */
  files?: (f: Freeze) => Record<string, string>;
}

export interface ApplyResult {
  freeze: Freeze;
  status: "opened" | "skipped";
  url?: string;
}

const MUTATION = `mutation($input: CreateCommitOnBranchInput!) {
  createCommitOnBranch(input: $input) { commit { oid } }
}`;

/** One branch, one signed commit and one pull request per freeze. Never merges. */
export async function applyFreezes(freezes: Freeze[], o: ApplyOptions): Promise<ApplyResult[]> {
  const f = o.fetch ?? fetch;
  const headers = { authorization: `Bearer ${o.token}`, "content-type": "application/json", "user-agent": "docs-freeze", accept: "application/vnd.github+json" };
  const api = (path: string, method: string, body?: unknown) =>
    f(`https://api.github.com/repos/${o.repo}${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
  const build = o.files ?? ((x: Freeze) => buildFiles(join(import.meta.dir, "..", "site"), x));
  const out: ApplyResult[] = [];
  for (const fr of freezes) {
    const files = build(fr);
    assertFreezePaths(Object.keys(files));
    const branch = `docs-freeze/${fr.section}-${fr.id}`;
    const ref = await api("/git/refs", "POST", { ref: `refs/heads/${branch}`, sha: o.base });
    if (ref.status === 422) {
      console.log(`${branch}: already exists, a freeze pull request is open; skipped`);
      out.push({ freeze: fr, status: "skipped" });
      continue;
    }
    if (!ref.ok) throw new Error(`create ${branch}: HTTP ${ref.status}`);
    const drop = () => api(`/git/refs/heads/${branch}`, "DELETE").catch(() => undefined);
    try {
      const res = await f("https://api.github.com/graphql", {
        method: "POST",
        headers,
        body: JSON.stringify({
          query: MUTATION,
          variables: {
            input: {
              branch: { repositoryNameWithOwner: o.repo, branchName: branch },
              message: { headline: title(fr), body: `Snapshot of the ${fr.section} docs taken from ${fr.ref}.` },
              expectedHeadOid: o.base,
              fileChanges: {
                additions: Object.entries(files).map(([path, text]) => ({ path, contents: Buffer.from(text).toString("base64") })),
              },
            },
          },
        }),
      });
      if (!res.ok) throw new Error(`GraphQL ${res.status}`);
      const json = (await res.json()) as any;
      if (json.errors?.length) throw new Error(json.errors.map((e: any) => e.message).join("; "));
    } catch (e) {
      await drop();
      throw e;
    }
    const pr = await api("/pulls", "POST", { title: title(fr), head: branch, base: "main", body: prBody(fr) });
    if (!pr.ok) throw new Error(`open the pull request for ${branch}: HTTP ${pr.status}`);
    const url = ((await pr.json()) as any).html_url as string | undefined;
    console.log(`${branch}: ${url ?? "opened"}`);
    out.push({ freeze: fr, status: "opened", url });
  }
  return out;
}

async function main(argv: string[]): Promise<number> {
  const root = join(import.meta.dir, "..");
  const cmd = argv[0];
  const known: Record<string, string[]> = {
    plan: ["--before", "--after", "--section", "--id", "--ref", "--refresh", "--out"],
    apply: ["--plan", "--repo", "--base"],
  };
  if (!(cmd in known)) {
    console.error("usage: docs-freeze.ts plan (--before <sha> --after <sha> | --section <s> --id <i> --ref <r> [--refresh]) [--out <file>] | apply --plan <file> --repo <owner/name> --base <oid>");
    return 2;
  }
  const rest = argv.slice(1);
  // Every option takes a value except --refresh; drop the values, reject what is left.
  rejectUnknownFlags(
    rest.filter((a, i) => !(i > 0 && rest[i - 1] !== "--refresh" && known[cmd].includes(rest[i - 1]!))),
    known[cmd],
    `docs-freeze ${cmd}`,
  );
  if (cmd === "plan") {
    const before = arg(argv, "--before");
    const after = arg(argv, "--after");
    const section = arg(argv, "--section");
    const plan =
      before && after
        ? planPush(root, before, after)
        : planManual(root, { section: section ?? "", id: arg(argv, "--id") ?? "", ref: arg(argv, "--ref") ?? "", refresh: has(argv, "--refresh") });
    for (const s of plan.skips) console.error(`skipped: ${s}`);
    const json = JSON.stringify(plan.freezes, null, 2);
    const out = arg(argv, "--out");
    if (out) writeFileSync(out, `${json}\n`);
    else console.log(json);
    return 0;
  }
  const file = arg(argv, "--plan");
  const repo = arg(argv, "--repo");
  const base = arg(argv, "--base");
  const token = process.env.GITHUB_TOKEN;
  if (!file || !repo || !base || !token) throw new Error("apply needs --plan, --repo, --base and GITHUB_TOKEN");
  const results = await applyFreezes(JSON.parse(readFileSync(file, "utf8")) as Freeze[], { repo, base, token });
  console.log(`${results.filter((r) => r.status === "opened").length} pull request(s) opened, ${results.filter((r) => r.status === "skipped").length} skipped`);
  return 0;
}

if (import.meta.main) process.exit(await main(process.argv.slice(2)));
