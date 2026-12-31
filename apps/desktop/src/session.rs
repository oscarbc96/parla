//! `WorkspaceSession`: one GPUI entity per active workspace. It feeds provider
//! events into the pure reducer, runs the returned effects (provider calls on
//! the Tokio runtime, store writes) and emits one [`SessionEvent`] per change.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;

use crate::notifications::Notifications;
use crate::send_ledger::{Answer, Key, Keyed, Lookup, Request, SendError};
use components::{
    Completion, CompletionKind, ComposerSource, MemberIndex, SearchResults, SearchRow, SearchScope,
    SearchSource, SearchTarget, SidebarRow, SidebarSource, ThreadSource, TimelineSource,
    author_name, format_date_time,
};
use domain::notify::{NotifyContext, decide};
use domain::sync;
use domain::{
    Capabilities, Changed, ChatProvider, ClientMsgId, ContentParser, Conversation, ConversationId,
    CustomEmoji, DraftKey, Effect, EmojiRef, FileId, HistoryPage, Input, Member, Message,
    MessageHit, MessageId, MessageTs, MessageWindow, OutboxOp, PlainParser, ProviderError,
    ProviderEvent, SearchQuery, Session, UserId, WorkspaceState, reduce,
};
use futures::StreamExt as _;
use gpui::{App, AppContext as _, Context, EventEmitter, Task, WeakEntity};
use settings::SettingsStore;
use store::{MemoryStore, Store, StoreError};
use store_sqlite::SqliteStore;

use domain::HISTORY_PAGE;

/// Messages kept per open conversation: `performance.message_window` with
/// this workspace's layer (the default 200 without a settings store).
fn message_window(workspace: &settings::WorkspaceKey, cx: &App) -> usize {
    let n = match cx.try_global::<SettingsStore>() {
        Some(store) => store.for_workspace(workspace).performance.message_window,
        None => settings::Settings::default().performance.message_window,
    };
    (n as usize).max(1)
}

/// What changed, so a view re-renders only for its own data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionEvent {
    Conversations,
    /// The first-sync progress moved (store opened, bootstrap answered,
    /// a catch-up job finished).
    SyncProgress,
    Timeline(ConversationId),
    Members,
    Connection,
    Session,
    Thread(MessageId),
    Emoji,
    /// The workspace's app command list changed.
    AppCommands,
    Lean,
    Scheduled,
    /// Late local schedules need an answer.
    LatePrompt,
    /// The Scheduled view was asked for (sidebar entry).
    ShowScheduled,
    /// The Reminders view was asked for (sidebar entry).
    ShowReminders,
    /// A conversation row was picked in the sidebar (even the open one).
    Picked(ConversationId),
    /// The Threads view was asked for (sidebar entry).
    ShowThreads,
    /// The Later view was asked for (sidebar entry).
    ShowLater,
    /// The Drafts view was asked for (sidebar entry).
    ShowDrafts,
    /// The People directory was asked for (sidebar entry).
    ShowPeople,
    /// The workspace Files page was asked for (sidebar entry).
    ShowFiles,
    /// Conversations left, archived or deleted (here or elsewhere), or closed
    /// here. The next one is open already when the open one is among them.
    ConversationsClosed(Vec<ConversationId>),
    /// The direct message asked for (New message, a person) is open now.
    DirectOpened(UserId),
    /// The direct message asked for could not be opened.
    /// The reason is in the active language.
    DirectFailed(UserId, String),
    /// The group conversation asked for (several people) is open now.
    GroupOpened(ConversationId),
    /// The group conversation asked for could not be opened.
    /// The reason is in the active language.
    GroupFailed(String),
    /// A channel admin call finished; the error is in the active language.
    AdminFinished {
        call: domain::AdminCall,
        result: Result<(), String>,
    },
    /// A draft was deleted from the Drafts view: a composer showing it empties.
    DraftDeleted(DraftKey),
    /// The stored draft changed (another window saved it, another device
    /// changed it, a load brought it in): composers showing it that the user
    /// did not touch, or that still hold `baseline`, take `text`.
    DraftChanged(LateDraft),
    /// The stored draft went without the user emptying it: only an untouched
    /// composer that shows the text that was sent empties; the others keep
    /// their text and store it again when they are left.
    DraftDropped(DroppedDraft),
    /// An external editor that outlived its composer exited: composers showing
    /// the draft take its text (`WorkspaceSession::claim_late_draft`).
    LateEditorDraft(LateDraft),
    /// A person's profile was asked for (author, mention, search, switcher).
    ShowProfile,
    /// A user group was asked for (a group mention, a People search row).
    ShowUserGroup(Arc<str>),
    /// A jump target was set or a window detached or reattached.
    Jump(ConversationId),
    Reminders,
    /// DND status changed (self or someone on screen).
    Dnd,
    /// Per-conversation notification levels changed.
    NotifyPrefs,
    /// A profile or the own presence setting changed.
    Profile(UserId),
    /// Someone on screen became active or away.
    Presence,
    /// Who is typing in this conversation (or one of its threads) changed.
    Typing(ConversationId),
    LiveCalls,
    Ring,
    /// The open app form, app shortcuts or an interaction failure changed.
    Interact,
    /// A conversation's pins changed.
    Pins(ConversationId),
    /// A conversation's bookmarks changed.
    Bookmarks(ConversationId),
    /// Saved for later changed.
    Saved,
    /// The Threads inbox changed.
    ThreadInbox,
    /// The activity feed changed.
    Activity,
    /// The store's health changed (unreadable, rebuilt).
    Store,
    /// A viewer showed a file (for the quick switcher's Recent group).
    FileOpened(OpenedFile),
}

/// What an external editor left in a draft after its composer was gone:
/// `text` replaces the draft while it is still `baseline`.
#[derive(Clone, Debug)]
pub struct LateDraft {
    pub key: DraftKey,
    pub baseline: domain::ComposedText,
    pub text: domain::ComposedText,
}

impl PartialEq for LateDraft {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
            && self.baseline.text == other.baseline.text
            && self.text.text == other.text.text
    }
}

impl Eq for LateDraft {}

/// A stored draft that was sent, or went with the cleared cache.
#[derive(Clone, Debug)]
pub struct DroppedDraft {
    pub key: DraftKey,
    /// The text that went out as a message; `None` for a cleared cache.
    pub sent: Option<domain::ComposedText>,
}

impl PartialEq for DroppedDraft {
    fn eq(&self, other: &Self) -> bool {
        let text = |d: &Self| d.sent.as_ref().map(|t| t.text.clone());
        self.key == other.key && text(self) == text(other)
    }
}

impl Eq for DroppedDraft {}

/// The file a viewer showed: its gallery, and whether the code viewer showed it.
#[derive(Clone, Debug)]
pub struct OpenedFile {
    pub gallery: components::media_viewer::Gallery,
    pub code: bool,
}

impl PartialEq for OpenedFile {
    fn eq(&self, other: &Self) -> bool {
        let shown = |g: &components::media_viewer::Gallery| {
            g.current().map(|i| (i.file.id.clone(), i.message.clone()))
        };
        self.code == other.code && shown(&self.gallery) == shown(&other.gallery)
    }
}

impl Eq for OpenedFile {}

/// Whether the on-disk cache could be opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreHealth {
    Ok,
    /// Wrong key or corrupt file: the session runs from memory and nothing on
    /// disk is touched until the user rebuilds.
    Unreadable,
    /// The open failed for another reason (keychain refused, a newer schema
    /// after a downgrade, disk or lock I/O): the file and key are untouched,
    /// the session runs from memory and the user can try again. Never offered
    /// a rebuild.
    Unavailable,
}

impl StoreHealth {
    /// The state an open error leaves the session in: only a wrong key or a
    /// corrupt file is [`Unreadable`](Self::Unreadable).
    pub fn after_open_error(e: &StoreError) -> Self {
        if matches!(e, StoreError::Unreadable) {
            Self::Unreadable
        } else {
            Self::Unavailable
        }
    }
}

impl From<Changed> for SessionEvent {
    fn from(c: Changed) -> Self {
        match c {
            Changed::Conversations => SessionEvent::Conversations,
            Changed::Timeline(id) => SessionEvent::Timeline(id),
            Changed::Members => SessionEvent::Members,
            Changed::Connection => SessionEvent::Connection,
            Changed::Session => SessionEvent::Session,
            Changed::Thread(id) => SessionEvent::Thread(id),
            Changed::Emoji => SessionEvent::Emoji,
            Changed::AppCommands => SessionEvent::AppCommands,
            Changed::Lean => SessionEvent::Lean,
            Changed::Scheduled => SessionEvent::Scheduled,
            Changed::Jump(id) => SessionEvent::Jump(id),
            Changed::Reminders => SessionEvent::Reminders,
            Changed::Dnd => SessionEvent::Dnd,
            Changed::NotifyPrefs => SessionEvent::NotifyPrefs,
            Changed::Profile(u) => SessionEvent::Profile(u),
            Changed::Presence => SessionEvent::Presence,
            Changed::LiveCalls => SessionEvent::LiveCalls,
            Changed::Ring => SessionEvent::Ring,
            Changed::Interact => SessionEvent::Interact,
            Changed::Typing(id) => SessionEvent::Typing(id),
            Changed::Pins(id) => SessionEvent::Pins(id),
            Changed::Bookmarks(id) => SessionEvent::Bookmarks(id),
            Changed::Saved => SessionEvent::Saved,
            Changed::PreviewsCollapsed(id) => SessionEvent::Timeline(id),
            Changed::ThreadInbox => SessionEvent::ThreadInbox,
            Changed::Activity => SessionEvent::Activity,
        }
    }
}

use domain::PRESENCE_DEBOUNCE;

/// What a queued catch-up job remembers: the store generation of the sync
/// that planned it (a stale one still fills the open window but leaves the
/// progress alone) and how many planned jobs it stands for (jobs of one
/// generation merged into it).
#[derive(Debug)]
struct QueuedJob {
    generation: u64,
    credits: usize,
}

/// `counts` as the reducer takes them: `current` is false when they were
/// asked for before the last reconnect.
fn counts_input(counts: Vec<domain::ConversationCounts>, current: bool) -> Input {
    if current {
        Input::CountsLoaded(counts)
    } else {
        Input::OutdatedCounts(counts)
    }
}

impl ::effects::catch_up::Tag for QueuedJob {
    fn merge(self, newer: Self) -> Self {
        if self.generation == newer.generation {
            Self {
                generation: newer.generation,
                credits: self.credits + newer.credits,
            }
        } else if self.generation < newer.generation {
            newer
        } else {
            self
        }
    }
}

pub struct WorkspaceSession {
    pub(crate) provider: Arc<dyn ChatProvider>,
    store: Arc<dyn Store>,
    pub(crate) state: WorkspaceState,
    selected: Option<ConversationId>,
    /// Conversations the user opened so far (see [`Self::opens`]).
    opens: u64,
    /// The selected conversation is out of the split pane with the focus (see
    /// [`Self::set_selected_beside`]).
    selected_beside: bool,
    /// A panel covers the selected conversation in its split pane.
    selected_covered: bool,
    /// The thread that fills the split pane with the focus: it is what the
    /// user reads.
    thread_on_screen: Option<MessageId>,
    /// The opened conversation that was unread, kept in "Unreads" while open.
    pinned_unread: Option<ConversationId>,
    /// Feeds the one task that applies persists in emit order (see
    /// `persist`); created on the first persist.
    persist_tx: Option<futures::channel::mpsc::UnboundedSender<PersistItem>>,
    /// The serial queue of the calls about the provider's sidebar sections.
    pub(crate) sections_sync: crate::sidebar_sections::SectionSync,
    /// Where the next catch-up starts, per conversation: the oldest of what
    /// was stored before this connection's writes (the cache read at startup
    /// and each sync's ordered read, min-merged). An entry goes only once
    /// `counts` answered and its plan was made, so a failed counts or job
    /// leaves the old start for the next reconnect. Bounded by the
    /// conversations with stored messages; reset with the store.
    catch_up_from: HashMap<ConversationId, MessageTs>,
    /// The jobs still to run and whether their one runner is active (see
    /// `::effects::catch_up::CatchUpQueue`). Survives a store swap: a job
    /// already planned still fills the open conversation, its tag tells it is
    /// stale for the progress.
    catch_up_queue: ::effects::catch_up::CatchUpQueue<QueuedJob>,
    /// Syncs whose counts have not answered.
    counts_awaited: u32,
    /// The last sync is done, its catch-up too: what changes now is news
    /// ([`SidebarSource::synced`]).
    synced: bool,
    /// Moves with every adopted store: an answer that began under an older
    /// one (a sync in flight when the cache was cleared) is dropped.
    store_gen: u64,
    /// The read queued when the socket went down is still unanswered (a
    /// repeated `Disconnected` queues no second one).
    disconnect_read: bool,
    /// The same for draft and sidebar fold writes (see `queue_write`).
    writes_tx: Option<futures::channel::mpsc::UnboundedSender<StoreWrite>>,
    /// Threads whose replies failed to load, the same for the thread panel.
    replies_failed: HashSet<MessageId>,
    replies_pending: HashSet<MessageId>,
    /// A store reopen (leaving lean mode) is in flight.
    reopening: bool,
    /// Which kinds were read from an open store this session; for those,
    /// memory is the newer copy when the store comes back.
    pub(crate) disk: DiskLoaded,
    /// Stay lean when the reopen in flight lands.
    lean_again: bool,
    /// The sqlite store was closed for lean mode and is not yet reopened:
    /// writes do not call it (they would only fail with `Closed`).
    lean_closed: bool,
    /// A write was skipped while `lean_closed`; the wake rewrites memory.
    dirty_while_lean: bool,
    pub(crate) content: Arc<dyn ContentParser>,
    /// Turns composed text into the provider's markup before it is sent.
    pub(crate) encoder: Arc<dyn domain::ContentEncoder>,
    /// Emoji used in this workspace, newest first (mirrors the store).
    recent_emoji: Vec<EmojiRef>,
    /// Queries the user opened a hit with, newest first (mirrors the store;
    /// at most `store::RECENT_SEARCH_CAP`).
    recent_searches: Vec<Arc<str>>,
    provider_name: String,
    this: WeakEntity<WorkspaceSession>,
    /// Wakes this session when a link preview changes (built once).
    notify: crate::plugins::previews::Notify,
    sqlite: Option<SqliteStore>,
    health: StoreHealth,
    /// Saved drafts and when each was last edited (Unix seconds).
    pub(crate) drafts: HashMap<DraftKey, (domain::ComposedText, i64)>,
    /// Sidebar sections the user collapsed (kept per workspace in the store).
    pub(crate) collapsed: std::collections::BTreeSet<components::SidebarSection>,
    /// Sections toggled this session: they win over the stored set when it
    /// loads after them.
    pub(crate) collapsed_touched: HashSet<components::SidebarSection>,
    /// Drafts deleted this session: a store load that answers later must not
    /// bring them back.
    pub(crate) drafts_deleted: HashSet<DraftKey>,
    /// Drafts whose last change did not reach the provider (a failed push):
    /// sent again at the next connect. Memory only, at most as many as the
    /// session ever drafted or deleted, and capped (`drafts_sync`).
    pub(crate) drafts_unpushed: HashSet<DraftKey>,
    /// Keys with a push in flight, with the latest body saved while it ran
    /// (`(wire text or None for a delete, edited)`): one push per key at a
    /// time, the newest body follows the first. Bounded by the pushes running.
    pub(crate) drafts_pushing: HashMap<DraftKey, Option<(Option<String>, i64)>>,
    /// The stored drafts have been read (or the store is unavailable): the
    /// connect-time merge needs them.
    pub(crate) drafts_loaded: bool,
    /// A connect came before the stored drafts were read.
    pub(crate) drafts_sync_wanted: bool,
    /// Drafts whose late editor result a shown composer took the decision of
    /// (set while the event is handled, cleared right after).
    late_claimed: HashSet<DraftKey>,
    /// Quit: the text an editor saved for a draft, with the baseline it
    /// replaced. A save of the draft that still holds that baseline stores
    /// the editor's text instead, so it wins whichever quit handler writes
    /// last (handlers run in registration order, not by age).
    late_at_quit: HashMap<DraftKey, (domain::ComposedText, domain::ComposedText)>,
    /// The editor session left open for a draft that was left, by token: the
    /// newest per draft wins, a deleted draft has none.
    pub(crate) parked: HashMap<DraftKey, u64>,
    next_park: u64,
    /// The conversation the main window showed at the last quit, until it
    /// opens (once the workspace knows it) or is dropped.
    pub(crate) last_open: Option<ConversationId>,
    /// Restored panes say what is shown: the last conversation is not reopened.
    pub(crate) no_last_open: bool,
    /// Set while a pane without the focus is restored: its thread stays unread.
    pub(crate) opens_held: bool,
    pub(crate) bootstrapped: bool,
    /// How far the first sync got, for the first-run progress screen.
    sync_progress: components::onboarding::SyncProgress,
    /// Why the last bootstrap failed (not an expired session), for the window.
    bootstrap_error: Option<i18n::LocalizedText>,
    /// Bumped by every bootstrap attempt; a timeout of an older one is ignored.
    bootstrap_seq: u64,
    pub(crate) files: crate::files::FileState,
    /// The live post being reduced, so `MaybeNotify` can read it even when
    /// it lives in no loaded window (a reply in a closed thread).
    live_post: Option<Message>,
    /// The last messages that arrived by a live event, oldest first and at
    /// most [`ARRIVALS_MAX`]: their rows may fade in.
    arrivals: std::collections::VecDeque<MessageId>,
    /// `/msg` text waiting for the direct message the provider is opening,
    /// by person; an entry goes when the answer arrives, either way.
    pub(crate) pending_msg: HashMap<UserId, String>,
    /// The one typing expiry timer (`Effect::TypingWakeAt`); dropping it cancels it.
    typing_wake: Option<gpui::Task<()>>,
    /// The one timer that wakes the "session ends soon" banner at its instant
    /// (`WorkspaceState::session_warning_at`); replaced when the deadline
    /// changes, none while it is unknown or already due.
    expiry_wake: Option<gpui::Task<()>>,
    pub(crate) emoji_load: crate::custom_emoji::ListLoad,
    /// Latest answer of the search panel's query, and the number of searches
    /// started (an older answer arriving late is dropped).
    search_results: SearchResults,
    /// The provider's conversations behind the remote Conversations rows
    /// (at most one search's worth), so a hit the list lacks can open.
    search_found: Vec<domain::Conversation>,
    /// Channels whose join is on its way (the composer's Join waits).
    joining: HashSet<ConversationId>,
    /// Read-marker requests on the wire, coalesced per conversation.
    mark_read_inflight: domain::MarkReadQueue,
    search_seq: u64,
    /// Messages around the search hit shown in context when its
    /// conversation is not held: one hit, a few messages.
    /// Recent answers, empty ones too (asked once), newest last; bounded by
    /// [`SEARCH_CONTEXT_KEEP`] and cleared by a new search.
    search_context: std::collections::VecDeque<(MessageId, Arc<[Message]>)>,
    /// The hit whose context is being read and the read itself; selecting
    /// another hit drops it, cancelling the store read or the request.
    search_context_pending: Option<MessageId>,
    search_context_task: Option<Task<()>>,
    /// Every message hit shown for the current search (device first, then
    /// the server's pages), so later pages do not repeat them.
    search_local: Vec<MessageHit>,
    /// Query and cursor of the server's next page of message hits.
    search_next: Option<(SearchQuery, Arc<str>)>,
    /// Built sidebar rows and the member index behind them (see [`SidebarCache`]).
    sidebar_cache: std::cell::RefCell<SidebarCache>,
    /// Set while a single member update is applied (the index was patched).
    member_patched: bool,
    /// The "Direct messages" section lists every conversation ("Show more").
    dms_expanded: bool,
    /// The people whose presence is on screen now (sorted); the provider is
    /// told after [`PRESENCE_DEBOUNCE`].
    presence_desired: Vec<UserId>,
    /// The People directory's cards on screen (their presence is watched).
    directory_people: Vec<UserId>,
    /// Bumped whenever members change (the People directory's cache key).
    members_rev: u64,
    /// Bumped whenever something a timeline shows changes besides its window
    /// (see [`TimelineSource::shown_rev`]).
    timeline_rev: u64,
    /// The conversation of this workspace whose live call this device is in,
    /// as the call manager last told it.
    pub(crate) call_here: Option<(ConversationId, components::LiveCallHere)>,
    /// [`conversations_digest`] when `timeline_rev` last moved for a
    /// conversations change.
    conversations_digest: u64,
    /// Single-member changes `(revision, id)` since `member_log_floor`, at
    /// most `MEMBER_LOG`, so the directory patches instead of rebuilding.
    member_log: std::collections::VecDeque<(u64, UserId)>,
    /// Changes at or before this revision are not known one by one.
    member_log_floor: u64,
    /// The one member the input being applied can change, if any.
    member_touch: Option<UserId>,
    /// A debounce timer is pending (one at a time, none while idle).
    presence_timer: bool,
    /// Settings with this workspace's file layered on top, rebuilt when the
    /// settings store's generation moves (hot reload of either file).
    settings_cache: std::cell::RefCell<Option<(u64, Arc<settings::Settings>)>>,
    /// Kept to reopen the store when leaving lean mode.
    codec: Option<Arc<dyn domain::ExtCodec>>,
    pub(crate) local_runner: crate::local_schedules::LocalRunner,
    pub(crate) notify_runner: crate::notify_controls::NotifyRunner,
    pub(crate) mute_runner: crate::notify_controls::MuteRunner,
    pub(crate) reminder_runner: crate::reminders::ReminderRunner,
    /// The latest `CallFinished` / `Loaded` fed back (one slot, no history).
    /// Only kept for tests, which build with the `fixture` feature.
    #[cfg(feature = "fixture")]
    pub(crate) last_feedback: Option<Input>,
    /// The MCP sends of the app (shared by every session), settled as the
    /// outbox settles them.
    send_ledger: crate::send_ledger::SendLedger,
    /// This session's token in the ledger, for its waiting callers.
    ledger_owner: u64,
    /// Timing lines of each send (phases and milliseconds only).
    send_timing: crate::send_timing::SendTiming,
    lost_sends: crate::send_timing::LostSends,
}

/// What the sidebar rows were built from besides the state, so a settings or
/// language change rebuilds them.
type RowsKey = (settings::SidebarSettings, i18n::LanguageIdentifier);

/// The sidebar's rows and member index, rebuilt only after a change that can
/// affect them (conversations, members, selection, drafts, settings, locale),
/// not on every session notification. One slot each, so it stays bounded.
#[derive(Default)]
struct SidebarCache {
    index: Option<Arc<MemberIndex>>,
    /// Key, rows, and the ids of the conversation rows (for the presence
    /// watch, so it never clones the rows).
    rows: Option<(RowsKey, Vec<SidebarRow>, Vec<ConversationId>)>,
}

impl EventEmitter<SessionEvent> for WorkspaceSession {}

impl Drop for WorkspaceSession {
    /// Callers waiting on this session are told the outcome is unknown; the
    /// ledger entries stay for the session that replaces it.
    fn drop(&mut self) {
        self.send_ledger.detach(self.ledger_owner);
    }
}

/// Wakes a session as an entity update that notifies (a bare notify by id
/// stamps nothing in gpui-fast). Built once per session or window.
#[doc(hidden)]
pub fn session_notifier(weak: WeakEntity<WorkspaceSession>) -> crate::plugins::previews::Notify {
    Arc::new(move |cx| {
        let _ = weak.update(cx, |s, cx| s.touch_timeline(cx));
    })
}

/// A hash of what a timeline reads of the conversations: names (a channel
/// link in a message shows any conversation's name), kind and peer, and for a
/// group its participants and member ids (the intro and its title). Not the
/// unread, mention or read counts, nor the people of a channel. One hasher
/// runs over the conversations in order (a sorted map), so a changed sequence
/// changes the hash and nothing is allocated.
fn conversations_digest(state: &domain::WorkspaceState) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    for c in state.conversations.values() {
        c.id.hash(&mut h);
        std::mem::discriminant(&c.kind).hash(&mut h);
        c.name.hash(&mut h);
        c.peer.hash(&mut h);
        if c.kind == domain::ConversationKind::Group {
            c.participants.hash(&mut h);
            c.member_ids.hash(&mut h);
        }
    }
    h.finish()
}

impl WorkspaceSession {
    /// Something a timeline shows changed outside its window: draw it again.
    pub(crate) fn touch_timeline(&mut self, cx: &mut Context<Self>) {
        self.bump_timeline();
        cx.notify();
    }

    /// [`Self::touch_timeline`] for a caller that notifies later itself.
    pub(crate) fn bump_timeline(&mut self) {
        self.timeline_rev += 1;
    }

    /// The stored draft takes a late editor result while it is still the
    /// baseline (a missing draft counts as blank). `quit`: the editor is still
    /// open, so later saves of the draft that still hold the baseline keep the
    /// editor's text (recorded only when it is stored).
    fn late_store(&mut self, late: LateDraft, quit: bool, cx: &mut Context<Self>) -> Task<()> {
        let untouched = match self.draft(&late.key) {
            Some(held) => held == late.baseline,
            None => late.baseline.text.trim().is_empty(),
        };
        if !untouched {
            return Task::ready(());
        }
        if quit {
            self.late_at_quit
                .insert(late.key.clone(), (late.baseline, late.text.clone()));
        }
        self.save_draft(late.key, late.text, cx)
    }

    /// How many editor sessions left open for a draft are still tracked.
    #[doc(hidden)]
    pub fn parked_editors(&self) -> usize {
        self.parked.len()
    }

    /// A composer showing `key` took the decision about a late editor result:
    /// the stored draft is left to it.
    pub(crate) fn claim_late_draft(&mut self, key: DraftKey) {
        self.late_claimed.insert(key);
    }

    /// Subscribes to the provider's events, then bootstraps. Uses `store` as is.
    pub fn new(
        provider: Arc<dyn ChatProvider>,
        store: Arc<dyn Store>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::build(provider, store, None, cx);
        this.load_recent_emoji(cx);
        this.load_recent_searches(cx);
        this.load_local_notify_prefs(cx);
        this.load_local_notify_extras(cx);
        this.load_starred(cx);
        this.load_previews_collapsed(cx);
        this.load_collapsed(cx);
        this.load_last_open(cx);
        this.load_drafts(cx);
        this.load_local_reminders(cx);
        this.start_bootstrap(cx);
        this
    }

    /// Opens the encrypted store for the provider's workspace, paints what it
    /// holds, then bootstraps and catches up. An unreadable store leaves the
    /// session running on memory with [`StoreHealth::Unreadable`].
    pub fn new_sqlite(
        provider: Arc<dyn ChatProvider>,
        sqlite: SqliteStore,
        codec: Arc<dyn domain::ExtCodec>,
        cx: &mut Context<Self>,
    ) -> Self {
        let store: Arc<dyn Store> = Arc::new(sqlite.clone());
        let mut this = Self::build(provider.clone(), store, Some(sqlite.clone()), cx);
        this.codec = Some(codec.clone());
        let ws = this.state.workspace.clone();
        this.run(
            cx,
            async move { sqlite.open(&ws, codec).await },
            |s, r, cx| match r {
                Ok(()) => {
                    crate::log::info("cache store open ok");
                    s.note_sync(|p| p.store_ready = true, cx);
                    s.load_from_store(true, true, true, cx);
                }
                Err(e) => {
                    crate::log::error(&format!("cache store not opened: {e}"));
                    s.store = Arc::new(MemoryStore::default());
                    s.health = StoreHealth::after_open_error(&e);
                    s.note_sync(|p| p.store_ready = true, cx);
                    s.load_local_reminders(cx);
                    s.drafts_are_loaded(cx);
                    cx.emit(SessionEvent::Store);
                    cx.notify();
                    s.start_bootstrap(cx);
                }
            },
        );
        this
    }

    /// Paints from the opened store and loads what lives only on disk.
    fn load_from_store(
        &mut self,
        bootstrap: bool,
        reminders: bool,
        drafts: bool,
        cx: &mut Context<Self>,
    ) {
        self.load_cache(bootstrap, drafts, cx);
        self.load_recent_emoji(cx);
        self.load_recent_searches(cx);
        self.load_local_notify_prefs(cx);
        self.load_local_notify_extras(cx);
        self.load_starred(cx);
        self.load_previews_collapsed(cx);
        self.load_collapsed(cx);
        self.load_last_open(cx);
        if reminders {
            self.load_local_reminders(cx);
        }
        self.prune_at_startup(cx);
        self.check_store_usage(cx);
    }

    fn build(
        provider: Arc<dyn ChatProvider>,
        store: Arc<dyn Store>,
        sqlite: Option<SqliteStore>,
        cx: &mut Context<Self>,
    ) -> Self {
        let window = message_window(provider.workspace(), cx);
        // A session replaced during a call starts with that call; later
        // changes come from the call manager.
        let call_here = crate::call_manager::CallManager::here_in(provider.workspace(), cx);
        let send_ledger = crate::send_ledger::SendLedger::default();
        let ledger_owner = send_ledger.attach(provider.workspace());
        let mut state = WorkspaceState::new(provider.workspace().clone(), window);
        // A changed `performance.message_window` applies to the next load and
        // trim; no timer, only the settings store's reload notification.
        // The `/` menu lists the plugins' commands once their packages are read.
        crate::plugins::slash::sync_after_load(cx);
        cx.observe_global::<SettingsStore>(|s, cx| {
            s.state.window_capacity = message_window(&s.state.workspace, cx);
        })
        .detach();
        // The reducer reads capabilities to gate its bootstrap loads.
        state.caps = provider.capabilities().clone();
        if let Some(n) = cx.try_global::<Notifications>() {
            n.register(state.workspace.clone(), cx.weak_entity());
        }
        let mut events = provider.events();
        cx.spawn(async move |this, cx| {
            while let Some(ev) = events.next().await {
                if this
                    .update(cx, |s, cx| s.apply(Input::Provider(ev), cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let provider_name = state.workspace.provider.0.clone();
        let memory_store = sqlite.is_none();
        Self {
            provider,
            store,
            state,
            selected: None,
            opens: 0,
            selected_beside: false,
            selected_covered: false,
            thread_on_screen: None,
            pinned_unread: None,
            persist_tx: None,
            sections_sync: Default::default(),
            catch_up_from: HashMap::new(),
            catch_up_queue: Default::default(),
            counts_awaited: 0,
            synced: false,
            store_gen: 0,
            disconnect_read: false,
            writes_tx: None,
            replies_failed: HashSet::new(),
            replies_pending: HashSet::new(),
            reopening: false,
            disk: DiskLoaded::default(),
            lean_again: false,
            lean_closed: false,
            dirty_while_lean: false,
            content: Arc::new(PlainParser),
            encoder: Arc::new(domain::PlainEncoder),
            recent_emoji: Vec::new(),
            recent_searches: Vec::new(),
            provider_name,
            this: cx.weak_entity(),
            notify: session_notifier(cx.weak_entity()),
            sqlite,
            health: StoreHealth::Ok,
            drafts: HashMap::new(),
            collapsed: Default::default(),
            collapsed_touched: HashSet::new(),
            last_open: None,
            no_last_open: false,
            opens_held: false,
            drafts_deleted: HashSet::new(),
            drafts_unpushed: HashSet::new(),
            drafts_pushing: HashMap::new(),
            drafts_loaded: false,
            drafts_sync_wanted: false,
            late_claimed: HashSet::new(),
            late_at_quit: HashMap::new(),
            parked: HashMap::new(),
            next_park: 0,
            bootstrapped: false,
            // An in-memory store is ready at once; the encrypted one when it opens.
            sync_progress: components::onboarding::SyncProgress {
                store_ready: memory_store,
                ..Default::default()
            },
            bootstrap_error: None,
            bootstrap_seq: 0,
            files: Default::default(),
            live_post: None,
            arrivals: Default::default(),
            pending_msg: HashMap::new(),
            typing_wake: None,
            expiry_wake: None,
            emoji_load: Default::default(),
            #[cfg(feature = "fixture")]
            last_feedback: None,
            search_results: SearchResults::default(),
            search_found: Vec::new(),
            joining: HashSet::new(),
            mark_read_inflight: domain::MarkReadQueue::default(),
            search_seq: 0,
            search_context: std::collections::VecDeque::new(),
            search_context_pending: None,
            search_context_task: None,
            search_local: Vec::new(),
            search_next: None,
            sidebar_cache: Default::default(),
            member_patched: false,
            dms_expanded: false,
            presence_desired: Vec::new(),
            directory_people: Vec::new(),
            members_rev: 0,
            timeline_rev: 0,
            call_here,
            conversations_digest: 0,
            member_log: std::collections::VecDeque::new(),
            member_log_floor: 0,
            member_touch: None,
            presence_timer: false,
            settings_cache: Default::default(),
            codec: None,
            local_runner: Default::default(),
            notify_runner: Default::default(),
            mute_runner: Default::default(),
            reminder_runner: Default::default(),
            send_ledger,
            ledger_owner,
            send_timing: Default::default(),
            lost_sends: Default::default(),
        }
    }

    /// Uses the app's shared send ledger instead of a private one, so a
    /// replacement session keeps the MCP sends of the one it replaces.
    pub fn set_send_ledger(&mut self, ledger: crate::send_ledger::SendLedger) {
        self.send_ledger.detach(self.ledger_owner);
        self.ledger_owner = ledger.attach(&self.state.workspace);
        self.send_ledger = ledger;
    }

    fn start_bootstrap(&mut self, cx: &mut Context<Self>) {
        let p = self.provider.clone();
        crate::log::info("bootstrap started");
        self.bootstrap_seq += 1;
        let seq = self.bootstrap_seq;
        // One timer per attempt (not polling): a stalled bootstrap shows an
        // error with a retry instead of an empty window forever.
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(domain::first_sync::BOOTSTRAP_TIMEOUT)
                .await;
            this.update(cx, |s, cx| {
                if s.bootstrap_seq == seq
                    && !s.bootstrapped
                    && s.bootstrap_error.is_none()
                    && s.state.session != Session::Expired
                {
                    crate::log::error("bootstrap timed out");
                    s.bootstrap_error = Some(domain::error_text::bootstrap_timeout());
                    s.note_sync(|p| p.failed = true, cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        self.run(cx, async move { p.bootstrap().await }, |s, r, cx| match r {
            Ok(b) => {
                s.bootstrapped = true;
                s.bootstrap_error = None;
                let found = (b.conversations.len(), b.members.len());
                s.note_sync(
                    |p| {
                        p.directory = Some(found);
                        p.failed = false;
                    },
                    cx,
                );
                crate::log::info(&format!(
                    "bootstrap ok: {} conversations, {} members, {} with a picture",
                    b.conversations.len(),
                    b.members.len(),
                    b.members.iter().filter(|m| m.avatar.is_some()).count()
                ));
                // The read of what is stored is queued before anything this
                // connection brings is persisted; the counts answer later, to
                // a state that has the bootstrap applied.
                s.sync(cx);
                s.apply(Input::Bootstrapped(b), cx);
                // Once per session; the shortcuts change rarely, no timer.
                s.apply(Input::LoadAppShortcuts, cx);
                s.reopen_last(cx);
                s.load_outbox(cx);
                s.load_local_schedules(cx);
            }
            Err(ProviderError::SessionExpired) => {
                s.note_sync(|p| p.failed = true, cx);
                s.apply(Input::Provider(ProviderEvent::SessionExpired), cx)
            }
            Err(e) => {
                crate::log::error(&format!("bootstrap failed: {e}"));
                s.note_sync(|p| p.failed = true, cx);
                s.bootstrap_error = Some(crate::error_text::provider_error(&e));
                // No `Disconnected` here: the socket is the realtime task's to report.
                // Faking one left a live socket marked offline, so sends waited for a
                // reconnect that never came and each queued send hurried the backoff.
                cx.notify();
            }
        });
    }

    /// The effective settings for this workspace: `settings.json` with the
    /// workspace's own file on top. Cached; rebuilt only after a reload.
    pub fn settings(&self, cx: &App) -> Arc<settings::Settings> {
        let Some(store) = cx.try_global::<SettingsStore>() else {
            return Arc::new(settings::Settings::default());
        };
        let generation = store.generation();
        let mut cache = self.settings_cache.borrow_mut();
        if let Some((g, s)) = &*cache
            && *g == generation
        {
            return s.clone();
        }
        let s = Arc::new(store.for_workspace(&self.state.workspace));
        *cache = Some((generation, s.clone()));
        s
    }

    /// Whether the workspace is in lean mode (windows released, store closed).
    pub fn is_lean(&self) -> bool {
        self.state.lean
    }

    /// This session's database and the codec that opens it, for work that
    /// must reach it while lean mode holds it closed.
    pub fn database(&self) -> Option<(SqliteStore, Arc<dyn domain::ExtCodec>)> {
        Some((self.sqlite.clone()?, self.codec.clone()?))
    }

    /// Whether lean mode holds the database closed and no reopen is in flight.
    /// A lean session whose store never opened does not use it either.
    pub fn database_closed_for_lean(&self) -> bool {
        let unused = self.state.lean && self.health != StoreHealth::Ok;
        (self.lean_closed || unused) && !self.reopening
    }

    /// Enters or leaves lean mode. Entering releases the message windows and
    /// closes the store; the connection stays up, so counts and notifications
    /// keep working. Leaving reopens the store first and then reloads the open
    /// conversation from it.
    pub fn set_lean(&mut self, lean: bool, cx: &mut Context<Self>) {
        if self.reopening {
            // A reopen is in flight: the last call wins when it lands (the
            // idle lock must not find the store open afterwards).
            self.lean_again = lean;
            return;
        }
        if self.state.lean == lean {
            return;
        }
        let (Some(sqlite), true) = (self.sqlite.clone(), self.health == StoreHealth::Ok) else {
            // The session does not use this database, but a size read made
            // while it was awake may have left it open.
            if lean && let Some(sqlite) = self.sqlite.clone() {
                let ws = self.state.workspace.clone();
                self.run(cx, async move { sqlite.close(&ws).await }, |_, _, _| {});
            }
            self.apply(Input::SetLean(lean), cx);
            if !lean && self.bootstrapped && !self.catch_up_from.is_empty() {
                self.sync(cx);
            }
            cx.notify();
            return;
        };
        let ws = self.state.workspace.clone();
        if lean {
            self.apply(Input::SetLean(true), cx);
            cx.notify();
            // No write reaches the store from here until it reopens.
            self.lean_closed = true;
            self.run(cx, async move { sqlite.close(&ws).await }, |_, _, _| {});
        } else {
            if self.reopening {
                return;
            }
            self.reopening = true;
            self.lean_again = false;
            let codec = self
                .codec
                .clone()
                .unwrap_or_else(|| Arc::new(domain::NoExtCodec));
            let (again_db, again_ws) = (sqlite.clone(), ws.clone());
            // Writes skipped while closed are reconciled from memory once the
            // store is open: read what the disk still holds of them first.
            let loaded = self.disk;
            let local_reminders = !self.provider.capabilities().reminders;
            let reconcile = self.dirty_while_lean;
            self.run(
                cx,
                async move {
                    let r = sqlite.open(&ws, codec).await;
                    let disk = if r.is_ok() && reconcile {
                        read_disk_rows(&sqlite, &ws, loaded, local_reminders).await
                    } else {
                        DiskRows::default()
                    };
                    (r, disk)
                },
                move |s, (r, disk), cx| {
                    s.reopening = false;
                    if std::mem::take(&mut s.lean_again) {
                        // Asked to stay lean meanwhile: close what just opened.
                        if r.is_ok() {
                            s.run(
                                cx,
                                async move { again_db.close(&again_ws).await },
                                |_, _, _| {},
                            );
                        }
                        cx.notify();
                        return;
                    }
                    // Open or not, the store is no longer closed for lean: a
                    // failed open falls back to memory, which takes writes.
                    s.lean_closed = false;
                    let reopened = r.is_ok();
                    if let Err(e) = r {
                        crate::log::error(&format!("cache store reopen failed: {e}"));
                        s.store = Arc::new(MemoryStore::default());
                        s.health = StoreHealth::after_open_error(&e);
                        cx.emit(SessionEvent::Store);
                    }
                    let reconciled = std::mem::take(&mut s.dirty_while_lean) && reopened;
                    if reconciled {
                        s.reconcile_after_lean(disk, cx);
                    }
                    s.apply(Input::SetLean(false), cx);
                    // Starts kept while lean (a reconnect or the socket going
                    // down) are caught up now that the store is open. After a
                    // reconcile, also what arrived while writes were skipped.
                    if s.bootstrapped && (reconciled || !s.catch_up_from.is_empty()) {
                        s.sync(cx);
                    }
                    cx.notify();
                },
            );
        }
    }

    /// Whether a store reopen is in flight.
    pub fn store_busy(&self) -> bool {
        self.reopening
    }

    /// How far the first sync got (store, bootstrap, catch-up).
    pub fn sync_progress(&self) -> &components::onboarding::SyncProgress {
        &self.sync_progress
    }

    /// Changes the first-sync progress and tells the first-run screen when it moved.
    fn note_sync(
        &mut self,
        f: impl FnOnce(&mut components::onboarding::SyncProgress),
        cx: &mut Context<Self>,
    ) {
        let before = self.sync_progress.clone();
        f(&mut self.sync_progress);
        if self.sync_progress != before {
            cx.emit(SessionEvent::SyncProgress);
        }
    }

    /// True until the first bootstrap answered (and while no error is shown).
    pub fn connecting(&self) -> bool {
        !self.bootstrapped && self.bootstrap_error.is_none()
    }

    /// Starts the bootstrap again after a failure or a timeout.
    pub fn retry_bootstrap(&mut self, cx: &mut Context<Self>) {
        self.bootstrap_error = None;
        cx.notify();
        self.start_bootstrap(cx);
    }

    /// Asks the provider to skip its wait and reconnect now ("Retry now").
    pub fn retry_connection(&self) {
        self.provider.reconnect_now();
    }

    /// Why the last bootstrap failed, if it did.
    pub fn bootstrap_error(&self) -> Option<&i18n::LocalizedText> {
        self.bootstrap_error.as_ref()
    }

    /// Paints the sidebar, the newest window of the most recently active
    /// conversation and the drafts from the store, then bootstraps.
    fn load_cache(&self, bootstrap: bool, drafts: bool, cx: &mut Context<Self>) {
        let (st, ws) = (self.store.clone(), self.state.workspace.clone());
        let window = self.state.window_capacity;
        let want_drafts = drafts;
        self.run(
            cx,
            async move { ::effects::cache::load(st.as_ref(), &ws, window, true).await },
            move |s, cache, cx| {
                let ::effects::cache::Cache {
                    conversations,
                    members,
                    conversation,
                    messages,
                    drafts,
                    groups,
                    latest,
                } = cache;
                // What was stored before this connection wrote anything: the
                // first sync starts there even when a conversation is opened
                // (and its newest page stored) while the bootstrap runs.
                // Only the startup read: a later one (after Try again) is not
                // ordered with the live connection's writes; `sync` reads.
                if bootstrap {
                    s.note_catch_up_from(&latest);
                }
                crate::log::info(&format!(
                    "cache painted: {} conversations, {} members",
                    conversations.len(),
                    members.len()
                ));
                if let Some(drafts) = drafts {
                    s.disk.drafts |= s.real_store();
                    if want_drafts {
                        s.merge_loaded_drafts(drafts, cx);
                    }
                }
                s.sidebar_cache.borrow_mut().rows = None;
                s.apply(
                    Input::CacheLoaded {
                        conversations,
                        members,
                        conversation,
                        messages,
                    },
                    cx,
                );
                if !groups.is_empty() {
                    s.apply(Input::UserGroupsCached(groups), cx);
                }
                s.reopen_last(cx);
                s.drafts_are_loaded(cx);
                if bootstrap {
                    s.start_bootstrap(cx);
                }
            },
        );
    }

    /// Catch-up: asks the provider what moved, then pages each conversation
    /// that did, one at a time, within `domain::sync`'s bound. Never notifies.
    fn sync(&mut self, cx: &mut Context<Self>) {
        // The read of what is stored is queued behind every persist already
        // queued and ahead of every later one, here, in the same update that
        // starts this connection's effects: a live post, a queued send's echo
        // or the refetched newest page can then never move where the catch-up
        // starts. A closed queue or a failed read answers `None` and the
        // remembered starts stand in; nothing waits on it but this sync.
        self.synced = false;
        self.counts_awaited += 1;
        cx.notify();
        let latest = self.queue_latest(cx);
        let generation = self.store_gen;
        // This sync's own starts: what was remembered when it began. If the
        // cache is cleared meanwhile the sync still finishes from these (its
        // fetched messages fill the open window), and never touches the new
        // generation's `catch_up_from`.
        let mut local = self.catch_up_from.clone();
        self.run_or(
            cx,
            async move { latest.await.ok().flatten() },
            move |s, stored, cx| {
                if let Some(stored) = &stored {
                    ::effects::catch_up::merge_min(&mut local, stored);
                    if s.store_gen == generation {
                        s.note_catch_up_from(stored);
                    }
                }
                s.sync_counts(local, generation, cx);
            },
            |s, cx| {
                s.counts_awaited -= 1;
                s.settle_sync(cx);
            },
        );
    }

    /// Min-merges `stored` into [`catch_up_from`](Self::catch_up_from).
    fn note_catch_up_from(&mut self, stored: &HashMap<ConversationId, MessageTs>) {
        ::effects::catch_up::merge_min(&mut self.catch_up_from, stored);
    }

    /// The socket went down but HTTP may still work (opening a channel stores
    /// its newest page): read what is stored now, ordered before any later
    /// persist, and min-merge it, so the reconnect starts below that page.
    /// One read at a time; a repeated event moves no start (min-merge).
    fn note_start_on_disconnect(&mut self, cx: &mut Context<Self>) {
        if !self.bootstrapped || self.state.lean || self.disconnect_read {
            return;
        }
        self.disconnect_read = true;
        let latest = self.queue_latest(cx);
        let generation = self.store_gen;
        self.run_or(
            cx,
            async move { latest.await.ok().flatten() },
            move |s, stored, _| {
                // A stale answer leaves the flag: `adopt_store` reset it and a
                // newer read may own it now.
                if s.store_gen != generation {
                    return;
                }
                s.disconnect_read = false;
                if let Some(stored) = &stored {
                    s.note_catch_up_from(stored);
                }
            },
            move |s, _| {
                if s.store_gen == generation {
                    s.disconnect_read = false;
                }
            },
        );
    }

    /// Where the next catch-up of `c` starts, when something is remembered.
    #[doc(hidden)]
    pub fn catch_up_start(&self, c: &ConversationId) -> Option<MessageTs> {
        self.catch_up_from.get(c).cloned()
    }

    /// How many catch-up jobs wait for the runner (tests).
    #[doc(hidden)]
    pub fn catch_up_queued(&self) -> usize {
        self.catch_up_queue.len()
    }

    /// Second half of [`sync`](Self::sync): the counts, and a catch-up from
    /// `local`, this sync's own starts. When the store was replaced since
    /// `generation` (the cache cleared or retried) the sync still plans from
    /// `local` and applies its results to the open window and the new store,
    /// but it leaves `catch_up_from` and the sync progress to the new
    /// generation. What it persists is real fetched history (messages, and
    /// gaps only for the range it did not fetch), so the rebuilt store gains
    /// no coverage it lacks.
    fn sync_counts(
        &self,
        local: HashMap<ConversationId, MessageTs>,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let p = self.provider.clone();
        let asked = self.state.reconnects;
        let counts = async move { p.counts().await };
        let then = move |s: &mut Self, r: Result<_, ProviderError>, cx: &mut Context<Self>| {
            s.counts_awaited -= 1;
            let stale = s.store_gen != generation;
            let Ok(counts) = r else {
                // No counts, nothing to catch up: the first sync ends here
                // and the starts stay for the next reconnect.
                if !stale {
                    s.note_sync(|p| p.catch_up = Some((0, 0)), cx);
                }
                s.settle_sync(cx);
                return;
            };
            if !stale {
                // This connection's own starts again: an overlapping sync's
                // plan may have taken the entry since it was merged.
                s.note_catch_up_from(&local);
            }
            if s.state.lean {
                // The store is closed: what a job fetched now would be lost.
                // The starts stay and the wake syncs once (`set_lean`).
                if !stale {
                    s.note_sync(|p| p.catch_up = Some((0, 0)), cx);
                }
                s.apply(counts_input(counts, asked == s.state.reconnects), cx);
                s.settle_sync(cx);
                return;
            }
            let member_of =
                |c: &ConversationId| s.state.conversations.get(c).is_some_and(|c| c.is_member);
            let starts = if stale { &local } else { &s.catch_up_from };
            let jobs = sync::plan_retrying(starts, &counts, member_of, &s.state.failed_catch_up);
            // Planned: from here a failed job is `failed_catch_up`'s.
            // Only where `latest` is known: without it nothing was planned.
            if !stale {
                ::effects::catch_up::take_planned(&mut s.catch_up_from, &counts, member_of);
            }
            let planned = jobs.len();
            if !stale {
                s.note_sync(|p| p.catch_up = Some((0, planned)), cx);
            }
            s.apply(counts_input(counts, asked == s.state.reconnects), cx);
            for job in jobs {
                s.catch_up_queue.push(
                    job,
                    QueuedJob {
                        generation,
                        credits: 1,
                    },
                );
            }
            s.start_catch_up_runner(cx);
            s.settle_sync(cx);
        };
        self.run_or(cx, counts, then, |s, cx| {
            s.counts_awaited -= 1;
            s.settle_sync(cx);
        });
    }

    /// Opens the motion gate once no sync waits for counts or catch-up jobs.
    fn settle_sync(&mut self, cx: &mut Context<Self>) {
        if !self.synced && self.counts_awaited == 0 && !self.catch_up_queue.is_running() {
            self.synced = true;
            cx.notify();
        }
    }

    /// Spawns the one runner of the catch-up queue when none runs: it takes
    /// jobs until the queue is empty. Every finished job (a failed one too)
    /// is applied and, for the current generation, counted towards the first
    /// sync. A dropped session stops it.
    fn start_catch_up_runner(&mut self, cx: &mut Context<Self>) {
        if !self.catch_up_queue.start() {
            return;
        }
        let p = self.provider.clone();
        let handle = crate::runtime::handle(cx);
        cx.spawn(async move |this, cx| {
            loop {
                let Ok((next, asked)) = this.update(cx, |s, cx| {
                    let next = s.catch_up_queue.pop();
                    if next.is_none() {
                        s.settle_sync(cx);
                    }
                    (next, s.state.reconnects)
                }) else {
                    break;
                };
                let Some((job, tag)) = next else { break };
                let p = p.clone();
                let started = job.clone();
                let fut = async move { sync::run(&*p, job).await };
                let out = match &handle {
                    Some(h) => h.spawn(fut).await.ok(),
                    None => Some(fut.await),
                };
                let alive = this.update(cx, |s, cx| {
                    let current = asked == s.state.reconnects;
                    s.apply(::effects::catch_up::settled(&started, out, current), cx);
                    // The progress is the current generation's, and never
                    // beyond its total.
                    if s.store_gen == tag.generation {
                        s.note_sync(
                            |p| {
                                if let Some((done, total)) = &mut p.catch_up {
                                    *done = (*done + tag.credits).min(*total);
                                }
                            },
                            cx,
                        );
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// The provider's display name, for banners.
    pub fn display_name(&self) -> &str {
        &self.provider_name
    }

    /// The provider's link to conversation `c`, when it has one.
    pub fn conversation_web_url(&self, c: &ConversationId) -> Option<String> {
        self.provider.conversation_web_url(c)
    }

    /// The workspace's web origin, when the provider knows one.
    pub fn web_origin(&self) -> Option<String> {
        self.provider.web_origin()
    }

    pub fn store_health(&self) -> StoreHealth {
        self.health
    }

    /// `store::RebuildCache`: deletes the unreadable file, replaces the key and
    /// starts over from the provider. Only ever runs on the user's request.
    pub fn rebuild_cache(&mut self, cx: &mut Context<Self>) {
        // A store that failed to open for a reason other than a wrong key or a
        // corrupt file still holds the user's local-only data: this entry
        // never deletes it ([`clear_cache`](Self::clear_cache) is the explicit way).
        if self.health == StoreHealth::Unavailable {
            return;
        }
        self.clear_cache(cx);
    }

    /// Settings "Clear cache": like [`rebuild_cache`](Self::rebuild_cache), and
    /// also acts on an [`Unavailable`](StoreHealth::Unavailable) store, so a
    /// cache that never opens has a way out the user chose.
    pub fn clear_cache(&mut self, cx: &mut Context<Self>) {
        let Some(sqlite) = self.sqlite.clone() else {
            return;
        };
        if self.reopening {
            // A reopen is in flight and would land on the file being rebuilt.
            return;
        }
        let ws = self.state.workspace.clone();
        let reopened = sqlite.clone();
        let again_ws = ws.clone();
        let codec = self
            .codec
            .clone()
            .unwrap_or_else(|| Arc::new(domain::NoExtCodec));
        self.run(
            cx,
            async move {
                sqlite.rebuild(&ws).await?;
                // A close for lean mode may have been queued behind the
                // rebuild, and the session may be awake again by now.
                sqlite.open(&ws, codec).await
            },
            move |s, r, cx| {
                if let Err(e) = &r {
                    crate::log::error(&format!("cache rebuild failed: {e}"));
                }
                if r.is_ok() {
                    // Text on a composer's screen is not cache: it stays, and is
                    // stored again when the composer is left.
                    for (key, _) in s.drafts.drain() {
                        cx.emit(SessionEvent::DraftDropped(DroppedDraft { key, sent: None }));
                    }
                    if s.state.lean && !s.reopening {
                        // Lean means closed: what is written from here on
                        // waits for the wake. A wake in flight is still
                        // marked lean; its own callback settles the store.
                        s.lean_closed = true;
                        let db = reopened.clone();
                        s.run(cx, async move { db.close(&again_ws).await }, |_, _, _| {});
                    }
                    s.adopt_store(Arc::new(reopened), Stale::default(), cx);
                    s.health = StoreHealth::Ok;
                    s.sidebar_cache.borrow_mut().rows = None;
                    cx.emit(SessionEvent::Store);
                    s.touch_timeline(cx);
                    s.start_bootstrap(cx);
                }
            },
        );
    }

    /// Points the session at `new` after a rebuild or a retry. The writer
    /// tasks hold the store they started with, so both senders are reset (the
    /// next write starts a task on `new`), and what only memory holds (a
    /// draft, a reminder, a star, an unsent message, a schedule, notification
    /// settings) is written to it in order, ahead of any later write.
    fn adopt_store(&mut self, new: Arc<dyn Store>, stale: Stale, cx: &mut Context<Self>) {
        self.store = new;
        self.persist_tx = None;
        // Starts read from the old store say nothing about the new one.
        self.catch_up_from.clear();
        self.store_gen += 1;
        self.disconnect_read = false;
        self.writes_tx = None;
        let ws = self.state.workspace.clone();
        // Rows memory dropped while the store was away go first, so nothing
        // the user sent, fired, deleted or cleared comes back from disk.
        for id in stale.outbox {
            self.queue_write(
                StoreWrite::Outbox {
                    ws: ws.clone(),
                    op: OutboxOp::Remove(id),
                },
                cx,
            );
        }
        for key in stale.drafts {
            let (done, _rx) = futures::channel::oneshot::channel();
            self.queue_write(
                StoreWrite::Draft {
                    ws: ws.clone(),
                    key,
                    body: None,
                    edited: 0,
                    done,
                },
                cx,
            );
        }
        for id in stale.schedules {
            self.persist(domain::PersistOp::LocalScheduleRemove(id), cx);
        }
        for id in stale.reminders {
            self.persist(domain::PersistOp::LocalReminderRemove(id), cx);
        }
        let drafts: Vec<_> = self
            .drafts
            .iter()
            .map(|(k, (b, at))| (k.clone(), b.clone(), *at))
            .collect();
        for (key, body, edited) in drafts {
            let (done, _rx) = futures::channel::oneshot::channel();
            self.queue_write(
                StoreWrite::Draft {
                    ws: ws.clone(),
                    key,
                    body: Some(body),
                    edited,
                    done,
                },
                cx,
            );
        }
        let mut ops = Vec::new();
        if !self.provider.capabilities().reminders {
            ops.extend(
                self.state
                    .reminders
                    .iter()
                    .flatten()
                    .cloned()
                    .map(domain::PersistOp::LocalReminderPut),
            );
        }
        ops.extend(
            self.state
                .starred
                .iter()
                .map(|c| domain::PersistOp::LocalStarredPut {
                    conversation: c.clone(),
                    starred: true,
                }),
        );
        ops.extend(
            self.state
                .starred_touched
                .iter()
                .filter(|c| !self.state.starred.contains(*c))
                .map(|c| domain::PersistOp::LocalStarredPut {
                    conversation: c.clone(),
                    starred: false,
                }),
        );
        ops.extend(self.state.previews_collapsed.iter().map(|c| {
            domain::PersistOp::LocalPreviewsCollapsedPut {
                conversation: c.clone(),
                collapsed: true,
            }
        }));
        ops.extend(
            self.state
                .previews_collapsed_touched
                .iter()
                .filter(|c| !self.state.previews_collapsed.contains(*c))
                .map(|c| domain::PersistOp::LocalPreviewsCollapsedPut {
                    conversation: c.clone(),
                    collapsed: false,
                }),
        );
        ops.extend(
            self.state
                .local_schedules
                .iter()
                .cloned()
                .map(domain::PersistOp::LocalSchedulePut),
        );
        ops.extend(self.state.local_notify_prefs.iter().map(|(c, p)| {
            domain::PersistOp::LocalNotifyPrefsPut {
                conversation: c.clone(),
                prefs: *p,
            }
        }));
        ops.extend(self.state.local_notify_extras.iter().map(|(c, x)| {
            domain::PersistOp::LocalNotifyExtrasPut {
                conversation: c.clone(),
                extras: *x,
            }
        }));
        for op in ops {
            self.persist(op, cx);
        }
        let items: Vec<_> = self.state.outbox().to_vec();
        for i in items {
            self.queue_write(
                StoreWrite::Outbox {
                    ws: ws.clone(),
                    op: OutboxOp::Put(i),
                },
                cx,
            );
        }
    }

    /// The store reopened after lean mode with writes skipped while it was
    /// closed: rewrites from memory what only memory holds (as after a
    /// rebuild), drops disk rows memory removed, and stores the conversations
    /// so read state and counts land. The caller then syncs the provider.
    fn reconcile_after_lean(&mut self, disk: DiskRows, cx: &mut Context<Self>) {
        let stale = self.stale_rows(disk);
        let store = self.store.clone();
        self.adopt_store(store, stale, cx);
        let conversations = self.state.conversations.values().cloned().collect();
        self.persist(domain::PersistOp::Conversations(conversations), cx);
    }

    /// The rows of `disk` that memory has dropped since it loaded them.
    fn stale_rows(&self, disk: DiskRows) -> Stale {
        Stale {
            outbox: disk
                .outbox
                .into_iter()
                .flatten()
                .filter(|i| !self.state.outbox().iter().any(|m| m.id == i.id))
                .map(|i| i.id)
                .collect(),
            schedules: disk
                .schedules
                .into_iter()
                .flatten()
                .filter(|l| !self.state.local_schedules.iter().any(|m| m.id == l.id))
                .map(|l| l.id)
                .collect(),
            reminders: disk
                .reminders
                .into_iter()
                .flatten()
                .filter(|r| !self.state.reminders.iter().flatten().any(|m| m.id == r.id))
                .map(|r| r.id)
                .collect(),
            drafts: disk
                .drafts
                .into_iter()
                .flatten()
                .filter(|(k, _, _)| !self.drafts.contains_key(k))
                .map(|(k, _, _)| k)
                .collect(),
        }
    }

    /// Whether the session's store is a real, open one (not the memory
    /// stand-in of an unopened cache).
    pub(crate) fn real_store(&self) -> bool {
        self.health == StoreHealth::Ok && self.sqlite.is_some()
    }

    /// `store::RetryStore`: reopens an [`Unavailable`](StoreHealth::Unavailable)
    /// store with the existing key and file. Nothing is deleted or replaced.
    pub fn retry_store(&mut self, cx: &mut Context<Self>) {
        if self.health != StoreHealth::Unavailable || self.reopening {
            return;
        }
        let (Some(sqlite), Some(codec)) = (self.sqlite.clone(), self.codec.clone()) else {
            return;
        };
        let ws = self.state.workspace.clone();
        let (opened, again_ws) = (sqlite.clone(), ws.clone());
        // Read before the session changes anything: memory is the newer copy
        // when it already loaded these from an open store.
        let loaded = self.disk;
        let local_reminders = !self.provider.capabilities().reminders;
        self.reopening = true;
        self.lean_again = false;
        // The banner shows Try again as busy.
        cx.emit(SessionEvent::Store);
        cx.notify();
        self.run(
            cx,
            async move {
                let r = sqlite.open(&ws, codec).await;
                // A kind whose first read failed, or that fails now, is merged
                // instead: an unread kind is never treated as empty.
                let disk = if r.is_ok() {
                    read_disk_rows(&sqlite, &ws, loaded, local_reminders).await
                } else {
                    DiskRows::default()
                };
                (r, disk)
            },
            move |s, (r, disk), cx| {
                s.reopening = false;
                if std::mem::take(&mut s.lean_again) {
                    // Asked to go lean meanwhile: close what just opened and
                    // stay as it was; the next wake offers Try again.
                    if r.is_ok() {
                        let db = opened.clone();
                        s.run(cx, async move { db.close(&again_ws).await }, |_, _, _| {});
                    }
                    s.apply(Input::SetLean(true), cx);
                    cx.notify();
                    return;
                }
                match r {
                    Ok(()) => {
                        crate::log::info("cache store open ok after retry");
                        let own = (
                            disk.outbox.is_some(),
                            disk.schedules.is_some(),
                            // No local reminders at all (a provider keeps them):
                            // nothing to merge either way.
                            disk.reminders.is_some() || !local_reminders,
                            disk.drafts.is_some(),
                        );
                        let stale = s.stale_rows(disk);
                        s.adopt_store(Arc::new(opened), stale, cx);
                        s.health = StoreHealth::Ok;
                        // The socket is live and the cache read below is not
                        // ordered with its writes: read in order now, and
                        // catch up what the disk missed.
                        if s.bootstrapped {
                            s.sync(cx);
                        }
                        // The first bootstrap already ran against memory.
                        s.load_from_store(false, !own.2, !own.3, cx);
                        if !own.0 {
                            s.load_outbox(cx);
                        }
                        if !own.1 {
                            // The first connection's read hit the memory stand-in.
                            s.local_runner.loaded = false;
                            s.load_local_schedules(cx);
                        }
                    }
                    Err(e) => {
                        crate::log::error(&format!("cache store retry failed: {e}"));
                        s.health = StoreHealth::after_open_error(&e);
                    }
                }
                cx.emit(SessionEvent::Store);
                cx.notify();
            },
        );
    }

    /// The drafts and the scheduled messages kept only on this device, which
    /// Remove workspace loses (server-scheduled ones are still sent). `None`
    /// until both reads succeeded against the session's own store: while they
    /// run, after a failed read, and on the memory stand-in of an unopened
    /// cache, what the disk holds is unknown.
    pub fn unsent_counts(&self) -> Option<(usize, usize)> {
        (self.disk.drafts && self.disk.schedules)
            .then_some((self.drafts.len(), self.state.local_schedules.len()))
    }

    /// The saved draft for a conversation or thread composer.
    pub fn draft(&self, key: &DraftKey) -> Option<domain::ComposedText> {
        self.drafts.get(key).map(|(b, _)| b.clone())
    }

    /// Saves a draft (blank deletes it). Called on conversation switch, thread
    /// close and quit, never on a timer.
    pub fn set_draft(
        &mut self,
        key: DraftKey,
        body: impl Into<domain::ComposedText>,
        cx: &mut Context<Self>,
    ) {
        self.save_draft(key, body, cx).detach();
    }

    /// Like [`set_draft`](Self::set_draft), and the task resolves once the
    /// store has the draft (awaited on quit).
    pub fn save_draft(
        &mut self,
        key: DraftKey,
        body: impl Into<domain::ComposedText>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let mut body: domain::ComposedText = body.into();
        if let Some((baseline, text)) = self.late_at_quit.get(&key)
            && body == *baseline
        {
            body = text.clone();
        }
        let old = self.draft(&key);
        let (done, changed) = self.write_draft(key.clone(), body, cx);
        if changed {
            // Composers of other windows showing this draft follow it.
            let blank = || domain::ComposedText::plain("");
            cx.emit(SessionEvent::DraftChanged(LateDraft {
                text: self.draft(&key).unwrap_or_else(blank),
                key,
                baseline: old.unwrap_or_else(blank),
            }));
        }
        done
    }

    /// A composer sent `sent.text`. The stored draft goes when it is the one
    /// that composer was filled with or the very text that was sent; a draft
    /// another window stored meanwhile was not sent and stays.
    pub fn draft_sent(
        &mut self,
        key: DraftKey,
        sent: components::UnsavedDraft,
        cx: &mut Context<Self>,
    ) {
        let own = |d: domain::ComposedText| d == sent.replaces || d == sent.text;
        if !self.draft(&key).is_some_and(own) {
            return;
        }
        let (done, _) = self.write_draft(key.clone(), domain::ComposedText::plain(""), cx);
        done.detach();
        cx.emit(SessionEvent::DraftDropped(DroppedDraft {
            key,
            sent: Some(sent.text),
        }));
    }

    /// Writes a draft to memory, the store and the provider, without telling
    /// the composers. Returns the task of [`save_draft`](Self::save_draft)
    /// and whether anything changed.
    fn write_draft(
        &mut self,
        key: DraftKey,
        body: domain::ComposedText,
        cx: &mut Context<Self>,
    ) -> (Task<()>, bool) {
        // A blank body deletes; an unchanged body keeps its edit time.
        let old = self.drafts.get(&key).cloned();
        let w = domain::draft_write(
            old.as_ref().map(|(b, at)| (b, *at)),
            body,
            components::now_secs(cx),
        );
        let (body, edited, changed) = (w.body, w.edited, w.changed);
        if let Some(b) = &body {
            self.drafts_deleted.remove(&key);
            self.drafts.insert(key.clone(), (b.clone(), edited));
        } else {
            self.drafts_deleted.insert(key.clone());
            self.drafts.remove(&key);
        }
        if changed {
            self.sidebar_cache.borrow_mut().rows = None;
            cx.notify();
            self.push_draft(&key, body.as_ref(), edited, cx);
        }
        let (done, rx) = futures::channel::oneshot::channel();
        self.queue_write(
            StoreWrite::Draft {
                ws: self.state.workspace.clone(),
                key,
                body,
                edited,
                done,
            },
            cx,
        );
        let done = cx.background_executor().spawn(async move {
            rx.await.ok();
        });
        (done, changed)
    }

    /// Saves what the user changed in a composer; `None` (an untouched one)
    /// writes nothing. An emptied composer deletes the draft it was filled
    /// with, never a newer one another window stored meanwhile.
    pub fn save_unsaved(
        &mut self,
        key: DraftKey,
        unsaved: Option<components::UnsavedDraft>,
        cx: &mut Context<Self>,
    ) {
        let Some(unsaved) = unsaved else { return };
        let newer = || self.draft(&key).is_some_and(|d| d != unsaved.replaces);
        if !domain::can_send(&unsaved.text.text) && newer() {
            return;
        }
        self.set_draft(key, unsaved.text, cx);
    }

    /// Resolves once the store has every write queued so far (awaited on
    /// quit: another window may have saved a draft just before).
    pub fn writes_done(&mut self, cx: &mut Context<Self>) -> Task<()> {
        if self.lean_closed || self.writes_tx.is_none() {
            return Task::ready(());
        }
        let (done, rx) = futures::channel::oneshot::channel();
        self.queue_write(StoreWrite::Flush { done }, cx);
        cx.background_executor().spawn(async move {
            rx.await.ok();
        })
    }

    /// Queues a draft or fold write. They go through a single task, in call
    /// order, for the reason `persist` does: as separate tasks a cleared
    /// draft or an older fold could reach the writer after the newer one.
    pub(crate) fn queue_write(&mut self, w: StoreWrite, cx: &mut Context<Self>) {
        if self.lean_closed {
            // As in `persist`. A draft's waiter is released (its sender
            // drops), so a quit does not wait on a store that is closed.
            self.dirty_while_lean = true;
            return;
        }
        if self.writes_tx.is_none() {
            let (tx, rx) = futures::channel::mpsc::unbounded::<StoreWrite>();
            let store = self.store.clone();
            let work = async move {
                use futures::StreamExt as _;
                let mut rx = rx.fuse();
                let mut inflight = futures::stream::FuturesUnordered::new();
                // Calling the store here in receive order fixes the writer's
                // order; the futures only wait for the results.
                loop {
                    futures::select_biased! {
                        w = rx.select_next_some() => {
                            if matches!(w, StoreWrite::Flush { .. }) {
                                while inflight.next().await.is_some() {}
                            }
                            inflight.push(w.start(&*store));
                        }
                        () = inflight.select_next_some() => {}
                        complete => break,
                    }
                }
            };
            match crate::runtime::handle(cx) {
                Some(h) => {
                    h.spawn(work);
                }
                None => cx.spawn(async move |_, _| work.await).detach(),
            }
            self.writes_tx = Some(tx);
        }
        if let Some(tx) = &self.writes_tx {
            let _ = tx.unbounded_send(w);
        }
    }

    fn patch_sidebar_member(&mut self, m: &Member) {
        self.member_patched = true;
        let is_self = self.state.self_user.as_ref() == Some(&m.id);
        let old = self.state.members.get(&m.id);
        // A peer's status shows on a direct message row whatever the label.
        let status_changed = old.is_some_and(|o| o.status != m.status);
        let mut cache = self.sidebar_cache.borrow_mut();
        let changed = match cache.index.as_mut() {
            Some(index) => Arc::make_mut(index).update(old, m, is_self),
            // No index yet: nothing cached to patch.
            None => false,
        };
        if changed || status_changed {
            cache.rows = None;
        }
    }

    /// Drops the cached sidebar rows (and the member index) when `c` can change them.
    fn invalidate_sidebar(&self, c: &Changed) {
        let mut cache = self.sidebar_cache.borrow_mut();
        match c {
            Changed::Members if self.member_patched => {}
            Changed::Members | Changed::Session => {
                cache.index = None;
                cache.rows = None;
            }
            Changed::Conversations
            | Changed::Lean
            | Changed::NotifyPrefs
            | Changed::Presence
            | Changed::Profile(_)
            | Changed::LiveCalls => cache.rows = None,
            _ => {}
        }
    }

    /// The member index the sidebar rows use, built once and kept until
    /// members change.
    pub(crate) fn member_index(&self) -> Arc<MemberIndex> {
        Self::index_of(&mut self.sidebar_cache.borrow_mut(), &self.state)
    }

    fn index_of(cache: &mut SidebarCache, state: &domain::WorkspaceState) -> Arc<MemberIndex> {
        cache
            .index
            .get_or_insert_with(|| Arc::new(MemberIndex::build(state)))
            .clone()
    }

    /// Drops the cached sidebar rows so the next read rebuilds them.
    pub(crate) fn invalidate_rows(&self) {
        self.sidebar_cache.borrow_mut().rows = None;
    }

    /// Conversations with a saved composer draft (thread drafts do not count).
    fn draft_conversations(&self) -> HashSet<ConversationId> {
        self.drafts
            .keys()
            .filter(|k| k.thread.is_none())
            .map(|k| k.conversation.clone())
            .collect()
    }

    /// Marks `id` and everything after it unread again.
    pub fn mark_unread(&mut self, id: MessageId, cx: &mut Context<Self>) {
        self.apply(Input::MarkUnread(id), cx);
    }

    /// Reports where the user's attention is, so read markers follow it.
    pub fn focus(
        &mut self,
        conversation: ConversationId,
        at_bottom: bool,
        window_active: bool,
        cx: &mut Context<Self>,
    ) {
        self.apply(
            Input::Focus {
                conversation: Some(conversation),
                at_bottom,
                window_active,
            },
            cx,
        );
    }

    /// Reads the free space of the store's volume, off the main thread, for
    /// the "Local store is nearly full" banner. Called at startup, after
    /// writes and on window activation; the store lets one read through per
    /// five minutes over all workspaces. Never on a timer.
    pub(crate) fn check_store_usage(&self, cx: &mut Context<Self>) {
        let Some(sqlite) = self.sqlite.clone() else {
            return;
        };
        if !sqlite.claim_free_space_check(components::now(cx).as_millisecond()) {
            return;
        }
        let free = cx
            .background_executor()
            .spawn(async move { sqlite.read_free_space() });
        self.run(cx, free, |_, free, cx| {
            if let Some(free) = free {
                crate::store_usage::StoreUsage::record(free, cx);
            }
        });
    }

    /// Once per launch: drops messages past `storage.retention_days` in
    /// conversations not opened lately, off the main thread.
    fn prune_at_startup(&self, cx: &mut Context<Self>) {
        let Some(sqlite) = self.sqlite.clone() else {
            return;
        };
        let days = self.settings(cx).storage.retention_days;
        let ws = self.state.workspace.clone();
        let now_ms = components::now(cx).as_millisecond();
        self.run(
            cx,
            async move { sqlite.prune(&ws, now_ms, days).await },
            |_, _, _| {},
        );
    }

    /// Loads unsent messages once the self user is known (pending authors).
    fn load_outbox(&self, cx: &mut Context<Self>) {
        let (st, ws) = (self.store.clone(), self.state.workspace.clone());
        self.run(cx, async move { st.outbox(&ws).await }, |s, r, cx| {
            if let Ok(items) = r {
                // Only a real store counts: the memory stand-in answers empty.
                s.disk.outbox |= s.real_store();
                s.apply(Input::OutboxLoaded(items), cx);
                let rows: Vec<_> = s
                    .state
                    .outbox()
                    .iter()
                    .map(|i| {
                        (
                            i.id.clone(),
                            matches!(i.state, domain::OutboxState::Failed(_)),
                        )
                    })
                    .collect();
                // The stand-in knows nothing of the real outbox: reconciling
                // against it would settle queued sends as lost. The real
                // store loads the outbox again once it opens.
                if s.real_store() {
                    s.send_ledger.reconcile(&s.state.workspace, &rows);
                }
            }
        });
    }

    /// Fills an empty window of `c` from the store, so a conversation can be
    /// shown (and scrolled to a search hit) without reaching the provider.
    /// Rows below a recorded gap are left out: they do not lead up to the
    /// newest ones, and painting both would hide the gap.
    /// Does nothing when the window already holds messages.
    pub fn seed_from_store(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        if self.state.windows.get(&c).is_some_and(|w| !w.is_empty()) {
            return;
        }
        let (st, ws) = (self.store.clone(), self.state.workspace.clone());
        // One server page, so the page that follows covers every painted row.
        let conv = c.clone();
        self.run(
            cx,
            async move {
                ::effects::cache::newest(st.as_ref(), &ws, &conv, HISTORY_PAGE as usize).await
            },
            move |s, messages, cx| {
                if !messages.is_empty() {
                    s.apply(
                        Input::CacheLoaded {
                            conversations: Vec::new(),
                            members: Vec::new(),
                            conversation: Some(c.clone()),
                            messages,
                        },
                        cx,
                    );
                    // The newest page reconciles the painted rows.
                    s.apply(Input::KeptPainted(c), cx);
                }
            },
        );
    }

    /// One result row for a message: conversation name, author and time.
    fn hit_row(&self, m: &Message, snippet: &str, cx: &App) -> SearchRow {
        let clock = self.settings(cx).messages.clock;
        let tz = jiff::tz::TimeZone::system();
        let l = i18n::gpui::localizer(cx);
        let author = author_name(
            m.author.as_ref().and_then(|u| self.state.members.get(u)),
            &l,
        );
        SearchRow::message(
            m.id.clone(),
            self.conversation_label(&m.id.conversation),
            author,
            format_date_time(&m.id.ts, clock, &tz, &l),
            // Mentions come as ids; show the names, like a message does.
            components::resolve_user_ids(snippet, |id| {
                self.state
                    .members
                    .get(&UserId(Arc::from(id)))
                    .and_then(components::sidebar::best_name)
                    .map(|n| n.to_string())
            }),
        )
    }

    /// `#name` for channels, the plain name otherwise.
    fn conversation_label(&self, c: &ConversationId) -> String {
        match self.state.conversations.get(c) {
            Some(conv)
                if matches!(
                    conv.kind,
                    domain::ConversationKind::Channel | domain::ConversationKind::PrivateChannel
                ) =>
            {
                format!("#{}", conv.name)
            }
            Some(conv) => conv.name.to_string(),
            None => c.0.to_string(),
        }
    }

    fn conversation_row(&self, c: &domain::Conversation) -> SearchRow {
        // A conversation the list lacks is named from the provider's record.
        let snippet = if self.state.conversations.contains_key(&c.id) {
            self.conversation_label(&c.id)
        } else if matches!(
            c.kind,
            domain::ConversationKind::Channel | domain::ConversationKind::PrivateChannel
        ) {
            format!("#{}", c.name)
        } else {
            c.name.to_string()
        };
        SearchRow {
            target: SearchTarget::Conversation(c.id.clone()),
            conversation: "".into(),
            author: "".into(),
            time: "".into(),
            snippet: snippet.into(),
        }
    }

    /// Opens a conversation from a search result: one the list lacks (a
    /// channel the user is not in) is shown from the provider's record
    /// first, with Join in the composer.
    pub fn open_search_result(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        if let Some(found) = self.search_found.iter().find(|f| f.id == c).cloned() {
            self.apply(Input::Preview(found), cx);
        }
        self.open(c, cx);
    }

    /// Holds `c`, found by a browse, as a non-member when the list lacks
    /// it, so it can be shown before the user joins it.
    pub fn preview(&mut self, c: domain::Conversation, cx: &mut Context<Self>) {
        self.apply(Input::Preview(c), cx);
    }

    /// A public channel the user is not in, which the provider can join.
    pub fn must_join(&self, c: &ConversationId) -> bool {
        self.state.caps.channel_admin
            && self.state.conversations.get(c).is_some_and(|c| {
                !c.is_member && !c.is_archived && c.kind == domain::ConversationKind::Channel
            })
    }

    /// Searches the workspace. Names on the device answer at once (and are
    /// all there is offline or without server search); the provider's server
    /// answers below them. A blank query clears the results and never
    /// reaches the server. Answers that arrive after a newer search started
    /// are dropped.
    pub fn search(&mut self, scope: SearchScope, input: String, cx: &mut Context<Self>) {
        self.search_sorted(scope, input, domain::SearchSort::Relevant, cx);
    }

    /// [`Self::search`] in the order `sort`: the device's index reads its
    /// matches in that order and the provider is asked for it (its server
    /// applies it only when its capabilities list it; the panel orders what
    /// is loaded either way).
    pub fn search_sorted(
        &mut self,
        scope: SearchScope,
        input: String,
        sort: domain::SearchSort,
        cx: &mut Context<Self>,
    ) {
        const LIMIT: usize = 50;
        self.search_seq += 1;
        let seq = self.search_seq;
        self.search_local.clear();
        self.search_context.clear();
        self.search_next = None;
        let input = input.trim().to_string();
        if input.is_empty() {
            self.search_results = SearchResults::default();
            self.search_found.clear();
            cx.notify();
            return;
        }
        let parsed = domain::parse_query(&input);
        let (mut q, warnings) = domain::resolve_query(&parsed, &self.state);
        q.sort = sort;
        let text = if parsed.text.is_empty() {
            input.clone()
        } else {
            parsed.text
        };
        let can_remote = self.provider.capabilities().search;
        let offline = can_remote && self.state.connection == domain::Connection::Offline;
        let ask_remote = can_remote && !offline;
        let query: Arc<str> = Arc::from(input.as_str());
        let (st, ws) = (self.store.clone(), self.state.workspace.clone());
        let mut base = SearchResults {
            query,
            scope,
            warnings,
            offline,
            pending: ask_remote,
            ..Default::default()
        };
        match scope {
            SearchScope::Messages => {
                let local = domain::local_query(&q, &self.state);
                self.run(
                    cx,
                    async move {
                        let Some(lq) = local else {
                            return Vec::new();
                        };
                        // One read: every hit carries its message.
                        st.search_filtered(&ws, &lq, LIMIT)
                            .await
                            .unwrap_or_default()
                    },
                    move |s, found, cx| {
                        if s.search_seq != seq {
                            return;
                        }
                        base.rows = found
                            .iter()
                            .map(|h| s.hit_row(&h.message, &h.snippet, cx))
                            .collect();
                        s.search_local = found;
                        s.search_results = base;
                        if ask_remote {
                            s.search_remote_messages(seq, q, None, cx);
                        }
                        cx.notify();
                    },
                );
            }
            SearchScope::Files => {
                self.search_results = base;
                if ask_remote {
                    let p = self.provider.clone();
                    self.run(
                        cx,
                        async move { p.search_files(&q, None, LIMIT as u32).await },
                        move |s, r, cx| {
                            if s.search_seq != seq {
                                return;
                            }
                            s.search_results.pending = false;
                            match r {
                                Ok(page) => {
                                    s.search_results.remote = page
                                        .items
                                        .into_iter()
                                        .filter_map(|h| {
                                            let (c, t) = (h.conversation?, h.ts?);
                                            Some(SearchRow::message(
                                                MessageId {
                                                    conversation: c.clone(),
                                                    ts: t.clone(),
                                                },
                                                s.conversation_label(&c),
                                                h.author
                                                    .as_ref()
                                                    .and_then(|u| s.state.members.get(u))
                                                    .map(|m| m.display_name.to_string())
                                                    .unwrap_or_default(),
                                                format_date_time(
                                                    &t,
                                                    s.settings(cx).messages.clock,
                                                    &jiff::tz::TimeZone::system(),
                                                    &i18n::gpui::localizer(cx),
                                                ),
                                                h.file
                                                    .title
                                                    .as_deref()
                                                    .unwrap_or(&h.file.name)
                                                    .to_string(),
                                            ))
                                        })
                                        .collect();
                                }
                                Err(_) => s.search_results.remote_error = true,
                            }
                            cx.notify();
                        },
                    );
                }
            }
            SearchScope::People => {
                let now = components::now(cx).as_second();
                let listed = components::people_rows(&self.state, &text, now);
                let listed: Vec<_> = listed.into_iter().take(LIMIT).collect();
                base.rows.clone_from(&listed);
                self.search_results = base;
                if ask_remote {
                    let p = self.provider.clone();
                    let asked = text.clone();
                    self.run(
                        cx,
                        async move { p.search_people(&text, LIMIT as u32).await },
                        move |s, r, cx| {
                            if s.search_seq != seq {
                                return;
                            }
                            s.search_results.pending = false;
                            match r {
                                Ok(found) => {
                                    s.search_results.rows = components::merge_people_rows(
                                        &s.state, &listed, &found, &asked, now,
                                    );
                                }
                                Err(_) => s.search_results.remote_error = true,
                            }
                            cx.notify();
                        },
                    );
                }
            }
            SearchScope::Conversations => {
                let needle = text.to_lowercase();
                let mut local: Vec<&domain::Conversation> = self
                    .state
                    .conversations
                    .values()
                    .filter(|c| c.name.to_lowercase().contains(&needle))
                    .collect();
                local.sort_by(|a, b| a.name.cmp(&b.name));
                let known: HashSet<ConversationId> = local.iter().map(|c| c.id.clone()).collect();
                base.rows = local
                    .into_iter()
                    .take(LIMIT)
                    .map(|c| self.conversation_row(c))
                    .collect();
                self.search_results = base;
                if ask_remote {
                    let p = self.provider.clone();
                    self.run(
                        cx,
                        async move { p.search_conversations(&text, LIMIT as u32).await },
                        move |s, r, cx| {
                            if s.search_seq != seq {
                                return;
                            }
                            s.search_results.pending = false;
                            match r {
                                Ok(found) => {
                                    let found: Vec<domain::Conversation> = found
                                        .into_iter()
                                        .filter(|c| !known.contains(&c.id))
                                        .collect();
                                    s.search_results.remote =
                                        found.iter().map(|c| s.conversation_row(c)).collect();
                                    s.search_found = found;
                                }
                                Err(_) => s.search_results.remote_error = true,
                            }
                            cx.notify();
                        },
                    );
                }
            }
        }
        cx.notify();
    }

    /// Asks the server for a page of message hits (`cursor` is `None` for the first).
    fn search_remote_messages(
        &mut self,
        seq: u64,
        q: SearchQuery,
        cursor: Option<Arc<str>>,
        cx: &mut Context<Self>,
    ) {
        const PAGE: u32 = 20;
        let p = self.provider.clone();
        let ask = q.clone();
        // A failed "more" request puts this cursor back so the button can retry.
        let retry = cursor.clone();
        let (lost_q, lost_retry) = (q.clone(), cursor.clone());
        self.run_or(
            cx,
            async move { p.search_messages(&ask, cursor, PAGE).await },
            move |s, r, cx| {
                if s.search_seq != seq {
                    return;
                }
                s.search_results.pending = false;
                match r {
                    Ok(page) => {
                        // Hits already shown (device, earlier pages) are not repeated.
                        let before = s.search_local.len();
                        let merged =
                            domain::merge_hits(std::mem::take(&mut s.search_local), page.items);
                        let rows: Vec<SearchRow> = merged[before..]
                            .iter()
                            .map(|h| s.hit_row(&h.message, &h.snippet, cx))
                            .collect();
                        s.search_local = merged;
                        s.search_results.remote.extend(rows);
                        s.search_results.more = page.next.is_some();
                        s.search_next = page.next.map(|c| (q, c));
                    }
                    Err(_) => s.search_page_failed(q, retry),
                }
                cx.notify();
            },
            move |s, cx| {
                // The task was lost: same as a failed request.
                if s.search_seq != seq {
                    return;
                }
                s.search_results.pending = false;
                s.search_page_failed(lost_q, lost_retry);
                cx.notify();
            },
        );
    }

    /// A page request failed. A later page keeps the loaded hits and puts its
    /// cursor back so "Show more results" retries; the first page marks the
    /// whole server search as failed.
    fn search_page_failed(&mut self, q: SearchQuery, cursor: Option<Arc<str>>) {
        match cursor {
            Some(c) => {
                self.search_results.more_error = true;
                self.search_results.more = true;
                self.search_next = Some((q, c));
            }
            None => self.search_results.remote_error = true,
        }
    }

    /// Asks the server for the next page of the current message search.
    pub fn search_more(&mut self, cx: &mut Context<Self>) {
        if let Some((q, cursor)) = self.search_next.take() {
            self.search_results.pending = true;
            self.search_results.more = false;
            self.search_results.more_error = false;
            let seq = self.search_seq;
            self.search_remote_messages(seq, q, Some(cursor), cx);
            cx.notify();
        }
    }

    pub fn state(&self) -> &WorkspaceState {
        &self.state
    }

    pub fn selected(&self) -> Option<&ConversationId> {
        self.selected.as_ref()
    }

    /// Grows with every open of a conversation, also of the selected one, but
    /// not with `reopen`: an empty split pane takes what was opened while it
    /// had the focus.
    pub(crate) fn opens(&self) -> u64 {
        self.opens
    }

    /// The focused split pane does not show the selected conversation (it is
    /// empty, or has a thread or a screen alone): its messages notify, and
    /// nothing opens in its place when it goes.
    pub(crate) fn set_selected_beside(&mut self, beside: bool) {
        self.selected_beside = beside;
    }

    /// A panel covers the selected conversation in its split pane: it is not
    /// on screen, so its messages notify.
    pub(crate) fn set_selected_covered(&mut self, covered: bool) {
        self.selected_covered = covered;
    }

    /// The thread that fills the split pane with the focus, over its
    /// conversation or alone in it: its replies do not notify.
    pub(crate) fn set_thread_on_screen(&mut self, root: Option<MessageId>) {
        self.thread_on_screen = root;
    }

    /// Sets how composed text becomes the provider's markup before it is sent.
    pub fn set_encoder(&mut self, encoder: Arc<dyn domain::ContentEncoder>) {
        self.encoder = encoder;
    }

    /// Records a use of `e` (a picked completion or a reaction): it leads the Recent list
    /// and the store keeps it for the next start.
    pub fn emoji_used(&mut self, e: EmojiRef, cx: &mut Context<Self>) {
        let e = components::emoji_picker::canonical(e);
        self.recent_emoji.retain(|r| {
            !(r.shortcode == e.shortcode && r.unicode.is_some() == e.unicode.is_some())
        });
        self.recent_emoji.insert(0, e.clone());
        self.recent_emoji.truncate(store::RECENT_EMOJI_CAP);
        let at_ms = components::now(cx).as_millisecond();
        let (st, ws) = (self.store.clone(), self.state.workspace.clone());
        self.run(
            cx,
            async move {
                st.emoji_used(&ws, e, at_ms).await.ok();
            },
            |_, _, _| {},
        );
    }

    /// Emoji used before in this workspace, newest first.
    pub fn recent_emoji(&self) -> Vec<EmojiRef> {
        self.recent_emoji.clone()
    }

    /// Reads the persisted Recent list; picks made before it arrives stay in front.
    fn load_recent_emoji(&self, cx: &mut Context<Self>) {
        let (st, ws) = (self.store.clone(), self.state.workspace.clone());
        self.run(
            cx,
            async move {
                st.recent_emoji(&ws, store::RECENT_EMOJI_CAP)
                    .await
                    .unwrap_or_default()
            },
            |s, stored, _| {
                let mut list = std::mem::take(&mut s.recent_emoji);
                list.extend(stored);
                let mut list = components::emoji_picker::canonical_list(list);
                list.truncate(store::RECENT_EMOJI_CAP);
                s.recent_emoji = list;
            },
        );
    }

    /// Records a search the user opened a hit with: it leads the recent
    /// searches (a repeat moves up) and the store keeps it for the next start.
    pub(crate) fn search_used(&mut self, query: &str, cx: &mut Context<Self>) {
        let q: Arc<str> = Arc::from(query.trim());
        if q.is_empty() {
            return;
        }
        self.recent_searches.retain(|r| *r != q);
        self.recent_searches.insert(0, q.clone());
        self.recent_searches.truncate(store::RECENT_SEARCH_CAP);
        cx.notify();
        let at_ms = components::now(cx).as_millisecond();
        let (st, ws) = (self.store.clone(), self.state.workspace.clone());
        self.run(
            cx,
            async move {
                st.search_used(&ws, q, at_ms).await.ok();
            },
            |_, _, _| {},
        );
    }

    /// Forgets the recent searches, here and in the store.
    pub(crate) fn clear_recent_searches(&mut self, cx: &mut Context<Self>) {
        self.recent_searches.clear();
        cx.notify();
        let (st, ws) = (self.store.clone(), self.state.workspace.clone());
        self.run(
            cx,
            async move {
                st.clear_recent_searches(&ws).await.ok();
            },
            |_, _, _| {},
        );
    }

    /// Reads the persisted recent searches; ones made before it arrives stay in front.
    fn load_recent_searches(&self, cx: &mut Context<Self>) {
        let (st, ws) = (self.store.clone(), self.state.workspace.clone());
        self.run(
            cx,
            async move {
                st.recent_searches(&ws, store::RECENT_SEARCH_CAP)
                    .await
                    .unwrap_or_default()
            },
            |s, stored, cx| {
                let mut list = std::mem::take(&mut s.recent_searches);
                for q in stored {
                    if !list.contains(&q) {
                        list.push(q);
                    }
                }
                list.truncate(store::RECENT_SEARCH_CAP);
                s.recent_searches = list;
                cx.notify();
            },
        );
    }

    /// Sets the provider's markup parser and display name for message rendering.
    pub fn set_content(&mut self, parser: Arc<dyn ContentParser>, provider_name: String) {
        self.content = parser;
        self.provider_name = provider_name;
    }

    pub fn open(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        self.opens += 1;
        self.open_with(c, Input::Open, cx);
    }

    /// `open` for a conversation that opens under a panel: nothing in it is
    /// read.
    pub(crate) fn open_covered(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        self.opens += 1;
        self.open_with(c, Input::OpenCovered, cx);
    }

    /// `open` for the conversation shown when Parla last quit: not the user's
    /// doing, so it does not keep a channel that turns out to be gone and does
    /// not fill an empty split pane.
    pub(crate) fn reopen(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        self.open_with(c, Input::Reopen, cx);
    }

    fn open_with(
        &mut self,
        c: ConversationId,
        input: fn(ConversationId) -> Input,
        cx: &mut Context<Self>,
    ) {
        if self.mark_opened(&c) {
            self.save_last_open(Some(c.clone()), cx);
        }
        self.persist_opened(&c, cx);
        self.apply(input(c), cx);
        self.touch_timeline(cx);
    }

    /// Opens `c` for loading and read state without changing the main window's
    /// selection (used by pop-out windows).
    pub fn open_unfocused(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        self.open_beside(c, Input::OpenUnfocused, cx);
    }

    /// `open_unfocused` for a pop-out restored at launch: not the user's doing,
    /// so it does not keep a channel that turns out to be gone.
    pub(crate) fn reopen_unfocused(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        self.open_beside(c, Input::ReopenUnfocused, cx);
    }

    /// The user opened a thread of `c` in its own window: a check whether
    /// `c` is gone leaves it, as that window closes with it.
    pub(crate) fn keep_conversation(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        self.apply(Input::Keep(c), cx);
    }

    fn open_beside(
        &mut self,
        c: ConversationId,
        input: fn(ConversationId) -> Input,
        cx: &mut Context<Self>,
    ) {
        self.persist_opened(&c, cx);
        self.apply(input(c), cx);
        self.touch_timeline(cx);
    }

    /// The panes of a split window changed (`Input::ShowInPanes`): the focus
    /// went into the one showing `entered`, which becomes the selected
    /// conversation, and the other panes show `beside`. Reads nothing.
    pub(crate) fn show_in_panes(
        &mut self,
        entered: Option<ConversationId>,
        beside: Vec<ConversationId>,
        cx: &mut Context<Self>,
    ) {
        if let Some(c) = &entered {
            if self.mark_opened(c) {
                self.save_last_open(Some(c.clone()), cx);
            }
            self.persist_opened(c, cx);
        }
        self.apply(Input::ShowInPanes { entered, beside }, cx);
        self.touch_timeline(cx);
    }

    /// `c` is shown next, not by the user's doing: a split pane that shows it
    /// already takes the focus and nothing in it is read by that.
    fn open_next(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        if !self.state.is_in_pane(&c) {
            return self.open(c, cx);
        }
        // Its pane is one of those until the window moves the focus there.
        let beside = self.state.in_panes().cloned().collect();
        self.opens += 1;
        self.show_in_panes(Some(c), beside, cx);
    }

    /// No pane shows the selected conversation any more, and the focused one
    /// is empty: nothing is selected.
    pub(crate) fn deselect(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.pinned_unread = None;
        self.sidebar_cache.borrow_mut().rows = None;
        self.touch_timeline(cx);
    }

    /// The pop-out of `c` closed: its messages are no longer kept beyond the
    /// recently opened conversations.
    pub fn close_unfocused(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        self.apply(Input::CloseUnfocused(c), cx);
    }

    /// Shows the profile of `user` in the right panel (the window opens it).
    pub fn show_profile(&mut self, user: UserId, cx: &mut Context<Self>) {
        self.apply(Input::OpenProfile(user), cx);
        cx.emit(SessionEvent::ShowProfile);
        cx.notify();
    }

    /// Shows the user group `id` in the right panel (the window opens it) and
    /// asks for its members.
    pub fn show_user_group(&mut self, id: Arc<str>, cx: &mut Context<Self>) {
        self.apply(Input::ShowUserGroup(id.clone()), cx);
        cx.emit(SessionEvent::ShowUserGroup(id));
        cx.notify();
    }

    /// Closes the member list of the group on show.
    pub fn hide_user_group(&mut self, cx: &mut Context<Self>) {
        self.apply(Input::HideUserGroup, cx);
    }

    /// Closes the profile panel's subject.
    pub fn hide_profile(&mut self, cx: &mut Context<Self>) {
        self.apply(Input::CloseProfile, cx);
    }

    /// A channel admin write (create, join, leave, archive, rename, topic,
    /// description, invite); the answer comes back as
    /// `SessionEvent::AdminFinished`.
    pub fn admin(&mut self, call: domain::AdminCall, cx: &mut Context<Self>) {
        self.apply(Input::Admin(call), cx);
    }

    /// Joins channel `c` once: a second ask while the first is on its way
    /// sends nothing.
    pub fn join(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        if !self.can_admin() || !self.joining.insert(c.clone()) {
            return;
        }
        cx.notify();
        self.admin(domain::AdminCall::Join(c), cx);
    }

    /// The join of `c` answered (either way).
    pub(crate) fn join_finished(&mut self, c: &ConversationId) {
        self.joining.remove(c);
    }

    /// Whether the provider can remove a person from a channel.
    pub fn can_remove_members(&self) -> bool {
        self.state.caps.remove_member
    }

    /// Whether the provider has channel admin (create, browse, join, ...).
    pub fn can_admin(&self) -> bool {
        self.state.caps.channel_admin
    }

    /// The provider's rule for a typed channel name, for the dialogs.
    pub fn name_check(&self) -> components::NameCheck {
        let p = self.provider.clone();
        std::rc::Rc::new(move |typed: &str| p.check_channel_name(typed))
    }

    /// One page of the channel browser (the archived channels when
    /// `archived`, else the active ones); `then` gets the answer (or why not,
    /// in the active language). Aborting the returned handle drops the
    /// request (a newer query replaced it); `then` is not called then.
    pub fn browse_channels(
        &self,
        query: String,
        cursor: Option<std::sync::Arc<str>>,
        archived: bool,
        cx: &mut Context<Self>,
        then: impl FnOnce(
            &mut Self,
            Result<domain::Page<domain::Conversation>, String>,
            &mut Context<Self>,
        ) + 'static,
    ) -> futures::future::AbortHandle {
        let p = self.provider.clone();
        let (fut, abort) = futures::future::abortable(async move {
            p.browse_channels(&query, cursor, BROWSE_PAGE, archived)
                .await
        });
        self.run(cx, fut, move |s, r, cx| {
            let Ok(r) = r else { return };
            let r = r.map_err(|e| {
                i18n::gpui::localizer(cx)
                    .text(&crate::error_text::provider_error(&e))
                    .into_owned()
            });
            then(s, r, cx);
        });
        abort
    }

    /// The people the provider finds for `query`, the user and deleted
    /// accounts left out; `then` gets them, or `None` when the search failed.
    /// `None` when the provider cannot be asked. Aborting works as in
    /// [`Self::browse_channels`].
    pub fn find_people(
        &self,
        query: String,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Option<Vec<Member>>, &mut Context<Self>) + 'static,
    ) -> Option<futures::future::AbortHandle> {
        if !self.provider.capabilities().search
            || self.state.connection == domain::Connection::Offline
        {
            return None;
        }
        let p = self.provider.clone();
        let (fut, abort) =
            futures::future::abortable(async move { p.search_people(&query, FOUND_PEOPLE).await });
        self.run(cx, fut, move |s, r, cx| {
            let Ok(r) = r else { return };
            let found = r.ok().map(|found| {
                found
                    .iter()
                    .filter(|m| Some(&m.id) != s.state.self_user.as_ref())
                    .filter_map(|m| domain::found_person(&s.state, m))
                    .collect()
            });
            then(s, found, cx);
        });
        Some(abort)
    }

    /// Everyone in a channel, from the provider (all pages), for the invite
    /// picker; `then` gets them or why not.
    pub fn conversation_members(
        &self,
        c: ConversationId,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<Vec<UserId>, String>, &mut Context<Self>) + 'static,
    ) {
        let p = self.provider.clone();
        self.run(
            cx,
            async move { p.conversation_members(&c).await },
            move |s, r, cx| {
                let r = r.map_err(|e| {
                    i18n::gpui::localizer(cx)
                        .text(&crate::error_text::provider_error(&e))
                        .into_owned()
                });
                then(s, r, cx);
            },
        );
    }

    /// The sidebar row after `c` (or before it, at the end): where the
    /// person goes when the open conversation goes away.
    fn neighbour_of(
        &self,
        c: &ConversationId,
        skip: &[ConversationId],
        cx: &App,
    ) -> Option<ConversationId> {
        self.ensure_rows(cx);
        let cache = self.sidebar_cache.borrow();
        let ids: &[ConversationId] = match &cache.rows {
            Some((_, _, ids)) => ids,
            None => &[],
        };
        let at = ids.iter().position(|i| i == c).unwrap_or(ids.len());
        ids[at.min(ids.len())..]
            .iter()
            .chain(ids[..at.min(ids.len())].iter().rev())
            .find(|i| *i != c && !skip.contains(i))
            .cloned()
    }

    /// Opens the direct message with `user`, when there is one.
    pub fn open_direct_now(&mut self, user: UserId, cx: &mut Context<Self>) {
        let dm = self
            .state
            .conversations
            .values()
            .find(|c| c.kind == domain::ConversationKind::Direct && c.peer.as_ref() == Some(&user))
            .map(|c| c.id.clone());
        match dm {
            Some(id) => self.open(id, cx),
            // None yet: the provider opens it; the answer navigates (`feed_back`).
            None => self.apply(Input::OpenDirect(user), cx),
        }
    }

    /// Opens the group conversation with `users` (the other people): goes to
    /// the held one with exactly these people, else the provider opens it and
    /// the answer navigates (`feed_back`). One person is a direct message.
    pub fn open_group_now(&mut self, users: Vec<UserId>, cx: &mut Context<Self>) {
        match self.state.group_direct_with(&users).map(|c| c.id.clone()) {
            Some(id) => {
                self.apply(Input::OpenGroup(users), cx);
                self.open(id.clone(), cx);
                // No provider answer is awaited: tell the window now.
                cx.emit(SessionEvent::GroupOpened(id));
            }
            None => self.apply(Input::OpenGroup(users), cx),
        }
    }

    /// Closes a direct or group conversation: hidden at once, shown again by
    /// a new message; the provider is told. When it is the shown one, the
    /// next sidebar row opens (`apply`).
    pub fn close_conversation_now(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        self.apply(Input::CloseConversation(c), cx);
    }

    /// `/msg`: goes to the conversation (the provider opens a direct message
    /// first when it is not known) and sends `text` there.
    fn message_to(
        &mut self,
        to: domain::MessageTarget,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) {
        match to {
            domain::MessageTarget::Conversation(c) => {
                self.open(c.clone(), cx);
                if let Some(text) = text {
                    self.send(c, text, cx);
                }
            }
            domain::MessageTarget::Direct(user) => {
                if let Some(text) = text {
                    self.pending_msg.insert(user.clone(), text);
                }
                self.open_direct_now(user, cx);
            }
        }
    }

    /// Shows the conversation of `id` and brings the message into view,
    /// without loading the conversation's newest page first (that would
    /// race the detached window the jump opens).
    pub fn open_at(&mut self, id: MessageId, cx: &mut Context<Self>) {
        self.opens += 1;
        if self.mark_opened(&id.conversation) {
            self.save_last_open(Some(id.conversation.clone()), cx);
            self.persist_opened(&id.conversation, cx);
        }
        self.apply(Input::OpenAt(id), cx);
        self.touch_timeline(cx);
    }

    /// Makes `c` the shown conversation (with its unread marker) and returns
    /// whether the selection moved.
    fn mark_opened(&mut self, c: &ConversationId) -> bool {
        let prev = domain::sidebar::Selection {
            selected: self.selected.clone(),
            pinned: self.pinned_unread.clone(),
        };
        let next = domain::sidebar::select(&prev, c, &self.state);
        if next == prev {
            return false;
        }
        self.pinned_unread = next.pinned;
        self.selected = next.selected;
        self.sidebar_cache.borrow_mut().rows = None;
        true
    }

    /// Records that `c` was opened: retention keeps what was opened lately (the
    /// reducer does not emit this).
    fn persist_opened(&mut self, c: &ConversationId, cx: &mut Context<Self>) {
        let at_ms = components::now(cx).as_millisecond();
        self.run_effect(
            Effect::Persist(domain::PersistOp::Opened {
                conversation: c.clone(),
                at_ms,
            }),
            cx,
        );
    }

    /// Opens a message that may be far from the live end (search, pins,
    /// saved items, notification clicks).
    pub fn jump_to(&mut self, id: MessageId, cx: &mut Context<Self>) {
        self.apply(Input::JumpTo(id), cx);
        self.touch_timeline(cx);
    }

    /// Leaves a detached window for the newest messages.
    pub fn jump_to_latest(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        self.apply(Input::JumpToLatest(c), cx);
        self.touch_timeline(cx);
    }

    /// Opens the first message at or after `at` (the start of a local day),
    /// fetching around it when the window does not hold it.
    pub fn jump_to_date(&mut self, c: ConversationId, at: MessageTs, cx: &mut Context<Self>) {
        self.apply(
            Input::JumpToDate {
                conversation: c,
                at,
            },
            cx,
        );
        self.touch_timeline(cx);
    }

    pub fn send(&mut self, c: ConversationId, text: String, cx: &mut Context<Self>) {
        let (now, now_ms) = now_pair(cx);
        let input = Input::Send {
            conversation: c,
            text: Arc::from(text),
            thread: None,
            id: new_client_id(cx),
            now,
            now_ms,
        };
        self.apply(input, cx);
    }

    /// The composer path for an MCP send: an optimistic row, the outbox and
    /// echo de-duplication, resolving when the send settles (`Ok` is the
    /// delivered message). With a `key` a replay of the same request joins or
    /// answers from the send already made, never sending twice. Offline, or
    /// once a failure put the send back in the outbox, the item stays queued
    /// and callers are told so.
    pub fn send_and_wait(
        &mut self,
        c: ConversationId,
        thread: Option<MessageTs>,
        broadcast: bool,
        text: String,
        keyed: Option<Keyed>,
        cx: &mut Context<Self>,
    ) -> Task<Answer> {
        let (tx, rx) = futures::channel::oneshot::channel();
        let online = self.state.connection == domain::Connection::Online;
        let text: Arc<str> = Arc::from(text);
        let request = Request {
            workspace: self.state.workspace.clone(),
            conversation: c.clone(),
            thread: thread.clone(),
            broadcast,
            text: text.clone(),
        };
        let owner = self.ledger_owner;
        let known_only = keyed.as_ref().is_some_and(|k| k.known_only);
        let key = keyed.map(|k| k.key);
        match key.as_ref().map(|k| self.send_ledger.lookup(k, &request)) {
            Some(Lookup::Answer(a)) => return Task::ready(a),
            Some(Lookup::Pending(id)) => {
                // Join a send that is on its way: in flight, or about to go
                // out and not tried before. Anything else is queued, and a
                // replay must not enqueue before the outbox has loaded.
                let state = self.state.outbox().iter().find(|i| i.id == id);
                let joinable = self.send_ledger.is_loaded(&request.workspace)
                    && state.is_some_and(|i| {
                        i.state == domain::OutboxState::Sending || (online && i.attempts == 0)
                    });
                if !joinable {
                    return Task::ready(Err(SendError::Queued { offline: !online }));
                }
                self.send_ledger.wait(owner, &id, tx);
            }
            None | Some(Lookup::New) => {
                // The caller was not asked because the key was known: a key
                // forgotten since must never enqueue an unconfirmed send.
                if known_only {
                    return Task::ready(Err(SendError::Forgotten));
                }
                let id = new_client_id(cx);
                self.send_ledger.begin(id.clone(), key, request);
                self.send_ledger.wait(owner, &id, tx);
                let (now, now_ms) = now_pair(cx);
                let input = match thread {
                    Some(ts) => Input::Reply {
                        root: MessageId {
                            conversation: c,
                            ts,
                        },
                        text,
                        broadcast,
                        id: id.clone(),
                        now,
                        now_ms,
                    },
                    None => Input::Send {
                        conversation: c,
                        text,
                        thread: None,
                        id: id.clone(),
                        now,
                        now_ms,
                    },
                };
                self.apply(input, cx);
                if !online {
                    self.send_ledger.queued(&id, true);
                }
            }
        }
        cx.background_spawn(async move { rx.await.unwrap_or(Err(SendError::Lost)) })
    }

    /// Whether the app's send ledger knows `key` (side-effect free).
    pub fn send_known(&self, key: &Key) -> bool {
        self.send_ledger.knows(key)
    }

    pub fn edit(&mut self, id: MessageId, text: String, cx: &mut Context<Self>) {
        self.apply(
            Input::Edit {
                id,
                text: Arc::from(text),
            },
            cx,
        );
    }

    /// Whether the service can forward a message to another conversation.
    pub fn can_forward(&self) -> bool {
        self.state.caps.forward
    }

    /// Forwards `id` to `to` with an optional note. The note is typed text:
    /// it is trimmed and encoded as wire markup like any sent message, so
    /// `<!channel>` or `<url|x>` stay literal.
    pub fn forward(
        &mut self,
        id: MessageId,
        to: ConversationId,
        note: String,
        cx: &mut Context<Self>,
    ) {
        let note = note.trim();
        let note = if note.is_empty() {
            String::new()
        } else {
            self.encoder.encode(&domain::ComposedText::plain(note))
        };
        self.apply(
            Input::Forward {
                message: id,
                to,
                note: Arc::from(note),
            },
            cx,
        );
    }

    pub fn delete(&mut self, id: MessageId, cx: &mut Context<Self>) {
        self.apply(Input::Delete(id), cx);
    }

    /// Deletes a file the user uploaded (the confirmation is the window's).
    pub fn delete_file(&mut self, file: FileId, cx: &mut Context<Self>) {
        self.apply(Input::DeleteFile(file), cx);
    }

    /// Adds or removes the current user's reaction (optimistic; the reducer rolls back on failure).
    pub fn react(&mut self, id: MessageId, emoji: EmojiRef, add: bool, cx: &mut Context<Self>) {
        if add {
            self.emoji_used(emoji.clone(), cx);
        }
        self.apply(Input::React { id, emoji, add }, cx);
    }

    /// Opens (and starts loading) the thread under `root`.
    pub fn open_thread(&mut self, root: MessageId, cx: &mut Context<Self>) {
        self.apply(Input::OpenThread(root), cx);
    }

    pub fn close_thread(&mut self, root: MessageId, cx: &mut Context<Self>) {
        self.apply(Input::CloseThread(root.clone()), cx);
        // The error goes with the thread entry, not with one of its viewers.
        if !self.state.threads.contains_key(&root) {
            self.replies_failed.remove(&root);
        }
    }

    /// Marks the thread under `root` read up to `ts` (the notification's
    /// "Mark as read" on a thread message).
    pub fn mark_thread_read(&mut self, root: MessageId, ts: MessageTs, cx: &mut Context<Self>) {
        self.run_effect(Effect::MarkThreadRead { root, ts }, cx);
    }

    /// Replies in the thread under `root`; `broadcast` also posts it to the conversation.
    pub fn reply(
        &mut self,
        root: MessageId,
        text: String,
        broadcast: bool,
        cx: &mut Context<Self>,
    ) {
        let (now, now_ms) = now_pair(cx);
        let input = Input::Reply {
            root,
            text: Arc::from(text),
            broadcast,
            id: new_client_id(cx),
            now,
            now_ms,
        };
        self.apply(input, cx);
    }

    /// Fetches the page before the oldest loaded message, once at a time.
    pub fn load_older(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        self.apply(Input::LoadOlder { conversation: c }, cx);
    }

    /// Runs `Effect::FetchOlder`: the page before `oldest` from the store,
    /// else the provider.
    fn fetch_older(&mut self, c: ConversationId, oldest: MessageTs, cx: &mut Context<Self>) {
        let (st, ws) = (self.store.clone(), self.state.workspace.clone());
        let conv = c.clone();
        let lost_c = c.clone();
        self.run_or(
            cx,
            {
                let oldest = oldest.clone();
                async move {
                    ::effects::older(st.as_ref(), &ws, &conv, &oldest, HISTORY_PAGE as usize).await
                }
            },
            move |s, older, cx| match older {
                ::effects::Older::Store(messages) => {
                    s.apply(
                        Input::OlderLoaded {
                            conversation: c,
                            before: oldest,
                            page: HistoryPage {
                                messages,
                                has_more: true,
                                thread_read: None,
                            },
                        },
                        cx,
                    );
                }
                ::effects::Older::Remote {
                    after: None,
                    before,
                } => s.fetch_history(c, Some(before), cx),
                ::effects::Older::Remote { after, before } => {
                    s.apply(
                        Input::OlderFailed {
                            conversation: c.clone(),
                        },
                        cx,
                    );
                    s.run_effect(
                        Effect::FetchBetween {
                            conversation: c,
                            after,
                            before,
                        },
                        cx,
                    );
                }
            },
            move |s, cx| {
                s.apply(
                    Input::OlderFailed {
                        conversation: lost_c,
                    },
                    cx,
                );
            },
        );
    }

    fn fetch_history(
        &mut self,
        c: ConversationId,
        before: Option<MessageTs>,
        cx: &mut Context<Self>,
    ) {
        let p = self.provider.clone();
        let conv = c.clone();
        let first_page = before.is_none();
        let asked_below = before.clone();
        if first_page {
            // One first page at a time; asking again shows the loading state.
            if !self.state.begin_history(&c) {
                return;
            }
            self.touch_timeline(cx);
            // A conversation with no rows in memory (let go, or not opened
            // yet) shows what the store kept while the server answers.
            self.seed_from_store(c.clone(), cx);
        } else {
            // An older fetch (load more's, or the reducer asking again for a
            // page that did not join) holds load more until it answers.
            self.state.begin_older(&c);
        }
        self.run(
            cx,
            async move { effects::history(&*p, &conv, before, HISTORY_PAGE).await },
            move |s, r, cx| match r {
                Ok(page) => {
                    s.bump_timeline();
                    // A page below a row is an older one, never the newest.
                    let input = match asked_below {
                        Some(before) => Input::OlderLoaded {
                            conversation: c,
                            before,
                            page,
                        },
                        None => Input::HistoryLoaded {
                            conversation: c,
                            page,
                        },
                    };
                    s.apply(input, cx)
                }
                // One scrubbed line (no ids, no content) says why; a failed
                // first page also shows the timeline's Retry state.
                Err(e) => {
                    crate::log::warn(&format!("history load failed: {}", e.kind()));
                    if first_page {
                        s.apply(Input::HistoryFailed(c), cx);
                        s.touch_timeline(cx);
                    } else {
                        s.apply(Input::OlderFailed { conversation: c }, cx);
                    }
                }
            },
        );
    }

    /// The first history page of `c` failed to load and has not been retried.
    pub fn history_failed(&self, c: &ConversationId) -> bool {
        self.state.history_failed(c)
    }

    /// Asks the provider for the first history page of `c` again.
    pub fn retry_history(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        self.apply(Input::RetryHistory { conversation: c }, cx);
    }

    /// The replies of the thread under `root` failed to load and have not been retried.
    pub fn replies_failed(&self, root: &MessageId) -> bool {
        self.replies_failed.contains(root)
    }

    /// Asks the provider for the replies of `root` again.
    pub fn retry_replies(&mut self, root: MessageId, cx: &mut Context<Self>) {
        if self.replies_failed.contains(&root) {
            let after = self
                .state
                .threads
                .get(&root)
                .and_then(|t| t.replies.newest_delivered_ts().cloned());
            self.run_effect(Effect::FetchReplies { root, after }, cx);
        }
    }

    pub(crate) fn apply(&mut self, input: Input, cx: &mut Context<Self>) {
        // Nothing is saved any more, so nothing says it is: here because every
        // surface that removes a save (timeline, Later) comes through.
        if let Input::SetSaved { id, saved: false } = &input {
            components::copy_feedback::clear(&components::copy_feedback::save_key(id), cx);
        }
        // The one member this input can change, for the People directory.
        self.member_touch = match &input {
            Input::Provider(ProviderEvent::MemberUpdated(m)) => Some(m.id.clone()),
            Input::Loaded(Ok(domain::Loaded::Profile(p))) => Some(p.user.clone()),
            Input::SetStatus(_) => self.state.self_user.clone(),
            _ => None,
        };
        // A reconnect after the first bootstrap catches up; the very first
        // connect is covered by the sync that follows bootstrap.
        if self.bootstrapped
            && matches!(
                input,
                Input::Provider(ProviderEvent::Connected { reconnect: true })
            )
        {
            self.sync(cx);
            // A reconnect is how a wake from sleep shows up: check the schedules.
            self.local_tick(cx);
        }
        match &input {
            Input::Provider(ProviderEvent::Connected { reconnect }) => {
                crate::log::info(&format!("realtime connected (reconnect: {reconnect})"));
                self.sync_sections(cx);
                // The merge needs the stored drafts: a connect that beats the
                // store load waits for it.
                if self.drafts_loaded {
                    self.sync_drafts(cx);
                } else {
                    self.drafts_sync_wanted = true;
                }
            }
            Input::Provider(ProviderEvent::DraftChanged { key, text, updated }) => {
                self.apply_remote_draft(key, text.as_deref(), *updated, cx);
            }
            Input::Provider(ProviderEvent::SectionChanged(change)) => {
                self.apply_remote_section_change(change, cx);
            }
            Input::Provider(ProviderEvent::Disconnected) => {
                crate::log::info("realtime disconnected");
                self.note_start_on_disconnect(cx);
            }
            // Left or archived: nothing staged for it can be sent any more.
            Input::Provider(ProviderEvent::ConversationMetaChanged(meta))
                if meta.is_archived == Some(true) || meta.is_member == Some(false) =>
            {
                self.prune_conversation(&meta.id, cx);
            }
            _ => {}
        }
        if let Input::Provider(ProviderEvent::MessagePosted(m)) = &input {
            self.live_post = Some(m.clone());
            if self.arrivals.len() == ARRIVALS_MAX {
                self.arrivals.pop_front();
            }
            self.arrivals.push_back(m.id.clone());
        }
        // The open conversation is left or archived (here or elsewhere): the
        // next sidebar row opens instead, or none.
        let closed = match &input {
            Input::Provider(ProviderEvent::ConversationMetaChanged(m))
                if m.is_archived == Some(true) || m.is_member == Some(false) =>
            {
                Some(m.id.clone())
            }
            Input::CallFinished {
                call:
                    domain::ProviderCall::Admin(
                        domain::AdminCall::Leave(c) | domain::AdminCall::Archive(c),
                    ),
                result: Ok(_),
            } => Some(c.clone()),
            Input::ConversationsGone(ids) => ids
                .iter()
                .find(|c| self.selected.as_ref() == Some(c))
                .cloned(),
            // Closed here: it leaves the sidebar, so the shown one moves on.
            Input::CloseConversation(c)
                if self.state.caps.close_direct
                    && self.state.conversations.get(c).is_some_and(|c| {
                        matches!(
                            c.kind,
                            domain::ConversationKind::Direct | domain::ConversationKind::Group
                        )
                    }) =>
            {
                Some(c.clone())
            }
            _ => None,
        };
        let gone = closed
            .clone()
            .filter(|c| self.selected.as_ref() == Some(c))
            .map(|c| {
                // Channels removed in the same batch are never the next one shown.
                let skip: &[ConversationId] = match &input {
                    Input::ConversationsGone(ids) => ids,
                    _ => &[],
                };
                // An empty split pane has the focus: it stays empty.
                let next = (!self.selected_beside)
                    .then(|| self.neighbour_of(&c, skip, cx))
                    .flatten();
                (c, next)
            });
        // One member's update patches the cached index; only a name or handle
        // change drops the rows (a profile or presence update costs nothing).
        if let Input::Provider(ProviderEvent::MemberUpdated(m)) = &input {
            self.patch_sidebar_member(m);
        }
        if matches!(input, Input::Provider(ProviderEvent::LiveCallRing { .. })) {
            self.sync_ring_setting(cx);
        }
        // One wall and one monotonic read per batch, no timer.
        if matches!(input, Input::Provider(_)) {
            let unix = components::now(cx).as_second();
            let fx = reduce(
                &mut self.state,
                Input::Clock {
                    unix,
                    mono: std::time::Instant::now(),
                },
            );
            for e in fx {
                self.run_effect(e, cx);
            }
        }
        match &input {
            Input::Send { id, .. } | Input::Reply { id, .. } => self.send_timing.enqueued(id),
            Input::Provider(ProviderEvent::MessagePosted(m)) => {
                if let Some(line) = m
                    .client_msg_id
                    .as_ref()
                    .and_then(|id| self.send_timing.echo(id))
                {
                    crate::log::info(&line);
                }
            }
            Input::SendFinished { id, result, .. } => {
                if let Some(line) = self.send_timing.finished(id, result) {
                    crate::log::info(&line);
                }
            }
            _ => {}
        }
        let settling = self.settling(&input);
        let confirmed_gone = match &input {
            Input::ConversationsGone(ids) => ids.clone(),
            _ => Vec::new(),
        };
        let effects = reduce(&mut self.state, input);
        if let Some(settling) = settling {
            self.settled(settling);
        }
        for e in effects {
            self.run_effect(e, cx);
        }
        self.member_patched = false;
        self.member_touch = None;
        self.live_post = None;
        // Channels the provider confirmed gone and the reducer dropped: what
        // was staged or drafted for them can never be sent.
        let dropped: Vec<ConversationId> = confirmed_gone
            .iter()
            .filter(|c| !self.state.conversations.contains_key(*c))
            .cloned()
            .collect();
        for c in &dropped {
            self.prune_conversation(c, cx);
            self.drafts.retain(|k, _| &k.conversation != c);
            self.catch_up_from.remove(c);
        }
        // What the panes of a split window still show of them goes too.
        let closed: Vec<ConversationId> = if confirmed_gone.is_empty() {
            closed.into_iter().collect()
        } else {
            dropped.clone()
        };
        if !dropped.is_empty() {
            let ws = self.state.workspace.clone();
            cx.defer(move |cx| crate::popout::close_gone(&ws, &dropped, cx));
        }
        self.sync_presence_watch(cx);
        if let Some((c, next)) = gone
            && self.selected.as_ref() == Some(&c)
            && (!confirmed_gone.contains(&c) || !self.state.conversations.contains_key(&c))
        {
            match next {
                Some(n) => self.open_next(n, cx),
                None => {
                    self.selected = None;
                    self.save_last_open(None, cx);
                    self.sidebar_cache.borrow_mut().rows = None;
                    self.touch_timeline(cx);
                }
            }
        }
        if !closed.is_empty() {
            cx.emit(SessionEvent::ConversationsClosed(closed));
        }
    }

    /// Fills the sidebar row cache when it is empty or its key is stale.
    fn ensure_rows(&self, cx: &App) {
        let settings = self.settings(cx);
        let l = i18n::Translate::localizer(cx);
        let mut cache = self.sidebar_cache.borrow_mut();
        // Compared in place: the key is cloned only when the rows rebuild.
        if let Some((k, _, _)) = &cache.rows
            && k.0 == settings.sidebar
            && k.1 == *l.locale()
        {
            return;
        }
        let key = (settings.sidebar.clone(), l.locale().clone());
        let index = Self::index_of(&mut cache, &self.state);
        let rows = components::build_rows_sections(
            &self.state,
            &index,
            self.selected.as_ref(),
            self.pinned_unread.as_ref(),
            &key.0,
            &self.draft_conversations(),
            l,
            self.dms_expanded,
            &self.collapsed,
        );
        let ids = rows
            .iter()
            .filter_map(|r| match r {
                SidebarRow::Conversation { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect();
        cache.rows = Some((key, rows, ids));
    }

    /// The people on screen: the peers of the direct-message rows shown, the
    /// open conversation's peer and the open profile (never ourselves).
    fn visible_people(&self, cx: &App) -> Vec<UserId> {
        self.ensure_rows(cx);
        let mut ids: Vec<&ConversationId> = Vec::new();
        let cache = self.sidebar_cache.borrow();
        if let Some((_, _, rows)) = &cache.rows {
            ids.extend(rows.iter());
        }
        ids.extend(self.selected.as_ref());
        let mut set = domain::direct_peers(&self.state, ids);
        drop(cache);
        set.extend(self.state.open_profile.clone());
        set.extend(self.directory_people.iter().cloned());
        set.retain(|u| self.state.self_user.as_ref() != Some(u));
        set.into_iter().collect()
    }

    /// Tells the provider who is on screen, once the set settles. No timer runs
    /// unless the set changed, and none while it stays the same.
    fn sync_presence_watch(&mut self, cx: &mut Context<Self>) {
        if !self.state.caps.presence_watch || !self.bootstrapped {
            return;
        }
        let want = self.visible_people(cx);
        if want == self.presence_desired {
            return;
        }
        self.presence_desired = want;
        if self.presence_timer {
            return;
        }
        self.presence_timer = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PRESENCE_DEBOUNCE).await;
            this.update(cx, |s, cx| {
                s.presence_timer = false;
                let users = s.presence_desired.clone();
                s.apply(Input::WatchPresence(users), cx);
            })
            .ok();
        })
        .detach();
    }

    /// The conversation the front window shows for this workspace, and
    /// whether a Parla window is in front. A main window on another
    /// workspace, Settings or the call window show none of ours, nor does a
    /// split pane without the focus or under its pane's panel. A thread that
    /// fills the focused pane shows its own replies, not those also sent to
    /// the channel.
    fn screen_focus(
        &self,
        c: &ConversationId,
        m: &Message,
        cx: &App,
    ) -> (Option<ConversationId>, bool) {
        let Some(active) = cx.active_window() else {
            return (None, false);
        };
        let in_thread = !m.broadcast
            && self.thread_on_screen.as_ref().is_some_and(|root| {
                root.conversation == *c && m.thread_root.as_ref() == Some(&root.ts)
            });
        let Some(w) = cx.try_global::<crate::workspaces::WorkspacesHandle>() else {
            if in_thread {
                return (Some(c.clone()), true);
            }
            let out = self.selected_beside || self.selected_covered;
            let shown = self.selected.clone().filter(|_| !out);
            return (shown, true);
        };
        let (w, id) = (w.0.read(cx), active.window_id());
        let ws = &self.state.workspace;
        let shown = if w.is_main_window(id) {
            w.shown_in(id) == Some(ws)
                && (in_thread
                    || (self.selected.as_ref() == Some(c)
                        && !self.selected_beside
                        && !self.selected_covered))
        } else {
            crate::popout::shows_conversation(id, ws, c, cx)
        };
        (shown.then(|| c.clone()), true)
    }

    /// Asks `domain::notify::decide` about a live post and shows the result.
    fn maybe_notify(&self, conversation: &ConversationId, message: &MessageId, cx: &mut App) {
        let Some(hub) = cx.try_global::<Notifications>().cloned() else {
            return;
        };
        let Some(m) = self.live_post.as_ref().filter(|m| m.id == *message) else {
            return;
        };
        let (Some(conv), Some(me)) = (
            self.state.conversations.get(conversation),
            self.state.self_user.as_ref(),
        ) else {
            return;
        };
        let settings = self.settings(cx).notifications.clone();
        // The app always installs the localizer; a bare test harness may not.
        let unknown = cx
            .try_global::<i18n::gpui::I18n>()
            .map(|_| domain::sidebar::unknown_name(&i18n::gpui::localizer(cx)))
            .unwrap_or_default();
        // Named like the timeline names people: never a raw id.
        let author = m
            .author
            .as_ref()
            .and_then(|u| self.state.members.get(u))
            .and_then(components::sidebar::best_name)
            .map_or_else(|| unknown.to_string(), |n| n.to_string());
        // Parsed only for a notification that shows its body.
        let readable = || domain::notify::readable_text(&self.content.parse(m), self, &unknown);
        let (focused, window_active) = self.screen_focus(conversation, m, cx);
        let now_ts = components::now(cx);
        let local = now_ts.to_zoned_datetime(jiff::tz::TimeZone::system());
        let ctx = NotifyContext {
            settings: &settings,
            self_user: me,
            now: local.time(),
            weekday: local.weekday(),
            now_unix: now_ts.as_second(),
            dnd: self.state.dnd.get(me),
            prefs: self.state.prefs_for(conversation),
            extras: self.state.local_notify_extras.get(conversation),
            thread_started_by_me: m
                .thread_root
                .as_ref()
                .is_some_and(|root| self.state.thread_started_by_self(conversation, root)),
            thread_followed: m.thread_root.as_ref().is_some_and(|root| {
                self.state.thread_followed(&domain::MessageId {
                    conversation: conversation.clone(),
                    ts: root.clone(),
                })
            }),
            focused: focused.as_ref(),
            window_active,
            user_groups: Some(&self.state.user_groups),
            provider_keywords: &self.state.provider_keywords,
            readable: Some(&readable),
        };
        if let Some(n) = decide(&ctx, &self.state.workspace, conv, m, &author) {
            hub.show(n, cx);
        }
    }

    /// Posts one native notification when this workspace's session expires.
    /// Event-driven, like `MaybeNotify`: no timers and no polling. The hub
    /// drops repeats of the same expiry until the workspace signs in again.
    fn notify_session_expired(&self, cx: &mut App) {
        let Some(hub) = cx.try_global::<Notifications>().cloned() else {
            return;
        };
        let notice = Notifications::expired_notice(&self.state.workspace, &self.state.name, cx);
        hub.session_expired(notice, cx);
    }

    /// After the conversation list changed: update the badge and dismiss
    /// notifications for conversations that are read now (here or elsewhere).
    fn sync_notifications(&self, cx: &mut App) {
        let Some(hub) = cx.try_global::<Notifications>().cloned() else {
            return;
        };
        let ws = &self.state.workspace;
        hub.dismiss_read(
            ws,
            |c| {
                // A reminder alert is no conversation: reading never clears it.
                !c.0.starts_with(crate::reminders::REMINDER_PREFIX)
                    && self
                        .state
                        .conversations
                        .get(c)
                        .is_none_or(|c| !c.unread && c.mentions == 0)
            },
            cx,
        );
        hub.set_mentions(ws, self.state.totals().mentions, cx);
    }

    /// After the user's pause started or ended: tell the badge, which shows
    /// the paused badge while every workspace is paused.
    pub(crate) fn sync_badge_pause(&self, cx: &mut App) {
        let Some(hub) = cx.try_global::<Notifications>().cloned() else {
            return;
        };
        let paused = self.notifications_paused(components::now_secs(cx));
        hub.set_paused(&self.state.workspace, paused, cx);
    }

    /// Runs one effect as the reducer's output would be. For tests of the
    /// effects the feature tasks have not wired into a reducer rule yet.
    #[doc(hidden)]
    pub fn run_effect_now(&mut self, e: Effect, cx: &mut Context<Self>) {
        self.run_effect(e, cx);
    }

    /// The latest answer fed back for an `Effect::Call` or `Effect::Load`.
    #[doc(hidden)]
    #[cfg(feature = "fixture")]
    pub fn last_feedback(&self) -> Option<&Input> {
        self.last_feedback.as_ref()
    }

    /// Queues one persist. They go through a single task, in emit order: as
    /// separate tasks two writes could reach the store's writer in either
    /// order (a delete before its insert, an older edit over a newer one).
    fn persist(&mut self, op: domain::PersistOp, cx: &mut Context<Self>) {
        if self.lean_closed {
            // The store is closed for lean mode: the wake rewrites memory.
            self.dirty_while_lean = true;
            return;
        }
        let ws = self.state.workspace.clone();
        if let Some(tx) = self.persist_queue(cx) {
            let _ = tx.unbounded_send(PersistItem::Op(ws, Box::new(op)));
        }
    }

    /// Queues a read of the latest stored message per conversation behind
    /// every persist queued so far (on the writer thread, see
    /// `Store::latest_all_ordered`). `None` answers when the queue is closed,
    /// the task is lost or the read fails.
    fn queue_latest(
        &mut self,
        cx: &mut Context<Self>,
    ) -> futures::channel::oneshot::Receiver<Option<HashMap<ConversationId, MessageTs>>> {
        let (tx, rx) = futures::channel::oneshot::channel();
        let ws = self.state.workspace.clone();
        if let Some(q) = self.persist_queue(cx) {
            // A send that fails drops `tx`: the receiver sees it closed.
            let _ = q.unbounded_send(PersistItem::Latest(ws, tx));
        }
        rx
    }

    /// The persist queue, starting its task when there is none.
    fn persist_queue(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<&futures::channel::mpsc::UnboundedSender<PersistItem>> {
        if self.persist_tx.is_none() {
            let (tx, rx) = futures::channel::mpsc::unbounded::<PersistItem>();
            let store = self.store.clone();
            // The semantic indexer hears about stored messages; while it is
            // off this costs one flag read per write.
            let wake = cx
                .try_global::<crate::semantic_index::SemanticWake>()
                .map(|w| w.0.clone());
            let work = async move {
                use futures::{FutureExt as _, StreamExt as _};
                let mut rx = rx.fuse();
                let mut inflight: futures::stream::FuturesUnordered<
                    futures::future::BoxFuture<'_, Result<(), (&'static str, store::StoreError)>>,
                > = futures::stream::FuturesUnordered::new();
                // The op kind and the store error only, never ids, names or text.
                let failed = |r: Result<(), (&'static str, store::StoreError)>| {
                    if let Err((kind, e)) = r {
                        crate::log::warn(&format!("store persist failed: {kind}: {e}"));
                    }
                };
                // `apply` queues the write when called, so calling it here in
                // receive order fixes the writer's order; the futures only
                // wait for the results, and the writer keeps batching.
                loop {
                    futures::select_biased! {
                        m = rx.select_next_some() => match m {
                            PersistItem::Op(ws, op) => {
                                let texts = matches!(
                                    *op,
                                    domain::PersistOp::Messages { .. }
                                        | domain::PersistOp::Page { .. }
                                        | domain::PersistOp::ReplaceMessage(_)
                                        | domain::PersistOp::EditMessage { .. }
                                );
                                // Off: one flag read, no clone.
                                let wake = wake
                                    .as_ref()
                                    .filter(|w| texts && w.is_on())
                                    .map(|w| (w.clone(), ws.clone()));
                                let kind = op.kind();
                                let applied = store.apply(&ws, *op);
                                inflight.push(
                                    async move {
                                        let r = applied.await;
                                        if let (Ok(()), Some((w, ws))) = (&r, wake) {
                                            w.messages(&ws);
                                        }
                                        r.map_err(|e| (kind, e))
                                    }
                                    .boxed(),
                                );
                            }
                            PersistItem::Latest(ws, answer) => {
                                // Queued now, so behind the writes before it.
                                let read = store.latest_all_ordered(&ws);
                                inflight.push(
                                    async move {
                                        let _ = answer.send(read.await.ok());
                                        Ok(())
                                    }
                                    .boxed(),
                                );
                            }
                        },
                        r = inflight.select_next_some() => failed(r),
                        complete => break,
                    }
                }
            };
            match crate::runtime::handle(cx) {
                Some(h) => {
                    h.spawn(work);
                }
                None => cx.spawn(async move |_, _| work.await).detach(),
            }
            self.persist_tx = Some(tx);
        }
        self.persist_tx.as_ref()
    }

    /// Asks the provider, one channel at a time, whether each cached channel
    /// the bootstrap did not list is really gone. A channel with an unsent
    /// message or a local schedule in the store is never reported (the outbox
    /// and schedules load after the bootstrap, so the store is the truth), and
    /// any error or unreadable store keeps the channel.
    /// A draft (the channel's or a thread's) or staged files: work a removal
    /// must not delete.
    fn holds_typed_work(&self, c: &ConversationId) -> bool {
        self.drafts.keys().any(|k| &k.conversation == c) || self.has_staged_for(c)
    }

    fn confirm_gone(&mut self, ids: Vec<ConversationId>, cx: &mut Context<Self>) {
        let (p, st, ws) = (
            self.provider.clone(),
            self.store_handle(),
            self.state.workspace.clone(),
        );
        let held: Vec<domain::Conversation> = ids
            .iter()
            .filter(|id| !self.holds_typed_work(id))
            .filter_map(|id| self.state.conversations.get(id).cloned())
            .collect();
        self.run(
            cx,
            async move {
                let mut gone = Vec::new();
                for c in held {
                    if matches!(p.conversation_gone(&c).await, Ok(true)) {
                        gone.push(c.id);
                    }
                }
                if gone.is_empty() {
                    return gone;
                }
                let (Ok(outbox), Ok(schedules), Ok(drafts)) = (
                    st.outbox(&ws).await,
                    st.local_schedules(&ws).await,
                    st.drafts(&ws).await,
                ) else {
                    return Vec::new();
                };
                gone.retain(|c| {
                    !outbox.iter().any(|o| &o.conversation == c)
                        && !schedules.iter().any(|l| &l.conversation == c)
                        && !drafts.iter().any(|(k, _, _)| &k.conversation == c)
                });
                gone
            },
            |s, mut gone, cx| {
                // Typed or staged while the provider answered.
                gone.retain(|c| {
                    !s.holds_typed_work(c)
                        && !crate::popout::holds_unsent_content(&s.state.workspace, c, cx)
                });
                if !gone.is_empty() {
                    s.apply(Input::ConversationsGone(gone), cx);
                }
            },
        );
    }

    fn run_effect(&mut self, e: Effect, cx: &mut Context<Self>) {
        match e {
            Effect::Call(call) => self.run_call(call, cx),
            Effect::Load(load) => self.run_load(load, cx),
            Effect::ConfirmGone(ids) => self.confirm_gone(ids, cx),
            Effect::Persist(op) => {
                self.persist(op, cx);
                self.check_store_usage(cx);
            }
            Effect::FetchHistory {
                conversation,
                before,
            } => self.fetch_history(conversation, before, cx),
            Effect::FetchOlder {
                conversation,
                before,
            } => self.fetch_older(conversation, before, cx),
            Effect::FetchAround { target } => {
                let p = self.provider.clone();
                let (st, ws) = (self.store.clone(), self.state.workspace.clone());
                let t = target.clone();
                self.run(
                    cx,
                    async move { effects::around(&*p, &*st, &ws, &t, HISTORY_PAGE).await },
                    move |s, r, cx| {
                        if let Ok(page) = r {
                            s.apply(Input::AroundLoaded { target, page }, cx)
                        }
                    },
                );
            }
            Effect::FetchNewer {
                conversation,
                after,
            } => {
                let p = self.provider.clone();
                let (st, ws) = (self.store.clone(), self.state.workspace.clone());
                let (c, a) = (conversation.clone(), after.clone());
                self.run(
                    cx,
                    async move { effects::newer(&*p, &*st, &ws, &c, &a, HISTORY_PAGE).await },
                    move |s, r, cx| match r {
                        Ok(Some(page)) => s.apply(
                            Input::NewerLoaded {
                                conversation,
                                after,
                                page,
                            },
                            cx,
                        ),
                        // What follows cannot be reached from here: back to
                        // the newest messages instead of a bottom that never
                        // loads, unless the window moved on meanwhile.
                        Ok(None) => {
                            s.apply(
                                Input::NewerFailed {
                                    conversation: conversation.clone(),
                                    after: after.clone(),
                                },
                                cx,
                            );
                            if effects::newer_stuck(&s.state, &conversation, &after) {
                                s.jump_to_latest(conversation, cx);
                            }
                        }
                        Err(_) => s.apply(
                            Input::NewerFailed {
                                conversation,
                                after,
                            },
                            cx,
                        ),
                    },
                );
            }
            Effect::Reload(conversation) => {
                // `fetch_history` paints from the store first; a pending first
                // page leaves the paint to this.
                self.seed_from_store(conversation.clone(), cx);
                self.fetch_history(conversation, None, cx);
            }
            Effect::FetchBetween {
                conversation,
                after,
                before,
            } => {
                let p = self.provider.clone();
                let (c, a, b) = (conversation.clone(), after.clone(), before.clone());
                self.run(
                    cx,
                    async move { effects::between(&*p, &c, a, b).await },
                    move |s, r, cx| {
                        if let Ok(page) = r {
                            s.apply(
                                Input::GapPageLoaded {
                                    conversation,
                                    after,
                                    before,
                                    page,
                                },
                                cx,
                            )
                        }
                    },
                );
            }
            Effect::MarkRead { conversation, ts } => {
                if let Some(ts) = self.mark_read_inflight.request(conversation.clone(), ts) {
                    self.send_mark_read(conversation, ts, cx);
                }
            }
            Effect::CallSend {
                conversation,
                text,
                id,
            } => {
                let p = self.provider.clone();
                let (c, i) = (conversation.clone(), id.clone());
                self.send_timing.started(&id);
                let (lost_c, lost_id) = (conversation.clone(), id.clone());
                self.run_or(
                    cx,
                    async move { effects::send(&*p, &c, &text, i).await },
                    move |s, r, cx| {
                        s.apply(
                            Input::SendFinished {
                                conversation,
                                id,
                                result: r,
                            },
                            cx,
                        )
                    },
                    move |s, cx| s.send_lost(lost_c, lost_id, cx),
                );
            }
            Effect::CallReply {
                root,
                text,
                broadcast,
                id,
            } => {
                let p = self.provider.clone();
                let (r, i) = (root.clone(), id.clone());
                self.send_timing.started(&id);
                let (lost_c, lost_id) = (root.conversation.clone(), id.clone());
                self.run_or(
                    cx,
                    async move { effects::reply(&*p, &r, &text, broadcast, i).await },
                    move |s, r, cx| {
                        s.apply(
                            Input::SendFinished {
                                conversation: root.conversation,
                                id,
                                result: r,
                            },
                            cx,
                        )
                    },
                    move |s, cx| s.send_lost(lost_c, lost_id, cx),
                );
            }
            Effect::FetchReplies { root, after } => {
                // One fetch per thread at a time; a new one clears the error.
                if !self.replies_pending.insert(root.clone()) {
                    return;
                }
                self.replies_failed.remove(&root);
                self.touch_timeline(cx);
                let p = self.provider.clone();
                let r = root.clone();
                self.run(
                    cx,
                    async move { effects::replies(&*p, &r, after, HISTORY_PAGE).await },
                    move |s, r, cx| match r {
                        Ok(page) => {
                            s.replies_pending.remove(&root);
                            s.replies_failed.remove(&root);
                            s.apply(Input::RepliesLoaded { root, page }, cx)
                        }
                        Err(e) => {
                            crate::log::warn(&format!("thread replies load failed: {}", e.kind()));
                            s.replies_pending.remove(&root);
                            // A thread closed meanwhile has no pane to show it.
                            if s.state.threads.contains_key(&root) {
                                s.replies_failed.insert(root);
                            }
                            s.touch_timeline(cx);
                        }
                    },
                );
            }
            Effect::CallReact { id, emoji, add } => {
                let p = self.provider.clone();
                let (i, e) = (id.clone(), emoji.clone());
                self.run(
                    cx,
                    async move { effects::react(&*p, &i, &e, add).await },
                    move |s, r, cx| {
                        s.apply(
                            Input::ReactFinished {
                                id,
                                emoji,
                                add,
                                result: r,
                            },
                            cx,
                        )
                    },
                );
            }
            Effect::MarkThreadRead { root, ts } => {
                if let Some(hub) = cx.try_global::<Notifications>().cloned() {
                    hub.dismiss_thread(&self.state.workspace, &root, cx);
                }
                let p = self.provider.clone();
                self.run(
                    cx,
                    async move { effects::mark_thread_read(&*p, &root, &ts).await },
                    |_, r, _| {
                        if let Err(e) = r {
                            crate::log::warn(&format!("mark thread read failed: {}", e.kind()));
                        }
                    },
                );
            }
            Effect::FetchCustomEmoji => self.load_custom_emoji(cx),
            Effect::FetchAppCommands => {
                let p = self.provider.clone();
                self.run(
                    cx,
                    async move { effects::app_commands(&*p).await },
                    |s, r, cx| {
                        if let Ok(all) = r {
                            s.apply(Input::AppCommandsLoaded(all), cx)
                        }
                    },
                );
            }
            Effect::FetchUserGroups => {
                let p = self.provider.clone();
                self.run(
                    cx,
                    async move { effects::user_groups(&*p).await },
                    |s, r, cx| match r {
                        Ok(all) => s.apply(Input::UserGroupsLoaded(all), cx),
                        Err(e) => {
                            crate::log::warn(&format!("user groups load failed: {}", e.kind()));
                            s.apply(Input::UserGroupsFailed, cx);
                        }
                    },
                );
            }
            Effect::FetchUserGroupMembers(id) => {
                let p = self.provider.clone();
                let key = id.clone();
                self.run(
                    cx,
                    async move { effects::user_group_members(&*p, &key).await },
                    move |s, r, cx| match r {
                        Ok(members) => s.apply(Input::UserGroupMembersLoaded { id, members }, cx),
                        Err(e) => {
                            crate::log::warn(&format!(
                                "user group members load failed: {}",
                                e.kind()
                            ));
                            s.apply(Input::UserGroupMembersFailed(id), cx)
                        }
                    },
                );
            }
            Effect::Outbox(op) => {
                // One ordered writer: a Put(Sending) and the Remove after it
                // must reach the store in that order.
                let ws = self.state.workspace.clone();
                self.queue_write(StoreWrite::Outbox { ws, op }, cx);
            }
            Effect::CallEdit { id, text } => {
                let p = self.provider.clone();
                self.run(
                    cx,
                    async move { effects::edit(&*p, &id, &text).await },
                    |s, r, cx| {
                        if let Err(e) = r {
                            crate::log::warn(&format!("message edit failed: {}", e.kind()));
                            // Nothing was changed locally: the message stays as it was.
                            s.call_notice(
                                i18n::LocalizedText::new("parla", "message-edit-failed"),
                                cx,
                            );
                        }
                    },
                );
            }
            Effect::CallDelete { id } => {
                let p = self.provider.clone();
                self.run(
                    cx,
                    async move { effects::delete(&*p, &id).await },
                    |s, r, cx| {
                        if let Err(e) = r {
                            crate::log::warn(&format!("message delete failed: {}", e.kind()));
                            s.call_notice(
                                i18n::LocalizedText::new("parla", "message-delete-failed"),
                                cx,
                            );
                        }
                    },
                );
            }
            Effect::CallDeleteFile { file } => {
                let p = self.provider.clone();
                self.run(
                    cx,
                    async move { effects::delete_file(&*p, &file).await.map(|()| file) },
                    |s, r, cx| match r {
                        // The file shows as deleted the way a live deletion does.
                        Ok(file) => s.apply(Input::Provider(ProviderEvent::FileDeleted(file)), cx),
                        Err(e) => {
                            crate::log::warn(&format!("file delete failed: {}", e.kind()));
                            // Nothing was changed locally: the file stays as it was.
                            s.call_notice(
                                i18n::LocalizedText::new("parla", "file-delete-failed"),
                                cx,
                            );
                        }
                    },
                );
            }
            Effect::MaybeNotify {
                conversation,
                message,
            } => self.maybe_notify(&conversation, &message, cx),
            Effect::NotifyHeld(m) => {
                let (conversation, message) = (m.id.conversation.clone(), m.id.clone());
                self.live_post = Some(*m);
                self.maybe_notify(&conversation, &message, cx);
                self.live_post = None;
            }
            Effect::SendLocal(l) => self.send_local(l, cx),
            Effect::AskLate(ids) => self.ask_late(ids, cx),
            Effect::WakeAt(at) => self.wake_at(at, cx),
            Effect::RetryOutbox { after_secs } => {
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(u64::from(after_secs)))
                        .await;
                    this.update(cx, |s, cx| s.apply(Input::OutboxRetry, cx))
                        .ok();
                })
                .detach();
            }
            Effect::ReminderDue(r) => self.alert_reminder(&r, cx),
            Effect::OpenLiveCall { conversation } => {
                self.open_live_call(&conversation, cx);
            }
            Effect::StartLiveCall { conversation } => {
                self.start_live_call(&conversation, cx);
            }
            Effect::StartRing(r) => self.start_ring(r, cx),
            Effect::SendTyping {
                conversation,
                thread,
            } => self.provider.typing(&conversation, thread.as_ref()),
            Effect::TypingWakeAt(at) => self.typing_wake_at(at, cx),
            Effect::StopRing {
                conversation,
                reason,
            } => self.stop_ring(&conversation, reason, cx),
            Effect::Changed(c) => {
                self.invalidate_sidebar(&c);
                // What a timeline reads: members, connection and session
                // state, thread rows, emoji, the jump target, live calls and
                // the conversations' names. Typing, presence, profiles, do
                // not disturb, notify prefs, pins, bookmarks, saved items,
                // the thread inbox, schedules, reminders, rings and lean
                // mode are not read by it, and a window change is covered
                // by the window's own revision.
                match &c {
                    Changed::Members
                    | Changed::Connection
                    | Changed::Session
                    | Changed::Thread(_)
                    | Changed::Emoji
                    | Changed::Jump(_)
                    | Changed::LiveCalls => self.timeline_rev += 1,
                    Changed::Conversations => {
                        let digest = conversations_digest(&self.state);
                        if digest != self.conversations_digest {
                            self.conversations_digest = digest;
                            self.timeline_rev += 1;
                        }
                    }
                    _ => {}
                }
                if matches!(c, Changed::Members | Changed::Session) {
                    self.log_member_change(c == Changed::Members);
                }
                if matches!(c, Changed::Conversations | Changed::Dnd | Changed::Session) {
                    crate::tray::Tray::request(cx);
                }
                if c == Changed::Session && self.state.session == Session::Expired {
                    self.notify_session_expired(cx);
                }
                if c == Changed::Session {
                    self.arm_expiry_warning(cx);
                }
                if c == Changed::Conversations {
                    self.sync_notifications(cx);
                }
                if c == Changed::LiveCalls {
                    self.sync_call(cx);
                }
                if c == Changed::NotifyPrefs {
                    self.arm_mute_wake(cx);
                }
                if c == Changed::Dnd {
                    self.arm_pause_wake(cx);
                    self.sync_badge_pause(cx);
                    if !self.state.caps.reminders {
                        self.arm_reminder_wake(cx);
                    }
                }
                if c == Changed::Reminders && !self.state.caps.reminders {
                    self.arm_reminder_wake(cx);
                }
                if c == Changed::Reminders && self.state.caps.reminders {
                    self.fill_reminder_links(cx);
                }
                cx.emit(SessionEvent::from(c));
                cx.notify();
            }
        }
    }

    /// The task of a send panicked or was cancelled: settle it as a network
    /// failure so the outbox frees its slot and sends the item again, instead
    /// of holding every later send behind an answer that never comes. After
    /// `MAX_LOST` losses the item fails (Retry) instead of looping.
    fn send_lost(&mut self, conversation: ConversationId, id: ClientMsgId, cx: &mut Context<Self>) {
        let result = Err(self.lost_sends.lost(&id));
        self.apply(
            Input::SendFinished {
                conversation,
                id,
                result,
            },
            cx,
        );
    }

    /// Sends one read-marker request; when it ends, sends the request that
    /// queued behind it, if any, else frees the conversation.
    fn send_mark_read(
        &mut self,
        conversation: ConversationId,
        ts: domain::MessageTs,
        cx: &mut Context<Self>,
    ) {
        let p = self.provider.clone();
        let c = conversation.clone();
        // Sends the mark queued meanwhile, or tells the reducer how the last
        // one went: a failed mark lets the next counts snapshot win.
        let next = move |s: &mut Self, ok: bool, cx: &mut Context<Self>| match s
            .mark_read_inflight
            .settle(&conversation)
        {
            Some(ts) => s.send_mark_read(conversation, ts, cx),
            None => s.apply(Input::MarkReadSettled { conversation, ok }, cx),
        };
        let next = std::rc::Rc::new(std::cell::RefCell::new(Some(next)));
        let lost = next.clone();
        self.run_or(
            cx,
            async move { p.mark_read(&c, &ts).await },
            move |s, r, cx| {
                if let Err(e) = &r {
                    crate::log::warn(&format!("mark read failed: {}", e.kind()));
                }
                if let Some(f) = next.borrow_mut().take() {
                    f(s, r.is_ok(), cx);
                }
            },
            move |s, cx| {
                if let Some(f) = lost.borrow_mut().take() {
                    f(s, false, cx);
                }
            },
        );
    }

    /// Runs `fut` on the Tokio runtime (or GPUI's executor when none is
    /// registered, as in tests) and hands the result back on the main thread.
    pub(crate) fn run<T, F>(
        &self,
        cx: &mut Context<Self>,
        fut: F,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = T> + Send + 'static,
    {
        self.run_or(cx, fut, then, |_, _| {});
    }

    /// Like [`run`](Self::run), and `lost` runs instead of `then` when the
    /// task panicked or was cancelled, so in-flight bookkeeping can be cleared.
    pub(crate) fn run_or<T, F>(
        &self,
        cx: &mut Context<Self>,
        fut: F,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        lost: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = T> + Send + 'static,
    {
        let handle = crate::runtime::handle(cx);
        cx.spawn(async move |this, cx| {
            let out = match handle {
                Some(h) => h.spawn(fut).await.ok(),
                None => Some(fut.await),
            };
            match out {
                Some(out) => {
                    this.update(cx, |s, cx| then(s, out, cx)).ok();
                }
                None => {
                    crate::log::warn("background task lost");
                    this.update(cx, |s, cx| lost(s, cx)).ok();
                }
            }
        })
        .detach();
    }

    /// The store this session reads and writes.
    pub(crate) fn store_handle(&self) -> Arc<dyn Store> {
        self.store.clone()
    }

    /// A conversation's display name, as the sidebar shows it.
    pub(crate) fn label_of(&self, c: &ConversationId, cx: &App) -> String {
        let Some(conv) = self.state.conversations.get(c) else {
            return c.0.to_string();
        };
        let index = self
            .sidebar_cache
            .borrow_mut()
            .index
            .get_or_insert_with(|| Arc::new(MemberIndex::build(&self.state)))
            .clone();
        components::sidebar::conversation_label(
            &self.state,
            &index,
            conv,
            i18n::Translate::localizer(cx),
        )
        .to_string()
    }

    /// Whether the "session ends soon" banner shows now: the session is valid and the
    /// provider's reported end is within `SESSION_EXPIRY_LEAD_SECS`.
    pub fn session_expiring_soon(&self, cx: &App) -> bool {
        self.state.session_expiring_soon(components::now_secs(cx))
    }

    /// Whether the one "session ends soon" timer is pending.
    pub fn expiry_wake_pending(&self) -> bool {
        self.expiry_wake.is_some()
    }

    /// Schedules the one wake-up at the instant the warning starts (no polling, no countdown).
    fn arm_expiry_warning(&mut self, cx: &mut Context<Self>) {
        self.expiry_wake = None;
        let Some(at) = self.state.session_warning_at() else {
            return;
        };
        let wait = at - components::now_secs(cx);
        if wait <= 0 {
            return;
        }
        let wait = std::time::Duration::from_secs(wait as u64);
        self.expiry_wake = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |s, cx| {
                s.expiry_wake = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Source-trait methods only get `&mut App`; hop back into the entity.
    /// Arms the one typing expiry timer for `at`, replacing any earlier one;
    /// `None` cancels it. No tick: it fires once, at the earliest expiry.
    fn typing_wake_at(&mut self, at: Option<std::time::Instant>, cx: &mut Context<Self>) {
        self.typing_wake = None;
        let Some(at) = at else { return };
        let wait = at.saturating_duration_since(std::time::Instant::now());
        self.typing_wake = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |s, cx| {
                s.typing_wake = None;
                s.apply(
                    Input::TypingExpired {
                        now: std::time::Instant::now(),
                    },
                    cx,
                );
            })
            .ok();
        }));
    }

    /// Tells the window a viewer is showing the current file of `gallery`.
    fn file_opened(&self, gallery: &components::media_viewer::Gallery, code: bool, cx: &mut App) {
        if gallery.current().is_none() {
            return;
        }
        let opened = OpenedFile {
            gallery: gallery.clone(),
            code,
        };
        self.defer_to(cx, move |_, cx| cx.emit(SessionEvent::FileOpened(opened)));
    }

    pub(crate) fn defer_to(
        &self,
        cx: &mut App,
        f: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let this = self.this.clone();
        cx.defer(move |cx| {
            this.update(cx, f).ok();
        });
    }
}

/// The local timestamp of an optimistic row and the same instant in Unix
/// milliseconds (the outbox order and reload rows use the latter).
fn now_pair(cx: &gpui::App) -> (MessageTs, i64) {
    let us = components::now(cx).as_microsecond();
    let ts = MessageTs(Arc::from(format!(
        "{}.{:06}",
        us.div_euclid(1_000_000),
        us.rem_euclid(1_000_000)
    )));
    (ts, us.div_euclid(1000))
}

/// What an input changes about the MCP sends of the ledger, read before the
/// reducer runs (it drops what the outbox settles).
enum Settling {
    /// A post arrived: the sends it took out of the outbox (by client id or
    /// the reducer's own echo matching) were delivered.
    Posted(Vec<ClientMsgId>, Message),
    Finished(ClientMsgId, Result<Message, ProviderError>),
    Discarded(ClientMsgId, bool),
    /// Offline: these never started and stay queued.
    Unstarted(Vec<ClientMsgId>),
    Retried(ClientMsgId),
}

impl WorkspaceSession {
    fn settling(&self, input: &Input) -> Option<Settling> {
        let outbox = self.state.outbox();
        let item = |id: &ClientMsgId| outbox.iter().find(|i| &i.id == id);
        // Retry and Discard act on any send of the ledger, failed ones too
        // (the ledger ignores ids it does not know).
        match input {
            Input::Retry(id) => return Some(Settling::Retried(id.clone())),
            Input::Discard(id) => {
                let maybe_sent = item(id).is_some_and(|i| {
                    i.state == domain::OutboxState::Sending
                        || i.attempts > 0
                        || self.state.outbox_inflight().contains(id)
                });
                return Some(Settling::Discarded(id.clone(), maybe_sent));
            }
            _ => {}
        }
        // Every input passes here: leave the ledger alone for the others.
        if !matches!(
            input,
            Input::SendFinished { .. }
                | Input::Provider(ProviderEvent::MessagePosted(_) | ProviderEvent::Disconnected)
        ) {
            return None;
        }
        let ws = &self.state.workspace;
        // A failed send can still turn out delivered (its echo arrives).
        let pending = if matches!(input, Input::Provider(ProviderEvent::MessagePosted(_))) {
            self.send_ledger.unsettled(ws)
        } else {
            self.send_ledger.pending(ws)
        };
        if pending.is_empty() {
            return None;
        }
        match input {
            Input::Provider(ProviderEvent::MessagePosted(m)) => {
                let ids = pending.into_iter().filter(|id| item(id).is_some());
                Some(Settling::Posted(ids.collect(), m.clone()))
            }
            Input::SendFinished { id, result, .. } if pending.contains(id) => {
                Some(Settling::Finished(id.clone(), result.clone()))
            }
            Input::Provider(ProviderEvent::Disconnected) => {
                let ids = pending
                    .into_iter()
                    .filter(|id| item(id).is_some_and(|i| i.state == domain::OutboxState::Queued));
                Some(Settling::Unstarted(ids.collect()))
            }
            _ => None,
        }
    }

    /// Settles the ledger after the reducer ran.
    fn settled(&mut self, settling: Settling) {
        let offline = self.state.connection != domain::Connection::Online;
        match settling {
            Settling::Posted(ids, m) => {
                for id in ids {
                    if !self.state.outbox().iter().any(|i| i.id == id) {
                        self.send_ledger.delivered(&id, &m);
                    }
                }
            }
            Settling::Finished(id, Ok(m)) => self.send_ledger.delivered(&id, &m),
            Settling::Finished(id, Err(e)) => {
                // A network or rate-limit failure puts the item back in the
                // outbox to go again by itself.
                let requeued = self
                    .state
                    .outbox()
                    .iter()
                    .any(|i| i.id == id && !matches!(i.state, domain::OutboxState::Failed(_)));
                if requeued {
                    self.send_ledger.requeued(&id, offline);
                } else {
                    self.send_ledger.failed(&id, &e);
                }
            }
            Settling::Discarded(id, maybe_sent) => self.send_ledger.discarded(&id, maybe_sent),
            Settling::Unstarted(ids) => {
                for id in ids {
                    self.send_ledger.queued(&id, true);
                }
            }
            Settling::Retried(id) => self.send_ledger.retried(&id),
        }
    }
}

/// A fresh client message id: a lowercase UUID v4 like the web client's,
/// which the server keeps and hands back on the echo.
pub(crate) fn new_client_id(_cx: &gpui::App) -> ClientMsgId {
    ClientMsgId(Arc::from(new_uuid()))
}

fn new_uuid() -> String {
    uuid::Uuid::new_v4().hyphenated().to_string()
}

impl SidebarSource for WorkspaceSession {
    fn synced(&self) -> bool {
        self.synced
    }

    fn connection(&self, _cx: &App) -> Option<domain::Connection> {
        Some(self.state.connection)
    }

    fn workspace_name(&self, _cx: &App) -> Option<gpui::SharedString> {
        let name = self.state.name.as_ref();
        (!name.is_empty()).then(|| gpui::SharedString::from(name.to_string()))
    }

    fn rows(&self, cx: &App) -> Vec<SidebarRow> {
        self.ensure_rows(cx);
        match &self.sidebar_cache.borrow().rows {
            Some((_, rows, _)) => rows.clone(),
            None => Vec::new(),
        }
    }

    fn open(&mut self, id: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            WorkspaceSession::open(s, id.clone(), cx);
            cx.emit(SessionEvent::Picked(id));
        });
    }

    fn scheduled_entry(&self) -> Option<usize> {
        let n = self.scheduled_total();
        (self.provider.capabilities().scheduled_send || n > 0).then_some(n)
    }

    fn open_scheduled(&mut self, cx: &mut App) {
        self.defer_to(cx, |_, cx| cx.emit(SessionEvent::ShowScheduled));
    }

    fn reminders_entry(&self) -> Option<usize> {
        Some(self.reminders_open())
    }

    fn open_reminders(&mut self, cx: &mut App) {
        self.defer_to(cx, |s, cx| {
            s.apply(Input::OpenReminders, cx);
            cx.emit(SessionEvent::ShowReminders);
        });
    }

    fn threads_entry(&self) -> Option<usize> {
        self.state.caps.thread_inbox.then(|| {
            self.state.thread_inbox.as_ref().map_or(0, |p| {
                p.items.iter().map(|t| t.unread_replies as usize).sum()
            })
        })
    }

    fn open_threads(&mut self, cx: &mut App) {
        self.defer_to(cx, |_, cx| cx.emit(SessionEvent::ShowThreads));
    }

    fn later_entry(&self) -> Option<usize> {
        self.state.caps.saved.then(|| {
            self.state
                .saved
                .as_ref()
                .map_or(0, |p| p.items.iter().filter(|i| !i.done).count())
        })
    }

    fn open_later(&mut self, cx: &mut App) {
        self.defer_to(cx, |_, cx| cx.emit(SessionEvent::ShowLater));
    }

    fn paused_label(&self, cx: &App) -> Option<String> {
        use components::NotifyControls as _;
        let cfg = self.send_later_settings(cx);
        let ends = self
            .can_pause()
            .then(|| self.paused(components::now_secs(cx), &cfg.zone))??;
        Some(components::paused_text(
            &ends,
            &cfg,
            i18n::Translate::localizer(cx),
        ))
    }

    fn resume_notifications(&mut self, cx: &mut App) {
        components::NotifyControls::resume(self, cx);
    }

    fn drafts_entry(&self) -> Option<usize> {
        let n = self.drafts.len();
        (n > 0).then_some(n)
    }

    fn people_entry(&self) -> bool {
        true
    }

    fn open_people(&mut self, cx: &mut App) {
        self.defer_to(cx, |_, cx| cx.emit(SessionEvent::ShowPeople));
    }

    fn files_entry(&self) -> bool {
        self.state().caps.list_files
    }

    fn open_files(&mut self, cx: &mut App) {
        self.defer_to(cx, |_, cx| cx.emit(SessionEvent::ShowFiles));
    }

    fn open_drafts(&mut self, cx: &mut App) {
        self.defer_to(cx, |_, cx| cx.emit(SessionEvent::ShowDrafts));
    }

    fn toggle_section(&mut self, section: components::SidebarSection, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.toggle_section_now(section, cx));
    }

    fn section_op(&mut self, op: components::SectionOp, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.section_op_now(op, cx));
    }

    fn set_sidebar_option(&mut self, option: components::SidebarOption, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.sidebar_option_now(option, cx));
    }

    fn sidebar_options(&self, cx: &App) -> (bool, settings::SidebarSort) {
        WorkspaceSession::sidebar_options(self, cx)
    }

    fn toggle_direct_messages(&mut self, cx: &mut App) {
        self.defer_to(cx, |s, cx| {
            s.dms_expanded = !s.dms_expanded;
            s.sidebar_cache.borrow_mut().rows = None;
            cx.notify();
        });
    }
}

/// Search hits whose context answers are kept (moving back and forth
/// through the hits asks nothing again).
const SEARCH_CONTEXT_KEEP: usize = 16;

/// Most messages of a thread read to find a reply hit's neighbours.
const SEARCH_THREAD_LIMIT: usize = 200;

/// Aborts a runtime task when the GPUI task awaiting it is dropped.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl WorkspaceSession {
    /// The messages around search hit `id`: its conversation's window, or
    /// an answer read for it (empty when there is none to show).
    fn search_context_messages(&self, id: &MessageId) -> Option<&[Message]> {
        if let Some(w) = self.state.windows.get(&id.conversation)
            && let Some(m) = components::context_around(w.messages(), id)
        {
            return Some(m);
        }
        self.search_context
            .iter()
            .find(|(at, _)| at == id)
            .map(|(_, m)| &**m)
    }

    /// Like [`run`](Self::run), but returns the task: dropping it cancels
    /// the work, on the runtime too.
    fn run_cancellable<T, F>(
        &self,
        cx: &mut Context<Self>,
        fut: F,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) -> Task<()>
    where
        T: Send + 'static,
        F: Future<Output = T> + Send + 'static,
    {
        let handle = crate::runtime::handle(cx);
        cx.spawn(async move |this, cx| {
            let out = match handle {
                Some(h) => {
                    let mut job = AbortOnDrop(h.spawn(fut));
                    (&mut job.0).await.ok()
                }
                None => Some(fut.await),
            };
            if let Some(out) = out {
                this.update(cx, |s, cx| then(s, out, cx)).ok();
            }
        })
    }

    /// The selected search hit is now `id`: drops the read for the hit
    /// before and reads the messages around `id` unless known. A thread
    /// reply reads its thread (never the channel around it); otherwise the
    /// store, then the provider when the store lacks the hit.
    fn load_search_context(&mut self, id: Option<MessageId>, cx: &mut Context<Self>) {
        self.search_context_task = None;
        self.search_context_pending = None;
        let Some(id) = id else { return };
        if self.search_context_messages(&id).is_some() {
            return;
        }
        // The hit as found, when it says it is a reply.
        let thread = self
            .search_local
            .iter()
            .find(|h| h.message.id == id)
            .and_then(|h| h.message.thread_root.clone())
            .filter(|r| *r != id.ts);
        self.search_context_pending = Some(id.clone());
        let p = self.provider.clone();
        let (st, ws) = (self.store.clone(), self.state.workspace.clone());
        let t = id.clone();
        let n = components::CONTEXT_AROUND;
        let around = |msgs: &[Message], t: &MessageId| {
            components::context_around(msgs, t)
                .map(<[Message]>::to_vec)
                .unwrap_or_default()
        };
        let task = self.run_cancellable(
            cx,
            async move {
                let c = &t.conversation;
                let at = st.message(&ws, c, &t.ts).await.ok().flatten();
                let root = thread.or_else(|| {
                    at.as_ref()
                        .and_then(|m| m.thread_root.clone())
                        .filter(|r| *r != t.ts)
                });
                if let Some(root) = root {
                    let held = st
                        .thread(&ws, c, &root, SEARCH_THREAD_LIMIT)
                        .await
                        .unwrap_or_default();
                    if held.iter().any(|m| m.id == t) {
                        return around(&held, &t);
                    }
                    return match p.replies(c, &root, None, SEARCH_THREAD_LIMIT as u32).await {
                        Ok(page) => around(&page.messages, &t),
                        Err(_) => Vec::new(),
                    };
                }
                if let Some(at) = at {
                    let mut out = st
                        .messages_before(&ws, c, Some(t.ts.clone()), n)
                        .await
                        .unwrap_or_default();
                    out.reverse();
                    out.push(at);
                    out.extend(
                        st.messages_after(&ws, c, &t.ts, n)
                            .await
                            .unwrap_or_default(),
                    );
                    return out;
                }
                match p.history_around(c, &t.ts, (2 * n + 1) as u32).await {
                    Ok(page) => around(&page.messages, &t),
                    Err(_) => Vec::new(),
                }
            },
            move |s, msgs, cx| {
                // Only the answer for the hit still selected lands.
                if s.search_context_pending.as_ref() != Some(&id) {
                    return;
                }
                s.search_context_pending = None;
                if s.search_context.len() >= SEARCH_CONTEXT_KEEP {
                    s.search_context.pop_front();
                }
                // Kept even when empty, so the hit is not asked again.
                s.search_context.push_back((id, msgs.into()));
                cx.notify();
            },
        );
        self.search_context_task = Some(task);
    }
}

impl SearchSource for WorkspaceSession {
    fn filter_choices(&self, prefix: &str) -> Vec<components::FilterChoice> {
        components::workspace_choices(&self.state, prefix)
    }

    fn context(&self, id: &MessageId, cx: &App) -> Vec<components::PreviewLine> {
        use components::TimelineSource as _;
        let Some(msgs) = self.search_context_messages(id) else {
            return Vec::new();
        };
        let cfg = self.send_later_settings(cx);
        let l = i18n::gpui::localizer(cx);
        let parser = self.content();
        msgs.iter()
            .map(|m| {
                let author = m.author.as_ref().and_then(|u| self.state.members.get(u));
                components::preview_line(
                    m,
                    author,
                    &*parser,
                    cfg.clock,
                    &cfg.zone,
                    &l,
                    &self.state.user_groups,
                )
            })
            .collect()
    }

    fn load_context(&mut self, id: Option<MessageId>, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.load_search_context(id, cx));
    }

    fn message_link(&self, id: &MessageId) -> Option<String> {
        self.provider.web_url(id)
    }

    fn search(
        &mut self,
        scope: SearchScope,
        query: String,
        sort: domain::SearchSort,
        cx: &mut App,
    ) {
        self.defer_to(cx, move |s, cx| {
            WorkspaceSession::search_sorted(s, scope, query, sort, cx)
        });
    }

    fn server_sorts(&self) -> &[domain::SearchSort] {
        self.provider.capabilities().search_sorts
    }

    fn search_results(&self) -> &SearchResults {
        &self.search_results
    }

    fn recent_searches(&self) -> &[Arc<str>] {
        &self.recent_searches
    }

    fn remember_search(&mut self, query: &str, cx: &mut App) {
        let q = query.to_string();
        self.defer_to(cx, move |s, cx| s.search_used(&q, cx));
    }

    fn clear_recent_searches(&mut self, cx: &mut App) {
        self.defer_to(cx, WorkspaceSession::clear_recent_searches);
    }

    fn more(&mut self, cx: &mut App) {
        self.defer_to(cx, WorkspaceSession::search_more);
    }

    fn remote_search(&self) -> bool {
        self.provider.capabilities().search
    }

    fn provider_name(&self) -> &str {
        &self.provider_name
    }
}

impl WorkspaceSession {
    /// Delivers a view event (a click in a panel or a due refresh) to its
    /// plugin, then repaints the panel when the answer arrives.
    pub(crate) fn plugin_view_event(
        &mut self,
        view: &client_plugin_view::ViewId,
        event: client_plugin_view::ViewEvent,
        cx: &mut App,
    ) {
        self.plugin_view_event_then(view, event, None, cx);
    }

    /// [`Self::plugin_view_event`], then `done` runs once with how the call
    /// ended (also when nothing could be delivered), so the panel can free
    /// its busy button or show its error.
    pub(crate) fn plugin_view_event_then(
        &mut self,
        view: &client_plugin_view::ViewId,
        event: client_plugin_view::ViewEvent,
        done: Option<crate::plugins::previews::EventDone>,
        cx: &mut App,
    ) {
        let Some(manager) = cx.try_global::<crate::plugins::PluginManager>().cloned() else {
            if let Some(done) = done {
                cx.defer(move |cx| done(Ok(()), cx));
            }
            return;
        };
        let plugins = self.settings(cx).plugins.clone();
        let this = self.notify.clone();
        let service = cx
            .global::<crate::plugins::previews::LinkPreviews>()
            .clone();
        service.event_then(&manager, &plugins, view, event, this, done, cx);
    }
}

/// Live messages remembered for the timeline to fade in.
const ARRIVALS_MAX: usize = 32;

impl TimelineSource for WorkspaceSession {
    fn arrived_live(&self, id: &MessageId) -> bool {
        self.arrivals.contains(id)
    }

    fn link_previews(&self, m: &Message, cx: &App) -> Vec<components::timeline::LinkPreview> {
        // Asked per visible row on every frame, so it only reads: a render
        // that is due is queued, and `link_preview_starter` starts it after
        // the frame. A message without links (most of them) answers from
        // the service's cache and stops here, before the manager or the
        // settings are touched.
        let Some(service) = cx
            .try_global::<crate::plugins::previews::LinkPreviews>()
            .cloned()
        else {
            return Vec::new();
        };
        if service.urls(m, self.content.as_ref()).is_empty() {
            return Vec::new();
        }
        let Some(manager) = cx.try_global::<crate::plugins::PluginManager>().cloned() else {
            return Vec::new();
        };
        let Some(conversation) = self.selected().cloned() else {
            return Vec::new();
        };
        let settings = self.settings(cx);
        service.read(
            &manager,
            &settings.plugins,
            m,
            self.content.as_ref(),
            conversation,
            self.notify.clone(),
            cx,
        )
    }

    fn link_preview_starter(&self, cx: &App) -> Option<components::timeline::AfterFrame> {
        let service = cx.try_global::<crate::plugins::previews::LinkPreviews>()?;
        if !service.has_queued() {
            return None;
        }
        let service = service.clone();
        Some(Box::new(move |cx| service.start_queued(cx)))
    }

    fn link_preview_event(
        &mut self,
        view: &client_plugin_view::ViewId,
        event: client_plugin_view::ViewEvent,
        done: components::timeline::AfterFrame,
        cx: &mut App,
    ) {
        let Some(manager) = cx.try_global::<crate::plugins::PluginManager>().cloned() else {
            cx.defer(done);
            return;
        };
        let plugins = self.settings(cx).plugins.clone();
        let this = self.notify.clone();
        let service = cx
            .global::<crate::plugins::previews::LinkPreviews>()
            .clone();
        // Deferred: the session's observers see the changed card first.
        let done: crate::plugins::previews::EventDone = Box::new(move |_, cx| cx.defer(done));
        service.event_then(&manager, &plugins, view, event, this, Some(done), cx);
    }

    fn preview_offer(&self, m: &Message, cx: &App) -> Option<gpui::SharedString> {
        let manager = cx.try_global::<crate::plugins::PluginManager>()?;
        let service = cx.try_global::<crate::plugins::previews::LinkPreviews>()?;
        let plugins = &self.settings(cx).plugins;
        service.offer(manager, plugins, m, self.content.as_ref())
    }

    fn preview_links(&mut self, m: &Message, cx: &mut App) {
        let Some(manager) = cx.try_global::<crate::plugins::PluginManager>().cloned() else {
            return;
        };
        let Some(service) = cx
            .try_global::<crate::plugins::previews::LinkPreviews>()
            .cloned()
        else {
            return;
        };
        let plugins = self.settings(cx).plugins.clone();
        service.request(&manager, &plugins, m, self.content.as_ref());
        // The conversation draws again and renders the new cards.
        self.defer_to(cx, |s, cx| s.touch_timeline(cx));
    }

    fn issue_offer(&self, _m: &Message, cx: &App) -> Option<gpui::SharedString> {
        let manager = cx.try_global::<crate::plugins::PluginManager>()?;
        let service = cx.try_global::<crate::plugins::previews::LinkPreviews>()?;
        service.issue_offer(manager, &self.settings(cx).plugins)
    }

    fn create_issue(&mut self, m: &Message, cx: &mut App) {
        let Some(manager) = cx.try_global::<crate::plugins::PluginManager>().cloned() else {
            return;
        };
        let Some(service) = cx
            .try_global::<crate::plugins::previews::LinkPreviews>()
            .cloned()
        else {
            return;
        };
        let plugins = self.settings(cx).plugins.clone();
        let link = self.provider.web_url(&m.id);
        let this = self.notify.clone();
        service.create_issue(&manager, &plugins, m, self.content.as_ref(), link, this, cx);
    }

    fn plugin_actions(
        &self,
        _m: &Message,
        cx: &App,
    ) -> Vec<components::message_actions::PluginMenuAction> {
        let Some(manager) = cx.try_global::<crate::plugins::PluginManager>() else {
            return Vec::new();
        };
        manager
            .message_actions(&self.settings(cx).plugins)
            .into_iter()
            .map(|a| components::message_actions::PluginMenuAction {
                plugin: a.name.into(),
                label: a.title.into(),
            })
            .collect()
    }

    fn run_plugin_action(&mut self, m: &Message, ix: usize, cx: &mut App) {
        use crate::plugins::previews::{MESSAGE_ACTION_FORM, message_handoff, message_parts};
        let Some(manager) = cx.try_global::<crate::plugins::PluginManager>().cloned() else {
            return;
        };
        let plugins = self.settings(cx).plugins.clone();
        let Some(action) = manager.message_actions(&plugins).into_iter().nth(ix) else {
            return;
        };
        let message = client_plugin_host::view::MessageRef {
            conversation: m.id.conversation.0.to_string(),
            message: m.id.ts.0.to_string(),
        };
        let context = client_plugin_host::view::InvokeContext {
            workspace: None,
            conversation: Some(message.conversation.clone()),
            thread: m.thread_root.as_ref().map(|t| t.0.to_string()),
            message: Some(message.clone()),
        };
        // The message's text and links go along as a form submit (the
        // issue form's shape): the plugin API has no message read yet.
        let (text, urls) = message_parts(m, self.content.as_ref());
        let link = self.provider.web_url(&m.id);
        let view = crate::plugins::ui::next_view_id(&action.plugin);
        let handoff = message_handoff(
            MESSAGE_ACTION_FORM,
            &action.action,
            &text,
            link.as_deref(),
            &urls,
        );
        let handle = crate::runtime::handle(cx);
        let this = self.this.clone();
        cx.spawn(async move |cx| {
            let out = crate::plugins::manager::on_runtime(handle, async move {
                manager
                    .message_action(
                        &plugins,
                        &action.plugin,
                        &action.action,
                        message,
                        context,
                        Some((view, handoff)),
                    )
                    .await
            })
            .await;
            if let Ok(Err(e)) = out {
                crate::log::warn(&format!("plugin message action: {e}"));
            }
            this.update(cx, |s, cx| s.touch_timeline(cx)).ok();
        })
        .detach();
    }

    fn offline(&self) -> bool {
        self.state.connection == domain::Connection::Offline
    }

    fn session_expired(&self) -> bool {
        self.state.session == Session::Expired
    }

    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }

    fn thread_open(&self, root: &MessageId) -> bool {
        self.state.threads.contains_key(root)
    }

    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn members_rev(&self) -> Option<u64> {
        Some(self.members_rev)
    }
    fn previews_collapsed(&self, c: &ConversationId, _cx: &App) -> bool {
        self.state.previews_collapsed.contains(c)
    }
    fn shown_rev(&self) -> Option<u64> {
        Some(self.timeline_rev)
    }

    fn self_user(&self) -> Option<&UserId> {
        self.state.self_user.as_ref()
    }

    fn capabilities(&self) -> &Capabilities {
        self.provider.capabilities()
    }

    fn load_older(&mut self, c: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| WorkspaceSession::load_older(s, c, cx));
    }

    fn history_failed(&self, c: &ConversationId) -> bool {
        WorkspaceSession::history_failed(self, c)
    }

    fn retry_history(&mut self, c: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| WorkspaceSession::retry_history(s, c, cx));
    }

    fn jump(&self) -> Option<&MessageId> {
        self.state.jump.as_ref()
    }

    fn jump_to_latest(&mut self, c: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| WorkspaceSession::jump_to_latest(s, c, cx));
    }

    fn jump_to_date(&mut self, c: ConversationId, at: MessageTs, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            WorkspaceSession::jump_to_date(s, c, at, cx)
        });
    }

    fn edit(&mut self, id: MessageId, text: String, cx: &mut App) {
        self.defer_to(cx, move |s, cx| WorkspaceSession::edit(s, id, text, cx));
    }

    fn delete_file(&mut self, file: FileId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.delete_file(file, cx));
    }
    fn delete(&mut self, id: MessageId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| WorkspaceSession::delete(s, id, cx));
    }

    fn retry_send(&mut self, id: domain::ClientMsgId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.apply(Input::Retry(id), cx));
    }

    fn discard_send(&mut self, id: domain::ClientMsgId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.apply(Input::Discard(id), cx));
    }

    fn react(&mut self, id: MessageId, emoji: EmojiRef, add: bool, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            WorkspaceSession::react(s, id, emoji, add, cx)
        });
    }

    fn interact(&mut self, input: Input, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.apply(input, cx));
    }

    fn message_shortcuts(&self, _m: &Message, _cx: &App) -> Vec<domain::AppShortcut> {
        if !self.state.caps.app_shortcuts {
            return Vec::new();
        }
        self.state
            .interact
            .shortcuts
            .iter()
            .filter(|s| s.scope == domain::ShortcutScope::Message)
            .cloned()
            .collect()
    }

    fn custom_emoji(&self) -> Vec<CustomEmoji> {
        self.state.custom_emoji.values().cloned().collect()
    }

    fn custom_emoji_image(&self, shortcode: &str) -> Option<domain::ImageRef> {
        self.state
            .custom_emoji
            .get(shortcode)
            .map(|e| e.image.clone())
    }

    fn user_group(&self, id: &str) -> Option<&domain::UserGroup> {
        self.state.user_groups.get(id)
    }

    fn recent_emoji(&self) -> Vec<EmojiRef> {
        WorkspaceSession::recent_emoji(self)
    }

    fn download_clip(
        &mut self,
        url: domain::RemoteUrl,
        dest: std::path::PathBuf,
        done: components::timeline::ClipDone,
        cx: &mut App,
    ) {
        self.defer_to(cx, move |s, cx| {
            WorkspaceSession::fetch_clip(s, url, dest, done, cx)
        });
    }

    fn fetch_captions(
        &mut self,
        url: domain::RemoteUrl,
        max_bytes: u64,
        done: components::timeline::CaptionsDone,
        cx: &mut App,
    ) {
        self.defer_to(cx, move |s, cx| {
            WorkspaceSession::fetch_captions(s, url, max_bytes, done, cx)
        });
    }

    fn content(&self) -> Arc<dyn ContentParser> {
        self.content.clone()
    }

    fn opened_marker(&self, id: &ConversationId) -> Option<Option<domain::MessageTs>> {
        self.state.opened_marker(id)
    }

    fn popout_marker(&self, id: &ConversationId) -> Option<Option<domain::MessageTs>> {
        self.state.popout_marker(id)
    }

    fn conversation(&self, id: &ConversationId) -> Option<&Conversation> {
        self.state.conversations.get(id)
    }
    fn workspace_state(&self) -> Option<&domain::WorkspaceState> {
        Some(&self.state)
    }

    fn provider_name(&self) -> &str {
        &self.provider_name
    }

    fn web_url(&self, id: &MessageId) -> Option<String> {
        self.provider.web_url(id)
    }

    fn open_conversation(&mut self, id: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| WorkspaceSession::open(s, id, cx));
    }

    fn has_live_call(&self, c: &ConversationId) -> bool {
        self.state.live_calls.contains_key(c)
    }

    fn live_call_here(&self, c: &ConversationId) -> components::LiveCallHere {
        match &self.call_here {
            Some((here, how)) if here == c => *how,
            _ => components::LiveCallHere::Out,
        }
    }

    fn join_live_call(&mut self, c: ConversationId, cx: &mut App) {
        components::LiveCallSource::join_live_call(self, c, cx)
    }

    fn open_direct(&mut self, user: UserId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.open_direct_now(user, cx));
    }

    fn open_profile(&mut self, user: UserId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.show_profile(user, cx));
    }

    fn open_user_group(&mut self, id: Arc<str>, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.show_user_group(id, cx));
    }

    fn download(&mut self, file: &domain::FileRef, cx: &mut App) {
        let file = file.clone();
        self.defer_to(cx, move |s, cx| WorkspaceSession::download(s, &file, cx));
    }

    fn open_media(&mut self, gallery: components::media_viewer::Gallery, cx: &mut App) {
        self.file_opened(&gallery, false, cx);
        let host: std::rc::Rc<dyn crate::media_viewer::ViewerHost> =
            std::rc::Rc::new(self.this.clone());
        cx.defer(move |cx| crate::media_viewer::open(gallery, host, cx));
    }

    fn open_clip(
        &mut self,
        gallery: components::media_viewer::Gallery,
        clip: components::clip::ClipHandoff,
        full_screen: bool,
        done: components::timeline::ClipOpened,
        cx: &mut App,
    ) {
        let host: std::rc::Rc<dyn crate::media_viewer::ViewerHost> =
            std::rc::Rc::new(self.this.clone());
        // Deferred: a window opens outside the timeline's and session's updates.
        cx.defer(move |cx| {
            let opened = crate::media_viewer::open_clip(
                gallery,
                clip,
                full_screen,
                host,
                Box::new(components::platform::new_player),
                cx,
            );
            done(opened.map_err(|c| *c), cx);
        });
    }

    fn open_list(&mut self, file: &domain::FileRef, cx: &mut App) {
        // Without list support the file downloads, as any other.
        if !TimelineSource::capabilities(self).lists {
            return TimelineSource::download(self, file, cx);
        }
        let (this, id) = (self.this.clone(), file.id.clone());
        cx.defer(move |cx| crate::list_viewer::open(this, id, cx));
    }

    fn open_code(&mut self, gallery: components::media_viewer::Gallery, cx: &mut App) {
        self.file_opened(&gallery, true, cx);
        let host: std::rc::Rc<dyn crate::code_viewer::CodeHost> =
            std::rc::Rc::new(self.this.clone());
        cx.defer(move |cx| crate::code_viewer::open(gallery, host, cx));
    }

    fn open_canvas(&mut self, file: &domain::FileRef, cx: &mut App) {
        let (this, id) = (self.this.clone(), file.id.clone());
        cx.defer(move |cx| crate::canvas_viewer::open(this, id, cx));
    }

    fn stage(
        &mut self,
        c: ConversationId,
        thread: Option<MessageTs>,
        paths: Vec<std::path::PathBuf>,
        cx: &mut App,
    ) {
        self.defer_to(cx, move |s, cx| s.stage_files(c, thread, paths, cx));
    }

    fn mark_unread(&mut self, id: MessageId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| WorkspaceSession::mark_unread(s, id, cx));
    }

    fn can_remind(&self) -> bool {
        self.state.self_user.is_some()
            && (!self.state.caps.reminders || self.state.caps.message_reminders)
    }

    fn remind_about(&mut self, id: MessageId, at: i64, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.remind_about_message(id, at, cx));
    }

    fn reminder_zone(&self, cx: &App) -> Option<jiff::tz::TimeZone> {
        Some(self.send_later_settings(cx).zone)
    }

    fn set_pinned(&mut self, id: MessageId, pinned: bool, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            s.apply(Input::SetPinned { id, pinned }, cx)
        });
    }

    fn set_saved(&mut self, id: MessageId, saved: bool, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.apply(Input::SetSaved { id, saved }, cx));
    }

    fn focus(&mut self, c: ConversationId, at_bottom: bool, window_active: bool, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            WorkspaceSession::focus(s, c, at_bottom, window_active, cx)
        });
    }
}

impl components::CollectionsSource for WorkspaceSession {
    fn pins(&self, c: &ConversationId) -> Option<&[domain::Pin]> {
        self.state.pins.get(c).map(Vec::as_slice)
    }

    fn bookmarks(&self, c: &ConversationId) -> Option<&[domain::Bookmark]> {
        self.state.bookmarks.get(c).map(Vec::as_slice)
    }

    fn saved(&self) -> Option<&domain::Page<domain::SavedItem>> {
        self.state.saved.as_ref()
    }

    fn thread_inbox(&self) -> Option<&domain::Page<domain::InboxThread>> {
        self.state.thread_inbox.as_ref()
    }

    fn saved_manage(&self) -> bool {
        self.provider.capabilities().saved_manage
    }

    fn saved_archive(&self) -> bool {
        self.provider.capabilities().saved_archive
    }

    fn saved_filter(&self) -> domain::SavedFilter {
        self.state.saved_filter
    }

    fn referenced(&self, id: &MessageId) -> Option<&Message> {
        self.state.referenced.get(id).or_else(|| {
            self.state
                .windows
                .get(&id.conversation)
                .and_then(|w| w.messages().iter().find(|m| m.id == *id))
        })
    }

    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }

    fn conversation_label(&self, c: &ConversationId, _cx: &App) -> String {
        // An unknown conversation shows nothing, never its raw id.
        if self.state.conversations.contains_key(c) {
            WorkspaceSession::conversation_label(self, c)
        } else {
            String::new()
        }
    }

    fn content(&self) -> Arc<dyn ContentParser> {
        self.content.clone()
    }

    fn time_config(&self, cx: &App) -> components::SendLaterConfig {
        components::ScheduledSource::send_later_config(self, cx)
    }

    fn dispatch(&mut self, input: Input, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.apply(input, cx));
    }
}

impl ComposerSource for WorkspaceSession {
    fn last_own_reply(&self, root: &MessageId) -> Option<(MessageId, String)> {
        components::composer::last_own_reply(
            self.state.threads.get(root)?,
            self.state.self_user.as_ref(),
        )
    }

    fn presend_check(
        &mut self,
        draft: &str,
        cx: &mut App,
    ) -> Option<gpui::Task<Vec<components::presend::PresendFinding>>> {
        let manager = cx.try_global::<crate::plugins::PluginManager>()?.clone();
        let plugins = self.settings(cx).plugins.clone();
        if manager.presend_checks(&plugins).is_empty() {
            return None;
        }
        // The budget is a Tokio timer: without the runtime, nothing is checked.
        let handle = crate::runtime::handle(cx)?;
        let draft = draft.to_owned();
        Some(cx.background_spawn(async move {
            let budget = crate::plugins::manager::PRESEND_BUDGET;
            let issues = crate::plugins::manager::on_runtime(Some(handle), async move {
                manager.run_presend_checks(&plugins, &draft, budget).await
            })
            .await
            .unwrap_or_default();
            issues
                .into_iter()
                .map(|i| components::presend::PresendFinding {
                    plugin: i.name.into(),
                    range: i.issue.range,
                    message: i.issue.message.into(),
                    fix: i.issue.fix.map(Into::into),
                })
                .collect()
        }))
    }

    fn run_plugin_slash(
        &mut self,
        run: components::plugin_slash::PluginSlashRun,
        cx: &mut App,
    ) -> Option<gpui::Task<Result<components::plugin_slash::PluginSlashDone, String>>> {
        use client_plugin_host::slash::{ComposerDraft, SlashOutcome};
        let manager = cx.try_global::<crate::plugins::PluginManager>()?.clone();
        let plugins = self.settings(cx).plugins.clone();
        let cmd = manager
            .slash_commands(&plugins)
            .into_iter()
            .find(|c| c.command.eq_ignore_ascii_case(&run.command))?;
        let handle = crate::runtime::handle(cx)?;
        let view = crate::plugins::ui::next_view_id(&cmd.plugin);
        let links = crate::plugins::ui::OpenUrlHosts::of_plugin(&cmd.plugin, cx).gate();
        let context = client_plugin_host::view::InvokeContext {
            workspace: None,
            conversation: Some(run.conversation.0.to_string()),
            thread: run.thread.as_ref().map(|t| t.0.to_string()),
            message: None,
        };
        let draft = ComposerDraft {
            text: run.draft,
            cursor: run.cursor,
        };
        let args = run.args;
        let note_view = view.clone();
        Some(cx.spawn(async move |_| {
            let out = crate::plugins::manager::on_runtime(Some(handle), async move {
                manager
                    .run_slash(
                        &plugins,
                        &cmd.plugin,
                        &cmd.command,
                        view,
                        &args,
                        context,
                        draft,
                    )
                    .await
            })
            .await
            .map_err(|_| "the plugin runtime stopped".to_owned())??;
            let (outcome, draft) = out;
            let note = match outcome {
                SlashOutcome::Ephemeral(tree) => Some(components::plugin_slash::PluginNote {
                    view: note_view,
                    tree: Arc::new(tree),
                    links,
                }),
                SlashOutcome::None | SlashOutcome::ReplaceDraft(_) | SlashOutcome::Open(_) => None,
            };
            Ok(components::plugin_slash::PluginSlashDone { draft, note })
        }))
    }

    fn plugin_note_event(
        &mut self,
        view: &client_plugin_view::ViewId,
        event: client_plugin_view::ViewEvent,
        cx: &mut App,
    ) {
        self.plugin_view_event(view, event, cx);
    }

    fn typed(&mut self, c: ConversationId, thread: Option<domain::MessageTs>, cx: &mut App) {
        // Most keystrokes fall inside the throttle: skip the input for them.
        let now = std::time::Instant::now();
        if !self.state.typing_due(&c, now) {
            return;
        }
        let input = Input::Typed {
            conversation: c,
            thread,
            now,
        };
        self.defer_to(cx, move |s, cx| s.apply(input, cx));
    }

    fn typing(
        &self,
        c: &ConversationId,
        thread: Option<&domain::MessageTs>,
    ) -> Vec<Option<&domain::Member>> {
        let typers = self.state.typers(c, thread);
        if typers.is_empty() {
            return Vec::new();
        }
        let now = std::time::Instant::now();
        typers
            .iter()
            .filter(|t| t.active(now))
            .map(|t| self.state.members.get(&t.user))
            .collect()
    }

    fn read_only(&self) -> bool {
        self.state.session == Session::Expired
    }

    fn must_join(&self, c: &ConversationId) -> bool {
        WorkspaceSession::must_join(self, c)
    }

    fn join_conversation(&mut self, c: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.join(c, cx));
    }

    fn joining(&self, c: &ConversationId) -> bool {
        self.joining.contains(c)
    }

    fn park_editor(
        &mut self,
        c: &ConversationId,
        thread: Option<&MessageTs>,
        _cx: &mut App,
    ) -> u64 {
        self.next_park += 1;
        let key = DraftKey {
            conversation: c.clone(),
            thread: thread.cloned(),
        };
        self.parked.insert(key, self.next_park);
        self.next_park
    }

    fn late_editor_draft(
        &mut self,
        c: ConversationId,
        thread: Option<MessageTs>,
        park: u64,
        baseline: domain::ComposedText,
        text: domain::ComposedText,
        cx: &mut App,
    ) {
        let late = LateDraft {
            key: DraftKey {
                conversation: c,
                thread,
            },
            baseline,
            text,
        };
        if self.parked.get(&late.key) != Some(&park) {
            return;
        }
        self.parked.remove(&late.key);
        self.defer_to(cx, move |s, cx| {
            cx.emit(SessionEvent::LateEditorDraft(late.clone()));
            // The views handle the event when effects flush, before this runs.
            s.defer_to(cx, move |s, cx| {
                if !s.late_claimed.remove(&late.key) {
                    s.late_store(late, false, cx).detach();
                }
            });
        });
    }

    fn unpark_editor(
        &mut self,
        c: &ConversationId,
        thread: Option<&MessageTs>,
        park: u64,
        _cx: &mut App,
    ) {
        let key = DraftKey {
            conversation: c.clone(),
            thread: thread.cloned(),
        };
        if self.parked.get(&key) == Some(&park) {
            self.parked.remove(&key);
        }
    }

    fn late_editor_store(
        &mut self,
        c: ConversationId,
        thread: Option<MessageTs>,
        park: u64,
        baseline: domain::ComposedText,
        text: domain::ComposedText,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let key = DraftKey {
            conversation: c,
            thread,
        };
        if self.parked.get(&key) != Some(&park) {
            return Task::ready(());
        }
        self.late_store(
            LateDraft {
                key,
                baseline,
                text,
            },
            true,
            cx,
        )
    }

    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }

    fn self_user(&self) -> Option<&UserId> {
        self.state.self_user.as_ref()
    }

    fn capabilities(&self) -> &Capabilities {
        self.provider.capabilities()
    }

    fn conversation_label(&self, c: &ConversationId) -> Option<String> {
        let conversation = self.state.conversations.get(c)?;
        Some(match conversation.kind {
            domain::ConversationKind::Channel | domain::ConversationKind::PrivateChannel => {
                format!("#{}", conversation.name)
            }
            _ => conversation.name.to_string(),
        })
    }

    fn staged(
        &self,
        c: &ConversationId,
        thread: Option<&MessageTs>,
    ) -> Vec<components::StagedFile> {
        self.staged_files(c, thread)
    }

    fn stage(
        &mut self,
        c: ConversationId,
        thread: Option<MessageTs>,
        paths: Vec<std::path::PathBuf>,
        cx: &mut App,
    ) {
        self.defer_to(cx, move |s, cx| s.stage_files(c, thread, paths, cx));
    }

    fn supports_snippets(&self) -> bool {
        true
    }

    fn stage_snippet(
        &mut self,
        c: ConversationId,
        thread: Option<MessageTs>,
        snippet: components::NewSnippet,
        cx: &mut App,
    ) {
        self.defer_to(cx, move |s, cx| s.stage_snippet(c, thread, snippet, cx));
    }

    fn unstage(&mut self, _c: ConversationId, _thread: Option<MessageTs>, id: u64, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.unstage_file(id, cx));
    }

    fn cancel_staged(
        &mut self,
        _c: ConversationId,
        _thread: Option<MessageTs>,
        id: u64,
        cx: &mut App,
    ) {
        self.defer_to(cx, move |s, cx| s.cancel_staged_file(id, cx));
    }

    fn retry_staged(
        &mut self,
        _c: ConversationId,
        _thread: Option<MessageTs>,
        id: u64,
        cx: &mut App,
    ) {
        self.defer_to(cx, move |s, cx| s.retry_staged_file(id, cx));
    }

    fn send_staged(
        &mut self,
        c: ConversationId,
        thread: Option<MessageTs>,
        text: Option<String>,
        cx: &mut App,
    ) {
        self.defer_to(cx, move |s, cx| {
            WorkspaceSession::send_staged(s, c, thread, text, cx)
        });
    }

    fn draft_sent(
        &mut self,
        c: ConversationId,
        thread: Option<MessageTs>,
        sent: components::UnsavedDraft,
        cx: &mut App,
    ) {
        let key = DraftKey {
            conversation: c,
            thread,
        };
        self.defer_to(cx, move |s, cx| {
            WorkspaceSession::draft_sent(s, key, sent, cx)
        });
    }

    /// Hands a recorded clip (a temp file in the upload folder) to the upload
    /// path, sent at once with `caption` as the message text.
    fn send_clip(
        &mut self,
        c: ConversationId,
        thread: Option<MessageTs>,
        clip: components::clip_recorder::RecordedClip,
        caption: Option<String>,
        cx: &mut App,
    ) {
        let name = clip
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.defer_to(cx, move |s, cx| {
            s.adopt_upload(
                c,
                thread,
                clip.path,
                name,
                crate::files::Adopt::SendClip { text: caption },
                cx,
            )
        });
    }

    /// Sends a My GIFs file on its own. The user's file is read where it is:
    /// the upload path removes only files under its own temp folder.
    fn send_local_file(
        &mut self,
        c: ConversationId,
        thread: Option<MessageTs>,
        path: std::path::PathBuf,
        cx: &mut App,
    ) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.defer_to(cx, move |s, cx| {
            s.adopt_upload(
                c,
                thread,
                path,
                name,
                crate::files::Adopt::SendAlone { text: None },
                cx,
            )
        });
    }

    /// Downloads the picked GIF and hands it to the upload path. False when the
    /// session cannot take it (link mode, no file capability, offline, or a URL
    /// outside the enabled providers' hosts): the composer sends the link.
    /// A download that fails after this returns true shows a notice and sends
    /// nothing.
    fn send_gif_upload(
        &mut self,
        c: ConversationId,
        thread: Option<MessageTs>,
        item: &components::gif_picker::GifItem,
        send: bool,
        cx: &mut App,
    ) -> bool {
        let settings = self.settings(cx);
        if settings.gifs.send_as != settings::GifSendAs::Upload {
            return false;
        }
        if !self.provider.capabilities().files
            || self.state.connection != domain::Connection::Online
            || self.state.session == domain::Session::Expired
        {
            return false;
        }
        let hosts = gif_upload_hosts(&settings, cx);
        if !gif_url_allowed(item.full_url.as_ref(), &hosts) {
            return false;
        }
        let url = item.full_url.to_string();
        let name = gif_file_name(item.title.as_ref(), &url);
        self.defer_to(cx, move |s, cx| {
            s.download_gif(c, thread, url, name, send, cx)
        });
        true
    }

    fn completions(&self, kind: CompletionKind, query: &str) -> Vec<Completion> {
        match kind {
            CompletionKind::Person => {
                components::completion::people(&self.state, self.selected.as_ref(), query)
            }
            CompletionKind::Conversation => {
                components::completion::conversations(&self.state, query)
            }
            CompletionKind::Emoji => {
                components::completion::emoji(self.state.custom_emoji.values(), query)
            }
        }
    }

    fn completion_member(&self, id: &UserId) -> Option<&domain::Member> {
        self.state.members.get(id)
    }

    fn completion_presence(&self, id: &UserId) -> Option<bool> {
        self.state.presence.get(id).copied()
    }

    fn recent_emoji(&self) -> Vec<EmojiRef> {
        WorkspaceSession::recent_emoji(self)
    }

    fn emoji_used(&mut self, e: EmojiRef, cx: &mut App) {
        self.defer_to(cx, move |s, cx| WorkspaceSession::emoji_used(s, e, cx));
    }

    fn encode(&self, t: &domain::ComposedText) -> String {
        self.encoder.encode(t)
    }

    fn decode(&self, markup: &str) -> domain::ComposedText {
        // The markup names people, channels and groups by id; show them by name,
        // as the completion does.
        components::completion::relabel_decoded(&self.state, &self.encoder.decode(markup))
    }

    fn picker_custom_emoji(&self) -> Vec<CustomEmoji> {
        self.state.custom_emoji.values().cloned().collect()
    }

    fn custom_emoji_image(&self, shortcode: &str) -> Option<domain::ImageRef> {
        self.state
            .custom_emoji
            .get(shortcode)
            .map(|e| e.image.clone())
    }

    fn conversation_placeholder(&self, c: &ConversationId) -> Option<gpui::SharedString> {
        let conv = self.state.conversations.get(c)?;
        components::composer::placeholder_conversation(conv.kind, &conv.name)
            .map(gpui::SharedString::from)
    }

    fn provider_name(&self) -> &str {
        &self.provider_name
    }

    fn app_commands(&self) -> &[domain::AppCommand] {
        &self.state.app_commands
    }

    fn run_app_command(
        &mut self,
        c: ConversationId,
        thread: Option<domain::MessageTs>,
        cmd: domain::AppCommand,
        text: String,
        cx: &mut App,
    ) -> gpui::Task<Result<(), domain::AppCommandError>> {
        // A direct call, never retried: a second run would repeat what the app did.
        let p = self.provider.clone();
        let handle = crate::runtime::handle(cx);
        cx.background_spawn(async move {
            let run = async move {
                effects::run_app_command(&*p, &c, thread.as_ref(), &cmd, &text).await
            };
            match handle {
                Some(h) => h
                    .spawn(run)
                    .await
                    .unwrap_or(Err(domain::AppCommandError::NoAnswer)),
                None => run.await,
            }
        })
    }

    fn run_slash(
        &mut self,
        cmd: domain::SlashCommand,
        here: &ConversationId,
        text: Option<String>,
        cx: &mut App,
    ) -> Result<(), domain::SlashError> {
        let action =
            domain::slash_to_input(cmd, &self.state, components::now(cx).as_second(), here)?;
        let mut input = match action {
            domain::SlashAction::Apply(input) => input,
            domain::SlashAction::Message { to, text: plain } => {
                // The composer encodes the text the way a sent message is; without it, as typed.
                let text = text.or(plain);
                self.defer_to(cx, move |s, cx| s.message_to(to, text, cx));
                return Ok(());
            }
        };
        // `/me`: the composer's encoded text replaces the plain one.
        if let (Some(encoded), Input::SendMe { text: plain, .. }) = (text, &mut input) {
            *plain = Arc::from(encoded);
        }
        if let Input::AddReminder { when, due, .. } = &mut input
            && self.state.caps.reminders
        {
            *due = self.local_when(when, cx);
        }
        if let Input::AddReminder {
            text, when, user, ..
        } = &input
            && !self.state.caps.reminders
        {
            // No provider reminders: Parla keeps it, for the user alone.
            input = self
                .local_reminder(text, when, user.is_none(), cx)
                .ok_or(domain::SlashError::Usage(domain::REMIND_USAGE))?;
        }
        self.defer_to(cx, move |s, cx| s.apply(input, cx));
        Ok(())
    }

    fn send_later(&self, cx: &App) -> components::SendLaterConfig {
        self.send_later_settings(cx)
    }

    fn open_in_provider(&mut self, c: &ConversationId, cx: &mut App) {
        // The provider links messages, not conversations: the newest one opens the conversation.
        // The newest confirmed one: unconfirmed rows carry a local ts.
        let last = self
            .state
            .windows
            .get(c)
            .and_then(|w| w.newest_delivered_ts())
            .map(|ts| MessageId {
                conversation: c.clone(),
                ts: ts.clone(),
            });
        if let Some(url) = last.and_then(|id| self.provider.web_url(&id)) {
            cx.open_url(&url);
        }
    }
}

impl components::ChannelDetailsSource for WorkspaceSession {
    fn details_state(&self) -> &domain::WorkspaceState {
        &self.state
    }

    fn details_link(&self) -> Option<String> {
        self.conversation_web_url(self.selected()?)
    }

    fn details_conversation(&self) -> Option<&ConversationId> {
        self.selected()
    }

    fn details_message(&mut self, user: UserId, cx: &mut App) {
        components::TimelineSource::open_direct(self, user, cx)
    }

    fn details_profile(&mut self, user: UserId, cx: &mut App) {
        components::TimelineSource::open_profile(self, user, cx)
    }

    /// Remove from channel: the provider can, in a channel the user is in and
    /// that is not archived, for someone other than the user.
    fn details_can_remove(&self, user: &UserId) -> bool {
        self.state.caps.remove_member
            && self.state.self_user.as_ref() != Some(user)
            && self
                .selected()
                .and_then(|c| self.state.conversations.get(c))
                .is_some_and(|c| {
                    matches!(
                        c.kind,
                        domain::ConversationKind::Channel
                            | domain::ConversationKind::PrivateChannel
                    ) && c.is_member
                        && !c.is_archived
                })
    }

    /// The provider lists a channel's members for the invite picker
    /// (channel admin); the same list fills the Members tab.
    fn details_can_list_members(&self) -> bool {
        self.can_admin()
            && self
                .selected()
                .and_then(|c| self.state.conversations.get(c))
                .is_some_and(|c| {
                    matches!(
                        c.kind,
                        domain::ConversationKind::Channel
                            | domain::ConversationKind::PrivateChannel
                    )
                })
    }

    fn details_load_members(&mut self, cx: &mut App) {
        let Some(c) = self.selected().cloned() else {
            return;
        };
        self.defer_to(cx, move |s, cx| {
            s.run_load(domain::Load::ConversationMembers(c), cx)
        });
    }

    fn details_content(&self) -> std::sync::Arc<dyn domain::ContentParser> {
        components::TimelineSource::content(self)
    }

    fn details_can_admin(&self) -> bool {
        self.can_admin()
            && self
                .selected()
                .and_then(|c| self.state.conversations.get(c))
                .is_some_and(|c| {
                    matches!(
                        c.kind,
                        domain::ConversationKind::Channel
                            | domain::ConversationKind::PrivateChannel
                    ) && c.is_member
                        && !c.is_archived
                })
    }
}

/// Single-member changes the People directory can patch from.
const MEMBER_LOG: usize = 256;

impl WorkspaceSession {
    /// Whether notifications are paused now: the titlebar's bell is crossed
    /// out. The same rule the sidebar and the pause menu use.
    pub fn notifications_paused(&self, now: i64) -> bool {
        self.provider.capabilities().dnd
            && self
                .state
                .self_user
                .as_ref()
                .and_then(|me| self.state.dnd.get(me))
                .is_some_and(|status| status.active(now))
    }

    /// Bumps the members revision; a change to one known member is logged so
    /// the People directory patches that entry instead of rebuilding.
    fn log_member_change(&mut self, single: bool) {
        self.members_rev += 1;
        match self.member_touch.clone().filter(|_| single) {
            Some(u) => {
                self.member_log.push_back((self.members_rev, u));
                if self.member_log.len() > MEMBER_LOG
                    && let Some((rev, _)) = self.member_log.pop_front()
                {
                    self.member_log_floor = rev;
                }
            }
            None => {
                self.member_log.clear();
                self.member_log_floor = self.members_rev;
            }
        }
    }

    /// The people the open People directory asked to watch (a test hook).
    pub fn directory_watch(&self) -> &[UserId] {
        &self.directory_people
    }

    /// The People directory closed: its cards are no longer watched.
    pub fn clear_directory_watch(&mut self, cx: &mut Context<Self>) {
        if !self.directory_people.is_empty() {
            self.directory_people.clear();
            self.sync_presence_watch(cx);
        }
    }

    /// Fetches the picked GIF into the upload temp dir, then stages or sends it.
    /// A failure shows the app's file notice and sends nothing.
    fn download_gif(
        &mut self,
        c: ConversationId,
        thread: Option<MessageTs>,
        url: String,
        name: String,
        send: bool,
        cx: &mut Context<Self>,
    ) {
        let dir = self.upload_temp_dir();
        let ext = gif_extension(&url);
        self.file_making(&c);
        let lost = c.clone();
        self.run_or(
            cx,
            async move {
                let bytes = crate::media::fetch_web_bytes(&url, GIF_UPLOAD_MAX_BYTES).await?;
                if bytes.len() as u64 > GIF_UPLOAD_MAX_BYTES {
                    return Err(GifFetchError::TooLarge);
                }
                std::fs::create_dir_all(&dir).map_err(|_| GifFetchError::Write)?;
                let path = dir.join(format!("{}.{ext}", uuid::Uuid::new_v4()));
                std::fs::write(&path, &bytes).map_err(|_| GifFetchError::Write)?;
                Ok(path)
            },
            move |s, result, cx| {
                s.file_made(&c);
                match result {
                    Ok(path) => {
                        let then = if send {
                            crate::files::Adopt::Send { text: None }
                        } else {
                            crate::files::Adopt::Stage
                        };
                        s.adopt_upload(c, thread, path, name, then, cx)
                    }
                    Err(e) => {
                        crate::log::warn(match e {
                            GifFetchError::TooLarge => "gif upload: over the size limit",
                            GifFetchError::Network => "gif upload: download failed",
                            GifFetchError::Write => "gif upload: cannot write the temp file",
                        });
                        s.file_error(i18n::LocalizedText::new("parla", "gif-upload-failed"), cx);
                    }
                }
            },
            move |s, _| s.file_made(&lost),
        );
    }
}

impl components::PeopleSource for WorkspaceSession {
    fn people_state(&self) -> &domain::WorkspaceState {
        &self.state
    }

    fn members_revision(&self) -> u64 {
        self.members_rev
    }

    fn members_changed_since(&self, since: u64) -> Option<Vec<UserId>> {
        (since >= self.member_log_floor).then(|| {
            self.member_log
                .iter()
                .filter(|(rev, _)| *rev > since)
                .map(|(_, u)| u.clone())
                .collect()
        })
    }

    fn clock(&self, cx: &App) -> settings::Clock {
        self.settings(cx).messages.clock
    }

    fn watch_people(&mut self, people: Vec<UserId>, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            if s.directory_people != people {
                s.directory_people = people;
                s.sync_presence_watch(cx);
            }
        });
    }
}

impl components::GroupSource for WorkspaceSession {
    fn group_state(&self) -> &domain::WorkspaceState {
        &self.state
    }

    fn members_revision(&self) -> u64 {
        self.members_rev
    }
}

impl components::ProfileSource for WorkspaceSession {
    fn profile(&self, u: &UserId) -> Option<&domain::Profile> {
        self.state.profiles.get(u)
    }

    fn member(&self, u: &UserId) -> Option<&domain::Member> {
        self.state.members.get(u)
    }

    fn dnd(&self, u: &UserId) -> Option<&domain::DndStatus> {
        self.state.dnd.get(u)
    }

    fn in_live_call(&self, u: &UserId) -> bool {
        self.state.in_live_call.contains(u)
    }

    fn shown_profile(&self) -> Option<&UserId> {
        self.state.open_profile.as_ref()
    }

    fn profile_failed(&self, u: &UserId) -> bool {
        self.state.profile_load_failed(u)
    }

    fn retry_profile(&mut self, u: &UserId, cx: &mut App) {
        let u = u.clone();
        self.defer_to(cx, move |s, cx| {
            if s.state.profile_load_failed(&u) {
                s.apply(Input::OpenProfile(u), cx);
                cx.notify();
            }
        });
    }

    fn is_own(&self, u: &UserId) -> bool {
        self.state.self_user.as_ref() == Some(u)
    }

    fn own_presence(&self) -> Option<domain::PresenceSetting> {
        self.state.presence_setting
    }

    fn has_dm(&self, u: &UserId) -> bool {
        self.state
            .conversations
            .values()
            .any(|c| c.kind == domain::ConversationKind::Direct && c.peer.as_ref() == Some(u))
    }

    fn open_dm(&mut self, u: &UserId, cx: &mut App) {
        let u = u.clone();
        self.defer_to(cx, move |s, cx| s.open_direct_now(u, cx));
    }

    fn can_call(&self, u: &UserId) -> bool {
        self.state.caps.live_calls && components::ProfileSource::has_dm(self, u)
    }

    fn call_with(&mut self, u: &UserId, cx: &mut App) {
        let dm = self
            .state
            .conversations
            .values()
            .find(|c| c.kind == domain::ConversationKind::Direct && c.peer.as_ref() == Some(u))
            .map(|c| c.id.clone());
        if let Some(c) = dm {
            components::LiveCallSource::join_live_call(self, c, cx);
        }
    }

    fn close_profile(&mut self, cx: &mut App) {
        self.defer_to(cx, WorkspaceSession::hide_profile);
    }

    fn set_status(&mut self, st: Option<domain::Status>, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.apply(Input::SetStatus(st), cx));
    }

    fn set_presence(&mut self, p: domain::PresenceSetting, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.apply(Input::SetPresence(p), cx));
    }

    fn presence(&self, u: &UserId) -> Option<bool> {
        self.state.presence.get(u).copied()
    }

    fn can_open_dm(&self) -> bool {
        self.provider.capabilities().open_direct
    }

    fn can_set_status(&self) -> bool {
        self.provider.capabilities().status
    }

    fn can_set_presence(&self) -> bool {
        self.provider.capabilities().presence
    }

    fn clock(&self, cx: &App) -> settings::Clock {
        self.settings(cx).messages.clock
    }

    fn own_profile(&self) -> Option<&domain::Profile> {
        self.state.profiles.get(self.state.self_user.as_ref()?)
    }

    fn can_edit_profile(&self) -> bool {
        self.provider.capabilities().profile_edit
    }

    fn can_set_photo(&self) -> bool {
        self.provider.capabilities().profile_photo
    }

    fn profile_saving(&self) -> bool {
        self.state.profile_saving()
    }

    fn photo_busy(&self) -> bool {
        self.state.photo_busy()
    }

    fn profile_write_failed(&self) -> Option<domain::ProfileWriteKind> {
        self.state.profile_write_failed()
    }

    fn profile_field_defs(&self) -> Option<&[domain::ProfileFieldDef]> {
        self.state.profile_field_defs()
    }

    fn profile_field_defs_failed(&self) -> bool {
        self.state.profile_field_defs_failed()
    }

    fn edit_profile(&mut self, cx: &mut App) {
        self.defer_to(cx, |s, cx| s.apply(Input::EditProfile, cx));
    }

    fn save_profile(&mut self, e: domain::ProfileEdit, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.apply(Input::SaveProfile(e), cx));
    }

    fn set_photo(&mut self, path: std::path::PathBuf, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.apply(Input::SetPhoto(path), cx));
    }

    fn remove_photo(&mut self, cx: &mut App) {
        self.defer_to(cx, |s, cx| s.apply(Input::RemovePhoto, cx));
    }
}

impl ThreadSource for WorkspaceSession {
    fn thread(&self, root: &MessageId) -> Option<&domain::ThreadWindow> {
        self.state.threads.get(root)
    }

    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }

    fn capabilities(&self) -> &Capabilities {
        self.provider.capabilities()
    }

    fn open_thread(&mut self, root: MessageId, cx: &mut App) {
        // Read now: the flag is gone when the deferred open runs.
        let held = self.opens_held;
        self.defer_to(cx, move |s, cx| match held {
            true => s.apply(Input::OpenThreadHeld(root), cx),
            false => WorkspaceSession::open_thread(s, root, cx),
        });
    }

    fn close_thread(&mut self, root: MessageId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| WorkspaceSession::close_thread(s, root, cx));
    }

    fn replies_failed(&self, root: &MessageId) -> bool {
        WorkspaceSession::replies_failed(self, root)
    }

    fn retry_replies(&mut self, root: MessageId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            WorkspaceSession::retry_replies(s, root, cx)
        });
    }

    fn reply(&mut self, root: MessageId, text: String, broadcast: bool, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            WorkspaceSession::reply(s, root, text, broadcast, cx)
        });
    }

    fn react(&mut self, id: MessageId, emoji: EmojiRef, add: bool, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            WorkspaceSession::react(s, id, emoji, add, cx)
        });
    }

    fn thread_follow(&self, root: &MessageId) -> Option<bool> {
        self.state
            .caps
            .thread_follow
            .then(|| self.state.thread_followed(root))
    }

    fn set_thread_followed(&mut self, root: MessageId, follow: bool, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            s.apply(Input::SetThreadFollowed { root, follow }, cx)
        });
    }
    fn custom_emoji_image(&self, shortcode: &str) -> Option<domain::ImageRef> {
        self.state
            .custom_emoji
            .get(shortcode)
            .map(|e| e.image.clone())
    }
}

/// Largest GIF the app downloads to upload (20 MB).
pub(crate) const GIF_UPLOAD_MAX_BYTES: u64 = 20 * 1024 * 1024;

/// Why a GIF download for an upload did not produce a file. Deliberately
/// carries no URL: the URL can name the provider and its key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GifFetchError {
    Network,
    TooLarge,
    Write,
}

/// The timeline's lookups, for a notification body's mentions.
impl domain::notify::NotifyNames for WorkspaceSession {
    fn user(&self, id: &domain::UserId) -> Option<Arc<str>> {
        self.state
            .members
            .get(id)
            .and_then(components::sidebar::best_name)
    }
    fn conversation(&self, id: &ConversationId) -> Option<Arc<str>> {
        self.state.conversations.get(id).map(|c| c.name.clone())
    }
    fn group(&self, id: &str) -> Option<Arc<str>> {
        self.state.user_groups.get(id).map(|g| g.handle.clone())
    }
}

impl From<::media::MediaError> for GifFetchError {
    fn from(e: ::media::MediaError) -> Self {
        match e {
            ::media::MediaError::TooLarge => Self::TooLarge,
            _ => Self::Network,
        }
    }
}

/// True when `url` is https and its host is one the enabled providers talk to.
fn gif_url_allowed(url: &str, hosts: &[String]) -> bool {
    let Ok(url) = url::Url::parse(url) else {
        return false;
    };
    if url.scheme() != "https" {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    // The plugin host's rule: ignores case and one trailing dot, and honours `*.name`.
    hosts
        .iter()
        .any(|h| client_plugin_host::caps::host_matches(h, host))
}

/// The hosts of the enabled, bundled providers.
fn gif_upload_hosts(s: &settings::Settings, cx: &App) -> Vec<String> {
    let Some(manager) = cx.try_global::<crate::plugins::PluginManager>() else {
        return Vec::new();
    };
    manager
        .providers_cached(&s.gifs, &s.plugins)
        .into_iter()
        .filter(|p| p.state == crate::plugins::ProviderState::Ready)
        .flat_map(|p| p.hosts)
        .collect()
}

/// The file name an uploaded GIF gets: the title made safe, with the
/// rendition's extension (`.gif` when there is none or it is unknown).
fn gif_file_name(title: &str, url: &str) -> String {
    let ext = gif_extension(url);
    let cleaned: String = title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.') {
                c
            } else {
                ' '
            }
        })
        .collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    let mut base: String = words.join(" ").chars().take(80).collect();
    base = base.trim_matches([' ', '.']).to_string();
    if base.is_empty() {
        base = "gif".to_string();
    }
    if !base.to_ascii_lowercase().ends_with(&format!(".{ext}")) {
        base.push('.');
        base.push_str(ext);
    }
    base
}

/// The extension of the rendition, from its URL path; unknown means `.gif`.
fn gif_extension(url: &str) -> &'static str {
    let Ok(url) = url::Url::parse(url) else {
        return "gif";
    };
    match url
        .path()
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("gif") => "gif",
        Some("mp4") => "mp4",
        Some("webp") => "webp",
        Some("png") => "png",
        Some("jpg" | "jpeg") => "jpg",
        _ => "gif",
    }
}

/// Channels per page of the channel browser.
const BROWSE_PAGE: u32 = 50;

/// People the quick switcher asks the provider for, per query.
const FOUND_PEOPLE: u32 = 20;

/// Reads what `sqlite` holds of the kinds in `loaded`. A kind that was not
/// loaded, or fails to read, is `None`: an unread kind is never treated as
/// empty.
async fn read_disk_rows(
    sqlite: &SqliteStore,
    ws: &settings::WorkspaceKey,
    loaded: DiskLoaded,
    local_reminders: bool,
) -> DiskRows {
    let st: Arc<dyn Store> = Arc::new(sqlite.clone());
    DiskRows {
        outbox: match loaded.outbox {
            true => st.outbox(ws).await.ok(),
            false => None,
        },
        schedules: match loaded.schedules {
            true => st.local_schedules(ws).await.ok(),
            false => None,
        },
        reminders: match loaded.reminders && local_reminders {
            true => st.local_reminders(ws).await.ok(),
            false => None,
        },
        drafts: match loaded.drafts {
            true => st.drafts(ws).await.ok(),
            false => None,
        },
    }
}

/// What a reopened store holds of the rows memory keeps the newer copy of.
#[derive(Default)]
struct DiskRows {
    outbox: Option<Vec<domain::OutboxItem>>,
    schedules: Option<Vec<domain::LocalSchedule>>,
    reminders: Option<Vec<domain::Reminder>>,
    drafts: Option<Vec<store::Draft>>,
}

/// The kinds of local rows read successfully from the session's own store
/// (never the memory stand-in of an unopened cache).
#[derive(Clone, Copy, Default)]
pub(crate) struct DiskLoaded {
    pub(crate) outbox: bool,
    pub(crate) schedules: bool,
    pub(crate) reminders: bool,
    pub(crate) drafts: bool,
}

/// What the persist task takes, in order: a write, or the read of what is
/// stored (answered once every earlier write is queued, `None` on a failure).
enum PersistItem {
    Op(settings::WorkspaceKey, Box<domain::PersistOp>),
    Latest(
        settings::WorkspaceKey,
        futures::channel::oneshot::Sender<Option<HashMap<ConversationId, MessageTs>>>,
    ),
}

/// Disk rows memory no longer has: they are deleted when the store is adopted.
#[derive(Default)]
struct Stale {
    outbox: Vec<ClientMsgId>,
    schedules: Vec<domain::ScheduleId>,
    reminders: Vec<domain::ReminderId>,
    drafts: Vec<DraftKey>,
}

/// A draft, sidebar fold or outbox write for `WorkspaceSession::queue_write`.
pub(crate) enum StoreWrite {
    Draft {
        ws: settings::WorkspaceKey,
        key: DraftKey,
        body: Option<domain::ComposedText>,
        edited: i64,
        /// Signalled once the store answered (also on failure).
        done: futures::channel::oneshot::Sender<()>,
    },
    Fold {
        ws: settings::WorkspaceKey,
        section: String,
        collapsed: bool,
    },
    Outbox {
        ws: settings::WorkspaceKey,
        op: OutboxOp,
    },
    LastOpen {
        ws: settings::WorkspaceKey,
        conversation: Option<ConversationId>,
    },
    /// Writes nothing: signalled once every write queued before it is done.
    Flush {
        done: futures::channel::oneshot::Sender<()>,
    },
}

impl StoreWrite {
    /// Calls the store now (which queues the write) and returns the wait for
    /// its result.
    fn start<'a>(self, st: &'a dyn Store) -> futures::future::BoxFuture<'a, ()> {
        use futures::FutureExt as _;
        match self {
            StoreWrite::Draft {
                ws,
                key,
                body,
                edited,
                done,
            } => {
                let r = st.draft_put(&ws, key, body, edited);
                async move {
                    if let Err(e) = r.await {
                        crate::log::warn(&format!("draft save failed: {e}"));
                    }
                    let _ = done.send(());
                }
                .boxed()
            }
            StoreWrite::Fold {
                ws,
                section,
                collapsed,
            } => {
                let r = st.sidebar_collapsed_put(&ws, section, collapsed);
                async move {
                    if r.await.is_err() {
                        crate::log::warn("sidebar section save failed");
                    }
                }
                .boxed()
            }
            StoreWrite::LastOpen { ws, conversation } => {
                let r = st.last_open_put(&ws, conversation);
                async move {
                    let _ = r.await;
                }
                .boxed()
            }
            StoreWrite::Flush { done } => async move {
                let _ = done.send(());
            }
            .boxed(),
            StoreWrite::Outbox { ws, op } => {
                let kind = match &op {
                    OutboxOp::Put(_) => "put",
                    OutboxOp::Remove(_) => "remove",
                };
                let r = match op {
                    OutboxOp::Put(i) => st.outbox_put(&ws, i),
                    OutboxOp::Remove(id) => st.outbox_remove(&ws, &id),
                };
                async move {
                    if let Err(e) = r.await {
                        crate::log::warn(&format!("outbox write failed: {kind}: {e}"));
                    }
                }
                .boxed()
            }
        }
    }
}

#[cfg(test)]
mod gif_upload_tests {
    use super::*;

    #[test]
    fn the_file_name_uses_the_title_and_the_rendition_extension() {
        assert_eq!(
            gif_file_name(
                "Excited cat GIF!",
                "https://media.giphy.com/media/x/giphy.gif"
            ),
            "Excited cat GIF.gif"
        );
        assert_eq!(
            gif_file_name("dancing   dog", "https://static.klipy.com/x/clip.mp4?x=1"),
            "dancing dog.mp4"
        );
        // A title that already names the extension is not doubled.
        assert_eq!(
            gif_file_name("party.gif", "https://media.giphy.com/x/giphy.gif"),
            "party.gif"
        );
        // No usable title, no usable extension.
        assert_eq!(
            gif_file_name("///", "https://media.giphy.com/x/no-ext"),
            "gif.gif"
        );
        assert_eq!(
            gif_file_name(&"a".repeat(200), "https://media.giphy.com/x/giphy.gif"),
            format!("{}.gif", "a".repeat(80))
        );
    }

    #[test]
    fn only_https_urls_on_a_provider_host_are_allowed() {
        let hosts = vec![
            "media.giphy.com".to_string(),
            "static.klipy.com".to_string(),
        ];
        assert!(gif_url_allowed(
            "https://media.giphy.com/media/x/giphy.gif",
            &hosts
        ));
        assert!(gif_url_allowed(
            "https://MEDIA.GIPHY.COM/media/x/giphy.gif",
            &hosts
        ));
        assert!(!gif_url_allowed(
            "http://media.giphy.com/media/x/giphy.gif",
            &hosts
        ));
        assert!(!gif_url_allowed("https://evil.example/media/x.gif", &hosts));
        assert!(!gif_url_allowed(
            "https://media.giphy.com.evil.example/x.gif",
            &hosts
        ));
        assert!(!gif_url_allowed(
            "https://media.giphy.com@evil.example/x.gif",
            &hosts
        ));
        assert!(!gif_url_allowed("not a url", &hosts));
        assert!(gif_url_allowed(
            "https://media.giphy.com./media/x/giphy.gif",
            &hosts
        ));
        let wild = vec!["*.example.org".to_string()];
        assert!(gif_url_allowed("https://a.example.org/x.gif", &wild));
        assert!(!gif_url_allowed("https://example.org/x.gif", &wild));
    }

    #[test]
    fn the_upload_cap_is_twenty_megabytes() {
        assert_eq!(GIF_UPLOAD_MAX_BYTES, 20 * 1024 * 1024);
    }
}

#[cfg(test)]
mod conversations_digest_tests {
    use super::*;
    use domain::test_support::{cid, conv, uid};

    fn state() -> domain::WorkspaceState {
        let mut s = domain::WorkspaceState::new(settings::WorkspaceKey::new("fake", "w1"), 100);
        for (id, name) in [("C1", "general"), ("G1", "group")] {
            s.conversations.insert(cid(id), conv(id, name));
        }
        s.conversations.get_mut(&cid("G1")).unwrap().kind = domain::ConversationKind::Group;
        s
    }

    #[test]
    fn only_what_a_timeline_reads_moves_the_digest() {
        let mut s = state();
        let base = conversations_digest(&s);
        // The people of a channel are not read by a timeline.
        s.conversations.get_mut(&cid("C1")).unwrap().member_ids = Arc::from(vec![uid("u2")]);
        assert_eq!(conversations_digest(&s), base);
        // The people of a group are (its intro lists them), in order.
        s.conversations.get_mut(&cid("G1")).unwrap().member_ids =
            Arc::from(vec![uid("u2"), uid("u3")]);
        let ab = conversations_digest(&s);
        assert_ne!(ab, base);
        s.conversations.get_mut(&cid("G1")).unwrap().member_ids =
            Arc::from(vec![uid("u3"), uid("u2")]);
        assert_ne!(conversations_digest(&s), ab, "the sequence counts");
        // A name is read for every conversation.
        s.conversations.get_mut(&cid("C1")).unwrap().name = Arc::from("renamed");
        assert_ne!(conversations_digest(&s), ab);
    }
}

#[cfg(test)]
mod client_id_tests {
    #[test]
    fn client_ids_are_lowercase_uuid_v4_and_distinct() {
        let (a, b) = (super::new_uuid(), super::new_uuid());
        assert_ne!(a, b);
        let p = uuid::Uuid::parse_str(&a).expect("a uuid");
        assert_eq!(p.get_version_num(), 4);
        assert_eq!(a, a.to_lowercase());
        assert_eq!(a.len(), 36);
    }
}
