/**
 * Runs Turborepo with the files the site reads outside site/ in the task hashes.
 * site/ is Turborepo's root and it cannot hash anything outside it, so this
 * writes their hashes to a gitignored stamp that site/turbo.json lists as an
 * input. A bare `turbo run` would use a stale stamp: always go through here.
 *
 *   bun scripts/turbo.ts run build
 */
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { constants } from "node:os";
import { join } from "node:path";

/** Repo-relative. Everything a cached site task reads outside site/. */
export const OUTSIDE_FILES = [
  ".editorconfig", // the style `bun fmt --check` applies
  ".gitignore", // `bun fmt` skips what it ignores
  "CONTRIBUTING.md",
  "apps/desktop/tests/snapshots/actions.json",
  "assets/brand/logo.svg",
  "crates/core/settings/tests/snapshots/settings.schema.json",
  "docs/design/parla.tokens.json",
  "i18n/locales.toml",
  "scripts/lib.ts",
];

export const STAMP = "site/.outside-inputs";

/** Throws when a listed file is missing. */
export function writeStamp(repo: string): void {
  const text = OUTSIDE_FILES.map((file) => {
    const bytes = readFileSync(join(repo, file));
    return `${new Bun.CryptoHasher("sha256").update(bytes).digest("hex")}  ${file}\n`;
  }).join("");
  const stamp = join(repo, STAMP);
  if (existsSync(stamp) && readFileSync(stamp, "utf8") === text) return;
  writeFileSync(stamp, text);
}

/** Runs `cmd` on this terminal, forwarding signals; resolves to its exit code. */
export async function runThrough(cmd: string[], cwd?: string): Promise<number> {
  const signals = ["SIGINT", "SIGTERM", "SIGHUP"] as const;
  let child: ReturnType<typeof Bun.spawn> | undefined;
  // A signal can arrive before there is a child: it gets it once there is one.
  let early: NodeJS.Signals | undefined;
  const forward = (signal: NodeJS.Signals) => {
    if (child) child.kill(signal);
    else early = signal;
  };
  for (const s of signals) process.on(s, forward);
  try {
    child = Bun.spawn(cmd, {
      cwd,
      stdio: ["inherit", "inherit", "inherit"],
    });
    if (early) child.kill(early);
    const code = await child.exited;
    return child.signalCode
      ? 128 + constants.signals[child.signalCode as NodeJS.Signals]
      : code;
  } finally {
    for (const s of signals) process.off(s, forward);
  }
}

if (import.meta.main) {
  const site = join(import.meta.dir, "..");
  writeStamp(join(site, ".."));
  process.exit(await runThrough(["turbo", ...process.argv.slice(2)], site));
}
