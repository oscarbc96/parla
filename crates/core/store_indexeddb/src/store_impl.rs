//! [`IdbStore`]: every [`Store`] method as one IndexedDB transaction.
//!
//! The transaction rule (see the crate docs): a method opens one transaction
//! over the stores it needs, issues its requests, awaits only requests of that
//! transaction (a read-modify-write chains from the result of its read), and
//! awaits the transaction's end last. A failure after some writes aborts the
//! transaction, so an operation is all or nothing.
//!
//! The eager rule: a method starts its operation when it is called, not when
//! its future is first polled. [`IdbStore::run`] spawns the operation on the
//! local executor (`spawn_local`) in call order, and the executor runs tasks
//! first-in first-out, so each operation opens its transaction (the first
//! thing it does, before any await) on the next microtask, in call order, not
//! inside the call itself; IndexedDB runs transactions with overlapping scope
//! in creation order. The returned future only awaits the result, so polling in
//! another order, or dropping it, changes nothing about what is written.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::rc::Rc;
use std::sync::Arc;

use domain::{
    ClientMsgId, ComposedText, Conversation, ConversationId, ConversationPrefs, DraftKey, EmojiRef,
    ExtCodec, Gap, LocalSchedule, Member, Message, MessageId, MessageTs, NotifyExtras, OutboxItem,
    PersistOp, SearchHit, SearchQuery, SearchSort,
};
use futures::channel::oneshot;
use futures::future::{BoxFuture, try_join_all};
use js_sys::{Array, Reflect};
use send_wrapper::SendWrapper;
use settings::WorkspaceKey;
use store::{Store, StoreError};
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{IdbCursorDirection, IdbKeyRange, IdbObjectStore};

use crate::idb::{self, Conn, Req, Scan, Tx, Visit, begin, map_js_error, request, scan};
use crate::js::{self, Read};
use crate::messages::{self, msg_key, mts, ts_key, ts_text};
use crate::rows;
use crate::schema::{STEPS, Step};
use crate::search::Matcher;

/// Most index entries or rows a text search looks at (in the requested order),
/// over all the conversations it reads: the candidates of the token index, then
/// the rows the index does not cover. It bounds the time of one search. Memory
/// is bounded by the result size, not by this.
pub const SEARCH_SCAN_MAX: usize = 20_000;

/// Most rows one list read returns (conversations, members, drafts, outbox,
/// schedules, reminders, local rows). The SQLite store has no such limit; this
/// is a backstop against an unbounded `getAll`, far above any real workspace
/// (the lists of one user: drafts, outbox, schedules, reminders and local rows
/// are naturally small, bounded by what the user typed).
pub const LIST_MAX: usize = 100_000;

/// Conversations whose newest message `latest_all` looks up at the same time
/// (one cursor each), so the open cursors stay bounded whatever the number of
/// conversations.
const LATEST_WALKS: usize = 64;

type Codec = Arc<dyn ExtCodec>;
type Keep = Rc<RefCell<dyn FnMut(&Message) -> Option<f64>>>;

struct Inner {
    conn: Conn,
    codec: Codec,
    /// Test seam: the number of row writes of `put_messages` left before one
    /// fails.
    #[cfg(feature = "test-support")]
    fail_after_puts: Cell<Option<usize>>,
    /// Rows one search looks at ([`SEARCH_SCAN_MAX`]; a test seam lowers it).
    search_scan_max: Cell<usize>,
}

/// The browser store. One per database; cheap to share behind an `Arc`.
pub struct IdbStore {
    inner: SendWrapper<Rc<Inner>>,
}

impl IdbStore {
    /// Opens (creating or upgrading) the database `name`.
    pub async fn open(name: &str, codec: Codec) -> Result<Self, StoreError> {
        Self::open_with(name, codec, STEPS).await
    }

    /// [`open`](Self::open) with the given migration steps (tests run an older
    /// or a newer schema through it).
    pub async fn open_with(
        name: &str,
        codec: Codec,
        steps: &'static [Step],
    ) -> Result<Self, StoreError> {
        let conn = idb::open(name, steps).await?;
        Ok(Self {
            inner: SendWrapper::new(Rc::new(Inner {
                conn,
                codec,
                #[cfg(feature = "test-support")]
                fail_after_puts: Cell::new(None),
                search_scan_max: Cell::new(SEARCH_SCAN_MAX),
            })),
        })
    }

    /// Deletes the database `name` (sign-out). Drop every store on it first:
    /// the deletion waits for the transactions this page still has running on
    /// it, and that wait has no bound while a live store keeps starting new
    /// ones. An [`open`](Self::open) of `name` asked after this waits until the
    /// delete has settled. `blocked` stays final: another tab mid-transaction
    /// can still answer it although the browser completes the delete later.
    pub async fn delete_database(name: &str) -> Result<(), StoreError> {
        idb::delete(name).await
    }

    /// [`delete_database`](Self::delete_database) without waiting for it.
    pub fn delete_database_detached(name: &str) {
        idb::delete_detached(name, drop);
    }

    /// [`delete_database_detached`](Self::delete_database_detached) that tells
    /// `on_error` when the browser refused or blocked the delete, so the caller
    /// can log it (nothing else is left to do with a delete nobody waits for).
    pub fn delete_database_detached_or(name: &str, on_error: impl FnOnce(StoreError) + 'static) {
        idb::delete_detached(name, on_error);
    }

    /// The schema version of the open database.
    pub fn schema_version(&self) -> u32 {
        self.inner.conn.db.version() as u32
    }

    /// The raw database, for tests that inspect or seed it.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn raw_db(&self) -> web_sys::IdbDatabase {
        self.inner.conn.db.clone()
    }

    /// Test seam: the `n`th row write of a message batch from now fails.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn fail_after_puts(&self, n: usize) {
        self.inner.fail_after_puts.set(Some(n));
    }

    /// Test seam: lowers the number of rows one search looks at.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn set_search_scan_max(&self, n: usize) {
        self.inner.search_scan_max.set(n);
    }

    /// Starts the operation now (see the module notes) and returns the future
    /// of its result. The operation owns the connection, so it runs to the end
    /// (commit or abort) even when the returned future is dropped.
    fn run<T, F, Fut>(&self, f: F) -> BoxFuture<'_, Result<T, StoreError>>
    where
        T: 'static,
        F: FnOnce(Rc<Inner>) -> Fut + 'static,
        Fut: Future<Output = Result<T, StoreError>> + 'static,
    {
        let inner = Rc::clone(&self.inner);
        let (done, result) = oneshot::channel();
        wasm_bindgen_futures::spawn_local(async move {
            // The caller may be gone; the operation is finished all the same.
            let _ = done.send(f(inner).await);
        });
        Box::pin(SendWrapper::new(async move {
            result.await.unwrap_or(Err(StoreError::Closed))
        }))
    }
}

// ------------------------------------------------------------------ helpers

fn err(e: JsValue) -> StoreError {
    map_js_error(&e)
}

fn undefined(v: &JsValue) -> bool {
    v.is_undefined() || v.is_null()
}

fn items(v: JsValue) -> Vec<JsValue> {
    v.unchecked_into::<Array>().iter().collect()
}

fn range_val(r: &IdbKeyRange) -> JsValue {
    r.clone().into()
}

fn put(store: &IdbObjectStore, row: &JsValue) -> Result<(), StoreError> {
    store.put(row).map(drop).map_err(err)
}

fn del(store: &IdbObjectStore, key: &JsValue) -> Result<(), StoreError> {
    store.delete(key).map(drop).map_err(err)
}

fn set(row: &JsValue, field: &str, v: &JsValue) {
    // Setting a property of a plain object cannot fail.
    let _ = Reflect::set(row, &js::s(field), v);
}

fn set_bytes(row: &JsValue, field: &str, b: Option<Vec<u8>>) {
    match b {
        Some(b) => set(row, field, &js_sys::Uint8Array::from(b.as_slice())),
        None => {
            let _ = Reflect::delete_property(row.unchecked_ref::<js_sys::Object>(), &js::s(field));
        }
    }
}

fn set_opt_str(row: &JsValue, field: &str, v: Option<&str>) {
    match v {
        Some(v) => set(row, field, &js::s(v)),
        None => {
            let _ = Reflect::delete_property(row.unchecked_ref::<js_sys::Object>(), &js::s(field));
        }
    }
}

/// Ends a transaction: waits for the commit, or aborts it when `r` failed.
async fn end<T>(tx: Tx, r: Result<T, StoreError>) -> Result<T, StoreError> {
    match r {
        Ok(v) => {
            tx.finish().await?;
            Ok(v)
        }
        Err(e) => {
            let _ = tx.tx.abort();
            let _ = tx.finish().await;
            Err(e)
        }
    }
}

async fn get_one(store: &IdbObjectStore, key: &JsValue) -> Result<Option<JsValue>, StoreError> {
    let v = request(store.get(key))?.await?;
    Ok((!undefined(&v)).then_some(v))
}

fn lim(limit: usize) -> u32 {
    u32::try_from(limit).unwrap_or(u32::MAX)
}

fn level_key(ws: &WorkspaceKey, c: &ConversationId) -> JsValue {
    rows::conversation_key(ws, &c.0).into()
}

/// The ts of the message under an index key, where the timestamp is the
/// `at`th part (4 in a message or token key, 3 in a `recent` key).
fn key_ts_at(key: &JsValue, at: u32) -> Option<MessageTs> {
    key.dyn_ref::<Array>()?.get(at).as_string().map(mts)
}

/// The ts of the message under an `[p, w, conversation, ts_key, ts]` key.
fn key_ts(key: &JsValue) -> Option<MessageTs> {
    key_ts_at(key, 4)
}

fn gaps_key(ws: &WorkspaceKey, c: &str) -> JsValue {
    js::key(ws, [js::s(c)]).into()
}

fn decode_gaps(row: &JsValue, conv: &ConversationId) -> Vec<Gap> {
    Read(row)
        .array("g")
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    let p: Array = p.dyn_into().ok()?;
                    Some(Gap {
                        conversation: conv.clone(),
                        after: mts(p.get(0).as_string()?).normalized(),
                        before: mts(p.get(1).as_string()?).normalized(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn encode_gaps(ws: &WorkspaceKey, conv: &ConversationId, gaps: &[Gap]) -> JsValue {
    let list: Array = gaps
        .iter()
        .map(|g| {
            JsValue::from(js::arr([
                js::s(&ts_text(&g.after)),
                js::s(&ts_text(&g.before)),
            ]))
        })
        .collect();
    js::Row::new()
        .set(js::F_KEY, &js::key(ws, [js::s(&conv.0)]))
        .set("g", &list)
        .value()
}

// ------------------------------------------------------------------- reads

impl Inner {
    fn tx(&self, stores: &[&str], write: bool) -> Result<Tx, StoreError> {
        begin(&self.conn.db, stores, write)
    }

    /// The rows of `store` in the workspace, in key order: at most `limit`
    /// (default and ceiling [`LIST_MAX`]).
    async fn all(
        &self,
        store: &IdbObjectStore,
        ws: &WorkspaceKey,
        rest: Vec<JsValue>,
        limit: Option<usize>,
    ) -> Result<Vec<JsValue>, StoreError> {
        let range = range_val(&js::prefix(ws, rest)?);
        let l = limit.unwrap_or(LIST_MAX).min(LIST_MAX);
        let req = store.get_all_with_key_and_limit(&range, lim(l));
        Ok(items(request(req)?.await?))
    }

    async fn all_by_index(
        &self,
        store: &IdbObjectStore,
        index: &str,
        ws: &WorkspaceKey,
        limit: Option<usize>,
    ) -> Result<Vec<JsValue>, StoreError> {
        let ix = store.index(index).map_err(err)?;
        let range = range_val(&js::prefix(ws, [])?);
        let l = limit.unwrap_or(LIST_MAX).min(LIST_MAX);
        let req = ix.get_all_with_key_and_limit(&range, lim(l));
        Ok(items(request(req)?.await?))
    }

    fn decode_messages(&self, rows: Vec<JsValue>) -> Result<Vec<Message>, StoreError> {
        rows.iter()
            .map(|r| messages::decode(r, &self.codec))
            .collect()
    }

    /// A channel window walk over the `shown` index.
    fn window(
        &self,
        store: &IdbObjectStore,
        range: &IdbKeyRange,
        dir: IdbCursorDirection,
        limit: usize,
        index: &str,
    ) -> Result<Scan<Message>, StoreError> {
        let ix = store.index(index).map_err(err)?;
        let codec = self.codec.clone();
        scan(
            ix.open_cursor_with_range_and_direction(range.as_ref(), dir),
            limit,
            move |c| {
                let v = c
                    .unchecked_ref::<web_sys::IdbCursorWithValue>()
                    .value()
                    .map_err(err)?;
                Ok(Visit::Item(messages::decode(&v, &codec)?))
            },
        )
    }

    /// The key of the nearest `shown` row in a range, if any.
    fn nearest(
        &self,
        store: &IdbObjectStore,
        range: &IdbKeyRange,
        dir: IdbCursorDirection,
    ) -> Result<Scan<JsValue>, StoreError> {
        let ix = store.index(js::IX_SHOWN).map_err(err)?;
        scan(
            ix.open_key_cursor_with_range_and_direction(range.as_ref(), dir),
            1,
            |c| Ok(Visit::Item(c.key().map_err(err)?)),
        )
    }

    async fn messages_before(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        before: Option<MessageTs>,
        limit: usize,
    ) -> Result<Vec<Message>, StoreError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let tx = self.tx(&["messages"], false)?;
        let r = async {
            let store = tx.store("messages")?;
            let range = match &before {
                Some(b) => js::up_to(ws, [js::s(&c.0)], &msg_key(ws, &c.0, b), true)?,
                None => js::prefix(ws, [js::s(&c.0)])?,
            };
            self.window(
                &store,
                &range,
                IdbCursorDirection::Prev,
                limit,
                js::IX_SHOWN,
            )?
            .await
        }
        .await;
        end(tx, r).await
    }

    async fn messages_after(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        after: &MessageTs,
        limit: usize,
    ) -> Result<Vec<Message>, StoreError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let tx = self.tx(&["messages"], false)?;
        let r = async {
            let store = tx.store("messages")?;
            let range = js::from(ws, [js::s(&c.0)], &msg_key(ws, &c.0, after), true)?;
            self.window(
                &store,
                &range,
                IdbCursorDirection::Next,
                limit,
                js::IX_SHOWN,
            )?
            .await
        }
        .await;
        end(tx, r).await
    }

    #[cfg(feature = "test-support")]
    async fn latest_ts(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
    ) -> Result<Option<MessageTs>, StoreError> {
        let tx = self.tx(&["messages"], false)?;
        let r = async {
            let store = tx.store("messages")?;
            let range = js::prefix(ws, [js::s(&c.0)])?;
            let s = scan(
                store.open_key_cursor_with_range_and_direction(
                    range.as_ref(),
                    IdbCursorDirection::Prev,
                ),
                1,
                |c| Ok(Visit::Item(c.key().map_err(err)?)),
            )?
            .await?;
            Ok(s.first().and_then(key_ts))
        }
        .await;
        end(tx, r).await
    }

    async fn thread(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        root: &MessageTs,
        limit: usize,
    ) -> Result<Vec<Message>, StoreError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let tx = self.tx(&["messages"], false)?;
        let r = async {
            let store = tx.store("messages")?;
            let ix = store.index(js::IX_THREAD).map_err(err)?;
            let range = range_val(&js::prefix(ws, [js::s(&c.0), js::s(&ts_text(root))])?);
            let replies = request(ix.get_all_with_key_and_limit(&range, lim(limit)))?;
            let head = request(store.get(&msg_key(ws, &c.0, root)))?;
            let (replies, head) = futures::future::try_join(replies, head).await?;
            let mut all = self.decode_messages(items(replies))?;
            if !undefined(&head) {
                let head = messages::decode(&head, &self.codec)?;
                if !all.iter().any(|m| m.id.ts == head.id.ts) {
                    all.push(head);
                }
            }
            all.sort_by(|a, b| {
                ts_key(&a.id.ts)
                    .total_cmp(&ts_key(&b.id.ts))
                    .then_with(|| ts_text(&a.id.ts).cmp(&ts_text(&b.id.ts)))
            });
            all.truncate(limit);
            Ok(all)
        }
        .await;
        end(tx, r).await
    }

    async fn latest_all(
        &self,
        ws: &WorkspaceKey,
    ) -> Result<HashMap<ConversationId, MessageTs>, StoreError> {
        let tx = self.tx(&["conversations", "messages"], false)?;
        let r = async {
            let convs = tx.store("conversations")?;
            let msgs = tx.store("messages")?;
            let range = range_val(&js::prefix(ws, [])?);
            let keys = items(
                request(convs.get_all_keys_with_key_and_limit(&range, lim(LIST_MAX)))?.await?,
            );
            let ids: Vec<String> = keys
                .iter()
                .filter_map(|k| k.dyn_ref::<Array>()?.get(2).as_string())
                .collect();
            let mut latest = HashMap::new();
            // A bounded number of cursors at a time, each ending after one row.
            for chunk in ids.chunks(LATEST_WALKS) {
                let walks = chunk
                    .iter()
                    .map(|id| {
                        let range = js::prefix(ws, [js::s(id)])?;
                        self.nearest(&msgs, &range, IdbCursorDirection::Prev)
                    })
                    .collect::<Result<Vec<_>, StoreError>>()?;
                for (id, k) in chunk.iter().zip(try_join_all(walks).await?) {
                    if let Some(ts) = k.first().and_then(key_ts) {
                        latest.insert(ConversationId(Arc::from(id.as_str())), ts);
                    }
                }
            }
            Ok(latest)
        }
        .await;
        end(tx, r).await
    }

    async fn gaps(&self, ws: &WorkspaceKey, c: &ConversationId) -> Result<Vec<Gap>, StoreError> {
        let tx = self.tx(&["gaps"], false)?;
        let r = async {
            let store = tx.store("gaps")?;
            let row = get_one(&store, &gaps_key(ws, &c.0)).await?;
            let mut v = row.map(|r| decode_gaps(&r, c)).unwrap_or_default();
            v.sort_by(|a, b| a.after.cmp(&b.after));
            Ok(v)
        }
        .await;
        end(tx, r).await
    }

    async fn messages_by_ids(
        &self,
        ws: &WorkspaceKey,
        ids: Vec<MessageId>,
    ) -> Result<Vec<Message>, StoreError> {
        let tx = self.tx(&["messages"], false)?;
        let r = async {
            let store = tx.store("messages")?;
            let gets = ids
                .iter()
                .map(|i| request(store.get(&msg_key(ws, &i.conversation.0, &i.ts))))
                .collect::<Result<Vec<Req>, StoreError>>()?;
            let rows = try_join_all(gets).await?;
            rows.iter()
                .filter(|r| !undefined(r))
                .map(|r| messages::decode(r, &self.codec))
                .collect()
        }
        .await;
        end(tx, r).await
    }

    async fn conversation_files(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        before: Option<MessageTs>,
        limit: usize,
    ) -> Result<domain::Page<domain::FileHit>, StoreError> {
        let limit = limit.clamp(1, store::FILES_PAGE_MAX);
        let tx = self.tx(&["messages"], false)?;
        let r = async {
            let store = tx.store("messages")?;
            let range = match &before {
                Some(b) => js::up_to(ws, [js::s(&c.0)], &msg_key(ws, &c.0, b), true)?,
                None => js::prefix(ws, [js::s(&c.0)])?,
            };
            let found = self
                .window(
                    &store,
                    &range,
                    IdbCursorDirection::Prev,
                    limit,
                    js::IX_FILES,
                )?
                .await?;
            Ok(store::files_page(found, limit))
        }
        .await;
        end(tx, r).await
    }

    /// Messages in time order (newest first unless `oldest`), at most
    /// [`SEARCH_SCAN_MAX`] rows looked at per walk, and a prefix walk also
    /// counts the entries of a row already seen against the same budget (so
    /// it visits at most about twice that many entries). A cut token walk is
    /// followed by one plain scan with its own budget, so a search visits at
    /// most about three times the budget in all, each kept when `keep` returns a
    /// score. Rows past the scan budget are not returned: with several
    /// conversation filters the walks share the budget, so the result is cut
    /// at the earliest point a walk stopped at, and what is returned is a
    /// prefix of the full answer in the requested order. Without a conversation filter the walk is the workspace-wide
    /// `recent` index; with one, a range of each conversation's own rows (so a
    /// quiet conversation is searched to the end of its history, not through
    /// everyone else's newer messages).
    ///
    /// By time (`top` is `None`) it returns the first `cap` kept rows in time
    /// order. By relevance (`top` is `Some(k)`) it keeps only the `k` best
    /// while it scans, so memory holds `k` messages, not every match.
    async fn scan_messages(
        &self,
        ws: &WorkspaceKey,
        q: &SearchQuery,
        oldest: bool,
        caps: (usize, Option<usize>),
        token: Option<(String, bool)>,
        keep: impl FnMut(&Message) -> Option<f64> + 'static,
    ) -> Result<Vec<(Message, f64)>, StoreError> {
        let tx = self.tx(&["messages"], false)?;
        let r = async {
            let store = tx.store("messages")?;
            let keep: Keep = Rc::new(RefCell::new(keep));
            let first = token.clone();
            let (out, cut) = self
                .walk_messages(&store, ws, q, oldest, caps, token, keep.clone())
                .await?;
            // A token walk cut by the budget can be thinner than the old
            // plain scan (a prefix walk reads tokens, not time; a conversation
            // filter hides rows among the token's; an exact token can be
            // common). Rerun once as the plain bounded scan, in the same
            // transaction, so the answer is never worse than the scan's. So a
            // search looks at most twice the budget: one attempt per walk,
            // and at most one fallback.
            let Some(t) = first.filter(|_| cut) else {
                return Ok(out);
            };
            let (plain, _) = self
                .walk_messages(&store, ws, q, oldest, caps, None, keep)
                .await?;
            // An exact walk without a conversation filter returns a true
            // prefix of the answer, and so does the scan: both are prefixes in
            // the same order, so their union is the longer one (rows only the
            // token walk can reach, such as old unindexed ones, or rows the
            // scan spent its budget before). By relevance the union is
            // returned and the caller ranks it. A prefix walk or a filtered
            // one is not in time order: the scan answers.
            if t.1 || !q.conversations.is_empty() {
                return Ok(plain);
            }
            let key = |m: &Message| format!("{}\0{}", m.id.conversation.0, m.id.ts.0);
            if caps.1.is_some() {
                let have: HashSet<String> = out.iter().map(|(m, _)| key(m)).collect();
                let mut all = out;
                all.extend(plain.into_iter().filter(|(m, _)| !have.contains(&key(m))));
                Ok(all)
            } else if out.len() > plain.len() {
                Ok(out)
            } else {
                Ok(plain)
            }
        }
        .await;
        end(tx, r).await
    }

    /// One attempt of [`scan_messages`](Self::scan_messages); the flag says a
    /// walk stopped on the budget.
    #[allow(clippy::too_many_arguments)]
    async fn walk_messages(
        &self,
        store: &IdbObjectStore,
        ws: &WorkspaceKey,
        q: &SearchQuery,
        oldest: bool,
        (cap, top): (usize, Option<usize>),
        token: Option<(String, bool)>,
        keep: Keep,
    ) -> Result<(Vec<(Message, f64)>, bool), StoreError> {
        let lo_n = q.after.map(|d| {
            store::day_start_secs(d)
                .saturating_add(86_400)
                .saturating_mul(1_000_000) as f64
        });
        let hi_n = q
            .before
            .map(|d| store::day_start_secs(d).saturating_mul(1_000_000) as f64);
        // The rows of one prefix of the key within the day bounds.
        let bounded = |prefix: Vec<JsValue>| -> Result<IdbKeyRange, StoreError> {
            let lo = js::key(ws, prefix.iter().cloned().chain(lo_n.map(js::n)));
            let (hi, hi_open) = match hi_n {
                Some(v) => (js::key(ws, prefix.iter().cloned().chain([js::n(v)])), true),
                None => (
                    js::key(
                        ws,
                        prefix.iter().cloned().chain([JsValue::from(Array::new())]),
                    ),
                    false,
                ),
            };
            IdbKeyRange::bound_with_lower_open_and_upper_open(&lo, &hi, false, hi_open).map_err(err)
        };
        let dir = if oldest {
            IdbCursorDirection::Next
        } else {
            IdbCursorDirection::Prev
        };
        let convs: BTreeSet<&str> = q.conversations.iter().map(|c| &*c.0).collect();
        // A token walk reads the rows indexed under the query's token (a
        // prefix walk reads several tokens, so it is not in time order and is
        // sorted at the end), then the rows the index does not cover, in time
        // order. The index only narrows: `keep` still decides.
        let prefix_walk = token.as_ref().is_some_and(|t| t.1);
        // (index, range, position of the timestamp in the index key).
        let ranges: Vec<(&str, IdbKeyRange, u32)> = match &token {
            Some((tok, false)) => vec![
                (js::IX_TOKENS, bounded(vec![js::s(tok)])?, 4),
                (js::IX_UNINDEXED, bounded(Vec::new())?, 3),
            ],
            Some((tok, true)) => {
                let lo = js::key(ws, [js::s(tok)]);
                let hi = js::key(
                    ws,
                    [
                        js::s(&format!("{tok}{}", '\u{ffff}')),
                        JsValue::from(Array::new()),
                    ],
                );
                vec![
                    (js::IX_TOKENS, IdbKeyRange::bound(&lo, &hi).map_err(err)?, 4),
                    (js::IX_UNINDEXED, bounded(Vec::new())?, 3),
                ]
            }
            None if convs.is_empty() => vec![(js::IX_RECENT, bounded(Vec::new())?, 3)],
            None => convs
                .iter()
                .map(|c| Ok(("", bounded(vec![js::s(c)])?, 4)))
                .collect::<Result<Vec<_>, StoreError>>()?,
        };
        let many = ranges.len() > 1;
        let seen: Rc<RefCell<HashSet<String>>> = Rc::default();
        // Rows kept in a bounded buffer instead of returned by the walk: a
        // relevance search, and a prefix walk (not in time order). Memory
        // follows the result size either way.
        let bounded_k = top.or(prefix_walk.then_some(cap));
        {
            let looked = Rc::new(Cell::new(0usize));
            let budget = self.search_scan_max.get();
            // The walks that stopped on the budget: the most restrictive row
            // (in the requested order) one of them stopped at without having
            // looked at it. Nothing past it is certain to be complete.
            let frontier: Rc<RefCell<Option<MessageTs>>> = Rc::default();
            let best: Rc<RefCell<Vec<(Message, f64)>>> = Rc::default();
            let cut = Rc::new(Cell::new(false));
            let dups = Rc::new(Cell::new(0usize));
            let walks = ranges
                .iter()
                .map(|(index, range, ts_at)| {
                    let open = if index.is_empty() {
                        store.open_cursor_with_range_and_direction(range.as_ref(), dir)
                    } else {
                        store
                            .index(index)
                            .map_err(err)?
                            .open_cursor_with_range_and_direction(range.as_ref(), dir)
                    };
                    let (codec, keep, looked, best, frontier, seen, cut, dups) = (
                        self.codec.clone(),
                        keep.clone(),
                        looked.clone(),
                        best.clone(),
                        frontier.clone(),
                        seen.clone(),
                        cut.clone(),
                        dups.clone(),
                    );
                    let ts_at = *ts_at;
                    scan(open, cap, move |c| {
                        if looked.get() >= budget || dups.get() >= budget {
                            cut.set(true);
                            if many && !prefix_walk {
                                let at =
                                    c.key().ok().and_then(|k| key_ts_at(&k, ts_at)).ok_or_else(
                                        || {
                                            StoreError::Other(
                                                "indexeddb: search cursor key".to_string(),
                                            )
                                        },
                                    )?;
                                let mut f = frontier.borrow_mut();
                                // Newest first: the walk that got least far is
                                // the one at the highest time; oldest first, the
                                // lowest.
                                let further = f.as_ref().is_none_or(|cur| {
                                    let o = ts_order(&at, cur);
                                    if oldest { o.is_lt() } else { o.is_gt() }
                                });
                                if further {
                                    *f = Some(at);
                                }
                            }
                            return Ok(Visit::Stop);
                        }
                        // One row is under every token that starts with the
                        // prefix: it is decoded and counted once (a repeat
                        // has its own bounded count).
                        if prefix_walk {
                            let pk = c.primary_key().map_err(err)?;
                            let id = js_sys::JSON::stringify(&pk)
                                .ok()
                                .and_then(|s| s.as_string())
                                .unwrap_or_default();
                            if !seen.borrow_mut().insert(id) {
                                dups.set(dups.get() + 1);
                                return Ok(Visit::Skip);
                            }
                        }
                        looked.set(looked.get() + 1);
                        let v = c
                            .unchecked_ref::<web_sys::IdbCursorWithValue>()
                            .value()
                            .map_err(err)?;
                        let m = messages::decode(&v, &codec)?;
                        // The token ranges do not carry the day bounds of a
                        // prefix walk (several tokens), so every row is checked.
                        let at = ts_key(&m.id.ts);
                        if lo_n.is_some_and(|l| at < l) || hi_n.is_some_and(|h| at >= h) {
                            return Ok(Visit::Skip);
                        }
                        let Some(score) = (*keep.borrow_mut())(&m) else {
                            return Ok(Visit::Skip);
                        };
                        let Some(k) = bounded_k else {
                            return Ok(Visit::Item((m, score)));
                        };
                        let mut best = best.borrow_mut();
                        best.push((m, score));
                        // Prune in batches: sorting on every match would cost
                        // more than holding twice `k` rows.
                        if best.len() >= k.saturating_mul(2).max(16) {
                            best.sort_by(|a, b| by_kept(top, oldest, a, b));
                            best.truncate(k);
                        }
                        Ok(Visit::Skip)
                    })
                })
                .collect::<Result<Vec<_>, StoreError>>()?;
            let found = try_join_all(walks).await?;
            let mut out: Vec<(Message, f64)> = if bounded_k.is_some() {
                std::mem::take(&mut *best.borrow_mut())
            } else {
                found.into_iter().flatten().collect()
            };
            if top.is_none() && (many || prefix_walk) {
                out.sort_by(|a, b| {
                    let o = by_newest(&a.0, &b.0);
                    if oldest { o.reverse() } else { o }
                });
                // A walk that ran out of budget saw only part of its range, and
                // the walks share the budget: keep what lies before the
                // earliest point one of them stopped at (a true prefix).
                if let Some(at) = frontier.borrow().as_ref() {
                    out.retain(|(m, _)| {
                        let o = ts_order(&m.id.ts, at);
                        if oldest { o.is_lt() } else { o.is_gt() }
                    });
                }
                out.truncate(cap);
            }
            Ok((out, cut.get()))
        }
    }

    async fn search_filtered(
        &self,
        ws: &WorkspaceKey,
        q: SearchQuery,
        limit: usize,
    ) -> Result<Vec<(Message, f64, Option<Arc<str>>)>, StoreError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let matcher = Matcher::new(&q.text);
        let convs: HashSet<ConversationId> = q.conversations.iter().cloned().collect();
        let authors: HashSet<domain::UserId> = q.authors.iter().cloned().collect();
        let (file, reaction) = (
            q.has.contains(&domain::Has::File),
            q.has.contains(&domain::Has::Reaction),
        );
        let matcher = Rc::new(matcher);
        let exclusions = crate::search::Exclusions::new(&q.text);
        let excluded: HashSet<domain::UserId> = q.exclude_authors.iter().cloned().collect();
        let is_thread = q.is_thread;
        let keep = {
            let matcher = matcher.clone();
            move |m: &Message| {
                if !convs.is_empty() && !convs.contains(&m.id.conversation) {
                    return None;
                }
                if !authors.is_empty() && !m.author.as_ref().is_some_and(|a| authors.contains(a)) {
                    return None;
                }
                if m.author.as_ref().is_some_and(|a| excluded.contains(a)) {
                    return None;
                }
                if is_thread && m.thread_root.is_none() && m.reply_count == 0 {
                    return None;
                }
                if exclusions.hits(&m.plain) {
                    return None;
                }
                if file && m.files.is_empty() {
                    return None;
                }
                if reaction && m.reactions.is_empty() {
                    return None;
                }
                match &*matcher {
                    Some(mt) => mt.score(&m.plain),
                    None => Some(0.0),
                }
            }
        };
        let oldest = q.sort == SearchSort::Oldest;
        // In time order the first `limit` kept rows are the answer; by relevance
        // the best `limit` of the bounded scan are.
        let relevant = matcher.is_some() && q.sort == SearchSort::Relevant;
        let (cap, top) = if relevant {
            (usize::MAX, Some(limit))
        } else {
            (limit, None)
        };
        let token = matcher.as_ref().as_ref().map(|mt| mt.index_token());
        let mut hits = self
            .scan_messages(ws, &q, oldest, (cap, top), token, keep)
            .await?;
        // By relevance, best first, newest first on ties.
        if relevant {
            hits.sort_by(by_relevance);
        }
        hits.truncate(limit);
        Ok(hits
            .into_iter()
            .map(|(m, score)| {
                let snippet = matcher.as_ref().as_ref().map(|mt| mt.snippet(&m.plain));
                (m, score, snippet)
            })
            .collect())
    }
}

/// Ascending time order of two timestamps, as [`by_newest`] reversed.
fn ts_order(a: &MessageTs, b: &MessageTs) -> std::cmp::Ordering {
    ts_key(a)
        .total_cmp(&ts_key(b))
        .then_with(|| ts_text(a).cmp(&ts_text(b)))
}

/// Newest first; equal times by the text of the timestamp then the
/// conversation, the order of the `recent` index read backwards.
fn by_newest(a: &Message, b: &Message) -> std::cmp::Ordering {
    ts_key(&b.id.ts)
        .total_cmp(&ts_key(&a.id.ts))
        .then_with(|| ts_text(&b.id.ts).cmp(&ts_text(&a.id.ts)))
        .then_with(|| b.id.conversation.0.cmp(&a.id.conversation.0))
}

/// The order a bounded buffer keeps its rows in: relevance for a relevance
/// search, else time in the requested direction.
fn by_kept(
    top: Option<usize>,
    oldest: bool,
    a: &(Message, f64),
    b: &(Message, f64),
) -> std::cmp::Ordering {
    if top.is_some() {
        by_relevance(a, b)
    } else if oldest {
        by_newest(&a.0, &b.0).reverse()
    } else {
        by_newest(&a.0, &b.0)
    }
}

/// Best score first, newest first on ties.
fn by_relevance(a: &(Message, f64), b: &(Message, f64)) -> std::cmp::Ordering {
    b.1.total_cmp(&a.1).then_with(|| by_newest(&a.0, &b.0))
}

// ------------------------------------------------------------------ writes

impl Inner {
    /// Stores `ms` in `conv`. A message without a client id keeps the one
    /// already stored, or the one an earlier message of the same batch and
    /// timestamp carried (an echo of a send must not lose it, whatever the
    /// order of the echo and the server copy in a page). Messages of one
    /// timestamp merge in order, the last one's fields winning, as row by row
    /// upserts would. The reads are issued together first; every row is encoded
    /// before the first write, so a message that cannot be stored writes
    /// nothing.
    async fn put_messages(
        &self,
        store: &IdbObjectStore,
        ws: &WorkspaceKey,
        conv: &ConversationId,
        ms: &[Message],
    ) -> Result<(), StoreError> {
        let gets = ms
            .iter()
            .map(|m| {
                m.client_msg_id
                    .is_none()
                    .then(|| request(store.get(&msg_key(ws, &conv.0, &m.id.ts))))
                    .transpose()
            })
            .collect::<Result<Vec<Option<Req>>, StoreError>>()?;
        let stored = try_join_all(gets.into_iter().map(|g| async move {
            match g {
                Some(g) => g.await,
                None => Ok(JsValue::UNDEFINED),
            }
        }))
        .await?;
        // A message is put in the token index when it is within the window of
        // the newest message of the workspace (this batch included).
        let newest = ms
            .iter()
            .map(|m| ts_key(&m.id.ts))
            .fold(self.newest_key(store, ws).await?, f64::max)
            // A timestamp far in the future must not push every later row
            // out of the window.
            .min(js_sys::Date::now() * 1000.0 + messages::FUTURE_MARGIN);
        let mut rows: Vec<JsValue> = Vec::with_capacity(ms.len());
        let mut at: HashMap<String, usize> = HashMap::new();
        let mut carried: HashMap<String, String> = HashMap::new();
        for (m, old) in ms.iter().zip(stored) {
            let ts = ts_text(&m.id.ts);
            let indexed = ts_key(&m.id.ts) + messages::INDEX_WINDOW >= newest;
            let row = messages::encode(ws, &self.codec, conv, m, indexed)?;
            if let Some(cm) = &m.client_msg_id {
                carried.insert(ts.clone(), cm.0.to_string());
            } else if let Some(cm) = carried.get(&ts) {
                set(&row, "cm", &js::s(cm));
            } else if let Some(cm) = Some(&old)
                .filter(|o| !undefined(o))
                .and_then(|o| Read(o).opt_str("cm"))
            {
                set(&row, "cm", &js::s(&cm));
                carried.insert(ts.clone(), cm);
            }
            match at.get(&ts) {
                Some(&i) => rows[i] = row,
                None => {
                    at.insert(ts, rows.len());
                    rows.push(row);
                }
            }
        }
        for row in &rows {
            #[cfg(feature = "test-support")]
            if let Some(n) = self.fail_after_puts.get() {
                if n == 0 {
                    self.fail_after_puts.set(None);
                    return Err(StoreError::Other("injected failure".to_string()));
                }
                self.fail_after_puts.set(Some(n - 1));
            }
            put(store, row)?;
        }
        Ok(())
    }

    /// The `ts_key` of the newest message of the workspace (0 when none), one
    /// key of the `recent` index read backwards.
    async fn newest_key(
        &self,
        store: &IdbObjectStore,
        ws: &WorkspaceKey,
    ) -> Result<f64, StoreError> {
        let range = js::prefix(ws, Vec::new())?;
        let open = store
            .index(js::IX_RECENT)
            .map_err(err)?
            .open_key_cursor_with_range_and_direction(range.as_ref(), IdbCursorDirection::Prev);
        let keys = scan(open, 1, |c| Ok(Visit::Item(c.key().map_err(err)?)))?.await?;
        Ok(keys
            .first()
            .and_then(|k| k.dyn_ref::<Array>())
            .and_then(|a| a.get(2).as_f64())
            .unwrap_or(0.0))
    }

    /// Reads a row, lets `f` change it, writes it back. A missing row is left alone.
    async fn update(
        &self,
        store: &IdbObjectStore,
        key: &JsValue,
        f: impl FnOnce(&JsValue) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        if let Some(row) = get_one(store, key).await? {
            f(&row)?;
            put(store, &row)?;
        }
        Ok(())
    }

    async fn apply(&self, ws: &WorkspaceKey, op: PersistOp) -> Result<(), StoreError> {
        // What deleting a conversation touches (and only that).
        const CONVERSATION: &[&str] = &["conversations", "messages", "gaps", "drafts", "local"];
        // The stores this op touches, so concurrent ops on others do not wait.
        let stores: &[&str] = match &op {
            PersistOp::Conversations(_) | PersistOp::ReadMarker { .. } => &["conversations"],
            PersistOp::Members(_) => &["members"],
            PersistOp::Messages { .. }
            | PersistOp::EditMessage { .. }
            | PersistOp::DeleteMessage(_)
            | PersistOp::ReplaceMessage(_)
            | PersistOp::Reactions { .. }
            | PersistOp::ThreadSummary { .. }
            | PersistOp::FileDeleted(_) => &["messages"],
            PersistOp::Page { .. } => &["messages", "gaps"],
            PersistOp::AddGap(_) | PersistOp::CloseGap(_) => &["gaps"],
            // Retention is not part of the browser store (see the design note).
            PersistOp::Opened { .. } => return Ok(()),
            PersistOp::LocalSchedulePut(_) | PersistOp::LocalScheduleRemove(_) => &["schedules"],
            PersistOp::LocalNotifyPrefsPut { .. }
            | PersistOp::LocalNotifyExtrasPut { .. }
            | PersistOp::LocalStarredPut { .. }
            | PersistOp::LocalPreviewsCollapsedPut { .. } => &["local"],
            PersistOp::LocalReminderPut(_) | PersistOp::LocalReminderRemove(_) => &["reminders"],
            PersistOp::UserGroups(_)
            | PersistOp::UserGroupUpsert(_)
            | PersistOp::UserGroupRemove(_) => &["user_groups"],
            PersistOp::DeleteConversation(_) => CONVERSATION,
        };
        let tx = self.tx(stores, true)?;
        let r = self.apply_in(&tx, ws, op).await;
        end(tx, r).await
    }

    async fn apply_in(&self, tx: &Tx, ws: &WorkspaceKey, op: PersistOp) -> Result<(), StoreError> {
        match op {
            PersistOp::Conversations(cs) => {
                let store = tx.store("conversations")?;
                for c in &cs {
                    put(&store, &rows::encode_conversation(ws, &self.codec, c))?;
                }
            }
            PersistOp::Members(ms) => {
                let store = tx.store("members")?;
                for m in &ms {
                    put(&store, &rows::encode_member(ws, &self.codec, m))?;
                }
            }
            PersistOp::Messages {
                conversation,
                messages,
            } => {
                let store = tx.store("messages")?;
                self.put_messages(&store, ws, &conversation, &messages)
                    .await?;
            }
            PersistOp::ReplaceMessage(m) => {
                let store = tx.store("messages")?;
                let conv = m.id.conversation.clone();
                self.put_messages(&store, ws, &conv, std::slice::from_ref(&m))
                    .await?;
            }
            PersistOp::EditMessage {
                id,
                text,
                plain,
                edited,
            } => {
                let store = tx.store("messages")?;
                let key = msg_key(ws, &id.conversation.0, &id.ts).into();
                self.update(&store, &key, |row| {
                    set(row, "tx", &js::s(&text));
                    set(row, "pl", &js::s(&plain));
                    set(row, "ed", &js::s(&ts_text(&edited)));
                    // A row outside the index window stays out of it.
                    let covered = Read(row).array(js::F_UNINDEXED).is_none();
                    let tokens = covered
                        .then(|| crate::search::index_tokens(&plain))
                        .flatten();
                    messages::set_index(row, ws, tokens)
                })
                .await?;
            }
            PersistOp::DeleteMessage(id) => {
                del(
                    &tx.store("messages")?,
                    &msg_key(ws, &id.conversation.0, &id.ts).into(),
                )?;
            }
            PersistOp::Reactions { id, reactions } => {
                let store = tx.store("messages")?;
                let key = msg_key(ws, &id.conversation.0, &id.ts).into();
                let blob = store::rows::encode_reactions(&reactions)?;
                self.update(&store, &key, |row| {
                    set_bytes(row, "re", blob);
                    Ok(())
                })
                .await?;
            }
            PersistOp::ThreadSummary {
                root,
                reply_count,
                latest_reply,
                reply_users,
            } => {
                let store = tx.store("messages")?;
                let key = msg_key(ws, &root.conversation.0, &root.ts).into();
                let users = store::rows::encode_users(&reply_users)?;
                self.update(&store, &key, |row| {
                    set(row, "rc", &js::i(i64::from(reply_count)));
                    set_opt_str(row, "lr", latest_reply.as_ref().map(ts_text).as_deref());
                    set_bytes(row, "ru", users);
                    Ok(())
                })
                .await?;
            }
            PersistOp::ReadMarker { conversation, ts } => {
                let store = tx.store("conversations")?;
                let key = level_key(ws, &conversation);
                self.update(&store, &key, |row| {
                    // The stored counts are the last snapshot's: a marker that
                    // reaches the stored `latest` leaves nothing unread.
                    let latest = Read(row).opt_str("la").map(mts);
                    set(row, "lr", &js::s(&ts_text(&ts)));
                    if !latest.is_some_and(|l| l > ts) {
                        set(row, "un", &js::i(0));
                        set(row, "mn", &js::i(0));
                    }
                    Ok(())
                })
                .await?;
            }
            PersistOp::Page {
                conversation,
                messages,
                more_before,
                above,
            } => {
                self.apply_page(tx, ws, conversation, messages, more_before, above)
                    .await?
            }
            PersistOp::AddGap(g) => {
                let store = tx.store("gaps")?;
                let mut gaps = self.stored_gaps(&store, ws, &g.conversation).await?;
                if !gaps.contains(&g) {
                    gaps.push(g.clone());
                    self.save_gaps(&store, ws, &g.conversation, &gaps)?;
                }
            }
            PersistOp::CloseGap(g) => {
                let store = tx.store("gaps")?;
                let stored = self.stored_gaps(&store, ws, &g.conversation).await?;
                let gaps: Vec<Gap> = stored.into_iter().flat_map(|s| s.subtract(&g)).collect();
                self.save_gaps(&store, ws, &g.conversation, &gaps)?;
            }
            PersistOp::Opened { .. } => {}
            PersistOp::DeleteConversation(conv) => {
                let c = &conv.0;
                del(
                    &tx.store("messages")?,
                    &range_val(&js::prefix(ws, [js::s(c)])?),
                )?;
                del(
                    &tx.store("drafts")?,
                    &range_val(&js::prefix(ws, [js::s(c)])?),
                )?;
                del(&tx.store("gaps")?, &gaps_key(ws, c))?;
                del(&tx.store("conversations")?, &level_key(ws, &conv))?;
                let local = tx.store("local")?;
                for kind in [
                    rows::LOCAL_PREFS,
                    rows::LOCAL_EXTRAS,
                    rows::LOCAL_STARRED,
                    rows::LOCAL_PREVIEWS_COLLAPSED,
                ] {
                    del(&local, &rows::local_key(ws, kind, c).into())?;
                }
            }
            PersistOp::FileDeleted(file) => {
                let store = tx.store("messages")?;
                let ix = store.index(js::IX_FILE_ID).map_err(err)?;
                let key: JsValue = js::key(ws, [js::s(&file.0)]).into();
                let range = IdbKeyRange::only(&key).map_err(err)?;
                // A cursor, one row in memory at a time, however many messages
                // carry the file; each row is rewritten from the visit.
                let (codec, rows_store, file) = (self.codec.clone(), store.clone(), file.clone());
                scan::<()>(
                    ix.open_cursor_with_range(range.as_ref()),
                    usize::MAX,
                    move |c| {
                        let row = c
                            .unchecked_ref::<web_sys::IdbCursorWithValue>()
                            .value()
                            .map_err(err)?;
                        let mut files = store::rows::decode_files(Read(&row).bytes("fi"), &codec)?;
                        if domain::tombstone_file(&mut files, &file) {
                            set_bytes(&row, "fi", store::rows::encode_files(&files, &codec)?);
                            put(&rows_store, &row)?;
                        }
                        Ok(Visit::Skip)
                    },
                )?
                .await?;
            }
            PersistOp::LocalSchedulePut(l) => {
                put(&tx.store("schedules")?, &rows::encode_schedule(ws, &l)?)?;
            }
            PersistOp::LocalScheduleRemove(id) => {
                del(
                    &tx.store("schedules")?,
                    &rows::schedule_key(ws, &id.0).into(),
                )?;
            }
            PersistOp::LocalNotifyPrefsPut {
                conversation,
                prefs,
            } => {
                let store = tx.store("local")?;
                if prefs == ConversationPrefs::default() {
                    del(
                        &store,
                        &rows::local_key(ws, rows::LOCAL_PREFS, &conversation.0).into(),
                    )?;
                } else {
                    put(&store, &rows::encode_prefs(ws, &conversation, prefs))?;
                }
            }
            PersistOp::LocalNotifyExtrasPut {
                conversation,
                extras,
            } => {
                let store = tx.store("local")?;
                if extras == NotifyExtras::default() {
                    del(
                        &store,
                        &rows::local_key(ws, rows::LOCAL_EXTRAS, &conversation.0).into(),
                    )?;
                } else {
                    put(&store, &rows::encode_extras(ws, &conversation, extras))?;
                }
            }
            PersistOp::LocalStarredPut {
                conversation,
                starred,
            } => {
                let store = tx.store("local")?;
                if starred {
                    put(
                        &store,
                        &rows::local_row(ws, rows::LOCAL_STARRED, &conversation.0).value(),
                    )?;
                } else {
                    del(
                        &store,
                        &rows::local_key(ws, rows::LOCAL_STARRED, &conversation.0).into(),
                    )?;
                }
            }
            PersistOp::LocalPreviewsCollapsedPut {
                conversation,
                collapsed,
            } => {
                let store = tx.store("local")?;
                if collapsed {
                    put(
                        &store,
                        &rows::local_row(ws, rows::LOCAL_PREVIEWS_COLLAPSED, &conversation.0)
                            .value(),
                    )?;
                } else {
                    del(
                        &store,
                        &rows::local_key(ws, rows::LOCAL_PREVIEWS_COLLAPSED, &conversation.0)
                            .into(),
                    )?;
                }
            }
            PersistOp::LocalReminderPut(r) => {
                put(&tx.store("reminders")?, &rows::encode_reminder(ws, &r))?;
            }
            PersistOp::LocalReminderRemove(id) => {
                del(
                    &tx.store("reminders")?,
                    &rows::reminder_key(ws, &id.0).into(),
                )?;
            }
            PersistOp::UserGroups(all) => {
                let store = tx.store("user_groups")?;
                del(&store, &range_val(&js::prefix(ws, [])?))?;
                for g in all.iter().take(domain::MAX_USER_GROUPS) {
                    put(&store, &rows::encode_user_group(ws, g))?;
                }
            }
            PersistOp::UserGroupUpsert(g) => {
                let store = tx.store("user_groups")?;
                // The key holds the handle, which an update may change: drop
                // the group's old row first.
                let kept = self.drop_user_group(&store, ws, &g.id).await?;
                if kept < domain::MAX_USER_GROUPS {
                    put(&store, &rows::encode_user_group(ws, &g))?;
                }
            }
            PersistOp::UserGroupRemove(id) => {
                let store = tx.store("user_groups")?;
                self.drop_user_group(&store, ws, &id).await?;
            }
        }
        Ok(())
    }

    /// Deletes the row of group `id`; the number of other groups held.
    async fn drop_user_group(
        &self,
        store: &IdbObjectStore,
        ws: &WorkspaceKey,
        id: &str,
    ) -> Result<usize, StoreError> {
        let mut others = 0;
        for row in self
            .all(store, ws, vec![], Some(domain::MAX_USER_GROUPS + 1))
            .await?
        {
            if &*rows::decode_user_group(&row)?.id == id {
                let key = Reflect::get(&row, &js::s(js::F_KEY)).map_err(err)?;
                del(store, &key)?;
            } else {
                others += 1;
            }
        }
        Ok(others)
    }

    async fn stored_gaps(
        &self,
        store: &IdbObjectStore,
        ws: &WorkspaceKey,
        c: &ConversationId,
    ) -> Result<Vec<Gap>, StoreError> {
        Ok(get_one(store, &gaps_key(ws, &c.0))
            .await?
            .map(|r| decode_gaps(&r, c))
            .unwrap_or_default())
    }

    fn save_gaps(
        &self,
        store: &IdbObjectStore,
        ws: &WorkspaceKey,
        c: &ConversationId,
        gaps: &[Gap],
    ) -> Result<(), StoreError> {
        if gaps.is_empty() {
            del(store, &gaps_key(ws, &c.0))
        } else {
            put(store, &encode_gaps(ws, c, gaps))
        }
    }

    /// A page away from stored history: reads what is stored around it, stores
    /// it, and records the holes between (same plan as the SQLite store).
    async fn apply_page(
        &self,
        tx: &Tx,
        ws: &WorkspaceKey,
        conversation: ConversationId,
        ms: Vec<Message>,
        more_before: bool,
        above: domain::Above,
    ) -> Result<(), StoreError> {
        let msgs = tx.store("messages")?;
        let gaps_store = tx.store("gaps")?;
        let conv = &conversation.0;
        let plan = match domain::sync::page_span(&ms) {
            Some((oldest, newest)) => {
                // Read the neighbours before the page's own rows land: all four
                // reads and the gaps are issued together.
                let below = self.nearest(
                    &msgs,
                    &js::up_to(ws, [js::s(conv)], &msg_key(ws, conv, &oldest), true)?,
                    IdbCursorDirection::Prev,
                )?;
                let over = self.nearest(
                    &msgs,
                    &js::from(ws, [js::s(conv)], &msg_key(ws, conv, &newest), true)?,
                    IdbCursorDirection::Next,
                )?;
                let o_stored = request(msgs.get_key(&msg_key(ws, conv, &oldest)))?;
                let n_stored = request(msgs.get_key(&msg_key(ws, conv, &newest)))?;
                let (below, over, o_stored, n_stored) =
                    futures::future::try_join4(below, over, o_stored, n_stored).await?;
                let near = domain::sync::Neighbours {
                    below: below.first().and_then(key_ts).map(|t| t.normalized()),
                    above: over.first().and_then(key_ts).map(|t| t.normalized()),
                    oldest_stored: !undefined(&o_stored),
                    newest_stored: !undefined(&n_stored),
                };
                Some(domain::sync::page_gaps(
                    &conversation,
                    &oldest,
                    &newest,
                    more_before,
                    &above,
                    &near,
                ))
            }
            None => None,
        };
        // Every read of the operation comes before its first write.
        let plan = plan.filter(|p| p.close.is_some() || !p.add.is_empty());
        let stored = match &plan {
            Some(_) => Some(self.stored_gaps(&gaps_store, ws, &conversation).await?),
            None => None,
        };
        self.put_messages(&msgs, ws, &conversation, &ms).await?;
        if let (Some(plan), Some(stored)) = (plan, stored) {
            let mut gaps: Vec<Gap> = match &plan.close {
                Some(closed) => stored.iter().flat_map(|g| g.subtract(closed)).collect(),
                None => stored.clone(),
            };
            for g in plan.add {
                if !gaps.contains(&g) {
                    gaps.push(g);
                }
            }
            if gaps != stored {
                self.save_gaps(&gaps_store, ws, &conversation, &gaps)?;
            }
        }
        Ok(())
    }

    async fn local_names(&self, ws: &WorkspaceKey, kind: &str) -> Result<Vec<JsValue>, StoreError> {
        let tx = self.tx(&["local"], false)?;
        let r = self
            .all(&tx.store("local")?, ws, vec![js::s(kind)], None)
            .await;
        end(tx, r).await
    }

    async fn read_all<T>(
        &self,
        store: &str,
        ws: &WorkspaceKey,
        decode: impl Fn(&JsValue) -> Result<T, StoreError>,
    ) -> Result<Vec<T>, StoreError> {
        let tx = self.tx(&[store], false)?;
        let r = self.all(&tx.store(store)?, ws, vec![], None).await;
        end(tx, r).await?.iter().map(decode).collect()
    }

    async fn read_by_index<T>(
        &self,
        store: &str,
        index: &str,
        ws: &WorkspaceKey,
        limit: Option<usize>,
        decode: impl Fn(&JsValue) -> Result<T, StoreError>,
    ) -> Result<Vec<T>, StoreError> {
        let tx = self.tx(&[store], false)?;
        let r = self.all_by_index(&tx.store(store)?, index, ws, limit).await;
        end(tx, r).await?.iter().map(decode).collect()
    }

    async fn put_one(
        &self,
        store: &str,
        row: Result<JsValue, StoreError>,
    ) -> Result<(), StoreError> {
        let row = row?;
        let tx = self.tx(&[store], true)?;
        let r = put(&tx.store(store)?, &row);
        end(tx, r).await
    }

    async fn delete_one(&self, store: &str, key: JsValue) -> Result<(), StoreError> {
        let tx = self.tx(&[store], true)?;
        let r = del(&tx.store(store)?, &key);
        end(tx, r).await
    }

    async fn drafts_put(
        &self,
        ws: &WorkspaceKey,
        key: DraftKey,
        body: Option<ComposedText>,
        edited: i64,
    ) -> Result<(), StoreError> {
        match body.filter(|b| !b.text.trim().is_empty()) {
            Some(b) => {
                self.put_one("drafts", Ok(rows::encode_draft(ws, &key, &b, edited)))
                    .await
            }
            None => {
                self.delete_one("drafts", rows::draft_key(ws, &key).into())
                    .await
            }
        }
    }

    async fn emoji_used(
        &self,
        ws: &WorkspaceKey,
        e: EmojiRef,
        at_ms: i64,
    ) -> Result<(), StoreError> {
        let tx = self.tx(&["emoji"], true)?;
        let r = async {
            let store = tx.store("emoji")?;
            put(&store, &rows::encode_emoji(ws, &e, at_ms))?;
            // Keep the newest `RECENT_EMOJI_CAP`: the keys after them go.
            let ix = store.index(js::IX_USED).map_err(err)?;
            let range = range_val(&js::prefix(ws, [])?);
            // The store keeps `RECENT_EMOJI_CAP` rows between calls, so the new
            // row makes one more.
            let keys = items(
                request(
                    ix.get_all_keys_with_key_and_limit(&range, lim(store::RECENT_EMOJI_CAP + 1)),
                )?
                .await?,
            );
            for k in keys.iter().skip(store::RECENT_EMOJI_CAP) {
                del(&store, k)?;
            }
            Ok(())
        }
        .await;
        end(tx, r).await
    }

    async fn search_used(
        &self,
        ws: &WorkspaceKey,
        query: &str,
        at_ms: i64,
    ) -> Result<(), StoreError> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(());
        }
        let tx = self.tx(&["searches"], true)?;
        let r = async {
            let store = tx.store("searches")?;
            put(&store, &rows::encode_search(ws, query, at_ms))?;
            // Keep the newest `RECENT_SEARCH_CAP`: the keys after them go. The
            // store holds at most that many rows between calls, so the new
            // row makes one more.
            let ix = store.index(js::IX_USED).map_err(err)?;
            let range = range_val(&js::prefix(ws, [])?);
            let keys = items(
                request(
                    ix.get_all_keys_with_key_and_limit(&range, lim(store::RECENT_SEARCH_CAP + 1)),
                )?
                .await?,
            );
            for k in keys.iter().skip(store::RECENT_SEARCH_CAP) {
                del(&store, k)?;
            }
            Ok(())
        }
        .await;
        end(tx, r).await
    }

    async fn clear_recent_searches(&self, ws: &WorkspaceKey) -> Result<(), StoreError> {
        let tx = self.tx(&["searches"], true)?;
        let r = (|| {
            let range = range_val(&js::prefix(ws, [])?);
            del(&tx.store("searches")?, &range)
        })();
        end(tx, r).await
    }

    async fn drafts_synced_at(&self, ws: &WorkspaceKey) -> Result<Option<i64>, StoreError> {
        let tx = self.tx(&["local"], false)?;
        let r = get_one(
            &tx.store("local")?,
            &rows::local_key(ws, rows::LOCAL_DRAFTS_SYNCED, "").into(),
        )
        .await;
        end(tx, r)
            .await?
            .map(|row| Read(&row).int("at"))
            .transpose()
    }

    async fn drafts_synced_at_put(&self, ws: &WorkspaceKey, secs: i64) -> Result<(), StoreError> {
        let row = rows::local_row(ws, rows::LOCAL_DRAFTS_SYNCED, "")
            .int("at", secs)
            .value();
        self.put_one("local", Ok(row)).await
    }

    async fn last_open(&self, ws: &WorkspaceKey) -> Result<Option<ConversationId>, StoreError> {
        let tx = self.tx(&["local"], false)?;
        let r = get_one(
            &tx.store("local")?,
            &rows::local_key(ws, rows::LOCAL_LAST_OPEN, "").into(),
        )
        .await;
        Ok(end(tx, r)
            .await?
            .and_then(|row| Read(&row).opt_str("cv"))
            .map(|c| ConversationId(Arc::from(c))))
    }

    async fn last_open_put(
        &self,
        ws: &WorkspaceKey,
        conversation: Option<ConversationId>,
    ) -> Result<(), StoreError> {
        match conversation {
            Some(c) => {
                let row = rows::local_row(ws, rows::LOCAL_LAST_OPEN, "")
                    .str("cv", &c.0)
                    .value();
                self.put_one("local", Ok(row)).await
            }
            None => {
                let key = rows::local_key(ws, rows::LOCAL_LAST_OPEN, "").into();
                self.delete_one("local", key).await
            }
        }
    }

    async fn collapsed_put(
        &self,
        ws: &WorkspaceKey,
        section: String,
        collapsed: bool,
    ) -> Result<(), StoreError> {
        if collapsed {
            let row = rows::local_row(ws, rows::LOCAL_COLLAPSED, &section).value();
            self.put_one("local", Ok(row)).await
        } else {
            let key = rows::local_key(ws, rows::LOCAL_COLLAPSED, &section).into();
            self.delete_one("local", key).await
        }
    }

    /// Deletes the messages of `ws` older than `cutoff`: the keys come from
    /// the workspace-wide `recent` index (time order), so only the rows being
    /// deleted are read. At most `LIST_MAX` rows go in one call; a larger
    /// backlog goes at the next one.
    async fn prune_messages(
        &self,
        ws: &WorkspaceKey,
        cutoff: &MessageTs,
    ) -> Result<(), StoreError> {
        let tx = self.tx(&["messages"], true)?;
        let r = async {
            let store = tx.store("messages")?;
            // `[p, w, tk]` sorts before every `[p, w, tk, ..]`: a row at the
            // cutoff is outside the open range and stays.
            let upper = js::key(ws, [js::n(ts_key(cutoff))]);
            let range = js::up_to(ws, [], &upper, true)?;
            let open = store
                .index(js::IX_RECENT)
                .map_err(err)?
                .open_key_cursor_with_range_and_direction(range.as_ref(), IdbCursorDirection::Next);
            let keys = scan(open, LIST_MAX, |c| {
                Ok(Visit::Item(c.primary_key().map_err(err)?))
            })?
            .await?;
            for k in &keys {
                del(&store, k)?;
            }
            Ok(())
        }
        .await;
        end(tx, r).await
    }

    async fn wipe(&self, ws: &WorkspaceKey) -> Result<(), StoreError> {
        // Every store the database has, whichever schema step made it.
        let list = self.conn.db.object_store_names();
        let names: Vec<String> = (0..list.length()).filter_map(|i| list.item(i)).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let tx = self.tx(&refs, true)?;
        let r = (|| {
            let range = range_val(&js::prefix(ws, [])?);
            for n in &refs {
                del(&tx.store(n)?, &range)?;
            }
            Ok(())
        })();
        end(tx, r).await
    }
}

// ------------------------------------------------------------------- trait

fn names(rows: Vec<JsValue>) -> Vec<String> {
    rows.iter().filter_map(|r| Read(r).opt_str("nm")).collect()
}

impl Store for IdbStore {
    fn apply(&self, ws: &WorkspaceKey, op: PersistOp) -> BoxFuture<'_, Result<(), StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move { i.apply(&ws, op).await })
    }

    fn conversations(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Vec<Conversation>, StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move {
            i.read_all("conversations", &ws, |r| {
                rows::decode_conversation(r, &i.codec)
            })
            .await
        })
    }

    fn members(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<Vec<Member>, StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move {
            i.read_all("members", &ws, |r| rows::decode_member(r, &i.codec))
                .await
        })
    }

    fn messages_before(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        before: Option<MessageTs>,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<Message>, StoreError>> {
        let (ws, c) = (ws.clone(), c.clone());
        self.run(move |i| async move { i.messages_before(&ws, &c, before, limit).await })
    }

    #[cfg(feature = "test-support")]
    fn latest_ts(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<Option<MessageTs>, StoreError>> {
        let (ws, c) = (ws.clone(), c.clone());
        self.run(move |i| async move { i.latest_ts(&ws, &c).await })
    }

    fn thread(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        root: &MessageTs,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<Message>, StoreError>> {
        let (ws, c, root) = (ws.clone(), c.clone(), root.clone());
        self.run(move |i| async move { i.thread(&ws, &c, &root, limit).await })
    }

    fn latest_all(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<HashMap<ConversationId, MessageTs>, StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move { i.latest_all(&ws).await })
    }

    /// Every operation starts when it is called, and IndexedDB runs
    /// transactions of overlapping scope in creation order, so a read of
    /// `conversations` and `messages` made now sees every `apply` made before.
    fn latest_all_ordered(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<HashMap<ConversationId, MessageTs>, StoreError>> {
        self.latest_all(ws)
    }

    fn gaps(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<Vec<Gap>, StoreError>> {
        let (ws, c) = (ws.clone(), c.clone());
        self.run(move |i| async move { i.gaps(&ws, &c).await })
    }

    fn outbox(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<Vec<OutboxItem>, StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move {
            i.read_by_index("outbox", js::IX_CREATED, &ws, None, rows::decode_outbox)
                .await
        })
    }

    fn outbox_put(
        &self,
        ws: &WorkspaceKey,
        item: OutboxItem,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move { i.put_one("outbox", rows::encode_outbox(&ws, &item)).await })
    }

    fn outbox_remove(
        &self,
        ws: &WorkspaceKey,
        id: &ClientMsgId,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        let (ws, id) = (ws.clone(), id.clone());
        self.run(move |i| async move {
            i.delete_one("outbox", rows::outbox_key(&ws, &id.0).into())
                .await
        })
    }

    fn drafts(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<Vec<store::Draft>, StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move { i.read_all("drafts", &ws, rows::decode_draft).await })
    }

    fn draft_put(
        &self,
        ws: &WorkspaceKey,
        key: DraftKey,
        body: Option<ComposedText>,
        edited: i64,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move { i.drafts_put(&ws, key, body, edited).await })
    }

    fn message(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        ts: &MessageTs,
    ) -> BoxFuture<'_, Result<Option<Message>, StoreError>> {
        let (ws, id) = (
            ws.clone(),
            MessageId {
                conversation: c.clone(),
                ts: ts.clone(),
            },
        );
        self.run(move |i| async move { Ok(i.messages_by_ids(&ws, vec![id]).await?.pop()) })
    }

    fn messages_by_ids(
        &self,
        ws: &WorkspaceKey,
        ids: &[MessageId],
    ) -> BoxFuture<'_, Result<Vec<Message>, StoreError>> {
        let (ws, ids) = (ws.clone(), ids.to_vec());
        self.run(move |i| async move { i.messages_by_ids(&ws, ids).await })
    }

    fn search(
        &self,
        ws: &WorkspaceKey,
        query: &str,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<SearchHit>, StoreError>> {
        let ws = ws.clone();
        let q = SearchQuery {
            text: query.into(),
            ..Default::default()
        };
        self.run(move |i| async move {
            // With nothing to look for, a plain search finds nothing.
            if Matcher::new(&q.text).is_none() {
                return Ok(Vec::new());
            }
            Ok(i.search_filtered(&ws, q, limit)
                .await?
                .into_iter()
                .map(|(m, rank, snippet)| SearchHit {
                    id: m.id,
                    snippet: snippet.unwrap_or_default(),
                    rank,
                })
                .collect())
        })
    }

    fn local_schedules(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Vec<LocalSchedule>, StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move {
            i.read_by_index("schedules", js::IX_DUE, &ws, None, rows::decode_schedule)
                .await
        })
    }

    fn local_notify_prefs(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<HashMap<ConversationId, ConversationPrefs>, StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move {
            i.local_names(&ws, rows::LOCAL_PREFS)
                .await?
                .iter()
                .map(rows::decode_prefs)
                .collect()
        })
    }

    fn local_notify_extras(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<HashMap<ConversationId, NotifyExtras>, StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move {
            i.local_names(&ws, rows::LOCAL_EXTRAS)
                .await?
                .iter()
                .map(rows::decode_extras)
                .collect()
        })
    }

    fn drafts_synced_at(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Option<i64>, StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move { i.drafts_synced_at(&ws).await })
    }

    fn drafts_synced_at_put(
        &self,
        ws: &WorkspaceKey,
        secs: i64,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move { i.drafts_synced_at_put(&ws, secs).await })
    }

    fn last_open(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Option<ConversationId>, StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move { i.last_open(&ws).await })
    }

    fn last_open_put(
        &self,
        ws: &WorkspaceKey,
        conversation: Option<ConversationId>,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move { i.last_open_put(&ws, conversation).await })
    }

    fn local_starred(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<HashSet<ConversationId>, StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move {
            Ok(names(i.local_names(&ws, rows::LOCAL_STARRED).await?)
                .into_iter()
                .map(|n| ConversationId(Arc::from(n)))
                .collect())
        })
    }

    fn local_previews_collapsed(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<HashSet<ConversationId>, StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move {
            Ok(
                names(i.local_names(&ws, rows::LOCAL_PREVIEWS_COLLAPSED).await?)
                    .into_iter()
                    .map(|n| ConversationId(Arc::from(n)))
                    .collect(),
            )
        })
    }

    fn sidebar_collapsed(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<BTreeSet<String>, StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move {
            Ok(names(i.local_names(&ws, rows::LOCAL_COLLAPSED).await?)
                .into_iter()
                .collect())
        })
    }

    fn sidebar_collapsed_put(
        &self,
        ws: &WorkspaceKey,
        section: String,
        collapsed: bool,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move { i.collapsed_put(&ws, section, collapsed).await })
    }

    fn local_reminders(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Vec<domain::Reminder>, StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move {
            i.read_by_index("reminders", js::IX_DUE, &ws, None, rows::decode_reminder)
                .await
        })
    }

    fn messages_after(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        after: &MessageTs,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<Message>, StoreError>> {
        let (ws, c, after) = (ws.clone(), c.clone(), after.clone());
        self.run(move |i| async move { i.messages_after(&ws, &c, &after, limit).await })
    }

    fn recent_emoji(
        &self,
        ws: &WorkspaceKey,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<EmojiRef>, StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move {
            if limit == 0 {
                return Ok(Vec::new());
            }
            i.read_by_index("emoji", js::IX_USED, &ws, Some(limit), rows::decode_emoji)
                .await
        })
    }

    fn emoji_used(
        &self,
        ws: &WorkspaceKey,
        e: EmojiRef,
        at_ms: i64,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move { i.emoji_used(&ws, e, at_ms).await })
    }

    fn recent_searches(
        &self,
        ws: &WorkspaceKey,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<Arc<str>>, StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move {
            if limit == 0 {
                return Ok(Vec::new());
            }
            i.read_by_index(
                "searches",
                js::IX_USED,
                &ws,
                Some(limit),
                rows::decode_search,
            )
            .await
        })
    }

    fn search_used(
        &self,
        ws: &WorkspaceKey,
        query: Arc<str>,
        at_ms: i64,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move { i.search_used(&ws, &query, at_ms).await })
    }

    fn clear_recent_searches(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<(), StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move { i.clear_recent_searches(&ws).await })
    }

    fn search_filtered(
        &self,
        ws: &WorkspaceKey,
        q: &SearchQuery,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<domain::MessageHit>, StoreError>> {
        let (ws, q) = (ws.clone(), q.clone());
        self.run(move |i| async move {
            Ok(i.search_filtered(&ws, q, limit)
                .await?
                .into_iter()
                .map(|(message, _, snippet)| {
                    let snippet = snippet.unwrap_or_else(|| crate::search::lead(&message.plain));
                    domain::MessageHit {
                        message,
                        snippet,
                        source: domain::HitSource::Local,
                    }
                })
                .collect())
        })
    }

    fn user_groups(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Vec<domain::UserGroup>, StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move {
            let tx = i.tx(&["user_groups"], false)?;
            let r = i
                .all(
                    &tx.store("user_groups")?,
                    &ws,
                    vec![],
                    Some(domain::MAX_USER_GROUPS),
                )
                .await;
            end(tx, r)
                .await?
                .iter()
                .map(rows::decode_user_group)
                .collect()
        })
    }

    fn conversation_files(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        before: Option<MessageTs>,
        limit: usize,
    ) -> BoxFuture<'_, Result<domain::Page<domain::FileHit>, StoreError>> {
        let (ws, c) = (ws.clone(), c.clone());
        self.run(move |i| async move { i.conversation_files(&ws, &c, before, limit).await })
    }

    fn wipe(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<(), StoreError>> {
        let ws = ws.clone();
        self.run(move |i| async move { i.wipe(&ws).await })
    }

    fn prune_messages(
        &self,
        ws: &WorkspaceKey,
        cutoff: &MessageTs,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        let (ws, cutoff) = (ws.clone(), cutoff.clone());
        self.run(move |i| async move { i.prune_messages(&ws, &cutoff).await })
    }
}
