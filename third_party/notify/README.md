# Vendored notify

`notify` 9.0.0, unpacked from its crates.io package (sha256
`5482d5bd11b91a337521980e5d52fe115bdccfb4c217099daaf0abd69159dc4e`, upstream
commit `7edda71990a9c7f05c3e5e64cf873e1f0652d858`) with one Parla patch on top.
Licence: CC0-1.0 (`notify/LICENSE-CC0`). This directory is not covered by
Parla's MPL-2.0.

Why: on macOS, notify 9.0.0's FSEvents thread runs its runloop for at most
0.5 s at a time to recheck a stop flag, so every watcher wakes the process
twice a second while nothing changes. That alone put the idle app over the
`wake.idle` budget (PAR-138: 2.32 wakeups/s measured, budget 1.5/s).

- `notify/`: the upstream files, byte for byte, plus the patches below. A
  patched file carries a `Modified by the Parla contributors` comment.
- `patches/NNNN-name.patch`: Parla's changes, crate-relative, applied in order
  with `patch -p1` from inside `notify/`.
  - `0001-fsevents-runloop-waits-without-timeout.patch`: the runloop waits
    with no timeout; `stop()` repeats `CFRunLoopStop` until the thread ends,
    which covers a stop sent before the thread entered its runloop.

The root `Cargo.toml` pins `notify = "=9.0.0"`, excludes `third_party` from the
workspace and points `[patch.crates-io]` here; `notify` must stay without a
`source` in `Cargo.lock`. To bump: unpack the new version over `notify/`,
reapply the patches (drop one upstream now ships), update the pin and this
README, then run `mise run test:repo` and the
`settings` test `idle_wakeups` with `mise run test:perf`.
