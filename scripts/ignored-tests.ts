/** The `#[ignore]` attributes of a Rust source, for the test:perf guard. */

export interface Ignored {
  line: number;
  reason: string | null;
  fn: string | null;
}

// Comments and literals, so that attributes inside them are not read.
const TOKEN = /\/\/[^\n]*|\/\*|\b(?:br|r)(#*)"[\s\S]*?"\1|"(?:\\[\s\S]|[^"\\])*"|'(?:\\[^'\n]+|[^\\'\n])'/y;

/** The source with comments blanked (same length, same lines) and the positions inside literals. */
function scan(source: string): { code: string; literal: Uint8Array } {
  const code = source.split("");
  const literal = new Uint8Array(source.length);
  const blank = (from: number, to: number) => {
    for (let k = from; k < to; k++) if (code[k] !== "\n") code[k] = " ";
  };
  for (let i = 0; i < source.length; ) {
    TOKEN.lastIndex = i;
    const t = TOKEN.exec(source)?.[0];
    if (!t) {
      i++;
      continue;
    }
    let end = i + t.length;
    if (t === "/*") {
      // Block comments nest.
      for (let depth = 1; depth && end < source.length; ) {
        if (source.startsWith("*/", end)) (depth--, (end += 2));
        else if (source.startsWith("/*", end)) (depth++, (end += 2));
        else end++;
      }
      blank(i, end);
    } else if (t.startsWith("//")) blank(i, end);
    else literal.fill(1, i, end);
    i = end;
  }
  return { code: code.join(""), literal };
}

/** The end of the attribute that starts at `at` (just past its `]`). */
function attributeEnd(code: string, literal: Uint8Array, at: number): number {
  let depth = 0;
  for (let i = at + 1; i < code.length; i++) {
    if (literal[i]) continue;
    if (code[i] === "[") depth++;
    else if (code[i] === "]" && --depth === 0) return i + 1;
  }
  return code.length;
}

export function ignoredTests(source: string): Ignored[] {
  const { code, literal } = scan(source);
  const out: Ignored[] = [];
  for (const m of code.matchAll(/#\[/g)) {
    if (literal[m.index]) continue;
    const end = attributeEnd(code, literal, m.index);
    const body = code.slice(m.index + 2, end - 1).trim();
    const found = /^(?:ignore\b|cfg_attr\s*\([\s\S]*?,\s*ignore\b)(?:\s*=\s*"((?:\\[\s\S]|[^"\\])*)")?/.exec(body);
    if (!found) continue;
    let next = end;
    for (;;) {
      next = code.length - code.slice(next).trimStart().length;
      if (!code.startsWith("#[", next)) break;
      next = attributeEnd(code, literal, next);
    }
    const fn = /^(?:pub(?:\s*\([^)]*\))?\s+)?(?:async\s+)?fn\s+(\w+)/.exec(code.slice(next, next + 200));
    out.push({
      line: source.slice(0, m.index).split("\n").length,
      reason: found[1] || null,
      fn: fn?.[1] ?? null,
    });
  }
  return out;
}
