//! A workspace layout over a [`Scenario`]: sidebar, timeline, composer and
//! thread panel as the app composes them, driven by [`ScenarioSession`].

use std::rc::Rc;
use std::sync::Arc;

use ::media::{ImageCache, MediaError, MediaFetcher};
use anyhow::Result;
use components::sign_in::{
    SignIn, SignInError, SignInOption, SignInResult, SignInScreen, SignInText,
};
use components::workspace_picker::{
    RefreshStep, WorkspaceAdder, WorkspacePicker, WorkspacePickerModel,
};
use components::{
    Composer, HeaderActions, PluginPanel, SearchPanel, Sidebar, ThreadPanel, Timeline,
};
use domain::{ConversationId, ImageRef, MessageId};
use futures::future::BoxFuture;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render,
    Styled as _, Window, div, px,
};
use image::RgbaImage;
use settings::{Clock, WorkspaceKey};
use themes::{ActiveTheme as _, parla_tokens};

use crate::harness::UiHarness;
use crate::scenario::{Chrome, Scenario};
use crate::source::ScenarioSession;

/// Draws a banner strip; the host supplies it because banners live in the app crate.
pub type BannerFn = Box<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// Builds the toasts the stage shows (the host localises their text).
pub type ToastsFn = Box<dyn Fn(&mut App) -> Vec<components::Toast>>;

/// What the stage shows on top of the scenario's own state.
#[derive(Default)]
pub struct StageOptions {
    /// Rest the pointer here (logical points) in a narrow window and wait for
    /// the tooltip under it.
    pub tooltip_at: Option<(f32, f32)>,
    /// Rest the pointer here (logical points) for a hover state.
    pub pointer_at: Option<(f32, f32)>,
    /// Drag the pointer from the first point to the second (logical points),
    /// which selects the text between them.
    pub drag: Option<((f32, f32), (f32, f32))>,
    /// Click here (logical points), which opens what is under the pointer.
    pub click_at: Option<(f32, f32)>,
    /// Right-click a link in a message at this point (logical points).
    pub link_menu_at: Option<(f32, f32)>,
    /// Open the emoji picker on the newest message, searching "kissing".
    pub picker: bool,
    /// Strip drawn above the timeline.
    pub banner: Option<BannerFn>,
    /// Draw `banner` between the timeline and the composer instead, inset
    /// to the composer's margins (the offline strip).
    pub banner_above_composer: bool,
    /// Toasts in the stack, bottom right of the main pane.
    pub toasts: Option<ToastsFn>,
    /// Open the quick switcher over the window with these items, typed with the query.
    pub switcher: Option<(Vec<components::SwitchItem>, String)>,
    /// Open the Forward dialog over the window: the conversations, the quoted
    /// message, the typed search and the index of the chosen conversation.
    pub forward: Option<(
        Vec<components::SwitchItem>,
        components::ForwardQuote,
        String,
        Option<usize>,
    )>,
    /// Open the command palette over the window with these actions, typed with the query.
    pub command_palette: Option<(Vec<components::CommandItem>, String)>,
    /// Open a notification menu at a point (logical pixels from the top left).
    pub menu: Option<(components::MenuKind, (f32, f32))>,
    /// Open the menu's notification levels (a row menu's submenu).
    pub menu_levels: bool,
    /// Add the row menu's "Move to" entry and open its submenu.
    pub menu_move: bool,
    /// Open the Conversation menu's Sound choices (a select inside a menu).
    pub menu_sound: bool,
    /// `menu` is the header's title menu: a `Row` menu with the title
    /// menu's entries (a direct message's without the levels), and the
    /// header's title drawn pressed.
    pub title_menu: bool,
    /// Show the scenario's thread as the pop-out window does: `banner` is the
    /// window header, the panel's own header is off.
    pub popout: bool,
    /// Show the scenario's conversation as its pop-out window does: no rail
    /// or sidebar, and the conversation header is the titlebar (an inset
    /// clears the traffic lights, no-op drag).
    pub popout_conversation: bool,
    /// Show the scenario as the call window does: the video fills the window
    /// above the call's controls, with no rail, sidebar or timeline.
    pub call_window: bool,
    /// With `call_window`: the header's Keep on top is on.
    pub keep_on_top: bool,
    /// With `call_window`: render at the window's minimum size.
    pub call_min_size: bool,
    /// With `call_window`: render in a tall window (the minimum width by
    /// `TALL_CALL_HEIGHT`), where a short grid must sit in the middle.
    pub call_tall: bool,
    /// With `call_window`: the chat panel is open at the right of the stage,
    /// showing the scenario's thread (as `parla::call_window` draws it).
    pub call_chat: bool,
    /// Show the scenario's call as the mini call window does (no video: the
    /// speaker's initials).
    pub call_mini: bool,
    /// Show the scenario's `region` selection overlay alone, at
    /// `REGION_STAGE` points (PAR-053).
    pub region_overlay: bool,
    /// Show the title bar alone, this wide: without a call, in the scenario's
    /// call and while that call connects, for window controls at the left and
    /// then at the right.
    pub title_bars: Option<gpui::Pixels>,
    /// The sidebar's width in logical pixels (default `layout_sidebar()`),
    /// clamped as the app does.
    pub sidebar_width: Option<f32>,
    /// The sidebar is closed: no column, the handle on the rail's edge.
    pub sidebar_collapsed: bool,
}

/// A sign-in provider with two options and a consent notice, for the sign-in screen.
struct ExampleSignIn {
    /// Strings about 40% longer, as in a pseudo-locale.
    long: bool,
    /// A sign-in that never finishes, so the screen stays on the browser bar.
    waiting: bool,
    /// The sign-in page is on another host than the typed address.
    other_host: bool,
}

impl SignIn for ExampleSignIn {
    fn provider_name(&self) -> String {
        "Example".into()
    }
    fn notice(&self) -> Vec<SignInText> {
        vec![
            if self.long {
                "This is an unofficial client, written independently of the service it connects to."
            } else {
                "This is an unofficial client."
            }
            .into(),
            if self.long {
                "It uses your own session and stores it safely in the keychain of your operating system."
            } else {
                "It uses your own session and stores it in the system keychain."
            }
            .into(),
        ]
    }
    fn manual_option(&self) -> Option<String> {
        Some("paste".into())
    }
    fn option_steps(&self, option: &str) -> Vec<SignInText> {
        if option != "paste" {
            return Vec::new();
        }
        vec![
            "Open your workspace in a browser and sign in.".into(),
            "Open the developer tools and copy the session cookie.".into(),
            "Copy the session token from the console.".into(),
            "Paste both here; Parla checks them with one read-only call.".into(),
        ]
    }
    fn option_warning(&self, option: &str) -> Option<SignInText> {
        (option == "paste").then(|| {
            SignInText::from(
                "These values act like your password. Never paste them into chats, issues or screenshots.",
            )
        })
    }
    fn option_guide(&self, option: &str) -> Option<String> {
        (option == "paste").then(|| "https://example.com/guide".to_string())
    }
    fn field_status(&self, option: &str, field: &str, value: &str) -> Option<SignInText> {
        if option == "paste" && field == "token" && value.trim().starts_with("tok-") {
            Some(SignInText::from("Looks like a session token"))
        } else {
            None
        }
    }
    fn options(&self) -> Vec<SignInOption> {
        vec![
            SignInOption {
                id: "window".into(),
                label: if self.long {
                    "Sign in with a separate browser window on this computer"
                } else {
                    "Sign in with a browser window"
                }
                .into(),
                fields: vec![],
                help: None,
                copy: None,
            },
            SignInOption {
                id: "paste".into(),
                label: if self.long {
                    "Paste a session token and cookie from your browser"
                } else {
                    "Paste a token"
                }
                .into(),
                fields: vec![components::sign_in::SignInField {
                    id: "token".into(),
                    label: if self.long {
                        "Session token copied from your browser"
                    } else {
                        "Session token"
                    }
                    .into(),
                    kind: components::sign_in::SignInFieldKind::Secret,
                }],
                help: Some(
                    if self.long {
                        "Copy the token from a browser where you are already signed in, then paste it into the field below."
                    } else {
                        "Copy the token from a browser where you are signed in."
                    }
                    .into(),
                ),
                copy: None,
            },
        ]
    }
    fn run(
        &self,
        _option: &str,
        _values: Vec<(String, String)>,
        _: futures::channel::mpsc::UnboundedSender<RefreshStep>,
        _: &dyn components::sign_in::SignInHost,
    ) -> components::sign_in::HostTask<Result<SignInResult, SignInError>> {
        if self.waiting {
            return Box::pin(std::future::pending());
        }
        if self.other_host {
            let (typed, host) = if self.long {
                (
                    "chat.a-department-with-a-long-name.example.org",
                    "accounts.xn--a-department-with-a-long-name-w9a.identity.region-one.hosting.example.net",
                )
            } else {
                ("chat.example.org", "id.example.net")
            };
            return components::sign_in::host_ready(Ok(SignInResult::ConfirmHost(
                components::sign_in::HostConfirm {
                    typed: typed.into(),
                    host: host.into(),
                    proceed: Box::new(|| Box::pin(std::future::pending())),
                },
            )));
        }
        components::sign_in::host_ready(Ok(SignInResult::Workspaces(Vec::new())))
    }
    fn sign_out(&self, _: &WorkspaceKey) -> components::sign_in::HostTask<Result<(), String>> {
        components::sign_in::host_ready(Ok(()))
    }
}

/// A decoder that shows no frames and stays where it is put, for clip scenarios.
struct StillPlayer(std::cell::Cell<u64>);

impl components::platform::VideoPlayer for StillPlayer {
    fn open(&mut self, _: &std::path::Path) -> Result<(), components::platform::ClipError> {
        Ok(())
    }
    fn play(&mut self) {}
    fn pause(&mut self) {}
    fn seek(&mut self, ms: u64) {
        self.0.set(ms);
    }
    fn frame(&mut self) -> Option<components::platform::Frame> {
        None
    }
    fn position_ms(&self) -> u64 {
        self.0.get()
    }
}

/// Opens the scenario's clip as a click and a download would, then pauses it
/// at the staged position with the staged speed, volume and captions.
fn stage_clip(
    timeline: &Entity<Timeline<ScenarioSession>>,
    session: &Entity<ScenarioSession>,
    open: &ConversationId,
    c: &crate::scenario::StagedClip,
    window: &mut Window,
    cx: &mut Context<Stage>,
) {
    let (file, msg) = session
        .read(cx)
        .state()
        .windows
        .get(open)
        .and_then(|w| {
            w.messages().iter().find_map(|m| {
                m.files
                    .iter()
                    .find(|f| &*f.id.0 == c.file)
                    .map(|f| (f.clone(), m.id.clone()))
            })
        })
        .expect("the staged clip is in the open conversation");
    // Nothing is written: the click only computes the cache path.
    let mut ctl = components::clip::ClipController::new(
        &file,
        &std::env::temp_dir(),
        Box::new(|| Box::new(StillPlayer(std::cell::Cell::new(0)))),
    );
    ctl.click();
    ctl.downloaded();
    // Seek while playing, then pause: a paused seek would wait for a frame.
    ctl.seek_to(c.position_ms);
    ctl.click();
    for _ in 0..c.speed_steps {
        ctl.cycle_speed();
    }
    if c.speed_menu {
        ctl.toggle_speed_menu();
    }
    ctl.set_volume(c.volume);
    if let Some(vtt) = c.captions {
        ctl.toggle_captions();
        ctl.captions_loaded(components::vtt::parse(vtt));
    }
    timeline.update(cx, |t, cx| t.insert_clip(file, msg, ctl, cx));
    if c.focus_seek {
        timeline.update(cx, |t, cx| t.focus_clip_seek(window, cx));
        // A key press makes the focus ring show, as after Tab. Deferred: the
        // window has no root view until the stage is built.
        let handle = window.window_handle();
        cx.defer(move |cx| {
            handle
                .update(cx, |_, window, cx| {
                    window.dispatch_event(
                        gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                            keystroke: gpui::Keystroke::parse("f19").expect("a key"),
                            is_held: false,
                            prefer_character_input: false,
                        }),
                        cx,
                    );
                })
                .ok();
        });
    }
}

/// Adds nothing: the visual scenario only captures the list in its ticked state.
struct ExampleAdder;

impl WorkspaceAdder for ExampleAdder {
    fn add(
        &self,
        _: Vec<String>,
        _: futures::channel::mpsc::UnboundedSender<components::workspace_picker::AddStep>,
        _: &dyn components::sign_in::SignInHost,
    ) -> components::sign_in::HostTask<Result<Vec<components::sign_in::Candidate>, SignInError>>
    {
        components::sign_in::host_ready(Ok(Vec::new()))
    }
}

/// The timeline and composer of a split window's second pane, and what they show.
type SecondPane = (
    Entity<Timeline<ScenarioSession>>,
    Entity<Composer<ScenarioSession>>,
    ConversationId,
);

// One short-lived stage per scenario: boxing the workspace variant buys nothing.
#[allow(clippy::large_enum_variant)]
enum Body {
    SignIn(Entity<SignInScreen>),
    WorkspacePicker(Entity<WorkspacePicker>),
    /// The pop-out thread window: the host's header over the panel.
    Popout(Entity<ThreadPanel<ScenarioSession>>),
    /// The list viewer window: the table alone.
    List(Entity<components::ListView<ScenarioSession>>),
    Workspace {
        sidebar: Entity<Sidebar<ScenarioSession>>,
        timeline: Entity<Timeline<ScenarioSession>>,
        composer: Entity<Composer<ScenarioSession>>,
        thread: Option<Entity<ThreadPanel<ScenarioSession>>>,
        /// The second pane of a split window, drawn right of the first.
        split: Option<SecondPane>,
        scheduled: Option<Entity<components::ScheduledView<ScenarioSession>>>,
        reminders: Option<Entity<components::RemindersView<ScenarioSession>>>,
        drafts: Option<Entity<components::DraftsView<ScenarioSession>>>,
        people: Option<Entity<components::PeopleDirectory<ScenarioSession>>>,
        /// The open conversation's Files tab, shown instead of the messages.
        files: Option<Entity<components::FilesTab<ScenarioSession>>>,
        /// The open conversation's canvas, shown instead of the messages.
        canvas: Option<Entity<components::CanvasView<ScenarioSession>>>,
        /// The workspace Files page, in place of the conversation.
        files_page: Option<Entity<components::FilesPage<ScenarioSession>>>,
        /// Later or Threads in place of the conversation.
        collection: Option<StageCollection>,
        /// The pins popover under the header.
        pins: Option<Entity<components::PinsPopover<ScenarioSession>>>,
        /// The bookmarks bar, drawn in the header's tab row (the Main board).
        bookmarks: Option<Entity<components::BookmarksBar<ScenarioSession>>>,
        /// The live_call bar above the timeline.
        live_call: Option<Entity<components::LiveCallBar<ScenarioSession>>>,
        /// The call bar of a running call (the call window).
        call_bar: Option<Entity<components::CallBar>>,
        /// The pill of a running call (the main window).
        call_pill: Option<Entity<components::CallPill>>,
        /// The running call's conversation, for the rail's live_call tile.
        call_title: Option<gpui::SharedString>,
        /// The call's video stage and each tile's test image.
        video: Option<StageVideo>,
        profile: Option<Entity<components::ProfilePanel<ScenarioSession>>>,
        group: Option<Entity<components::GroupPanel<ScenarioSession>>>,
        attendees: Option<Entity<components::AttendeePanel>>,
        details: Option<Entity<components::ChannelDetailsPanel<ScenarioSession>>>,
        /// A plugin view beside the timeline.
        plugin_panel: Option<Entity<PluginPanel>>,
        /// The status dialog over the window.
        dialog: Option<gpui::AnyView>,
        /// A channel admin dialog over the window, and its width.
        admin: Option<(gpui::AnyView, gpui::Pixels)>,
        search: Option<Entity<SearchPanel<ScenarioSession>>>,
        /// A cross-workspace view in place of the conversation.
        aggregate: Option<Entity<components::AggregateView<crate::source::AggregateFixture>>>,
        /// The rail and header, for scenarios that show them.
        chrome: Option<Box<Chrome>>,
        session: Entity<ScenarioSession>,
        open: ConversationId,
    },
}

enum StageCollection {
    Later(Entity<components::SavedView<ScenarioSession>>),
    Threads(Entity<components::ThreadsView<ScenarioSession>>),
}

/// Serves one small generated picture for every image, so the rail icon needs
/// no network.
struct IconFetcher;

impl MediaFetcher for IconFetcher {
    fn fetch(&self, src: &ImageRef, _: u64) -> BoxFuture<'static, Result<Vec<u8>, MediaError>> {
        // Avatars (`https://avatars.example.test/<name>.png`) get a flat colour
        // and a lighter disc per name; every other image keeps the icon.
        let avatar = match src {
            ImageRef::Web(u) => u.strip_prefix("https://avatars.example.test/"),
            ImageRef::Provider(u) => u.0.strip_prefix("https://avatars.example.test/"),
            ImageRef::Local(_) => None,
        };
        // `page-<w>x<h>`: a document page of that many pixels, a dark title
        // bar over ruled lines, so cropping and scaling of a preview show.
        if let Some(name) = avatar.and_then(|n| n.strip_prefix("page-")) {
            let (w, h) = name
                .split_once('x')
                .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
                .unwrap_or((400, 560));
            let img = RgbaImage::from_fn(w, h, |x, y| {
                let margin = x >= 32 && x + 32 < w;
                let title = margin && (28..60).contains(&y) && x < w / 2;
                let rule = margin && y > 90 && y % 24 < 6;
                let v = if title {
                    40
                } else if rule {
                    170
                } else {
                    250
                };
                image::Rgba([v, v, v, 255])
            });
            let mut out = std::io::Cursor::new(Vec::new());
            let r = img
                .write_to(&mut out, image::ImageFormat::Png)
                .map(|()| out.into_inner())
                .map_err(|_| MediaError::Decode);
            return Box::pin(std::future::ready(r));
        }
        if let Some(name) = avatar {
            // `edge-*`: a flat picture with dark blue corners, so a square
            // photo leaking outside its rounded edge shows.
            let edge = name.starts_with("edge-");
            let hue = name
                .bytes()
                .fold(7u32, |h, b| h.wrapping_mul(31) ^ u32::from(b))
                % 3;
            let (bg, fg) = match hue {
                0 => ([200, 90, 60], [250, 220, 200]),
                1 => ([70, 90, 190], [210, 220, 250]),
                _ => ([60, 150, 90], [210, 245, 220]),
            };
            let wide = name.starts_with("edge-wide");
            // `tall-*`: the same drawing on a 72x108 canvas, for a portrait photo.
            let tall = name.starts_with("tall-");
            let w = if wide { 108 } else { 72 };
            let h = if tall { 108 } else { 72 };
            let img = RgbaImage::from_fn(w, h, |x, y| {
                let y = if tall {
                    y.saturating_sub(18).min(71)
                } else {
                    y
                };
                let x = if wide {
                    x.saturating_sub(18).min(71)
                } else {
                    x
                };
                let (dx, dy) = (x as f32 - 36.0, y as f32 - 30.0);
                let head = (dx * dx + dy * dy).sqrt() < 13.0;
                let body = y > 50 && (x as f32 - 36.0).abs() < 24.0;
                let corner = edge && (wide || !(14..58).contains(&x)) && !(14..58).contains(&y);
                let c = if corner {
                    [0, 0, 120]
                } else if head || body {
                    fg
                } else {
                    bg
                };
                image::Rgba([c[0], c[1], c[2], 255])
            });
            let mut out = std::io::Cursor::new(Vec::new());
            let r = img
                .write_to(&mut out, image::ImageFormat::Png)
                .map(|()| out.into_inner())
                .map_err(|_| MediaError::Decode);
            return Box::pin(std::future::ready(r));
        }
        let gif = match src {
            ImageRef::Web(u) => u.strip_prefix("https://gifs.example.test/"),
            ImageRef::Provider(u) => u.0.strip_prefix("https://gifs.example.test/"),
            // My GIFs files in scenarios: the same pictures, nothing is read.
            ImageRef::Local(p) => p.strip_prefix("/example/Pictures/GIFs/"),
        };
        if let Some(id) = gif {
            // GIF tiles: a flat picture with two diagonal bands and a disc, a
            // different colour per id, so a tile's crop and its rounded edge show.
            let hue = id
                .bytes()
                .fold(3u32, |h, b| h.wrapping_mul(37) ^ u32::from(b))
                % 4;
            let (bg, band, fg) = match hue {
                0 => ([40, 60, 120], [90, 130, 220], [235, 240, 255]),
                1 => ([110, 50, 70], [200, 100, 130], [255, 235, 240]),
                2 => ([30, 90, 80], [70, 180, 160], [230, 255, 250]),
                _ => ([120, 90, 30], [220, 180, 80], [255, 250, 230]),
            };
            let img = RgbaImage::from_fn(96, 72, |x, y| {
                let disc = {
                    let (dx, dy) = (x as i32 - 48, y as i32 - 36);
                    dx * dx + dy * dy < 400
                };
                let stripe = ((x as i32 + y as i32) / 12) % 2 == 0;
                let c = if disc {
                    fg
                } else if stripe {
                    band
                } else {
                    bg
                };
                image::Rgba([c[0], c[1], c[2], 255])
            });
            let mut out = std::io::Cursor::new(Vec::new());
            let r = img
                .write_to(&mut out, image::ImageFormat::Png)
                .map(|()| out.into_inner())
                .map_err(|_| MediaError::Decode);
            return Box::pin(std::future::ready(r));
        }
        let img = RgbaImage::from_fn(72, 72, |x, y| {
            let on_ring = {
                let (dx, dy) = (x as f32 - 36.0, y as f32 - 36.0);
                let d = (dx * dx + dy * dy).sqrt();
                (14.0..24.0).contains(&d)
            };
            if on_ring {
                image::Rgba([250, 250, 250, 255])
            } else {
                image::Rgba([30, 110, 90, 255])
            }
        });
        let mut out = std::io::Cursor::new(Vec::new());
        let r = img
            .write_to(&mut out, image::ImageFormat::Png)
            .map(|()| out.into_inner())
            .map_err(|_| MediaError::Decode);
        Box::pin(std::future::ready(r))
    }
}

/// An open notification menu and its position.
type StageMenu = (Entity<components::NotifyMenu<ScenarioSession>>, (f32, f32));

/// The root view of one scenario.
pub struct Stage {
    body: Body,
    banner: Option<BannerFn>,
    banner_above_composer: bool,
    /// The conversation pop-out's composition ([`StageOptions::popout_conversation`]).
    popout_conversation: bool,
    /// The workspaces a split window's two panes name.
    split_workspaces: Option<[&'static str; 2]>,
    /// Only a split window's focused pane is drawn.
    split_zoomed: bool,
    /// The left pane of a split window is a drag's drop target.
    split_drop: bool,
    /// The ground of a split window's divider on its way.
    pane_ground: Option<components::pane_ground::PaneGround>,
    switcher: Option<Entity<components::QuickSwitcher>>,
    forward: Option<Entity<components::ForwardDialog>>,
    command_palette: Option<Entity<components::CommandPalette>>,
    menu: Option<StageMenu>,
    /// `menu` is the header's title menu.
    title_menu: bool,
    rail_scroll: components::rail::RailScroll,
    /// The body is a call window (video over the call's controls).
    call_window: bool,
    keep_on_top: bool,
    /// The call window's chat panel is open.
    call_chat: bool,
    /// Screen sharing over the call window: the picker, the pill, the
    /// viewer's controls; the focus handle takes the picker's keys.
    share: Option<(crate::scenario::ShareStage, gpui::FocusHandle)>,
    /// The body is the mini call window.
    call_mini: Option<Entity<components::CallMini>>,
    /// The body is the region selection overlay.
    region: Option<Entity<components::RegionOverlay>>,
    /// The body is these title bars.
    title_bars: Vec<(
        app_core::titlebar::WindowControls,
        Option<Entity<components::CallPill>>,
    )>,
    /// The sidebar's state, restored as the app does at start.
    sidebar: components::sidebar_resize::SidebarWidth,
}

impl Stage {
    pub fn new(
        s: &Scenario,
        mut opts: StageOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let call_window = opts.call_window;
        let keep_on_top = opts.keep_on_top;
        let call_chat = opts.call_chat;
        if let Some(make) = opts.toasts.take() {
            for t in make(cx) {
                components::Toasts::push(cx, t);
            }
        }
        if s.sign_in {
            let screen = cx.new(|cx| {
                SignInScreen::new(
                    Rc::new(ExampleSignIn {
                        long: s.sign_in_long,
                        waiting: s.sign_in_waiting,
                        other_host: s.sign_in_other_host,
                    }),
                    cx,
                )
            });
            if s.sign_in_waiting || s.sign_in_other_host {
                screen.update(cx, |screen, cx| {
                    screen.set_consent(true, cx);
                    screen.choose("window", window, cx);
                });
            } else if s.sign_in_form || s.sign_in_error {
                let option = if s.sign_in_form { "paste" } else { "window" };
                screen.update(cx, |screen, cx| {
                    screen.set_page_insets(0.0, themes::metrics::LAYOUT_SIGN_IN_ASIDE.as_f32());
                    screen.set_consent(true, cx);
                    screen.choose(option, window, cx);
                    if s.sign_in_form {
                        screen.set_field("token", "tok-example-token", cx);
                    }
                });
            }
            return Self {
                split_workspaces: s.split_workspaces,
                split_zoomed: s.split_zoomed,
                split_drop: s.split_drop,
                pane_ground: s.pane_ground,
                rail_scroll: Default::default(),
                body: Body::SignIn(screen),
                call_window,
                keep_on_top,
                call_chat,
                share: None,
                call_mini: None,
                region: None,
                title_bars: Vec::new(),
                sidebar: Default::default(),
                banner: None,
                banner_above_composer: false,
                popout_conversation: false,
                switcher: None,
                forward: None,
                command_palette: None,
                menu: None,
                title_menu: false,
            };
        }
        if let Some(choices) = &s.workspace_picker {
            let adder: Rc<dyn WorkspaceAdder> = Rc::new(ExampleAdder);
            let refresh = choices
                .iter()
                .filter(|c| c.updating)
                .map(|c| c.id.clone())
                .collect();
            let picker = cx.new(|cx| {
                WorkspacePicker::new(
                    WorkspacePickerModel::new(choices.clone()),
                    adder,
                    Vec::new(),
                    refresh,
                    cx,
                )
            });
            return Self {
                split_workspaces: s.split_workspaces,
                split_zoomed: s.split_zoomed,
                split_drop: s.split_drop,
                pane_ground: s.pane_ground,
                rail_scroll: Default::default(),
                body: Body::WorkspacePicker(picker),
                call_window,
                keep_on_top,
                call_chat,
                share: None,
                call_mini: None,
                region: None,
                title_bars: Vec::new(),
                sidebar: Default::default(),
                banner: None,
                banner_above_composer: false,
                popout_conversation: false,
                switcher: None,
                forward: None,
                command_palette: None,
                menu: None,
                title_menu: false,
            };
        }
        let session = cx.new(|_| ScenarioSession::new(s));
        let open = s
            .open
            .clone()
            .expect("a workspace scenario opens a conversation");
        let sidebar = cx.new(|cx| Sidebar::new(session.clone(), cx));
        sidebar.update(cx, |v, cx| {
            if s.sidebar_organise {
                v.set_organising(true, window, cx);
            }
            // Under the workspace name; the section menu under its header.
            if s.sidebar_settings {
                v.open_settings(gpui::point(px(176.0), px(48.0)), window, cx);
            }
            if let Some(id) = s.section_menu {
                v.open_section_menu(id, None, window, cx);
            }
        });
        // The pictures plugins set for their cards, drawn before the timeline
        // measures them.
        for (view, key) in &s.plugin_pictures {
            let _ = components::plugin_images::set(cx, view, key, sketch_picture());
        }
        let timeline = {
            let (ss, o) = (session.clone(), open.clone());
            cx.new(|cx| Timeline::new(ss, o, Clock::H24, cx))
        };
        // The empty channel's suggestions: the stage has no windows behind
        // them, so they are drawn with no-op actions.
        timeline.update(cx, |t, cx| {
            let add: components::ChannelIntroAction = Rc::new(|_, _| {});
            let topic: components::ChannelIntroAction = Rc::new(|_, _| {});
            t.set_channel_intro_actions(
                components::ChannelIntroActions {
                    add_people: Some(add),
                    set_topic: Some(topic),
                },
                cx,
            );
        });
        if let Some(at) = &s.date_menu {
            timeline.update(cx, |t, cx| {
                t.open_date_menu(at.clone(), cx);
            });
        }
        let composer = {
            let (ss, o) = (session.clone(), open.clone());
            cx.new(|cx| Composer::new(ss, o, cx))
        };
        let split = s.split.as_ref().map(|other| {
            let (ss, o) = (session.clone(), other.clone());
            let timeline = cx.new(|cx| Timeline::new(ss, o, Clock::H24, cx));
            let (ss, o) = (session.clone(), other.clone());
            let composer = cx.new(|cx| Composer::new(ss, o, cx));
            (timeline, composer, other.clone())
        });
        if let Some(d) = &s.draft {
            let last = session
                .read(cx)
                .state()
                .windows
                .get(&open)
                .and_then(|w| w.messages().last().map(|m| m.id.clone()));
            if !d.plugin_slash.is_empty() {
                // Before the text, so the slash menu lists them as it opens.
                cx.set_global(components::slash_menu::PluginSlashCommands(
                    d.plugin_slash.clone().into(),
                ));
            }
            composer.update(cx, |c, cx| match (d.editing, last) {
                // The composer edits the message, and the pane marks its row
                // in the timeline (as the chat pane does on EditingChanged).
                (true, Some(id)) => {
                    c.begin_edit(id.clone(), d.text.clone(), cx);
                    timeline.update(cx, |t, cx| t.set_editing(Some(id), cx));
                }
                _ if d.typed => c
                    .input()
                    .clone()
                    .update(cx, |i, cx| i.replace_selection(&d.text, cx)),
                _ if d.markup => c
                    .input()
                    .clone()
                    .update(cx, |i, cx| i.set_composed_markup(&d.text, &d.spans, cx)),
                _ if !d.spans.is_empty() => {
                    let t = domain::ComposedText::new(&d.text, d.spans.clone());
                    c.set_composed(&t, cx);
                }
                _ => c.set_text(d.text.clone(), cx),
            });
            let input = composer.read(cx).input().clone();
            if let Some(r) = d.underline.clone() {
                input.update(cx, |t, cx| {
                    t.select(r, cx);
                    t.toggle_style(components::live_format::StyleKind::Underline, cx);
                    let end = t.text().len();
                    t.select(end..end, cx);
                });
            }
            if let Some(r) = d.select.clone() {
                if d.focus_input {
                    // After the composer has seen the text: a caret moved in the same
                    // cycle as the text counts as part of the edit and hides the link card.
                    let input = input.clone();
                    window.defer(cx, move |_, cx| input.update(cx, |t, cx| t.select(r, cx)));
                } else {
                    input.update(cx, |t, cx| t.select(r, cx));
                }
            }
            if let Some(m) = &d.composing {
                use gpui::EntityInputHandler as _;
                input.update(cx, |t, cx| {
                    t.replace_and_mark_text_in_range(None, m, None, window, cx)
                });
            }
            if d.focus_input {
                let handle = gpui::Focusable::focus_handle(input.read(cx), cx);
                window.focus(&handle, cx);
            }
            if d.link_prompt {
                composer.update(cx, |c, cx| c.begin_link(window, cx));
                if let Some(url) = &d.link_url
                    && let Some(f) = composer.read(cx).link_editor_url()
                {
                    f.update(cx, |i, cx| i.set_text(url, cx));
                }
            }
            if d.emoji_picker {
                composer.update(cx, |c, cx| c.toggle_emoji_picker(window, cx));
                if d.emoji_picker_custom
                    && let Some(p) = composer.read(cx).emoji_picker().cloned()
                {
                    p.update(cx, |p, cx| p.select_tab(components::PickerTab::Custom, cx));
                }
            }
            if let Some(g) = &d.gif_picker {
                // The scripted provider tab(s) answer the trending load at once.
                let fake = components::gif_picker::fake::FakeGifSource::new(g.tabs.clone());
                // A loading frame: the answer arrives an hour later, which the
                // shot never reaches.
                let fake = if g.loading {
                    fake.with_delayed_answer(
                        Ok(g.page.clone()),
                        std::time::Duration::from_secs(3600),
                    )
                } else {
                    fake.with_answer(Ok(g.page.clone()))
                };
                cx.set_global(components::gif_picker::GifSources(Arc::new(fake)));
                composer.update(cx, |c, cx| c.toggle_gif_picker(window, cx));
            }
            if let Some(text) = &d.snippet_paste {
                composer.update(cx, |c, cx| c.offer_snippet(text.clone(), window, cx));
                if d.snippet_languages {
                    composer.update(cx, |c, cx| c.toggle_language_menu(window, cx));
                }
            }
            if let Some(query) = d.code_language_search {
                let input = composer.read(cx).input().clone();
                input.update(cx, |i, cx| i.open_code_language_search(query, window, cx));
            }
            if let Some(stage) = d.clip {
                stage_clip_recorder(&composer, stage, cx);
            }
            if let Some(editor) = d.external_editor {
                stage_external_editor(editor, cx);
                composer.update(cx, |c, cx| c.open_in_editor(cx));
            }
            if let Some((plugin, tree)) = d.plugin_note.clone() {
                let note = components::plugin_slash::PluginNote {
                    view: format!("{plugin}:1"),
                    tree,
                    links: components::plugin_view::LinkGate::default(),
                };
                composer.update(cx, |c, cx| c.show_plugin_note(plugin.into(), note, cx));
            }
            if !d.presend.is_empty() {
                let findings = d.presend.clone();
                composer.update(cx, |c, cx| c.show_presend(findings, cx));
            }
            if let Some(stage) = d.send_later {
                composer.update(cx, |c, cx| {
                    c.open_send_later(cx);
                    if stage == crate::scenario::SendLaterStage::CustomPast {
                        c.choose_send_later(usize::MAX, window, cx);
                        // The last row is "Custom..."; any index past the presets opens it.
                        c.set_custom("2023-11-16", "08:00", cx);
                    }
                });
            }
            if d.select.is_some() || d.composing.is_some() {
                let handle = input.read(cx).focus_handle_for_test();
                window.focus(&handle, cx);
            }
        }
        if let Some(c) = &s.clip {
            stage_clip(&timeline, &session, &open, c, window, cx);
        }
        for key in &s.copied {
            components::copy_feedback::mark_copied(*key, cx);
        }
        if s.images_inline {
            timeline.update(cx, |t, cx| {
                t.set_inline_images(settings::InlineImages::Always, cx)
            });
        }
        for id in &s.expanded_snippets {
            let id = domain::FileId(std::sync::Arc::from(*id));
            timeline.update(cx, |t, cx| t.toggle_snippet(id, cx));
        }
        if let Some(ts) = &s.selected {
            let id = MessageId {
                conversation: open.clone(),
                ts: ts.clone(),
            };
            timeline.update(cx, |t, cx| t.select(Some(id), cx));
        }
        if s.focus_timeline {
            let handle = gpui::Focusable::focus_handle(timeline.read(cx), cx);
            window.focus(&handle, cx);
        }
        if let Some(ts) = &s.hovered {
            let id = MessageId {
                conversation: open.clone(),
                ts: ts.clone(),
            };
            timeline.update(cx, |t, cx| t.hover(id, cx));
        }
        let scheduled = s.scheduled.as_ref().filter(|x| x.view).map(|x| {
            let ss = session.clone();
            let view = cx.new(|cx| components::ScheduledView::new(ss, cx));
            if let Some(id) = x.edit {
                view.update(cx, |v, cx| {
                    v.begin_edit(domain::ScheduleId(std::sync::Arc::from(id)), window, cx);
                    if x.picker {
                        v.toggle_picker(cx);
                    }
                });
            }
            view
        });
        let reminders = s.reminders.as_ref().filter(|x| x.view).map(|x| {
            let ss = session.clone();
            let view = cx.new(|cx| components::RemindersView::new(ss, cx));
            let id = |s: &str| domain::ReminderId(std::sync::Arc::from(s));
            if let Some(r) = x.edit {
                view.update(cx, |v, cx| {
                    v.begin_edit(id(r), window, cx);
                    let text = v.edit_text(cx);
                    v.set_edit(&text, "tomorrow at 09:00", cx);
                    v.set_edit_repeat(domain::ReminderRepeat::Daily, cx);
                });
            }
            if let Some(r) = x.snooze {
                view.update(cx, |v, cx| v.toggle_snooze(id(r), cx));
            }
            view
        });
        let drafts = s.saved_drafts.as_ref().filter(|x| x.view).map(|_| {
            let ss = session.clone();
            cx.new(|cx| components::DraftsView::new(ss, cx))
        });
        let people = s.people.as_ref().map(|st| {
            let ss = session.clone();
            let q = st.query;
            cx.new(|cx| {
                let mut v = components::PeopleDirectory::new(ss, cx);
                v.set_query(q, cx);
                v
            })
        });
        // The open view's sidebar row is selected, as in the app.
        let open_view = if scheduled.is_some() {
            Some(components::SidebarView::Scheduled)
        } else if reminders.is_some() {
            Some(components::SidebarView::Reminders)
        } else if drafts.is_some() {
            Some(components::SidebarView::Drafts)
        } else if people.is_some() {
            Some(components::SidebarView::People)
        } else if s.files_page {
            Some(components::SidebarView::Files)
        } else {
            None
        };
        sidebar.update(cx, |v, cx| v.set_open_view(open_view, cx));
        let files = s.files_tab.then(|| {
            let (ss, c) = (session.clone(), open.clone());
            cx.new(|cx| components::FilesTab::new(ss, components::FilesScope::Conversation(c), cx))
        });
        let files_page = s.files_page.then(|| {
            let ss = session.clone();
            cx.new(|cx| components::FilesPage::new(ss, cx))
        });
        let canvas = s
            .canvas
            .as_ref()
            .filter(|_| s.canvas_tab)
            .map(|c| (session.clone(), c.id.clone()))
            .map(|(ss, id)| cx.new(|cx| components::CanvasView::new(ss, id, None, cx)));
        let (collection, pins, bookmarks) = match &s.collections {
            Some(c) => {
                if let Some(ts) = &c.menu {
                    let id = MessageId {
                        conversation: open.clone(),
                        ts: ts.clone(),
                    };
                    timeline.update(cx, |t, cx| t.open_menu(id, cx));
                }
                let collection = match c.show {
                    crate::scenario::CollectionsShow::Later => {
                        let ss = session.clone();
                        Some(StageCollection::Later(
                            cx.new(|cx| components::SavedView::new(ss, cx)),
                        ))
                    }
                    crate::scenario::CollectionsShow::Threads => {
                        let ss = session.clone();
                        Some(StageCollection::Threads(
                            cx.new(|cx| components::ThreadsView::new(ss, cx)),
                        ))
                    }
                    _ => None,
                };
                let pins = (c.show == crate::scenario::CollectionsShow::Pins).then(|| {
                    let ss = session.clone();
                    let o = open.clone();
                    cx.new(|cx| components::PinsPopover::new(ss, o, cx))
                });
                let bookmarks = c.bookmarks.as_ref().map(|_| {
                    let ss = session.clone();
                    let o = open.clone();
                    let bar = cx.new(|cx| components::BookmarksBar::new(ss, o, cx));
                    if let Some(id) = c.editing_bookmark.clone() {
                        bar.update(cx, |b, cx| {
                            b.start_edit(id, cx);
                        });
                    }
                    bar
                });
                (collection, pins, bookmarks)
            }
            None => (None, None, None),
        };
        // As the app: the main window shows the pill, the call window the bar.
        // The browser app has no call window: its bar is in the conversation.
        let bar_shown = call_window || s.call_in_conversation;
        let call_pill = s.call.clone().filter(|_| !bar_shown).map(|m| {
            cx.new(|cx| {
                let mut pill = components::CallPill::new(m, s.call_me.clone(), cx);
                pill.set_open(s.call_open, cx);
                pill
            })
        });
        let call_bar = s.call.clone().filter(|_| bar_shown).map(|m| {
            cx.new(|cx| {
                let mut bar = components::CallBar::new(m, cx);
                bar.set_role_note(s.call_role.clone(), cx);
                bar.set_webinar(s.call_webinar.clone(), cx);
                // The default keymap's mute binding, as `parla::call_window`
                // reads it from the keymap.
                if call_window {
                    let keys = if cfg!(target_os = "macos") {
                        format!(
                            "{}{}M",
                            components::keycap::COMMAND,
                            components::keycap::SHIFT
                        )
                    } else {
                        "Ctrl+Shift+M".to_string()
                    };
                    bar.set_shortcuts(
                        vec![components::CallShortcut {
                            keys: keys.into(),
                            kind: components::CallShortcutKind::Mute,
                        }],
                        cx,
                    );
                    bar.set_invite(s.call_invite, cx);
                    bar.set_pending(s.call_pending.clone(), cx);
                    // The chat panel is open: Chat shows pressed.
                    if call_chat {
                        bar.set_chat(Some(true), cx);
                    }
                    if let Some(g) = &s.gestures {
                        bar.set_gestures(Some(g.hand_up), cx);
                        bar.set_reactions_open(g.react_open, cx);
                    }
                }
                bar
            })
        });
        let call_title = s.call.as_ref().map(|m| m.title.clone());
        let video = s.video.clone().map(|mut m| {
            m.fill = call_window;
            StageVideo::new(
                m,
                components::call_pending_room(!s.call_pending.is_empty()),
                s.gestures.as_ref(),
                cx,
            )
        });
        let live_call = (!s.live_calls.is_empty() || s.start_live_call).then(|| {
            let ss = session.clone();
            let o = open.clone();
            cx.new(|cx| components::LiveCallBar::new(ss, o, cx))
        });
        let group = s.group.as_ref().map(|g| {
            let ss = session.clone();
            let id: Arc<str> = g.id.into();
            cx.new(|cx| components::GroupPanel::new(ss, id, cx))
        });
        let attendees = s
            .attendees
            .clone()
            .map(|m| cx.new(|cx| components::AttendeePanel::new(m, cx)));
        let profile = s.profile.as_ref().map(|_| {
            let ss = session.clone();
            let view = s
                .profile
                .as_ref()
                .and_then(|p| p.picture_view)
                .unwrap_or_default();
            let menu = s.profile.as_ref().is_some_and(|p| p.picture_menu);
            cx.set_global(view);
            cx.new(|cx| {
                let mut panel = components::ProfilePanel::new(ss, cx);
                if menu {
                    panel.show_picture_menu(cx);
                }
                panel
            })
        });
        let details = s.details.map(|tab| {
            let ss = session.clone();
            let menu = s.details_member_menu.clone();
            cx.new(|cx| {
                let mut p = components::ChannelDetailsPanel::new(ss, cx);
                p.set_tab(tab, cx);
                if let Some(user) = menu {
                    p.show_member_menu(user, cx);
                }
                p
            })
        });
        let plugin_panel = s.plugin_panel.as_ref().map(|p| {
            let panel =
                cx.new(|cx| PluginPanel::new(p.view.into(), p.plugin.into(), p.title.into(), cx));
            panel.update(cx, |panel, cx| {
                use crate::scenario::PanelPhase;
                if let (PanelPhase::Ready, Some(tree)) = (p.phase, &p.tree) {
                    panel.set_tree(tree.clone(), cx);
                }
                match p.phase {
                    PanelPhase::Loading(step) => panel.set_progress(Some(step.into()), cx),
                    PanelPhase::Slow(step) => {
                        panel.set_progress(Some(step.into()), cx);
                        panel.show_slow(cx);
                    }
                    PanelPhase::Failed => panel.show_failed(cx),
                    PanelPhase::Ready => {}
                }
                // What the app gives the plugin's views: its own host only.
                panel.set_link_gate(components::plugin_view::LinkGate::new(|url| {
                    url.starts_with("https://github.com/")
                }));
                panel.set_subtitle(p.subtitle.into(), cx);
                panel.ui().select_tab("tabs", p.tab);
            });
            panel
        });
        let editor: Option<gpui::AnyView> = s.profile.as_ref().filter(|p| p.editor).map(|_| {
            let ss = session.clone();
            cx.new(|cx| components::ProfileEditor::new(ss, cx)).into()
        });
        let dialog = s.profile.as_ref().filter(|p| p.dialog).map(|p| {
            let custom = p.dialog_custom;
            let preset = p.dialog_preset;
            let workspace = session.read(cx).state().name.to_string();
            cx.new(move |cx| {
                let mut d = components::StatusDialog::new(None, cx)
                    .with_workspace(workspace)
                    .with_pause(true);
                if custom {
                    d.choose(components::ExpiryChoice::Custom, cx);
                }
                if let Some(ix) = preset {
                    d.apply_preset(ix, cx);
                }
                d
            })
            .into()
        });
        let app_form: Option<gpui::AnyView> = s.app_form.clone().map(|(form, errors)| {
            cx.new(|cx| {
                components::AppFormDialog::new(form, errors, false, cx)
                    .with_content(session.clone(), None)
            })
            .into()
        });
        let dialog = dialog.or(editor).or(app_form);
        let admin = s.admin.clone().map(|a| admin_dialog(a, cx));
        let aggregate = s.aggregate.as_ref().map(|a| {
            let src = cx.new(|_| crate::source::AggregateFixture {
                data: (**a).clone(),
            });
            let kind = a.kind;
            let view = cx.new(|cx| components::AggregateView::new(kind, src, cx));
            if a.confirm {
                view.update(cx, |v, cx| v.request_mark_all_read(cx));
            }
            view
        });
        let thread = s.thread.as_ref().map(|root| {
            let id = MessageId {
                conversation: open.clone(),
                ts: root.clone(),
            };
            let ss = session.clone();
            let panel = cx.new(|cx| ThreadPanel::new(ss, id, Clock::H24, cx));
            if s.images_inline {
                panel.update(cx, |p, cx| {
                    p.set_inline_images(settings::InlineImages::Always, cx)
                });
            }
            panel
        });
        if opts.popout
            && let Some(panel) = thread.clone()
        {
            panel.update(cx, |p, cx| p.set_popout_chrome(cx));
            return Self {
                split_workspaces: s.split_workspaces,
                split_zoomed: s.split_zoomed,
                split_drop: s.split_drop,
                pane_ground: s.pane_ground,
                rail_scroll: Default::default(),
                body: Body::Popout(panel),
                call_window,
                keep_on_top,
                call_chat,
                share: None,
                call_mini: None,
                region: None,
                title_bars: Vec::new(),
                sidebar: Default::default(),
                banner: opts.banner,
                banner_above_composer: opts.banner_above_composer,
                popout_conversation: false,
                switcher: None,
                forward: None,
                command_palette: None,
                menu: None,
                title_menu: false,
            };
        }
        if s.list.is_some() {
            let ss = session.clone();
            let panel = cx
                .new(|cx| components::ListView::new(ss, domain::FileId(Arc::from("L1")), None, cx));
            return Self {
                split_workspaces: s.split_workspaces,
                split_zoomed: s.split_zoomed,
                split_drop: s.split_drop,
                pane_ground: s.pane_ground,
                rail_scroll: Default::default(),
                body: Body::List(panel),
                call_window,
                keep_on_top,
                call_chat,
                share: None,
                call_mini: None,
                region: None,
                title_bars: Vec::new(),
                sidebar: Default::default(),
                banner: opts.banner,
                banner_above_composer: opts.banner_above_composer,
                popout_conversation: false,
                switcher: None,
                command_palette: None,
                menu: None,
                title_menu: false,
                forward: None,
            };
        }
        let search = s.search.as_ref().map(|st| {
            let ss = session.clone();
            let panel = cx.new(|cx| SearchPanel::new(ss, cx));
            panel.update(cx, |p, cx| {
                p.set_query(st.query.clone(), cx);
                p.set_sort(st.sort, cx);
                if st.sort_open {
                    p.toggle_sort_menu(cx);
                }
                if let Some(prefix) = st.filter_menu {
                    p.toggle_filter_menu(prefix, window, cx);
                }
            });
            panel
        });
        if opts.picker {
            let last = session
                .read(cx)
                .state()
                .windows
                .get(&open)
                .and_then(|w| w.messages().last().map(|m| m.id.clone()))
                .expect("picker scenario has a message");
            timeline.update(cx, |t, cx| {
                t.open_picker(last, window, cx);
                // A short result list, all of it drawable by the bundled emoji font.
                if let Some(p) = t.picker() {
                    p.update(cx, |p, cx| p.set_query("kissing".into(), cx));
                }
            });
        }
        if s.chrome.is_some()
            || s.people.is_some()
            || s.group.is_some()
            || s.custom_emoji_capability
            || s.images_inline
            || s.draft.as_ref().is_some_and(|d| d.gif_picker.is_some())
            || s.profile
                .as_ref()
                .is_some_and(|p| p.profile.image.is_some())
        {
            let dir = std::env::temp_dir().join(format!("parla-ui-testing-{}", std::process::id()));
            cx.set_global(ImageCache::new(Arc::new(IconFetcher), dir, 8 << 20));
        }
        let switcher = opts.switcher.map(|(items, query)| {
            cx.new(|cx| {
                let mut p = components::QuickSwitcher::new(
                    components::SwitchDelegate::new(items, Vec::new()),
                    cx,
                );
                p.set_query(query, cx);
                p
            })
        });
        let forward = opts.forward.map(|(items, quote, query, chosen)| {
            cx.new(|cx| {
                let mut d = components::ForwardDialog::new(items, Some(quote), cx);
                d.set_query(&query, cx);
                if let Some(ix) = chosen {
                    d.choose(ix, cx);
                }
                d
            })
        });
        let command_palette = opts.command_palette.map(|(items, query)| {
            cx.new(|cx| {
                let mut p =
                    components::CommandPalette::new(components::CommandDelegate::new(items), cx);
                p.set_query(query, cx);
                p
            })
        });
        let menu = opts.menu.map(|(kind, at)| {
            let ss = session.clone();
            let extra = vec![components::MenuExtra {
                danger: false,
                divider_before: false,
                submenu: Vec::new(),
                icon: None,
                after: false,
                shortcut: None,
                label: "Remove workspace".into(),
                action: Rc::new(|_, _| {}),
            }];
            // The remove entry belongs to the rail's workspace menu only.
            let extra = match &kind {
                components::MenuKind::Workspace => extra,
                components::MenuKind::Row(c) if opts.title_menu => {
                    title_menu_extras(ss.read(cx), c)
                }
                // The sidebar row menu, as the app builds it (English labels:
                // the app's own strings live in its catalog).
                components::MenuKind::Row(c) => {
                    let starred = ss.read(cx).state().starred.contains(c);
                    let noop = || -> components::ExtraActionFn { Rc::new(|_, _| {}) };
                    vec![
                        components::MenuExtra::new("View channel details", noop())
                            .icon(components::IconName::Info),
                        components::MenuExtra::new(
                            if starred {
                                "Unstar channel"
                            } else {
                                "Star channel"
                            },
                            noop(),
                        )
                        .icon(components::IconName::Star),
                        components::MenuExtra::new("Mark all as read", noop())
                            .icon(components::IconName::Check)
                            .after_notifications(),
                        components::MenuExtra::new("Copy link", noop())
                            .icon(components::IconName::Copy)
                            .after_notifications(),
                        components::MenuExtra::new("Open in new window", noop())
                            .icon(components::IconName::External)
                            .shortcut(Some("cmd-shift-o".into()))
                            .after_notifications(),
                    ]
                }
                // The header bell's menu: the app adds the settings link.
                components::MenuKind::Conversation(_) => vec![
                    components::MenuExtra::new("All notification settings…", Rc::new(|_, _| {}))
                        .icon(components::IconName::Sliders),
                ],
                _ => Vec::new(),
            };
            // A direct message's title menu has no Notifications row.
            let direct = opts.title_menu
                && match &kind {
                    components::MenuKind::Row(c) => ss
                        .read(cx)
                        .state()
                        .conversations
                        .get(c)
                        .is_some_and(|c| c.kind == domain::ConversationKind::Direct),
                    _ => false,
                };
            let mut extra = extra;
            let move_ix = opts.menu_move.then(|| {
                let noop = || -> components::ExtraActionFn { Rc::new(|_, _| {}) };
                extra.push(
                    components::MenuExtra::new("Move to", noop())
                        .icon(components::IconName::Layers)
                        .after_notifications()
                        .divider_before()
                        .with_submenu(
                            ["Projects", "Focus", "Channels"]
                                .map(|n| components::MenuExtra::new(n, noop()))
                                .into(),
                        ),
                );
                extra.len() - 1
            });
            let m = cx.new(|cx| components::NotifyMenu::new(ss, kind, extra, window, cx));
            if let Some(ix) = move_ix {
                m.update(cx, |m, cx| m.open_submenu(ix, cx));
            }
            if opts.menu_levels {
                m.update(cx, |m, cx| m.show_levels(true, cx));
            }
            if opts.menu_sound {
                m.update(cx, |m, cx| m.toggle_sound_choices(cx));
            }
            if direct {
                m.update(cx, |m, cx| m.hide_levels(cx));
            }
            (m, at)
        });
        let call_mini = opts
            .call_mini
            .then(|| s.call.clone())
            .flatten()
            .map(|m| cx.new(|_| components::CallMini::new(m, None)));
        let region = opts.region_overlay.then(|| {
            cx.new(|cx| {
                components::RegionOverlay::new(
                    (REGION_STAGE.0 as u32, REGION_STAGE.1 as u32),
                    s.region,
                    cx,
                )
            })
        });
        let mut title_bars = Vec::new();
        if opts.title_bars.is_some() {
            for controls in [app_core::titlebar::WindowControls::MAC, RIGHT_CONTROLS] {
                title_bars.push((controls, None));
                for connecting in [false, true] {
                    let pill = s.call.clone().map(|mut m| {
                        if connecting {
                            m.phase = components::CallBarPhase::Loading;
                            m.started = None;
                            m.people.clear();
                        }
                        let me = s.call_me.clone().filter(|_| !connecting);
                        cx.new(|cx| components::CallPill::new(m, me, cx))
                    });
                    title_bars.push((controls, pill));
                }
            }
        }
        let share = s
            .share
            .clone()
            .filter(|_| call_window)
            .map(|sh| (sh, cx.focus_handle()));
        Self {
            rail_scroll: Default::default(),
            call_window,
            keep_on_top,
            call_chat,
            share,
            call_mini,
            region,
            title_bars,
            sidebar: components::sidebar_resize::SidebarWidth::restore(
                opts.sidebar_width
                    .unwrap_or(f32::from(themes::metrics::layout_sidebar())),
                opts.sidebar_collapsed,
            ),
            switcher,
            forward,
            command_palette,
            menu,
            title_menu: opts.title_menu,
            body: Body::Workspace {
                sidebar,
                timeline,
                composer,
                thread,
                split,
                scheduled,
                reminders,
                drafts,
                people,
                files,
                canvas,
                files_page,
                collection,
                pins,
                bookmarks,
                live_call,
                call_bar,
                call_pill,
                call_title,
                video,
                profile,
                group,
                attendees,
                details,
                plugin_panel,
                dialog,
                admin,
                search,
                aggregate,
                chrome: s.chrome.clone().map(Box::new),
                session: session.clone(),
                open,
            },
            banner: opts.banner,
            banner_above_composer: opts.banner_above_composer,
            popout_conversation: opts.popout_conversation,
            split_workspaces: s.split_workspaces,
            split_zoomed: s.split_zoomed,
            split_drop: s.split_drop,
            pane_ground: s.pane_ground,
        }
    }
}

impl Render for Stage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = theme.colors();
        if !self.title_bars.is_empty() {
            let width = window.viewport_size().width;
            let bars = self.title_bars.clone();
            return div()
                .flex()
                .flex_col()
                .size_full()
                .bg(colors.background)
                .children(bars.into_iter().map(|(controls, pill)| {
                    app_core::titlebar::bar(bar_actions(cx), pill, controls, width, cx)
                }));
        }
        let root = div()
            .flex()
            .size_full()
            .bg(colors.background)
            .text_color(colors.text);
        let page = match &self.body {
            Body::SignIn(screen) => root.child(div().size_full().child(screen.clone())),
            Body::WorkspacePicker(picker) => root.child(div().size_full().child(picker.clone())),
            Body::List(view) => root.child(div().size_full().child(view.clone())),
            Body::Popout(panel) => {
                let header = self.banner.as_ref().map(|b| b(window, cx));
                root.flex_col()
                    .children(header)
                    .child(div().flex_1().min_h_0().child(panel.clone()))
            }
            Body::Workspace {
                sidebar,
                timeline,
                composer,
                thread,
                split,
                scheduled,
                reminders,
                drafts,
                people,
                files,
                canvas,
                files_page,
                collection,
                pins,
                bookmarks,
                live_call,
                call_bar,
                call_pill,
                call_title,
                video,
                profile,
                group,
                attendees,
                details,
                plugin_panel,
                dialog,
                admin,
                search,
                aggregate,
                chrome,
                session,
                open,
            } => {
                if let Some(mini) = &self.call_mini {
                    return root.child(mini.clone());
                }
                if let Some(region) = &self.region {
                    return root.child(region.clone());
                }
                if self.call_window {
                    let bar = call_bar
                        .clone()
                        .expect("a call window scenario has the call's bar");
                    let viewer = self.share.as_ref().filter(|(sh, _)| sh.viewer).map(|_| {
                        components::ScreenViewer {
                            fit: components::ScreenFit::Fit,
                            full_screen: Some(false),
                            on: Rc::new(|_, _, _| {}),
                        }
                    });
                    let stage = video
                        .as_ref()
                        .filter(|v| {
                            !v.content.tiles.is_empty()
                                || v.content.focus.is_some()
                                || v.content.screen.is_some()
                        })
                        .map(|v| v.render_with(viewer, window, cx));
                    // Screen sharing over the stage, as `parla::call_window`
                    // draws it: the pill at the top, the picker over all.
                    let pill = self
                        .share
                        .as_ref()
                        .and_then(|(sh, _)| sh.sharing.map(|name| (name, sh.region)))
                        .map(|(name, region)| {
                            div()
                                .absolute()
                                .top(themes::metrics::SPACE_5)
                                .left_0()
                                .right_0()
                                .flex()
                                .justify_center()
                                .px(themes::metrics::SPACE_5)
                                .child(if region {
                                    components::share_pill_region(name, |_, _| {}, |_, _| {}, cx)
                                } else {
                                    components::share_pill(name, |_, _| {}, cx)
                                })
                        });
                    let picker = self.share.as_ref().and_then(|(sh, focus)| {
                        sh.picker
                            .as_ref()
                            .map(|p| components::share_picker(p, focus, |_, _, _| {}, cx))
                    });
                    // The window's top strip with the call's title, as
                    // `parla::call_window` draws it on macOS.
                    let title = components::call_title(bar.read(cx).model(), cx);
                    let people = bar.read(cx).model().participants;
                    return root
                        .flex_col()
                        .child(components::call_title_strip(
                            title.into(),
                            Some(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(themes::metrics::SPACE_4)
                                    .children(
                                        components::call_window_wide(window)
                                            .then(|| components::call_window_people(people, cx))
                                            .flatten(),
                                    )
                                    .child(components::call_window_tools(
                                        self.keep_on_top,
                                        |_, _| {},
                                        |_, _| {},
                                        cx,
                                    ))
                                    .into_any_element(),
                            ),
                            cx,
                        ))
                        .child(
                            div()
                                .relative()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_h_0()
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .flex_1()
                                        .min_h_0()
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .flex_1()
                                                .min_w_0()
                                                .min_h_0()
                                                .children(stage),
                                        )
                                        .children(thread.as_ref().filter(|_| self.call_chat).map(
                                            |t| {
                                                div()
                                                    .flex_none()
                                                    .w(themes::metrics::layout_detail_panel())
                                                    .h_full()
                                                    .bg(colors.panel_background)
                                                    .border_l(
                                                        themes::metrics::border_width_hairline(),
                                                    )
                                                    .border_color(colors.border)
                                                    .child(t.clone())
                                            },
                                        )),
                                )
                                .child(bar)
                                .children(pill)
                                .children(picker),
                        );
                }
                let tokens = parla_tokens(&theme);
                let banner = self.banner.as_ref().map(|b| b(window, cx));
                let (banner, above_composer) = if self.banner_above_composer {
                    (
                        None,
                        banner.map(|b| {
                            div()
                                .px(themes::metrics::SPACE_7)
                                .pt(themes::metrics::SPACE_4)
                                .child(b)
                                .into_any_element()
                        }),
                    )
                } else {
                    (banner, None)
                };
                let labels = components::sidebar_handle::SidebarLabels::new(cx);
                let rail = chrome.as_ref().map(|c| {
                    let items = c.rail.clone().unwrap_or_else(|| {
                        std::sync::Arc::from([components::rail::RailItem::Workspace(
                            components::rail::RailWorkspace {
                                key: settings::WorkspaceKey::new("fake", "w1"),
                                name: "Example Workspace".into(),
                                icon: c.icon.clone(),
                                initials: "EW".into(),
                                mentions: 0,
                                unread: false,
                                active: true,
                                expired: false,
                                lean: false,
                                paused: false,
                                accent: None,
                                elsewhere: false,
                                pinned: false,
                            },
                        )])
                    });
                    let actions = components::rail::RailActions {
                        scroll: self.rail_scroll.clone(),
                        a11y: window.is_a11y_active(),
                        activate: std::rc::Rc::new(|_, _, _| {}),
                        context: std::rc::Rc::new(|_, _, _, _| {}),
                        add: std::rc::Rc::new(|_, _| {}),
                        aggregate: std::rc::Rc::new(|_, _, _| {}),
                        aggregate_open: None,
                        settings: c
                            .me
                            .then(|| -> components::rail::AddFn { std::rc::Rc::new(|_, _| {}) }),
                        me: c
                            .me
                            .then(|| {
                                let st = session.read(cx).state();
                                let me = st.self_user.as_ref()?;
                                let name = st
                                    .members
                                    .get(me)
                                    .and_then(components::sidebar::best_name)?;
                                Some(components::rail::RailSelf::new(
                                    name.to_string().into(),
                                    st.presence.get(me).copied(),
                                    std::rc::Rc::new(|_, _| {}),
                                ))
                            })
                            .flatten(),
                        live_call: call_title
                            .clone()
                            .map(|title| components::rail::RailLiveCall {
                                place: format!("#{title}").into(),
                                open: std::rc::Rc::new(|_, _| {}),
                            }),
                    };
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .w(themes::metrics::layout_rail())
                        .h_full()
                        .pt(themes::metrics::SPACE_5)
                        .pb(themes::metrics::SPACE_6)
                        .gap(themes::metrics::SPACE_5)
                        .bg(tokens.sidebar_rail)
                        .border_r(themes::metrics::border_width_hairline())
                        .border_color(tokens.sidebar_border)
                        .children(components::rail::render_rail(&items, &actions, cx))
                        .child(components::sidebar_handle::sidebar_toggle(
                            !self.sidebar.collapsed(),
                            &labels,
                            cx,
                            |_, _| {},
                        ))
                });
                let rail_shown = rail.is_some();
                // Only the rail is reserved here (not the open panels), so the
                // baselines keep the sidebar width they were taken at.
                let sidebar_w = self.sidebar.shown(
                    window.viewport_size().width,
                    if rail_shown {
                        themes::metrics::layout_rail()
                    } else {
                        themes::metrics::SPACE_0
                    },
                );
                if self.rail_scroll.pending() {
                    let me = cx.entity();
                    window.on_next_frame(move |_, cx| me.update(cx, |_, cx| cx.notify()));
                }
                let popout_conversation = self.popout_conversation;
                let show_details = details.is_some();
                let header_height = session.read(cx).state().conversations.get(open).map_or(
                    components::header::TOTAL_HEIGHT,
                    components::header::total_height,
                );
                // The app tells the pill its header row's width too.
                let pane_w =
                    window.viewport_size().width - themes::metrics::layout_rail() - sidebar_w;
                if components::CALL_PILL_PLACE == components::CallPillPlace::Header
                    && let Some(pill) = &call_pill
                {
                    pill.update(cx, |p, cx| p.set_row(pane_w, cx));
                }
                let header = chrome.as_ref().and_then(|_| {
                    let s = session.read(cx);
                    let c = s.state().conversations.get(open)?;
                    let direct = c.kind == domain::ConversationKind::Direct;
                    let full = s.full_header;
                    // As in the app: no Join for the call this user is in.
                    let in_call = full && components::live_call_action(s, open, cx).is_none();
                    let row_w = full.then_some(pane_w);
                    Some(components::conversation_header(
                        s,
                        s.state(),
                        c,
                        &theme,
                        &HeaderActions {
                            pins: (full || components::CollectionsSource::pins(s, open).is_some())
                                .then(|| -> components::PinsFn { std::rc::Rc::new(|_, _, _| {}) }),
                            notify_menu: (full || s.state().local_notify_prefs.contains_key(open))
                                .then(|| -> components::NotifyMenuFn {
                                    std::rc::Rc::new(|_, _, _, _| {})
                                }),
                            star: full.then(noop_toggle),
                            members: full.then(noop_toggle),
                            details: (full || show_details).then(noop_toggle),
                            details_open: show_details,
                            // As in the app: the LiveCall button wherever one
                            // can be started (the bar above the timeline only
                            // shows a live live_call).
                            live_call: (!in_call
                                && (show_details
                                    || direct
                                    || components::LiveCallSource::can_start_live_call(s)))
                            .then(noop_toggle),
                            user: direct.then(|| -> components::rich_text::OpenUser {
                                std::rc::Rc::new(|_, _, _| {})
                            }),
                            more_menu: (full || show_details).then(
                                || -> components::NotifyMenuFn {
                                    std::rc::Rc::new(|_, _, _, _| {})
                                },
                            ),
                            // The app always offers the title menu.
                            title_menu: (!popout_conversation).then(
                                || -> components::NotifyMenuFn {
                                    std::rc::Rc::new(|_, _, _, _| {})
                                },
                            ),
                            title_menu_open: self.title_menu && self.menu.is_some(),
                            canvas: canvas.is_some(),
                            tab: if files.is_some() {
                                components::ConversationTab::Files
                            } else if canvas.is_some() {
                                components::ConversationTab::Canvas
                            } else {
                                components::ConversationTab::Messages
                            },
                            switch_tab: (files.is_some() || canvas.is_some())
                                .then(|| -> components::TabFn { std::rc::Rc::new(|_, _, _| {}) }),
                            // The app draws the bookmarks in the header's tab
                            // row; the stage keeps the same composition.
                            bookmarks: bookmarks.as_ref().map(|bar| {
                                let bar = bar.clone();
                                let draw: Rc<dyn Fn() -> AnyElement> =
                                    Rc::new(move || bar.clone().into_any_element());
                                draw
                            }),
                            titlebar: popout_conversation.then(|| components::HeaderTitlebar {
                                inset: themes::metrics::LAYOUT_TITLEBAR_LIGHTS,
                                drag: std::rc::Rc::new(|_, _, _| {}),
                            }),
                            width: row_w,
                            in_call: call_pill.is_some(),
                            call: call_pill.clone().filter(|_| {
                                components::CALL_PILL_PLACE == components::CallPillPlace::Header
                            }),
                            ..Default::default()
                        },
                        cx,
                    ))
                });
                // Drafts, People, Reminders and Scheduled fill the centre column in
                // place of the conversation, like Later and Threads. A profile or
                // thread opened next to them keeps its right panel.
                let full: Option<gpui::AnyView> = scheduled
                    .as_ref()
                    .map(|v| gpui::AnyView::from(v.clone()))
                    .or_else(|| drafts.as_ref().map(|v| gpui::AnyView::from(v.clone())))
                    .or_else(|| people.as_ref().map(|v| gpui::AnyView::from(v.clone())))
                    .or_else(|| files_page.as_ref().map(|v| gpui::AnyView::from(v.clone())))
                    .or_else(|| reminders.as_ref().map(|v| gpui::AnyView::from(v.clone())));
                // A host that shows the first-run tour measures the parts it points at.
                let targets = cx.try_global::<components::tour::TourTargets>().cloned();
                let track = |part, el: AnyElement| match &targets {
                    Some(t) => t.track(part, el).into_any_element(),
                    None => el,
                };
                // As the app: toasts dock above a composer, else they sit at
                // the bottom right of the centre column.
                let docked = full.is_none()
                    && aggregate.is_none()
                    && collection.is_none()
                    && files.is_none()
                    && canvas.is_none();
                let dock = docked.then(|| components::Toasts::dock(window, cx).into_any_element());
                let corner = (!docked).then(|| components::Toasts::overlay(window, cx));
                let mut root = root
                    .children(
                        rail.filter(|_| !popout_conversation)
                            .map(|r| track(components::tour::TourPart::Rail, r.into_any_element())),
                    )
                    .children(
                        (!popout_conversation && sidebar_w > themes::metrics::SPACE_0).then(|| {
                            track(
                                components::tour::TourPart::Sidebar,
                                div()
                                    .w(sidebar_w)
                                    .h_full()
                                    .bg(tokens.sidebar_background)
                                    .text_color(tokens.sidebar_text)
                                    .border_r(themes::metrics::border_width_hairline())
                                    .border_color(tokens.sidebar_border)
                                    .child(div().size_full().child(sidebar.clone()))
                                    .into_any_element(),
                            )
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .bg(colors.editor_background)
                            .children(banner)
                            .relative()
                            .children(match (full, aggregate, collection) {
                                (Some(v), _, _) => {
                                    vec![div().flex_1().min_h_0().child(v).into_any_element()]
                                }
                                (None, Some(v), _) => {
                                    vec![div().flex_1().child(v.clone()).into_any_element()]
                                }
                                (None, None, Some(c)) => vec![
                                    div()
                                        .flex_1()
                                        .min_h_0()
                                        .child(match c {
                                            StageCollection::Later(v) => {
                                                v.clone().into_any_element()
                                            }
                                            StageCollection::Threads(v) => {
                                                v.clone().into_any_element()
                                            }
                                        })
                                        .into_any_element(),
                                ],
                                (None, None, None) if split.is_some() => split
                                    .iter()
                                    .map(|(timeline2, composer2, second)| {
                                        let cell = |id: &ConversationId,
                                                    timeline: &Entity<Timeline<ScenarioSession>>,
                                                    composer: &Entity<Composer<ScenarioSession>>,
                                                    focused: bool| {
                                            let actions = HeaderActions {
                                                workspace: self
                                                    .split_workspaces
                                                    .map(|w| w[usize::from(focused)].into()),
                                                ..Default::default()
                                            };
                                            let s = session.read(cx);
                                            let header = s.state().conversations.get(id).map(|c| {
                                                components::conversation_header(
                                                    s,
                                                    s.state(),
                                                    c,
                                                    &theme,
                                                    &actions,
                                                    cx,
                                                )
                                                .into_any_element()
                                            });
                                            div()
                                                .relative()
                                                .flex()
                                                .flex_col()
                                                .flex_1()
                                                .min_w_0()
                                                .h_full()
                                                .overflow_hidden()
                                                .border(themes::metrics::border_width_hairline())
                                                .border_color(if focused {
                                                    colors.border_focused
                                                } else {
                                                    gpui::transparent_black()
                                                })
                                                .children(header)
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_h_0()
                                                        .child(timeline.clone()),
                                                )
                                                .child(composer.clone())
                                                .children(focused.then(|| {
                                                    div()
                                                        .absolute()
                                                        .top_0()
                                                        .left_0()
                                                        .w(themes::metrics::LAYOUT_SELECTION_RING)
                                                        .h(themes::metrics::SPACE_9)
                                                        .bg(colors.border_focused)
                                                }))
                                        };
                                        div()
                                            .relative()
                                            .flex()
                                            .flex_1()
                                            .min_h_0()
                                            .children((!self.split_zoomed).then(|| {
                                                cell(open, timeline, composer, false).children(
                                                    self.split_drop.then(|| {
                                                        components::header::pane_drop_ring(
                                                            colors.border_focused,
                                                        )
                                                    }),
                                                )
                                            }))
                                            .children((!self.split_zoomed).then(|| {
                                                div()
                                                    .flex_none()
                                                    .w(px(1.0))
                                                    .h_full()
                                                    .bg(colors.border)
                                            }))
                                            .child(match thread {
                                                Some(t) => div()
                                                    .flex()
                                                    .flex_col()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .h_full()
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_h_0()
                                                            .border(themes::metrics::border_width_hairline())
                                                            .border_color(gpui::transparent_black())
                                                            .bg(colors.panel_background)
                                                            .child(t.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_none()
                                                            .h(px(1.0))
                                                            .w_full()
                                                            .bg(colors.border),
                                                    )
                                                    .child(div().flex().flex_1().min_h_0().child(
                                                        cell(second, timeline2, composer2, true),
                                                    ))
                                                    .into_any_element(),
                                                None => cell(second, timeline2, composer2, true)
                                                    .into_any_element(),
                                            })
                                            .children(self.pane_ground.map(|g| g.draw(0, cx)))
                                            .into_any_element()
                                    })
                                    .collect(),
                                (None, None, None) => header
                                    .into_iter()
                                    // As the browser app's shell places it.
                                    .chain(call_bar.clone().map(|b| {
                                        div()
                                            .flex_none()
                                            .px(themes::metrics::SPACE_5)
                                            .py(themes::metrics::SPACE_3)
                                            .child(b)
                                            .into_any_element()
                                    }))
                                    .chain(live_call.clone().map(|b| b.into_any_element()))
                                    .chain(
                                        match files.clone().map(|f| f.into_any_element()).or_else(
                                            || canvas.clone().map(|c| c.into_any_element()),
                                        ) {
                                            Some(f) => vec![
                                                div()
                                                    .flex_1()
                                                    .min_h_0()
                                                    .child(f)
                                                    .into_any_element(),
                                            ],
                                            None => vec![
                                                div()
                                                    .flex_1()
                                                    .child(timeline.clone())
                                                    .into_any_element(),
                                            ]
                                            .into_iter()
                                            .chain(dock)
                                            .chain(above_composer)
                                            .chain([composer.clone().into_any_element()])
                                            .collect::<Vec<_>>(),
                                        },
                                    )
                                    .chain(pins.clone().map(|p| {
                                        div()
                                            .absolute()
                                            .top(header_height + themes::metrics::SPACE_2)
                                            .right(px(12.0))
                                            .child(p)
                                            .into_any_element()
                                    }))
                                    .collect(),
                            })
                            // Last, so it paints over the content.
                            .children(corner),
                    );
                // The app's resize handle on the sidebar edge: invisible at
                // rest, the action does nothing here.
                if rail_shown && !popout_conversation {
                    root = root
                        .relative()
                        .child(components::sidebar_handle::sidebar_handle(
                            &components::sidebar_handle::SidebarHandle {
                                width: sidebar_w,
                                collapsed: self.sidebar.collapsed(),
                                dragging: false,
                            },
                            &labels,
                            components::sidebar_handle::handle_left(
                                themes::metrics::layout_rail() + sidebar_w,
                            ),
                            cx,
                            |_, _, _| {},
                        ));
                }
                if let Some(v) = profile {
                    root = root.child(
                        div()
                            .w(themes::metrics::layout_detail_panel())
                            .h_full()
                            .bg(colors.panel_background)
                            .border_l(themes::metrics::border_width_hairline())
                            .border_color(colors.border)
                            .child(div().size_full().child(v.clone())),
                    );
                }
                if let Some(v) = attendees {
                    root = root.child(
                        div()
                            .w(themes::metrics::layout_detail_panel())
                            .h_full()
                            .bg(colors.panel_background)
                            .border_l(themes::metrics::border_width_hairline())
                            .border_color(colors.border)
                            .child(div().size_full().child(v.clone())),
                    );
                }
                if let Some(v) = group {
                    root = root.child(
                        div()
                            .w(themes::metrics::layout_detail_panel())
                            .h_full()
                            .bg(colors.panel_background)
                            .border_l(themes::metrics::border_width_hairline())
                            .border_color(colors.border)
                            .child(div().size_full().child(v.clone())),
                    );
                }
                if let Some(v) = details {
                    root = root.child(
                        div()
                            .w(themes::metrics::layout_detail_panel())
                            .h_full()
                            .bg(colors.panel_background)
                            .border_l(themes::metrics::border_width_hairline())
                            .border_color(colors.border)
                            .child(div().size_full().child(v.clone())),
                    );
                }
                if let Some(v) = plugin_panel {
                    root = root.child(
                        div()
                            .w(themes::metrics::LAYOUT_PEOPLE_PANEL)
                            .h_full()
                            .bg(colors.panel_background)
                            .border_l(themes::metrics::border_width_hairline())
                            .border_color(colors.border)
                            .child(div().size_full().child(v.clone())),
                    );
                }
                if let Some(d) = dialog {
                    root = root.relative().child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .justify_center()
                            .items_start()
                            .pt(themes::metrics::LAYOUT_DIALOG_TOP)
                            .bg(themes::parla_tokens(cx.theme()).bg_overlay)
                            .child(
                                div()
                                    .w(themes::metrics::LAYOUT_DIALOG_STATUS)
                                    .child(d.clone()),
                            ),
                    );
                }
                if let Some((v, w)) = admin {
                    root = root.relative().child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .justify_center()
                            .items_start()
                            .pt(themes::metrics::LAYOUT_DIALOG_TOP)
                            .pb(themes::metrics::SPACE_6)
                            .bg(themes::parla_tokens(cx.theme()).bg_overlay)
                            .child(div().w(*w).max_h_full().flex().flex_col().child(v.clone())),
                    );
                }
                if let Some(t) = search {
                    // The panel sizes itself: the hits, and the hit in
                    // context beside them when the window has room (the
                    // search stage has no rail).
                    let avail = window.viewport_size().width - sidebar_w;
                    t.update(cx, |p, _| {
                        p.set_context_width(components::search_context_width(avail))
                    });
                    root = root.child(
                        div()
                            .flex_none()
                            .h_full()
                            .bg(colors.panel_background)
                            .border_l(themes::metrics::border_width_hairline())
                            .border_color(colors.border)
                            .child(div().size_full().child(t.clone())),
                    );
                }
                // Split, the thread is a pane of its own, drawn there.
                if let Some(t) = thread.as_ref().filter(|_| split.is_none()) {
                    root = root.child(
                        div()
                            .w(themes::metrics::layout_detail_panel())
                            .h_full()
                            .bg(colors.panel_background)
                            .border_l(themes::metrics::border_width_hairline())
                            .border_color(colors.border)
                            .child(div().size_full().child(t.clone())),
                    );
                }
                if let Some(p) = &self.switcher {
                    root = root.relative().child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .justify_center()
                            .items_start()
                            .px(themes::metrics::SPACE_6)
                            .pt(themes::metrics::LAYOUT_SWITCHER_TOP)
                            .bg(themes::parla_tokens(cx.theme()).bg_overlay)
                            .child(
                                div()
                                    .w_full()
                                    .max_w(themes::metrics::LAYOUT_SWITCHER_WIDTH)
                                    .child(p.clone()),
                            ),
                    );
                }
                if let Some(p) = &self.forward {
                    root = root.relative().child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .justify_center()
                            .items_start()
                            .px(themes::metrics::SPACE_6)
                            .pt(themes::metrics::LAYOUT_DIALOG_TOP)
                            .bg(themes::parla_tokens(cx.theme()).bg_overlay)
                            .child(
                                div()
                                    .w_full()
                                    .max_w(themes::metrics::LAYOUT_DIALOG_MD)
                                    .child(p.clone()),
                            ),
                    );
                }
                if let Some(p) = &self.command_palette {
                    root = root.relative().child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .justify_center()
                            .items_start()
                            .px(themes::metrics::SPACE_6)
                            .pt(themes::metrics::LAYOUT_SWITCHER_TOP)
                            .child(
                                div()
                                    .w_full()
                                    .max_w(themes::metrics::LAYOUT_SWITCHER_WIDTH)
                                    .child(p.clone()),
                            ),
                    );
                }
                if let Some((m, (x, y))) = &self.menu {
                    root = root
                        .relative()
                        .child(div().absolute().left(px(*x)).top(px(*y)).child(m.clone()));
                }
                root
            }
        };
        // As the app on macOS: the title bar across the top holds the pill.
        // Only call scenarios draw it, so the other baselines stay as they are.
        let pill = match &self.body {
            Body::Workspace { call_pill, .. } => call_pill.clone(),
            _ => None,
        }
        .filter(|_| components::CALL_PILL_PLACE == components::CallPillPlace::Titlebar);
        match pill {
            None => page,
            Some(pill) => div()
                .flex()
                .flex_col()
                .size_full()
                .child(app_core::titlebar::bar(
                    bar_actions(cx),
                    Some(pill),
                    app_core::titlebar::WindowControls::MAC,
                    window.viewport_size().width,
                    cx,
                ))
                .child(div().flex_1().min_h_0().child(page)),
        }
    }
}

/// The title bar's buttons, doing nothing.
fn bar_actions(cx: &App) -> app_core::titlebar::BarActions {
    let noop = || Rc::new(|_: &gpui::ClickEvent, _: &mut Window, _: &mut App| {});
    app_core::titlebar::BarActions {
        back: noop(),
        forward: noop(),
        search: noop(),
        pause: noop(),
        help: noop(),
        can_back: true,
        can_forward: false,
        paused: false,
        search_label: "Search Example Workspace".into(),
        back_label: "Back".into(),
        forward_label: "Forward".into(),
        pause_label: "Pause notifications".into(),
        help_label: "Help".into(),
        search_key: app_core::titlebar::search_key(cx),
    }
}

/// Renders `s` in `h` and captures the window.
pub fn capture(h: &mut UiHarness, s: Scenario, opts: StageOptions) -> Result<RgbaImage> {
    Ok(capture_frames(h, s, opts, 1)?.remove(0))
}

/// Captures `frames` successive frames of the stage; the stage is notified
/// between them, so a view that retains its last frame has to prove it still
/// matches (the retention oracle compares these with retention off).
pub fn capture_frames(
    h: &mut UiHarness,
    s: Scenario,
    opts: StageOptions,
    frames: usize,
) -> Result<Vec<RgbaImage>> {
    // The details scenarios keep the sidebar beside the 400 px panel, so they
    // use a wider stage than the 960 px default.
    // The mini call window at its own size; the call window with Keep on top
    // at its minimum size, so the baselines stay small.
    let call_size = if let Some(width) = opts.title_bars {
        // Two sets of three bars.
        Some((width, themes::metrics::layout_titlebar() * 6.0))
    } else if opts.region_overlay {
        Some((gpui::px(REGION_STAGE.0), gpui::px(REGION_STAGE.1)))
    } else if opts.call_mini {
        Some((
            themes::metrics::LAYOUT_CALL_MINI_WIDTH,
            themes::metrics::LAYOUT_CALL_MINI_HEIGHT,
        ))
    } else if opts.call_tall {
        Some((
            themes::metrics::LAYOUT_CALL_WINDOW_MIN_WIDTH,
            gpui::px(TALL_CALL_HEIGHT),
        ))
    } else if opts.keep_on_top || opts.call_min_size {
        Some((
            themes::metrics::LAYOUT_CALL_WINDOW_MIN_WIDTH,
            themes::metrics::LAYOUT_CALL_WINDOW_MIN_HEIGHT,
        ))
    } else {
        None
    };
    let tooltip_at = opts.tooltip_at;
    let pointer_at = opts.pointer_at;
    let drag = opts.drag;
    let click_at = opts.click_at;
    let link_menu_at = opts.link_menu_at;
    let width = if tooltip_at.is_some() {
        TOOLTIP_STAGE_WIDTH
    } else if let Some((w, _)) = call_size {
        w.as_f32()
    } else if s.details.is_some() {
        DETAILS_STAGE_WIDTH
    } else if let Some(w) = s.call_short {
        w.as_f32()
    } else if s.call_wide {
        CALL_STAGE_WIDTH
    } else if s.search.is_some() || s.plugin_panel.is_some() || wide_later(&s) {
        SEARCH_STAGE_WIDTH
    } else {
        crate::harness::LOGICAL_W
    };
    // The reminder editor is taller than the default stage: grow it so its
    // Delete, Cancel and Save show.
    let height = if let Some((_, h)) = call_size {
        h.as_f32()
    } else if s.reminders.as_ref().is_some_and(|r| r.edit.is_some()) {
        EDIT_STAGE_HEIGHT
    } else if s.search.as_ref().is_some_and(|st| st.filter_menu.is_some()) {
        // Room for the calendar under the date presets.
        720.0
    } else if s.call_short.is_some() {
        themes::metrics::LAYOUT_WINDOW_MIN_HEIGHT.as_f32()
    } else if s.split.is_some() && s.thread.is_some() {
        // Two panes stacked: tall enough for the thread's replies.
        900.0
    } else if s.search.is_some() || wide_later(&s) {
        // Wide but short (the window's minimum height): the baselines stay small.
        SEARCH_STAGE_HEIGHT
    } else {
        crate::harness::LOGICAL_H
    };
    let spinner_shown = s.spinner_shown;
    let scrolls_rail = s
        .chrome
        .as_ref()
        .and_then(|c| c.rail.as_ref())
        .is_some_and(|r| r.len() > 3);
    let w = h.open_sized(width, height, move |window, app| {
        app.new(|cx| Stage::new(&s, opts, window, cx))
    });
    // A first frame measures the rail's list; the next scrolls the selected
    // workspace into view.
    if scrolls_rail {
        h.settle();
    }
    // A spinner shows only after its delay: move the simulated clock past it
    // once, so the shot has the spinner at its first (frozen) step.
    if spinner_shown {
        h.settle();
        h.advance_clock(
            themes::metrics::duration_spinner_delay() + std::time::Duration::from_millis(1),
        );
    }
    if let Some((x, y)) = tooltip_at {
        // The first move shows the hover bar, the second lands on its button.
        for dx in [-1.0, 0.0] {
            h.settle();
            h.app().update_window(w.into(), |_, window, cx| {
                window.dispatch_event(
                    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                        position: gpui::point(px(x + dx), px(y)),
                        pressed_button: None,
                        modifiers: gpui::Modifiers::none(),
                    }),
                    cx,
                );
            })?;
        }
        h.settle();
        h.advance_clock(TOOLTIP_WAIT);
    }
    if let Some((x, y)) = pointer_at {
        h.settle();
        h.app().update_window(w.into(), |_, window, cx| {
            window.dispatch_event(
                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                    position: gpui::point(px(x), px(y)),
                    pressed_button: None,
                    modifiers: gpui::Modifiers::none(),
                }),
                cx,
            );
        })?;
    }
    if let Some((x, y)) = click_at {
        h.settle();
        let (position, modifiers) = (gpui::point(px(x), px(y)), gpui::Modifiers::none());
        let button = gpui::MouseButton::Left;
        h.app().update_window(w.into(), |_, window, cx| {
            for event in [
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    position,
                    modifiers,
                    button,
                    click_count: 1,
                    first_mouse: false,
                }),
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    position,
                    modifiers,
                    button,
                    click_count: 1,
                }),
            ] {
                window.dispatch_event(event, cx);
            }
        })?;
    }
    if let Some((from, to)) = drag {
        h.settle();
        let at = |(x, y): (f32, f32)| gpui::point(px(x), px(y));
        let (modifiers, button) = (gpui::Modifiers::none(), gpui::MouseButton::Left);
        h.app().update_window(w.into(), |_, window, cx| {
            for event in [
                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                    position: at(from),
                    pressed_button: None,
                    modifiers,
                }),
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    position: at(from),
                    modifiers,
                    button,
                    click_count: 1,
                    first_mouse: false,
                }),
                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                    position: at(to),
                    pressed_button: Some(button),
                    modifiers,
                }),
            ] {
                window.dispatch_event(event, cx);
            }
        })?;
    }
    if let Some((x, y)) = link_menu_at {
        h.settle();
        let at = gpui::point(px(x), px(y));
        let (modifiers, button) = (gpui::Modifiers::none(), gpui::MouseButton::Right);
        h.app().update_window(w.into(), |_, window, cx| {
            for event in [
                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                    position: at,
                    pressed_button: None,
                    modifiers,
                }),
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    position: at,
                    modifiers,
                    button,
                    click_count: 1,
                    first_mouse: false,
                }),
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    position: at,
                    modifiers,
                    button,
                    click_count: 1,
                }),
            ] {
                window.dispatch_event(event, cx);
            }
        })?;
        h.settle();
    }
    let mut out = vec![h.capture(w.into())?];
    for _ in 1..frames {
        h.app().update(|app| {
            let _ = w.update(app, |_, _, cx| cx.notify());
        });
        out.push(h.capture(w.into())?);
    }
    Ok(out)
}

/// Logical width of the stage for a tooltip shot: narrow, so the card reaches
/// under the hover bar.
pub const TOOLTIP_STAGE_WIDTH: f32 = 640.0;
/// Longer than GPUI's tooltip delay.
const TOOLTIP_WAIT: std::time::Duration = std::time::Duration::from_millis(600);

/// Logical height of the stage for the reminder editor scenario.
pub const EDIT_STAGE_HEIGHT: f32 = 800.0;

/// The height of the tall call window scenarios.
pub const TALL_CALL_HEIGHT: f32 = 800.0;

/// All unreads with saved items: wide enough for the Later aside beside it.
fn wide_later(s: &Scenario) -> bool {
    s.aggregate.as_ref().is_some_and(|a| !a.later.is_empty())
}

/// Logical size of the stage for the region overlay scenarios (one display's
/// points).
pub const REGION_STAGE: (f32, f32) = (640.0, 360.0);

/// Room for minimize, maximize and close at the right of a title bar.
const RIGHT_CONTROLS: app_core::titlebar::WindowControls = app_core::titlebar::WindowControls {
    left: gpui::Pixels::ZERO,
    right: gpui::px(138.0),
};

/// Logical width of the stage for the call pill with its avatars: over
/// what the title bar and a header row need for them.
pub const CALL_STAGE_WIDTH: f32 = 1280.0;

/// Logical width of the stage for the channel details scenarios.
pub const DETAILS_STAGE_WIDTH: f32 = 1280.0;

/// The search scenarios use a wide stage, so the hits and the hit in
/// context both fit beside the timeline.
pub const SEARCH_STAGE_WIDTH: f32 = 1280.0;
pub const SEARCH_STAGE_HEIGHT: f32 = 480.0;

/// A header action that does nothing: scenarios only draw the buttons.
/// The title menu's entries as the app builds them for `c` (English labels:
/// the app's own strings live in its catalog): a channel's details, star,
/// link, pop out and leave; a direct message's profile, link and pop out.
fn title_menu_extras(
    s: &ScenarioSession,
    c: &domain::ConversationId,
) -> Vec<components::MenuExtra> {
    let noop = || -> components::ExtraActionFn { Rc::new(|_, _| {}) };
    let direct = s
        .state()
        .conversations
        .get(c)
        .is_some_and(|c| c.kind == domain::ConversationKind::Direct);
    let mut out = if direct {
        vec![components::MenuExtra::new("View profile", noop()).icon(components::IconName::User)]
    } else {
        let starred = s.state().starred.contains(c);
        vec![
            components::MenuExtra::new("View channel details", noop())
                .icon(components::IconName::Info),
            components::MenuExtra::new(
                if starred {
                    "Unstar channel"
                } else {
                    "Star channel"
                },
                noop(),
            )
            .icon(components::IconName::Star),
        ]
    };
    out.extend([
        components::MenuExtra::new("Copy link", noop())
            .icon(components::IconName::Copy)
            .after_notifications(),
        components::MenuExtra::new("Open in new window", noop())
            .icon(components::IconName::External)
            .shortcut(Some("cmd-shift-o".into()))
            .after_notifications(),
    ]);
    if !direct {
        out.push(
            components::MenuExtra::new("Leave channel", noop())
                .icon(components::IconName::Logout)
                .after_notifications()
                .danger()
                .divider_before(),
        );
    }
    out
}

fn noop_toggle() -> components::ToggleFn {
    std::rc::Rc::new(|_, _, _| {})
}

/// Builds the channel admin dialog a scenario asks for, in its state.
fn admin_dialog(a: crate::scenario::AdminStage, cx: &mut App) -> (gpui::AnyView, gpui::Pixels) {
    use crate::scenario::AdminStage;
    use themes::metrics::{LAYOUT_DIALOG_MD, LAYOUT_DIALOG_SM};
    let check: components::NameCheck = std::rc::Rc::new(domain::test_support::fake_channel_name);
    let browser = |cx: &mut App,
                   f: &dyn Fn(
        &mut components::ChannelBrowser,
        &mut gpui::Context<components::ChannelBrowser>,
    )| {
        let d = cx.new(|cx| {
            let mut d = components::ChannelBrowser::new(cx);
            f(&mut d, cx);
            d
        });
        (gpui::AnyView::from(d), LAYOUT_DIALOG_MD)
    };
    match a {
        AdminStage::Create {
            name,
            private,
            error,
        } => {
            let d = cx.new(|cx| {
                let mut d = components::CreateChannelDialog::new(check, cx);
                d.set_name(name, cx);
                d.set_private(private, cx);
                d.set_error(error.map(str::to_string), cx);
                d
            });
            (d.into(), themes::metrics::LAYOUT_DIALOG_LG)
        }
        AdminStage::Browse(rows) => {
            browser(cx, &move |d, cx| d.set_page(rows.clone(), true, true, cx))
        }
        AdminStage::BrowseFiltered(rows, filter, sort) => browser(cx, &move |d, cx| {
            d.set_page(rows.clone(), true, true, cx);
            d.set_filter(filter, cx);
            d.set_sort(sort, cx);
        }),
        AdminStage::BrowseArchived(rows) => browser(cx, &move |d, cx| {
            // The chip first: it drops the rows, then the page of archived ones.
            d.set_filter(components::BrowseFilter::Archived, cx);
            d.set_page(rows.clone(), true, false, cx);
        }),
        AdminStage::BrowseLoading => browser(cx, &|_, _| {}),
        AdminStage::BrowseEmpty => browser(cx, &|d, cx| d.set_page(Vec::new(), true, false, cx)),
        AdminStage::BrowseError(why) => {
            browser(cx, &move |d, cx| d.set_error(Some(why.to_string()), cx))
        }
        AdminStage::Edit {
            name,
            topic,
            purpose,
        } => {
            let d = cx.new(|cx| {
                components::EditChannelDialog::new(name, topic, purpose, true, check, cx)
            });
            (d.into(), LAYOUT_DIALOG_SM)
        }
        AdminStage::Invite {
            title,
            people,
            picked,
            note,
            submit,
        } => {
            let ids: Vec<_> = picked.iter().map(|&i| people[i].id.clone()).collect();
            let d = cx.new(|cx| {
                let mut d = components::InviteDialog::new(title.to_string(), people, cx);
                if let Some(note) = note {
                    d = d.with_note(note);
                }
                if let Some(submit) = submit {
                    d = d.with_submit_label(submit);
                }
                for id in &ids {
                    d.toggle(id, cx);
                }
                d
            });
            (d.into(), LAYOUT_DIALOG_SM)
        }
        AdminStage::AppControl {
            title,
            text,
            ok,
            dismiss,
        } => {
            let question = domain::ControlConfirm {
                title: title.into(),
                text: text.into(),
                ok: Some(ok.into()),
                dismiss: Some(dismiss.into()),
                danger: true,
            };
            let l = i18n::gpui::localizer(cx);
            let d = cx.new(|cx| components::ConfirmDialog::app_control(&question, true, &l, cx));
            (d.into(), LAYOUT_DIALOG_SM)
        }
        AdminStage::Confirm {
            title,
            body,
            ok,
            danger,
            icon,
            checklist,
            optional,
            subtitle,
            extra,
            typed,
        } => {
            let d = cx.new(|cx| {
                let rows = checklist
                    .iter()
                    .map(|s| components::ChecklistRow::fixed(s.to_string()))
                    .chain(
                        optional
                            .iter()
                            .map(|s| components::ChecklistRow::optional(s.to_string(), false)),
                    )
                    .collect();
                let mut d = components::ConfirmDialog::new(
                    title.to_string(),
                    body.to_string(),
                    ok.to_string(),
                    cx,
                )
                .danger(danger)
                .icon(icon)
                .checklist_rows(rows)
                .subtitle(subtitle.unwrap_or_default().to_string());
                if let Some(label) = extra {
                    d = d.extra(label.to_string());
                }
                match typed {
                    Some(name) => d.require_typed(name.to_string(), cx),
                    None => d,
                }
            });
            (d.into(), LAYOUT_DIALOG_SM)
        }
    }
}

/// A scenario's video stage: each tile with a frame gets a colour-bar test
/// pattern (a tile whose id starts with `pending:` has none yet).
pub(crate) struct StageVideo {
    content: components::VideoStageContent,
    images: std::collections::HashMap<gpui::SharedString, components::VideoPicture>,
    /// Room under the stage besides the call bar (the pending row).
    bottom_room: gpui::Pixels,
}

impl StageVideo {
    fn new(
        model: components::VideoStageModel,
        bottom_room: gpui::Pixels,
        gestures: Option<&crate::scenario::GestureStage>,
        cx: &App,
    ) -> Self {
        let mut images = std::collections::HashMap::new();
        let tiles = model.cameras.iter().chain(model.screen.iter());
        for (i, t) in tiles.enumerate() {
            // A paused own-share preview has no frames either.
            if t.id.starts_with("pending:") || (t.id == "own-screen" && !t.camera) {
                continue;
            }
            let (w, h) = (64u32, 36u32);
            let mut bgra = Vec::with_capacity((w * h * 4) as usize);
            for _y in 0..h {
                for x in 0..w {
                    // Eight bars, shifted per tile so tiles differ.
                    let bar = ((x * 8 / w) as usize + i) % 8;
                    let on = |bit: usize| if bar & bit != 0 { 200 } else { 40 };
                    bgra.extend_from_slice(&[on(1), on(2), on(4), 255]);
                }
            }
            if let Some(img) = components::VideoPicture::bgra(w, h, bgra) {
                images.insert(t.id.clone(), img);
            }
        }
        let mut content = model.content(cx);
        if let Some(g) = gestures {
            content.set_gestures(
                |id| g.hands.contains(&id),
                |id| {
                    g.reactions
                        .iter()
                        .find(|(t, _)| *t == id)
                        .map(|(_, c)| gpui::SharedString::from(*c))
                },
                cx,
            );
        }
        Self {
            content,
            images,
            bottom_room,
        }
    }

    fn render_with(
        &self,
        viewer: Option<components::ScreenViewer>,
        window: &Window,
        cx: &App,
    ) -> gpui::AnyElement {
        let available = if self.content.fill {
            let viewport = window.viewport_size();
            gpui::size(
                viewport.width,
                viewport.height
                    - themes::metrics::LAYOUT_MAC_TOP_INSET
                    - themes::metrics::LAYOUT_CALL_BAR_HEIGHT
                    - self.bottom_room,
            )
        } else {
            window.viewport_size()
        };
        // The speaker view carries its switch to the grid (the call window
        // shows it in both layouts; the grid scenarios stay as they were).
        let toggle = self
            .content
            .focus
            .is_some()
            .then(|| components::LayoutToggle {
                mode: components::StageLayout::Speaker,
                on: Rc::new(|_, _| {}),
            });
        components::video_stage_full(
            self.content.clone(),
            |id| self.images.get(id).cloned(),
            available,
            viewer,
            toggle,
            cx,
        )
        .into_any_element()
    }
}

/// A clip backend for scenarios: names a synthetic microphone and records
/// nothing; it holds each capture's events so none ends on its own.
#[derive(Default)]
struct StagedClipBackend {
    kinds: Vec<components::clip_recorder::RecordKind>,
    held: std::cell::RefCell<Vec<components::clip_recorder::RecorderEvents>>,
}

struct StagedCapture;

impl components::clip_recorder::ClipCapture for StagedCapture {
    fn stop(&mut self) {}
    fn cancel(&mut self) {}
}

impl components::clip_recorder::ClipBackend for StagedClipBackend {
    fn kinds(&self) -> &[components::clip_recorder::RecordKind] {
        &self.kinds
    }
    fn device_name(&self, _cx: &App) -> Option<String> {
        Some("Studio Display Microphone".into())
    }
    fn start(
        &self,
        _request: components::clip_recorder::ClipRequest,
        events: components::clip_recorder::RecorderEvents,
        _cx: &App,
    ) -> Box<dyn components::clip_recorder::ClipCapture> {
        self.held.borrow_mut().push(events);
        Box::new(StagedCapture)
    }
}

/// The board's waveform (ComposerExtras "Clip recorder"), in 40ths of the
/// bar height: the first 29 bars recorded.
const STAGED_WAVE: [u8; 29] = [
    8, 14, 22, 30, 18, 12, 26, 34, 38, 24, 16, 10, 20, 28, 36, 32, 22, 14, 8, 12, 18, 26, 30, 24,
    16, 10, 14, 20, 12,
];

fn stage_clip_recorder(
    composer: &Entity<Composer<ScenarioSession>>,
    stage: crate::scenario::ClipStage,
    cx: &mut App,
) {
    use crate::scenario::ClipStage;
    use components::clip_recorder::{
        ClipRecorderBackend, Level, RecordKind, RecordedClip, RecorderFailure, RecorderInput,
    };
    // The video stages show the choice; the others keep the single label.
    let kinds = if matches!(stage, ClipStage::Kinds | ClipStage::DeniedScreen) {
        vec![RecordKind::Audio, RecordKind::Camera, RecordKind::Screen]
    } else {
        vec![RecordKind::Audio]
    };
    cx.set_global(ClipRecorderBackend(Rc::new(StagedClipBackend {
        kinds,
        ..Default::default()
    })));
    if stage == ClipStage::Button {
        return;
    }
    composer.update(cx, |c, cx| {
        c.recorder_input(RecorderInput::Open, cx);
        match stage {
            ClipStage::Button => {}
            ClipStage::Recording | ClipStage::Kinds => {
                if stage == ClipStage::Kinds {
                    c.choose_record_kind(RecordKind::Camera, cx);
                }
                let last = STAGED_WAVE.len() as u64 - 1;
                for (i, h) in STAGED_WAVE.iter().enumerate() {
                    c.recorder_input(
                        RecorderInput::Level(Level {
                            elapsed_ms: 37_000 - (last - i as u64) * 100,
                            peak: f32::from(*h) / 40.0,
                        }),
                        cx,
                    );
                }
            }
            ClipStage::Review => {
                c.recorder_input(RecorderInput::Stop, cx);
                c.recorder_input(
                    RecorderInput::Finished(Ok(RecordedClip {
                        path: std::path::PathBuf::from("clip-staged.m4a"),
                        duration_ms: 42_000,
                        kind: RecordKind::Audio,
                    })),
                    cx,
                );
            }
            ClipStage::Denied => {
                c.recorder_input(RecorderInput::Finished(Err(RecorderFailure::Denied)), cx)
            }
            ClipStage::DeniedScreen => {
                c.choose_record_kind(RecordKind::Screen, cx);
                c.recorder_input(
                    RecorderInput::Finished(Err(RecorderFailure::ScreenDenied)),
                    cx,
                )
            }
        }
    });
}

/// Pins "Open in editor" to `editor` as `$VISUAL` with a fake process that
/// never starts anything and waits until the stage is gone.
fn stage_external_editor(editor: &'static str, cx: &mut App) {
    use components::external_editor::{EditorHost, Waiter};
    use std::sync::{Mutex, mpsc};
    let waiting: Arc<Mutex<Vec<mpsc::Sender<()>>>> = Arc::default();
    cx.set_global(EditorHost {
        spawn: Arc::new(move |_, _| {
            let (tx, rx) = mpsc::channel::<()>();
            waiting
                .lock()
                .map_err(|_| std::io::ErrorKind::Other)?
                .push(tx);
            let w: Waiter = Box::new(move || {
                let _ = rx.recv();
            });
            Ok(w)
        }),
        open: Some(Arc::new(|_| {})),
        var: Arc::new(move |k| (k == "VISUAL").then(|| editor.to_string())),
        dir: std::env::temp_dir().join("parla-visual-editor"),
    });
}

/// A synthetic whiteboard thumbnail: a white page with a frame and two
/// strokes, as plain pixels (no plugin decoded it).
fn sketch_picture() -> components::plugin_images::PluginPicture {
    const W: u32 = 320;
    const H: u32 = 180;
    let mut frame = image::RgbaImage::from_pixel(W, H, image::Rgba([255, 255, 255, 255]));
    let ink = image::Rgba([30, 30, 30, 255]);
    for x in 0..W {
        for y in 0..H {
            let frame_edge = x < 3 || y < 3 || x >= W - 3 || y >= H - 3;
            let box_edge = (60..64).contains(&y) && (40..140).contains(&x)
                || (116..120).contains(&y) && (40..140).contains(&x)
                || (40..44).contains(&x) && (60..120).contains(&y)
                || (136..140).contains(&x) && (60..120).contains(&y);
            let diagonal = (x as i32 - 180 - (y as i32 - 40)).abs() < 2
                && (180..260).contains(&x)
                && (40..120).contains(&y);
            if frame_edge || box_edge || diagonal {
                frame.put_pixel(x, y, ink);
            }
        }
    }
    components::plugin_images::PluginPicture {
        image: Arc::new(gpui::RenderImage::new(vec![image::Frame::new(frame)])),
        width: W,
        height: H,
        bytes: (W * H * 4) as usize,
    }
}
