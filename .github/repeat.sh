#!/usr/bin/env bash
# Temporary (PAR-354): runs each test many times, at two levels of load.
set -u
BIN=$(cygpath -u "$(mise exec -- cargo nextest list --workspace --locked --list-type binaries-only --message-format json | jq -r '."rust-binaries"["parla::it"]."binary-path"')")
OUT=$PWD/target/repeat; rm -rf "$OUT"; mkdir -p "$OUT"
export BIN OUT CARGO_MANIFEST_DIR="$(cygpath -w "$PWD/apps/desktop")"
cd apps/desktop
one() {
  f="$OUT/$3-${1//::/.}-$2.log"
  if "$BIN" --exact "$1" --nocapture >"$f" 2>&1 && grep -q "1 passed" "$f"; then echo ok; else echo "FAILED"; mv "$f" "$f.failed"; fi
}
export -f one
for t in $TESTS; do
  for p in $LOADS; do
    echo "== $t, $p at once, $COUNT runs"
    seq "$COUNT" | xargs -P "$p" -I{} bash -c 'one "$0" "$1" "$2"' "${t}" {} "p$p" | sort | uniq -c
  done
done
shopt -s nullglob
n=0
for f in "$OUT"/*.failed; do n=$((n+1)); [ $n -le 12 ] && { echo "---- $f"; tail -n 45 "$f"; }; done
echo "rebuild times, slowest:"; grep -h "rebuild answered" "$OUT"/* | sort | uniq -c | sort -k6 | tail -5
echo "failures: $n"; [ $n -eq 0 ]
