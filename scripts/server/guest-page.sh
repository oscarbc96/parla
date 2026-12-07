#!/bin/sh
# Builds the call guest join page (server spec 8.6.7, 8.6.10) into
# apps/server/guest-page/dist, which the server embeds with
# `--features guest-page`. Run through `mise run server:guest-page`, which
# provides the wasm-bindgen CLI and the binaryen `wasm-opt` of the exact
# versions below.
#
# What goes in:
# - the page itself, apps/server/guest-page (our crate, our lockfile);
# - the browser library `videocall-client` 6.0.1 with our patch series
#   (apps/server/guest-page/patches, design doc 2026-11-27-call-e2ee-design.md 8.2):
#   the published crate, checked against its crates.io checksum, the upstream
#   commit it records and that commit's source, unpacked into
#   apps/server/guest-page/.upstream/videocall-client and patched there; the page's
#   Cargo.toml points `[patch.crates-io]` at it;
# - three workers the upstream browser library loads at run time, compiled
#   from the upstream source at the tag of the library version we use
#   (videocall-client-v6.0.1), with upstream's own lockfile: the NetEq audio
#   worker (`neteq`), the WebCodecs video decoder worker (`videocall-codecs`)
#   and the microphone encoder worklet (`videocall-mic-encoder`, not
#   published on crates.io), plus upstream's capture polyfill script.
# Every wasm-bindgen output (the page and the three workers) gets a
# `wasm-opt -Oz` pass before it is hashed into the bundle.
# Every dependency of every one is checked with cargo deny against
# apps/server/guest-page/deny.toml before anything is built.
#
# `--prepare` stops after fetching and patching (what plain cargo commands in
# apps/server/guest-page need; `mise run server:guest-page-prepare`).
#
# Environment: CARGO (default `cargo`; every cargo command that builds or
# touches a lockfile goes through it, so a wrapper that serialises builds can
# stand in), PARLA_GUEST_PAGE_PROFILE (`release`, the default, or `dev`),
# PARLA_GUEST_UPSTREAM_DIR (where the upstream source is fetched; default
# apps/server/guest-page/.upstream/<rev>).
set -eu

REV=8011b395d598a78c14efe791190aa906ae675c17 # tag videocall-client-v6.0.1
UPSTREAM=https://github.com/security-union/videocall-rs.git
WASM_BINDGEN=0.2.130 # the version in both lockfiles
BINARYEN=133 # binaryen's wasm-opt, for the -Oz pass
CLIENT_CRATE=https://static.crates.io/crates/videocall-client/videocall-client-6.0.1.crate
CLIENT_SHA256=6c0a22b196c7f7462f475820e1082c54a37a8364bd9d4bb6ad46dc3bbd589c2c # crates.io checksum
CARGO=${CARGO:-cargo}
PROFILE=${PARLA_GUEST_PAGE_PROFILE:-release}

repo=$(cd "$(dirname "$0")/../.." && pwd)
page=$repo/apps/server/guest-page
up=${PARLA_GUEST_UPSTREAM_DIR:-$page/.upstream/$REV}
dist=$page/dist
work=$page/.upstream/work
TARGET=wasm32-unknown-unknown

say() { printf 'guest-page: %s\n' "$*" >&2; }
die() { say "$*"; exit 1; }

have=$(wasm-bindgen --version 2>/dev/null | awk '{print $2}')
[ "$have" = "$WASM_BINDGEN" ] ||
  die "wasm-bindgen $WASM_BINDGEN is needed (found '${have:-none}'); run through 'mise run server:guest-page'"
command -v jq >/dev/null || die "jq is needed (mise installs it)"
rustup target list --installed 2>/dev/null | grep -qx "$TARGET" ||
  rustup target add "$TARGET"

# ------------------------------------------------------------ upstream
if [ ! -f "$up/.fetched" ]; then
  say "fetching upstream $REV"
  rm -rf "$up"
  mkdir -p "$up"
  git -C "$up" init -q
  git -C "$up" fetch -q --depth 1 "$UPSTREAM" "$REV"
  git -C "$up" -c advice.detachedHead=false checkout -q FETCH_HEAD
  [ "$(git -C "$up" rev-parse HEAD)" = "$REV" ] || die "upstream is not at $REV"
  touch "$up/.fetched"
fi

# ------------------------------------------------------- patched library
# Unpacked and patched again only when the crate or a patch changes, so cargo
# does not rebuild it every run.
lib=$page/.upstream/videocall-client
stamp=$({ echo "$CLIENT_SHA256"; cat "$page"/patches/*.patch; } | shasum -a 256 | cut -c1-64)
if [ "$(cat "$lib/.parla-patched" 2>/dev/null || true)" != "$stamp" ]; then
  say "patching videocall-client 6.0.1"
  crate=$page/.upstream/videocall-client-6.0.1.crate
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
  for p in "$page"/patches/*.patch; do
    # The ceiling keeps git from treating this repository as the patch's root.
    (cd "$lib.tmp" && GIT_CEILING_DIRECTORIES=$page/.upstream git apply --whitespace=nowarn "$p") ||
      die "patch $(basename "$p") does not apply"
  done
  printf '%s\n' "$stamp" >"$lib.tmp/.parla-patched"
  mv "$lib.tmp" "$lib"
fi
[ "${1:-}" = "--prepare" ] && { say "prepared $lib"; exit 0; }

# Patch releases over upstream's lockfile, for advisories fixed since that
# tag (anyhow RUSTSEC-2026-0190, crossbeam-epoch RUSTSEC-2026-0204, serde_json
# RUSTSEC-2026-0649 and RUSTSEC-2026-0650, a yanked
# spin); the same versions as the page's own lockfile.
pin() {
  if grep -A1 "^name = \"$1\"\$" "$up/Cargo.lock" | grep -qx "version = \"$2\""; then
    (cd "$up" && $CARGO update -q -p "$1@$2" --precise "$3") || die "could not update $1 in upstream's lockfile"
  fi
}
pin anyhow 1.0.100 1.0.105
pin crossbeam-epoch 0.9.18 0.9.21
pin spin 0.9.8 0.9.9
pin serde_json 1.0.145 1.0.157

# No analytics on the guest page: upstream's `web` feature of `neteq` turns on
# `matomo-logger/worker` (a log bridge to Matomo, which also evaluates code at
# run time, refused by the page's policy). Drop it from the feature list;
# `neteq/src/web.rs` compiles that bridge only with the feature.
if grep -q '"matomo-logger/worker",' "$up/neteq/Cargo.toml"; then
  sed -i.bak '/"matomo-logger\/worker",/d' "$up/neteq/Cargo.toml"
  rm -f "$up/neteq/Cargo.toml.bak"
fi
grep -q 'matomo-logger/' "$up/neteq/Cargo.toml" && die "neteq still enables matomo-logger"

# --------------------------------------------------------- licences
say "cargo deny: the page"
(cd "$page" && cargo deny --locked check)
# The workers are checked with their own features only (the page's file
# sets all-features, which for upstream would pull its native tools in).
mkdir -p "$work"
sed 's/^all-features = true/all-features = false/' "$page/deny.toml" >"$work/deny.toml"
deny_upstream() {
  say "cargo deny: upstream $1"
  cargo deny --locked --config "$work/deny.toml" --manifest-path "$up/$1/Cargo.toml" $2 check
}
deny_upstream neteq "--no-default-features --features web"
deny_upstream videocall-codecs "--no-default-features --features wasm"
deny_upstream videocall-mic-encoder ""

# ------------------------------------------------------------- build
case $PROFILE in
  release) pflag=--release ;;
  dev) pflag= ;;
  *) die "PARLA_GUEST_PAGE_PROFILE is release or dev" ;;
esac
# build <dir> <cargo args...>: prints the .wasm it produced.
build() {
  dir=$1
  shift
  out=$(cd "$dir" && $CARGO build --locked --target "$TARGET" $pflag \
    --message-format=json-render-diagnostics "$@" |
    jq -r 'select(.reason == "compiler-artifact") | .filenames[] | select(endswith(".wasm"))' |
    tail -n 1)
  [ -n "$out" ] && [ -f "$out" ] || die "no .wasm from cargo build $* in $dir"
  printf '%s\n' "$out"
}
say "building the page"
page_wasm=$(build "$page" --lib)
say "building the NetEq worker"
neteq_wasm=$(build "$up" -p neteq --bin neteq_worker --no-default-features --features web)
say "building the video decoder worker"
codecs_wasm=$(build "$up" -p videocall-codecs --bin worker_decoder --no-default-features --features wasm)
say "building the microphone encoder"
mic_wasm=$(build "$up" -p videocall-mic-encoder --bin mic_encoder)

# ---------------------------------------------------------- bindings
rm -rf "$work/bg"
mkdir -p "$work/bg"
wasm-bindgen --target web --no-typescript --out-dir "$work/bg" --out-name parla_guest_page "$page_wasm"
for w in "neteq_worker:$neteq_wasm" "worker_decoder:$codecs_wasm" "mic_encoder:$mic_wasm"; do
  wasm-bindgen --target no-modules --no-typescript --out-dir "$work/bg" --out-name "${w%%:*}" "${w#*:}"
done

# ------------------------------------------------------------ optimize
# The features are the ones wasm-bindgen's target_features section names
# (`wasm-opt --print-features` on a fresh build): bulk-memory,
# bulk-memory-opt, call-indirect-overlong, multivalue, mutable-globals,
# nontrapping-fptoint, reference-types and sign-ext. binaryen's defaults
# already enable them today; spelling them out keeps a defaults change from
# failing the build halfway.
have_opt=$(wasm-opt --version 2>/dev/null | awk '{print $3}')
[ "$have_opt" = "$BINARYEN" ] ||
  die "wasm-opt (binaryen) $BINARYEN is needed (found '${have_opt:-none}'); run through 'mise run server:guest-page'"
say "wasm-opt -Oz: the page and the three workers"
for f in "$work"/bg/*.wasm; do
  wasm-opt -Oz \
    --enable-bulk-memory --enable-bulk-memory-opt --enable-call-indirect-overlong \
    --enable-multivalue --enable-mutable-globals --enable-nontrapping-float-to-int \
    --enable-reference-types --enable-sign-ext \
    "$f" -o "$f.opt"
  mv "$f.opt" "$f"
done

# ------------------------------------------------------------ bundle
# Assets get a content hash in their name (served as immutable); the page and
# the two files upstream fetches from fixed root paths do not.
out=$dist.tmp
rm -rf "$out"
mkdir -p "$out/assets" "$out/root"
map=$work/map
: >"$map"
# put <file> <name>: copies into assets/ as <stem>-<hash>.<ext>, prints that name.
put() {
  h=$(shasum -a 256 "$1" | cut -c1-16)
  stem=${2%.*}
  ext=${2##*.}
  n="$stem-$h.$ext"
  cp "$1" "$out/assets/$n"
  printf '%s %s\n' "$2" "$n" >>"$map"
  printf '%s\n' "$n"
}
glue=$(put "$work/bg/parla_guest_page.js" parla_guest_page.js)
wasm=$(put "$work/bg/parla_guest_page_bg.wasm" parla_guest_page_bg.wasm)
printf 'import init from "./%s";\ninit({ module_or_path: new URL("./%s", import.meta.url) });\n' "$glue" "$wasm" >"$work/main.js"
put "$work/main.js" main.js >/dev/null
for w in neteq_worker worker_decoder; do
  g=$(put "$work/bg/$w.js" "$w.js")
  b=$(put "$work/bg/${w}_bg.wasm" "${w}_bg.wasm")
  # Both addresses relative to the worker script itself (/call/assets/).
  printf 'importScripts(new URL("./%s", self.location).href);\nwasm_bindgen({ module_or_path: new URL("./%s", self.location) });\n' "$g" "$b" >"$work/${w}_loader.js"
  put "$work/${w}_loader.js" "${w}_loader.js" >/dev/null
done
put "$up/dioxus-ui/static/capture/track-processor.js" track-processor.js >/dev/null
put "$page/.upstream/videocall-client/src/scripts/pcmPlayerWorker.js" pcm_player_worklet.js >/dev/null
put "$page/web/style.css" style.css >/dev/null
cp "$up/videocall-mic-encoder/mic_encoder_worklet.js" "$out/root/mic_encoder_worklet.js"
cp "$work/bg/mic_encoder_bg.wasm" "$out/root/mic_encoder_bg.wasm"

cp "$page/web/index.html" "$out/index.html"
while read -r name hashed; do
  sed -i.bak "s|{{$name}}|assets/$hashed|g" "$out/index.html"
done <"$map"
rm -f "$out/index.html.bak"
if grep -q '{{' "$out/index.html"; then
  die "index.html still has a placeholder: $(grep -o '{{[^}]*}}' "$out/index.html" | head -n 1)"
fi

if grep -rqil matomo "$out"; then
  die "the bundle mentions matomo: $(grep -ril matomo "$out" | head -n 3)"
fi
rm -rf "$dist"
mv "$out" "$dist"
say "wrote $dist ($(du -sh "$dist" | cut -f1))"
