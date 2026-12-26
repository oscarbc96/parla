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

use std::collections::{BTreeSet, HashMap};

use domain::{ClientMsgId, ComposedText, ConversationId, DraftKey, MessageTs, OutboxOp, PersistOp};
use futures::channel::{mpsc, oneshot};
use futures::future::BoxFuture;
use futures::{FutureExt as _, StreamExt as _};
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

/// What is known of a row's writes.
#[derive(Default)]
struct Writes {
    /// The number of the newest one.
    newest: u64,
    /// How many are queued or in flight.
    unsettled: u32,
    /// Whether the newest one to say did not succeed.
    failed: bool,
}

/// The rows of typed text that the store may not hold: a row is in from the
/// push of a write until every write of it settled and the newest succeeded.
#[derive(Default)]
struct Unsaved {
    writes: u64,
    rows: HashMap<Row, Writes>,
}

/// A write of a row, as numbered when it was pushed.
type Mark = Option<(Row, u64)>;

impl Unsaved {
    /// Notes what `w` does to the rows of typed text.
    fn pushed(&mut self, w: &Write) -> Mark {
        let row = match w {
            Write::Outbox(ws, OutboxOp::Put(i)) => Row::Outbox(ws.clone(), i.id.clone()),
            Write::Outbox(ws, OutboxOp::Remove(id)) => {
                // The message left the outbox: there is no text to lose.
                self.rows.remove(&Row::Outbox(ws.clone(), id.clone()));
                return None;
            }
            Write::Draft { ws, key, .. } | Write::AnsweredDraft { ws, key, .. } => {
                Row::Draft(ws.clone(), key.clone())
            }
            _ => return None,
        };
        self.writes += 1;
        let entry = self.rows.entry(row.clone()).or_default();
        entry.newest = self.writes;
        entry.unsettled += 1;
        Some((row, self.writes))
    }

    /// Only the newest write of a row says what the store holds.
    fn settled(&mut self, mark: Mark, ok: bool) {
        let Some((row, write)) = mark else {
            return;
        };
        let Some(entry) = self.rows.get_mut(&row) else {
            return;
        };
        entry.unsettled = entry.unsettled.saturating_sub(1);
        if entry.newest == write {
            entry.failed = !ok;
        }
        if entry.unsettled == 0 && !entry.failed {
            self.rows.remove(&row);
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
    tx: mpsc::UnboundedSender<(Mark, Write)>,
    unsaved: Tracked,
}

impl Writer {
    /// The writer and its task. The host spawns the task once (`cx.spawn` in
    /// the browser, the runtime on desktop); it ends when every writer is
    /// dropped and the last write settled.
    pub fn new(store: Arc<dyn Store>) -> (Writer, impl Future<Output = ()> + Send + 'static) {
        let (tx, rx) = mpsc::unbounded::<(Mark, Write)>();
        let unsaved = Tracked::default();
        let task = work(store, rx, unsaved.clone());
        (Writer { tx, unsaved }, task)
    }

    /// Queues `w` behind every write pushed before it.
    pub fn push(&self, w: Write) {
        // A closed queue means the task is gone (the host is shutting down).
        let mark = lock(&self.unsaved).pushed(&w);
        let _ = self.tx.unbounded_send((mark, w));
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
        let rows = unsaved.rows.iter().filter(|(_, writes)| writes.failed);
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
            .any(|(row, writes)| writes.failed && matches!(row, Row::Outbox(w, _) if w == ws))
    }

    /// Whether a draft or outbox row of `ws` is queued or in flight.
    pub fn unsettled(&self, ws: &WorkspaceKey) -> bool {
        let unsaved = lock(&self.unsaved);
        unsaved.rows.iter().any(|(row, writes)| {
            let (Row::Draft(w, _) | Row::Outbox(w, _)) = row;
            writes.unsettled > 0 && w == ws
        })
    }

    /// Answers once every write pushed so far has settled; the receiver sees
    /// itself cancelled when the task is gone.
    pub fn flushed(&self) -> oneshot::Receiver<()> {
        let (done, rx) = oneshot::channel();
        self.push(Write::Flush(done));
        rx
    }
}

async fn work(store: Arc<dyn Store>, rx: mpsc::UnboundedReceiver<(Mark, Write)>, unsaved: Tracked) {
    let mut rx = rx.fuse();
    let mut inflight = futures::stream::FuturesUnordered::new();
    // The numbers of the writes in flight, and who waits for those before one.
    let mut outstanding = BTreeSet::<u64>::new();
    let mut waiting: Vec<(u64, oneshot::Sender<()>)> = Vec::new();
    let mut next = 0u64;
    loop {
        futures::select_biased! {
            w = rx.select_next_some() => match w {
                (_, Write::Flush(done)) => waiting.push((next, done)),
                (mark, w) => {
                    let (n, write) = (next, start(&*store, mark, w, &unsaved));
                    next += 1;
                    outstanding.insert(n);
                    inflight.push(write.map(move |()| n));
                }
            },
            n = inflight.select_next_some() => {
                outstanding.remove(&n);
            }
            complete => break,
        }
        // A flush holds nothing back: it answers when its writes are done.
        let oldest = outstanding.first().copied().unwrap_or(next);
        for i in (0..waiting.len()).rev() {
            if waiting[i].0 <= oldest {
                let _ = waiting.swap_remove(i).1.send(());
            }
        }
    }
}

/// Calls the store now (which queues the write) and returns the wait for its
/// result.
fn start<'a>(st: &'a dyn Store, mark: Mark, w: Write, unsaved: &Tracked) -> BoxFuture<'a, ()> {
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
            let r = match op {
                OutboxOp::Put(i) => st.outbox_put(&ws, i),
                OutboxOp::Remove(id) => st.outbox_remove(&ws, &id),
            };
            let unsaved = unsaved.clone();
            async move {
                let r = r.await;
                lock(&unsaved).settled(mark, r.is_ok());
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
            let r = st.draft_put(&ws, key, body, edited);
            let unsaved = unsaved.clone();
            async move {
                let r = r.await;
                lock(&unsaved).settled(mark, r.is_ok());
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
            let r = st.draft_put(&ws, key, body, edited);
            let unsaved = unsaved.clone();
            async move {
                let r = r.await;
                lock(&unsaved).settled(mark, r.is_ok());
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
