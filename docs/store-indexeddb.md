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
first polled: the transaction is created at call time (`run` spawns the task
on the local queue, which is FIFO, and IndexedDB runs overlapping transactions
in creation order). So call order is write order, and a dropped future does not
lose the write. `latest_all_ordered` follows the same rule as the SQLite oracle.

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
`Other(BLOCKED)` instead of hanging. An upgrade aborts when the request result or its
transaction is missing. A connection closes itself on `versionchange`, so
another tab can upgrade or delete. Storage that is unavailable (private mode,
no factory) maps to a distinct `Other(UNAVAILABLE)` error (`is_unavailable`);
`is_blocked` tests the blocked one.

## Limits

- Reads are bounded: lists are capped at `LIST_MAX` (100 000 rows),
  `latest_all` walks at most `LATEST_WALKS` (64) chunks, `emoji_used` is
  bounded, and there is no unbounded cache. Small stores (`conversations`,
  `members`, `drafts`, `schedules`, `reminders`, `emoji`, `user_groups`,
  `local`, `outbox`) are naturally small and read whole within `LIST_MAX`.
- Search is a bounded scan, newest first, capped at 20 000 rows
  (`SEARCH_SCAN_MAX`). A conversation filter scans that conversation's own key
  range instead of the global `recent` index. Relevance order keeps only the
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
