#!/bin/sh
# End-to-end check of webinars over a real relay with real call encryption
# (outside the default gates; design doc
# docs/specs/2026-11-29-call-webinars-design.md): builds parla-server (debug)
# and the native provider crate's `webinar_e2e` example (the calls crate's
# RelayCall on synthetic audio devices), then runs the example, which starts
# the server on a temporary data directory with the media relay on, adds two
# people to the demo seed, and prints one PASS or FAIL line per step: roles,
# one MLS group, a listening audience, the audience count, hands, promotion,
# demotion, Q&A, summed reactions. Run with `mise run server:webinar-e2e`.
# Builds use $CARGO (default cargo; a build wrapper's own target directory
# and lock apply). About a minute.
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
server=$repo/apps/server
say() { printf 'webinar-e2e: %s\n' "$*" >&2; }
die() { say "$*"; exit 1; }
command -v jq >/dev/null || die "jq is needed (mise installs it)"
artifacts='select(.reason == "compiler-artifact" and .executable != null) | "\(.target.name) \(.executable)"'

say "building parla-server"
built=$(cd "$server" && ${CARGO:-cargo} build -p parla_server --bin parla-server \
  --message-format=json-render-diagnostics | jq -r "$artifacts")
bin=$(printf '%s\n' "$built" | awk '$1 == "parla-server" { print $2 }' | tail -n 1)
[ -x "$bin" ] || die "no parla-server binary"

say "building webinar_e2e (client workspace)"
built=$(cd "$repo" && ${CARGO:-cargo} build -p native --example webinar_e2e \
  --message-format=json-render-diagnostics | jq -r "$artifacts")
e2e=$(printf '%s\n' "$built" | awk '$1 == "webinar_e2e" { print $2 }' | tail -n 1)
[ -x "$e2e" ] || die "no webinar_e2e binary"

PARLA_SERVER_BIN=$bin "$e2e"
