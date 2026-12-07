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
  `apps/server/inputs.sha256`, which makes release-please see a change under
  `apps/server`. The `Stamps` workflow writes it on main after the merge (see
  below); a pull request does not edit or check it.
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
- `apps/web/inputs.sha256` hashes every input of the wasm build outside
  `apps/web`: the crates `cargo metadata` lists for `parla_web` on
  `wasm32-unknown-unknown`, their locked third-party crates, the assets,
  tokens, the build script, the root manifest's profiles and shared dependency
  declarations, and the mise toolchain pins. The stamp only makes release-please
  see a change under `apps/web`; it still cuts a release only for a releasable
  commit type (`feat`, `fix`, `perf`), so a `chore(deps)` or `refactor` touching
  an input changes the stamp and releases nothing on its own. release-please
  has no `additional-paths` option at the pinned version (v5.0.0), hence the stamp.
- Stamps are written on main, not in pull requests. `.github/workflows/stamps.yml`
  runs on every push to `main`, recomputes the web, server and mobile
  (`apps/{ios,android}/bridge.sha256`) stamps with `scripts/release-stamps.ts`
  and, for each component whose stamp changed, makes one commit through the
  GitHub API (`createCommitOnBranch`, signed by GitHub) as the CI GitHub App
  (`PARLA_CI_APP_ID`, `PARLA_CI_APP_PRIVATE_KEY`, contents write). The commit is
  `type(component): summary`, where the type is the strongest among the commits
  that changed the component's inputs since its previous stamp commit (breaking,
  `feat`, `fix`, `perf`, else `chore`) and, when one commit decided it, its
  summary; the other commits are listed in the body as `- <sha> <subject>`, which
  release-please does not parse. Commits that already touch the component's own
  directory are left out, so a change is never listed twice. A run on a commit
  that touched only stamp files does nothing (no loop), runs are serialised, and
  when main moved on the API refuses the commit (`expectedHeadOid`) and the run
  ends: the newer push recomputes everything. Pull requests no longer edit or
  check a stamp, so concurrent PRs do not conflict on it and main is never red
  because a stamp went stale. `mise run web:stamp`, `server:stamp` and
  `mobile:bridge-stamp` remain for the workflow and for local inspection only.
  A release tag is cut by release-please from commits on main, after the stamp
  commit that makes it visible; `release:version-check` still guards the tag.
- Order: the first web release PR (`release web 0.0.1`, #343) must merge only
  after the PR that adds `release-web.yml`, or the tag lands on a commit without
  the workflow.
- The `release-web` GitHub environment admits only `web-v*` tags.
