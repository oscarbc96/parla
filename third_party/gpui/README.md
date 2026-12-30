# Vendored GPUI Fast

`gpui-fast`, `gpui-fast-web` and `gpui-fast-macos`, version 0.1.23, unpacked from their
crates.io packages. Licence: Apache-2.0 (the `LICENSE` file in each crate;
none of them ships a NOTICE). This directory is not covered by Parla's
MPL-2.0.

Why: Parla needs to patch these crates, and a Cargo path patch replaces a
whole crate. The root `Cargo.toml` excludes `third_party` from the workspace and
lists them under `[patch.crates-io]`; the exact `=` pins stay.

- `gpui-fast/`, `gpui-fast-web/`, `gpui-fast-macos/`: the upstream files, byte for byte, plus the
  Parla patches applied on top (the accessibility bridge for wasm, no rounded clip on wasm, untracked entity reads,
  press and hover feedback motion,
  freeing a closed macOS window's GPU memory, marking the macOS windows menu
  whatever its translated name, reporting disabled controls in the debug accessibility tree, rerunning the
  build script when the folder of `gpui-fast` changes, with `PARLA_GPUI_FAST_DIR` from `.cargo/config.toml`, and
  releasing the layout nodes of a reset list's rows, telling an action whether its key is a repeat, painting an element
  scaled about a point, keeping the draw scope of what is drawn apart from its parents, scaling one while it is
  pressed, and drawing a view in a `uniform_list` row again without its list; see `patches/`).
- `patches/<crate>/NNNN-name.patch`: Parla's changes, applied in order with
  `git apply -p1`, so they are crate-relative (make them with `git diff --relative` from inside
  the crate directory). A patched file gets a `// Modified by the Parla contributors`
  line (Apache-2.0 section 4(b)).
- `UPSTREAM.toml`: the crates.io sha256 of each package and the sha256 of every
  upstream file. `scripts/vendor-gpui.test.ts` reverses the patches on a copy and
  checks every file against it, that the versions match the workspace pin, and
  that none of them has a `source` in `Cargo.lock` (a source would mean cargo
  ignores this copy).

Bump or verify with `mise run vendor:gpui -- <version>` and
`mise run vendor:gpui -- --check` (see CONTRIBUTING.md, "Vendored GPUI Fast").
Do not edit files here without adding a patch; repo linters skip this tree on
purpose.
