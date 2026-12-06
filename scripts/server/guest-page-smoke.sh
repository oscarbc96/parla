#!/bin/sh
# Smoke test of the call guest page in headless Chromium (outside the default
# gates): builds the server with the embedded page, starts it on a temporary
# data directory with the relay on, and runs apps/server/guest-page/smoke/smoke.ts
# (Playwright, through bun) with the member device `smoke_member` built
# beside the server: an end-to-end encrypted call between two browser guests
# and one MLS member. Run with `mise run server:guest-page-smoke`
# after `mise run server:guest-page`.
#
# PARLA_SMOKE_INTEROP=1 (`mise run server:guest-page-interop`, the
# interoperability test of the call encryption design doc, 11.3): the member
# device is the real desktop engine instead, `interop_member` (an example of
# the client's `native` provider crate on the calls crate's RelayCall and
# synthetic devices, with `--features calls/video`), built in the client
# workspace with $CARGO (default cargo; the build wrapper's own target
# directory and lock apply) and copied beside the data directory.
#
# Environment: PARLA_SMOKE_PORT (default 8095), PARLA_SMOKE_OUT (screenshots;
# default apps/server/guest-page/smoke/out), PARLA_SMOKE_TARGET_DIR (the server
# build's own target directory; default apps/server/target/guest-page-smoke),
# PARLA_SMOKE_KEEP_TARGET (keep it), PARLA_BUILD_LOCK (a file to flock
# around the build).
set -eu

PORT=${PARLA_SMOKE_PORT:-8095}
repo=$(cd "$(dirname "$0")/../.." && pwd)
server=$repo/apps/server
target=${PARLA_SMOKE_TARGET_DIR:-$apps/server/target/guest-page-smoke}
smoke=$repo/apps/server/guest-page/smoke
out=${PARLA_SMOKE_OUT:-$smoke/out}
say() { printf 'guest-page-smoke: %s\n' "$*" >&2; }
die() { say "$*"; exit 1; }

[ -f "$repo/apps/server/guest-page/dist/index.html" ] ||
  die "no built page: run 'mise run server:guest-page' first"
command -v jq >/dev/null || die "jq is needed (mise installs it)"

tmp=$(mktemp -d "${TMPDIR:-/tmp}/parla-smoke.XXXXXX")
pid=
cleanup() {
  [ -z "$pid" ] || { kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; }
  rm -rf "$tmp"
  [ -n "${PARLA_SMOKE_KEEP_TARGET:-}" ] || rm -rf "$target"
}
trap cleanup EXIT INT TERM

# The server is built into a target directory of its own, so no other build
# of the same binary name (another checkout, other features) can stand in for
# it; it is deleted at the end (PARLA_SMOKE_KEEP_TARGET=1 keeps it). With
# PARLA_BUILD_LOCK set, the build waits for that flock first, so it never
# runs beside other builds on a shared machine.
say "building parla-server with the guest page into $target"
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
interop=${PARLA_SMOKE_INTEROP:-}
artifacts='select(.reason == "compiler-artifact" and .executable != null) | "\(.target.name) \(.executable)"'
if [ -n "$interop" ]; then helper=; else helper="--example smoke_member"; fi
# shellcheck disable=SC2086 # $helper is zero or two words
built=$(cd "$server" && CARGO_TARGET_DIR=$target CARGO_PROFILE_DEV_DEBUG=0 \
  locked cargo build -p parla_server --features guest-page --bin parla-server \
  $helper --message-format=json-render-diagnostics | jq -r "$artifacts")
bin=$(printf '%s\n' "$built" | awk '$1 == "parla-server" { print $2 }' | tail -n 1)
[ -x "$bin" ] || die "no parla-server binary"
if [ -n "$interop" ]; then
  say "building the desktop member interop_member (client workspace, video on)"
  built=$(cd "$repo" && ${CARGO:-cargo} build -p native --example interop_member \
    --features calls/video --message-format=json-render-diagnostics | jq -r "$artifacts")
  member=$(printf '%s\n' "$built" | awk '$1 == "interop_member" { print $2 }' | tail -n 1)
  [ -x "$member" ] || die "no interop_member binary"
  cp "$member" "$tmp/interop_member"
  member=$tmp/interop_member
else
  member=$(printf '%s\n' "$built" | awk '$1 == "smoke_member" { print $2 }' | tail -n 1)
  [ -x "$member" ] || die "no smoke_member binary"
fi
main=$(grep -o 'assets/main-[0-9a-f]*\.js' "$repo/apps/server/guest-page/dist/index.html")
grep -q "$main" "$bin" || die "the built server does not embed this dist ($main)"
data=$tmp/data
mkdir -p "$data"

say "installing Playwright and its Chromium"
(cd "$smoke" && bun install --frozen-lockfile >/dev/null && bunx playwright install chromium >/dev/null)

mkdir -p "$out"
log=$out/server.log
PARLA_SERVER_ADDR=127.0.0.1:$PORT \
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
(cd "$smoke" && SMOKE_MEMBER_BIN=$member SMOKE_INTEROP=${interop:+1} bun smoke.ts "$base" "$out")
