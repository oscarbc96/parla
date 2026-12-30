//! The signed-in window: the channel list on the left, the open conversation
//! (header, timeline, composer) on the right. The views are the desktop app's,
//! over [`WebSession`]; the address bar follows the open conversation.

use components::controls::{ButtonKind, button};
use components::{
    CallBar, CallBarEvent, Composer, ComposerEvent, ComposerSource as _, HeaderActions,
    LiveCallBar, RingBannerData, Sidebar, Timeline, TimelineEvent, ring_banner,
};
use domain::{ConversationId, MessageId, MessageTs};
use gpui::{
    AnyView, AppContext as _, Context, Entity, EventEmitter, FocusHandle, IntoElement, Render,
    Subscription, Task, Window, div, prelude::*,
};
use themes::{ActiveTheme, parla_tokens};

use crate::call::{CallState, StageRect};
use crate::route::Route;
use crate::session::{SessionEvent, WebSession};
use crate::settings_panel::{SettingsPanel, SettingsPanelEvent};

mod call;
mod files;
mod message_actions;
mod pane;
mod reload;
mod search;
mod switcher;
mod threads;

pub use files::FileViewer;
use message_actions::DeleteConfirm;
use pane::Pane;
use search::SearchPane;
use switcher::Switcher;
use threads::ThreadPane;

/// The role of the conversation pane: the page's one main landmark.
pub const MAIN_LANDMARK: gpui::Role = gpui::Role::Main;
/// The role of the sidebar: the page's navigation landmark.
pub const SIDEBAR_LANDMARK: gpui::Role = gpui::Role::Navigation;

/// What the shell asks of the page around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellEvent {
    /// The open conversation changed: the address bar follows.
    Navigated(Route),
    SignOut,
    /// The server ended the session for good.
    SessionEnded,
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
    /// The message of the address, to jump to once the conversation is known.
    wanted_message: Option<MessageTs>,
    /// The message the conversation is being opened at: the address names it
    /// when the session says the conversation opened.
    opened_at: Option<MessageId>,
    /// The message the address shows (`/m/{ts}`), until the window returns
    /// to the live end and the address goes back to the conversation.
    address_at: Option<MessageId>,
    /// The app's own address (with its trailing slash): links under it open
    /// in the app. Empty until set, so no link is taken for ours.
    app_url: String,
    /// The address named a conversation this workspace does not list.
    not_found: Option<ConversationId>,
    /// A conversation opened from the cache before the server listed the
    /// conversations: judged missing if the list turns out not to hold it.
    unconfirmed: Option<ConversationId>,
    /// The call bar; exists only while a call is joining or running, so its
    /// second timer does too.
    call_bar: Option<(Entity<CallBar>, Subscription)>,
    /// A panel beside the conversation (a thread, a profile); none yet.
    side: Option<AnyView>,
    /// The wait of the last click on Reload.
    reload_wait: Option<Task<()>>,
    /// That wait ran out: Reload anyway does not wait again.
    reload_stalled: bool,
    /// The open thread; its panel is what the side slot shows.
    thread: Option<ThreadPane>,
    /// The open search; it takes the side slot (the thread's place).
    search: Option<SearchPane>,
    /// The open attendee list; it takes the side slot too.
    attendees: Option<call::AttendeePane>,
    /// A view over the whole window (a switcher, a dialog); none yet.
    overlay: Option<(AnyView, FocusHandle)>,
    /// What had focus before the overlay opened, given back when it closes.
    restore_focus: Option<FocusHandle>,
    /// Which composer last held the keyboard while a thread is open: where
    /// `focus_pane` returns it (the thread's, unless the main one had it).
    keyboard_in_main: bool,
    /// The delete confirmation, while it is open (it is the overlay).
    delete: Option<DeleteConfirm>,
    /// The quick switcher and what it remembers.
    switcher: Switcher,
    /// Keeps Escape reaching the window while a slot is open.
    focus: FocusHandle,
    /// The image viewer in the overlay slot, while it is open.
    viewer: Option<Entity<FileViewer>>,
    viewer_sub: Option<Subscription>,
    /// The window this shell is drawn in, known from its first draw: what a
    /// session change needs to open or close a view that moves focus.
    window: Option<gpui::AnyWindowHandle>,
    /// The settings panel, while it is open.
    settings: Option<(Entity<SettingsPanel>, Subscription)>,
    /// The Settings button: the keyboard focus goes back to it when the panel closes.
    settings_button: FocusHandle,
    /// The sidebar's Search button, where the keyboard returns when it opened the panel.
    search_button: FocusHandle,
    /// The demo page's workspace.
    demo: bool,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ShellEvent> for Shell {}

impl Shell {
    pub fn new(
        session: Entity<WebSession>,
        ws: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sidebar = cx.new(|cx| Sidebar::new(session.clone(), cx));
        let seen = cx.observe_in(&session, window, |this, _, window, cx| {
            this.resolve(cx);
            this.leave_message_address(cx);
            this.sync_pane(window, cx);
            this.sync_call_bar(cx);
            this.sync_attendees(window, cx);
            // A click on an image asked for the viewer: open it here, not in a draw.
            if this.session.read(cx).media_requested() {
                this.with_window(cx, |s, window, cx| s.take_viewer_request(window, cx));
            }
        });
        // A pick (the open one again included) puts the address back on it.
        let picked = cx.subscribe(&session, |this, _, ev: &SessionEvent, cx| {
            let c = match ev {
                SessionEvent::Opened(c) => c,
                SessionEvent::Ended => {
                    cx.emit(ShellEvent::SessionEnded);
                    return;
                }
                SessionEvent::FocusCall => {
                    this.with_window(cx, |s, window, cx| s.focus_call_bar(window, cx));
                    return;
                }
                SessionEvent::Reload { anyway } => {
                    this.reload_asked(*anyway, cx);
                    return;
                }
            };
            this.wanted = None;
            this.wanted_message = None;
            this.not_found = None;
            if this.unconfirmed.as_ref() != Some(c) {
                this.unconfirmed = None;
            }
            this.remember(c);
            let at = this.opened_at.take().filter(|m| m.conversation == *c);
            this.address_at = at.clone();
            cx.emit(ShellEvent::Navigated(match at {
                Some(m) => Route::Message {
                    ws: this.ws.clone(),
                    conv: c.0.to_string(),
                    ts: m.ts.0.to_string(),
                },
                None => Route::Conversation {
                    ws: this.ws.clone(),
                    conv: c.0.to_string(),
                },
            }));
        });
        let search = Self::watch_sidebar(&sidebar, window, cx);
        let lost = cx.on_focus_lost(window, Self::regain_focus);
        // Nothing is open yet: the shell holds the keyboard so its shortcuts work.
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            session,
            sidebar,
            pane: None,
            ws,
            wanted: None,
            wanted_message: None,
            opened_at: None,
            address_at: None,
            app_url: String::new(),
            demo: false,
            not_found: None,
            unconfirmed: None,
            call_bar: None,
            side: None,
            attendees: None,
            reload_wait: None,
            reload_stalled: false,
            thread: None,
            search: None,
            overlay: None,
            restore_focus: None,
            keyboard_in_main: false,
            delete: None,
            switcher: Switcher::default(),
            focus,
            viewer: None,
            viewer_sub: None,
            window: None,
            settings: None,
            settings_button: cx.focus_handle().tab_stop(true),
            search_button: cx.focus_handle().tab_stop(true),
            _subs: vec![seen, picked, search, lost],
        }
    }

    /// Shows `view` beside the conversation, or closes the panel.
    pub fn set_side(&mut self, view: Option<AnyView>, window: &mut Window, cx: &mut Context<Self>) {
        self.drop_attendees(cx);
        self.side = view;
        self.take_focus(window, cx);
        cx.notify();
    }

    /// Shows `view` over the window, or closes it. `focus` is the view's own
    /// focus handle: it takes focus while open, and what had focus before gets
    /// it back on close.
    pub fn set_overlay(
        &mut self,
        view: Option<(AnyView, FocusHandle)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.drop_viewer(cx);
        match view {
            Some((v, focus)) => {
                if self.overlay.is_none() {
                    self.restore_focus = window.focused(cx);
                    self.note_composer(window, cx);
                }
                window.focus(&focus, cx);
                self.overlay = Some((v, focus));
            }
            None => {
                if self.overlay.take().is_some()
                    && let Some(prev) = self.restore_focus.take()
                {
                    window.focus(&prev, cx);
                }
            }
        }
        cx.notify();
    }

    /// The keyboard goes to the open conversation's composer, or to the shell
    /// itself where there is none (its shortcuts need focus inside it).
    fn focus_pane(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.keyboard_in_main
            && let Some(h) = self.thread_composer_focus(cx)
        {
            window.focus(&h, cx);
            return;
        }
        match &self.pane {
            Some(p) => {
                let h = gpui::Focusable::focus_handle(p.composer.read(cx), cx);
                window.focus(&h, cx);
            }
            None => window.focus(&self.focus, cx),
        }
    }

    /// What held the keyboard is no longer drawn (a call bar button that went
    /// with the role or the call, a row that scrolled away) and nothing took
    /// its place: without this no key reaches the shell. The attendee list
    /// keeps what was its own; the rest goes to the composer.
    fn regain_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay.is_some() || self.settings.is_some() {
            return;
        }
        // This runs at the end of a draw, where moving the focus asks for no
        // new one; a text field takes typing only once drawn with the focus.
        window.defer(cx, |window, _| window.refresh());
        let list = self
            .attendee_panel()
            .map(|p| gpui::Focusable::focus_handle(p, cx));
        if let Some(list) = &list
            && window.focus_lost_restore_target(cx).as_ref() == Some(list)
        {
            window.focus(list, cx);
            return;
        }
        self.focus_pane(window, cx);
        // In a narrow window a panel takes the composer's place.
        if !window.focused(cx).is_some_and(|h| h.is_rendered(window)) {
            window.focus(list.as_ref().unwrap_or(&self.focus), cx);
        }
    }

    /// The Settings button's focus handle (focus returns to it when the panel closes).
    /// The landmark roles the shell draws, outermost first: the sidebar's
    /// navigation and the conversation's main.
    pub fn landmarks(&self) -> [gpui::Role; 2] {
        [SIDEBAR_LANDMARK, MAIN_LANDMARK]
    }

    pub fn settings_button(&self) -> &FocusHandle {
        &self.settings_button
    }

    /// The open settings panel, if any.
    pub fn settings_panel(&self) -> Option<&Entity<SettingsPanel>> {
        self.settings.as_ref().map(|(p, _)| p)
    }

    /// Opens the settings panel (a second call keeps the one that is open) and
    /// moves the keyboard focus into it.
    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() {
            return;
        }
        if self.viewer.is_some() {
            self.set_overlay(None, window, cx);
        }
        let panel = cx.new(SettingsPanel::new);
        let sub = cx.subscribe_in(
            &panel,
            window,
            |this, _, SettingsPanelEvent::Close, window, cx| {
                this.settings = None;
                window.focus(&this.settings_button, cx);
                cx.notify();
            },
        );
        let first = panel.read(cx).focus_handle().clone();
        window.focus(&first, cx);
        self.settings = Some((panel, sub));
        cx.notify();
    }

    /// With the panel open, focus is somewhere inside the window so that
    /// Escape reaches it; focus already set (the composer) stays. (The root
    /// is not tracked yet at this point, so `contains_focused` cannot tell.)
    fn take_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.side.is_some() && window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
    }

    /// Runs `f` with the window once the current update is over (a session
    /// change has no window of its own). Nothing happens before the first draw.
    fn with_window(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
    ) {
        let Some(handle) = self.window else {
            return;
        };
        let shell = cx.entity();
        cx.defer(move |cx| {
            handle
                .update(cx, |_, window, cx| {
                    shell.update(cx, |s, cx| f(s, window, cx))
                })
                .ok();
        });
    }

    /// Escape closes the overlay first, then the side panel; with neither
    /// open it is not ours.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.viewer.is_some() {
            self.close_viewer(window, cx);
            return true;
        }
        if self.delete.is_some() {
            self.close_delete(false, window, cx);
            return true;
        }
        if self.switcher().is_some() {
            self.close_switcher(window, cx);
            return true;
        }
        if self.overlay.is_some() {
            self.set_overlay(None, window, cx);
            return true;
        }
        if self.close_search(window, cx)
            || self.close_thread(window, cx)
            || self.close_attendee_panel(window, cx)
        {
            return true;
        }
        if self.side.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    /// The conversation the address named that this workspace does not have.
    pub fn not_found(&self) -> Option<&ConversationId> {
        self.not_found.as_ref()
    }

    pub fn session(&self) -> &Entity<WebSession> {
        &self.session
    }

    /// The live_call bar of the open conversation (only with a call port).
    pub fn live_call_bar(&self) -> Option<&Entity<LiveCallBar<WebSession>>> {
        self.pane.as_ref().and_then(|p| p.live_calls.as_ref())
    }

    /// The call bar, while a call is joining or running.
    pub fn call_bar(&self) -> Option<&Entity<CallBar>> {
        self.call_bar.as_ref().map(|(b, _)| b)
    }

    /// The composer of the open conversation.
    pub fn composer(&self) -> Option<&Entity<Composer<WebSession>>> {
        self.pane.as_ref().map(|p| &p.composer)
    }

    /// The conversation shown, if any.
    pub fn conversation(&self) -> Option<&ConversationId> {
        self.pane.as_ref().map(|p| &p.conversation)
    }

    /// Tells the shell the app's own address (`https://host/app/`).
    pub fn set_app_url(&mut self, url: &str) {
        self.app_url = url.to_owned();
    }

    /// The demo workspace: a note says so and links to Download, and there
    /// is nothing to sign out of.
    pub fn set_demo(&mut self, demo: bool) {
        self.demo = demo;
    }

    /// Opens `url` in the app when it is a link to a conversation or message
    /// of this workspace on this server; false means the link is not ours and
    /// the browser takes it.
    pub fn open_link(&mut self, url: &str, cx: &mut Context<Self>) -> bool {
        if self.app_url.is_empty() {
            return false;
        }
        let route = match Route::from_app_link(&self.app_url, url) {
            Some(r @ (Route::Conversation { .. } | Route::Message { .. })) => r,
            _ => return false,
        };
        let (ws, conv) = match &route {
            Route::Conversation { ws, conv } | Route::Message { ws, conv, .. } => (ws, conv),
            _ => return false,
        };
        if *ws != self.ws {
            return false;
        }
        // A conversation this workspace does not list is no place to go: the
        // open one stays and the browser takes the link like any other.
        let c = ConversationId(conv.as_str().into());
        let unknown = {
            let s = self.session.read(cx);
            s.ready() && !s.knows(&c)
        };
        if unknown {
            return false;
        }
        self.set_route(&route, cx);
        true
    }

    /// Puts the address back on the conversation once the window it was
    /// opened at is the live end again and the jump is over (jump to latest),
    /// or the jump found no message (the newest ones are shown).
    fn leave_message_address(&mut self, cx: &mut Context<Self>) {
        let Some(m) = &self.address_at else { return };
        let c = m.conversation.clone();
        let (selected, live) = {
            let s = self.session.read(cx);
            (
                s.selected() == Some(&c),
                s.state().windows.get(&c).is_some_and(|w| w.is_live())
                    && s.state().jump.as_ref().is_none_or(|j| j.conversation != c),
            )
        };
        if !selected {
            self.address_at = None;
        } else if live {
            self.address_at = None;
            cx.emit(ShellEvent::Navigated(Route::Conversation {
                ws: self.ws.clone(),
                conv: c.0.to_string(),
            }));
        }
    }

    /// Follows the address bar.
    pub fn set_route(&mut self, route: &Route, cx: &mut Context<Self>) {
        match route {
            Route::Conversation { ws, conv } if *ws == self.ws => {
                self.wanted = Some(ConversationId(conv.as_str().into()));
                self.wanted_message = None;
                self.address_at = None;
                self.resolve(cx);
            }
            Route::Message { ws, conv, ts } if *ws == self.ws => {
                self.wanted = Some(ConversationId(conv.as_str().into()));
                self.wanted_message = Some(MessageTs(ts.as_str().into()));
                self.resolve(cx);
            }
            // Another workspace's address is not ours to follow.
            Route::Conversation { .. } | Route::Message { .. } => {}
            Route::Workspace { ws } if *ws != self.ws => {}
            Route::Home | Route::Workspace { .. } => {
                self.wanted = None;
                self.not_found = None;
                self.session.update(cx, |s, cx| s.close(cx));
                cx.notify();
            }
        }
    }

    /// Opens the conversation the address names: at once when the cache
    /// knows it (the kept messages are on screen without waiting for the
    /// server), judged missing only once the server listed the conversations
    /// (nothing is asked of the server for a guess).
    fn resolve(&mut self, cx: &mut Context<Self>) {
        self.confirm_cached(cx);
        let Some(c) = self.wanted.clone() else {
            return;
        };
        let (ready, known, open) = {
            let s = self.session.read(cx);
            (s.ready(), s.knows(&c), s.selected() == Some(&c))
        };
        if !ready && !known {
            return;
        }
        self.wanted = None;
        let message = self.wanted_message.take();
        let cached = (!ready).then(|| c.clone());
        if known {
            self.not_found = None;
            match message {
                // Opened at the message, not at the newest page first: that
                // would race the window the jump detaches.
                Some(ts) => {
                    let id = MessageId {
                        conversation: c.clone(),
                        ts,
                    };
                    self.opened_at = Some(id.clone());
                    self.session.update(cx, |s, cx| s.open_at(id, cx));
                }
                None => self.session.update(cx, |s, cx| {
                    if !open {
                        s.open(c.clone(), cx);
                    }
                    // The plain address means the newest messages.
                    if s.state().windows.get(&c).is_some_and(|w| !w.is_live()) {
                        s.jump_to_latest(c, cx);
                    }
                }),
            }
            self.unconfirmed = cached;
        } else {
            self.not_found = Some(c);
            self.session.update(cx, |s, cx| s.close(cx));
        }
        cx.notify();
    }

    /// A conversation opened from the cache that the server's list lacks is
    /// not found after all.
    fn confirm_cached(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.unconfirmed.clone() else {
            return;
        };
        let (ready, known, open) = {
            let s = self.session.read(cx);
            (s.ready(), s.knows(&c), s.selected() == Some(&c))
        };
        if !open {
            self.unconfirmed = None;
        } else if ready && !known {
            self.unconfirmed = None;
            self.not_found = Some(c);
            self.session.update(cx, |s, cx| s.close(cx));
            cx.notify();
        }
    }
}

/// The site's download page for the app at `app_url`, under `path` (the
/// translated site has its own, `es/downloads/`).
fn download_url(app_url: &str, path: &str) -> String {
    url::Url::parse(app_url)
        .and_then(|app| app.join("../"))
        .and_then(|root| root.join(path))
        .map_or_else(|_| format!("/{path}"), |u| u.to_string())
}

impl Shell {
    /// The line at the top of the demo: what it is, and the way to the app.
    fn demo_note(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let colors = *cx.theme().colors();
        let l = i18n::gpui::localizer(cx);
        let say = |id: &str| l.text(&i18n::LocalizedText::new("web", id)).into_owned();
        let path = match l.locale().language.as_str() {
            lang @ ("es" | "ca") => format!("{lang}/downloads/"),
            _ => "downloads/".to_owned(),
        };
        let url = download_url(&self.app_url, &path);
        let download = button(
            "demo-download",
            say("demo-download"),
            ButtonKind::Primary,
            true,
            &colors,
        )
        .debug_selector(|| "demo-download".to_string());
        let download =
            components::controls::on_activate_app(download, move |_, cx| cx.open_url(&url));
        div()
            .id("demo-note")
            .role(gpui::Role::Note)
            .aria_label(say("demo-note"))
            .debug_selector(|| "demo-note".to_string())
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(themes::metrics::SPACE_4)
            .px(themes::metrics::SPACE_5)
            .py(themes::metrics::SPACE_4)
            .bg(colors.surface_background)
            .text_color(colors.text)
            .border_b(themes::metrics::border_width_hairline())
            .border_color(colors.border)
            .child(div().min_w_0().child(say("demo-note")))
            .child(download)
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.window.get_or_insert_with(|| window.window_handle());
        // Every frame, so a drop or paste knows which composer has the keyboard.
        self.note_composer(window, cx);
        // The page's paste listener reads this when a paste happens.
        crate::attach::set_accepting(self.accepts_files(cx));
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
        let open_settings = button(
            "open-settings",
            l.text(&i18n::LocalizedText::new("web", "settings"))
                .into_owned(),
            ButtonKind::Secondary,
            true,
            &colors,
        )
        .debug_selector(|| "open-settings".to_string())
        .track_focus(&self.settings_button);
        let this = cx.entity();
        let open_settings =
            components::controls::on_activate_app(open_settings, move |window, cx| {
                this.update(cx, |s, cx| s.open_settings(window, cx))
            });
        // Where the provider searches on its server there is a button for it
        // (Cmd+Shift+F, as on the desktop).
        let open_search = self.can_search(cx).then(|| {
            let this = cx.entity();
            let ready = self.session.read(cx).ready();
            let open = self.search.is_some();
            components::controls::on_activate_app(
                button(
                    "open-search",
                    say("search"),
                    ButtonKind::Secondary,
                    ready,
                    &colors,
                )
                .debug_selector(|| "open-search".to_string())
                .track_focus(&self.search_button)
                .aria_toggled(if open {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                }),
                move |window, cx| {
                    this.update(cx, |s, cx| {
                        s.toggle_search(true, window, cx);
                    })
                },
            )
        });
        // The roles come from `landmarks()`, the one place they are named.
        let [sidebar_role, main_role] = self.landmarks();
        let sidebar = div()
            .id("sidebar")
            .role(sidebar_role)
            .debug_selector(|| "landmark-navigation".to_string())
            .w(themes::metrics::layout_sidebar())
            .h_full()
            .flex()
            .flex_col()
            .flex_none()
            .bg(tokens.sidebar_background)
            .text_color(tokens.sidebar_text)
            .border_r(themes::metrics::border_width_hairline())
            .border_color(tokens.sidebar_border)
            .child(div().flex_1().min_h_0().child(self.sidebar.clone()))
            .child(
                div()
                    .p(themes::metrics::SPACE_5)
                    .border_t(themes::metrics::border_width_hairline())
                    .border_color(tokens.sidebar_border)
                    .flex()
                    .flex_col()
                    .gap(themes::metrics::SPACE_4)
                    .children(open_search)
                    .child(open_settings)
                    .children((!self.demo).then_some(sign_out)),
            );
        let main = div()
            .id("main")
            .role(main_role)
            .debug_selector(|| "landmark-main".to_string())
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(colors.editor_background);
        let note = self.demo.then(|| self.demo_note(cx));
        let main = main.children(note);
        let ring = self.ring_banner(cx);
        let call = self.call_row(&say, cx);
        let main = main.children(ring);
        // A browser tab has no minimum width: where the conversation would be
        // squeezed out, the side panel takes its place.
        let narrow = self.side.is_some()
            && window.viewport_size().width
                < themes::metrics::layout_sidebar()
                    + themes::metrics::LAYOUT_TIMELINE_MIN
                    + themes::metrics::layout_detail_panel();
        let side = self.side.clone().map(|v| {
            div()
                .debug_selector(|| "side-slot".to_string())
                // A press that lands on no control of the thread keeps the
                // keyboard in its composer: the panel root takes focus on a
                // press, and this runs after it.
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.keep_thread_composer(window, cx)),
                )
                .when(narrow, |d| d.flex_1().min_w_0())
                .when(!narrow, |d| {
                    d.w(themes::metrics::layout_detail_panel()).flex_none()
                })
                .h_full()
                .border_l(themes::metrics::border_width_hairline())
                .border_color(colors.border)
                .bg(colors.panel_background)
                .child(v)
        });
        // Narrow: the call bar, live_call bar and video row stay above the
        // panel; only the timeline and the composer give way to it.
        let (side_in_main, side) = if narrow { (side, None) } else { (None, side) };
        // Where the toasts dock above a composer: the conversation's, or the
        // thread's when it takes the conversation's place.
        let thread_docks = narrow && self.thread.is_some();
        if let Some(t) = &self.thread {
            t.panel.update(cx, |p, _| p.set_dock_toasts(thread_docks));
        }
        let docked = thread_docks || (!narrow && self.pane.is_some());
        let main = match &self.pane {
            Some(p) => {
                let s = self.session.read(cx);
                // The LiveCall button: Start where no call runs, Join where one
                // does (nothing without a call port or while in the call).
                let mut actions = HeaderActions::default();
                if components::live_call_action(s, &p.conversation, cx).is_some() {
                    let session = self.session.clone();
                    actions.live_call = Some(std::rc::Rc::new(move |c, _, cx| {
                        session.update(cx, |s, cx| {
                            components::LiveCallSource::join_live_call(s, c.clone(), cx)
                        });
                    }));
                }
                if s.can_start_webinar(&p.conversation) {
                    let session = self.session.clone();
                    actions.webinar = Some(components::HeaderAction {
                        label: say("start-webinar").into(),
                        run: std::rc::Rc::new(move |c, _, cx| {
                            session.update(cx, |s, cx| s.start_webinar(c.clone(), cx));
                        }),
                    });
                }
                let header = s.state().conversations.get(&p.conversation).map(|c| {
                    components::conversation_header(s, s.state(), c, &theme, &actions, cx)
                });
                if narrow {
                    main.children(call)
                        .children(p.live_calls.clone())
                        .children(self.video_row(window, cx))
                        .children(side_in_main)
                } else {
                    main.children(header)
                        .children(call)
                        .children(p.live_calls.clone())
                        .child(
                            div()
                                .debug_selector(|| "main-timeline".to_string())
                                .flex_1()
                                .min_h_0()
                                .child(p.timeline.clone()),
                        )
                        .children(self.video_row(window, cx))
                        .child(components::Toasts::dock(window, cx))
                        .child(
                            div()
                                .debug_selector(|| "main-composer".to_string())
                                .child(p.composer.clone()),
                        )
                }
            }
            None => {
                // No pane, so no row for a video that goes on: take the stage back.
                if !self.session.read(cx).call_video().is_empty() {
                    self.session.update(cx, |s, _| s.clear_stage());
                }
                let main = main.children(call);
                if side_in_main.is_some() {
                    main.children(side_in_main)
                } else {
                    main.child(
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
            }
        };
        let main = main.when(!docked, |m| {
            m.relative().child(components::Toasts::overlay(window, cx))
        });
        let overlay = self.overlay.clone().map(|(v, _)| {
            div()
                .id("shell-scrim")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(tokens.bg_overlay)
                .child(v)
        });
        div()
            .id("shell")
            .key_context("Shell")
            // Tracked so the shell's shortcuts have somewhere to arrive when
            // nothing inside holds the keyboard. A press on blank space must
            // not move focus here and blur the composer, so it is claimed
            // before the tracked root takes it.
            .track_focus(&self.focus)
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                if (ev.keystroke.key == "escape" && this.escape(window, cx))
                    || this.switch_shortcut(ev, window, cx)
                    || this.search_shortcut(ev, window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .relative()
            .size_full()
            .flex()
            .child(sidebar)
            .child(main)
            .children(side)
            .children(overlay)
            .children(self.settings.as_ref().map(|(p, _)| p.clone()))
    }
}
