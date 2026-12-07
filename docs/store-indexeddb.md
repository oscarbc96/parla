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

Version 1 has 12 object stores: `messages`, `conversations`, `members`,
`outbox`, `drafts`, `schedules`, `reminders`, `emoji`, `user_groups`, `prefs`,
`extras`, `local`. Indexes:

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

## Transaction rule

One transaction per `Store` operation. Requests are issued before awaiting.
Read-modify-write awaits request futures inside the same transaction, never an
unrelated future, because an IndexedDB transaction commits when idle. On error
the transaction is aborted, so an operation is all or nothing.

## Limits

- Every read is a bounded key range read; there is no unbounded cache.
- Search is a bounded scan of the `recent` index, newest first, capped at
  20 000 rows (`SEARCH_SCAN_MAX`). Tokenising, matching and snippets are ported
  from `store_sqlite`; the score is the term occurrence count. A token index
  would replace the scan.
- Errors map by `DOMException` name only (`QuotaExceededError` is `Limit`,
  `VersionError` is `Migration`, `InvalidStateError` is `Closed`, else
  `Other`); the browser message is never kept, so no message content leaks.
- The contract `vectors_*` cases (7) are skipped by name in
  `tests/contract.rs`; two guard tests keep the list honest.
