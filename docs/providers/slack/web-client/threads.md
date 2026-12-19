# Threads view

Captured live on 2026-12-13 in a test workspace (redacted, `recon:check` clean):
open the Threads view. Fixtures: `crates/providers/slack/api/tests/fixtures/threads-web/`
(HTTP). No realtime frame belongs to the view itself (only ping and pong were seen).

All calls are form POSTs with `token`, the tail `_x_reason`, `_x_mode=online`, `_x_app_name=client`, `_x_sonic=true`, and the query `slack_route=<team>`, `fp`. Errors seen: none.

The view is built from a metadata call, then one hydration call per listed thread,
then more replies on scroll. Parla's synthetic fixtures for the same area are in
`fixtures/threads/` and `fixtures/subscriptions/`; the shapes below are the real ones.

## How Parla builds the view

`thread_inbox` is on. One page is `subscriptions.thread.getTimestamps` (`limit=20`,
`cursor`). A thread whose `latest` is newer than its `last_read` is hydrated with
`conversations.replies` (`latest`, `inclusive=true`, `limit=50`,
`cached_latest_updates={}`); its unread replies are the returned replies newer than
`last_read` (so at most 50 count), and mentions are the unread replies that name the
signed-in user. A thread with nothing unread makes no further call. `thread_marked`,
`thread_subscribed` and `update_global_thread_state` mark the view stale
([realtime](realtime.md)).

## Methods

### subscriptions.thread.getTimestamps

Kind: http. Params: `mode=all_subscriptions`, `limit`, `priority_mode=all`,
`fetch_threads_state=false`. `_x_reason=threads-view-metadata-refresh`. Fixture
`0002-subscriptions.thread.getTimestamps.json`.

| Field | Type | Optional |
|---|---|---|
| `ok` | bool | no |
| `response_metadata.next_cursor` | string | no |
| `subscriptions[]` | array<object> | no |
| `subscriptions[].channel_id` | string | no |
| `subscriptions[].timestamp` | string (thread root ts) | no |
| `subscriptions[].last_read`, `subscriptions[].latest` | string (ts) | no |
| `subscriptions[].date_created` | number (s) | no |
| `subscriptions[].priority` | bool | no |

Carries read cursors only, no unread counts and no message text.

### conversations.replies (hydration)

Kind: http. Params: `channel` (required), `ts` (the thread root, required),
`inclusive=true`, `limit` (4 for the first page, 100 for load older), `latest`
(the subscription's `latest`), `cached_latest_updates` (JSON object, ts to latest
update ts, `{}` the first time). `_x_reason` is `threads-view-hydration` or
`threads-view-load-older`. Fixtures `0003`, `0004`, `0007`
(`*-conversations.replies.json`).

Response: `ok`, `messages[]` (root first; the usual message shape plus
`subscribed`, `last_read`, `latest_reply`, `reply_count`, `reply_users[]`),
`has_more` (bool), `latest_updates` (object, message ts to last update ts, echoed
back as `cached_latest_updates` next time), `unchanged_messages` (ts list the
client already holds, optional). A system root (huddle started) arrives with
`metadata.event_type` `slack_system.huddle.started` and a `room` object. See also
[messages](messages.md).

### subscriptions.thread.get

Kind: http. Params: `channel`, `thread_ts` (both required).
`_x_reason=fetch-thread-subscriptions`. Fixture `0005-subscriptions.thread.get.json`.
Response `{ok, subscriptions[]}`, the followed thread root ts values of that channel.

### client.counts

Kind: http. Params: `thread_counts_by_channel=true`, `org_wide_aware=true`,
`include_file_channels=true`, `include_all_unreads=true`, `dry_run_last_fetched`.
`_x_reason=pollClientCountsAfterTimeout`. Fixture `0006-client.counts.json`.

| Field | Type | Optional |
|---|---|---|
| `threads.has_unreads` | bool | no |
| `threads.mention_count` | number | no |
| `threads.mention_count_by_channel`, `threads.unread_count_by_channel` | object (channel to number) | no |
| `channel_badges.thread_mentions`, `channel_badges.thread_unreads` | number | no |
| `channels[]`, `ims[]`, `mpims[]` | array<object> (`id`, `has_unreads`, `mention_count`, `last_read`, `latest`, `updated`, `history_invalid`) | no |
| `activity_v2.*`, `alerts.*` | number | no |
| `saved.{total,completed,uncompleted,uncompleted_overdue,archived}_count` | number | no |
| `counts_last_fetched` | number | no |

This is where the Threads badge comes from; see [saved](saved.md) for `saved.*`.
