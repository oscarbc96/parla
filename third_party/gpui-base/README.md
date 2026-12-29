# Vendored gpui-base

`gpui-base` 1.0.0, unpacked from its crates.io package (sha256
`4c7a05a747520b5773fdb405b8b22aec17148831864905274dae850125d58783`, upstream
commit `9c586e3a6ee147841a75aed97a33dcc8f47a870f`, `crates/base` of
<https://github.com/longbridge/gpui-kit>) with one Parla patch on top.
Licence: Apache-2.0 (`gpui-base/LICENSE-APACHE`; upstream ships no NOTICE).
This directory is not covered by Parla's MPL-2.0.

Why: gpui-base 1.0.0 asks for ashpd 0.13, which needs zbus 5. Every zbus before
6.9.0 has RUSTSEC-2026-0724 (a D-Bus message with an unknown header field cuts
the program off from the bus) and no zbus 5 release fixes it (PAR-418).
gpui-base 1.1.0 moves to ashpd 0.14, but needs gpui-fast 0.1.24.

- `gpui-base/`: the upstream files, byte for byte, plus the patch below. A
  patched file carries a `Modified by the Parla contributors` comment.
- `patches/NNNN-name.patch`: Parla's changes, crate-relative, applied in order
  with `patch -p1` from inside `gpui-base/`.
  - `0001-ashpd-0.14.patch`: the Linux dependency `ashpd` goes from 0.13 to
    0.14, in `Cargo.toml` only (`Cargo.toml.orig` keeps upstream's text). The
    one file that uses ashpd, `src/reduce_motion.rs`, needs no change: gpui-base
    1.1.0 ships the same file on ashpd 0.14.

The root `Cargo.toml` pins `gpui-base = "=1.0.0"`, excludes `third_party` from
the workspace and points `[patch.crates-io]` here; `gpui-base` must stay without
a `source` in `Cargo.lock`.

When it can go: with the move to gpui-fast 0.1.24 and gpui-base 1.1.0 (PAR-419).
Delete this directory, its `[patch.crates-io]` line and every other mention of
`third_party/gpui-base`, then run `mise run test:repo` and
`mise exec -- cargo tree -i zbus --target all`.
