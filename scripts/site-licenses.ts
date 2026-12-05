#!/usr/bin/env bun
/**
 * Checks the site's npm licenses against the same allowlist cargo-deny uses
 * (deny.toml `[licenses] allow`), plus per-package exceptions with a reason
 * in site/license-exceptions.json. Prod and dev packages are both checked.
 *
 *   bun pm licenses --json | bun scripts/site-licenses.ts     (mise run deny:site)
 *
 * SPDX expressions: `A OR B` passes when one side is allowed, `A AND B` when
 * every side is, `A WITH E` is one id matched as a whole; AND binds tighter
 * than OR. A missing license fails as Unknown. Exits 1 listing each
 * package@version with its offending license. Tested by site-licenses.test.ts.
 */
import { readFileSync } from "node:fs";
import { join } from "node:path";

export type Package = { name: string; versions: string[]; license?: unknown };
/** `bun pm licenses --json`: packages grouped by license. */
export type Report = Record<string, Package[]>;
export type Exception = { package: string; license: string; reason: string };

/** deny.toml's `[licenses] allow`. */
export function allowFromDeny(toml: string): Set<string> {
  const allow = (Bun.TOML.parse(toml) as { licenses?: { allow?: string[] } }).licenses?.allow ?? [];
  return new Set(allow);
}

/** Whether an SPDX expression is satisfied by the allowlist; a malformed one is not. */
export function satisfies(expr: string, allow: Set<string>): boolean {
  const tokens = expr.match(/\(|\)|[^\s()]+/g) ?? [];
  let i = 0;
  const op = (name: string) => tokens[i]?.toUpperCase() === name;
  const isOp = (t: string | undefined) => t !== undefined && ["AND", "OR", "WITH", "(", ")"].includes(t.toUpperCase());
  // Each returns null on a syntax error.
  const atom = (): boolean | null => {
    if (tokens[i] === "(") {
      i++;
      const v = or();
      if (v === null || tokens[i] !== ")") return null;
      i++;
      return v;
    }
    const id = tokens[i];
    if (id === undefined || isOp(id)) return null;
    i++;
    if (op("WITH")) {
      i++;
      const exc = tokens[i];
      if (exc === undefined || isOp(exc)) return null;
      i++;
      return allow.has(`${id} WITH ${exc}`);
    }
    return allow.has(id);
  };
  const and = (): boolean | null => {
    let v = atom();
    while (v !== null && op("AND")) {
      i++;
      const r = atom();
      v = r === null ? null : v && r;
    }
    return v;
  };
  const or = (): boolean | null => {
    let v = and();
    while (v !== null && op("OR")) {
      i++;
      const r = and();
      v = r === null ? null : v || r;
    }
    return v;
  };
  const v = or();
  return v === true && i === tokens.length;
}

function licenseOf(p: Package): string | null {
  const l = p.license;
  const s = typeof l === "string" ? l : l && typeof l === "object" && "type" in l ? String((l as any).type) : "";
  const t = s.trim();
  return t === "" || /^(UNKNOWN|UNLICENSED|SEE LICENSE IN .*)$/i.test(t) ? null : t;
}

const matches = (pattern: string, name: string) =>
  pattern.endsWith("*") ? name.startsWith(pattern.slice(0, -1)) : pattern === name;

export function check(
  report: Report,
  allow: Set<string>,
  exceptions: Exception[],
): { failures: string[]; unused: Exception[] } {
  const failures: string[] = [];
  const used = new Set<Exception>();
  for (const pkgs of Object.values(report)) {
    for (const p of pkgs) {
      const license = licenseOf(p);
      if (license !== null && satisfies(license, allow)) continue;
      const exc = exceptions.find((e) => matches(e.package, p.name) && e.license === license);
      if (exc) {
        used.add(exc);
        continue;
      }
      for (const v of p.versions) failures.push(`${p.name}@${v}: ${license ?? "Unknown"}`);
    }
  }
  return { failures, unused: exceptions.filter((e) => !used.has(e)) };
}

export function loadExceptions(json: string): Exception[] {
  const list = (JSON.parse(json) as { exceptions?: Partial<Exception>[] }).exceptions ?? [];
  for (const e of list) {
    for (const k of ["package", "license", "reason"] as const) {
      if (typeof e[k] !== "string" || e[k]!.trim() === "") {
        throw new Error(`license exception ${JSON.stringify(e)} needs a ${k}`);
      }
    }
  }
  return list as Exception[];
}

async function main() {
  const root = join(import.meta.dir, "..");
  const report = JSON.parse(await Bun.stdin.text()) as Report;
  const allow = allowFromDeny(readFileSync(join(root, "deny.toml"), "utf8"));
  const exceptions = loadExceptions(readFileSync(join(root, "site/license-exceptions.json"), "utf8"));
  const { failures, unused } = check(report, allow, exceptions);
  // Exceptions for one platform's native packages are unused on the others.
  for (const e of unused) console.log(`note: unused license exception ${e.package} (${e.license})`);
  if (failures.length > 0) {
    console.error("Site packages with a license outside deny.toml's allowlist and site/license-exceptions.json:");
    for (const f of failures) console.error(`  ${f}`);
    process.exit(1);
  }
  const count = Object.values(report).reduce((n, p) => n + p.length, 0);
  console.log(`site licenses: ${count} packages allowed`);
}

if (import.meta.main) await main();
