#!/bin/sh
# Smoke test of the call guest route in headless Chrome (outside the default
# gates): builds the server with the browser app embedded (`--features
# web-client`, own target directory, deleted after), starts it on a temporary
# data directory with the relay on, and runs apps/web/call/smoke/smoke.ts
# (Playwright, through bun) against `/call/<code>` as the app build serves it
# (apps/web/dist/call), with the member device `smoke_member` built beside the
# server: an end-to-end encrypted call between two browser guests and one MLS
# member. It fails on any policy violation of a page or worker. Run with
# `mise run server:guest-page-smoke` (it builds the app and its call module
# first).
#
# Chrome comes from the system (CHROME=<path> overrides the macOS default);
# nothing is downloaded, only Playwright's npm package is installed.
#
# Environment: PARLA_SMOKE_PORT (default 8095), PARLA_SMOKE_OUT (screenshots;
# default target/guest-page-smoke), PARLA_SMOKE_TARGET_DIR (the server
# build's own target directory; default apps/server/target/guest-page-smoke),
# PARLA_SMOKE_KEEP_TARGET (keep it), PARLA_BUILD_LOCK (a file to flock
# around the build).
set -eu

PORT=${PARLA_SMOKE_PORT:-8095}
repo=$(cd "$(dirname "$0")/../.." && pwd)
server=$repo/apps/server
default_target=$repo/apps/server/target/guest-page-smoke
target=${PARLA_SMOKE_TARGET_DIR:-$default_target}
smoke=$repo/apps/web/call/smoke
out=${PARLA_SMOKE_OUT:-$repo/target/guest-page-smoke}
say() { printf 'guest-page-smoke: %s\n' "$*" >&2; }
die() { say "$*"; exit 1; }

dist=$repo/apps/web/dist
[ -f "$dist/call/index.html" ] || die "no built call module in apps/web/dist/call: run 'mise run web:build' first"
chrome=${CHROME:-"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"}
[ -x "$chrome" ] || die "no Chrome at $chrome (set CHROME)"
export CHROME=$chrome
command -v jq >/dev/null || die "jq is needed (mise installs it)"

tmp=$(mktemp -d "${TMPDIR:-/tmp}/parla-smoke.XXXXXX")
pid=
cleanup() {
  [ -z "$pid" ] || { kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; }
  rm -rf "$tmp"
  # Only the default path is ours to delete; a caller's directory is kept.
  [ -n "${PARLA_SMOKE_KEEP_TARGET:-}" ] || [ "$target" != "$default_target" ] || rm -rf "$target"
}
trap cleanup EXIT INT TERM

# The server is built into a target directory of its own, so no other build
# of the same binary name (another checkout, other features) can stand in for
# it; it is deleted at the end (PARLA_SMOKE_KEEP_TARGET=1 keeps it). With
# PARLA_BUILD_LOCK set, the build waits for that flock first, so it never
# runs beside other builds on a shared machine.
say "building parla-server with the browser app into $target"
locked() {
  if [ -n "${PARLA_BUILD_LOCK:-}" ]; then
    perl -MFcntl=:flock -e 'open(my $f, ">>", shift) or die "lock: $!"; flock($f, LOCK_EX) or die; exec @ARGV' \
      "$PARLA_BUILD_LOCK" "$@"
  else
    "$@"
  fi
}
# The same build makes the member device of the test, `smoke_member`
# (apps/server/examples/smoke_member.rs, an MLS client on call_crypto).
artifacts='select(.reason == "compiler-artifact" and .executable != null) | "\(.target.name) \(.executable)"'
built=$(cd "$server" && CARGO_TARGET_DIR=$target CARGO_PROFILE_DEV_DEBUG=0 \
  locked cargo build -p parla_server --features web-client --bin parla-server \
  --example smoke_member --message-format=json-render-diagnostics | jq -r "$artifacts")
bin=$(printf '%s\n' "$built" | awk '$1 == "parla-server" { print $2 }' | tail -n 1)
[ -x "$bin" ] || die "no parla-server binary"
member=$(printf '%s\n' "$built" | awk '$1 == "smoke_member" { print $2 }' | tail -n 1)
[ -x "$member" ] || die "no smoke_member binary"
# The binary must embed this build of the call module, not an older one.
main=$(grep -o 'assets/main-[0-9a-f]*\.js' "$dist/call/index.html" | head -n 1 || true)
[ -n "$main" ] || die "no assets/main-<hash>.js in $dist/call/index.html (run mise run web:build)"
grep -q "$main" "$bin" || die "the built server does not embed this dist ($main)"
data=$tmp/data
mkdir -p "$data"

say "installing Playwright (npm package only; Chrome is $chrome)"
(cd "$smoke" && bun install --frozen-lockfile >/dev/null)

mkdir -p "$out"
log=$out/server.log
PARLA_SERVER_ADDR=127.0.0.1:$PORT \
  PARLA_SERVER_PUBLIC_URL=http://127.0.0.1:$PORT \
  PARLA_SERVER_DATA_DIR=$data \
  PARLA_SERVER_MEDIA_RELAY=true \
  PARLA_SERVER_DEV_TOKENS=alice=tok1,bob=tok2 \
  "$bin" >"$log" 2>&1 &
pid=$!

base=http://127.0.0.1:$PORT
i=0
until curl -fs "$base/.well-known/parla" >/dev/null 2>&1; do
  i=$((i + 1))
  [ $i -lt 100 ] || die "the server did not start (see $log)"
  kill -0 "$pid" 2>/dev/null || die "the server exited (see $log)"
  sleep 0.2
done
say "server up at $base (pid $pid)"
(cd "$smoke" && SMOKE_MEMBER_BIN=$member bun smoke.ts "$base" "$out")
