//! Remove index with a workspace database that is closed: lean, or not open
//! yet after a restart. A closed database is unknown, not empty.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};

use ai::{AiClient, AiError, ChatRequest, Model, Tokens};
use domain::test_support::{cid, msg};
use domain::{MessageId, PersistOp};
use futures::FutureExt as _;
use futures::channel::oneshot;
use futures::future::BoxFuture;
use gpui::{BorrowAppContext as _, Entity, TestAppContext};
use parla::ai_backend::AiClients;
use parla::root_view::SqliteHandle;
use parla::secret_store::{AppSecrets, MemoryKeychain};
use parla::semantic_index::{self, SemanticIndexer, SemanticStore};
use parla::session::StoreHealth;
use parla::workspaces::{Workspaces, WorkspacesHandle};
use settings::{ConfigPaths, SettingsStore, WorkspaceKey};
use store::{
    PendingCursor, PendingText, Store as _, StoreError, VectorHit, VectorIndex, VectorScope,
    VectorStats,
};
use store_sqlite::{DbId, Key, KeySource, MemoryKeySource, SqliteConfig, SqliteStore};

use crate::support::{Env, env, key, settle, settle_until, workspaces};

const IN: &str = r#"{ "ai": { "enabled": true, "opted_in": ["fake/w1"] } }"#;
const OUT: &str = r#"{ "ai": { "enabled": true, "opted_in": [] } }"#;
const RUNNING: &str = r#"{ "ai": { "enabled": true, "opted_in": ["fake/w1"], "model": "llama3.1",
    "embeddings_model": "nomic-embed-text", "semantic_search": true } }"#;

struct Local;

impl AiClient for Local {
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<Model>, AiError>> {
        async { Ok(Vec::new()) }.boxed()
    }
    fn chat(&self, _: ChatRequest) -> BoxFuture<'_, Result<Tokens, AiError>> {
        async { Err(AiError::BadResponse) }.boxed()
    }
    fn embed(&self, _: &str, inputs: Vec<String>) -> BoxFuture<'_, Result<Vec<Vec<f32>>, AiError>> {
        async move { Ok(inputs.iter().map(|_| vec![1.0, 0.0]).collect()) }.boxed()
    }
}

/// Key reads fail while `fail` is set, and count each real database open.
#[derive(Default)]
struct FlakyKeys {
    inner: MemoryKeySource,
    fail: AtomicBool,
    opens: AtomicUsize,
}

impl KeySource for FlakyKeys {
    fn get_or_create(&self, ws: &DbId) -> BoxFuture<'_, Result<Key, StoreError>> {
        if self.fail.load(SeqCst) {
            return Box::pin(async { Err(StoreError::Other("key unavailable".into())) });
        }
        self.opens.fetch_add(1, SeqCst);
        self.inner.get_or_create(ws)
    }

    fn replace(&self, ws: &DbId) -> BoxFuture<'_, Result<Key, StoreError>> {
        self.inner.replace(ws)
    }

    fn delete(&self, ws: &DbId) -> BoxFuture<'_, Result<(), StoreError>> {
        self.inner.delete(ws)
    }
}

/// `w1` holds one vector, its database open.
fn start(cx: &mut TestAppContext, settings: &str) -> (Env, Entity<Workspaces>, WorkspaceKey) {
    let e = env(cx, settings);
    start_env(cx, e)
}

fn start_with_keys(
    cx: &mut TestAppContext,
    settings: &str,
    keys: Arc<FlakyKeys>,
) -> (Env, Entity<Workspaces>, WorkspaceKey) {
    let mut e = env(cx, settings);
    use_keys(cx, &mut e, keys);
    start_env(cx, e)
}

fn use_keys(cx: &mut TestAppContext, e: &mut Env, keys: Arc<FlakyKeys>) {
    e.sqlite.shutdown();
    e.sqlite = SqliteStore::start(
        SqliteConfig {
            dir: e.data.join("store"),
            cache_mb: 8,
        },
        keys,
    );
    let sqlite = e.sqlite.clone();
    cx.update(|cx| cx.set_global(SqliteHandle(sqlite)));
}

fn start_env(cx: &mut TestAppContext, e: Env) -> (Env, Entity<Workspaces>, WorkspaceKey) {
    let w = workspaces(cx, &e);
    let ws = key("w1");
    vector(&e, &ws, "1.000000", "hello");
    connect_semantic(cx, &w, &e);
    (e, w, ws)
}

fn vector(e: &Env, ws: &WorkspaceKey, timestamp: &str, text: &str) {
    let scope = VectorScope::new("nomic-embed-text");
    futures::executor::block_on(async {
        e.sqlite
            .apply(
                ws,
                PersistOp::Messages {
                    conversation: cid("C1"),
                    messages: vec![msg("C1", timestamp, text)],
                },
            )
            .await
            .unwrap();
        let pending = e.sqlite.vectors_pending(ws, &scope, 1).await.unwrap();
        e.sqlite
            .vectors_put(ws, &scope, vec![(pending[0].id.clone(), vec![1.0, 2.0])])
            .await
            .unwrap();
    });
}

fn connect_semantic(cx: &mut TestAppContext, w: &Entity<Workspaces>, e: &Env) {
    let index = Arc::new(e.sqlite.clone());
    let handle = w.clone();
    cx.update(|cx| {
        cx.set_global(WorkspacesHandle(handle));
        cx.set_global(AppSecrets::new(Arc::new(MemoryKeychain::new())));
        cx.set_global(AiClients::new(|_| Ok(Arc::new(Local) as Arc<dyn AiClient>)));
        cx.set_global(SemanticStore {
            index: index.clone(),
            store: index,
        });
    });
}

fn install(cx: &mut TestAppContext) {
    cx.update(semantic_index::install);
    settle(cx);
}

/// What a restart of Parla reads: the indexer's state from nothing.
fn restart(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(SemanticIndexer::default()));
    install(cx);
}

fn save(cx: &mut TestAppContext, e: &Env, settings: &str) {
    reload(cx, e, settings);
    settle(cx);
}

fn reload(cx: &mut TestAppContext, e: &Env, settings: &str) {
    std::fs::write(&ConfigPaths::at(&e.config).settings, settings).unwrap();
    cx.update(|cx| cx.update_global::<SettingsStore, _>(|s, _| s.reload()));
}

fn stored(e: &Env, ws: &WorkspaceKey) -> Result<usize, StoreError> {
    futures::executor::block_on(e.sqlite.vectors_stored(ws)).map(|s| s.indexed)
}

fn bytes(e: &Env, ws: &WorkspaceKey) -> u64 {
    futures::executor::block_on(e.sqlite.vectors_stored(ws))
        .unwrap()
        .bytes
}

fn closed(e: &Env, ws: &WorkspaceKey) -> bool {
    matches!(stored(e, ws), Err(StoreError::Closed))
}

fn lean(cx: &mut TestAppContext, w: &Entity<Workspaces>, e: &Env, ws: &WorkspaceKey) {
    let session = w.read_with(cx, |w, _| w.session(ws)).unwrap();
    session.update(cx, |s, cx| s.set_lean(true, cx));
    settle_until(cx, |_| closed(e, ws));
}

/// The bytes the Settings table shows for `ws`, `None` without a row.
fn row(cx: &mut TestAppContext, ws: &WorkspaceKey) -> Option<u64> {
    cx.update(|cx| {
        cx.global::<SemanticIndexer>()
            .table_rows()
            .iter()
            .find(|r| &r.workspace == ws)
            .map(|r| r.stats.bytes)
    })
}

/// Opens the database the lean session closed and reads what is left.
fn left(e: &Env, ws: &WorkspaceKey) -> usize {
    futures::executor::block_on(e.sqlite.open(ws, Arc::new(domain::NoExtCodec))).unwrap();
    stored(e, ws).unwrap()
}

#[track_caller]
fn offers(cx: &mut TestAppContext, ws: &WorkspaceKey) {
    settle_until(cx, |cx| row(cx, ws).is_some_and(|b| b > 0));
}

/// Waits until a lean workspace's database is closed again. A row on screen
/// does not mean the size reads are over: it can show a size read earlier, and
/// one settings change queues several reads, each opening and closing it.
#[track_caller]
fn closes_again(cx: &mut TestAppContext, e: &Env, ws: &WorkspaceKey) {
    settle(cx);
    settle_until(cx, |_| closed(e, ws));
}

#[track_caller]
fn remove(cx: &mut TestAppContext, e: &Env, ws: &WorkspaceKey) {
    cx.update(|cx| semantic_index::remove_index(ws, cx));
    settle_until(cx, |cx| row(cx, ws).is_none_or(|b| b == 0));
    closes_again(cx, e, ws);
    assert_eq!(left(e, ws), 0, "the vectors are deleted");
}

#[gpui::test]
fn opting_out_a_lean_workspace_still_offers_remove_index(cx: &mut TestAppContext) {
    let (e, w, ws) = start(cx, IN);
    install(cx);
    lean(cx, &w, &e, &ws);
    save(cx, &e, OUT);
    offers(cx, &ws);
    closes_again(cx, &e, &ws);
    remove(cx, &e, &ws);
}

#[gpui::test]
fn one_opt_in_change_opens_a_lean_database_once(cx: &mut TestAppContext) {
    let keys = Arc::new(FlakyKeys::default());
    let (e, w, ws) = start_with_keys(cx, IN, keys.clone());
    let counted = SlowClear::new(e.sqlite.clone(), true);
    let index = Arc::new(counted.clone());
    let store = Arc::new(e.sqlite.clone());
    cx.update(|cx| cx.set_global(SemanticStore { index, store }));
    install(cx);
    // Installing queues two size reads (the workspace list, then the
    // settings). One still waiting would open the database after the reset.
    settle_until(cx, |_| counted.reads.load(SeqCst) >= 2);
    lean(cx, &w, &e, &ws);
    keys.opens.store(0, SeqCst);
    let before = counted.reads.load(SeqCst);

    save(cx, &e, OUT);
    settle_until(cx, |_| counted.reads.load(SeqCst) > before);
    closes_again(cx, &e, &ws);

    assert_eq!(keys.opens.load(SeqCst), 1, "one change, one open");
}

#[gpui::test]
fn opting_out_never_shows_the_size_cached_before_the_change(cx: &mut TestAppContext) {
    let (e, _w, ws) = start(cx, IN);
    install(cx);
    let old = bytes(&e, &ws);
    vector(&e, &ws, "2.000000", "world");
    let current = bytes(&e, &ws);
    assert!(current > old, "the stored size changed");

    reload(cx, &e, OUT);
    assert_ne!(
        row(cx, &ws),
        Some(old),
        "the row must wait for a new read, not show the cached size"
    );
    offers(cx, &ws);
    assert_eq!(row(cx, &ws), Some(current));
}

/// A start whose store open fails over vectors from an earlier run; the key
/// works again afterwards.
fn start_with_a_failed_open(cx: &mut TestAppContext) -> (Env, Entity<Workspaces>, WorkspaceKey) {
    let mut e = env(cx, IN);
    let ws = key("w1");
    let keys = Arc::new(FlakyKeys::default());
    use_keys(cx, &mut e, keys.clone());
    // Vectors from an earlier run, then a start whose open fails.
    futures::executor::block_on(e.sqlite.open(&ws, Arc::new(domain::NoExtCodec))).unwrap();
    vector(&e, &ws, "1.000000", "hello");
    futures::executor::block_on(e.sqlite.close(&ws)).unwrap();
    keys.fail.store(true, SeqCst);
    let w = workspaces(cx, &e);
    connect_semantic(cx, &w, &e);
    let session = w.read_with(cx, |w, _| w.session(&ws)).unwrap();
    session.read_with(cx, |s, _| {
        assert_eq!(s.store_health(), StoreHealth::Unavailable)
    });
    install(cx);
    keys.fail.store(false, SeqCst);
    (e, w, ws)
}

#[gpui::test]
fn a_lean_workspace_closes_a_size_read_after_an_initial_open_failure(cx: &mut TestAppContext) {
    let (e, w, ws) = start_with_a_failed_open(cx);
    lean(cx, &w, &e, &ws);
    cx.update(semantic_index::refresh_stats);
    offers(cx, &ws);
    closes_again(cx, &e, &ws);
}

#[gpui::test]
fn going_lean_closes_a_database_a_size_read_opened_after_a_failed_start(cx: &mut TestAppContext) {
    let (e, w, ws) = start_with_a_failed_open(cx);
    cx.update(semantic_index::refresh_stats);
    offers(cx, &ws);
    lean(cx, &w, &e, &ws);
}

#[gpui::test]
fn a_restart_before_the_database_opened_offers_remove_index(cx: &mut TestAppContext) {
    let (e, _w, ws) = start(cx, OUT);
    futures::executor::block_on(e.sqlite.close(&ws)).unwrap();
    install(cx);
    offers(cx, &ws);
}

#[gpui::test]
fn a_restart_of_a_lean_workspace_offers_remove_index(cx: &mut TestAppContext) {
    let (e, w, ws) = start(cx, OUT);
    lean(cx, &w, &e, &ws);
    restart(cx);
    offers(cx, &ws);
    remove(cx, &e, &ws);
}

#[gpui::test]
fn remove_index_after_the_workspace_went_lean_deletes_the_vectors(cx: &mut TestAppContext) {
    let (e, w, ws) = start(cx, OUT);
    install(cx);
    offers(cx, &ws);
    lean(cx, &w, &e, &ws);
    remove(cx, &e, &ws);
}

#[gpui::test]
fn remove_index_deletes_a_lean_opted_in_workspaces_vectors(cx: &mut TestAppContext) {
    let (e, w, ws) = start(cx, IN);
    lean(cx, &w, &e, &ws);
    install(cx);
    cx.update(semantic_index::refresh_stats);
    offers(cx, &ws);
    remove(cx, &e, &ws);
}

#[gpui::test]
fn remove_index_with_the_indexer_running_reaches_a_lean_workspace(cx: &mut TestAppContext) {
    let (e, w, ws) = start(cx, RUNNING);
    install(cx);
    offers(cx, &ws);
    lean(cx, &w, &e, &ws);
    remove(cx, &e, &ws);
}

/// Waits until Remove index has ended: its clear runs on the store's own
/// thread, which a busy machine can take longer to answer than `settle` gives.
#[track_caller]
fn removal_ends(cx: &mut TestAppContext, ws: &WorkspaceKey) {
    settle_until(cx, |cx| state(cx, ws).as_deref() != Some("Removing"));
}

#[gpui::test]
fn a_failed_removal_keeps_the_row_and_says_so(cx: &mut TestAppContext) {
    let (e, _w, ws) = start(cx, OUT);
    install(cx);
    offers(cx, &ws);
    e.sqlite.shutdown();
    cx.update(|cx| semantic_index::remove_index(&ws, cx));
    removal_ends(cx, &ws);
    let state = cx.update(|cx| {
        cx.global::<SemanticIndexer>()
            .table_rows()
            .into_iter()
            .find(|r| r.workspace == ws)
            .map(|r| (r.stats.bytes > 0, format!("{:?}", r.state)))
    });
    assert_eq!(state, Some((true, "RemoveFailed".into())));
}

fn state(cx: &mut TestAppContext, ws: &WorkspaceKey) -> Option<String> {
    cx.update(|cx| {
        cx.global::<SemanticIndexer>()
            .table_rows()
            .into_iter()
            .find(|r| &r.workspace == ws)
            .map(|r| format!("{:?}", r.state))
    })
}

/// The store, with its next `vectors_put` held until released. A clear that
/// starts while the batch is held releases it and waits for it, so the batch
/// lands while the database is still open for the removal.
#[derive(Clone)]
struct Held {
    inner: SqliteStore,
    held: Arc<AtomicBool>,
    hold: Arc<Mutex<Option<oneshot::Receiver<()>>>>,
    release: Arc<Mutex<Option<oneshot::Sender<()>>>>,
    stored: Arc<Mutex<Option<oneshot::Receiver<()>>>>,
    done: Arc<Mutex<Option<oneshot::Sender<()>>>>,
}

impl Held {
    fn new(inner: SqliteStore) -> Self {
        let (release, hold) = oneshot::channel();
        let (done, stored) = oneshot::channel();
        Self {
            inner,
            held: Arc::default(),
            hold: Arc::new(Mutex::new(Some(hold))),
            release: Arc::new(Mutex::new(Some(release))),
            stored: Arc::new(Mutex::new(Some(stored))),
            done: Arc::new(Mutex::new(Some(done))),
        }
    }

    fn release(&self) {
        if let Some(release) = self.release.lock().unwrap().take() {
            let _ = release.send(());
        }
    }
}

impl VectorIndex for Held {
    fn vectors_pending_after(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
        limit: usize,
        after: Option<&PendingCursor>,
    ) -> BoxFuture<'_, Result<Vec<PendingText>, StoreError>> {
        self.inner.vectors_pending_after(ws, scope, limit, after)
    }
    fn vectors_put(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
        rows: Vec<(MessageId, Vec<f32>)>,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        let (ws, scope) = (ws.clone(), scope.clone());
        async move {
            let hold = self.hold.lock().unwrap().take();
            if let Some(hold) = hold {
                self.held.store(true, SeqCst);
                let _ = hold.await;
            }
            let put = self.inner.vectors_put(&ws, &scope, rows).await;
            if let Some(done) = self.done.lock().unwrap().take() {
                let _ = done.send(());
            }
            put
        }
        .boxed()
    }
    fn vectors_stats(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
    ) -> BoxFuture<'_, Result<VectorStats, StoreError>> {
        self.inner.vectors_stats(ws, scope)
    }
    fn vectors_stored(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<VectorStats, StoreError>> {
        self.inner.vectors_stored(ws)
    }
    fn vectors_nearest(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
        query: Vec<f32>,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<VectorHit>, StoreError>> {
        self.inner.vectors_nearest(ws, scope, query, limit)
    }
    fn vectors_clear(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<(), StoreError>> {
        let ws = ws.clone();
        async move {
            self.inner.vectors_clear(&ws).await?;
            let unreleased = self.release.lock().unwrap().is_some();
            let stored = self.stored.lock().unwrap().take();
            if let Some(stored) = stored
                && unreleased
            {
                self.release();
                let _ = stored.await;
            }
            Ok(())
        }
        .boxed()
    }
}

#[gpui::test]
fn a_batch_still_being_stored_does_not_outlive_remove_index(cx: &mut TestAppContext) {
    let (e, w, ws) = start(cx, RUNNING);
    futures::executor::block_on(e.sqlite.apply(
        &ws,
        PersistOp::Messages {
            conversation: cid("C1"),
            messages: vec![msg("C1", "2.000000", "world")],
        },
    ))
    .unwrap();
    let held = Held::new(e.sqlite.clone());
    let index = Arc::new(held.clone());
    let store = Arc::new(e.sqlite.clone());
    cx.update(|cx| cx.set_global(SemanticStore { index, store }));
    install(cx);
    settle_until(cx, |_| held.held.load(SeqCst));
    offers(cx, &ws);
    lean(cx, &w, &e, &ws);

    cx.update(|cx| semantic_index::remove_index(&ws, cx));
    settle(cx);
    held.release();
    settle_until(cx, |cx| row(cx, &ws).is_none_or(|b| b == 0));
    settle(cx);
    assert_eq!(left(&e, &ws), 0, "vectors left behind a removal showing 0");
}

/// The store, with every `vectors_clear` held after it cleared until released:
/// the rows must say Removing while the clear runs. It also counts the size
/// reads that have ended.
#[derive(Clone)]
struct SlowClear {
    inner: SqliteStore,
    cleared: Arc<AtomicBool>,
    gate: Arc<Mutex<Option<oneshot::Receiver<()>>>>,
    release: Arc<Mutex<Option<oneshot::Sender<()>>>>,
    /// Hold after the clear (true) or before it (false).
    after_clear: bool,
    reads: Arc<AtomicUsize>,
}

impl SlowClear {
    fn new(inner: SqliteStore, after_clear: bool) -> Self {
        let (release, gate) = oneshot::channel();
        Self {
            inner,
            cleared: Arc::default(),
            gate: Arc::new(Mutex::new(Some(gate))),
            release: Arc::new(Mutex::new(Some(release))),
            after_clear,
            reads: Arc::default(),
        }
    }

    fn release(&self) {
        if let Some(release) = self.release.lock().unwrap().take() {
            let _ = release.send(());
        }
    }
}

impl VectorIndex for SlowClear {
    fn vectors_pending_after(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
        limit: usize,
        after: Option<&PendingCursor>,
    ) -> BoxFuture<'_, Result<Vec<PendingText>, StoreError>> {
        self.inner.vectors_pending_after(ws, scope, limit, after)
    }
    fn vectors_put(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
        rows: Vec<(MessageId, Vec<f32>)>,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        self.inner.vectors_put(ws, scope, rows)
    }
    fn vectors_stats(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
    ) -> BoxFuture<'_, Result<VectorStats, StoreError>> {
        let read = self.inner.vectors_stats(ws, scope);
        read.inspect(|_| _ = self.reads.fetch_add(1, SeqCst))
            .boxed()
    }
    fn vectors_stored(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<VectorStats, StoreError>> {
        let read = self.inner.vectors_stored(ws);
        read.inspect(|_| _ = self.reads.fetch_add(1, SeqCst))
            .boxed()
    }
    fn vectors_nearest(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
        query: Vec<f32>,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<VectorHit>, StoreError>> {
        self.inner.vectors_nearest(ws, scope, query, limit)
    }
    fn vectors_clear(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<(), StoreError>> {
        let ws = ws.clone();
        let mut gate = self.gate.lock().unwrap().take();
        let cleared = self.cleared.clone();
        let after = self.after_clear;
        async move {
            if !after && let Some(gate) = gate.take() {
                cleared.store(true, SeqCst);
                let _ = gate.await;
            }
            self.inner.vectors_clear(&ws).await?;
            if let Some(gate) = gate.take() {
                cleared.store(true, SeqCst);
                let _ = gate.await;
            }
            Ok(())
        }
        .boxed()
    }
}

#[gpui::test]
fn remove_index_shows_removing_on_an_open_workspace_until_the_clear_ends(cx: &mut TestAppContext) {
    let (e, _w, ws) = start(cx, RUNNING);
    let slow = SlowClear::new(e.sqlite.clone(), true);
    let index = Arc::new(slow.clone());
    let store = Arc::new(e.sqlite.clone());
    cx.update(|cx| cx.set_global(SemanticStore { index, store }));
    install(cx);
    offers(cx, &ws);
    settle(cx);
    cx.update(|cx| semantic_index::remove_index(&ws, cx));
    assert_eq!(state(cx, &ws).as_deref(), Some("Removing"));
    settle_until(cx, |_| slow.cleared.load(SeqCst));
    assert_eq!(
        state(cx, &ws).as_deref(),
        Some("Removing"),
        "still removing while the clear runs"
    );
    slow.release();
    settle_until(cx, |cx| state(cx, &ws).as_deref() == Some("Paused"));
    assert_eq!(row(cx, &ws), Some(0), "the cleared row shows no bytes");
    assert_eq!(left(&e, &ws), 0);
}

#[gpui::test]
fn remove_index_shows_removing_on_a_lean_workspace_until_the_clear_ends(cx: &mut TestAppContext) {
    let (e, w, ws) = start(cx, RUNNING);
    futures::executor::block_on(e.sqlite.apply(
        &ws,
        PersistOp::Messages {
            conversation: cid("C1"),
            messages: vec![msg("C1", "2.000000", "world")],
        },
    ))
    .unwrap();
    let held = Held::new(e.sqlite.clone());
    let index = Arc::new(held.clone());
    let store = Arc::new(e.sqlite.clone());
    cx.update(|cx| cx.set_global(SemanticStore { index, store }));
    install(cx);
    settle_until(cx, |_| held.held.load(SeqCst));
    offers(cx, &ws);
    lean(cx, &w, &e, &ws);
    cx.update(|cx| semantic_index::remove_index(&ws, cx));
    assert_eq!(state(cx, &ws).as_deref(), Some("Removing"));
    settle(cx);
    assert_eq!(
        state(cx, &ws).as_deref(),
        Some("Removing"),
        "still removing while the batch in flight is held"
    );
    held.release();
    settle_until(cx, |cx| state(cx, &ws).as_deref() == Some("Paused"));
    assert_eq!(row(cx, &ws), Some(0), "the cleared row shows no bytes");
    assert_eq!(left(&e, &ws), 0);
}

#[gpui::test]
fn stopping_the_indexer_finishes_a_removal_handed_to_it(cx: &mut TestAppContext) {
    let (e, _w, ws) = start(cx, RUNNING);
    // The clear is held before it deletes anything.
    let slow = SlowClear::new(e.sqlite.clone(), false);
    let index = Arc::new(slow.clone());
    let store = Arc::new(e.sqlite.clone());
    cx.update(|cx| cx.set_global(SemanticStore { index, store }));
    install(cx);
    offers(cx, &ws);
    settle(cx);
    cx.update(|cx| semantic_index::remove_index(&ws, cx));
    settle_until(cx, |_| slow.cleared.load(SeqCst));
    assert_eq!(state(cx, &ws).as_deref(), Some("Removing"));
    // Switching semantic search off stops the indexer before its report.
    save(cx, &e, IN);
    removal_ends(cx, &ws);
    assert_eq!(left(&e, &ws), 0, "the vectors are deleted");
    slow.release();
    settle(cx);
}

#[gpui::test]
fn a_failed_client_start_still_clears_a_removal(cx: &mut TestAppContext) {
    let (e, _w, ws) = start(cx, RUNNING);
    cx.update(|cx| cx.set_global(AiClients::new(|_| Err(AiError::BadResponse))));
    install(cx);
    settle_until(cx, |cx| {
        state(cx, &ws).is_some_and(|s| s.starts_with("Failed"))
    });
    cx.update(|cx| semantic_index::remove_index(&ws, cx));
    removal_ends(cx, &ws);
    assert_eq!(left(&e, &ws), 0, "the vectors are deleted");
}

#[gpui::test]
fn resume_during_a_lean_removal_does_not_start_a_batch(cx: &mut TestAppContext) {
    let (e, w, ws) = start(cx, RUNNING);
    let slow = SlowClear::new(e.sqlite.clone(), true);
    let index = Arc::new(slow.clone());
    let store = Arc::new(e.sqlite.clone());
    cx.update(|cx| cx.set_global(SemanticStore { index, store }));
    install(cx);
    offers(cx, &ws);
    settle(cx);
    // Stored without a wake: the indexer only sees it on the next wake.
    futures::executor::block_on(e.sqlite.apply(
        &ws,
        PersistOp::Messages {
            conversation: cid("C1"),
            messages: vec![msg("C1", "2.000000", "world")],
        },
    ))
    .unwrap();
    lean(cx, &w, &e, &ws);
    cx.update(|cx| semantic_index::remove_index(&ws, cx));
    settle_until(cx, |_| slow.cleared.load(SeqCst));
    assert_eq!(state(cx, &ws).as_deref(), Some("Removing"));
    // Resume lands between the hold and the end of the clear.
    cx.update(|cx| semantic_index::set_paused(&ws, false, cx));
    cx.update(|cx| {
        cx.default_global::<parla::semantic_index::SemanticWake>()
            .0
            .messages(&ws)
    });
    settle(cx);
    slow.release();
    settle_until(cx, |cx| state(cx, &ws).as_deref() == Some("Paused"));
    assert!(
        cx.update(|cx| cx.global::<SemanticIndexer>().is_paused(&ws)),
        "Resume was ignored while removing"
    );
    assert_eq!(row(cx, &ws), Some(0));
    assert_eq!(left(&e, &ws), 0, "a new batch landed after the clear");
}

#[gpui::test]
fn an_old_removal_error_goes_when_the_workspace_is_opted_in_or_added_again(
    cx: &mut TestAppContext,
) {
    let (e, _w, ws) = start(cx, IN);
    install(cx);
    cx.update(semantic_index::refresh_stats);
    offers(cx, &ws);
    e.sqlite.shutdown();
    let fail = |cx: &mut TestAppContext| {
        cx.update(|cx| semantic_index::remove_index(&ws, cx));
        removal_ends(cx, &ws);
        assert_eq!(state(cx, &ws).as_deref(), Some("RemoveFailed"));
    };

    fail(cx);
    save(cx, &e, OUT);
    save(cx, &e, IN);
    assert_ne!(state(cx, &ws).as_deref(), Some("RemoveFailed"), "opted in");

    fail(cx);
    cx.update(|cx| semantic_index::set_workspaces(Vec::new(), cx));
    let list = vec![(ws.clone(), "Northwind".to_owned())];
    cx.update(|cx| semantic_index::set_workspaces(list, cx));
    settle(cx);
    assert_ne!(
        state(cx, &ws).as_deref(),
        Some("RemoveFailed"),
        "added again"
    );
}

#[gpui::test]
fn a_lean_workspace_shows_its_size_after_an_indexer_restart(cx: &mut TestAppContext) {
    let (e, w, ws) = start(cx, RUNNING);
    install(cx);
    offers(cx, &ws);
    lean(cx, &w, &e, &ws);
    cx.update(semantic_index::restart);
    settle(cx);
    offers(cx, &ws);
    closes_again(cx, &e, &ws);
}
