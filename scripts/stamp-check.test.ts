// The PR check that keeps stamp edits out of pull requests (scripts/stamp-check.ts).
import { describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { STAMP_FILES, stampEdits } from "./stamp-check";

const repo = () => {
  const dir = mkdtempSync(join(tmpdir(), "stampcheck-"));
  const sh = (...a: string[]) => {
    const r = Bun.spawnSync(["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", ...a], { cwd: dir });
    if (r.exitCode !== 0) throw new Error(r.stderr.toString());
    return r.stdout.toString().trim();
  };
  const put = (p: string, t: string) => {
    mkdirSync(dirname(join(dir, p)), { recursive: true });
    writeFileSync(join(dir, p), t);
  };
  sh("init", "-q", "-b", "main");
  put("a.txt", "1");
  for (const f of STAMP_FILES) put(f, "0");
  sh("add", "-A");
  sh("commit", "-qm", "chore: init");
  return { dir, sh, put };
};

describe("stampEdits", () => {
  test("lists every stamp file a branch changed versus the merge base", () => {
    const { dir, sh, put } = repo();
    sh("checkout", "-qb", "pr");
    put("a.txt", "2");
    put("apps/web/inputs.sha256", "1");
    sh("add", "-A");
    sh("commit", "-qm", "feat: x");
    expect(stampEdits(dir, "main")).toEqual(["apps/web/inputs.sha256"]);
  });
  test("a branch that leaves the stamps alone passes", () => {
    const { dir, sh, put } = repo();
    sh("checkout", "-qb", "pr");
    put("a.txt", "2");
    sh("commit", "-qam", "feat: x");
    expect(stampEdits(dir, "main")).toEqual([]);
  });
  test("the bot's commits on main, which the branch has not merged, are not the branch's edit", () => {
    const { dir, sh, put } = repo();
    sh("checkout", "-qb", "pr");
    put("a.txt", "2");
    sh("commit", "-qam", "feat: x");
    sh("checkout", "-q", "main");
    put("apps/ios/bridge.sha256", "bot");
    sh("commit", "-qam", "chore(ios): restamp");
    sh("checkout", "-q", "pr");
    expect(stampEdits(dir, "main")).toEqual([]);
  });
  test("main itself passes, including right after a stamp commit", () => {
    const { dir, sh, put } = repo();
    put("apps/server/inputs.sha256", "bot");
    sh("commit", "-qam", "chore(server): restamp");
    expect(stampEdits(dir, "main")).toEqual([]);
  });
  test("staged edits count too", () => {
    const { dir, sh, put } = repo();
    put("apps/android/bridge.sha256", "x");
    sh("add", "-A");
    expect(stampEdits(dir, "main")).toEqual(["apps/android/bridge.sha256"]);
  });
  test("restoring the stamp from the base (staged, as the hint says) passes", () => {
    const { dir, sh, put } = repo();
    sh("checkout", "-qb", "pr");
    put("apps/web/inputs.sha256", "edit");
    sh("commit", "-qam", "feat: x");
    sh("checkout", "main", "--", "apps/web/inputs.sha256");
    expect(stampEdits(dir, "main")).toEqual([]);
  });
  test("restoring to the merge base when main has moved on passes", () => {
    const { dir, sh, put } = repo();
    sh("checkout", "-qb", "pr");
    put("apps/web/inputs.sha256", "edit");
    sh("commit", "-qam", "feat: x");
    sh("checkout", "-q", "main");
    put("apps/web/inputs.sha256", "bot");
    sh("commit", "-qam", "chore(web): restamp");
    sh("checkout", "-q", "pr");
    sh("checkout", "pr~1", "--", "apps/web/inputs.sha256");
    expect(stampEdits(dir, "main")).toEqual([]);
  });
  test("a merge of main carrying a newer bot stamp passes, even before the merge commit", () => {
    const { dir, sh, put } = repo();
    sh("checkout", "-qb", "pr");
    put("a.txt", "2");
    put("apps/server/inputs.sha256", "edit");
    sh("commit", "-qam", "feat: x");
    sh("checkout", "-q", "main");
    put("apps/server/inputs.sha256", "bot");
    sh("commit", "-qam", "chore(server): restamp");
    sh("checkout", "-q", "pr");
    sh("merge", "--no-commit", "--no-ff", "-X", "theirs", "main");
    expect(stampEdits(dir, "main")).toEqual([]);
  });
  test("a stamp that matches neither the base nor the merge base still fails", () => {
    const { dir, sh, put } = repo();
    sh("checkout", "-qb", "pr");
    put("apps/web/inputs.sha256", "edit");
    sh("commit", "-qam", "feat: x");
    expect(stampEdits(dir, "main")).toEqual(["apps/web/inputs.sha256"]);
  });
  test("a missing base ref skips (nothing to compare with)", () => {
    const { dir } = repo();
    expect(stampEdits(dir, "origin/main")).toEqual([]);
  });
});

describe("wiring", () => {
  const root = join(import.meta.dir, "..");
  test("lint:stamps is a mise task and an hk step", async () => {
    const mise = Bun.TOML.parse(await Bun.file(join(root, "mise.toml")).text()) as any;
    expect(mise.tasks["lint:stamps"].run).toBe("bun scripts/stamp-check.ts");
    expect(await Bun.file(join(root, "hk.pkl")).text()).toContain('check = "mise run lint:stamps"');
  });
});
