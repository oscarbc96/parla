#!/bin/sh
set -eu

root=$(git rev-parse --show-toplevel)
cd "$root"

# One Rust target; PARLA_LINUX_TARGET picks another (aarch64-unknown-linux-gnu).
target=${PARLA_LINUX_TARGET:-x86_64-unknown-linux-gnu}
# deb_arch and appimage_arch are the names cargo-packager gives its files;
# arch is the one the release assets carry, the macOS dmgs' x86_64 or arm64.
case $target in
  x86_64-*) deb_arch=amd64 appimage_arch=x86_64 arch=x86_64 ;;
  aarch64-*) deb_arch=arm64 appimage_arch=aarch64 arch=arm64 ;;
  *)
    echo "unsupported Linux target: $target" >&2
    exit 1
    ;;
esac

version=${PARLA_RELEASE_VERSION:-$(cargo metadata --no-deps --format-version 1 | jq -r '.packages[] | select(.name == "parla") | .version' | head -n 1)}
if [ -z "$version" ] || [ "$version" = "null" ]; then
  echo "could not determine the parla version" >&2
  exit 1
fi

out="$root/target/release-assets"
mkdir -p "$out"

# The hicolor icons (crates/parla/Cargo.toml) are the app PNGs, 16 to 512 px.
for px in 16 32 64 128 256 512 512@2x; do
  if [ ! -f "assets/icons/app/icon-$px.png" ]; then
    echo "assets/icons/app/icon-$px.png is missing; rendering the app icons"
    cargo run -q -p parla --example app_icons
    break
  fi
done

cargo build --release -p parla --target "$target"

# cargo-packager 0.11.8: the .deb carries /usr/bin/parla, the hicolor icons and
# crates/parla/linux/parla.desktop; the AppImage is built from the same tree
# (linuxdeploy, downloaded by the packager on first use).
# cargo-packager caches linuxdeploy's AppRun with mode 0744 and copies it into
# the AppDir; appimagetool rejects an AppRun other users cannot run (v0.0.4's
# Linux job). Make the cached copy world-executable, before packaging and, when
# the first run downloaded it, before one retry.
cache_dir=${XDG_CACHE_HOME:-$HOME/.cache}/.cargo-packager/AppImage
open_apprun() {
  found=0
  for f in "$cache_dir"/AppRun-*; do
    [ -f "$f" ] || continue
    chmod a+rx "$f"
    found=1
  done
  [ "$found" = 1 ]
}
pack() {
  cargo packager -p parla --release --formats deb,appimage --target "$target" --out-dir "$out"
}
open_apprun || true
if ! pack; then
  open_apprun || exit 1
  echo "retrying with the cached AppRun executable for everyone" >&2
  pack
fi

# Stable asset names beside the macOS dmgs: Parla-<version>-linux-<arch>.
deb="$out/Parla-${version}-linux-${arch}.deb"
appimage="$out/Parla-${version}-linux-${arch}.AppImage"
mv "$out/parla_${version}_${deb_arch}.deb" "$deb"
mv "$out/parla_${version}_${appimage_arch}.AppImage" "$appimage"
chmod +x "$appimage"

echo "wrote $deb"
echo "wrote $appimage"
