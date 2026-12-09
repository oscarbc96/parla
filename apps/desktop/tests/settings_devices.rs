//! Settings › Calls camera and microphone checks: the camera picker, the
//! camera preview and the input level meter. Nothing starts on its own: the
//! preview and the meter run only after a press, and stop on Stop, when the
//! page is left and when the window closes. A refused permission shows the
//! way to System Settings.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use calls::frames::{TileKey, VideoFrame, VideoFrames};
use gpui::{
    Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TestAppContext, TouchPhase,
    VisualTestContext, point, px,
};
use i18n::LocalePref;
use parla::device_check::{CheckEnd, DeviceCheck, DeviceChecks, OnEnd, OnLevel};
use parla::settings_window::{Page, SettingsView, TestState};
use settings::{ConfigPaths, SettingsStore};

/// What the fake does when a check starts.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Answer {
    /// Runs: the preview shows a frame, the meter reports a level.
    #[default]
    Run,
    Deny,
}

#[derive(Default)]
struct State {
    /// Previews and meters running now (started and not dropped).
    previews: AtomicUsize,
    meters: AtomicUsize,
    /// The camera and microphone each start asked for.
    cameras: Mutex<Vec<Option<String>>>,
    microphones: Mutex<Vec<Option<String>>>,
    answer: Mutex<Answer>,
}

#[derive(Clone, Default)]
struct Fake(Arc<State>);

/// Counts itself out when dropped (the check stopped).
struct Running(Arc<State>, bool);

impl Drop for Running {
    fn drop(&mut self) {
        let n = if self.1 {
            &self.0.previews
        } else {
            &self.0.meters
        };
        n.fetch_sub(1, Ordering::SeqCst);
    }
}

impl DeviceCheck for Fake {
    fn has_camera(&self) -> bool {
        true
    }
    fn cameras(&self) -> Vec<String> {
        vec!["FaceTime HD Camera".into(), "USB Camera".into()]
    }
    fn preview(
        &self,
        camera: Option<String>,
        frames: Arc<VideoFrames>,
        on_end: OnEnd,
    ) -> Box<dyn Send> {
        self.0.cameras.lock().unwrap().push(camera);
        self.0.previews.fetch_add(1, Ordering::SeqCst);
        match *self.0.answer.lock().unwrap() {
            Answer::Run => {
                frames.put(
                    &TileKey::own(),
                    VideoFrame {
                        width: 4,
                        height: 2,
                        bgra: vec![200; 32],
                    },
                );
            }
            Answer::Deny => on_end(CheckEnd::Denied),
        }
        Box::new(Running(self.0.clone(), true))
    }
    fn level(
        &self,
        microphone: Option<String>,
        mut on_level: OnLevel,
        on_end: OnEnd,
    ) -> Box<dyn Send> {
        self.0.microphones.lock().unwrap().push(microphone);
        self.0.meters.fetch_add(1, Ordering::SeqCst);
        match *self.0.answer.lock().unwrap() {
            Answer::Run => on_level(0.6),
            Answer::Deny => on_end(CheckEnd::Denied),
        }
        Box::new(Running(self.0.clone(), false))
    }
}

fn setup(cx: &mut TestAppContext, settings: &str) -> (tempfile::TempDir, ConfigPaths, Fake) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    std::fs::write(&paths.settings, settings).unwrap();
    let p = paths.clone();
    let fake = Fake::default();
    let f = fake.clone();
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::init(
            cx,
            &[components::catalog(), parla::catalog()],
            LocalePref::Code("en".parse().unwrap()),
        );
        cx.set_global(SettingsStore::load(p));
        parla::settings_window::install_host(cx);
        cx.set_global(DeviceChecks(Arc::new(f)));
    });
    (dir, paths, fake)
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    paths: &ConfigPaths,
) -> (gpui::Entity<SettingsView>, &'a mut VisualTestContext) {
    let path = paths.settings.clone();
    let (view, vcx) = cx.add_window_view(move |_, _| {
        parla::settings_window::view_on(path, "1.2.3".into(), Page::Calls)
    });
    vcx.run_until_parked();
    (view, vcx)
}

/// Clicks `id`, scrolling the page first when it is below the window.
fn click(vcx: &mut VisualTestContext, id: &'static str) {
    let mut b = vcx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"));
    let win = vcx.update(|window, _| window.bounds());
    let below = b.origin.y + b.size.height + px(12.0) - win.size.height;
    if below > px(0.0) {
        vcx.simulate_event(ScrollEvent {
            position: point(win.size.width * 0.3, win.size.height * 0.5),
            delta: ScrollDelta::Pixels(point(px(0.0), -below)),
            modifiers: Modifiers::none(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
        vcx.run_until_parked();
        b = vcx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("{id} is drawn after scrolling"));
    }
    vcx.simulate_click(b.center(), Modifiers::none());
    vcx.run_until_parked();
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
}

fn running(f: &Fake) -> (usize, usize) {
    (
        f.0.previews.load(Ordering::SeqCst),
        f.0.meters.load(Ordering::SeqCst),
    )
}

#[gpui::test]
fn the_camera_picker_lists_cameras_and_saves_the_choice(cx: &mut TestAppContext) {
    let (_dir, paths, _fake) = setup(cx, "{}");
    let (_view, vcx) = open(cx, &paths);
    assert!(
        vcx.debug_bounds("settings-calls-camera-1").is_none(),
        "closed, it lists nothing"
    );
    click(vcx, "settings-calls-camera");
    click(vcx, "settings-calls-camera-1");
    vcx.update(|_, cx| cx.global_mut::<SettingsStore>().reload());
    vcx.run_until_parked();
    let camera = vcx.update(|_, cx| cx.global::<SettingsStore>().current().calls.camera.clone());
    assert_eq!(camera.as_deref(), Some("USB Camera"));
}

#[gpui::test]
fn opening_the_page_starts_no_camera_and_no_microphone(cx: &mut TestAppContext) {
    let (_dir, paths, fake) = setup(cx, "{}");
    let (view, vcx) = open(cx, &paths);
    draw(vcx);
    assert_eq!(running(&fake), (0, 0));
    assert!(fake.0.cameras.lock().unwrap().is_empty());
    let (preview, meter) = vcx.update(|_, cx| {
        let v = view.read(cx);
        (v.camera_preview_state(cx), v.microphone_test_state(cx))
    });
    assert_eq!((preview, meter), (TestState::Off, TestState::Off));
}

#[gpui::test]
fn the_preview_runs_from_its_button_on_the_chosen_camera_until_stop(cx: &mut TestAppContext) {
    let (_dir, paths, fake) = setup(cx, r#"{"calls": {"camera": "USB Camera"}}"#);
    let (view, vcx) = open(cx, &paths);
    click(vcx, "settings-calls-preview");
    assert_eq!(running(&fake), (1, 0));
    assert_eq!(
        *fake.0.cameras.lock().unwrap(),
        [Some("USB Camera".to_string())]
    );
    assert_eq!(
        vcx.update(|_, cx| view.read(cx).camera_preview_state(cx)),
        TestState::On
    );
    draw(vcx);
    assert!(
        vcx.debug_bounds("settings-calls-preview-frame").is_some(),
        "the frame is painted"
    );
    click(vcx, "settings-calls-preview");
    assert_eq!(running(&fake), (0, 0), "Stop stops the camera");
}

#[gpui::test]
fn the_meter_runs_from_its_button_and_follows_the_level(cx: &mut TestAppContext) {
    let (_dir, paths, fake) = setup(cx, r#"{"calls": {"input_device": "USB Mic"}}"#);
    let (view, vcx) = open(cx, &paths);
    click(vcx, "settings-calls-mic-test");
    assert_eq!(running(&fake), (0, 1));
    assert_eq!(
        *fake.0.microphones.lock().unwrap(),
        [Some("USB Mic".to_string())]
    );
    let (state, level) = vcx.update(|_, cx| {
        let v = view.read(cx);
        (v.microphone_test_state(cx), v.microphone_level(cx))
    });
    assert_eq!(state, TestState::On);
    assert!((level - 0.6).abs() < f32::EPSILON);
    click(vcx, "settings-calls-mic-test");
    assert_eq!(running(&fake), (0, 0));
}

#[gpui::test]
fn leaving_the_page_stops_the_preview_and_the_meter(cx: &mut TestAppContext) {
    let (_dir, paths, fake) = setup(cx, "{}");
    let (_view, vcx) = open(cx, &paths);
    click(vcx, "settings-calls-preview");
    click(vcx, "settings-calls-mic-test");
    assert_eq!(running(&fake), (1, 1));
    click(vcx, "settings-nav-general");
    assert_eq!(running(&fake), (0, 0));
}

#[gpui::test]
fn closing_the_window_stops_the_preview_and_the_meter(cx: &mut TestAppContext) {
    let (_dir, paths, fake) = setup(cx, "{}");
    // Only the window holds the page, as in the app.
    let (_, vcx) = open(cx, &paths);
    click(vcx, "settings-calls-preview");
    click(vcx, "settings-calls-mic-test");
    assert_eq!(running(&fake), (1, 1));
    vcx.update(|window, _| window.remove_window());
    vcx.run_until_parked();
    assert_eq!(running(&fake), (0, 0));
}

#[gpui::test]
fn refused_access_offers_system_settings(cx: &mut TestAppContext) {
    let (_dir, paths, fake) = setup(cx, "{}");
    *fake.0.answer.lock().unwrap() = Answer::Deny;
    let (view, vcx) = open(cx, &paths);
    click(vcx, "settings-calls-preview");
    click(vcx, "settings-calls-mic-test");
    let (preview, meter) = vcx.update(|_, cx| {
        let v = view.read(cx);
        (v.camera_preview_state(cx), v.microphone_test_state(cx))
    });
    assert_eq!((preview, meter), (TestState::Denied, TestState::Denied));
    assert_eq!(running(&fake), (0, 0), "a refused check holds nothing");
    draw(vcx);
    // The System Settings shortcut exists only on macOS.
    let mac = cfg!(target_os = "macos");
    assert_eq!(
        vcx.debug_bounds("settings-calls-camera-settings").is_some(),
        mac
    );
    assert_eq!(
        vcx.debug_bounds("settings-calls-mic-settings").is_some(),
        mac
    );
}
