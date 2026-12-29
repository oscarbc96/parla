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

Version 3 has 12 object stores: `messages`, `conversations`, `members`, `gaps`,
`outbox`, `drafts`, `schedules`, `reminders`, `emoji`, `user_groups`, `local`,
`searches` (version 3: recent search queries, newest 10 per workspace).
There is no `prefs`, `extras` or `opened` store. Indexes:

| store | index | use |
| --- | --- | --- |
| `messages` | `shown`, `thread`, `files`, `file_id` (multiEntry), `recent` | channel window, thread, file lists, recent scan |
| `messages` | `tokens` (multiEntry), `unindexed` | text search (see Limits) |
| `outbox` | `created` | send order |
| `schedules`, `reminders` | `due` | due order |
| `emoji` | `used` | recently used, eviction |
| `searches` | `used` | recent searches, eviction |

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
- Retention: the `opened` marker is not stored, and SQLite's `retention.rs`
  is not on the `Store` trait. The trait has `prune_messages(ws, cutoff)`
  (default: nothing) and `IdbStore` implements it: it walks the `recent`
  index (workspace-wide time order) up to the cutoff, reading only the rows it
  deletes (at most `LIST_MAX` per call, the rest at the next one), and deletes
  them in one transaction. A message at the cutoff stays; drafts, the outbox
  and everything that is not a message are not touched. The browser app calls
  it once per visit, right after the open and detached (`device_store::prune_old`,
  not part of the open's timeout), with `RETENTION_SECS` (30 days) before now.
  No timer: a tab open for weeks is pruned at its next start. The bound is
  therefore by age: the size inside the window follows the server's traffic.
  The prune writes **no gap marker**: a catch-up reader added later must not
  treat the store running out of messages as the start of history, only a
  conversation's own history-start marker.
- Errors map by `DOMException` name only (`QuotaExceededError` is `Limit`,
  `VersionError` is `Migration`, `InvalidStateError` is `Closed`, else
  `Other`); the browser message is never kept, so no message content leaks.
- The contract `vectors_*` cases (7) are skipped by name in
  `tests/contract.rs`; two guard tests keep the list honest.

## Wiring in the browser app

`apps/web` opens one database per account on each server in the starter,
before the session starts. Its name (`device_store::database_name`) is
`parla` followed by four length-prefixed parts, `:<len>:<value>` each: the
provider, the workspace id, the server address and the signed-in user id (the
last two come from the `WebAccount` row). Length prefixes mean no value can run
into its neighbour, so two accounts, or two servers that return the same
workspace id, never share a database.

`device_store::open_store` opens through an injected opener and keeps the
store when that finished; only the open is raced against the timer. The
prune of old messages (see above) then runs detached, so a slow one never costs
the copy. It falls back to `MemoryStore` on any failure (storage unavailable
or blocked, a browser that refuses it in a private window, a newer schema; current
browsers accept it there and discard it when the private window closes) and when `OPEN_TIMEOUT` (5 s, one one-shot timer, no
polling) passes first. The app starts either way, with a debug log for
unavailable and blocked and a warning for the rest. No notice is shown, as the
desktop shows none when its cache is unavailable.

At start the session reads the cache with `effects::cache::load` (the read
the desktop does, without the drafts, which the session reads once the
bootstrap says who the user is) and paints it through `Input::CacheLoaded` in
parallel with the bootstrap and only until the bootstrap lands: conversations,
members, user groups and the newest `WINDOW` (200) messages of the most
recently active conversation, the one bound the desktop also loads. A late
answer, after the bootstrap, changes nothing, so a server page that came first
is never overwritten. A store that cannot be read leaves each part empty and
the app works from the network.

The painted window is flagged as partial (older rows are known to exist and the
history was not fetched), so the reducer does not take it for current:

- Catch-up: the newest stored timestamp of each conversation is read through
  the writer (`effects::Writer::latest`, `Store::latest_all_ordered`, so it sees
  every write queued before it) at start, when the socket drops (once the
  session is ready and no such read is pending) and again before each
  reconnect bootstrap, and min-merged into `catch_up_from`
  (`effects::catch_up::merge_min`), so what arrives while offline is fetched,
  not skipped. Once the bootstrap and those reads are in, the session asks for
  the counts and plans the jobs with the desktop's
  `domain::sync::plan_retrying`; each job (`domain::sync::run`) pages
  `history_between` from the newest kept message, at most 5 pages of 100, and
  feeds `Input::CaughtUp` (or `Input::CatchUpFailed`,
  `effects::catch_up::settled`). A job that fails outright keeps its start in
  `failed_catch_up` and is retried at the next reconnect. A job that fails after
  some pages, or hits the bound, leaves a gap (`PersistOp::AddGap`) and the
  window is replaced by the new tail; the gap is filled by scrolling up, not at
  the next reconnect. If the counts fail the starts stay for the next try.
  A counts answer asked for before a reconnect still moves the badges (unless
  a newer answer was applied: never back) but plans nothing and a held one is
  forgotten: a start it matched would be consumed with nothing fetched, and
  the bootstrap that follows asks again. Only the current request's answer
  plans; if that bootstrap fails the old badges are the best known.
  Conversations without a stored message are not planned: they load their newest
  page on open. The jobs stop when the session is closed (sign-out).
- Reconcile: a window painted from the store (the start paint, or an opened
  conversation with an empty window, which paints the newest `HISTORY_PAGE`
  kept rows first through `effects::cache::newest`) is flagged
  (`Window::is_painted`, `Input::KeptPainted`) until a server page answers it,
  whatever the order of the open, the bootstrap and the scroll. The fetch asks
  for a page the size of the window (at least one `HISTORY_PAGE` of 50). An
  edit replaces the kept row and a row missing from the page is forgotten
  (`PersistOp::DeleteMessage`). An empty answer with no more history forgets
  every row the store painted (the history was cleared on the server). When
  the page is full (`has_more`) and its oldest row is newer than the newest
  row the store painted (`Window::painted_top`, so a live post landing first
  does not hide the hole), the kept rows are not contiguous with it: the window
  becomes the page (unsent rows and newer posts stay) and the hole is recorded
  as a gap (`AddGap`). Scrolling up fills it, and a catch-up in flight that
  started under it closes the range it covered; it is not a failed job, so the
  next reconnect does not fetch it again. A newest page for a painted window
  that scrolling detached from the newest rows is only stored, not joined to
  the rows above it. A failed fetch keeps the flag and is tried again at the
  next reconnect or open.
  Limits: rows that scrolling up later loads from the store are not reconciled
  until fetched from the server, and a server that caps its page below the
  window size leaves the kept rows under the capped page as they were until
  they are scrolled to (the core does not know the server's cap).
- Holes under what is stored on top (the desktop too): every newest page is
  written as `PersistOp::Page`, which records a gap down to the nearest older
  row it does not reach, whether or not a window still held that row. After a
  jump to an old message the core remembers that the stored rows may end short
  of the newest messages (`WorkspaceState::open_tops`, one entry per
  conversation). A remote page read for an agent reports the same thing through
  `Input::PageStored`, without replacing the window. A page under a cursor counts
  only when it becomes the newest stored block (nothing is stored at or above the
  cursor), so ordinary paging from the newest page down marks nothing. It is
  marked before the write, and the mark is taken back if the write fails or a
  post was stored meanwhile, unless another detached page marked it since; a page
  without a cursor settles it after a successful write. The first message
  posted or sent there is written the same way, and the newest page or a
  catch-up settles it. Every other live message is one plain write with no read of its neighbours.
- An empty answer to an older fetch is `Input::OlderLoaded`, never the newest
  page: an empty one only says nothing is below, so it cannot pass for the refetch's
  empty newest page (the store's page or the provider's, the desktop too). A
  newest page reconciles the window painted for its own conversation, whichever
  conversation the refetch slot (`refetching`) holds now. An older page joins
  only the row the window asks older pages below (`MessageWindow::older_anchor`,
  its first row in any state, the one every host asks with): if the window
  moved meanwhile (a newest page with a hole replaced it, a live post pushed
  its oldest row out, that row was deleted) the page is only stored, the
  timeline is told, and the reducer asks once for the page below the window's
  current oldest row (one ask per answer, none without more history before).
- The start paint (`effects::cache::load`, the desktop's too) is cut at the
  nearest recorded gap, like every store page: rows below a hole do not lead up
  to the newest, and painting across it would show the hole as contiguous
  (scrolling up never crosses it). The cost is one `gaps` read.
- Older pages: scrolling up asks `effects::older` first, as the desktop does:
  the store up to the nearest recorded gap, then the provider for the gap
  (`Effect::FetchBetween`, which closes it once covered, `Input::GapPageLoaded`;
  one fill at a time, `loading_older` is held until it answers) or for history
  the store never had. A store that cannot be read answers with the provider's
  page.

No timer or polling is involved. The store is read per open (the newest
`HISTORY_PAGE` rows of a blank conversation, `paint_from_store`) and per scroll
up (`effects::older`, one page), never in bulk, and
retention is unchanged (rows past 30 days are pruned at start, with no gap
marker: a conversation whose stored rows run out simply asks the provider).
Not covered yet: local message search.
