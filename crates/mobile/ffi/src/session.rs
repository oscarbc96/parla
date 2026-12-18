//! The workspace session bridge: opens the saved workspaces of the registered
//! providers for the mobile apps and reports their first sync, readiness,
//! failures and realtime changes. Nothing here names a provider; the registry
//! (`src/providers.rs`) hands over neutral `ProviderFactory` objects.
//!
//! One thread, "parla-session", runs a current-thread tokio runtime with a
//! `LocalSet`; every open session is a task on it. Network work runs on a
//! 2-worker runtime the thread owns. App calls (`retry`, `pause`, `resume`,
//! `close`) are messages to the session's task, and every listener callback is
//! made by that task, so none ever runs inline in an app call. A callback may
//! call back into the session (`close` from `on_ready`): that only queues a
//! message or sets a flag.
//!
//! This slice keeps the workspace in memory: the first sync is the bootstrap
//! (a persistent store and the catch-up jobs come later). Realtime events only
//! tell the app what kind of data changed; it pulls what it shows.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use std::time::Duration;

use domain::first_sync as fs;
use domain::{Bootstrap, ChatProvider, ProviderError, ProviderEvent, ProviderFactory};
use futures::stream::BoxStream;
use futures::{FutureExt, StreamExt};
use settings::WorkspaceKey;
use sign_in::SignInText;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::signin::RunGate;
use crate::{ParlaError, localizer_for};

/// How long one start-and-bootstrap attempt may take before it fails (one
/// timer per attempt, not an idle timer).
const BOOTSTRAP_TIMEOUT: Duration = Duration::from_secs(20);

// ---------- what the registry hands over ----------

/// The providers' factories and what the bridge asks of them besides starting
/// a workspace.
pub struct SessionProviders {
    factories: Vec<Arc<dyn ProviderFactory>>,
    has_credentials: Arc<dyn Fn(&WorkspaceKey) -> bool + Send + Sync>,
    bootstrap_timeout: Duration,
}

impl SessionProviders {
    /// Every account is taken to have its credential.
    pub fn new(factories: Vec<Arc<dyn ProviderFactory>>) -> Self {
        Self {
            factories,
            has_credentials: Arc::new(|_| true),
            bootstrap_timeout: BOOTSTRAP_TIMEOUT,
        }
    }

    /// Says whether the credential of an account is stored (`list` shows the
    /// ones without as expired).
    pub fn with_credentials(
        mut self,
        has: Arc<dyn Fn(&WorkspaceKey) -> bool + Send + Sync>,
    ) -> Self {
        self.has_credentials = has;
        self
    }

    /// A shorter bootstrap timeout, for tests.
    #[doc(hidden)]
    pub fn with_bootstrap_timeout(mut self, timeout: Duration) -> Self {
        self.bootstrap_timeout = timeout;
        self
    }
}

/// Builds the providers, given the network runtime handle.
pub type SessionSource = Box<dyn FnOnce(tokio::runtime::Handle) -> SessionProviders + Send>;

// ---------- records and the listener ----------

/// Whether a workspace can be opened without signing in again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum WorkspaceStatus {
    Ready,
    /// The credential is missing or the session expired in this run.
    Expired,
}

/// One saved workspace, ready to list.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct WorkspaceEntry {
    /// `<provider>/<id>`, what `open` takes.
    pub key: String,
    pub provider: String,
    pub name: String,
    /// The organisation the workspace belongs to, when it has one.
    pub org: Option<String>,
    pub initials: String,
    pub status: WorkspaceStatus,
}

/// A row of the first-sync list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SyncStepKind {
    Channels,
    People,
    Messages,
    Store,
}

/// Where a first-sync row stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SyncStepState {
    Todo,
    Now,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncStepView {
    pub kind: SyncStepKind,
    pub label: String,
    pub detail: String,
    pub state: SyncStepState,
}

/// The first-sync screen, in the current language.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FirstSyncView {
    pub title: String,
    pub body: String,
    pub percent: u8,
    pub percent_text: String,
    pub steps: Vec<SyncStepView>,
    pub done: bool,
    /// Set when the first sync stopped on a failure.
    pub failed_text: Option<String>,
}

/// Why a session could not start or catch up. Not terminal: `retry` or
/// `resume` try again.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SessionFailure {
    /// Safe to show, holds no secret.
    pub text: String,
    /// The session expired: sign in again.
    pub expired: bool,
    pub can_retry: bool,
}

/// What kind of data changed. The listener gets no data; pull what is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, uniffi::Enum)]
pub enum ChangeKind {
    Conversations,
    Members,
    Connection,
    Session,
}

/// Receives a session's events. Every callback runs on the bridge thread,
/// never inline in a call of the app; a panic in one is contained.
#[uniffi::export(with_foreign)]
pub trait SessionListener: Send + Sync {
    /// The first sync made progress (or stopped on a failure).
    fn on_first_sync(&self, view: FirstSyncView);
    /// The first sync finished. Once per session.
    fn on_ready(&self);
    fn on_failed(&self, failure: SessionFailure);
    /// Coalesced per batch of realtime events, each kind once.
    fn on_changed(&self, kinds: Vec<ChangeKind>);
}

// ---------- shared state ----------

type Expired = Arc<Mutex<HashSet<String>>>;

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// What a session shows for its first sync, read by the app and written by
/// the session's task.
struct Shared {
    locale: Arc<Mutex<String>>,
    name: Mutex<String>,
    progress: Mutex<fs::SyncProgress>,
}

impl Shared {
    fn localizer(&self) -> i18n::Localizer {
        localizer_for(&locked(&self.locale))
    }

    fn view(&self) -> FirstSyncView {
        let l = self.localizer();
        let p = locked(&self.progress).clone();
        let name = locked(&self.name).clone();
        let percent = p.percent();
        FirstSyncView {
            title: fs::title(&l, &name),
            body: fs::body(&l),
            percent,
            percent_text: fs::percent_text(&l, percent),
            steps: p
                .steps()
                .into_iter()
                .map(|(kind, state)| SyncStepView {
                    kind: step_kind(kind),
                    label: fs::step_label(&l, kind),
                    detail: fs::step_detail(&l, kind, &p),
                    state: step_state(state),
                })
                .collect(),
            done: p.done() && !p.failed,
            failed_text: p.failed.then(|| fs::failed_text(&l, &name)),
        }
    }

    fn note(&self, f: impl FnOnce(&mut fs::SyncProgress)) {
        f(&mut locked(&self.progress));
    }
}

fn step_kind(k: fs::SyncStepKind) -> SyncStepKind {
    match k {
        fs::SyncStepKind::Channels => SyncStepKind::Channels,
        fs::SyncStepKind::People => SyncStepKind::People,
        fs::SyncStepKind::Messages => SyncStepKind::Messages,
        fs::SyncStepKind::Store => SyncStepKind::Store,
    }
}

fn step_state(s: fs::SyncStepState) -> SyncStepState {
    match s {
        fs::SyncStepState::Todo => SyncStepState::Todo,
        fs::SyncStepState::Now => SyncStepState::Now,
        fs::SyncStepState::Done => SyncStepState::Done,
    }
}

// ---------- the service ----------

enum SessionCmd {
    Retry,
    Pause,
    Resume,
    Close,
}

/// Everything one session's task needs.
struct Run {
    factory: Arc<dyn ProviderFactory>,
    key: WorkspaceKey,
    listener: Arc<dyn SessionListener>,
    gate: Arc<RunGate>,
    shared: Arc<Shared>,
    cmds: UnboundedReceiver<SessionCmd>,
    expired: Expired,
    timeout: Duration,
}

/// The saved workspaces of the wired providers and their sessions. Keep one
/// for the app's lifetime.
#[derive(uniffi::Object)]
pub struct Workspaces {
    providers: Arc<SessionProviders>,
    locale: Arc<Mutex<String>>,
    expired: Expired,
    tx: UnboundedSender<Box<Run>>,
    thread: ThreadId,
    /// The latest session of each key: reopening silences the one before.
    current: Mutex<HashMap<String, (Arc<RunGate>, UnboundedSender<SessionCmd>)>>,
}

impl Workspaces {
    /// A service over the providers `source` builds. The real one passes the
    /// wired providers; tests pass fakes so nothing touches the network.
    #[doc(hidden)]
    pub fn with_providers(
        locale: Arc<Mutex<String>>,
        source: SessionSource,
    ) -> Result<Arc<Self>, ParlaError> {
        let io = |what: &str, e: std::io::Error| ParlaError::Io {
            detail: format!("{what}: {e}"),
        };
        let net = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("parla-session-net")
            .enable_all()
            .build()
            .map_err(|e| io("the network runtime did not start", e))?;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| io("the session runtime did not start", e))?;
        let providers = Arc::new(source(net.handle().clone()));
        let (tx, rx) = unbounded_channel();
        let thread = std::thread::Builder::new()
            .name("parla-session".into())
            .spawn(move || session_thread(rx, rt, net))
            .map_err(|e| io("the session thread did not start", e))?;
        Ok(Arc::new(Self {
            providers,
            locale,
            expired: Arc::default(),
            tx,
            thread: thread.thread().id(),
            current: Mutex::new(HashMap::new()),
        }))
    }

    fn on_bridge_thread(&self) -> bool {
        std::thread::current().id() == self.thread
    }

    fn find(&self, key: &WorkspaceKey) -> Option<(Arc<dyn ProviderFactory>, String)> {
        let factory = self
            .providers
            .factories
            .iter()
            .find(|f| f.id().0 == key.provider.0)?;
        let name = factory
            .account_info()
            .into_iter()
            .find(|a| a.key == *key)
            .map(|a| a.name.to_string())?;
        Some((factory.clone(), name))
    }
}

#[uniffi::export]
impl Workspaces {
    /// The saved workspaces, in the providers' order. Reads account files: call
    /// it off the main thread.
    pub fn list(&self) -> Vec<WorkspaceEntry> {
        let expired = locked(&self.expired).clone();
        let mut out = Vec::new();
        for factory in &self.providers.factories {
            for info in factory.account_info() {
                let key = info.key.to_string();
                let status =
                    if expired.contains(&key) || !(self.providers.has_credentials)(&info.key) {
                        WorkspaceStatus::Expired
                    } else {
                        WorkspaceStatus::Ready
                    };
                out.push(WorkspaceEntry {
                    provider: info.key.provider.0.clone(),
                    initials: sign_in::provider_initials(&info.name),
                    name: info.name.to_string(),
                    org: info.org.map(|o| o.name.to_string()),
                    key,
                    status,
                });
            }
        }
        out
    }

    /// Starts the workspace `key` (`<provider>/<id>`) and returns at once; the
    /// outcome arrives on `listener`. `InvalidInput` for a malformed key or a
    /// workspace that is not saved. Opening a key again silences the session
    /// that was open for it.
    pub fn open(
        &self,
        key: String,
        listener: Arc<dyn SessionListener>,
    ) -> Result<Arc<Session>, ParlaError> {
        let parsed =
            WorkspaceKey::from_str(&key).map_err(|detail| ParlaError::InvalidInput { detail })?;
        let Some((factory, name)) = self.find(&parsed) else {
            return Err(ParlaError::InvalidInput {
                detail: format!("{key} is not a saved workspace"),
            });
        };
        let key = parsed.to_string();
        let gate = RunGate::new();
        let (cmd_tx, cmds) = unbounded_channel();
        let shared = Arc::new(Shared {
            locale: self.locale.clone(),
            name: Mutex::new(name),
            progress: Mutex::new(fs::SyncProgress::default()),
        });
        let run = Box::new(Run {
            factory,
            key: parsed,
            listener,
            gate: gate.clone(),
            shared: shared.clone(),
            cmds,
            expired: self.expired.clone(),
            timeout: self.providers.bootstrap_timeout,
        });
        // The old entry is released before it is cancelled: cancelling waits
        // for a callback in flight, which may call back into `open`.
        let old = locked(&self.current).insert(key.clone(), (gate.clone(), cmd_tx.clone()));
        if let Some((old_gate, old_tx)) = old {
            old_gate.cancel(self.on_bridge_thread());
            let _ = old_tx.send(SessionCmd::Close);
        }
        if self.tx.send(run).is_err() {
            return Err(ParlaError::Io {
                detail: "the session bridge is not running".into(),
            });
        }
        Ok(Arc::new(Session {
            key,
            shared,
            gate,
            cmds: cmd_tx,
            bridge: self.thread,
            closed: AtomicBool::new(false),
        }))
    }

    /// The line to show for a failed call, in the core's current language.
    pub fn error_text(&self, error: ParlaError) -> String {
        let l = localizer_for(&locked(&self.locale));
        let text = match error {
            ParlaError::InvalidInput { .. } => SignInText::unavailable(),
            _ => SignInText::interrupted(),
        };
        text.resolve(&l)
    }
}

/// One open workspace. Keep it for as long as the workspace is shown; dropping
/// it closes it.
#[derive(uniffi::Object)]
pub struct Session {
    key: String,
    shared: Arc<Shared>,
    gate: Arc<RunGate>,
    cmds: UnboundedSender<SessionCmd>,
    bridge: ThreadId,
    closed: AtomicBool,
}

impl Session {
    fn send(&self, cmd: SessionCmd) {
        let _ = self.cmds.send(cmd);
    }
}

#[uniffi::export]
impl Session {
    /// The workspace key it was opened with.
    pub fn key(&self) -> String {
        self.key.clone()
    }

    /// The first-sync screen as it stands now.
    pub fn first_sync(&self) -> FirstSyncView {
        self.shared.view()
    }

    /// Tries a failed start again. Ignored while paused or when nothing failed.
    pub fn retry(&self) {
        self.send(SessionCmd::Retry);
    }

    /// Background: drops the realtime connection and keeps the state. No
    /// callback arrives until `resume`.
    pub fn pause(&self) {
        self.send(SessionCmd::Pause);
    }

    /// Foreground: reconnects and catches up (`on_changed`), or tries a failed
    /// start again.
    pub fn resume(&self) {
        self.send(SessionCmd::Resume);
    }

    /// Ends the session. No callback arrives once it returns (called from a
    /// callback, none after that callback returns); calling it again does
    /// nothing.
    pub fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.gate.cancel(std::thread::current().id() == self.bridge);
        self.send(SessionCmd::Close);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

// ---------- the bridge thread ----------

fn session_thread(
    mut rx: UnboundedReceiver<Box<Run>>,
    rt: tokio::runtime::Runtime,
    net: tokio::runtime::Runtime,
) {
    let local = tokio::task::LocalSet::new();
    local.block_on(&rt, async {
        while let Some(run) = rx.recv().await {
            tokio::task::spawn_local(run_session(*run));
        }
    });
    // Sessions still open end here with no callback: their tasks are dropped.
    drop(local);
    drop(rt);
    net.shutdown_background();
}

/// What a successful attempt brings.
struct Started {
    boot: Bootstrap,
    events: BoxStream<'static, ProviderEvent>,
    // Held so the connection lives as long as the events are read.
    _provider: Arc<dyn ChatProvider>,
}

type Attempt = Pin<Box<dyn Future<Output = Result<Started, ProviderError>>>>;

/// Starts the workspace, subscribes to its events and bootstraps, within
/// `timeout`.
fn attempt(factory: Arc<dyn ProviderFactory>, key: WorkspaceKey, timeout: Duration) -> Attempt {
    Box::pin(async move {
        let work = async {
            let provider = factory.start(&key).await?;
            let events = provider.events();
            let boot = provider.bootstrap().await?;
            Ok(Started {
                boot,
                events,
                _provider: provider,
            })
        };
        match tokio::time::timeout(timeout, work).await {
            Ok(done) => done,
            Err(_) => Err(ProviderError::Network("timeout".into())),
        }
    })
}

impl Run {
    fn first_sync_callback(&self) {
        let view = self.shared.view();
        self.gate.deliver(|| self.listener.on_first_sync(view));
    }

    fn failed_callback(&self, e: &ProviderError) {
        let expired = matches!(e, ProviderError::SessionExpired);
        if expired {
            locked(&self.expired).insert(self.key.to_string());
        }
        let l = self.shared.localizer();
        let failure = SessionFailure {
            text: domain::error_text::provider_error(e).resolve(&l),
            expired,
            can_retry: !expired,
        };
        self.gate.deliver(|| self.listener.on_failed(failure));
    }

    fn changed_callback(&self, kinds: Vec<ChangeKind>) {
        if !kinds.is_empty() {
            self.gate.deliver(|| self.listener.on_changed(kinds));
        }
    }
}

/// The kind of data a realtime event changes, when the app shows any.
fn change_of(ev: &ProviderEvent) -> Option<ChangeKind> {
    use ProviderEvent as E;
    match ev {
        E::Connected { .. } | E::Disconnected => Some(ChangeKind::Connection),
        E::SessionExpired => Some(ChangeKind::Session),
        E::MemberUpdated(_) => Some(ChangeKind::Members),
        E::MessagePosted(_)
        | E::MessageEdited { .. }
        | E::MessageDeleted(_)
        | E::MessageUpdated(_)
        | E::ReadMarker { .. }
        | E::ConversationMetaChanged(_)
        | E::ConversationMemberChanged { .. } => Some(ChangeKind::Conversations),
        _ => None,
    }
}

async fn run_session(mut r: Run) {
    let mut paused = false;
    let mut ready = false;
    let mut failed = false;
    let mut events: Option<BoxStream<'static, ProviderEvent>> = None;

    r.shared.note(|p| p.store_ready = true);
    r.first_sync_callback();
    let mut current: Option<Attempt> = Some(attempt(r.factory.clone(), r.key.clone(), r.timeout));

    loop {
        tokio::select! {
            biased;
            cmd = r.cmds.recv() => match cmd {
                None | Some(SessionCmd::Close) => break,
                Some(SessionCmd::Retry) => {
                    if failed && !paused && current.is_none() {
                        failed = false;
                        r.shared.note(|p| p.failed = false);
                        current = Some(attempt(r.factory.clone(), r.key.clone(), r.timeout));
                    }
                }
                Some(SessionCmd::Pause) => {
                    paused = true;
                    // An attempt cut short is made again on resume.
                    current = None;
                    events = None;
                }
                Some(SessionCmd::Resume) => {
                    if paused {
                        paused = false;
                        failed = false;
                        r.shared.note(|p| p.failed = false);
                        current = Some(attempt(r.factory.clone(), r.key.clone(), r.timeout));
                    }
                }
            },
            done = async { current.as_mut().expect("guarded").await }, if current.is_some() => {
                current = None;
                match done {
                    Ok(started) => {
                        let (conversations, members) =
                            (started.boot.conversations.len(), started.boot.members.len());
                        locked(&r.expired).remove(&r.key.to_string());
                        events = Some(started.events);
                        if ready {
                            r.changed_callback(vec![
                                ChangeKind::Conversations,
                                ChangeKind::Members,
                                ChangeKind::Connection,
                            ]);
                        } else {
                            *locked(&r.shared.name) = started.boot.workspace_name.to_string();
                            // The catch-up jobs come with the persistent store.
                            r.shared.note(|p| {
                                p.directory = Some((conversations, members));
                                p.catch_up = Some((0, 0));
                                p.failed = false;
                            });
                            r.first_sync_callback();
                            ready = true;
                            r.gate.deliver(|| r.listener.on_ready());
                        }
                    }
                    Err(e) => {
                        failed = true;
                        events = None;
                        if !ready {
                            r.shared.note(|p| p.failed = true);
                            r.first_sync_callback();
                        }
                        r.failed_callback(&e);
                    }
                }
            },
            first = async { events.as_mut().expect("guarded").next().await }, if events.is_some() && !paused => {
                let Some(first) = first else {
                    // The provider ended its stream: nothing more to read.
                    events = None;
                    continue;
                };
                let mut batch = vec![first];
                if let Some(stream) = events.as_mut() {
                    while let Some(Some(more)) = stream.next().now_or_never() {
                        batch.push(more);
                    }
                }
                if batch.iter().any(|e| matches!(e, ProviderEvent::SessionExpired)) {
                    r.failed_callback(&ProviderError::SessionExpired);
                }
                // Before the first sync is done the bootstrap says it all.
                if ready {
                    let kinds: BTreeSet<ChangeKind> = batch.iter().filter_map(change_of).collect();
                    r.changed_callback(kinds.into_iter().collect());
                }
            },
        }
    }
}
