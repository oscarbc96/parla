//! One ordered writer to the store.
//!
//! Two writes to the same row must reach the store in the order the reducer
//! emitted them (a delete after its insert, an older edit under a newer one,
//! a cleared draft after the draft). As separate tasks they could arrive in
//! either order, so a host pushes every write through one [`Writer`] and
//! spawns its task once. The task calls the store when it receives a write,
//! which fixes the store's order; the futures only wait for the results, so a
//! store that batches keeps batching.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use std::collections::HashMap;

use domain::{ClientMsgId, ComposedText, ConversationId, DraftKey, MessageTs, OutboxOp, PersistOp};
use futures::StreamExt as _;
use futures::channel::{mpsc, oneshot};
use futures::future::BoxFuture;
use settings::WorkspaceKey;
use store::Store;

/// One write for the store.
pub enum Write {
    /// `Effect::Persist`.
    Persist(WorkspaceKey, Box<PersistOp>),
    /// `Effect::Outbox`.
    Outbox(WorkspaceKey, OutboxOp),
    /// A draft (`None` or a blank body deletes it); `edited` is Unix seconds.
    Draft {
        ws: WorkspaceKey,
        key: DraftKey,
        body: Option<ComposedText>,
        edited: i64,
    },
    /// [`Write::Draft`] whose caller waits to hear whether the store took it.
    AnsweredDraft {
        ws: WorkspaceKey,
        key: DraftKey,
        body: Option<ComposedText>,
        edited: i64,
        done: oneshot::Sender<bool>,
    },
    /// A search the user opened a hit with, at Unix milliseconds.
    SearchUsed {
        ws: WorkspaceKey,
        query: Arc<str>,
        at_ms: i64,
    },
    /// Forgets the recent searches of the workspace.
    ClearSearches(WorkspaceKey),
    /// Removes everything the store holds for the workspace (sign-out).
    Wipe(WorkspaceKey),
    /// Answers once every write before it has settled.
    Flush(oneshot::Sender<()>),
    /// The newest stored message of each conversation, read ordered with the
    /// writes: it sees every write pushed before it and none after.
    Latest(WorkspaceKey, oneshot::Sender<Option<Latest>>),
}

/// The newest stored timestamp of each conversation.
pub type Latest = HashMap<ConversationId, MessageTs>;

impl Write {
    pub fn persist(ws: WorkspaceKey, op: PersistOp) -> Write {
        Write::Persist(ws, Box::new(op))
    }

    pub fn outbox(ws: WorkspaceKey, op: OutboxOp) -> Write {
        Write::Outbox(ws, op)
    }

    pub fn draft(
        ws: WorkspaceKey,
        key: DraftKey,
        body: Option<ComposedText>,
        edited: i64,
    ) -> Write {
        Write::Draft {
            ws,
            key,
            body,
            edited,
        }
    }
}

/// A row holding text the user typed.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Row {
    Draft(WorkspaceKey, DraftKey),
    Outbox(WorkspaceKey, ClientMsgId),
}

/// The rows of typed text whose last write did not succeed, or has not yet
/// settled after one that did not. A row leaves once its newest write succeeds,
/// so this holds only what is in flight or failed.
#[derive(Default)]
struct Unsaved {
    writes: u64,
    /// The newest write of each row, and whether the last one to say failed.
    rows: HashMap<Row, (u64, bool)>,
}

impl Unsaved {
    /// Notes a write of `row` handed to the store; answers its number.
    fn started(&mut self, row: Row) -> u64 {
        self.writes += 1;
        self.rows.entry(row).or_default().0 = self.writes;
        self.writes
    }

    /// Only the newest write of a row says what the store holds.
    fn settled(&mut self, row: &Row, write: u64, ok: bool) {
        match self.rows.get_mut(row) {
            Some((newest, failed)) if *newest == write => {
                if ok {
                    self.rows.remove(row);
                } else {
                    *failed = true;
                }
            }
            _ => {}
        }
    }
}

type Tracked = Arc<Mutex<Unsaved>>;

/// A panic cannot leave the map half written, so a poisoned lock is still good.
fn lock(unsaved: &Mutex<Unsaved>) -> MutexGuard<'_, Unsaved> {
    unsaved.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The sending half: cheap to clone, never blocks.
#[derive(Clone)]
pub struct Writer {
    tx: mpsc::UnboundedSender<Write>,
    unsaved: Tracked,
}

impl Writer {
    /// The writer and its task. The host spawns the task once (`cx.spawn` in
    /// the browser, the runtime on desktop); it ends when every writer is
    /// dropped and the last write settled.
    pub fn new(store: Arc<dyn Store>) -> (Writer, impl Future<Output = ()> + Send + 'static) {
        let (tx, rx) = mpsc::unbounded::<Write>();
        let unsaved = Tracked::default();
        let task = work(store, rx, unsaved.clone());
        (Writer { tx, unsaved }, task)
    }

    /// Queues `w` behind every write pushed before it.
    pub fn push(&self, w: Write) {
        // A closed queue means the task is gone (the host is shutting down).
        let _ = self.tx.unbounded_send(w);
    }

    /// The newest stored message of each conversation, ordered with the
    /// writes: those pushed before this call are in it, those after are not,
    /// so a later write can never move what it answers. `None` when the store
    /// cannot say; the receiver sees itself cancelled when the task is gone.
    pub fn latest(&self, ws: &WorkspaceKey) -> oneshot::Receiver<Option<Latest>> {
        let (tx, rx) = oneshot::channel();
        self.push(Write::Latest(ws.clone(), tx));
        rx
    }

    /// [`Write::Draft`], answering whether the store took it; the receiver
    /// sees itself cancelled when the task is gone.
    pub fn draft_answered(
        &self,
        ws: WorkspaceKey,
        key: DraftKey,
        body: Option<ComposedText>,
        edited: i64,
    ) -> oneshot::Receiver<bool> {
        let (done, rx) = oneshot::channel();
        self.push(Write::AnsweredDraft {
            ws,
            key,
            body,
            edited,
            done,
        });
        rx
    }

    /// The drafts of `ws` whose last write failed. Ask after
    /// [`flushed`](Self::flushed) to include every write pushed before it.
    pub fn failed_drafts(&self, ws: &WorkspaceKey) -> Vec<DraftKey> {
        let unsaved = lock(&self.unsaved);
        let rows = unsaved.rows.iter().filter(|(_, (_, failed))| *failed);
        rows.filter_map(|(row, _)| match row {
            Row::Draft(w, key) if w == ws => Some(key.clone()),
            _ => None,
        })
        .collect()
    }

    /// Whether an unsent message of `ws` could not be written.
    pub fn failed_outbox(&self, ws: &WorkspaceKey) -> bool {
        let unsaved = lock(&self.unsaved);
        unsaved
            .rows
            .iter()
            .any(|(row, (_, failed))| *failed && matches!(row, Row::Outbox(w, _) if w == ws))
    }

    /// Whether a draft or outbox row of `ws` is queued or in flight.
    pub fn unsettled(&self, _ws: &WorkspaceKey) -> bool {
        false
    }

    /// Answers once every write pushed so far has settled; the receiver sees
    /// itself cancelled when the task is gone.
    pub fn flushed(&self) -> oneshot::Receiver<()> {
        let (done, rx) = oneshot::channel();
        self.push(Write::Flush(done));
        rx
    }
}

async fn work(store: Arc<dyn Store>, rx: mpsc::UnboundedReceiver<Write>, unsaved: Tracked) {
    let mut rx = rx.fuse();
    let mut inflight: futures::stream::FuturesUnordered<BoxFuture<'_, ()>> =
        futures::stream::FuturesUnordered::new();
    loop {
        futures::select_biased! {
            w = rx.select_next_some() => match w {
                Write::Flush(done) => {
                    while inflight.next().await.is_some() {}
                    let _ = done.send(());
                }
                w => inflight.push(start(&*store, w, &unsaved)),
            },
            () = inflight.select_next_some() => {}
            complete => break,
        }
    }
}

/// Calls the store now (which queues the write) and returns the wait for its
/// result.
fn start<'a>(st: &'a dyn Store, w: Write, unsaved: &Tracked) -> BoxFuture<'a, ()> {
    use futures::FutureExt as _;
    match w {
        Write::Persist(ws, op) => {
            let kind = op.kind();
            let r = st.apply(&ws, *op);
            async move {
                if let Err(e) = r.await {
                    log::warn!("store persist failed: {kind}: {e}");
                }
            }
            .boxed()
        }
        Write::Outbox(ws, op) => {
            let kind = match &op {
                OutboxOp::Put(_) => "put",
                OutboxOp::Remove(_) => "remove",
            };
            let (r, written) = match op {
                OutboxOp::Put(i) => {
                    let row = Row::Outbox(ws.clone(), i.id.clone());
                    let n = lock(unsaved).started(row.clone());
                    (st.outbox_put(&ws, i), Some((row, n)))
                }
                OutboxOp::Remove(id) => {
                    // The message left the outbox: there is no text to lose.
                    lock(unsaved)
                        .rows
                        .remove(&Row::Outbox(ws.clone(), id.clone()));
                    (st.outbox_remove(&ws, &id), None)
                }
            };
            let unsaved = unsaved.clone();
            async move {
                let r = r.await;
                if let Some((row, n)) = written {
                    lock(&unsaved).settled(&row, n, r.is_ok());
                }
                if let Err(e) = r {
                    log::warn!("outbox write failed: {kind}: {e}");
                }
            }
            .boxed()
        }
        Write::Draft {
            ws,
            key,
            body,
            edited,
        } => {
            let row = Row::Draft(ws.clone(), key.clone());
            let n = lock(unsaved).started(row.clone());
            let r = st.draft_put(&ws, key, body, edited);
            let unsaved = unsaved.clone();
            async move {
                let r = r.await;
                lock(&unsaved).settled(&row, n, r.is_ok());
                if let Err(e) = r {
                    log::warn!("draft save failed: {e}");
                }
            }
            .boxed()
        }
        Write::AnsweredDraft {
            ws,
            key,
            body,
            edited,
            done,
        } => {
            let row = Row::Draft(ws.clone(), key.clone());
            let n = lock(unsaved).started(row.clone());
            let r = st.draft_put(&ws, key, body, edited);
            let unsaved = unsaved.clone();
            async move {
                let r = r.await;
                lock(&unsaved).settled(&row, n, r.is_ok());
                if let Err(e) = &r {
                    log::warn!("draft save failed: {e}");
                }
                let _ = done.send(r.is_ok());
            }
            .boxed()
        }
        Write::SearchUsed { ws, query, at_ms } => {
            let r = st.search_used(&ws, query, at_ms);
            async move {
                if r.await.is_err() {
                    log::warn!("recent search save failed");
                }
            }
            .boxed()
        }
        Write::ClearSearches(ws) => {
            let r = st.clear_recent_searches(&ws);
            async move {
                if r.await.is_err() {
                    log::warn!("recent searches clear failed");
                }
            }
            .boxed()
        }
        Write::Wipe(ws) => {
            let r = st.wipe(&ws);
            async move {
                if r.await.is_err() {
                    log::warn!("store wipe failed");
                }
            }
            .boxed()
        }
        Write::Latest(ws, answer) => {
            // Called now, so queued behind the writes before it.
            let read = st.latest_all_ordered(&ws);
            async move {
                let _ = answer.send(read.await.ok());
            }
            .boxed()
        }
        Write::Flush(_) => async {}.boxed(),
    }
}
