#!/bin/sh
# Starts a temporary parla-server on a free port with three development users,
# runs parla-conformance against it and stops the server. Arguments are passed
# to parla-conformance. Exit status is the suite's.
set -eu
cd "$(dirname "$0")/../../apps/server"
target=${CARGO_TARGET_DIR:-target}
server=$target/debug/parla-server
suite=$target/debug/parla-conformance
dir=$(mktemp -d)
port=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
pid=
cleanup() {
  if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
  rm -rf "$dir"
}
trap cleanup EXIT INT TERM
PARLA_SERVER_ADDR="127.0.0.1:$port" \
PARLA_SERVER_PUBLIC_URL="http://127.0.0.1:$port" \
PARLA_SERVER_DATA_DIR="$dir" \
PARLA_SERVER_DEV_TOKENS="alice=conf-tok-alice,bob=conf-tok-bob,carol=conf-tok-carol" \
PARLA_SERVER_MEDIA_RELAY=true \
  "$server" serve >"$dir/server.log" 2>&1 &
pid=$!
i=0
until curl --noproxy '*' -fs "http://127.0.0.1:$port/.well-known/parla" >/dev/null 2>&1; do
  i=$((i + 1))
  if [ "$i" -gt 900 ] || ! kill -0 "$pid" 2>/dev/null; then
    echo "the server did not start (port $port, binary $server)" >&2
    if kill -0 "$pid" 2>/dev/null; then echo "it runs but does not answer discovery" >&2; fi
    cat "$dir/server.log" >&2
    curl --noproxy "*" -sv "http://127.0.0.1:$port/.well-known/parla" >&2 || true
    exit 2
  fi
  sleep 0.1
done
set +e
"$suite" --url "http://127.0.0.1:$port" \
  --token conf-tok-alice --token conf-tok-bob --token conf-tok-carol "$@"
status=$?
exit $status
