#!/bin/sh
# Smoke test of calls in the browser app, in headless Chrome (outside the
# default gates): builds parla-server (own target directory, deleted after),
# starts it on a temporary data directory with the relay and the embedded
# app's call module, and runs scripts/web-call-smoke.ts: two signed-in
# members, each in a browser context of its own with fake camera and
# microphone, check the app loads no call module before a join and that the
# module loads and a stage appears on the join, with the camera it holds
# tiles, and leaving removes it. Run `mise run web:call-smoke`
# (it builds the app and the call module first).
#
# Chrome and chromedriver come from the system: CHROME=<path> overrides the
# macOS default; nothing is downloaded.
# Environment: PARLA_SMOKE_PORT (default 8096), PARLA_SMOKE_OUT (default
# target/web-call-smoke), PARLA_SMOKE_TARGET_DIR, PARLA_SMOKE_KEEP_TARGET.
set -eu

PORT=${PARLA_SMOKE_PORT:-8096}
repo=$(cd "$(dirname "$0")/../.." && pwd)
default_target=$repo/apps/server/target/web-call-smoke
target=${PARLA_SMOKE_TARGET_DIR:-$default_target}
out=${PARLA_SMOKE_OUT:-$repo/target/web-call-smoke}
say() { printf 'web-call-smoke: %s\n' "$*" >&2; }
die() { say "$*"; exit 1; }

[ -f "$repo/apps/web/dist/index.html" ] || die "no built app: run 'mise run web:build' first"
ls "$repo"/apps/web/dist/call/assets/*.js >/dev/null 2>&1 || die "no built call module in apps/web/dist/call"
command -v jq >/dev/null || die "jq is needed (mise installs it)"

tmp=$(mktemp -d "${TMPDIR:-/tmp}/parla-call-smoke.XXXXXX")
pid=
cleanup() {
  [ -z "$pid" ] || { kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; }
  rm -rf "$tmp"
  # Only the default path is ours to delete; a caller's directory is kept.
  [ -n "${PARLA_SMOKE_KEEP_TARGET:-}" ] || [ "$target" != "$default_target" ] || rm -rf "$target"
}
trap cleanup EXIT INT TERM

say "building parla-server into $target"
bin=$(cd "$repo/apps/server" && CARGO_TARGET_DIR=$target CARGO_PROFILE_DEV_DEBUG=0 \
  cargo build -p parla_server --features web-client --bin parla-server --message-format=json-render-diagnostics |
  jq -r 'select(.reason == "compiler-artifact" and .executable != null and .target.name == "parla-server") | .executable' | tail -n 1)
[ -x "$bin" ] || die "no parla-server binary"

mkdir -p "$out" "$tmp/data"
PARLA_SERVER_ADDR=127.0.0.1:$PORT \
  PARLA_SERVER_PUBLIC_URL=http://127.0.0.1:$PORT \
  PARLA_SERVER_DATA_DIR=$tmp/data \
  PARLA_SERVER_MEDIA_RELAY=true \
  PARLA_SERVER_DEV_TOKENS=alice=tok1,bob=tok2 \
  "$bin" >"$out/server.log" 2>&1 &
pid=$!
base=http://127.0.0.1:$PORT
i=0
until curl -fs "$base/.well-known/parla" >/dev/null 2>&1; do
  i=$((i + 1))
  [ $i -lt 100 ] || die "the server did not start (see $out/server.log)"
  kill -0 "$pid" 2>/dev/null || die "the server exited (see $out/server.log)"
  sleep 0.2
done
say "server up at $base"
bun "$repo/scripts/web-call-smoke.ts" "$base" "$out"
