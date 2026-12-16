# parla_client_plugin_api

The WIT package `parla:client-plugin@0.2.0`: the interface between Parla and its
WebAssembly component plugins.

- `wit/world.wit`: the `plugin` world. It imports every host interface and
  exports only `lifecycle` (`activate`). Each optional extension point
  (`commands`, `renderer`, `deactivation`, ...) is its own interface; a
  guest adds the ones its manifest declares with `include` plus `export`,
  and the host looks each up by name.
- `wit/types.wit`: shared ids, records and the `error` variant.
- `wit/host.wit`, `workspace.wit`, `http.wit`, `storage.wit`,
  `secrets.wit`, `settings.wit`, `ui.wit`, `composer.wit`, `exec.wit`, `web.wit`: host
  interfaces. Each function's doc comment names the capability or workspace
  area its grant must hold.
- `wit/view.wit`: the view tree, as a flat node list with parent indices.
- `wit/media.wit`: the media provider export used by the GIF picker.
- `src/lib.rs`: `API_VERSION`, `supports`, and `READ_AREAS` and
  `WRITE_AREAS`, the one list of workspace area names.

From 1.0, minor versions only add, and a host loads plugins built for its
major version and any minor up to its own. While the major is 0 a minor may
break, so a host loads only its exact minor.

## Versions

The crate version stays `0.0.0`, the workspace version every member shares
(`release:version-check`). The API version is the WIT package version,
`parla:client-plugin@0.2.0`, and `API_VERSION`.

Rust plugins use the guest SDK `parla_client_plugin_sdk` instead of these files
directly.

## Changes in 0.2

While the major version is 0 only the exact minor loads: **0.1 plugins do not
load on 0.2 apps; rebuild with the SDK** and change `api = "0.1"` to
`api = "0.2"` in `plugin.toml`. What 0.2 adds to `view.wit` and `ui.wit`:

- `header` on the view tree: a badge, a subtitle, up to 6 actions, a More
  menu of up to 12 items and a `pop-out` override that replaces the host's
  Pop out button. Actions and menu items send `click` with their id.
- `tree`: a selectable, checkable, filterable tree. A row click sends
  `select`, a check box `check` (the new `check` event: node, index,
  checked) and an expandable entry `expand`.
- `split`: main plus side pane, now with `side-start` and `resizable`. The
  host stacks the panes when the split is narrower than 720 px, the side pane
  first when `side-start` is set.
- `diff`: per-hunk `notes` (an inline review note after a line), a `title`
  (a per-file head) and `viewed` (a Viewed box; its toggle sends `change`),
  `hidden-before` (an "N hidden lines" row) and `split` (side by side).
- `tabs`: one extra last child is drawn at the right end of the tab row.
- `ui.open-window`: capability `windows`, at most 2 per plugin (a third
  gives `limit`). The window is the view alone with the window's own
  chrome. `width` and `height` are a wish, kept between 900 x 700 and
  1200 x 800 (the default). The window's events reach the plugin like a
  panel's; `ui.close(view)` closes it and the user closing it sends
  `closed`, once.

## Changes in 0.2 (additive)

The `web` interface, an extra import of the `plugin` world. A plugin that does
not call it keeps loading, and the version stays 0.2.0:

- `web.available()`: capability none. False where the host has no embedded web
  view; then the open functions return `unsupported` and the plugin offers
  `ui.open-url` instead.
- `web.open-panel(panel-id, page)`: capabilities `web` and `panel`, a declared
  `[[panels]]` id. It shares the plugin's one panel per window.
- `web.open-window(spec, page)`: capabilities `web` and `windows`; it counts
  toward the 2 windows.
- `web.navigate(view, url)`: owner of a web view opened here; the same URL
  rules.
- `page` is `{ url, title, header }`. The URL is https on a host of the `web`
  grant, with no port, user info or IP address; `title` is at most 100 bytes.
  The host draws its own chrome and the optional `header` around the page; the
  plugin never sees page content, and the page has no bridge to the plugin or
  the app.
- `ui.close` closes a web view; `ui.update` and `ui.patch` on it return
  `unsupported`. Header action clicks and `closed` arrive through the `views`
  export.
- The manifest gains `[capabilities] web = ["excalidraw.com", "*.example.org"]`:
  host names only (lowercase DNS names, an optional leading `*.` for
  subdomains; no scheme, port, path or IP address). A new or wider `web` list
  is a new permission for an update.

The `ui.set-image(view, key, format, bytes)` function, also additive:

- Capability: owner of the view, as `ui.update`. `format` is `png` or `svg`;
  `key` is 1 to 32 bytes of `[a-z0-9-]`; `bytes` at most 256 KiB. A PNG is at
  most 2048 px a side; an SVG is drawn at its own size, capped to 1024 px a
  side, with no fonts and no external file or URL. At most 8 images per view
  (an existing key is replaced) and pictures in at most 8 of a plugin's views.
  They live in memory and go when the view closes; the host may drop a view's
  pictures under memory pressure (the view then shows the placeholder: set
  them again). Bytes that do not decode, a bad key or a view that is not open
  are `invalid`; a size or count limit is `limit`.
- An `image` node whose `src` is `view:<key>` shows them; until the key is set
  it draws the placeholder.

## Licence

Licensed under either of Apache License, Version 2.0 (`LICENSE-APACHE`) or
MIT licence (`LICENSE-MIT`), at your option, so plugin authors pick their own
licence. The rest of Parla is MPL-2.0.
