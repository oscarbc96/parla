# Vendored GPUI Fast

`gpui-fast` and `gpui-fast-web`, version 0.1.23, unpacked unmodified from their
crates.io packages. Licence: Apache-2.0 (the `LICENSE` file in each crate;
neither crate ships a NOTICE). This directory is not covered by Parla's
MPL-2.0.

Why: Parla needs to patch these two crates, and a Cargo path patch replaces a
whole crate. The root `Cargo.toml` excludes `third_party` from the workspace and
lists both crates under `[patch.crates-io]`; the exact `=` pins stay.

- `gpui-fast/`, `gpui-fast-web/`: the upstream files, byte for byte, plus the
  Parla patches applied on top (the accessibility bridge for wasm and untracked entity reads, see `patches/`).
- `patches/<crate>/NNNN-name.patch`: Parla's changes, applied in order with
  `git apply -p1`, so they are crate-relative (make them with `git diff --relative` from inside
  the crate directory). A patched file gets a `// Modified by the Parla contributors`
  line (Apache-2.0 section 4(b)).
- `UPSTREAM.toml`: the crates.io sha256 of each package and the sha256 of every
  upstream file. `scripts/vendor-gpui.test.ts` reverses the patches on a copy and
  checks every file against it, that the versions match the workspace pin, and
  that neither crate has a `source` in `Cargo.lock` (a source would mean cargo
  ignores this copy).

Bump or verify with `mise run vendor:gpui -- <version>` and
`mise run vendor:gpui -- --check` (see CONTRIBUTING.md, "Vendored GPUI Fast").
Do not edit files here without adding a patch; repo linters skip this tree on
purpose.
