# Per-plugin channel and version: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Each installed official plugin follows a channel (stable or beta) and can be pinned to an exact version, so users can roll back a bad plugin release.

**Architecture:** The signed plugin index keeps release history in `plugins` and adds a `prereleases` map that old apps ignore. The runtime picks an entry by channel and pin, and the installer gains a replace path (upgrade or downgrade a live plugin, keeping its data). Settings plugin cards drive it through the existing consent flow. A workflow publishes plugin betas from main.

**Tech Stack:** Rust (GPUI, serde, semver), Bun TypeScript (`scripts/`), GitHub Actions, release-please.

**Spec:** `docs/specs/2026-12-11-plugin-versions-design.md`

## Global Constraints

- Index `schema` stays `1`; `RawIndex` stays without `deny_unknown_fields`.
- `KEEP_STABLE = 10` per plugin across API lines, plus the newest entry of every API line. `KEEP_BETA = 10` per plugin.
- `plugins` holds stable versions only, `prereleases` only `X.Y.Z-<pre>` versions; `blocked` applies to both.
- Settings: `plugins.<id>.channel` is `"stable"` (default) or `"beta"`; `plugins.<id>.pin` is an exact version string or absent/null.
- Every version change goes through `prepare_install` + the consent dialog + `commit_install`; no pin bypasses blocklist, signature, checksum, plugin API or `min_app` checks.
- A replace keeps the plugin's storage, keychain secrets and `plugins.<id>` entry; a failed replace leaves the old version installed and running.
- Repo rules: test first; mise tasks only; `buildlock` around every cargo run; signed commits; one integration binary per crate (`tests/it.rs`); i18n in en/es/ca with `mise run i18n:check`; site docs in en/es/ca; design-system tokens only; no em dashes in user text.
- Search code with `rg` / `ast-grep`; never run the `codegraph-rs` CLI.

## Review Focus

1. **Old app, new index:** an index with history and a `prereleases` map must make an app built before this change pick exactly what it picks today. Task 1 test `old readers pick the same newest entry`; Task 3 test `select_stable_ignores_prereleases`.
2. **Pin to a version later blocked:** a blocked pin never installs, and the automatic paths fall back and notify. Task 3 test `select_pin_blocked_is_none`; Task 5 test `reinstall_with_blocked_pin_unpins_and_reports`.
3. **Replace fails halfway (disk full, rename error):** the old version stays installed, loaded and runnable with its data. Task 4 test `failed_replace_keeps_the_old_version`.
4. **Beta user switches to stable while on a beta newer than every stable:** that's a downgrade through consent, and the pin is cleared. Task 5 test `channel_switch_to_stable_downgrades_and_clears_pin`.
5. **Index unreachable (offline) when the user opens the version picker:** the picker shows the installed version only and an offline line, with no crash or empty dropdown. Task 6 test `version_picker_offline_shows_installed_only`.

---

## PR 1: index history and prereleases

### Task 1: `client-plugin-index.ts` keeps history and a `prereleases` map

**Files:**
- Modify: `scripts/client-plugin-index.ts` (`Index`, `emptyIndex`, `mergePackage`, `hasEntry`, `reconcileTags`, `parseIndex`, the post-upload check in the update loop)
- Test: `scripts/client-plugin-index.test.ts`

**Interfaces:**
- Produces: `export const KEEP_STABLE = 10`, `export const KEEP_BETA = 10`; `Index.prereleases: Record<string, Entry[]>`; `mergePackage(index, p)` unchanged signature; `export function trim(entries: Entry[], prerelease: boolean): Entry[]` (newest first).

- [ ] **Step 1: Write the failing tests** (`describe("history")`)
  - `mergePackage adds an older stable version as history`: index with `1.2.0`, merge `1.1.0` -> `plugins.x` versions `["1.2.0","1.1.0"]`, `changed: true`.
  - `prerelease goes to prereleases`: merge `1.3.0-beta.1` -> `plugins.x` unchanged, `prereleases.x[0].version === "1.3.0-beta.1"`.
  - `trim keeps 10 stable plus the newest per api line`: 12 entries on api `0.3`, one old `0.9.0` on api `0.2` -> 11 kept, includes `0.9.0`, drops the two oldest `0.3`.
  - `trim keeps 10 betas`: 12 betas -> 10 newest.
  - `same version, same entry is unchanged`; `same version, different sha replaces`.
  - `old readers pick the same newest entry`: for a fixture index, the max-semver entry of `plugins.x` per api line equals the one the old `mergePackage` produced.
  - `parseIndex accepts a missing prereleases key` -> `{}`; `parseIndex rejects a prerelease in plugins` and `a stable version in prereleases`.
  - `reconcileTags heals a missing beta tag` and `heals a missing stable tag that trim would keep`; `skips a tag trim would drop`.
  - `hasEntry finds a prerelease entry`.

- [ ] **Step 2:** Run `mise run test:repo` and check that the new tests fail.
- [ ] **Step 3:** Implement. In `mergePackage`, pick the map with `isPrerelease(p.version)`, put the entry (replacing the same version), sort newest first, then `trim`. In `reconcileTags`, a published tag counts as missing when no entry has its tag and `trim` of the map plus it would keep it. `emptyIndex` gets `prereleases: {}`. The post-upload verification checks with `hasEntry` (both maps).
- [ ] **Step 4:** Run `mise run test:repo`; it must pass. Then run `mise run lint`.
- [ ] **Step 5:** Commit `feat(plugins): keep release history and betas in the plugin index` and open PR 1 (ship-pr skill). PR notes: old apps unaffected, explain why.

---

## PR 2: runtime selection, settings and replace

### Task 2: settings fields `channel` and `pin`

**Files:**
- Modify: `crates/core/settings/src/model.rs` (`PluginEntry`, new `PluginChannel`), the default settings json, `crates/core/settings/tests/snapshots/settings.schema.json`
- Test: `crates/core/settings/tests/plugins.rs`

**Interfaces:**
- Produces: `#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)] #[serde(rename_all = "lowercase")] pub enum PluginChannel { #[default] Stable, Beta }`; `PluginEntry.channel: PluginChannel` (`#[serde(default, skip_serializing_if = "is_default")]`), `PluginEntry.pin: Option<String>` (`#[serde(default, skip_serializing_if = "Option::is_none")]`).

- [ ] **Step 1: Failing tests:** `entry_without_channel_is_stable_unpinned`; `beta_channel_and_pin_round_trip` (`{"enabled":true,"channel":"beta","pin":"0.2.0-beta.3"}` parses and re-serializes the same); `default_entry_serializes_without_channel_or_pin`.
- [ ] **Step 2:** `buildlock mise exec -- cargo nextest run -p settings -E 'test(/^plugins::/)'` fails.
- [ ] **Step 3:** Add the fields; update the schema snapshot via the schema test's accept flow, and the default json if it lists plugin entries.
- [ ] **Step 4:** Run the same command plus `-E 'test(/^schema::/)'`; both pass.
- [ ] **Step 5:** Commit `feat(settings): plugin channel and pin`.

### Task 3: index parse of `prereleases`, `select` with channel and pin, `versions`

**Files:**
- Modify: `crates/desktop/plugin_runtime/src/index.rs`
- Test: its unit tests module (existing `#[cfg(test)]` in `index.rs`)

**Interfaces:**
- Consumes: `settings::PluginChannel` (Task 2).
- Produces:
  - `Index.prereleases: BTreeMap<String, Vec<Entry>>`
  - `pub fn select<'a>(index: &'a Index, id: &str, app_version: &Version, supports: impl Fn((u16, u16)) -> bool, channel: PluginChannel, pin: Option<&Version>) -> Option<&'a Entry>`
  - `pub fn versions<'a>(index: &'a Index, id: &str, app_version: &Version, supports: impl Fn((u16, u16)) -> bool, channel: PluginChannel) -> Vec<&'a Entry>` (newest first)

- [ ] **Step 1: Failing tests:** `parse_reads_prereleases`; `parse_drops_prerelease_in_plugins_and_stable_in_prereleases`; `select_stable_ignores_prereleases`; `select_beta_takes_newest_of_both`; `select_pin_finds_beta_entry_on_stable_channel`; `select_pin_missing_is_none`; `select_pin_blocked_is_none`; `select_pin_unsupported_api_is_none`; `versions_newest_first_without_unrunnable_or_blocked`.
- [ ] **Step 2:** `buildlock mise exec -- cargo nextest run -p plugin_runtime -E 'test(/index::/)'` fails.
- [ ] **Step 3:** Implement. Candidates are `plugins[id]` plus `prereleases[id]` when the channel is beta or a pin is given. Filter as today. With a pin, take the exact version; otherwise take the max. `versions` shares the candidate filter. Update the single existing caller (`manager.rs` `package`) to pass `PluginChannel::Stable, None` for now.
- [ ] **Step 4:** Run the same command; it must pass. Then `buildlock mise exec -- cargo clippy -p plugin_runtime --tests -- -D warnings`.
- [ ] **Step 5:** Commit `feat(plugins): pick plugin versions by channel and pin`.

### Task 4: installer replace of a live plugin

**Files:**
- Modify: `crates/plugins/client_plugin_host/src/install.rs` (`Previous`, `previous`, `commit`)
- Test: `crates/plugins/client_plugin_host/tests/install.rs`

**Interfaces:**
- Produces: `Previous::Live { row: PluginRow }`, returned by `previous` when the id is loaded, the row's source equals the staged source and the row's version differs. The same version or another source still gives `AlreadyInstalled`. `commit` on `Live`:
  - keeps storage and secrets;
  - replaces grants with the accepted grant;
  - leaves the `plugins.<id>` settings entry untouched (no `reset`, no `set_enabled`);
  - writes `previous_version: Some(old)`;
  - removes `plugins/<id>/<old>/` after success and calls `precompile.forget(id, old)`.

  `pub fn replacing(&self, id: &PluginId) -> Option<Version>`: the live version a commit of this id would replace (for the manager).

- [ ] **Step 1: Failing tests:**
  - `commit_replaces_a_live_plugin_with_a_newer_version`
  - `commit_replaces_a_live_plugin_with_an_older_version`: rollback; the row is the old version, `previous_version` is the newer one, and the old folder is gone.
  - `replace_keeps_storage_secrets_and_settings_entry`
  - `failed_replace_keeps_the_old_version`: inject a failing `set_grants` or a pre-existing dest folder; the old row, grants, folder and loaded plugin are unchanged.
  - `same_version_is_still_already_installed`
  - `replace_from_a_file_over_registry_is_refused`
- [ ] **Step 2:** `buildlock mise exec -- cargo nextest run -p client_plugin_host -E 'test(/^install::/)'` fails.
- [ ] **Step 3:** Implement. Atomic order: write the `installing` row for the new version, rename the staged folder into `plugins/<id>/<new>/`, set grants, mark the row installed, swap the in-memory `Plugin`, then delete the old folder. On error, restore the old row and grants and remove the new folder. The old `Plugin` stays in `self.plugins`.
- [ ] **Step 4:** Run the same command; it must pass. Then run clippy on the crate.
- [ ] **Step 5:** Commit `fix(plugins): Update replaces an installed plugin instead of failing`.

### Task 5: manager: package by channel and pin, install a chosen version, pin rules

**Files:**
- Modify: `crates/desktop/plugin_runtime/src/manager.rs` (`package`, `prepare_install`, `commit_install`, `install`, `reinstall`, `migrate`, `refresh`), `crates/desktop/plugin_runtime/src/browser.rs` (`Listing.pinned: Option<Version>`, `Listing.channel`), `crates/desktop/settings_window/src/plugin_browser.rs` (`listings` passes settings), new `crates/desktop/plugin_runtime/src/pin_notice.rs`, `crates/desktop/plugin_runtime/i18n/*.ftl` (or the crate's existing ftl)
- Test: `crates/desktop/plugin_runtime/tests/` (the existing manager test file; add to `it.rs` if new)

**Interfaces:**
- Consumes: Tasks 2-4.
- Produces:
  - `pub fn package(&self, id: &str, plugins: &PluginsSettings) -> Option<PackageMeta>`. It uses the entry's channel and pin. When a pin no longer resolves, it falls back to the channel pick and sets `PackageMeta.dropped_pin: Option<String>`.
  - `pub fn versions(&self, id: &str, plugins: &PluginsSettings) -> Vec<PackageMeta>`: newest first, empty without a signed index.
  - `pub async fn prepare_install(&self, id: &str, version: Option<semver::Version>) -> Result<ConsentRequest, InstallFailure>`. A version that is not a runnable entry gives the new `InstallFailure::VersionUnavailable`.
  - After a successful `commit_install`, write `pin`: absent when the installed version equals `versions(..)[0]` on the entry's channel, else `Some(installed)`. The write keeps the rest of the entry. The pending map carries the chosen version so commit knows it.
  - `commit_install` over a live plugin: stop its running instance before the installer commit and load the new one after. On failure, load the old one again.
  - `pub fn take_pin_notices(&self) -> Vec<PinDropped>` with `pub struct PinDropped { pub id: String, pub pinned: String, pub installed: String }`, bounded to one per plugin. It is filled when `reinstall`, `migrate` or `install` (GIF picker) used a `dropped_pin`. Those paths write the entry without the pin.
  - `pin_notice::toast(n: &PinDropped, cx: &App) -> Toast`, a `ToastKind::Info` toast with the `plugin-pin-dropped` string (`{ $name } { $pinned } is no longer available; installed { $installed }.`) and the `denied::toast` Review action. Show it where the app awaits `PluginManager::refresh` (`apps/desktop/src/session.rs`) by draining `take_pin_notices`.
  - `set_channel(&self, id, channel) -> Result<(), String>` writes `channel` only. The UI then runs consent for the new pick.

- [ ] **Step 1: Failing tests:**
  - `package_follows_beta_channel`
  - `package_honours_pin`
  - `package_with_unrunnable_pin_falls_back_and_reports_dropped`
  - `prepare_install_with_version_stages_that_version`
  - `prepare_install_unknown_version_is_version_unavailable`
  - `commit_of_older_version_writes_pin`
  - `commit_of_newest_clears_pin`
  - `channel_switch_to_stable_downgrades_and_clears_pin`: entry `beta` with `0.2.0-beta.3` installed; `set_channel(stable)` then prepare/commit `None` installs `0.1.1`, and `pin` is absent.
  - `reinstall_with_blocked_pin_unpins_and_reports`: `take_pin_notices` returns `{pinned:"0.1.0", installed:"0.1.1"}`.
  - `update_over_live_plugin_replaces_it`: the old Update path, now working.
- [ ] **Step 2:** `buildlock mise exec -- cargo nextest run -p plugin_runtime` fails on the new tests.
- [ ] **Step 3:** Implement. Update every caller of `package`/`prepare_install` (`plugin_browser.rs` `listings`, `gif_page.rs` `ask_install` with `None`) to compile. Add the string to every locale of that ftl.
- [ ] **Step 4:** Run `buildlock mise exec -- cargo nextest run -p plugin_runtime -p settings_window`, `mise run i18n:check` and clippy; all must pass. `plugin_runtime` is a hot path, so run `mise run test:perf` and record the numbers for the PR.
- [ ] **Step 5:** Commit `feat(plugins): install a chosen plugin version and pin it`. Open PR 2 with tasks 2-5. Docs: user-visible behaviour lands in PR 3, so PR 2 says "no UI yet; docs in the UI PR".

---

## PR 3: Settings UI

### Task 6: channel switch, version picker, Unpin, Updates tab, docs

Load the `design-system` and `gpui-pitfalls` skills first.

**Files:**
- Modify: `crates/desktop/settings_window/src/gif_page.rs` (installed official plugin cards, `ask_install` with a version), `crates/desktop/settings_window/src/plugin_browser.rs` (read-only channel and version, Updates tab filter), `crates/desktop/plugin_runtime/src/browser.rs` (`Listing::outdated` is false when `installed == pinned`), the settings window ftl in en/es/ca, `site/content/docs/(desktop)/plugins*.mdx` (en/es/ca; find the page that documents Settings > Plugins), a `FakeProvider` visual scenario `settings_plugin_versions` in `crates/desktop/ui_testing`
- Test: `crates/desktop/settings_window/tests/` (existing plugin page tests), `crates/desktop/plugin_runtime` unit test for `outdated`

**Interfaces:**
- Consumes: `PluginManager::versions`, `prepare_install(id, Some(v))`, `set_channel`, the `Listing.pinned`/`channel` fields (Task 5).

- [ ] **Step 1: Failing tests:**
  - `outdated_is_false_when_pinned_to_installed`
  - `channel_switch_runs_consent_for_new_pick`
  - `picking_older_version_runs_consent_with_that_version`
  - `unpin_clears_pin_and_update_returns`
  - `file_installed_plugin_shows_version_read_only`
  - `version_picker_offline_shows_installed_only`
  - `browser_shows_channel_and_version_read_only`
- [ ] **Step 2:** `buildlock mise exec -- cargo nextest run -p settings_window -p plugin_runtime` fails.
- [ ] **Step 3:** Build the card rows as in the spec sketch: segmented Stable/Beta, a version dropdown marking latest / beta / installed, and Unpin when pinned. Use theme colours and `themes::metrics` only. Keyboard: every control is a tab stop and activates on Enter/Space (`controls::on_activate`). Write the docs in all three locales.
- [ ] **Step 4:** Run the tests, `mise run lint`, `mise run i18n:check` and `mise run site:check-translations`, then `bun run format` in `site/`. Run `mise run test:visual:update -- settings_plugin_versions` (macOS), read both PNGs, and render Linux and Windows with the `Visual baselines` workflow, adding only that scenario. Also run `mise run test:perf`.
- [ ] **Step 5:** Commit `feat(settings): choose a plugin's channel and version`. Run the `design-reviewer` subagent, then open PR 3 with light/dark screenshots.

---

## PR 4: plugin betas

### Task 7: publish plugin betas from main

**Files:**
- Create: `.github/workflows/beta-client-plugin.yml` (a separate workflow keeps `beta.yml` desktop-only; the builder decides, and this plan picks separate), `scripts/release-plugin-beta.ts` with `scripts/release-plugin-beta.test.ts`
- Modify: `scripts/client-plugin-index.ts` `updateIndex` (accept a prerelease release tag; Task 1 left it refused), `.github/workflows/release-client-plugin.yml` (publish `-beta.` tags with `--prerelease`, never latest), release-please config (ignore beta tags per component, the same mechanism desktop betas use), `scripts/client-plugin-index.ts` prune (delete prerelease releases and tags trimmed out of `prereleases`)

**Interfaces:**
- Consumes: Task 1 (`KEEP_BETA`, `prereleases`).
- Produces: `export function nextPluginBeta(id: string, manifestVersion: string, releasePrTitle: string | null, existingTags: string[]): string`. The base is the version in the open release-please PR title for that component, else the manifest version with a patch bump; the result is `<base>-beta.<N>`, where N is one above the highest existing beta of that base.

- [ ] **Step 1: Failing tests:**
  - `first_beta_bumps_patch`: `0.1.1`, no PR, no tags -> `0.1.2-beta.1`.
  - `uses_release_pr_version`: title `chore(main): release client-plugin-giphy 0.2.0` -> `0.2.0-beta.1`.
  - `increments_existing_beta`.
  - `ignores_other_plugins_tags`.
  - Index prune: `prune lists betas trimmed out`.
- [ ] **Step 2:** `mise run test:repo` fails.
- [ ] **Step 3:** Implement. The workflow runs on a push to main touching `plugins/client/<id>/**`, one matrix leg per changed plugin. On a temporary branch it sets the version in `Cargo.toml`, `plugin.toml` and `plugins/client/Cargo.lock`, then pushes tag `client-plugin-<id>-v<beta>`, which triggers `release-client-plugin.yml`. It deletes the temp branch after. Read `beta.yml` and `scripts/release-beta.ts` and mirror their auth and branch handling.
- [ ] **Step 4:** Run `mise run test:repo`, `mise run lint` (actionlint) and `mise run release:version-check` against a beta branch locally. Then dispatch once on a test plugin, check that a GitHub prerelease and the `prereleases` index entry appear, and delete that test beta.
- [ ] **Step 5:** Commit `ci(plugins): publish plugin betas from main`, open PR 4, merge when green.

---

## Execution

The main session (Opus) runs subagent-driven development. Each task goes to a `coder` subagent with this plan, the spec and its task. The brief passes on the user's standing rules: buildlock, rg not codegraph-rs, signed commits, short reports, and ending at about 150 requests or 200k context. A `reviewer` subagent checks each task before the next starts, and each PR runs through the ship-pr skill. PRs land in order 1 to 4, each merged on green before the next one that depends on it (PR 4 needs only PR 1).
