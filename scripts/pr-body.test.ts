import { describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { git } from "./lib";
import {
  changedFiles,
  checkPrBody,
  isHotPath,
  isUiPath,
  sections,
  stripComments,
} from "./pr-body";

const root = join(import.meta.dir, "..");
const template = readFileSync(
  join(root, ".github/pull_request_template.md"),
  "utf8",
);
const good = readFileSync(
  join(import.meta.dir, "fixtures/pr-body-good.md"),
  "utf8",
);
const title = "feat(components): pin messages in a channel";

const check = (body: string, changed: string[] = [], t = title) =>
  checkPrBody({ body, title: t, changed });

describe("parsing", () => {
  test("strips HTML comments, including multi-line ones", () => {
    expect(stripComments("a<!-- x\ny -->b")).toBe("ab");
  });
  test("splits level-two sections", () => {
    const s = sections("## One\nx\n## Two\n\ny\n");
    expect([...s.keys()]).toEqual(["One", "Two"]);
    expect(s.get("Two")?.trim()).toBe("y");
  });
});

describe("the template itself", () => {
  test("an unfilled template fails on every required section", () => {
    const e = check(template);
    for (const name of [
      "Summary",
      "Plan task or issue",
      "Type of change (pick one)",
      "User-visible change",
      "Screenshots and visual diff",
      "Performance",
    ]) {
      expect(e.some((m) => m.startsWith(`${name}:`))).toBe(true);
    }
  });
  test("a filled body passes", () => {
    expect(check(good)).toEqual([]);
  });
});

describe("sections", () => {
  test("missing section", () => {
    const body = good.replace(/## Performance[\s\S]*?(?=## Tests)/, "");
    expect(check(body)).toContainEqual(
      expect.stringContaining("Performance: missing section"),
    );
  });
  test("empty section (only comments)", () => {
    const body = good.replace(
      /## Summary\n[\s\S]*?(?=## Plan)/,
      "## Summary\n\n<!-- fill this -->\n\n",
    );
    expect(check(body)).toContainEqual("Summary: empty; fill it in");
  });
  test("bare N/A without a reason fails", () => {
    const body = good.replace(
      /## Plan task or issue\n[\s\S]*?(?=## Type)/,
      "## Plan task or issue\n\nN/A\n\n",
    );
    expect(check(body)).toContainEqual(
      expect.stringContaining('Plan task or issue: "N/A" needs a reason'),
    );
  });
  test("N/A with a reason passes", () => {
    const body = good.replace(
      /## Plan task or issue\n[\s\S]*?(?=## Type)/,
      "## Plan task or issue\n\nN/A: owner request, no plan task\n\n",
    );
    expect(check(body)).toEqual([]);
  });
});

describe("checkboxes", () => {
  test("an unticked box without N/A fails", () => {
    const body = good.replace(
      "- [x] `mise run build`",
      "- [ ] `mise run build`",
    );
    expect(check(body)).toContainEqual(
      expect.stringContaining(
        'Checks run locally: unticked box needs "N/A: <reason>"',
      ),
    );
  });
  test("an unticked box with N/A and a reason passes", () => {
    const body = good.replace(
      "- [x] `mise run build`",
      "- [ ] `mise run build` N/A: docs only",
    );
    expect(check(body)).toEqual([]);
  });
  test("an unticked box with an empty N/A fails", () => {
    const body = good.replace(
      "- [x] `mise run build`",
      "- [ ] `mise run build` N/A:",
    );
    expect(check(body).length).toBe(1);
  });
  test("upper-case X counts as ticked", () => {
    const body = good.replace(
      "- [x] `mise run build`",
      "- [X] `mise run build`",
    );
    expect(check(body)).toEqual([]);
  });
});

describe("type of change", () => {
  test("needs exactly one ticked box", () => {
    const body = good.replace("- [x] `feat`", "- [ ] `feat`");
    expect(check(body)).toContainEqual(
      "Type of change (pick one): tick exactly one box (found 0)",
    );
  });
  test("must match the PR title type", () => {
    expect(check(good, [], "fix(components): pin messages")).toContainEqual(
      expect.stringContaining("ticked `feat` but the title type is `fix`"),
    );
  });
  test("title must be a Conventional Commit", () => {
    expect(check(good, [], "Pin messages")).toContainEqual(
      expect.stringContaining("Title: not a Conventional Commit"),
    );
  });
  test("breaking title needs a filled breaking section", () => {
    const body = good.replace(
      /## Breaking changes and migrations\n[\s\S]*?(?=## Release note)/,
      "## Breaking changes and migrations\n\nN/A: nothing breaks\n\n",
    );
    expect(check(body, [], "feat(components)!: pin messages")).toContainEqual(
      expect.stringContaining(
        "Breaking changes and migrations: the title has `!`",
      ),
    );
  });
});

describe("UI evidence", () => {
  const noShots = good.replace(
    /## Screenshots and visual diff\n[\s\S]*?(?=## Performance)/,
    "## Screenshots and visual diff\n\nN/A: no UI change\n\n",
  );
  test("classifies UI paths", () => {
    expect(isUiPath("crates/desktop/components/src/sidebar.rs")).toBe(true);
    expect(isUiPath("crates/desktop/ui_testing/baselines/macos/sidebar-dark.png")).toBe(
      true,
    );
    expect(isUiPath("assets/themes/parla-dark.json")).toBe(true);
    expect(isUiPath("site/src/components/Hero.tsx")).toBe(true);
    expect(isUiPath("crates/core/store_sqlite/src/lib.rs")).toBe(false);
    expect(isUiPath("site/content/docs/index.mdx")).toBe(false);
  });
  test("UI change without screenshots or a visual report fails", () => {
    expect(check(noShots, ["crates/desktop/components/src/sidebar.rs"])).toContainEqual(
      expect.stringContaining("Screenshots and visual diff: UI files changed"),
    );
  });
  test("no UI change: N/A is fine", () => {
    expect(check(noShots, ["docs/licensing.md"])).toEqual([]);
  });
  test("a visual report link alone is enough", () => {
    const body = noShots.replace(
      "N/A: no UI change",
      "Visual report: https://github.com/o/r/actions/runs/1/artifacts/2",
    );
    expect(check(body, ["crates/desktop/components/src/sidebar.rs"])).toEqual([]);
  });
  test("UI-Unchanged with a reason skips the rule", () => {
    const body = `${noShots}\nUI-Unchanged: runtime wiring only, nothing rendered\n`;
    expect(check(body, ["apps/desktop/src/runtime.rs"])).toEqual([]);
  });
  test("UI-Unchanged inside a comment does not count", () => {
    const body = `${noShots}\n<!-- UI-Unchanged: hidden -->\n`;
    expect(check(body, ["crates/desktop/components/src/sidebar.rs"]).length).toBe(1);
  });
});

describe("performance evidence", () => {
  const noNumbers = good.replace(
    /## Performance\n[\s\S]*?(?=## Tests)/,
    "## Performance\n\nN/A: not a hot path\n\n",
  );
  test("classifies hot paths", () => {
    expect(isHotPath("crates/core/domain/src/reducer.rs")).toBe(true);
    expect(isHotPath("crates/core/store/src/rows.rs")).toBe(true);
    expect(isHotPath("crates/core/store_indexeddb/src/lib.rs")).toBe(true);
    expect(isHotPath("crates/core/effects/src/runner.rs")).toBe(true);
    expect(isHotPath("crates/core/effects/tests/window.rs")).toBe(false);
    expect(isHotPath("apps/desktop/tests/perf_budget.toml")).toBe(true);
    expect(isHotPath("crates/providers/slack/realtime/src/conn.rs")).toBe(
      true,
    );
    expect(isHotPath("crates/tools/recon/src/main.rs")).toBe(false);
    expect(isHotPath("crates/core/domain/tests/reducer.rs")).toBe(false);
  });
  test("hot path without numbers fails", () => {
    expect(check(noNumbers, ["crates/core/domain/src/reducer.rs"])).toContainEqual(
      expect.stringContaining("Performance: hot-path files changed"),
    );
  });
  test("hot path with Perf-Unaffected passes", () => {
    const body = noNumbers.replace(
      "N/A: not a hot path",
      "Perf-Unaffected: renames a private field",
    );
    expect(check(body, ["crates/core/domain/src/reducer.rs"])).toEqual([]);
  });
  test("no hot path: N/A is fine", () => {
    expect(check(noNumbers, ["README.md"])).toEqual([]);
  });
});

describe("security section", () => {
  test("N/A is not accepted there", () => {
    const body = good.replace(
      "- [x] No employer named",
      "- [ ] No employer named N/A: not relevant",
    );
    expect(check(body)).toContainEqual(
      expect.stringContaining(
        "Security, privacy and confidentiality: every box must be ticked",
      ),
    );
  });
});

describe("changed files", () => {
  const hot = "crates/core/domain/src/reducer.rs";

  /** A repo where `main` moved (a hot-path file) after `base`, with a docs-only `pr` branch. */
  function repo(body: (g: (...a: string[]) => string, dir: string, base: string) => void) {
    const dir = mkdtempSync(join(tmpdir(), "pr-body-"));
    const g = (...a: string[]) =>
      git(a, {
        cwd: dir,
        env: {
          GIT_CONFIG_GLOBAL: "/dev/null",
          GIT_CONFIG_NOSYSTEM: "1",
          GIT_AUTHOR_NAME: "t",
          GIT_AUTHOR_EMAIL: "t@example.invalid",
          GIT_COMMITTER_NAME: "t",
          GIT_COMMITTER_EMAIL: "t@example.invalid",
        },
      }).trim();
    const commit = (file: string) => {
      mkdirSync(dirname(join(dir, file)), { recursive: true });
      writeFileSync(join(dir, file), `${file}\n`);
      g("add", file);
      g("commit", "-qm", file);
    };
    try {
      g("init", "-qb", "main");
      commit("start.txt");
      const base = g("rev-parse", "HEAD");
      g("checkout", "-qb", "pr");
      commit("README.md");
      g("checkout", "-q", "main");
      commit(hot);
      body(g, dir, base);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  }

  test("CI merge commit: only the PR's files, though main moved past the base", () => {
    repo((g, dir, base) => {
      // GitHub's refs/pull/N/merge: first parent is main, second the PR head.
      g("checkout", "-q", "--detach", "main");
      g("merge", "-q", "--no-ff", "-m", "merge", "pr");
      expect(changedFiles(base, { cwd: dir, ci: true })).toEqual(["README.md"]);
    });
  });
  test("local branch with main merged in keeps comparing with the base", () => {
    repo((g, dir) => {
      g("checkout", "-q", "pr");
      g("merge", "-q", "--no-ff", "-m", "merge", "main");
      expect(changedFiles("main", { cwd: dir, ci: false })).toEqual(["README.md"]);
    });
  });
  test("CI checkout of a plain commit compares with the base", () => {
    repo((g, dir, base) => {
      g("checkout", "-q", "pr");
      expect(changedFiles(base, { cwd: dir, ci: true })).toEqual(["README.md"]);
    });
  });
  test("no base: nothing to compare", () => {
    expect(changedFiles(undefined)).toEqual([]);
    expect(changedFiles("0".repeat(40))).toEqual([]);
  });
});

describe("workflow", () => {
  const wf = Bun.YAML.parse(
    readFileSync(join(root, ".github/workflows/pr-template.yml"), "utf8"),
  ) as any;
  const steps: any[] = wf.jobs.body.steps;
  test("reads body and title through env, never inline in run", () => {
    const run = steps.find((s) => s.run?.includes("pr-body.ts"));
    expect(run.env.PR_BODY).toBe("${{ github.event.pull_request.body }}");
    expect(run.env.PR_TITLE).toBe("${{ github.event.pull_request.title }}");
    for (const s of steps) expect(s.run ?? "").not.toContain("${{");
  });
  test("least privilege and SHA-pinned actions", () => {
    expect(wf.permissions).toEqual({});
    expect(wf.jobs.body.permissions).toEqual({ contents: "read" });
    // Local actions (./.github/actions) are pinned by the workflow tests.
    for (const s of steps.filter((s) => s.uses && !s.uses.startsWith("./"))) {
      expect(s.uses).toMatch(/@[0-9a-f]{40}$/);
    }
  });
  test("re-runs when the body is edited", () => {
    expect(wf.on.pull_request.types).toContain("edited");
  });
  test("stays light: sparse blobless checkout and plain setup-bun, no setup action", () => {
    const co = steps.find((s) => s.uses?.startsWith("actions/checkout@"));
    expect(co.with["sparse-checkout"].split("\n").filter(Boolean).sort()).toEqual([
      ".github/pull_request_template.md",
      "scripts/lib.ts",
      "scripts/pr-body.ts",
    ]);
    expect(co.with["sparse-checkout-cone-mode"]).toBe(false);
    expect(co.with.filter).toBe("blob:none");
    expect(steps.some((s) => s.uses?.startsWith("./"))).toBe(false);
    const bun = steps.find((s) => s.uses?.startsWith("oven-sh/setup-bun@"));
    const mise = readFileSync(join(root, "mise.toml"), "utf8").match(/^bun = "([^"]+)"/m)![1];
    expect(bun.with["bun-version"]).toBe(mise);
  });
  test("every sparse file is all pr-body.ts imports", () => {
    const imports = [...readFileSync(join(root, "scripts/pr-body.ts"), "utf8").matchAll(/from "(\.\/[^"]+)"/g)].map((m) => m[1]);
    expect(imports).toEqual(["./lib"]);
    expect(readFileSync(join(root, "scripts/lib.ts"), "utf8")).not.toMatch(/from "\.\//);
  });
});
