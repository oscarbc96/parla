# Drafts

Captured live on 2026-12-15 in a test workspace (redacted, `recon:check` clean): type a
draft in a channel and leave it, edit it, clear it, type a thread reply draft, send a
thread draft and a channel draft, delete a draft from the Drafts and sent view, and a
fresh boot with no drafts and with two. Fixtures:
`crates/providers/slack/api/tests/fixtures/drafts/` (HTTP) and
`crates/providers/slack/realtime/tests/fixtures/drafts/` (frames). An earlier DM draft is
in `spike/` (`drafts.create.json`, `ws-draft_create.json`, `ws-draft_update.json`).

All calls are form POSTs with `token`, `_x_reason`, `_x_mode=online`, `_x_app_name=client`,
`_x_sonic=true`, and the query `slack_route=<team>`, `fp`. Errors seen: none.

## When the client syncs

- The composer does not save while typing. It saves when the composer loses the
  conversation (switching channel, closing the thread pane, opening another view):
  `drafts.create` the first time, `drafts.update` after that (seen 5 to 20 s after
  leaving), `drafts.delete` when the text was cleared. `_x_reason=MessageInput:updateDraft`
  for all three.
- Boot (`_x_reason=client-v2-boot-team`) calls `drafts.listActive` then `drafts.list`.
  With no drafts only `drafts.list` was seen. Opening the Drafts and sent view calls
  nothing; it renders the local copy kept current by the events below.
- Sending a draft calls `chat.postMessage` with `draft_id`; there is no `drafts.delete`.
  The server marks the draft sent and pushes `draft_send`.

## Methods

### drafts.list

Kind: http, read-only. Params: `is_active=true`, `limit=25` (both sent at boot; which are
required is unverified). No `cursor` param or `response_metadata` seen. Fixtures
`0007-drafts.list.json` (empty), `0011-drafts.list.json` (a channel and a thread draft).

| Field | Type | Optional |
|---|---|---|
| `ok` | bool | no |
| `drafts[]` | array<draft> | no |
| `files[]` | array (empty seen) | no |
| `has_more` | bool | no |

Pagination: only `has_more=false` was seen. How the client asks for the next page is
unverified (no 26th draft was made).

The draft object (also in `drafts.create`, `drafts.update` and the events):

| Field | Type | Optional |
|---|---|---|
| `id` | string (`Dr...`) | no |
| `client_msg_id` | string (uuid) | no |
| `team_id`, `user_id` | string | no |
| `blocks[]` | array<block> (`rich_text`, server adds `block_id`) | no |
| `destinations[]` | array<object> (one seen) | no |
| `destinations[].channel_id` | string | no |
| `destinations[].thread_ts` | string (parent ts) | thread drafts only |
| `destinations[].broadcast` | bool (also send to channel) | thread drafts only |
| `destinations[].user_ids[]` | array<string> | DM drafts only (server adds) |
| `file_ids[]` | array<string> | no |
| `date_created` | number (s) | no |
| `date_scheduled` | number (0 when not scheduled) | no |
| `last_updated_ts` | string (server ts) | no |
| `client_last_updated_ts` | string (ms with `.000000`) or null | only after an update |
| `last_updated_client` | string (`Chrome`) | no |
| `is_deleted`, `is_sent`, `is_from_composer` | bool | no |

### drafts.listActive

Kind: http, read-only. Params: `limit=1000`. Fixture `0010-drafts.listActive.json`.
Response `{ok, active_draft_ids: [string], has_more: bool}`: IDs only, newest first.

### drafts.create

Kind: http. Fixtures `0001-drafts.create.json` (channel), `0004-drafts.create.json`
(thread reply). Response `{ok, draft, files}`.

| Param | Value | Required |
|---|---|---|
| `blocks` | JSON array of `rich_text` blocks | yes |
| `client_msg_id` | new uuid (the sent message gets another one) | always sent |
| `destinations` | JSON array, `[{"channel_id"}]`; thread: `[{"broadcast":false,"channel_id","thread_ts"}]` | yes |
| `file_ids` | JSON array, `[]` | always sent |
| `attachments` | `[]` (empty string in the DM spike) | always sent |
| `is_from_composer` | `false` | always sent |

### drafts.update

Kind: http. Fixture `0002-drafts.update.json`. Response `{ok, draft, files}`; the draft
now carries `client_last_updated_ts`.

| Param | Value | Required |
|---|---|---|
| `draft_id` | `Dr...` | yes |
| `blocks` | full new content, not a diff | yes |
| `destinations` | as in create | always sent |
| `client_last_updated_ts` | client clock in ms (`1797302652584`), the time of this edit | always sent |
| `file_ids`, `attachments`, `is_from_composer` | as in create | always sent |

No `client_msg_id` on update.

### drafts.delete

Kind: http. Fixtures `0003-drafts.delete.json` (composer cleared, channel draft),
`0012-drafts.delete.json` (Drafts and sent view, thread draft). Response `{ok}` only.

| Param | Value | Required |
|---|---|---|
| `draft_id` | `Dr...` | yes |
| `client_last_updated_ts` | ms, the draft's last client edit time | always sent |
| `skip_file_deletion` | `true` from the composer, `false` from the view (`_x_reason=DeleteDraftModal`) | always sent |

### chat.postMessage (sending a draft)

Fixture `0006-chat.postMessage.json`. Same params as a normal send
([messages](messages.md)) plus `draft_id` and `xArgs={"draft_id":"Dr..."}`. The message
got a new `client_msg_id`, not the draft's.

## Frames

Fixtures in `crates/providers/slack/realtime/tests/fixtures/drafts/`. Every frame has
`type`, `draft_id`, `event_ts`.

| Event | Fields | Fixture |
|---|---|---|
| `draft_create` | `draft` (full object) | `ws-0001-draft_create.json`, `ws-0004-draft_create.json` (thread) |
| `draft_update` | `draft` (full object, with `client_last_updated_ts`) | `ws-0002-draft_update.json` |
| `draft_delete` | `client_msg_id`, `date_scheduled`; no `draft` | `ws-0003-draft_delete.json` |
| `draft_send` | `client_msg_id`, `date_scheduled`; no `draft` | `ws-0005-draft_send.json` (thread), `ws-0007-draft_send.json` |

The frame arrived before the HTTP response in every case. The client that made the change
gets the frame too.

## Errors

None provoked. Error names the client bundle knows (not seen on the wire):
`drafts.create`: `invalid_draft`, `invalid_thread_ts`, `invalid_client_msg_id`,
`invalid_destinations_count`, `attached_draft_exists`, `invalid_user_ids`,
`unable_to_create_draft`. `drafts.delete`: `draft_not_found`, `draft_has_conflict`,
`draft_delete_invalid`, `cant_delete_draft`, `unable_to_delete_draft`. A stale
`client_last_updated_ts` probably answers `draft_has_conflict`; unverified.
