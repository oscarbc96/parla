import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { allowFromDeny, check, loadExceptions, satisfies, type Report } from "./site-licenses";

const root = join(import.meta.dir, "..");
const allow = new Set(["MIT", "Apache-2.0", "ISC", "Apache-2.0 WITH LLVM-exception"]);

const report = (entries: Record<string, [string, string[], unknown?][]>): Report =>
  Object.fromEntries(
    Object.entries(entries).map(([group, pkgs]) => [
      group,
      pkgs.map(([name, versions, license]) => ({ name, versions, license: license === undefined ? group : license })),
    ]),
  ) as Report;

describe("allowFromDeny", () => {
  test("reads [licenses] allow from deny.toml, so the site and Rust lists are one", () => {
    const toml = `[licenses]\nallow = ["MIT", "ISC"]\n[bans]\nallow = ["nope"]\n`;
    expect([...allowFromDeny(toml)].sort()).toEqual(["ISC", "MIT"]);
  });
  test("the repo's deny.toml yields its list", () => {
    const a = allowFromDeny(readFileSync(join(root, "deny.toml"), "utf8"));
    expect(a.has("MIT")).toBe(true);
    expect(a.has("Apache-2.0 WITH LLVM-exception")).toBe(true);
  });
});

describe("satisfies", () => {
  test("a single allowed id passes and an unknown one fails", () => {
    expect(satisfies("MIT", allow)).toBe(true);
    expect(satisfies("GPL-3.0-only", allow)).toBe(false);
  });
  test("OR needs one allowed side", () => {
    expect(satisfies("MIT OR GPL-3.0-only", allow)).toBe(true);
    expect(satisfies("(GPL-3.0-only OR MIT)", allow)).toBe(true);
    expect(satisfies("GPL-2.0-only OR GPL-3.0-only", allow)).toBe(false);
  });
  test("AND needs every side", () => {
    expect(satisfies("MIT AND ISC", allow)).toBe(true);
    expect(satisfies("MIT AND GPL-3.0-only", allow)).toBe(false);
  });
  test("AND binds tighter than OR, and parentheses group", () => {
    expect(satisfies("GPL-3.0-only OR MIT AND ISC", allow)).toBe(true);
    expect(satisfies("(GPL-3.0-only OR MIT) AND LGPL-3.0-only", allow)).toBe(false);
    expect(satisfies("(MIT OR GPL-3.0-only) AND (ISC OR LGPL-3.0-only)", allow)).toBe(true);
  });
  test("WITH is one id, matched against the allowlist as a whole", () => {
    expect(satisfies("Apache-2.0 WITH LLVM-exception", allow)).toBe(true);
    expect(satisfies("MIT WITH Some-exception", allow)).toBe(false);
  });
  test("operators are case-insensitive", () => {
    expect(satisfies("mit or gpl-3.0-only", new Set(["MIT"]))).toBe(false);
    expect(satisfies("MIT or GPL-3.0-only", allow)).toBe(true);
  });
  test("an empty or malformed expression fails", () => {
    expect(satisfies("", allow)).toBe(false);
    expect(satisfies("MIT OR", allow)).toBe(false);
    expect(satisfies("(MIT", allow)).toBe(false);
  });
});

describe("check", () => {
  test("every package on the allowlist passes", () => {
    const r = check(report({ MIT: [["a", ["1.0.0"]]], "(MIT OR CC0-1.0)": [["b", ["2.0.0"]]] }), allow, []);
    expect(r.failures).toEqual([]);
  });
  test("an offending license fails with package@version and the license", () => {
    const r = check(report({ "GPL-3.0-only": [["bad", ["1.0.0", "2.0.0"]]] }), allow, []);
    expect(r.failures).toEqual(["bad@1.0.0: GPL-3.0-only", "bad@2.0.0: GPL-3.0-only"]);
  });
  test("a missing license fails as Unknown", () => {
    const r = check(
      report({ "": [["none", ["1.0.0"], null]], UNKNOWN: [["odd", ["3.0.0"], "UNKNOWN"]] }),
      allow,
      [],
    );
    expect(r.failures).toEqual(["none@1.0.0: Unknown", "odd@3.0.0: Unknown"]);
  });
  test("a legacy { type } license object is read", () => {
    const r = check(report({ MIT: [["old", ["1.0.0"], { type: "MIT" }]] }), allow, []);
    expect(r.failures).toEqual([]);
  });
  test("an exception covers its package and license only", () => {
    const exceptions = [{ package: "font", license: "OFL-1.1", reason: "font files" }];
    const r = check(
      report({ "OFL-1.1": [["font", ["1.0.0"]], ["other-font", ["1.0.0"]]], "GPL-3.0-only": [["font", ["2.0.0"]]] }),
      allow,
      exceptions,
    );
    expect(r.failures.sort()).toEqual(["font@2.0.0: GPL-3.0-only", "other-font@1.0.0: OFL-1.1"]);
  });
  test("a trailing * in an exception covers a family of platform packages", () => {
    const exceptions = [{ package: "@img/sharp-libvips-*", license: "LGPL-3.0-or-later", reason: "native" }];
    const r = check(
      report({ "LGPL-3.0-or-later": [["@img/sharp-libvips-linux-x64", ["1.0.0"]], ["@img/other", ["1.0.0"]]] }),
      allow,
      exceptions,
    );
    expect(r.failures).toEqual(["@img/other@1.0.0: LGPL-3.0-or-later"]);
  });
  test("unused exceptions are reported, so stale ones can be removed", () => {
    const exceptions = [{ package: "gone", license: "OFL-1.1", reason: "was a font" }];
    expect(check(report({ MIT: [["a", ["1.0.0"]]] }), allow, exceptions).unused).toEqual(exceptions);
  });
});

describe("loadExceptions", () => {
  test("every exception names a package, a license and a reason", () => {
    expect(() => loadExceptions(JSON.stringify({ exceptions: [{ package: "a", license: "X" }] }))).toThrow(/reason/);
    expect(() => loadExceptions(JSON.stringify({ exceptions: [{ license: "X", reason: "r" }] }))).toThrow(/package/);
  });
  test("the repo's exceptions file is valid", () => {
    const list = loadExceptions(readFileSync(join(root, "site/license-exceptions.json"), "utf8"));
    expect(list.length).toBeGreaterThan(0);
    for (const e of list) expect(e.reason.length, e.package).toBeGreaterThan(10);
  });
});
