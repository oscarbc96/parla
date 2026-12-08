#!/bin/sh
# Builds parla-server with the `perf` profile (only the binary: no dev
# dependencies), runs the ignored perf test against it, keeps the report as
# target/perf-summary.md and deletes target/perf unless PARLA_PERF_KEEP is set.
set -u
cd "$(dirname "$0")/../../apps/server" || exit
target=${CARGO_TARGET_DIR:-target}
cargo build --profile perf -p parla_server --bin parla-server || exit $?
PARLA_PERF_BIN="$(pwd)/$target/perf/parla-server" \
  cargo test -p parla_server --test it -- perf:: --ignored --nocapture
status=$?
if [ -f "$target/perf/summary.md" ]; then cp "$target/perf/summary.md" "$target/perf-summary.md"; fi
if [ -z "${PARLA_PERF_KEEP:-}" ]; then rm -rf "$target/perf"; fi
exit $status
