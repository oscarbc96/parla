# Activity feed

Captured live on 2026-12-15 in a test workspace (redacted, `recon:check` clean): opening
Activity ("Actividad") on its All and Mentions tabs, then "mark as read" on one item.
Fixtures: `crates/providers/slack/api/tests/fixtures/activity/` (HTTP); the `activity`
websocket event is `crates/providers/slack/realtime/tests/fixtures/spike/ws-activity.json`.

All calls are form POSTs with `token`, the tail `_x_reason`, `_x_mode=online`,
`_x_app_name=client`, `_x_sonic=true`, and the query `slack_route=<team>`, `fp`. Errors
seen: none. Opening Activity also calls `activity.views` and `connectInvites.list`;
Parla does not use them.

### activity.feed (http)

Read-only. Params the web client sends (`_x_reason=fetchActivityFeed`):

| Param | Value seen | Notes |
|---|---|---|
| `limit` | `20` | page size |
| `types` | comma list, see below | the tab's item types; duplicates are sent as is |
| `mode` | `chrono_v1` | newest first (`chrono_unreads` with `unread_only=true` for a channel's popover) |
| `archive_only`, `unread_only`, `priority_only`, `only_salesforce_channels`, `exclude_automations`, `automations_only` | `false` | |
| `is_activity_inbox` | `true` | |

`types` for the All tab: `at_user`, `at_user_group`, `at_channel`, `at_everyone`, `keyword`,
`list_record_assigned`, `list_user_mentioned`, `list_todo_notification`,
`list_approval_request`, `list_approval_reviewed`, `unjoined_channel_mention`,
`code_review_requested`, `thread_v2`, `message_reaction`, `bot_dm_bundle`, `dm`,
`prejoin_dm_welcome_party_alert`, `internal_channel_invite`, `external_channel_invite`,
`external_dm_invite`, `quietly_added_to_channel`, `channel`, `saved_reminder`,
`list_record_edited`. The Mentions tab sends only the mention types (`at_user`,
`unjoined_channel_mention`, `code_review_requested`, `at_user_group`, `at_channel`,
`at_everyone`, `keyword`).

Response: `ok`, `items[]` (newest first). No `response_metadata` was seen with 7 items.

| Field | Type | Optional | Notes |
|---|---|---|---|
| `items[].key` | string | no | stable item id, `<type>-<channel>-<ts>[-<thread_ts>]` |
| `items[].feed_ts` | string (ts) | no | when the item happened; sort key |
| `items[].is_unread` | bool | no | |
| `items[].is_archived` | bool | no | |
| `items[].is_bot` | bool | yes | |
| `items[].version` | string | no | hash; changes when the item changes |
| `items[].item.type` | string | no | seen: `message_reaction`, `thread_v2`, `at_user`, `internal_channel_invite`, `dm` |
| `items[].item.message` | object | yes | `channel`, `ts`, `thread_ts?`, `author_user_id?`, `is_broadcast?` (mention, reaction and invite types) |
| `items[].item.reaction` | object | yes | `user`, `name` (emoji) (`message_reaction`) |
| `items[].item.bundle_info.payload.thread_entry` | object | yes | `channel_id`, `thread_ts`, `latest_ts`, `min_unread_ts`, `unread_msg_count` (`thread_v2`) |
| `items[].item.bundle_info.payload.dm_entry.latest_message` | object | yes | `channel`, `ts` (`dm`) |
| `items[].item.bundle_info.payload.channel_entry` | object | yes | `latest_message {channel, ts}`, `unread_msg_count` (`channel`, seen in the ws event) |

Items carry ids only, never message text: the web client shows the text from messages it
already holds or fetches (`conversations.history`). App items (`bot_dm_bundle`) were not
captured yet.

Fixtures: `activity/activity-feed-all.json`, `activity/activity-feed-mentions.json`.

### activity.markRead (http)

Write (the user's own read state). Sent from an item's "mark as read" button
(`_x_reason=mark-as-read-v2`): `key`, `type` (the item's `item.type`), `feed_ts`. Response
`{"ok": true}`. Fixture: `activity/activity-markRead.json`.

### activity (ws)

`subtype=activity_updated`, `key`, `event_ts`, and `entry`: one feed item, the same shape
as an `items[]` element of `activity.feed`. Fixture: `spike/ws-activity.json`.

## What Parla uses

| Parla | Call | Verified |
|---|---|---|
| Activity's All tab | `activity.feed` with the All tab's `types`, `mode=chrono_v1`, `limit=20` | captured (`activity-feed-all.json`) |
| open an unread item | `activity.markRead` `key`, `type`, `feed_ts` | captured (`activity-markRead.json`) |
| live update | `activity` (ws) `activity_updated`: the item replaces the one with the same `key` | captured (`ws-activity.json`) |
