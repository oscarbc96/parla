#!/bin/sh
# Packs one release of the Parla browser app (run through `mise run release:web`
# by release-web.yml after `mise run web:build`):
#
# - target/release-assets/parla-web-<version>.tar.gz holds the built app
#   (apps/web/dist, or PARLA_WEB_DIST, with the call module in call/) and the repo LICENSE in a
#   parla-web-<version>/ folder. A server embeds that folder's contents with
#   `--features web-client` (PARLA_WEB_DIST), or a static host serves it.
# - CycloneDX SBOM: target/release-assets/parla-web-<version>.cdx.json, of
#   parla_web for wasm32-unknown-unknown (cargo-cyclonedx).
#
# <version> is apps/web/version.txt (PARLA_WEB_RELEASE_VERSION overrides it).
# The archive is reproducible: files sorted by name, mtime fixed at 1980-01-01,
# owner 0, modes 755 (folders) and 644 (files), no gzip name or time. PARLA_WEB_RELEASE_OUT changes the output
# directory; PARLA_WEB_SKIP_SBOM=1 skips the SBOM (the tests do).
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd -P)
cd "$repo"
dist=${PARLA_WEB_DIST:-$repo/apps/web/dist}
out=${PARLA_WEB_RELEASE_OUT:-$repo/target/release-assets}

if [ ! -f "$dist/index.html" ]; then
  echo "no browser app build at $dist: run \`mise run web:build\` first" >&2
  exit 1
fi
version=${PARLA_WEB_RELEASE_VERSION:-$(tr -d '[:space:]' <apps/web/version.txt)}
if ! printf '%s' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.-]+)?$'; then
  echo "bad version '$version' (apps/web/version.txt)" >&2
  exit 1
fi

base="parla-web-$version"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/$base" "$out"
cp -R "$dist/." "$work/$base/"
cp LICENSE "$work/$base/LICENSE"

# Fixed modes (the umask differs between machines) and one fixed mtime for every file and folder.
find "$work/$base" -type d -exec chmod 755 {} +
find "$work/$base" -type f -exec chmod 644 {} +
find "$work/$base" -exec touch -t 198001010000 {} +
(
  cd "$work"
  # Sorted by byte order, not the locale.
  find "$base" | LC_ALL=C sort >list
  if tar --version 2>/dev/null | grep -q 'GNU tar'; then
    tar --no-recursion --owner=0 --group=0 --numeric-owner --format=ustar -cf - -T list
  else
    # bsdtar
    tar --no-recursion --uid 0 --gid 0 --uname '' --gname '' --format ustar -cf - -T list
  fi | gzip -n -9 >"$out/$base.tar.gz"
)
echo "wrote $out/$base.tar.gz"

if [ -z "${PARLA_WEB_SKIP_SBOM:-}" ]; then
  # cargo-cyclonedx has no output directory flag: it writes next to the crate's
  # Cargo.toml of every workspace member under the overridden name; parla_web's
  # file is moved from there.
  cargo cyclonedx --format json --manifest-path apps/web/Cargo.toml --target wasm32-unknown-unknown --override-filename "$base.cdx"
  mv "apps/web/$base.cdx.json" "$out/$base.cdx.json"
  # It writes one file per workspace member; only parla_web's is the SBOM.
  find apps crates -name "$base.cdx.json" -delete
  echo "wrote $out/$base.cdx.json"
fi
