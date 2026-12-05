# Independent releases: client, server, plugins

Status: decided (2026-11-29). Owner ask: "the release is independent by
server; plugins; client ... so we keep split its changelogs, versions and
releases".

## 1. Problem

One release-please package (`"."`) covers the whole repository: one version
(the root `workspace.package.version`), one `CHANGELOG.md`, one Release PR,
tags `vX.Y.Z`. A server fix bumps the app's version and lands in the app's
release notes; a plugin SDK change does the same. The server workspace
(`server/`, version `0.0.0`) and the plugin workspace (`plugins/`, `0.0.0`)
are never versioned at all.

## 2. Components

| Component | Path | Version lives in | Changelog | Tag | Release PR title |
|---|---|---|---|---|---|
| `parla` (client) | `.` | `Cargo.toml` `workspace.package.version` and the source-less `Cargo.lock` packages | `CHANGELOG.md` | `vX.Y.Z` (unchanged) | `chore(main): release X.Y.Z` |
| `server` | `server` | `server/Cargo.toml` `workspace.package.version`, `server/Cargo.lock` source-less packages | `server/CHANGELOG.md` | `server-vX.Y.Z` | `chore(main): release server X.Y.Z` |
| `plugins` (plugin SDK and examples) | `plugins` | `plugins/Cargo.toml` `workspace.package.version`, `plugins/Cargo.lock` source-less packages | `plugins/CHANGELOG.md` | `plugins-vX.Y.Z` | `chore(main): release plugins X.Y.Z` |

- The client keeps `vX.Y.Z` with no component: the `release` environment
  admits `v*`, the in-app updater, the site and every published link already
  use it. Only the client package sets `include-component-in-tag: false`; the
  top level sets `true`.
- The protocol crate (`protocol/`) and `call_crypto/` stay part of the client
  package (they are members of the root workspace and share its version).
  The wire protocol has its own version (`v1`, `v2`, docs section
  "Protocol"), which is not a release.
- The guest page (`apps/call-guest`) is part of the server package.
- `separate-pull-requests: true`: each component has its own Release PR and
  is released when its PR merges, independently of the others.
- The client package lists `exclude-paths: ["server", "plugins"]`, so a
  commit that only touches those never reaches the client changelog or bumps
  it. A commit touching several components is listed in each.
- Initial versions: client `0.0.1`, server `0.1.0`, plugins `0.1.0`, each
  set by the package's `initial-version` (every manifest entry starts at
  `0.0.0`, which release-please treats as no release). There is no
  `release-as` and no `bootstrap-sha`, so each first Release PR reads the
  history from the start.

## 3. Workflows

- `release.yml` runs release-please once (all packages) and reads its
  per-path outputs (`<path>--release_created`, `<path>--tag_name`; the root
  `.` has them unprefixed, `release_created` and `tag_name`, as
  release-please-action v5.0.0 names them). It dispatches:
  - `release-build.yml` on a `v*` tag (unchanged: build, sign, publish the
    app);
  - `release-server.yml` on a `server-v*` tag: check the version, build the
    Linux server binaries (x86_64 and aarch64, `--features guest-page`
    included as the release build), SHA256SUMS, SBOM, attestations, and
    publish the draft release with `--latest=false`;
  - `release-plugins.yml` on a `plugins-v*` tag: check the version, build and
    test the SDK and examples for `wasm32-wasip2`, publish the draft release
    with `--latest=false`.
- GitHub's "latest release" stays the newest client release: only the client
  publish step marks a release latest. The in-app updater still asks
  `/releases/latest`, and also ignores a release whose tag is not `vX.Y.Z`
  (defence in depth: no update offer for a server or plugins tag).
- `release:version-check` takes the component: `-- <tag>` for the client
  (unchanged), `-- server-v0.1.0` checks `server/Cargo.toml` and
  `server/Cargo.lock`, `-- plugins-v0.1.0` checks the plugin workspace.

## 4. Site

The site's changelog and downloads pages read GitHub releases; they keep
only client releases (`vX.Y.Z` tags). Server and plugin release notes live in
`server/CHANGELOG.md`, `plugins/CHANGELOG.md` and on their GitHub releases.

## 5. Private and public repos

The server lives only in the private repository. Its package entry, workflow
and changelog are in the private branch with the server code; the public
repository's config has only `.` and `plugins`. Whoever syncs the server work
to the public tree drops the `server` package entry with the `server/`
folder.

## 6. Contributor rules

PR titles stay Conventional Commits; which changelog a change lands in
follows the paths it touches, not its scope. AGENTS.md and CLAUDE.md say so.
