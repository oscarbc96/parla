# Pins

Captured live on 2026-12-13 in a test workspace (redacted, `recon:check` clean): pin a
message, unpin it, open the pins list. Fixtures:
`crates/providers/slack/api/tests/fixtures/pins-web/` (HTTP) and
`crates/providers/slack/realtime/tests/fixtures/pins-web/` (frames).

All calls are form POSTs with `token`, the tail `_x_reason`, `_x_mode=online`, `_x_app_name=client`, `_x_sonic=true`, and the query `slack_route=<team>`, `fp`. Errors seen: none (`already_pinned` and `no_pin` were not provoked).

## Methods

### pins.add

Kind: http. Params: `channel`, `timestamp` (message ts), both required.
`_x_reason=pin-message`. Fixture `0005-pins.add.json`. Response `{ok}` only.

### pins.list

Kind: http. Params: `channel` (required). `_x_reason=fetchPinsList`. Fixture
`0007-pins.list.json`.

| Field | Type | Optional |
|---|---|---|
| `ok` | bool | no |
| `items[]` | array<object> | no |
| `items[].type` | string (`message` seen) | no |
| `items[].channel` | string | no |
| `items[].created` | number (s) | no |
| `items[].created_by` | string (user id) | no |
| `items[].message` | object (full message; `pinned_to[]` holds the channel) | no |

### pins.remove

Kind: http. Params: `channel`, `timestamp`, both required. `_x_reason=unpin-message`.
Fixture `0008-pins.remove.json`. Response `{ok}` only.

## Frames

Fixtures in `crates/providers/slack/realtime/tests/fixtures/pins-web/`.

| Event | Fields | Fixture |
|---|---|---|
| `pin_added` | `channel_id`, `user`, `item` (as in `pins.list`), `item_user`, `pin_count`, `pinned_info` (`channel`, `pinned_by`, `pinned_ts`), `ts`, `event_ts` | `ws-0004-pin_added.json` |
| `pin_removed` | same plus `has_pins` (bool), `pin_count` 0 | `ws-0018-pin_removed.json` |
| `bookmark_added` | `bookmark`, `bookmark_type=pinned_message`, `channel`, `date_created`, `event_ts` | `ws-0007-bookmark_added.json` |
| `bookmark_removed` | `bookmark`, `channel`, `ts`, `event_ts` | `ws-0019-bookmark_removed.json` |

In this client a pin is also a channel bookmark of type `pinned_message`, so every
pin or unpin is followed by `bookmark_added` or `bookmark_removed` ([bookmarks](bookmarks.md)).
A client that tracks pins only needs `pin_added` and `pin_removed`. Messages in
`conversations.history` carry `pinned_to[]`, and the response a `pin_count`.
