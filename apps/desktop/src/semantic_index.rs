//! Semantic search's index: while Settings › AI › Semantic search is on
//! (AI on, an embeddings model chosen, a cloud provider only with its
//! consent, a workspace opted in) and the app runs, the indexer embeds each
//! opted-in workspace's stored
//! messages, newest first, in batches of [`BATCH`] texts, one request at a
//! time, and keeps the vectors in the workspace's encrypted store
//! ([`store::VectorIndex`], bounded to the newest [`store::VECTOR_CAP`]
//! messages). Direct messages are skipped when they are withheld from the
//! model. Event driven: once a workspace is done the indexer waits for
//! a [`Wake`] (new messages persisted, Resume, the workspace list) and never
//! polls. Pause holds a workspace between batches, until Resume or the next
//! launch. Off, nothing runs and message arrival only reads one flag
//! ([`WakeSlot::messages`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use ai::{AiClient, AiError};
use domain::ConversationKind;
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures::channel::oneshot;
use gpui::{App, AppContext as _, AsyncApp, Entity, Global, Task};
use settings::{AiProvider, AiSettings, SettingsStore, WorkspaceKey};
use store::vectors::ROW_OVERHEAD_BYTES;
use store::{PendingCursor, Store, StoreError, VectorIndex, VectorScope, VectorStats};

use crate::ai_backend;
use crate::secret_store::AppSecrets;
use crate::session::WorkspaceSession;
use crate::workspaces::WorkspacesHandle;

/// Texts per embeddings request.
pub const BATCH: usize = 32;
/// Longest text sent for one message, in characters.
pub const MAX_TEXT_CHARS: usize = 2_000;

/// Why the indexer should look again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wake {
    /// Messages of the workspace were stored (or edited).
    Messages(WorkspaceKey),
    Pause(WorkspaceKey),
    /// Remove index: pause the workspace and delete its vectors, in the
    /// indexer's own task so a batch in flight is stored first, then cleared.
    Remove(WorkspaceKey),
    /// Pause, then drop the [`Ack`]: no batch of the workspace is in flight
    /// any more, so the sender may clear what it stored.
    Hold(WorkspaceKey, Ack),
    Resume(WorkspaceKey),
    /// The signed-in workspaces now.
    Workspaces(Vec<WorkspaceKey>),
}

/// Dropped by the indexer once it holds a workspace (or when the indexer
/// ends); the receiver then resolves.
#[derive(Clone, Debug)]
pub struct Ack(Arc<oneshot::Sender<()>>);

impl PartialEq for Ack {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Ack {}

pub use settings_window::{IndexState, WorkspaceIndex};

/// One workspace's progress, as the indexer reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub workspace: WorkspaceKey,
    pub stats: VectorStats,
    pub state: IndexState,
    /// A Remove index whose clear just finished: the report that ends it.
    pub removed: bool,
}

/// What the indexer works with.
pub struct Indexer {
    pub index: Arc<dyn VectorIndex>,
    pub client: Arc<dyn AiClient>,
    pub scope: VectorScope,
    pub batch: usize,
    /// Set when direct messages are withheld from the model: the store that
    /// says which conversations are channels. Nothing else is embedded.
    pub no_dms: Option<Arc<dyn Store>>,
}

/// Lets other tasks run between two batches.
async fn yield_now() {
    let mut yielded = false;
    futures::future::poll_fn(|cx| {
        if yielded {
            std::task::Poll::Ready(())
        } else {
            yielded = true;
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        }
    })
    .await
}

/// The indexer loop: works through `workspaces` one at a time until each is
/// done, then waits for a wake. Ends when every [`Wake`] sender is gone.
pub async fn run(
    ix: Indexer,
    workspaces: Vec<WorkspaceKey>,
    mut paused: HashSet<WorkspaceKey>,
    mut wakes: UnboundedReceiver<Wake>,
    report: UnboundedSender<Report>,
) {
    let mut known = workspaces.clone();
    let mut dirty: VecDeque<WorkspaceKey> = workspaces.into_iter().collect();
    let mut last_first: Option<domain::MessageId> = None;
    // Workspaces whose current walk has embedded something.
    let mut embedded: HashSet<WorkspaceKey> = HashSet::new();
    // Where each workspace's walk over its pending rows stands, and the
    // progress shown while it runs (exact stats are read when a walk starts
    // and when it ends, not after every batch).
    let mut cursors: HashMap<WorkspaceKey, PendingCursor> = HashMap::new();
    let mut progress: HashMap<WorkspaceKey, VectorStats> = HashMap::new();
    let send = |ws: &WorkspaceKey, stats: VectorStats, state: IndexState, removed: bool| {
        let _ = report.unbounded_send(Report {
            workspace: ws.clone(),
            stats,
            state,
            removed,
        });
    };
    let clear = |ws: WorkspaceKey| {
        let index = ix.index.clone();
        async move {
            let cleared = index.vectors_clear(&ws).await.is_ok();
            if !cleared {
                crate::log::warn("semantic index removal failed");
            }
            cleared
        }
    };
    let stats = |ws: WorkspaceKey| {
        let index = ix.index.clone();
        let scope = ix.scope.clone();
        async move { index.vectors_stats(&ws, &scope).await.unwrap_or_default() }
    };
    for ws in &known {
        let state = if paused.contains(ws) {
            IndexState::Paused
        } else {
            IndexState::Waiting
        };
        send(ws, stats(ws.clone()).await, state, false);
    }
    loop {
        // Take every wake that arrived, without waiting.
        let mut closed = false;
        loop {
            match wakes.try_recv() {
                Ok(w) => {
                    // A wake that restarts the walk (vectors removed, messages
                    // stored or edited): the same first row is not a stall.
                    if !matches!(w, Wake::Pause(_)) {
                        last_first = None;
                    }
                    apply(
                        w,
                        &mut known,
                        &mut paused,
                        &mut dirty,
                        &mut cursors,
                        &send,
                        &stats,
                        &clear,
                    )
                    .await;
                }
                Err(futures::channel::mpsc::TryRecvError::Closed) => {
                    closed = true;
                    break;
                }
                Err(futures::channel::mpsc::TryRecvError::Empty) => break,
            }
        }
        if closed {
            return;
        }
        let next = dirty
            .iter()
            .position(|ws| !paused.contains(ws) && known.contains(ws));
        let Some(at) = next else {
            match wakes.next().await {
                Some(w) => {
                    // A wake that restarts the walk (vectors removed, messages
                    // stored or edited): the same first row is not a stall.
                    if !matches!(w, Wake::Pause(_)) {
                        last_first = None;
                    }
                    apply(
                        w,
                        &mut known,
                        &mut paused,
                        &mut dirty,
                        &mut cursors,
                        &send,
                        &stats,
                        &clear,
                    )
                    .await
                }
                None => return,
            }
            continue;
        };
        let ws = dirty[at].clone();
        let after = cursors.get(&ws).cloned();
        let pending = match ix
            .index
            .vectors_pending_after(&ws, &ix.scope, ix.batch, after.as_ref())
            .await
        {
            Ok(p) => p,
            Err(_) => {
                // The store is closed (lean mode, a lock): the next wake.
                dirty.remove(at);
                send(&ws, VectorStats::default(), IndexState::Waiting, false);
                continue;
            }
        };
        if after.is_none() {
            embedded.remove(&ws);
        }
        if pending.is_empty() && after.is_some() && embedded.remove(&ws) {
            // The walk reached the end: look once more from the newest
            // before calling it done, in case a wake was missed.
            cursors.remove(&ws);
            continue;
        }
        if pending.is_empty() {
            last_first = None;
            cursors.remove(&ws);
            progress.remove(&ws);
            dirty.remove(at);
            send(&ws, stats(ws.clone()).await, IndexState::Done, false);
            continue;
        }
        let walked = pending.last().map(|p| p.cursor.clone());
        let pending = match &ix.no_dms {
            None => pending,
            Some(store) => match store.conversations(&ws).await {
                Ok(list) => {
                    // A conversation of unknown kind could be a DM.
                    let channels: HashSet<_> = list
                        .into_iter()
                        .filter(|c| {
                            matches!(
                                c.kind,
                                ConversationKind::Channel | ConversationKind::PrivateChannel
                            )
                        })
                        .map(|c| c.id)
                        .collect();
                    pending
                        .into_iter()
                        .filter(|p| channels.contains(&p.id.conversation))
                        .collect()
                }
                Err(_) => {
                    dirty.remove(at);
                    send(&ws, VectorStats::default(), IndexState::Waiting, false);
                    continue;
                }
            },
        };
        if after.is_none() {
            progress.insert(ws.clone(), stats(ws.clone()).await);
        }
        if pending.is_empty() {
            if let Some(c) = walked {
                cursors.insert(ws.clone(), c);
            }
            yield_now().await;
            continue;
        }
        // A walk from the newest that starts on the same unindexed message
        // as the last one means the store kept nothing: stop rather than
        // embed it over and over. (Within a walk the cursor moves on.)
        let first = pending.first().map(|p| p.id.clone());
        let starts_walk = !embedded.contains(&ws);
        if starts_walk && first.is_some() && first == last_first {
            dirty.remove(at);
            cursors.remove(&ws);
            progress.remove(&ws);
            let failed = IndexState::Failed(AiError::BadResponse);
            send(&ws, stats(ws.clone()).await, failed, false);
            last_first = None;
            continue;
        }
        let texts: Vec<String> = pending
            .iter()
            .map(|p| p.text.chars().take(MAX_TEXT_CHARS).collect())
            .collect();
        let vectors = match ix.client.embed(&ix.scope.model, texts).await {
            Ok(v) if v.len() == pending.len() => v,
            Ok(_) => Vec::new(),
            Err(e) => {
                dirty.remove(at);
                cursors.remove(&ws);
                progress.remove(&ws);
                send(&ws, stats(ws.clone()).await, IndexState::Failed(e), false);
                continue;
            }
        };
        if vectors.is_empty() {
            dirty.remove(at);
            cursors.remove(&ws);
            progress.remove(&ws);
            let failed = IndexState::Failed(AiError::BadResponse);
            send(&ws, stats(ws.clone()).await, failed, false);
            continue;
        }
        let added: u64 = pending
            .iter()
            .zip(&vectors)
            .map(|(p, v)| {
                (v.len() * 4 + p.id.conversation.0.len() + p.id.ts.0.len()) as u64
                    + ROW_OVERHEAD_BYTES
            })
            .sum();
        let count = pending.len();
        let rows = pending.into_iter().map(|p| p.id).zip(vectors).collect();
        if let Err(e) = ix.index.vectors_put(&ws, &ix.scope, rows).await {
            dirty.remove(at);
            cursors.remove(&ws);
            progress.remove(&ws);
            let state = match e {
                StoreError::Closed => IndexState::Waiting,
                _ => IndexState::Failed(AiError::BadResponse),
            };
            send(&ws, VectorStats::default(), state, false);
            continue;
        }
        if starts_walk {
            last_first = first;
        }
        embedded.insert(ws.clone());
        if let Some(c) = walked {
            cursors.insert(ws.clone(), c);
        }
        let shown = progress.entry(ws.clone()).or_default();
        shown.indexed = (shown.indexed + count).min(shown.total);
        shown.bytes += added;
        send(&ws, *shown, IndexState::Indexing, false);
        yield_now().await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn apply<S, F, C, G>(
    w: Wake,
    known: &mut Vec<WorkspaceKey>,
    paused: &mut HashSet<WorkspaceKey>,
    dirty: &mut VecDeque<WorkspaceKey>,
    cursors: &mut HashMap<WorkspaceKey, PendingCursor>,
    send: &impl Fn(&WorkspaceKey, VectorStats, IndexState, bool),
    stats: &S,
    clear: &C,
) where
    S: Fn(WorkspaceKey) -> F,
    F: std::future::Future<Output = VectorStats>,
    C: Fn(WorkspaceKey) -> G,
    G: std::future::Future<Output = bool>,
{
    let mark = |dirty: &mut VecDeque<WorkspaceKey>, ws: WorkspaceKey| {
        if !dirty.contains(&ws) {
            dirty.push_back(ws);
        }
    };
    match w {
        Wake::Messages(ws) => {
            cursors.remove(&ws);
            mark(dirty, ws);
        }
        Wake::Resume(ws) => {
            cursors.remove(&ws);
            paused.remove(&ws);
            send(&ws, stats(ws.clone()).await, IndexState::Waiting, false);
            mark(dirty, ws);
        }
        Wake::Remove(ws) => {
            cursors.remove(&ws);
            paused.insert(ws.clone());
            dirty.retain(|d| d != &ws);
            let state = if clear(ws.clone()).await {
                IndexState::Paused
            } else {
                IndexState::RemoveFailed
            };
            send(&ws, stats(ws.clone()).await, state, true);
        }
        Wake::Hold(ws, _ack) => {
            cursors.remove(&ws);
            paused.insert(ws.clone());
            dirty.retain(|d| d != &ws);
            // All zero: the sizes already known stay until they are cleared.
            send(&ws, VectorStats::default(), IndexState::Paused, false);
        }
        Wake::Pause(ws) => {
            paused.insert(ws.clone());
            send(&ws, stats(ws.clone()).await, IndexState::Paused, false);
        }
        Wake::Workspaces(list) => {
            cursors.clear();
            for ws in &list {
                if !known.contains(ws) {
                    mark(dirty, ws.clone());
                }
            }
            *known = list;
        }
    }
}

/// Where stored messages report themselves to the indexer. Off (the
/// default, and whenever indexing is off) [`Self::messages`] reads one
/// flag and returns.
#[derive(Default)]
pub struct WakeSlot {
    on: AtomicBool,
    tx: Mutex<Option<UnboundedSender<Wake>>>,
}

impl WakeSlot {
    /// Whether the indexer listens (indexing on).
    pub fn is_on(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    /// Messages of `ws` were stored.
    pub fn messages(&self, ws: &WorkspaceKey) {
        if !self.on.load(Ordering::Relaxed) {
            return;
        }
        if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.unbounded_send(Wake::Messages(ws.clone()));
        }
    }

    pub fn connect(&self, tx: UnboundedSender<Wake>) {
        *self.tx.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        self.on.store(true, Ordering::Relaxed);
    }

    pub fn disconnect(&self) {
        self.on.store(false, Ordering::Relaxed);
        self.tx.lock().unwrap_or_else(|e| e.into_inner()).take();
    }

    fn send(&self, w: Wake) -> bool {
        if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            tx.unbounded_send(w).is_ok()
        } else {
            false
        }
    }
}

/// The app's wake slot; sessions take a clone when they start persisting.
#[derive(Clone, Default)]
pub struct SemanticWake(pub Arc<WakeSlot>);

impl Global for SemanticWake {}

/// The store the index lives in: the app's SQLite store, or a test's.
#[derive(Clone)]
pub struct SemanticStore {
    pub index: Arc<dyn VectorIndex>,
    pub store: Arc<dyn Store>,
}

impl Global for SemanticStore {}

/// Whether `s` allows indexing, and with which model: AI and Semantic
/// search on, an embeddings model chosen, a provider with an embeddings API
/// (not Anthropic), and a cloud provider's consent given.
pub fn wanted(s: &AiSettings) -> Option<String> {
    let model = s.embeddings_model.clone().filter(|m| !m.is_empty())?;
    (s.enabled
        && !s.opted_in.is_empty()
        && s.semantic_search
        && s.provider != AiProvider::Anthropic
        && s.has_consent(s.provider))
    .then_some(model)
}

/// What a running indexer was started for; a change restarts it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RunKey {
    provider: AiProvider,
    endpoint: String,
    model: String,
    opted_in: Vec<String>,
    withholds_dms: bool,
}

struct Running {
    key: RunKey,
    _task: Task<()>,
    /// Set when the client could not be made: nobody reads its wakes.
    failed: Arc<AtomicBool>,
}

/// The app's indexer: its progress per workspace and its controls.
#[derive(Default)]
pub struct SemanticIndexer {
    /// Signed-in workspaces and their names, in the app's order.
    signed_in: Vec<(WorkspaceKey, String)>,
    /// `ai.opted_in` as last synced.
    opted_in: Vec<String>,
    /// The signed-in workspaces that opted in: the ones indexed and shown.
    workspaces: Vec<(WorkspaceKey, String)>,
    progress: HashMap<WorkspaceKey, (VectorStats, IndexState)>,
    /// What is still stored for workspaces that are not opted in.
    opted_out: HashMap<WorkspaceKey, VectorStats>,
    /// Workspaces whose Remove index is still clearing.
    removing: HashSet<WorkspaceKey>,
    /// Removals handed to the running indexer, waiting for its report.
    handed: HashSet<WorkspaceKey>,
    /// Workspaces whose last Remove index failed.
    remove_failed: HashSet<WorkspaceKey>,
    /// One database is opened and closed at a time (see [`with_database`]).
    db_turn: Arc<futures::lock::Mutex<()>>,
    /// Paused this session (Pause, Remove index).
    paused: HashSet<WorkspaceKey>,
    running: Option<Running>,
    /// Ask anyway was chosen: Ask answers with the keyword tools until the
    /// index is complete.
    ask_anyway: bool,
    _subs: Vec<gpui::Subscription>,
}

impl Global for SemanticIndexer {}

impl SemanticIndexer {
    /// Recomputes the workspaces indexed; true when they changed.
    fn narrow(&mut self) -> bool {
        let workspaces: Vec<(WorkspaceKey, String)> = self
            .signed_in
            .iter()
            .filter(|(k, _)| self.opted_in.contains(&k.to_string()))
            .cloned()
            .collect();
        if self.workspaces == workspaces {
            return false;
        }
        self.progress
            .retain(|k, _| workspaces.iter().any(|(w, _)| w == k));
        self.workspaces = workspaces;
        true
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Every workspace, with its progress.
    pub fn rows(&self) -> Vec<WorkspaceIndex> {
        self.workspaces
            .iter()
            .map(|(ws, name)| {
                let (stats, state) = self.progress.get(ws).cloned().unwrap_or((
                    VectorStats::default(),
                    if self.paused.contains(ws) {
                        IndexState::Paused
                    } else {
                        IndexState::Waiting
                    },
                ));
                WorkspaceIndex {
                    workspace: ws.clone(),
                    name: name.clone(),
                    stats,
                    state,
                }
            })
            .collect()
    }

    /// The rows of the Settings table: [`rows`](Self::rows), then the
    /// workspaces not opted in that still have vectors to remove.
    pub fn table_rows(&self) -> Vec<WorkspaceIndex> {
        let mut rows = self.rows();
        rows.extend(
            self.signed_in
                .iter()
                .filter(|(ws, _)| !self.opted_in.contains(&ws.to_string()))
                .filter_map(|(ws, name)| {
                    Some(WorkspaceIndex {
                        workspace: ws.clone(),
                        name: name.clone(),
                        stats: *self.opted_out.get(ws)?,
                        state: IndexState::Waiting,
                    })
                }),
        );
        for r in &mut rows {
            if self.removing.contains(&r.workspace) {
                r.state = IndexState::Removing;
            } else if self.remove_failed.contains(&r.workspace) {
                r.state = IndexState::RemoveFailed;
            }
        }
        rows
    }

    /// Indexing runs, no workspace is still waiting or indexing (each is
    /// done, failed or paused), and at least one is done, so
    /// `semantic_search` has something to search.
    pub fn complete(&self) -> bool {
        self.running.is_some()
            && self.workspaces.iter().all(|(ws, _)| self.settled(ws))
            && self.workspaces.iter().any(|(ws, _)| self.is_done(ws))
    }

    fn is_done(&self, ws: &WorkspaceKey) -> bool {
        self.progress
            .get(ws)
            .is_some_and(|(_, st)| *st == IndexState::Done)
    }

    /// Nothing more runs for `ws` until something changes: done, failed
    /// (not retried until the next wake) or paused.
    fn settled(&self, ws: &WorkspaceKey) -> bool {
        self.progress.get(ws).is_some_and(|(_, st)| {
            matches!(
                st,
                IndexState::Done | IndexState::Failed(_) | IndexState::Paused
            )
        })
    }

    pub fn ask_anyway(&self) -> bool {
        self.ask_anyway
    }

    pub fn is_paused(&self, ws: &WorkspaceKey) -> bool {
        self.paused.contains(ws)
    }

    /// Every unfinished workspace is paused.
    pub fn all_paused(&self) -> bool {
        let rows = self.rows();
        rows.iter().any(|r| r.state == IndexState::Paused)
            && rows
                .iter()
                .all(|r| r.state == IndexState::Paused || r.state == IndexState::Done)
    }
}

/// Starts following the settings and the workspaces. Indexing starts only
/// once the settings allow it and [`SemanticStore`] is set.
pub fn install(cx: &mut App) {
    cx.default_global::<SemanticWake>();
    cx.default_global::<SemanticIndexer>();
    let mut subs = vec![cx.observe_global::<SettingsStore>(sync)];
    if let Some(h) = cx.try_global::<WorkspacesHandle>().map(|h| h.0.clone()) {
        subs.push(cx.observe(&h, |w, cx| {
            let list = w
                .read(cx)
                .accounts()
                .iter()
                .map(|a| (a.key.clone(), a.name.to_string()))
                .collect();
            set_workspaces(list, cx);
        }));
        let list = h
            .read(cx)
            .accounts()
            .iter()
            .map(|a| (a.key.clone(), a.name.to_string()))
            .collect();
        set_workspaces(list, cx);
    }
    cx.global_mut::<SemanticIndexer>()._subs = subs;
    sync(cx);
}

/// The signed-in workspaces changed (sign in, Remove workspace).
pub fn set_workspaces(list: Vec<(WorkspaceKey, String)>, cx: &mut App) {
    let g = cx.default_global::<SemanticIndexer>();
    if g.signed_in == list {
        return;
    }
    g.paused.retain(|k| list.iter().any(|(w, _)| w == k));
    g.removing.retain(|k| list.iter().any(|(w, _)| w == k));
    g.handed.retain(|k| list.iter().any(|(w, _)| w == k));
    g.remove_failed.retain(|k| list.iter().any(|(w, _)| w == k));
    g.signed_in = list;
    let changed = g.narrow();
    refresh_opted_out(cx);
    if !changed {
        return;
    }
    let g = cx.default_global::<SemanticIndexer>();
    let keys: Vec<WorkspaceKey> = g.workspaces.iter().map(|(k, _)| k.clone()).collect();
    let _ = cx
        .default_global::<SemanticWake>()
        .0
        .send(Wake::Workspaces(keys));
}

/// Restarts the indexer so it rebuilds its client with the key now saved.
pub fn restart(cx: &mut App) {
    let handed = if cx.has_global::<SemanticIndexer>() {
        let g = cx.global_mut::<SemanticIndexer>();
        g.running = None;
        std::mem::take(&mut g.handed)
    } else {
        HashSet::new()
    };
    finish_handed(handed, cx);
    sync(cx);
}

/// Starts, restarts or stops the indexer to match the settings.
pub fn sync(cx: &mut App) {
    let Some(s) = cx
        .try_global::<SettingsStore>()
        .map(|s| s.current().ai.clone())
    else {
        return;
    };
    let want = wanted(&s).map(|model| RunKey {
        provider: s.provider,
        endpoint: ai_backend::endpoint(&s).to_owned(),
        model,
        opted_in: s.opted_in.clone(),
        withholds_dms: ai_backend::withholds_dms(&s),
    });
    let g = cx.default_global::<SemanticIndexer>();
    // Opting in again drops an old "Could not remove the index".
    let before = std::mem::replace(&mut g.opted_in, s.opted_in.clone());
    g.remove_failed.retain(|k| {
        let k = k.to_string();
        before.contains(&k) || !s.opted_in.contains(&k)
    });
    // A size cached before a workspace's opt-in changed is not shown again.
    g.opted_out.retain(|k, _| {
        let k = k.to_string();
        before.contains(&k) == s.opted_in.contains(&k)
    });
    let changed = g.narrow();
    let store = cx.try_global::<SemanticStore>().cloned();
    let current = cx
        .try_global::<SemanticIndexer>()
        .and_then(|g| g.running.as_ref().map(|r| r.key.clone()));
    let want = want.filter(|_| store.is_some());
    if want == current {
        if changed {
            refresh_stats(cx);
        }
        return;
    }
    let wake = cx.default_global::<SemanticWake>().0.clone();
    wake.disconnect();
    let g = cx.default_global::<SemanticIndexer>();
    g.running = None;
    g.progress.clear();
    g.ask_anyway = false;
    let handed = std::mem::take(&mut g.handed);
    let (Some(key), Some(store)) = (want, store) else {
        finish_handed(handed, cx);
        refresh_stats(cx);
        return;
    };
    let (tx, rx) = unbounded();
    wake.connect(tx);
    let failed = Arc::new(AtomicBool::new(false));
    let task = start(key.clone(), s, store, rx, failed.clone(), cx);
    cx.global_mut::<SemanticIndexer>().running = Some(Running {
        key,
        _task: task,
        failed,
    });
    finish_handed(handed, cx);
    if changed {
        refresh_opted_out(cx);
    }
    // The indexer reads a closed database as nothing.
    read_stats(cx);
}

/// Stops a Tokio task when dropped.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn start(
    key: RunKey,
    s: AiSettings,
    store: SemanticStore,
    wakes: UnboundedReceiver<Wake>,
    failed: Arc<AtomicBool>,
    cx: &mut App,
) -> Task<()> {
    let g = cx.global::<SemanticIndexer>();
    let workspaces: Vec<WorkspaceKey> = g.workspaces.iter().map(|(k, _)| k.clone()).collect();
    let paused = g.paused.clone();
    let lookup = ai_backend::key_name(&s)
        .and_then(|name| Some((cx.try_global::<AppSecrets>()?.clone(), name)));
    let handle = crate::runtime::handle(cx);
    cx.spawn(async move |cx| {
        let secret = match lookup {
            Some((secrets, name)) => secrets.get(&name).await.ok().flatten(),
            None => None,
        };
        let made = cx.update(|cx| ai_backend::client(&s, secret.as_ref(), cx));
        drop(secret);
        let client = match made {
            Ok(c) => c,
            Err(e) => {
                cx.update(|cx| {
                    let handed = {
                        let g = cx.global_mut::<SemanticIndexer>();
                        let current = g
                            .running
                            .as_ref()
                            .is_some_and(|r| Arc::ptr_eq(&r.failed, &failed));
                        if current {
                            failed.store(true, Ordering::SeqCst);
                        }
                        for ws in &workspaces {
                            let stats = g.progress.get(ws).map(|(s, _)| *s).unwrap_or_default();
                            g.progress
                                .insert(ws.clone(), (stats, IndexState::Failed(e.clone())));
                        }
                        if current {
                            std::mem::take(&mut g.handed)
                        } else {
                            HashSet::new()
                        }
                    };
                    finish_handed(handed, cx);
                });
                return;
            }
        };
        let (rtx, mut rrx) = unbounded::<Report>();
        let ix = Indexer {
            index: store.index.clone(),
            client,
            scope: VectorScope::new(key.model.clone()),
            batch: BATCH,
            no_dms: key.withholds_dms.then(|| store.store.clone()),
        };
        let work = run(ix, workspaces, paused, wakes, rtx);
        // Kept here: dropping this task (the switch off, a model change)
        // stops the indexer.
        let _guard: Box<dyn std::any::Any> = match handle {
            Some(h) => Box::new(AbortOnDrop(h.spawn(work))),
            None => Box::new(cx.background_spawn(work)),
        };
        while let Some(r) = rrx.next().await {
            cx.update(|cx| {
                let g = cx.global_mut::<SemanticIndexer>();
                if r.state == IndexState::Done && g.complete_after(&r) {
                    g.ask_anyway = false;
                }
                if r.removed {
                    g.handed.remove(&r.workspace);
                    g.removing.remove(&r.workspace);
                }
                let mut state = r.state;
                if state == IndexState::RemoveFailed {
                    g.remove_failed.insert(r.workspace.clone());
                    state = IndexState::Paused;
                }
                // All zero is what a closed database reads as: unknown, so
                // the sizes already known stay.
                let known = g.progress.get(&r.workspace).map(|(s, _)| *s);
                let stats = match known {
                    Some(known) if r.stats == VectorStats::default() => known,
                    _ => r.stats,
                };
                g.progress.insert(r.workspace, (stats, state));
            });
        }
    })
}

impl SemanticIndexer {
    /// Whether every other workspace is settled, so `r` completes the index.
    fn complete_after(&self, r: &Report) -> bool {
        self.workspaces
            .iter()
            .all(|(ws, _)| ws == &r.workspace || self.settled(ws))
    }
}

/// Reads every workspace's index size while the indexer is not running, so
/// the settings table shows what is stored.
pub fn refresh_stats(cx: &mut App) {
    refresh_opted_out(cx);
    if cx
        .try_global::<SemanticIndexer>()
        .is_some_and(|g| g.running.is_none())
    {
        read_stats(cx);
    }
}

/// Reads the index size of every workspace opted in. While the indexer runs
/// its reports win: only sizes it could not read (a closed database) are
/// filled in.
fn read_stats(cx: &mut App) {
    let Some(store) = cx.try_global::<SemanticStore>().cloned() else {
        return;
    };
    let scope = cx
        .try_global::<SettingsStore>()
        .and_then(|s| s.current().ai.embeddings_model.clone())
        .map(VectorScope::new);
    let Some(g) = cx.try_global::<SemanticIndexer>() else {
        return;
    };
    let workspaces: Vec<WorkspaceKey> = g.workspaces.iter().map(|(k, _)| k.clone()).collect();
    cx.spawn(async move |cx| {
        for ws in workspaces {
            let read = with_database(&ws, cx, || async {
                if let Some(scope) = &scope {
                    let found = store.index.vectors_stats(&ws, scope).await;
                    if found.as_ref().is_ok_and(|s| s.bytes > 0) {
                        return found;
                    }
                }
                // Vectors of an earlier model stay on disk until removed.
                store.index.vectors_stored(&ws).await
            })
            .await;
            let Ok(stats) = read else {
                continue;
            };
            cx.update(|cx| {
                let g = cx.global_mut::<SemanticIndexer>();
                let idle = if g.paused.contains(&ws) {
                    IndexState::Paused
                } else {
                    IndexState::Waiting
                };
                if g.running.is_none() {
                    g.progress.insert(ws, (stats, idle));
                } else {
                    let row = g
                        .progress
                        .entry(ws)
                        .or_insert((VectorStats::default(), idle));
                    if row.0 == VectorStats::default() {
                        row.0 = stats;
                        cx.refresh_windows();
                    }
                }
            });
        }
    })
    .detach();
}

/// Reads what is stored for the workspaces not opted in, running or not, so
/// the settings table offers to remove it.
fn refresh_opted_out(cx: &mut App) {
    let Some(store) = cx.try_global::<SemanticStore>().cloned() else {
        return;
    };
    let Some(g) = cx.try_global::<SemanticIndexer>() else {
        return;
    };
    let workspaces: Vec<WorkspaceKey> = g
        .signed_in
        .iter()
        .filter(|(k, _)| !g.opted_in.contains(&k.to_string()))
        .map(|(k, _)| k.clone())
        .collect();
    cx.spawn(async move |cx| {
        for ws in workspaces {
            let read = with_database(&ws, cx, || store.index.vectors_stored(&ws)).await;
            let Ok(stats) = read else {
                continue;
            };
            cx.update(|cx| {
                let g = cx.global_mut::<SemanticIndexer>();
                if stats.bytes > 0 {
                    g.opted_out.insert(ws, stats);
                } else {
                    g.opted_out.remove(&ws);
                }
                cx.refresh_windows();
            });
        }
    })
    .detach();
}

/// Pause (true) or Resume (false) one workspace.
pub fn set_paused(ws: &WorkspaceKey, pause: bool, cx: &mut App) {
    let g = cx.default_global::<SemanticIndexer>();
    // Resume cannot start a new batch while Remove index is still clearing.
    if !pause && g.removing.contains(ws) {
        return;
    }
    if pause {
        g.paused.insert(ws.clone());
    } else {
        g.paused.remove(ws);
        g.remove_failed.remove(ws);
    }
    if let Some((_, state)) = g.progress.get_mut(ws)
        && g.running.is_none()
    {
        *state = if pause {
            IndexState::Paused
        } else {
            IndexState::Waiting
        };
    }
    let wake = cx.default_global::<SemanticWake>().0.clone();
    let _ = wake.send(if pause {
        Wake::Pause(ws.clone())
    } else {
        Wake::Resume(ws.clone())
    });
    cx.refresh_windows();
}

/// Pause or Resume every workspace (the Ask card's button).
pub fn set_all_paused(pause: bool, cx: &mut App) {
    let keys: Vec<WorkspaceKey> = cx
        .default_global::<SemanticIndexer>()
        .workspaces
        .iter()
        .map(|(k, _)| k.clone())
        .collect();
    for ws in keys {
        set_paused(&ws, pause, cx);
    }
}

/// Ask anyway: answer with the keyword tools until the index is complete.
pub fn ask_anyway(cx: &mut App) {
    cx.default_global::<SemanticIndexer>().ask_anyway = true;
    cx.refresh_windows();
}

/// Remove index: pauses the workspace (so it is not rebuilt at once) and
/// deletes its vectors. Resume builds it again.
pub fn remove_index(ws: &WorkspaceKey, cx: &mut App) {
    let g = cx.default_global::<SemanticIndexer>();
    if g.removing.contains(ws) {
        return;
    }
    g.remove_failed.remove(ws);
    g.removing.insert(ws.clone());
    if !g.opted_in.contains(&ws.to_string()) {
        // Nothing indexes it, so nothing to pause.
        cx.refresh_windows();
        return clear_vectors(ws.clone(), None, cx);
    }
    let running = g
        .running
        .as_ref()
        .is_some_and(|r| !r.failed.load(Ordering::SeqCst));
    if !running {
        set_paused(ws, true, cx);
        cx.refresh_windows();
        return clear_vectors(ws.clone(), None, cx);
    }
    let lean = session(ws, cx).is_some_and(|s| s.read(cx).database_closed_for_lean());
    let g = cx.default_global::<SemanticIndexer>();
    g.paused.insert(ws.clone());
    if !lean {
        g.handed.insert(ws.clone());
    }
    let wake = cx.default_global::<SemanticWake>().0.clone();
    if lean {
        // The indexer cannot reach a database lean mode closed: it only holds
        // the workspace, and the clear waits for that.
        let (ack, held) = oneshot::channel();
        let _ = wake.send(Wake::Hold(ws.clone(), Ack(Arc::new(ack))));
        clear_vectors(ws.clone(), Some(held), cx);
    } else if wake.send(Wake::Remove(ws.clone())) {
        // The indexer clears in its own task, after any batch in flight.
    } else {
        // Nobody reads the wake: the clear runs here.
        cx.default_global::<SemanticIndexer>().handed.remove(ws);
        clear_vectors(ws.clone(), None, cx);
    }
    cx.refresh_windows();
}

/// Finishes removals that were handed to an indexer that ended or could not
/// start before reporting: the clear runs here and ends `removing`.
fn finish_handed(handed: HashSet<WorkspaceKey>, cx: &mut App) {
    for ws in handed {
        clear_vectors(ws, None, cx);
    }
}

/// Deletes a workspace's vectors; a failure keeps the row and says so.
fn clear_vectors(ws: WorkspaceKey, held: Option<oneshot::Receiver<()>>, cx: &mut App) {
    let Some(store) = cx.try_global::<SemanticStore>().cloned() else {
        let g = cx.default_global::<SemanticIndexer>();
        g.handed.remove(&ws);
        g.removing.remove(&ws);
        cx.refresh_windows();
        return;
    };
    cx.spawn(async move |cx| {
        if let Some(held) = held {
            // Resolves when the indexer drops its end.
            let _ = held.await;
        }
        let cleared = with_database(&ws, cx, || store.index.vectors_clear(&ws)).await;
        cx.update(|cx| {
            let g = cx.global_mut::<SemanticIndexer>();
            g.handed.remove(&ws);
            g.removing.remove(&ws);
            if cleared.is_ok() {
                g.opted_out.remove(&ws);
                let opted_in = g.opted_in.contains(&ws.to_string());
                if let Some((stats, state)) = g.progress.get_mut(&ws) {
                    stats.indexed = 0;
                    stats.bytes = 0;
                    if opted_in {
                        *state = IndexState::Paused;
                    }
                }
            } else {
                crate::log::warn("semantic index removal failed");
                g.remove_failed.insert(ws);
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

fn session(ws: &WorkspaceKey, cx: &App) -> Option<Entity<WorkspaceSession>> {
    cx.try_global::<WorkspacesHandle>()?.0.read(cx).session(ws)
}

/// Runs `op` with `ws`'s database open: lean mode closes it, and after a
/// start it may not be open yet (a closed database is unknown, not empty).
/// It is closed again if the workspace is still lean; the connection is not
/// woken.
async fn with_database<T, F>(
    ws: &WorkspaceKey,
    cx: &mut AsyncApp,
    op: impl FnOnce() -> F,
) -> Result<T, StoreError>
where
    F: Future<Output = Result<T, StoreError>>,
{
    let turn = cx.update(|cx| cx.default_global::<SemanticIndexer>().db_turn.clone());
    let _turn = turn.lock().await;
    // A removed workspace has no session, so its database is not recreated.
    let database = cx.update(|cx| session(ws, cx).and_then(|s| s.read(cx).database()));
    let Some((sqlite, codec)) = database else {
        return op().await;
    };
    sqlite.open(ws, codec).await?;
    let done = op().await;
    // Asked and sent in one turn of the main thread, so a wake from here on
    // opens after this close.
    let lean =
        cx.update(|cx| session(ws, cx).is_none_or(|s| s.read(cx).database_closed_for_lean()));
    if lean && sqlite.close(ws).await.is_err() {
        crate::log::warn("semantic index store close failed");
    }
    done
}

/// The model, workspaces and store `semantic_search` searches.
pub type SearchScope = (VectorScope, Vec<WorkspaceKey>, SemanticStore);

/// The scope Ask's `semantic_search` searches, when the index is complete:
/// the workspaces whose index is done (failed or paused ones are left out).
pub fn search_scope(cx: &App) -> Option<SearchScope> {
    let g = cx.try_global::<SemanticIndexer>()?;
    let store = cx.try_global::<SemanticStore>()?.clone();
    if !g.complete() {
        return None;
    }
    let model = g.running.as_ref()?.key.model.clone();
    let keys = g
        .workspaces
        .iter()
        .filter(|(k, _)| g.is_done(k))
        .map(|(k, _)| k.clone())
        .collect();
    Some((VectorScope::new(model), keys, store))
}

/// Shows `rows` as the indexer's progress without running it (the visual
/// scenarios pin what the table draws).
#[doc(hidden)]
pub fn pin_rows(rows: Vec<WorkspaceIndex>, cx: &mut App) {
    let g = cx.default_global::<SemanticIndexer>();
    g.signed_in = rows
        .iter()
        .map(|r| (r.workspace.clone(), r.name.clone()))
        .collect();
    g.opted_in = rows.iter().map(|r| r.workspace.to_string()).collect();
    g.narrow();
    g.removing.clear();
    g.handed.clear();
    g.progress = rows
        .into_iter()
        .map(|r| (r.workspace, (r.stats, r.state)))
        .collect();
}
