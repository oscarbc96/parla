#!/usr/bin/env bun
/**
 * Fails a pull request that edits a release input stamp. The stamps are written
 * on main by the stamps workflow (scripts/release-stamps.ts); an edit in a PR
 * conflicts with its neighbours and can hide pending changes from the commit
 * the workflow writes.
 *
 *   bun scripts/stamp-check.ts [--base <ref>]      (default origin/main)
 *
 * It compares the index (the tree a commit would record) with the merge base
 * of <ref> and HEAD, so it passes on main itself, ignores the workflow's
 * commits on main that a branch has not merged, and accepts a stamp restored
 * from <ref> (staged or committed) or taken from it by a merge. No base ref (a
 * checkout without origin/main) checks the staged changes against HEAD, with a note.
 * Tested by scripts/stamp-check.test.ts.
 */
import { join } from "node:path";
import { arg, git, rejectUnknownFlags } from "./lib";
import { STAMP_FILES as MOBILE } from "./mobile-bridge-stamp";
import { STAMP as SERVER } from "./server-input-stamp";
import { STAMP as WEB } from "./web-input-stamp";

export const STAMP_FILES = [WEB, SERVER, ...MOBILE];

/**
 * The stamp files the resulting tree (the index) changes versus the merge base
 * of `base` and HEAD, unless the index holds `base`'s own version (a merge of a
 * newer restamp). One comparison, so restoring from the base, or from the merge
 * base, passes whether or not it is committed yet.
 */
export function stampEdits(root: string, base: string): string[] {
  const ok = Bun.spawnSync(["git", "rev-parse", "--verify", "--quiet", `${base}^{commit}`], { cwd: root });
  let from = "HEAD";
  if (ok.exitCode === 0) from = git(["merge-base", base, "HEAD"], { cwd: root, allowFail: true }).trim() || "HEAD";
  else console.error(`stamp-check: no ${base} to compare with; only staged changes are checked`);
  const changed = new Set(git(["diff", "--cached", "--name-only", from], { cwd: root }).split("\n").filter(Boolean));
  const blob = (spec: string) => git(["rev-parse", "--quiet", "--verify", spec], { cwd: root, allowFail: true }).trim();
  return STAMP_FILES.filter((f) => changed.has(f) && (ok.exitCode !== 0 || blob(`:${f}`) !== blob(`${base}:${f}`)));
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
