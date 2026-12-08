//! One ordered writer to the store.
//!
//! Two writes to the same row must reach the store in the order the reducer
//! emitted them (a delete after its insert, an older edit under a newer one,
//! a cleared draft after the draft). As separate tasks they could arrive in
//! either order, so a host pushes every write through one [`Writer`] and
//! spawns its task once. The task calls the store when it receives a write,
//! which fixes the store's order; the futures only wait for the results, so a
//! store that batches keeps batching.

use std::sync::Arc;

use domain::{ComposedText, DraftKey, OutboxOp, PersistOp};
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
    /// Removes everything the store holds for the workspace (sign-out).
    Wipe(WorkspaceKey),
    /// Answers once every write before it has settled.
    Flush(oneshot::Sender<()>),
}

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

/// The sending half: cheap to clone, never blocks.
#[derive(Clone)]
pub struct Writer {
    tx: mpsc::UnboundedSender<Write>,
}

impl Writer {
    /// The writer and its task. The host spawns the task once (`cx.spawn` in
    /// the browser, the runtime on desktop); it ends when every writer is
    /// dropped and the last write settled.
    pub fn new(store: Arc<dyn Store>) -> (Writer, impl Future<Output = ()> + Send + 'static) {
        let (tx, rx) = mpsc::unbounded::<Write>();
        (Writer { tx }, work(store, rx))
    }

    /// Queues `w` behind every write pushed before it.
    pub fn push(&self, w: Write) {
        // A closed queue means the task is gone (the host is shutting down).
        let _ = self.tx.unbounded_send(w);
    }

    /// Answers once every write pushed so far has settled; the receiver sees
    /// itself cancelled when the task is gone.
    pub fn flushed(&self) -> oneshot::Receiver<()> {
        let (done, rx) = oneshot::channel();
        self.push(Write::Flush(done));
        rx
    }
}

async fn work(store: Arc<dyn Store>, rx: mpsc::UnboundedReceiver<Write>) {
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
                w => inflight.push(start(&*store, w)),
            },
            () = inflight.select_next_some() => {}
            complete => break,
        }
    }
}

/// Calls the store now (which queues the write) and returns the wait for its
/// result.
fn start(st: &dyn Store, w: Write) -> BoxFuture<'_, ()> {
    use futures::FutureExt as _;
    match w {
        Write::Persist(ws, op) => {
            let r = st.apply(&ws, *op);
            async move {
                if r.await.is_err() {
                    log::warn!("store persist failed");
                }
            }
            .boxed()
        }
        Write::Outbox(ws, op) => {
            let r = match op {
                OutboxOp::Put(i) => st.outbox_put(&ws, i),
                OutboxOp::Remove(id) => st.outbox_remove(&ws, &id),
            };
            async move {
                if r.await.is_err() {
                    log::warn!("outbox write failed");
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
            async move {
                if r.await.is_err() {
                    log::warn!("draft save failed");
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
        Write::Flush(_) => async {}.boxed(),
    }
}
