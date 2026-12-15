//! The composer's clip recorder (composer-063, composer-066, channel-073):
//! the state machine, and the record button, recorder, review and send
//! through a fake capture backend.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use components::clip_recorder::{
    ClipBackend, ClipCapture, ClipRecorderBackend, ClipRequest, Level, MAX_CLIP_MS, RecordKind,
    RecordedClip, RecorderEffect as E, RecorderEvents, RecorderFailure, RecorderInput as I, RecorderState as S,
    WAVE_BARS, Wave, step,
};
use components::{Composer, ComposerSource};
use domain::test_support::{cid, uid};
use domain::{Capabilities, ConversationId, MessageTs, MessageWindow, UserId};
use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};

fn clip(name: &str, ms: u64) -> RecordedClip {
    RecordedClip {
        path: PathBuf::from(name),
        duration_ms: ms,
        kind: RecordKind::Audio,
    }
}

fn lvl(ms: u64) -> I {
    I::Level(Level {
        elapsed_ms: ms,
        peak: 0.5,
    })
}

// ---- state machine ----

#[test]
fn open_starts_a_capture_and_levels_move_the_clock() {
    let (s, fx) = step(S::Idle, I::Open);
    assert_eq!(s, S::Starting);
    assert_eq!(fx, vec![E::Start]);
    let (s, fx) = step(s, lvl(100));
    assert!(fx.is_empty());
    let (s, _) = step(s, lvl(200));
    assert_eq!(s.elapsed_ms(), Some(200));
    assert_eq!(s.wave().map(Wave::len), Some(2));
}

#[test]
fn the_wave_keeps_only_the_last_bars() {
    let mut s = step(S::Idle, I::Open).0;
    for i in 1..=(WAVE_BARS as u64 + 10) {
        s = step(s, lvl(i * 100)).0;
    }
    assert_eq!(s.wave().map(Wave::len), Some(WAVE_BARS));
}

#[test]
fn stop_finishes_the_file_then_opens_the_review() {
    let s = step(step(S::Idle, I::Open).0, lvl(3_000)).0;
    let (s, fx) = step(s, I::Stop);
    assert!(matches!(s, S::Finishing { send: false, .. }));
    assert_eq!(fx, vec![E::Stop]);
    let (s, fx) = step(s, I::Finished(Ok(clip("a.m4a", 3_000))));
    assert_eq!(s, S::Review(clip("a.m4a", 3_000)));
    assert!(fx.is_empty());
}

#[test]
fn the_recorder_stops_itself_at_five_minutes() {
    let s = step(step(S::Idle, I::Open).0, lvl(MAX_CLIP_MS - 100)).0;
    assert!(matches!(s, S::Recording { .. }));
    let (s, fx) = step(s, lvl(MAX_CLIP_MS));
    assert!(matches!(
        s,
        S::Finishing {
            elapsed_ms: MAX_CLIP_MS,
            send: false,
            ..
        }
    ));
    assert_eq!(fx, vec![E::Stop]);
}

#[test]
fn discard_while_recording_cancels_the_capture() {
    let s = step(step(S::Idle, I::Open).0, lvl(1_000)).0;
    let (s, fx) = step(s, I::Discard);
    assert_eq!(s, S::Idle);
    assert_eq!(fx, vec![E::Cancel]);
}

#[test]
fn send_while_recording_sends_without_a_caption_once_finished() {
    let s = step(step(S::Idle, I::Open).0, lvl(1_000)).0;
    let (s, fx) = step(s, I::SendNow);
    assert_eq!(fx, vec![E::Stop]);
    let (s, fx) = step(s, I::Finished(Ok(clip("a.m4a", 1_000))));
    assert_eq!(s, S::Idle);
    assert_eq!(
        fx,
        vec![E::Upload {
            clip: clip("a.m4a", 1_000),
            caption: false
        }]
    );
}

#[test]
fn review_retake_discard_and_send() {
    let review = S::Review(clip("a.m4a", 2_000));
    let (s, fx) = step(review.clone(), I::Retake);
    assert_eq!(s, S::Starting);
    assert_eq!(fx, vec![E::Delete("a.m4a".into()), E::Start]);
    let (s, fx) = step(review.clone(), I::Discard);
    assert_eq!(s, S::Idle);
    assert_eq!(fx, vec![E::Delete("a.m4a".into())]);
    let (s, fx) = step(review, I::Send);
    assert_eq!(s, S::Idle);
    assert_eq!(
        fx,
        vec![E::Upload {
            clip: clip("a.m4a", 2_000),
            caption: true
        }]
    );
}

#[test]
fn a_refusal_fails_and_close_returns_to_idle() {
    let (s, _) = step(S::Idle, I::Open);
    let (s, fx) = step(s, I::Finished(Err(RecorderFailure::Denied)));
    assert_eq!(s, S::Failed(RecorderFailure::Denied));
    assert!(fx.is_empty());
    assert_eq!(step(s.clone(), I::Discard).0, S::Idle);
    // Trying again asks again.
    assert_eq!(step(s, I::Open), (S::Starting, vec![E::Start]));
}

#[test]
fn restart_switches_the_kind_of_a_running_capture() {
    let s = step(step(S::Idle, I::Open).0, lvl(1_000)).0;
    let (s, fx) = step(s, I::Restart);
    assert_eq!(s, S::Starting);
    assert_eq!(fx, vec![E::Cancel, E::Start]);
    let (s, fx) = step(s, I::Restart);
    assert_eq!((s, fx), (S::Starting, vec![E::Cancel, E::Start]));
}

#[test]
fn restart_does_nothing_outside_a_recording() {
    assert_eq!(step(S::Idle, I::Restart), (S::Idle, vec![]));
    let review = S::Review(clip("a.m4a", 2_000));
    assert_eq!(step(review.clone(), I::Restart), (review, vec![]));
}

#[test]
fn a_dismissed_share_dialog_closes_without_a_failure() {
    let (s, _) = step(S::Idle, I::Open);
    let (s, fx) = step(s, I::Finished(Err(RecorderFailure::Cancelled)));
    assert_eq!((s, fx), (S::Idle, vec![]));
}

#[test]
fn camera_and_screen_denials_are_distinct_failures() {
    for why in [
        RecorderFailure::CameraDenied,
        RecorderFailure::ScreenDenied,
    ] {
        let (s, _) = step(S::Starting, I::Finished(Err(why)));
        assert_eq!(s, S::Failed(why));
        assert_ne!(why, RecorderFailure::Denied);
    }
}

#[test]
fn record_kinds_know_their_file_extension() {
    assert_eq!(RecordKind::Audio.extension(), "m4a");
    assert_eq!(RecordKind::Camera.extension(), "mp4");
    assert_eq!(RecordKind::Screen.extension(), "mp4");
}

// ---- composer with a fake backend ----

#[derive(Default)]
struct Log {
    starts: Vec<PathBuf>,
    started_kinds: Vec<RecordKind>,
    kinds: Vec<RecordKind>,
    stops: usize,
    cancels: usize,
    events: Option<RecorderEvents>,
}

type Shared = Rc<RefCell<Log>>;

struct FakeBackend(Shared, Vec<RecordKind>);

struct FakeCapture(Shared);

impl ClipCapture for FakeCapture {
    fn stop(&mut self) {
        self.0.borrow_mut().stops += 1;
    }
    fn cancel(&mut self) {
        self.0.borrow_mut().cancels += 1;
    }
}

impl ClipBackend for FakeBackend {
    fn device_name(&self, _cx: &gpui::App) -> Option<String> {
        Some("Desk microphone".into())
    }
    fn kinds(&self) -> &[RecordKind] {
        &self.1
    }
    fn start(
        &self,
        request: ClipRequest,
        events: RecorderEvents,
        _cx: &gpui::App,
    ) -> Box<dyn ClipCapture> {
        let mut log = self.0.borrow_mut();
        log.starts.push(request.path);
        log.started_kinds.push(request.kind);
        log.events = Some(events);
        Box::new(FakeCapture(self.0.clone()))
    }
}

type Sent = Rc<RefCell<Vec<(PathBuf, Option<String>)>>>;

struct Src {
    me: UserId,
    caps: Capabilities,
    sent: Sent,
}

impl ComposerSource for Src {
    fn window(&self, _: &ConversationId) -> Option<&MessageWindow> {
        None
    }
    fn self_user(&self) -> Option<&UserId> {
        Some(&self.me)
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn send_clip(
        &mut self,
        _c: ConversationId,
        _thread: Option<MessageTs>,
        clip: RecordedClip,
        caption: Option<String>,
        _cx: &mut gpui::App,
    ) {
        self.sent.borrow_mut().push((clip.path, caption));
    }
}

struct Rig<'a> {
    view: Entity<Composer<Src>>,
    log: Shared,
    sent: Sent,
    vcx: &'a mut VisualTestContext,
}

fn setup(cx: &mut TestAppContext, backend: bool) -> Rig<'_> {
    setup_kinds(cx, backend, vec![RecordKind::Audio])
}

fn setup_kinds(cx: &mut TestAppContext, backend: bool, kinds: Vec<RecordKind>) -> Rig<'_> {
    let log = Shared::default();
    let b = log.clone();
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        if backend {
            cx.set_global(ClipRecorderBackend(Rc::new(FakeBackend(b, kinds))));
        }
    });
    let sent = Sent::default();
    let s = sent.clone();
    let src = cx.new(move |_| Src {
        me: uid("u0"),
        caps: Capabilities {
            files: true,
            ..Capabilities::default()
        },
        sent: s,
    });
    let (view, vcx) = cx.add_window_view(move |_w, cx| Composer::new(src, cid("C1"), cx));
    vcx.update(|w, cx| {
        let h = view.read(cx).focus_handle(cx);
        w.focus(&h, cx);
    });
    vcx.run_until_parked();
    Rig {
        view,
        log,
        sent,
        vcx,
    }
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    vcx.run_until_parked();
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    vcx.simulate_click(b.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
}

fn drawn(vcx: &mut VisualTestContext, selector: &'static str) -> bool {
    vcx.run_until_parked();
    vcx.debug_bounds(selector).is_some()
}

fn state(r: &mut Rig) -> S {
    r.view.read_with(r.vcx, |c, _| c.recorder_state().clone())
}

fn level(r: &mut Rig, ms: u64) {
    r.log
        .borrow_mut()
        .events
        .as_mut()
        .expect("a capture runs")
        .level(Level {
            elapsed_ms: ms,
            peak: 0.6,
        });
    r.vcx.run_until_parked();
}

fn finish(r: &mut Rig, result: Result<RecordedClip, RecorderFailure>) {
    let events = r.log.borrow_mut().events.take().expect("a capture runs");
    events.finish(result);
    r.vcx.run_until_parked();
}

#[gpui::test]
fn without_a_backend_there_is_no_record_button(cx: &mut TestAppContext) {
    let r = setup(cx, false);
    assert!(!drawn(r.vcx, "composer-record"));
}

#[gpui::test]
fn record_stop_review_and_send_uploads_with_the_caption(cx: &mut TestAppContext) {
    let mut r = setup(cx, true);
    click(r.vcx, "composer-record");
    assert_eq!(r.log.borrow().starts.len(), 1);
    let path = r.log.borrow().starts[0].clone();
    assert_eq!(path.extension().and_then(|e| e.to_str()), Some("m4a"));
    assert!(drawn(r.vcx, "clip-recorder"));
    assert!(!drawn(r.vcx, "composer-input"));
    level(&mut r, 37_000);
    assert_eq!(state(&mut r).elapsed_ms(), Some(37_000));
    click(r.vcx, "clip-recorder-stop");
    assert_eq!(r.log.borrow().stops, 1);
    finish(&mut r, Ok(clip(path.to_str().unwrap(), 37_000)));
    assert!(drawn(r.vcx, "clip-review"));
    let caption = r
        .view
        .read_with(r.vcx, |c, _| c.clip_caption().cloned())
        .expect("the review has a caption field");
    r.vcx
        .update(|_, cx| caption.update(cx, |i, cx| i.set_text("standup notes", cx)));
    click(r.vcx, "clip-review-send");
    assert_eq!(
        *r.sent.borrow(),
        vec![(path, Some("standup notes".to_string()))]
    );
    assert_eq!(state(&mut r), S::Idle);
    assert!(drawn(r.vcx, "composer-input"));
}

#[gpui::test]
fn send_while_recording_sends_once_the_file_is_finished(cx: &mut TestAppContext) {
    let mut r = setup(cx, true);
    click(r.vcx, "composer-record");
    level(&mut r, 2_000);
    click(r.vcx, "clip-recorder-send");
    assert_eq!(r.log.borrow().stops, 1);
    assert!(r.sent.borrow().is_empty());
    finish(&mut r, Ok(clip("/tmp/x.m4a", 2_000)));
    assert_eq!(*r.sent.borrow(), vec![(PathBuf::from("/tmp/x.m4a"), None)]);
    assert_eq!(state(&mut r), S::Idle);
}

#[gpui::test]
fn the_recorder_stops_at_five_minutes(cx: &mut TestAppContext) {
    let mut r = setup(cx, true);
    click(r.vcx, "composer-record");
    level(&mut r, MAX_CLIP_MS);
    assert_eq!(r.log.borrow().stops, 1);
}

#[gpui::test]
fn discard_cancels_the_capture_and_closes(cx: &mut TestAppContext) {
    let mut r = setup(cx, true);
    click(r.vcx, "composer-record");
    level(&mut r, 1_000);
    click(r.vcx, "clip-recorder-discard");
    assert_eq!(r.log.borrow().cancels, 1);
    assert_eq!(state(&mut r), S::Idle);
    assert!(r.sent.borrow().is_empty());
}

#[gpui::test]
fn retake_deletes_the_clip_and_records_again(cx: &mut TestAppContext) {
    let mut r = setup(cx, true);
    let dir = std::env::temp_dir().join(format!("parla-clip-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("take.m4a");
    std::fs::write(&file, b"x").unwrap();
    click(r.vcx, "composer-record");
    click(r.vcx, "clip-recorder-stop");
    finish(&mut r, Ok(clip(file.to_str().unwrap(), 1_000)));
    click(r.vcx, "clip-review-retake");
    assert_eq!(r.log.borrow().starts.len(), 2);
    assert_eq!(state(&mut r), S::Starting);
    assert!(!file.exists(), "the old take is deleted");
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn a_refused_microphone_says_how_to_allow_it(cx: &mut TestAppContext) {
    let mut r = setup(cx, true);
    click(r.vcx, "composer-record");
    finish(&mut r, Err(RecorderFailure::Denied));
    assert_eq!(state(&mut r), S::Failed(RecorderFailure::Denied));
    assert!(drawn(r.vcx, "clip-recorder-error"));
    // The shortcut to the microphone privacy settings exists on macOS only.
    assert_eq!(
        drawn(r.vcx, "clip-recorder-settings"),
        cfg!(target_os = "macos")
    );
    click(r.vcx, "clip-recorder-close");
    assert_eq!(state(&mut r), S::Idle);
    assert!(drawn(r.vcx, "composer-input"));
}

#[gpui::test]
fn leaving_the_conversation_cancels_the_recording(cx: &mut TestAppContext) {
    let mut r = setup(cx, true);
    click(r.vcx, "composer-record");
    level(&mut r, 1_000);
    r.vcx
        .update(|_, cx| r.view.update(cx, |c, cx| c.set_conversation(cid("C2"), cx)));
    r.vcx.run_until_parked();
    assert_eq!(r.log.borrow().cancels, 1);
    assert_eq!(state(&mut r), S::Idle);
}

#[gpui::test]
fn without_an_uploads_folder_there_is_nowhere_to_record_and_no_button(cx: &mut TestAppContext) {
    // The browser app: no filesystem, so no uploads folder.
    let r = setup(cx, true);
    r.view.update(r.vcx, |c, cx| c.clear_upload_dir(cx));
    assert!(!drawn(r.vcx, "composer-record"));
    r.view.update(r.vcx, |c, cx| c.open_recorder(cx));
    assert!(r.log.borrow().starts.is_empty(), "no capture starts");
}

#[gpui::test]
fn the_kind_choice_shows_only_when_the_backend_offers_more_than_one(cx: &mut TestAppContext) {
    let mut r = setup(cx, true);
    click(r.vcx, "composer-record");
    assert!(!drawn(r.vcx, "clip-recorder-kind-camera"));
    assert!(!drawn(r.vcx, "clip-recorder-kind-audio"));
    // A single kind is only a label: clicking it restarts nothing.
    click(r.vcx, "clip-recorder-audio");
    assert_eq!(r.log.borrow().starts.len(), 1);
}

#[gpui::test]
fn choosing_camera_restarts_the_capture_as_an_mp4(cx: &mut TestAppContext) {
    let mut r = setup_kinds(
        cx,
        true,
        vec![RecordKind::Audio, RecordKind::Camera, RecordKind::Screen],
    );
    click(r.vcx, "composer-record");
    assert_eq!(r.log.borrow().started_kinds, vec![RecordKind::Audio]);
    click(r.vcx, "clip-recorder-kind-camera");
    assert_eq!(r.log.borrow().cancels, 1);
    assert_eq!(
        r.log.borrow().started_kinds,
        vec![RecordKind::Audio, RecordKind::Camera]
    );
    let path = r.log.borrow().starts[1].clone();
    assert_eq!(path.extension().and_then(|e| e.to_str()), Some("mp4"));
    click(r.vcx, "clip-recorder-kind-screen");
    assert_eq!(r.log.borrow().started_kinds.last(), Some(&RecordKind::Screen));
}

#[gpui::test]
fn a_dismissed_share_dialog_returns_to_the_composer(cx: &mut TestAppContext) {
    let mut r = setup_kinds(cx, true, vec![RecordKind::Audio, RecordKind::Screen]);
    click(r.vcx, "composer-record");
    click(r.vcx, "clip-recorder-kind-screen");
    finish(&mut r, Err(RecorderFailure::Cancelled));
    assert_eq!(state(&mut r), S::Idle);
    assert!(drawn(r.vcx, "composer-input"));
}
