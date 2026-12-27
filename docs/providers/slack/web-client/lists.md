# lists

Captured live on 2026-12-13 in a test workspace (redacted, `recon:check`
clean): open a list tab in a channel, change the view layout and sort, close.
Fixtures: `crates/providers/slack/api/tests/fixtures/lists/` (HTTP) and
`crates/providers/slack/realtime/tests/fixtures/lists/` (frames).

A list is a file (ids `F...`) with a schema, views and records. Changing a
view's layout or sort sent no request: it is client-side only (the saved
default view is not written by that gesture).

All calls are form POSTs with `token`, the web client's tail `_x_reason`,
`_x_mode=online`, `_x_app_name=client`, `_x_sonic=true`, and the query
`slack_route=<team>`, `fp`. Errors: none seen except `lists.getDefaultView`.

## Methods

| Method | Params (required in bold) | `_x_reason` | Response | Fixture |
|---|---|---|---|---|
| `lists.getDefaultView` | **`list_id`** | `fetch-personal-default-view` | not obtained: status 0, the request was aborted by the client before an answer (`{text: ""}` placeholder) | `0001-lists.getDefaultView.json` |
| `lists.open` | **`list_id`** | `channel-tab-list-open` | `{ok, last_read_timestamp (string "<s>.<us>"), pinned_view_ids (array), resolved_default_view (view id)}` | `0003-lists.open.json` |
| `lists.records.list` | **`list_id`**, `include_subtasks=true`, `archived=false`, `include_suggested=false`, `exclude_deprecated_values=true`, `include_is_subscribed=true` | `get-list-records` | `{ok, records, limits, response_metadata.next_cursor}` | `0005-lists.records.list.json` |
| `files.info` | **`file`**, `page=1`, `count=500`, `truncate=true` | `get-list-records` | `{ok, file, comments, paging}` | `0004-files.info.json` |
| `files.open` | **`file_id`**, `last_updated` (ms), `supports_read_only_check=true` | `open-file` | `{ok, should_subscribe_and_ping, viewers[]}` | `0006-files.open.json` |
| `files.ping` | **`file_id`**, `is_focused` | `ping-file` | same as `files.open` | `0007-files.ping.json` |
| `files.markRead` | **`file_id`**, `timestamp` (ms) | `mark-list-read` | `{ok}` | `0002-files.markRead.json` |
| `visits.record` | **`visits`** (JSON array of `{client_event_time_ms, entity_id, entity_type}`, `entity_type` seen: `file`, `channel`), `client_now_ms` | `search/recordVisitsByApi` | `{ok, checksum (string), errors (array)}` | `0008-visits.record.json` |

### lists.records.list response

- `limits`: `archived_row_count`, `column_count`, `column_count_limit`,
  `row_count`, `row_count_limit`, `view_count`, `view_count_limit`,
  `max_attachments_per_cell` (numbers), `over_column_maximum`,
  `over_row_maximum`, `over_view_maximum` (bool).
- `records[]`: `id`, `list_id`, `created_by`, `updated_by`, `date_created`
  (number), `updated_timestamp` (string), `position` (string), `is_subscribed`
  (bool), `view_positions` (object, view id to position string, only views
  that show the row), `fields[]`.
- `records[].fields[]`: `column_id`, `key` (the column key), `value` (null in
  every capture), plus one typed payload (see the table below). A cell that is
  empty is omitted: the row has no `fields[]` entry for that column (`checkbox`
  is always present once set, including `false`).
- `response_metadata.next_cursor`: string, empty on the last page.

Typed payload per column `type` (captured on a test list with one column of
each type, fixtures `0009-files.info.json`, `0010-lists.records.list.json`;
the list was created through `lists.create` and filled with
`lists.records.create`, so the schema options are the ones that API accepts):

| Column `type` | Schema `options` | `fields[]` payload |
|---|---|---|
| `text` | none (primary column: `is_primary_column`) | `text` (string) and `rich_text` (array of `{type: "rich_text", block_id, elements: [{type: "rich_text_section", elements: [{type: "text", text}]}]}`) |
| `user` | `{notify_users: bool}` | `user`: `[user id]` |
| `date` | none | `date`: `["YYYY-MM-DD"]`, plus `timestamp: [number]` (epoch seconds) |
| `select` single | `{choices: [{value, label, color}], format: "single_select"}` | `select`: `[option value]` (one) |
| `select` multi | `{choices: [...], format: "multi_select"}` | `select`: `[option value, ...]` |
| `number` | `{format: "number"}` | `number`: `[n]` (JSON number, decimals kept) |
| `checkbox` | none | `checkbox`: bool |
| `link` | none | `link`: `[{originalUrl, displayAsUrl (bool), attachment ({})}]` (camelCase keys) |
| `email` | none | `email`: `[string]` |
| `phone` | none | `phone`: `[string]` |
| `rating` | `{emoji: "star", max: 5}` | `rating`: `[n]` |
| `channel` | none | `channel`: `[channel id]` |
| `created_time` | none | `timestamp`: `[epoch seconds]` (always set) |
| `last_edited_time` | none | `timestamp`: `[epoch seconds]` (always set) |
| `created_by` | none | `user`: `[user id]` (always set) |
| `vote`, `attachment`, `message`, `canvas` | none | accepted by `lists.create`; no values captured (empty cells), payload keys not observed |

Colors seen on select choices: `red`, `green`, `blue`, `yellow`.

Parla maps `green` to success, `yellow` and `orange` to warning, `red` to danger
and `blue` to info; any other colour is neutral. A `todo_due_date` column is
overdue when its date has passed and the row's `todo_completed` box is not checked.
`lists.create` rejected `timestamp`, `duration`, `updated_by` and
`time_tracking` as column types (`invalid_arguments`, "must be a valid enum
value"). `lists.records.create` takes `list_id` and `initial_fields[]`, each
`{column_id, <payload key>: value}` with the same payload keys as above (text
goes as `rich_text`, not `text`); the typed public method
`slackLists.items.create` answers `not_allowed_token_type` for a web-client
token. Note: the redactor rewrites phone values and select labels, and a
`date` field's `timestamp` may show `-1` in the fixture.

### files.info for a list

Common file fields (see [files](files.md); `channels` and `groups` name where the
list is shared, and Parla shows the first one the user knows in the window header) plus `last_editor`,
`list_csv_download_url`, `list_limits` (same keys as `limits`) and
`list_metadata`:

- `schema[]` and `subtask_schema[]`: `id`, `key`, `name`, `is_primary_column`,
  `type` (seen: `text`, `todo_assignee`, `todo_completed`, `todo_due_date`,
  `user`, `date`, `select`, `number`, `checkbox`, `link`, `email`, `phone`,
  `rating`, `channel`, `created_time`, `last_edited_time`, `created_by`,
  `vote`, `attachment`, `message`, `canvas`), optional `options`
  (`default_value`, `format`, `show_member_name`, and the per-type shapes in
  the table under lists.records.list).
- `views[]`: `id`, `name`, `type` (seen: `table`, `record`), `position`,
  `created_by`, `date_created`, `is_all_items_view`, `is_locked`,
  `stick_column_left`, optional `default_view_key`, `show_completed_items`,
  `columns[]` (`id`, `key`, `position`, `visible`, optional `width`,
  `should_wrap_text`).
- `default_view` (view id), `description`, `description_blocks`, `icon`,
  `integrations`, `is_trial`, `todo_mode` (bool),
  `creation_source` (`type` seen: `template`, `reference_id`).

## Frames

Fixtures in `crates/providers/slack/realtime/tests/fixtures/lists/`.

| Event | Direction | Fields |
|---|---|---|
| `temp_channel_sub` | send | `id`, `channel_id` (file id) |
| `temp_channel_unsub` | send | `id`, `channel_id` (the previously open file) |
| `awareness` | send | `id`, `channel` (file id), `user`, `subtype` (seen: `query`) |
| `file_opened` | receive | `file_id`, `file.id`, `user_id`, `viewer.user_id`, `event_ts` |
| `visits_changed` | receive | `checksum`, `event_ts` (follows `visits.record`) |

Fixtures: `ws-0001-temp_channel_sub.json`, `ws-0019-temp_channel_unsub.json`,
`ws-0005-awareness.json`, `ws-0002-file_opened.json`,
`ws-0020-visits_changed.json`.
