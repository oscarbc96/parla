# Per-plugin channel and version

Status: for owner approval, 2026-12-11.

## Why

A plugin release can be bad: it crashes, breaks a provider, or changes
behaviour a user relies on. Today the app can only install the newest
version the signed index lists, so a user hit by a bad release has no way
back until a fix ships. This change lets each user choose, per installed
official plugin, which release channel it follows (stable or beta) and pin
an exact version, so they can roll back a bad release themselves and, if
they want, try plugin betas early.

## Goals

- For every installed official plugin, Settings shows its channel (stable,
  beta) and its version, and lets the user pick either.
- Picking an older version installs it (rollback) and pins it, so the
  Updates tab stops offering the newer one until the user unpins.
- The signed index keeps a history of releases per plugin, so there is
  something to roll back to, and lists plugin betas.
- Plugin betas are published from main the same way desktop betas are.

## Non-goals

- Automatic plugin updates. `plugins.auto_update` exists in settings but
  nothing applies updates today; this change does not add that.
- Versions for plugins installed from a file or dev paths: they have no
  index entries. Their card shows the version read-only.
- Migrating plugin data between versions. A rollback keeps the plugin's
  storage and secrets as they are (same id, same source); a plugin that
  cannot read newer data is the plugin's problem, as with any update.
- An app-wide "all plugins on beta" switch. The desktop app's own update
  channel (`updates.channel`) stays separate and does not drive plugins.

## Anti-goals

- Old apps must not start installing plugin betas, or lose their plugins,
  when the new index ships.
- A pin must never let a blocked release run, and never bypass the
  signature, checksum, API or `min_app` checks.
- No new consent shortcut: every version change goes through the existing
  install consent flow.

## Constraints found in the code

- `index::select` (`crates/desktop/plugin_runtime/src/index.rs`) installs
  the newest entry with a supported plugin API, a met `min_app`, not
  blocked. `PluginManager::package` and the plugin browser's Update both
  go through it.
- `scripts/client-plugin-index.ts` keeps only the newest entry per plugin
  and API line (`mergePackage`), so the published index has no history.
- `RawIndex` has no `deny_unknown_fields`: an app ignores index keys it
  does not know. `select` takes the max semver, and a prerelease such as
  `0.2.0-beta.1` sorts above `0.1.1`, so betas mixed into `plugins` would
  reach old apps.
- Plugin releases are cut by release-please per component
  (`client-plugin-<id>-vX.Y.Z`) and published by
  `release-client-plugin.yml`, never as latest. `beta.yml` ignores
  `plugins/**` and builds only the desktop app.
- Installs land in `plugins/<id>/<version>/` through
  `client_plugin_host::install::Installer`. It does NOT install over a live
  plugin: `Installer::previous` (`install.rs:534`) returns `AlreadyInstalled`
  for a live row, and `commit_install` has no replace step, so today's
  Update chip cannot update an installed plugin and no test covers it.

## Approaches considered

- **A. Signed index with history and betas, per-plugin channel and pin
  (picked).** Covers rollback for every user and the beta channel; touches
  the release scripts, index format, settings, runtime and UI.
- B. Keep the previous package on disk and offer "Roll back" once. Cheap,
  no index change, but only one step back, only on machines that had the
  old version, and no channels.
- C. A without plugin betas. Same index work; channels later. Dropped
  because the index format moves anyway and the user asked for channels.

## Design

### Index (schema stays 1)

```json
{
  "schema": 1,
  "sequence": 42,
  "plugins":     { "giphy": [ {stable entries, newest first} ] },
  "prereleases": { "giphy": [ {beta entries, newest first} ] },
  "blocked": [ ... ]
}
```

- `plugins` holds stable releases only, as today, but keeps history: the
  newest `KEEP_STABLE = 10` entries per plugin across all API lines, plus
  always the newest entry of each API line (so an old app keeps an entry it
  can run). Old apps read this map unchanged and still pick its newest
  entry they support, so their behaviour does not change.
- `prereleases` is new and holds only semver prerelease versions
  (`X.Y.Z-beta.N`), newest `KEEP_BETA = 10` per plugin. Old apps ignore
  the key.
- Entries keep their current fields. A prerelease entry's `tag` is
  `client-plugin-<id>-vX.Y.Z-beta.N`; `tag_version` must accept it.
- `blocked` applies to both maps.
- `expires` (ISO string, `generated_at` + 30 days) is set on every upload; the
  weekly `client-plugin-index.yml` re-sign keeps it ahead. An index without it
  stays readable. `blocked` entries are
  `{ id, version?, reason, advisory?, malicious? }`.

### Publishing

- `client-plugin-index.ts`: `mergePackage` appends instead of replacing,
  routes prereleases to `prereleases`, then trims to the keep rules;
  `reconcileTags` also heals missing prereleases; the post-upload check
  covers both maps. Tests in `scripts/client-plugin-index.test.ts`.
- Plugin betas: on a merge to main that changes `plugins/client/<id>/**`,
  a workflow (a `beta-client-plugin.yml`, or a job in `beta.yml` scoped to
  plugin paths) computes `X.Y.Z-beta.N` like `scripts/release-beta.ts`
  (base: the open release-please PR for that plugin, else manifest version
  plus a patch bump), pushes a tag on a temporary branch with the version
  set in `Cargo.toml` and `plugin.toml`, and lets
  `release-client-plugin.yml` build, sign and publish it as a GitHub
  prerelease, then index it. Old betas past `KEEP_BETA` are pruned with
  their tags, like desktop betas.
- The beta branch rewrites `Cargo.toml`, `plugin.toml` and
  `plugins/client/Cargo.lock` so `release:version-check` passes, and
  `release-client-plugin.yml` publishes a beta tag with `--prerelease`.
  release-please must ignore beta tags when it finds a component's last
  release, with the same handling desktop betas use (my call).

### Settings (`crates/core/settings`, `PluginEntry`)

```json
"plugins": { "giphy": { "enabled": true, "channel": "stable", "pin": null } }
```

- `channel`: `"stable"` (default) or `"beta"`.
- `pin`: optional exact version string. Absent or null means "follow the
  channel". Schema snapshot and default.json updated.

### Selection (`index::select`)

`select(index, id, app, supports, channel, pin)`:

1. Candidates: `plugins[id]`, plus `prereleases[id]` when channel is beta.
2. Filter as today: supported API, `min_app` met, not blocked.
3. With a pin: the candidate with exactly that version (from either map,
   whatever the channel), else none. Without: the max version.

A new `index::versions(index, id, app, supports, channel)` returns the
filtered candidates newest first, for the version picker; entries this app
cannot run are left out.

### Runtime (`PluginManager`)

- `package(id)` reads the plugin's channel and pin and calls the new
  `select`.
- `package(id, plugins: &PluginsSettings)`: callers pass the settings, so
  `package` stays memory only (my call).
- `prepare_install(id, version: Option<Version>)`: when a version is
  given, installs that entry; the pin is saved after a successful commit.
- Replace: a new installer path upgrades or downgrades a live plugin to
  another version of the same id and source. It keeps the plugin's
  storage, keychain secrets and settings entry; the grant is what the user
  accepts in the consent dialog for the new version. Staging, row and
  folder swap stay atomic: a failure leaves the old version installed and
  running. The old `plugins/<id>/<old>/` folder and its `.cwasm` are
  removed after the commit. This also fixes today's Update.
- Pin rules:
  - Picking the newest candidate clears the pin; any other version pins
    it (my call).
  - Switching channel installs the new channel's pick right away through
    consent, even when that is a downgrade (beta 0.2.0-beta.3 to stable
    0.1.1) (owner).
  - A pin this app can no longer run (plugin API or `min_app`), or one
    blocked or gone from the index: the automatic paths
    (`reinstall_incompatible`, `migrate_renamed`, the picker's `install`)
    unpin, install the newest compatible version on the channel and tell
    the user with a notice naming both versions (owner). Without any
    compatible version the plugin stays off as today.
- `index::parse` drops a prerelease found in `plugins` and a stable version
  found in `prereleases`, so a mis-indexed beta never reaches stable users
  of this app (my call).

### UI (Settings > Plugins and the plugin browser)

On each installed official plugin's card:

```
Giphy                                   [Enabled]
Channel  ( Stable | Beta )
Version  [ 0.1.1 (installed)          v ]   Unpin
```

- Channel switch: changing it saves `channel` and, when the new channel's
  pick differs from the installed version, runs the consent flow for it at
  once (also for a downgrade).
- Version dropdown: entries from `index::versions`, newest first, each
  marked latest / beta / installed. Picking one runs the consent flow;
  on success the pin is saved. "Unpin" clears it, after which the
  normal Update offer returns when a newer version exists.
- The Updates tab hides plugins whose installed version equals their pin.
- Controls live only on the Settings plugin cards; the plugin browser
  shows the installed version and channel read-only (my call).
- Strings in every locale (`t!` keys), design-system tokens only, the
  `design-system` skill and `design-reviewer` for the UI PR, screenshots
  per repo rules. User docs in `site/content/docs/` (English and existing
  translations).

## Left to the builder

- Exact keep numbers if 10 proves too large for the index size budget.
- Whether plugin betas live in `beta.yml` or a new workflow.
- Exact card layout within the design system.
- Error and empty states (no index, offline, pin unavailable).

## Delivery

Ships as separate PRs in this order, each green on its own:

1. Index script: history + `prereleases` + tests (old apps unaffected).
2. Runtime: index parse of `prereleases`, `select`/`versions`, settings
   fields, `package`/`prepare_install` with a version.
3. UI: channel switch, version picker, pin, Updates tab, docs.
4. Plugin beta publishing workflow.
