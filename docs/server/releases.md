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
