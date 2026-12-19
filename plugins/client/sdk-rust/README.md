# parla_client_plugin_sdk

Rust guest SDK for Parla plugins. A plugin is a
WebAssembly component built for `wasm32-wasip2` against the WIT package
`parla:client-plugin@0.2.0` (`crates/plugins/parla_client_plugin_api/wit`).

```rust
use parla_client_plugin_sdk::host::ui::{self, ToastKind};
use parla_client_plugin_sdk::types::Context;
use parla_client_plugin_sdk::{Error, Plugin, export};

pub struct Hello;

impl Plugin for Hello {
    fn run_command(_id: String, _context: Context) -> Result<(), Error> {
        ui::toast("Hello from a plugin", ToastKind::Success)
    }
}

export!(Hello with [commands]);
```

Build with `cargo build --release --target wasm32-wasip2`; the `.wasm` in
`target/wasm32-wasip2/release/` is the component. See
`plugins/client/examples/hello-command` for the whole plugin with its manifest.

## What is in it

- `Plugin`: one static method per extension point.
  `activate` succeeds by default; every other method returns
  `Error::Unsupported` until you implement it.
- Media providers: `media_search` and `media_trending` take the user's
  `media::ContentRating` limit last (`max_rating`) and must return nothing
  rated above it; `media_resolve` takes no rating.
- `export!(Type with [..])`: exports `lifecycle` plus the listed extension
  points, which must match the contributions in `plugin.toml`. Names:
  `deactivation`, `migration`, `commands`, `slash_commands`,
  `message_actions`, `event_hooks`, `notification_filter`,
  `composer_transforms`, `renderer`, `views`, `settings_listener`,
  `mcp_tools`, `media_provider`. The component exports exactly those
  interfaces: each comes from its own one-export world, and wit-component
  merges the worlds the macro names. The type may be a path
  (`export!(crate::plugin::Mine with [renderer])`). The host's install
  check refuses a package whose exports do not match its manifest
.
- `plugin_state!(static NAME: Type = init)`: state for the static
  `Plugin` methods, one value per thread, so parallel tests never share it.
- `host`: the host calls, each returning `Result<T, Error>`.
  The `host` interface's functions (`log`, `now`, `t`, ...) sit at
  `host::`; the others are modules (`workspace`, `http`, `storage`,
  `secrets`, `settings`, `ui`, `web`, `composer`, `exec`). Cursors are
  `Option<&str>`.
- `view`: the view tree types and builders (`column()`, `text(..)`,
  `button(id, label).look(..)`, `input(id, label).placeholder(..)`, ...)
  that flatten to the WIT flat node list; `validate` and `size`, the rules
  and byte measure in `wit/view.wit`, tested against the shared vectors in
  `crates/plugins/parla_client_plugin_api/tests/fixtures/view-trees/`.
- `testing::FakeHost` (feature `testing`, native targets): an in-memory
  host with the plugin's grants and the documented limits, so plugin logic
  runs under plain `cargo test`:

  ```rust
  let fake = FakeHost::from_manifest(include_str!("../plugin.toml"));
  Hello::run_command("greet".into(), context).unwrap();
  assert_eq!(fake.toasts()[0].0, "Hello from a plugin");
  ```

  `http::fetch_all(&[Request])` runs up to 8 requests together (the host
  runs 4 at a time and answers in request order, one failure not failing the
  others); the fake sends each one through the same scripted `on_http`
  handler as `fetch` and `fake.http_batches()` lists the URLs of each batch,
  so a test can assert what ran together. `ui::progress(view, step)` shows a
  step beside the host's spinner (the host clears it when your call returns);
  `fake.progress()` lists the `(view, step)` calls in order.

  Calls without their grant return `denied`; reads are stubbed per method
  (`fake.on_history(..)`); `fake.inject("http.fetch", Error::Offline)`
  makes a call fail. The limits it does not enforce are listed at the top
  of `src/testing.rs`. Add the SDK as a dev-dependency with
  `features = ["testing"]`. `export!` does nothing on native targets, and
  a native build without `testing` stops with a `compile_error!`.

## Plugin API 0.2

The SDK targets `parla:client-plugin@0.2.0`. **0.1 plugins do not load on 0.2
apps; rebuild with the SDK** and set `api = "0.2"` in `plugin.toml`. New in
`view`:

- `header()`: `.badge(text, tone)`, `.subtitle(spans)`, `.action(..)`,
  `.menu_item(menu_item(id, label))` and `.pop_out(id)`; pass it to the tree
  builder's `.header(..)`.
- `tree_block(id, entries).filter(placeholder)` with `tree_entry(label,
  depth)`; entries carry `selected`, `checked` and a trailing `note`. A
  check box toggle arrives as `Event::Check(..)`.
- `split(id).side_start().resizable()`.
- `diff(id, hunks).split(true).title(path).viewed(false)`, hunk `.note(..)`
  and `hidden_before`.
- `tabs(..)` takes one more last child, drawn at the right end of the tab
  row.
- `ui::open_window(&WindowSpec { title, width, height }, &tree)` (needs
  `windows = true` under `[capabilities]`; two windows per plugin at most,
  the third is `Error::Limit`). `FakeHost` enforces both and records an
  `UiCall::OpenWindow`.

## Pre-send checks

A `[[composer_transforms]]` entry with `kind = "check"` runs when the user
presses Send. The host calls `composer_transform(id, draft)` with the draft
(at most 40 KB) and expects `TransformResult::Issues`: each `Issue` is a byte
range of the draft (on character boundaries), a plain-text `message` and an
optional `fix`, the text that replaces the range when the user picks **Fix**.
At most 50 issues; a `Replace` answer, a range off a character boundary or
more issues are refused. The call has 100 ms, and the app waits at most
400 ms for every check together: a check that is late or fails is skipped
and the message can still be sent. The install dialog lists a check as
"Read your draft before it is sent". `plugins/client/examples/todo-check` is a
complete check that flags a `TODO` left in a message:

```toml
[[composer_transforms]]
id = "todo"
kind = "check"
title = "Unfinished TODO"
```

## Message actions

Each `[[message_actions]]` entry (`id`, `title`) is listed under **Plugins**
in a message's menu with the plugin's name. Picking it calls
`message_action(id, message, context)` with the message's ids. The plugin
API cannot read message text yet, so when the plugin also exports `views`,
the host then hands the message over as a form submit to a new view id the
plugin owns: `view_event(view, Event::Submit { form: "message-action",
values })` with the text values `action` (the entry's id), `text`, `link`
(the link to the message, empty without one) and one `url` per link in it.
`text`, `link` and the `url`s come only with `workspace_read =
["messages:read"]` in the manifest (the user grants it at install); without
it the form carries `action` alone.
Both calls are user actions, so `ui.copy` and `ui.open-url` work there.

## In this repo

The SDK lives in the guest workspace `plugins/client/`, which the host workspace
never builds. `mise run client-plugins:build` builds every member for
`wasm32-wasip2` into `target/plugins/`; `mise run client-plugins:test` runs the
guest tests natively with the fake host (part of `mise run test`), and
`mise run clippy` checks both workspaces.

## Licence

`Apache-2.0 OR MIT`, like `parla_client_plugin_api`, so plugin authors pick their
own licence.
