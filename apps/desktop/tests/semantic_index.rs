//! The semantic indexer over a `MemoryStore` and a scripted embeddings
//! client: newest messages first in bounded batches, one request at a time;
//! Pause holds between batches and Resume continues; a new message is
//! embedded when its wake arrives; a failure waits for the next wake; the
//! wake slot costs nothing while indexing is off; a cloud provider needs its
//! consent before anything is indexed.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use ai::{AiClient, AiError, ChatRequest, Model, Tokens};
use domain::PersistOp;
use domain::test_support::{cid, msg};
use futures::FutureExt as _;
use futures::StreamExt as _;
use futures::channel::mpsc;
use futures::future::BoxFuture;
use parla::semantic_index::{self, IndexState, Indexer, Report, Wake, WakeSlot};
use settings::WorkspaceKey;
use store::{
    MemoryStore, PendingCursor, PendingText, Store as _, StoreError, VectorHit, VectorIndex,
    VectorScope, VectorStats,
};

fn w() -> WorkspaceKey {
    WorkspaceKey::new("fake", "W1")
}

fn ts(n: usize) -> String {
    format!("{}.000000", 1_700_000_000 + n)
}

/// Embeds each text as `[len, 1]`; records every call's texts. With
/// `pause_on_first`, the first call asks to pause (as a click would while
/// the batch is in flight). `fail` makes every call fail.
type WakeOnFirst = (mpsc::UnboundedSender<Wake>, Wake);

#[derive(Clone, Default)]
struct Embedder {
    calls: Arc<Mutex<Vec<Vec<String>>>>,
    pause_on_first: Arc<Mutex<Option<mpsc::UnboundedSender<Wake>>>>,
    fail: Arc<Mutex<Option<AiError>>>,
    /// Sent with the first call (a Remove landing mid-batch).
    wake_on_first: Arc<Mutex<Option<WakeOnFirst>>>,
    /// Awaited by the second call before it answers (an edit landing while
    /// the second batch is in flight).
    on_second: Arc<Mutex<Option<BoxFuture<'static, ()>>>>,
    /// A runaway loop fails after this many calls instead of hanging.
    max_calls: Option<usize>,
}

impl Embedder {
    fn calls(&self) -> Vec<Vec<String>> {
        self.calls.lock().unwrap().clone()
    }
}

impl AiClient for Embedder {
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<Model>, AiError>> {
        async { Ok(Vec::new()) }.boxed()
    }
    fn chat(&self, _: ChatRequest) -> BoxFuture<'_, Result<Tokens, AiError>> {
        async { Err(AiError::BadResponse) }.boxed()
    }
    fn embed(&self, _: &str, inputs: Vec<String>) -> BoxFuture<'_, Result<Vec<Vec<f32>>, AiError>> {
        self.calls.lock().unwrap().push(inputs.clone());
        if let Some(tx) = self.pause_on_first.lock().unwrap().take() {
            tx.unbounded_send(Wake::Pause(w())).unwrap();
        }
        if let Some((tx, wake)) = self.wake_on_first.lock().unwrap().take() {
            tx.unbounded_send(wake).unwrap();
        }
        let mut fail = self.fail.lock().unwrap().clone();
        if self
            .max_calls
            .is_some_and(|m| self.calls.lock().unwrap().len() > m)
        {
            fail = Some(AiError::NotReachable);
        }
        let on_second = if self.calls.lock().unwrap().len() == 2 {
            self.on_second.lock().unwrap().take()
        } else {
            None
        };
        async move {
            if let Some(hook) = on_second {
                hook.await;
            }
            match fail {
                Some(e) => Err(e),
                None => Ok(inputs.iter().map(|t| vec![t.len() as f32, 1.0]).collect()),
            }
        }
        .boxed()
    }
}

async fn fill(s: &MemoryStore, from: usize, n: usize) {
    let messages = (from..from + n)
        .map(|i| msg("C1", &ts(i), &format!("message number {i}")))
        .collect();
    s.apply(
        &w(),
        PersistOp::Messages {
            conversation: cid("C1"),
            messages,
        },
    )
    .await
    .unwrap();
}

struct Run {
    store: Arc<MemoryStore>,
    embed: Embedder,
    tx: mpsc::UnboundedSender<Wake>,
    reports: mpsc::UnboundedReceiver<Report>,
}

impl Run {
    /// Reports until one for `w()` is in `state`.
    async fn until(&mut self, state: fn(&IndexState) -> bool) -> Report {
        loop {
            let r = self.reports.next().await.expect("indexer ended");
            if r.workspace == w() && state(&r.state) {
                return r;
            }
        }
    }
}

/// Runs the indexer next to `test`; the indexer ends once `test` drops its
/// sender.
fn run_with<F>(n: usize, paused: bool, embed: Embedder, test: impl FnOnce(Run) -> F)
where
    F: std::future::Future<Output = ()>,
{
    futures::executor::block_on(async move {
        let store = Arc::new(MemoryStore::default());
        fill(&store, 0, n).await;
        let (tx, rx) = mpsc::unbounded();
        let (rtx, rrx) = mpsc::unbounded();
        let ix = Indexer {
            index: store.clone(),
            client: Arc::new(embed.clone()),
            scope: VectorScope::new("embed-model"),
            batch: 32,
            no_dms: None,
        };
        let paused: HashSet<_> = if paused { [w()].into() } else { HashSet::new() };
        let indexer = semantic_index::run(ix, vec![w()], paused, rx, rtx);
        let driver = test(Run {
            store,
            embed,
            tx,
            reports: rrx,
        });
        futures::join!(indexer, driver);
    });
}

#[test]
fn embeds_newest_first_in_batches_one_request_at_a_time() {
    run_with(70, false, Embedder::default(), |mut r| async move {
        let done = r.until(|s| *s == IndexState::Done).await;
        assert_eq!((done.stats.indexed, done.stats.total), (70, 70));
        let calls = r.embed.calls();
        assert_eq!(calls.iter().map(Vec::len).collect::<Vec<_>>(), [32, 32, 6]);
        assert_eq!(calls[0][0], "message number 69", "newest first");
        assert_eq!(calls[2][5], "message number 0");
        drop(r.tx);
    });
}

#[test]
fn pause_holds_between_batches_and_resume_continues() {
    let embed = Embedder::default();
    run_with(70, false, embed.clone(), |r| {
        // Set before the indexer first runs: the click lands mid-batch.
        *r.embed.pause_on_first.lock().unwrap() = Some(r.tx.clone());
        pause_then_resume(r)
    });
}

async fn pause_then_resume(mut r: Run) {
    {
        let paused = r.until(|s| *s == IndexState::Paused).await;
        // The batch in flight finished; nothing more was asked.
        assert_eq!(r.embed.calls().len(), 1);
        assert_eq!(paused.stats.indexed, 32);
        r.tx.unbounded_send(Wake::Resume(w())).unwrap();
        let done = r.until(|s| *s == IndexState::Done).await;
        assert_eq!(done.stats.indexed, 70);
        assert_eq!(r.embed.calls().len(), 3);
        drop(r.tx);
    }
}

#[test]
fn a_paused_workspace_waits_for_resume() {
    run_with(5, true, Embedder::default(), |mut r| async move {
        r.until(|s| *s == IndexState::Paused).await;
        assert!(r.embed.calls().is_empty());
        r.tx.unbounded_send(Wake::Resume(w())).unwrap();
        r.until(|s| *s == IndexState::Done).await;
        drop(r.tx);
    });
}

#[test]
fn a_new_message_is_embedded_when_it_arrives() {
    run_with(3, false, Embedder::default(), |mut r| async move {
        r.until(|s| *s == IndexState::Done).await;
        assert_eq!(r.embed.calls().len(), 1);
        fill(&r.store, 3, 1).await;
        r.tx.unbounded_send(Wake::Messages(w())).unwrap();
        let done = r.until(|s| *s == IndexState::Done).await;
        assert_eq!(done.stats.indexed, 4);
        assert_eq!(r.embed.calls()[1], ["message number 3"]);
        drop(r.tx);
    });
}

#[test]
fn a_failure_waits_for_the_next_wake() {
    let embed = Embedder::default();
    *embed.fail.lock().unwrap() = Some(AiError::NotReachable);
    run_with(3, false, embed, |mut r| async move {
        let failed = r.until(|s| matches!(s, IndexState::Failed(_))).await;
        assert_eq!(failed.state, IndexState::Failed(AiError::NotReachable));
        assert_eq!(r.embed.calls().len(), 1, "no retry loop");
        *r.embed.fail.lock().unwrap() = None;
        r.tx.unbounded_send(Wake::Resume(w())).unwrap();
        r.until(|s| *s == IndexState::Done).await;
        let stats = r
            .store
            .vectors_stats(&w(), &VectorScope::new("embed-model"))
            .await
            .unwrap();
        assert_eq!(stats.indexed, 3);
        drop(r.tx);
    });
}

#[test]
fn long_texts_are_cut_before_they_are_sent() {
    futures::executor::block_on(async {
        let store = Arc::new(MemoryStore::default());
        let long = "x".repeat(semantic_index::MAX_TEXT_CHARS * 2);
        store
            .apply(
                &w(),
                PersistOp::Messages {
                    conversation: cid("C1"),
                    messages: vec![msg("C1", &ts(1), &long)],
                },
            )
            .await
            .unwrap();
        let embed = Embedder::default();
        let (tx, rx) = mpsc::unbounded();
        let (rtx, mut rrx) = mpsc::unbounded();
        let ix = Indexer {
            index: store.clone(),
            client: Arc::new(embed.clone()),
            scope: VectorScope::new("m"),
            batch: 32,
            no_dms: None,
        };
        let run = semantic_index::run(ix, vec![w()], HashSet::new(), rx, rtx);
        let driver = async {
            while let Some(r) = rrx.next().await {
                if r.state == IndexState::Done {
                    break;
                }
            }
            drop(tx);
        };
        futures::join!(run, driver);
        assert_eq!(
            embed.calls()[0][0].chars().count(),
            semantic_index::MAX_TEXT_CHARS
        );
    });
}

#[test]
fn the_wake_slot_sends_nothing_while_indexing_is_off() {
    let slot = WakeSlot::default();
    // Off: nothing to send to, and nothing is queued.
    slot.messages(&w());
    let (tx, mut rx) = mpsc::unbounded();
    slot.connect(tx);
    slot.messages(&w());
    assert_eq!(rx.try_recv(), Ok(Wake::Messages(w())));
    slot.disconnect();
    slot.messages(&w());
    assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Closed));
}

/// A store that says it kept the vectors and keeps nothing.
struct Forgetful(Arc<MemoryStore>);

impl VectorIndex for Forgetful {
    fn vectors_pending_after(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
        limit: usize,
        after: Option<&PendingCursor>,
    ) -> BoxFuture<'_, Result<Vec<PendingText>, StoreError>> {
        self.0.vectors_pending_after(ws, scope, limit, after)
    }
    fn vectors_put(
        &self,
        _: &WorkspaceKey,
        _: &VectorScope,
        _: Vec<(domain::MessageId, Vec<f32>)>,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        async { Ok(()) }.boxed()
    }
    fn vectors_stats(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
    ) -> BoxFuture<'_, Result<VectorStats, StoreError>> {
        self.0.vectors_stats(ws, scope)
    }
    fn vectors_stored(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<VectorStats, StoreError>> {
        self.0.vectors_stored(ws)
    }
    fn vectors_nearest(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
        query: Vec<f32>,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<VectorHit>, StoreError>> {
        self.0.vectors_nearest(ws, scope, query, limit)
    }
    fn vectors_clear(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<(), StoreError>> {
        self.0.vectors_clear(ws)
    }
}

#[test]
fn a_store_that_keeps_nothing_ends_failed_instead_of_looping() {
    let embed = Embedder {
        max_calls: Some(10),
        ..Embedder::default()
    };
    futures::executor::block_on(async move {
        let store = Arc::new(MemoryStore::default());
        fill(&store, 0, 40).await;
        let (tx, rx) = mpsc::unbounded();
        let (rtx, mut rrx) = mpsc::unbounded();
        let ix = Indexer {
            index: Arc::new(Forgetful(store)),
            client: Arc::new(embed.clone()),
            scope: VectorScope::new("embed-model"),
            batch: 32,
            no_dms: None,
        };
        let indexer = semantic_index::run(ix, vec![w()], HashSet::new(), rx, rtx);
        let driver = async {
            let failed = loop {
                let r = rrx.next().await.expect("indexer ended");
                if matches!(r.state, IndexState::Failed(_)) {
                    break r;
                }
            };
            // The guard, not the call bound, ended it.
            assert_eq!(failed.state, IndexState::Failed(AiError::BadResponse));
            assert!(
                embed.calls().len() <= 4,
                "{} embed calls",
                embed.calls().len()
            );
            drop(tx);
        };
        futures::join!(indexer, driver);
    });
}

#[test]
fn remove_mid_walk_then_resume_indexes_from_the_newest_again() {
    let embed = Embedder::default();
    run_with(70, true, embed, |mut r| async move {
        // Remove lands while the first batch is in flight.
        *r.embed.wake_on_first.lock().unwrap() = Some((r.tx.clone(), Wake::Remove(w())));
        r.tx.unbounded_send(Wake::Resume(w())).unwrap();
        r.until(|s| *s == IndexState::Waiting).await;
        r.until(|s| *s == IndexState::Paused).await;
        let first = r.embed.calls()[0].clone();
        r.tx.unbounded_send(Wake::Resume(w())).unwrap();
        let done = r.until(|s| *s == IndexState::Done).await;
        assert_eq!(done.stats.indexed, 70);
        let calls = r.embed.calls();
        assert_eq!(calls[1], first, "the walk starts at the newest again");
        assert_eq!(calls.len(), 1 + 3, "70 messages in batches of 32");
        drop(r.tx);
    });
}

#[test]
fn an_edit_of_the_newest_mid_walk_does_not_look_like_a_stall() {
    let embed = Embedder::default();
    run_with(70, false, embed, |mut r| async move {
        // While batch 2 is in flight the newest message is edited: its vector
        // goes (as the store's edit path does) and a Messages wake arrives.
        let (store, tx) = (r.store.clone(), r.tx.clone());
        *r.embed.on_second.lock().unwrap() = Some(
            async move {
                store
                    .apply(
                        &w(),
                        PersistOp::EditMessage {
                            id: domain::test_support::mid("C1", &ts(69)),
                            text: Arc::from("edited"),
                            plain: Arc::from("edited"),
                            edited: domain::test_support::ts("1800000000.000000"),
                        },
                    )
                    .await
                    .unwrap();
                tx.unbounded_send(Wake::Messages(w())).unwrap();
            }
            .boxed(),
        );
        let report = r
            .until(|s| matches!(s, IndexState::Done | IndexState::Failed(_)))
            .await;
        assert_eq!(report.state, IndexState::Done);
        assert_eq!(report.stats.indexed, 70);
        drop(r.tx);
    });
}

/// With `no_dms` (a remote provider) direct messages are never embedded, and
/// the walk still ends Done.
#[test]
fn direct_messages_are_not_embedded_when_withheld() {
    use domain::ConversationKind;
    let embed = Embedder::default();
    futures::executor::block_on(async move {
        let store = Arc::new(MemoryStore::default());
        let mut dm = domain::test_support::conv("D1", "bob");
        dm.kind = ConversationKind::Direct;
        store
            .apply(
                &w(),
                PersistOp::Conversations(vec![domain::test_support::conv("C1", "general"), dm]),
            )
            .await
            .unwrap();
        fill(&store, 0, 3).await;
        store
            .apply(
                &w(),
                PersistOp::Messages {
                    conversation: cid("D1"),
                    messages: (0..40)
                        .map(|i| msg("D1", &ts(100 + i), "dm secret"))
                        .collect(),
                },
            )
            .await
            .unwrap();
        let (tx, rx) = mpsc::unbounded();
        let (rtx, mut rrx) = mpsc::unbounded();
        let ix = Indexer {
            index: store.clone(),
            client: Arc::new(embed.clone()),
            scope: VectorScope::new("embed-model"),
            batch: 32,
            no_dms: Some(store.clone()),
        };
        let indexer = semantic_index::run(ix, vec![w()], HashSet::new(), rx, rtx);
        let driver = async {
            loop {
                let r = rrx.next().await.expect("indexer ended");
                match r.state {
                    IndexState::Done => break,
                    IndexState::Failed(e) => panic!("failed: {e:?}"),
                    _ => {}
                }
            }
            drop(tx);
        };
        futures::join!(indexer, driver);
        let sent: Vec<String> = embed.calls().concat();
        assert_eq!(sent.len(), 3, "{sent:?}");
        assert!(sent.iter().all(|t| !t.contains("secret")));
    });
}
