#!/bin/sh
# Builds one release of the Parla server for a Linux target (design doc
# 2026-11-29-independent-releases-design.md section 3; run through
# `mise run release:server -- <target>` by release-server.yml, on a runner
# of that architecture):
#
# - parla-server in release, --locked, with `--features guest-page` (the
#   call guest join page, built first by `mise run server:guest-page` into
#   apps/server/guest-page/dist or PARLA_GUEST_PAGE_DIST);
# - target/release-assets/parla-server-<version>-<target>.tar.gz with the
#   binary and apps/server/LICENSE in a parla-server-<version>-<target>/ folder;
# - target/release-assets/parla-server-<version>-<target>.cdx.json, a
#   CycloneDX SBOM of parla_server with the same features and target.
#
# <version> is apps/server/Cargo.toml's package version. CARGO (default
# `cargo`) stands in for cargo. PARLA_RELEASE_DRY_RUN=1 prints the commands
# instead of running them.
set -eu

for arg do
  shift
  [ "$arg" = "--" ] && continue
  set -- "$@" "$arg"
done

target=${1:-}
if [ -z "$target" ]; then
  echo "usage: mise run release:server -- <target triple, e.g. x86_64-unknown-linux-gnu>" >&2
  exit 2
fi

repo=$(cd "$(dirname "$0")/../.." && pwd -P)
server="$repo/apps/server"
CARGO=${CARGO:-cargo}
dry=${PARLA_RELEASE_DRY_RUN:-0}

dist=${PARLA_GUEST_PAGE_DIST:-$repo/apps/server/guest-page/dist}
if [ ! -f "$dist/index.html" ]; then
  echo "no guest page bundle at $dist: run \`mise run server:guest-page\` first" >&2
  exit 1
fi

version=$(awk '
  /^\[package\]/ { p = 1; next }
  /^\[/ { p = 0 }
  p && /^version = / { v = $3; gsub(/"/, "", v); print v; exit }
' "$server/Cargo.toml")
if [ -z "$version" ]; then
  echo "could not read the package version from $server/Cargo.toml" >&2
  exit 1
fi

base="parla-server-${version}-${target}"
out="$apps/server/target/release-assets"
stage="$out/$base"
targetdir=${CARGO_TARGET_DIR:-$apps/server/target}

run() {
  if [ "$dry" = "1" ]; then
    printf '%s\n' "$*"
  else
    "$@"
  fi
}

run mkdir -p "$out"
(cd "$server" && run "$CARGO" build --release --locked -p parla_server --bin parla-server --features guest-page --target "$target")

run rm -rf "$stage"
run mkdir -p "$stage"
run cp "$targetdir/$target/release/parla-server" "$apps/server/LICENSE" "$stage/"
run tar -C "$out" -czf "$out/$base.tar.gz" "$base/parla-server" "$base/LICENSE"
run rm -rf "$stage"

# cargo-cyclonedx has no output directory flag: it writes next to the crate's
# Cargo.toml under the overridden name, and the file is moved from there.
bom="$server/$base.cdx.json"
run rm -f "$bom"
(cd "$server" && run "$CARGO" cyclonedx --format json --features guest-page --target "$target" --override-filename "$base.cdx")
run mv "$bom" "$out/$base.cdx.json"

if [ "$dry" != "1" ]; then
  echo "wrote $out/$base.tar.gz and $out/$base.cdx.json"
fi
