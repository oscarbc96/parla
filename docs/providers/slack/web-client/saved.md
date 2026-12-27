# Saved items: Later, reminders and Guardados

Captured live on 2026-12-13 in a test workspace (redacted, `recon:check` clean). The
web client's "Later" view (Spanish UI "Tareas pendientes") is backed by `saved.*`: save a
message, mark it done, list. Fixtures:
`crates/providers/slack/api/tests/fixtures/later-web/` and `reminders-web/` (HTTP),
`crates/providers/slack/realtime/tests/fixtures/later-web/` and `reminders-web/` (frames);
the Guardados list is in `fixtures/stars-web/0007-saved.list.json`.

All calls are form POSTs with `token`, the tail `_x_reason`, `_x_mode=online`, `_x_app_name=client`, `_x_sonic=true`, and the query `slack_route=<team>`, `fp`. Errors seen: none.

## Reminders are saved items with a due date

No `reminders.*` call was seen in this web client. A reminder is a saved item: a message
saved with `date_due` (`saved.add` / `saved.update`, `item_type=message`), or a free-text
reminder (`saved.add` with `item_type=reminder`, `description`, `date_due`).
[reminders](reminders.md) (the `reminders.*` routes) is not used by Parla.

## What Parla uses

Parla's reminders view for a Slack workspace is this list: the `reminder` items and the
`message` items with `date_due > 0` (archived items and tombstones skipped). The list read
follows `response_metadata.next_cursor` (limit 50, `filter=todo_with_completed`,
`include_tombstones=true`) up to 20 pages.

| Parla | Call | Verified |
|---|---|---|
| add a reminder | `saved.add` `item_type=reminder`, `description`, `client_id` (fresh uuid), `date_due` | captured (`reminders-web/0006`) |
| remind me about a message | `saved.add` `item_type=message`, `item_id`, `ts`, `date_due`, `todo_state=to_do`; on any Slack error (already saved) `saved.update` with the date | add captured (`later-web/0001`); the already-saved error code is not |
| complete | `saved.update` `mark=completed`, `todo_state=completed`, `date_due=0` | captured (`0005`, `0007`) |
| snooze | `saved.update` `date_due=<until>`, `mark=uncompleted`, `todo_state=to_do` (as `0003`) | not captured |
| delete a reminder item | `saved.delete` `item_type=reminder`, `item_id` | not captured; the params are the ones `saved_remove` sends |
| delete a message reminder | `saved.update` `date_due=0`, `mark=uncompleted`, `todo_state=to_do` (the message stays in Later) | not captured |

A message completed through the web client has `date_due=0`, so a completed message
reminder drops out of the next read. A reminder item keeps its row. The `saved_added`,
`saved_updated` and `saved_deleted` (assumed, not captured) frames all mean "re-read the
reminders". Parla offers no repeating reminders and none for another user in a Slack
workspace: Later keeps neither.

## Methods

### saved.add

Kind: http. Fixtures `later-web/0001-saved.add.json`, `reminders-web/0006-saved.add.json`.

- Message: `item_type=message`, `item_id` (the channel id), `ts` (required), `date_due`
  (epoch s, optional; the Later view sent the save time), `todo_state=to_do`.
  `_x_reason=saved-api/saveMessage`.
- Reminder: `item_type=reminder`, `description` (plain text), `client_id` (uuid, echoed in the
  `saved_added` frame), `date_due`. `_x_reason=saved-api/saveReminder`. The server creates
  the `item_id` (`Sa...`) and `description` as `rich_text` blocks.

Response `{ok, item}`, the item shape below.

### saved.update

Kind: http. Params: `item_type`, `item_id`, `ts` (messages only), `mark`
(`completed` or `uncompleted`), `todo_state` (`completed` or `to_do`), `date_due`
(`0` clears it, a time sets or changes it). `_x_reason` `manually_mark_completed` or
`manually_mark_uncompleted`. Fixtures `later-web/0007-saved.update.json`,
`reminders-web/0003`, `0005`, `0007` (`*-saved.update.json`): set a due date on a
saved message while marking it open (`0003`), complete it (`0005`), complete a reminder
(`0007`). Response `{ok, item}`. Snooze (`date_snoozed_until`) was not exercised.

What Parla sends (`api/saved.rs`, `saved_update`): `item_type=message`, `item_id`, `ts`, then
only the fields of the change. Done: `mark=completed` with `todo_state=completed`, reopen:
`mark=uncompleted` with `todo_state=to_do`. Due date: `date_due=<secs>`, `0` clears it. The
web client also sends `date_due=0` when it completes an item and the current due date when it
reopens one; Parla leaves `date_due` out unless the edit sets it. `_x_reason` is not sent.
Archiving has no capture, so an archive-only change is refused before any request and an
`archived` flag next to other fields is not sent (`// PAR-076: archive param pending capture`).

### saved.list

Kind: http. Params: `limit` (15; Parla sends 50), `filter`, `cursor` (optional). The web client also
sends `include_tombstones=true`; Parla leaves it out (deviation), because a tombstoned item
would show as an unresolved row. Parla sends `todo_with_completed` for the Active (the default, open and done), In progress and Completed tabs
and `saved_with_archived` for Archived, then keeps the items the tab admits (a page can come
back short or empty; Parla reads up to 5 pages per call until one item fits, and keeps the cursor). `filter` seen: `todo_with_completed` (the Later view), `saved_with_archived` (the
"Guardados" sidebar view). `_x_reason=saved-api/savedList`. Fixtures
`later-web/0005-saved.list.json`, `reminders-web/0004-saved.list.json`,
`stars-web/0007-saved.list.json`.

| Field | Type | Optional |
|---|---|---|
| `ok` | bool | no |
| `saved_items[]` | array<item> | no |
| `response_metadata.next_cursor` | string (empty at the end) | no |
| `counts.total_count`, `todo_count`, `todo_unfiltered_count`, `completed_count`, `uncompleted_count`, `uncompleted_overdue_count`, `archived_count`, `saved_no_due_date_count` | number | no |

### The item

| Field | Type | Optional |
|---|---|---|
| `item_type` | string (`message`, `reminder`) | no |
| `item_id` | string (channel id for a message, `Sa...` for a reminder) | no |
| `ts` | string | yes (messages only) |
| `description` | array<rich_text block> | yes (reminders only) |
| `state` | string (`in_progress`, `completed` seen; Parla also reads `todo_state == completed` as done) | no |
| `todo_state` | string (`to_do`, `completed` seen) | no |
| `date_created`, `date_updated`, `date_due`, `date_completed`, `date_snoozed_until` | number (s; `0` is unset) | no |
| `is_archived` | bool (Parla reads it as archived) | no |

## Frames

Fixtures in `crates/providers/slack/realtime/tests/fixtures/later-web/` and `reminders-web/`.

| Event | Fields | Fixture |
|---|---|---|
| `saved_added` | `saved` (item), `counts` (as in `saved.list`), `client_id` (reminders), `event_ts` | `later-web/ws-0004-saved_added.json`, `reminders-web/ws-0013-saved_added.json` |
| `saved_updated` | `saved`, `counts`, `event_ts` | `later-web/ws-0009-saved_updated.json`, `reminders-web/ws-0004`, `ws-0009`, `ws-0017` |

Every call is echoed to the user's own sockets, with fresh `counts`. Parla maps `saved_added` and `saved_updated` to a Later list refresh (`SlackEvent::SavedChanged`). The event names no message, so Parla reads
`saved.list` once per burst and sets the saved mark on the messages it holds, following the cursor
only while a marked message is not found. A
message the Active list (read to its end) does not have is then looked up in the Archived list
(`saved_with_archived`); it loses its mark only if it is in neither. One event makes 5 list calls at most,
each up to 5 requests when no item fits the tab, both lists together. No delete or archive
call was captured, so `saved_deleted` and archive are not documented. `client.counts` also
carries `saved.*` counts ([threads](threads.md)).

## Related

Guardados vs Favoritos: the "Guardados" sidebar view lists `saved.list`; moving a channel to
Favoritos is the separate `stars.add` ([stars](stars.md)).
