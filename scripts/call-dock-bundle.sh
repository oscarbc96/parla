#!/bin/sh
# Puts the helper of the call's Dock icon (crates/desktop/call_dock) in a
# Parla.app as its own small app, with the version of the app around it.
# Signing is a later step. Usage: call-dock-bundle.sh <parla_call> <Parla.app>
set -eu

bin="${1:?usage: call-dock-bundle.sh <parla_call> <Parla.app>}"
app="${2:?usage: call-dock-bundle.sh <parla_call> <Parla.app>}"
root="$(cd "$(dirname "$0")/.." && pwd)"
src="$root/crates/desktop/call_dock/macos"
icons="$root/assets/icons/call"
out="$app/Contents/Helpers/Parla Call.app/Contents"

for f in "$bin" "$icons/Assets.car" "$icons/ParlaCall.icns"; do
  if [ ! -f "$f" ]; then
    echo "$f is missing (binary: cargo build -p call_dock; icon: mise run assets:icons on a Mac with Xcode)" >&2
    exit 1
  fi
done
version=$(awk -F '[<>]' '/<key>CFBundleShortVersionString</ { getline; print $3 }' "$app/Contents/Info.plist")
if [ -z "$version" ]; then
  echo "no CFBundleShortVersionString in $app/Contents/Info.plist" >&2
  exit 1
fi

mkdir -p "$out/MacOS" "$out/Resources"
# Copy only when changed, so an unchanged dev build keeps its signature.
if ! cmp -s "$bin" "$out/MacOS/parla_call"; then
  cp "$bin" "$out/MacOS/parla_call"
fi
# A downloaded release artifact loses the executable bit.
chmod +x "$out/MacOS/parla_call"
sed "s/@VERSION@/$version/" "$src/Info.plist" > "$out/Info.plist"
for l in $(awk -F'"' '/^code = /{print $2}' "$root/i18n/locales.toml"); do
  mkdir -p "$out/Resources/$l.lproj"
  cp "$src/$l.lproj/InfoPlist.strings" "$out/Resources/$l.lproj/"
done
cp "$icons/Assets.car" "$icons/ParlaCall.icns" "$out/Resources/"
