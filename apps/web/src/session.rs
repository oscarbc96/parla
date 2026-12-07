//! The signed-in session: one workspace's state (the shared reducer), its
//! provider and what the views read. The same reducer as the desktop app runs
//! here, so the channel list, history, live messages and sending behave the
//! same; the effects the web client has no view for yet are dropped.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use components::{
    ComposerSource, MemberIndex, SidebarRow, SidebarSource, TimelineSource, build_rows_sections,
};
use domain::{
    Capabilities, ChatProvider, ClientMsgId, Conversation, ConversationId, EmojiRef, Input, Member,
    MessageId, MessageTs, MessageWindow, ProviderEvent, UserId, WorkspaceState, reduce,
};
use gpui::{App, Context, EventEmitter, SharedString, WeakEntity};
use settings::SidebarSettings;

use futures::StreamExt as _;

/// Messages asked for at a time.
const HISTORY_PAGE: u32 = 50;
/// Messages the timeline holds.
const WINDOW: usize = 200;

/// What the session tells the window around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionEvent {
    /// A conversation was picked (also when it was open already: the address
    /// bar is put back on it).
    Opened(ConversationId),
    /// The server ended the session for good (the tokens are dead).
    Ended,
}

pub struct WebSession {
    this: WeakEntity<Self>,
    provider: Arc<dyn ChatProvider>,
    /// The provider's wire markup for what the composer sends.
    encoder: Arc<dyn domain::ContentEncoder>,
    /// The first bootstrap landed: the conversation list is known.
    ready: bool,
    state: WorkspaceState,
    /// What the views may offer: what the web client has a view for.
    caps: Capabilities,
    selected: Option<ConversationId>,
    sidebar: SidebarSettings,
    history_failed: HashSet<ConversationId>,
    history_pending: HashSet<ConversationId>,
    loading_older: HashSet<ConversationId>,
}

/// The capabilities the web client offers: no panel exists yet for the rest.
fn offered(p: &Capabilities) -> Capabilities {
    Capabilities {
        edit: p.edit,
        delete: p.delete,
        presence: p.presence,
        read_state: p.read_state,
        ..Capabilities::default()
    }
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

impl WebSession {
    /// Starts on `provider`: reads the bootstrap and follows its events.
    pub fn start(provider: Arc<dyn ChatProvider>, cx: &mut Context<Self>) -> Self {
        let mut state = WorkspaceState::new(provider.workspace().clone(), WINDOW);
        state.caps = offered(provider.capabilities());
        let this = Self {
            this: cx.weak_entity(),
            caps: state.caps.clone(),
            provider,
            encoder: Arc::new(domain::PlainEncoder),
            ready: false,
            state,
            selected: None,
            sidebar: SidebarSettings::default(),
            history_failed: HashSet::new(),
            history_pending: HashSet::new(),
            loading_older: HashSet::new(),
        };
        this.bootstrap(cx);
        let mut events = this.provider.events();
        cx.spawn(async move |this, cx| {
            while let Some(ev) = events.next().await {
                let again = matches!(ev, ProviderEvent::Connected { reconnect: true });
                let ended = matches!(ev, ProviderEvent::SessionExpired);
                let alive = this
                    .update(cx, |s, cx| {
                        if ended {
                            cx.emit(SessionEvent::Ended);
                        }
                        s.apply(Input::Provider(ev), cx);
                        if again {
                            // What came while the socket was away.
                            s.bootstrap(cx);
                            if let Some(c) = s.selected.clone() {
                                s.fetch_history(c, None, cx);
                            }
                        }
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
                    s.ready = true;
                    s.apply(Input::Bootstrapped(b), cx)
                }
                Err(e) => {
                    log::warn!("bootstrap failed: {e}");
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
        self.selected = Some(c.clone());
        self.apply(Input::Open(c.clone()), cx);
        cx.emit(SessionEvent::Opened(c));
        cx.notify();
    }

    /// Leaves the open conversation.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.selected.take().is_some() {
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

    fn apply(&mut self, input: Input, cx: &mut Context<Self>) {
        for e in reduce(&mut self.state, input) {
            self.run_effect(e, cx);
        }
        cx.notify();
    }

    fn run_effect(&mut self, e: domain::Effect, cx: &mut Context<Self>) {
        use domain::Effect;
        match e {
            Effect::FetchHistory {
                conversation,
                before,
            } => self.fetch_history(conversation, before, cx),
            Effect::CallSend {
                conversation,
                text,
                id,
            } => {
                let p = self.provider.clone();
                cx.spawn(async move |this, cx| {
                    let r = p.send(&conversation, &text, None, id.clone()).await;
                    this.update(cx, |s, cx| {
                        s.apply(
                            Input::SendFinished {
                                conversation,
                                id,
                                result: r,
                            },
                            cx,
                        )
                    })
                    .ok();
                })
                .detach();
            }
            // The outbox's one-shot retry after a network failure while the
            // socket is up; a drop is retried by the next `Connected`.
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
            Effect::MarkRead { conversation, ts } => {
                let p = self.provider.clone();
                cx.spawn(async move |_, _| {
                    if let Err(e) = p.mark_read(&conversation, &ts).await {
                        log::debug!("mark read failed: {e}");
                    }
                })
                .detach();
            }
            // The rest has no view yet (persistence, calls, threads, notifications).
            _ => {}
        }
    }

    fn fetch_history(
        &mut self,
        c: ConversationId,
        before: Option<MessageTs>,
        cx: &mut Context<Self>,
    ) {
        let first = before.is_none();
        if first {
            if !self.history_pending.insert(c.clone()) {
                return;
            }
            self.history_failed.remove(&c);
            cx.notify();
        }
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let r = p.history(&c, before, HISTORY_PAGE).await;
            this.update(cx, |s, cx| {
                s.loading_older.remove(&c);
                if first {
                    s.history_pending.remove(&c);
                }
                match r {
                    Ok(page) => {
                        s.history_failed.remove(&c);
                        s.apply(
                            Input::HistoryLoaded {
                                conversation: c,
                                page,
                            },
                            cx,
                        );
                    }
                    Err(e) => {
                        log::warn!("history failed: {e}");
                        if first {
                            s.history_failed.insert(c.clone());
                            s.apply(Input::HistoryFailed(c), cx);
                        }
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Runs `f` on the session after the current update (a view calls the
    /// source traits while it is being updated itself).
    fn defer_to(&self, cx: &mut App, f: impl FnOnce(&mut Self, &mut Context<Self>) + 'static) {
        let this = self.this.clone();
        cx.defer(move |cx| {
            this.update(cx, f).ok();
        });
    }

    fn load_older_page(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        let Some(w) = self.state.windows.get(&c) else {
            return;
        };
        if !w.has_more_before() || self.loading_older.contains(&c) {
            return;
        }
        let Some(before) = w.messages().first().map(|m| m.id.ts.clone()) else {
            return;
        };
        self.loading_older.insert(c.clone());
        self.fetch_history(c, Some(before), cx);
    }

    fn call<F>(&self, cx: &mut App, f: F)
    where
        F: FnOnce(
                Arc<dyn ChatProvider>,
            )
                -> futures::future::BoxFuture<'static, Result<(), domain::ProviderError>>
            + 'static,
    {
        let fut = f(self.provider.clone());
        cx.spawn(async move |_| {
            if let Err(e) = fut.await {
                log::warn!("the server refused the change: {e}");
            }
        })
        .detach();
    }
}

impl SidebarSource for WebSession {
    fn rows(&self, cx: &App) -> Vec<SidebarRow> {
        build_rows_sections(
            &self.state,
            &MemberIndex::build(&self.state),
            self.selected.as_ref(),
            None,
            &self.sidebar,
            &HashSet::new(),
            &i18n::gpui::localizer(cx),
            true,
            &BTreeSet::new(),
        )
    }

    fn open(&mut self, id: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| WebSession::open(s, id, cx));
    }

    fn workspace_name(&self, _cx: &App) -> Option<SharedString> {
        let n = self.state.name.as_ref();
        (!n.is_empty()).then(|| SharedString::from(n.to_owned()))
    }

    fn connection(&self, _cx: &App) -> Option<domain::Connection> {
        Some(self.state.connection)
    }
}

impl TimelineSource for WebSession {
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn self_user(&self) -> Option<&UserId> {
        self.state.self_user.as_ref()
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn offline(&self) -> bool {
        self.state.connection == domain::Connection::Offline
    }
    fn session_expired(&self) -> bool {
        self.state.session == domain::Session::Expired
    }
    fn history_failed(&self, c: &ConversationId) -> bool {
        self.history_failed.contains(c)
    }
    fn retry_history(&mut self, c: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            if s.history_failed.contains(&c) {
                s.fetch_history(c, None, cx);
            }
        });
    }
    fn load_older(&mut self, c: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.load_older_page(c, cx));
    }
    fn retry_send(&mut self, id: ClientMsgId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.apply(Input::Retry(id), cx));
    }
    fn discard_send(&mut self, id: ClientMsgId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.apply(Input::Discard(id), cx));
    }
    fn edit(&mut self, id: MessageId, text: String, cx: &mut App) {
        self.call(cx, move |p| {
            Box::pin(async move { p.edit(&id, &text).await })
        });
    }
    fn delete(&mut self, id: MessageId, cx: &mut App) {
        self.call(cx, move |p| Box::pin(async move { p.delete(&id).await }));
    }
    fn react(&mut self, id: MessageId, emoji: EmojiRef, add: bool, cx: &mut App) {
        self.call(cx, move |p| {
            Box::pin(async move { p.react(&id, &emoji, add).await })
        });
    }
    fn custom_emoji(&self) -> Vec<domain::CustomEmoji> {
        Vec::new()
    }
    fn conversation(&self, id: &ConversationId) -> Option<&Conversation> {
        self.state.conversations.get(id)
    }
    fn workspace_state(&self) -> Option<&WorkspaceState> {
        Some(&self.state)
    }
}

impl ComposerSource for WebSession {
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn self_user(&self) -> Option<&UserId> {
        self.state.self_user.as_ref()
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn read_only(&self) -> bool {
        self.state.session == domain::Session::Expired
    }
    fn encode(&self, t: &domain::ComposedText) -> String {
        self.encoder.encode(t)
    }
    fn decode(&self, markup: &str) -> domain::ComposedText {
        components::completion::relabel_decoded(&self.state, &self.encoder.decode(markup))
    }
}
