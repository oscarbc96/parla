#!/bin/sh
# Runs the browser-side crates' wasm-bindgen tests in headless Chrome. Run
# through `mise run web:test-browser`, which provides the wasm-bindgen CLI and
# its test runner of the version in Cargo.lock.
#
# What runs: `cargo test --locked --target wasm32-unknown-unknown` for each crate
# below, with `wasm-bindgen-test-runner` as the cargo runner, which drives
# chromedriver and Chrome headless. Add a crate to `specs` (native_web, store_indexeddb and
# a11y_dom are there); its browser tests set
# `wasm_bindgen_test_configure!(run_in_browser)`.
#
# Chrome: CHROME=<path>, else the macOS app or the first of google-chrome,
# chromium on PATH. chromedriver: CHROMEDRIVER=<path>, else the one on PATH,
# else the GitHub runners' CHROMEWEBDRIVER directory. Nothing is downloaded
# unless PARLA_FETCH_CHROMEDRIVER=1, which installs mise's chromedriver of
# Chrome's major version.
#
# Time: the runner gives one test binary a fixed number of seconds in all (not
# per test, 20 by default) and then reports "Failed to detect test as having
# been run. It might have timed out." even when every test so far passed. The
# store suite takes 13 to 19 s on a CI runner, so the budget here is 120 s;
# WASM_BINDGEN_TEST_TIMEOUT=<seconds> overrides it.
#
# Environment: CARGO_TARGET_DIR (default target/wasm-test),
# WASM_BINDGEN_TEST_TIMEOUT (default 120).
set -eu

WASM_BINDGEN=0.2.130 # the version in Cargo.lock
TARGET=wasm32-unknown-unknown
repo=$(cd "$(dirname "$0")/../.." && pwd)
cd "$repo"
CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$repo/target/wasm-test}
case $CARGO_TARGET_DIR in /*) ;; *) CARGO_TARGET_DIR=$repo/$CARGO_TARGET_DIR ;; esac
export CARGO_TARGET_DIR

# `crate[ extra cargo test flags]`, one cargo test per entry.
specs='native_web --test it
store_indexeddb --test it
a11y_dom --test it'

say() { printf 'web-test: %s\n' "$*" >&2; }
die() { say "$*"; exit 1; }

locked=$(awk '/^name = "wasm-bindgen"$/ {getline; gsub(/[^0-9.]/, "", $0); print; exit}' Cargo.lock)
[ "$locked" = "$WASM_BINDGEN" ] || die "Cargo.lock has wasm-bindgen $locked, this script is pinned to $WASM_BINDGEN: update both"
have=$(wasm-bindgen-test-runner --version 2>/dev/null | awk '{print $2}')
[ "$have" = "$WASM_BINDGEN" ] ||
  die "wasm-bindgen-test-runner $WASM_BINDGEN is needed (found '${have:-none}'); run through 'mise run web:test-browser'"
rustup target list --installed 2>/dev/null | grep -qx "$TARGET" || rustup target add "$TARGET"

# ------------------------------------------------------------- Chrome
chrome=${CHROME:-}
if [ -z "$chrome" ]; then
  for c in "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
    "$(command -v google-chrome 2>/dev/null || true)" \
    "$(command -v google-chrome-stable 2>/dev/null || true)" \
    "$(command -v chromium 2>/dev/null || true)"; do
    if [ -n "$c" ] && [ -x "$c" ]; then chrome=$c; break; fi
  done
fi
[ -n "$chrome" ] && [ -x "$chrome" ] || die "Chrome not found; install it or set CHROME=<path>"
major=$("$chrome" --version 2>/dev/null | sed -n 's/[^0-9]*\([0-9][0-9]*\)\..*/\1/p' | head -n 1)
[ -n "$major" ] || die "could not read the version of $chrome"

# ------------------------------------------------------- chromedriver
# The major version of a chromedriver, empty when the file does not run (a mise
# shim with no version selected, for one).
driver_major() { "$1" --version 2>/dev/null | sed -n 's/[^0-9]*\([0-9][0-9]*\)\..*/\1/p' | head -n 1; }
driver=${CHROMEDRIVER:-}
if [ -z "$driver" ]; then
  driver=$(command -v chromedriver 2>/dev/null || true)
  [ -z "$driver" ] || [ -n "$(driver_major "$driver")" ] || driver=
fi
if [ -z "$driver" ] && [ -n "${CHROMEWEBDRIVER:-}" ] && [ -x "$CHROMEWEBDRIVER/chromedriver" ]; then
  driver=$CHROMEWEBDRIVER/chromedriver
fi
if [ -z "$driver" ] && [ "${PARLA_FETCH_CHROMEDRIVER:-}" = 1 ]; then
  say "no chromedriver on PATH; installing mise's chromedriver $major"
  driver=$(mise exec "chromedriver@$major" -- which chromedriver || true)
fi
[ -n "$driver" ] && [ -x "$driver" ] ||
  die "chromedriver not found; set CHROMEDRIVER=<path>, put chromedriver $major on PATH, or set PARLA_FETCH_CHROMEDRIVER=1 to install it through mise"
dmajor=$(driver_major "$driver")
[ "$dmajor" = "$major" ] || die "chromedriver ${dmajor:-?} does not match Chrome $major ($chrome, $driver)"
say "Chrome $major ($chrome), chromedriver $driver"
export CHROMEDRIVER=$driver

# The Chrome binary chosen above, whatever the driver would find (the runner
# itself adds --headless and --no-sandbox).
caps=$CARGO_TARGET_DIR/webdriver.json
mkdir -p "$CARGO_TARGET_DIR"
case $chrome in *'"'* | *'\'*) die "the Chrome path must not contain a quote or a backslash: $chrome" ;; esac
printf '{"goog:chromeOptions":{"binary":"%s"}}\n' "$chrome" >"$caps"
export WASM_BINDGEN_TEST_WEBDRIVER_JSON=$caps
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner
export WASM_BINDGEN_TEST_TIMEOUT="${WASM_BINDGEN_TEST_TIMEOUT:-120}"

echo "$specs" | while IFS= read -r spec; do
  [ -n "$spec" ] || continue
  say "cargo test: $spec"
  # shellcheck disable=SC2086 # the spec is `crate [flags]`
  cargo test --locked --target "$TARGET" -p $spec
done
