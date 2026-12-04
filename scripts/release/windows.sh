#!/bin/sh
set -eu

root=$(git rev-parse --show-toplevel)
cd "$root"

target=${PARLA_WINDOWS_TARGET:-x86_64-pc-windows-msvc}
case $target in
  x86_64-*) arch=x64 ;;
  aarch64-*) arch=arm64 ;;
  *)
    echo "unsupported Windows target: $target" >&2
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

# build.rs embeds the official plugin packages' hashes from this index. The
# release workflow downloads the plugins job's packages (the files the
# release publishes) first, so every platform names the same packages;
# locally they are built here.
if [ ! -f target/plugins/packages/index.json ]; then
  mise run client-plugins:package
fi

# The installer icon and the icon build.rs embeds into parla.exe.
if [ ! -f assets/icons/app/icon.ico ]; then
  echo "assets/icons/app/icon.ico is missing; rendering the app icons"
  cargo run -q -p parla --example app_icons
fi

cargo build --release -p parla --target "$target"

# cargo-packager 0.11.8 downloads NSIS on first use and writes
# parla_<version>_<arch>-setup.exe.
cargo packager -p parla --release --formats nsis --target "$target" --out-dir "$out"

setup="$out/Parla-${version}-windows-${arch}-setup.exe"
mv "$out/parla_${version}_${arch}-setup.exe" "$setup"

echo "wrote $setup"
