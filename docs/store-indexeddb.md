# Browser store (`store_indexeddb`)

`crates/core/store_indexeddb` implements `store::Store` on IndexedDB for the
browser app. It is real code only on `wasm32-unknown-unknown` and an empty
crate on the host. It stores the same row blobs as `store_sqlite` (through
`store_rows`), so both stores encode alike, and it passes the shared contract
suite (`store::contract_tests!`) in headless Chrome (`mise run web:test-browser`).

## Schema

The database name is a parameter (`IdbStore::open_with(name, ..)`). Keys are
arrays `[provider, workspace, ...]`; a prefix read is a key range that ends at
an empty-array sentinel. The row key path is `k`; `o` is the order field.

Version 1 has 11 object stores: `messages`, `conversations`, `members`, `gaps`,
`outbox`, `drafts`, `schedules`, `reminders`, `emoji`, `user_groups`, `local`.
There is no `prefs`, `extras` or `opened` store. Indexes:

| store | index | use |
| --- | --- | --- |
| `messages` | `shown`, `thread`, `files`, `file_id` (multiEntry), `recent` | channel window, thread, file lists, recent scan |
| `outbox` | `created` | send order |
| `schedules`, `reminders` | `due` | due order |
| `emoji` | `used` | recently used, eviction |

Sparse indexes work through an optional field, so a row without it is absent
from the index.

## Versions

`schema::STEPS` is an ordered list of migrations run from `onupgradeneeded`,
each in the upgrade transaction. A failed step aborts the upgrade and leaves
the database as it was. A database newer than the build is refused
(`Migration` error). Delete the database with `IdbStore::delete_database`
(sign-out wipe); a connection closed by another tab answers `Closed`.

## Eager writes

Every `Store` method starts its work when it is called, not when its future is
first polled: `run` spawns the operation on the local queue (`spawn_local`),
which runs tasks first in first out, so the transaction is created on the next
microtask after the call, in call order (not synchronously inside the call).
IndexedDB runs overlapping transactions in creation order. So call order is
write order, and a dropped future does not lose the write. `latest_all_ordered` follows the same rule as the SQLite oracle.

## Transaction rule

One transaction per `Store` operation. Reads are issued before writes, and
requests are issued before awaiting. Read-modify-write awaits request futures
inside the same transaction, never an unrelated future, because an IndexedDB
transaction commits when idle. `Tx` aborts on drop unless it finished, and every
error path aborts, so an operation is all or nothing. Event closures stay alive
until the transaction settles.

Merging a local echo and the server copy of one message inside a batch is done
in order, row by row, like the SQLite oracle (`client_msg_id` is kept).

## Open and delete

`open` and `delete_database` handle `onblocked`: a blocked request answers
`Other(BLOCKED)` instead of hanging. An upgrade aborts when a step fails. If the upgrade has no
transaction (a browser always provides one, so this is not expected) nothing can
be aborted: the connection is closed, a database that was just created is
deleted, and an existing one keeps the bumped version. A future dropped before
the request settles closes a connection that opens late and aborts a late
upgrade; a blocked or abandoned request unhooks its handlers on its last event. A connection closes itself on `versionchange`, so
another tab can upgrade or delete. Storage that is unavailable (private mode,
no factory) maps to a distinct `Other(UNAVAILABLE)` error (`is_unavailable`);
`is_blocked` tests the blocked one.

## Limits

- Reads are bounded: lists are capped at `LIST_MAX` (100 000 rows),
  `latest_all` opens at most `LATEST_WALKS` (64) cursors at a time, in chunks
  over every conversation (up to `LIST_MAX`), `emoji_used` is bounded,
  `FileDeleted` walks the messages that carry the file with one cursor (one row
  in memory at a time, all of them rewritten), and there is no unbounded cache. Small stores (`conversations`,
  `members`, `drafts`, `schedules`, `reminders`, `emoji`, `user_groups`,
  `local`, `outbox`) are naturally small and read whole within `LIST_MAX`.
- Search is a bounded scan in the requested time order (newest first, or
  oldest first for `Oldest`), capped at 20 000 rows looked at in all
  (`SEARCH_SCAN_MAX`). Results beyond that budget are not returned. A
  conversation filter scans that conversation's own key range instead of the
  global `recent` index; with several conversation filters the walks share the
  budget, so a time-ordered result is cut at the earliest row a budget-limited
  walk stopped at: what is returned is a prefix of the full answer in the
  requested order, never a list with holes. A relevance search scores the rows
  it looked at and returns the best of those. Relevance order keeps only the
  top k hits in memory. Tokenising, matching and snippets are ported from
  `store_sqlite`; the score is the term occurrence count. A token index would
  replace the scan.
- `DeleteConversation` clears the conversation's own scope only.
- `wipe` iterates the real object store names of the open database.
- Open item, retention: the `opened` marker is not stored, and SQLite's
  `retention.rs` is not on the `Store` trait, so the browser store has no
  pruning yet. It needs a trait method first.
- Errors map by `DOMException` name only (`QuotaExceededError` is `Limit`,
  `VersionError` is `Migration`, `InvalidStateError` is `Closed`, else
  `Other`); the browser message is never kept, so no message content leaks.
- The contract `vectors_*` cases (7) are skipped by name in
  `tests/contract.rs`; two guard tests keep the list honest.
