//! The root view: the first-run look of the desktop app (Welcome, the provider
//! step and the sign-in screen from `components`) with the web sign-in behind it.

use std::rc::Rc;
use std::sync::Arc;

use components::controls::{ButtonKind, button};
use components::onboarding::{Onboarding, ProviderCard};
use components::sign_in::{Capability, SignInScreen};
use domain::{ChatProvider, ContentEncoder, ProviderError};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, IntoElement, Render, Task, Window, div,
    prelude::*,
};
use i18n::LocalizedText;
use settings::WorkspaceKey;
use themes::ActiveTheme;

use crate::callback::Callback;
use crate::config::BootConfig;
use crate::device_store::{self, Eraser};
use crate::route::Route;
use crate::session::WebSession;
use crate::shell::{Shell, ShellEvent};
use crate::sign_in::WebSignIn;

/// A started provider and the wire markup it speaks, so the composer and the
/// provider agree on mentions and links without the app naming any provider.
#[derive(Clone)]
pub struct Started {
    pub provider: Arc<dyn ChatProvider>,
    pub encoder: Arc<dyn ContentEncoder>,
    pub parser: Arc<dyn domain::ContentParser>,
    /// The call port, when the page can run calls. Without one the session
    /// advertises no call capability.
    pub port: Option<crate::call::SharedPort>,
    /// Where the session keeps what outlives it: unsent messages and drafts.
    pub store: Arc<dyn store::Store>,
    /// Whether the store outlives the tab (false: memory, as in a private
    /// window).
    pub durable: bool,
}

impl Started {
    /// A provider that takes plain text.
    pub fn plain(provider: Arc<dyn ChatProvider>) -> Started {
        Started {
            provider,
            encoder: Arc::new(domain::PlainEncoder),
            parser: Arc::new(domain::PlainParser),
            port: None,
            store: Arc::new(store::MemoryStore::default()),
            durable: true,
        }
    }
}

/// Starts the provider of a workspace kept in the tab (the browser wires the
/// real one; the tests a fake).
pub type Starter = Rc<dyn Fn(WorkspaceKey, &mut App) -> Task<Result<Started, ProviderError>>>;

/// How the page was reached, decided at boot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resume {
    /// Nothing kept: the sign-in screen.
    SignIn,
    /// A workspace kept in the tab (a reload).
    Kept(WorkspaceKey),
    /// Back from the server's sign-in pages: the page's address with the answer,
    /// and the session kept in the tab, which an answer that is not this tab's
    /// own (a forged one) leaves running.
    Callback(String, Option<WorkspaceKey>),
    /// The server's answer was a refusal (the page's address with it). Shown
    /// only when it carries the `state` of the sign-in this tab started.
    Denied(String),
    /// The demo page: nothing to resume, the invented workspace opens.
    #[cfg(feature = "demo")]
    Demo,
}

impl Resume {
    /// How the page was reached. `kept` are the workspace ids kept in the tab;
    /// the address names the one to resume when it can, else the first. A kept
    /// session wins over a refusal, which nothing has vouched for yet.
    pub fn from_boot(
        answer: Option<Callback>,
        callback_url: &str,
        kept: &[String],
        route: &Route,
    ) -> Resume {
        let named = match route {
            Route::Workspace { ws }
            | Route::Conversation { ws, .. }
            | Route::Message { ws, .. } => Some(ws),
            Route::Home => None,
        };
        let kept = named
            .and_then(|n| kept.iter().find(|k| *k == n))
            .or_else(|| kept.first())
            .map(|id| WorkspaceKey::new("native", id.clone()));
        match (answer, kept) {
            (Some(a @ Callback::Code { .. }), kept) => {
                Resume::Callback(a.to_url(callback_url), kept)
            }
            (Some(a @ Callback::Denied { .. }), None) => Resume::Denied(a.to_url(callback_url)),
            (_, Some(ws)) => Resume::Kept(ws),
            (None, None) => Resume::SignIn,
        }
    }
}

/// What the root tells the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RootEvent {
    /// The address bar should show this route.
    Navigated(Route),
}

enum Phase {
    SignIn,
    Starting,
    Shell(Entity<Shell>),
    /// A sentence (a `web` message id) and a way back to the sign-in screen;
    /// `retry` is the kept session to start again (the server was not reached).
    Notice {
        id: &'static str,
        retry: Option<WorkspaceKey>,
    },
}

pub struct WebRoot {
    onboarding: Entity<Onboarding>,
    sign_in: Rc<WebSignIn>,
    flow: native_web::WebSignIn,
    starter: Starter,
    phase: Phase,
    route: Route,
    /// The app's own address, for telling its links from others.
    app_url: String,
    /// The workspace of the shell, for signing out.
    workspace: Option<WorkspaceKey>,
    /// The demo page: the shell says so and offers the download.
    demo: bool,
    /// Removes a device database by name: asked whenever a session ends for
    /// good (sign-out, the server ending it, an expired one at start).
    eraser: Eraser,
    /// The window the shell's views are made in.
    window: gpui::AnyWindowHandle,
    _task: Option<Task<()>>,
}

impl EventEmitter<RootEvent> for WebRoot {}

impl Phase {
    /// The role the root gives the whole phase: the shell draws its own main
    /// landmark, every other phase is one.
    fn landmark(&self) -> Option<gpui::Role> {
        match self {
            Phase::Shell(_) => None,
            _ => Some(crate::shell::MAIN_LANDMARK),
        }
    }
}

/// The phase's content, in the main landmark when the phase has one.
fn in_landmark(role: Option<gpui::Role>, content: impl IntoElement) -> gpui::AnyElement {
    match role {
        Some(role) => div()
            .id("phase-main")
            .role(role)
            .debug_selector(|| "landmark-phase-main".to_string())
            .size_full()
            .child(content)
            .into_any_element(),
        None => content.into_any_element(),
    }
}

fn say(cx: &App, id: &str) -> String {
    i18n::gpui::localizer(cx)
        .text(&LocalizedText::new("web", id))
        .into_owned()
}

impl WebRoot {
    pub fn new(
        config: BootConfig,
        flow: native_web::WebSignIn,
        starter: Starter,
        eraser: Eraser,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sign_in = WebSignIn::new(&config, flow.clone());
        let screen = cx.new(|cx| SignInScreen::new(sign_in.clone(), cx));
        let provider = ProviderCard {
            name: components::sign_in::SignIn::provider_name(&*sign_in),
            description: components::sign_in::SignIn::provider_description(&*sign_in),
            capabilities: &[Capability::Messages],
            logo: components::sign_in::SignIn::provider_logo(&*sign_in),
        };
        let onboarding = cx.new(|cx| Onboarding::new(vec![provider], screen, cx));
        Self {
            onboarding,
            sign_in,
            flow,
            starter,
            phase: Phase::SignIn,
            route: Route::Home,
            app_url: config.app_url().to_owned(),
            workspace: None,
            demo: false,
            eraser,
            window: window.window_handle(),
            _task: None,
        }
    }

    /// The landmark roles the page has in this phase, outermost first: exactly
    /// one main in every phase (the shell's own, or the root's around the
    /// sign-in, starting and notice screens).
    pub fn landmarks(&self, cx: &App) -> Vec<gpui::Role> {
        let mut roles: Vec<gpui::Role> = self.phase.landmark().into_iter().collect();
        if let Phase::Shell(shell) = &self.phase {
            roles.extend(shell.read(cx).landmarks());
        }
        roles
    }

    pub fn onboarding(&self) -> &Entity<Onboarding> {
        &self.onboarding
    }

    /// Whether the user types the server address (the site copy).
    pub fn asks_for_server(&self) -> bool {
        self.sign_in.asks_for_server()
    }

    /// The label of the sign-in button the screen shows, in the current language.
    pub fn sign_in_label(&self, cx: &gpui::App) -> String {
        let loc = i18n::gpui::localizer(cx);
        components::sign_in::SignIn::options(&*self.sign_in)
            .first()
            .map(|o| o.label.resolve(&loc))
            .unwrap_or_default()
    }

    pub fn route(&self) -> &Route {
        &self.route
    }

    /// Files dropped on the page or pasted from the clipboard: staged on the
    /// open conversation. Nothing without a signed-in shell.
    pub fn attach_files(&mut self, files: Vec<crate::attach::PickedFile>, cx: &mut Context<Self>) {
        if let Phase::Shell(shell) = &self.phase {
            shell.update(cx, |s, cx| s.attach_files(files, cx));
        }
    }

    /// The signed-in window, once there is one.
    pub fn shell(&self) -> Option<&Entity<Shell>> {
        match &self.phase {
            Phase::Shell(s) => Some(s),
            _ => None,
        }
    }

    /// The id of the sentence shown instead of the app, if any.
    pub fn notice(&self) -> Option<&'static str> {
        match self.phase {
            Phase::Notice { id, .. } => Some(id),
            _ => None,
        }
    }

    /// Whether the notice offers to try again with the kept session.
    pub fn can_retry(&self) -> bool {
        matches!(self.phase, Phase::Notice { retry: Some(_), .. })
    }

    /// Starts the kept session again after a notice that offers it.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if let Phase::Notice {
            retry: Some(ws), ..
        } = &self.phase
        {
            let ws = ws.clone();
            self.start(ws, cx);
        }
    }

    /// Whether the app is signing in or starting the provider.
    pub fn is_starting(&self) -> bool {
        matches!(self.phase, Phase::Starting)
    }

    /// Follows the address bar.
    pub fn set_route(&mut self, route: Route, cx: &mut Context<Self>) {
        if self.route != route {
            self.route = route;
            if let Phase::Shell(shell) = &self.phase {
                let route = self.route.clone();
                shell.update(cx, |s, cx| s.set_route(&route, cx));
            }
            cx.notify();
        }
    }

    /// Carries on from how the page was reached.
    pub fn resume(&mut self, how: Resume, cx: &mut Context<Self>) {
        match how {
            Resume::SignIn => {}
            Resume::Kept(ws) => self.start(ws, cx),
            Resume::Callback(url, kept) => {
                self.phase = Phase::Starting;
                let flow = self.flow.clone();
                let eraser = self.eraser.clone();
                // Read before the sign-in replaces the row of its workspace.
                let before = flow.accounts();
                self._task = Some(cx.spawn(async move |this, cx| {
                    let done = flow.complete(&url).await;
                    if let Ok(c) = &done {
                        // Another user or server on the same workspace took the
                        // row: the earlier database has no row to be found by.
                        if let Some(name) =
                            device_store::replaced_database(&before, &flow.accounts(), &c.key)
                        {
                            eraser(&name);
                        }
                    }
                    this.update(cx, |this, cx| match done {
                        Ok(c) => this.start(c.key, cx),
                        Err(native_web::sign_in::FlowError::NotStarted) if kept.is_some() => {
                            // Not this tab's own answer: the session goes on.
                            this.start(kept.unwrap(), cx)
                        }
                        Err(e) => {
                            log::warn!("sign-in did not finish: {e:?}");
                            this.phase = Phase::Notice {
                                id: "sign-in-failed",
                                retry: None,
                            };
                            cx.notify();
                        }
                    })
                    .ok();
                }));
            }
            #[cfg(feature = "demo")]
            Resume::Demo => {
                if self.route == Route::Home {
                    self.route = Route::Conversation {
                        ws: crate::demo::WORKSPACE.into(),
                        conv: crate::demo::CONVERSATION.into(),
                    };
                }
                self.demo = true;
                self.start(crate::demo::workspace_key(), cx);
            }
            Resume::Denied(url) => {
                self.phase = Phase::Starting;
                let flow = self.flow.clone();
                self._task = Some(cx.spawn(async move |this, cx| {
                    // `complete` checks the `state` against this tab's sign-in
                    // and burns it; a refusal that is not ours says nothing.
                    let done = flow.complete(&url).await;
                    this.update(cx, |this, cx| {
                        this.phase = match done {
                            Err(native_web::sign_in::FlowError::Denied(_)) => Phase::Notice {
                                id: "sign-in-denied",
                                retry: None,
                            },
                            _ => Phase::SignIn,
                        };
                        cx.notify();
                    })
                    .ok();
                }));
            }
        }
        cx.notify();
    }

    fn start(&mut self, ws: WorkspaceKey, cx: &mut Context<Self>) {
        self.phase = Phase::Starting;
        let started = (self.starter)(ws.clone(), cx);
        let flow = self.flow.clone();
        // Read before the row goes: it names the database.
        let database = self.database_of(&ws);
        let eraser = self.eraser.clone();
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = started.await;
            if matches!(result, Err(ProviderError::SessionExpired)) {
                // The session is over for good: the copy of what it kept
                // goes (no store is open this visit, so it goes by name), and
                // the dead tokens, so a reload does not try them again.
                if let Some(name) = &database {
                    eraser(name);
                }
                if let Err(e) = flow.forget(&ws).await {
                    log::warn!("could not drop the ended session: {e}");
                }
            }
            this.update(cx, |this, cx| match result {
                Ok(started) => this.show(ws, started, cx),
                Err(e) => {
                    log::warn!("could not start the session: {e}");
                    this.phase = match e {
                        ProviderError::SessionExpired => Phase::Notice {
                            id: "session-ended",
                            retry: None,
                        },
                        _ => Phase::Notice {
                            id: "start-failed",
                            retry: Some(ws),
                        },
                    };
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    fn show(&mut self, ws: WorkspaceKey, started: Started, cx: &mut Context<Self>) {
        let id = ws.id.0.to_string();
        let session = cx.new(|cx| {
            let mut s =
                WebSession::start_with_store(started.provider, started.port, started.store, cx);
            s.set_encoder(started.encoder);
            s.set_parser(started.parser);
            s.set_durable(started.durable);
            s
        });
        let Ok(shell) = self.window.update(cx, |_, window, cx| {
            cx.new(|cx| Shell::new(session, id, window, cx))
        }) else {
            return;
        };
        let app_url = self.app_url.clone();
        let demo = self.demo;
        shell.update(cx, |s, _| {
            s.set_app_url(&app_url);
            s.set_demo(demo);
        });
        cx.subscribe(&shell, |this, _, ev: &ShellEvent, cx| match ev {
            ShellEvent::Navigated(route) => {
                this.route = route.clone();
                cx.emit(RootEvent::Navigated(route.clone()));
            }
            ShellEvent::SignOut => this.sign_out(cx),
            ShellEvent::SessionEnded => this.session_ended(cx),
        })
        .detach();
        // An address naming a workspace this tab did not resume is put on the
        // one that is open.
        let names_other = match &self.route {
            Route::Workspace { ws: w }
            | Route::Conversation { ws: w, .. }
            | Route::Message { ws: w, .. } => *w != ws.id.0.as_ref() as &str,
            Route::Home => false,
        };
        if names_other {
            self.route = Route::Workspace {
                ws: ws.id.0.to_string(),
            };
            cx.emit(RootEvent::Navigated(self.route.clone()));
        }
        self.workspace = Some(ws);
        self.phase = Phase::Shell(shell.clone());
        let route = self.route.clone();
        shell.update(cx, |s, cx| s.set_route(&route, cx));
        cx.notify();
    }

    /// The session of the shell, if one is showing.
    fn shell_session(&self, cx: &Context<Self>) -> Option<Entity<WebSession>> {
        match &self.phase {
            Phase::Shell(shell) => Some(shell.read(cx).session().clone()),
            _ => None,
        }
    }

    /// The server ended the running session: the dead tokens go, as at start,
    /// and so does what the session kept on this device.
    fn session_ended(&mut self, cx: &mut Context<Self>) {
        // Its tokens are dead: the port is told, and the store is closed and
        // wiped as at sign-out (nothing needs the server for that).
        let wiped = self
            .shell_session(cx)
            .map(|session| session.update(cx, |s, cx| s.session_gone(cx)));
        let Some(ws) = self.workspace.take() else {
            return;
        };
        let flow = self.flow.clone();
        let database = self.database_of(&ws);
        let eraser = self.eraser.clone();
        self.phase = Phase::Notice {
            id: "session-ended",
            retry: None,
        };
        self.route = Route::Home;
        cx.emit(RootEvent::Navigated(Route::Home));
        self._task = Some(cx.spawn(async move |_, _| {
            if let Some(wiped) = wiped {
                wiped.await;
            }
            if let Some(name) = &database {
                eraser(name);
            }
            if let Err(e) = flow.forget(&ws).await {
                log::warn!("could not drop the ended session: {e}");
            }
        }));
        cx.notify();
    }

    /// The name of the device database of `ws`, from its account row (which
    /// must still be there).
    fn database_of(&self, ws: &WorkspaceKey) -> Option<String> {
        device_store::database_for(&self.flow.accounts(), ws)
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        // The call is left, at the provider too, before the tokens go.
        let left = self
            .shell_session(cx)
            .map(|session| session.update(cx, |s, cx| s.teardown(cx)));
        let Some(ws) = self.workspace.take() else {
            return;
        };
        let flow = self.flow.clone();
        let database = self.database_of(&ws);
        let eraser = self.eraser.clone();
        self.phase = Phase::Starting;
        self.route = Route::Home;
        cx.emit(RootEvent::Navigated(Route::Home));
        self._task = Some(cx.spawn(async move |this, cx| {
            if let Some(left) = left {
                left.await;
            }
            // The store was closed and wiped by the teardown: the database
            // goes too, so nothing of it stays on the device.
            if let Some(name) = &database {
                eraser(name);
            }
            if let Err(e) = flow.sign_out_account(&ws).await {
                log::warn!("sign-out: {e}");
            }
            this.update(cx, |this, cx| {
                this.phase = Phase::SignIn;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}

impl Render for WebRoot {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !matches!(self.phase, Phase::Shell(_)) {
            // No window to stage a file on: the page keeps its own paste.
            crate::attach::set_accepting(false);
        }
        let colors = *cx.theme().colors();
        let (family, size) = components::live_settings::ui_font(cx);
        let frame = div()
            .size_full()
            .font_family(family)
            .text_size(size)
            .bg(colors.background)
            .text_color(colors.text);
        let centered = |text: String| {
            div()
                .size_full()
                .flex()
                .flex_col()
                .gap(themes::metrics::SPACE_5)
                .items_center()
                .justify_center()
                .child(text)
        };
        let landmark = self.phase.landmark();
        match &self.phase {
            Phase::SignIn => frame.child(in_landmark(landmark, self.onboarding.clone())),
            Phase::Shell(shell) => frame.child(in_landmark(landmark, shell.clone())),
            Phase::Starting => frame.child(in_landmark(landmark, centered(say(cx, "starting")))),
            Phase::Notice { id, retry } => {
                let mut view = centered(say(cx, id));
                if retry.is_some() {
                    view = view.child(
                        button(
                            "try-again",
                            say(cx, "try-again"),
                            ButtonKind::Primary,
                            true,
                            &colors,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                    );
                }
                frame.child(in_landmark(
                    landmark,
                    view.child(
                        button(
                            "back-to-sign-in",
                            say(cx, "sign-in"),
                            if retry.is_some() {
                                ButtonKind::Secondary
                            } else {
                                ButtonKind::Primary
                            },
                            true,
                            &colors,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.phase = Phase::SignIn;
                            cx.notify();
                        })),
                    ),
                ))
            }
        }
    }
}
