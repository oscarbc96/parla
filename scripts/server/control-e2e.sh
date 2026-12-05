#!/bin/sh
# End-to-end check of pointers and remote control over a real relay with real
# call encryption (outside the default gates; design doc
# docs/specs/2026-11-28-call-remote-control-design.md): builds parla-server
# (debug) and the native provider crate's `control_e2e` example (the calls
# crate's RelayCall with the recording platform fakes), then runs the example,
# which starts the server on a temporary data directory with the media relay
# on and prints one PASS or FAIL line per step. Run with
# `mise run server:control-e2e`. Builds use $CARGO (default cargo; a build
# wrapper's own target directory and lock apply). About two minutes (the 60 s
# request block runs in real time).
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
server=$repo/apps/server
say() { printf 'control-e2e: %s\n' "$*" >&2; }
die() { say "$*"; exit 1; }
command -v jq >/dev/null || die "jq is needed (mise installs it)"
artifacts='select(.reason == "compiler-artifact" and .executable != null) | "\(.target.name) \(.executable)"'

say "building parla-server"
built=$(cd "$server" && ${CARGO:-cargo} build -p parla_server --bin parla-server \
  --message-format=json-render-diagnostics | jq -r "$artifacts")
bin=$(printf '%s\n' "$built" | awk '$1 == "parla-server" { print $2 }' | tail -n 1)
[ -x "$bin" ] || die "no parla-server binary"

say "building control_e2e (client workspace)"
built=$(cd "$repo" && ${CARGO:-cargo} build -p native --example control_e2e \
  --message-format=json-render-diagnostics | jq -r "$artifacts")
e2e=$(printf '%s\n' "$built" | awk '$1 == "control_e2e" { print $2 }' | tail -n 1)
[ -x "$e2e" ] || die "no control_e2e binary"

PARLA_SERVER_BIN=$bin "$e2e"
