//! The call window: a native call's video in a window of its own, and the main
//! window that shows the call as a pill only. Fake engine, no devices.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::support::call_fake::{Fake, Silent};
use calls::frames::LocalVideoState;
use calls::frames::{TileKey, VideoFrame, VideoFrames, VideoKind};
use calls::native::{CallEvent, CallEvents, Participant, RemoteVideo};
use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, msg, ts, uid};
use domain::{Capabilities, ChatProvider, LiveCall, LiveCallId, NativeCallJoin};
use gpui::{AppContext as _, Bounds, Entity, Pixels, TestAppContext, VisualTestContext};
use parla::call_manager::{
    CallDevices, CallManager, CallManagerHandle, NativeEngine, NativeHandle,
};
use parla::call_video::CallVideoView;
use parla::call_window::CallWindow;
use parla::notifications::{GpuiNotifier, Notifications};
use parla::providers::ProviderRegistry;
use parla::ringer::Ringer;
use parla::root_view::RootView;
use parla::session::WorkspaceSession;
use settings::ConfigPaths;
use store::{MemoryStore, Store};

fn native_caps() -> Capabilities {
    Capabilities {
        live_calls: true,
        call_surface: true,
        native_calls: true,
        ..Default::default()
    }
}

#[derive(Default)]
struct EngineState {
    tx: Mutex<Option<calls::native::EventSender>>,
    frames: Mutex<Option<Arc<VideoFrames>>>,
    joins: AtomicUsize,
    /// Each camera or screen start (true) or stop asked of the engine.
    video_asks: Mutex<Vec<(VideoKind, bool)>>,
    /// Each share started from the picker, with what was chosen.
    shares: Mutex<Vec<components::ShareChoice>>,
    /// Each hand request and reaction asked of the engine.
    hands: Mutex<Vec<bool>>,
    reactions: Mutex<Vec<String>>,
}

#[derive(Clone, Default)]
struct FakeEngine(Arc<EngineState>);

struct FakeHandle(Arc<EngineState>);

impl NativeHandle for FakeHandle {
    fn mute(&self, _: bool) {}
    fn reopen(&self, _: &CallDevices, _: bool, _: bool) {}
    fn leave(self: Box<Self>) {}
    fn video(&self) -> bool {
        true
    }
    fn frames(&self) -> Option<Arc<VideoFrames>> {
        self.0.frames.lock().unwrap().clone()
    }
    fn set_video(&self, kind: VideoKind, on: bool, _: &CallDevices) {
        self.0.video_asks.lock().unwrap().push((kind, on));
    }
    fn set_hand(&self, up: bool) {
        self.0.hands.lock().unwrap().push(up);
    }
    fn send_reaction(&self, shortcode: &str) {
        self.0.reactions.lock().unwrap().push(shortcode.into());
    }
    fn share_screen(&self, choice: components::ShareChoice) {
        self.0.shares.lock().unwrap().push(choice);
        self.set_video(VideoKind::Screen, true, &CallDevices::default());
    }
}

impl NativeEngine for FakeEngine {
    fn join(&self, _: NativeCallJoin, _: &CallDevices) -> (Box<dyn NativeHandle>, CallEvents) {
        self.0.joins.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = calls::native::call_events();
        *self.0.tx.lock().unwrap() = Some(tx);
        *self.0.frames.lock().unwrap() = Some(Arc::new(VideoFrames::default()));
        (Box::new(FakeHandle(self.0.clone())), rx)
    }
    fn share_sources(
        &self,
    ) -> Option<(Vec<components::ShareDisplay>, Vec<components::ShareWindow>)> {
        Some((
            vec![components::ShareDisplay {
                id: 1,
                width: 3024,
                height: 1964,
                main: true,
            }],
            vec![
                components::ShareWindow {
                    id: 41,
                    app: "Editor".into(),
                    title: "theme.rs".into(),
                },
                components::ShareWindow {
                    id: 42,
                    app: "Browser".into(),
                    title: "Docs".into(),
                },
            ],
        ))
    }
}

impl FakeEngine {
    fn say(&self, e: CallEvent) {
        self.0.tx.lock().unwrap().as_ref().unwrap().send(e);
    }

    fn frames(&self) -> Arc<VideoFrames> {
        self.0.frames.lock().unwrap().clone().expect("frames")
    }
}

/// The app with the fake engine and provider, before any session.
struct Boot {
    dir: tempfile::TempDir,
    provider: Arc<FakeProvider>,
    engine: FakeEngine,
}

struct Rig {
    _dir: tempfile::TempDir,
    provider: Arc<FakeProvider>,
    session: Entity<WorkspaceSession>,
    engine: FakeEngine,
}

fn setup(cx: &mut TestAppContext) -> Rig {
    setup_with(cx, native_caps())
}

fn boot(cx: &mut TestAppContext, caps: Capabilities) -> Boot {
    boot_in(cx, caps, conv("C1", "general"))
}

/// [`boot`] with its channel as given (`C1`).
fn boot_in(cx: &mut TestAppContext, caps: Capabilities, channel: domain::Conversation) -> Boot {
    boot_locale(cx, caps, channel, "en")
}

/// [`boot_in`] in the language `locale`.
fn boot_locale(
    cx: &mut TestAppContext,
    caps: Capabilities,
    channel: domain::Conversation,
    locale: &str,
) -> Boot {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    std::fs::write(
        &paths.settings,
        format!(r#"{{ "locale": "{locale}", "calls": {{ "join_with": "native" }} }}"#),
    )
    .unwrap();
    let fake = Fake::default();
    let engine = FakeEngine::default();
    let e = engine.clone();
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        cx.set_app_identity("com.justparla.parla", "Parla");
        Notifications::new(Rc::new(GpuiNotifier::new())).install(cx);
        Ringer::new(Rc::new(Silent), cx).install(cx);
        CallManager::install(Box::new(fake), cx)
            .update(cx, |m, _| m.set_native_engine(Some(Arc::new(e))));
    });
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps));
    provider.add_conversation(channel);
    provider.add_member(member("u1", "Me"));
    provider.add_member(member("u2", "Ada"));
    provider.add_member(member("u3", "Cleo"));
    Boot {
        dir,
        provider,
        engine,
    }
}

fn setup_with(cx: &mut TestAppContext, caps: Capabilities) -> Rig {
    let Boot {
        dir,
        provider,
        engine,
    } = boot(cx, caps);
    let p: Arc<dyn ChatProvider> = provider.clone();
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let session = cx.new(|cx| WorkspaceSession::new(p, st, cx));
    cx.run_until_parked();
    Rig {
        _dir: dir,
        provider,
        session,
        engine,
    }
}

fn join(r: &Rig, cx: &mut TestAppContext) {
    join_with_thread(r, None, cx)
}

fn join_with_thread(r: &Rig, thread: Option<domain::MessageTs>, cx: &mut TestAppContext) {
    join_session(&r.provider, &r.session, &r.engine, thread, cx)
}

fn join_session(
    provider: &FakeProvider,
    session: &Entity<WorkspaceSession>,
    engine: &FakeEngine,
    thread: Option<domain::MessageTs>,
    cx: &mut TestAppContext,
) {
    dial_session(provider, session, thread, cx);
    engine.say(CallEvent::Live);
    cx.run_until_parked();
}

/// Joins the call of `C1`, which stays connecting.
fn dial_session(
    provider: &FakeProvider,
    session: &Entity<WorkspaceSession>,
    thread: Option<domain::MessageTs>,
    cx: &mut TestAppContext,
) {
    provider.push(domain::ProviderEvent::LiveCallUpdated(LiveCall {
        id: LiveCallId(Arc::from("H-C1")),
        conversation: cid("C1"),
        participants: vec![uid("u2")].into(),
        started: 0,
        created_by: Some(uid("u2")),
        is_dm: false,
        webinar: None,
        thread,
        invited: Default::default(),
        declined: Default::default(),
    }));
    cx.run_until_parked();
    session.update(cx, |s, cx| {
        components::LiveCallSource::join_live_call(s, cid("C1"), cx)
    });
    cx.run_until_parked();
}

fn window_open(cx: &gpui::App) -> bool {
    cx.global::<CallManagerHandle>()
        .0
        .read(cx)
        .video_window_open()
}

fn windows(cx: &gpui::App) -> usize {
    cx.windows().len()
}

fn streams(users: &[&str]) -> Vec<RemoteVideo> {
    users
        .iter()
        .map(|u| RemoteVideo {
            key: TileKey::new(*u, VideoKind::Camera),
            external_user_id: u.trim_start_matches('a').to_string(),
        })
        .collect()
}

fn frame(v: u8) -> VideoFrame {
    VideoFrame::bgra(2, 2, vec![v; 16])
}

/// How many times the open call window's shell has rendered.
fn window_renders(cx: &mut gpui::App) -> usize {
    let handle = cx
        .global::<CallManagerHandle>()
        .0
        .read(cx)
        .video_window()
        .expect("the call window is open");
    handle
        .update(cx, |w, _, _| w.renders())
        .expect("the call window view")
}

/// The open call window's stage view.
fn window_video(cx: &mut gpui::App) -> Entity<CallVideoView> {
    let handle = cx
        .global::<CallManagerHandle>()
        .0
        .read(cx)
        .video_window()
        .expect("the call window is open");
    handle
        .update(cx, |w, _, _| w.video().clone())
        .expect("the call window view")
}

#[gpui::test]
async fn show_window_opens_it_and_a_second_press_raises_it(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    assert_eq!(cx.update(|cx| windows(cx)), 0);
    assert!(!cx.update(|cx| window_open(cx)));

    cx.update(CallManager::show_window);
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| windows(cx)), 1, "one call window");
    assert!(cx.update(|cx| window_open(cx)));
    assert!(
        cx.update(|cx| cx.global::<CallManagerHandle>().0.read(cx).video_window())
            .is_some()
    );

    cx.update(CallManager::show_window);
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| windows(cx)), 1, "raised, not duplicated");
    assert!(cx.update(|cx| window_open(cx)));

    // Toggling closes it and closes the stage.
    cx.update(CallManager::toggle_video_window);
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| windows(cx)), 0);
    assert!(!cx.update(|cx| window_open(cx)));
    cx.update(CallManager::toggle_video_window);
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| windows(cx)), 1);
}

#[gpui::test]
async fn join_or_start_while_in_the_call_opens_its_window(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    assert_eq!(cx.update(|cx| windows(cx)), 0);
    // The call card's Open, and the same press again.
    for _ in 0..2 {
        r.session.update(cx, |s, cx| {
            components::TimelineSource::join_live_call(s, cid("C1"), cx)
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| windows(cx)), 1, "one call window");
    }
    cx.update(CallManager::toggle_video_window);
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| windows(cx)), 0);

    r.session.update(cx, |s, cx| {
        s.start_live_call(&cid("C1"), cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| windows(cx)), 1, "Start opens it too");
    assert_eq!(cx.read(crate::support::newest_toast), None);
    assert_eq!(r.engine.0.joins.load(Ordering::SeqCst), 1, "one join");
}

#[gpui::test]
async fn a_reopened_call_window_asks_for_my_still_screen_again(cx: &mut TestAppContext) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let r = setup(cx);
    join(&r, cx);
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    r.engine.frames().on_repaint(
        TileKey::own_screen(),
        Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }),
    );
    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    cx.update(|cx| CallManager::share_picker_event(components::SharePickerEvent::Share, cx));
    cx.run_until_parked();
    r.engine.say(CallEvent::LocalVideo {
        kind: VideoKind::Screen,
        state: LocalVideoState::On,
    });
    cx.run_until_parked();
    let first = asked.load(Ordering::SeqCst);
    assert!(first > 0, "the stage asks when the tile appears");

    for _ in 0..2 {
        cx.update(CallManager::toggle_video_window);
        cx.run_until_parked();
    }
    assert!(
        asked.load(Ordering::SeqCst) > first,
        "and again when the window opens again"
    );
}

#[gpui::test]
async fn closing_from_the_call_windows_own_dispatch_removes_it(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| windows(cx)), 1);
    let handle = cx
        .update(|cx| cx.global::<CallManagerHandle>().0.read(cx).video_window())
        .expect("the call window is open");

    // The action runs while the call window itself is being updated (its own
    // key dispatch). The removal must be deferred, not lost.
    handle
        .update(cx, |_, _, cx| CallManager::toggle_video_window(cx))
        .expect("the call window updates");
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| windows(cx)), 0, "no orphan blank window");
    assert!(!cx.update(|cx| window_open(cx)));

    // The next toggle opens one window, not a second.
    cx.update(CallManager::toggle_video_window);
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| windows(cx)), 1, "one call window");
    assert!(cx.update(|cx| window_open(cx)));
}

#[gpui::test]
async fn leaving_from_the_call_windows_own_dispatch_removes_it(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    let handle = cx
        .update(|cx| cx.global::<CallManagerHandle>().0.read(cx).video_window())
        .expect("the call window is open");

    handle
        .update(cx, |_, _, cx| CallManager::leave(cx))
        .expect("the call window updates");
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| windows(cx)), 0, "no orphan blank window");
    assert!(!cx.update(|cx| window_open(cx)));
}

#[gpui::test]
async fn the_call_windows_bar_is_its_control_row(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    let m = cx
        .update(|cx| {
            cx.global::<CallManagerHandle>()
                .0
                .read(cx)
                .call_window_model(cx)
        })
        .expect("the call window's model during a call");
    // Larger centred controls, no title (the top strip has it) and no button
    // to open the window it is in; the live_call's start for the elapsed time.
    assert!(m.in_window);
    assert!(!m.show_window);
    assert!(m.channel);
    assert_eq!(m.started, Some(0));
    let main = cx
        .update(|cx| cx.global::<CallManagerHandle>().0.read(cx).bar_model(cx))
        .expect("the bar's model during a call");
    assert!(!main.in_window);
}

#[gpui::test]
async fn a_speaking_update_repaints_the_stage_not_the_call_window_shell(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    r.engine.say(CallEvent::VideoStreams(streams(&["a-ada"])));
    cx.run_until_parked();
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    let before = cx.update(window_renders);

    // The manager notifies on every speaking change; the window shell shows
    // only whether the stage is empty, so it does not repaint.
    r.engine.say(CallEvent::Speaking(vec!["a-ada".into()]));
    cx.run_until_parked();
    assert_eq!(
        cx.update(window_renders),
        before,
        "the stage repaints itself; the call window shell does not"
    );

    // The stage becoming empty does change what the shell draws.
    r.engine.say(CallEvent::VideoStreams(Vec::new()));
    cx.run_until_parked();
    assert!(
        cx.update(window_renders) > before,
        "an empty stage swaps the video for the empty line"
    );
}

#[gpui::test]
async fn the_call_windows_stage_takes_the_frames_and_releases_them(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    r.engine
        .say(CallEvent::VideoStreams(streams(&["a-ada", "a-x"])));
    cx.run_until_parked();
    let frames = r.engine.frames();
    let ada = TileKey::new("a-ada", VideoKind::Camera);
    assert!(
        !frames.wants(&ada),
        "with no window open no frame is converted"
    );

    cx.update(CallManager::show_window);
    cx.run_until_parked();
    let window = cx.update(window_video);
    assert_eq!(
        window.read_with(cx, |v, _| v.shown().len()),
        2,
        "the window's view shows the cameras"
    );
    assert!(frames.wants(&ada));
    assert!(frames.put(&ada, frame(1)));
    cx.run_until_parked();
    assert_eq!(
        window.read_with(cx, |v, _| v.images()),
        1,
        "a shown tile's frame becomes an image"
    );

    // Closing the window releases the tiles, the slots and the textures.
    cx.update(CallManager::toggle_video_window);
    cx.run_until_parked();
    assert!(!frames.wants(&ada), "no window: nothing is converted");
    assert!(frames.visible().is_empty());
    assert!(window.read_with(cx, |v, _| v.shown().is_empty()));
    assert_eq!(window.read_with(cx, |v, _| v.images()), 0);
    assert_eq!(
        window.read_with(cx, |v, _| v.retired()),
        0,
        "the view dropped its atlas textures instead of parking them for a paint it never does"
    );
}

/// Where the main window's fixed parts are.
fn layout(cx: &mut VisualTestContext) -> Vec<(&'static str, Bounds<Pixels>)> {
    [
        "workspace-rail",
        "workspace-sidebar",
        "conversation-header",
        "header-tabs",
        "composer-frame",
    ]
    .into_iter()
    .map(|id| (id, cx.debug_bounds(id).unwrap_or_else(|| panic!("{id}"))))
    .collect()
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

/// A call adds the pill and nothing else to the main window: no bar and no
/// video above the workspace, no strip above the timeline, nothing moves.
#[gpui::test]
async fn a_call_shows_as_a_pill_and_pushes_nothing_down(cx: &mut TestAppContext) {
    let app = boot(cx, native_caps());
    app.provider
        .add_message(msg("C1", "1.000000", "hello there"));
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(app.provider.clone()));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    session.update(vcx, |s, cx| s.open(cid("C1"), cx));
    draw(vcx);
    let before = layout(vcx);
    assert!(vcx.debug_bounds("call-pill").is_none());

    join_session(&app.provider, &session, &app.engine, None, vcx);
    app.engine
        .say(CallEvent::VideoStreams(streams(&["a-ada", "a-x"])));
    draw(vcx);
    let pill = vcx.debug_bounds("call-pill").expect("the pill");
    assert_eq!(layout(vcx), before, "nothing moved");
    for id in ["call-bar", "live-call-bar", "video-stage"] {
        assert!(vcx.debug_bounds(id).is_none(), "{id} in the main window");
    }
    assert!(
        app.engine.frames().visible().is_empty(),
        "the main window asks for no video"
    );
    let row = match components::CALL_PILL_PLACE {
        components::CallPillPlace::Titlebar => "titlebar",
        components::CallPillPlace::Header => "conversation-header",
    };
    let row = vcx.debug_bounds(row).expect("the pill's row");
    assert!(
        pill.top() >= row.top() && pill.bottom() <= row.bottom() && pill.right() <= row.right(),
        "{pill:?} in {row:?}"
    );

    // Its panel floats: still nothing moves.
    let main = vcx.debug_bounds("call-pill-main").unwrap();
    vcx.simulate_click(main.center(), gpui::Modifiers::none());
    draw(vcx);
    assert!(vcx.debug_bounds("call-pill-panel").is_some());
    assert_eq!(layout(vcx), before);

    // Leave ends the call and the pill goes.
    let leave = vcx.debug_bounds("call-pill-panel-leave").unwrap();
    vcx.simulate_click(leave.center(), gpui::Modifiers::none());
    draw(vcx);
    assert!(vcx.debug_bounds("call-pill").is_none());
    assert_eq!(layout(vcx), before);
}

/// The call's panel floats over the content, but not over a toast.
#[gpui::test]
async fn the_call_panel_does_not_cover_a_toast(cx: &mut TestAppContext) {
    use themes::metrics::{LAYOUT_WINDOW_MIN_HEIGHT, LAYOUT_WINDOW_MIN_WIDTH};
    let app = boot(cx, native_caps());
    // A closed toast is gone in the next frame, not after its exit.
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(app.provider.clone()));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    session.update(vcx, |s, cx| s.open(cid("C1"), cx));
    vcx.simulate_resize(gpui::size(
        LAYOUT_WINDOW_MIN_WIDTH,
        LAYOUT_WINDOW_MIN_HEIGHT,
    ));
    join_session(&app.provider, &session, &app.engine, None, vcx);
    draw(vcx);
    let main = vcx.debug_bounds("call-pill-main").unwrap();
    vcx.simulate_click(main.center(), gpui::Modifiers::none());
    vcx.update(|_, cx| {
        components::Toasts::push(
            cx,
            components::Toast::new(components::ToastKind::Error, "one").detail("two ".repeat(60)),
        );
    });
    draw(vcx);
    let panel = vcx.debug_bounds("call-pill-panel").expect("the panel");
    let dismiss = vcx.debug_bounds("toast-dismiss-0").expect("the toast");
    if PILL_IN_HEADER {
        assert!(panel.contains(&dismiss.center()), "{panel:?} {dismiss:?}");
    } else {
        // Under the title bar's pill the panel stops left of the toast's
        // button; the toast's body lies over Leave.
        let toast = vcx.debug_bounds("toast-0").expect("the toast");
        let leave = vcx.debug_bounds("call-pill-panel-leave").expect("leave");
        let both = toast.intersect(&leave);
        assert!(!both.is_empty(), "{toast:?} {leave:?}");
        vcx.simulate_click(both.center(), gpui::Modifiers::none());
        draw(vcx);
        assert!(
            vcx.debug_bounds("call-pill-panel").is_some(),
            "the panel took the click"
        );
    }
    vcx.simulate_click(dismiss.center(), gpui::Modifiers::none());
    draw(vcx);
    assert!(
        vcx.debug_bounds("toast-0").is_none(),
        "the panel took the click"
    );
    // With the panel gone, the toasts are under the dialogs again. Where the
    // button was outside the panel, that click closed it already.
    if PILL_IN_HEADER {
        vcx.simulate_click(main.center(), gpui::Modifiers::none());
        draw(vcx);
    }
    assert!(vcx.debug_bounds("call-pill-panel").is_none(), "closed");
    vcx.update(|_, cx| {
        components::Toasts::push(
            cx,
            components::Toast::new(components::ToastKind::Error, "three"),
        );
    });
    draw(vcx);
    let dismiss = vcx.debug_bounds("toast-dismiss-1").expect("the toast");
    vcx.update(|window, cx| view.update(cx, |v, cx| v.open_quick_switcher(window, cx)));
    draw(vcx);
    vcx.simulate_click(dismiss.center(), gpui::Modifiers::none());
    draw(vcx);
    assert!(
        vcx.debug_bounds("toast-1").is_some(),
        "the scrim took the click"
    );
}

/// A narrow window's header has less room than its buttons and the pill want:
/// Mute and Leave are the ones that stay whole.
#[gpui::test]
async fn mute_and_leave_never_clip_in_a_narrow_window(cx: &mut TestAppContext) {
    use themes::metrics::{LAYOUT_WINDOW_MIN_HEIGHT, LAYOUT_WINDOW_MIN_WIDTH};
    // A real channel: people, pins and every header button.
    let mut channel = conv("C1", "general");
    channel.member_count = Some(128);
    let caps = Capabilities {
        pins: true,
        ..native_caps()
    };
    let app = boot_in(cx, caps, channel);
    for n in 1..=3 {
        let ts = format!("{n}.000000");
        let user = if n % 2 == 0 { "u2" } else { "u3" };
        let mut m = msg("C1", &ts, "hello there");
        m.author = Some(uid(user));
        app.provider.add_message(m);
    }
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(app.provider.clone()));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    session.update(vcx, |s, cx| s.open(cid("C1"), cx));
    draw(vcx);
    join_session(&app.provider, &session, &app.engine, None, vcx);

    let row = match components::CALL_PILL_PLACE {
        components::CallPillPlace::Titlebar => "titlebar",
        components::CallPillPlace::Header => "conversation-header",
    };
    let mut clipped = Vec::new();
    let mut check = |at: &str, vcx: &mut VisualTestContext| {
        draw(vcx);
        let row = vcx.debug_bounds(row).expect("the pill's row");
        let mut seen = Vec::new();
        for id in [
            "conversation-title",
            "header-members",
            "header-live-call-live",
            "header-live-call",
            "header-pins",
            "header-notify",
            "header-details",
            "header-more",
            "call-pill",
            "call-pill-avatars",
        ] {
            if let Some(b) = vcx.debug_bounds(id) {
                seen.push(format!("{id} {:?}..{:?}", b.left(), b.right()));
            }
        }
        // The title keeps room for its own icons.
        if let (Some(star), Some(title)) = (
            vcx.debug_bounds("header-star"),
            vcx.debug_bounds("conversation-title"),
        ) && PILL_IN_HEADER
            && star.right() > title.right()
        {
            clipped.push(format!("{at}: header-star {star:?} in {title:?}; {seen:?}"));
        }
        for id in ["call-pill-mute", "call-pill-leave"] {
            let b = vcx.debug_bounds(id).unwrap_or_else(|| panic!("{id}"));
            if b.right() > row.right() || b.left() < row.left() {
                clipped.push(format!("{at}: {id} {b:?} in {row:?}; {seen:?}"));
            }
        }
    };
    for width in [LAYOUT_WINDOW_MIN_WIDTH, gpui::px(960.0), gpui::px(1100.0)] {
        vcx.simulate_resize(gpui::size(width, LAYOUT_WINDOW_MIN_HEIGHT));
        check(&format!("{width:?}"), vcx);
    }
    // Beside a side panel the conversation is narrower still.
    let details = vcx.debug_bounds("header-details").unwrap();
    vcx.simulate_click(details.center(), gpui::Modifiers::none());
    for width in [gpui::px(1100.0), gpui::px(960.0), LAYOUT_WINDOW_MIN_WIDTH] {
        vcx.simulate_resize(gpui::size(width, LAYOUT_WINDOW_MIN_HEIGHT));
        check(&format!("{width:?} with a side panel"), vcx);
    }
    assert!(clipped.is_empty(), "{clipped:#?}");
}

/// The pill sits in the header row, which then gives it room; on macOS it is
/// in the title bar and the row stays as it was.
const PILL_IN_HEADER: bool = matches!(
    components::CALL_PILL_PLACE,
    components::CallPillPlace::Header
);

/// What a sweep of window widths opens beside the call of `C1`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shown {
    /// The call's own channel.
    Call,
    /// A direct message, its peer in the header.
    Direct,
    /// Another channel, with a live call of its own to join.
    OtherCall,
    /// The call's own channel while it connects.
    Connecting,
    /// The call's own channel after the workspace signed out.
    SignedOut,
    /// The call's own channel with the microphone and the speaker lost.
    Lost,
    /// The same, lost while the call still connects.
    ConnectingLost,
}

/// Everything the header can carry: at no width do Mute and Leave leave the
/// row, nor the star the name.
fn sweep(cx: &mut TestAppContext, shown: Shown, locale: &str) {
    use themes::metrics::{LAYOUT_WINDOW_MIN_HEIGHT, LAYOUT_WINDOW_MIN_WIDTH};
    let caps = Capabilities {
        pins: true,
        ..native_caps()
    };
    let mut channel = conv("C1", "general");
    channel.member_count = Some(128);
    let app = boot_locale(cx, caps, channel, locale);
    let open = match shown {
        Shown::Call
        | Shown::Connecting
        | Shown::SignedOut
        | Shown::Lost
        | Shown::ConnectingLost => cid("C1"),
        Shown::Direct => {
            let mut dm = conv("D1", "Ada");
            dm.kind = domain::ConversationKind::Direct;
            dm.peer = Some(uid("u2"));
            app.provider.add_conversation(dm);
            cid("D1")
        }
        Shown::OtherCall => {
            let mut other = conv("C2", "design");
            other.member_count = Some(128);
            app.provider.add_conversation(other);
            cid("C2")
        }
    };
    let mut pins = Vec::new();
    for (n, user) in ["u1", "u2", "u3"].iter().enumerate() {
        let mut m = msg(open.0.as_ref(), &format!("{}.000000", n + 1), "hello there");
        m.author = Some(uid(user));
        pins.push(domain::Pin {
            message: m.id.clone(),
            by: None,
            at: 0,
        });
        app.provider.add_message(m);
    }
    app.provider.set_pins(&open, pins);
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(app.provider.clone()));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    session.update(vcx, |s, cx| s.open(cid("C1"), cx));
    draw(vcx);
    let connecting = matches!(shown, Shown::Connecting | Shown::ConnectingLost);
    let lost = matches!(shown, Shown::Lost | Shown::ConnectingLost);
    if connecting {
        dial_session(&app.provider, &session, None, vcx);
    } else {
        join_session(&app.provider, &session, &app.engine, None, vcx);
    }
    // Lost in the narrowest row: the pill's slot follows without a resize.
    if lost {
        session.update(vcx, |s, cx| s.open(open.clone(), cx));
        vcx.simulate_resize(gpui::size(gpui::px(1500.0), LAYOUT_WINDOW_MIN_HEIGHT));
        draw(vcx);
        let details = vcx.debug_bounds("header-details").unwrap();
        vcx.simulate_click(details.center(), gpui::Modifiers::none());
        draw(vcx);
        vcx.simulate_resize(gpui::size(
            LAYOUT_WINDOW_MIN_WIDTH,
            LAYOUT_WINDOW_MIN_HEIGHT,
        ));
        draw(vcx);
        app.engine.say(CallEvent::CaptureDenied);
        app.engine.say(CallEvent::PlaybackError("gone".into()));
        draw(vcx);
        let main = vcx.debug_bounds("call-pill-main").expect("the pill");
        let mute = vcx.debug_bounds("call-pill-mute").expect("mute");
        let mut marks = vec!["call-pill-lost"];
        marks.extend(connecting.then_some("call-pill-connecting"));
        for id in marks {
            let b = vcx.debug_bounds(id).unwrap_or_else(|| panic!("{id}"));
            assert!(
                b.right() <= main.right() && b.right() <= mute.left(),
                "{shown:?}: {id} {b:?} past {main:?} {mute:?}"
            );
        }
        // The narrow header has no details button: the panel closes itself.
        let close = vcx.debug_bounds("details-close").unwrap();
        vcx.simulate_click(close.center(), gpui::Modifiers::none());
        draw(vcx);
    }
    if shown == Shown::SignedOut {
        app.provider
            .push_event(domain::ProviderEvent::SessionExpired);
    }
    if shown == Shown::OtherCall {
        app.provider
            .push(domain::ProviderEvent::LiveCallUpdated(LiveCall {
                id: LiveCallId(Arc::from("H-C2")),
                conversation: open.clone(),
                participants: vec![uid("u3")].into(),
                started: 0,
                created_by: Some(uid("u3")),
                is_dm: false,
                webinar: None,
                thread: None,
                invited: Default::default(),
                declined: Default::default(),
            }));
    }
    session.update(vcx, |s, cx| s.open(open, cx));
    vcx.run_until_parked();

    let row = if PILL_IN_HEADER {
        "conversation-header"
    } else {
        "titlebar"
    };
    let mut bad = Vec::new();
    let widest = gpui::px(1500.0);
    let step = gpui::px(20.0);
    for panel in [false, true] {
        vcx.simulate_resize(gpui::size(widest, LAYOUT_WINDOW_MIN_HEIGHT));
        draw(vcx);
        // The widest window has it all: the sweep measures something.
        for id in ["header-star", "header-pins", "header-more"] {
            assert!(vcx.debug_bounds(id).is_some(), "{shown:?}: {id}");
        }
        // Connecting is a shape of its own, not only the dot's colour.
        assert_eq!(
            vcx.debug_bounds("call-pill-connecting").is_some(),
            connecting,
            "{shown:?}: the connecting mark"
        );
        if shown == Shown::OtherCall {
            assert!(vcx.debug_bounds("header-live-call").is_some(), "Join");
        }
        if shown == Shown::SignedOut {
            // The rail, the banner and the composer say it too: beside the pill
            // the chip would take Leave's room.
            let chip = vcx.debug_bounds("header-read-only").is_some();
            assert_eq!(chip, !PILL_IN_HEADER, "Read only");
        }
        // What the widest window shows of the words, which no width may cut.
        let whole: Vec<_> = ["call-pill-time", "header-name"]
            .into_iter()
            .map(|id| (id, vcx.debug_bounds(id).map(|b| b.size.width)))
            .collect();
        // The steps themselves, where each form has the least room.
        let pane = vcx.debug_bounds("conversation-header").unwrap().size.width;
        if panel {
            let details = vcx.debug_bounds("header-details").unwrap();
            vcx.simulate_click(details.center(), gpui::Modifiers::none());
        }
        let mut widths = Vec::new();
        let mut width = widest;
        while width >= LAYOUT_WINDOW_MIN_WIDTH {
            widths.push(width);
            width -= step;
        }
        use themes::metrics::{LAYOUT_CALL_PILL_ROW_NARROW, LAYOUT_CALL_PILL_TIGHT};
        widths.extend(
            [LAYOUT_CALL_PILL_ROW_NARROW, LAYOUT_CALL_PILL_TIGHT].map(|row| widest - pane + row),
        );
        for width in widths {
            vcx.simulate_resize(gpui::size(width, LAYOUT_WINDOW_MIN_HEIGHT));
            draw(vcx);
            let bounds = vcx.debug_bounds(row).expect("the pill's row");
            let pane = vcx.debug_bounds("conversation-header").expect("header");
            let mut over = Vec::new();
            for id in ["call-pill-mute", "call-pill-leave"] {
                let b = vcx.debug_bounds(id).unwrap_or_else(|| panic!("{id}"));
                if b.right() > bounds.right() || b.left() < bounds.left() {
                    over.push(format!("{id} by {:?}", b.right() - bounds.right()));
                }
            }
            if PILL_IN_HEADER
                && let (Some(star), Some(title)) = (
                    vcx.debug_bounds("header-star"),
                    vcx.debug_bounds("conversation-title"),
                )
                && star.right() > title.right()
            {
                over.push(format!("star by {:?}", star.right() - title.right()));
            }
            // The pill's own parts do not paint over Mute.
            let main = vcx.debug_bounds("call-pill-main").expect("the pill");
            for id in [
                "call-pill-lost",
                "call-pill-connecting",
                "call-pill-words",
                "call-pill-avatars",
                "call-pill-chevron",
            ] {
                if let Some(b) = vcx.debug_bounds(id)
                    && b.right() > main.right()
                {
                    over.push(format!("{id} by {:?}", b.right() - main.right()));
                }
            }
            // A lost device and connecting keep their shapes at every width.
            for (id, shows) in [
                ("call-pill-lost", lost),
                ("call-pill-connecting", connecting),
            ] {
                let width = vcx.debug_bounds(id).map(|b| b.size.width);
                if shows && width.is_none_or(|w| w < themes::metrics::ICON_SIZE_SM) {
                    over.push(format!("{id} is {width:?}"));
                }
            }
            // The pill's words are whole or gone, never cut: what does not
            // fit wraps below the line they are clipped to.
            if let (Some(time), Some(line)) = (
                vcx.debug_bounds("call-pill-time"),
                vcx.debug_bounds("call-pill-words"),
            ) && time.top() < line.bottom()
                && time.right() > line.right() + gpui::px(0.5)
            {
                over.push(format!("words cut by {:?}", time.right() - line.right()));
            }
            for &(id, whole) in &whole {
                // Beside a side panel the name may shorten under the centre
                // pane's minimum; the pill's words never do.
                if id == "header-name" && pane.size.width < themes::metrics::LAYOUT_CENTER_MIN {
                    continue;
                }
                let now = vcx.debug_bounds(id).map(|b| b.size.width);
                if let (Some(now), Some(whole)) = (now, whole)
                    && now + gpui::px(0.5) < whole
                {
                    over.push(format!("{id} cut to {now:?} of {whole:?}"));
                }
            }
            // Below the row's own steps a keyboard still reaches the rest.
            if vcx.debug_bounds("header-more").is_none() {
                over.push("no More menu".into());
            }
            if !over.is_empty() {
                bad.push(format!(
                    "panel {panel}, window {width:?}, row {:?}: {}",
                    pane.size.width,
                    over.join(", ")
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{shown:?} {locale}: {bad:#?}");
}

#[gpui::test]
async fn the_calls_own_channel_never_clips_mute_and_leave(cx: &mut TestAppContext) {
    sweep(cx, Shown::Call, "es");
}

#[gpui::test]
async fn a_direct_message_never_clips_mute_and_leave(cx: &mut TestAppContext) {
    sweep(cx, Shown::Direct, "es");
}

#[gpui::test]
async fn another_live_call_never_clips_mute_and_leave(cx: &mut TestAppContext) {
    sweep(cx, Shown::OtherCall, "es");
}

#[gpui::test]
async fn a_connecting_call_never_clips_mute_and_leave(cx: &mut TestAppContext) {
    sweep(cx, Shown::Connecting, "ca");
}

#[gpui::test]
async fn a_signed_out_workspace_never_clips_mute_and_leave(cx: &mut TestAppContext) {
    sweep(cx, Shown::SignedOut, "es");
}

#[gpui::test]
async fn english_cuts_nothing_in_the_calls_channel(cx: &mut TestAppContext) {
    sweep(cx, Shown::Call, "en");
}

#[gpui::test]
async fn catalan_cuts_nothing_in_the_calls_channel(cx: &mut TestAppContext) {
    sweep(cx, Shown::Call, "ca");
}

#[gpui::test]
async fn english_cuts_nothing_while_connecting(cx: &mut TestAppContext) {
    sweep(cx, Shown::Connecting, "en");
}

#[gpui::test]
async fn spanish_cuts_nothing_while_connecting(cx: &mut TestAppContext) {
    sweep(cx, Shown::Connecting, "es");
}

/// All unreads' own actions are whole at every width, with a call running or
/// not. A tight row may turn "Open channel" into its arrow, never cut it, and
/// cuts the channel name only once the arrow is showing.
fn unreads_actions_are_whole(cx: &mut TestAppContext, locale: &str, call: bool) {
    use components::AggregateKind;
    use themes::metrics::LAYOUT_WINDOW_MIN_HEIGHT;
    let mut channel = conv("C1", "general");
    channel.unread = true;
    // A group offers Mark read for the newest message it knows of.
    channel.latest = Some(domain::MessageTs("1.000000".into()));
    let app = boot_locale(cx, native_caps(), channel, locale);
    let mut unread = msg("C1", "1.000000", "hello there");
    unread.author = Some(uid("u2"));
    app.provider.add_message(unread);
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(app.provider.clone()));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    // Without a call the header is laid out as where the pill sits in the
    // title bar.
    if call {
        join_session(&app.provider, &session, &app.engine, None, vcx);
    }
    view.update_in(vcx, |v, w, cx| {
        v.open_aggregate(AggregateKind::Unreads, w, cx)
    });
    let ids = [
        "aggregate-chip-mentions",
        "aggregate-mark-all",
        "aggregate-mark-read-0",
        "aggregate-open-channel-0",
        "aggregate-name-0",
    ];
    let at = |width: i32, vcx: &mut VisualTestContext| {
        vcx.simulate_resize(gpui::size(gpui::px(width as f32), LAYOUT_WINDOW_MIN_HEIGHT));
        vcx.run_until_parked();
        draw(vcx);
        ids.map(|id| vcx.debug_bounds(id))
    };
    let whole = at(1600, vcx);
    for (id, b) in ids.iter().zip(&whole) {
        assert!(b.is_some(), "{id}");
    }
    let mut bad = Vec::new();
    for width in (800..=1500).step_by(10) {
        let drawn = at(width, vcx);
        let arrow =
            drawn[3].is_some_and(|b| b.size.width == themes::metrics::LAYOUT_ICON_BUTTON_SM);
        for ((id, whole), now) in ids.iter().zip(&whole).zip(drawn) {
            let Some(whole) = whole else { continue };
            let gives_way = matches!(*id, "aggregate-open-channel-0" | "aggregate-name-0");
            match now {
                Some(b)
                    if b.right() <= gpui::px(width as f32)
                        && ((arrow && gives_way)
                            || b.size.width + gpui::px(0.5) >= whole.size.width) => {}
                b => bad.push(format!("{id} at {width}: {b:?} of {:?}", whole.size.width)),
            }
        }
    }
    assert!(bad.is_empty(), "{locale}: {bad:#?}");
}

#[gpui::test]
async fn all_unreads_actions_are_whole_in_english(cx: &mut TestAppContext) {
    unreads_actions_are_whole(cx, "en", true);
}

#[gpui::test]
async fn all_unreads_actions_are_whole_in_spanish(cx: &mut TestAppContext) {
    unreads_actions_are_whole(cx, "es", true);
}

#[gpui::test]
async fn all_unreads_actions_are_whole_in_catalan(cx: &mut TestAppContext) {
    unreads_actions_are_whole(cx, "ca", true);
}

/// The panes that are not a conversation carry the pill in their own header:
/// Mute and Leave stay whole there too in the narrowest window.
#[gpui::test]
async fn mute_and_leave_never_clip_in_the_other_panes(cx: &mut TestAppContext) {
    use components::AggregateKind;
    use parla::session::SessionEvent;
    use themes::metrics::{LAYOUT_WINDOW_MIN_HEIGHT, LAYOUT_WINDOW_MIN_WIDTH};
    let mut channel = conv("C1", "general");
    channel.unread = true;
    let app = boot_locale(cx, native_caps(), channel, "es");
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(app.provider.clone()));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    join_session(&app.provider, &session, &app.engine, None, vcx);
    vcx.simulate_resize(gpui::size(
        LAYOUT_WINDOW_MIN_WIDTH,
        LAYOUT_WINDOW_MIN_HEIGHT,
    ));

    let mut bad = Vec::new();
    let mut check = |pane: &str, vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        draw(vcx);
        for id in ["call-pill-mute", "call-pill-leave"] {
            match vcx.debug_bounds(id) {
                Some(b) if b.right() <= LAYOUT_WINDOW_MIN_WIDTH => {}
                b => bad.push(format!("{pane}: {id} {b:?}")),
            }
        }
    };
    for (pane, ev) in [
        ("scheduled", SessionEvent::ShowScheduled),
        ("reminders", SessionEvent::ShowReminders),
        ("threads", SessionEvent::ShowThreads),
        ("later", SessionEvent::ShowLater),
        ("drafts", SessionEvent::ShowDrafts),
        ("people", SessionEvent::ShowPeople),
        ("files", SessionEvent::ShowFiles),
    ] {
        session.update(vcx, |_, cx| cx.emit(ev));
        check(pane, vcx);
    }
    for kind in [
        AggregateKind::Unreads,
        AggregateKind::Mentions,
        AggregateKind::Activity,
    ] {
        view.update_in(vcx, |v, w, cx| v.open_aggregate(kind, w, cx));
        check(&format!("{kind:?}"), vcx);
    }
    view.update_in(vcx, |v, w, cx| v.open_catch_up(w, cx));
    check("catch up", vcx);
    view.update_in(vcx, |v, w, cx| v.open_catch_up_all(w, cx));
    check("catch up, all workspaces", vcx);
    view.update_in(vcx, |v, w, cx| v.open_search(w, cx));
    check("search", vcx);

    // All unreads has two actions of its own in the row. They stay at every
    // width, under the row when the pill in it needs the room.
    view.update_in(vcx, |v, w, cx| {
        v.open_aggregate(AggregateKind::Unreads, w, cx)
    });
    for width in (800..=1500).rev().step_by(20) {
        vcx.simulate_resize(gpui::size(gpui::px(width as f32), LAYOUT_WINDOW_MIN_HEIGHT));
        vcx.run_until_parked();
        draw(vcx);
        // In the title bar the pill takes nothing from this row, which then
        // lays out as it does without a call.
        let mark = PILL_IN_HEADER.then_some("aggregate-mark-all");
        for id in ["call-pill-mute", "call-pill-leave"]
            .into_iter()
            .chain(mark)
        {
            match vcx.debug_bounds(id) {
                Some(b) if b.right() <= gpui::px(width as f32) => {}
                b => bad.push(format!("Unreads at {width}: {id} {b:?}")),
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// Every centre pane shows the pill once, so Leave is always at hand.
#[gpui::test]
async fn the_pill_stays_when_no_conversation_shows(cx: &mut TestAppContext) {
    let app = boot(cx, native_caps());
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(app.provider.clone()));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    join_session(&app.provider, &session, &app.engine, None, vcx);
    session.update(vcx, |_, cx| {
        cx.emit(parla::session::SessionEvent::ShowThreads)
    });
    vcx.run_until_parked();
    draw(vcx);
    assert!(vcx.debug_bounds("call-pill").is_some());
    assert!(vcx.debug_bounds("call-pill-leave").is_some());
}

/// Paints the call window only while `drawn`: a window another app covers gets
/// no frames from the system, so its views stop rendering while video goes on.
struct Covered {
    shell: Entity<CallWindow>,
    drawn: bool,
}

impl gpui::Render for Covered {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        gpui::div()
            .size_full()
            .children(self.drawn.then(|| self.shell.clone()))
    }
}

/// The call window over one camera, in a [`Covered`] root.
struct CoveredCall {
    rig: Rig,
    host: Entity<Covered>,
    video: Entity<CallVideoView>,
    ada: TileKey,
}

impl CoveredCall {
    fn open(cx: &mut TestAppContext) -> Self {
        let rig = setup(cx);
        join(&rig, cx);
        rig.engine.say(CallEvent::VideoStreams(streams(&["a-ada"])));
        cx.update(CallManager::show_window);
        cx.run_until_parked();
        let video = cx.update(window_video);
        let window = cx.update(|cx| {
            let manager = &cx.global::<CallManagerHandle>().0;
            manager.read(cx).video_window().expect("the call window")
        });
        let any = gpui::AnyWindowHandle::from(window);
        let host = cx
            .update(|cx| {
                any.update(cx, |root, window, cx| {
                    let shell = root.downcast::<CallWindow>().expect("its root");
                    window.replace_root(cx, |_, _| Covered { shell, drawn: true })
                })
            })
            .expect("the call window");
        cx.run_until_parked();
        Self {
            rig,
            host,
            video,
            ada: TileKey::new("a-ada", VideoKind::Camera),
        }
    }

    fn draw(&self, drawn: bool, cx: &mut TestAppContext) {
        self.host.update(cx, |h, cx| {
            h.drawn = drawn;
            cx.notify();
        });
        cx.run_until_parked();
    }

    fn put(&self, frame: VideoFrame, cx: &mut TestAppContext) {
        assert!(self.rig.engine.frames().put(&self.ada, frame));
        cx.run_until_parked();
    }

    /// Whether a paint has used the newest picture.
    fn painted(&self, cx: &mut TestAppContext) -> bool {
        self.video
            .read_with(cx, |v, _| v.picture(&self.ada).unwrap().painted())
    }

    fn retired(&self, cx: &mut TestAppContext) -> usize {
        self.video.read_with(cx, |v, _| v.retired())
    }

    /// The image the tile holds now.
    fn image(&self, cx: &mut TestAppContext) -> Arc<gpui::RenderImage> {
        self.video.read_with(cx, |v, _| {
            let picture = v.picture(&self.ada).unwrap().picture().clone();
            picture.into_image().expect("a BGRA frame")
        })
    }
}

/// Frames the CPU converted: Linux, Windows and the macOS fallback.
#[gpui::test]
async fn a_covered_window_holds_no_backlog_of_frames(cx: &mut TestAppContext) {
    let call = CoveredCall::open(cx);
    call.put(frame(1), cx);
    assert!(call.painted(cx));

    call.draw(false, cx);
    let mut unpainted = Vec::new();
    for v in 0..200u8 {
        call.put(frame(v), cx);
        unpainted.push(Arc::downgrade(&call.image(cx)));
    }
    assert!(!call.painted(cx));
    let held = unpainted.iter().filter(|i| i.strong_count() > 0).count();
    assert_eq!(
        (held, call.retired(cx)),
        (1, 1),
        "the newest frame, and the painted one that waits for the next paint"
    );

    // Uncovered: the newest frame paints and nothing waits any more.
    call.draw(true, cx);
    assert!(call.painted(cx), "the newest frame shows at once");
    assert_eq!(call.image(cx).as_bytes(0).unwrap()[0], 199);
    assert_eq!(call.retired(cx), 0);
}

/// Frames the GPU paints where they are: a surface has no atlas texture, so
/// nothing keeps it once a newer one replaced it.
#[cfg(target_os = "macos")]
#[gpui::test]
async fn a_covered_window_holds_no_backlog_of_surfaces(cx: &mut TestAppContext) {
    use calls::frames::FramePixels;

    let call = CoveredCall::open(cx);
    let mut painter = calls::video::Painter::default();
    let (w, h) = (64u32, 36u32);
    let mut surface = |v: u8| {
        let data = vec![v; (w * h * 3 / 2) as usize];
        let picture =
            painter.picture(&calls::video::I420Frame::new(w, h, u64::from(v), data).unwrap());
        let FramePixels::Surface(s) = &picture.pixels else {
            panic!("macOS makes surfaces");
        };
        // A second reference, to count the others.
        let mine = s.clone().into_buffer();
        (picture, mine)
    };
    let (first, _) = surface(1);
    call.put(first, cx);
    assert!(call.painted(cx));

    call.draw(false, cx);
    let mut sent = Vec::new();
    for v in 0..200u8 {
        let (picture, mine) = surface(v);
        // What stays when the window lets go: all but the frame's own.
        let rest = mine.retain_count() - 1;
        call.put(picture, cx);
        sent.push((mine, rest));
    }
    assert!(!call.painted(cx));
    assert_eq!(call.retired(cx), 0);
    let held: Vec<usize> = (0..sent.len())
        .filter(|&i| sent[i].0.retain_count() > sent[i].1)
        .collect();
    assert_eq!(held, [199], "only the newest surface is held");

    call.draw(true, cx);
    assert!(call.painted(cx), "the newest surface shows at once");
}

#[gpui::test]
async fn the_window_closes_when_the_call_ends(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| windows(cx)), 1);

    cx.update(CallManager::leave);
    cx.run_until_parked();
    assert_eq!(
        cx.update(|cx| windows(cx)),
        0,
        "the call window goes with the call"
    );
    assert!(!cx.update(|cx| window_open(cx)));
}

#[gpui::test]
async fn tiles_past_the_grid_are_not_shown_and_visible_frames_reach_images(
    cx: &mut TestAppContext,
) {
    let r = setup(cx);
    join(&r, cx);
    let users: Vec<String> = (0..12).map(|i| format!("a{i}")).collect();
    let list: Vec<&str> = users.iter().map(String::as_str).collect();
    r.engine.say(CallEvent::VideoStreams(streams(&list)));
    cx.run_until_parked();

    cx.update(CallManager::show_window);
    // The grid, not the default Speaker view.
    cx.update(CallManager::toggle_stage_layout);
    cx.run_until_parked();
    let frames = r.engine.frames();
    assert_eq!(
        frames.visible().len(),
        components::MAX_VIDEO_TILES - 1,
        "only the grid's camera tiles are marked (the self view is an avatar)"
    );
    let past = TileKey::new(
        format!("a{}", components::MAX_VIDEO_TILES),
        VideoKind::Camera,
    );
    assert!(!frames.wants(&past), "a tile past the grid wants no frames");

    let first = TileKey::new("a0", VideoKind::Camera);
    assert!(frames.put(&first, frame(9)));
    let window = cx.update(window_video);
    cx.run_until_parked();
    assert_eq!(
        window.read_with(cx, |v, _| v.images()),
        1,
        "the visible tile's frame became an image"
    );
}

type LevelLog = Rc<std::cell::RefCell<Vec<(gpui::WindowId, bool)>>>;

/// Records the window level requests instead of calling the platform.
fn hook_levels(cx: &mut TestAppContext) -> LevelLog {
    let log: LevelLog = Default::default();
    let l = log.clone();
    cx.update(|cx| {
        cx.global::<CallManagerHandle>()
            .0
            .clone()
            .update(cx, |m, _| {
                m.set_window_level_hook(Some(Rc::new(move |id, on| l.borrow_mut().push((id, on)))))
            })
    });
    log
}

fn manager(cx: &gpui::App) -> &CallManager {
    cx.global::<CallManagerHandle>().0.read(cx)
}

#[gpui::test]
async fn keep_on_top_asks_the_platform_to_float_the_call_window(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    let levels = hook_levels(cx);
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    let id = cx
        .update(|cx| manager(cx).video_window())
        .expect("the call window is open")
        .window_id();
    assert!(!cx.update(|cx| manager(cx).keep_on_top()));
    assert!(levels.borrow().is_empty(), "a normal window by default");

    cx.update(CallManager::toggle_keep_on_top);
    cx.run_until_parked();
    assert!(cx.update(|cx| manager(cx).keep_on_top()));
    assert_eq!(levels.borrow().last(), Some(&(id, true)));

    cx.update(CallManager::toggle_keep_on_top);
    cx.run_until_parked();
    assert!(!cx.update(|cx| manager(cx).keep_on_top()));
    assert_eq!(levels.borrow().last(), Some(&(id, false)));

    // The choice lasts for the session: a reopened window floats at once.
    cx.update(CallManager::toggle_keep_on_top);
    cx.update(CallManager::toggle_video_window);
    cx.run_until_parked();
    cx.update(CallManager::toggle_video_window);
    cx.run_until_parked();
    let again = cx
        .update(|cx| manager(cx).video_window())
        .expect("the call window is open again")
        .window_id();
    assert_eq!(levels.borrow().last(), Some(&(again, true)));
}

#[gpui::test]
async fn the_mini_window_replaces_the_call_window_and_expands_back(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    r.engine.say(CallEvent::VideoStreams(streams(&["a-ada"])));
    cx.run_until_parked();
    let levels = hook_levels(cx);
    cx.update(CallManager::show_window);
    cx.run_until_parked();

    cx.update(CallManager::show_mini_window);
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| windows(cx)), 1, "the mini window alone");
    assert!(!cx.update(|cx| window_open(cx)));
    assert!(cx.update(|cx| manager(cx).mini_window_open()));
    let mini = cx
        .update(|cx| manager(cx).mini_window())
        .expect("the mini window is open");
    assert_eq!(
        levels.borrow().last(),
        Some(&(mini.window_id(), true)),
        "the mini window is always on top"
    );
    // Its stage shows the speaker's camera only, and takes the frames.
    let video = mini
        .update(cx, |w, _, _| w.video().clone())
        .expect("the mini window view");
    assert_eq!(video.read_with(cx, |v, _| v.shown().len()), 1);
    let ada = TileKey::new("a-ada", VideoKind::Camera);
    assert!(r.engine.frames().put(&ada, frame(4)));
    cx.run_until_parked();
    assert_eq!(video.read_with(cx, |v, _| v.images()), 1);

    // Expand: the mini window goes, the call window comes back.
    let view = mini
        .update(cx, |w, _, _| w.mini().clone())
        .expect("the mini window view");
    view.update(cx, |m, cx| m.expand(cx));
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| windows(cx)), 1, "the call window alone");
    assert!(cx.update(|cx| window_open(cx)));
    assert!(!cx.update(|cx| manager(cx).mini_window_open()));
    assert!(cx.update(|cx| manager(cx).mini_window()).is_none());
}

#[gpui::test]
async fn the_mini_windows_controls_run_the_call_bar_events(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    cx.update(CallManager::show_mini_window);
    cx.run_until_parked();
    let mini = cx
        .update(|cx| manager(cx).mini_window())
        .expect("the mini window is open");
    let view = mini
        .update(cx, |w, _, _| w.mini().clone())
        .expect("the mini window view");
    let mic = |cx: &mut TestAppContext| cx.update(|cx| manager(cx).bar_model(cx).map(|m| m.mic));
    let before = mic(cx);
    view.update(cx, |m, cx| m.toggle_mute(cx));
    cx.run_until_parked();
    assert_ne!(mic(cx), before, "Mute toggles the microphone");
    assert_eq!(
        view.read_with(cx, |m, _| m.model().mic),
        mic(cx).expect("in a call"),
        "the mini window shows the new state"
    );

    view.update(cx, |m, cx| m.leave(cx));
    cx.run_until_parked();
    assert_eq!(
        cx.update(|cx| windows(cx)),
        0,
        "the mini window goes with the call"
    );
    assert!(!cx.update(|cx| manager(cx).mini_window_open()));
}

/// The open call window as a visual context, drawn.
fn window_context(cx: &mut TestAppContext) -> &mut gpui::VisualTestContext {
    let handle = cx
        .update(|cx| cx.global::<CallManagerHandle>().0.read(cx).video_window())
        .expect("the call window is open");
    let vcx = gpui::VisualTestContext::from_window(handle.into(), cx).into_mut();
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx
}

fn click(vcx: &mut gpui::VisualTestContext, selector: &'static str) {
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
}

#[gpui::test]
async fn the_viewer_switches_a_shared_screen_between_fit_and_actual_size(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    r.engine.say(CallEvent::VideoStreams(vec![RemoteVideo {
        key: TileKey::new("a-ada", VideoKind::Screen),
        external_user_id: "u2".into(),
    }]));
    cx.run_until_parked();
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    let video = cx.update(window_video);
    let vcx = window_context(cx);
    assert!(vcx.debug_bounds("video-screen-controls").is_some());
    assert!(
        vcx.debug_bounds("video-screen-full-screen").is_some(),
        "the call window offers full screen"
    );
    assert_eq!(
        video.read_with(vcx, |v, _| v.fit()),
        components::ScreenFit::Fit
    );

    click(vcx, "video-screen-actual");
    assert_eq!(
        video.read_with(vcx, |v, _| v.fit()),
        components::ScreenFit::Actual
    );
    click(vcx, "video-screen-fit");
    assert_eq!(
        video.read_with(vcx, |v, _| v.fit()),
        components::ScreenFit::Fit
    );
}

#[gpui::test]
async fn a_shared_screen_leaves_the_controls_inside_the_window(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    let screen = TileKey::new("a-ada", VideoKind::Screen);
    r.engine.say(CallEvent::VideoStreams(vec![RemoteVideo {
        key: screen.clone(),
        external_user_id: "u2".into(),
    }]));
    cx.run_until_parked();
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    assert!(r.engine.frames().put(
        &screen,
        VideoFrame::bgra(1600, 900, vec![0; 1600 * 900 * 4])
    ));
    cx.run_until_parked();
    let vcx = window_context(cx);
    assert!(
        vcx.debug_bounds("video-screen-image").is_some(),
        "the picture is drawn"
    );
    let window = vcx.update(|w, _| w.viewport_size());
    let button = vcx
        .debug_bounds("call-bar-screen-toggle")
        .expect("the controls are drawn");
    assert!(
        button.bottom() <= window.height,
        "the controls end at {:?} in a window {:?} high",
        button.bottom(),
        window.height
    );
}

#[gpui::test]
async fn the_picker_shares_the_display_and_the_pill_stops_it(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    assert!(
        cx.update(|cx| window_open(cx)),
        "Share screen opens the call window"
    );
    let vcx = window_context(cx);
    assert!(vcx.debug_bounds("share-picker").is_some());
    assert!(vcx.debug_bounds("share-display-0").is_some());
    assert!(vcx.debug_bounds("share-pill").is_none());

    click(vcx, "share-start");
    assert!(
        vcx.debug_bounds("share-picker").is_none(),
        "Share closes it"
    );
    assert_eq!(
        *r.engine.0.video_asks.lock().unwrap(),
        [(VideoKind::Screen, true)]
    );
    assert!(
        vcx.debug_bounds("share-pill").is_some(),
        "the pill shows while sharing"
    );

    click(vcx, "share-stop");
    assert_eq!(
        *r.engine.0.video_asks.lock().unwrap(),
        [(VideoKind::Screen, true), (VideoKind::Screen, false)]
    );
    assert!(vcx.debug_bounds("share-pill").is_none());
}

/// PAR-053: the Region tab opens the overlay; a confirmed region shows the
/// pill with Change region, which reopens the overlay on the current rect.
#[gpui::test]
async fn a_region_share_shows_change_region_in_the_pill(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    let handle = cx.update(|cx| cx.global::<CallManagerHandle>().0.clone());
    cx.update(|cx| handle.update(cx, |m, _| m.set_region_hook(Some(std::rc::Rc::new(|_| {})))));
    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    let vcx = window_context(cx);
    click(vcx, "share-tab-region");
    click(vcx, "share-start");
    assert!(vcx.debug_bounds("share-picker").is_none());
    assert!(
        vcx.debug_bounds("share-pill").is_none(),
        "nothing shared yet"
    );

    let rect = components::ShareRect {
        x: 10,
        y: 20,
        width: 300,
        height: 200,
    };
    vcx.update(|_, cx| {
        CallManager::region_event(components::RegionOverlayEvent::Confirm(rect), cx)
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("share-pill").is_some());
    click(vcx, "share-change-region");
    let sel = vcx.update(|_, cx| handle.read(cx).region_selection());
    assert_eq!(sel.map(|s| s.1), Some(Some(rect)));
}

/// PAR-051: the Window tab lists the windows, one can be chosen, and Share
/// starts that window's share.
#[gpui::test]
async fn the_window_tab_shares_the_chosen_window(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    let vcx = window_context(cx);
    click(vcx, "share-tab-window");
    assert!(
        vcx.debug_bounds("share-display-0").is_none(),
        "the Window tab shows windows, not displays"
    );
    for id in ["share-window-0", "share-window-1"] {
        assert!(vcx.debug_bounds(id).is_some(), "{id} is drawn");
    }
    click(vcx, "share-window-1");
    click(vcx, "share-start");
    assert!(
        vcx.debug_bounds("share-picker").is_none(),
        "Share closes it"
    );
    assert_eq!(
        *r.engine.0.shares.lock().unwrap(),
        [components::ShareChoice {
            source: components::ShareSource::Window(42),
            show_cursor: true,
            hide_own: true,
        }]
    );
    assert_eq!(
        cx.update(|cx| cx.global::<CallManagerHandle>().0.read(cx).sharing()),
        Some("Browser · Docs".into()),
        "the pill names the window"
    );
}

/// PAR-032: Share screen pressed in the call window's own bar reaches the
/// manager from the window's subscriber, while the window view is leased; the
/// raise must not lease it again (that panicked inside AppKit and aborted).
#[gpui::test]
async fn share_screen_from_the_call_windows_bar_opens_the_picker(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    let vcx = window_context(cx);
    click(vcx, "call-bar-screen-toggle");
    assert_eq!(vcx.update(|_, cx| windows(cx)), 1, "the same call window");
    assert!(
        vcx.debug_bounds("share-picker").is_some(),
        "the picker opens in it"
    );
    assert!(r.engine.0.video_asks.lock().unwrap().is_empty());
}

/// PAR-032: a raise asked from inside the call window's own update (its key
/// dispatch or a subscriber) raises it without leasing its view again.
#[gpui::test]
async fn show_window_from_the_call_windows_own_update_raises_it(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    let handle = cx
        .update(|cx| cx.global::<CallManagerHandle>().0.read(cx).video_window())
        .expect("the call window is open");
    // The raise runs while the call window's view is being updated.
    handle
        .update(cx, |_, _, cx| CallManager::show_window(cx))
        .expect("the call window updates");
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| windows(cx)), 1, "raised, not duplicated");
    assert!(cx.update(|cx| window_open(cx)));
}

fn attendee(id: &str, user: &str, muted: bool) -> Participant {
    Participant {
        attendee_id: id.into(),
        external_user_id: user.into(),
        muted,
        ..Default::default()
    }
}

#[gpui::test]
async fn a_tile_carries_the_mute_the_call_reports(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    r.engine.say(CallEvent::Participants(vec![
        attendee("a-me", "u1", false),
        attendee("a-ada", "u2", true),
    ]));
    r.engine.say(CallEvent::VideoStreams(streams(&["a-ada"])));
    r.engine.say(CallEvent::LocalVideo {
        kind: VideoKind::Camera,
        state: LocalVideoState::On,
    });
    cx.run_until_parked();
    let stage = cx.update(|cx| manager(cx).video_stage(cx));
    let ada = stage.cameras.iter().find(|t| !t.own).expect("Ada's tile");
    assert!(ada.muted, "Ada muted herself");
    let own = stage.cameras.iter().find(|t| t.own).expect("the self view");
    let mic_muted = |cx: &mut TestAppContext| {
        cx.update(|cx| manager(cx).bar_model(cx).map(|m| m.mic))
            == Some(components::MediaState::Muted)
    };
    assert_eq!(
        own.muted,
        mic_muted(cx),
        "the self view follows this user's mute"
    );

    // This user's own mute marks the self view.
    let before = own.muted;
    cx.update(CallManager::toggle_mute);
    cx.run_until_parked();
    let stage = cx.update(|cx| manager(cx).video_stage(cx));
    assert_eq!(stage.cameras.iter().find(|t| t.own).unwrap().muted, !before);

    // Ada unmutes: the next roster says so.
    r.engine.say(CallEvent::Participants(vec![
        attendee("a-me", "u1", false),
        attendee("a-ada", "u2", false),
    ]));
    cx.run_until_parked();
    let stage = cx.update(|cx| manager(cx).video_stage(cx));
    assert!(!stage.cameras.iter().find(|t| !t.own).unwrap().muted);
}

#[gpui::test]
async fn chat_opens_the_live_calls_conversation_in_the_main_window(cx: &mut TestAppContext) {
    let r = setup(cx);
    r.provider.add_conversation(conv("C2", "random"));
    cx.run_until_parked();
    join(&r, cx);
    r.session.update(cx, |s, cx| s.open(cid("C2"), cx));
    cx.run_until_parked();
    assert_eq!(
        r.session.read_with(cx, |s, _| s.selected().cloned()),
        Some(cid("C2"))
    );
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    let vcx = window_context(cx);
    click(vcx, "call-bar-chat");
    assert_eq!(
        r.session.read_with(vcx, |s, _| s.selected().cloned()),
        Some(cid("C1")),
        "the live call's conversation is open"
    );
    assert!(
        vcx.update(|_, cx| window_open(cx)),
        "the call window stays open"
    );
}

/// The open call window's chat panel.
fn window_chat(cx: &mut gpui::App) -> Option<Entity<components::ThreadPanel<WorkspaceSession>>> {
    let handle = cx
        .global::<CallManagerHandle>()
        .0
        .read(cx)
        .video_window()
        .expect("the call window is open");
    handle
        .update(cx, |w, _, _| w.chat_panel())
        .expect("the call window view")
}

fn thread_root() -> domain::MessageId {
    domain::MessageId {
        conversation: cid("C1"),
        ts: ts("1700000000.000100"),
    }
}

#[gpui::test]
async fn chat_with_a_known_thread_toggles_a_panel_showing_it(cx: &mut TestAppContext) {
    let r = setup(cx);
    r.provider
        .add_message(msg("C1", "1700000000.000100", "Notes for the call"));
    cx.run_until_parked();
    join_with_thread(&r, Some(ts("1700000000.000100")), cx);
    r.session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    let vcx = window_context(cx);
    assert!(
        vcx.debug_bounds("call-window-chat").is_none(),
        "closed at first"
    );
    assert!(vcx.cx.update(window_chat).is_none());

    click(vcx, "call-bar-chat");
    let panel = vcx.cx.update(window_chat).expect("Chat opens the panel");
    assert!(vcx.debug_bounds("call-window-chat").is_some());
    assert_eq!(
        panel.read_with(vcx, |p, _| p.root().clone()),
        thread_root(),
        "the call's thread"
    );
    assert!(
        r.session
            .read_with(vcx, |s, _| s.state().threads.contains_key(&thread_root())),
        "the session holds the thread open"
    );
    assert!(vcx.update(|_, cx| window_open(cx)), "the call window stays");

    click(vcx, "call-bar-chat");
    assert!(vcx.cx.update(window_chat).is_none(), "hidden again");
    assert!(vcx.debug_bounds("call-window-chat").is_none());
    assert!(
        !r.session
            .read_with(vcx, |s, _| s.state().threads.contains_key(&thread_root())),
        "the thread is released"
    );
}

/// What the session keeps for the call's thread.
fn thread_draft(session: &Entity<WorkspaceSession>, cx: &mut TestAppContext) -> Option<String> {
    let key = domain::DraftKey {
        conversation: cid("C1"),
        thread: Some(ts("1700000000.000100")),
    };
    session.read_with(cx, |s, _| s.draft(&key).map(|d| d.text.to_string()))
}

fn type_in_chat(text: &str, cx: &mut TestAppContext) {
    let panel = cx.update(window_chat).expect("the chat is open");
    let composer = panel.read_with(cx, |p, _| p.composer().clone());
    composer.update(cx, |c, cx| c.set_text(text.into(), cx));
    cx.run_until_parked();
}

/// Joins the call with its thread and opens the window's chat panel.
fn open_window_chat(r: &Rig, cx: &mut TestAppContext) {
    r.provider
        .add_message(msg("C1", "1700000000.000100", "Notes for the call"));
    cx.run_until_parked();
    join_with_thread(r, Some(ts("1700000000.000100")), cx);
    r.session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    click(window_context(cx), "call-bar-chat");
}

/// Text typed in the call's chat is a draft of the thread like any other.
#[gpui::test]
async fn hiding_the_chat_keeps_what_was_typed(cx: &mut TestAppContext) {
    let r = setup(cx);
    open_window_chat(&r, cx);
    type_in_chat("half a note", cx);
    click(window_context(cx), "call-bar-chat");
    assert_eq!(
        thread_draft(&r.session, cx).as_deref(),
        Some("half a note"),
        "hiding the chat lost the text"
    );
    click(window_context(cx), "call-bar-chat");
    let panel = cx.update(window_chat).expect("the chat is open");
    let composer = panel.read_with(cx, |p, _| p.composer().clone());
    assert_eq!(
        composer.read_with(cx, |c, cx| c.text(cx).to_string()),
        "half a note"
    );
}

#[gpui::test]
async fn closing_the_call_window_keeps_what_was_typed_in_its_chat(cx: &mut TestAppContext) {
    let r = setup(cx);
    open_window_chat(&r, cx);
    type_in_chat("half a note", cx);
    cx.update(|cx| {
        let window = cx.global::<CallManagerHandle>().0.read(cx).video_window();
        window
            .expect("the call window is open")
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    });
    cx.run_until_parked();
    assert_eq!(
        thread_draft(&r.session, cx).as_deref(),
        Some("half a note"),
        "closing the call window lost the text"
    );
}

/// The Remove dialog counts the text in the call window's chat.
#[gpui::test]
async fn remove_counts_the_text_in_the_calls_chat(cx: &mut TestAppContext) {
    let app = boot(cx, native_caps());
    app.provider
        .add_message(msg("C1", "1700000000.000100", "Notes for the call"));
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(app.provider.clone()));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    session.update(vcx, |s, cx| s.open(cid("C1"), cx));
    let thread = Some(ts("1700000000.000100"));
    join_session(&app.provider, &session, &app.engine, thread, vcx);
    vcx.update(|_, cx| CallManager::show_window(cx));
    vcx.run_until_parked();
    click(window_context(&mut vcx.cx.clone()), "call-bar-chat");
    type_in_chat("half a note", vcx);
    view.update_in(vcx, |v, window, cx| v.remove_workspace(window, cx));
    vcx.run_until_parked();
    let rows = view.read_with(vcx, |v, cx| {
        v.app_confirm_dialog()
            .expect("a confirmation is shown")
            .read(cx)
            .row_labels()
    });
    assert!(rows.iter().any(|r| r.contains("1 draft,")), "{rows:?}");
}

#[gpui::test]
async fn a_press_on_the_call_bar_keeps_the_chat_composer_focus(cx: &mut TestAppContext) {
    let r = setup(cx);
    r.provider
        .add_message(msg("C1", "1700000000.000100", "Notes for the call"));
    cx.run_until_parked();
    join_with_thread(&r, Some(ts("1700000000.000100")), cx);
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    let vcx = window_context(cx);
    click(vcx, "call-bar-chat");
    let panel = vcx.cx.update(window_chat).expect("Chat opens the panel");
    let composer = panel.read_with(vcx, |p, _| p.composer().clone());
    let handle = composer.read_with(vcx, gpui::Focusable::focus_handle);
    vcx.update(|window, cx| window.focus(&handle, cx));
    vcx.run_until_parked();

    let bar = vcx.debug_bounds("call-bar").expect("the call bar");
    let edge = gpui::point(bar.origin.x + gpui::px(1.), bar.center().y);
    vcx.simulate_click(edge, gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.update(|window, _| handle.is_focused(window)));
}

#[gpui::test]
async fn chat_without_a_thread_opens_no_panel(cx: &mut TestAppContext) {
    let r = setup(cx);
    r.provider.add_conversation(conv("C2", "random"));
    cx.run_until_parked();
    join(&r, cx);
    r.session.update(cx, |s, cx| s.open(cid("C2"), cx));
    cx.run_until_parked();
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    let vcx = window_context(cx);
    click(vcx, "call-bar-chat");
    assert!(vcx.cx.update(window_chat).is_none(), "no panel");
    assert!(vcx.debug_bounds("call-window-chat").is_none());
    assert_eq!(
        r.session.read_with(vcx, |s, _| s.selected().cloned()),
        Some(cid("C1")),
        "the conversation opens in the main window as before"
    );
}

#[gpui::test]
async fn the_call_window_hints_the_mute_shortcut(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    let vcx = window_context(cx);
    assert!(
        vcx.debug_bounds("call-bar-shortcut-mute").is_some(),
        "the default keymap binds call::ToggleMute"
    );
    assert!(
        vcx.debug_bounds("call-bar-shortcut-leave").is_none(),
        "call::Leave has no default binding: no hint"
    );
}

#[cfg(target_os = "macos")]
#[gpui::test]
async fn the_call_windows_header_counts_the_people_in_the_call(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    r.engine.say(CallEvent::Participants(vec![
        attendee("a-me", "u1", false),
        attendee("a-ada", "u2", false),
    ]));
    cx.run_until_parked();
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    let vcx = window_context(cx);
    let count = vcx
        .debug_bounds("call-window-people")
        .expect("the count in the header");
    let title = vcx.debug_bounds("call-window-title").expect("the header");
    assert!(count.top() >= title.top() && count.bottom() <= title.bottom());
}

#[gpui::test]
async fn everyone_in_the_call_gets_a_tile_avatar_when_there_is_no_camera(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    r.engine.say(CallEvent::Participants(vec![
        attendee("a-me", "u1", false),
        attendee("a-ada", "u2", true),
        attendee("a-bob", "u3", false),
    ]));
    r.engine.say(CallEvent::VideoStreams(streams(&["a-bob"])));
    cx.run_until_parked();
    assert!(
        !cx.update(|cx| manager(cx).video_stage_empty()),
        "people with no camera still fill the stage"
    );
    let stage = cx.update(|cx| manager(cx).video_stage(cx));
    let others: Vec<_> = stage.cameras.iter().filter(|t| !t.own).collect();
    assert_eq!(others.len(), 2, "Ada (no camera) and Bob (camera)");
    let ada = others
        .iter()
        .find(|t| !t.camera)
        .expect("Ada's avatar tile");
    assert!(ada.muted);
    assert!(others.iter().any(|t| t.camera), "Bob streams");
    let own = stage.cameras.last().unwrap();
    assert!(
        own.own && !own.camera,
        "the self view is last, as an avatar"
    );
    let ids = stage.visible_ids();
    assert_eq!(ids.len(), 1, "only Bob's camera asks for frames: {ids:?}");
    // Ada talks: her avatar tile rings.
    r.engine.say(CallEvent::Speaking(vec!["a-ada".into()]));
    cx.run_until_parked();
    let stage = cx.update(|cx| manager(cx).video_stage(cx));
    assert!(stage.cameras.iter().any(|t| !t.camera && t.speaking));
}

#[gpui::test]
async fn the_speaker_view_asks_for_frames_of_the_tiles_it_shows(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    let others: Vec<String> = (0..10).map(|i| format!("a-p{i}")).collect();
    let mut people = vec![attendee("a-me", "u1", false)];
    people.extend(
        others
            .iter()
            .enumerate()
            .map(|(i, a)| attendee(a, &format!("u{}", i + 2), false)),
    );
    r.engine.say(CallEvent::Participants(people));
    let refs: Vec<&str> = others.iter().map(String::as_str).collect();
    r.engine.say(CallEvent::VideoStreams(streams(&refs)));
    // The tenth person talks, then goes quiet: the focus stays on them.
    r.engine.say(CallEvent::Speaking(vec!["a-p9".into()]));
    cx.run_until_parked();
    r.engine.say(CallEvent::Speaking(vec![]));
    cx.run_until_parked();
    cx.update(CallManager::toggle_video_window);
    cx.run_until_parked();

    let shown = cx.update(|cx| {
        let v = window_video(cx);
        v.read(cx).shown().to_vec()
    });
    let focus = TileKey::new("a-p9", VideoKind::Camera);
    assert!(
        shown.iter().any(|(_, k)| *k == focus),
        "the focused speaker gets frames: {shown:?}"
    );
    assert!(
        shown.len() <= components::MAX_STRIP_TILES,
        "only the focus and the strip ask for frames, not the grid: {shown:?}"
    );
}

fn ringing_caps() -> Capabilities {
    Capabilities {
        live_call_invite: true,
        ..native_caps()
    }
}

/// Reports the call as it stands with these people rung and declined.
fn rung(r: &Rig, invited: &[&str], declined: &[&str], cx: &mut TestAppContext) {
    r.provider
        .push(domain::ProviderEvent::LiveCallUpdated(LiveCall {
            id: LiveCallId(Arc::from("H-C1")),
            conversation: cid("C1"),
            participants: vec![uid("u2")].into(),
            started: 0,
            created_by: Some(uid("u2")),
            is_dm: false,
            webinar: None,
            thread: None,
            invited: invited.iter().map(|u| uid(u)).collect(),
            declined: declined.iter().map(|u| uid(u)).collect(),
        }));
    cx.run_until_parked();
}

fn toast_titles(cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| {
        components::Toasts::target(cx)
            .map(|t| {
                t.read(cx)
                    .visible()
                    .iter()
                    .map(|s| s.title.to_string())
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn invite_dialog(cx: &mut TestAppContext) -> Option<Entity<components::InviteDialog>> {
    cx.update(|cx| {
        let h = cx.global::<CallManagerHandle>().0.read(cx).video_window()?;
        h.update(cx, |w, _, _| w.invite_dialog()).ok().flatten()
    })
}

#[gpui::test]
async fn add_people_is_offered_only_where_the_provider_can_ring(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    let vcx = window_context(cx);
    assert!(vcx.debug_bounds("call-bar-add-people").is_none());
}

#[gpui::test]
async fn add_people_rings_the_people_picked_and_nobody_in_the_call_is_offered(
    cx: &mut TestAppContext,
) {
    let r = setup_with(cx, ringing_caps());
    join(&r, cx);
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    let vcx = window_context(cx);
    click(vcx, "call-bar-add-people");
    let dialog = invite_dialog(&mut vcx.cx).expect("the picker opens");
    let offered: Vec<_> =
        dialog.read_with(vcx, |d, _| d.shown().iter().map(|r| r.id.clone()).collect());
    // Ada is in the call and the user is the caller: only Cleo is offered.
    assert_eq!(offered, [uid("u3")]);

    dialog.update(vcx, |d, cx| {
        d.toggle(&uid("u3"), cx);
        d.submit(cx);
    });
    vcx.run_until_parked();
    assert!(invite_dialog(&mut vcx.cx).is_none(), "the picker closes");
    let rang: Vec<_> = r
        .provider
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            domain::test_support::Call::InviteToLiveCall { users, id, .. } => Some((id, users)),
            _ => None,
        })
        .collect();
    assert_eq!(rang, [(LiveCallId(Arc::from("H-C1")), vec![uid("u3")])]);
}

/// This client rang `users` into the running call (what a successful invite reports).
fn note_rung(users: &[&str], cx: &mut TestAppContext) {
    cx.update(|cx| {
        let m = cx.global::<CallManagerHandle>().0.clone();
        let key = m.read(cx).call_key(cx).expect("a running call");
        let users: Vec<_> = users.iter().map(|u| uid(u)).collect();
        m.update(cx, |m, cx| m.note_rung(key, &users, cx));
    });
    cx.run_until_parked();
}

#[gpui::test]
async fn the_window_says_ringing_and_declined_and_a_decline_is_told_once(cx: &mut TestAppContext) {
    let r = setup_with(cx, ringing_caps());
    join(&r, cx);
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    note_rung(&["u3"], cx);
    {
        let vcx = window_context(cx);
        assert!(vcx.debug_bounds("call-bar-pending").is_none());
    }
    rung(&r, &["u3"], &[], cx);
    assert!(toast_titles(cx).is_empty(), "ringing is not news");
    {
        let vcx = window_context(cx);
        assert!(vcx.debug_bounds("call-bar-pending").is_some());
    }

    rung(&r, &["u3"], &["u3"], cx);
    assert_eq!(toast_titles(cx), ["Cleo declined the call"]);
    // The same list again tells nothing new.
    rung(&r, &["u3"], &["u3"], cx);
    assert_eq!(toast_titles(cx), ["Cleo declined the call"]);
}

#[gpui::test]
async fn people_someone_else_rang_are_not_listed_and_their_declines_are_not_told(
    cx: &mut TestAppContext,
) {
    let r = setup_with(cx, ringing_caps());
    join(&r, cx);
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    // Cleo was rung from another client, not from this one.
    rung(&r, &["u3"], &[], cx);
    {
        let vcx = window_context(cx);
        assert!(vcx.debug_bounds("call-bar-pending").is_none());
    }
    rung(&r, &["u3"], &["u3"], cx);
    assert!(toast_titles(cx).is_empty(), "{:?}", toast_titles(cx));
}

#[gpui::test]
async fn an_invite_the_provider_refuses_shows_who_and_why_in_a_toast(cx: &mut TestAppContext) {
    let r = setup_with(cx, ringing_caps());
    join(&r, cx);
    // Ada is already in the call: the fake refuses her, as a provider refuses a person.
    r.session.update(cx, |s, cx| {
        s.invite_to_live_call(cid("C1"), vec![uid("u2")], cx)
    });
    cx.run_until_parked();
    let titles = toast_titles(cx);
    assert_eq!(titles.len(), 1, "{titles:?}");
    assert!(
        titles[0].starts_with("That did not work: Ada: not allowed: "),
        "{titles:?}"
    );
}

fn any_tile_marked(vcx: &mut gpui::VisualTestContext, what: &str) -> bool {
    (0..5).any(|i| {
        vcx.debug_bounds(Box::leak(format!("video-tile-{i}-{what}").into_boxed_str()))
            .is_some()
    })
}

#[gpui::test]
async fn the_call_windows_hand_and_react_controls_reach_the_engine(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    let vcx = window_context(cx);
    click(vcx, "call-bar-hand");
    assert_eq!(*r.engine.0.hands.lock().unwrap(), vec![true]);
    assert!(cx.update(|cx| manager(cx).hand_up()));
    let vcx = window_context(cx);
    click(vcx, "call-bar-hand");
    assert_eq!(*r.engine.0.hands.lock().unwrap(), vec![true, false]);

    let vcx = window_context(cx);
    click(vcx, "call-bar-react");
    assert!(vcx.debug_bounds("call-bar-reaction-menu").is_some());
    click(vcx, "call-bar-reaction-3");
    assert_eq!(*r.engine.0.reactions.lock().unwrap(), vec!["tada"]);
    assert!(vcx.debug_bounds("call-bar-reaction-menu").is_none());
}

#[gpui::test]
async fn a_call_without_gestures_has_no_hand_or_react_controls(cx: &mut TestAppContext) {
    let r = setup(cx);
    r.provider.set_native_call_gestures(false);
    join(&r, cx);
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    let vcx = window_context(cx);
    assert!(
        vcx.debug_bounds("call-bar-mute").is_some() || vcx.debug_bounds("call-bar-leave").is_some()
    );
    assert!(vcx.debug_bounds("call-bar-hand").is_none());
    assert!(vcx.debug_bounds("call-bar-react").is_none());
}

#[gpui::test]
async fn a_raised_hand_and_a_reaction_show_on_the_tiles(cx: &mut TestAppContext) {
    let r = setup(cx);
    join(&r, cx);
    r.engine.say(CallEvent::Participants(vec![
        attendee("a-me", "u1", false),
        attendee("a-ada", "u2", false),
    ]));
    r.engine.say(CallEvent::VideoStreams(streams(&["a-ada"])));
    cx.update(CallManager::show_window);
    cx.run_until_parked();
    let vcx = window_context(cx);
    assert!(!any_tile_marked(vcx, "hand") && !any_tile_marked(vcx, "reaction"));

    r.engine.say(CallEvent::Hand {
        attendee_id: "a-ada".into(),
        external_user_id: "u2".into(),
        up: true,
    });
    r.engine.say(CallEvent::Reaction {
        attendee_id: "a-ada".into(),
        external_user_id: "u2".into(),
        emoji: "heart".into(),
    });
    cx.run_until_parked();
    let vcx = window_context(cx);
    assert!(any_tile_marked(vcx, "hand"), "Ada's hand");
    assert!(any_tile_marked(vcx, "reaction"), "Ada's reaction");

    // Lowering the hand clears its badge at once.
    r.engine.say(CallEvent::Hand {
        attendee_id: "a-ada".into(),
        external_user_id: "u2".into(),
        up: false,
    });
    cx.run_until_parked();
    let vcx = window_context(cx);
    assert!(!any_tile_marked(vcx, "hand"));
}

#[gpui::test]
async fn all_unreads_actions_are_whole_without_a_call_in_english(cx: &mut TestAppContext) {
    unreads_actions_are_whole(cx, "en", false);
}

#[gpui::test]
async fn all_unreads_actions_are_whole_without_a_call_in_spanish(cx: &mut TestAppContext) {
    unreads_actions_are_whole(cx, "es", false);
}

#[gpui::test]
async fn all_unreads_actions_are_whole_without_a_call_in_catalan(cx: &mut TestAppContext) {
    unreads_actions_are_whole(cx, "ca", false);
}

/// What the header drops beside the pill in a narrow row, More offers: the
/// star, the people and another channel's live call.
#[gpui::test]
async fn more_offers_what_a_narrow_header_drops(cx: &mut TestAppContext) {
    use themes::metrics::{LAYOUT_WINDOW_MIN_HEIGHT, LAYOUT_WINDOW_MIN_WIDTH};
    let mut channel = conv("C1", "general");
    channel.member_count = Some(128);
    let app = boot_locale(cx, native_caps(), channel, "en");
    let mut other = conv("C2", "design");
    other.member_count = Some(128);
    app.provider.add_conversation(other);
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(app.provider.clone()));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    session.update(vcx, |s, cx| s.open(cid("C1"), cx));
    draw(vcx);
    join_session(&app.provider, &session, &app.engine, None, vcx);
    app.provider
        .push(domain::ProviderEvent::LiveCallUpdated(LiveCall {
            id: LiveCallId(Arc::from("H-C2")),
            conversation: cid("C2"),
            participants: vec![uid("u3")].into(),
            started: 0,
            created_by: Some(uid("u3")),
            is_dm: false,
            webinar: None,
            thread: None,
            invited: Default::default(),
            declined: Default::default(),
        }));
    session.update(vcx, |s, cx| s.open(cid("C2"), cx));
    vcx.run_until_parked();

    // Wide: the header has them, and More does not repeat them.
    vcx.simulate_resize(gpui::size(gpui::px(1500.0), LAYOUT_WINDOW_MIN_HEIGHT));
    draw(vcx);
    click(vcx, "header-more");
    draw(vcx);
    assert!(vcx.debug_bounds("notify-extra-1").is_some(), "pop out");
    assert!(vcx.debug_bounds("notify-extra-2").is_none(), "no repeats");
    vcx.simulate_keystrokes("escape");

    vcx.simulate_resize(gpui::size(
        LAYOUT_WINDOW_MIN_WIDTH,
        LAYOUT_WINDOW_MIN_HEIGHT,
    ));
    draw(vcx);
    for id in ["header-star", "header-members", "header-live-call"] {
        assert!(vcx.debug_bounds(id).is_none(), "{id} is dropped");
    }
    // Details, pop out, then star, members and Join.
    click(vcx, "header-more");
    draw(vcx);
    assert!(vcx.debug_bounds("notify-extra-4").is_some(), "Join");
    click(vcx, "notify-extra-2");
    assert!(
        session.read_with(vcx, |s, _| s.is_starred(&cid("C2"))),
        "star"
    );
    draw(vcx);
    click(vcx, "header-more");
    draw(vcx);
    click(vcx, "notify-extra-3");
    draw(vcx);
    assert!(
        vcx.debug_bounds("details-members-search").is_some(),
        "members"
    );
    // Join, last: it leaves the call of `C1` for the one of `C2`.
    draw(vcx);
    click(vcx, "header-more");
    draw(vcx);
    click(vcx, "notify-extra-4");
    draw(vcx);
    assert_eq!(app.engine.0.joins.load(Ordering::SeqCst), 2, "Join");
}

/// The profile of a direct message's peer, dropped from a tight header, opens
/// from More.
#[gpui::test]
async fn more_opens_the_profile_a_narrow_header_drops(cx: &mut TestAppContext) {
    use themes::metrics::{LAYOUT_WINDOW_MIN_HEIGHT, LAYOUT_WINDOW_MIN_WIDTH};
    let app = boot(cx, native_caps());
    let mut dm = conv("D1", "Ada");
    dm.kind = domain::ConversationKind::Direct;
    dm.peer = Some(uid("u2"));
    app.provider.add_conversation(dm);
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(app.provider.clone()));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    session.update(vcx, |s, cx| s.open(cid("C1"), cx));
    draw(vcx);
    join_session(&app.provider, &session, &app.engine, None, vcx);
    session.update(vcx, |s, cx| s.open(cid("D1"), cx));
    vcx.simulate_resize(gpui::size(
        LAYOUT_WINDOW_MIN_WIDTH,
        LAYOUT_WINDOW_MIN_HEIGHT,
    ));
    draw(vcx);
    assert!(vcx.debug_bounds("side-panel").is_none(), "no panel yet");
    click(vcx, "header-more");
    draw(vcx);
    // The profile is More's last extra entry.
    let last = (0..12)
        .map(|i| &*Box::leak(format!("notify-extra-{i}").into_boxed_str()))
        .filter(|id| vcx.debug_bounds(id).is_some())
        .last()
        .expect("extra entries");
    click(vcx, last);
    draw(vcx);
    assert!(vcx.debug_bounds("side-panel").is_some(), "the profile");
}

#[gpui::test]
async fn a_lost_device_shows_at_every_width(cx: &mut TestAppContext) {
    sweep(cx, Shown::Lost, "es");
}

#[gpui::test]
async fn a_lost_device_while_connecting_shows_at_every_width(cx: &mut TestAppContext) {
    sweep(cx, Shown::ConnectingLost, "ca");
}

/// Pictures in the call window (its chat's files) load through the workspace
/// of the call, not the one the main window shows.
#[gpui::test]
async fn the_call_window_loads_pictures_through_the_calls_workspace(cx: &mut TestAppContext) {
    let providers: Vec<_> = ["w1", "w2"]
        .iter()
        .map(|id| {
            let p = Arc::new(FakeProvider::new(id, uid("u1")).with_capabilities(native_caps()));
            p.add_conversation(conv("C1", "general"));
            p.add_member(member("u1", "Me"));
            p.add_member(member("u2", "Ada"));
            p
        })
        .collect();
    let e = crate::support::env_with(
        cx,
        r#"{ "locale": "en", "calls": { "join_with": "native" } }"#,
        providers,
    );
    let engine = FakeEngine::default();
    let native = engine.clone();
    cx.update(|cx| {
        cx.set_app_identity("com.justparla.parla", "Parla");
        Notifications::new(Rc::new(GpuiNotifier::new())).install(cx);
        Ringer::new(Rc::new(Silent), cx).install(cx);
        CallManager::install(Box::new(Fake::default()), cx)
            .update(cx, |m, _| m.set_native_engine(Some(Arc::new(native))));
    });
    let w = crate::support::workspaces(cx, &e);
    cx.update(|cx| cx.set_global(parla::workspaces::WorkspacesHandle(w.clone())));
    let active = e.providers[0].workspace().clone();
    let calling = e.providers[1].workspace().clone();
    w.update(cx, |w, cx| w.activate(&active, cx));
    cx.update(|cx| {
        cx.global_mut::<media::ImageCaches>()
            .set_active(Some(active.clone()))
    });
    let session = w.read_with(cx, |w, _| w.session(&calling).unwrap());
    join_session(&e.providers[1], &session, &engine, None, cx);

    cx.update(CallManager::toggle_video_window);
    cx.run_until_parked();
    let window = cx
        .update(|cx| cx.global::<CallManagerHandle>().0.read(cx).video_window())
        .expect("the call window")
        .window_id();
    cx.update(|cx| {
        let caches = cx.global::<media::ImageCaches>();
        assert_eq!(caches.workspace_for(Some(window)), Some(&calling));
        assert!(caches.cache(&calling).is_some(), "the call's cache");
    });

    // Closing the window drops its binding.
    cx.update(CallManager::toggle_video_window);
    cx.run_until_parked();
    cx.update(|cx| {
        let caches = cx.global::<media::ImageCaches>();
        assert_eq!(caches.workspace_for(Some(window)), Some(&active));
    });
}

/// Joins a call in an app with the chosen UI font, then opens a window with
/// `open` and reads the fonts of its text.
fn call_window_draws_the_chosen_font(open: fn(&mut gpui::App)) {
    let (mut cx, fonts) = crate::support::fonts::app();
    let r = setup(&mut cx);
    std::fs::write(
        r._dir.path().join("settings.json"),
        format!(
            r#"{{ "calls": {{ "join_with": "native" }}, {} }}"#,
            crate::window_fonts::CHOSEN_UI
        ),
    )
    .unwrap();
    cx.update(|cx| parla::handle_change(cx, settings::ChangedFile::Settings));
    join(&r, &mut cx);
    fonts.forget();
    cx.update(open);
    crate::support::fonts::draw(&mut cx);
    fonts.assert_chosen();
}

#[test]
fn the_call_window_draws_text_in_the_chosen_ui_font() {
    call_window_draws_the_chosen_font(CallManager::show_window);
}

#[test]
fn the_mini_call_window_draws_text_in_the_chosen_ui_font() {
    call_window_draws_the_chosen_font(CallManager::show_mini_window);
}
