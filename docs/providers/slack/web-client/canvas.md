# canvas

Captured live on 2026-12-13 in a test workspace (redacted, `recon:check` clean):
open a canvas, edit its text, close it. Fixtures:
`crates/providers/slack/api/tests/fixtures/canvas/` (HTTP) and
`crates/providers/slack/realtime/tests/fixtures/canvas/` (frames).

A canvas is a file (`filetype` `quip`, also seen as `canvas`; `mimetype`
`application/vnd.slack-docs`, `mode` `quip`; ids `F...`). Parla reads it
read-only from the HTML download (below). The live document is not JSON: it
travels as protobuf (`application/protobuf`) in two non-`/api/`
endpoints and as base64 protobuf in two websocket frames. Parla needs the
protobuf schema before it can read or write the body; only the envelope is
documented here (UNVERIFIED beyond the captured shapes).

All HTTP calls below are form POSTs with the web client's usual tail (`token`,
`_x_reason`, `_x_mode=online`, `_x_app_name=client`, `_x_sonic=true`) and the
query `slack_route=<team>`, `fp`.

## Methods

### files.open

Kind: http. Params: `file_id` (required), `last_updated` (client clock, ms),
`supports_read_only_check=true`. `_x_reason=open-file`. Fixture `0001-files.open.json`.

| Field | Type | Optional |
|---|---|---|
| `ok` | bool | no |
| `should_subscribe_and_ping` | bool | no |
| `viewers[]` | array<object> | no |
| `viewers[].user_id` | string | no |
| `viewers[].date_created`, `viewers[].date_updated` | number (s) | no |
| `viewers[].is_focused` | bool | no |

### files.info

Kind: http. Params: `file` (required), `page=1`, `count=500`, `truncate=true`.
`_x_reason=files-store.ConditionalFetchManager.fetch`. Fixture
`0004-files.info.json`. Response `{ok, file, comments, paging}`; `paging` is
`{count, page, pages, total}`. Canvas-specific `file` fields: `canvas_creator_id`,
`canvas_printing_enabled` (bool), `canvas_readtime` (number, minutes),
`editors` (array of user ids), `is_modified_by_ai`, `is_ai_suggested`,
`team_pref_version_history_enabled`, `title_blocks` (rich text, `type` `rich_text`
with `rich_text_section` / `text` elements), `quip_thread_id`. The rest
(`access`, `mode`, `permalink`, `shares.private.<channel>[]`, `url_private`,
...) is the common file shape, see [files](files.md).

### POST /canvas/-/fetch-latest and /canvas/-/edit-document

Kind: http, not under `/api/`, so `recon:summary` labels both `post`. Query
`fp`, `_x_version_ts`, `_x_num_retries` (no `slack_route`, no `token` in the
query). Request and response bodies are protobuf (`application/protobuf`); the
redactor keeps the body as `{"text": "lorem"}` and the response of one call
as `{}`. The three captured POSTs: `0002` and `0005` are `fetch-latest` (empty
answer, query has `fp`), `0003` is `edit-document` (query has no `fp`; the
answer carries long document text, redacted to lorem ipsum). Fixtures
`0002-post.json`, `0003-post.json`, `0005-post.json`. The request schema is not
decoded. No error seen.

### GET url_private_download (HTML body)

Kind: http, a plain GET on the file's `url_private_download` with the session
(the same authenticated, file-host-checked fetch as any file download; Parla
caps it at 4 MiB). Verified 2026-12-14: answers `text/html; charset=utf-8`, a
`<div class="quip-canvas-content">` wrapping `<h1 id="...">` and
`<p id="..." class="line">` paragraphs. Fixture `canvas.html` (lorem text; it
also holds the assumed shapes below, so it is not a capture).

UNVERIFIED (assumed Quip-style, never captured; the parser is tolerant and
unknown tags descend into their children):

- Lists: `ul` / `ol` / `li`, nesting depth is the indent.
- Checklists: `ul` with a class containing `checklist`, `li` class `checked`
  (or `unchecked`).
- `blockquote`, `pre` (code), `hr`, `br`, `table` / `tr` / `th` / `td`,
  `h1`..`h3`.
- Inline: `a href`, `b` / `strong`, `i` / `em`, `s` / `del` / `strike`, `code`.
- Mentions: a link to `https://<workspace>.slack.com/team/U...` (user) or
  `/archives/C...` (conversation), or an element with `data-remote-id` starting
  `U` / `C`.
- Images: `img src alt`; sources on the provider file host are provider images.

### conversations.info `channel.properties`

Kind: http, the usual `conversations.info` (`channel` param). Verified
2026-12-14: `channel.properties.tabs[]` items `{id, type, label?, data:
{file_id, shared_ts}}` with `type` `canvas` (also `list`, `bookmarks`,
`folder`). `channel.properties.meeting_notes: {file_id}` also exists but is
not the channel canvas and is ignored. The channel canvas is the first
`canvas` tab with a `data.file_id`. Fixture `conversations.info.json` (synthetic ids).

## Frames

Fixtures in `crates/providers/slack/realtime/tests/fixtures/canvas/`.

| Event | Direction | Fields |
|---|---|---|
| `temp_channel_sub` | send | `id` (number, client counter), `channel_id` (the file id). Subscribes the socket to the file's live channel. |
| `file_opened` | receive | `file_id`, `file.id`, `user_id`, `viewer.user_id`, `event_ts` |
| `document_change` | send | `id`, `channel` (file id), `user`, `payload` (base64 protobuf: the edit ops) |
| `document_update` | receive | `file_id`, `payload` (base64 protobuf), `ts`, `event_ts` |
| `file_change` | receive | `file_id`, `file.id`, `user_id`, `ts`, `event_ts` |

An edit is one `document_change` sent per change; the server answers with
`file_change` and `document_update` (the document delta) for every viewer.
Fixtures: `ws-0003-temp_channel_sub.json`, `ws-0001-file_opened.json`,
`ws-0006-document_change.json`, `ws-0011-document_update.json`,
`ws-0010-file_change.json`.
