#!/bin/sh
# Builds one release of the Parla server for a Linux target (design doc
# 2026-11-29-independent-releases-design.md section 3; run through
# `mise run release:server -- <target>` by release-server.yml, on a runner
# of that architecture):
#
# - parla-server in release, --locked, with `--features web-client`: the
#   browser app, built first by `mise run web:build` into apps/web/dist or
#   PARLA_WEB_DIST, is embedded, and with it its call module (dist/call),
#   which serves the guest join page. PARLA_RELEASE_BUILD=1 makes build.rs
#   fail on a missing client instead of warning;
# - target/release-assets/parla-server-<version>-<target>.tar.gz with the
#   binary, apps/server/LICENSE and, for the embedded app, the repository
#   LICENSE (MPL-2.0) as LICENSE-parla-web and its CycloneDX SBOM
#   (PARLA_WEB_SBOM, made by `mise run release:web`) as parla-web.cdx.json, in
#   a parla-server-<version>-<target>/ folder;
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

webdist=${PARLA_WEB_DIST:-$repo/apps/web/dist}
if [ ! -f "$webdist/index.html" ]; then
  echo "no browser app build at $webdist: run \`mise run web:build\` first (a server release embeds it)" >&2
  exit 1
fi
if [ ! -f "$webdist/call/index.html" ]; then
  echo "no call module in the browser app build at $webdist/call: \`mise run web:build\` makes it (it serves the guest join page)" >&2
  exit 1
fi
callmain=$(find "$webdist/call/assets" -name 'main-*.js' 2>/dev/null | head -n 1)
if [ -z "$callmain" ]; then
  echo "the call module in $webdist/call has no assets/main-*.js: \`mise run web:build\` makes it" >&2
  exit 1
fi
echo "embedding the browser app in $webdist (call module: $(basename "$callmain"))" >&2
websbom=${PARLA_WEB_SBOM:-}
if [ -z "$websbom" ] || [ ! -f "$websbom" ]; then
  echo "no browser app SBOM (PARLA_WEB_SBOM='$websbom'): \`mise run release:web\` writes one" >&2
  exit 1
fi

version=$(awk '
  /^\[(workspace\.)?package\]/ { p = 1; next }
  /^\[/ { p = 0 }
  p && /^version = / { v = $3; gsub(/"/, "", v); print v; exit }
' "$server/Cargo.toml")
if [ -z "$version" ]; then
  echo "could not read the package version from $server/Cargo.toml" >&2
  exit 1
fi

base="parla-server-${version}-${target}"
out="$server/target/release-assets"
stage="$out/$base"
targetdir=${CARGO_TARGET_DIR:-$server/target}

run() {
  if [ "$dry" = "1" ]; then
    printf '%s\n' "$*"
  else
    "$@"
  fi
}

run mkdir -p "$out"
(cd "$server" && run env PARLA_WEB_DIST="$webdist" PARLA_RELEASE_BUILD=1 \
  "$CARGO" build --release --locked -p parla_server --bin parla-server --features web-client --target "$target")

run rm -rf "$stage"
run mkdir -p "$stage"
run cp "$targetdir/$target/release/parla-server" "$server/LICENSE" "$stage/"
run cp "$repo/LICENSE" "$stage/LICENSE-parla-web"
run cp "$websbom" "$stage/parla-web.cdx.json"
run tar -C "$out" -czf "$out/$base.tar.gz" "$base/parla-server" "$base/LICENSE" "$base/LICENSE-parla-web" "$base/parla-web.cdx.json"
run rm -rf "$stage"

# cargo-cyclonedx has no output directory flag: it writes next to the crate's
# Cargo.toml under the overridden name, and the file is moved from there.
bom="$server/$base.cdx.json"
run rm -f "$bom"
(cd "$server" && run "$CARGO" cyclonedx --format json --features web-client --target "$target" --override-filename "$base.cdx")
run mv "$bom" "$out/$base.cdx.json"

if [ "$dry" != "1" ]; then
  echo "wrote $out/$base.tar.gz and $out/$base.cdx.json"
fi
