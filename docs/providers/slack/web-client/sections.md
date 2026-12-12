# Sidebar sections (`users.channelSections.*`)

Captured live on 2026-12-11 (redacted, `recon:check` clean) except the list
call, which is hand-built. Fixtures:
`crates/providers/slack/api/tests/fixtures/sections/` (HTTP) and
`crates/providers/slack/realtime/tests/fixtures/sections/` (frames).

## Order is one linked list

Every section, system ones included, sits in one list linked through
`next_channel_section_id` (the section directly below; empty for the last).
System sections have other `channel_section_type` values than `standard`
(seen or expected: `channels`, `direct_messages`, `stars`, `slack_connect`,
`recent_apps`; only `standard` is the user's own and only it is neutral).
The neutral `before` is "the next custom section", so Parla maps:

- writes: `before = Some(x)` sends `next_channel_section_id=x`; `None` (last of
  the custom ones) sends the section that follows the last custom one in the
  list (its own current next when it already is the last), or, with no custom
  section yet, the direct messages section. When no such section exists the
  field is left out (UNVERIFIED: that last-in-list case was not captured).
- frames: the provider keeps the order of the last list read (one entry per
  section, replaced on each read), moves the upserted section above its `next`
  there, and reports the first `standard` section below it as `before`.
  Before the list was ever read the frame's `next` is passed through as is.

## Methods

All are form POSTs with `token` and the web client's tail `_x_reason`,
`_x_mode=online`, `_x_app_name=client`, `_x_sonic=true`. Parla sends the same
fields (the replay tests assert the exact set); the `_x_reason` values are
below. Responses: `{ok}` unless noted. Tier assumed T2. Writes are never
resent after a timeout or 5xx.

| Method | Params | `_x_reason` seen | Parla |
|---|---|---|---|
| `users.channelSections.create` | `name`, `emoji` (empty), `next_channel_section_id`; answers `{ok, channel_section_id}` | `channel-section-modal-submit` | `create_channel_section` (0001) |
| `users.channelSections.set` (rename) | `channel_section_id`, `name`, `emoji`, `next_channel_section_id`: the whole section | `channel-section-modal-submit` | `rename_channel_section`; keeps the emoji and next read from the list (0003) |
| `users.channelSections.set` (reorder) | `channel_section_id`, `next_channel_section_id` only | `channel-sidebar-section-drop` | `move_channel_section` (0004) |
| `users.channelSections.delete` | `channel_section_id` | `section-heading-delete` | `delete_channel_section` (0006) |
| `users.channelSections.channels.bulkUpdate` | `insert` and `remove`, both always sent, JSON strings `[{"channel_ids":[..],"channel_section_id":".."}]` (`[]` when empty) | `add-conversations-to-newly-created-channel-section` (insert), `channel-sidebar-channel-drop` (remove) | `update_section_channels`, reason `channel-sidebar-channel-drop` (0002, 0005) |
| `users.channelSections.list` | UNVERIFIED, hand-built: only the tail | none seen | `channel_sections` |

## `users.channelSections.list` (hand-built, unverified)

Not captured: a direct call answered `invalid_auth`. The fixture
`hand-built-list.json` has shapes only, taken from the event below and the
public shape of channel sections, and is shuffled on purpose. Assumed response:
`{ok, channel_sections: [{channel_section_id, channel_section_type, name,
emoji, next_channel_section_id, last_update, channel_ids_page: {channel_ids,
count}}]}`. Parla also accepts `type` for the section type and a plain
`channel_ids`, puts the sections in link order (heads are sections no other
points at; unreachable ones follow in the given order) and drops nothing.
Replace the fixture with a capture when one exists (same precedent as the stars
calls in conversations.md).

## Events

| Event | Fields | Neutral change |
|---|---|---|
| `channel_section_upserted` | `channel_section_id`, `channel_section_type`, `emoji`, `name`, `next_channel_section_id`, `last_update`, `is_redacted`, `event_ts`; sent for create, rename and reorder | `Upserted {id, name, before}`; system types are not announced |
| `channel_section_deleted` | `channel_section_id`, `last_update`, `event_ts` | `Deleted` |
| `channel_sections_channels_upserted` | `channel_section_id`, `channel_ids` | `ConversationsAdded` |
| `channel_sections_channels_removed` | `channel_section_id`, `channel_ids` | `ConversationsRemoved` |

Fixtures: `ws-0001` and `ws-0003` upserts (create, rename, next is a system
section), `ws-0004` (reorder), `ws-0002`, `ws-0005`, `ws-0006`.
Own writes echo back as frames.
