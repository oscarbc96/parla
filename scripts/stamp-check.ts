#!/usr/bin/env bun
/**
 * Fails a pull request that edits a release input stamp. The stamps are written
 * on main by the stamps workflow (scripts/release-stamps.ts); an edit in a PR
 * conflicts with its neighbours and can hide pending changes from the commit
 * the workflow writes.
 *
 *   bun scripts/stamp-check.ts [--base <ref>]      (default origin/main)
 *
 * It compares the merge base of <ref> and HEAD with HEAD, plus the staged
 * changes, so it passes on main itself (HEAD is the base) and ignores the
 * workflow's commits on main that a branch has not merged. No base ref (a
 * checkout without origin/main) checks the staged changes only, with a note.
 * Tested by scripts/stamp-check.test.ts.
 */
import { join } from "node:path";
import { arg, git, rejectUnknownFlags } from "./lib";
import { STAMP_FILES as MOBILE } from "./mobile-bridge-stamp";
import { STAMP as SERVER } from "./server-input-stamp";
import { STAMP as WEB } from "./web-input-stamp";

export const STAMP_FILES = [WEB, SERVER, ...MOBILE];

/** The stamp files changed between the merge base of `base` and HEAD, or staged. */
export function stampEdits(root: string, base: string): string[] {
  const ok = Bun.spawnSync(["git", "rev-parse", "--verify", "--quiet", `${base}^{commit}`], { cwd: root });
  const changed = new Set(git(["diff", "--cached", "--name-only"], { cwd: root }).split("\n").filter(Boolean));
  if (ok.exitCode === 0) {
    const mb = git(["merge-base", base, "HEAD"], { cwd: root, allowFail: true }).trim();
    if (mb) for (const f of git(["diff", "--name-only", mb, "HEAD"], { cwd: root }).split("\n")) if (f) changed.add(f);
  } else {
    console.error(`stamp-check: no ${base} to compare with; only staged changes are checked`);
  }
  return STAMP_FILES.filter((f) => changed.has(f));
}

if (import.meta.main) {
  const argv = process.argv.slice(2);
  rejectUnknownFlags(argv.filter((a, i) => !(i > 0 && argv[i - 1] === "--base")), ["--base"], "stamp-check");
  const root = join(import.meta.dir, "..");
  const base = arg(argv, "--base") ?? "origin/main";
  const bad = stampEdits(root, base);
  if (bad.length === 0) process.exit(0);
  console.error(
    "Release input stamps are written on main by the Stamps workflow; a pull request must not edit them:\n" +
      bad.map((f) => `  ${f}`).join("\n") +
      `\nRestore them from main, then commit:\n  git checkout ${base} -- ${bad.join(" ")}`,
  );
  process.exit(1);
}
