import { describe, expect, test } from "bun:test";
import { ignoredTests } from "./ignored-tests";

const one = (source: string) => ignoredTests(source);

describe("ignoredTests", () => {
  test("a mark", () => {
    expect(one('#[test]\n#[ignore = "perf: a"]\nfn t() {}\n')).toEqual([{ line: 2, reason: "perf: a", fn: "t" }]);
  });
  test("a mark followed by a comment or a doc comment", () => {
    const source = '#[ignore = "perf: a"] // why\n/// Doc.\n/* more */\n#[test]\nasync fn t() {}\n';
    expect(one(source)).toEqual([{ line: 1, reason: "perf: a", fn: "t" }]);
  });
  test("a reason that contains ]", () => {
    expect(one('#[ignore = "perf: a[0] is slow"]\nfn t() {}\n')).toEqual([{ line: 1, reason: "perf: a[0] is slow", fn: "t" }]);
  });
  test("a mark inside cfg_attr, on one line or several", () => {
    const source = '#[cfg_attr(windows, ignore = "perf: a")]\nfn t() {}\n#[cfg_attr(\n    any(windows, unix),\n    ignore = "b"\n)]\nfn u() {}\n';
    expect(one(source)).toEqual([
      { line: 1, reason: "perf: a", fn: "t" },
      { line: 3, reason: "b", fn: "u" },
    ]);
  });
  test("a test on pub(crate) fn", () => {
    expect(one('#[ignore = "perf: a"]\npub(crate) async fn t() {}\n')).toEqual([{ line: 1, reason: "perf: a", fn: "t" }]);
  });
  test("no reason", () => {
    const source = '\n#[test]\n#[ignore]\nfn t() {}\n#[ignore = ""]\nfn u() {}\n#[cfg_attr(windows, ignore)]\nfn v() {}\n';
    expect(one(source)).toEqual([
      { line: 3, reason: null, fn: "t" },
      { line: 5, reason: null, fn: "u" },
      { line: 7, reason: null, fn: "v" },
    ]);
  });
  test("attributes in comments and strings are not read", () => {
    const source = '// #[ignore]\n/* #[ignore] /* nested */ */\nconst A: &str = "#[ignore]";\nconst B: &str = r#"\n#[ignore]\n"#;\nconst C: char = \'"\';\nfn f<\'a>() {}\n';
    expect(one(source)).toEqual([]);
  });
});
