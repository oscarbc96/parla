# Browser store (`store_indexeddb`)

`crates/core/store_indexeddb` implements `store::Store` on IndexedDB for the
browser app. It is real code only on `wasm32-unknown-unknown` and an empty
crate on the host. It stores the same row blobs as `store_sqlite` (through
`store::rows`), so both stores encode alike, and it passes the shared contract
suite (`store::contract_tests!`) in headless Chrome (`mise run web:test-browser`).

## Schema

The database name is a parameter (`IdbStore::open_with(name, ..)`). Keys are
arrays `[provider, workspace, ...]`; a prefix read is a key range that ends at
an empty-array sentinel. The row key path is `k`; `o` is the order field.

Version 2 has 11 object stores: `messages`, `conversations`, `members`, `gaps`,
`outbox`, `drafts`, `schedules`, `reminders`, `emoji`, `user_groups`, `local`.
There is no `prefs`, `extras` or `opened` store. Indexes:

| store | index | use |
| --- | --- | --- |
| `messages` | `shown`, `thread`, `files`, `file_id` (multiEntry), `recent` | channel window, thread, file lists, recent scan |
| `messages` | `tokens` (multiEntry), `unindexed` | text search (see Limits) |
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

Dropping a store closes its connection, but an operation it already started
keeps running on that connection, and the browser closes a connection only
after its transactions end. So `delete_database` first waits for the
transactions this page still has running on that database (tracked from
`begin` until `complete` or `abort`, even when their `Tx` is dropped), then
asks the browser. That removes the `blocked` answer caused by this page's own
work; `blocked` remains the answer for a connection that stays open on its own
(another tab, a stuck build). No timer or retry is involved. Notes:

- The wait is unbounded while a live store on this page keeps starting
  transactions on that database, so callers drop their stores before deleting.
- Transactions made straight on `raw_db` are not tracked.
- Ordering: a delete (`delete_database` or `delete_database_detached`) marks
  its database as being deleted at once, and `open` of that name waits until
  the delete has settled. So sign-out followed by sign-in never lets the new
  store open in front of the delete and be wiped by it. The mark is removed
  when the delete settles (its answer is not looked at by `open`).
- `blocked` stays final for a request. A second tab that is mid-transaction
  when the delete is asked can still give a transient `blocked` answer, and the
  browser may complete the delete later, once that tab closes. Sign-out should
  not treat `blocked` as a failure (follow-up).

## Limits

- Reads are bounded: lists are capped at `LIST_MAX` (100 000 rows),
  `latest_all` opens at most `LATEST_WALKS` (64) cursors at a time, in chunks
  over every conversation (up to `LIST_MAX`), `emoji_used` is bounded,
  `FileDeleted` walks the messages that carry the file with one cursor (one row
  in memory at a time, all of them rewritten), and there is no unbounded cache. Small stores (`conversations`,
  `members`, `drafts`, `schedules`, `reminders`, `emoji`, `user_groups`,
  `local`, `outbox`) are naturally small and read whole within `LIST_MAX`.
- Search uses a token index. Each message row carries `tok`, the entries
  `[p, w, token, ts_key, ts, conversation]` for its distinct tokens (the
  tokenising and accent folding of `store_sqlite`, a token cut at 32
  characters), in the multi-entry `tokens` index. A query walks the entries of
  one token: the longest token among its exact terms (no count is taken), else
  the longest prefix. It runs the full matcher (`Matcher::score`: every term,
  phrases, prefixes) on each row, so the index only narrows and the answer is
  the SQLite store's. A row met under several tokens is looked at once, and
  before it is decoded or charged to the budget. The index is kept by the row
  itself: insert and replace write `tok`, an edit rewrites it from the new
  text, a delete removes the row and with it its entries, in the same
  transaction. Time order and `Oldest`, the day bounds and the filters work as
  before; relevance keeps the top k in memory; the score is the term
  occurrence count.
- Index cap, by recency: a message is indexed only when its timestamp is
  within one year (`INDEX_WINDOW`) of the newest message of the workspace when
  it is written (this batch included; that newest is capped at the clock plus
  one day, `FUTURE_MARGIN`, so a far-future timestamp cannot push later rows
  out of the index), and only when it has at most 512 distinct tokens. Any
  other row is marked `ux` and sits in the sparse `unindexed` index, which
  every token search also walks in time order. So history loaded long after
  the newest messages, or a huge message, costs no index entries and is still
  found, through a bounded walk. Entries are not evicted when a row ages out
  of the window (a row is rewritten only when it is put or edited), so the
  index never exceeds 512 entries per row and the rows it covers are bounded
  by the retention the store has. Why a year: the newest year is what a search
  is almost always for, and the entries of an active workspace stay a small
  multiple of its text.
- A search looks at most `SEARCH_SCAN_MAX` (20 000) rows per attempt (the
  candidates, then the unindexed rows, or, with no text, the rows in time
  order). A prefix walk also counts the entries of a row it has seen already
  against the same budget, so it visits at most about twice that many entries.
  There are at most two attempts: the token walk and, when it is cut, one
  plain-scan fallback with a fresh budget. Worst case about 3 x 20 000 = 60 000
  entries or rows. Results beyond that are not returned. A time-ordered
  exact-token result with a budget cut is a prefix of the full answer in the
  requested order (the walks are merged in time order and cut at the frontier
  of the shortest one). A prefix walk keeps a bounded buffer of the best rows
  it met. Whenever a token walk (exact, prefix, or with a conversation filter)
  hits the budget, the search falls back, in the same transaction, to the
  plain scan (the conversation's own rows, or the time-ordered rows), so such
  a search is never thinner than the scan before the index. For an exact walk
  without a conversation filter both results are prefixes in the same order:
  by time the longer one is returned, by relevance their union (deduplicated,
  then ranked). A prefix or filtered walk is answered by the scan. A search
  with no text, and a conversation filter without text, scan as before.
- Schema version 2 adds the two indexes and marks every existing row that has
  no `tok` as `ux` (a cursor in the upgrade transaction), so rows written
  before the index stay searchable through the unindexed walk.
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
