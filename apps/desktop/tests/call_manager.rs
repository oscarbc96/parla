//! `CallManager`: Join through the ladder, against `FakeProvider` and a fake
//! helper spawner (in-memory pipes). No real process, no real window.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::support::call_fake::{Fake, Silent};
use components::{CallBarPhase, LiveCallHere, VideoControl};
use domain::test_support::{FakeProvider, cid, conv, member, uid};
use domain::{
    CallSurface, Capabilities, ChatProvider, ConversationKind, LiveCall, LiveCallId, ProviderEvent,
    SecretText,
};
use gpui::{AppContext as _, Entity, SharedString, TestAppContext};
use parla::call_manager::{CallManager, CallManagerHandle};
use parla::notifications::{GpuiNotifier, Notifications};
use parla::ringer::Ringer;
use parla::session::WorkspaceSession;
use settings::ConfigPaths;
use store::{MemoryStore, Store};

mod call_dock;

fn caps() -> Capabilities {
    Capabilities {
        live_calls: true,
        call_surface: true,
        ..Default::default()
    }
}

fn init(cx: &mut TestAppContext, join_with: &str, window_ok: bool) -> (tempfile::TempDir, Fake) {
    init_calls(cx, &format!(r#""join_with": "{join_with}""#), window_ok)
}

/// `calls` is the body of the settings file's `calls` object.
fn init_calls(cx: &mut TestAppContext, calls: &str, window_ok: bool) -> (tempfile::TempDir, Fake) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    std::fs::write(
        &paths.settings,
        format!(r#"{{ "locale": "en", "calls": {{ {calls} }} }}"#),
    )
    .unwrap();
    let fake = Fake::default();
    let f = fake.clone();
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        cx.set_app_identity("com.justparla.parla", "Parla");
        Notifications::new(Rc::new(GpuiNotifier::new())).install(cx);
        Ringer::new(Rc::new(Silent), cx).install(cx);
        CallManager::install(Box::new(f), cx).update(cx, |m, _| m.set_window_supported(window_ok));
    });
    (dir, fake)
}

fn surface() -> Result<CallSurface, domain::ProviderError> {
    Ok(CallSurface {
        url: Arc::from("https://app.example.test/h"),
        title: Arc::from("Call"),
        cookies: vec![domain::SurfaceCookie {
            name: Arc::from("d"),
            value: SecretText::new("sekrit-value"),
            domain: Arc::from(".example.test"),
            path: Arc::from("/"),
            secure: true,
            http_only: true,
        }],
        allowed_host_suffixes: Arc::from([Arc::from("example.test")]),
        signed_out_paths: Arc::from([Arc::from("/signin")]),
        user_agent: None,
    })
}

fn session(
    cx: &mut TestAppContext,
    ws: &str,
    caps: Capabilities,
) -> (Arc<FakeProvider>, Entity<WorkspaceSession>) {
    let provider = Arc::new(FakeProvider::new(ws, uid("u1")).with_capabilities(caps));
    provider.set_call_surface(surface);
    provider.add_conversation(conv("C1", "general"));
    let mut dm = conv("D1", "dm");
    dm.kind = ConversationKind::Direct;
    provider.add_conversation(dm);
    provider.add_member(member("u1", "Me"));
    provider.add_member(member("u2", "Ada"));
    let p: Arc<dyn ChatProvider> = provider.clone();
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let s = cx.new(|cx| WorkspaceSession::new(p, st, cx));
    cx.run_until_parked();
    (provider, s)
}

fn live_call(p: &FakeProvider, c: &str, with_me: bool) {
    let mut who = vec![uid("u2")];
    if with_me {
        who.push(uid("u1"));
    }
    p.push(ProviderEvent::LiveCallUpdated(LiveCall {
        id: LiveCallId(Arc::from(format!("H-{c}"))),
        conversation: cid(c),
        participants: who.into(),
        started: 0,
        created_by: Some(uid("u2")),
        is_dm: false,
        webinar: None,
        thread: None,
        invited: Default::default(),
        declined: Default::default(),
    }));
}

fn join(s: &Entity<WorkspaceSession>, c: &str, cx: &mut TestAppContext) {
    s.update(cx, |s, cx| {
        components::LiveCallSource::join_live_call(s, cid(c), cx)
    });
    cx.run_until_parked();
}

fn setup(cx: &mut TestAppContext, join_with: &str, window_ok: bool) -> Rig {
    let (dir, fake) = init(cx, join_with, window_ok);
    let (provider, session) = session(cx, "w1", caps());
    live_call(&provider, "C1", false);
    cx.run_until_parked();
    Rig {
        _dir: dir,
        fake,
        provider,
        session,
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    fake: Fake,
    provider: Arc<FakeProvider>,
    session: Entity<WorkspaceSession>,
}

fn phase(cx: &mut TestAppContext) -> Option<CallBarPhase> {
    cx.update(|cx| {
        cx.global::<CallManagerHandle>()
            .0
            .read(cx)
            .bar_model(cx)
            .map(|m| m.phase)
    })
}

#[gpui::test]
async fn join_with_window_opens_call_window(cx: &mut TestAppContext) {
    let r = setup(cx, "window", true);
    join(&r.session, "C1", cx);
    assert_eq!(r.fake.spawns(), 1);
    assert_eq!(cx.opened_url(), None);
    let lines = r.fake.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
}

#[gpui::test]
async fn join_with_browser_never_spawns(cx: &mut TestAppContext) {
    let r = setup(cx, "browser", true);
    join(&r.session, "C1", cx);
    assert_eq!(r.fake.spawns(), 0);
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://fake.example.test/live-call/C1")
    );
}

#[gpui::test]
async fn unsupported_platform_uses_browser(cx: &mut TestAppContext) {
    let r = setup(cx, "window", false);
    join(&r.session, "C1", cx);
    assert_eq!(r.fake.spawns(), 0);
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://fake.example.test/live-call/C1")
    );
}

#[gpui::test]
async fn no_capability_uses_browser(cx: &mut TestAppContext) {
    let (_d, fake) = init(cx, "window", true);
    let (p, s) = session(
        cx,
        "w1",
        Capabilities {
            live_calls: true,
            ..Default::default()
        },
    );
    live_call(&p, "C1", false);
    cx.run_until_parked();
    join(&s, "C1", cx);
    assert_eq!(fake.spawns(), 0);
    assert!(cx.opened_url().is_some());
}

#[gpui::test]
async fn window_failure_opens_browser_once_with_toast(cx: &mut TestAppContext) {
    let r = setup(cx, "window", true);
    r.fake.fail_next_spawn();
    join(&r.session, "C1", cx);
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://fake.example.test/live-call/C1")
    );
    let notice = cx.read(crate::support::newest_toast);
    assert!(notice.is_some());
    assert_eq!(phase(cx), None, "the failed call is over");
}

#[gpui::test]
async fn ring_join_opens_call_window(cx: &mut TestAppContext) {
    let (_d, fake) = init(cx, "window", true);
    let (p, s) = session(cx, "w1", caps());
    p.push(ProviderEvent::LiveCallRing {
        conversation: cid("D1"),
        live_call: LiveCallId(Arc::from("H1")),
        from: uid("u2"),
    });
    cx.run_until_parked();
    assert!(cx.update(|cx| cx.global::<Ringer>().active().is_some()));
    cx.update(Ringer::join);
    cx.run_until_parked();
    assert_eq!(fake.spawns(), 1);
    assert_eq!(cx.opened_url(), None);
    assert!(cx.update(|cx| cx.global::<Ringer>().active().is_none()));
    assert!(s.read_with(cx, |s, _| s.state().ring.is_none()));
}

#[gpui::test]
async fn ring_during_call_is_missed_only(cx: &mut TestAppContext) {
    let r = setup(cx, "window", true);
    join(&r.session, "C1", cx);
    assert_eq!(phase(cx), Some(CallBarPhase::Loading));
    r.provider.push(ProviderEvent::LiveCallRing {
        conversation: cid("D1"),
        live_call: LiveCallId(Arc::from("H9")),
        from: uid("u2"),
    });
    cx.run_until_parked();
    assert!(cx.update(|cx| cx.global::<Ringer>().active().is_none()));
    assert!(!cx.update(|cx| cx.global::<Ringer>().banner(cx).is_some()));
    let missed = cx
        .delivered_system_notifications()
        .into_iter()
        .filter(|n| n.title.contains("Missed"))
        .count();
    assert_eq!(missed, 1);
}

#[gpui::test]
async fn second_workspace_join_asks(cx: &mut TestAppContext) {
    let r = setup(cx, "window", true);
    let (p2, s2) = session(cx, "w2", caps());
    live_call(&p2, "C1", false);
    cx.run_until_parked();
    cx.add_empty_window();
    join(&r.session, "C1", cx);
    r.fake.live();
    cx.run_until_parked();
    assert_eq!(phase(cx), Some(CallBarPhase::Live));

    join(&s2, "C1", cx);
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Stay");
    cx.run_until_parked();
    assert_eq!(r.fake.spawns(), 1);
    assert_eq!(phase(cx), Some(CallBarPhase::Live));

    join(&s2, "C1", cx);
    cx.simulate_prompt_answer("Leave and join");
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert_eq!(r.fake.spawns(), 2, "the second workspace's call started");
    assert!(r.fake.kills() >= 1);
}

#[gpui::test]
async fn provider_end_closes_window(cx: &mut TestAppContext) {
    let r = setup(cx, "window", true);
    join(&r.session, "C1", cx);
    r.fake.live();
    cx.run_until_parked();
    assert_eq!(phase(cx), Some(CallBarPhase::Live));
    r.provider.push(ProviderEvent::LiveCallEnded {
        conversation: cid("C1"),
        id: LiveCallId(Arc::from("H-C1")),
        ended: 0,
    });
    cx.run_until_parked();
    assert!(
        r.fake.lines().iter().any(|l| l.contains("leave")),
        "{:?}",
        r.fake.lines()
    );
}

#[gpui::test]
async fn quit_ends_call(cx: &mut TestAppContext) {
    let r = setup(cx, "window", true);
    join(&r.session, "C1", cx);
    r.fake.live();
    cx.run_until_parked();
    cx.update(|cx| cx.global::<CallManagerHandle>().0.clone())
        .update(cx, |m, _| m.shutdown());
    cx.run_until_parked();
    assert_eq!(r.fake.kills(), 1);
    assert_eq!(phase(cx), None);
}

#[gpui::test]
async fn bar_model_follows_the_call(cx: &mut TestAppContext) {
    let r = setup(cx, "window", true);
    assert_eq!(phase(cx), None);
    join(&r.session, "C1", cx);
    r.fake.live();
    cx.run_until_parked();
    let m = cx.update(|cx| {
        cx.global::<CallManagerHandle>()
            .0
            .read(cx)
            .bar_model(cx)
            .unwrap()
    });
    assert_eq!(m.phase, CallBarPhase::Live);
    assert_eq!(m.title.as_ref(), "general");
    // The live_call's start drives the bar's elapsed time; a channel's live_call
    // reads "#general call"; the main window's bar is not the call window's
    // control row.
    assert_eq!(m.started, Some(0));
    assert!(m.channel);
    assert!(!m.in_window);
    assert_eq!(m.participants, 1);
    assert!(!m.load_slow);
    assert!(!m.screen_share_unavailable);
    // The conversation of the running call offers no Start or Join.
    let in_call = |c: &str, cx: &mut TestAppContext| {
        cx.update(|cx| {
            cx.global::<CallManagerHandle>().0.read(cx).in_call_for(
                &settings::WorkspaceKey::new("fake", "w1"),
                &cid(c),
                cx,
            )
        })
    };
    assert!(in_call("C1", cx));
    assert!(!in_call("C2", cx));
}

// Native audio rung: a fake engine, so no devices and no network.

use calls::frames::{LocalVideoState, TileKey, VideoFrames, VideoKind};
use calls::native::{CallEvent, CallEvents, DeviceChange, Participant, RemoteVideo};
use components::DevicePanel;
use domain::NativeCallJoin;
use domain::test_support::Op;
use parla::call_manager::{CallDevices, NativeEngine, NativeHandle};

#[derive(Default)]
struct EngineState {
    tx: Mutex<Option<calls::native::EventSender>>,
    mutes: Mutex<Vec<bool>>,
    joins: AtomicUsize,
    leaves: AtomicUsize,
    /// How many engines had been stopped when each join started.
    leaves_at_join: Mutex<Vec<usize>>,
    /// The devices each join asked for.
    joined_with: Mutex<Vec<CallDevices>>,
    /// Microphones the fake reports as connected; `None` is the default list.
    inputs: Mutex<Option<Vec<String>>>,
    /// Each reopen: the devices, and whether input and output reopened.
    reopens: Mutex<Vec<(CallDevices, bool, bool)>>,
    /// The call sends and receives video.
    video: AtomicBool,
    /// The call has video but no camera (screen only, as on Linux).
    no_camera: AtomicBool,
    /// The system shows its own share dialog: no in-app picker.
    system_dialog: AtomicBool,
    /// Each camera or screen start (true) or stop asked of the engine.
    video_asks: Mutex<Vec<(VideoKind, bool)>>,
    /// The frame slots of the call being run.
    frames: Mutex<Option<Arc<VideoFrames>>>,
    /// Each screen share started from the picker.
    shares: Mutex<Vec<components::ShareChoice>>,
    /// The camera each camera start asked for (`None`: the system default).
    cameras: Mutex<Vec<Option<String>>>,
    /// The connected cameras, when a test changes them.
    camera_list: Mutex<Option<Vec<String>>>,
    /// Each hand request asked of the engine.
    hands: Mutex<Vec<bool>>,
    /// Each reaction asked of the engine.
    reactions: Mutex<Vec<String>>,
    thumbnail_rounds: Mutex<Vec<Vec<components::ShareSource>>>,
    /// The cancel flag each round was given.
    thumbnail_cancels: Mutex<Vec<Arc<AtomicBool>>>,
    /// The next round waits for this (a slow system).
    thumbnail_gate: Mutex<Option<futures::channel::oneshot::Receiver<()>>>,
    /// The next round takes no still (a passing failure).
    thumbnails_fail_once: AtomicBool,
    /// A display share films Parla's windows whatever the option says.
    display_shows_parla: AtomicBool,
}

#[derive(Clone, Default)]
struct FakeEngine(Arc<EngineState>);

struct FakeHandle(Arc<EngineState>);

impl NativeHandle for FakeHandle {
    fn mute(&self, muted: bool) {
        self.0.mutes.lock().unwrap().push(muted);
    }
    fn reopen(&self, devices: &CallDevices, input: bool, output: bool) {
        self.0
            .reopens
            .lock()
            .unwrap()
            .push((devices.clone(), input, output));
    }
    fn leave(self: Box<Self>) {
        self.0.leaves.fetch_add(1, Ordering::SeqCst);
    }
    fn video(&self) -> bool {
        self.0.video.load(Ordering::SeqCst)
    }
    fn camera(&self) -> bool {
        self.video() && !self.0.no_camera.load(Ordering::SeqCst)
    }
    fn system_share_dialog(&self) -> bool {
        self.0.system_dialog.load(Ordering::SeqCst)
    }
    fn frames(&self) -> Option<Arc<VideoFrames>> {
        self.0.frames.lock().unwrap().clone()
    }
    fn set_video(&self, kind: VideoKind, on: bool, devices: &CallDevices) {
        self.0.video_asks.lock().unwrap().push((kind, on));
        if kind == VideoKind::Camera && on {
            self.0.cameras.lock().unwrap().push(devices.camera.clone());
        }
    }
    fn set_hand(&self, up: bool) {
        self.0.hands.lock().unwrap().push(up);
    }
    fn send_reaction(&self, shortcode: &str) {
        self.0.reactions.lock().unwrap().push(shortcode.into());
    }
    fn share_screen(&self, choice: components::ShareChoice) {
        self.0.shares.lock().unwrap().push(choice);
        self.0
            .video_asks
            .lock()
            .unwrap()
            .push((VideoKind::Screen, true));
    }
}

impl NativeEngine for FakeEngine {
    fn join(
        &self,
        _: NativeCallJoin,
        devices: &CallDevices,
    ) -> (Box<dyn NativeHandle>, CallEvents) {
        self.0.joins.fetch_add(1, Ordering::SeqCst);
        let stopped = self.0.leaves.load(Ordering::SeqCst);
        self.0.leaves_at_join.lock().unwrap().push(stopped);
        self.0.joined_with.lock().unwrap().push(devices.clone());
        let (tx, rx) = calls::native::call_events();
        *self.0.tx.lock().unwrap() = Some(tx);
        *self.0.frames.lock().unwrap() = Some(Arc::new(VideoFrames::default()));
        (Box::new(FakeHandle(self.0.clone())), rx)
    }
    fn camera_names(&self) -> Vec<String> {
        let cameras = self.0.camera_list.lock().unwrap().clone();
        cameras.unwrap_or_else(|| vec!["FaceTime HD Camera".into(), "USB Camera".into()])
    }
    fn device_names(&self) -> (Vec<String>, Vec<String>) {
        let inputs = self.0.inputs.lock().unwrap().clone();
        (
            inputs.unwrap_or_else(|| vec!["Built-in Microphone".into(), "USB Mic".into()]),
            vec!["Built-in Speakers".into()],
        )
    }
    fn share_thumbnails(
        &self,
        sources: &[components::ShareSource],
        cancel: &Arc<AtomicBool>,
    ) -> parla::call_manager::ThumbnailRound {
        self.0
            .thumbnail_rounds
            .lock()
            .unwrap()
            .push(sources.to_vec());
        self.0
            .thumbnail_cancels
            .lock()
            .unwrap()
            .push(cancel.clone());
        let gate = self.0.thumbnail_gate.lock().unwrap().take();
        let stills: Vec<_> = if self.0.thumbnails_fail_once.swap(false, Ordering::SeqCst) {
            Vec::new()
        } else {
            sources
                .iter()
                .map(|s| {
                    (
                        *s,
                        components::ShareThumbnail {
                            width: 2,
                            height: 2,
                            bgra: vec![255; 16],
                        },
                    )
                })
                .collect()
        };
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            stills
        })
    }
    fn display_share_shows_parla(&self) -> bool {
        self.0.display_shows_parla.load(Ordering::SeqCst)
    }
    fn share_sources(
        &self,
    ) -> Option<(Vec<components::ShareDisplay>, Vec<components::ShareWindow>)> {
        Some((
            vec![
                components::ShareDisplay {
                    id: 2,
                    width: 2560,
                    height: 1440,
                    main: false,
                },
                components::ShareDisplay {
                    id: 1,
                    width: 3024,
                    height: 1964,
                    main: true,
                },
            ],
            vec![components::ShareWindow {
                id: 7,
                app: "Editor".into(),
                title: "theme.rs".into(),
            }],
        ))
    }
}

impl FakeEngine {
    fn reopens(&self) -> Vec<(CallDevices, bool, bool)> {
        self.0.reopens.lock().unwrap().clone()
    }

    fn say(&self, e: CallEvent) {
        self.0.tx.lock().unwrap().as_ref().unwrap().send(e);
    }
}

fn native_caps() -> Capabilities {
    Capabilities {
        live_calls: true,
        call_surface: true,
        native_calls: true,
        ..Default::default()
    }
}

fn native_setup(cx: &mut TestAppContext, join_with: &str, window_ok: bool) -> (Rig, FakeEngine) {
    let (dir, fake) = init(cx, join_with, window_ok);
    let engine = FakeEngine::default();
    let e = engine.clone();
    cx.update(|cx| cx.global::<CallManagerHandle>().0.clone())
        .update(cx, |m, _| m.set_native_engine(Some(Arc::new(e))));
    let (provider, session) = session(cx, "w1", native_caps());
    live_call(&provider, "C1", false);
    cx.run_until_parked();
    (
        Rig {
            _dir: dir,
            fake,
            provider,
            session,
        },
        engine,
    )
}

fn bar(cx: &mut TestAppContext) -> Option<components::CallBarModel> {
    cx.update(|cx| cx.global::<CallManagerHandle>().0.read(cx).bar_model(cx))
}

fn attendee(id: &str, dropped: bool) -> Participant {
    Participant {
        attendee_id: id.into(),
        dropped,
        ..Default::default()
    }
}

#[gpui::test]
async fn native_join_is_connecting_then_live_and_muted_on_join(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    assert_eq!(r.fake.spawns(), 0, "no call window");
    assert_eq!(cx.opened_url(), None);
    assert_eq!(e.0.joins.load(Ordering::SeqCst), 1);
    let m = bar(cx).unwrap();
    assert_eq!(m.phase, CallBarPhase::Loading);
    assert!(!m.show_window);
    assert_eq!(*e.0.mutes.lock().unwrap(), vec![true], "mute_on_join");

    e.say(CallEvent::Connecting);
    e.say(CallEvent::Live);
    e.say(CallEvent::Participants(vec![
        attendee("a", false),
        attendee("b", false),
        attendee("c", true),
    ]));
    cx.run_until_parked();
    let m = bar(cx).unwrap();
    assert_eq!(m.phase, CallBarPhase::Live);
    assert_eq!(m.mic, components::MediaState::Muted);
    assert_eq!(m.participants, 2);

    e.say(CallEvent::Muted(false));
    cx.run_until_parked();
    assert_eq!(bar(cx).unwrap().mic, components::MediaState::Active);
}

/// Joins natively with `mute_on_join`, presses Mute while the join is still in
/// flight, then lets the join land.
fn mute_while_connecting(cx: &mut TestAppContext, mute_on_join: bool) -> FakeEngine {
    let (dir, _fake) = init_calls(
        cx,
        &format!(r#""join_with": "native", "mute_on_join": {mute_on_join}"#),
        true,
    );
    let engine = FakeEngine::default();
    let en = engine.clone();
    cx.update(|cx| cx.global::<CallManagerHandle>().0.clone())
        .update(cx, |m, _| m.set_native_engine(Some(Arc::new(en))));
    let (provider, session) = session(cx, "w1", native_caps());
    live_call(&provider, "C1", false);
    cx.run_until_parked();
    provider.hold(Op::NativeCallJoin);
    join(&session, "C1", cx);
    assert_eq!(engine.0.joins.load(Ordering::SeqCst), 0, "still connecting");
    cx.update(CallManager::toggle_mute);
    cx.run_until_parked();
    provider.release();
    cx.run_until_parked();
    assert_eq!(engine.0.joins.load(Ordering::SeqCst), 1);
    std::mem::forget(dir);
    engine
}

#[gpui::test]
async fn muting_while_connecting_keeps_the_mic_muted_when_the_join_lands(cx: &mut TestAppContext) {
    let e = mute_while_connecting(cx, false);
    assert_eq!(
        e.0.mutes.lock().unwrap().last(),
        Some(&true),
        "engine muted"
    );
    assert_eq!(bar(cx).unwrap().mic, components::MediaState::Muted);
}

#[gpui::test]
async fn unmuting_while_connecting_keeps_the_mic_live_when_the_join_lands(cx: &mut TestAppContext) {
    let e = mute_while_connecting(cx, true);
    assert_eq!(
        e.0.mutes.lock().unwrap().last(),
        Some(&false),
        "engine live"
    );
    assert_eq!(bar(cx).unwrap().mic, components::MediaState::Active);
}

#[gpui::test]
async fn native_mute_and_leave_go_to_the_handle(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    cx.update(CallManager::toggle_mute);
    cx.run_until_parked();
    assert_eq!(*e.0.mutes.lock().unwrap(), vec![true, false]);
    assert_eq!(bar(cx).unwrap().mic, components::MediaState::Active);

    cx.update(CallManager::leave);
    cx.run_until_parked();
    assert_eq!(e.0.leaves.load(Ordering::SeqCst), 1);
    assert!(bar(cx).is_none());
    assert!(
        r.provider
            .calls()
            .iter()
            .any(|c| matches!(c, domain::test_support::Call::LeaveLiveCall(_)))
    );
}

#[gpui::test]
async fn quit_leaves_a_native_call_and_tells_the_provider(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    let m = cx.update(|cx| cx.global::<CallManagerHandle>().0.clone());
    let quit = m.update(cx, |m, cx| m.quit(cx));
    quit.await;
    cx.run_until_parked();
    assert_eq!(e.0.leaves.load(Ordering::SeqCst), 1, "engine left");
    assert!(
        r.provider
            .calls()
            .iter()
            .any(|c| matches!(c, domain::test_support::Call::LeaveLiveCall(_))),
        "provider told the user left"
    );
}

#[gpui::test]
async fn quit_tells_the_provider_a_window_call_ended(cx: &mut TestAppContext) {
    let r = setup(cx, "window", true);
    join(&r.session, "C1", cx);
    r.fake.live();
    cx.run_until_parked();
    let m = cx.update(|cx| cx.global::<CallManagerHandle>().0.clone());
    let quit = m.update(cx, |m, cx| m.quit(cx));
    quit.await;
    cx.run_until_parked();
    assert_eq!(r.fake.kills(), 1);
    assert!(
        r.provider
            .calls()
            .iter()
            .any(|c| matches!(c, domain::test_support::Call::LeaveLiveCall(_)))
    );
}

#[gpui::test]
async fn native_left_event_ends_the_call(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    e.say(CallEvent::Left);
    cx.run_until_parked();
    assert!(bar(cx).is_none());
    assert_eq!(e.0.leaves.load(Ordering::SeqCst), 1, "engine stopped");
    assert_eq!(r.fake.spawns(), 0);
}

#[gpui::test]
async fn failure_before_media_falls_back_to_the_window(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Failed {
        before_media: true,
        reason: "ice".into(),
    });
    cx.run_until_parked();
    assert_eq!(r.fake.spawns(), 1, "the call window took over");
    assert_eq!(phase(cx), Some(CallBarPhase::Loading));
    assert!(bar(cx).unwrap().show_window);
    assert_eq!(e.0.leaves.load(Ordering::SeqCst), 1);
}

#[gpui::test]
async fn native_join_error_falls_back_to_the_window(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    r.provider
        .fail_next(Op::NativeCallJoin, domain::ProviderError::Unsupported);
    join(&r.session, "C1", cx);
    assert_eq!(e.0.joins.load(Ordering::SeqCst), 0);
    assert_eq!(r.fake.spawns(), 1);
}

#[gpui::test]
async fn native_failure_without_window_opens_the_browser(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", false);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Failed {
        before_media: true,
        reason: "ice".into(),
    });
    cx.run_until_parked();
    assert_eq!(r.fake.spawns(), 0);
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://fake.example.test/live-call/C1")
    );
    assert!(bar(cx).is_none());
    let notice = cx.read(crate::support::newest_toast);
    assert!(notice.is_some());
}

#[gpui::test]
async fn failure_after_media_is_an_error_without_fallback(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    e.say(CallEvent::Failed {
        before_media: false,
        reason: "dtls".into(),
    });
    cx.run_until_parked();
    assert_eq!(r.fake.spawns(), 0, "no fallback after media");
    assert_eq!(cx.opened_url(), None);
    assert!(bar(cx).is_none());
    let notice = cx.read(crate::support::newest_toast);
    assert!(notice.is_some());
}

#[gpui::test]
async fn missing_microphone_is_a_notice_and_the_call_goes_on(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    e.say(CallEvent::CaptureUnavailable("no device".into()));
    cx.run_until_parked();
    assert_eq!(bar(cx).unwrap().phase, CallBarPhase::Live);
    let notice = cx.read(crate::support::newest_toast);
    assert_eq!(notice.as_deref(), Some("call-native-no-mic"));
    let kind = cx.read(|cx| crate::support::toast_kind(cx, "call-native-no-mic"));
    assert_eq!(kind, Some(components::ToastKind::Error));
}

#[gpui::test]
async fn denied_microphone_is_a_notice_and_the_call_goes_on(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    e.say(CallEvent::CaptureDenied);
    cx.run_until_parked();
    assert_eq!(bar(cx).unwrap().phase, CallBarPhase::Live);
    let notice = cx.read(crate::support::newest_toast);
    assert_eq!(notice.as_deref(), Some("call-native-mic-denied"));
    let kind = cx.read(|cx| crate::support::toast_kind(cx, "call-native-mic-denied"));
    assert_eq!(kind, Some(components::ToastKind::Error));
}

/// The microphone and the speaker the pill is told are lost.
fn lost(cx: &mut TestAppContext) -> (Option<String>, Option<String>) {
    let m = bar(cx).unwrap();
    (
        m.mic_lost.map(|r| r.to_string()),
        m.speaker_lost.map(|r| r.to_string()),
    )
}

fn said(cx: &mut TestAppContext, key: &'static str) -> Option<String> {
    let text = i18n::LocalizedText::new("parla", key);
    Some(cx.read(|cx| i18n::gpui::localizer(cx).text(&text).into_owned()))
}

#[gpui::test]
async fn a_lost_microphone_stays_on_the_pill_until_a_device_is_picked(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    assert_eq!(lost(cx), (None, None));
    e.say(CallEvent::CaptureDenied);
    cx.run_until_parked();
    let denied = said(cx, "call-native-mic-denied");
    assert_eq!(lost(cx), (denied, None));
    cx.update(|cx| CallManager::pick_input(Some("USB Mic".into()), cx));
    cx.run_until_parked();
    assert_eq!(lost(cx), (None, None));
    e.say(CallEvent::CaptureUnavailable("no device".into()));
    cx.run_until_parked();
    let none = said(cx, "call-native-no-mic");
    assert_eq!(lost(cx), (none, None));
}

#[gpui::test]
async fn a_lost_speaker_stays_on_the_pill_until_the_default_moves(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    // One error past the reopen budget: the speaker is left closed.
    for _ in 0..10 {
        e.say(CallEvent::PlaybackError("gone".into()));
        cx.run_until_parked();
    }
    let gone = said(cx, "call-native-no-speaker");
    assert_eq!(lost(cx), (None, gone));
    cx.update(|cx| {
        let manager = cx.global::<CallManagerHandle>().0.clone();
        manager.update(cx, |m, cx| {
            let change = DeviceChange {
                default_output: true,
                ..Default::default()
            };
            m.audio_devices_changed(change, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(lost(cx), (None, None));
}

/// A failure still in flight from an earlier open arrives after the default
/// moved; the microphone that then opens clears it.
#[gpui::test]
async fn a_late_failure_is_cleared_by_the_microphone_that_opens(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    cx.update(|cx| {
        let manager = cx.global::<CallManagerHandle>().0.clone();
        manager.update(cx, |m, cx| {
            let change = DeviceChange {
                default_input: true,
                ..Default::default()
            };
            m.audio_devices_changed(change, cx);
        });
    });
    e.say(CallEvent::CaptureUnavailable("late".into()));
    e.say(CallEvent::CaptureOpened);
    cx.run_until_parked();
    assert_eq!(lost(cx), (None, None));
    // The same with no pick and no default change.
    e.say(CallEvent::CaptureUnavailable("gone".into()));
    cx.run_until_parked();
    assert_ne!(lost(cx), (None, None));
    e.say(CallEvent::CaptureOpened);
    cx.run_until_parked();
    assert_eq!(lost(cx), (None, None));
}

/// A microphone that opens and fails in a loop still stops at the budget.
#[gpui::test]
async fn an_opened_microphone_does_not_refill_the_reopen_budget(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    let before = e.reopens().len();
    for _ in 0..10 {
        e.say(CallEvent::CaptureError("gone".into()));
        cx.run_until_parked();
        e.say(CallEvent::CaptureOpened);
        cx.run_until_parked();
    }
    // MAX_REOPENS.
    assert_eq!(e.reopens().len() - before, 3);
    e.say(CallEvent::CaptureError("gone".into()));
    cx.run_until_parked();
    let none = said(cx, "call-native-no-mic");
    assert_eq!(lost(cx), (none, None));
}

#[gpui::test]
async fn other_settings_and_capability_skip_native(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "window", true);
    join(&r.session, "C1", cx);
    assert_eq!(e.0.joins.load(Ordering::SeqCst), 0);
    assert_eq!(r.fake.spawns(), 1);

    // The provider cannot do native calls: the window it is.
    let (_d, fake) = init(cx, "native", true);
    let (p, s) = session(cx, "w1", caps());
    live_call(&p, "C1", false);
    cx.run_until_parked();
    join(&s, "C1", cx);
    assert_eq!(fake.spawns(), 1);
}

#[gpui::test]
async fn live_call_end_closes_a_live_native_call(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    r.provider.push(ProviderEvent::LiveCallEnded {
        conversation: cid("C1"),
        id: LiveCallId(Arc::from("H-C1")),
        ended: 0,
    });
    cx.run_until_parked();
    assert!(bar(cx).is_none());
    assert_eq!(e.0.leaves.load(Ordering::SeqCst), 1);
}

fn end_live_call(r: &Rig) {
    r.provider.push(ProviderEvent::LiveCallEnded {
        conversation: cid("C1"),
        id: LiveCallId(Arc::from("H-C1")),
        ended: 0,
    });
}

fn leave_live_call_calls(r: &Rig) -> usize {
    r.provider
        .calls()
        .iter()
        .filter(|c| matches!(c, domain::test_support::Call::LeaveLiveCall(_)))
        .count()
}

#[gpui::test]
async fn live_call_end_while_connecting_closes_the_native_call_without_fallback(
    cx: &mut TestAppContext,
) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    assert_eq!(bar(cx).unwrap().phase, CallBarPhase::Loading);
    end_live_call(&r);
    cx.run_until_parked();
    assert!(bar(cx).is_none(), "the call is gone");
    assert_eq!(e.0.leaves.load(Ordering::SeqCst), 1);
    assert_eq!(r.fake.spawns(), 0, "no window fallback");
    assert_eq!(cx.opened_url(), None, "no browser fallback");
}

#[gpui::test]
async fn leaving_from_another_device_ends_a_native_call(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    // A stale list without this user does not end the call.
    live_call(&r.provider, "C1", false);
    cx.run_until_parked();
    assert!(bar(cx).is_some());
    // The user shows up, then vanishes: left from another device.
    live_call(&r.provider, "C1", true);
    cx.run_until_parked();
    assert!(bar(cx).is_some());
    live_call(&r.provider, "C1", false);
    cx.run_until_parked();
    assert!(bar(cx).is_none(), "the call ended");
    assert_eq!(e.0.leaves.load(Ordering::SeqCst), 1, "mic released");
}

#[gpui::test]
async fn failure_after_media_tells_the_provider_the_user_left(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    e.say(CallEvent::Failed {
        before_media: false,
        reason: "dtls".into(),
    });
    cx.run_until_parked();
    assert!(bar(cx).is_none());
    assert_eq!(leave_live_call_calls(&r), 1, "provider told the user left");
}

#[gpui::test]
async fn a_native_call_for_a_live_call_not_yet_in_state_survives_until_it_ends(
    cx: &mut TestAppContext,
) {
    let (r, e) = native_setup(cx, "native", true);
    // Starting a live_call: the provider's event for it has not arrived.
    end_live_call(&r);
    cx.run_until_parked();
    let calls = r
        .session
        .read_with(cx, |s, cx| s.settings(cx).calls.clone());
    let provider: Arc<dyn domain::ChatProvider> = r.provider.clone();
    let ws = provider.workspace().clone();
    manager(cx).update(cx, |m, cx| m.join(&ws, cid("C1"), provider, &calls, cx));
    cx.run_until_parked();
    assert_eq!(bar(cx).unwrap().phase, CallBarPhase::Loading);
    // An unrelated change with the live_call still absent.
    live_call(&r.provider, "C2", false);
    cx.run_until_parked();
    assert_eq!(
        bar(cx).unwrap().phase,
        CallBarPhase::Loading,
        "still joining"
    );
    // The live_call shows up, then ends.
    live_call(&r.provider, "C1", false);
    cx.run_until_parked();
    assert!(bar(cx).is_some());
    end_live_call(&r);
    cx.run_until_parked();
    assert!(bar(cx).is_none());
    assert_eq!(r.fake.spawns(), 0, "no window fallback");
    assert_eq!(cx.opened_url(), None, "no browser fallback");
    assert_eq!(e.0.leaves.load(Ordering::SeqCst), 1);
}

fn person(attendee: &str, user: &str) -> Participant {
    Participant {
        attendee_id: attendee.into(),
        external_user_id: user.into(),
        ..Default::default()
    }
}

fn devices(input: Option<&str>, output: Option<&str>) -> CallDevices {
    CallDevices {
        input: input.map(Into::into),
        output: output.map(Into::into),
        camera: None,
        openh264: true,
    }
}

fn manager(cx: &mut TestAppContext) -> Entity<CallManager> {
    cx.update(|cx| cx.global::<CallManagerHandle>().0.clone())
}

#[gpui::test]
async fn native_attendees_map_to_members_and_the_speaker_is_marked(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    e.say(CallEvent::Participants(vec![
        person("a-me", "u1"),
        person("a-ada", "u2"),
        person("a-x", "u9"),
    ]));
    cx.run_until_parked();
    let m = bar(cx).unwrap();
    assert_eq!(m.participants, 3);
    // Everyone but this user, by the member's name; an unknown one is
    // "Someone", never a raw id.
    let names: Vec<_> = m.people.iter().map(|p| p.name.to_string()).collect();
    assert_eq!(names, ["Ada", "Someone"]);
    assert!(m.people.iter().all(|p| !p.speaking));

    e.say(CallEvent::Speaking(vec!["a-ada".into()]));
    cx.run_until_parked();
    let m = bar(cx).unwrap();
    assert!(m.people[0].speaking);
    assert!(!m.people[1].speaking);
    let _ = r;
}

#[gpui::test]
async fn own_attendee_shows_no_people_whatever_its_external_id_looks_like(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    // The join's own attendee (the fake names it `attendee-<user>`), listed
    // with an external id that is not a bare user id, and the same user on
    // another device.
    e.say(CallEvent::Participants(vec![
        person("attendee-u1", "T0-u9-R0"),
        person("a-other-device", "u1"),
    ]));
    cx.run_until_parked();
    let m = bar(cx).unwrap();
    assert!(m.people.is_empty(), "no one else: {:?}", m.people.len());
}

#[gpui::test]
async fn a_joiner_unknown_to_the_members_is_looked_up_and_named(cx: &mut TestAppContext) {
    let (dir, fake) = init(cx, "native", true);
    let engine = FakeEngine::default();
    let en = engine.clone();
    cx.update(|cx| cx.global::<CallManagerHandle>().0.clone())
        .update(cx, |m, _| m.set_native_engine(Some(Arc::new(en))));
    let (provider, session) = session(
        cx,
        "w1",
        Capabilities {
            member_lookup: true,
            ..native_caps()
        },
    );
    provider.add_lookup_member(member("u7", "Grace"));
    live_call(&provider, "C1", false);
    cx.run_until_parked();
    join(&session, "C1", cx);
    engine.say(CallEvent::Live);
    engine.say(CallEvent::Participants(vec![
        person("attendee-u1", "u1"),
        person("a-grace", "u7"),
    ]));
    cx.run_until_parked();
    cx.run_until_parked();
    assert!(
        provider
            .calls()
            .iter()
            .any(|c| matches!(c, domain::test_support::Call::Members(ids) if ids == &[uid("u7")])),
        "the unknown attendee was looked up"
    );
    let names: Vec<_> = bar(cx)
        .unwrap()
        .people
        .iter()
        .map(|p| p.name.to_string())
        .collect();
    assert_eq!(names, ["Grace"]);
    let _ = (dir, fake);
}

#[gpui::test]
async fn a_share_offers_open_in_browser_on_the_native_bar(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    assert!(!bar(cx).unwrap().screen_share_unavailable);
    e.say(CallEvent::ScreenShare(true));
    cx.run_until_parked();
    assert!(bar(cx).unwrap().screen_share_unavailable);
    cx.update(CallManager::open_in_browser);
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://fake.example.test/live-call/C1")
    );
    e.say(CallEvent::ScreenShare(false));
    cx.run_until_parked();
    assert!(!bar(cx).unwrap().screen_share_unavailable);
}

#[gpui::test]
async fn stream_errors_reopen_the_failed_device(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    e.say(CallEvent::CaptureError("unplugged".into()));
    e.say(CallEvent::PlaybackError("unplugged".into()));
    cx.run_until_parked();
    assert_eq!(
        e.reopens(),
        [
            (devices(None, None), true, false),
            (devices(None, None), false, true)
        ]
    );
    // A reopened microphone is no failure: the call goes on without a notice.
    let notice = cx.read(crate::support::newest_toast);
    assert!(notice.is_none(), "{notice:?}");
}

#[gpui::test]
async fn a_failing_device_is_not_reopened_forever(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    for _ in 0..10 {
        e.say(CallEvent::CaptureError("broken".into()));
        // The next error follows the reopen it caused.
        cx.run_until_parked();
    }
    cx.run_until_parked();
    assert_eq!(e.reopens().len(), parla::call_manager::MAX_REOPENS);
    let notice = cx.read(crate::support::newest_toast);
    assert!(notice.is_some());
}

#[gpui::test]
async fn a_default_device_change_reopens_what_follows_the_default(cx: &mut TestAppContext) {
    let (dir, fake) = init_calls(cx, r#""input_device": "USB Mic""#, true);
    let engine = FakeEngine::default();
    let en = engine.clone();
    manager(cx).update(cx, |m, _| m.set_native_engine(Some(Arc::new(en))));
    let (provider, session) = session(cx, "w1", native_caps());
    live_call(&provider, "C1", false);
    cx.run_until_parked();
    join(&session, "C1", cx);
    assert_eq!(
        *engine.0.joined_with.lock().unwrap(),
        [devices(Some("USB Mic"), None)],
        "the join opens the chosen devices"
    );
    engine.say(CallEvent::Live);
    cx.run_until_parked();
    // AirPods connect: the default output moves; the chosen mic stays.
    manager(cx).update(cx, |m, cx| {
        m.audio_devices_changed(
            DeviceChange {
                default_input: true,
                default_output: true,
                list: false,
                cameras: false,
            },
            cx,
        )
    });
    assert_eq!(
        engine.reopens(),
        [(devices(Some("USB Mic"), None), false, true)]
    );
    let list = |cx: &mut TestAppContext| {
        manager(cx).update(cx, |m, cx| {
            m.audio_devices_changed(
                DeviceChange {
                    list: true,
                    ..Default::default()
                },
                cx,
            )
        });
        cx.run_until_parked();
    };
    // Another device plugged in: the chosen mic is still there, nothing
    // reopens.
    list(cx);
    assert_eq!(engine.reopens().len(), 1);
    // The chosen mic goes away, then comes back: each reopens the input.
    *engine.0.inputs.lock().unwrap() = Some(vec!["Built-in Microphone".into()]);
    list(cx);
    assert_eq!(
        engine.reopens().last(),
        Some(&(devices(Some("USB Mic"), None), true, false))
    );
    assert_eq!(engine.reopens().len(), 2);
    *engine.0.inputs.lock().unwrap() = None;
    list(cx);
    assert_eq!(engine.reopens().len(), 3);
    let _ = (dir, fake);
}

#[gpui::test]
async fn picking_a_device_saves_it_and_reopens_live(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    let menu = bar(cx)
        .unwrap()
        .devices
        .expect("native calls offer the picker");
    assert_eq!(menu.open, None);
    cx.update(|cx| CallManager::toggle_devices(DevicePanel::Audio, cx));
    cx.run_until_parked();
    let menu = bar(cx).unwrap().devices.unwrap();
    assert_eq!(menu.open, Some(DevicePanel::Audio));
    assert_eq!(menu.inputs, ["Built-in Microphone", "USB Mic"]);
    assert_eq!(menu.outputs, ["Built-in Speakers"]);

    // Escape or a click outside closes it without a pick.
    cx.update(CallManager::close_devices);
    cx.run_until_parked();
    assert_eq!(bar(cx).unwrap().devices.unwrap().open, None);
    assert!(e.reopens().is_empty());
    cx.update(|cx| CallManager::toggle_devices(DevicePanel::Audio, cx));
    cx.run_until_parked();

    cx.update(|cx| CallManager::pick_input(Some("USB Mic".into()), cx));
    cx.run_until_parked();
    let menu = bar(cx).unwrap().devices.unwrap();
    assert_eq!(menu.open, None, "a pick closes the picker");
    assert_eq!(menu.input.as_deref(), Some("USB Mic"));
    assert_eq!(e.reopens(), [(devices(Some("USB Mic"), None), true, false)]);
    let file = std::fs::read_to_string(ConfigPaths::at(r._dir.path()).settings).unwrap();
    let v: serde_json::Value = serde_json::from_str(&file).unwrap();
    assert_eq!(v["calls"]["input_device"], "USB Mic");

    // Back to the default: saved as null.
    cx.update(|cx| CallManager::pick_output(None, cx));
    cx.run_until_parked();
    let file = std::fs::read_to_string(ConfigPaths::at(r._dir.path()).settings).unwrap();
    let v: serde_json::Value = serde_json::from_str(&file).unwrap();
    assert!(v["calls"]["output_device"].is_null());
}

#[gpui::test]
async fn the_reopen_budget_survives_unrelated_device_changes(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    for _ in 0..parla::call_manager::MAX_REOPENS {
        e.say(CallEvent::CaptureError("broken".into()));
        // The next error follows the reopen it caused.
        cx.run_until_parked();
    }
    cx.run_until_parked();
    // A device plugged in that changes nothing for this call.
    manager(cx).update(cx, |m, cx| {
        m.audio_devices_changed(
            DeviceChange {
                list: true,
                ..Default::default()
            },
            cx,
        )
    });
    cx.run_until_parked();
    e.say(CallEvent::CaptureError("broken".into()));
    cx.run_until_parked();
    assert_eq!(
        e.reopens().len(),
        parla::call_manager::MAX_REOPENS,
        "budget kept"
    );
    // The default microphone really moved: a fresh budget, and a reopen.
    manager(cx).update(cx, |m, cx| {
        m.audio_devices_changed(
            DeviceChange {
                default_input: true,
                ..Default::default()
            },
            cx,
        )
    });
    e.say(CallEvent::CaptureError("broken".into()));
    cx.run_until_parked();
    assert_eq!(e.reopens().len(), parla::call_manager::MAX_REOPENS + 2);
}

#[gpui::test]
async fn the_spent_budget_notice_shows_once_per_side(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    for _ in 0..=parla::call_manager::MAX_REOPENS {
        e.say(CallEvent::CaptureError("broken".into()));
        // The next error follows the reopen it caused.
        cx.run_until_parked();
    }
    cx.run_until_parked();
    let mic = cx.read(crate::support::newest_toast).expect("a notice");
    cx.update(|cx| components::Toasts::remove(cx, &mic));
    cx.run_until_parked();
    for _ in 0..5 {
        e.say(CallEvent::CaptureError("broken".into()));
        // The next error follows the reopen it caused.
        cx.run_until_parked();
    }
    cx.run_until_parked();
    assert!(
        cx.read(crate::support::newest_toast).is_none(),
        "the microphone notice is not repeated"
    );
    // The speaker has its own notice.
    for _ in 0..=parla::call_manager::MAX_REOPENS {
        e.say(CallEvent::PlaybackError("broken".into()));
        // The next error follows the reopen it caused.
        cx.run_until_parked();
    }
    cx.run_until_parked();
    assert!(cx.read(crate::support::newest_toast).is_some());
}

#[gpui::test]
async fn a_settings_reload_applies_a_device_change_live(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    let path = ConfigPaths::at(r._dir.path()).settings;
    std::fs::write(
        &path,
        r#"{ "locale": "en", "calls": { "join_with": "native", "output_device": "Headphones" } }"#,
    )
    .unwrap();
    cx.update(|cx| {
        cx.global_mut::<settings::SettingsStore>().reload();
    });
    cx.run_until_parked();
    assert_eq!(
        e.reopens(),
        [(devices(None, Some("Headphones")), false, true)]
    );
    assert_eq!(
        bar(cx).unwrap().devices.unwrap().output.as_deref(),
        Some("Headphones")
    );
}

// Video: the camera and screen buttons, the engine's events and the stage.

fn video_setup(cx: &mut TestAppContext) -> (Rig, FakeEngine) {
    let (r, e) = native_setup(cx, "native", true);
    e.0.video.store(true, Ordering::SeqCst);
    (r, e)
}

/// A native call whose join allows `video` with cameras and `content` with
/// screen shares.
fn gated_setup(
    cx: &mut TestAppContext,
    video: domain::MediaCapability,
    content: domain::MediaCapability,
) -> (Rig, FakeEngine) {
    let (dir, fake) = init(cx, "native", true);
    let engine = FakeEngine::default();
    engine.0.video.store(true, Ordering::SeqCst);
    let e = engine.clone();
    manager(cx).update(cx, |m, _| m.set_native_engine(Some(Arc::new(e))));
    let (provider, session) = session(cx, "w1", native_caps());
    provider.set_native_call_media(video, content);
    live_call(&provider, "C1", false);
    cx.run_until_parked();
    (
        Rig {
            _dir: dir,
            fake,
            provider,
            session,
        },
        engine,
    )
}

fn video_controls(cx: &mut TestAppContext) -> components::VideoControls {
    bar(cx).unwrap().video.expect("video buttons")
}

fn stage(cx: &mut TestAppContext) -> components::VideoStageModel {
    cx.update(|cx| cx.global::<CallManagerHandle>().0.read(cx).video_stage(cx))
}

fn camera(user: &str, external: &str) -> RemoteVideo {
    RemoteVideo {
        key: TileKey::new(user, VideoKind::Camera),
        external_user_id: external.into(),
    }
}

fn screen(user: &str, external: &str) -> RemoteVideo {
    RemoteVideo {
        key: TileKey::new(user, VideoKind::Screen),
        external_user_id: external.into(),
    }
}

#[gpui::test]
async fn a_native_call_with_video_offers_the_buttons(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    let m = bar(cx).unwrap();
    assert!(m.show_window, "the video window can be shown");
    assert_eq!(m.camera, components::MediaState::Inactive);
    let v = m.video.expect("the camera and screen buttons");
    assert_eq!((v.camera, v.screen), (VideoControl::Off, VideoControl::Off));
    assert!(!m.screen_share_unavailable);
    assert!(
        cx.update(|cx| cx.global::<CallManagerHandle>().0.read(cx).frames())
            .is_some()
    );
    let _ = e;
}

#[gpui::test]
async fn a_native_call_without_video_offers_no_buttons(cx: &mut TestAppContext) {
    let (r, _e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    let m = bar(cx).unwrap();
    assert!(!m.show_window);
    assert!(m.video.is_none());
    assert_eq!(m.camera, components::MediaState::Unsupported);
    assert!(
        cx.update(|cx| cx.global::<CallManagerHandle>().0.read(cx).frames())
            .is_none()
    );
    assert!(stage(cx).is_empty());
}

#[gpui::test]
async fn the_join_capabilities_gate_the_camera_and_the_screen(cx: &mut TestAppContext) {
    use domain::MediaCapability;
    let (r, e) = gated_setup(cx, MediaCapability::Receive, MediaCapability::None);
    join(&r.session, "C1", cx);
    let v = video_controls(cx);
    assert_eq!(v.camera, components::VideoControl::Unavailable);
    assert_eq!(v.screen, components::VideoControl::Unavailable);
    cx.update(CallManager::toggle_camera);
    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    assert!(e.0.video_asks.lock().unwrap().is_empty());
    assert_eq!(
        video_controls(cx).camera,
        components::VideoControl::Unavailable
    );
}

#[gpui::test]
async fn the_chosen_camera_reaches_the_engine_when_video_starts(cx: &mut TestAppContext) {
    let (dir, fake) = init_calls(cx, r#""join_with": "native", "camera": "USB Camera""#, true);
    let engine = FakeEngine::default();
    engine.0.video.store(true, Ordering::SeqCst);
    let en = engine.clone();
    manager(cx).update(cx, |m, _| m.set_native_engine(Some(Arc::new(en))));
    let (provider, session) = session(cx, "w1", native_caps());
    live_call(&provider, "C1", false);
    cx.run_until_parked();
    join(&session, "C1", cx);
    engine.say(CallEvent::Live);
    cx.run_until_parked();
    cx.update(CallManager::toggle_camera);
    cx.run_until_parked();
    assert_eq!(
        *engine.0.cameras.lock().unwrap(),
        [Some("USB Camera".to_string())],
        "the camera start opens the camera chosen in Settings"
    );
    let _ = (dir, fake);
}

#[gpui::test]
async fn the_camera_starts_and_stops_on_the_engine(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    assert_eq!(video_controls(cx).camera, VideoControl::Off);

    cx.update(CallManager::toggle_camera);
    cx.run_until_parked();
    assert_eq!(video_controls(cx).camera, VideoControl::Starting);
    assert_eq!(*e.0.video_asks.lock().unwrap(), [(VideoKind::Camera, true)]);

    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Camera,
        state: LocalVideoState::On,
    });
    cx.run_until_parked();
    assert_eq!(video_controls(cx).camera, VideoControl::On);
    assert_eq!(bar(cx).unwrap().camera, components::MediaState::Active);

    cx.update(CallManager::toggle_camera);
    cx.run_until_parked();
    assert_eq!(video_controls(cx).camera, VideoControl::Off);
    assert_eq!(
        *e.0.video_asks.lock().unwrap(),
        [(VideoKind::Camera, true), (VideoKind::Camera, false)]
    );
    // The engine's On is authoritative: it is what is live, even after a stop
    // whose Off has not arrived.
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Camera,
        state: LocalVideoState::On,
    });
    cx.run_until_parked();
    assert_eq!(video_controls(cx).camera, VideoControl::On);
}

#[gpui::test]
async fn a_stop_then_start_keeps_the_camera_starting(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.update(CallManager::toggle_camera);
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Camera,
        state: LocalVideoState::On,
    });
    cx.run_until_parked();
    assert_eq!(video_controls(cx).camera, VideoControl::On);

    // Stop, then start again before the engine's Off for the stop arrives.
    cx.update(CallManager::toggle_camera);
    cx.update(CallManager::toggle_camera);
    cx.run_until_parked();
    assert_eq!(video_controls(cx).camera, VideoControl::Starting);
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Camera,
        state: LocalVideoState::Off,
    });
    cx.run_until_parked();
    assert_eq!(
        video_controls(cx).camera,
        VideoControl::Starting,
        "the Off answers the stop, not the start after it"
    );
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Camera,
        state: LocalVideoState::On,
    });
    cx.run_until_parked();
    assert_eq!(video_controls(cx).camera, VideoControl::On);
}

#[gpui::test]
async fn a_press_while_starting_cancels_the_camera(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    cx.update(CallManager::toggle_camera);
    cx.run_until_parked();
    assert_eq!(video_controls(cx).camera, VideoControl::Starting);
    cx.update(CallManager::toggle_camera);
    cx.run_until_parked();
    assert_eq!(video_controls(cx).camera, VideoControl::Off);
    assert_eq!(
        *e.0.video_asks.lock().unwrap(),
        [(VideoKind::Camera, true), (VideoKind::Camera, false)],
        "the press cancels the pending start"
    );
}

fn picker(cx: &mut TestAppContext) -> Option<components::SharePickerModel> {
    cx.update(|cx| {
        cx.global::<CallManagerHandle>()
            .0
            .read(cx)
            .share_picker()
            .cloned()
    })
}

fn sharing(cx: &mut TestAppContext) -> Option<SharedString> {
    cx.update(|cx| cx.global::<CallManagerHandle>().0.read(cx).sharing())
}

/// Share screen, then Share in the picker with what it chose first.
fn share_first(cx: &mut TestAppContext) {
    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    cx.update(|cx| CallManager::share_picker_event(components::SharePickerEvent::Share, cx));
    cx.run_until_parked();
}

#[gpui::test]
async fn a_system_share_dialog_starts_the_screen_without_the_picker(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    e.0.system_dialog.store(true, Ordering::SeqCst);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();

    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    assert!(
        picker(cx).is_none(),
        "the system dialog replaces the picker"
    );
    assert_eq!(video_controls(cx).screen, VideoControl::Starting);
    assert_eq!(*e.0.video_asks.lock().unwrap(), [(VideoKind::Screen, true)]);
    assert!(e.0.shares.lock().unwrap().is_empty());
    assert_eq!(
        sharing(cx).as_deref(),
        Some("your screen"),
        "the pill names the share the system dialog picks"
    );

    // A press while the dialog is open cancels, as for the camera.
    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    assert_eq!(video_controls(cx).screen, VideoControl::Off);
    assert_eq!(
        *e.0.video_asks.lock().unwrap(),
        [(VideoKind::Screen, true), (VideoKind::Screen, false)]
    );
}

#[gpui::test]
async fn a_call_without_a_camera_still_offers_the_screen(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    e.0.no_camera.store(true, Ordering::SeqCst);
    join(&r.session, "C1", cx);
    let m = bar(cx).unwrap();
    assert_eq!(m.camera, components::MediaState::Unsupported);
    let v = m.video.expect("the screen button");
    assert_eq!(v.camera, VideoControl::Unavailable);
    assert_eq!(v.screen, VideoControl::Off);
    assert!(m.show_window);

    // The camera button does nothing; the screen still starts.
    cx.update(CallManager::toggle_camera);
    cx.run_until_parked();
    assert!(e.0.video_asks.lock().unwrap().is_empty());
    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    assert!(picker(cx).is_some());
}

#[gpui::test]
async fn share_screen_opens_the_picker_with_the_sources(cx: &mut TestAppContext) {
    use components::{ShareList, ShareSource};
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    assert!(picker(cx).is_none());

    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    let p = picker(cx).expect("Share screen opens the picker");
    assert_eq!(p.list, ShareList::Ready);
    let displays: Vec<u32> = p.displays.iter().map(|d| d.id).collect();
    assert_eq!(displays, [1, 2], "the main display first");
    assert_eq!(p.windows.len(), 1);
    assert_eq!(p.selected, Some(ShareSource::Display(1)));
    assert!(
        cx.update(|cx| cx
            .global::<CallManagerHandle>()
            .0
            .read(cx)
            .video_window_open()),
        "the picker shows in the call window"
    );
    assert!(
        e.0.video_asks.lock().unwrap().is_empty(),
        "nothing is shared until Share"
    );
    assert_eq!(video_controls(cx).screen, VideoControl::Off);
}

#[gpui::test]
async fn ending_the_call_while_the_video_window_opens_leaves_no_window(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    let before = cx.windows().len();
    let handle = cx.update(|cx| cx.global::<CallManagerHandle>().0.clone());
    cx.update(|cx| {
        CallManager::toggle_screen(cx);
        handle.update(cx, |m, _| m.shutdown());
    });
    cx.run_until_parked();
    assert_eq!(
        cx.windows().len(),
        before,
        "the late video window is removed"
    );
}

#[gpui::test]
async fn choosing_a_window_shares_that_window(cx: &mut TestAppContext) {
    use components::{SharePickerEvent as P, ShareSource, ShareTab};
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    let send = |ev: P, cx: &mut TestAppContext| {
        cx.update(|cx| CallManager::share_picker_event(ev, cx));
        cx.run_until_parked();
    };
    send(P::Tab(ShareTab::Window), cx);
    assert_eq!(picker(cx).unwrap().selected, Some(ShareSource::Window(7)));
    send(P::ToggleCursor, cx);
    send(P::Share, cx);

    assert!(picker(cx).is_none(), "Share closes the picker");
    let shares = e.0.shares.lock().unwrap().clone();
    assert_eq!(
        shares,
        [components::ShareChoice {
            source: ShareSource::Window(7),
            show_cursor: false,
            hide_own: true,
        }]
    );
    assert_eq!(video_controls(cx).screen, VideoControl::Starting);
    assert_eq!(sharing(cx).as_deref(), Some("Editor · theme.rs"));
}

#[gpui::test]
async fn cancel_closes_the_picker_without_sharing(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    cx.update(|cx| CallManager::share_picker_event(components::SharePickerEvent::Cancel, cx));
    cx.run_until_parked();
    assert!(picker(cx).is_none());
    assert!(e.0.video_asks.lock().unwrap().is_empty());
    assert_eq!(video_controls(cx).screen, VideoControl::Off);
    assert!(sharing(cx).is_none());
}

#[gpui::test]
async fn my_share_shows_a_self_preview_on_the_stage(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    assert!(stage(cx).screen.is_none());
    share_first(cx);
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Screen,
        state: LocalVideoState::On,
    });
    cx.run_until_parked();
    let tile = stage(cx).screen.expect("the self preview");
    assert!(tile.own && tile.camera, "its frames are asked for");
    assert_eq!(tile.name.as_ref(), "Display 1");
    let key = cx.update(|cx| {
        cx.global::<CallManagerHandle>()
            .0
            .read(cx)
            .tile_key(&tile.id)
    });
    assert_eq!(key, Some(TileKey::own_screen()));

    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    assert!(stage(cx).screen.is_none(), "Stop removes it");
}

#[gpui::test]
async fn a_display_share_with_parla_windows_has_no_preview(cx: &mut TestAppContext) {
    use components::SharePickerEvent as P;
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    for ev in [P::ToggleHideOwn, P::Share] {
        cx.update(|cx| CallManager::share_picker_event(ev, cx));
        cx.run_until_parked();
    }
    let _ = e;
    let tile = stage(cx).screen.expect("a placeholder tile");
    assert!(tile.own && !tile.camera, "no frames, so no hall of mirrors");
}

#[gpui::test]
async fn a_display_share_that_films_parla_has_no_preview(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    e.0.display_shows_parla.store(true, Ordering::SeqCst);
    join(&r.session, "C1", cx);
    // Hide Parla windows stays on, as by default.
    share_first(cx);
    let tile = stage(cx).screen.expect("a placeholder tile");
    assert!(tile.own && !tile.camera, "no frames, so no hall of mirrors");
}

#[gpui::test]
async fn a_window_share_keeps_its_preview_where_display_shares_film_parla(cx: &mut TestAppContext) {
    use components::{SharePickerEvent as P, ShareTab};
    let (r, e) = video_setup(cx);
    e.0.display_shows_parla.store(true, Ordering::SeqCst);
    join(&r.session, "C1", cx);
    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    for ev in [P::Tab(ShareTab::Window), P::Share] {
        cx.update(|cx| CallManager::share_picker_event(ev, cx));
        cx.run_until_parked();
    }
    let tile = stage(cx).screen.expect("the self preview");
    assert!(tile.own && tile.camera);
}

#[gpui::test]
async fn a_slow_thumbnail_round_is_cancelled_and_never_overlapped(cx: &mut TestAppContext) {
    use components::{SharePickerEvent as P, ShareSource, ShareTab};
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    let (release, gate) = futures::channel::oneshot::channel();
    *e.0.thumbnail_gate.lock().unwrap() = Some(gate);
    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    let rounds = || e.0.thumbnail_rounds.lock().unwrap().len();
    let cancelled = |i: usize| e.0.thumbnail_cancels.lock().unwrap()[i].load(Ordering::SeqCst);
    assert_eq!((rounds(), cancelled(0)), (1, false));

    cx.update(|cx| CallManager::share_picker_event(P::Tab(ShareTab::Window), cx));
    cx.run_until_parked();
    assert!(cancelled(0), "the old tab's round is told to stop");
    assert_eq!(rounds(), 1, "no second round while one is running");

    release.send(()).expect("the round still runs");
    cx.run_until_parked();
    assert_eq!(rounds(), 2);
    let p = picker(cx).unwrap();
    assert!(p.thumbnail(ShareSource::Window(7)).is_some());
    assert!(
        p.thumbnail(ShareSource::Display(1)).is_none(),
        "stills of a cancelled round are dropped"
    );

    cx.update(|cx| CallManager::share_picker_event(P::Cancel, cx));
    cx.run_until_parked();
    assert!(cancelled(1), "closing the picker cancels");
}

#[gpui::test]
async fn an_empty_thumbnail_round_is_tried_again(cx: &mut TestAppContext) {
    use components::ShareSource;
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    e.0.thumbnails_fail_once.store(true, Ordering::SeqCst);
    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    assert!(
        picker(cx)
            .unwrap()
            .thumbnail(ShareSource::Display(1))
            .is_none()
    );
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert!(
        picker(cx)
            .unwrap()
            .thumbnail(ShareSource::Display(1))
            .is_some()
    );
}

#[gpui::test]
async fn the_picker_fetches_thumbnails_only_while_open(cx: &mut TestAppContext) {
    use components::{SharePickerEvent as P, ShareSource, ShareTab};
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    let rounds = || e.0.thumbnail_rounds.lock().unwrap().clone();
    assert_eq!(
        rounds(),
        [vec![ShareSource::Display(1), ShareSource::Display(2)]],
        "the shown tab's sources"
    );
    let p = picker(cx).unwrap();
    assert!(p.thumbnail(ShareSource::Display(1)).is_some());

    cx.update(|cx| CallManager::share_picker_event(P::Tab(ShareTab::Window), cx));
    cx.run_until_parked();
    assert_eq!(rounds().last().unwrap(), &vec![ShareSource::Window(7)]);
    assert!(
        picker(cx)
            .unwrap()
            .thumbnail(ShareSource::Window(7))
            .is_some()
    );

    let before = rounds().len();
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(rounds().len(), before + 1, "refreshed at a low rate");

    cx.update(|cx| CallManager::share_picker_event(P::Cancel, cx));
    cx.run_until_parked();
    let after = rounds().len();
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    assert_eq!(rounds().len(), after, "stopped on close");
}

#[gpui::test]
async fn stop_ends_the_share_and_the_pill(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    share_first(cx);
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Screen,
        state: LocalVideoState::On,
    });
    cx.run_until_parked();
    assert_eq!(sharing(cx).as_deref(), Some("Display 1"));

    // The pill's Stop is the call bar's Share screen while sharing.
    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    assert!(picker(cx).is_none(), "Stop does not reopen the picker");
    assert_eq!(video_controls(cx).screen, VideoControl::Off);
    assert!(sharing(cx).is_none());
    assert_eq!(
        *e.0.video_asks.lock().unwrap(),
        [(VideoKind::Screen, true), (VideoKind::Screen, false)]
    );
}

#[gpui::test]
async fn the_screen_starts_and_stops_on_the_engine(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    share_first(cx);
    assert_eq!(video_controls(cx).screen, VideoControl::Starting);
    assert_eq!(*e.0.video_asks.lock().unwrap(), [(VideoKind::Screen, true)]);
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Screen,
        state: LocalVideoState::On,
    });
    cx.run_until_parked();
    assert_eq!(video_controls(cx).screen, VideoControl::On);
    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    assert_eq!(video_controls(cx).screen, VideoControl::Off);
    assert_eq!(
        *e.0.video_asks.lock().unwrap(),
        [(VideoKind::Screen, true), (VideoKind::Screen, false)]
    );
}

#[gpui::test]
async fn a_denied_permission_or_a_failed_source_is_a_refusal_with_its_reason(
    cx: &mut TestAppContext,
) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    cx.update(CallManager::toggle_camera);
    share_first(cx);
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Camera,
        state: LocalVideoState::Denied,
    });
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Screen,
        state: LocalVideoState::Denied,
    });
    cx.run_until_parked();
    let v = video_controls(cx);
    assert_eq!(
        v.latest,
        Some(components::VideoSide::Screen),
        "the refusal that happened last"
    );
    match (v.camera, v.screen) {
        (components::VideoControl::Refused(camera), components::VideoControl::Refused(screen)) => {
            assert!(
                camera.contains("System Settings") && camera.contains("Camera"),
                "the camera permission text: {camera}"
            );
            assert!(
                screen.contains("Screen Recording") && screen.contains("restart"),
                "the screen permission text: {screen}"
            );
        }
        other => panic!("expected two refusals, got {other:?}"),
    }
    // A refusal may be tried again.
    cx.update(CallManager::toggle_camera);
    cx.run_until_parked();
    assert_eq!(video_controls(cx).camera, VideoControl::Starting);

    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Camera,
        state: LocalVideoState::Failed("no camera".into()),
    });
    cx.run_until_parked();
    assert_eq!(
        video_controls(cx).camera,
        components::VideoControl::Refused("The camera could not be turned on".into())
    );
}

#[gpui::test]
async fn remote_streams_become_named_tiles_with_the_self_view_last(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    e.say(CallEvent::Participants(vec![
        person("a-me", "u1"),
        person("a-ada", "u2"),
        person("a-x", "u9"),
    ]));
    e.say(CallEvent::Speaking(vec!["a-ada".into()]));
    e.say(CallEvent::VideoStreams(vec![
        camera("a-ada", "u2"),
        camera("a-x", "u9"),
        screen("a-x", "u9"),
    ]));
    cx.update(CallManager::toggle_camera);
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Camera,
        state: LocalVideoState::On,
    });
    cx.run_until_parked();

    let s = stage(cx);
    let names: Vec<_> = s.cameras.iter().map(|t| t.name.to_string()).collect();
    assert_eq!(names, ["Ada", "Someone", "You"]);
    assert!(s.cameras[0].speaking, "the speaking ring");
    assert!(!s.cameras[1].speaking);
    assert!(!s.cameras[2].speaking);
    assert!(s.cameras[2].own, "the self view is last");
    assert_eq!(
        s.screen.as_ref().map(|t| t.name.to_string()),
        Some("Someone".into())
    );

    let tile_key = |id: &str| {
        cx.update(|cx| {
            cx.global::<CallManagerHandle>()
                .0
                .read(cx)
                .tile_key(&SharedString::from(id.to_string()))
        })
    };
    assert_eq!(
        tile_key(s.cameras[0].id.as_ref()),
        Some(TileKey::new("a-ada", VideoKind::Camera))
    );
    assert_eq!(tile_key(s.cameras[2].id.as_ref()), Some(TileKey::own()));
    assert_eq!(
        tile_key(s.screen.as_ref().unwrap().id.as_ref()),
        Some(TileKey::new("a-x", VideoKind::Screen))
    );

    // A stream that ends turns the tile into an avatar (the person is still
    // in the call); the first screen is the one shown.
    e.say(CallEvent::VideoStreams(vec![camera("a-x", "u9")]));
    cx.run_until_parked();
    let s = stage(cx);
    let names: Vec<_> = s.cameras.iter().map(|t| t.name.to_string()).collect();
    assert_eq!(names, ["Ada", "Someone", "You"]);
    assert!(!s.cameras[0].camera, "Ada is an avatar now");
    assert!(s.cameras[1].camera);
    assert!(s.screen.is_none());
}

#[gpui::test]
async fn a_stage_without_video_stays_empty(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::VideoStreams(vec![camera("a-ada", "u2")]));
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Camera,
        state: LocalVideoState::On,
    });
    cx.run_until_parked();
    assert!(stage(cx).is_empty());
    assert!(
        cx.update(|cx| cx.global::<CallManagerHandle>().0.read(cx).frames())
            .is_none()
    );
}

#[gpui::test]
async fn a_share_is_only_unavailable_without_video(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::ScreenShare(true));
    cx.run_until_parked();
    assert!(
        !bar(cx).unwrap().screen_share_unavailable,
        "the stage shows the share"
    );
}

#[gpui::test]
async fn ending_the_call_clears_the_stage(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::VideoStreams(vec![camera("a-ada", "u2")]));
    cx.update(CallManager::toggle_camera);
    cx.run_until_parked();
    assert!(!stage(cx).is_empty());
    let frames = cx
        .update(|cx| cx.global::<CallManagerHandle>().0.read(cx).frames())
        .expect("frames");
    frames.set_visible(&TileKey::new("a-ada", VideoKind::Camera), true);
    cx.update(CallManager::leave);
    cx.run_until_parked();
    assert!(stage(cx).is_empty());
    assert!(
        cx.update(|cx| cx.global::<CallManagerHandle>().0.read(cx).frames())
            .is_none()
    );
    assert!(!frames.wants(&TileKey::new("a-ada", VideoKind::Camera)));
}

/// Starts a call in `c` through the session (the header's Start button).
fn start(s: &Entity<WorkspaceSession>, c: &str, cx: &mut TestAppContext) {
    s.update(cx, |s, cx| {
        components::LiveCallSource::start_live_call(s, cid(c), cx)
    });
    cx.run_until_parked();
}

fn error_id(r: &Rig, cx: &mut TestAppContext) -> Option<String> {
    let _ = r;
    cx.read(crate::support::newest_toast)
}

#[gpui::test]
async fn start_runs_the_native_start_not_the_join(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    // D1 has no live call: Start starts one.
    start(&r.session, "D1", cx);
    assert_eq!(
        r.provider
            .calls()
            .iter()
            .filter(
                |c| matches!(c, domain::test_support::Call::NativeCallStart(x) if *x == cid("D1"))
            )
            .count(),
        1
    );
    assert!(
        !r.provider
            .calls()
            .iter()
            .any(|c| matches!(c, domain::test_support::Call::NativeCallJoin(_)))
    );
    assert_eq!(e.0.joins.load(Ordering::SeqCst), 1);
    assert_eq!(r.fake.spawns(), 0, "no call window");
    assert_eq!(cx.opened_url(), None);
    assert!(bar(cx).is_some());
    assert_eq!(error_id(&r, cx), None);
}

#[gpui::test]
async fn start_where_a_call_runs_joins_it(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    start(&r.session, "C1", cx);
    let calls = r.provider.calls();
    assert!(
        calls
            .iter()
            .any(|c| matches!(c, domain::test_support::Call::NativeCallJoin(_)))
    );
    assert!(
        !calls
            .iter()
            .any(|c| matches!(c, domain::test_support::Call::NativeCallStart(_)))
    );
    assert_eq!(e.0.joins.load(Ordering::SeqCst), 1);
}

#[gpui::test]
async fn a_failed_start_says_so_and_opens_nothing(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    r.provider
        .fail_next(Op::NativeCallStart, domain::ProviderError::Unsupported);
    start(&r.session, "D1", cx);
    assert_eq!(e.0.joins.load(Ordering::SeqCst), 0);
    assert_eq!(r.fake.spawns(), 0, "no window rung");
    assert_eq!(cx.opened_url(), None, "no browser rung");
    assert!(bar(cx).is_none());
    assert_eq!(error_id(&r, cx).as_deref(), Some("live-call-start-failed"));
}

#[gpui::test]
async fn a_start_without_native_says_so_and_opens_nothing(cx: &mut TestAppContext) {
    // Native calls on, but no engine installed.
    let (dir, fake) = init(cx, "native", true);
    cx.update(|cx| cx.global::<CallManagerHandle>().0.clone())
        .update(cx, |m, _| m.set_native_engine(None));
    let (provider, session) = session(cx, "w1", native_caps());
    let r = Rig {
        _dir: dir,
        fake,
        provider,
        session,
    };
    start(&r.session, "D1", cx);
    assert_eq!(r.fake.spawns(), 0);
    assert_eq!(cx.opened_url(), None);
    assert_eq!(error_id(&r, cx).as_deref(), Some("live-call-start-failed"));
}

/// Start pressed without the reducer's own "a call runs here" shortcut, as when
/// the provider has not reported the new call yet.
fn start_unreported(r: &Rig, c: &str, cx: &mut TestAppContext) {
    r.session.update(cx, |s, cx| {
        s.start_live_call(&cid(c), cx);
    });
    cx.run_until_parked();
}

fn shows(r: &Rig) -> usize {
    r.fake
        .lines()
        .iter()
        .filter(|l| l.to_lowercase().contains("show"))
        .count()
}

#[gpui::test]
async fn a_start_in_the_window_calls_conversation_shows_the_window(cx: &mut TestAppContext) {
    let (r, _e) = native_setup(cx, "window", true);
    join(&r.session, "C1", cx);
    r.fake.live();
    cx.run_until_parked();
    assert_eq!(shows(&r), 0);
    start_unreported(&r, "C1", cx);
    assert_eq!(error_id(&r, cx), None, "no start-failed while in the call");
    assert_eq!(shows(&r), 1, "{:?}", r.fake.lines());
    join(&r.session, "C1", cx);
    assert_eq!(shows(&r), 2, "{:?}", r.fake.lines());
    assert_eq!(r.fake.spawns(), 1, "still the one call");
}

#[gpui::test]
async fn a_new_attempt_clears_the_failed_starts_notice(cx: &mut TestAppContext) {
    let (r, _e) = native_setup(cx, "native", true);
    r.provider
        .fail_next(Op::NativeCallStart, domain::ProviderError::Unsupported);
    start(&r.session, "D1", cx);
    assert_eq!(error_id(&r, cx).as_deref(), Some("live-call-start-failed"));
    start(&r.session, "D1", cx);
    assert!(bar(cx).is_some(), "the second start connected");
    assert_eq!(error_id(&r, cx), None, "the old failure is gone");
}

#[gpui::test]
async fn joining_clears_the_failed_starts_notice(cx: &mut TestAppContext) {
    let (r, _e) = native_setup(cx, "native", true);
    r.provider
        .fail_next(Op::NativeCallStart, domain::ProviderError::Unsupported);
    start(&r.session, "D1", cx);
    join(&r.session, "C1", cx);
    assert_eq!(error_id(&r, cx), None);
}

fn here(s: &Entity<WorkspaceSession>, c: &str, cx: &mut TestAppContext) -> LiveCallHere {
    s.read_with(cx, |s, _| {
        components::TimelineSource::live_call_here(s, &cid(c))
    })
}

fn shown_rev(s: &Entity<WorkspaceSession>, cx: &mut TestAppContext) -> Option<u64> {
    s.read_with(cx, |s, _| components::TimelineSource::shown_rev(s))
}

#[gpui::test]
async fn the_timeline_follows_the_call_you_are_in(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    assert_eq!(here(&r.session, "C1", cx), LiveCallHere::Out);
    let idle = shown_rev(&r.session, cx);
    join(&r.session, "C1", cx);
    assert_eq!(here(&r.session, "C1", cx), LiveCallHere::Window);
    assert_eq!(here(&r.session, "D1", cx), LiveCallHere::Out);
    let joined = shown_rev(&r.session, cx);
    assert_ne!(joined, idle, "the timeline draws the card again");

    // The call's own chatter leaves the timeline alone.
    e.say(CallEvent::Live);
    e.say(CallEvent::Muted(false));
    cx.run_until_parked();
    assert_eq!(shown_rev(&r.session, cx), joined);

    // A session created during the call (a re-login) knows it too.
    let (_p, again) = session(cx, "w1", native_caps());
    assert_eq!(here(&again, "C1", cx), LiveCallHere::Window);
    drop(again);

    cx.update(CallManager::leave);
    cx.run_until_parked();
    assert!(bar(cx).is_none());
}

#[gpui::test]
async fn leaving_the_call_gives_the_card_its_join_back(cx: &mut TestAppContext) {
    let (r, _e) = video_setup(cx);
    join(&r.session, "C1", cx);
    let joined = shown_rev(&r.session, cx);
    cx.update(CallManager::leave);
    cx.run_until_parked();
    assert_eq!(here(&r.session, "C1", cx), LiveCallHere::Out);
    assert_ne!(shown_rev(&r.session, cx), joined);
}

#[gpui::test]
async fn an_audio_call_has_no_window_to_open(cx: &mut TestAppContext) {
    let (r, _e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    assert_eq!(here(&r.session, "C1", cx), LiveCallHere::Audio);
}

#[gpui::test]
async fn the_timeline_follows_a_window_call_and_a_failed_start(cx: &mut TestAppContext) {
    let (r, _e) = native_setup(cx, "window", true);
    join(&r.session, "C1", cx);
    r.fake.live();
    cx.run_until_parked();
    assert_eq!(here(&r.session, "C1", cx), LiveCallHere::Window);
    cx.update(|cx| cx.global::<CallManagerHandle>().0.clone())
        .update(cx, |m, cx| {
            m.shutdown();
            cx.notify();
        });
    cx.run_until_parked();
    assert_eq!(here(&r.session, "C1", cx), LiveCallHere::Out);
}

#[gpui::test]
async fn a_failed_start_leaves_no_in_call_state(cx: &mut TestAppContext) {
    let (r, _e) = native_setup(cx, "native", true);
    r.provider
        .fail_next(Op::NativeCallStart, domain::ProviderError::Unsupported);
    start(&r.session, "D1", cx);
    assert_eq!(here(&r.session, "D1", cx), LiveCallHere::Out);
}

#[gpui::test]
async fn a_failed_join_that_opens_the_browser_leaves_no_in_call_state(cx: &mut TestAppContext) {
    let (r, _e) = native_setup(cx, "native", false);
    r.provider
        .fail_next(Op::NativeCallJoin, domain::ProviderError::Unsupported);
    join(&r.session, "C1", cx);
    assert!(cx.opened_url().is_some(), "the browser rung was taken");
    assert!(bar(cx).is_none());
    assert_eq!(here(&r.session, "C1", cx), LiveCallHere::Out);
}

// Share a region of a display (PAR-053).

mod region {
    use super::*;
    use components::{
        RegionOverlayEvent as O, SharePickerEvent as P, ShareRect, ShareSource, ShareTab,
    };
    use parla::call_manager::RegionRequest;

    pub const RECT: ShareRect = ShareRect {
        x: 100,
        y: 80,
        width: 640,
        height: 360,
    };
    pub const RECT2: ShareRect = ShareRect {
        x: 10,
        y: 20,
        width: 320,
        height: 200,
    };

    pub type Log = Rc<std::cell::RefCell<Vec<RegionRequest>>>;

    pub fn hook(cx: &mut TestAppContext) -> Log {
        let log: Log = Rc::default();
        let l = log.clone();
        cx.update(|cx| {
            let h = cx.global::<CallManagerHandle>().0.clone();
            h.update(cx, |m, _| {
                m.set_region_hook(Some(Rc::new(move |r| l.borrow_mut().push(r))));
            })
        });
        log
    }

    pub fn selection(cx: &mut TestAppContext) -> Option<(u32, Option<ShareRect>)> {
        cx.update(|cx| {
            cx.global::<CallManagerHandle>()
                .0
                .read(cx)
                .region_selection()
        })
    }

    pub fn shared(cx: &mut TestAppContext) -> Option<(u32, ShareRect)> {
        cx.update(|cx| cx.global::<CallManagerHandle>().0.read(cx).region_sharing())
    }

    /// Picker on the Region tab with display 2 chosen, then Share.
    pub fn select(cx: &mut TestAppContext) {
        cx.update(CallManager::toggle_screen);
        cx.run_until_parked();
        for ev in [
            P::Tab(ShareTab::Region),
            P::Select(ShareSource::Display(2)),
            P::Share,
        ] {
            cx.update(|cx| CallManager::share_picker_event(ev, cx));
            cx.run_until_parked();
        }
    }

    pub fn confirm(r: ShareRect, cx: &mut TestAppContext) {
        cx.update(|cx| CallManager::region_event(O::Confirm(r), cx));
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn region_share_opens_the_overlay_and_shares_nothing_yet(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    let log = region::hook(cx);
    region::select(cx);
    assert!(picker(cx).is_none(), "Share closes the picker");
    assert_eq!(region::selection(cx), Some((2, None)));
    assert!(e.0.video_asks.lock().unwrap().is_empty());
    assert!(sharing(cx).is_none());
    assert_eq!(
        *log.borrow(),
        [parla::call_manager::RegionRequest::OpenOverlay {
            display: 2,
            rect: None
        }]
    );
}

#[gpui::test]
async fn confirming_a_region_shares_it_and_draws_the_border(cx: &mut TestAppContext) {
    use parla::call_manager::RegionRequest as R;
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    let log = region::hook(cx);
    region::select(cx);
    region::confirm(region::RECT, cx);
    assert_eq!(region::selection(cx), None);
    assert_eq!(
        *e.0.shares.lock().unwrap(),
        [components::ShareChoice {
            source: components::ShareSource::Region {
                display: 2,
                rect: region::RECT
            },
            show_cursor: true,
            hide_own: true,
        }]
    );
    assert_eq!(video_controls(cx).screen, VideoControl::Starting);
    assert_eq!(sharing(cx).as_deref(), Some("Region of Display 2"));
    assert_eq!(region::shared(cx), Some((2, region::RECT)));
    assert_eq!(
        *log.borrow(),
        [
            R::OpenOverlay {
                display: 2,
                rect: None
            },
            R::CloseOverlay,
            R::OpenBorder {
                display: 2,
                rect: region::RECT
            },
        ]
    );
}

#[gpui::test]
async fn a_region_share_pauses_its_preview_only_where_it_films_parla(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    let _log = region::hook(cx);
    for films_parla in [true, false] {
        e.0.display_shows_parla.store(films_parla, Ordering::SeqCst);
        region::select(cx);
        region::confirm(region::RECT, cx);
        e.say(CallEvent::LocalVideo {
            kind: VideoKind::Screen,
            state: LocalVideoState::On,
        });
        cx.run_until_parked();
        let tile = stage(cx).screen.expect("the share's tile");
        assert!(tile.own);
        assert_eq!(tile.camera, !films_parla, "films Parla: {films_parla}");
        cx.update(CallManager::toggle_screen);
        e.say(CallEvent::LocalVideo {
            kind: VideoKind::Screen,
            state: LocalVideoState::Off,
        });
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn cancelling_the_overlay_shares_nothing(cx: &mut TestAppContext) {
    use parla::call_manager::RegionRequest as R;
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    let log = region::hook(cx);
    region::select(cx);
    cx.update(|cx| CallManager::region_event(components::RegionOverlayEvent::Cancel, cx));
    cx.run_until_parked();
    assert_eq!(region::selection(cx), None);
    assert!(e.0.shares.lock().unwrap().is_empty());
    assert!(sharing(cx).is_none());
    assert_eq!(log.borrow().last(), Some(&R::CloseOverlay));
}

#[gpui::test]
async fn change_region_reopens_the_overlay_seeded_and_reshares(cx: &mut TestAppContext) {
    use parla::call_manager::RegionRequest as R;
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    let log = region::hook(cx);
    region::select(cx);
    region::confirm(region::RECT, cx);
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Screen,
        state: LocalVideoState::On,
    });
    cx.run_until_parked();
    log.borrow_mut().clear();

    cx.update(CallManager::change_region);
    cx.run_until_parked();
    assert_eq!(region::selection(cx), Some((2, Some(region::RECT))));
    assert_eq!(
        *log.borrow(),
        [R::OpenOverlay {
            display: 2,
            rect: Some(region::RECT)
        }]
    );
    region::confirm(region::RECT2, cx);
    let shares = e.0.shares.lock().unwrap().clone();
    assert_eq!(shares.len(), 2);
    assert_eq!(
        shares[1].source,
        components::ShareSource::Region {
            display: 2,
            rect: region::RECT2
        }
    );
    assert_eq!(region::shared(cx), Some((2, region::RECT2)));
    assert_eq!(
        log.borrow().last(),
        Some(&R::OpenBorder {
            display: 2,
            rect: region::RECT2
        })
    );
}

#[gpui::test]
async fn a_failed_region_share_stops_with_a_notice(cx: &mut TestAppContext) {
    use parla::call_manager::RegionRequest as R;
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    let log = region::hook(cx);
    region::select(cx);
    region::confirm(region::RECT, cx);
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Screen,
        state: LocalVideoState::On,
    });
    cx.run_until_parked();
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Screen,
        state: LocalVideoState::Failed("display gone".into()),
    });
    cx.run_until_parked();
    assert_eq!(region::shared(cx), None);
    assert!(sharing(cx).is_none());
    assert_eq!(video_controls(cx).screen, VideoControl::Off);
    assert_eq!(log.borrow().last(), Some(&R::CloseBorder));
    assert!(cx.read(crate::support::newest_toast).is_some());
}

#[gpui::test]
async fn stopping_or_ending_the_call_clears_the_region(cx: &mut TestAppContext) {
    use parla::call_manager::RegionRequest as R;
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    let log = region::hook(cx);
    region::select(cx);
    region::confirm(region::RECT, cx);
    cx.update(CallManager::toggle_screen);
    cx.run_until_parked();
    assert_eq!(region::shared(cx), None);
    assert_eq!(log.borrow().last(), Some(&R::CloseBorder));

    region::select(cx);
    assert!(region::selection(cx).is_some());
    e.say(CallEvent::Left);
    cx.run_until_parked();
    assert_eq!(region::selection(cx), None);
    assert_eq!(log.borrow().last(), Some(&R::CloseOverlay));
}

#[gpui::test]
async fn a_failed_region_start_is_a_refusal_not_a_stopped_notice(cx: &mut TestAppContext) {
    use parla::call_manager::RegionRequest as R;
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    let log = region::hook(cx);
    region::select(cx);
    region::confirm(region::RECT, cx);
    assert_eq!(video_controls(cx).screen, VideoControl::Starting);
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Screen,
        state: LocalVideoState::Failed("no permission".into()),
    });
    cx.run_until_parked();
    assert_eq!(region::shared(cx), None);
    assert!(
        matches!(video_controls(cx).screen, VideoControl::Refused(_)),
        "a start that failed is the usual refusal: {:?}",
        video_controls(cx).screen
    );
    assert!(
        cx.read(crate::support::newest_toast).is_none(),
        "nothing was sharing, so nothing stopped"
    );
    assert_eq!(log.borrow().last(), Some(&R::CloseBorder));
}

#[gpui::test]
async fn a_share_that_cannot_hide_parla_ends_and_says_why(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    let _log = region::hook(cx);
    let say = |state, cx: &mut TestAppContext| {
        e.say(CallEvent::LocalVideo {
            kind: VideoKind::Screen,
            state,
        });
        cx.run_until_parked();
    };
    // At the start, then in the middle of a share.
    for running in [false, true] {
        region::select(cx);
        region::confirm(region::RECT, cx);
        if running {
            say(LocalVideoState::On, cx);
        }
        say(LocalVideoState::OwnWindows, cx);
        assert_eq!(region::shared(cx), None);
        match video_controls(cx).screen {
            VideoControl::Refused(why) => {
                assert!(why.contains("could not hide Parla's windows"), "{why}")
            }
            other => panic!("expected the reason, got {other:?}"),
        }
        assert!(
            cx.read(crate::support::newest_toast).is_none(),
            "no word about a display that went away"
        );
    }
}

#[gpui::test]
async fn stopping_the_share_closes_a_change_region_overlay_and_confirm_cannot_restart_it(
    cx: &mut TestAppContext,
) {
    use parla::call_manager::RegionRequest as R;
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    let log = region::hook(cx);
    region::select(cx);
    region::confirm(region::RECT, cx);
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Screen,
        state: LocalVideoState::On,
    });
    cx.run_until_parked();
    cx.update(CallManager::change_region);
    cx.run_until_parked();
    assert!(region::selection(cx).is_some());
    log.borrow_mut().clear();
    // The share stops while the overlay is open.
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Screen,
        state: LocalVideoState::Off,
    });
    cx.run_until_parked();
    assert_eq!(
        region::selection(cx),
        None,
        "the overlay goes with the share"
    );
    assert!(
        log.borrow().contains(&R::CloseOverlay),
        "{:?}",
        log.borrow()
    );
    let before = e.0.shares.lock().unwrap().len();
    region::confirm(region::RECT2, cx);
    assert_eq!(e.0.shares.lock().unwrap().len(), before, "no restart");
    assert_eq!(video_controls(cx).screen, VideoControl::Off);
}

// Rejoining after a lost connection.

use std::time::SystemTime;

impl FakeEngine {
    /// A sender of the running engine's event stream.
    fn sender(&self) -> calls::native::EventSender {
        self.0.tx.lock().unwrap().clone().expect("a running engine")
    }

    /// The engine lost its connection, last hearing from the server now.
    fn drop_connection(&self) {
        self.drop_at(SystemTime::now());
    }

    /// The engine lost its connection; the server was last heard at `last_rx`.
    fn drop_at(&self, last_rx: SystemTime) {
        self.say(CallEvent::Dropped {
            reason: "connection closed".into(),
            last_rx,
        });
    }

    fn joins(&self) -> usize {
        self.0.joins.load(Ordering::SeqCst)
    }

    fn leaves(&self) -> usize {
        self.0.leaves.load(Ordering::SeqCst)
    }
}

fn native_join_calls(r: &Rig) -> usize {
    r.provider
        .calls()
        .iter()
        .filter(|c| matches!(c, domain::test_support::Call::NativeCallJoin(_)))
        .count()
}

/// Installs a wall clock the test moves by hand.
fn fake_clock(cx: &mut TestAppContext) -> Arc<Mutex<SystemTime>> {
    let now = Arc::new(Mutex::new(SystemTime::now()));
    let n = now.clone();
    manager(cx).update(cx, |m, _| m.set_clock(Arc::new(move || *n.lock().unwrap())));
    now
}

/// A live native call with `calls` as the settings body, video on, the
/// workspace session connected and the live call started.
fn live_rejoin_rig(cx: &mut TestAppContext, calls: &str) -> (Rig, FakeEngine) {
    let (dir, fake) = init_calls(cx, calls, true);
    let engine = FakeEngine::default();
    engine.0.video.store(true, Ordering::SeqCst);
    let en = engine.clone();
    manager(cx).update(cx, |m, _| m.set_native_engine(Some(Arc::new(en))));
    let (provider, session) = session(cx, "w1", native_caps());
    provider.push(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    // After `Connected`, which reloads the live calls.
    live_call(&provider, "C1", false);
    live_call(&provider, "D1", false);
    cx.run_until_parked();
    let r = Rig {
        _dir: dir,
        fake,
        provider,
        session,
    };
    join(&r.session, "C1", cx);
    engine.say(CallEvent::Live);
    cx.run_until_parked();
    (r, engine)
}

const NATIVE_MUTED: &str =
    r#""join_with": "native", "mute_on_join": true, "input_device": "USB Mic""#;
const NATIVE_UNMUTED: &str = r#""join_with": "native", "mute_on_join": false"#;

/// The call is over and the user was told.
fn ended_with_notice(_r: &Rig, cx: &mut TestAppContext) {
    assert!(bar(cx).is_none(), "the call ended");
    let notice = cx.read(crate::support::newest_toast);
    assert!(notice.is_some(), "and the user was told");
}

#[gpui::test]
async fn a_dropped_call_rejoins_with_fresh_credentials_and_stays_muted(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    assert_eq!(native_join_calls(&r), 1);
    e.drop_connection();
    cx.run_until_parked();
    assert_eq!(e.joins(), 2, "a second engine started");
    assert_eq!(native_join_calls(&r), 2, "credentials were fetched again");
    assert_eq!(e.leaves(), 1, "the old engine was stopped");
    assert_eq!(
        *e.0.leaves_at_join.lock().unwrap(),
        vec![0, 1],
        "the old engine was fully stopped before the second join"
    );
    assert_eq!(
        *e.0.mutes.lock().unwrap(),
        vec![true, true],
        "every engine starts muted, none is ever unmuted"
    );
    // One guard: locking the same mutex twice in one statement deadlocks.
    let joined_with = e.0.joined_with.lock().unwrap().clone();
    assert_eq!(
        joined_with[0], joined_with[1],
        "the chosen devices are kept"
    );
    assert_eq!(joined_with[1].input.as_deref(), Some("USB Mic"));
    let m = bar(cx).unwrap();
    assert_eq!(m.phase, CallBarPhase::Loading, "reconnecting until live");
    assert_eq!(m.mic, components::MediaState::Muted);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    assert_eq!(bar(cx).unwrap().phase, CallBarPhase::Live);
    assert_eq!(r.fake.spawns(), 0, "no fallback window");
}

#[gpui::test]
async fn an_unmuted_call_rejoins_muted_and_ignores_the_old_engines_echo(cx: &mut TestAppContext) {
    let (_r, e) = live_rejoin_rig(cx, NATIVE_UNMUTED);
    e.say(CallEvent::Muted(false));
    cx.run_until_parked();
    assert_eq!(bar(cx).unwrap().mic, components::MediaState::Active);
    // A sender of the old stream, kept to echo late.
    let old = e.sender();
    e.drop_connection();
    cx.run_until_parked();
    assert_eq!(e.joins(), 2);
    assert_eq!(
        *e.0.mutes.lock().unwrap(),
        vec![false, true],
        "the new engine is muted from its first moment"
    );
    // A late echo of the old engine means nothing.
    old.send(CallEvent::Muted(false));
    cx.run_until_parked();
    assert_eq!(bar(cx).unwrap().mic, components::MediaState::Muted);
    // Only a click after the new engine is installed unmutes.
    e.say(CallEvent::Live);
    cx.run_until_parked();
    cx.update(CallManager::toggle_mute);
    cx.run_until_parked();
    assert_eq!(e.0.mutes.lock().unwrap().last(), Some(&false));
}

#[gpui::test]
async fn pressing_mute_while_the_credentials_load_does_not_unmute(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_UNMUTED);
    r.provider.hold(Op::NativeCallJoin);
    e.drop_connection();
    cx.run_until_parked();
    assert_eq!(e.joins(), 1, "waiting for credentials");
    cx.update(CallManager::toggle_mute);
    cx.run_until_parked();
    r.provider.release();
    cx.run_until_parked();
    assert_eq!(e.joins(), 2);
    assert_eq!(
        *e.0.mutes.lock().unwrap(),
        vec![false, true],
        "the click did not reach the new engine"
    );
    assert_eq!(bar(cx).unwrap().mic, components::MediaState::Muted);
}

#[gpui::test]
async fn the_camera_and_a_share_do_not_come_back_by_themselves(cx: &mut TestAppContext) {
    let (_r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    cx.update(CallManager::toggle_camera);
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Camera,
        state: LocalVideoState::On,
    });
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Screen,
        state: LocalVideoState::On,
    });
    cx.run_until_parked();
    assert_eq!(*e.0.video_asks.lock().unwrap(), [(VideoKind::Camera, true)]);
    e.drop_connection();
    cx.run_until_parked();
    e.say(CallEvent::Live);
    cx.run_until_parked();
    assert_eq!(
        *e.0.video_asks.lock().unwrap(),
        [(VideoKind::Camera, true)],
        "no camera or screen start was sent to the new engine"
    );
    assert!(e.0.shares.lock().unwrap().is_empty());
    assert_eq!(bar(cx).unwrap().camera, components::MediaState::Inactive);
}

#[gpui::test]
async fn a_server_failure_is_not_rejoined(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    e.say(CallEvent::Failed {
        before_media: false,
        reason: "removed (last server error 403)".into(),
    });
    cx.run_until_parked();
    assert_eq!(e.joins(), 1);
    assert_eq!(native_join_calls(&r), 1);
    ended_with_notice(&r, cx);
}

#[gpui::test]
async fn a_clean_close_is_not_rejoined(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    e.say(CallEvent::Left);
    cx.run_until_parked();
    assert_eq!(e.joins(), 1);
    assert_eq!(native_join_calls(&r), 1);
    assert!(bar(cx).is_none());
}

#[gpui::test]
async fn a_stale_drop_is_not_rejoined(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    e.drop_at(SystemTime::now() - Duration::from_secs(31));
    cx.run_until_parked();
    assert_eq!(e.joins(), 1, "no engine");
    assert_eq!(native_join_calls(&r), 1, "no credentials asked for");
    ended_with_notice(&r, cx);
}

#[gpui::test]
async fn a_drop_that_turns_stale_while_loading_does_not_start_an_engine(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    let now = fake_clock(cx);
    let start = *now.lock().unwrap();
    r.provider.hold(Op::NativeCallJoin);
    e.drop_at(start);
    cx.run_until_parked();
    assert_eq!(native_join_calls(&r), 2, "young at the drop: asked");
    // The machine slept: the answer comes back 31 s after the last frame.
    *now.lock().unwrap() = start + Duration::from_secs(31);
    r.provider.release();
    cx.run_until_parked();
    assert_eq!(e.joins(), 1, "no engine and no device for a stale join");
    ended_with_notice(&r, cx);
}

#[gpui::test]
async fn a_workspace_that_is_not_connected_is_not_rejoined(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    r.provider.push(ProviderEvent::Disconnected);
    cx.run_until_parked();
    e.drop_connection();
    cx.run_until_parked();
    assert_eq!(e.joins(), 1);
    assert_eq!(native_join_calls(&r), 1);
    ended_with_notice(&r, cx);
}

#[gpui::test]
async fn a_rejoin_into_another_meeting_starts_nothing(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    r.provider.set_native_meeting("another-meeting");
    e.drop_connection();
    cx.run_until_parked();
    assert_eq!(native_join_calls(&r), 2);
    assert_eq!(e.joins(), 1, "no engine, no device");
    ended_with_notice(&r, cx);
}

#[gpui::test]
async fn a_rejoin_without_an_engine_ends_the_call_with_the_notice(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    manager(cx).update(cx, |m, _| m.set_native_engine(None));
    e.drop_connection();
    cx.run_until_parked();
    assert_eq!(e.joins(), 1);
    ended_with_notice(&r, cx);
}

#[gpui::test]
async fn the_live_call_ending_during_a_rejoin_cancels_it(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    r.provider.hold(Op::NativeCallJoin);
    e.drop_connection();
    cx.run_until_parked();
    assert_eq!(native_join_calls(&r), 2);
    end_live_call(&r);
    cx.run_until_parked();
    assert!(bar(cx).is_none());
    let leaves_before = leave_live_call_calls(&r);
    r.provider.release();
    cx.run_until_parked();
    assert_eq!(e.joins(), 1, "no engine for a live call that ended");
    assert_eq!(
        leave_live_call_calls(&r),
        leaves_before,
        "the request was aborted: nothing late to undo"
    );
}

#[gpui::test]
async fn a_rejoin_refused_after_the_live_call_is_gone_leaves_no_in_call_state(
    cx: &mut TestAppContext,
) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    r.provider.hold(Op::NativeCallJoin);
    e.drop_connection();
    cx.run_until_parked();
    // A re-login while the credentials load: the new session is told of the
    // call, but its state does not hold the live call.
    let (_p, again) = session(cx, "w1", native_caps());
    assert_ne!(here(&again, "C1", cx), LiveCallHere::Out);
    r.provider.release();
    cx.run_until_parked();
    assert_eq!(e.joins(), 1, "the rejoin was refused");
    assert!(bar(cx).is_none());
    assert_eq!(here(&again, "C1", cx), LiveCallHere::Out);
}

#[gpui::test]
async fn leaving_during_a_rejoin_cancels_it_and_a_late_answer_is_discarded(
    cx: &mut TestAppContext,
) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    r.provider.hold(Op::NativeCallJoin);
    e.drop_connection();
    cx.run_until_parked();
    assert_eq!(native_join_calls(&r), 2, "the rejoin asked for credentials");
    assert_eq!(e.joins(), 1, "and waits for them");
    cx.update(CallManager::leave);
    cx.run_until_parked();
    assert!(bar(cx).is_none());
    let leaves_before = leave_live_call_calls(&r);
    r.provider.release();
    cx.run_until_parked();
    assert_eq!(e.joins(), 1, "the late answer never starts an engine");
    assert_eq!(
        leave_live_call_calls(&r),
        leaves_before,
        "no detached leave for the late answer"
    );
    assert!(bar(cx).is_none());
}

#[gpui::test]
async fn leaving_while_the_old_engine_stops_asks_for_no_credentials(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    e.drop_connection();
    // Step until the old engine is stopped, before the task wakes again.
    for _ in 0..200 {
        if e.leaves() == 1 {
            break;
        }
        cx.executor().tick();
    }
    assert_eq!(e.leaves(), 1, "the old engine is stopping or stopped");
    cx.update(CallManager::leave);
    cx.run_until_parked();
    assert!(bar(cx).is_none());
    assert_eq!(e.joins(), 1, "no second engine");
    assert_eq!(native_join_calls(&r), 1, "no credentials asked for");
}

#[gpui::test]
async fn joining_another_live_call_during_a_rejoin_drops_the_rejoin(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    r.provider.hold(Op::NativeCallJoin);
    e.drop_connection();
    cx.run_until_parked();
    join(&r.session, "D1", cx);
    r.provider.release();
    cx.run_until_parked();
    assert_eq!(
        e.joins(),
        2,
        "the other live call's engine, not a rejoin too"
    );
    assert!(bar(cx).is_some());
}

#[gpui::test]
async fn leaving_and_joining_the_same_live_call_during_a_rejoin_keeps_the_new_call(
    cx: &mut TestAppContext,
) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    r.provider.hold(Op::NativeCallJoin);
    e.drop_connection();
    cx.run_until_parked();
    cx.update(CallManager::leave);
    cx.run_until_parked();
    join(&r.session, "C1", cx);
    r.provider.release();
    cx.run_until_parked();
    assert_eq!(e.joins(), 2, "one engine: the new call's");
    assert!(bar(cx).is_some(), "the new call was not ended by the old");
    e.say(CallEvent::Live);
    cx.run_until_parked();
    assert_eq!(bar(cx).unwrap().phase, CallBarPhase::Live);
}

#[gpui::test]
async fn quitting_during_a_rejoin_starts_no_engine(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    r.provider.hold(Op::NativeCallJoin);
    e.drop_connection();
    cx.run_until_parked();
    let quit = manager(cx).update(cx, |m, cx| m.quit(cx));
    quit.await;
    r.provider.release();
    cx.run_until_parked();
    assert_eq!(e.joins(), 1, "no engine after quit");
    assert_eq!(e.leaves(), 1, "the old engine was stopped once");
}

#[gpui::test]
async fn our_seat_leaving_while_the_old_engine_is_replaced_is_our_own_leave(
    cx: &mut TestAppContext,
) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    r.provider.hold(Op::NativeCallJoin);
    e.drop_connection();
    cx.run_until_parked();
    live_call(&r.provider, "C1", true);
    cx.run_until_parked();
    live_call(&r.provider, "C1", false);
    cx.run_until_parked();
    assert!(bar(cx).is_some(), "the old engine's farewell is expected");
    r.provider.release();
    cx.run_until_parked();
    assert_eq!(e.joins(), 2);
}

#[gpui::test]
async fn our_seat_leaving_after_the_new_engine_started_ends_the_call(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    e.drop_connection();
    cx.run_until_parked();
    assert_eq!(e.joins(), 2);
    live_call(&r.provider, "C1", true);
    cx.run_until_parked();
    live_call(&r.provider, "C1", false);
    cx.run_until_parked();
    assert!(bar(cx).is_none(), "nothing explains this leave");
}

#[gpui::test]
async fn a_failed_rejoin_ends_the_call_with_an_error(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    r.provider
        .fail_next(Op::NativeCallJoin, domain::ProviderError::Unsupported);
    e.drop_connection();
    cx.run_until_parked();
    assert_eq!(e.joins(), 1, "no second engine");
    // The fake records only answered joins: a retry would succeed and show.
    assert_eq!(native_join_calls(&r), 1, "one attempt, not retried");
    ended_with_notice(&r, cx);
    assert_eq!(r.fake.spawns(), 0, "no window fallback");
}

#[gpui::test]
async fn a_rejoin_that_fails_before_media_ends_the_call_without_fallback(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    e.drop_connection();
    cx.run_until_parked();
    assert_eq!(e.joins(), 2);
    e.say(CallEvent::Failed {
        before_media: true,
        reason: "media did not connect".into(),
    });
    cx.run_until_parked();
    ended_with_notice(&r, cx);
    assert_eq!(r.fake.spawns(), 0, "no window fallback mid-call");
    assert_eq!(native_join_calls(&r), 2, "no third attempt");
}

#[gpui::test]
async fn a_drop_before_the_rejoin_is_live_ends_the_call(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    e.drop_connection();
    cx.run_until_parked();
    assert_eq!(e.joins(), 2);
    e.drop_connection();
    cx.run_until_parked();
    assert_eq!(e.joins(), 2, "one rejoin at a time");
    ended_with_notice(&r, cx);
}

#[gpui::test]
async fn the_third_drop_in_a_call_ends_it(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_MUTED);
    for expected in 2..=3 {
        e.drop_connection();
        cx.run_until_parked();
        assert_eq!(e.joins(), expected);
        e.say(CallEvent::Live);
        cx.run_until_parked();
    }
    e.drop_connection();
    cx.run_until_parked();
    assert_eq!(e.joins(), 3, "no rejoin after the limit");
    assert_eq!(native_join_calls(&r), 3);
    ended_with_notice(&r, cx);
}

fn focus_of(cx: &mut TestAppContext) -> Option<String> {
    stage(cx).focus.map(|f| f.to_string())
}

fn roster(e: &FakeEngine, who: &[&str]) {
    e.say(CallEvent::Participants(
        std::iter::once(person("a-me", "u1"))
            .chain(who.iter().map(|a| person(a, &format!("u-{a}"))))
            .collect(),
    ));
}

#[gpui::test]
async fn the_speaker_focus_is_sticky_and_never_the_self_view(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    roster(&e, &["a-ada", "a-bob"]);
    cx.run_until_parked();
    assert_eq!(
        focus_of(cx).as_deref(),
        Some("avatar:a-ada"),
        "before anyone speaks: the first other person"
    );
    assert_eq!(
        stage(cx).mode,
        components::StageLayout::Speaker,
        "the call window opens in the speaker view"
    );

    e.say(CallEvent::Speaking(vec!["a-bob".into()]));
    cx.run_until_parked();
    assert_eq!(focus_of(cx).as_deref(), Some("avatar:a-bob"), "A is quiet");

    e.say(CallEvent::Speaking(vec!["a-bob".into(), "a-ada".into()]));
    cx.run_until_parked();
    assert_eq!(
        focus_of(cx).as_deref(),
        Some("avatar:a-bob"),
        "the focused person still speaks: no move"
    );

    e.say(CallEvent::Speaking(vec!["a-ada".into()]));
    cx.run_until_parked();
    assert_eq!(
        focus_of(cx).as_deref(),
        Some("avatar:a-ada"),
        "B went quiet"
    );

    e.say(CallEvent::Speaking(vec!["a-me".into()]));
    cx.run_until_parked();
    assert_eq!(
        focus_of(cx).as_deref(),
        Some("avatar:a-ada"),
        "the self view never takes the focus"
    );

    e.say(CallEvent::Speaking(vec![]));
    cx.run_until_parked();
    assert_eq!(focus_of(cx).as_deref(), Some("avatar:a-ada"), "sticky");
}

#[gpui::test]
async fn the_focus_falls_back_when_the_focused_person_leaves(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    roster(&e, &["a-ada", "a-bob", "a-cy"]);
    cx.run_until_parked();
    e.say(CallEvent::Speaking(vec!["a-ada".into()]));
    cx.run_until_parked();
    assert_eq!(focus_of(cx).as_deref(), Some("avatar:a-ada"));

    // Ada keeps the focus while she and Cy speak; she leaves: Cy, a current
    // speaker.
    e.say(CallEvent::Speaking(vec!["a-ada".into(), "a-cy".into()]));
    cx.run_until_parked();
    assert_eq!(focus_of(cx).as_deref(), Some("avatar:a-ada"));
    roster(&e, &["a-bob", "a-cy"]);
    cx.run_until_parked();
    assert_eq!(focus_of(cx).as_deref(), Some("avatar:a-cy"));

    // Cy leaves and nobody speaks: the first other person.
    e.say(CallEvent::Speaking(vec![]));
    roster(&e, &["a-bob"]);
    cx.run_until_parked();
    assert_eq!(focus_of(cx).as_deref(), Some("avatar:a-bob"));
    roster(&e, &[]);
    cx.run_until_parked();
    assert_eq!(focus_of(cx), None, "alone: no focus, the host shows self");
}

#[gpui::test]
async fn the_stage_layout_toggles_and_lasts_for_the_session(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    roster(&e, &["a-ada"]);
    cx.run_until_parked();
    assert_eq!(stage(cx).mode, components::StageLayout::Speaker);
    cx.update(CallManager::toggle_stage_layout);
    assert_eq!(stage(cx).mode, components::StageLayout::Grid);
    cx.update(CallManager::toggle_stage_layout);
    assert_eq!(stage(cx).mode, components::StageLayout::Speaker);
}

#[gpui::test]
async fn the_mini_window_follows_the_sticky_focus(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    roster(&e, &["a-ada", "a-bob"]);
    e.say(CallEvent::Speaking(vec!["a-ada".into()]));
    cx.run_until_parked();
    e.say(CallEvent::Speaking(vec!["a-ada".into(), "a-bob".into()]));
    cx.run_until_parked();
    let only = stage(cx).speaker_only();
    assert_eq!(only.cameras.len(), 1);
    assert_eq!(only.cameras[0].id.as_ref(), "avatar:a-ada");
}

fn gestures(cx: &mut TestAppContext) -> (bool, bool, Vec<String>, Vec<(String, String)>) {
    cx.update(|cx| {
        let m = cx.global::<CallManagerHandle>().0.read(cx);
        (
            m.gestures_supported(),
            m.hand_up(),
            m.raised_hands().to_vec(),
            m.recent_reactions()
                .map(|r| (r.attendee_id.clone(), r.emoji.clone()))
                .collect(),
        )
    })
}

fn hand_event(a: &str, up: bool) -> CallEvent {
    CallEvent::Hand {
        attendee_id: a.into(),
        external_user_id: format!("u-{a}"),
        up,
    }
}

fn reaction_event(a: &str, emoji: &str) -> CallEvent {
    CallEvent::Reaction {
        attendee_id: a.into(),
        external_user_id: format!("u-{a}"),
        emoji: emoji.into(),
    }
}

#[gpui::test]
async fn gestures_are_supported_only_when_the_join_has_a_codec(cx: &mut TestAppContext) {
    let (r, _e) = native_setup(cx, "native", true);
    assert!(!gestures(cx).0, "no call yet");
    join(&r.session, "C1", cx);
    assert!(gestures(cx).0);

    let (r, _e) = native_setup(cx, "native", true);
    r.provider.set_native_call_gestures(false);
    join(&r.session, "C1", cx);
    assert!(!gestures(cx).0);
}

#[gpui::test]
async fn toggling_the_hand_asks_the_engine_and_tracks_our_own_hand(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    cx.update(CallManager::toggle_hand);
    assert!(gestures(cx).1);
    cx.update(CallManager::toggle_hand);
    assert!(!gestures(cx).1);
    assert_eq!(*e.0.hands.lock().unwrap(), vec![true, false]);
}

#[gpui::test]
async fn only_the_fixed_reactions_are_sent(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    cx.update(|cx| CallManager::send_reaction("tada", cx));
    cx.update(|cx| CallManager::send_reaction("not-in-the-set", cx));
    cx.update(|cx| CallManager::send_reaction("+1", cx));
    assert_eq!(*e.0.reactions.lock().unwrap(), vec!["tada", "+1"]);
    // The service does not echo our own: they show locally, as ours.
    assert_eq!(
        gestures(cx).3,
        vec![
            (String::new(), "tada".to_owned()),
            (String::new(), "+1".to_owned())
        ]
    );
}

#[gpui::test]
async fn hands_follow_events_and_leave_with_the_person(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    roster(&e, &["a-ada", "a-bob"]);
    e.say(hand_event("a-ada", true));
    e.say(hand_event("a-bob", true));
    e.say(hand_event("a-ada", true));
    cx.run_until_parked();
    assert_eq!(gestures(cx).2, vec!["a-ada", "a-bob"]);
    e.say(hand_event("a-ada", false));
    cx.run_until_parked();
    assert_eq!(gestures(cx).2, vec!["a-bob"]);
    // Bob leaves the call: his hand goes with him.
    roster(&e, &["a-ada"]);
    cx.run_until_parked();
    assert!(gestures(cx).2.is_empty());
}

#[gpui::test]
async fn recent_reactions_are_kept_bounded_newest_last(cx: &mut TestAppContext) {
    let (r, e) = native_setup(cx, "native", true);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    for i in 0..20 {
        e.say(reaction_event("a-ada", &format!("e{i}")));
    }
    cx.run_until_parked();
    let got = gestures(cx).3;
    assert_eq!(got.len(), 8);
    assert_eq!(got.first().unwrap().1, "e12");
    assert_eq!(got.last().unwrap().1, "e19");
}

#[gpui::test]
async fn a_rejoin_clears_the_hands_and_reactions(cx: &mut TestAppContext) {
    let (r, e) = live_rejoin_rig(cx, NATIVE_UNMUTED);
    let _ = &r;
    cx.update(CallManager::toggle_hand);
    e.say(hand_event("a-ada", true));
    e.say(reaction_event("a-ada", "heart"));
    cx.run_until_parked();
    assert!(!gestures(cx).2.is_empty());
    e.drop_connection();
    cx.run_until_parked();
    let g = gestures(cx);
    assert!(!g.1 && g.2.is_empty() && g.3.is_empty());
}

fn stage_gestures(cx: &mut TestAppContext) -> parla::call_manager::StageGestures {
    cx.update(|cx| {
        let m = cx.global::<CallManagerHandle>().0.read(cx);
        let model = m.video_stage(cx);
        m.stage_gestures(&model, std::time::Instant::now(), cx)
    })
}

#[gpui::test]
async fn a_raised_hand_maps_to_the_tile_of_that_person_and_our_own(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    roster(&e, &["a-ada", "a-bob"]);
    e.say(hand_event("a-bob", true));
    cx.run_until_parked();
    let g = stage_gestures(cx);
    assert_eq!(g.hands.len(), 1);
    assert_eq!(g.hands[0].as_ref(), "avatar:a-bob");

    cx.update(CallManager::toggle_hand);
    let g = stage_gestures(cx);
    assert!(g.hands.iter().any(|h| h.as_ref() == "own"), "our own tile");

    e.say(hand_event("a-bob", false));
    cx.run_until_parked();
    assert_eq!(stage_gestures(cx).hands.len(), 1, "only ours is left");
}

#[gpui::test]
async fn a_reaction_shows_on_its_tile_until_it_expires(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    roster(&e, &["a-ada"]);
    e.say(reaction_event("a-ada", "clap"));
    e.say(reaction_event("a-ada", "tada"));
    cx.run_until_parked();
    let g = stage_gestures(cx);
    assert_eq!(g.reactions.len(), 1, "the newest per tile");
    assert_eq!(g.reactions[0].0.as_ref(), "avatar:a-ada");
    assert_eq!(g.reactions[0].1.as_ref(), "tada");
    let wait = g.next_expiry.expect("a timer is due");
    assert!(wait <= parla::call_manager::REACTION_SHOWN);

    // Past the display time nothing is shown and no timer is wanted.
    let later = std::time::Instant::now() + parla::call_manager::REACTION_SHOWN;
    let g = cx.update(|cx| {
        let m = cx.global::<CallManagerHandle>().0.read(cx);
        let model = m.video_stage(cx);
        m.stage_gestures(&model, later, cx)
    });
    assert!(g.reactions.is_empty() && g.next_expiry.is_none());
}

#[gpui::test]
async fn picking_a_camera_saves_it_and_switches_the_live_video(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    cx.update(|cx| CallManager::toggle_devices(DevicePanel::Camera, cx));
    cx.run_until_parked();
    let menu = bar(cx).unwrap().devices.unwrap();
    assert_eq!(menu.open, Some(DevicePanel::Camera));
    assert_eq!(menu.cameras, ["FaceTime HD Camera", "USB Camera"]);

    // With the camera off the choice is only saved.
    cx.update(|cx| CallManager::pick_camera(Some("FaceTime HD Camera".into()), cx));
    cx.run_until_parked();
    assert!(e.0.video_asks.lock().unwrap().is_empty());
    let menu = bar(cx).unwrap().devices.unwrap();
    assert_eq!(menu.open, None);
    assert_eq!(menu.camera.as_deref(), Some("FaceTime HD Camera"));

    cx.update(CallManager::toggle_camera);
    e.say(CallEvent::LocalVideo {
        kind: VideoKind::Camera,
        state: LocalVideoState::On,
    });
    cx.run_until_parked();
    cx.update(|cx| CallManager::pick_camera(Some("USB Camera".into()), cx));
    cx.run_until_parked();
    assert_eq!(
        *e.0.cameras.lock().unwrap(),
        [
            Some("FaceTime HD Camera".to_string()),
            Some("USB Camera".to_string())
        ],
        "the running camera switches"
    );
    assert_eq!(video_controls(cx).camera, VideoControl::On);
    assert_eq!(e.0.leaves.load(Ordering::SeqCst), 0);
    assert!(e.reopens().is_empty());
    let file = std::fs::read_to_string(ConfigPaths::at(r._dir.path()).settings).unwrap();
    let v: serde_json::Value = serde_json::from_str(&file).unwrap();
    assert_eq!(v["calls"]["camera"], "USB Camera");

    cx.update(|cx| CallManager::pick_camera(None, cx));
    cx.run_until_parked();
    assert_eq!(e.0.cameras.lock().unwrap().last(), Some(&None));
}

#[gpui::test]
async fn a_hot_plugged_camera_appears_in_the_open_list(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    cx.update(|cx| CallManager::toggle_devices(DevicePanel::Camera, cx));
    cx.run_until_parked();
    *e.0.camera_list.lock().unwrap() = Some(vec!["iPhone Camera".into()]);
    manager(cx).update(cx, |m, cx| {
        m.audio_devices_changed(
            DeviceChange {
                cameras: true,
                ..Default::default()
            },
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(bar(cx).unwrap().devices.unwrap().cameras, ["iPhone Camera"]);
    assert!(e.reopens().is_empty());
}

/// What a system notification may say while a display or a region is shared
/// with "hide Parla" on: whoever watches the share must not read it.
mod notifications_while_sharing {
    use std::cell::RefCell;

    use super::*;
    use components::{SharePickerEvent as P, ShareTab};
    use domain::ConversationId;
    use domain::Ring;
    use domain::notify::Notification;
    use domain::test_support::msg;
    use gpui::{App, SystemNotificationResponse};
    use parla::notifications::{
        DockBadge, NotificationSound, Notifier, RING_JOIN, actions, body, ring_tag, tag, title,
    };
    use settings::WorkspaceKey;

    /// One thing the notifier was asked for, as the system would show it.
    #[derive(Clone, Debug, PartialEq)]
    enum Told {
        Show {
            tag: String,
            title: String,
            body: String,
            buttons: usize,
        },
        Dismiss(String),
        Ring(String),
        StopRing,
        Badge(DockBadge),
    }

    #[derive(Clone, Default)]
    struct FakeNotifier(Rc<RefCell<Vec<Told>>>);

    impl Notifier for FakeNotifier {
        fn show(&self, n: &Notification, cx: &mut App) {
            let l = i18n::gpui::localizer(cx);
            self.0.borrow_mut().push(Told::Show {
                tag: tag(n),
                title: title(n, &l),
                body: body(n, &l),
                buttons: actions(n, &l).len(),
            });
        }
        fn dismiss_conversation(&self, _: &WorkspaceKey, c: &ConversationId, _: &mut App) {
            self.0.borrow_mut().push(Told::Dismiss(c.0.to_string()));
        }
        fn set_badge(&self, _: Option<u32>, _: &mut App) {}
        fn show_badge(&self, badge: DockBadge, _: &mut App) {
            self.0.borrow_mut().push(Told::Badge(badge));
        }
        fn ring(&self, _: &WorkspaceKey, _: &Ring, caller: &str, _: &mut App) {
            self.0.borrow_mut().push(Told::Ring(caller.into()));
        }
        fn stop_ring(&self, _: &WorkspaceKey, _: &ConversationId, _: &mut App) {
            self.0.borrow_mut().push(Told::StopRing);
        }
    }

    #[derive(Clone, Default)]
    struct FakeSound(Rc<RefCell<Vec<String>>>);

    impl NotificationSound for FakeSound {
        fn play(&self, id: &str) {
            self.0.borrow_mut().push(id.into());
        }
    }

    struct Fixture {
        r: Rig,
        e: FakeEngine,
        told: FakeNotifier,
        sound: FakeSound,
        next: usize,
    }

    /// A native call ready to join, with the recording notifier installed.
    fn fixture(cx: &mut TestAppContext) -> Fixture {
        let (dir, fake) = init(cx, "native", true);
        let (told, sound) = (FakeNotifier::default(), FakeSound::default());
        cx.update(|cx| {
            Notifications::new(Rc::new(told.clone()))
                .with_sound(Rc::new(sound.clone()))
                .install(cx)
        });
        let e = FakeEngine::default();
        e.0.video.store(true, Ordering::SeqCst);
        let engine = e.clone();
        manager(cx).update(cx, |m, _| m.set_native_engine(Some(Arc::new(engine))));
        let (provider, session) = session(cx, "w1", native_caps());
        provider.push(ProviderEvent::Connected { reconnect: false });
        cx.run_until_parked();
        live_call(&provider, "C1", false);
        cx.run_until_parked();
        Fixture {
            r: Rig {
                _dir: dir,
                fake,
                provider,
                session,
            },
            e,
            told,
            sound,
            next: 1,
        }
    }

    /// The same, in the live call.
    fn in_call(cx: &mut TestAppContext) -> Fixture {
        let f = fixture(cx);
        join(&f.r.session, "C1", cx);
        f.e.say(CallEvent::Live);
        cx.run_until_parked();
        f
    }

    fn screen(f: &Fixture, state: LocalVideoState, cx: &mut TestAppContext) {
        f.e.say(CallEvent::LocalVideo {
            kind: VideoKind::Screen,
            state,
        });
        cx.run_until_parked();
    }

    fn pick(events: &[P], cx: &mut TestAppContext) {
        cx.update(CallManager::toggle_screen);
        cx.run_until_parked();
        for ev in events {
            let ev = *ev;
            cx.update(|cx| CallManager::share_picker_event(ev, cx));
            cx.run_until_parked();
        }
    }

    /// Posts a direct message; returns the title and body the system got.
    fn post(f: &mut Fixture, cx: &mut TestAppContext) -> (String, String) {
        f.next += 1;
        let ts = format!("{}.000000", f.next);
        let before = f.told.0.borrow().len();
        f.r.provider
            .push(ProviderEvent::MessagePosted(msg("D1", &ts, "the secret")));
        cx.run_until_parked();
        let told = f.told.0.borrow();
        told[before..]
            .iter()
            .find_map(|t| match t {
                Told::Show { title, body, .. } => Some((title.clone(), body.clone())),
                _ => None,
            })
            .expect("a notification was shown")
    }

    fn full() -> (String, String) {
        ("Ada".into(), "the secret".into())
    }

    fn neutral() -> (String, String) {
        ("New message".into(), String::new())
    }

    #[gpui::test]
    async fn a_display_share_hides_who_wrote_and_what_until_it_stops(cx: &mut TestAppContext) {
        let mut f = in_call(cx);
        assert_eq!(post(&mut f, cx), full(), "in a call, nothing shared");

        share_first(cx);
        assert_eq!(post(&mut f, cx), neutral(), "while the share starts");
        screen(&f, LocalVideoState::On, cx);
        assert_eq!(post(&mut f, cx), neutral(), "while it is shared");

        cx.update(CallManager::toggle_screen);
        cx.run_until_parked();
        assert_eq!(post(&mut f, cx), neutral(), "until the engine stopped it");
        screen(&f, LocalVideoState::Off, cx);
        assert_eq!(post(&mut f, cx), full(), "the share is over");
    }

    /// Shares a display, stops, and shares a window right away; the engine
    /// then says `answers`. The window films nothing private, but the display
    /// may until the engine says its share is over.
    fn window_after_display(answers: &[LocalVideoState], cx: &mut TestAppContext) {
        let mut f = in_call(cx);
        share_first(cx);
        screen(&f, LocalVideoState::On, cx);
        cx.update(CallManager::toggle_screen);
        cx.run_until_parked();
        pick(&[P::Tab(ShareTab::Window), P::Share], cx);
        assert_eq!(video_controls(cx).screen, VideoControl::Starting);
        assert_eq!(post(&mut f, cx), neutral(), "the display may be filmed");
        for state in answers {
            screen(&f, state.clone(), cx);
            assert_eq!(post(&mut f, cx), full(), "{state:?}");
        }
        assert_eq!(video_controls(cx).screen, VideoControl::On);
    }

    #[gpui::test]
    async fn a_window_share_right_after_a_display_share_waits_for_its_end(cx: &mut TestAppContext) {
        window_after_display(&[LocalVideoState::Off, LocalVideoState::On], cx);
    }

    /// The engine's two answers can become one: only the last is heard.
    #[gpui::test]
    async fn a_window_share_that_is_on_ends_the_display_share_before_it(cx: &mut TestAppContext) {
        window_after_display(&[LocalVideoState::On], cx);
    }

    #[gpui::test]
    async fn a_second_display_share_right_after_the_first_stays_hidden(cx: &mut TestAppContext) {
        let mut f = in_call(cx);
        share_first(cx);
        screen(&f, LocalVideoState::On, cx);
        cx.update(CallManager::toggle_screen);
        cx.run_until_parked();
        share_first(cx);
        for state in [LocalVideoState::Off, LocalVideoState::On] {
            assert_eq!(post(&mut f, cx), neutral(), "before {state:?}");
            screen(&f, state, cx);
        }
        assert_eq!(post(&mut f, cx), neutral(), "the second one is on");
    }

    #[gpui::test]
    async fn a_region_share_hides_the_text_until_its_capture_breaks(cx: &mut TestAppContext) {
        let mut f = in_call(cx);
        let _log = region::hook(cx);
        region::select(cx);
        assert_eq!(post(&mut f, cx), full(), "a region being chosen");
        region::confirm(region::RECT, cx);
        assert_eq!(post(&mut f, cx), neutral());
        screen(&f, LocalVideoState::On, cx);
        assert_eq!(post(&mut f, cx), neutral());
        screen(&f, LocalVideoState::Failed("display gone".into()), cx);
        assert_eq!(post(&mut f, cx), full());
    }

    #[gpui::test]
    async fn a_share_that_does_not_start_gives_the_text_back(cx: &mut TestAppContext) {
        let mut f = in_call(cx);
        for state in [
            LocalVideoState::Failed("no capture".into()),
            LocalVideoState::Denied,
            LocalVideoState::OwnWindows,
        ] {
            share_first(cx);
            assert_eq!(post(&mut f, cx), neutral());
            screen(&f, state, cx);
            assert_eq!(post(&mut f, cx), full());
        }
    }

    #[gpui::test]
    async fn the_end_of_the_call_gives_the_text_back(cx: &mut TestAppContext) {
        let mut f = in_call(cx);
        share_first(cx);
        screen(&f, LocalVideoState::On, cx);
        assert_eq!(post(&mut f, cx), neutral());
        cx.update(CallManager::leave);
        cx.run_until_parked();
        assert_eq!(post(&mut f, cx), full(), "this person left");

        join(&f.r.session, "C1", cx);
        f.e.say(CallEvent::Live);
        cx.run_until_parked();
        share_first(cx);
        screen(&f, LocalVideoState::On, cx);
        assert_eq!(post(&mut f, cx), neutral());
        f.e.say(CallEvent::Left);
        cx.run_until_parked();
        assert_eq!(post(&mut f, cx), full(), "the call ended");
    }

    /// The new connection starts with the share off.
    #[gpui::test]
    async fn a_lost_connection_gives_the_text_back(cx: &mut TestAppContext) {
        let mut f = in_call(cx);
        share_first(cx);
        screen(&f, LocalVideoState::On, cx);
        assert_eq!(post(&mut f, cx), neutral());
        f.e.drop_connection();
        cx.run_until_parked();
        assert_eq!((f.e.joins(), f.e.leaves()), (2, 1), "it rejoined");
        assert_eq!(post(&mut f, cx), full());
    }

    /// Leaving takes the engine a moment, and it may still be filming then.
    #[gpui::test]
    async fn the_text_stays_hidden_until_the_engine_has_left(cx: &mut TestAppContext) {
        let f = in_call(cx);
        share_first(cx);
        screen(&f, LocalVideoState::On, cx);
        f.told.0.borrow_mut().clear();
        cx.update(|cx| {
            CallManager::leave(cx);
            let hub = cx.global::<Notifications>().clone();
            hub.show(sample("9.000000"), cx);
        });
        assert_eq!(f.e.0.leaves.load(Ordering::SeqCst), 0, "still leaving");
        assert!(
            matches!(&f.told.0.borrow()[..], [.., Told::Show { title, body, .. }]
                if title == "New message" && body.is_empty()),
            "{:?}",
            f.told.0.borrow()
        );
        cx.run_until_parked();
        assert_eq!(f.e.0.leaves.load(Ordering::SeqCst), 1);
        f.told.0.borrow_mut().clear();
        cx.update(|cx| {
            let hub = cx.global::<Notifications>().clone();
            hub.show(sample("10.000000"), cx);
        });
        assert!(
            matches!(&f.told.0.borrow()[..], [Told::Show { title, .. }] if title == "Ada"),
            "{:?}",
            f.told.0.borrow()
        );
    }

    fn sample(t: &str) -> Notification {
        Notification {
            workspace: WorkspaceKey::new("fake", "w1"),
            conversation: cid("D1"),
            message: domain::test_support::mid("D1", t),
            thread: None,
            author: "Ada".into(),
            channel: None,
            text: "the secret".into(),
            file_count: 0,
            file_name: None,
            sound: None,
        }
    }

    #[gpui::test]
    async fn a_window_share_and_the_option_off_change_nothing(cx: &mut TestAppContext) {
        let mut f = in_call(cx);
        for events in [
            &[P::Tab(ShareTab::Window), P::Share][..],
            &[P::ToggleHideOwn, P::Share][..],
        ] {
            pick(events, cx);
            assert_eq!(post(&mut f, cx), full(), "{events:?}");
            screen(&f, LocalVideoState::On, cx);
            assert_eq!(post(&mut f, cx), full(), "{events:?}");
            cx.update(CallManager::toggle_screen);
            cx.run_until_parked();
            assert_eq!(post(&mut f, cx), full(), "{events:?}");
            screen(&f, LocalVideoState::Off, cx);
        }
        assert!(
            !f.told
                .0
                .borrow()
                .iter()
                .any(|t| matches!(t, Told::Dismiss(_))),
            "nothing on screen is removed"
        );
    }

    /// The system's dialog does not say what was picked, so the text is
    /// neutral; dismissing the dialog shares nothing.
    #[gpui::test]
    async fn the_system_share_dialog_hides_the_text_until_dismissed(cx: &mut TestAppContext) {
        let mut f = fixture(cx);
        f.e.0.system_dialog.store(true, Ordering::SeqCst);
        join(&f.r.session, "C1", cx);
        f.e.say(CallEvent::Live);
        cx.run_until_parked();
        cx.update(CallManager::toggle_screen);
        cx.run_until_parked();
        assert_eq!(post(&mut f, cx), neutral());
        screen(&f, LocalVideoState::Off, cx);
        assert_eq!(video_controls(cx).screen, VideoControl::Off);
        assert_eq!(post(&mut f, cx), full());
    }

    #[gpui::test]
    async fn a_share_removes_the_notifications_already_on_screen(cx: &mut TestAppContext) {
        let mut f = in_call(cx);
        assert_eq!(post(&mut f, cx), full());
        f.told.0.borrow_mut().clear();
        share_first(cx);
        assert_eq!(*f.told.0.borrow(), [Told::Dismiss("D1".into())]);
    }

    #[gpui::test]
    async fn the_sound_the_badge_and_the_buttons_do_not_change(cx: &mut TestAppContext) {
        let mut f = in_call(cx);
        post(&mut f, cx);
        let before = f.sound.0.borrow().clone();
        assert_eq!(before.len(), 1);
        share_first(cx);
        f.told.0.borrow_mut().clear();
        post(&mut f, cx);
        cx.update(|cx| {
            let hub = cx.global::<Notifications>().clone();
            hub.set_mentions(&WorkspaceKey::new("fake", "w1"), 7, cx);
        });
        assert_eq!(*f.sound.0.borrow(), [before.clone(), before].concat());
        let told = f.told.0.borrow();
        assert!(
            told.iter()
                .any(|t| matches!(t, Told::Show { tag, buttons: 2, .. }
                    if tag == "fake/w1/D1/3.000000")),
            "{told:?}"
        );
        assert!(told.contains(&Told::Badge(DockBadge::Count(7))), "{told:?}");
    }

    #[gpui::test]
    async fn a_click_on_the_neutral_notification_opens_its_conversation(cx: &mut TestAppContext) {
        let (r, e) = video_setup(cx);
        join(&r.session, "C1", cx);
        e.say(CallEvent::Live);
        cx.run_until_parked();
        share_first(cx);
        r.provider.push(ProviderEvent::MessagePosted(msg(
            "D1",
            "2.000000",
            "the secret",
        )));
        cx.run_until_parked();
        let shown = cx.delivered_system_notifications();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].title.as_ref(), "New message");
        assert_eq!(shown[0].body.as_ref(), "");
        assert_ne!(
            r.session.read_with(cx, |s, _| s.selected().cloned()),
            Some(cid("D1"))
        );
        cx.simulate_system_notification_response(SystemNotificationResponse {
            tag: shown[0].tag.clone(),
            action_id: None,
        });
        cx.run_until_parked();
        assert_eq!(
            r.session.read_with(cx, |s, _| s.selected().cloned()),
            Some(cid("D1"))
        );
    }

    fn ring_in(f: &Fixture, id: &str, cx: &mut TestAppContext) {
        f.r.provider.push(ProviderEvent::LiveCallRing {
            conversation: cid("D1"),
            live_call: LiveCallId(Arc::from(id)),
            from: uid("u2"),
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    async fn a_missed_call_does_not_say_who_called(cx: &mut TestAppContext) {
        let f = in_call(cx);
        share_first(cx);
        f.told.0.borrow_mut().clear();
        ring_in(&f, "H9", cx);
        let told = f.told.0.borrow();
        assert!(
            told.iter()
                .any(|t| matches!(t, Told::Show { title, body, buttons: 0, .. }
                    if title == "Missed call" && body.is_empty())),
            "{told:?}"
        );
    }

    /// A ring that began before the share is shown again without the caller,
    /// so Join and Decline stay.
    #[gpui::test]
    async fn a_ring_already_showing_loses_its_caller(cx: &mut TestAppContext) {
        let f = fixture(cx);
        ring_in(&f, "H9", cx);
        assert!(f.told.0.borrow().contains(&Told::Ring("Ada".into())));
        join(&f.r.session, "C1", cx);
        f.e.say(CallEvent::Live);
        cx.run_until_parked();
        assert!(cx.update(|cx| cx.global::<Ringer>().active().is_some()));
        f.told.0.borrow_mut().clear();
        share_first(cx);
        assert_eq!(*f.told.0.borrow(), [Told::Ring("Someone".into())]);

        // Its Join button is still the ring's.
        let ws = WorkspaceKey::new("fake", "w1");
        cx.simulate_system_notification_response(SystemNotificationResponse {
            tag: ring_tag(&ws, &cid("D1")).into(),
            action_id: Some(RING_JOIN.into()),
        });
        cx.run_until_parked();
        assert!(cx.update(|cx| cx.global::<Ringer>().active().is_none()));
    }

    #[gpui::test]
    async fn a_reminder_does_not_show_its_text(cx: &mut TestAppContext) {
        let f = in_call(cx);
        share_first(cx);
        f.told.0.borrow_mut().clear();
        cx.update(|cx| {
            let mut n = sample("1.000000");
            n.conversation = ConversationId(Arc::from("reminder:1"));
            n.author = "Reminder".into();
            cx.global::<Notifications>().clone().show(n, cx);
        });
        assert!(
            matches!(&f.told.0.borrow()[..], [Told::Show { title, body, buttons: 0, .. }]
                if title == "Reminder" && body.is_empty()),
            "{:?}",
            f.told.0.borrow()
        );
    }
}
