#!/bin/sh
# Proves a built server release archive embeds the browser app, without the
# network (run through `mise run release:server-smoke -- <archive>` by
# release-server.yml after `mise run release:server`, on a runner of the
# archive's architecture). It unpacks the archive, starts its parla-server on
# loopback with a temporary data directory and a dev token, and asserts:
#
# - the archive carries LICENSE-parla-web and parla-web.cdx.json;
# - GET /app/ answers 200 with an HTML page;
# - discovery (/.well-known/parla) advertises web_url and web;
# - the app's wasm module, named by the page, is served (200);
# - GET /call/<code> (any well-formed code) answers 200 with the guest call page:
#   its hashed main-*.js, the guest script-src 'self' 'wasm-unsafe-eval' policy,
#   and that asset is served (200).
#
# PARLA_SMOKE_PORT (default 18085) is the loopback port; PARLA_SMOKE_WAIT_SECONDS
# (default 30) how long to wait for the server to answer. Needs curl.
set -eu

for arg do
  shift
  [ "$arg" = "--" ] && continue
  set -- "$@" "$arg"
done
archive=${1:-}
if [ -z "$archive" ] || [ ! -f "$archive" ]; then
  echo "usage: mise run release:server-smoke -- <parla-server-<version>-<target>.tar.gz>" >&2
  exit 2
fi
port=${PARLA_SMOKE_PORT:-18085}
wait_s=${PARLA_SMOKE_WAIT_SECONDS:-30}
base="http://127.0.0.1:$port"
say() { printf 'release-smoke: %s\n' "$*" >&2; }
die() { say "FAIL: $*"; exit 1; }

tmp=$(mktemp -d "${TMPDIR:-/tmp}/parla-release-smoke.XXXXXX")
pid=
cleanup() {
  [ -z "$pid" ] || { kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; }
  rm -rf "$tmp"
}
trap cleanup EXIT INT TERM

tar -xzf "$archive" -C "$tmp"
dir=$(find "$tmp" -mindepth 1 -maxdepth 1 -type d | head -n 1)
[ -n "$dir" ] || die "$archive holds no folder"
for f in parla-server LICENSE LICENSE-parla-web parla-web.cdx.json; do
  [ -f "$dir/$f" ] || die "$archive has no $f"
done
say "$(basename "$dir") has the binary, both licences and the app's SBOM"

mkdir -p "$tmp/data"
# From the temporary folder, so nothing of the checkout (a .env, a config) is read.
(
  cd "$tmp"
  PARLA_SERVER_ADDR="127.0.0.1:$port" \
  PARLA_SERVER_PUBLIC_URL="$base" \
  PARLA_SERVER_DATA_DIR="$tmp/data" \
  PARLA_SERVER_MEDIA_RELAY=true \
  PARLA_SERVER_DEV_TOKENS="alice=smoke-token" \
    exec "$dir/parla-server" >"$tmp/server.log" 2>&1
) &
pid=$!

# Up to $wait_s seconds for the first answer (a bounded start-up wait, not polling of the product).
i=0
until curl -fsS "$base/.well-known/parla" -o "$tmp/discovery.json" 2>/dev/null; do
  kill -0 "$pid" 2>/dev/null || { cat "$tmp/server.log" >&2; die "parla-server exited"; }
  i=$((i + 1))
  [ "$i" -lt $((wait_s * 5)) ] || { cat "$tmp/server.log" >&2; die "no answer on $base in ${wait_s}s"; }
  sleep 0.2
done

grep -q "\"web_url\":\"$base/app/\"" "$tmp/discovery.json" || die "discovery does not advertise web_url $base/app/: $(cat "$tmp/discovery.json")"
grep -q '"web":{' "$tmp/discovery.json" || die "discovery does not advertise web"
say "discovery advertises the app"

code=$(curl -sS -o "$tmp/app.html" -w '%{http_code}' "$base/app/") || die "GET /app/ failed"
[ "$code" = 200 ] || die "GET /app/ answered $code, not 200"
grep -qi '<html' "$tmp/app.html" || die "GET /app/ is not an HTML page"
say "GET /app/ answered 200"

wasm=$(grep -Eo 'assets/parla_web_bg-[0-9a-f]+\.wasm' "$tmp/app.html" | head -n 1 || true)
[ -n "$wasm" ] || die "the page names no wasm module"
code=$(curl -sS -o /dev/null -w '%{http_code}' "$base/app/$wasm") || die "GET /app/$wasm failed"
[ "$code" = 200 ] || die "GET /app/$wasm answered $code, not 200"
say "GET /app/$wasm answered 200"

# The guest join page: the app's call module, served for any well-formed code.
callcode=AbCdEfGhIjKlMnOpQrStUv
code=$(curl -sS -D "$tmp/call.hdr" -o "$tmp/call.html" -w '%{http_code}' "$base/call/$callcode") || die "GET /call/<code> failed"
[ "$code" = 200 ] || die "GET /call/<code> answered $code, not 200 (does the archive embed the call module?)"
grep -qi '^content-security-policy:.*script-src '"'"'self'"'"' '"'"'wasm-unsafe-eval'"'"'' "$tmp/call.hdr" || die "GET /call/<code> has no guest script-src policy: $(cat "$tmp/call.hdr")"
callmain=$(grep -Eo 'main-[0-9a-f]+\.js' "$tmp/call.html" | head -n 1 || true)
[ -n "$callmain" ] || die "the call page names no main-*.js"
code=$(curl -sS -o /dev/null -w '%{http_code}' "$base/call/assets/$callmain") || die "GET /call/assets/$callmain failed"
[ "$code" = 200 ] || die "GET /call/assets/$callmain answered $code, not 200"
say "GET /call/<code> answered 200 with the guest policy, and /call/assets/$callmain is served"
say "PASS"
