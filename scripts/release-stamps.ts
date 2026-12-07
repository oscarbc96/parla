#!/usr/bin/env bun
/**
 * Keeps the release input stamps current on main, so pull requests never edit
 * them (.github/workflows/stamps.yml runs this on every push to main).
 *
 * release-please attributes a commit to a component by the paths it touches,
 * and a few components build from code outside their own directory (the
 * browser app, the server, the mobile apps). Each carries a stamp file, a hash
 * of those inputs, so a change to an input changes a file under the component.
 * A stamp written by every pull request conflicted with its neighbours and went
 * stale when two merged together; written once per push to main, after the
 * merge, it cannot.
 *
 *   bun scripts/release-stamps.ts plan [--head <sha>] [--out <file>]
 *       recompute every stamp; print (or write) the commits to make, as JSON
 *   bun scripts/release-stamps.ts apply --plan <file> --head <sha>
 *       make them on main through the GitHub API (createCommitOnBranch, so
 *       GitHub signs them); GITHUB_TOKEN and GITHUB_REPOSITORY from the env
 *
 * release-please releases only for feat, fix, perf and breaking commits, so a
 * restamp is written as a Conventional Commit carrying the strongest type of
 * the commits that changed the inputs since the last restamp, scoped to the
 * component. Tested by scripts/release-stamps.test.ts.
 */
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { arg, git } from "./lib";

export interface Commit {
  sha: string;
  subject: string;
  body: string;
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

const TYPE_RANK: Record<string, number> = { feat: 3, fix: 2, perf: 1 };

/** Breaking beats every type, then feat > fix > perf; anything else (or unparsable) is 0. */
function rank(c: Commit): { score: number; parsed: Parsed | null } {
  const parsed = parseSubject(c.subject);
  if (!parsed) return { score: 0, parsed };
  const breaking = parsed.breaking || /^BREAKING[ -]CHANGE:/m.test(c.body);
  return { score: (breaking ? 10 : 0) + (TYPE_RANK[parsed.type] ?? 0), parsed: { ...parsed, breaking } };
}

/**
 * The Conventional Commit for a restamp of `component`. The headline carries
 * the strongest type among `commits` (chore when none is releasable) and, when
 * exactly one commit has it, that commit's summary; otherwise a generic one.
 * The body lists every commit as `- <sha> <subject>`, which release-please
 * reads as neither a commit nor a footer, and ends with a plain sentence.
 */
export function buildMessage(component: string, commits: Commit[]): { headline: string; body: string } {
  const ranked = commits.map((c) => ({ c, ...rank(c) }));
  const top = Math.max(0, ...ranked.map((r) => r.score));
  const winners = top > 0 ? ranked.filter((r) => r.score === top) : [];
  let headline: string;
  if (winners.length === 0) {
    headline =
      commits.length === 0
        ? `chore(${component}): refresh the release inputs stamp`
        : `chore(${component}): pick up ${commits.length} ${commits.length === 1 ? "change" : "changes"} from shared code`;
  } else {
    const p = winners[0].parsed!;
    const bang = top >= 10 ? "!" : "";
    const summary = winners.length === 1 ? p.summary : `pick up ${commits.length} changes from shared code`;
    headline = `${p.type}(${component})${bang}: ${summary}`;
  }
  const lines = commits.map((c) => `- ${c.sha.slice(0, 7)} ${c.subject}`);
  const body = [
    lines.length ? `Changes to code the ${component} release builds from:\n\n${lines.join("\n")}` : "",
    `Written by the stamps workflow after a push to main, so the release input stamp of the ${component} release matches main.`,
  ]
    .filter(Boolean)
    .join("\n\n");
  return { headline, body };
}

/** The commits since the last change to the stamp that touched the inputs and not the component's own files. */
export function commitsSince(
  root: string,
  c: { stampFiles: string[]; ownPaths: string[]; inputPaths: string[] },
): Commit[] {
  const base = git(["log", "-1", "--format=%H", "--", ...c.stampFiles], { cwd: root }).trim();
  const range = base ? [`${base}..HEAD`] : ["-n", "20", "HEAD"];
  const log = (paths: string[], fmt: string) =>
    git(["log", `--format=${fmt}`, ...range, "--", ...paths], { cwd: root });
  const own = new Set(log(c.ownPaths, "%H").split("\n").filter(Boolean));
  return log(c.inputPaths, "%H%x1f%s%x1f%b%x1e")
    .split("\x1e")
    .map((r) => r.replace(/^\n/, ""))
    .filter(Boolean)
    .map((r) => {
      const [sha, subject, body = ""] = r.split("\x1f");
      return { sha, subject, body: body.trim() };
    })
    // release-please's own release commits bump versions the stamps ignore.
    .filter((x) => !own.has(x.sha) && !/^chore(\([^)]*\))?: release /.test(x.subject));
}

/** True when `rev` changed files and every one is a stamp file (the workflow's own commit). */
export function onlyStampFiles(root: string, rev: string, stampFiles: string[]): boolean {
  const files = git(["diff-tree", "--no-commit-id", "--name-only", "-r", "--root", rev], { cwd: root })
    .split("\n")
    .filter(Boolean);
  return files.length > 0 && files.every((f) => stampFiles.includes(f));
}

export interface Component {
  name: string;
  ownPaths: string[];
  stampFiles: string[];
  inputPaths(root: string): Promise<string[]>;
  contents(root: string): Promise<Record<string, string>>;
}

async function components(): Promise<Component[]> {
  // Imported late: the web stamp needs cargo only when it is computed.
  const web = await import("./web-input-stamp");
  const server = await import("./server-input-stamp");
  const mobile = await import("./mobile-bridge-stamp");
  return [
    {
      name: "web",
      ownPaths: [web.APP],
      stampFiles: [web.STAMP],
      inputPaths: async (root) => [...web.inputDirs(root), ...web.extraPaths(root), "Cargo.toml", "Cargo.lock", "mise.toml"],
      contents: async (root) => ({ [web.STAMP]: `${web.stamp(root)}\n` }),
    },
    {
      name: "server",
      ownPaths: [server.APP],
      stampFiles: [server.STAMP],
      inputPaths: async (root) => server.inputDirs(root),
      contents: async (root) => ({ [server.STAMP]: `${server.stamp(root)}\n` }),
    },
    {
      name: "mobile",
      ownPaths: ["apps/ios", "apps/android"],
      stampFiles: mobile.STAMP_FILES,
      inputPaths: async (root) => {
        const i = await mobile.bridgeInputs(root);
        return [...i.crates, ...i.files];
      },
      contents: async (root) => mobile.stampContents(root),
    },
  ];
}

/** The commits to make: one per component whose stamp is stale, none after the workflow's own commit. */
export async function plan(root: string): Promise<PlanEntry[]> {
  const all = await components();
  if (onlyStampFiles(root, "HEAD", all.flatMap((c) => c.stampFiles))) return [];
  const out: PlanEntry[] = [];
  for (const c of all) {
    const want = await c.contents(root);
    const stale = Object.fromEntries(
      Object.entries(want).filter(([f, text]) => {
        try {
          return readFileSync(join(root, f), "utf8") !== text;
        } catch {
          return true;
        }
      }),
    );
    if (Object.keys(stale).length === 0) continue;
    const commits = commitsSince(root, {
      stampFiles: c.stampFiles,
      ownPaths: c.ownPaths,
      inputPaths: await c.inputPaths(root),
    });
    out.push({ component: c.name, ...buildMessage(c.name, commits), files: want });
  }
  return out;
}

export interface ApplyOptions {
  repo: string;
  branch: string;
  headOid: string;
  token: string;
  fetch?: typeof fetch;
}

const MUTATION = `mutation($input: CreateCommitOnBranchInput!) {
  createCommitOnBranch(input: $input) { commit { oid } }
}`;

/**
 * Commits each entry in turn, each on the previous one's oid. A head mismatch
 * means another push landed: stop quietly, that push runs the workflow again.
 */
export async function applyPlan(
  entries: PlanEntry[],
  o: ApplyOptions,
): Promise<{ status: "done" | "moved"; oid: string; commits: number }> {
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
  if (cmd === "plan") {
    const head = arg(argv, "--head");
    if (head && git(["rev-parse", "HEAD"], { cwd: root }).trim() !== head) throw new Error(`checkout is not ${head}`);
    const json = JSON.stringify(await plan(root), null, 2);
    const out = arg(argv, "--out");
    if (out) writeFileSync(out, `${json}\n`);
    else console.log(json);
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
        ? `main moved on after ${r.commits} commit(s); the newer push runs this again`
        : `${r.commits} stamp commit(s) on main${r.commits ? `, now ${r.oid}` : ""}`,
    );
    return 0;
  }
  console.error("usage: release-stamps.ts plan [--head <sha>] [--out <file>] | apply --plan <file> --head <sha>");
  return 2;
}

if (import.meta.main) process.exit(await main(process.argv.slice(2)));
