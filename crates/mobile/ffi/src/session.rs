//! The workspace session bridge: opens the saved workspaces of the registered
//! providers for the mobile apps and reports their first sync, readiness,
//! failures and realtime changes. Nothing here names a provider; the registry
//! (`src/providers.rs`) hands over neutral `ProviderFactory` objects.
//!
//! One thread, "parla-session", runs a current-thread tokio runtime with a
//! `LocalSet`; every open session is a task on it. Network work runs on a
//! 2-worker runtime the thread owns. App calls (`retry`, `pause`, `resume`,
//! `end`) are messages to the session's task, and every listener callback is
//! made by that task, so none ever runs inline in an app call. A callback may
//! call back into the session (`end` from `on_ready`): that only queues a
//! message or sets a flag.
//!
//! This slice keeps the workspace in memory: the first sync is the bootstrap
//! (a persistent store and the catch-up jobs come later). Realtime events only
//! tell the app what kind of data changed; it pulls what it shows.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use std::time::Duration;

use domain::first_sync as fs;
use domain::{
    AccountInfo, Bootstrap, Capabilities, Changed, ChatProvider, ConversationId, Effect, Input,
    MessageId, OutboxState, ProviderCall, ProviderError, ProviderEvent, ProviderFactory,
    ProviderRegistry, Session as SessionState, UserId, WorkspaceState, reduce,
};
use effects::{Runner, Settled};
use futures::future::BoxFuture;
use futures::stream::{BoxStream, FuturesUnordered};
use futures::{FutureExt, StreamExt};
use settings::{SettingsStore, SidebarSettings, WorkspaceKey};
use sign_in::SignInText;
use store::{MemoryStore, Store};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::composer::{
    self, Composer, ComposerRequest, ComposerState, ComposerView, DraftOwner, SendOutcome,
    draft_key,
};
use crate::profile::{self, MessageOutcome, ProfileRequest, ProfileView};
use crate::sidebar::{self, SidebarRequest, SidebarView};
use crate::signin::{CandidateView, RunGate};
use crate::thread::{self, ThreadRequest, ThreadView};
use crate::timeline::{self, ConversationHeader, TimelineRequest, TimelineView};
use crate::unsent::{SharedUnsent, Taken};
use crate::{ParlaError, localizer_for};

// ---------- what the registry hands over ----------

/// The providers' registry and what the bridge asks of it besides starting a
/// workspace.
pub struct SessionProviders {
    pub(crate) registry: ProviderRegistry,
    bootstrap_timeout: Duration,
    presence_debounce: Duration,
}

impl SessionProviders {
    /// Every account is taken to have its credential unless its factory says
    /// otherwise (`ProviderFactory::has_credential`).
    pub fn new(factories: Vec<Arc<dyn ProviderFactory>>) -> Self {
        let mut registry = ProviderRegistry::new();
        for f in factories {
            registry.add_shared(f);
        }
        Self::from_registry(registry)
    }

    /// The core registry the desktop app shares.
    pub fn from_registry(registry: ProviderRegistry) -> Self {
        Self {
            registry,
            bootstrap_timeout: fs::BOOTSTRAP_TIMEOUT,
            presence_debounce: domain::PRESENCE_DEBOUNCE,
        }
    }

    /// A longer or shorter settle time for the visible set, for tests.
    #[doc(hidden)]
    pub fn with_presence_debounce(mut self, debounce: Duration) -> Self {
        self.presence_debounce = debounce;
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

/// A saved workspace as the last `Workspaces.list` or `open` saw it: what a
/// link is matched to without starting the workspace.
#[derive(Debug, Clone)]
pub(crate) struct SavedWorkspace {
    pub key: WorkspaceKey,
    /// The web origin of the saved account, when the provider knows it.
    pub origin: Option<String>,
    pub entry: WorkspaceEntry,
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
    /// The state in words: "Waiting", "In progress" or "Done".
    pub state_text: String,
}

/// How one workspace's first sync stands as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FirstSyncPhase {
    Syncing,
    Failed,
    Ready,
}

/// The first-sync screen, in the current language.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FirstSyncView {
    pub title: String,
    pub body: String,
    pub percent: u8,
    pub percent_text: String,
    pub steps: Vec<SyncStepView>,
    pub phase: FirstSyncPhase,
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
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, uniffi::Enum)]
pub enum ChangeKind {
    Conversations,
    Members,
    Connection,
    Session,
    /// Something the sidebar shows changed without the conversations
    /// changing: notification levels or mutes, a live call.
    Sidebar,
    /// Someone on screen became active or away.
    Presence,
    /// The stored sidebar settings changed (custom sections, sort, "Unreads"),
    /// by `set_setting` or found by `reload`.
    SidebarSettings,
    /// What `conversation` (an id the app passed to `Session.open`) shows
    /// changed: a history page or an older one arrived, the read state moved,
    /// or the first page failed or was asked again. Check a batch with
    /// `timeline_affected`.
    Timeline {
        conversation: String,
    },
    /// What the thread under `root` (a ts) of `conversation` shows changed:
    /// replies arrived or were edited, the first page landed or failed, a
    /// reply was sent. Check a batch with `thread_affected`.
    Thread {
        conversation: String,
        root: String,
    },
    /// What the profile of `user` shows changed: it loaded, failed or was
    /// asked again, their status, do-not-disturb or live call moved. Check a
    /// batch with `profile_affected`.
    Profile {
        user: String,
    },
    /// Only the navigation bar of `conversation` changed (its peer's
    /// presence): pull `header` and leave the timeline alone. Check a batch
    /// with `header_affected`.
    Header {
        conversation: String,
    },
}

/// Whether `kinds` (one `on_changed` batch) says the header of
/// `conversation` changed and the timeline did not have to.
#[uniffi::export]
pub fn header_affected(kinds: Vec<ChangeKind>, conversation: String) -> bool {
    kinds
        .iter()
        .any(|k| matches!(k, ChangeKind::Header { conversation: c } if *c == conversation))
}

/// Whether `kinds` (one `on_changed` batch) says the timeline of
/// `conversation` changed: a `Timeline` of it or `Members` (names, mentions).
/// `Conversations` is left out on purpose: it comes with every message in any
/// conversation, so the open timeline would be rebuilt for each; a renamed
/// conversation named in a text shows at the next `Timeline`. A clock setting
/// has no kind: pull the timeline again after changing it. Apps call it
/// instead of copying the rule.
#[uniffi::export]
pub fn timeline_affected(kinds: Vec<ChangeKind>, conversation: String) -> bool {
    kinds.iter().any(|k| match k {
        ChangeKind::Timeline { conversation: c } => *c == conversation,
        // Author names and mentions come from the members.
        ChangeKind::Members => true,
        _ => false,
    })
}

/// Whether `kinds` (one `on_changed` batch) says the thread under `root` of
/// `conversation` changed: a `Thread` of it, `Members` (names, mentions) or
/// `Conversations` (the title after a rename). A reply also changes the root's reply count in the conversation's own
/// timeline, which reports a `Timeline` as usual. Apps call it instead of
/// copying the rule.
#[uniffi::export]
pub fn thread_affected(kinds: Vec<ChangeKind>, conversation: String, root: String) -> bool {
    kinds.iter().any(|k| match k {
        ChangeKind::Thread {
            conversation: c,
            root: r,
        } => *c == conversation && *r == root,
        // Author names and mentions come from the members; a renamed
        // conversation is in the title.
        ChangeKind::Members | ChangeKind::Conversations => true,
        _ => false,
    })
}

/// Whether `kinds` (one `on_changed` batch) says the profile of `user`
/// changed: a `Profile` of them, or `Members` (names, status), `Presence`
/// (their dot) or `Conversations` (the direct message with them). Apps call it
/// instead of copying the rule.
#[uniffi::export]
pub fn profile_affected(kinds: Vec<ChangeKind>, user: String) -> bool {
    kinds.iter().any(|k| match k {
        ChangeKind::Profile { user: u } => *u == user,
        ChangeKind::Members | ChangeKind::Presence | ChangeKind::Conversations => true,
        _ => false,
    })
}

/// Whether `kinds` (one `on_changed` batch) can change what `sidebar` returns:
/// true for `Conversations`, `Members`, `Sidebar`, `Presence` and
/// `SidebarSettings`. Apps call
/// it instead of copying the rule.
#[uniffi::export]
pub fn sidebar_affected(kinds: Vec<ChangeKind>) -> bool {
    kinds.iter().any(|k| {
        matches!(
            k,
            ChangeKind::Conversations
                | ChangeKind::Members
                | ChangeKind::Sidebar
                | ChangeKind::Presence
                | ChangeKind::SidebarSettings
        )
    })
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

/// The reducer state of a session, read by `list` for its expiry.
type SharedState = Arc<Mutex<WorkspaceState>>;

/// The core's settings, shared with the sessions that read them.
pub(crate) type SharedSettings = Arc<Mutex<SettingsStore>>;

/// The stored sidebar settings of `key`, the defaults without a settings store.
fn sidebar_settings(settings: Option<&SharedSettings>, key: &WorkspaceKey) -> SidebarSettings {
    settings.map_or_else(SidebarSettings::default, |s| {
        locked(s).for_workspace(key).sidebar
    })
}

pub(crate) fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// What a session shows for its first sync, read by the app and written by
/// the session's task.
struct Shared {
    locale: Arc<Mutex<String>>,
    name: Mutex<String>,
    progress: Mutex<fs::SyncProgress>,
    /// The localizer of the current locale: one entry, rebuilt only when the
    /// locale changes (building one parses every catalog).
    localizer: Mutex<Option<(String, Arc<i18n::Localizer>)>>,
    /// The provider's message parser (the factory's).
    parser: Arc<dyn domain::ContentParser>,
    /// The session loop takes composer inputs: the provider started and the
    /// session has not ended. Set and cleared by the loop (and by `end`); a
    /// send reads it before it clears a draft.
    connected: AtomicBool,
    /// The first bootstrap is done (`on_ready` is due or delivered).
    ready: AtomicBool,
    /// The threads whose replies could not be fetched and have not been
    /// asked again; set by the session loop, read by `thread`.
    replies_failed: Arc<Mutex<HashSet<MessageId>>>,
    /// The person `message_person` last returned `Pending` for, until it
    /// settles (see `ProfileView.message_pending`). At most one.
    message_pending: Arc<Mutex<Option<MessagePending>>>,
}

/// A "Message" ask in flight.
#[derive(Clone)]
struct MessagePending {
    user: UserId,
    /// The core has taken the command (its older failure is forgotten), so
    /// a failure now is this ask's.
    armed: bool,
}

impl Shared {
    /// Ends the "Message" ask when its person is not `keep`, the profile the
    /// app shows from now on. Synchronous, so an ask made after the app
    /// changed the profile is never taken for an older one; the command that
    /// follows tells the profiles (it names the one that was open).
    fn end_ask_unless(&self, keep: Option<&UserId>) {
        let mut pending = locked(&self.message_pending);
        if pending.as_ref().is_some_and(|m| Some(&m.user) != keep) {
            *pending = None;
        }
    }

    fn localizer(&self) -> Arc<i18n::Localizer> {
        let code = locked(&self.locale).clone();
        let mut cached = locked(&self.localizer);
        match &*cached {
            Some((c, l)) if *c == code => l.clone(),
            _ => {
                let l = Arc::new(localizer_for(&code));
                *cached = Some((code, l.clone()));
                l
            }
        }
    }

    fn view(&self) -> FirstSyncView {
        let l = self.localizer();
        let p = locked(&self.progress).clone();
        let name = locked(&self.name).clone();
        let percent = p.percent();
        FirstSyncView {
            title: fs::title(&l, &name),
            body: phone_body_text(&l),
            percent,
            percent_text: fs::percent_text(&l, percent),
            steps: p
                .steps()
                .into_iter()
                // PAR-395: nothing is saved on the phone yet, so no store step.
                // Restore it when the persistent store lands, with the deleted
                // `mobile-first-sync-key` text and `phone_key_text`.
                .filter(|(kind, _)| *kind != fs::SyncStepKind::Store)
                .map(|(kind, state)| SyncStepView {
                    kind: step_kind(kind),
                    label: fs::step_label(&l, kind),
                    detail: fs::step_detail(&l, kind, &p),
                    state: step_state(state),
                    state_text: fs::state_text(&l, state),
                })
                .collect(),
            phase: match p.phase() {
                fs::SyncPhase::Syncing => FirstSyncPhase::Syncing,
                fs::SyncPhase::Failed => FirstSyncPhase::Failed,
                fs::SyncPhase::Ready => FirstSyncPhase::Ready,
            },
            done: p.done() && !p.failed,
            failed_text: p.failed.then(|| phone_failed_text(&l, &name)),
        }
    }

    fn progress(&self) -> fs::SyncProgress {
        locked(&self.progress).clone()
    }

    fn note(&self, f: impl FnOnce(&mut fs::SyncProgress)) {
        f(&mut locked(&self.progress));
    }
}

/// The line under the title: what the phone keeps, not the desktop's words.
fn phone_body_text(l: &i18n::Localizer) -> String {
    let id = if cfg!(target_os = "ios") {
        "mobile-keystore-ios"
    } else {
        "mobile-keystore-android"
    };
    let mut args = i18n::FluentArgs::new();
    args.set("keystore", l.format("mobile", id, None).into_owned());
    l.format("mobile", "mobile-first-sync-body", Some(&args))
        .into_owned()
}

/// The failed first sync without the desktop's "main window".
fn phone_failed_text(l: &i18n::Localizer, workspace: &str) -> String {
    let mut args = i18n::FluentArgs::new();
    args.set("workspace", workspace.to_string());
    l.format("mobile", "mobile-first-sync-failed", Some(&args))
        .into_owned()
}

/// The line of a list row whose setup failed and was not skipped.
fn row_failed_text(l: &i18n::Localizer) -> String {
    l.format("mobile", "mobile-first-sync-row-failed", None)
        .into_owned()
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

// ---------- the workspace to open ----------

/// The file next to the app's data that holds the key of the workspace opened
/// last, as plain `<provider>/<id>` text (non-secret).
const LAST_FILE: &str = "last_workspace";

/// The file holding the key of the workspace just added, until it is open.
const PREFERRED_FILE: &str = "preferred_workspace";

/// One workspace key, never a token. Kept in memory and, when the app has a
/// data directory, in its file, so it survives restarts.
struct KeyRecord {
    path: Option<PathBuf>,
    key: Mutex<Option<String>>,
}

impl KeyRecord {
    fn new(dir: Option<&std::path::Path>, file: &str) -> Self {
        let path = dir.map(|d| d.join(file));
        let key = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        Self {
            path,
            key: Mutex::new(key),
        }
    }

    fn get(&self) -> Option<String> {
        locked(&self.key).clone()
    }

    /// Forgets the kept key unless it is `key`.
    fn keep_only(&self, key: &str) {
        if let Some(kept) = self.get().filter(|k| k != key) {
            self.clear(&kept);
        }
    }

    /// Remembers `key`; a write that fails keeps it for this run only.
    fn set(&self, key: &str) {
        let mut cur = locked(&self.key);
        if cur.as_deref() == Some(key) {
            return;
        }
        *cur = Some(key.to_string());
        if let Some(path) = &self.path {
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, key).is_ok() {
                let _ = std::fs::rename(&tmp, path);
            }
        }
    }

    /// Forgets `key`, if it is the one kept.
    fn clear(&self, key: &str) {
        let mut cur = locked(&self.key);
        if cur.as_deref() != Some(key) {
            return;
        }
        *cur = None;
        if let Some(path) = &self.path {
            let _ = std::fs::remove_file(path);
        }
    }
}

// ---------- the service ----------

pub(crate) enum SessionCmd {
    Retry,
    Pause,
    Resume,
    /// The conversations whose rows are on screen.
    Watch(Vec<ConversationId>),
    Close,
    /// The settings were loaded again.
    Settings,
    /// A closed session of this workspace left something in `Run::unsent`.
    Unsent,
    /// The app shows this conversation (`Input::Open`).
    Open(ConversationId),
    /// The app's focus: which conversation, and whether it is scrolled to the
    /// bottom. `None` is `blur`.
    Focus(Option<(ConversationId, bool)>),
    /// The app shows this message of its conversation (`Input::OpenAt`).
    OpenAt(MessageId),
    LoadOlder(ConversationId),
    RetryHistory(ConversationId),
    /// The app shows this thread: one more viewer for the core.
    OpenThread(MessageId),
    CloseThread(MessageId),
    /// The app's thread focus: which thread, and whether it is scrolled to
    /// the bottom. `None` is `blur`.
    FocusThread(Option<(MessageId, bool)>),
    RetryThread(MessageId),
    /// The person whose profile the app shows now (the latest one still
    /// viewed), or `None` when none is (`Input::OpenProfile` or
    /// `CloseProfile`).
    Profile(Option<UserId>),
    /// The app asks for the direct message with this person
    /// (`Input::OpenDirect`).
    OpenDirect(UserId),
    /// A composer input (a send, a reply, a retry, a discard, typing).
    Apply(Box<Input>),
}

/// Everything one session's task needs.
struct Run {
    factory: Arc<dyn ProviderFactory>,
    key: WorkspaceKey,
    listener: Arc<dyn SessionListener>,
    gate: Arc<RunGate>,
    shared: Arc<Shared>,
    cmds: UnboundedReceiver<SessionCmd>,
    state: SharedState,
    composer: Arc<Composer>,
    timeout: Duration,
    debounce: Duration,
    last: Arc<KeyRecord>,
    preferred: Arc<KeyRecord>,
    settings: Option<SharedSettings>,
    /// The sidebar settings the app was last told of.
    seen: SidebarSettings,
    /// The web origin of each started workspace, for matching links to it.
    origins: Origins,
    /// The open sessions, to leave when this one stops.
    current: Arc<Mutex<HashMap<String, OpenSession>>>,
    /// What passes from a closed session's outbox to the next session.
    unsent: SharedUnsent,
    /// The open conversation and its peer's presence as the app last had it
    /// in the navigation bar.
    bar: Mutex<Option<(ConversationId, Option<bool>)>>,
}

/// The web origin of each workspace whose provider is running, by key, with
/// the session (its gate) that started it.
pub(crate) type Origins = Arc<Mutex<HashMap<String, (Arc<RunGate>, String)>>>;

/// An open session's callback gate, command channel, drafts and state, by key.
pub(crate) type OpenSession = (
    Arc<RunGate>,
    UnboundedSender<SessionCmd>,
    Arc<Composer>,
    Arc<Mutex<WorkspaceState>>,
);

/// Saves the drafts of a session that closes. One whose sign-in expired also
/// turns its unsent messages into drafts: signing in again does not send them.
/// They leave the outbox, so closing twice restores once. The messages of any
/// other session go to the next one (`Run::hand_over`).
fn close_drafts(composer: &Composer, state: &Mutex<WorkspaceState>) {
    composer.flush_all();
    let unsent = {
        let mut st = locked(state);
        let unsent = match st.session {
            SessionState::Expired => st.outbox().to_vec(),
            _ => Vec::new(),
        };
        for item in &unsent {
            reduce(&mut st, Input::Discard(item.id.clone()));
        }
        unsent
    };
    composer.close(&unsent);
}

/// Forgets the origin of `key` when `gate`'s session is the one that set it.
fn drop_origin(origins: &Origins, key: &str, gate: &Arc<RunGate>) {
    let mut o = locked(origins);
    if o.get(key).is_some_and(|(g, _)| Arc::ptr_eq(g, gate)) {
        o.remove(key);
    }
}

/// Takes the session of `gate` out of the open ones (a newer session of the
/// same key stays) and forgets its origin.
fn release(
    current: &Mutex<HashMap<String, OpenSession>>,
    origins: &Origins,
    key: &str,
    gate: &Arc<RunGate>,
) {
    let removed = {
        let mut c = locked(current);
        if c.get(key).is_some_and(|(g, ..)| Arc::ptr_eq(g, gate)) {
            c.remove(key)
        } else {
            None
        }
    };
    drop(removed);
    drop_origin(origins, key, gate);
}
/// The saved workspaces of the wired providers and their sessions. Keep one
/// for the app's lifetime.
#[derive(uniffi::Object)]
pub struct Workspaces {
    pub(crate) providers: Arc<SessionProviders>,
    locale: Arc<Mutex<String>>,
    /// The state of the latest session of each key (its `session` says whether
    /// the session expired in this run).
    pub(crate) states: Mutex<HashMap<String, SharedState>>,
    tx: UnboundedSender<Box<Run>>,
    thread: ThreadId,
    /// The latest session of each key: reopening silences the one before.
    pub(crate) current: Arc<Mutex<HashMap<String, OpenSession>>>,
    /// The web origin of each workspace whose provider runs, by key (one
    /// entry per workspace): what a permalink's host is matched against.
    pub(crate) origins: Origins,
    /// The saved workspaces as the last `list` (replaced wholesale) and
    /// `open` (its key) saw them: one entry per saved account, never more.
    pub(crate) saved: Mutex<Vec<SavedWorkspace>>,
    /// Counts the jumps of every session, so a reopened session never repeats
    /// a `seq` the app already handled.
    jumps: Arc<AtomicU64>,
    /// The workspace opened last, for `launch_key`.
    last: Arc<KeyRecord>,
    preferred: Arc<KeyRecord>,
    /// None for a service without a core (sidebar defaults).
    settings: Option<SharedSettings>,
    /// What the sessions keep between opens (the drafts). In memory for now;
    /// the persistent store replaces it here.
    store: Arc<dyn Store>,
    /// Who the drafts of each workspace belong to (one entry per workspace
    /// opened).
    draft_owners: Mutex<HashMap<WorkspaceKey, DraftOwner>>,
    /// The unsent messages between two sessions of each workspace (one entry
    /// per workspace opened).
    unsent: Mutex<HashMap<WorkspaceKey, SharedUnsent>>,
}

impl Workspaces {
    /// A service over the providers `source` builds. The real one passes the
    /// wired providers; tests pass fakes so nothing touches the network.
    #[doc(hidden)]
    pub fn with_providers(
        locale: Arc<Mutex<String>>,
        source: SessionSource,
    ) -> Result<Arc<Self>, ParlaError> {
        Self::with_providers_at(locale, source, None)
    }

    /// As `with_providers`, keeping the last opened workspace in `state_dir`
    /// (in memory only when none).
    #[doc(hidden)]
    pub fn with_providers_at(
        locale: Arc<Mutex<String>>,
        source: SessionSource,
        state_dir: Option<PathBuf>,
    ) -> Result<Arc<Self>, ParlaError> {
        Self::build(locale, source, state_dir, None)
    }

    pub(crate) fn build(
        locale: Arc<Mutex<String>>,
        source: SessionSource,
        state_dir: Option<PathBuf>,
        settings: Option<SharedSettings>,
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
            states: Mutex::new(HashMap::new()),
            tx,
            thread: thread.thread().id(),
            current: Arc::new(Mutex::new(HashMap::new())),
            origins: Arc::new(Mutex::new(HashMap::new())),
            saved: Mutex::new(Vec::new()),
            jumps: Arc::new(AtomicU64::new(0)),
            last: Arc::new(KeyRecord::new(state_dir.as_deref(), LAST_FILE)),
            preferred: Arc::new(KeyRecord::new(state_dir.as_deref(), PREFERRED_FILE)),
            settings,
            store: Arc::new(MemoryStore::default()),
            draft_owners: Mutex::new(HashMap::new()),
            unsent: Mutex::new(HashMap::new()),
        }))
    }

    /// Tells every session to look at its settings again.
    pub(crate) fn settings_changed(&self) {
        for (_, tx, ..) in locked(&self.current).values() {
            let _ = tx.send(SessionCmd::Settings);
        }
    }

    /// The store the sessions keep drafts in, for tests.
    #[doc(hidden)]
    pub fn store(&self) -> Arc<dyn Store> {
        self.store.clone()
    }

    /// Puts the account `info` into the snapshot (replacing its key's entry),
    /// keeping the origin an earlier `list` read.
    fn remember_saved(&self, factory: &dyn ProviderFactory, info: AccountInfo) {
        let known = locked(&self.saved)
            .iter()
            .find(|w| w.key == info.key)
            .map(|w| w.origin.clone());
        let origin = known.unwrap_or_else(|| factory.account_web_origin(&info.key));
        let w = self.saved_workspace(factory, info, origin);
        let mut saved = locked(&self.saved);
        match saved.iter_mut().find(|s| s.key == w.key) {
            Some(slot) => *slot = w,
            None => saved.push(w),
        }
    }

    fn saved_workspace(
        &self,
        factory: &dyn ProviderFactory,
        info: AccountInfo,
        origin: Option<String>,
    ) -> SavedWorkspace {
        let key = info.key.to_string();
        let expired = locked(&self.states)
            .get(&key)
            .is_some_and(|s| locked(s).session == SessionState::Expired);
        let status = if expired || !factory.has_credential(&info.key) {
            WorkspaceStatus::Expired
        } else {
            WorkspaceStatus::Ready
        };
        SavedWorkspace {
            entry: WorkspaceEntry {
                provider: info.key.provider.0.clone(),
                initials: domain::initials(&info.name),
                name: info.name.to_string(),
                org: info.org.map(|o| o.name.to_string()),
                key,
                status,
            },
            key: info.key,
            origin,
        }
    }

    fn on_bridge_thread(&self) -> bool {
        std::thread::current().id() == self.thread
    }
}

#[uniffi::export]
impl Workspaces {
    /// The saved workspaces, in the providers' order. Reads account files: call
    /// it off the main thread.
    pub fn list(&self) -> Vec<WorkspaceEntry> {
        let mut saved = Vec::new();
        for factory in self.providers.registry.factories() {
            for info in factory.account_info() {
                let origin = factory.account_web_origin(&info.key);
                saved.push(self.saved_workspace(factory.as_ref(), info, origin));
            }
        }
        let out = saved.iter().map(|w| w.entry.clone()).collect();
        *locked(&self.saved) = saved;
        out
    }

    /// The saved workspace `key` as the last `list` or `open` saw it.
    /// Memory only, so it may run on the main thread; `None` for a key the
    /// snapshot does not hold (not saved, or no `list` or `open` yet).
    pub fn entry(&self, key: String) -> Option<WorkspaceEntry> {
        let key = WorkspaceKey::from_str(&key).ok()?;
        locked(&self.saved)
            .iter()
            .find(|w| w.key == key)
            .map(|w| w.entry.clone())
    }

    /// The workspace to open at launch: the one kept by `prefer` while it is
    /// saved and signed in, else the one whose session was ready last while it
    /// is still saved, else the first saved one (the desktop rule,
    /// `domain::launch_key`); none without saved workspaces. A failed open
    /// never counts. It survives restarts. Reads account files: call it off
    /// the main thread.
    pub fn launch_key(&self) -> Option<String> {
        if let Some(key) = self.preferred.get() {
            let signed_in = WorkspaceKey::from_str(&key).is_ok_and(|parsed| {
                self.providers
                    .registry
                    .find_account(&parsed)
                    .is_some_and(|(factory, _)| factory.has_credential(&parsed))
            });
            if signed_in {
                return Some(key);
            }
            self.preferred.clear(&key);
        }
        let saved: Vec<String> = self
            .providers
            .registry
            .factories()
            .iter()
            .flat_map(|f| f.account_info())
            .map(|a| a.key.to_string())
            .collect();
        domain::launch_key(&saved, self.last.get().as_ref())
    }

    /// Keeps `key` (`<provider>/<id>`) as the workspace to open (the one just
    /// added) until a session of it is ready, or it is removed or signed out.
    /// Anything that is not a workspace key is ignored. Writes a file: call it
    /// off the main thread.
    pub fn prefer(&self, key: String) {
        if let Ok(parsed) = WorkspaceKey::from_str(&key) {
            self.preferred.set(&parsed.to_string());
        }
    }

    /// The user chose the workspace `key` over the others: a different one kept
    /// by `prefer` is dropped. Writes a file: call it off the main thread.
    pub fn chose(&self, key: String) {
        if let Ok(parsed) = WorkspaceKey::from_str(&key) {
            self.preferred.keep_only(&parsed.to_string());
        }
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
        let Some((factory, info)) = self.providers.registry.find_account(&parsed) else {
            return Err(ParlaError::InvalidInput {
                detail: format!("{key} is not a saved workspace"),
            });
        };
        let name = info.name.to_string();
        let key = parsed.to_string();
        self.remember_saved(factory.as_ref(), info);
        // A session starts from what the one before it knew of the expiry.
        let mut state = WorkspaceState::new(
            parsed.clone(),
            (settings::Settings::default().performance.message_window as usize).max(1),
        );
        // The app reports where a thread is read (`focus_thread`).
        state.thread_reads_by_focus = true;
        if let Some(old) = locked(&self.states).get(&key) {
            state.session = locked(old).session;
        }
        let encoder = factory.encoder();
        let state = Arc::new(Mutex::new(state));
        let shared_state = state.clone();
        locked(&self.states).insert(key.clone(), state.clone());
        let gate = RunGate::new();
        let (cmd_tx, cmds) = unbounded_channel();
        let shared = Arc::new(Shared {
            locale: self.locale.clone(),
            name: Mutex::new(name),
            progress: Mutex::new(fs::SyncProgress::default()),
            localizer: Mutex::new(None),
            parser: factory.content_parser(),
            connected: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            replies_failed: Arc::new(Mutex::new(HashSet::new())),
            message_pending: Arc::new(Mutex::new(None)),
        });
        let seen = sidebar_settings(self.settings.as_ref(), &parsed);
        let owner = locked(&self.draft_owners)
            .entry(parsed.clone())
            .or_default()
            .clone();
        let unsent = locked(&self.unsent)
            .entry(parsed.clone())
            .or_default()
            .clone();
        let composer = Arc::new(Composer::new(
            self.store.clone(),
            parsed.clone(),
            encoder,
            owner,
        ));
        let run = Box::new(Run {
            composer: composer.clone(),
            settings: self.settings.clone(),
            seen,
            factory,
            key: parsed.clone(),
            listener,
            gate: gate.clone(),
            shared: shared.clone(),
            cmds,
            state,
            timeout: self.providers.bootstrap_timeout,
            debounce: self.providers.presence_debounce,
            last: self.last.clone(),
            preferred: self.preferred.clone(),
            origins: self.origins.clone(),
            current: self.current.clone(),
            unsent,
            bar: Mutex::new(None),
        });
        // The old entry is released before it is cancelled: cancelling waits
        // for a callback in flight, which may call back into `open`.
        let old = locked(&self.current).insert(
            key.clone(),
            (
                gate.clone(),
                cmd_tx.clone(),
                composer.clone(),
                shared_state.clone(),
            ),
        );
        if let Some((old_gate, old_tx, old_composer, old_state)) = old {
            // The old session's drafts reach the store before it goes.
            close_drafts(&old_composer, &old_state);
            old_gate.cancel(self.on_bridge_thread());
            let _ = old_tx.send(SessionCmd::Close);
        }
        if self.tx.send(run).is_err() {
            return Err(ParlaError::Io {
                detail: "the session bridge is not running".into(),
            });
        }
        Ok(Arc::new(Session {
            composer,
            settings: self.settings.clone(),
            workspace: parsed,
            key,
            shared,
            state: shared_state,
            gate,
            cmds: cmd_tx,
            bridge: self.thread,
            closed: AtomicBool::new(false),
            reveal: Mutex::new(Reveal::default()),
            viewers: Mutex::new(HashMap::new()),
            thread_reveal: Mutex::new(HashMap::new()),
            profile_viewers: Mutex::new(ProfileViewers::default()),
            jumps: self.jumps.clone(),
            current: self.current.clone(),
            origins: self.origins.clone(),
        }))
    }

    /// A new, empty first-sync list that follows sessions the app tracks.
    pub fn first_sync_list(&self) -> Arc<FirstSyncList> {
        Arc::new(FirstSyncList {
            locale: self.locale.clone(),
            providers: self.providers.clone(),
            preferred: self.preferred.clone(),
            inner: Mutex::new(fs::FirstSyncList::default()),
            tracked: Mutex::new(HashMap::new()),
        })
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

// ---------- the first-sync list ----------

/// One workspace of the first-sync list, besides the one shown.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FirstSyncRowView {
    pub key: String,
    pub name: String,
    /// "Done", "Waiting", its percent, or why its setup failed.
    pub status_text: String,
    /// Done without a failure, or skipped. A failed row stays not done.
    pub done: bool,
    /// Its setup failed and it was not skipped: it stays marked, and it comes
    /// back as `current` once every other row is done, so Try again is
    /// reachable.
    pub failed: bool,
}

/// The first-sync list as it stands now, in the current language.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FirstSyncListView {
    /// The key of the workspace being set up (its session's `first_sync` has
    /// the screen); none when the list is empty. Once every row is done it is
    /// a failed row that was not skipped, so Try again stays reachable.
    pub current: Option<String>,
    /// `current` is a row whose setup failed and was not skipped: show it,
    /// with its error and Try again, instead of leaving the screen.
    pub current_failed: bool,
    /// The other workspaces, in order.
    pub others: Vec<FirstSyncRowView>,
    /// The label over `others`.
    pub next_text: String,
    /// The names of the workspaces that finished without a failure.
    pub ready_names: Vec<String>,
    /// Every workspace is done (a failure or a skip counts).
    pub finished: bool,
}

/// The workspaces of a first sync, one after another or all at once, as the
/// same neutral list the desktop app uses. Add the workspaces a sign-in
/// brought, `track` each one's session, and read `view`: it follows the
/// tracked sessions without callbacks.
#[derive(uniffi::Object)]
pub struct FirstSyncList {
    locale: Arc<Mutex<String>>,
    /// Where `sign_in_again` finds the saved workspace's name.
    providers: Arc<SessionProviders>,
    /// A workspace skipped, or left failed by a finished list with another
    /// one ready, is no longer the one to open.
    preferred: Arc<KeyRecord>,
    inner: Mutex<fs::FirstSyncList>,
    /// The session of each key being followed.
    tracked: Mutex<HashMap<String, Arc<Shared>>>,
}

impl FirstSyncList {
    /// Copies what the tracked sessions know into the list.
    fn pull(&self) {
        let tracked: Vec<(String, Arc<Shared>)> = locked(&self.tracked)
            .iter()
            .map(|(k, s)| (k.clone(), s.clone()))
            .collect();
        let mut inner = locked(&self.inner);
        for (key, shared) in tracked {
            inner.set_progress(&key, shared.progress());
        }
        if let Some(key) = self.preferred.get()
            && inner.moved_past(&key)
        {
            self.preferred.clear(&key);
        }
    }
}

#[uniffi::export]
impl FirstSyncList {
    /// A sign-in finished with these candidates and refreshed workspace keys.
    /// Only the verified candidates count; the new ones go to the end. True
    /// when it brought something to set up (a new workspace, or the one the
    /// list waited for).
    pub fn add(&self, added: Vec<CandidateView>, refreshed: Vec<String>) -> bool {
        let added: Vec<(String, String)> = added
            .into_iter()
            .filter(|c| c.ready)
            .map(|c| (c.key, c.name))
            .collect();
        let mut inner = locked(&self.inner);
        let waited = inner.awaiting().map(str::to_string);
        let took = inner.after_sign_in(added, &refreshed);
        drop(inner);
        if took && let Some(k) = waited.filter(|k| refreshed.contains(k)) {
            // The old session of a workspace that signed in again is stale.
            locked(&self.tracked).remove(&k);
        }
        took
    }

    /// Follows `session`: its progress moves its row. Tracking a key again
    /// replaces the session before.
    pub fn track(&self, session: Arc<Session>) {
        locked(&self.tracked).insert(session.key.clone(), session.shared.clone());
        self.pull();
    }

    /// The user moved on from `key`: it counts as done, not ready, and is no
    /// longer preferred (see `Workspaces.prefer`). Writes a file.
    pub fn skip(&self, key: String) {
        self.preferred.clear(&key);
        locked(&self.tracked).remove(&key);
        locked(&self.inner).skip(&key);
    }

    /// `key`'s sign-in expired: the list waits for a sign-in (`add`).
    pub fn await_sign_in(&self, key: String) {
        locked(&self.inner).await_sign_in(&key);
    }

    /// A saved workspace whose sign-in expired and is not a row yet: it is
    /// added (named as `Workspaces.list()` names it) and the list waits for a
    /// sign-in (`add`). If the sign-in brings another account, the row is
    /// skipped. False, and nothing changes, for a key that is malformed or not
    /// saved.
    pub fn sign_in_again(&self, key: String) -> bool {
        let Ok(parsed) = WorkspaceKey::from_str(&key) else {
            return false;
        };
        let Some((_, info)) = self.providers.registry.find_account(&parsed) else {
            return false;
        };
        let canonical = parsed.to_string();
        locked(&self.tracked).remove(&canonical);
        locked(&self.inner).sign_in_again(&canonical, &info.name);
        true
    }

    pub fn view(&self) -> FirstSyncListView {
        self.pull();
        let l = localizer_for(&locked(&self.locale));
        let inner = locked(&self.inner);
        let current = inner.current();
        let rows = inner.rows();
        FirstSyncListView {
            current: rows.get(current).map(|w| w.key.clone()),
            current_failed: inner.row_failed(current),
            others: rows
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != current)
                .map(|(i, w)| {
                    let failed = inner.row_failed(i);
                    FirstSyncRowView {
                        key: w.key.clone(),
                        name: w.name.clone(),
                        status_text: if failed {
                            row_failed_text(&l)
                        } else {
                            inner.row_status(&l, i)
                        },
                        done: w.progress.done() && !failed,
                        failed,
                    }
                })
                .collect(),
            next_text: fs::next_text(&l),
            ready_names: inner.ready_names(),
            finished: inner.finished(),
        }
    }
}

/// One open workspace. Keep it for as long as the workspace is shown; dropping
/// it closes it.
#[derive(uniffi::Object)]
pub struct Session {
    composer: Arc<Composer>,
    key: String,
    workspace: WorkspaceKey,
    settings: Option<SharedSettings>,
    shared: Arc<Shared>,
    state: SharedState,
    gate: Arc<RunGate>,
    cmds: UnboundedSender<SessionCmd>,
    bridge: ThreadId,
    closed: AtomicBool,
    /// The jump `focus_message` asked for.
    reveal: Mutex<Reveal>,
    /// The threads the app has open and how many times: what `close_thread`
    /// and `end` hand back to the core.
    viewers: Mutex<HashMap<MessageId, u32>>,
    /// The reply each open thread was asked to scroll to, with its jump
    /// number; ends with the thread, its blur or another thread's focus.
    thread_reveal: Mutex<HashMap<MessageId, (MessageId, u64)>>,
    /// The profiles the app has open; see `open_profile`.
    profile_viewers: Mutex<ProfileViewers>,
    jumps: Arc<AtomicU64>,
    current: Arc<Mutex<HashMap<String, OpenSession>>>,
    origins: Origins,
}

/// The profiles the app shows: how many viewers each has, and the order they
/// were opened in. The core holds one open profile; it is the latest one that
/// is still viewed. Bounded by what the app has open.
#[derive(Default)]
struct ProfileViewers {
    counts: HashMap<UserId, u32>,
    /// Viewed people, the most recently opened last.
    order: Vec<UserId>,
}

impl ProfileViewers {
    fn latest(&self) -> Option<UserId> {
        self.order.last().cloned()
    }

    fn bump(&mut self, user: &UserId) {
        self.order.retain(|u| u != user);
        self.order.push(user.clone());
    }
}

/// The message the app was sent to, and how many jumps there were.
#[derive(Default)]
struct Reveal {
    /// The number of the jump to `target`.
    seq: u64,
    /// The message to scroll to, until `blur` or the focus of another
    /// conversation.
    target: Option<MessageId>,
}

impl Session {
    fn send_cmd(&self, cmd: SessionCmd) {
        let _ = self.cmds.send(cmd);
    }

    /// Ends the jump unless it is to `conversation`.
    fn keep_jump_for(&self, conversation: Option<&str>) {
        let mut reveal = locked(&self.reveal);
        if reveal
            .target
            .as_ref()
            .is_some_and(|t| conversation != Some(t.conversation.0.as_ref()))
        {
            reveal.target = None;
        }
    }
}

impl Session {
    fn navigate(
        &self,
        request: &SidebarRequest,
        step: impl FnOnce(
            &[domain::sidebar::NavRow<'_>],
            Option<&domain::ConversationId>,
        ) -> Option<domain::ConversationId>,
    ) -> Option<String> {
        let l = self.shared.localizer();
        let settings = sidebar_settings(self.settings.as_ref(), &self.workspace);
        sidebar::navigate(&locked(&self.state), request, &settings, &l, step)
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

    /// The sidebar as it stands now: sections, rows and their text, all from
    /// the core's rules. Pull it when `on_changed` reports `Conversations`,
    /// `Members`, `Sidebar`, `Presence` or `SidebarSettings`; the app keeps
    /// only `request`. Custom sections, the sort and "Unreads" follow the
    /// stored sidebar settings of the workspace. Call
    /// it off the main thread, as `list` is called: it holds the session's
    /// state lock while it builds the member index and sorts every section
    /// (the lock covers only that build, never a callback).
    pub fn sidebar(&self, request: SidebarRequest) -> SidebarView {
        let l = self.shared.localizer();
        let settings = sidebar_settings(self.settings.as_ref(), &self.workspace);
        sidebar::view(&locked(&self.state), &request, &settings, &l)
    }

    /// The navigation bar of `conversation` as it stands, without building
    /// its timeline; `None` until the conversation is known.
    pub fn header(&self, conversation: String) -> Option<ConversationHeader> {
        let l = self.shared.localizer();
        let id = ConversationId(Arc::from(conversation));
        let state = locked(&self.state);
        let c = state.conversations.get(&id)?;
        Some(timeline::header(&state, c, &l))
    }

    /// The timeline of `request.conversation` as it stands now: day and "New"
    /// dividers, message rows with their text as styled runs, reactions, thread
    /// summaries and file placeholders, and the top edge (loading, failed,
    /// older history, intro), all from the core's rules and in the current
    /// language. Pull it when `on_changed` says `timeline_affected` for the
    /// conversation, and at `refresh_at` (one deadline: the next "Today" or
    /// relative time change), never on a timer. Items are oldest first and keep
    /// their `key` across calls. Call it off the main thread, like `sidebar`:
    /// it holds the session's state lock while it builds the rows (the lock
    /// covers only that build, never a callback).
    pub fn timeline(&self, request: TimelineRequest) -> TimelineView {
        let l = self.shared.localizer();
        let clock = self.settings.as_ref().map_or(settings::Clock::H24, |s| {
            locked(s).for_workspace(&self.workspace).messages.clock
        });
        let tz = timeline::zone(&request.tz);
        let cx = timeline::Cx {
            parser: self.shared.parser.as_ref(),
            localizer: &l,
            clock,
        };
        let mut view = timeline::view(&locked(&self.state), &request, &tz, &cx);
        let reveal = locked(&self.reveal);
        if let Some(target) = reveal
            .target
            .as_ref()
            .filter(|t| t.conversation.0.as_ref() == request.conversation)
        {
            view.scroll_to = view
                .items
                .iter()
                .find(|i| {
                    matches!(&i.kind, timeline::TimelineItemKind::Message { row }
                        if row.ts == *target.ts.0)
                })
                .map(|i| timeline::ScrollTo {
                    key: i.key.clone(),
                    seq: reveal.seq,
                });
        }
        view
    }

    /// `request` after the user opened conversation `id`: the new selection,
    /// pinned in "Unreads" while it stays open when it was unread and not
    /// muted; opening the one already shown changes nothing. Keep the answer
    /// as the app's request. Call it off the main thread, like `sidebar`.
    pub fn select(&self, request: SidebarRequest, id: String) -> SidebarRequest {
        sidebar::select(&locked(&self.state), &request, &id)
    }

    /// The unread, non-muted conversation to open after `request.selected`,
    /// in the order `sidebar` lists them, wrapping; `None` when there is no
    /// other. Call it off the main thread, like `sidebar`.
    pub fn next_unread(&self, request: SidebarRequest) -> Option<String> {
        self.navigate(&request, domain::sidebar::next_unread)
    }

    /// Like `next_unread`, going up.
    pub fn prev_unread(&self, request: SidebarRequest) -> Option<String> {
        self.navigate(&request, domain::sidebar::prev_unread)
    }

    /// The conversation below (`forward`) or above `request.selected`, read or
    /// not, muted ones too, wrapping; with nothing selected the first (or the
    /// last). `None` when there is no other. Call it off the main thread.
    pub fn adjacent_conversation(&self, request: SidebarRequest, forward: bool) -> Option<String> {
        self.navigate(&request, |rows, selected| {
            domain::sidebar::adjacent_conversation(rows, selected, forward)
        })
    }

    /// The composer of `request`: its draft (the unsaved text, else the saved
    /// draft, plain), its placeholder ("Message #general", the person's name
    /// in a direct message, "Reply…") in the current language, and
    /// whether the draft can be sent. Call it when the composer opens, off
    /// the main thread (it reads the store).
    pub fn composer(&self, request: ComposerRequest) -> ComposerView {
        let key = draft_key(&request);
        let l = self.shared.localizer();
        let draft = self.composer.draft(&key);
        let state = locked(&self.state);
        let placeholder = composer::placeholder(&state, &key, &l);
        let also_send_label = composer::also_send_label(&state, &key, &l);
        drop(state);
        ComposerView {
            can_send: domain::can_send(&draft),
            placeholder,
            also_send_label,
            draft,
        }
    }

    /// The text of `request`'s composer changed. The core keeps the latest
    /// text in memory per conversation and thread (no timer, nothing written:
    /// `leave_composer`, `pause` and `end` save it) and tells the provider the
    /// user is typing, once per change of a non-blank text and within the
    /// provider's own rate. Answers whether the text can be sent. Call it off
    /// the main thread on each change.
    pub fn set_draft(&self, request: ComposerRequest, text: String) -> ComposerState {
        let key = draft_key(&request);
        let can_send = domain::can_send(&text);
        if self.composer.set(&key, &text) && can_send {
            self.send_cmd(SessionCmd::Apply(Box::new(Input::Typed {
                conversation: key.conversation,
                thread: key.thread,
                now: std::time::Instant::now(),
            })));
        }
        ComposerState { can_send }
    }

    /// The composer of `request` was left (another conversation, the thread
    /// closed): its unsaved text is saved. A blank text deletes the draft; a
    /// text that did not change keeps its edit time. Call it off the main
    /// thread.
    pub fn leave_composer(&self, request: ComposerRequest) {
        self.composer.flush(&draft_key(&request));
    }

    /// Sends `text` as a message of `request`'s conversation, or as a reply in
    /// its thread. The text is trimmed and encoded the way the provider
    /// writes messages; the message joins the outbox at once (`on_changed`
    /// reports the timeline; its row has a `client_id` while it is not sent)
    /// and goes out when the connection allows, in order. The draft is
    /// cleared and deleted only once the session took the message. `broadcast`
    /// also posts a thread reply to the conversation; it is ignored for a
    /// message outside a thread. `/shrug [text]` sends the text with a shrug
    /// after it, as on the desktop. A blank text, any other slash command (the
    /// bridge runs none yet) and a session that is not connected (not ready
    /// yet, or ended) or whose sign-in expired are `Rejected` with a line to
    /// show, and the draft stays. Messages still unsent when the session closes
    /// (`end`, or `open` of the same workspace) pass to the workspace's next
    /// session of the same user, with their retry; those of an expired session
    /// become drafts. A send on its way is waited for, never sent again. They
    /// are kept in memory only.
    /// Call it after `on_ready`, off the main thread.
    pub fn send(&self, request: ComposerRequest, text: String, broadcast: bool) -> SendOutcome {
        let key = draft_key(&request);
        let expired = locked(&self.state).session == SessionState::Expired;
        match self.composer.input(&key, &text, broadcast) {
            Ok(_) if expired => SendOutcome::Rejected {
                text: composer::refusal_text(&composer::Refusal::Expired, &self.shared.localizer()),
            },
            Ok((input, client_id)) => {
                let accepted = self.composer.send(&key, &text, || {
                    self.shared.connected.load(Ordering::SeqCst)
                        && self.cmds.send(SessionCmd::Apply(Box::new(input))).is_ok()
                });
                if !accepted {
                    return SendOutcome::Rejected {
                        text: composer::refusal_text(
                            &composer::Refusal::NotConnected,
                            &self.shared.localizer(),
                        ),
                    };
                }
                SendOutcome::Sent { client_id }
            }
            Err(refusal) => SendOutcome::Rejected {
                text: composer::refusal_text(&refusal, &self.shared.localizer()),
            },
        }
    }

    /// Sends the failed message `client_id` again (`MessageRow.client_id`).
    /// Ignored for one that is not failed.
    pub fn retry_send(&self, client_id: String) {
        self.send_cmd(SessionCmd::Apply(Box::new(Input::Retry(
            domain::ClientMsgId(Arc::from(client_id)),
        ))));
    }

    /// Drops the message `client_id` from the outbox and the timeline.
    pub fn discard_send(&self, client_id: String) {
        self.send_cmd(SessionCmd::Apply(Box::new(Input::Discard(
            domain::ClientMsgId(Arc::from(client_id)),
        ))));
    }

    /// Tries a failed start again. Ignored while paused or when nothing failed.
    pub fn retry(&self) {
        self.send_cmd(SessionCmd::Retry);
    }

    /// Background: drops the realtime connection and keeps the state, and
    /// saves the unsaved drafts. No callback arrives until `resume`.
    pub fn pause(&self) {
        self.composer.flush_all();
        self.send_cmd(SessionCmd::Pause);
    }

    /// Foreground: reconnects and catches up (`on_changed`), or tries a failed
    /// start again.
    pub fn resume(&self) {
        self.send_cmd(SessionCmd::Resume);
    }

    /// The rows on screen: the ids of the conversations the app shows. The
    /// core turns them into the people to watch (the peers of the direct
    /// messages among them, never you) and tells the provider, once per
    /// change; `on_changed(Presence)` follows as they come and go. Send the
    /// whole visible set each time (an empty one stops watching). Calls are
    /// debounced like the desktop's (`domain::PRESENCE_DEBOUNCE`, 300 ms): the
    /// provider hears the set once it has stopped changing, so a scroll is one
    /// watch, and an unchanged set sends nothing. Held while the session is
    /// paused or starting, and applied when it can.
    pub fn watch_visible(&self, conversation_ids: Vec<String>) {
        let ids = conversation_ids
            .into_iter()
            .map(|id| ConversationId(Arc::from(id)))
            .collect();
        self.send_cmd(SessionCmd::Watch(ids));
    }

    /// The app shows `conversation` in its main view: the core loads its
    /// first page and keeps its New marker; `on_changed(Timeline)` follows as
    /// pages arrive. Opening also marks the conversation read up to its latest
    /// known message (`Input::Open`), whatever the focus; while paused the
    /// request goes out on `resume`. Later pages are read as the focus allows
    /// (see `focus`). Call it after `on_ready`; calls before it are ignored.
    /// The core keeps nothing on disk for it.
    pub fn open(&self, conversation: String) {
        self.keep_jump_for(Some(&conversation));
        self.send_cmd(SessionCmd::Open(ConversationId(Arc::from(conversation))));
    }

    /// The app shows `conversation` at the message `ts`, as a tap on a
    /// message link does (`TapAction::OpenConversation` with a message): the
    /// core opens the conversation around that message, fetching it when it
    /// is not loaded, and keeps the conversation's New marker. The next
    /// `timeline` of the conversation carries `scroll_to` with the row's key
    /// once the row is there, and a `seq` that is one more per call, so a
    /// repeated jump to the same message scrolls again. `scroll_to` stays
    /// through repeated `focus` calls of the same conversation and ends at
    /// `blur` or at the focus or open of another conversation, so the call may
    /// come before or after the screen's own `open` and `focus`.
    /// `on_changed(Timeline)` follows. Call it after `on_ready`; before it,
    /// the call is ignored.
    pub fn focus_message(&self, conversation: String, ts: String) {
        if !self.shared.ready.load(Ordering::SeqCst) {
            return;
        }
        let id = MessageId {
            conversation: ConversationId(Arc::from(conversation)),
            ts: domain::MessageTs(Arc::from(ts)),
        };
        {
            let mut reveal = locked(&self.reveal);
            reveal.seq = self.jumps.fetch_add(1, Ordering::SeqCst) + 1;
            reveal.target = Some(id.clone());
        }
        self.send_cmd(SessionCmd::OpenAt(id));
    }

    /// The app's focus is `conversation`, scrolled to the bottom or not. While
    /// the session is resumed and the conversation is at the bottom, the core
    /// marks it read (once per newest message), including a newest page that
    /// arrives later. A paused session marks nothing read through the focus:
    /// `pause` and `resume` re-apply it as inactive and active.
    pub fn focus(&self, conversation: String, at_bottom: bool) {
        self.keep_jump_for(Some(&conversation));
        self.send_cmd(SessionCmd::Focus(Some((
            ConversationId(Arc::from(conversation)),
            at_bottom,
        ))));
    }

    /// Nothing is focused any more (the conversation was closed).
    pub fn blur(&self) {
        self.keep_jump_for(None);
        self.send_cmd(SessionCmd::Focus(None));
        self.send_cmd(SessionCmd::FocusThread(None));
    }

    /// The app shows the thread under `root` (a ts) of `conversation`: the
    /// core loads its replies (one page: it offers no older one) and marks
    /// nothing read until `focus_thread` says the replies are at the bottom.
    /// With `reply` (a ts) the next `thread` carries `scroll_to` for that
    /// reply's row once it is there, as `focus_message` does for the timeline;
    /// calling it again for an open thread moves that jump; a call without
    /// `reply` leaves a pending jump alone. Every call counts as one viewer
    /// and pairs with one `close_thread` (`end` closes what is left); the jump
    /// ends with the last close or when another thread is focused, not at
    /// `blur`. Call order: `open_thread`, then `focus_thread`; `close_thread`
    /// when the screen goes. `on_changed(Thread)` follows. Call it after
    /// `on_ready`; before it, the call is ignored.
    pub fn open_thread(&self, conversation: String, root: String, reply: Option<String>) {
        if !self.shared.ready.load(Ordering::SeqCst) {
            return;
        }
        let id = thread::root_id(&conversation, &root);
        // The count and the command change together: another call cannot
        // slip its command between them. `end` sets `closed` before it takes
        // this lock, so a call that sees it open here is drained by `end`.
        let mut viewers = locked(&self.viewers);
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        *viewers.entry(id.clone()).or_insert(0) += 1;
        if let Some(ts) = reply {
            let seq = self.jumps.fetch_add(1, Ordering::SeqCst) + 1;
            let reply_id = MessageId {
                conversation: id.conversation.clone(),
                ts: domain::MessageTs(Arc::from(ts)),
            };
            locked(&self.thread_reveal).insert(id.clone(), (reply_id, seq));
        }
        self.send_cmd(SessionCmd::OpenThread(id));
        drop(viewers);
    }

    /// The app no longer shows the thread under `root`: one viewer fewer, and
    /// the core drops the thread with the last one. A close without an open
    /// is ignored.
    pub fn close_thread(&self, conversation: String, root: String) {
        let id = thread::root_id(&conversation, &root);
        let mut viewers = locked(&self.viewers);
        match viewers.get_mut(&id) {
            Some(n) if *n > 1 => *n -= 1,
            Some(_) => {
                viewers.remove(&id);
                locked(&self.thread_reveal).remove(&id);
            }
            None => return,
        }
        self.send_cmd(SessionCmd::CloseThread(id));
        drop(viewers);
    }

    /// The thread under `root` as it stands now: the root row, the replies
    /// as timeline rows with day dividers, the top edge (loading, failed or
    /// none), `scroll_to` (see `open_thread`), the title ("Thread in
    /// #general") and `refresh_at`, all from the core's rules and in the
    /// current language. Pull it when `on_changed` says `thread_affected`,
    /// and at `refresh_at`, never on a timer. Call it off the main thread,
    /// like `timeline`. Replies are every one the core holds: it fetches one
    /// page and has no older one to ask for.
    pub fn thread(&self, request: ThreadRequest) -> ThreadView {
        let l = self.shared.localizer();
        let clock = self.settings.as_ref().map_or(settings::Clock::H24, |s| {
            locked(s).for_workspace(&self.workspace).messages.clock
        });
        let tz = timeline::zone(&request.tz);
        let cx = timeline::Cx {
            parser: self.shared.parser.as_ref(),
            localizer: &l,
            clock,
        };
        let failed = locked(&self.shared.replies_failed).clone();
        let mut view = thread::view(&locked(&self.state), &request, &failed, &tz, &cx);
        let id = thread::root_id(&request.conversation, &request.root);
        if let Some((reply, seq)) = locked(&self.thread_reveal).get(&id) {
            view.scroll_to = thread::row_key(&view.items, &reply.ts.0)
                .map(|key| timeline::ScrollTo { key, seq: *seq });
        }
        view
    }

    /// The replies of the thread under `root` failed to load: asks again.
    /// Ignored when they did not fail. `on_changed(Thread)` follows.
    pub fn retry_thread(&self, conversation: String, root: String) {
        self.send_cmd(SessionCmd::RetryThread(thread::root_id(
            &conversation,
            &root,
        )));
    }

    /// The app's thread focus is the thread under `root`, scrolled to the
    /// bottom or not. While the session is resumed and `at_bottom` is true,
    /// the core marks the thread read up to its newest reply (once per
    /// newest reply, including a page that arrives later), the way the
    /// desktop does; with `at_bottom` false nothing is marked. `blur` ends
    /// it. A paused session marks nothing.
    pub fn focus_thread(&self, conversation: String, root: String, at_bottom: bool) {
        let id = thread::root_id(&conversation, &root);
        locked(&self.thread_reveal).retain(|k, _| *k == id);
        self.send_cmd(SessionCmd::FocusThread(Some((id, at_bottom))));
    }

    /// The app shows the profile of `user`: the core loads it (and their
    /// do-not-disturb) unless it holds a fresh copy, and watches their
    /// presence while it is the latest profile opened. Every call is one
    /// viewer and pairs with one `close_profile` (`end` releases what is
    /// left). The core keeps one open profile: the latest one still viewed,
    /// so closing a profile on top of another shows the one below again.
    /// `on_changed(Profile)` follows. Call it after `on_ready`; before it,
    /// the call is ignored.
    pub fn open_profile(&self, user: String) {
        if !self.shared.ready.load(Ordering::SeqCst) {
            return;
        }
        let user = profile::user_id(&user);
        // The count and the command change together, as in `open_thread`.
        let mut viewers = locked(&self.profile_viewers);
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        *viewers.counts.entry(user.clone()).or_insert(0) += 1;
        viewers.bump(&user);
        self.shared.end_ask_unless(Some(&user));
        self.send_cmd(SessionCmd::Profile(Some(user)));
        drop(viewers);
    }

    /// The app no longer shows the profile of `user`: one viewer fewer. With
    /// the last one the core drops its open profile, or goes back to the
    /// latest one still viewed. A close without an open is ignored.
    pub fn close_profile(&self, user: String) {
        let user = profile::user_id(&user);
        let mut viewers = locked(&self.profile_viewers);
        let before = viewers.latest();
        match viewers.counts.get_mut(&user) {
            Some(n) if *n > 1 => {
                *n -= 1;
                return;
            }
            Some(_) => {
                viewers.counts.remove(&user);
                viewers.order.retain(|u| *u != user);
            }
            None => return,
        }
        let after = viewers.latest();
        if after != before {
            self.shared.end_ask_unless(after.as_ref());
            self.send_cmd(SessionCmd::Profile(after));
        }
        drop(viewers);
    }

    /// The profile of `request.user` as it stands now: names, title,
    /// pronouns, avatar letters, presence, the status while it lasts, the
    /// local time (only when their zone differs from `request.tz`), the live
    /// call, custom fields as tappable runs, whether "Message" is offered and
    /// the direct message, a phrase for a screen reader and `refresh_at`, all
    /// from the core's rules and in the current language. Pull it when
    /// `on_changed` says `profile_affected`, and at `refresh_at`, never on a
    /// timer. Call it off the main thread, like `thread`.
    pub fn profile(&self, request: ProfileRequest) -> ProfileView {
        let l = self.shared.localizer();
        let clock = self.settings.as_ref().map_or(settings::Clock::H24, |s| {
            locked(s).for_workspace(&self.workspace).messages.clock
        });
        let tz = timeline::zone(&request.tz);
        let cx = timeline::Cx {
            parser: self.shared.parser.as_ref(),
            localizer: &l,
            clock,
        };
        let asked = locked(&self.shared.message_pending)
            .as_ref()
            .is_some_and(|m| m.user.0.as_ref() == request.user);
        profile::view(&locked(&self.state), &request, &tz, &cx, asked)
    }

    /// The profile of `user` failed to load: asks again (and makes it the
    /// open one). Ignored when it did not fail or is not shown; takes
    /// effect once the provider is connected again.
    /// `on_changed(Profile)` follows.
    pub fn retry_profile(&self, user: String) {
        let user = profile::user_id(&user);
        let mut viewers = locked(&self.profile_viewers);
        if viewers.counts.contains_key(&user) && locked(&self.state).profile_load_failed(&user) {
            viewers.bump(&user);
            self.send_cmd(SessionCmd::Profile(Some(user)));
        }
        drop(viewers);
    }

    /// "Message" on a profile: `Open` with the direct message when the core
    /// holds one; `Pending` when it asks the provider to open it (the
    /// profile's `dm_conversation` turns `Some` and `on_changed(Conversations)`
    /// fires; if the provider fails, `on_changed(Profile)` fires and the
    /// profile's `message_error` is set until the next call); `Rejected` with
    /// a localised line when the session is not ready, the person is you or
    /// deactivated with no direct message, or the provider cannot open one.
    /// A direct message that exists is returned as `Open` (a closed one is
    /// reopened first), even for a deactivated person. Every call clears a
    /// `message_error` left by an earlier one.
    pub fn message_person(&self, user: String) -> MessageOutcome {
        let l = self.shared.localizer();
        let rejected = |id: &str| MessageOutcome::Rejected {
            text: timeline::text(&l, id, None),
        };
        // Not connected is not ready: a provider that is down would never
        // take the ask, so it would stay pending.
        if !self.shared.ready.load(Ordering::SeqCst)
            || !self.shared.connected.load(Ordering::SeqCst)
            || self.closed.load(Ordering::SeqCst)
        {
            return rejected("mobile-profile-message-not-ready");
        }
        let user = profile::user_id(&user);
        let state = locked(&self.state);
        // Every call forgets an earlier failure: showing the open profile
        // again clears its flag whatever this call answers.
        if let Some(open) = state.open_profile.clone()
            && state.open_direct_failed(&open)
        {
            self.send_cmd(SessionCmd::Profile(Some(open)));
        }
        let existing = profile::dm_with(&state, &user);
        if state.self_user.as_ref() == Some(&user) {
            return rejected("mobile-profile-message-unavailable");
        }
        if existing.is_none() && state.profiles.get(&user).is_some_and(|p| p.deleted) {
            return rejected("mobile-profile-deactivated");
        }
        if let Some(conversation) = existing {
            // A closed one is shown again, as the desktop does.
            let closed = profile::dm_closed(&state, &user);
            drop(state);
            if closed {
                self.send_cmd(SessionCmd::OpenDirect(user));
            }
            return MessageOutcome::Open { conversation };
        }
        if !state.caps.open_direct {
            return rejected("mobile-profile-message-unavailable");
        }
        drop(state);
        // Pending from here on, and an older failure no longer shows.
        *locked(&self.shared.message_pending) = Some(MessagePending {
            user: user.clone(),
            armed: false,
        });
        self.send_cmd(SessionCmd::OpenDirect(user));
        MessageOutcome::Pending
    }

    /// Loads the page before the oldest message of `conversation`; ignored
    /// when there is none or one is already loading. `on_changed(Timeline)`
    /// follows.
    pub fn load_older(&self, conversation: String) {
        self.send_cmd(SessionCmd::LoadOlder(ConversationId(Arc::from(
            conversation,
        ))));
    }

    /// Asks the first page of `conversation` again after it failed.
    /// `on_changed(Timeline)` reports the retry and its outcome.
    pub fn retry_history(&self, conversation: String) {
        self.send_cmd(SessionCmd::RetryHistory(ConversationId(Arc::from(
            conversation,
        ))));
    }

    /// Ends the session. No callback arrives once it returns (called from a
    /// callback, none after that callback returns); calling it again does
    /// nothing.
    pub fn end(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.shared.connected.store(false, Ordering::SeqCst);
        close_drafts(&self.composer, &self.state);
        for (id, n) in locked(&self.viewers).drain() {
            for _ in 0..n {
                self.send_cmd(SessionCmd::CloseThread(id.clone()));
            }
        }
        {
            let mut viewers = locked(&self.profile_viewers);
            if !viewers.counts.is_empty() {
                viewers.counts.clear();
                viewers.order.clear();
                self.send_cmd(SessionCmd::Profile(None));
            }
        }
        release(&self.current, &self.origins, &self.key, &self.gate);
        self.gate.cancel(std::thread::current().id() == self.bridge);
        self.send_cmd(SessionCmd::Close);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.end();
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
    caps: Capabilities,
    events: BoxStream<'static, ProviderEvent>,
    /// Kept for the whole session: `pause` suspends it and `resume`
    /// reconnects it, with its state.
    provider: Arc<dyn ChatProvider>,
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
                caps: provider.capabilities().clone(),
                events,
                provider,
            })
        };
        match tokio::time::timeout(timeout, work).await {
            Ok(done) => done,
            Err(_) => Err(ProviderError::Localized(
                domain::error_text::bootstrap_timeout(),
            )),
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
            // The reducer holds the expiry; `list` reads it from there.
            reduce(
                &mut locked(&self.state),
                Input::Provider(ProviderEvent::SessionExpired),
            );
            self.preferred.clear(&self.key.to_string());
        }
        let l = self.shared.localizer();
        let failure = SessionFailure {
            text: l.text(&domain::error_text::provider_error(e)).into_owned(),
            expired,
            can_retry: !expired,
        };
        self.gate.deliver(|| self.listener.on_failed(failure));
    }

    /// Reports sidebar settings that differ from the last ones seen. Before
    /// the first sync is done there is nothing to report: the app pulls then.
    fn check_settings(&mut self, ready: bool) {
        let now = sidebar_settings(self.settings.as_ref(), &self.key);
        if now != self.seen {
            self.seen = now;
            if ready {
                self.changed_callback(vec![ChangeKind::SidebarSettings]);
            }
        }
    }

    /// Takes `conversation` as the open one: what its bar shows now is what
    /// later presence changes are compared with.
    fn open_bar(&self, conversation: Option<ConversationId>) {
        let bar = conversation.map(|c| {
            let active = peer_active(&locked(&self.state), &c);
            (c, active)
        });
        *locked(&self.bar) = bar;
    }

    /// A `Header` when the open conversation's peer moved since the bar last
    /// showed it. `Presence` does not say who it was about.
    fn bar_change(&self) -> Option<ChangeKind> {
        let mut bar = locked(&self.bar);
        let (conversation, shown) = bar.as_mut()?;
        let now = peer_active(&locked(&self.state), conversation);
        (now != *shown).then(|| {
            *shown = now;
            ChangeKind::Header {
                conversation: conversation.0.to_string(),
            }
        })
    }

    fn changed_callback(&self, mut kinds: Vec<ChangeKind>) {
        if kinds.contains(&ChangeKind::Presence) {
            kinds.extend(self.bar_change());
        }
        if !kinds.is_empty() {
            self.gate.deliver(|| self.listener.on_changed(kinds));
        }
    }
}

/// What the app is told for one view change of the reducer, when it shows
/// any. A timeline change is also a conversations change (the sidebar shows
/// the latest message and the unread count).
fn change_kind(c: &Changed) -> Vec<ChangeKind> {
    match c {
        Changed::Conversations => vec![ChangeKind::Conversations],
        Changed::Timeline(c) => vec![
            ChangeKind::Conversations,
            ChangeKind::Timeline {
                conversation: c.0.to_string(),
            },
        ],
        Changed::Thread(root) => vec![ChangeKind::Thread {
            conversation: root.conversation.0.to_string(),
            root: root.ts.0.to_string(),
        }],
        Changed::Profile(u) => vec![ChangeKind::Profile {
            user: u.0.to_string(),
        }],
        Changed::Members => vec![ChangeKind::Members],
        Changed::Connection => vec![ChangeKind::Connection],
        Changed::Session => vec![ChangeKind::Session],
        // Both feed `sidebar` (muted, level, live-call badge). Stars arrive as
        // `Conversations`; names as `Members`; the sidebar settings are not
        // reducer state (see `Run::check_settings`). `LiveCalls` also fires when only
        // `in_live_call` changes: the extra sidebar pull is accepted.
        Changed::NotifyPrefs | Changed::LiveCalls => vec![ChangeKind::Sidebar],
        Changed::Presence => vec![ChangeKind::Presence],
        _ => Vec::new(),
    }
}

fn thread_kind(root: &MessageId) -> ChangeKind {
    ChangeKind::Thread {
        conversation: root.conversation.0.to_string(),
        root: root.ts.0.to_string(),
    }
}

/// How a round trip the session started ended.
enum Done {
    Settled(Box<Settled>),
    /// A read-marker request ended.
    MarkRead {
        conversation: ConversationId,
        ok: bool,
    },
}

/// Runs the reducer's round-trip effects through the core's `effects::Runner`
/// over a store that lives in memory only and is never written (`Persist` is
/// not served, so it stays empty), and coalesces read-marker requests. The
/// results arrive in the session loop's `inflight` arm; nothing is polled and
/// nothing is kept once a request ends.
#[derive(Default)]
struct Driver {
    /// None until the provider has started.
    runner: Option<Runner>,
    mark_read: domain::MarkReadQueue,
    inflight: FuturesUnordered<BoxFuture<'static, Done>>,
    /// The one-shot timer of `Effect::RetryOutbox`: at most one, replaced by a
    /// newer effect, `None` while nothing waits.
    retry: Option<Pin<Box<tokio::time::Sleep>>>,
    /// The threads whose replies failed to load (shared with the session).
    replies_failed: Arc<Mutex<HashSet<MessageId>>>,
    /// The "Message" ask in flight (shared with the session).
    message_pending: Arc<Mutex<Option<MessagePending>>>,
    /// The people whose `OpenDirect` call is in flight: a second ask for one
    /// arms onto that call instead of starting another, so an older call's
    /// failure cannot settle a newer ask. Bounded by the calls in flight.
    open_direct_inflight: HashSet<UserId>,
    /// The thread the app has at the bottom while the session is resumed:
    /// the only one that is read (`Input::ThreadSeen`).
    thread_read_ok: Option<MessageId>,
}

impl Driver {
    /// Ends the "Message" ask when its answer is in: the direct message
    /// exists, or it failed, or its profile is no longer the open one.
    /// Tells the profile.
    fn settle_message(&self, state: &SharedState, kinds: &mut BTreeSet<ChangeKind>) {
        let mut pending = locked(&self.message_pending);
        let Some(m) = pending.as_ref() else { return };
        if !m.armed {
            return;
        }
        let st = locked(state);
        let done = profile::dm_with(&st, &m.user).is_some()
            || st.open_direct_failed(&m.user)
            || st.open_profile.as_ref() != Some(&m.user);
        drop(st);
        if done {
            kinds.insert(ChangeKind::Profile {
                user: m.user.0.to_string(),
            });
            *pending = None;
        }
    }

    /// Ends the "Message" ask whatever its state (nothing is left to answer
    /// it) and tells the profile.
    fn end_message(&self, kinds: &mut BTreeSet<ChangeKind>) {
        if let Some(m) = locked(&self.message_pending).take() {
            kinds.insert(ChangeKind::Profile {
                user: m.user.0.to_string(),
            });
        }
    }

    fn started(&mut self, provider: Arc<dyn ChatProvider>, key: WorkspaceKey) {
        self.runner = Some(Runner {
            provider,
            store: Arc::new(MemoryStore::default()),
            workspace: key,
            history_page: domain::HISTORY_PAGE,
        });
    }

    /// The provider is gone: what was in flight is dropped.
    ///
    /// Profile loads among them are settled as failed by the caller
    /// (`Input::ProfileLoadsDropped`), so the open profile offers a retry.
    ///
    /// A "Message" ask among them ends (its call will never answer).
    fn stopped(&mut self, kinds: &mut BTreeSet<ChangeKind>) {
        self.runner = None;
        self.mark_read = domain::MarkReadQueue::default();
        self.inflight.clear();
        self.open_direct_inflight.clear();
        self.retry = None;
        self.end_message(kinds);
    }

    /// Whether this bridge runs `e`: history pages, older and newer pages,
    /// gap fills, read markers, sends and replies, typing and the outbox
    /// retry timer. The rest are dropped, as before this slice.
    fn serves(&self, e: &Effect) -> bool {
        self.runner.is_some()
            && matches!(
                e,
                Effect::MarkRead { .. }
                    | Effect::FetchHistory { .. }
                    | Effect::FetchOlder { .. }
                    | Effect::FetchBetween { .. }
                    | Effect::FetchAround { .. }
                    | Effect::FetchNewer { .. }
                    | Effect::CallSend { .. }
                    | Effect::CallReply { .. }
                    | Effect::FetchReplies { .. }
                    | Effect::MarkThreadRead { .. }
                    | Effect::SendTyping { .. }
                    | Effect::RetryOutbox { .. }
                    | Effect::Load(domain::Load::Profile(_) | domain::Load::DndUsers(_))
            )
    }

    fn start(&mut self, e: Effect) {
        let Some(runner) = &self.runner else { return };
        match e {
            Effect::MarkRead { conversation, ts } => {
                if let Some(ts) = self.mark_read.request(conversation.clone(), ts) {
                    self.send_mark_read(conversation, ts);
                }
            }
            Effect::SendTyping {
                conversation,
                thread,
            } => runner.provider.typing(&conversation, thread.as_ref()),
            Effect::RetryOutbox { after_secs } => {
                self.retry = Some(Box::pin(tokio::time::sleep(Duration::from_secs(
                    u64::from(after_secs),
                ))));
            }
            Effect::FetchReplies { root, after } => {
                locked(&self.replies_failed).remove(&root);
                if let Ok(f) = runner.start(Effect::FetchReplies { root, after }) {
                    self.inflight
                        .push(async move { Done::Settled(Box::new(f.await)) }.boxed());
                }
            }
            e @ (Effect::FetchHistory { .. }
            | Effect::FetchOlder { .. }
            | Effect::FetchBetween { .. }
            | Effect::FetchAround { .. }
            | Effect::FetchNewer { .. }
            | Effect::CallSend { .. }
            | Effect::CallReply { .. }
            | Effect::MarkThreadRead { .. }
            | Effect::Load(domain::Load::Profile(_) | domain::Load::DndUsers(_))) => {
                if let Ok(f) = runner.start(e) {
                    self.inflight
                        .push(async move { Done::Settled(Box::new(f.await)) }.boxed());
                }
            }
            _ => {}
        }
    }

    /// Runs a provider write the session asked for; its answer reaches the
    /// reducer as `Input::CallFinished`.
    fn start_call(&mut self, call: ProviderCall) {
        let direct = match &call {
            ProviderCall::OpenDirect(u) => Some(u.clone()),
            _ => None,
        };
        if let Some(runner) = &self.runner
            && let Ok(f) = runner.start(Effect::Call(call))
        {
            self.open_direct_inflight.extend(direct);
            self.inflight
                .push(async move { Done::Settled(Box::new(f.await)) }.boxed());
        }
    }

    fn send_mark_read(&mut self, conversation: ConversationId, ts: domain::MessageTs) {
        let Some(runner) = &self.runner else { return };
        let p = runner.provider.clone();
        self.inflight.push(
            async move {
                let ok = p.mark_read(&conversation, &ts).await.is_ok();
                Done::MarkRead { conversation, ok }
            }
            .boxed(),
        );
    }
}

/// Feeds what a round trip brought to the reducer.
fn settle_done(
    state: &SharedState,
    done: Done,
    kinds: &mut BTreeSet<ChangeKind>,
    drv: &mut Driver,
) {
    let timeline = |c: &ConversationId| ChangeKind::Timeline {
        conversation: c.0.to_string(),
    };
    match done {
        Done::MarkRead { conversation, ok } => match drv.mark_read.settle(&conversation) {
            Some(ts) => drv.send_mark_read(conversation, ts),
            None => {
                apply(
                    state,
                    Input::MarkReadSettled { conversation, ok },
                    kinds,
                    drv,
                );
            }
        },
        Done::Settled(settled) => match *settled {
            Settled::Input(i) => {
                if let Input::CallFinished {
                    call: ProviderCall::OpenDirect(u),
                    ..
                } = &i
                {
                    drv.open_direct_inflight.remove(u);
                }
                let loaded = match &i {
                    Input::RepliesLoaded { root, .. } => Some(root.clone()),
                    _ => None,
                };
                if let Some(root) = &loaded {
                    locked(&drv.replies_failed).remove(root);
                }
                apply(state, i, kinds, drv);
                // A page that lands under the thread the app has at the
                // bottom is seen at once.
                if loaded.is_some_and(|r| drv.thread_read_ok.as_ref() == Some(&r)) {
                    mark_focused_thread(state, kinds, drv);
                }
            }
            Settled::Inputs(v) => {
                for i in v {
                    apply(state, i, kinds, drv);
                }
            }
            Settled::InputFailed { input, error } => {
                if let Some(e) = &error {
                    log::warn!("round trip failed: {}", e.kind());
                }
                // The failure state is part of what the timeline shows.
                if let Input::HistoryFailed(c) | Input::OlderFailed { conversation: c } = &input {
                    kinds.insert(timeline(c));
                }
                // What follows the window cannot be reached: back to the newest
                // messages instead of a bottom that never loads (the desktop's rule).
                let stuck = match (&input, &error) {
                    (
                        Input::NewerFailed {
                            conversation,
                            after,
                        },
                        None,
                    ) if effects::newer_stuck(&locked(state), conversation, after) => {
                        Some(conversation.clone())
                    }
                    _ => None,
                };
                apply(state, input, kinds, drv);
                if let Some(c) = stuck {
                    kinds.insert(timeline(&c));
                    apply(state, Input::JumpToLatest(c), kinds, drv);
                }
            }
            Settled::Failed { effect, error } => {
                if let Some(e) = &error {
                    log::warn!("round trip failed: {}", e.kind());
                }
                // The replies of a thread still open show the failure.
                if let Effect::FetchReplies { root, .. } = &effect
                    && locked(state).threads.contains_key(root)
                {
                    locked(&drv.replies_failed).insert(root.clone());
                    kinds.insert(ChangeKind::Thread {
                        conversation: root.conversation.0.to_string(),
                        root: root.ts.0.to_string(),
                    });
                }
                // A failed older page lets load more ask again.
                if let Some(input) = WorkspaceState::older_failed_input(&effect) {
                    if let Input::OlderFailed { conversation } = &input {
                        kinds.insert(timeline(conversation));
                    }
                    apply(state, input, kinds, drv);
                }
            }
            Settled::Done => {}
        },
    }
}

/// Runs `input` through the core reducer, starts the round trips it asked for
/// and returns the kinds of data it changed. Persistence and loads are not
/// served (the state stays in memory), so only the view changes are read.
///
/// Returns the provider calls it asked for. Only `WatchPresence` is served
/// (`watch_people`); every other call is dropped by the caller for now.
fn apply(
    state: &SharedState,
    input: Input,
    kinds: &mut BTreeSet<ChangeKind>,
    drv: &mut Driver,
) -> Vec<ProviderCall> {
    let effects = reduce(&mut locked(state), input);
    let mut calls = Vec::new();
    // Profile loads no runner is there to run: settled as failed below.
    let mut dropped = Vec::new();
    for e in effects {
        match e {
            Effect::Changed(c) => {
                kinds.extend(change_kind(&c));
                // A do-not-disturb or a live call changes the open profile's
                // text; neither names a person.
                if matches!(c, Changed::Dnd | Changed::LiveCalls)
                    && let Some(u) = locked(state).open_profile.clone()
                {
                    kinds.insert(ChangeKind::Profile {
                        user: u.0.to_string(),
                    });
                }
            }
            Effect::Call(c) => calls.push(c),
            e => {
                if let Effect::Load(domain::Load::Profile(u)) = &e
                    && drv.runner.is_none()
                {
                    dropped.push(u.clone());
                    continue;
                }
                // A first page already in flight is not asked twice.
                if drv.serves(&e) && !locked(state).begin_effect(&e) {
                    continue;
                }
                // A read marker is a change of what the timeline shows.
                if let Effect::MarkRead { conversation, .. } = &e {
                    kinds.insert(ChangeKind::Timeline {
                        conversation: conversation.0.to_string(),
                    });
                }
                drv.start(e);
            }
        }
    }
    drv.settle_message(state, kinds);
    for u in dropped {
        let failed = Input::Loaded(Err((
            domain::Load::Profile(u),
            domain::ProviderError::Network("no provider".into()),
        )));
        calls.extend(apply(state, failed, kinds, drv));
    }
    calls
}

/// The presence of the peer of a direct message, when known.
fn peer_active(state: &WorkspaceState, conversation: &ConversationId) -> Option<bool> {
    let peer = state.conversations.get(conversation)?.peer.as_ref()?;
    state.presence.get(peer).copied()
}

/// Hands the reducer the people behind the rows on screen and behind the open
/// conversation; it keeps the set
/// and answers with a call only when it differs from the one it holds (and
/// the provider can watch). The call is sent without waiting for its answer.
fn watch_people(
    state: &SharedState,
    provider: &Option<Arc<dyn ChatProvider>>,
    ids: &[ConversationId],
    focus: Option<&(ConversationId, bool)>,
    kinds: &mut BTreeSet<ChangeKind>,
    drv: &mut Driver,
) {
    let Some(provider) = provider else { return };
    // The people behind the rows and the open conversation, and the profile
    // on show.
    let users: Vec<UserId> = {
        let st = locked(state);
        let mut ids = ids.to_vec();
        ids.extend(focus.map(|(c, _)| c.clone()));
        let mut set = domain::direct_peers(&st, &ids);
        set.extend(st.open_profile.clone());
        set.retain(|u| st.self_user.as_ref() != Some(u));
        set.into_iter().collect()
    };
    for call in apply(state, Input::WatchPresence(users), kinds, drv) {
        if let ProviderCall::WatchPresence(users) = call {
            let p = provider.clone();
            tokio::task::spawn_local(async move {
                // A failed watch only leaves the dots stale; the next change
                // of the set asks again.
                let _ = p.watch_presence(&users).await;
            });
        }
    }
}

/// Tells the reducer where the app's focus is; `active` is false while the
/// session is paused.
fn apply_focus(
    state: &SharedState,
    focus: Option<&(ConversationId, bool)>,
    active: bool,
    kinds: &mut BTreeSet<ChangeKind>,
    drv: &mut Driver,
) {
    let (conversation, at_bottom) = match focus {
        Some((c, b)) => (Some(c.clone()), *b),
        None => (None, false),
    };
    apply(
        state,
        Input::Focus {
            conversation,
            at_bottom,
            window_active: active,
        },
        kinds,
        drv,
    );
}

/// Tells the driver where the app's thread focus is; `active` is false while
/// the session is paused. A thread at the bottom is seen up to its newest
/// delivered reply (`Input::ThreadSeen`); one that is not marks nothing.
fn apply_thread_focus(
    state: &SharedState,
    focus: Option<&(MessageId, bool)>,
    active: bool,
    kinds: &mut BTreeSet<ChangeKind>,
    drv: &mut Driver,
) {
    drv.thread_read_ok = focus
        .filter(|(_, bottom)| *bottom && active)
        .map(|(r, _)| r.clone());
    mark_focused_thread(state, kinds, drv);
}

/// The thread at the bottom has seen the newest reply the core holds.
fn mark_focused_thread(state: &SharedState, kinds: &mut BTreeSet<ChangeKind>, drv: &mut Driver) {
    let Some(root) = drv.thread_read_ok.clone() else {
        return;
    };
    let newest = locked(state)
        .threads
        .get(&root)
        .and_then(|t| t.replies.newest_delivered_ts().cloned());
    if let Some(ts) = newest {
        apply(state, Input::ThreadSeen { root, ts }, kinds, drv);
    }
}

impl Run {
    /// Tells the app what a command changed; while paused it waits for the
    /// resume.
    fn report_cmd(
        &self,
        paused: bool,
        held: &mut BTreeSet<ChangeKind>,
        kinds: BTreeSet<ChangeKind>,
    ) {
        if paused {
            held.extend(kinds);
        } else {
            self.changed_callback(kinds.into_iter().collect());
        }
    }

    /// Takes the messages a closed session of this workspace left into the
    /// outbox, and settles the sends that ended since.
    fn take_unsent(&self, user: &UserId, kinds: &mut BTreeSet<ChangeKind>, drv: &mut Driver) {
        let Taken { items, answers } = locked(&self.unsent).take(user);
        if !items.is_empty() {
            let sending = items
                .iter()
                .filter(|i| i.state == OutboxState::Sending)
                .map(|i| i.id.clone());
            locked(&self.state).adopt_sends(sending);
            apply(&self.state, Input::OutboxLoaded(items), kinds, drv);
        }
        for answer in answers {
            apply(&self.state, answer, kinds, drv);
        }
    }

    /// Tells the open session of this workspace, if any, to look at `unsent`.
    /// Call it once this one has left `current`.
    fn poke_next(&self) {
        if let Some((_, tx, ..)) = locked(&self.current).get(&self.key.to_string()) {
            let _ = tx.send(SessionCmd::Unsent);
        }
    }

    /// The session closed: leaves its outbox to the next one and waits for the
    /// answers of its sends in flight, so none is cut short and none has to be
    /// sent again to know how it ended. It ends with the last answer.
    async fn hand_over(
        &self,
        user: &UserId,
        provider: Option<Arc<dyn ChatProvider>>,
        mut drv: Driver,
    ) {
        let items = locked(&self.state).outbox().to_vec();
        if items.is_empty() {
            return;
        }
        let mut own = locked(&self.unsent).keep(user, items);
        self.poke_next();
        if own.is_empty() {
            return;
        }
        // Only the requests go on: the next session has its own connection.
        if let Some(p) = provider {
            p.suspend();
        }
        while !own.is_empty() {
            let Some(done) = drv.inflight.next().await else {
                break;
            };
            let Done::Settled(settled) = done else {
                continue;
            };
            let Settled::Input(answer) = *settled else {
                continue;
            };
            let Input::SendFinished { id, .. } = &answer else {
                continue;
            };
            let id = id.clone();
            if let Some(at) = own.iter().position(|i| i.id == id) {
                own.remove(at);
                locked(&self.unsent).answered(user, id, answer);
                self.poke_next();
            }
        }
        // No answer will come for these: failed, with Retry.
        for item in own {
            let answer = Input::SendFinished {
                conversation: item.conversation,
                id: item.id.clone(),
                result: Err(ProviderError::Other(domain::RESTART_REASON.into())),
            };
            locked(&self.unsent).answered(user, item.id, answer);
            self.poke_next();
        }
    }
}

async fn run_session(mut r: Run) {
    let mut paused = false;
    let mut ready = false;
    let mut failed = false;
    let mut events: Option<BoxStream<'static, ProviderEvent>> = None;
    // The started provider, kept while paused (suspended, not torn down).
    let mut provider: Option<Arc<dyn ChatProvider>> = None;
    // The rows on screen, as the app last said; applied whenever it can be.
    let mut visible: Vec<ConversationId> = Vec::new();
    // One-shot settle timer, armed by a change of `visible` and reset by the
    // next one; not a repeating timer, and `None` while nothing is pending.
    let mut settle: Option<Pin<Box<tokio::time::Sleep>>> = None;
    // The round trips of the reducer's effects (history, read markers).
    let mut drv = Driver {
        replies_failed: r.shared.replies_failed.clone(),
        message_pending: r.shared.message_pending.clone(),
        ..Driver::default()
    };
    // The app's focus: the conversation and whether it is at the bottom.
    let mut focus: Option<(ConversationId, bool)> = None;
    // The conversation of `focus` the watched people were last chosen for.
    let mut watched: Option<ConversationId> = None;
    // The app's thread focus: the thread and whether it is at the bottom.
    let mut thread_focus: Option<(MessageId, bool)> = None;
    // What changed while paused, told on resume.
    let mut held: BTreeSet<ChangeKind> = BTreeSet::new();
    // Who signed in, once the bootstrap said so.
    let mut user: Option<UserId> = None;

    r.shared.note(|p| p.store_ready = true);
    r.first_sync_callback();
    let mut current: Option<Attempt> = Some(attempt(r.factory.clone(), r.key.clone(), r.timeout));

    loop {
        // Opening, changing or closing the conversation changes who is
        // watched, after the same settle as the rows. A start or a resume
        // applies it by itself.
        let open = focus.as_ref().map(|(c, _)| c);
        if open != watched.as_ref() {
            watched = open.cloned();
            r.open_bar(watched.clone());
            if !paused && ready {
                settle = Some(Box::pin(tokio::time::sleep(r.debounce)));
            }
        }
        tokio::select! {
            biased;
            cmd = r.cmds.recv() => match cmd {
                None | Some(SessionCmd::Close) => break,
                // Paused: `Resume` looks then.
                Some(SessionCmd::Settings) => {
                    if !paused {
                        r.check_settings(ready);
                    }
                }
                // Not started yet: the bootstrap takes it.
                Some(SessionCmd::Unsent) => {
                    if ready && drv.runner.is_some() && let Some(user) = &user {
                        let mut kinds = BTreeSet::new();
                        r.take_unsent(user, &mut kinds, &mut drv);
                        r.report_cmd(paused, &mut held, kinds);
                    }
                }
                Some(SessionCmd::Retry) => {
                    if failed && !paused && current.is_none() {
                        failed = false;
                        r.shared.note(|p| p.failed = false);
                        current = Some(attempt(r.factory.clone(), r.key.clone(), r.timeout));
                    }
                }
                Some(SessionCmd::Watch(ids)) => {
                    if ids != visible {
                        visible = ids;
                        // Before the start finishes or while paused the set is
                        // only held; the start and resume apply it.
                        if !paused && ready {
                            settle = Some(Box::pin(tokio::time::sleep(r.debounce)));
                        }
                    }
                }
                Some(SessionCmd::Open(c)) => {
                    if ready && drv.runner.is_some() {
                        focus = Some((c.clone(), false));
                        let mut kinds = BTreeSet::new();
                        kinds.insert(ChangeKind::Timeline { conversation: c.0.to_string() });
                        apply(&r.state, Input::Open(c), &mut kinds, &mut drv);
                        apply_focus(&r.state, focus.as_ref(), !paused, &mut kinds, &mut drv);
                        r.report_cmd(paused, &mut held, kinds);
                    }
                }
                Some(SessionCmd::OpenAt(id)) => {
                    if ready && drv.runner.is_some() {
                        focus = Some((id.conversation.clone(), false));
                        let mut kinds = BTreeSet::new();
                        kinds.insert(ChangeKind::Timeline { conversation: id.conversation.0.to_string() });
                        apply(&r.state, Input::OpenAt(id), &mut kinds, &mut drv);
                        apply_focus(&r.state, focus.as_ref(), !paused, &mut kinds, &mut drv);
                        r.report_cmd(paused, &mut held, kinds);
                    }
                }
                Some(SessionCmd::Focus(f)) => {
                    focus = f;
                    if ready && drv.runner.is_some() {
                        let mut kinds = BTreeSet::new();
                        apply_focus(&r.state, focus.as_ref(), !paused, &mut kinds, &mut drv);
                        r.report_cmd(paused, &mut held, kinds);
                    }
                }
                Some(SessionCmd::LoadOlder(c)) => {
                    if ready && drv.runner.is_some() {
                        let mut kinds = BTreeSet::new();
                        let was = locked(&r.state).is_loading_older(&c);
                        apply(&r.state, Input::LoadOlder { conversation: c.clone() }, &mut kinds, &mut drv);
                        // The loading state is part of what the timeline shows.
                        if !was && locked(&r.state).is_loading_older(&c) {
                            kinds.insert(ChangeKind::Timeline { conversation: c.0.to_string() });
                        }
                        r.report_cmd(paused, &mut held, kinds);
                    }
                }
                Some(SessionCmd::RetryHistory(c)) => {
                    if ready && drv.runner.is_some() {
                        let mut kinds = BTreeSet::new();
                        kinds.insert(ChangeKind::Timeline { conversation: c.0.to_string() });
                        apply(&r.state, Input::RetryHistory { conversation: c }, &mut kinds, &mut drv);
                        r.report_cmd(paused, &mut held, kinds);
                    }
                }
                Some(SessionCmd::OpenThread(root)) => {
                    if ready && drv.runner.is_some() {
                        let mut kinds = BTreeSet::new();
                        kinds.insert(thread_kind(&root));
                        apply(&r.state, Input::OpenThread(root), &mut kinds, &mut drv);
                        r.report_cmd(paused, &mut held, kinds);
                    }
                }
                Some(SessionCmd::CloseThread(root)) => {
                    if ready && drv.runner.is_some() {
                        let mut kinds = BTreeSet::new();
                        apply(&r.state, Input::CloseThread(root.clone()), &mut kinds, &mut drv);
                        if !locked(&r.state).threads.contains_key(&root) {
                            locked(&r.shared.replies_failed).remove(&root);
                            if thread_focus.as_ref().is_some_and(|(f, _)| *f == root) {
                                thread_focus = None;
                                apply_thread_focus(&r.state, None, !paused, &mut kinds, &mut drv);
                            }
                        }
                        r.report_cmd(paused, &mut held, kinds);
                    }
                }
                Some(SessionCmd::FocusThread(f)) => {
                    thread_focus = f;
                    if ready && drv.runner.is_some() {
                        let mut kinds = BTreeSet::new();
                        apply_thread_focus(&r.state, thread_focus.as_ref(), !paused, &mut kinds, &mut drv);
                        r.report_cmd(paused, &mut held, kinds);
                    }
                }
                Some(SessionCmd::RetryThread(root)) => {
                    if ready && drv.runner.is_some() && locked(&r.shared.replies_failed).contains(&root) {
                        let after = locked(&r.state)
                            .threads
                            .get(&root)
                            .and_then(|t| t.replies.newest_delivered_ts().cloned());
                        let mut kinds = BTreeSet::new();
                        kinds.insert(thread_kind(&root));
                        drv.start(Effect::FetchReplies { root, after });
                        r.report_cmd(paused, &mut held, kinds);
                    }
                }
                Some(SessionCmd::Profile(user)) => {
                    if ready && drv.runner.is_some() {
                        let mut kinds = BTreeSet::new();
                        let before = locked(&r.state).open_profile.clone();
                        let input = match user {
                            Some(u) => Input::OpenProfile(u),
                            None => Input::CloseProfile,
                        };
                        apply(&r.state, input, &mut kinds, &mut drv);
                        let after = locked(&r.state).open_profile.clone();
                        // An ask for a profile no longer open ended when the
                        // app closed or changed it (`end_ask_unless`); the
                        // kinds below tell the profiles that changed.
                        for u in before.into_iter().chain(after) {
                            kinds.insert(ChangeKind::Profile { user: u.0.to_string() });
                        }
                        // The watched people include the open profile.
                        if !paused {
                            settle = Some(Box::pin(tokio::time::sleep(r.debounce)));
                        }
                        r.report_cmd(paused, &mut held, kinds);
                    }
                }
                Some(SessionCmd::OpenDirect(user)) => {
                    if ready && drv.runner.is_none() {
                        // Nothing will answer it: the ask ends.
                        let mut kinds = BTreeSet::new();
                        drv.end_message(&mut kinds);
                        r.report_cmd(paused, &mut held, kinds);
                    }
                    if ready && drv.runner.is_some() {
                        let mut kinds = BTreeSet::new();
                        // The reducer forgets an older failure of this
                        // person; from here a failure is this ask's.
                        if let Some(m) = locked(&r.shared.message_pending).as_mut()
                            && m.user == user
                        {
                            m.armed = true;
                            kinds.insert(ChangeKind::Profile { user: user.0.to_string() });
                        }
                        // One already in flight for them answers this ask too.
                        let calls = if drv.open_direct_inflight.contains(&user) {
                            Vec::new()
                        } else {
                            apply(&r.state, Input::OpenDirect(user), &mut kinds, &mut drv)
                        };
                        for call in calls {
                            if matches!(call, ProviderCall::OpenDirect(_)) {
                                drv.start_call(call);
                            }
                        }
                        r.report_cmd(paused, &mut held, kinds);
                    }
                }
                Some(SessionCmd::Apply(input)) => {
                    if ready && drv.runner.is_some() {
                        let mut kinds = BTreeSet::new();
                        apply(&r.state, *input, &mut kinds, &mut drv);
                        r.report_cmd(paused, &mut held, kinds);
                    }
                }
                Some(SessionCmd::Pause) => {
                    if !paused {
                        paused = true;
                        settle = None;
                        if ready && drv.runner.is_some() {
                            // A window in the background reads nothing.
                            apply_focus(&r.state, focus.as_ref(), false, &mut BTreeSet::new(), &mut drv);
                            apply_thread_focus(&r.state, thread_focus.as_ref(), false, &mut BTreeSet::new(), &mut drv);
                        }
                        match &provider {
                            // Started: drop the realtime connection, keep the
                            // provider, its events and the state.
                            Some(p) => p.suspend(),
                            // No provider yet or the start failed: an attempt
                            // cut short is made again on resume.
                            None => current = None,
                        }
                    }
                }
                Some(SessionCmd::Resume) => {
                    if paused {
                        paused = false;
                        if let Some(p) = &provider {
                            // Reconnect and catch up as after a wake from
                            // sleep: no bootstrap.
                            p.reconnect_now();
                            let mut kinds = std::mem::take(&mut held);
                            apply(
                                &r.state,
                                Input::Provider(ProviderEvent::Connected { reconnect: true }),
                                &mut kinds,
                                &mut drv,
                            );
                            if ready && drv.runner.is_some() {
                                apply_focus(&r.state, focus.as_ref(), true, &mut kinds, &mut drv);
                                apply_thread_focus(&r.state, thread_focus.as_ref(), true, &mut kinds, &mut drv);
                            }
                            watch_people(&r.state, &provider, &visible, focus.as_ref(), &mut kinds, &mut drv);
                            if ready {
                                r.changed_callback(kinds.into_iter().collect());
                            }
                        } else {
                            // Failed or not yet started: full restart.
                            failed = false;
                            r.shared.note(|p| p.failed = false);
                            current = Some(attempt(r.factory.clone(), r.key.clone(), r.timeout));
                        }
                        r.check_settings(ready);
                    }
                }
            },
            done = async { current.as_mut().expect("guarded").await }, if current.is_some() => {
                current = None;
                match done {
                    Ok(started) => {
                        let (conversations, members) =
                            (started.boot.conversations.len(), started.boot.members.len());
                        let name = started.boot.workspace_name.to_string();
                        events = Some(started.events);
                        drv.started(started.provider.clone(), r.key.clone());
                        r.shared.connected.store(true, Ordering::SeqCst);
                        if let Some(origin) = started.provider.web_origin() {
                            locked(&r.origins).insert(r.key.to_string(), (r.gate.clone(), origin));
                        }
                        provider = Some(started.provider);
                        let mut kinds = BTreeSet::new();
                        {
                            let mut st = locked(&r.state);
                            st.caps = started.caps;
                            // A bootstrap that answers is a session that works.
                            st.session = SessionState::Valid;
                        }
                        let me = started.boot.self_user.clone();
                        r.composer.claim(&me);
                        apply(&r.state, Input::Bootstrapped(started.boot), &mut kinds, &mut drv);
                        r.take_unsent(&me, &mut kinds, &mut drv);
                        user = Some(me);
                        watch_people(&r.state, &provider, &visible, focus.as_ref(), &mut kinds, &mut drv);
                        if ready {
                            r.changed_callback(kinds.into_iter().collect());
                        } else {
                            *locked(&r.shared.name) = name;
                            // The catch-up jobs come with the persistent store.
                            r.shared.note(|p| {
                                p.directory = Some((conversations, members));
                                p.catch_up = Some((0, 0));
                                p.failed = false;
                            });
                            r.first_sync_callback();
                            ready = true;
                            r.shared.ready.store(true, Ordering::SeqCst);
                            // Only a bootstrap whose ready is delivered is
                            // remembered.
                            r.gate.deliver(|| {
                                let key = r.key.to_string();
                                r.last.set(&key);
                                r.preferred.clear(&key);
                                r.listener.on_ready();
                            });
                        }
                    }
                    Err(e) => {
                        failed = true;
                        events = None;
                        provider = None;
                        drop_origin(&r.origins, &r.key.to_string(), &r.gate);
                        r.shared.connected.store(false, Ordering::SeqCst);
                        {
                            let mut kinds = BTreeSet::new();
                            drv.stopped(&mut kinds);
                            apply(&r.state, Input::ProfileLoadsDropped, &mut kinds, &mut drv);
                            if ready {
                                r.changed_callback(kinds.into_iter().collect());
                            }
                        }
                        if !ready {
                            r.shared.note(|p| p.failed = true);
                            r.first_sync_callback();
                        }
                        r.failed_callback(&e);
                    }
                }
            },
            () = async { settle.as_mut().expect("guarded").as_mut().await }, if settle.is_some() => {
                settle = None;
                let mut kinds = BTreeSet::new();
                watch_people(&r.state, &provider, &visible, focus.as_ref(), &mut kinds, &mut drv);
                r.changed_callback(kinds.into_iter().collect());
            },
            () = async { drv.retry.as_mut().expect("guarded").as_mut().await }, if drv.retry.is_some() && !paused => {
                drv.retry = None;
                let mut kinds = BTreeSet::new();
                apply(&r.state, Input::OutboxRetry, &mut kinds, &mut drv);
                if ready {
                    r.changed_callback(kinds.into_iter().collect());
                }
            },
            done = async { drv.inflight.next().await.expect("guarded") }, if !drv.inflight.is_empty() && !paused => {
                let mut kinds = BTreeSet::new();
                settle_done(&r.state, done, &mut kinds, &mut drv);
                if ready {
                    r.changed_callback(kinds.into_iter().collect());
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
                let was_expired = locked(&r.state).session == SessionState::Expired;
                let mut kinds = BTreeSet::new();
                for ev in batch {
                    apply(&r.state, Input::Provider(ev), &mut kinds, &mut drv);
                }
                // New or changed conversations can name new peers.
                if kinds.contains(&ChangeKind::Conversations) {
                    watch_people(&r.state, &provider, &visible, focus.as_ref(), &mut kinds, &mut drv);
                }
                if !was_expired && locked(&r.state).session == SessionState::Expired {
                    r.failed_callback(&ProviderError::SessionExpired);
                }
                // Before the first sync is done the bootstrap says it all.
                if ready {
                    r.changed_callback(kinds.into_iter().collect());
                }
            },
        }
    }
    // The session ended: a send after this is refused, not dropped.
    r.shared.connected.store(false, Ordering::SeqCst);
    release(&r.current, &r.origins, &r.key.to_string(), &r.gate);
    // Again, for a message that was queued behind the close.
    close_drafts(&r.composer, &r.state);
    drop(events);
    if let Some(user) = user {
        r.hand_over(&user, provider, drv).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(user: &str, armed: bool) -> Driver {
        let d = Driver::default();
        *locked(&d.message_pending) = Some(MessagePending {
            user: UserId(Arc::from(user)),
            armed,
        });
        d
    }

    fn profile_of(user: &str) -> ChangeKind {
        ChangeKind::Profile { user: user.into() }
    }

    #[test]
    fn a_stopped_provider_ends_an_armed_ask() {
        let mut d = asked("U3", true);
        let mut kinds = BTreeSet::new();
        d.stopped(&mut kinds);
        assert!(locked(&d.message_pending).is_none());
        assert!(kinds.contains(&profile_of("U3")));
    }

    #[test]
    fn a_stopped_provider_forgets_the_calls_in_flight() {
        let mut d = asked("U3", false);
        d.open_direct_inflight.insert(UserId(Arc::from("U3")));
        d.stopped(&mut BTreeSet::new());
        assert!(d.open_direct_inflight.is_empty());
    }

    #[test]
    fn an_ask_dropped_for_want_of_a_runner_ends() {
        // What the session loop does with `OpenDirect` or a close while the
        // provider is down.
        let d = asked("U3", false);
        let mut kinds = BTreeSet::new();
        d.end_message(&mut kinds);
        assert!(locked(&d.message_pending).is_none());
        assert!(kinds.contains(&profile_of("U3")));
        // Nothing to end: nothing to tell.
        let mut kinds = BTreeSet::new();
        d.end_message(&mut kinds);
        assert!(kinds.is_empty());
    }

    #[test]
    fn presence_notify_and_live_call_changes_have_their_own_kinds() {
        assert_eq!(change_kind(&Changed::Presence), vec![ChangeKind::Presence]);
        assert_eq!(
            change_kind(&Changed::NotifyPrefs),
            vec![ChangeKind::Sidebar]
        );
        assert_eq!(change_kind(&Changed::LiveCalls), vec![ChangeKind::Sidebar]);
        assert!(change_kind(&Changed::Dnd).is_empty());
    }
}
