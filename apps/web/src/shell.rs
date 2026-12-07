//! The signed-in window: the channel list on the left, the open conversation
//! (header, timeline, composer) on the right. The views are the desktop app's,
//! over [`WebSession`]; the address bar follows the open conversation.

use components::controls::{ButtonKind, button};
use components::{
    CallBar, CallBarEvent, Composer, ComposerEvent, ComposerSource as _, HeaderActions, HuddleBar,
    RingBannerData, Sidebar, Timeline, TimelineEvent, ring_banner,
};
use domain::ConversationId;
use gpui::{
    AppContext as _, Context, Entity, EventEmitter, IntoElement, Render, Subscription, Window, div,
    prelude::*,
};
use themes::{ActiveTheme, parla_tokens};

use crate::call::{CallState, GuestLink, StageRect};
use crate::route::Route;
use crate::session::{SessionEvent, WebSession};

/// What the shell asks of the page around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellEvent {
    /// The open conversation changed: the address bar follows.
    Navigated(Route),
    SignOut,
    /// The server ended the session for good.
    SessionEnded,
}

struct Pane {
    conversation: ConversationId,
    timeline: Entity<Timeline<WebSession>>,
    composer: Entity<Composer<WebSession>>,
    /// Draws nothing where the conversation has no live huddle.
    huddles: Option<Entity<HuddleBar<WebSession>>>,
    _subs: Vec<Subscription>,
}

pub struct Shell {
    session: Entity<WebSession>,
    sidebar: Entity<Sidebar<WebSession>>,
    pane: Option<Pane>,
    /// The workspace id the address bar names.
    ws: String,
    /// The conversation the address names, until the conversation list is
    /// known and it can be opened or judged missing.
    wanted: Option<ConversationId>,
    /// The address named a conversation this workspace does not list.
    not_found: Option<ConversationId>,
    /// The call bar; exists only while a call is joining or running, so its
    /// second timer does too.
    call_bar: Option<(Entity<CallBar>, Subscription)>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ShellEvent> for Shell {}

impl Shell {
    pub fn new(session: Entity<WebSession>, ws: String, cx: &mut Context<Self>) -> Self {
        let sidebar = cx.new(|cx| Sidebar::new(session.clone(), cx));
        let seen = cx.observe(&session, |this, _, cx| {
            this.resolve(cx);
            this.sync_pane(cx);
            this.sync_call_bar(cx);
        });
        // A pick (the open one again included) puts the address back on it.
        let picked = cx.subscribe(&session, |this, _, ev: &SessionEvent, cx| {
            let SessionEvent::Opened(c) = ev else {
                cx.emit(ShellEvent::SessionEnded);
                return;
            };
            this.wanted = None;
            this.not_found = None;
            cx.emit(ShellEvent::Navigated(Route::Conversation {
                ws: this.ws.clone(),
                conv: c.0.to_string(),
            }));
        });
        Self {
            session,
            sidebar,
            pane: None,
            ws,
            wanted: None,
            not_found: None,
            call_bar: None,
            _subs: vec![seen, picked],
        }
    }

    /// The conversation the address named that this workspace does not have.
    pub fn not_found(&self) -> Option<&ConversationId> {
        self.not_found.as_ref()
    }

    pub fn session(&self) -> &Entity<WebSession> {
        &self.session
    }

    /// The huddle bar of the open conversation (only with a call port).
    pub fn huddle_bar(&self) -> Option<&Entity<HuddleBar<WebSession>>> {
        self.pane.as_ref().and_then(|p| p.huddles.as_ref())
    }

    /// The call bar, while a call is joining or running.
    pub fn call_bar(&self) -> Option<&Entity<CallBar>> {
        self.call_bar.as_ref().map(|(b, _)| b)
    }

    /// Keeps the call bar in step with the session's call: made when a call
    /// starts, updated while it runs, dropped when it ends.
    fn sync_call_bar(&mut self, cx: &mut Context<Self>) {
        let model = self.session.read(cx).call_bar_model();
        match (model, &self.call_bar) {
            (Some(m), Some((bar, _))) => bar.update(cx, |b, cx| b.set_model(m, cx)),
            (Some(m), None) => {
                let bar = cx.new(|cx| CallBar::new(m, cx));
                let session = self.session.clone();
                let sub = cx.subscribe(&bar, move |_, _, ev: &CallBarEvent, cx| {
                    session.update(cx, |s, cx| match ev {
                        CallBarEvent::Leave => s.leave_call(cx),
                        CallBarEvent::ToggleMute => s.toggle_mic(cx),
                        CallBarEvent::ToggleCamera => s.toggle_camera(cx),
                        // No devices, window or screen share in the browser yet.
                        _ => {}
                    });
                });
                self.call_bar = Some((bar, sub));
                cx.notify();
            }
            (None, Some(_)) => {
                self.call_bar = None;
                cx.notify();
            }
            (None, None) => {}
        }
    }

    /// The conversation shown, if any.
    pub fn conversation(&self) -> Option<&ConversationId> {
        self.pane.as_ref().map(|p| &p.conversation)
    }

    /// Follows the address bar.
    pub fn set_route(&mut self, route: &Route, cx: &mut Context<Self>) {
        match route {
            Route::Conversation { ws, conv } if *ws == self.ws => {
                self.wanted = Some(ConversationId(conv.as_str().into()));
                self.resolve(cx);
            }
            // Another workspace's address is not ours to follow.
            Route::Conversation { .. } => {}
            Route::Workspace { ws } if *ws != self.ws => {}
            Route::Home | Route::Workspace { .. } => {
                self.wanted = None;
                self.not_found = None;
                self.session.update(cx, |s, cx| s.close(cx));
                cx.notify();
            }
        }
    }

    /// Opens the conversation the address names once the list is known; one
    /// the workspace lacks is shown as not found (nothing is asked of the
    /// server for a guess).
    fn resolve(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.wanted.clone() else {
            return;
        };
        let (ready, known, open) = {
            let s = self.session.read(cx);
            (s.ready(), s.knows(&c), s.selected() == Some(&c))
        };
        if !ready {
            return;
        }
        self.wanted = None;
        if known {
            self.not_found = None;
            if !open {
                self.session.update(cx, |s, cx| s.open(c, cx));
            }
        } else {
            self.not_found = Some(c);
            self.session.update(cx, |s, cx| s.close(cx));
        }
        cx.notify();
    }

    /// Builds the pane of the selected conversation when it changed.
    fn sync_pane(&mut self, cx: &mut Context<Self>) {
        let selected = self.session.read(cx).selected().cloned();
        if self.pane.as_ref().map(|p| &p.conversation) == selected.as_ref() {
            return;
        }
        let Some(c) = selected else {
            self.pane = None;
            cx.notify();
            return;
        };
        let clock = settings::Settings::default().messages.clock;
        let session = self.session.clone();
        let timeline = cx.new(|cx| Timeline::new(session.clone(), c.clone(), clock, cx));
        let composer = cx.new(|cx| Composer::new(session.clone(), c.clone(), cx));
        // Without a call port there is nothing to join: no bar, no timer.
        let huddles = session
            .read(cx)
            .has_port()
            .then(|| cx.new(|cx| HuddleBar::new(session.clone(), c.clone(), cx)));
        let mut subs = Vec::new();
        let (s, followed) = (session.clone(), timeline.clone());
        subs.push(
            cx.subscribe(&composer, move |_, composer, ev: &ComposerEvent, cx| {
                if let ComposerEvent::Submit { body } = ev {
                    let c = composer.read(cx).conversation().clone();
                    s.update(cx, |s, cx| {
                        let text = s.encode(body);
                        s.send(c, text, cx)
                    });
                    followed.update(cx, |t, cx| t.follow_latest(cx));
                }
            }),
        );
        // Threads and delete confirmation arrive with their panels.
        subs.push(cx.subscribe(&timeline, |_, _, _: &TimelineEvent, _| {}));
        self.pane = Some(Pane {
            conversation: c.clone(),
            timeline,
            composer,
            huddles,
            _subs: subs,
        });
        cx.notify();
    }
}

impl Shell {
    /// The incoming ring, from the session's state: who calls, Join, Decline.
    fn ring_banner(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let caller = {
            let s = self.session.read(cx);
            if s.call_state()
                != (CallState::Ringing {
                    conversation: s.state().ring.as_ref()?.conversation.clone(),
                })
            {
                return None;
            }
            s.ring_caller()?
        };
        let conversation = self
            .session
            .read(cx)
            .state()
            .ring
            .as_ref()?
            .conversation
            .clone();
        let (join, decline) = (self.session.clone(), self.session.clone());
        let banner = ring_banner(
            &RingBannerData { caller },
            move |_, _, cx| {
                let c = conversation.clone();
                join.update(cx, |s, cx| s.join(c, cx));
            },
            move |_, _, cx| decline.update(cx, |s, cx| s.decline_ring(cx)),
            cx,
        );
        Some(
            div()
                .flex_none()
                .px(themes::metrics::SPACE_5)
                .py(themes::metrics::SPACE_3)
                .child(banner)
                .into_any_element(),
        )
    }

    /// The webinar entries of the open conversation: Start a webinar where
    /// none can be joined, and while in a call Copy guest link with what came
    /// of it. Only what the provider offers is drawn.
    fn webinar_row(
        &self,
        c: &ConversationId,
        say: &impl Fn(&str) -> String,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let colors = *cx.theme().colors();
        let s = self.session.read(cx);
        let start = s.can_start_webinar(c);
        let share = s.can_share_guest_link();
        if !start && !share {
            return None;
        }
        let link = s.guest_link();
        let mut row = div()
            .debug_selector(|| "webinar-row".to_string())
            .flex()
            .flex_none()
            .items_center()
            .gap(themes::metrics::SPACE_5)
            .px(themes::metrics::SPACE_5)
            .py(themes::metrics::SPACE_3)
            .text_size(themes::metrics::FONT_SIZE_SM)
            .text_color(colors.text);
        if start {
            let (session, c) = (self.session.clone(), c.clone());
            row = row.child(
                button(
                    "start-webinar",
                    say("start-webinar"),
                    ButtonKind::Secondary,
                    true,
                    &colors,
                )
                .debug_selector(|| "start-webinar".to_string())
                .on_click(move |_, _, cx| {
                    let c = c.clone();
                    session.update(cx, |s, cx| s.start_webinar(c, cx))
                }),
            );
        }
        if share {
            let session = self.session.clone();
            row = row.child(
                button(
                    "guest-link",
                    say("guest-link"),
                    ButtonKind::Secondary,
                    link != GuestLink::Creating,
                    &colors,
                )
                .debug_selector(|| "guest-link".to_string())
                .on_click(move |_, _, cx| session.update(cx, |s, cx| s.create_guest_link(cx))),
            );
            let note = match link {
                GuestLink::Idle => None,
                GuestLink::Creating => Some(("guest-link-creating", colors.text_muted)),
                GuestLink::Copied => Some(("guest-link-copied", colors.text)),
                GuestLink::Failed => Some(("guest-link-failed", colors.text)),
            };
            if let Some((id, color)) = note {
                row = row.child(
                    div()
                        .debug_selector(|| "guest-link-status".to_string())
                        .text_color(color)
                        .child(say(id)),
                );
            }
        }
        Some(row.into_any_element())
    }

    /// The call bar while in a call, or the note of a call that failed.
    fn call_row(
        &self,
        say: &impl Fn(&str) -> String,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let colors = *cx.theme().colors();
        if let Some((bar, _)) = &self.call_bar {
            return Some(
                div()
                    .flex_none()
                    .px(themes::metrics::SPACE_5)
                    .py(themes::metrics::SPACE_3)
                    .child(bar.clone())
                    .into_any_element(),
            );
        }
        let CallState::Failed { interrupted, .. } = self.session.read(cx).call_state() else {
            return None;
        };
        let session = self.session.clone();
        Some(
            div()
                .debug_selector(|| "call-failed".to_string())
                .flex()
                .flex_none()
                .items_center()
                .gap(themes::metrics::SPACE_5)
                .px(themes::metrics::SPACE_5)
                .py(themes::metrics::SPACE_3)
                .text_size(themes::metrics::FONT_SIZE_SM)
                .text_color(colors.text)
                .child(div().flex_1().child(say(if interrupted {
                    "call-interrupted"
                } else {
                    "call-failed"
                })))
                .child(
                    button(
                        "call-dismiss",
                        say("call-dismiss"),
                        ButtonKind::Secondary,
                        true,
                        &colors,
                    )
                    .debug_selector(|| "call-dismiss".to_string())
                    .on_click(move |_, _, cx| session.update(cx, |s, cx| s.leave_call(cx))),
                )
                .into_any_element(),
        )
    }
}

impl Shell {
    /// The room for the call's video between the timeline and the composer,
    /// only while there is video. The page draws the video there, so the app
    /// tells it where the room is (from painting, once per change) and the
    /// video never covers text. Below the narrow width the tiles are one
    /// smaller strip.
    fn video_row(&self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        use themes::metrics as m;
        if self.session.read(cx).call_video().is_empty() {
            return None;
        }
        let tile = if window.viewport_size().width < m::LAYOUT_VIDEO_NARROW_WIDTH {
            m::LAYOUT_VIDEO_STRIP_HEIGHT
        } else {
            m::LAYOUT_VIDEO_TILE
        };
        let session = self.session.clone();
        let slot = gpui::canvas(
            move |b, _, cx| {
                let rect = StageRect {
                    x: f32::from(b.origin.x),
                    y: f32::from(b.origin.y),
                    width: f32::from(b.size.width),
                    height: f32::from(b.size.height),
                };
                session.update(cx, |s, _| s.place_stage(rect));
            },
            |_, _, _, _| {},
        )
        .size_full();
        Some(
            div()
                .debug_selector(|| "call-stage-row".to_string())
                .flex_none()
                .w_full()
                .h(tile + m::SPACE_4 * 2.0)
                .p(m::SPACE_4)
                .child(
                    div()
                        .debug_selector(|| "call-stage-slot".to_string())
                        .size_full()
                        .child(slot),
                )
                .into_any_element(),
        )
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let say = |id: &str| l.text(&i18n::LocalizedText::new("web", id)).into_owned();
        let sign_out = button(
            "sign-out",
            say("sign-out"),
            ButtonKind::Secondary,
            true,
            &colors,
        )
        .on_click(cx.listener(|_, _, _, cx| cx.emit(ShellEvent::SignOut)));
        let sidebar = div()
            .w(themes::metrics::LAYOUT_SIDEBAR)
            .h_full()
            .flex()
            .flex_col()
            .flex_none()
            .bg(tokens.sidebar_background)
            .text_color(tokens.sidebar_text)
            .border_r_1()
            .border_color(tokens.sidebar_border)
            .child(div().flex_1().min_h_0().child(self.sidebar.clone()))
            .child(
                div()
                    .p(themes::metrics::SPACE_5)
                    .border_t_1()
                    .border_color(tokens.sidebar_border)
                    .child(sign_out),
            );
        let main = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(colors.editor_background);
        let ring = self.ring_banner(cx);
        let call = self.call_row(&say, cx);
        let main = main.children(ring);
        let main = match &self.pane {
            Some(p) => {
                let s = self.session.read(cx);
                // The Huddle button: Start where no call runs, Join where one
                // does (nothing without a call port or while in the call).
                let mut actions = HeaderActions::default();
                if components::huddle_action(s, &p.conversation, cx).is_some() {
                    let session = self.session.clone();
                    actions.huddle = Some(std::rc::Rc::new(move |c, _, cx| {
                        session.update(cx, |s, cx| {
                            components::HuddleSource::join_huddle(s, c.clone(), cx)
                        });
                    }));
                }
                let header = s.state().conversations.get(&p.conversation).map(|c| {
                    components::conversation_header(s, s.state(), c, &theme, &actions, cx)
                });
                let webinar = self.webinar_row(&p.conversation, &say, cx);
                main.children(header)
                    .children(call)
                    .children(webinar)
                    .children(p.huddles.clone())
                    .child(
                        div()
                            .debug_selector(|| "main-timeline".to_string())
                            .flex_1()
                            .min_h_0()
                            .child(p.timeline.clone()),
                    )
                    .children(self.video_row(window, cx))
                    .child(
                        div()
                            .debug_selector(|| "main-composer".to_string())
                            .child(p.composer.clone()),
                    )
            }
            None => {
                // No pane, so no row for a video that goes on: take the stage back.
                if !self.session.read(cx).call_video().is_empty() {
                    self.session.update(cx, |s, _| s.clear_stage());
                }
                main.children(call).child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(colors.text_muted)
                        .child(say(if self.not_found.is_some() {
                            "conversation-not-found"
                        } else {
                            "pick-a-conversation"
                        })),
                )
            }
        };
        div().size_full().flex().child(sidebar).child(main)
    }
}
