//! The signed-in window: the channel list on the left, the open conversation
//! (header, timeline, composer) on the right. The views are the desktop app's,
//! over [`WebSession`]; the address bar follows the open conversation.

use components::controls::{ButtonKind, button};
use components::{
    Composer, ComposerEvent, ComposerSource as _, HeaderActions, Sidebar, Timeline, TimelineEvent,
};
use domain::ConversationId;
use gpui::{
    AppContext as _, Context, Entity, EventEmitter, IntoElement, Render, Subscription, Window, div,
    prelude::*,
};
use themes::{ActiveTheme, parla_tokens};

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
    _subs: Vec<Subscription>,
}

impl EventEmitter<ShellEvent> for Shell {}

impl Shell {
    pub fn new(session: Entity<WebSession>, ws: String, cx: &mut Context<Self>) -> Self {
        let sidebar = cx.new(|cx| Sidebar::new(session.clone(), cx));
        let seen = cx.observe(&session, |this, _, cx| {
            this.resolve(cx);
            this.sync_pane(cx);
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
            _subs: subs,
        });
        cx.notify();
    }
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let main = match &self.pane {
            Some(p) => {
                let s = self.session.read(cx);
                let header = s.state().conversations.get(&p.conversation).map(|c| {
                    components::conversation_header(
                        s,
                        s.state(),
                        c,
                        &theme,
                        &HeaderActions::default(),
                        cx,
                    )
                });
                main.children(header)
                    .child(div().flex_1().min_h_0().child(p.timeline.clone()))
                    .child(p.composer.clone())
            }
            None => main.child(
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
            ),
        };
        div().size_full().flex().child(sidebar).child(main)
    }
}
