// The stamps workflow's logic (scripts/release-stamps.ts): the Conventional
// Commit a restamp is written as, so release-please releases the right
// component for the right reason, and the GitHub API commit chain.
import { describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { SERVER_STAMP, STAMP_FILES } from "./stamp-files";
import {
  STAMP_MARKER,
  applyPlan,
  assertStampPaths,
  buildMessage,
  commitsSince,
  components,
  parseSubject,
  planFor,
  releasableTypes,
  type Commit,
  type Component,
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
  test("the releasable types come from release-please-config.json, hidden ones excluded", () => {
    const cfg = JSON.parse(readFileSync(join(import.meta.dir, "../release-please-config.json"), "utf8"));
    expect([...releasableTypes(cfg)].sort()).toEqual(["docs", "feat", "fix", "perf", "revert"]);
    expect([...releasableTypes({ "changelog-sections": [{ type: "x", section: "X" }, { type: "y", section: "Y", hidden: true }] })]).toEqual(["x"]);
  });
  test("rank: breaking > feat > fix > perf > revert > other visible types > hidden", () => {
    const type = (subjects: string[]) => buildMessage("web", subjects.map((s) => c(s))).headline.split("(")[0];
    expect(type(["docs(x): a", "revert(x): b"])).toBe("revert");
    expect(type(["revert(x): a", "perf(x): b"])).toBe("perf");
    expect(type(["refactor(x): a", "docs(x): b"])).toBe("docs");
    expect(buildMessage("web", [c("docs(x): a"), c("refactor(x): b")]).headline).toBe("docs(web): a");
  });
  test("the strongest type wins: breaking > feat > fix > perf > other", () => {
    const type = (subjects: string[]) => buildMessage("web", subjects.map((s) => c(s))).headline.split("(")[0];
    expect(type(["chore(x): a", "perf(x): b", "fix(x): c"])).toBe("fix");
    expect(type(["fix(x): c", "feat(x): d", "perf(x): b"])).toBe("feat");
    expect(buildMessage("web", [c("fix(x): c"), c("feat(x)!: d")]).headline).toStartWith("feat(web)!:");
    expect(type(["perf(x): b", "docs(x): a"])).toBe("perf");
    expect(type(["chore(x)!: b", "feat(x): a"])).toBe("chore");
  });
  test("a BREAKING CHANGE note in a body makes it breaking", () => {
    const m = buildMessage("server", [c("fix(core): a", "BREAKING CHANGE: the wire changed")]);
    expect(m.headline).toStartWith("fix(server)!:");
  });
  test("nothing releasable is a chore", () => {
    expect(buildMessage("web", [c("ci(x): a"), c("refactor(y): b")]).headline).toBe(
      "chore(web): pick up 2 changes from shared code",
    );
    expect(buildMessage("web", []).headline).toBe("chore(web): refresh the release inputs stamp");
  });
  const nested = (body: string) => [...body.matchAll(/^BEGIN_NESTED_COMMIT\n(.*)\nEND_NESTED_COMMIT$/gm)].map((m) => m[1]);
  test("several releasable commits: each keeps its release note, the strongest as the headline, the rest nested", () => {
    const m = buildMessage("web", [c("fix(a): one"), c("feat(b): two"), c("chore(c): three"), c("fix(d)!: four")]);
    expect(m.headline).toBe("fix(web)!: four");
    // release-please reads each nested block as a changelog entry of its own.
    expect(nested(m.body)).toEqual(["fix(web): one", "feat(web): two"]);
    for (const s of ["fix(a): one", "feat(b): two", "chore(c): three"]) expect(m.body).toContain(s);
  });
  test("the single releasable commit keeps its summary, whatever else is listed", () => {
    const m = buildMessage("web", [c("feat(a): add the thing"), c("chore(b): two")]);
    expect(m.headline).toBe("feat(web): add the thing");
    expect(nested(m.body)).toEqual([]);
  });
  test("a releasable commit is not lost when a breaking non-release type wins", () => {
    const m = buildMessage("web", [c("chore(x)!: drop it"), c("fix(y): real fix")]);
    expect(m.headline).toBe("chore(web)!: drop it");
    expect(nested(m.body)).toEqual(["fix(web): real fix"]);
    expect(buildMessage("web", [c("chore(x)!: drop it"), c("refactor: z")]).headline).toBe("chore(web)!: drop it");
  });
  test("weak and hidden commits are never nested", () => {
    const w: Commit = { ...c("feat(x): unrelated"), weak: true };
    expect(nested(buildMessage("web", [c("fix(a): one"), w, c("ci(b): two")]).body)).toEqual([]);
  });
  test("weak commits (whole-repo manifests) never title the release", () => {
    const w = (subject: string): Commit => ({ ...c(subject), weak: true });
    expect(buildMessage("web", [w("feat(x): unrelated")]).headline).toBe("chore(web): pick up 1 change from shared code");
    expect(buildMessage("web", [w("feat(x): unrelated"), c("fix(y): real")]).headline).toBe("fix(web): real");
  });
  test("body lines outside nested blocks never read as conventional commits or footers to release-please", () => {
    const m = buildMessage("web", [c("fix(a): one"), c("feat(b): two")]);
    const outside = m.body.replace(/^BEGIN_NESTED_COMMIT\n[\s\S]*?^END_NESTED_COMMIT$/gm, "").trimEnd();
    for (const line of outside.split("\n").filter(Boolean)) {
      expect(line).not.toMatch(/^(feat|fix|perf)(\(|!|:)/);
      expect(line).not.toMatch(/^[\w-]+: /); // git trailer `token: value`
      expect(line).not.toMatch(/^[\w-]+ #/); // git trailer `token #value`
      expect(line).not.toMatch(/BREAKING[ -]CHANGE/i);
    }
    // The last paragraph is plain text, never a footer block.
    const last = outside.split("\n\n").pop()!;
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
  const repo = () => {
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
    return { dir, sh, put };
  };
  test("the base is the last stamp commit written by the workflow, not a human edit of the stamp", () => {
    const { dir, sh, put } = repo();
    put("lib/a.txt", "1");
    put("app/stamp", "s");
    sh("add", "-A");
    sh("commit", "-qm", "chore: init");
    put("lib/a.txt", "2");
    sh("commit", "-qam", "fix(lib): pending");
    put("app/stamp", "s2");
    sh("commit", "-qam", "chore: stamp", "-m", `${STAMP_MARKER} of the app release matches main.`);
    put("lib/a.txt", "3");
    sh("commit", "-qam", "feat(lib): after the bot");
    put("lib/a.txt", "4");
    put("app/stamp", "human");
    sh("commit", "-qam", "chore(lib): a human stamp edit");
    const got = commitsSince(dir, { stampFiles: ["app/stamp"], ownPaths: ["app"], inputPaths: ["lib"] });
    // The human edit touches the component itself, so it is left out; the pending commit before it is not lost.
    expect(got.map((x) => x.subject)).toEqual(["feat(lib): after the bot"]);
  });
  test("commits touching only weak paths come back marked weak", () => {
    const { dir, sh, put } = repo();
    put("lib/a.txt", "1");
    put("Cargo.lock", "1");
    put("app/stamp", "s");
    sh("add", "-A");
    sh("commit", "-qm", "chore: init");
    put("Cargo.lock", "2");
    sh("commit", "-qam", "feat(other): lock churn");
    put("lib/a.txt", "2");
    sh("commit", "-qam", "fix(lib): real");
    put("lib/a.txt", "3");
    put("Cargo.lock", "3");
    sh("commit", "-qam", "perf(lib): both");
    const got = commitsSince(dir, { stampFiles: ["app/stamp"], ownPaths: ["app"], inputPaths: ["lib"], weakPaths: ["Cargo.lock"] });
    expect(got.map((x) => [x.subject, !!x.weak])).toEqual([
      ["perf(lib): both", false],
      ["fix(lib): real", false],
      ["feat(other): lock churn", true],
    ]);
  });
});

describe("components", () => {
  test("ios and android are separate, each with its own stamp and own paths", async () => {
    const all = await components();
    const by = Object.fromEntries(all.map((x) => [x.name, x]));
    expect(by.mobile).toBeUndefined();
    expect(by.ios.ownPaths).toEqual(["apps/ios"]);
    expect(by.ios.stampFiles).toEqual(["apps/ios/bridge.sha256"]);
    expect(by.android.ownPaths).toEqual(["apps/android"]);
    expect(by.android.stampFiles).toEqual(["apps/android/bridge.sha256"]);
  });
  test("the web inputs keep the whole-repo manifests weak, not strong", async () => {
    const web = (await components()).find((x) => x.name === "web")!;
    expect(web.weakPaths).toEqual(["Cargo.toml", "Cargo.lock", "mise.toml"]);
    expect(await web.inputPaths(join(import.meta.dir, ".."))).not.toContain("Cargo.lock");
    // A cold `cargo metadata` (CI) takes far longer than bun's 5 s default.
  }, 600_000);
});

describe("planFor", () => {
  const setup = (stamp: string) => {
    const dir = mkdtempSync(join(tmpdir(), "stamps-"));
    const sh = (...a: string[]) => {
      const r = Bun.spawnSync(["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", ...a], { cwd: dir });
      if (r.exitCode !== 0) throw new Error(r.stderr.toString());
    };
    sh("init", "-q");
    mkdirSync(join(dir, "app"));
    mkdirSync(join(dir, "lib"));
    writeFileSync(join(dir, "lib/a.txt"), "1");
    writeFileSync(join(dir, "app/stamp"), "old\n");
    sh("add", "-A");
    sh("commit", "-qm", "fix(lib): a");
    writeFileSync(join(dir, "app/stamp"), stamp);
    sh("commit", "-qam", "chore: stamp");
    const comp: Component = {
      name: "app",
      ownPaths: ["app"],
      stampFiles: ["app/stamp"],
      inputPaths: async () => ["lib"],
      contents: async () => ({ "app/stamp": "fresh\n" }),
    };
    return { dir, comp };
  };
  test("a head that touched only stamp files plans nothing once the stamp is current: no loop", async () => {
    const { dir, comp } = setup("fresh\n");
    expect(await planFor(dir, [comp])).toEqual([]);
  });
  test("a stale stamp with no input commit since the last stamp is left alone", async () => {
    const { dir, comp } = setup("human edit\n");
    expect(await planFor(dir, [comp])).toEqual([]);
  });
});

describe("planFor releasable filter", () => {
  const run = async (commits: { subject: string; body?: string; file?: string }[]) => {
    const dir = mkdtempSync(join(tmpdir(), "stamps-"));
    const sh = (...a: string[]) => {
      const r = Bun.spawnSync(["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", ...a], { cwd: dir });
      if (r.exitCode !== 0) throw new Error(r.stderr.toString());
    };
    sh("init", "-q");
    mkdirSync(join(dir, "app"));
    mkdirSync(join(dir, "lib"));
    writeFileSync(join(dir, "lib/a.txt"), "0");
    writeFileSync(join(dir, "app/stamp"), "old\n");
    sh("add", "-A");
    sh("commit", "-qm", "chore: init");
    commits.forEach((x, i) => {
      writeFileSync(join(dir, x.file ?? "lib/a.txt"), `${i + 1}`);
      sh("add", "-A");
      sh("commit", "-qm", x.subject, ...(x.body ? ["-m", x.body] : []));
    });
    return planFor(dir, [
      {
        name: "app",
        ownPaths: ["app"],
        stampFiles: ["app/stamp"],
        inputPaths: async () => ["lib"],
        weakPaths: ["Cargo.lock"],
        contents: async () => ({ "app/stamp": "fresh\n" }),
      },
    ]);
  };
  test("chore, refactor, test, ci, docs and revert changes add no stamp", async () => {
    const subjects = ["chore(deps): a", "refactor(x): b", "test(x): c", "ci(x): d", "docs(x): e", "revert(x): f", "not conventional"];
    expect(await run(subjects.map((subject) => ({ subject })))).toEqual([]);
  });
  test("a releasable commit on a whole-repo manifest only adds no stamp", async () => {
    expect(await run([{ subject: "feat(other): lock churn", file: "Cargo.lock" }])).toEqual([]);
  });
  for (const x of [
    { subject: "feat(x): a" },
    { subject: "fix(x): a" },
    { subject: "perf(x): a" },
    { subject: "refactor(x)!: a" },
    { subject: "chore(x): a", body: "BREAKING CHANGE: the wire changed" },
  ]) {
    test(`${x.subject}${x.body ? " with a BREAKING CHANGE note" : ""} adds a stamp, listing the quiet commits too`, async () => {
      const got = await run([{ subject: "chore(y): quiet" }, x]);
      expect(got.map((e) => e.component)).toEqual(["app"]);
      expect(got[0].body).toContain("chore(y): quiet");
    });
  }
});

describe("planFor loop backstop", () => {
  const mk = (stamp: string) => {
    const dir = mkdtempSync(join(tmpdir(), "stamps-"));
    const sh = (...a: string[]) => {
      const r = Bun.spawnSync(["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", ...a], { cwd: dir });
      if (r.exitCode !== 0) throw new Error(r.stderr.toString());
    };
    sh("init", "-q");
    mkdirSync(join(dir, "app"));
    mkdirSync(join(dir, "lib"));
    writeFileSync(join(dir, "lib/a.txt"), "1");
    writeFileSync(join(dir, "app/stamp"), "old\n");
    sh("add", "-A");
    sh("commit", "-qm", "fix(lib): a");
    writeFileSync(join(dir, "app/stamp"), stamp);
    sh("commit", "-qam", "chore(app): refresh", "-m", `${STAMP_MARKER}, so it matches main.`);
    const comp: Component = {
      name: "app",
      ownPaths: ["app"],
      stampFiles: ["app/stamp"],
      inputPaths: async () => ["lib"],
      contents: async () => ({ "app/stamp": "fresh\n" }),
    };
    return { dir, comp };
  };
  test("a stale stamp right after the workflow's own commit, with no input commits, fails instead of refreshing again", async () => {
    const { dir, comp } = mk("different\n");
    await expect(planFor(dir, [comp])).rejects.toThrow(/loop|not converg/i);
  });
  test("a current stamp after the workflow's own commit plans nothing", async () => {
    const { dir, comp } = mk("fresh\n");
    expect(await planFor(dir, [comp])).toEqual([]);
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
  test("batches on a schedule (and by hand), never per push, serialised, with no write permission for the job token", async () => {
    const wf = Bun.YAML.parse(await text) as any;
    // A push trigger meant up to one bot commit per component for every merge (PAR-150).
    expect(Object.keys(wf.on).sort()).toEqual(["schedule", "workflow_dispatch"]);
    expect(wf.on.schedule).toEqual([{ cron: "37 4,16 * * *" }]);
    expect(wf.permissions).toEqual({});
    expect(wf.concurrency).toEqual({ group: "stamps", "cancel-in-progress": false });
    expect(wf.jobs.stamps.permissions).toEqual({ contents: "read" });
  });
  test("a hung checkout times out after a few minutes and is retried once", async () => {
    // Run 52170536805: Checkout hung until the 30 minute job timeout, so #1106 missed its stamp.
    const steps = (Bun.YAML.parse(await text) as any).jobs.stamps.steps as any[];
    const [first, second, ...more] = steps.filter((s) => s.uses?.startsWith("actions/checkout@"));
    expect(more).toEqual([]);
    expect(first["timeout-minutes"]).toBeLessThanOrEqual(5);
    expect(first["continue-on-error"]).toBe(true);
    expect(second.if).toBe(`steps.${first.id}.outcome == 'failure'`);
    expect(second["timeout-minutes"]).toBeLessThanOrEqual(5);
    expect(second["continue-on-error"]).toBeUndefined();
    expect(second.uses).toBe(first.uses);
    expect(second.with).toEqual(first.with);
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

describe("the stamp scripts reject an unknown flag", () => {
  const dir = join(import.meta.dir, "..");
  for (const script of ["web-input-stamp", "server-input-stamp", "mobile-bridge-stamp"]) {
    test(`${script} --check exits non-zero with a message and writes nothing`, () => {
      const r = Bun.spawnSync(["bun", `scripts/${script}.ts`, "--check"], { cwd: dir });
      expect(r.exitCode).not.toBe(0);
      expect(r.stderr.toString()).toContain("unknown option --check");
      expect(r.stdout.toString()).not.toContain("wrote");
    });
  }
  test("mobile:bridge-stamp forwards its arguments, so a flag after -- reaches the check", () => {
    expect(readFileSync(join(dir, "mise-tasks/mobile/bridge-stamp"), "utf8")).toContain('bun scripts/mobile-bridge-stamp.ts "$@"');
  });
  test("release-stamps rejects an unknown subcommand or flag before doing anything", () => {
    for (const args of [["apply", "--dry-run"], ["plan", "--dry-run"], ["bogus"], ["apply", "--plan", "x", "--head", "y", "--force"]]) {
      const r = Bun.spawnSync(["bun", "scripts/release-stamps.ts", ...args], { cwd: dir, env: { ...process.env, GITHUB_TOKEN: "t", GITHUB_REPOSITORY: "o/r" } });
      expect(r.exitCode).toBe(2);
      expect(r.stderr.toString()).toMatch(/unknown|usage/);
    }
  });
});

describe("the CI app pushes only stamp files to main", () => {
  const entry = (files: Record<string, string>): PlanEntry => ({ component: "x", headline: "h", body: "b", files });
  test("the allowed paths are exactly the stamp files under apps/", () => {
    expect([...STAMP_FILES].sort()).toEqual(
      ["apps/android/bridge.sha256", "apps/ios/bridge.sha256", "apps/server/inputs.sha256", "apps/web/inputs.sha256"],
    );
    for (const f of STAMP_FILES) expect(f).toMatch(/^apps\/[a-z]+\/(inputs|bridge)\.sha256$/);
  });
  test("every planned stamp file passes", () => {
    expect(() => assertStampPaths([entry(Object.fromEntries(STAMP_FILES.map((f) => [f, "x\n"])))])).not.toThrow();
  });
  test("any other path is refused, naming it", () => {
    expect(() => assertStampPaths([entry({ "apps/web/inputs.sha256": "x", ".github/workflows/ci.yml": "x" })])).toThrow(
      ".github/workflows/ci.yml",
    );
    expect(() => assertStampPaths([entry({ "apps/web/../../Cargo.toml": "x" })])).toThrow("Cargo.toml");
  });
  test("applyPlan refuses before any request", async () => {
    let calls = 0;
    const f = (async () => {
      calls++;
      return new Response("{}");
    }) as unknown as typeof fetch;
    await expect(
      applyPlan([entry({ "mise.toml": "x" })], { repo: "o/r", branch: "main", headOid: "h", token: "t", fetch: f }),
    ).rejects.toThrow("mise.toml");
    expect(calls).toBe(0);
  });
  test("stamps.yml runs the guard before every push made with the app token", async () => {
    const wf = Bun.YAML.parse(await Bun.file(join(import.meta.dir, "../.github/workflows/stamps.yml")).text()) as any;
    const steps = wf.jobs.stamps.steps as any[];
    const pushes = steps.flatMap((s, i) => (JSON.stringify(s.env ?? {}).includes("steps.app.outputs.token") ? [i] : []));
    expect(pushes.length).toBeGreaterThan(0);
    const mint = steps.findIndex((s) => s.uses?.startsWith("actions/create-github-app-token@"));
    for (const i of pushes) {
      const g = steps.findIndex((s) => /release-stamps\.ts guard\b/.test(s.run ?? ""));
      expect(g).toBeGreaterThan(-1);
      expect(g).toBeLessThan(i);
      // The guard needs no token: it runs before the mint, so it cannot be skipped by a minted one.
      expect(g).toBeLessThan(mint);
      expect(steps[g].if).toBe(steps[i].if);
    }
  });
  test("no other workflow pushes to main with the app token (release-please pushes release branches)", async () => {
    const dir = join(import.meta.dir, "../.github/workflows");
    const users = [...new Bun.Glob("*.yml").scanSync(dir)].filter((f) =>
      readFileSync(join(dir, f), "utf8").includes("PARLA_CI_APP_PRIVATE_KEY"),
    );
    expect(users.sort()).toEqual(["beta.yml", "docs-freeze.yml", "release.yml", "stamps.yml"]);
  });
});

describe("code outside a component's folder", () => {
  const config = JSON.parse(readFileSync(join(import.meta.dir, "../release-please-config.json"), "utf8"));
  const contributing = readFileSync(join(import.meta.dir, "../CONTRIBUTING.md"), "utf8");
  const releases = contributing.slice(contributing.indexOf("\n## Releases"), contributing.indexOf("\n### Docs freeze"));

  test("a fix only in crates/server/* moves the server stamp and plans a server commit", async () => {
    const dir = mkdtempSync(join(tmpdir(), "stamps-"));
    const sh = (...a: string[]) => {
      const r = Bun.spawnSync(["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", ...a], { cwd: dir });
      if (r.exitCode !== 0) throw new Error(r.stderr.toString());
    };
    const put = (p: string, t: string) => {
      mkdirSync(dirname(join(dir, p)), { recursive: true });
      writeFileSync(join(dir, p), t);
    };
    const server = (await components()).find((c) => c.name === "server")!;
    sh("init", "-q");
    put("apps/server/Cargo.toml", '[package]\nname="s"\n[dependencies]\nstore={path="../../crates/server/store"}\n');
    put("crates/server/store/Cargo.toml", '[package]\nname="store"\n');
    put("crates/server/store/src/lib.rs", "// one\n");
    sh("add", "-A");
    put(SERVER_STAMP, (await server.contents(dir))[SERVER_STAMP]);
    sh("add", "-A");
    sh("commit", "-qm", "chore: init");
    expect(await planFor(dir, [server])).toEqual([]);
    put("crates/server/store/src/lib.rs", "// two\n");
    sh("commit", "-qam", "fix(server): only a library crate");
    const [entry] = await planFor(dir, [server]);
    expect(entry.headline).toBe("fix(server): only a library crate");
    expect(Object.keys(entry.files)).toEqual([SERVER_STAMP]);
  });
  test("every component that builds outside its folder has a stamp component, and the desktop leaves its code out", async () => {
    const stamped = (await components()).map((c) => c.ownPaths[0]).sort();
    expect(stamped).toEqual(["apps/android", "apps/ios", "apps/server", "apps/web"]);
    for (const c of await components()) {
      expect(c.stampFiles.every((f) => f.startsWith(`${c.ownPaths[0]}/`)), c.name).toBe(true);
    }
    for (const p of [...stamped, "crates/server", "crates/mobile"]) expect(config.packages["."]["exclude-paths"]).toContain(p);
  });
  test("CONTRIBUTING 'Releases' says which paths count for every component", () => {
    const table = releases.slice(releases.indexOf("| Component | Paths that count |"));
    for (const pkg of Object.values<any>(config.packages)) {
      expect(table, pkg.component).toContain(`\n| \`${pkg.component}\` |`);
    }
    const row = (name: string) => table.split("\n").find((l) => l.startsWith(`| \`${name}\` |`)) ?? "";
    expect(row("server")).toContain("`crates/server/*`");
    expect(row("server")).toContain(`\`${SERVER_STAMP}\``);
    expect(row("web")).toContain("`apps/web/inputs.sha256`");
    expect(row("ios")).toContain("`crates/mobile/ffi`");
    expect(row("android")).toContain("`crates/mobile/ffi`");
  });
  test("CONTRIBUTING 'Releases' says to run Stamps and wait before merging a release PR", () => {
    expect(releases.replace(/\s+/g, " ")).toContain(
      "run `Stamps` (`gh workflow run stamps.yml`) and wait for its commit before merging a release PR of `server`, `web`, `ios` or `android`",
    );
  });
});
