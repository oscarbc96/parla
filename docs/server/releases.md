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
  `crates/core/call_crypto`, `crates/server/*`) or to `apps/server/guest-page` changes
  `apps/server/inputs.sha256` (`mise run server:stamp`), which makes
  release-please see a change under `apps/server`.
- The `release-server` GitHub environment admits only `server-v*` tags.
- Licence: Elastic-2.0 (`apps/server/LICENSE`); `parla_protocol` and
  `parla_call_crypto` are Apache-2.0 OR MIT.

## Browser app

The browser app (`apps/web`) is released on its own too.

- Tag: `web-vX.Y.Z`. Changelog: `apps/web/CHANGELOG.md`. Version:
  `apps/web/version.txt` only (the `parla_web` crate follows the workspace
  version); `mise run release:version-check -- web-vX.Y.Z` checks the tag
  against it.
- Assets, published by `.github/workflows/release-web.yml`:
  `parla-web-X.Y.Z.tar.gz` (the `apps/web/dist` build and the licence in a
  `parla-web-X.Y.Z/` folder, reproducible), `parla-web-X.Y.Z.cdx.json` (SBOM)
  and `SHA256SUMS`, with build provenance and SBOM attestations.
- Verify: `shasum -a 256 -c SHA256SUMS` and
  `gh attestation verify parla-web-X.Y.Z.tar.gz --repo oscarbc96/parla`.
- Never marked latest, like the server's: only desktop releases are.
- `apps/web/inputs.sha256` (`mise run web:stamp`, checked by `web:stamp-check`
  and the `web_stamp` hook step) hashes every input of the wasm build outside
  `apps/web`: the crates `cargo metadata` lists for `parla_web` on
  `wasm32-unknown-unknown`, their locked third-party crates, the assets,
  tokens and build script. A change to one releases the web app.
- The `release-web` GitHub environment admits only `web-v*` tags.
