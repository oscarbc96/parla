# Plugin gallery, developer mode, call options and theme sharing: split plan

Status: proposed 2026-12-24, waiting for approval. Nothing here is built.
Ticket PAR-268 (design drift D4-22, D4-23, D4-24, D5-05, D5-14, D5-15).

Goal: build what the PluginRegistry, SettingsCalls and ThemeEditor boards promise,
in slices that can land alone.

Not here: the "Unread badge" token (dropped), icon packs that change the app's
icons, plugins from other authors, and the light and dark theme rows (PAR-270).

## Short answers

- **Install counts** come from GitHub: the download count of each release file,
  written into the signed plugin index by a new
  step in its weekly job. The app reports nothing. The
  label is "downloads", because that is what GitHub counts.
- **Share links** need no server. The theme is inside the link, after the `#`,
  which browsers do not send to the site. A static page on the Parla site previews
  it and hands it to the app.
- **`camera_on_join` can ship first**, alone.

## What the code does today

Read at `fd434adbe`. Static reading, not run.

| Finding | State | Where |
| --- | --- | --- |
| D5-05 camera | Confirmed. `calls.camera_on_join` exists, default off, and only tests read it. No row in Settings. | `crates/core/settings/src/model.rs:533` |
| D5-05 on Linux | Parla has no camera in calls on Linux yet, so the camera button is off there too. | `apps/desktop/src/call_manager.rs:268` |
| D5-05 noise | Confirmed. Always on at the library's default level (Moderate). No setting. | `crates/desktop/calls/src/native/apm.rs:17` |
| D4-22 | Confirmed. Two categories (media, renderer), no sorts, no counts. Manifests already declare finer categories, which the store ignores. | `crates/desktop/plugin_runtime/src/browser.rs:52` |
| D4-22 data | The signed index has no publish date and no counts. A plugin release adds its entry, and reads only tag names from GitHub. The Monday job only signs the same content again with a new expiry; it reads no releases. | `plugin_runtime/src/index.rs`, `scripts/client-plugin-index.ts`, `.github/workflows/client-plugin-index.yml` |
| D4-23 | Confirmed. A theme-only package can be checked and installed, but nothing loads its themes. No theme package exists. | `client_plugin_host/src/{package,registry}.rs` |
| D4-23 catalogue | The list of plugins is compiled into the app, so a new entry needs an app release. | `plugin_runtime/src/official.rs` |
| D4-24 | Confirmed. `plugins.dev_paths` and `[dev] wasm` are parsed and never used. | `settings/src/model.rs`, `client_plugin_host/src/manifest/validate.rs`, `client_plugin_host/src/install.rs` |
| D5-14 | Confirmed. The editor has Back, Reset and Save only. | `settings_window/src/theme_editor_page.rs` |
| D5-14 risk | Save writes to a file named after the theme and overwrites it. Two names that shorten to the same file name collide. | `settings_window/src/theme_editor.rs` |
| D5-15 | Confirmed. Preview and JSON are tabs, and the Logo group is a plain list. The board shows JSON under the preview, and a Logo card. | `theme_editor_page.rs` |
| Links | `parla://` is registered with the system on macOS only. The Linux desktop file has no handler, and no Windows protocol is configured. A second launch asks the running app to show itself and drops its arguments. | `apps/desktop/{macos/Info.plist,linux/parla.desktop,Cargo.toml}`, `instance.rs` |

## Decisions needed

| # | Question | Recommended | Other option |
| --- | --- | --- | --- |
| 1 | What number do cards show? | GitHub downloads of stable releases, called "downloads", hidden under 100. | Real installs. Needs the app to report them, against the privacy promise. |
| 2 | How is a theme shared? | The whole theme in the link, no server. A link cannot be withdrawn. | Upload and a short link. Needs a service, moderation and a privacy text. |
| 3 | How do new themes reach the gallery? | From the signed index, for packages with no code. Plugins with code stay on the compiled list. | Everything stays compiled in: each new theme waits for an app release. |
| 4 | Where does camera on join apply? | Only when Parla itself runs the call ("Parla audio"). The row says so. | Also the web window. Its recovery is not settled, see `calls/src/session.rs`. |
| 5 | What is "Strong" noise suppression? | The library's High, about 18 dB. Standard stays as today, about 12 dB. | Very high, about 21 dB, which may harm voices more. |

Only G3, G4 and T2 wait for an answer (1, 3 and 2). A1 and A2 can start with the
recommended 4 and 5, which are easy to change.

## Install counts

GitHub's releases API gives a `download_count` per file and a `published_at` per
release. Nothing reads them today, so G2 adds that.

**New step.** The script gets a `refreshCatalog` function that reads all releases
with their files (`gh api --paginate repos/{repo}/releases`; the current
`gh release list` call returns no files).

- The Monday `resign` runs it before signing. It needs no new permission or secret.
- A plugin release runs it too, so dates are right at once.
- `block` and `unblock` do not. They keep the stored values, so blocking a plugin
  never waits for this.
- If GitHub cannot be read, the job warns, keeps the stored values and still signs,
  because an expired index stops installs and updates.
- The read-back check after an upload also compares the new values.

**Where it goes.** In the index, `plugins` maps an id to a list of versions. A
count belongs to the plugin, not to a version, and turning that list into an object
would make every released app refuse the whole index. So there is one new top-level
key, next to `plugins`:

```json
"catalog": {
  "notion": {
    "published_at": "2026-12-01T09:00:00Z",
    "updated_at": "2026-12-18T09:06:47Z",
    "downloads": 120,
    "themes": []
  }
}
```

| Field | Meaning | Slice |
| --- | --- | --- |
| `published_at` | First stable release | G2 |
| `updated_at` | Newest stable release | G2 |
| `downloads` | Sum over stable releases | G3 |
| `themes` | Per theme: name, `light` or `dark`, and four preview colours | G4 |

**Versioning.** `schema` stays 1. Released apps refuse any other number, so raising
it would cut them off, and they skip top-level keys they do not know. The script
already keeps such keys when it rewrites the index. The rules for `catalog`:

- Every field is optional. New fields may be added; a field never changes meaning.
- A bad field or plugin row is dropped alone. It never makes the index invalid,
  because the same file carries the blocklist.
- An id missing from `plugins` is ignored. `catalog` never makes anything
  installable.
- `schema` goes up only for a change an old app must not read.

**The numbers.**

- Only the stable `.parlaclientplugin` files count, over all stable releases, also
  those the index no longer lists. Betas and signatures are left out.
- The number is not people. Updates, reinstalls and our own CI download too.
  Today files show 2 to 4 downloads, so nothing would pass the threshold of 100.
  That is intended: no number is better than a misleading one.
- **Popular** sorts by downloads. While no plugin passes the threshold, Popular is
  hidden and the default order is by name. **New** uses `published_at`, **Updated**
  uses `updated_at`.
- Numbers are at most about a week old. The app makes no new request.

## Share links

`https://oscarbc96.github.io/parla/theme/#1.<data>`

- `1` is the format version. The data is base64url JSON: name, light or dark, the
  built-in theme it starts from, and only the colours that differ. A small edit
  gives a short link, and a theme changed everywhere still fits. Limit 8 KiB.
- The page is static, in every site language. It decodes in the browser, previews
  the colours, and offers **Open in Parla** and **Copy JSON**. It makes no request
  with the data. A chat service that carries the link does see it.
- **Open in Parla** uses `parla://theme?d=1.<data>`. That works on macOS today.
  Elsewhere, and always as a fallback, **Import theme** accepts a pasted link.
- `theme` becomes a reserved name in `parla://`, like `open`.

A link is untrusted input. Parla decodes it with a size limit, accepts only known
colour keys and valid colours, treats the name as plain text with a length limit,
and refuses unknown versions with a clear message. It then shows a dialog with the
name and a preview. Nothing is saved before **Add theme**, an existing theme is
never overwritten, and the current theme does not change unless the user picks it.

## Themes in the gallery

- A theme package is data: JSON theme files, `plugin.toml`, licence and icon. It
  uses the same signature, blocklist and install path as other plugins.
- Per decision 3, the app lists an index entry it was not built with only if the
  package has no code and asks for no permission. This is checked again after
  download, on the package itself.
- `catalog.themes` in the index carries the preview colours, so cards need no
  download. The script reads them from the package when it is released.
- Installed themes join the picker with their plugin's name. They are kept apart
  from user themes, because reloading user themes drops all of those first. They
  cannot replace a built-in or a user theme with the same name.
- Turning off or removing a plugin whose theme is in use goes back to the default
  theme of that appearance. PAR-270 stores a light and a dark choice; both are checked.

## Developer mode

Off by default, under Settings, Plugins. It lets a developer run a plugin from a
folder. These plugins skip the signature and the blocklist, so:

- Turning it on explains that in a dialog. Each folder then shows the same consent
  as an install, with its permissions.
- A reload that asks for more permissions stops and asks again.
- A folder plugin cannot use the id of an official or installed plugin, or read
  its storage and secrets. Its card always shows a **Development** chip.
- The program file must be inside the folder; links that leave it are refused.
- Parla loads a private copy, so a half-written build never replaces a working one.
- Turning developer mode off unloads all of them. Folder paths stay out of
  diagnostics.
- `dev_paths` in the settings file alone loads nothing: consent is stored apart.

Parla does not build plugins. The board's "Last build, 0 errors" becomes the last
load: file, size, time and any load error.

## Order

```
A1 camera on join        A2 noise suppression
T1 duplicate, export, layout -> T2 share link -> T3 links on Linux and Windows
G1 categories -> G2 dates, New and Updated -> G3 downloads and Popular
P1 load plugin themes -> G4 theme gallery (also needs G1, G2)
D1 load from folder -> D2 watch, reload, logs
```

One PR per slice. A1, A2, T1, G1, P1 and D1 can start at once, A1 first. T1 and P1
touch the theme picker's files, so they start after PAR-270 or agree with it. A1
and A2 touch the Calls page, like PAR-252.

Every slice also has to:

- start with a failing test;
- update user docs and strings in en, es and ca;
- add or update `FakeProvider` visual scenarios, light and dark, when it changes
  the UI, and pass the `design-reviewer` check;
- put perf numbers or a `Perf-Unaffected` line in the PR, with no timers or polling;
- pass `mise run gates --quick`.

## Slices

`plugin_runtime/`, `settings_window/`, `calls/` and `themes/` are under
`crates/desktop/`; `client_plugin_host/` under `crates/plugins/`; `settings/` and
`domain/` under `crates/core/`. Files marked new do not exist yet.

### A1. Camera on join (D5-05)

A switch under "Mute microphone when joining". When a call connects, the camera
starts through the same guarded path as the camera button.

Files: `apps/desktop/src/call_manager.rs` (`start_engine`),
`settings_window/src/calls_page.rs`, its catalogs.

Acceptance:
- [ ] On: joining starts the camera once, after the call connects. Off: never.
- [ ] A reconnect never turns the camera on, nor does changing the setting mid call.
- [ ] A call without video, no camera, or refused access: the call joins with the
      camera off, and any error is the one the button gives.
- [ ] The switch is off by default, and the row says which way of joining it covers.
- [ ] On Linux, where calls have no camera yet, the row is hidden and a stored "on"
      does nothing. It appears when Linux gets a camera.

### A2. Noise suppression levels (D5-05)

`calls.noise_suppression`: `off`, `standard` (default) or `strong`, as a segmented
control under Devices. It changes during a call.

Files: `settings/src/model.rs` and schema snapshot, `assets/settings/default.json`,
`calls/src/native/{apm,pipeline}.rs`, `call_manager.rs` (`settings_changed`),
`calls_page.rs`.

Changing Standard to Strong rebuilds only the suppressor. Off may restart the
whole audio chain, echo cancelling included (read in the library, not measured).

Acceptance:
- [ ] With steady test noise, the output level is off > standard > strong.
- [ ] Standard gives the same audio setup as today; old settings files get it.
- [ ] A change during a call applies without reopening devices or dropping the call.
- [ ] Echo cancelling still works after each change, Off included (test).
- [ ] An unknown value falls back to standard and is reported like other settings.
- [ ] CPU for Strong is measured and within the call budget.

### T1. Duplicate, Export JSON and layout (D5-14, D5-15)

- **Duplicate** copies the theme on screen, unsaved edits included, under a free
  name and file, and opens the copy. The original keeps its saved state.
- **Export JSON** saves the theme on screen to a file the user picks.
- JSON shows under the preview when there is height for both; otherwise tabs stay.
- The Logo group shows the logo drawn with its four colours.
- Import checks the file before copying it and never overwrites another theme.

Files: `settings_window/src/{theme_editor,theme_editor_page,lib}.rs`, `themes/src/`.

Acceptance:
- [ ] Duplicating twice gives two new themes; no file is overwritten, also when
      two names shorten to the same file name.
- [ ] Export then Import gives the same colours.
- [ ] Cancelling the file dialog changes nothing; a write error is shown.
- [ ] A broken file is refused with a reason and is not copied.
- [ ] At the minimum window size every action is reachable, in all languages.
- [ ] No "Unread badge" token is added.

### T2. Share link (D5-14)

Needs T1 and decision 2. **Share link** copies the link. Adds the site page, the
`parla://theme` route, the paste field in Import and the confirm dialog.

Files: new `themes/src/share.rs`, `domain/src/links.rs`,
`apps/desktop/src/{links,root_view}.rs`, `settings_window/src/`,
new `site/src/pages/theme.astro` and its `[locale]` page, shared test vectors.

Acceptance:
- [ ] The same test vectors pass in the app and on the page.
- [ ] A link round trip gives the same colours, for a small edit and a full one.
- [ ] Too long, cut, unknown version, unknown keys, bad colours, a very long name
      and markup in the name are each refused or shown as plain text.
- [ ] Nothing is written before Add theme, and a name clash gets a free name.
- [ ] The page sends no request that contains the theme.
- [ ] A link that arrives while Parla is locked waits until it is unlocked.
- [ ] Without Parla installed, the page still previews and copies the JSON.

### T3. `parla://` on Linux and Windows

Needs T2. Registers the scheme and passes the link from a second launch to the
running app. It helps every `parla://` link, not only themes, and can be dropped
without losing the feature.

Files: `apps/desktop/linux/parla.desktop`, `apps/desktop/Cargo.toml` (installer),
`apps/desktop/src/{main,instance}.rs`, `crates/desktop/mcp/src/ipc/`.

Acceptance:
- [ ] A link opens in Parla when it runs and when it does not, on both systems.
- [ ] Only `parla://` links are passed on, with a size limit; other arguments are not.
- [ ] Uninstalling on Windows removes the registration.

### G1. Categories from manifests (D4-22)

The store groups by the categories in each plugin's manifest: Panels, Slash
commands, Media, Themes, Renderers. A plugin can be in several. Empty ones are
hidden, so Themes appears with G4 and Icon packs does not appear.

Files: `plugin_runtime/src/{browser,official}.rs`,
`settings_window/src/plugin_browser.rs`, and the `plugin.toml` files that have slash
commands but do not list the category.

Acceptance:
- [ ] A plugin with two categories shows in both and is counted once in Discover.
- [ ] Every plugin that adds a slash command is under Slash commands (test).
- [ ] The list works offline with no index, from the compiled manifests.
- [ ] Search and category combine, and keyboard and screen reader reach each filter.

### G2. Dates, New and Updated (D4-22)

Adds `refreshCatalog` and the `catalog` key with the two dates; the store offers the
sorts.

Files: `scripts/client-plugin-index.ts` and `scripts/client-plugin-index.test.ts`,
`.github/workflows/client-plugin-index.yml` (its header says the content is
unchanged), `CONTRIBUTING.md` (index format), `plugin_runtime/src/{index,browser}.rs`,
`settings_window/src/plugin_browser.rs`.

Acceptance:
- [ ] An index with `catalog` gives the same plugins and blocks in today's parser
      (test added before the parser changes).
- [ ] Block, unblock and a plugin release keep `catalog`; re-sign refreshes it.
- [ ] A failed GitHub request keeps the stored values and the index is still signed.
- [ ] A broken `catalog`, or one bad row, leaves plugins and blocks as they were.
- [ ] A weekly refresh does not change the dates; a new stable version changes only
      `updated_at`.
- [ ] Without an index, or without dates, sorts are hidden and the order is by name.

### G3. Downloads and Popular (D4-22)

Needs G2 and decision 1.

Adds `downloads` to `catalog`, with the same step.

Files: `scripts/client-plugin-index.ts` and its test, `plugin_runtime/src/{index,browser}.rs`,
`settings_window/src/plugin_browser.rs`, the privacy page.

Acceptance:
- [ ] Only stable plugin files are summed: no betas, signatures or checksums.
- [ ] Under 100 no number shows; Popular shows only when a plugin has a number.
- [ ] Releases on every page of the API answer are counted.
- [ ] The text says "downloads", in all languages, with the right plural.
- [ ] The app makes no new request, and the privacy page explains the number.

### P1. Load themes from plugins (D4-23)

Files: `themes/src/{load,model}.rs`, `client_plugin_host/src/{install,registry}.rs`,
`plugin_runtime/src/manager.rs`, `apps/desktop/src/app_state.rs` (loads themes at
launch), `settings_window/src/lib.rs` (picker), plugin docs.

Acceptance:
- [ ] A package with a theme and no code adds it to the picker, without a restart
      and without starting the plugin engine.
- [ ] Editing a user theme file does not drop plugin themes.
- [ ] A plugin theme named like a built-in or user theme replaces neither.
- [ ] Turning off or removing the plugin in use goes back to the default theme.
- [ ] A broken theme file is reported on the plugin and the app keeps its theme.
- [ ] At launch the chosen plugin theme shows from the first frame.

### G4. Theme gallery (D4-23)

Needs P1, G1, G2 and decision 3. A Themes section with preview cards, "See all" and
Install, and the first theme packages, with our own names and colours.

Files: `plugin_runtime/src/{browser,index,manager,official}.rs`,
`client_plugin_host/src/install.rs`, `settings_window/src/plugin_browser.rs`,
`scripts/client-plugin-index.ts` (`catalog.themes`) and its test, new
`plugins/client/<theme>/`, `release-please-config.json` for each package.

Acceptance:
- [ ] A theme added to the index shows in an app built before it.
- [ ] An index entry the app does not know, with code or permissions, is not listed.
      If the package has them but the index did not say so, install refuses it.
- [ ] Cards use preview colours from the index and download nothing.
- [ ] After Install the card offers **Use theme**; nothing changes by itself.
- [ ] Each first theme passes the contrast test the built-in themes pass.

### D1. Load a plugin from a folder (D4-24)

Files: `settings/src/model.rs` (`plugins.developer_mode`),
`client_plugin_host/src/{install,registry}.rs`,
`client_plugin_host/src/manifest/validate.rs`,
`plugin_runtime/src/{manager,browser,consent,safe_mode}.rs`,
`settings_window/src/plugin_browser.rs`, `site/content/docs/plugins/writing-plugins*.mdx`.

Acceptance:
- [ ] `hello-command` from `plugins/client/examples` runs from its folder.
- [ ] With the mode off, or a path without consent, nothing in the folder is read.
- [ ] Each rule in "Developer mode" above has a test, including id clash, a link
      that leaves the folder, and a wider permission.
- [ ] Safe mode after a crash also turns off folder plugins.
- [ ] A missing folder shows an error on its card and does not delay the launch.

### D2. Watch, reload and logs (D4-24)

Needs D1. The folder is watched with system events. A change reloads the plugin
once it settles. The card has **Reload** and **Open logs**; debug lines are kept
only for folder plugins.

Files: new `plugin_runtime/src/dev.rs` (with the watcher pattern of
`settings/src/watch.rs`), `plugin_runtime/src/manager.rs`,
`client_plugin_host/src/api/host.rs`, `settings_window/src/plugin_browser.rs`.

Acceptance:
- [ ] A rebuild reloads once, not once per written file.
- [ ] A broken build keeps the last working copy and shows the error.
- [ ] Logs are capped in memory, never saved to disk, and gone when the mode is off.
- [ ] With the mode off there is no watcher; when idle there are no wake-ups.
- [ ] Reloading 50 times does not grow memory beyond the plugin budget.

## Boards to update

- PluginRegistry: "installs" becomes "downloads"; the developer card shows the last
  load, not a build; Icon packs goes; the footer allows themes newer than the app (G4).
- SettingsCalls: camera on join says it needs "Parla audio" (A1).
- ThemeEditor: the "Unread badge" row goes; the preview has no Preview and JSON
  tabs when both fit (T1).

## Not proven

- That a camera started during the join works with every server version. A1 tests it
  against the fake engine and needs one real call.
- The CPU cost and voice quality of Strong noise suppression (A2).
- Why download counts are 2 to 4 today. Our own CI is the likely cause.
