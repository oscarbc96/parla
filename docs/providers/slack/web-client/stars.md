# Stars (Favoritos) and the Guardados view

Captured live on 2026-12-13 in a test workspace (redacted, `recon:check` clean): move a
channel to the Favoritos sidebar section and back, open the "Guardados" view. Fixtures:
`crates/providers/slack/api/tests/fixtures/stars-web/` (HTTP) and
`crates/providers/slack/realtime/tests/fixtures/stars-web/` (frames).

All calls are form POSTs with `token`, the tail `_x_reason`, `_x_mode=online`, `_x_app_name=client`, `_x_sonic=true`, and the query `slack_route=<team>`, `fp`. Errors seen: none.

## Methods

### stars.add and stars.remove

Kind: http. Params: `channel` (required; no `timestamp`, `file` or `message`, so this
stars a conversation, not a message). `_x_reason=updateStar` for both. Fixtures
`0002-stars.add.json`, `0004-stars.remove.json`. Response `{ok}` only. The UI action is
"move to Favoritos" and back; the sidebar sections are in [sections](sections.md) (its `stars` section type).

### saved.list (Guardados)

The "Guardados" sidebar view calls `saved.list` with `filter=saved_with_archived`, not a
`stars.list`. Shape and params in [saved](saved.md). Fixture `0007-saved.list.json`
(an empty `saved_items` and counts in the test workspace).

## Frames

Fixtures in `crates/providers/slack/realtime/tests/fixtures/stars-web/`.

| Event | Fields | Fixture |
|---|---|---|
| `star_added` | `user`, `item.type=channel`, `item.channel`, `item.date_create` (s), `event_ts` | `ws-0012-star_added.json` |
| `star_removed` | same, `item.date_create=0` | `ws-0015-star_removed.json` |

Each call is echoed to the user's own sockets. Whether the sidebar section order also changes
(a `sections` write) was not separated from the star call; see [sections](sections.md).

## Reading stars back (PAR-078)

There is no `stars.list` for conversations. The starred conversations are the
channels of the section of type `stars` in `users.channelSections.list`
(hand-built and unverified, see [sections](sections.md); fixture
`hand-built-list-starred.json`). Parla reads that list at start-up and after a
reconnect (frames may have been missed offline); an absent `stars` section
means no stars.

Live, a `star_added` or `star_removed` frame whose `item.type` is `channel`,
`im` or `group` maps to `StarredChanged` (the item's `channel`); the echo of
Parla's own `stars.add` arrives the same way and changes nothing. A frame
whose `item.type` is `message` is still a saved-for-later change
(`SavedChanged`); other item types stay unknown.
