#!/usr/bin/env bash
# Regenerates the native app icons from the Parla brand mark.
#
# The macOS Icon Composer source (`assets/icons/app/Parla.icon`) carries the
# mark as a transparent SVG, so the iOS dark variant and the Android adaptive
# foreground come from the same art as the desktop icon. `sips` is built into
# macOS; no extra image tool is needed. Run with `mise run mobile:icons` after
# the brand mark changes.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
mark="$root/assets/icons/app/Parla.icon/Assets/mark.svg"
res="$root/apps/android/app/src/main/res"
ios="$root/apps/ios/ParlaApp/Assets.xcassets/AppIcon.appiconset"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

test -f "$mark"
command -v sips >/dev/null || {
  echo "sips is required (macOS) to render the brand SVG" >&2
  exit 1
}
mkdir -p "$ios" "$res"

# A full-bleed square: the brand mark over a solid background.
square() {
  local background="$1" out="$2"
  {
    echo '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="1024" height="1024">'
    echo "<rect width=\"1024\" height=\"1024\" fill=\"$background\"/>"
    sed '1d;$d' "$mark"
    echo '</svg>'
  } > "$out"
}

square '#F8F7F5' "$tmp/light.svg"
square '#121215' "$tmp/dark.svg"
sips -s format png "$tmp/light.svg" --out "$tmp/light.png" >/dev/null
sips -s format png "$tmp/dark.svg" --out "$tmp/dark.png" >/dev/null


# Android adaptive icons keep the mark inside the 66dp safe circle: the raw
# 1024 art reaches past the mask and its tail reads as a square at small sizes.
{
  echo '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="1024" height="1024">'
  echo '<g transform="translate(179.2,179.2) scale(0.65)">'
  sed '1d;$d' "$mark"
  echo '</g>'
  echo '</svg>'
} > "$tmp/foreground.svg"
sips -s format png "$tmp/foreground.svg" --out "$tmp/foreground.png" >/dev/null

# iOS: the light icon must have no alpha channel; the dark variant stays
# transparent so iOS supplies its own dark background.
sips -s format jpeg -s formatOptions 100 "$tmp/light.png" --out "$tmp/light.jpg" >/dev/null
sips -s format png "$tmp/light.jpg" --out "$ios/AppIcon.png" >/dev/null
cp "$tmp/foreground.png" "$ios/AppIcon-Dark.png"

# mdpi/hdpi/xhdpi/xxhdpi/xxxhdpi -> 48dp launcher, 108dp adaptive foreground.
for entry in mdpi:48 hdpi:72 xhdpi:96 xxhdpi:144 xxxhdpi:192; do
  density="${entry%%:*}"
  legacy="${entry##*:}"
  adaptive=$((legacy * 108 / 48))
  rm -rf "$res/mipmap-$density" "$res/mipmap-night-$density"
  mkdir -p "$res/mipmap-$density" "$res/mipmap-night-$density"

  sips -z "$legacy" "$legacy" "$tmp/light.png" \
    --out "$res/mipmap-$density/ic_launcher.png" >/dev/null
  sips -z "$legacy" "$legacy" "$tmp/dark.png" \
    --out "$res/mipmap-night-$density/ic_launcher.png" >/dev/null
  sips -z "$adaptive" "$adaptive" "$tmp/foreground.png" \
    --out "$res/mipmap-$density/ic_launcher_foreground.png" >/dev/null
  cp "$res/mipmap-$density/ic_launcher_foreground.png" \
    "$res/mipmap-$density/ic_launcher_monochrome.png"
done

echo "iOS: $ios"
echo "Android: $res/mipmap-*"
