#!/bin/sh
# Builds the browser app (web client design 9) into apps/web/dist, which a
# server embeds with `--features web-client` (or PARLA_WEB_DIST). Run through
# `mise run web:build`, which provides the wasm-bindgen CLI of the version in
# Cargo.lock and binaryen's wasm-opt.
#
# What goes in:
# - the app, apps/web, built for wasm32-unknown-unknown with the `web-release`
#   profile and `--locked`;
# - `wasm-bindgen --target web` glue, then `wasm-opt -Oz` when it is installed;
# - the loader (apps/web/web: index.html, boot.css on top of
#   docs/design/tokens.css, boot.js) and the Inter faces the canvas text uses.
# Every file goes to assets/ under a content-hashed name (`<name>-<16 hex>.<ext>`,
# a name and an extension the server accepts, apps/server/src/web_client_names.rs);
# index.html names them. `cargo deny` runs first (PARLA_WEB_SKIP_DENY=1 skips it).
#
# Environment: PARLA_WEB_MODE (`embedded`, the default, or `site`),
# PARLA_WEB_OUT (default apps/web/dist), CARGO_TARGET_DIR (default
# target/web-wasm), PARLA_WEB_VERSION (default the workspace version).
# PARLA_WEB_BASE (the public base of a static host, required for `site`; the
# server injects its own).
set -eu

WASM_BINDGEN=0.2.130 # the version in Cargo.lock
TARGET=wasm32-unknown-unknown
repo=$(cd "$(dirname "$0")/../.." && pwd)
cd "$repo"
out=${PARLA_WEB_OUT:-$repo/apps/web/dist}
mode=${PARLA_WEB_MODE:-embedded}
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$repo/target/web-wasm}

say() { printf 'web: %s\n' "$*" >&2; }
die() { say "$*"; exit 1; }

case "$mode" in embedded | site) ;; *) die "PARLA_WEB_MODE must be embedded or site (got '$mode')" ;; esac
locked=$(awk '/^name = "wasm-bindgen"$/ {getline; gsub(/[^0-9.]/, "", $0); print; exit}' Cargo.lock)
[ "$locked" = "$WASM_BINDGEN" ] || die "Cargo.lock has wasm-bindgen $locked, this script is pinned to $WASM_BINDGEN: update both"
have=$(wasm-bindgen --version 2>/dev/null | awk '{print $2}')
[ "$have" = "$WASM_BINDGEN" ] ||
  die "wasm-bindgen $WASM_BINDGEN is needed (found '${have:-none}'); run through 'mise run web:build'"
rustup target list --installed 2>/dev/null | grep -qx "$TARGET" || rustup target add "$TARGET"

if [ -z "${PARLA_WEB_SKIP_DENY:-}" ]; then
  say "cargo deny"
  cargo deny --locked check
fi

say "cargo build ($TARGET, web-release)"
cargo build --locked --target "$TARGET" -p parla_web --profile web-release
wasm=$CARGO_TARGET_DIR/$TARGET/web-release/parla_web.wasm
[ -f "$wasm" ] || die "$wasm was not built"

work=$CARGO_TARGET_DIR/web-dist-work
rm -rf "$work"
mkdir -p "$work"
say "wasm-bindgen"
wasm-bindgen --target web --no-typescript --out-dir "$work" --out-name parla_web "$wasm"
if command -v wasm-opt >/dev/null 2>&1; then
  say "wasm-opt -Oz"
  wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext \
    --enable-mutable-globals --enable-reference-types --enable-simd \
    "$work/parla_web_bg.wasm" -o "$work/parla_web_bg.opt.wasm"
  mv "$work/parla_web_bg.opt.wasm" "$work/parla_web_bg.wasm"
else
  say "wasm-opt not found: the module is not optimised further"
fi

rm -rf "$out"
mkdir -p "$out/assets"

# Copies $1 to assets/<stem>-<hash>.<ext> and prints the file name.
hashed() {
  src=$1 stem=$2 ext=$3
  hash=$(shasum -a 256 "$src" | cut -c1-16)
  name=$stem-$hash.$ext
  cp "$src" "$out/assets/$name"
  printf '%s' "$name"
}

js=$(hashed "$work/parla_web.js" parla_web js)
wasm_name=$(hashed "$work/parla_web_bg.wasm" parla_web_bg wasm)
boot=$(hashed apps/web/web/boot.js boot js)
cat docs/design/tokens.css apps/web/web/boot.css >"$work/boot.css"
css=$(hashed "$work/boot.css" boot css)
fonts=
for f in assets/fonts/Inter-*.ttf; do
  base=$(basename "$f" .ttf)
  name=$(hashed "$f" "$base" ttf)
  fonts=${fonts:+$fonts,}$name
done

sed -e "s|@MODE@|$mode|" \
  -e "s|@FONTS@|$fonts|" \
  -e "s|@JS@|$js|g" \
  -e "s|@WASM@|$wasm_name|g" \
  -e "s|@CSS@|$css|" \
  -e "s|@BOOT@|$boot|" \
  apps/web/web/index.html >"$out/index.html"
# The server fills @BASE@ with its public address of the app (path prefix
# included); a static host sets PARLA_WEB_BASE.
# A site build must name its base (the assets are paths under it).
[ "$mode" != site ] || [ -n "${PARLA_WEB_BASE:-}" ] || die "PARLA_WEB_MODE=site needs PARLA_WEB_BASE"
if [ -n "${PARLA_WEB_BASE:-}" ]; then
  # The base ends with a slash; the path part is what follows the host.
  . "$repo/scripts/web/base-path.sh"
  case "$PARLA_WEB_BASE" in */) base=$PARLA_WEB_BASE ;; *) base=$PARLA_WEB_BASE/ ;; esac
  path=$(web_base_path "$base")
  # `&` and the delimiter mean something to sed's replacement.
  esc() { printf '%s' "$1" | sed -e 's/[\\&|]/\\&/g'; }
  sed -i.bak -e "s|@BASE@|$(esc "$base")|g" -e "s|@PATH@|$(esc "$path")|g" "$out/index.html" &&
    rm -f "$out/index.html.bak"
fi
if sed -e 's/@BASE@//g' -e 's/@PATH@//g' "$out/index.html" | grep -q '@[A-Z]*@'; then
  die "index.html still has a placeholder"
fi
version=${PARLA_WEB_VERSION:-$(awk -F'"' '/^version = /{print $2; exit}' Cargo.toml)}
printf '%s\n' "$version" >"$out/version.txt"

# What the server's build.rs refuses fails here first.
for f in "$out"/assets/*; do
  n=$(basename "$f")
  printf '%s' "$n" | grep -Eq '^[A-Za-z0-9_][A-Za-z0-9_.-]*$' || die "assets/$n is not a plain file name"
  case "$n" in *.js | *.wasm | *.css | *.ttf) ;; *) die "assets/$n: the server does not serve this type" ;; esac
done

bun "$repo/scripts/web/check-budget.ts" "$out" "$repo/apps/web/tests/perf_budget.toml" || die "over the size budget"

size=$(wc -c <"$out/assets/$wasm_name" | tr -d ' ')
say "done: $out (wasm $size bytes, mode $mode)"
