//! The call pill: Mute and Leave, the panel it opens and closes, the devices
//! in it, its accessible name and its one timer.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use components::{
    CallBarEvent, CallBarModel, CallBarPhase, CallPerson, CallPill, CallPillEvent, DeviceMenu,
    DevicePanel, MediaState, VideoControl, VideoControls,
};
use gpui::{AppContext as _, VisualTestContext};
use gpui::{Entity, IntoElement, ParentElement as _, Styled as _, TestAppContext, div};

/// The pill at the right end of a row, as its hosts draw it.
struct Host(Entity<CallPill>);

impl gpui::Render for Host {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .size_full()
            .items_start()
            .justify_end()
            .p(themes::metrics::SPACE_6)
            .child(self.0.clone())
    }
}

const T: i64 = 1_800_000_000;

struct Clock(Mutex<jiff::Timestamp>);

impl domain::Now for Clock {
    fn now(&self) -> jiff::Timestamp {
        *self.0.lock().unwrap()
    }
}

fn person(name: &str, speaking: bool, muted: bool) -> CallPerson {
    CallPerson {
        name: name.to_string().into(),
        speaking,
        muted,
    }
}

fn model() -> CallBarModel {
    CallBarModel {
        title: "general".into(),
        phase: CallBarPhase::Live,
        mic: MediaState::Active,
        camera: MediaState::Inactive,
        participants: 3,
        load_slow: false,
        screen_share_unavailable: false,
        show_window: true,
        people: vec![person("Ada", true, false), person("Cleo", false, true)],
        devices: None,
        video: None,
        started: Some(T - 372),
        channel: true,
        in_window: false,
        mic_lost: None,
        speaker_lost: None,
    }
}

struct Rig<'a> {
    pill: Entity<CallPill>,
    calls: Arc<Mutex<Vec<CallBarEvent>>>,
    panels: Arc<Mutex<Vec<bool>>>,
    clock: Arc<Clock>,
    cx: &'a mut VisualTestContext,
}

fn rig(cx: &mut TestAppContext, m: CallBarModel) -> Rig<'_> {
    let clock = Arc::new(Clock(Mutex::new(jiff::Timestamp::from_second(T).unwrap())));
    let c = clock.clone();
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        cx.set_global(components::NowGlobal(c));
    });
    let (host, cx) = cx.add_window_view(move |_, cx| {
        Host(cx.new(|cx| CallPill::new(m, Some(person("Me", false, false)), cx)))
    });
    let pill = host.read_with(cx, |h, _| h.0.clone());
    let (calls, panels) = (
        Arc::<Mutex<Vec<_>>>::default(),
        Arc::<Mutex<Vec<_>>>::default(),
    );
    let (a, b) = (calls.clone(), panels.clone());
    cx.update(|_, cx| {
        cx.subscribe(&pill, move |_, e: &CallBarEvent, _| {
            a.lock().unwrap().push(e.clone())
        })
        .detach();
        cx.subscribe(
            &pill,
            move |_, CallPillEvent::Panel(open): &CallPillEvent, _| b.lock().unwrap().push(*open),
        )
        .detach();
    });
    cx.run_until_parked();
    Rig {
        pill,
        calls,
        panels,
        clock,
        cx,
    }
}

impl Rig<'_> {
    fn click(&mut self, id: &'static str) {
        let b = self.cx.debug_bounds(id).unwrap_or_else(|| panic!("{id}"));
        self.cx.simulate_click(b.center(), gpui::Modifiers::none());
        self.cx.run_until_parked();
    }

    fn shown(&mut self, id: &'static str) -> bool {
        self.cx.debug_bounds(id).is_some()
    }

    fn calls(&self) -> Vec<CallBarEvent> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }
}

#[gpui::test]
fn the_collapsed_pill_mutes_and_leaves_without_opening(cx: &mut TestAppContext) {
    let mut r = rig(cx, model());
    assert!(r.shown("call-pill-time"));
    assert!(r.shown("call-pill-avatars"));
    assert!(!r.shown("call-pill-panel"));
    let pill = r.cx.debug_bounds("call-pill").unwrap();
    assert_eq!(
        pill.size.height,
        themes::metrics::LAYOUT_CALL_PILL_HEIGHT,
        "one small row"
    );
    r.click("call-pill-mute");
    assert_eq!(r.calls(), [CallBarEvent::ToggleMute]);
    r.click("call-pill-leave");
    assert_eq!(r.calls(), [CallBarEvent::Leave]);
    assert!(!r.pill.read_with(r.cx, |p, _| p.is_open()));
}

#[gpui::test]
fn a_press_opens_the_panel_and_a_second_press_closes_it(cx: &mut TestAppContext) {
    let mut r = rig(cx, model());
    r.click("call-pill-main");
    assert!(r.shown("call-pill-panel"));
    // Ada, Cleo and this user.
    assert!(r.shown("call-pill-person-2"));
    assert!(!r.shown("call-pill-person-3"));
    let (pill, panel) = (
        r.cx.debug_bounds("call-pill").unwrap(),
        r.cx.debug_bounds("call-pill-panel").unwrap(),
    );
    assert!(panel.top() >= pill.bottom(), "under the pill");
    assert!(panel.right() <= pill.right(), "right-aligned with it");
    r.click("call-pill-main");
    assert!(!r.shown("call-pill-panel"), "the press does not reopen it");
    assert_eq!(*r.panels.lock().unwrap(), [true, false]);
}

#[gpui::test]
fn the_panels_controls_emit_their_events(cx: &mut TestAppContext) {
    let mut r = rig(cx, model());
    r.click("call-pill-main");
    r.click("call-pill-panel-mute");
    assert_eq!(r.calls(), [CallBarEvent::ToggleMute]);
    assert!(r.shown("call-pill-panel"), "muting keeps the panel");
    r.click("call-pill-panel-leave");
    assert_eq!(r.calls(), [CallBarEvent::Leave]);
    r.click("call-pill-window");
    assert_eq!(r.calls(), [CallBarEvent::ShowWindow]);
    assert!(!r.shown("call-pill-panel"), "the call window takes over");
}

#[gpui::test]
fn a_press_outside_closes_the_panel(cx: &mut TestAppContext) {
    let mut r = rig(cx, model());
    r.click("call-pill-main");
    r.cx.simulate_click(
        gpui::point(themes::metrics::SPACE_3, themes::metrics::SPACE_3),
        gpui::Modifiers::none(),
    );
    r.cx.run_until_parked();
    assert!(!r.shown("call-pill-panel"));
}

#[gpui::test]
fn the_keyboard_opens_the_panel_and_escape_closes_it(cx: &mut TestAppContext) {
    let mut r = rig(cx, model());
    r.cx.update(|window, cx| window.focus_next(cx));
    r.cx.simulate_keystrokes("enter");
    r.cx.run_until_parked();
    assert!(r.shown("call-pill-panel"));
    r.cx.simulate_keystrokes("escape");
    r.cx.run_until_parked();
    assert!(!r.shown("call-pill-panel"));
}

#[gpui::test]
fn enter_opens_the_panel_after_a_press_that_was_dragged_off(cx: &mut TestAppContext) {
    let mut r = rig(cx, model());
    r.click("call-pill-main");
    assert!(r.shown("call-pill-panel"));
    // The press closes the panel; released elsewhere, it is no click.
    let main = r.cx.debug_bounds("call-pill-main").unwrap().center();
    let away = gpui::point(themes::metrics::SPACE_3, themes::metrics::SPACE_3);
    let (left, none) = (gpui::MouseButton::Left, gpui::Modifiers::none());
    r.cx.simulate_mouse_down(main, left, none);
    r.cx.simulate_mouse_move(away, left, none);
    r.cx.simulate_mouse_up(away, left, none);
    r.cx.run_until_parked();
    assert!(!r.shown("call-pill-panel"));
    // The press left the focus on the pill.
    r.cx.simulate_keystrokes("enter");
    r.cx.run_until_parked();
    assert!(r.shown("call-pill-panel"), "the first Enter opens it");
}

#[gpui::test]
fn the_device_picker_takes_the_place_of_the_people(cx: &mut TestAppContext) {
    let mut m = model();
    let mut devices = DeviceMenu {
        open: None,
        inputs: vec!["Desk mic".into()],
        outputs: vec!["Desk speakers".into()],
        input: None,
        output: None,
        ..Default::default()
    };
    m.devices = Some(devices.clone());
    let mut r = rig(cx, m.clone());
    r.click("call-pill-main");
    r.click("call-pill-devices");
    assert_eq!(r.calls(), [CallBarEvent::ToggleDevices(DevicePanel::Audio)]);
    // The host opens it.
    devices.open = Some(DevicePanel::Audio);
    m.devices = Some(devices);
    r.pill.update(r.cx, |p, cx| p.set_call(m, None, cx));
    r.cx.run_until_parked();
    assert!(r.shown("call-pill-devices-list"));
    assert!(!r.shown("call-pill-people"));
    // Row 0 is the system default, row 1 the first microphone.
    r.click("call-pill-input-1");
    assert_eq!(
        r.calls(),
        [CallBarEvent::PickInput(Some("Desk mic".into()))]
    );
    // Closing the panel closes the picker in it.
    r.click("call-pill-main");
    assert_eq!(r.calls(), [CallBarEvent::CloseDevices]);
}

#[gpui::test]
fn the_label_says_the_call_the_time_and_the_people(cx: &mut TestAppContext) {
    let r = rig(cx, model());
    let label = r.cx.update(|_, cx| r.pill.read(cx).label(cx));
    assert!(label.contains("general"), "{label}");
    assert!(label.contains("06:12"), "{label}");
    assert!(label.contains("3 in the call"), "{label}");
}

#[gpui::test]
fn the_time_repaints_the_pill_once_a_second_only_while_live(cx: &mut TestAppContext) {
    let r = rig(cx, model());
    assert!(r.pill.read_with(r.cx, |p, _| p.timer_armed()));
    let painted = r.pill.read_with(r.cx, |p, _| p.renders());
    // The same call again repaints nothing.
    r.pill.update(r.cx, |p, cx| {
        p.set_call(model(), Some(person("Me", false, false)), cx)
    });
    r.cx.run_until_parked();
    assert_eq!(r.pill.read_with(r.cx, |p, _| p.renders()), painted);
    *r.clock.0.lock().unwrap() = jiff::Timestamp::from_second(T + 1).unwrap();
    r.cx.executor().advance_clock(Duration::from_millis(1100));
    r.cx.run_until_parked();
    assert_eq!(r.pill.read_with(r.cx, |p, _| p.renders()), painted + 1);

    let mut m = model();
    m.phase = CallBarPhase::Leaving;
    r.pill.update(r.cx, |p, cx| p.set_call(m, None, cx));
    r.cx.run_until_parked();
    assert!(!r.pill.read_with(r.cx, |p, _| p.timer_armed()));
}

/// The panel with the picker open, as the host opens it.
fn picking(cx: &mut TestAppContext) -> Rig<'_> {
    let mut m = model();
    let mut devices = DeviceMenu {
        open: None,
        inputs: vec!["Desk mic".into()],
        outputs: vec!["Desk speakers".into()],
        input: Some("Desk mic".into()),
        output: None,
        ..Default::default()
    };
    m.devices = Some(devices.clone());
    let mut r = rig(cx, m.clone());
    r.click("call-pill-main");
    devices.open = Some(DevicePanel::Audio);
    m.devices = Some(devices);
    r.pill.update(r.cx, |p, cx| p.set_call(m, None, cx));
    r.cx.run_until_parked();
    r
}

#[gpui::test]
fn the_keyboard_picks_a_device_and_keeps_its_place(cx: &mut TestAppContext) {
    let mut r = picking(cx);
    // Opening moves the focus to the first row; Enter picks it.
    r.cx.simulate_keystrokes("enter");
    assert_eq!(r.calls(), [CallBarEvent::PickInput(None)]);
    // The host closes the picker: the focus is on Devices, still in the pill.
    let mut m = model();
    m.devices = Some(DeviceMenu {
        open: None,
        inputs: vec!["Desk mic".into()],
        outputs: vec!["Desk speakers".into()],
        input: None,
        output: None,
        ..Default::default()
    });
    r.pill.update(r.cx, |p, cx| p.set_call(m, None, cx));
    r.cx.run_until_parked();
    r.cx.simulate_keystrokes("enter");
    assert_eq!(r.calls(), [CallBarEvent::ToggleDevices(DevicePanel::Audio)]);
    r.cx.simulate_keystrokes("escape");
    r.cx.run_until_parked();
    assert!(!r.shown("call-pill-panel"));
}

#[gpui::test]
fn escape_in_the_picker_goes_back_to_devices(cx: &mut TestAppContext) {
    let r = picking(cx);
    r.cx.simulate_keystrokes("escape");
    assert_eq!(r.calls(), [CallBarEvent::CloseDevices]);
    let mut m = model();
    m.devices = Some(DeviceMenu {
        open: None,
        inputs: vec!["Desk mic".into()],
        outputs: vec!["Desk speakers".into()],
        input: None,
        output: None,
        ..Default::default()
    });
    r.pill.update(r.cx, |p, cx| p.set_call(m, None, cx));
    r.cx.run_until_parked();
    r.cx.simulate_keystrokes("enter");
    assert_eq!(r.calls(), [CallBarEvent::ToggleDevices(DevicePanel::Audio)]);
}

/// The picker lists the cameras too, under the microphones and speakers, when
/// the call has a camera button.
#[gpui::test]
fn a_camera_is_picked_with_the_other_devices(cx: &mut TestAppContext) {
    let mut m = model();
    m.devices = Some(DeviceMenu {
        open: Some(DevicePanel::Audio),
        cameras: vec!["Desk camera".into()],
        ..Default::default()
    });
    let mut r = rig(cx, m.clone());
    r.click("call-pill-main");
    assert!(!r.shown("call-pill-video-input-0"));
    m.video = Some(VideoControls {
        camera: VideoControl::Off,
        screen: VideoControl::Off,
        latest: None,
    });
    r.pill.update(r.cx, |p, cx| p.set_call(m, None, cx));
    r.cx.run_until_parked();
    // Row 0 is the system default, row 1 the first camera.
    r.click("call-pill-video-input-1");
    assert_eq!(
        r.calls(),
        [CallBarEvent::PickCamera(Some("Desk camera".into()))]
    );
}

/// Devices closes the list that is open, whichever surface opened it.
#[gpui::test]
fn devices_closes_the_list_that_is_open(cx: &mut TestAppContext) {
    let mut m = model();
    m.devices = Some(DeviceMenu {
        open: Some(DevicePanel::Camera),
        ..Default::default()
    });
    let mut r = rig(cx, m);
    r.click("call-pill-main");
    r.click("call-pill-devices");
    assert_eq!(
        r.calls(),
        [CallBarEvent::ToggleDevices(DevicePanel::Camera)]
    );
}

#[gpui::test]
fn split_buttons_toggle_on_the_main_part_and_list_on_the_chevron(cx: &mut TestAppContext) {
    let mut m = model();
    m.devices = Some(DeviceMenu {
        inputs: vec!["Desk mic".into()],
        outputs: vec!["Desk speakers".into()],
        cameras: vec!["Desk camera".into()],
        ..Default::default()
    });
    m.video = Some(VideoControls {
        camera: VideoControl::Off,
        screen: VideoControl::Off,
        latest: None,
    });
    let mut r = rig(cx, m);
    r.click("call-pill-main");
    assert!(!r.shown("call-pill-devices"));
    r.click("call-pill-panel-mute");
    r.click("call-pill-mic-devices");
    r.click("call-pill-camera");
    r.click("call-pill-camera-devices");
    assert_eq!(
        r.calls(),
        [
            CallBarEvent::ToggleMute,
            CallBarEvent::ToggleDevices(DevicePanel::Audio),
            CallBarEvent::ToggleCamera,
            CallBarEvent::ToggleDevices(DevicePanel::Camera),
        ]
    );
}

/// The picker scrolls only when the window is too short for its rows.
#[gpui::test]
fn every_device_shows_in_the_picker(cx: &mut TestAppContext) {
    let names = |kind: &str| (0..4).map(|i| format!("{kind} {i}").into()).collect();
    let mut m = model();
    m.devices = Some(DeviceMenu {
        open: Some(DevicePanel::Audio),
        inputs: names("Mic"),
        outputs: names("Speaker"),
        input: None,
        output: None,
        ..Default::default()
    });
    let mut r = rig(cx, m);
    r.click("call-pill-main");
    let list = r.cx.debug_bounds("call-pill-devices-list").unwrap();
    // The system default and the last of the four.
    for row in ["call-pill-input-4", "call-pill-output-4"] {
        let row = r.cx.debug_bounds(row).unwrap();
        assert!(row.bottom() <= list.bottom(), "{row:?} in {list:?}");
    }
}

/// The panel with the picker open and three devices of each kind, in the
/// smallest main window.
fn picking_in_a_short_window(cx: &mut TestAppContext) -> Rig<'_> {
    let names = |kind: &str| (0..3).map(|i| format!("{kind} {i}").into()).collect();
    let mut m = model();
    m.video = Some(VideoControls {
        camera: VideoControl::Off,
        screen: VideoControl::Off,
        latest: None,
    });
    let mut devices = DeviceMenu {
        inputs: names("Mic"),
        outputs: names("Speaker"),
        cameras: names("Camera"),
        ..Default::default()
    };
    m.devices = Some(devices.clone());
    let mut r = rig(cx, m.clone());
    r.cx.simulate_resize(gpui::size(
        themes::metrics::LAYOUT_WINDOW_MIN_WIDTH,
        themes::metrics::LAYOUT_WINDOW_MIN_HEIGHT,
    ));
    r.cx.run_until_parked();
    r.click("call-pill-main");
    devices.open = Some(DevicePanel::Audio);
    m.devices = Some(devices);
    r.pill.update(r.cx, |p, cx| p.set_call(m, None, cx));
    r.cx.run_until_parked();
    r
}

/// The system default and three devices of each kind, in order.
const DEVICE_ROWS: [&str; 12] = [
    "call-pill-input-0",
    "call-pill-input-1",
    "call-pill-input-2",
    "call-pill-input-3",
    "call-pill-output-0",
    "call-pill-output-1",
    "call-pill-output-2",
    "call-pill-output-3",
    "call-pill-video-input-0",
    "call-pill-video-input-1",
    "call-pill-video-input-2",
    "call-pill-video-input-3",
];

fn assert_in_the_list(r: &mut Rig<'_>, row: &'static str, by: &str) {
    let list = r.cx.debug_bounds("call-pill-devices-list").unwrap();
    let b = r.cx.debug_bounds(row).unwrap();
    assert!(
        b.top() >= list.top() && b.bottom() <= list.bottom(),
        "{row} by {by}: {b:?} in {list:?}"
    );
}

/// A window at its minimum height: only the devices scroll, the controls and
/// Leave stay on screen.
#[gpui::test]
fn the_panel_fits_the_shortest_window(cx: &mut TestAppContext) {
    let mut r = picking_in_a_short_window(cx);
    let bottom = themes::metrics::LAYOUT_WINDOW_MIN_HEIGHT;
    let panel = r.cx.debug_bounds("call-pill-panel").unwrap();
    assert!(panel.bottom() <= bottom, "{panel:?} in {bottom:?}");
    let list = r.cx.debug_bounds("call-pill-devices-list").unwrap();
    let controls = r.cx.debug_bounds("call-pill-controls").unwrap();
    let leave = r.cx.debug_bounds("call-pill-panel-leave").unwrap();
    assert!(
        list.bottom() <= controls.top(),
        "{list:?} over {controls:?}"
    );
    assert!(controls.bottom() <= leave.top());
    assert!(leave.bottom() <= panel.bottom(), "{leave:?} in {panel:?}");
    for control in [controls, leave] {
        assert_eq!(
            control.size.height,
            themes::metrics::LAYOUT_CALL_PILL_CONTROL
        );
    }
    r.click("call-pill-panel-leave");
    assert_eq!(r.calls(), [CallBarEvent::Leave]);
}

/// The keyboard never focuses a device under the fold.
#[gpui::test]
fn tab_and_the_arrows_scroll_to_the_focused_device(cx: &mut TestAppContext) {
    let r = picking_in_a_short_window(cx);
    walks_the_devices_in_view(r);
}

/// The same at the largest text size, where the rows grow with their text.
#[gpui::test]
fn the_focused_device_stays_in_view_at_text_size_20(cx: &mut TestAppContext) {
    let r = picking_in_a_short_window(cx);
    r.cx.update(|_, cx| crate::common::apply_theme(cx, r#""font.size.sm": 20"#));
    r.cx.update(|window, cx| window.draw(cx).clear(cx));
    r.cx.run_until_parked();
    walks_the_devices_in_view(r);
}

fn walks_the_devices_in_view(mut r: Rig<'_>) {
    // The keyboard is in use (this window binds no Tab key).
    r.cx.simulate_keystrokes("up");
    for row in &DEVICE_ROWS[1..] {
        r.cx.update(|window, cx| window.focus_next(cx));
        r.cx.run_until_parked();
        assert_in_the_list(&mut r, row, "tab");
    }
    for row in DEVICE_ROWS[..11].iter().rev() {
        r.cx.simulate_keystrokes("up");
        r.cx.run_until_parked();
        assert_in_the_list(&mut r, row, "up");
    }
    for row in &DEVICE_ROWS[1..] {
        r.cx.simulate_keystrokes("down");
        r.cx.run_until_parked();
        assert_in_the_list(&mut r, row, "down");
    }
    // The focus moved with the arrows: Enter picks the camera before the last.
    r.calls();
    r.cx.simulate_keystrokes("up enter");
    assert_eq!(
        r.calls(),
        [CallBarEvent::PickCamera(Some("Camera 1".into()))]
    );
}

#[gpui::test]
fn the_devices_are_named_in_the_accessibility_tree(cx: &mut TestAppContext) {
    let r = picking(cx);
    let nodes = crate::common::a11y_nodes(r.cx);
    for name in ["Desk mic", "Desk speakers"] {
        assert!(
            crate::common::has_node(&nodes, "MenuItemRadio", name),
            "{name}: {nodes:?}"
        );
    }
    for group in ["Microphone", "Speaker"] {
        assert!(
            crate::common::has_node(&nodes, "Group", group),
            "{group}: {nodes:?}"
        );
    }
}

/// The pill's stacked avatars are inside its own name: they are no nodes, which
/// would all share one id.
#[gpui::test]
fn the_people_are_named_once_in_the_accessibility_tree(cx: &mut TestAppContext) {
    let mut r = rig(cx, model());
    r.click("call-pill-main");
    let nodes = crate::common::a11y_nodes(r.cx);
    let rows = nodes.iter().filter(|(role, _)| role == "ListItem").count();
    assert_eq!(rows, 3, "{nodes:?}");
    assert!(!nodes.iter().any(|(role, _)| role == "Image"), "{nodes:?}");
}

#[gpui::test]
fn the_keyboard_scrolls_a_long_list_of_people(cx: &mut TestAppContext) {
    let mut m = model();
    m.people = (0..12)
        .map(|i| person(&format!("Person {i}"), false, false))
        .collect();
    let mut r = rig(cx, m);
    r.click("call-pill-main");
    let top = |r: &mut Rig| r.cx.debug_bounds("call-pill-person-0").unwrap().top();
    let before = top(&mut r);
    // From the pill: Mute, Leave, then the list.
    for _ in 0..3 {
        r.cx.update(|window, cx| window.focus_next(cx));
    }
    r.cx.simulate_keystrokes("down");
    r.cx.run_until_parked();
    assert_eq!(
        before - top(&mut r),
        themes::metrics::LAYOUT_CALL_PILL_ROW,
        "one row down"
    );
    r.cx.simulate_keystrokes("home");
    r.cx.run_until_parked();
    assert_eq!(top(&mut r), before);
}

#[gpui::test]
fn the_focus_stays_on_the_pill_when_the_call_window_takes_over(cx: &mut TestAppContext) {
    let mut r = rig(cx, model());
    r.click("call-pill-main");
    r.click("call-pill-window");
    assert!(!r.shown("call-pill-panel"));
    r.cx.simulate_keystrokes("enter");
    r.cx.run_until_parked();
    assert!(r.shown("call-pill-panel"), "Enter opens it again");
}

/// Never colour alone: a lost device has an icon on the pill, its reason in the
/// pill's name and written out in the panel.
#[gpui::test]
fn a_lost_device_is_shown_with_its_reason(cx: &mut TestAppContext) {
    let mut m = model();
    m.mic_lost = Some("The microphone is blocked".into());
    m.speaker_lost = Some("The speaker is unavailable".into());
    let mut r = rig(cx, m);
    assert!(r.shown("call-pill-lost"));
    let name = r.pill.read_with(r.cx, |p, cx| p.label(cx));
    assert!(name.contains("The microphone is blocked"), "{name}");
    assert!(name.contains("The speaker is unavailable"), "{name}");
    r.click("call-pill-main");
    assert!(r.shown("call-pill-mic-lost"));
    assert!(r.shown("call-pill-speaker-lost"));
    let nodes = crate::common::a11y_nodes(r.cx);
    // The list says it beside You too, like the button.
    assert!(
        crate::common::has_node(&nodes, "ListItem", "You, Muted"),
        "{nodes:?}"
    );
    assert!(
        crate::common::has_node(&nodes, "Button", "Mute. The microphone is blocked"),
        "{nodes:?}"
    );
    r.cx.update(|_, cx| r.pill.update(cx, |p, cx| p.set_call(model(), None, cx)));
    r.cx.run_until_parked();
    assert!(!r.shown("call-pill-lost"));
    assert!(!r.shown("call-pill-mic-lost"));
}
