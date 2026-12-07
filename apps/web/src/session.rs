//! The signed-in session: one workspace's state (the shared reducer), its
//! provider and what the views read. The same reducer as the desktop app runs
//! here, so the channel list, history, live messages and sending behave the
//! same; the effects the web client has no view for yet are dropped. Huddles
//! and rings are kept when a call port is installed (see [`crate::call`]).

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

use futures::{FutureExt as _, StreamExt as _};

use crate::call::{CallId, CallReport, CallReporter, CallState, SharedPort, StageRect, VideoTile};

/// Messages asked for at a time.
const HISTORY_PAGE: u32 = 50;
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
    /// The huddle the call joined, when the reducer knew it.
    call_huddle: Option<domain::HuddleId>,
    /// The server's id of the call the join answered, for its guest link.
    call_remote: Option<Arc<str>>,
    /// Where the call's guest link is.
    guest_link: crate::call::GuestLink,
    /// The made guest link, held for the copy click (a secret: never logged,
    /// wiped on drop, dropped with the call).
    guest_secret: Option<domain::SecretText>,
    /// The user may make guest links in the call: not an attendee of a
    /// webinar (only its host does).
    may_invite: bool,
    /// The huddle of the ring a join is answering, read before the reducer
    /// takes the ring (it is gone when `OpenHuddle` runs).
    answered_ring: Option<domain::HuddleId>,
}

/// The capabilities the web client offers: no panel exists yet for the rest.
/// The call ones need a call port to act on them.
fn offered(p: &Capabilities, port: bool) -> Capabilities {
    Capabilities {
        edit: p.edit,
        delete: p.delete,
        presence: p.presence,
        read_state: p.read_state,
        huddles: port && p.huddles,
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
        ProviderEvent::HuddleRing { .. } | ProviderEvent::HuddleRingCancelled { .. }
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

    /// Starts with a call port: the huddle and call capabilities the provider
    /// has are offered and the port runs the calls.
    pub fn start_with_port(
        provider: Arc<dyn ChatProvider>,
        port: Option<SharedPort>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut state = WorkspaceState::new(provider.workspace().clone(), WINDOW);
        state.caps = offered(provider.capabilities(), port.is_some());
        if let Some(p) = &port {
            p.bind(CallReporter::new(cx));
        }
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
            port,
            call: CallState::Idle,
            ring_timer: None,
            last_call: 0,
            call_id: None,
            handed: false,
            call_video: Vec::new(),
            stage_rect: None,
            call_huddle: None,
            call_remote: None,
            guest_link: crate::call::GuestLink::Idle,
            guest_secret: None,
            may_invite: false,
            answered_ring: None,
        };
        this.bootstrap(cx);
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
                            s.apply(Input::Provider(ev), cx);
                            if again {
                                // What came while the socket was away.
                                s.bootstrap(cx);
                                if let Some(c) = s.selected.clone() {
                                    s.fetch_history(c, None, cx);
                                }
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

    /// With a port, the reducer's clock moves once per batch of provider
    /// events: rings and typing read it, and it would go stale between the
    /// events that carry no time of their own. No timer: it only moves with
    /// an event.
    fn clock(&mut self, cx: &mut Context<Self>) {
        if self.port.is_none() {
            return;
        }
        let unix = components::now(cx).as_second();
        let mono = web_time::Instant::now();
        for e in reduce(&mut self.state, Input::Clock { unix, mono }) {
            self.run_effect(e, cx);
        }
    }

    fn apply(&mut self, input: Input, cx: &mut Context<Self>) {
        // Rings belong to the call module: without a port there is none (the
        // live huddles still reach the reducer, as the header's pill reads them).
        if self.port.is_none() && matches!(&input, Input::Provider(ev) if is_ring_event(ev)) {
            return;
        }
        self.answered_ring = match &input {
            Input::JoinHuddle(c) => self
                .state
                .ring
                .as_ref()
                .filter(|r| r.conversation == *c)
                .map(|r| r.huddle.clone()),
            _ => None,
        };
        let ended = match &input {
            Input::Provider(ProviderEvent::HuddleEnded {
                conversation, id, ..
            }) => Some((conversation.clone(), id.clone())),
            _ => None,
        };
        let listed = matches!(&input, Input::Loaded(Ok(domain::Loaded::Huddles(_))));
        for e in reduce(&mut self.state, input) {
            self.run_effect(e, cx);
        }
        self.answered_ring = None;
        // The huddle of the call is over: the call is too.
        if let Some((c, id)) = ended
            && self.call.active() == Some(&c)
            && self.call_huddle.as_ref().is_none_or(|h| *h == id)
        {
            self.finish_call(true, cx);
        }
        // The list of live huddles no longer has it (it ended while offline).
        if listed
            && let Some(c) = self.call.active().cloned()
            && self
                .state
                .huddles
                .get(&c)
                .is_none_or(|h| self.call_huddle.as_ref().is_some_and(|id| *id != h.id))
        {
            self.finish_call(true, cx);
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
            Effect::StartRing(r) => {
                // One one-shot at the ring's deadline; a stop drops it.
                let (since, wait) = (r.since, domain::RING_TIMEOUT);
                self.ring_timer = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    this.update(cx, |s, cx| {
                        s.ring_timer = None;
                        s.apply(Input::RingTimeout { now: since + wait }, cx)
                    })
                    .ok();
                }));
            }
            Effect::Call(domain::ProviderCall::DeclineHuddle { conversation, id }) => {
                let p = self.provider.clone();
                cx.spawn(async move |_, _| {
                    if let Err(e) = p.decline_huddle(&conversation, &id).await {
                        log::debug!("decline huddle failed: {e}");
                    }
                })
                .detach();
            }
            Effect::StopRing { .. } => self.ring_timer = None,
            Effect::Load(domain::Load::Huddles) => {
                let p = self.provider.clone();
                cx.spawn(async move |this, cx| {
                    let r = p
                        .huddles()
                        .await
                        .map(domain::Loaded::Huddles)
                        .map_err(|e| (domain::Load::Huddles, e));
                    this.update(cx, |s, cx| s.apply(Input::Loaded(r), cx)).ok();
                })
                .detach();
            }
            Effect::OpenHuddle { conversation } => self.open_call(conversation, false, cx),
            // The rest has no view yet (persistence, threads, notifications).
            _ => {}
        }
    }

    /// Asks the provider for the relay join of `c` (starting a webinar there
    /// when `webinar`, as its host) and hands it to the port.
    fn open_call(&mut self, c: ConversationId, webinar: bool, cx: &mut Context<Self>) {
        let Some(port) = self.port.clone() else {
            return;
        };
        if self.call.active().is_some() {
            return;
        }
        // A failed call still held by the port is let go first.
        self.forget_call();
        self.last_call += 1;
        let id = CallId(self.last_call);
        self.call_id = Some(id);
        self.call_huddle = self
            .state
            .huddles
            .get(&c)
            .map(|h| h.id.clone())
            .or_else(|| self.answered_ring.take());
        self.call = CallState::Joining {
            conversation: c.clone(),
        };
        cx.notify();
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let r = if webinar {
                p.start_webinar(&c, &domain::WebinarStart::default()).await
            } else {
                p.relay_call_join(&c).await
            };
            this.update(cx, |s, cx| {
                // Left, ended or replaced meanwhile: the join is not wanted.
                if s.call_id != Some(id) || s.call.active() != Some(&c) {
                    // The provider made it (the start or join took effect
                    // there): say we are not in it, unless a newer call is
                    // already in this conversation.
                    if r.is_ok() && s.call.active() != Some(&c) {
                        s.tell_provider_left(&c, cx);
                    }
                    return;
                }
                match r {
                    Ok(join) => {
                        s.call_remote = Some(join.call_id.clone());
                        // In a webinar only the host makes guest links.
                        s.may_invite =
                            join.signals.is_none() || join.role == domain::CallRole::Host;
                        s.handed = true;
                        port.join(&c, join, id);
                    }
                    Err(e) => {
                        log::debug!("the call join was refused: {e}");
                        log::warn!("the call join was refused");
                        s.call = CallState::Failed {
                            conversation: c,
                            interrupted: false,
                        };
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// What the call port reports about `call`.
    pub(crate) fn call_reported(
        &mut self,
        call: CallId,
        report: CallReport,
        cx: &mut Context<Self>,
    ) {
        if self.call_id != Some(call) {
            return;
        }
        let Some(c) = self.call.active().cloned() else {
            return;
        };
        match report {
            CallReport::Connected => {
                if matches!(self.call, CallState::Joining { .. }) {
                    self.call = CallState::InCall {
                        conversation: c,
                        since: components::now(cx).as_second(),
                        mic: true,
                        camera: false,
                    };
                    cx.notify();
                }
            }
            // The module ended it, but its mic, camera and stage live until the
            // port lets go: it is told too (teardown is idempotent).
            CallReport::Ended => self.finish_call(true, cx),
            CallReport::Video(tiles) => self.set_video(tiles, cx),
            CallReport::Media { mic, camera } => {
                if let CallState::InCall {
                    mic: m, camera: c, ..
                } = &mut self.call
                    && (*m, *c) != (mic, camera)
                {
                    (*m, *c) = (mic, camera);
                    cx.notify();
                }
            }
            // The in-page call cannot run here: the provider's own huddle page,
            // if it has one, else the call fails like any other.
            CallReport::Unavailable => {
                match crate::call_bridge::fallback(self.provider.huddle_url(&c)) {
                    crate::call_bridge::Fallback::Tab(url) => {
                        log::debug!("the call module is unavailable: opening the huddle page");
                        cx.open_url(&url);
                        // The port never ran the call: only the provider is told.
                        self.finish_call(false, cx);
                    }
                    crate::call_bridge::Fallback::Failed => {
                        self.call_reported(call, CallReport::Failed(String::new()), cx)
                    }
                }
            }
            CallReport::Failed(_) => {
                // The text is the port's own; it is not logged here.
                log::warn!("the call failed");
                let interrupted = matches!(self.call, CallState::InCall { .. });
                // The failed module is torn down now, not when the failure is
                // dismissed: the mic, camera and stage must not outlive it.
                self.forget_call();
                self.tell_provider_left(&c, cx);
                self.call = CallState::Failed {
                    conversation: c,
                    interrupted,
                };
                cx.notify();
            }
        }
    }

    /// The tiles on the call's stage: the shell reserves a row for them and
    /// the page is told what to call each one.
    fn set_video(&mut self, tiles: Vec<VideoTile>, cx: &mut Context<Self>) {
        if tiles == self.call_video {
            return;
        }
        self.call_video = tiles;
        if self.call_video.is_empty() {
            self.stage_rect = None;
            if let Some(p) = &self.port {
                p.place_stage(None);
            }
        } else if let Some(p) = &self.port {
            let l = i18n::gpui::localizer(cx);
            let say = |id: &str| l.text(&i18n::LocalizedText::new("web", id)).into_owned();
            let labels: Vec<(String, String)> = self
                .call_video
                .iter()
                .map(|t| {
                    let name = t.user.as_deref().and_then(|u| {
                        self.state
                            .members
                            .get(&UserId(u.into()))
                            .and_then(components::best_name)
                    });
                    let label = match (t.id.as_str(), name) {
                        ("self", _) => say("call-camera-self"),
                        (_, Some(n)) => l
                            .text(
                                &i18n::LocalizedText::new("web", "call-camera-of")
                                    .with("name", n.to_string()),
                            )
                            .into_owned(),
                        _ => say("call-camera-peer"),
                    };
                    (t.id.clone(), label)
                })
                .collect();
            p.describe_stage(&say("call-stage"), &labels);
        }
        cx.notify();
    }

    /// The tiles on the call's stage.
    pub fn call_video(&self) -> &[VideoTile] {
        &self.call_video
    }

    /// The shell reserved `rect` for the video: the page puts it there. Told
    /// once per change, from painting, so it does not redraw anything.
    pub fn place_stage(&mut self, rect: StageRect) {
        if self.call_video.is_empty() || self.stage_rect == Some(rect) {
            return;
        }
        self.stage_rect = Some(rect);
        if let Some(p) = &self.port {
            p.place_stage(Some(rect));
        }
    }

    /// The shell shows no row for the video (the pane closed mid-call): the
    /// page takes the stage back, once. Opening a conversation places it again.
    pub fn clear_stage(&mut self) {
        if self.stage_rect.take().is_some()
            && let Some(p) = &self.port
        {
            p.place_stage(None);
        }
    }

    fn tell_provider_left(&self, c: &ConversationId, cx: &mut Context<Self>) {
        let (p, c) = (self.provider.clone(), c.clone());
        cx.spawn(async move |_, _| {
            if let Err(e) = p.leave_huddle(&c).await {
                log::debug!("leave huddle failed: {e}");
            }
        })
        .detach();
    }

    /// The conversation of the call, while the port holds one for it.
    fn held_conversation(&self) -> Option<&ConversationId> {
        match &self.call {
            CallState::Joining { conversation }
            | CallState::InCall { conversation, .. }
            | CallState::Failed { conversation, .. } => Some(conversation),
            _ => None,
        }
    }

    /// Lets the port go of a call it was handed, once.
    fn forget_call(&mut self) {
        if self.handed
            && let (Some(port), Some(c)) = (&self.port, self.held_conversation())
        {
            port.leave(c);
        }
        self.handed = false;
        self.call_id = None;
        self.call_huddle = None;
        self.call_remote = None;
        self.guest_link = crate::call::GuestLink::Idle;
        self.guest_secret = None;
        self.may_invite = false;
        self.call_video.clear();
        self.stage_rect = None;
    }

    /// The call is over on the port's side or its huddle ended: tells the
    /// provider (and the port, unless it ended the call itself) and goes idle.
    fn finish_call(&mut self, tell_port: bool, cx: &mut Context<Self>) {
        if let Some(c) = self.call.active().cloned() {
            if !tell_port {
                self.handed = false;
            }
            self.forget_call();
            self.tell_provider_left(&c, cx);
        }
        self.call = CallState::Idle;
        cx.notify();
    }

    /// Leaves the call (or dismisses a failed one): tells the port, if it was
    /// handed the call, and the provider.
    pub fn leave_call(&mut self, cx: &mut Context<Self>) {
        match self.call.clone() {
            CallState::Joining { conversation } | CallState::InCall { conversation, .. } => {
                self.forget_call();
                self.tell_provider_left(&conversation, cx);
            }
            CallState::Failed { .. } => self.forget_call(),
            _ => return,
        }
        self.call = CallState::Idle;
        cx.notify();
    }

    /// Sign-out: the port lets go of the call now; the returned future tells
    /// the provider and is awaited before the tokens go (it ends with the
    /// request's own timeout). Dropping the session alone only frees the port.
    pub fn teardown(&mut self, cx: &mut Context<Self>) -> futures::future::BoxFuture<'static, ()> {
        let left = self.call.active().cloned();
        self.leave_call_quietly(cx);
        let p = self.provider.clone();
        async move {
            if let Some(c) = left
                && let Err(e) = p.leave_huddle(&c).await
            {
                log::debug!("leave huddle failed: {e}");
            }
        }
        .boxed()
    }

    /// The server ended the session: its tokens are dead, so only the port is
    /// told.
    pub fn session_gone(&mut self, cx: &mut Context<Self>) {
        self.leave_call_quietly(cx);
    }

    fn leave_call_quietly(&mut self, cx: &mut Context<Self>) {
        self.forget_call();
        self.call = CallState::Idle;
        self.ring_timer = None;
        cx.notify();
    }

    /// Joins the huddle or answers the ring of `c`.
    pub fn join(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        self.apply(Input::JoinHuddle(c), cx);
    }

    /// Declines the ring.
    pub fn decline_ring(&mut self, cx: &mut Context<Self>) {
        self.apply(Input::DeclineRing, cx);
    }

    /// "Copied" does not outlast the next thing done in the call.
    fn settle_guest_link(&mut self) {
        if self.guest_link == crate::call::GuestLink::Copied {
            self.guest_link = crate::call::GuestLink::Ready;
        }
    }

    pub fn toggle_mic(&mut self, cx: &mut Context<Self>) {
        self.settle_guest_link();
        if let CallState::InCall { mic, .. } = &mut self.call {
            *mic = !*mic;
            if let Some(p) = &self.port {
                p.set_mic(*mic);
            }
            cx.notify();
        }
    }

    pub fn toggle_camera(&mut self, cx: &mut Context<Self>) {
        self.settle_guest_link();
        if let CallState::InCall { camera, .. } = &mut self.call {
            *camera = !*camera;
            if let Some(p) = &self.port {
                p.set_camera(*camera);
            }
            cx.notify();
        }
    }

    /// Where the user's call is: ringing, joining, in a call, failed or idle.
    pub fn call_state(&self) -> CallState {
        match (&self.call, &self.state.ring) {
            (CallState::Idle, Some(r)) => CallState::Ringing {
                conversation: r.conversation.clone(),
            },
            _ => self.call.clone(),
        }
    }

    /// Where the guest link of the call is.
    pub fn guest_link(&self) -> crate::call::GuestLink {
        self.guest_link
    }

    /// A webinar can be started in `c`: the provider has them, the call
    /// module is installed, `c` is a channel with no call running and the
    /// user is in no call.
    pub fn can_start_webinar(&self, c: &ConversationId) -> bool {
        self.caps.call_webinars
            && self.call.active().is_none()
            && self.state.ring.is_none()
            && !self.state.huddles.contains_key(c)
            && self.state.conversations.get(c).is_some_and(|c| {
                matches!(
                    c.kind,
                    domain::ConversationKind::Channel | domain::ConversationKind::PrivateChannel
                )
            })
    }

    /// Starts a webinar in `c` and joins it as its host.
    pub fn start_webinar(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        if self.can_start_webinar(&c) {
            self.open_call(c, true, cx);
        }
    }

    /// A guest link can be made for the call the user is in: the provider
    /// has them, the call runs and the user may invite (a webinar's host, or
    /// anyone in a meeting).
    pub fn can_share_guest_link(&self) -> bool {
        self.caps.call_guests
            && self.may_invite
            && self.call_remote.is_some()
            && matches!(self.call, CallState::InCall { .. })
    }

    /// The made guest link is held in memory (tests).
    pub fn holds_guest_link(&self) -> bool {
        self.guest_secret.is_some()
    }

    /// Asks the provider for a guest link of the call and holds it for the
    /// copy click: the browser only writes the clipboard inside a click, not
    /// after a network wait. One request at a time.
    pub fn create_guest_link(&mut self, cx: &mut Context<Self>) {
        use crate::call::GuestLink;
        if !self.can_share_guest_link()
            || matches!(self.guest_link, GuestLink::Creating)
            || self.guest_secret.is_some()
        {
            return;
        }
        let (Some(c), Some(call), id) = (
            self.call.active().cloned(),
            self.call_remote.clone(),
            self.call_id,
        ) else {
            return;
        };
        self.guest_link = GuestLink::Creating;
        cx.notify();
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let r = p.call_guest_link(&c, &call).await;
            this.update(cx, |s, cx| {
                // The call ended or changed meanwhile: the link is not wanted.
                if s.call_id != id || s.call_remote.as_deref() != Some(&*call) {
                    return;
                }
                s.guest_link = match r {
                    Ok(url) => {
                        s.guest_secret = Some(domain::SecretText::new(url));
                        GuestLink::Ready
                    }
                    Err(e) => {
                        log::debug!("the guest link was refused: {e}");
                        log::warn!("the guest link was refused");
                        GuestLink::Failed
                    }
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Copies the held guest link to the clipboard. Synchronous, so it runs
    /// inside the click that asked for it.
    pub fn copy_guest_link(&mut self, cx: &mut Context<Self>) {
        use crate::call::GuestLink;
        if let Some(link) = &self.guest_secret
            && matches!(self.guest_link, GuestLink::Ready | GuestLink::Copied)
        {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(link.expose().to_string()));
            self.guest_link = GuestLink::Copied;
            cx.notify();
        }
    }

    /// The guest link button's press: copies a made link, else makes one.
    pub fn press_guest_link(&mut self, cx: &mut Context<Self>) {
        if self.guest_secret.is_some() {
            self.copy_guest_link(cx);
        } else {
            self.create_guest_link(cx);
        }
    }

    /// The guest link button for the call bar of `c`: only in the
    /// conversation of the call.
    pub fn guest_link_control(
        &self,
        c: &ConversationId,
        say: &dyn Fn(&str) -> String,
    ) -> Option<components::GuestLinkControl> {
        use crate::call::GuestLink;
        if !self.can_share_guest_link() || self.call.active() != Some(c) {
            return None;
        }
        let (label, note, failed) = match self.guest_link {
            GuestLink::Idle => ("guest-link-create", None, false),
            GuestLink::Creating => ("guest-link-create", Some("guest-link-creating"), false),
            GuestLink::Ready => ("guest-link", Some("guest-link-ready"), false),
            GuestLink::Copied => ("guest-link", Some("guest-link-copied"), false),
            GuestLink::Failed => ("guest-link-create", Some("guest-link-failed"), true),
        };
        Some(components::GuestLinkControl {
            label: say(label).into(),
            enabled: self.guest_link != GuestLink::Creating,
            note: note.map(|k| components::GuestLinkNote {
                text: say(k).into(),
                failed,
            }),
        })
    }

    /// A call port is installed.
    pub fn has_port(&self) -> bool {
        self.port.is_some()
    }

    /// The ring's deadline timer is armed (tests).
    pub fn ring_timer_armed(&self) -> bool {
        self.ring_timer.is_some()
    }

    /// The caller of the ring, by name.
    pub fn ring_caller(&self) -> Option<SharedString> {
        let r = self.state.ring.as_ref()?;
        let name = self
            .state
            .members
            .get(&r.from)
            .and_then(components::sidebar::best_name)
            .map(|n| n.to_string())
            .unwrap_or_else(|| r.from.0.to_string());
        Some(name.into())
    }

    /// The call bar's content while a call is joining or running.
    pub fn call_bar_model(&self) -> Option<components::CallBarModel> {
        use components::{CallBarPhase, MediaState};
        let (c, phase, started, mic, camera) = match &self.call {
            CallState::Joining { conversation } => (
                conversation,
                CallBarPhase::Loading,
                None,
                MediaState::Unsupported,
                MediaState::Unsupported,
            ),
            CallState::InCall {
                conversation,
                since,
                mic,
                camera,
            } => (
                conversation,
                CallBarPhase::Live,
                Some(*since),
                if *mic {
                    MediaState::Active
                } else {
                    MediaState::Muted
                },
                if *camera {
                    MediaState::Active
                } else {
                    MediaState::Inactive
                },
            ),
            _ => return None,
        };
        let conv = self.state.conversations.get(c);
        Some(components::CallBarModel {
            title: conv.map(|c| c.name.to_string()).unwrap_or_default().into(),
            phase,
            mic,
            camera,
            participants: self
                .state
                .huddles
                .get(c)
                .map_or(1, |h| h.participants.len().max(1) as u32),
            load_slow: false,
            screen_share_unavailable: false,
            show_window: false,
            people: Vec::new(),
            devices: None,
            video: Some(components::VideoControls {
                camera: if matches!(&self.call, CallState::InCall { camera: true, .. }) {
                    components::VideoControl::On
                } else {
                    components::VideoControl::Off
                },
                screen: components::VideoControl::Unavailable,
                latest: None,
            }),
            started,
            channel: conv.is_some_and(|c| c.kind == domain::ConversationKind::Channel),
            in_window: false,
        })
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

impl components::HuddleSource for WebSession {
    fn huddle(&self, c: &ConversationId) -> Option<&domain::Huddle> {
        self.state.huddles.get(c)
    }
    fn self_user(&self) -> Option<&UserId> {
        self.state.self_user.as_ref()
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn join_huddle(&mut self, c: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            let live = s.state.huddles.contains_key(&c)
                || s.state.ring.as_ref().is_some_and(|r| r.conversation == c);
            if live {
                s.join(c, cx);
            } else if s.caps.huddles {
                // None runs here: the provider's relay join starts the call.
                s.open_call(c, false, cx);
            }
        });
    }
    fn can_start_huddle(&self) -> bool {
        self.caps.huddles
    }
    // While a call runs (or joins) no other Join or Start is offered: one call
    // at a time.
    fn in_call_here(&self, _: &ConversationId, _: &App) -> bool {
        self.call.active().is_some()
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
