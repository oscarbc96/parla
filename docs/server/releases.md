# Releases

Parla Server is released on its own, separately from the desktop app.

- Tag: `server-vX.Y.Z`. Changelog: `apps/server/CHANGELOG.md`. Version:
  `apps/server/version.txt` and `apps/server/Cargo.toml`.
  The crates it shares with the desktop workspace (`protocol`,
  `call_crypto`) are fixed at `0.0.0`, so a desktop release never edits
  `apps/server/Cargo.lock`; only `parla_server`, `server_base`, `server_store`,
  `server_realtime`, `server_media`, `server_http`, `parla_server_ext`, `server_extract` and `server_conformance` move with a server release.
- Assets: Linux x86_64 and arm64 archives with checksums, provenance and SBOM
  attestations, published by `.github/workflows/release-server.yml`.
- The release is published as a non-latest, non-draft GitHub release, so it
  never replaces the desktop release as "latest". The desktop updater only
  considers `desktop-v*` tags.
- A change to a path dependency of the server (`crates/core/protocol`,
  `crates/core/call_crypto`, `crates/server/*`) changes
  `apps/server/inputs.sha256`, which makes release-please see a change under
  `apps/server`. The `Stamps` workflow writes it on main after the merge (see
  below); a pull request does not edit or check it.
- The `release-server` GitHub environment admits only `server-v*` tags.
- release-please creates the `server-v*` and `web-v*` tags with the private CI
  GitHub App's token (Contents and Pull requests write on the repository), so
  the tag starts `release-server.yml` or `release-web.yml` itself; no job
  dispatches them. A manual dispatch on a tag reruns a release, and so does
  pushing a matching tag by hand (the `release-server` and `release-web`
  environments' tag rules still gate the signing secrets). The release PRs now
  run CI on every update. `release-server.yml`'s `pull_request` run starts only when a
  packaging input changes (the workflow, `web-dist.yml`, the setup action, the release
  tasks, `release-please-config.json`), not on server or browser app sources.
  After publishing, the publish job dispatches `pages.yml` on `main`.
- The archives embed the browser app (`--features web-client`), including its
  call module (`apps/web/dist/call`), from which the server serves guest call
  links. `release-server.yml` builds `apps/web/dist` once in its `web`
  job (the shared `web-dist.yml`, also used by `release-web.yml`) from the tag's own commit (`mise run web:build`, with the app's own
  `apps/web/version.txt` stamped in) and hands it, with the app's CycloneDX SBOM
  from `mise run web:release`, to the build job of each target
  (`PARLA_WEB_DIST`, `PARLA_WEB_SBOM`). `mise-tasks/server/release` fails when
  `index.html`, `call/index.html` or the SBOM is missing and sets `PARLA_RELEASE_BUILD=1`, which makes
  `crates/server/http/build.rs` fail (a dev build only warns and embeds nothing). Each
  archive holds `parla-server`, `LICENSE` (Elastic-2.0), `LICENSE-parla-web`
  (MPL-2.0) and `parla-web.cdx.json`. After the build, `mise run
  server:release-smoke` starts the built binary on loopback and asserts
  `GET /app/` is 200, discovery announces `web_url` and `web`, and the wasm is
  served; no network is used.
- `apps/web/inputs.sha256` is not part of the server stamp: a web-only change
  does not release the server; the next server release embeds whatever app is on
  its tag's commit. The same holds for the call module (`apps/web/call`,
  `crates/providers/native/call_guest`): a fix there reaches a server release
  only at the next server release. To force one, land a `fix(server): ...`
  commit that touches `apps/server/**` (the server's release-please package
  path, `release-please-config.json`). The release dry run on pull requests
  watches the workflow, the release scripts, `apps/server/**`, `apps/web/**`, `mise-tasks/web/**`, `scripts/web/**`, `crates/providers/native/call_guest/**`
  and `mise.toml`, so a web-side change that breaks the embedded call page fails
  on its own pull request (it still does not release the server).
- Licence: Elastic-2.0 (`apps/server/LICENSE`); `protocol` and
  `call_crypto` are Apache-2.0 OR MIT; `native_call_guest`, built into the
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
- `apps/web/inputs.sha256` hashes every input of the wasm build outside
  `apps/web`: the crates `cargo metadata` lists for `parla_web` on
  `wasm32-unknown-unknown`, their locked third-party crates, the assets,
  tokens, the build script, the root manifest's profiles and shared dependency
  declarations, and the mise toolchain pins. The stamp only makes release-please
  see a change under `apps/web`; it still cuts a release only for a releasable
  commit type (the visible `changelog-sections` of `release-please-config.json`:
  `feat`, `fix`, `perf`, `docs`, `revert`, or any breaking commit), so a
  `chore(deps)` or `refactor` touching an input changes the stamp and releases
  nothing on its own. release-please
  has no `additional-paths` option at the pinned version (v5.0.0), hence the stamp.
- Stamps are written on main, not in pull requests. `.github/workflows/stamps.yml`
  runs twice a day and on manual dispatch, recomputes the web, server and mobile
  (`apps/{ios,android}/bridge.sha256`, one component each) stamps with `scripts/release-stamps.ts`
  and, for each component whose stamp changed and whose inputs saw a releasable
  change (`feat`, `fix`, `perf` or breaking) since its last stamp commit, makes one commit through the
  GitHub API (`createCommitOnBranch`, signed by GitHub) as the CI GitHub App
  (`PARLA_CI_APP_ID`, `PARLA_CI_APP_PRIVATE_KEY` from the `ci-app` environment, contents write). The commit is
  `type(component): summary`, where the type is the strongest among the commits
  that changed the component's inputs since the previous stamp commit the
  workflow wrote (breaking, `feat`, `fix`, `perf`, `revert`, other visible
  types; the base is found by a fixed sentence in the commit
  body, so a human edit of a stamp does not move it). The headline is
  the strongest releasable commit, each other one is added as a
  `BEGIN_NESTED_COMMIT` block (its own release note), and every commit is listed
  in the body as `- <sha> <subject>`, which release-please does not parse. A commit touching only the root
  `Cargo.toml`, `Cargo.lock` or `mise.toml` adds no stamp commit, so such a
  change alone never cuts a web release; to release it on purpose, land a releasable commit
  (`fix(web): ...`, `feat(web): ...`) that changes a file under `apps/web`, the
  same way as any change to that component. Commits that already touch the component's own
  directory are left out, so a change is never listed twice. Chore, refactor,
  test, ci, docs and revert changes add no stamp commit on their own (the next
  one lists them). A run on a commit that touched only stamp files does nothing
  (no loop), runs are serialised, and
  when main moved on the API refuses the commit (`expectedHeadOid`) and the run
  ends: the next run recomputes everything. Pull requests do not edit a stamp
  (`mise run lint:stamps`, in lint and CI, fails one that does and says how to
  restore it from `origin/main`), so concurrent PRs do not conflict on it and
  main is never red because a stamp went stale. `mise run web:stamp`, `server:stamp` and
  `mobile:bridge-stamp` remain for the workflow and for local inspection only.
  A release PR merged before the restamp lands is tagged on a tree that already
  contains the code, but its changelog lacks the entry; the entry appears in the
  next release, through the stamp commit that follows.
  `release:version-check` still guards the tag.
- Order: the first web release PR (`release web 0.0.1`, #343) must merge only
  after the PR that adds `release-web.yml`, or the tag lands on a commit without
  the workflow.
- The `release-web` GitHub environment admits only `web-v*` tags.
