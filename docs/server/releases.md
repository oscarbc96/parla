# Releases

Parla Server is released on its own, separately from the desktop app.

- Tag: `server-vX.Y.Z`. Changelog: `apps/server/CHANGELOG.md`. Version:
  `apps/server/version.txt` and `apps/server/Cargo.toml`.
- Assets: Linux x86_64 and arm64 archives with checksums, provenance and SBOM
  attestations, published by `.github/workflows/release-server.yml`.
- The release is published as a non-latest, non-draft GitHub release, so it
  never replaces the desktop release as "latest". The desktop updater only
  considers `desktop-v*` tags.
- A change to a path dependency of the server (`crates/core/protocol`,
  `crates/core/call_crypto`, `crates/server/*`) or to `apps/server/guest-page` or its
  shared logic crate (`crates/providers/native/call_guest`) changes
  `apps/server/inputs.sha256` (`mise run server:stamp`), which makes
  release-please see a change under `apps/server`.
- The `release-server` GitHub environment admits only `server-v*` tags.
- The archives embed the browser app (`--features guest-page` implies
  `web-client`). `release-server.yml` builds `apps/web/dist` once in its `web`
  job from the tag's own commit (`mise run web:build`, with the app's own
  `apps/web/version.txt` stamped in) and hands it, with the app's CycloneDX SBOM
  from `mise run release:web`, to the build job of each target
  (`PARLA_WEB_DIST`, `PARLA_WEB_SBOM`). `scripts/server/release.sh` fails when
  `index.html` or the SBOM is missing and sets `PARLA_RELEASE_BUILD=1`, which makes
  `apps/server/build.rs` fail (a dev build only warns and embeds nothing). Each
  archive holds `parla-server`, `LICENSE` (Elastic-2.0), `LICENSE-parla-web`
  (MPL-2.0) and `parla-web.cdx.json`. After the build, `mise run
  release:server-smoke` starts the built binary on loopback and asserts
  `GET /app/` is 200, discovery announces `web_url` and `web`, and the wasm is
  served; no network is used.
- `apps/web/inputs.sha256` is not part of the server stamp: a web-only change
  does not release the server; the next server release embeds whatever app is on
  its tag's commit. The release dry run on pull requests watches the workflow and
  the release scripts and `apps/server/**`, not `apps/web/**`.
- Licence: Elastic-2.0 (`apps/server/LICENSE`); `parla_protocol` and
  `parla_call_crypto` are Apache-2.0 OR MIT; `native_call_guest`, built into the
  embedded guest page, is MPL-2.0 (file-level copyleft, kept in its own files).

## Browser app

The browser app (`apps/web`) is released on its own too.

- Tag: `web-vX.Y.Z`. Changelog: `apps/web/CHANGELOG.md`. Version:
  `apps/web/version.txt` only (the `parla_web` crate follows the workspace
  version); `mise run release:version-check -- web-vX.Y.Z` checks the tag
  against it.
- Assets, published by `.github/workflows/release-web.yml`:
  `parla-web-X.Y.Z.tar.gz` (the `apps/web/dist` build, with the call module in
  `call/`, the licence and the third-party licence texts the call module's
  upstream files need (`LICENSE-videocall-rs-Apache-2.0`,
  `LICENSE-videocall-rs-MIT`, `LICENSE-neteq-WebRTC`, copied from the pinned
  upstream checkout) in a `parla-web-X.Y.Z/` folder, reproducible),
  `parla-web-X.Y.Z.cdx.json` (one SBOM of the app's and the call module's
  crates: `cargo cyclonedx` runs once per workspace and
  `scripts/web/merge-sbom.ts` folds the two; the upstream worker crates built
  from the pinned checkout, neteq and videocall-mic-encoder, are credited in
  `NOTICE`, not listed) and `SHA256SUMS`, with build provenance and SBOM
  attestations.
- Verify: `shasum -a 256 -c SHA256SUMS` and
  `gh attestation verify parla-web-X.Y.Z.tar.gz --repo oscarbc96/parla`.
- Never marked latest, like the server's: only desktop releases are.
- `apps/web/inputs.sha256` (`mise run web:stamp`, checked by `web:stamp-check`
  and the `web_stamp` hook step) hashes every input of the wasm build outside
  `apps/web`: the crates `cargo metadata` lists for `parla_web` on
  `wasm32-unknown-unknown`, their locked third-party crates, the assets,
  tokens, the build script, the root manifest's profiles and shared dependency
  declarations, and the mise toolchain pins. The stamp only makes release-please
  see a change under `apps/web`; it still cuts a release only for a releasable
  commit type (`feat`, `fix`, `perf`), so a `chore(deps)` or `refactor` touching
  an input changes the stamp and releases nothing on its own. A Renovate cargo
  bump of a dependency the wasm build uses leaves the stamp stale: run
  `mise run web:stamp` on that PR (CI's lint fails until then). release-please
  has no `additional-paths` option at the pinned version (v5.0.0), hence the stamp.
- Order: the first web release PR (`release web 0.0.1`, #343) must merge only
  after the PR that adds `release-web.yml`, or the tag lands on a commit without
  the workflow.
- The `release-web` GitHub environment admits only `web-v*` tags.
