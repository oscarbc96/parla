#!/bin/sh
# Builds the browser app (web client design 9) into apps/web/dist, which a
# server embeds with `--features web-client` (or PARLA_WEB_DIST). Run through
# `mise run web:build`, which provides the wasm-bindgen CLI of the version in
# Cargo.lock and binaryen's wasm-opt.
#
# What goes in:
# - the app, apps/web, built for wasm32-unknown-unknown with the `web-release`
#   profile and `--locked`;
# - `wasm-bindgen --target web` glue, then `wasm-opt -Oz` (with local CSE and constant
#   hoisting, which only shrink the output) when it is installed;
# - the loader (apps/web/web: index.html, boot.css on top of
#   docs/design/tokens.css, boot.js) and the Inter faces the canvas text uses.
# - the call module (apps/web/call, package parla_web_call, its own cargo
#   workspace), a separate wasm file the GPUI app never links, into dist/call
#   (see "The call module" below).
# Every file goes to assets/ under a content-hashed name (`<name>-<16 hex>.<ext>`,
# a name and an extension the server accepts, apps/server/src/web_client_names.rs);
# index.html names them. `cargo deny` runs first (PARLA_WEB_SKIP_DENY=1 skips it).
#
# Environment: PARLA_WEB_MODE (`embedded`, the default, or `site`),
# PARLA_WEB_OUT (default apps/web/dist), CARGO_TARGET_DIR (default
# target/web-wasm), PARLA_WEB_VERSION (default the workspace version).
# PARLA_WEB_BASE (the public base of a static host, required for `site`; the
# server injects its own).
#
# The call module (the guest "join call" page, server spec 8.6.7, 8.6.10, and the
# call glue of the browser app) goes to dist/call: index.html, assets/ (content
# hashed) and root/ (the two files upstream fetches from fixed paths). What goes in:
# - the module itself, apps/web/call (our crate, our lockfile), on the shared
#   guest logic crate native_call_guest;
# - the browser library `videocall-client` 6.0.1 with our patch series
#   (apps/web/call/patches, design doc 2026-11-27-call-e2ee-design.md 8.2): the
#   published crate, checked against its crates.io checksum, the upstream commit it
#   records and that commit's source, unpacked into apps/web/call/.upstream/videocall-client
#   and patched there; the module's Cargo.toml points `[patch.crates-io]` at it;
# - three workers the upstream browser library loads at run time, compiled from the
#   upstream source at the tag of the library version we use (videocall-client-v6.0.1),
#   with upstream's own lockfile: the NetEq audio worker (`neteq`), the WebCodecs
#   video decoder worker (`videocall-codecs`) and the microphone encoder worklet
#   (`videocall-mic-encoder`, not published on crates.io), plus upstream's capture
#   polyfill script.
# Every wasm-bindgen output of the module (and of the three workers) gets a
# `wasm-opt -Oz` pass before it is hashed. Every dependency of every one is checked
# with cargo deny against apps/web/call/deny.toml before anything is built.
#
# `--call-prepare` stops after fetching and patching (what plain cargo commands in
# apps/web/call need; `mise run web:call-prepare`).
# More environment: PARLA_WEB_CALL_PROFILE (`release`, the default, or `dev`),
# PARLA_WEB_CALL_UPSTREAM_DIR (where the upstream source is fetched; default
# apps/web/call/.upstream/<rev>), PARLA_WEB_CALL_TARGET_DIR (default
# target/web-call-wasm; the upstream workers build in <it>-upstream).
set -eu

WASM_BINDGEN=0.2.130 # the version in Cargo.lock
BINARYEN=133 # binaryen's wasm-opt, for the -Oz pass of the call module
REV=8011b395d598a78c14efe791190aa906ae675c17 # tag videocall-client-v6.0.1
UPSTREAM=https://github.com/security-union/videocall-rs.git
CLIENT_CRATE=https://static.crates.io/crates/videocall-client/videocall-client-6.0.1.crate
CLIENT_SHA256=6c0a22b196c7f7462f475820e1082c54a37a8364bd9d4bb6ad46dc3bbd589c2c # crates.io checksum
TARGET=wasm32-unknown-unknown
repo=$(cd "$(dirname "$0")/../.." && pwd)
cd "$repo"
out=${PARLA_WEB_OUT:-$repo/apps/web/dist}
mode=${PARLA_WEB_MODE:-embedded}
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$repo/target/web-wasm}
call=$repo/apps/web/call
up=${PARLA_WEB_CALL_UPSTREAM_DIR:-$call/.upstream/$REV}
call_target=${PARLA_WEB_CALL_TARGET_DIR:-$repo/target/web-call-wasm}
call_work=$call/.upstream/work

say() { printf 'web: %s\n' "$*" >&2; }
die() { say "$*"; exit 1; }

case "$mode" in embedded | site) ;; *) die "PARLA_WEB_MODE must be embedded or site (got '$mode')" ;; esac
locked=$(awk '/^name = "wasm-bindgen"$/ {getline; gsub(/[^0-9.]/, "", $0); print; exit}' Cargo.lock)
[ "$locked" = "$WASM_BINDGEN" ] || die "Cargo.lock has wasm-bindgen $locked, this script is pinned to $WASM_BINDGEN: update both"
have=$(wasm-bindgen --version 2>/dev/null | awk '{print $2}')
[ "$have" = "$WASM_BINDGEN" ] ||
  die "wasm-bindgen $WASM_BINDGEN is needed (found '${have:-none}'); run through 'mise run web:build'"
rustup target list --installed 2>/dev/null | grep -qx "$TARGET" || rustup target add "$TARGET"

# ------------------------------------------------------ the call module
# Fetches the upstream source and unpacks and patches videocall-client.
call_prepare() {
  if [ ! -f "$up/.fetched" ]; then
    say "call: fetching upstream $REV"
    rm -rf "$up"
    mkdir -p "$up"
    git -C "$up" init -q
    git -C "$up" fetch -q --depth 1 "$UPSTREAM" "$REV"
    git -C "$up" -c advice.detachedHead=false checkout -q FETCH_HEAD
    [ "$(git -C "$up" rev-parse HEAD)" = "$REV" ] || die "upstream is not at $REV"
    touch "$up/.fetched"
  fi

  # Unpacked and patched again only when the crate or a patch changes, so cargo
  # does not rebuild it every run.
  lib=$call/.upstream/videocall-client
  stamp=$({ echo "$CLIENT_SHA256"; cat "$call"/patches/*.patch; } | shasum -a 256 | cut -c1-64)
  if [ "$(cat "$lib/.parla-patched" 2>/dev/null || true)" != "$stamp" ]; then
    say "call: patching videocall-client 6.0.1"
    crate=$call/.upstream/videocall-client-6.0.1.crate
    if [ ! -f "$crate" ] || [ "$(shasum -a 256 "$crate" | cut -d' ' -f1)" != "$CLIENT_SHA256" ]; then
      curl -fsSL -o "$crate.tmp" "$CLIENT_CRATE" || die "could not download $CLIENT_CRATE"
      mv "$crate.tmp" "$crate"
    fi
    [ "$(shasum -a 256 "$crate" | cut -d' ' -f1)" = "$CLIENT_SHA256" ] || die "videocall-client crate checksum mismatch"
    rm -rf "$lib" "$lib.tmp"
    mkdir -p "$lib.tmp"
    tar -xzf "$crate" -C "$lib.tmp" --strip-components 1
    [ "$(jq -r .git.sha1 "$lib.tmp/.cargo_vcs_info.json")" = "$REV" ] || die "the crate is not from upstream $REV"
    diff -r "$lib.tmp/src" "$up/videocall-client/src" >/dev/null || die "the crate's source differs from upstream $REV"
    for p in "$call"/patches/*.patch; do
      # The ceiling keeps git from treating this repository as the patch's root.
      (cd "$lib.tmp" && GIT_CEILING_DIRECTORIES=$call/.upstream git apply --whitespace=nowarn "$p") ||
        die "patch $(basename "$p") does not apply"
    done
    printf '%s\n' "$stamp" >"$lib.tmp/.parla-patched"
    mv "$lib.tmp" "$lib"
  fi
}

# Patch releases over upstream's lockfile, for advisories fixed since that
# tag (anyhow RUSTSEC-2026-0190, crossbeam-epoch RUSTSEC-2026-0204, serde_json
# RUSTSEC-2026-0649 and RUSTSEC-2026-0650, a yanked
# spin); the same versions as the module's own lockfile.
pin() {
  if grep -A1 "^name = \"$1\"\$" "$up/Cargo.lock" | grep -qx "version = \"$2\""; then
    (cd "$up" && cargo update -q -p "$1@$2" --precise "$3") || die "could not update $1 in upstream's lockfile"
  fi
}

# Upstream's workers as we build them: the pins above, and no analytics: upstream's
# `web` feature of `neteq` turns on `matomo-logger/worker` (a log bridge to Matomo,
# which also evaluates code at run time, refused by the page's policy). Drop it from
# the feature list; `neteq/src/web.rs` compiles that bridge only with the feature.
call_adjust_upstream() {
  pin anyhow 1.0.100 1.0.105
  pin crossbeam-epoch 0.9.18 0.9.21
  pin spin 0.9.8 0.9.9
  pin serde_json 1.0.145 1.0.157
  if grep -q '"matomo-logger/worker",' "$up/neteq/Cargo.toml"; then
    sed -i.bak '/"matomo-logger\/worker",/d' "$up/neteq/Cargo.toml"
    rm -f "$up/neteq/Cargo.toml.bak"
  fi
  grep -q 'matomo-logger/' "$up/neteq/Cargo.toml" && die "neteq still enables matomo-logger"
  return 0
}

# Every dependency of the module and of the three workers, against the module's deny.toml.
call_deny() {
  say "cargo deny: the call module"
  (cd "$call" && cargo deny --locked check)
  # The workers are checked with their own features only (the module's file
  # sets all-features, which for upstream would pull its native tools in).
  mkdir -p "$call_work"
  sed 's/^all-features = true/all-features = false/' "$call/deny.toml" >"$call_work/deny.toml"
  deny_upstream() {
    say "cargo deny: upstream $1"
    cargo deny --locked --config "$call_work/deny.toml" --manifest-path "$up/$1/Cargo.toml" $2 check
  }
  deny_upstream neteq "--no-default-features --features web"
  deny_upstream videocall-codecs "--no-default-features --features wasm"
  deny_upstream videocall-mic-encoder ""
}

if [ "${1:-}" = "--call-prepare" ]; then
  command -v jq >/dev/null || die "jq is needed (mise installs it)"
  call_prepare
  say "call: prepared $call/.upstream/videocall-client"
  exit 0
fi

command -v jq >/dev/null || die "jq is needed (mise installs it)"
have_opt=$(wasm-opt --version 2>/dev/null | awk '{print $3}')
[ "$have_opt" = "$BINARYEN" ] ||
  die "wasm-opt (binaryen) $BINARYEN is needed (found '${have_opt:-none}'); run through 'mise run web:build'"
call_locked=$(awk '/^name = "wasm-bindgen"$/ {getline; gsub(/[^0-9.]/, "", $0); print; exit}' "$call/Cargo.lock")
[ "$call_locked" = "$WASM_BINDGEN" ] || die "apps/web/call/Cargo.lock has wasm-bindgen $call_locked, this script is pinned to $WASM_BINDGEN: update both"
call_prepare
call_adjust_upstream

if [ -z "${PARLA_WEB_SKIP_DENY:-}" ]; then
  say "cargo deny"
  cargo deny --locked check
  call_deny
fi

# Panic locations and assertion messages carry the absolute path of every source
# file; dropping the build machine's prefixes makes them shorter (and the output
# the same on every machine). The wasm build only: RUSTFLAGS is set for this one cargo run.
remap="--remap-path-prefix=$repo="
for d in "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*; do
  if [ -d "$d" ]; then remap="$remap --remap-path-prefix=$d="; fi
done
rustc_commit=$(rustc -vV | awk '/^commit-hash/ {print $2}')
if [ -n "$rustc_commit" ]; then remap="$remap --remap-path-prefix=/rustc/$rustc_commit="; fi

say "cargo build ($TARGET, web-release)"
RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }$remap" cargo build --locked --target "$TARGET" -p parla_web --profile web-release
wasm=$CARGO_TARGET_DIR/$TARGET/web-release/parla_web.wasm
[ -f "$wasm" ] || die "$wasm was not built"

work=$CARGO_TARGET_DIR/web-dist-work
rm -rf "$work"
mkdir -p "$work"
say "wasm-bindgen"
wasm-bindgen --target web --no-typescript --out-dir "$work" --out-name parla_web "$wasm"
if command -v wasm-opt >/dev/null 2>&1; then
  say "wasm-opt -Oz"
  wasm-opt -Oz --local-cse --const-hoisting \
    --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext \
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
# The call module's two metas (@CALLJS@|@CALLWASM@) are filled once it is built (below).
if sed -e 's/@BASE@//g' -e 's/@PATH@//g' -e 's/@CALLJS@//g' -e 's/@CALLWASM@//g' -e 's/@CALLNETEQ@//g' -e 's/@CALLCODECS@//g' -e 's/@CALLTP@//g' -e 's/@CALLPCM@//g' "$out/index.html" |
  grep -q '@[A-Z]*@'; then
  die "index.html still has a placeholder"
fi
version=${PARLA_WEB_VERSION:-$(awk -F'"' '/^version = /{print $2; exit}' Cargo.toml)}
printf '%s\n' "$version" >"$out/version.txt"

# ------------------------------------------------------ the call module
# Built after the app, into dist/call.
case ${PARLA_WEB_CALL_PROFILE:-release} in
  release) pflag=--release ;;
  dev) pflag= ;;
  *) die "PARLA_WEB_CALL_PROFILE is release or dev" ;;
esac
# call_build <dir> <target dir> <cargo args...>: prints the .wasm it produced.
call_build() {
  dir=$1 tdir=$2
  shift 2
  res=$(cd "$dir" && CARGO_TARGET_DIR=$tdir cargo build --locked --target "$TARGET" $pflag \
    --message-format=json-render-diagnostics "$@" |
    jq -r 'select(.reason == "compiler-artifact") | .filenames[] | select(endswith(".wasm"))' |
    tail -n 1)
  [ -n "$res" ] && [ -f "$res" ] || die "no .wasm from cargo build $* in $dir"
  printf '%s\n' "$res"
}
say "building the call module"
page_wasm=$(call_build "$call" "$call_target" --lib)
say "building the NetEq worker"
neteq_wasm=$(call_build "$up" "$call_target-upstream" -p neteq --bin neteq_worker --no-default-features --features web)
say "building the video decoder worker"
codecs_wasm=$(call_build "$up" "$call_target-upstream" -p videocall-codecs --bin worker_decoder --no-default-features --features wasm)
say "building the microphone encoder"
mic_wasm=$(call_build "$up" "$call_target-upstream" -p videocall-mic-encoder --bin mic_encoder)

rm -rf "$call_work/bg"
mkdir -p "$call_work/bg"
wasm-bindgen --target web --no-typescript --out-dir "$call_work/bg" --out-name parla_web_call "$page_wasm"
for w in "neteq_worker:$neteq_wasm" "worker_decoder:$codecs_wasm" "mic_encoder:$mic_wasm"; do
  wasm-bindgen --target no-modules --no-typescript --out-dir "$call_work/bg" --out-name "${w%%:*}" "${w#*:}"
done

# The features are the ones wasm-bindgen's target_features section names
# (`wasm-opt --print-features` on a fresh build): bulk-memory,
# bulk-memory-opt, call-indirect-overlong, multivalue, mutable-globals,
# nontrapping-fptoint, reference-types and sign-ext. binaryen's defaults
# already enable them today; spelling them out keeps a defaults change from
# failing the build halfway.
say "wasm-opt -Oz: the call module and the three workers"
for f in "$call_work"/bg/*.wasm; do
  wasm-opt -Oz --local-cse --const-hoisting \
    --enable-bulk-memory --enable-bulk-memory-opt --enable-call-indirect-overlong \
    --enable-multivalue --enable-mutable-globals --enable-nontrapping-float-to-int \
    --enable-reference-types --enable-sign-ext \
    "$f" -o "$f.opt"
  mv "$f.opt" "$f"
done

# Assets get a content hash in their name (served as immutable); the page and
# the two files upstream fetches from fixed root paths do not.
cout=$out/call
rm -rf "$cout"
mkdir -p "$cout/assets" "$cout/root"
map=$call_work/map
: >"$map"
# put <file> <name>: copies into call/assets as <stem>-<hash>.<ext>, prints that name.
put() {
  h=$(shasum -a 256 "$1" | cut -c1-16)
  cstem=${2%.*}
  cext=${2##*.}
  cn="$cstem-$h.$cext"
  cp "$1" "$cout/assets/$cn"
  printf '%s %s\n' "$2" "$cn" >>"$map"
  printf '%s\n' "$cn"
}
cglue=$(put "$call_work/bg/parla_web_call.js" parla_web_call.js)
cwasm=$(put "$call_work/bg/parla_web_call_bg.wasm" parla_web_call_bg.wasm)
printf 'import init from "./%s";\ninit({ module_or_path: new URL("./%s", import.meta.url) });\n' "$cglue" "$cwasm" >"$call_work/main.js"
put "$call_work/main.js" main.js >/dev/null
for w in neteq_worker worker_decoder; do
  g=$(put "$call_work/bg/$w.js" "$w.js")
  b=$(put "$call_work/bg/${w}_bg.wasm" "${w}_bg.wasm")
  # Both addresses relative to the worker script itself (/call/assets/).
  printf 'importScripts(new URL("./%s", self.location).href);\nwasm_bindgen({ module_or_path: new URL("./%s", self.location) });\n' "$g" "$b" >"$call_work/${w}_loader.js"
  l=$(put "$call_work/${w}_loader.js" "${w}_loader.js")
  case $w in neteq_worker) cneteq=$l ;; *) ccodecs=$l ;; esac
done
ctp=$(put "$up/dioxus-ui/static/capture/track-processor.js" track-processor.js)
cpcm=$(put "$call/.upstream/videocall-client/src/scripts/pcmPlayerWorker.js" pcm_player_worklet.js)
# The app's page names the module's glue and wasm (not main.js, the guest page's): the
# page imports the first on the first call and gives it the second. It also names the
# worker loaders and the capture polyfill the module reads from its page (boot.js adds
# them as elements before importing the module). Hashed names are plain.
sed -i.bak -e "s|@CALLJS@|$cglue|" -e "s|@CALLWASM@|$cwasm|" -e "s|@CALLNETEQ@|$cneteq|" -e "s|@CALLCODECS@|$ccodecs|" -e "s|@CALLTP@|$ctp|" -e "s|@CALLPCM@|$cpcm|" "$out/index.html" &&
  rm -f "$out/index.html.bak"
if sed -e 's/@BASE@//g' -e 's/@PATH@//g' "$out/index.html" | grep -q '@[A-Z]*@'; then
  die "index.html still has a placeholder after the call module"
fi
put "$call/web/style.css" style.css >/dev/null
cp "$up/videocall-mic-encoder/mic_encoder_worklet.js" "$cout/root/mic_encoder_worklet.js"
cp "$call_work/bg/mic_encoder_bg.wasm" "$cout/root/mic_encoder_bg.wasm"

cp "$call/web/index.html" "$cout/index.html"
while read -r cname chashed; do
  sed -i.bak "s|{{$cname}}|assets/$chashed|g" "$cout/index.html"
done <"$map"
rm -f "$cout/index.html.bak"
if grep -q '{{' "$cout/index.html"; then
  die "call/index.html still has a placeholder: $(grep -o '{{[^}]*}}' "$cout/index.html" | head -n 1)"
fi
if grep -rqil matomo "$cout"; then
  die "the call bundle mentions matomo: $(grep -ril matomo "$cout" | head -n 3)"
fi
for f in "$cout"/assets/* "$cout"/root/*; do
  n=$(basename "$f")
  printf '%s' "$n" | grep -Eq '^[A-Za-z0-9_][A-Za-z0-9_.-]*$' || die "call/$n is not a plain file name"
  case "$n" in *.js | *.wasm | *.css) ;; *) die "call/$n: not a type the server serves" ;; esac
done

# What the server's build.rs refuses fails here first.
for f in "$out"/assets/*; do
  n=$(basename "$f")
  printf '%s' "$n" | grep -Eq '^[A-Za-z0-9_][A-Za-z0-9_.-]*$' || die "assets/$n is not a plain file name"
  case "$n" in *.js | *.wasm | *.css | *.ttf) ;; *) die "assets/$n: the server does not serve this type" ;; esac
done

bun "$repo/scripts/web/check-budget.ts" "$out" "$repo/apps/web/tests/perf_budget.toml" || die "over the size budget"

size=$(wc -c <"$out/assets/$wasm_name" | tr -d ' ')
csize=$(wc -c <"$cout/assets/$cwasm" | tr -d ' ')
say "done: $out (wasm $size bytes, call wasm $csize bytes, mode $mode)"
