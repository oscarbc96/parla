/** The `#[ignore]` attributes of a Rust source, for the test:perf guard. */

export interface Ignored {
  line: number;
  reason: string | null;
  fn: string | null;
}

export function ignoredTests(source: string): Ignored[] {
  return [...source.matchAll(/#\[ignore\s*=\s*"(perf:[^\]]*)"\]\s*(?:#\[[^\]]*\]\s*)*(?:pub )?(?:async )?fn (\w+)/g)].map((m) => ({
    line: source.slice(0, m.index).split("\n").length,
    reason: m[1],
    fn: m[2],
  }));
}
