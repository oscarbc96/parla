#!/usr/bin/env bun
/**
 * Keeps the release input stamps current on main, so pull requests never edit
 * them (.github/workflows/stamps.yml runs this on a schedule, batching every
 * merge since the last run).
 *
 * release-please attributes a commit to a component by the paths it touches,
 * and a few components build from code outside their own directory (the
 * browser app, the server, the mobile apps). Each carries a stamp file, a hash
 * of those inputs, so a change to an input changes a file under the component.
 * A stamp written by every pull request conflicted with its neighbours and went
 * stale when two merged together; written on main, after the merges, it
 * cannot.
 *
 *   bun scripts/release-stamps.ts plan [--head <sha>] [--out <file>]
 *       recompute every stamp; print (or write) the commits to make, as JSON
 *   bun scripts/release-stamps.ts guard --plan <file>
 *       fail unless the plan writes only stamp files (the CI app may push
 *       nothing else to main; GitHub cannot enforce it on a user-owned repo)
 *   bun scripts/release-stamps.ts apply --plan <file> --head <sha>
 *       make them on main through the GitHub API (createCommitOnBranch, so
 *       GitHub signs them); GITHUB_TOKEN and GITHUB_REPOSITORY from the env
 *
 * release-please releases for the types its config shows in the changelog
 * (release-please-config.json, not hidden) and for breaking commits, so a
 * restamp is written as a Conventional Commit carrying the strongest type of
 * the commits that changed the inputs since the last restamp, scoped to the
 * component. Tested by scripts/release-stamps.test.ts.
 */
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { arg, git, rejectUnknownFlags } from "./lib";
import { ANDROID_STAMP, IOS_STAMP, STAMP_FILES, STAMP_MARKER } from "./stamp-files";

export { STAMP_MARKER };

export interface Commit {
  sha: string;
  subject: string;
  body: string;
  /** Touched only a whole-repo manifest (Cargo.lock, mise.toml), never the component's own inputs: listed, never releasable. */
  weak?: boolean;
}

export interface PlanEntry {
  component: string;
  headline: string;
  body: string;
  /** Repo-relative stamp file to its new content. */
  files: Record<string, string>;
}

export interface Parsed {
  type: string;
  scope: string;
  breaking: boolean;
  summary: string;
}

export function parseSubject(subject: string): Parsed | null {
  const m = /^([a-z]+)(?:\(([^)]*)\))?(!)?: (.+)$/.exec(subject.trim());
  return m ? { type: m[1], scope: m[2] ?? "", breaking: m[3] === "!", summary: m[4] } : null;
}

/** Commit types release-please lists in the changelog (not hidden), in config order. */
export function releasableTypes(config: { "changelog-sections"?: { type: string; hidden?: boolean }[] }): string[] {
  return (config["changelog-sections"] ?? []).filter((x) => !x.hidden).map((x) => x.type);
}

const CONFIG = JSON.parse(readFileSync(join(import.meta.dir, "..", "release-please-config.json"), "utf8"));
const RELEASABLE = new Set(releasableTypes(CONFIG));
/** feat > fix > perf > revert, then every other visible type; hidden types rank 0. */
const TYPE_RANK: Record<string, number> = { feat: 5, fix: 4, perf: 3, revert: 2 };
const OTHER_VISIBLE = 1;

/** Breaking beats every type, then feat > fix > perf > revert > other visible types; hidden or unparsable is 0. */
function rank(c: Commit): { score: number; releasable: boolean; parsed: Parsed | null } {
  const parsed = parseSubject(c.subject);
  if (!parsed || c.weak) return { score: 0, releasable: false, parsed };
  const breaking = parsed.breaking || /^BREAKING[ -]CHANGE:/m.test(c.body);
  const typed = RELEASABLE.has(parsed.type) ? (TYPE_RANK[parsed.type] ?? OTHER_VISIBLE) : 0;
  return { score: (breaking ? 10 : 0) + typed, releasable: breaking || typed > 0, parsed: { ...parsed, breaking } };
}

/** feat, fix, perf or breaking: the changes a restamp is worth a commit for. A weak commit never is. */
function warrantsStamp(c: Commit): boolean {
  const { parsed } = rank(c);
  return !!parsed && !c.weak && (parsed.breaking || ["feat", "fix", "perf"].includes(parsed.type));
}

/**
 * The Conventional Commit for a restamp of `component`. The headline is the
 * strongest releasable commit among `commits`, scoped to the component (a
 * generic chore when none is releasable).
 * The body lists every commit as `- <sha> <subject>`, which release-please
 * reads as neither a commit nor a footer, then a plain sentence, then each
 * other releasable commit as a nested commit, so a batch keeps one release
 * note per change.
 */
export function buildMessage(component: string, commits: Commit[]): { headline: string; body: string } {
  const ranked = commits.map((c) => ({ c, ...rank(c) }));
  const releasable = ranked.filter((r) => r.releasable);
  const top = releasable.reduce((m, r) => (r.score > m.score ? r : m), releasable[0]);
  const plural = (n: number) => `pick up ${n} ${n === 1 ? "change" : "changes"} from shared code`;
  const title = (p: Parsed) => `${p.type}(${component})${p.breaking ? "!" : ""}: ${p.summary}`;
  let headline: string;
  if (!top) {
    headline =
      commits.length === 0
        ? `chore(${component}): refresh the release inputs stamp`
        : `chore(${component}): ${plural(commits.length)}`;
  } else {
    headline = title(top.parsed!);
  }
  const lines = commits.map((c) => `- ${c.sha.slice(0, 7)} ${c.subject}`);
  const body = [
    lines.length ? `Changes to code the ${component} release builds from:\n\n${lines.join("\n")}` : "",
    `${STAMP_MARKER}, so the release input stamp of the ${component} release matches main.`,
    ...releasable.filter((r) => r !== top).map((r) => `BEGIN_NESTED_COMMIT\n${title(r.parsed!)}\nEND_NESTED_COMMIT`),
  ]
    .filter(Boolean)
    .join("\n\n");
  return { headline, body };
}

/**
 * The commits since the last restamp that touched the inputs and not the
 * component's own files. The base is the last commit that touched the stamp and
 * carries STAMP_MARKER (the workflow's own), so a human edit of a stamp cannot
 * hide pending changes; with no such commit, the last one that touched it.
 * `weakPaths` commits (whole-repo manifests) come back flagged `weak`.
 */
export function commitsSince(
  root: string,
  c: { stampFiles: string[]; ownPaths: string[]; inputPaths: string[]; weakPaths?: string[] },
): Commit[] {
  const last = (extra: string[]) => git(["log", "-1", "--format=%H", ...extra, "--", ...c.stampFiles], { cwd: root }).trim();
  const base = last(["--fixed-strings", `--grep=${STAMP_MARKER}`]) || last([]);
  const range = base ? [`${base}..HEAD`] : ["-n", "20", "HEAD"];
  const log = (paths: string[], fmt: string) =>
    git(["log", `--format=${fmt}`, ...range, "--", ...paths], { cwd: root });
  const own = new Set(log(c.ownPaths, "%H").split("\n").filter(Boolean));
  const strong = new Set(log(c.inputPaths, "%H").split("\n").filter(Boolean));
  const paths = [...c.inputPaths, ...(c.weakPaths ?? [])];
  return log(paths, "%H%x1f%s%x1f%b%x1e")
    .split("\x1e")
    .map((r) => r.replace(/^\n/, ""))
    .filter(Boolean)
    .map((r) => {
      const [sha, subject, body = ""] = r.split("\x1f");
      return { sha, subject, body: body.trim(), ...(strong.has(sha) ? {} : { weak: true }) };
    })
    // release-please's own release commits bump versions the stamps ignore.
    .filter((x) => !own.has(x.sha) && !/^chore(\([^)]*\))?: release /.test(x.subject));
}

export interface Component {
  name: string;
  ownPaths: string[];
  stampFiles: string[];
  inputPaths(root: string): Promise<string[]>;
  /** Whole-repo manifests the stamp also hashes: a commit touching only these never titles a release. */
  weakPaths?: string[];
  contents(root: string): Promise<Record<string, string>>;
}

export async function components(): Promise<Component[]> {
  // Imported late: the web stamp needs cargo only when it is computed.
  const web = await import("./web-input-stamp");
  const server = await import("./server-input-stamp");
  const mobile = await import("./mobile-bridge-stamp");
  const ios = IOS_STAMP;
  const android = ANDROID_STAMP;
  const bridgeInputs = async (root: string) => {
    const i = await mobile.bridgeInputs(root);
    return [...i.crates, ...i.files];
  };
  const only = (file: string) => async (root: string) => {
    const all = await mobile.stampContents(root);
    return { [file]: all[file] };
  };
  return [
    {
      name: "web",
      ownPaths: [web.APP],
      stampFiles: [web.STAMP],
      inputPaths: async (root) => [...web.inputDirs(root), ...web.extraPaths(root)],
      weakPaths: ["Cargo.toml", "Cargo.lock", "mise.toml"],
      contents: async (root) => ({ [web.STAMP]: `${web.stamp(root)}\n` }),
    },
    {
      name: "server",
      ownPaths: [server.APP],
      stampFiles: [server.STAMP],
      inputPaths: async (root) => server.inputDirs(root),
      contents: async (root) => ({ [server.STAMP]: `${server.stamp(root)}\n` }),
    },
    // One component per app: a commit touching the bridge and only one app
    // still releases the other.
    { name: "ios", ownPaths: ["apps/ios"], stampFiles: [ios], inputPaths: bridgeInputs, contents: only(ios) },
    { name: "android", ownPaths: ["apps/android"], stampFiles: [android], inputPaths: bridgeInputs, contents: only(android) },
  ];
}

/**
 * The commits to make: one per component whose stamp is stale and whose inputs
 * changed in a releasable way (warrantsStamp) since its last stamp commit. The
 * others stay stale, and the next such stamp commit lists what was skipped.
 */
export async function plan(root: string): Promise<PlanEntry[]> {
  return planFor(root, await components());
}

export async function planFor(root: string, all: Component[]): Promise<PlanEntry[]> {
  const out: PlanEntry[] = [];
  for (const c of all) {
    const want = await c.contents(root);
    const stale = Object.entries(want).some(([f, text]) => {
      try {
        return readFileSync(join(root, f), "utf8") !== text;
      } catch {
        return true;
      }
    });
    if (!stale) continue;
    const commits = commitsSince(root, {
      stampFiles: c.stampFiles,
      ownPaths: c.ownPaths,
      inputPaths: await c.inputPaths(root),
      weakPaths: c.weakPaths,
    });
    // Backstop: the workflow's own commit left this stamp stale and nothing new explains it, so another
    // refresh would write the same thing again. Stop loudly instead of looping.
    if (commits.length === 0 && headIsStampCommit(root, c.stampFiles)) {
      throw new Error(
        `the ${c.name} stamp is stale right after the stamps workflow's own commit and no input commit explains it; ` +
          "the computed stamp is not converging (a loop), so no further commit is made",
      );
    }
    if (!commits.some(warrantsStamp)) continue;
    out.push({ component: c.name, ...buildMessage(c.name, commits), files: want });
  }
  return out;
}

/** HEAD is a commit the workflow wrote (the marker) that touched one of the stamp files. */
function headIsStampCommit(root: string, stampFiles: string[]): boolean {
  const hit = git(["log", "-1", "--format=%H", "--fixed-strings", `--grep=${STAMP_MARKER}`, "HEAD", "--", ...stampFiles], { cwd: root }).trim();
  return hit !== "" && hit === git(["rev-parse", "HEAD"], { cwd: root }).trim();
}

export interface ApplyOptions {
  repo: string;
  branch: string;
  headOid: string;
  token: string;
  fetch?: typeof fetch;
}

/**
 * The CI app bypasses main's ruleset, and GitHub cannot restrict it to paths on
 * a user-owned repository, so the workflow does: every path a plan writes must
 * be one of STAMP_FILES (exact match, no globbing), or nothing is pushed.
 */
export function assertStampPaths(entries: PlanEntry[]): void {
  const allowed = new Set(STAMP_FILES);
  const bad = entries.flatMap((e) => Object.keys(e.files)).filter((f) => !allowed.has(f));
  if (bad.length) throw new Error(`the CI app may push only stamp files to main; refused: ${bad.join(", ")}`);
}

const MUTATION = `mutation($input: CreateCommitOnBranchInput!) {
  createCommitOnBranch(input: $input) { commit { oid } }
}`;

/**
 * Commits each entry in turn, each on the previous one's oid. A head mismatch
 * means another push landed: stop quietly, the next run recomputes everything.
 */
export async function applyPlan(
  entries: PlanEntry[],
  o: ApplyOptions,
): Promise<{ status: "done" | "moved"; oid: string; commits: number }> {
  assertStampPaths(entries);
  const f = o.fetch ?? fetch;
  let oid = o.headOid;
  let commits = 0;
  for (const e of entries) {
    const res = await f("https://api.github.com/graphql", {
      method: "POST",
      headers: { authorization: `Bearer ${o.token}`, "content-type": "application/json", "user-agent": "stamps" },
      body: JSON.stringify({
        query: MUTATION,
        variables: {
          input: {
            branch: { repositoryNameWithOwner: o.repo, branchName: o.branch },
            message: { headline: e.headline, body: e.body },
            expectedHeadOid: oid,
            fileChanges: {
              additions: Object.entries(e.files).map(([path, text]) => ({
                path,
                contents: Buffer.from(text).toString("base64"),
              })),
            },
          },
        },
      }),
    });
    if (!res.ok && res.status !== 200) throw new Error(`GraphQL ${res.status}`);
    const json = (await res.json()) as any;
    if (json.errors?.length) {
      const msg = json.errors.map((x: any) => x.message).join("; ");
      if (/expected branch to point to|expectedHeadOid/i.test(msg)) return { status: "moved", oid, commits };
      throw new Error(msg);
    }
    oid = json.data.createCommitOnBranch.commit.oid;
    commits++;
  }
  return { status: "done", oid, commits };
}

async function main(argv: string[]): Promise<number> {
  const root = join(import.meta.dir, "..");
  const cmd = argv[0];
  const known: Record<string, string[]> = { plan: ["--head", "--out"], apply: ["--plan", "--head"], guard: ["--plan"] };
  if (!(cmd in known)) {
    console.error("usage: release-stamps.ts plan [--head <sha>] [--out <file>] | guard --plan <file> | apply --plan <file> --head <sha>");
    return 2;
  }
  // Every option here takes a value; drop the values, reject what is left.
  const rest = argv.slice(1);
  rejectUnknownFlags(rest.filter((a, i) => !(i > 0 && known[cmd].includes(rest[i - 1]))), known[cmd], `release-stamps ${cmd}`);
  if (cmd === "plan") {
    const head = arg(argv, "--head");
    if (head && git(["rev-parse", "HEAD"], { cwd: root }).trim() !== head) throw new Error(`checkout is not ${head}`);
    const json = JSON.stringify(await plan(root), null, 2);
    const out = arg(argv, "--out");
    if (out) writeFileSync(out, `${json}\n`);
    else console.log(json);
    return 0;
  }
  if (cmd === "guard") {
    const file = arg(argv, "--plan");
    if (!file) throw new Error("guard needs --plan");
    const entries = JSON.parse(readFileSync(file, "utf8")) as PlanEntry[];
    assertStampPaths(entries);
    console.log(`guard: ${entries.length} commit(s), stamp files only`);
    return 0;
  }
  if (cmd === "apply") {
    const file = arg(argv, "--plan");
    const head = arg(argv, "--head");
    const token = process.env.GITHUB_TOKEN;
    const repo = process.env.GITHUB_REPOSITORY;
    if (!file || !head || !token || !repo) throw new Error("apply needs --plan, --head, GITHUB_TOKEN and GITHUB_REPOSITORY");
    const entries = JSON.parse(readFileSync(file, "utf8")) as PlanEntry[];
    const r = await applyPlan(entries, { repo, branch: "main", headOid: head, token });
    console.log(
      r.status === "moved"
        ? `main moved on after ${r.commits} commit(s); the next run redoes the rest`
        : `${r.commits} stamp commit(s) on main${r.commits ? `, now ${r.oid}` : ""}`,
    );
    return 0;
  }
  throw new Error("unreachable");
}

if (import.meta.main) process.exit(await main(process.argv.slice(2)));
