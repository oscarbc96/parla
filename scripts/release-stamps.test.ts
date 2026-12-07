// The stamps workflow's logic (scripts/release-stamps.ts): the Conventional
// Commit a restamp is written as, so release-please releases the right
// component for the right reason, and the GitHub API commit chain.
import { describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import {
  applyPlan,
  buildMessage,
  commitsSince,
  onlyStampFiles,
  parseSubject,
  type Commit,
  type PlanEntry,
} from "./release-stamps";

const c = (subject: string, body = "", sha = "a".repeat(40)): Commit => ({ sha, subject, body });

describe("parseSubject", () => {
  test("splits type, scope, breaking mark and summary", () => {
    expect(parseSubject("fix(core): stop a double send (#344)")).toEqual({
      type: "fix",
      scope: "core",
      breaking: false,
      summary: "stop a double send (#344)",
    });
    expect(parseSubject("feat!: drop it")).toEqual({ type: "feat", scope: "", breaking: true, summary: "drop it" });
    expect(parseSubject("not conventional")).toBeNull();
  });
});

describe("buildMessage", () => {
  test("one releasable commit: its type and summary, scoped to the component", () => {
    const m = buildMessage("web", [c("fix(core): stop a double send (#344)", "", "1234567" + "0".repeat(33))]);
    expect(m.headline).toBe("fix(web): stop a double send (#344)");
    expect(m.body).toContain("- 1234567 fix(core): stop a double send (#344)");
  });
  test("the strongest type wins: breaking > feat > fix > perf > other", () => {
    const type = (subjects: string[]) => buildMessage("web", subjects.map((s) => c(s))).headline.split("(")[0];
    expect(type(["chore(x): a", "perf(x): b", "fix(x): c"])).toBe("fix");
    expect(type(["fix(x): c", "feat(x): d", "perf(x): b"])).toBe("feat");
    expect(buildMessage("web", [c("fix(x): c"), c("feat(x)!: d")]).headline).toStartWith("feat(web)!:");
    expect(type(["perf(x): b", "docs(x): a"])).toBe("perf");
  });
  test("a BREAKING CHANGE note in a body makes it breaking", () => {
    const m = buildMessage("server", [c("fix(core): a", "BREAKING CHANGE: the wire changed")]);
    expect(m.headline).toStartWith("fix(server)!:");
  });
  test("nothing releasable is a chore", () => {
    expect(buildMessage("web", [c("docs(x): a"), c("refactor(y): b")]).headline).toBe(
      "chore(web): pick up 2 changes from shared code",
    );
    expect(buildMessage("web", []).headline).toBe("chore(web): refresh the release inputs stamp");
  });
  test("several at the strongest type: a generic summary, every subject in the body", () => {
    const m = buildMessage("web", [c("fix(a): one"), c("fix(b): two"), c("chore(c): three")]);
    expect(m.headline).toBe("fix(web): pick up 3 changes from shared code");
    for (const s of ["fix(a): one", "fix(b): two", "chore(c): three"]) expect(m.body).toContain(s);
  });
  test("exactly one at the strongest type keeps its summary", () => {
    const m = buildMessage("web", [c("feat(a): add the thing"), c("fix(b): two")]);
    expect(m.headline).toBe("feat(web): add the thing");
  });
  test("body lines never read as conventional commits or footers to release-please", () => {
    const m = buildMessage("web", [c("fix(a): one"), c("feat(b): two")]);
    for (const line of m.body.split("\n").filter(Boolean)) {
      expect(line).not.toMatch(/^(feat|fix|perf)(\(|!|:)/);
      expect(line).not.toMatch(/^[\w-]+: /);
    }
    // The last paragraph is plain text, never a footer block.
    const last = m.body.trimEnd().split("\n\n").pop()!;
    expect(last).not.toMatch(/^[-*]/);
  });
});

describe("commitsSince", () => {
  test("lists the commits touching inputs since the last stamp, minus those touching the component itself", () => {
    const dir = mkdtempSync(join(tmpdir(), "stamps-"));
    const sh = (...a: string[]) => {
      const r = Bun.spawnSync(["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", ...a], { cwd: dir });
      if (r.exitCode !== 0) throw new Error(r.stderr.toString());
      return r.stdout.toString().trim();
    };
    const put = (p: string, t: string) => {
      mkdirSync(dirname(join(dir, p)), { recursive: true });
      writeFileSync(join(dir, p), t);
    };
    sh("init", "-q");
    put("lib/a.txt", "1");
    put("app/stamp", "s");
    sh("add", "-A");
    sh("commit", "-qm", "chore: init");
    sh("log", "-1");
    put("lib/a.txt", "2");
    sh("commit", "-qam", "fix(lib): first");
    put("lib/a.txt", "3");
    put("app/code.txt", "x");
    sh("add", "-A");
    sh("commit", "-qm", "feat(app): touches the app too");
    put("other.txt", "x");
    sh("add", "-A");
    sh("commit", "-qm", "docs: unrelated");
    put("lib/a.txt", "4");
    sh("commit", "-qam", "perf(lib): second");
    const got = commitsSince(dir, { stampFiles: ["app/stamp"], ownPaths: ["app"], inputPaths: ["lib"] });
    expect(got.map((x) => x.subject)).toEqual(["perf(lib): second", "fix(lib): first"]);
  });
  test("onlyStampFiles tells a stamp-only head commit from a normal one", () => {
    const dir = mkdtempSync(join(tmpdir(), "stamps-"));
    const sh = (...a: string[]) =>
      Bun.spawnSync(["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", ...a], { cwd: dir });
    sh("init", "-q");
    mkdirSync(join(dir, "app"));
    writeFileSync(join(dir, "app/stamp"), "1");
    writeFileSync(join(dir, "x.txt"), "1");
    sh("add", "-A");
    sh("commit", "-qm", "a");
    expect(onlyStampFiles(dir, "HEAD", ["app/stamp"])).toBe(false);
    writeFileSync(join(dir, "app/stamp"), "2");
    sh("commit", "-qam", "b");
    expect(onlyStampFiles(dir, "HEAD", ["app/stamp"])).toBe(true);
  });
});

describe("applyPlan", () => {
  const plan: PlanEntry[] = [
    { component: "web", headline: "fix(web): a", body: "b", files: { "apps/web/inputs.sha256": "x\n" } },
    { component: "mobile", headline: "chore(mobile): c", body: "d", files: { "apps/ios/bridge.sha256": "y\n", "apps/android/bridge.sha256": "y\n" } },
  ];
  const mk = (replies: any[]) => {
    const calls: any[] = [];
    const f = (async (_url: string, init: any) => {
      calls.push(JSON.parse(init.body));
      return new Response(JSON.stringify(replies.shift()));
    }) as unknown as typeof fetch;
    return { calls, f };
  };
  test("one commit per component, chained on the returned oid, files base64", async () => {
    const { calls, f } = mk([
      { data: { createCommitOnBranch: { commit: { oid: "oid1" } } } },
      { data: { createCommitOnBranch: { commit: { oid: "oid2" } } } },
    ]);
    const r = await applyPlan(plan, { repo: "o/r", branch: "main", headOid: "head0", token: "t", fetch: f });
    expect(r).toEqual({ status: "done", oid: "oid2", commits: 2 });
    expect(calls[0].variables.input.expectedHeadOid).toBe("head0");
    expect(calls[1].variables.input.expectedHeadOid).toBe("oid1");
    expect(calls[0].variables.input.message).toEqual({ headline: "fix(web): a", body: "b" });
    expect(calls[0].variables.input.fileChanges.additions).toEqual([
      { path: "apps/web/inputs.sha256", contents: Buffer.from("x\n").toString("base64") },
    ]);
    expect(calls[1].variables.input.fileChanges.additions.length).toBe(2);
  });
  test("a head mismatch exits quietly: a newer push runs the workflow again", async () => {
    const { f } = mk([{ errors: [{ message: "Expected branch to point to \"head0\" but it did not" }] }]);
    const r = await applyPlan(plan, { repo: "o/r", branch: "main", headOid: "head0", token: "t", fetch: f });
    expect(r.status).toBe("moved");
  });
  test("any other error fails", async () => {
    const { f } = mk([{ errors: [{ message: "Resource not accessible by integration" }] }]);
    await expect(applyPlan(plan, { repo: "o/r", branch: "main", headOid: "h", token: "t", fetch: f })).rejects.toThrow(
      "Resource not accessible",
    );
  });
  test("an empty plan makes no request", async () => {
    const { calls, f } = mk([]);
    expect(await applyPlan([], { repo: "o/r", branch: "main", headOid: "h", token: "t", fetch: f })).toEqual({
      status: "done",
      oid: "h",
      commits: 0,
    });
    expect(calls.length).toBe(0);
  });
});

describe("stamps.yml", () => {
  const text = Bun.file(join(import.meta.dir, "../.github/workflows/stamps.yml")).text();
  test("runs on pushes to main only, serialised, with no write permission for the job token", async () => {
    const wf = Bun.YAML.parse(await text) as any;
    expect(wf.on).toEqual({ push: { branches: ["main"] } });
    expect(wf.permissions).toEqual({});
    expect(wf.concurrency).toEqual({ group: "stamps", "cancel-in-progress": false });
    expect(wf.jobs.stamps.permissions).toEqual({ contents: "read" });
  });
  test("the CI app token is minted only after the plan and only for contents", async () => {
    const steps = (Bun.YAML.parse(await text) as any).jobs.stamps.steps as any[];
    const i = steps.findIndex((s) => s.uses?.startsWith("actions/create-github-app-token@"));
    expect(i).toBeGreaterThan(steps.findIndex((s) => s.id === "plan"));
    expect(steps[i].with["permission-contents"]).toBe("write");
    expect(steps[i].if).toContain("steps.plan.outputs.count");
    // No step before the mint sees a secret.
    expect(JSON.stringify(steps.slice(0, i))).not.toContain("secrets.");
  });
});
