//! The signed-in session: one workspace's state (the shared reducer), its
//! provider and what the views read. The same reducer as the desktop app runs
//! here, so the channel list, history, live messages and sending behave the
//! same; the effects the web client has no view for yet are dropped. LiveCalls
//! and rings are kept when a call port is installed (see [`crate::call`]).

mod attach;
mod calls;
mod catch_up;
mod composer;
mod direct;
mod effects;
mod emoji;
mod files;
mod live_calls;
mod message_actions;
mod notify;
mod presence;
mod search;
pub use search::SEARCH_KEPT;
mod sidebar;
mod store;
mod threads;
pub use threads::THREAD_DRAFTS_MAX;
mod timeline;
mod timers;
mod typing;
mod unread;
mod webinar;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use components::{
    ComposerSource, MemberIndex, SidebarRow, SidebarSection, SidebarSource, TimelineSource,
    build_rows_sections,
};
use domain::{
    Capabilities, ChatProvider, ClientMsgId, Conversation, ConversationId, EmojiRef, Input, Member,
    MessageId, MessageTs, MessageWindow, ProviderEvent, UserId, WorkspaceState, reduce,
};
use gpui::{App, Context, EventEmitter, SharedString, WeakEntity};
use settings::SidebarSettings;

use futures::{FutureExt as _, StreamExt as _};

use crate::call::{CallId, CallReport, CallReporter, CallState, SharedPort, StageRect, VideoTile};

use domain::HISTORY_PAGE;
/// Messages the timeline holds.
const EVENT_BATCH: usize = 64;
const WINDOW: usize = 200;

/// What the session tells the window around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionEvent {
    /// A conversation was picked (also when it was open already: the address
    /// bar is put back on it).
    Opened(ConversationId),
    /// The server ended the session for good (the tokens are dead).
    Ended,
    /// Open was pressed on the card of the call the user is in.
    FocusCall,
    /// Reload was pressed on the new version's offer; `anyway` once the user
    /// was told what it discards.
    Reload { anyway: bool },
}

pub struct WebSession {
    this: WeakEntity<Self>,
    provider: Arc<dyn ChatProvider>,
    /// The provider's wire markup for what the composer sends.
    encoder: Arc<dyn domain::ContentEncoder>,
    /// The provider's markup reader: the timeline, the thread panel and the
    /// text of a notification.
    parser: Arc<dyn domain::ContentParser>,
    /// The first bootstrap landed: the conversation list is known.
    ready: bool,
    state: WorkspaceState,
    /// What the views may offer: what the web client has a view for.
    caps: Capabilities,
    selected: Option<ConversationId>,
    sidebar: SidebarSettings,
    /// "Show more" was pressed: every direct message is listed.
    dms_expanded: bool,
    /// The sections folded away, kept by the store, and the ones toggled here
    /// (the store's answer does not undo them).
    collapsed: BTreeSet<SidebarSection>,
    folded_here: BTreeSet<SidebarSection>,
    history_failed: HashSet<ConversationId>,
    history_pending: HashSet<ConversationId>,
    loading_older: HashSet<ConversationId>,
    /// The call module; without one no call capability is offered.
    port: Option<SharedPort>,
    /// The user's own call (joining, in it or failed); a ring is read from the
    /// reducer state.
    call: CallState,
    /// The one-shot for the ring's deadline; exists only while it rings.
    ring_timer: Option<gpui::Task<()>>,
    /// The last call id handed out; each join gets the next.
    last_call: u64,
    /// The call the state above is about; a stale report or join answer names
    /// another and is dropped.
    call_id: Option<CallId>,
    /// The port was handed the call (so it is the port's to leave).
    handed: bool,
    /// The video on the call's stage, one per tile; the shell reserves a row
    /// for it while it is not empty.
    call_video: Vec<VideoTile>,
    /// Where the page was last told the video goes.
    stage_rect: Option<StageRect>,
    /// The live_call the call joined, when the reducer knew it.
    joined_live_call: Option<domain::LiveCallId>,
    /// The server's id of the call the join answered, for its guest link.
    call_remote: Option<Arc<str>>,
    /// Where the call's guest link is.
    guest_link: crate::call::GuestLink,
    /// The made guest link, held for the copy click (a secret: never logged,
    /// wiped on drop, dropped with the call).
    guest_secret: Option<domain::SecretText>,
    /// The user's role in the webinar they are in; `None` in a meeting. An
    /// attendee has no microphone or camera, and only a host makes guest links.
    call_role: Option<domain::CallRole>,
    /// The user was brought on stage and did not close the line that says so.
    on_stage_note: bool,
    /// Follows the webinar's signals; dropped with the call.
    call_signals: Option<gpui::Task<()>>,
    webinar: webinar::Webinar,
    /// The live_call of the ring a join is answering, read before the reducer
    /// takes the ring (it is gone when `OpenLiveCall` runs).
    answered_ring: Option<domain::LiveCallId>,
    /// Read-marker requests on the wire, coalesced per conversation.
    mark_read: domain::MarkReadQueue,
    /// The one typing expiry timer.
    typing_wake: timers::TypingWake,
    /// The conversation list moved: the people on screen are looked at again.
    people_dirty: bool,
    /// The person whose direct message the switcher asked for, until the
    /// provider answers; the conversation opens when it does.
    pending_direct: Option<UserId>,
    /// What is kept between sessions (see `store`): the store itself, the one
    /// ordered writer to it, and the saved drafts.
    store: Arc<dyn ::store::Store>,
    writer: ::effects::Writer,
    /// The outbox and drafts were asked of the store (once per session).
    kept_loaded: bool,
    /// The conversations the cache painted, until the first bootstrap tells
    /// which of them the server still lists.
    painted: HashSet<ConversationId>,
    /// Where each conversation's catch-up starts: the newest message the
    /// store held when this session began, min-merged (see `catch_up`).
    catch_up_from: HashMap<ConversationId, MessageTs>,
    /// The planned jobs and their one runner (`closed` clears it).
    catch_up_queue: ::effects::catch_up::CatchUpQueue,
    /// Reads of what is stored (the starts) not answered yet: the catch-up is
    /// planned once none is, so a start can never be missed.
    starts_pending: usize,
    /// The read queued when the socket went down is unanswered (a repeated
    /// event queues no second one).
    disconnect_read: bool,
    /// The server's counts, answered while a read of the starts was pending:
    /// the catch-up is planned with them once none is.
    counts_held: Option<Vec<domain::ConversationCounts>>,
    /// Counts requests made so far, plus one for each reconnect: an answer to
    /// an earlier generation still shows its badges (while no newer answer
    /// was applied) but plans nothing (its `latest` may predate the starts a
    /// reconnect read since).
    counts_gen: u64,
    /// The generation whose badges were applied last; an older answer landing
    /// after it changes nothing.
    counts_applied: u64,
    /// No counts have answered for this connection yet.
    counts_awaited: bool,
    /// The counts of this connection are in and caught up with: what changes
    /// now is news (`SidebarSource::synced`).
    synced: bool,
    drafts: HashMap<domain::DraftKey, (domain::ComposedText, i64)>,
    /// Drafts saved or deleted this session: a store read answering later
    /// does not bring them back.
    drafts_touched: HashSet<domain::DraftKey>,
    /// The saved drafts were read (or the read failed).
    drafts_loaded: bool,
    /// Signed out: nothing is written to the store and no read of it lands.
    closed: bool,
    /// The store outlives the tab (false: memory).
    durable: bool,
    /// Threads whose replies are being fetched, and those that failed.
    replies_pending: HashSet<MessageId>,
    replies_failed: HashSet<MessageId>,
    /// Unsent thread replies, oldest first (bounded; see `set_thread_draft`).
    thread_drafts: Vec<(MessageId, domain::ComposedText)>,
    /// Thumbnails, viewer requests and downloads.
    files: files::Files,
    /// The page's notifier and the live post it decides on.
    notify: notify::NotifyState,
    /// Emoji used in this session, newest first (bounded, see `emoji.rs`).
    recent_emoji: Vec<EmojiRef>,
    /// Queries the user opened a hit with, newest first (mirrors the store,
    /// at most `::store::RECENT_SEARCH_CAP`).
    recent_searches: Vec<Arc<str>>,
    /// The custom emoji load: how many were asked for, and the one in flight.
    emoji_wanted: u64,
    emoji_inflight: Option<u64>,
    /// The search the panel shows (see `search`).
    search: search::Search,
    /// Files staged on drafts, as bytes in memory.
    attach: attach::Attach,
}

/// The capabilities the web client offers: no panel exists yet for the rest.
/// The call ones need a call port to act on them.
fn offered(p: &Capabilities, port: bool) -> Capabilities {
    Capabilities {
        edit: p.edit,
        delete: p.delete,
        delete_files: p.delete_files,
        open_direct: p.open_direct,
        presence: p.presence,
        presence_watch: p.presence_watch,
        typing: p.typing,
        threads: p.threads,
        // The picker and the messages draw the workspace's own emoji.
        custom_emoji: p.custom_emoji,
        // Following needs the thread panel that shows it.
        thread_follow: p.threads && p.thread_follow,
        read_state: p.read_state,
        // Viewing, downloading and attaching.
        files: p.files,
        // The panel searches on the server: there is no index on the device.
        search: p.search,
        search_sorts: if p.search { p.search_sorts } else { &[] },
        live_calls: port && p.live_calls,
        relay_calls: port && p.relay_calls,
        call_e2ee: port && p.call_e2ee,
        // Webinars are relay calls with a stage: they need the same module.
        call_webinars: port && p.call_webinars && p.relay_calls && p.call_e2ee,
        call_guests: port && p.call_guests && p.relay_calls && p.call_e2ee,
        ..Capabilities::default()
    }
}

/// Ring events: the call module's, ignored without a port.
fn is_ring_event(ev: &ProviderEvent) -> bool {
    matches!(
        ev,
        ProviderEvent::LiveCallRing { .. } | ProviderEvent::LiveCallRingCancelled { .. }
    )
}

fn client_id() -> ClientMsgId {
    let mut b = [0u8; 16];
    // A failure leaves zeroes: the clock below still keeps the id apart.
    let _ = getrandom::fill(&mut b);
    ClientMsgId(Arc::from(
        b.iter().map(|x| format!("{x:02x}")).collect::<String>(),
    ))
}

fn now_pair(cx: &App) -> (MessageTs, i64) {
    let us = components::now(cx).as_microsecond();
    let ts = MessageTs(Arc::from(format!(
        "{}.{:06}",
        us.div_euclid(1_000_000),
        us.rem_euclid(1_000_000)
    )));
    (ts, us.div_euclid(1000))
}

impl EventEmitter<SessionEvent> for WebSession {}

impl Drop for WebSession {
    /// A backstop for the port only: the provider cannot be told from here
    /// (see `teardown`).
    fn drop(&mut self) {
        self.forget_call();
    }
}

impl WebSession {
    /// Starts on `provider`: reads the bootstrap and follows its events.
    pub fn start(provider: Arc<dyn ChatProvider>, cx: &mut Context<Self>) -> Self {
        Self::start_with_port(provider, None, cx)
    }

    /// Starts with a call port: the live_call and call capabilities the provider
    /// has are offered and the port runs the calls.
    pub fn start_with_port(
        provider: Arc<dyn ChatProvider>,
        port: Option<SharedPort>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::start_with_store(
            provider,
            port,
            Arc::new(::store::MemoryStore::default()),
            cx,
        )
    }

    /// Starts keeping the outbox and the drafts in `store`. Several sessions
    /// of one workspace on one store see each other's unsent messages.
    pub fn start_with_store(
        provider: Arc<dyn ChatProvider>,
        port: Option<SharedPort>,
        store: Arc<dyn ::store::Store>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut state = WorkspaceState::new(provider.workspace().clone(), WINDOW);
        state.caps = offered(provider.capabilities(), port.is_some());
        if let Some(p) = &port {
            p.bind(CallReporter::new(cx));
        }
        let mut this = Self {
            this: cx.weak_entity(),
            caps: state.caps.clone(),
            provider,
            encoder: Arc::new(domain::PlainEncoder),
            parser: Arc::new(domain::PlainParser),
            ready: false,
            state,
            selected: None,
            sidebar: SidebarSettings::default(),
            dms_expanded: false,
            collapsed: BTreeSet::new(),
            folded_here: BTreeSet::new(),
            history_failed: HashSet::new(),
            history_pending: HashSet::new(),
            loading_older: HashSet::new(),
            port,
            call: CallState::Idle,
            ring_timer: None,
            last_call: 0,
            call_id: None,
            handed: false,
            call_video: Vec::new(),
            stage_rect: None,
            joined_live_call: None,
            call_remote: None,
            guest_link: crate::call::GuestLink::Idle,
            guest_secret: None,
            call_role: None,
            on_stage_note: false,
            call_signals: None,
            webinar: Default::default(),
            answered_ring: None,
            mark_read: domain::MarkReadQueue::default(),
            typing_wake: timers::TypingWake::default(),
            people_dirty: false,
            pending_direct: None,
            writer: Self::start_writer(store.clone(), cx),
            store,
            kept_loaded: false,
            painted: HashSet::new(),
            catch_up_from: HashMap::new(),
            catch_up_queue: Default::default(),
            starts_pending: 0,
            disconnect_read: false,
            counts_held: None,
            counts_gen: 0,
            counts_applied: 0,
            counts_awaited: true,
            synced: false,
            drafts: HashMap::new(),
            drafts_touched: HashSet::new(),
            drafts_loaded: false,
            closed: false,
            replies_pending: HashSet::new(),
            replies_failed: HashSet::new(),
            thread_drafts: Vec::new(),
            files: files::Files::new(),
            notify: notify::NotifyState::new(cx),
            recent_emoji: Vec::new(),
            recent_searches: Vec::new(),
            durable: true,
            emoji_wanted: 0,
            emoji_inflight: None,
            search: search::Search::default(),
            attach: attach::Attach::new(),
        };
        // Queued before the bootstrap: the cache paints first when it can.
        this.load_cache(cx);
        // Thumbnails and custom emoji pictures both load through this cache.
        if this.caps.files || this.caps.custom_emoji {
            files::install_cache(&this.provider, &this.provider.workspace().clone(), cx);
        }
        // Behind nothing: what the store holds is where each catch-up starts.
        this.read_starts(false, cx);
        this.bootstrap(cx);
        this.watch_clicks(cx);
        // A call starting or ending moves the new version's offer.
        cx.observe_self(crate::update::call_changed).detach();
        let mut events = this.provider.events();
        cx.spawn(async move |this, cx| {
            while let Some(ev) = events.next().await {
                // Whatever is already waiting goes in the same update.
                let mut batch = vec![ev];
                while batch.len() < EVENT_BATCH
                    && let Some(Some(more)) = events.next().now_or_never()
                {
                    batch.push(more);
                }
                let alive = this
                    .update(cx, |s, cx| {
                        s.clock(cx);
                        for ev in batch {
                            let again = matches!(ev, ProviderEvent::Connected { reconnect: true });
                            let ended = matches!(ev, ProviderEvent::SessionExpired);
                            if ended {
                                cx.emit(SessionEvent::Ended);
                            }
                            if matches!(ev, ProviderEvent::Disconnected) {
                                s.forget_direct(cx);
                                // Opening a conversation with the socket down
                                // stores its newest page: the hole below it
                                // starts where the store ends now.
                                s.read_starts(true, cx);
                            }
                            s.apply_input(Input::Provider(ev), cx);
                            if again {
                                // A server update restarts the server: the
                                // page may have changed too.
                                crate::update::check(cx);
                                // What came while the socket was away: the
                                // catch-up starts where the store ends, read
                                // before this connection's writes.
                                s.supersede_counts();
                                cx.notify();
                                s.read_starts(false, cx);
                                s.bootstrap(cx);
                                if let Some(c) = s.selected.clone() {
                                    // A window still painted from the store
                                    // is reconciled by this page too.
                                    s.refetch_kept(&c, cx);
                                    s.fetch_history(c, None, cx);
                                }
                            }
                        }
                        // One look at the people on screen per batch.
                        s.sync_presence_watch(cx);
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
        this
    }

    fn bootstrap(&self, cx: &mut Context<Self>) {
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let r = p.bootstrap().await;
            this.update(cx, |s, cx| match r {
                Ok(b) => {
                    let listed: HashSet<ConversationId> =
                        b.conversations.iter().map(|c| c.id.clone()).collect();
                    s.ready = true;
                    s.apply(Input::Bootstrapped(b), cx);
                    s.drop_unlisted(listed, cx);
                    s.load_counts(cx);
                    s.load_kept(cx);
                    if let Some(c) = s.selected.clone() {
                        s.refetch_kept(&c, cx);
                    }
                }
                Err(e) => {
                    log::warn!("bootstrap failed: {e}");
                    s.forget_direct(cx);
                    s.apply(Input::Provider(ProviderEvent::Disconnected), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Uses the provider's own wire markup for sent text (plain by default).
    pub fn set_encoder(&mut self, encoder: Arc<dyn domain::ContentEncoder>) {
        self.encoder = encoder;
    }

    /// Reads the provider's markup in messages and notification text (plain by
    /// default). Set before the views are built: parsed rows are cached.
    pub fn set_parser(&mut self, parser: Arc<dyn domain::ContentParser>) {
        self.parser = parser;
    }

    /// Whether the conversation list is known (the bootstrap landed).
    pub fn ready(&self) -> bool {
        self.ready
    }

    /// Whether the workspace lists `c`.
    pub fn knows(&self, c: &ConversationId) -> bool {
        self.state.conversations.contains_key(c)
    }

    pub fn state(&self) -> &WorkspaceState {
        &self.state
    }

    pub fn selected(&self) -> Option<&ConversationId> {
        self.selected.as_ref()
    }

    /// Whether the first history page of `c` is on its way.
    pub fn loading(&self, c: &ConversationId) -> bool {
        self.history_pending.contains(c)
    }

    /// Opens `c`: selects it and loads its newest messages.
    pub fn open(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        self.drop_staged_except(Some(&c));
        self.selected = Some(c.clone());
        self.people_dirty = true;
        // Going somewhere cancels a direct message still on its way.
        self.pending_direct = None;
        let blank = self.is_blank(&c);
        self.apply(Input::Open(c.clone()), cx);
        if blank {
            self.paint_from_store(c.clone(), cx);
        }
        self.refetch_kept(&c, cx);
        cx.emit(SessionEvent::Opened(c));
        cx.notify();
    }

    /// Shows the conversation of `id` at that message. The newest page is not
    /// loaded first: it would race the detached window the jump opens.
    pub fn open_at(&mut self, id: MessageId, cx: &mut Context<Self>) {
        let c = id.conversation.clone();
        self.drop_staged_except(Some(&c));
        self.selected = Some(c.clone());
        self.people_dirty = true;
        self.pending_direct = None;
        // What a reconnect refetches. The rest of opening (the newest page,
        // the read mark) belongs to the newest messages, not to a jump.
        self.state.opened = Some(c.clone());
        self.apply(Input::JumpTo(id), cx);
        cx.emit(SessionEvent::Opened(c));
        cx.notify();
    }

    /// Brings a message that may be far from the live end into view: the
    /// timeline scrolls to it and highlights it.
    pub fn jump(&mut self, id: MessageId, cx: &mut Context<Self>) {
        self.apply(Input::JumpTo(id), cx);
        cx.notify();
    }

    /// Leaves a detached window for the newest messages.
    pub fn jump_to_latest(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        self.apply(Input::JumpToLatest(c), cx);
        cx.notify();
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
        cx.notify();
    }

    /// Leaves the open conversation.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        // Leaving cancels a direct message still on its way, as opening does.
        let waiting = self.pending_direct.take().is_some();
        let was_open = self.selected.take().is_some();
        self.drop_staged_except(None);
        if was_open {
            // Nothing is on screen: nothing is read, and its peer is no
            // longer one of the people shown.
            self.people_dirty = true;
            self.apply(
                Input::Focus {
                    conversation: None,
                    at_bottom: false,
                    window_active: false,
                },
                cx,
            );
        }
        if was_open || waiting {
            cx.notify();
        }
    }

    /// Sends `text` to `c`.
    pub fn send(&mut self, c: ConversationId, text: String, cx: &mut Context<Self>) {
        let (now, now_ms) = now_pair(cx);
        self.apply(
            Input::Send {
                conversation: c,
                text: Arc::from(text),
                thread: None,
                id: client_id(),
                now,
                now_ms,
            },
            cx,
        );
    }

    /// The reducer's clock moves once per batch of provider events: rings and
    /// typing read it, and it would go stale between the events that carry no
    /// time of their own. No timer: it only moves with an event.
    fn clock(&mut self, cx: &mut Context<Self>) {
        let unix = components::now(cx).as_second();
        let mono = web_time::Instant::now();
        for e in reduce(&mut self.state, Input::Clock { unix, mono }) {
            self.run_effect(e, cx);
        }
    }

    /// Feeds one input to the reducer (what a view or a test does).
    pub fn dispatch(&mut self, input: Input, cx: &mut Context<Self>) {
        self.apply(input, cx);
    }

    fn apply(&mut self, input: Input, cx: &mut Context<Self>) {
        self.apply_input(input, cx);
        self.sync_presence_watch(cx);
    }

    /// `apply` without looking at presence: a batch of events does that once.
    fn apply_input(&mut self, input: Input, cx: &mut Context<Self>) {
        // Rings belong to the call module: without a port there is none (the
        // live live_calls still reach the reducer, as the header's pill reads them).
        if self.port.is_none() && matches!(&input, Input::Provider(ev) if is_ring_event(ev)) {
            return;
        }
        self.note_live_post(&input);
        self.answered_ring = match &input {
            Input::JoinLiveCall(c) => self
                .state
                .ring
                .as_ref()
                .filter(|r| r.conversation == *c)
                .map(|r| r.live_call.clone()),
            _ => None,
        };
        let ended = match &input {
            Input::Provider(ProviderEvent::LiveCallEnded {
                conversation, id, ..
            }) => Some((conversation.clone(), id.clone())),
            _ => None,
        };
        let listed = matches!(&input, Input::Loaded(Ok(domain::Loaded::LiveCalls(_))));
        for e in reduce(&mut self.state, input) {
            self.run_effect(e, cx);
        }
        self.answered_ring = None;
        self.sync_notify();
        // The live call of the call is over: the call is too.
        if let Some((c, id)) = ended
            && self.call.active() == Some(&c)
            && self.joined_live_call.as_ref().is_none_or(|h| *h == id)
        {
            self.finish_call(true, cx);
        }
        // The list of live live_calls no longer has it (it ended while offline).
        if listed
            && let Some(c) = self.call.active().cloned()
            && self
                .state
                .live_calls
                .get(&c)
                .is_none_or(|h| self.joined_live_call.as_ref().is_some_and(|id| *id != h.id))
        {
            self.finish_call(true, cx);
        }
        cx.notify();
    }
}
