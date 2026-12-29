//! The call bar (Connecting, Live, Mute, Leave, Show call window, Open in
//! browser) and the header's Start or Join live call button.
use crate::common;

use std::sync::Arc;
use std::time::Duration;

use components::{
    CallBar, CallBarEvent, CallBarModel, CallBarPhase, CallPerson, CallRoleNote, CallShortcut,
    CallShortcutKind, DeviceMenu, DevicePanel, GuestLinkControl, GuestLinkNote, LiveCallAction,
    LiveCallBar, LiveCallSource, MediaState, MuteControl, VideoControl, VideoControls, VideoSide,
};
use domain::test_support::{cid, member, uid};
use domain::{ConversationId, LiveCall, LiveCallId, Member, UserId, WorkspaceState};
use gpui::{App, AppContext as _, Entity, TestAppContext};
use settings::WorkspaceKey;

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
        people: Vec::new(),
        devices: None,
        video: None,
        started: None,
        channel: true,
        in_window: false,
        mic_lost: None,
        speaker_lost: None,
    }
}

fn person(name: &str, speaking: bool) -> CallPerson {
    CallPerson {
        id: name.to_string().into(),
        name: name.to_string().into(),
        speaking,
        muted: false,
    }
}

fn setup(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
}

fn bar(
    cx: &mut TestAppContext,
    m: CallBarModel,
) -> (Entity<CallBar>, &mut gpui::VisualTestContext) {
    setup(cx);
    cx.add_window_view(move |_, cx| CallBar::new(m, cx))
}

#[gpui::test]
fn connecting_until_live(cx: &mut TestAppContext) {
    let mut m = model();
    m.phase = CallBarPhase::Loading;
    let (b, vcx) = bar(cx, m);
    let v = vcx.update(|_, cx| b.read(cx).layout(cx));
    assert_eq!(v.status, "Connecting...");
    b.update(vcx, |b, cx| b.set_model(model(), cx));
    let v = vcx.update(|_, cx| b.read(cx).layout(cx));
    assert_eq!(v.status, "3 in the call");
}

#[gpui::test]
fn mute_reflects_capture_state(cx: &mut TestAppContext) {
    let (b, vcx) = bar(cx, model());
    let v = vcx.update(|_, cx| b.read(cx).layout(cx));
    assert_eq!(
        v.mute,
        MuteControl::Button {
            label: "Mute".into(),
            muted: false
        }
    );
    let mut m = model();
    m.mic = MediaState::Muted;
    b.update(vcx, |b, cx| b.set_model(m, cx));
    let v = vcx.update(|_, cx| b.read(cx).layout(cx));
    assert_eq!(
        v.mute,
        MuteControl::Button {
            label: "Unmute".into(),
            muted: true
        }
    );
}

#[gpui::test]
fn mute_hidden_when_unsupported(cx: &mut TestAppContext) {
    let mut m = model();
    m.mic = MediaState::Unsupported;
    m.camera = MediaState::Active;
    let (b, vcx) = bar(cx, m);
    let v = vcx.update(|_, cx| b.read(cx).layout(cx));
    assert_eq!(
        v.mute,
        MuteControl::InCallWindow("Mute in the call window".into())
    );
    // The camera is an indicator only.
    assert_eq!(v.camera_on, Some(true));
}

#[gpui::test]
fn an_unavailable_microphone_has_no_control_and_no_hint(cx: &mut TestAppContext) {
    let mut m = model();
    m.mic = MediaState::Unavailable;
    m.camera = MediaState::Unavailable;
    let (b, vcx) = bar(cx, m);
    let v = vcx.update(|_, cx| b.read(cx).layout(cx));
    assert_eq!(v.mute, MuteControl::Hidden);
    assert_eq!(v.camera_on, None);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-mute").is_none());
    assert!(vcx.debug_bounds("call-bar-mute-hint").is_none());
}

#[gpui::test]
fn the_role_line_sits_in_the_bars_box_and_closes(cx: &mut TestAppContext) {
    let (b, vcx) = bar(cx, model());
    let seen = seen_events(&b, vcx);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-role").is_none());
    let note = |close: Option<&str>| {
        Some(CallRoleNote {
            text: "You are on stage".into(),
            close: close.map(|c| c.to_string().into()),
        })
    };
    // Without a label there is no button: the line stays while it holds.
    b.update(vcx, |b, cx| b.set_role_note(note(None), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-role").is_some());
    assert!(vcx.debug_bounds("call-bar-role-close").is_none());
    // Together with the guest link's line, both in the same box.
    b.update(vcx, |b, cx| {
        b.set_role_note(note(Some("Close")), cx);
        b.set_guest_link(Some(guest_link(true, Some(("Copied.", false)))), cx);
    });
    vcx.run_until_parked();
    let frame = vcx.debug_bounds("call-bar-box").expect("the bar's box");
    let role = vcx.debug_bounds("call-bar-role").expect("the line");
    let guest = vcx
        .debug_bounds("call-bar-guest-link-status")
        .expect("the guest link's line");
    assert!(frame.contains(&role.center()) && frame.contains(&guest.center()));
    assert!(guest.origin.y >= role.origin.y + role.size.height);
    let close = vcx.debug_bounds("call-bar-role-close").expect("the button");
    vcx.simulate_click(close.center(), gpui::Modifiers::none());
    assert_eq!(*seen.lock().unwrap(), [CallBarEvent::CloseRoleNote]);
}

#[gpui::test]
fn native_call_has_no_window_button(cx: &mut TestAppContext) {
    let (b, vcx) = bar(cx, model());
    assert!(vcx.update(|_, cx| b.read(cx).layout(cx)).show_window);
    let mut m = model();
    m.show_window = false;
    b.update(vcx, |b, cx| b.set_model(m, cx));
    assert!(!vcx.update(|_, cx| b.read(cx).layout(cx)).show_window);
}

#[gpui::test]
fn slow_load_offers_browser(cx: &mut TestAppContext) {
    let (b, vcx) = bar(cx, model());
    assert!(!vcx.update(|_, cx| b.read(cx).layout(cx)).open_in_browser);
    let mut m = model();
    m.load_slow = true;
    b.update(vcx, |b, cx| b.set_model(m, cx));
    assert!(vcx.update(|_, cx| b.read(cx).layout(cx)).open_in_browser);
    let mut m = model();
    m.screen_share_unavailable = true;
    b.update(vcx, |b, cx| b.set_model(m, cx));
    assert!(vcx.update(|_, cx| b.read(cx).layout(cx)).open_in_browser);
}

#[gpui::test]
fn buttons_emit_events(cx: &mut TestAppContext) {
    let (b, vcx) = bar(cx, model());
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let s = seen.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&b, move |_, e: &CallBarEvent, _| {
            s.lock().unwrap().push(e.clone())
        })
        .detach();
    });
    b.update(vcx, |b, cx| {
        b.toggle_mute(cx);
        b.show_window(cx);
        b.open_in_browser(cx);
        b.leave(cx);
    });
    assert_eq!(
        *seen.lock().unwrap(),
        [
            CallBarEvent::ToggleMute,
            CallBarEvent::ShowWindow,
            CallBarEvent::OpenInBrowser,
            CallBarEvent::Leave
        ]
    );
}

#[gpui::test]
fn people_show_as_avatars_and_the_speaker_is_named(cx: &mut TestAppContext) {
    let mut m = model();
    m.people = vec![
        person("Ada Lovelace", false),
        person("Bob Reyes", true),
        person("Cy", false),
    ];
    let (b, vcx) = bar(cx, m);
    let v = vcx.update(|_, cx| b.read(cx).layout(cx));
    let avatars: Vec<_> = v
        .avatars
        .iter()
        .map(|a| (a.initials.to_string(), a.speaking))
        .collect();
    assert_eq!(
        avatars,
        [
            ("AL".to_string(), false),
            ("BR".to_string(), true),
            ("CY".to_string(), false)
        ]
    );
    assert_eq!(v.more, 0);
    // Speaking is said in words too, not by the ring colour alone.
    assert_eq!(v.status, "Bob Reyes is speaking");
    // Nobody speaking: the count again.
    let mut m = model();
    m.people = vec![person("Ada Lovelace", false)];
    b.update(vcx, |b, cx| b.set_model(m, cx));
    assert_eq!(
        vcx.update(|_, cx| b.read(cx).layout(cx)).status,
        "3 in the call"
    );
}

#[gpui::test]
fn many_people_collapse_into_more(cx: &mut TestAppContext) {
    let mut m = model();
    m.people = (0..8).map(|i| person(&format!("P{i}"), false)).collect();
    let (b, vcx) = bar(cx, m);
    let v = vcx.update(|_, cx| b.read(cx).layout(cx));
    assert_eq!(v.avatars.len(), components::call_bar::MAX_CALL_AVATARS);
    assert_eq!(v.more, 8 - components::call_bar::MAX_CALL_AVATARS);
}

#[gpui::test]
fn device_picker_lists_default_and_devices(cx: &mut TestAppContext) {
    let mut m = model();
    m.devices = Some(DeviceMenu {
        open: Some(DevicePanel::Audio),
        cameras: vec![],
        camera: None,
        inputs: vec!["Built-in Microphone".into(), "USB Mic".into()],
        outputs: vec!["Built-in Speakers".into()],
        input: Some("USB Mic".into()),
        output: None,
    });
    let (b, vcx) = bar(cx, m);
    let v = vcx.update(|_, cx| b.read(cx).layout(cx));
    let menu = v.devices.expect("the picker is offered");
    assert_eq!(menu.open, Some(DevicePanel::Audio));
    let inputs: Vec<_> = menu
        .inputs
        .iter()
        .map(|r| (r.label.clone(), r.selected))
        .collect();
    assert_eq!(
        inputs,
        [
            ("System default".to_string(), false),
            ("Built-in Microphone".to_string(), false),
            ("USB Mic".to_string(), true)
        ]
    );
    assert_eq!(menu.outputs[0].label, "System default");
    assert!(menu.outputs[0].selected);
    // The window path has no picker.
    b.update(vcx, |b, cx| b.set_model(model(), cx));
    assert!(vcx.update(|_, cx| b.read(cx).layout(cx)).devices.is_none());
}

#[gpui::test]
fn device_picks_emit_events(cx: &mut TestAppContext) {
    let (b, vcx) = bar(cx, model());
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let s = seen.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&b, move |_, e: &CallBarEvent, _| {
            s.lock().unwrap().push(e.clone())
        })
        .detach();
    });
    b.update(vcx, |b, cx| {
        b.toggle_devices(DevicePanel::Audio, cx);
        b.pick_input(Some("USB Mic".into()), cx);
        b.pick_output(None, cx);
        b.pick_camera(Some("Logi".into()), cx);
    });
    assert_eq!(
        *seen.lock().unwrap(),
        [
            CallBarEvent::ToggleDevices(DevicePanel::Audio),
            CallBarEvent::PickInput(Some("USB Mic".into())),
            CallBarEvent::PickOutput(None),
            CallBarEvent::PickCamera(Some("Logi".into())),
        ]
    );
}

fn picker_model(open: bool) -> CallBarModel {
    let mut m = model();
    m.devices = Some(DeviceMenu {
        open: open.then_some(DevicePanel::Audio),
        cameras: vec![],
        camera: None,
        inputs: vec!["USB Mic".into()],
        outputs: vec![],
        input: None,
        output: None,
    });
    m
}

fn recorder(
    b: &Entity<CallBar>,
    vcx: &mut gpui::VisualTestContext,
) -> Arc<std::sync::Mutex<Vec<CallBarEvent>>> {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let s = seen.clone();
    vcx.update(|_, cx| {
        cx.subscribe(b, move |_, e: &CallBarEvent, _| {
            s.lock().unwrap().push(e.clone())
        })
        .detach();
    });
    seen
}

fn click_on(vcx: &mut gpui::VisualTestContext, id: &'static str) {
    let at = vcx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"));
    vcx.simulate_click(at.center(), gpui::Modifiers::none());
}

#[gpui::test]
fn avatars_name_the_person_and_say_muted(cx: &mut TestAppContext) {
    let mut m = model();
    m.people = vec![
        CallPerson {
            id: "u1".into(),
            name: "Ada Lovelace".into(),
            speaking: false,
            muted: true,
        },
        person("Bob Reyes", false),
    ];
    let (b, vcx) = bar(cx, m);
    let v = vcx.update(|_, cx| b.read(cx).layout(cx));
    assert_eq!(v.avatars[0].label, "Ada Lovelace, muted");
    assert_eq!(v.avatars[1].label, "Bob Reyes");
    assert!(vcx.debug_bounds("call-bar-avatar-0-muted").is_some());
    assert!(vcx.debug_bounds("call-bar-avatar-1-muted").is_none());
}

#[gpui::test]
fn the_picker_is_keyboard_operable(cx: &mut TestAppContext) {
    let (b, vcx) = bar(cx, picker_model(false));
    let seen = recorder(&b, vcx);
    // The chevron takes the focus; Enter works it like a click.
    click_on(vcx, "call-bar-mic-devices");
    vcx.simulate_keystrokes("enter");
    assert_eq!(
        *seen.lock().unwrap(),
        [
            CallBarEvent::ToggleDevices(DevicePanel::Audio),
            CallBarEvent::ToggleDevices(DevicePanel::Audio)
        ]
    );
    // Opening moves the focus to the first row; Enter picks it.
    b.update(vcx, |b, cx| b.set_model(picker_model(true), cx));
    vcx.run_until_parked();
    vcx.simulate_keystrokes("enter");
    assert_eq!(seen.lock().unwrap()[2], CallBarEvent::PickInput(None));
    // The pick hands the focus back to the chevron: Enter opens the list again.
    b.update(vcx, |b, cx| b.set_model(picker_model(false), cx));
    vcx.run_until_parked();
    vcx.simulate_keystrokes("enter");
    assert_eq!(
        seen.lock().unwrap().last(),
        Some(&CallBarEvent::ToggleDevices(DevicePanel::Audio))
    );
    // Escape closes.
    b.update(vcx, |b, cx| b.set_model(picker_model(false), cx));
    b.update(vcx, |b, cx| b.set_model(picker_model(true), cx));
    vcx.run_until_parked();
    vcx.simulate_keystrokes("escape");
    assert_eq!(
        seen.lock().unwrap().last(),
        Some(&CallBarEvent::CloseDevices)
    );
    // And so does Escape.
    b.update(vcx, |b, cx| b.set_model(picker_model(false), cx));
    vcx.run_until_parked();
    vcx.simulate_keystrokes("enter");
    assert_eq!(
        seen.lock().unwrap().last(),
        Some(&CallBarEvent::ToggleDevices(DevicePanel::Audio))
    );
}

#[gpui::test]
fn the_picker_closes_on_a_click_outside(cx: &mut TestAppContext) {
    let (b, vcx) = bar(cx, picker_model(true));
    let seen = recorder(&b, vcx);
    click_on(vcx, "call-bar-status");
    assert_eq!(*seen.lock().unwrap(), [CallBarEvent::CloseDevices]);
    // A click on the chevron while open closes it, without opening it again.
    seen.lock().unwrap().clear();
    click_on(vcx, "call-bar-mic-devices");
    assert_eq!(*seen.lock().unwrap(), [CallBarEvent::CloseDevices]);
}

fn video_model(camera: VideoControl, screen: VideoControl) -> CallBarModel {
    let mut m = model();
    m.show_window = false;
    m.video = Some(VideoControls {
        camera,
        screen,
        latest: None,
    });
    m
}

#[gpui::test]
fn without_video_there_are_no_camera_or_screen_buttons(cx: &mut TestAppContext) {
    let (b, vcx) = bar(cx, model());
    assert!(vcx.update(|_, cx| b.read(cx).layout(cx)).video.is_none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-mute").is_some());
    assert!(vcx.debug_bounds("call-bar-camera-toggle").is_none());
    assert!(vcx.debug_bounds("call-bar-screen-toggle").is_none());
}

#[gpui::test]
fn video_buttons_follow_off_starting_on_and_refused(cx: &mut TestAppContext) {
    let (b, vcx) = bar(cx, video_model(VideoControl::Off, VideoControl::Off));
    let v = vcx.update(|_, cx| b.read(cx).layout(cx)).video.unwrap();
    assert_eq!(v.camera.label, "Start video");
    assert_eq!(v.screen.label, "Share screen");
    assert!(!v.camera.on && v.camera.enabled && v.camera.note.is_none());
    b.update(vcx, |b, cx| {
        b.set_model(video_model(VideoControl::Starting, VideoControl::On), cx)
    });
    let v = vcx.update(|_, cx| b.read(cx).layout(cx)).video.unwrap();
    assert_eq!(v.camera.label, "Cancel starting video");
    assert!(v.camera.enabled, "a press during a start cancels it");
    assert_eq!(v.screen.label, "Stop sharing");
    assert!(v.screen.on);
    b.update(vcx, |b, cx| {
        b.set_model(
            video_model(
                VideoControl::On,
                VideoControl::Refused("Too many screens".into()),
            ),
            cx,
        )
    });
    let v = vcx.update(|_, cx| b.read(cx).layout(cx)).video.unwrap();
    assert_eq!(v.camera.label, "Stop video");
    assert_eq!(
        v.screen.label, "Share screen",
        "a refusal can be tried again"
    );
    assert_eq!(v.screen.note.as_deref(), Some("Too many screens"));
    // The reason takes the status line, so the bar keeps its title.
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-screen-note").is_some());
    assert!(vcx.debug_bounds("call-bar-status").is_none());
}

#[gpui::test]
fn a_refused_camera_says_why_in_its_note(cx: &mut TestAppContext) {
    let (_b, vcx) = bar(
        cx,
        video_model(
            VideoControl::Refused("No camera found".into()),
            VideoControl::Off,
        ),
    );
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-camera-note").is_some());
    assert!(vcx.debug_bounds("call-bar-screen-note").is_none());
}

#[gpui::test]
fn an_unavailable_control_is_hidden_and_has_no_note(cx: &mut TestAppContext) {
    let (b, vcx) = bar(
        cx,
        video_model(VideoControl::Unavailable, VideoControl::Off),
    );
    let v = vcx.update(|_, cx| b.read(cx).layout(cx)).video.unwrap();
    assert!(v.camera.hidden);
    assert!(v.camera.note.is_none());
    assert!(!v.screen.hidden);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-camera-toggle").is_none());
    assert!(vcx.debug_bounds("call-bar-screen-toggle").is_some());
    assert!(vcx.debug_bounds("call-bar-status").is_some());
    // A join that forbids sending shows neither button and no note.
    let (_b, vcx) = bar(
        cx,
        video_model(VideoControl::Unavailable, VideoControl::Unavailable),
    );
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-camera-toggle").is_none());
    assert!(vcx.debug_bounds("call-bar-screen-toggle").is_none());
    assert!(vcx.debug_bounds("call-bar-camera-note").is_none());
    assert!(vcx.debug_bounds("call-bar-screen-note").is_none());
    assert!(vcx.debug_bounds("call-bar-status").is_some());
}

#[gpui::test]
fn the_last_refusal_is_the_note_in_the_status_line(cx: &mut TestAppContext) {
    let mut m = video_model(
        VideoControl::Refused("No camera found".into()),
        VideoControl::Refused("Too many shares".into()),
    );
    m.video.as_mut().unwrap().latest = Some(VideoSide::Screen);
    let (b, vcx) = bar(cx, m);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-screen-note").is_some());
    assert!(vcx.debug_bounds("call-bar-camera-note").is_none());

    let mut m = video_model(
        VideoControl::Refused("No camera found".into()),
        VideoControl::Refused("Too many shares".into()),
    );
    m.video.as_mut().unwrap().latest = Some(VideoSide::Camera);
    b.update(vcx, |b, cx| b.set_model(m, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-camera-note").is_some());
    assert!(vcx.debug_bounds("call-bar-screen-note").is_none());
}

#[gpui::test]
fn video_buttons_emit_their_events(cx: &mut TestAppContext) {
    let (b, vcx) = bar(cx, video_model(VideoControl::Off, VideoControl::Off));
    let seen = recorder(&b, vcx);
    click_on(vcx, "call-bar-camera-toggle");
    click_on(vcx, "call-bar-screen-toggle");
    assert_eq!(
        *seen.lock().unwrap(),
        vec![CallBarEvent::ToggleCamera, CallBarEvent::ToggleScreen]
    );
}

#[gpui::test]
fn a_call_with_video_and_a_window_offers_both(cx: &mut TestAppContext) {
    // Show call window opens the native call's video window: the bar keeps
    // that button next to the camera and screen ones.
    let mut m = model();
    m.video = Some(VideoControls {
        camera: VideoControl::On,
        screen: VideoControl::Off,
        latest: None,
    });
    let (_b, vcx) = bar(cx, m);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-show").is_some());
    assert!(vcx.debug_bounds("call-bar-camera-toggle").is_some());
    assert!(vcx.debug_bounds("call-bar-screen-toggle").is_some());
}

#[gpui::test]
fn the_title_truncates_and_leave_stays_visible_at_the_narrow_width(cx: &mut TestAppContext) {
    // The `call_video_live` scenario's content column: the 960 px stage less
    // the rail and the sidebar.
    let content = themes::metrics::LAYOUT_CALL_WINDOW_WIDTH
        - themes::metrics::layout_rail()
        - themes::metrics::layout_sidebar();
    let mut m = video_model(VideoControl::On, VideoControl::Off);
    m.show_window = true;
    m.people = vec![person("Bob Reyes", true), person("Cleo Diaz", false)];
    let (_b, vcx) = bar(cx, m);
    vcx.simulate_resize(gpui::size(content, gpui::px(600.0)));
    vcx.run_until_parked();
    let bar = vcx.debug_bounds("call-bar").expect("the bar");
    let leave = vcx.debug_bounds("call-bar-leave").expect("Leave");
    let title = vcx.debug_bounds("call-bar-title").expect("the title");
    assert!(
        leave.left() >= bar.left() && leave.right() <= bar.right(),
        "Leave is inside the bar: bar {bar:?}, leave {leave:?}"
    );
    assert!(
        title.size.width >= themes::metrics::LAYOUT_CALL_TITLE_MIN,
        "the title keeps its minimum: {title:?}"
    );
}

/// A clock the test moves.
struct Clock(std::sync::Mutex<jiff::Timestamp>);

impl domain::Now for Clock {
    fn now(&self) -> jiff::Timestamp {
        *self.0.lock().unwrap()
    }
}

/// A whole second, so the bar's tick is 1 s and 10 ms away.
const T: i64 = 1_800_000_000;

fn clock(cx: &mut TestAppContext) -> Arc<Clock> {
    let c = Arc::new(Clock(std::sync::Mutex::new(
        jiff::Timestamp::from_second(T).unwrap(),
    )));
    let shared: Arc<dyn domain::Now> = c.clone();
    cx.update(|cx| components::set_now(cx, shared));
    c
}

fn live_since(secs: i64) -> CallBarModel {
    let mut m = model();
    m.started = Some(T - secs);
    m
}

#[test]
fn the_elapsed_time_reads_minutes_and_seconds_then_hours() {
    assert_eq!(components::elapsed_label(0), "00:00");
    assert_eq!(components::elapsed_label(372), "06:12");
    assert_eq!(components::elapsed_label(3599), "59:59");
    assert_eq!(components::elapsed_label(3723), "1:02:03");
    // A start slightly ahead of this machine's clock.
    assert_eq!(components::elapsed_label(-4), "00:00");
}

#[gpui::test]
fn the_title_says_whose_live_call_it_is(cx: &mut TestAppContext) {
    let (b, vcx) = bar(cx, model());
    assert_eq!(
        vcx.update(|_, cx| b.read(cx).layout(cx)).title,
        "#general call"
    );
    let mut m = model();
    m.title = "Bob Reyes".into();
    m.channel = false;
    b.update(vcx, |b, cx| b.set_model(m, cx));
    assert_eq!(
        vcx.update(|_, cx| b.read(cx).layout(cx)).title,
        "Call with Bob Reyes"
    );
    let mut m = model();
    m.title = "".into();
    b.update(vcx, |b, cx| b.set_model(m, cx));
    assert_eq!(vcx.update(|_, cx| b.read(cx).layout(cx)).title, "Call");
}

#[gpui::test]
fn the_elapsed_time_shows_only_while_live_with_a_start(cx: &mut TestAppContext) {
    setup(cx);
    clock(cx);
    let (b, vcx) = cx.add_window_view(|_, cx| CallBar::new(live_since(372), cx));
    let v = vcx.update(|_, cx| b.read(cx).layout(cx));
    assert_eq!(v.elapsed.as_deref(), Some("06:12"));
    // The status line leads with it.
    assert!(vcx.debug_bounds("call-bar-status").is_some());
    let mut m = live_since(372);
    m.phase = CallBarPhase::Loading;
    b.update(vcx, |b, cx| b.set_model(m, cx));
    assert_eq!(vcx.update(|_, cx| b.read(cx).layout(cx)).elapsed, None);
    b.update(vcx, |b, cx| b.set_model(model(), cx));
    assert_eq!(vcx.update(|_, cx| b.read(cx).layout(cx)).elapsed, None);
}

#[gpui::test]
fn the_elapsed_time_repaints_once_a_second_only_while_live(cx: &mut TestAppContext) {
    setup(cx);
    let c = clock(cx);
    let (b, vcx) = cx.add_window_view(|_, cx| CallBar::new(live_since(372), cx));
    vcx.run_until_parked();
    assert!(b.read_with(vcx, |b, _| b.timer_armed()), "armed while live");
    let painted = b.read_with(vcx, |b, _| b.renders());

    // Half a second: no repaint.
    vcx.executor().advance_clock(Duration::from_millis(500));
    vcx.run_until_parked();
    assert_eq!(b.read_with(vcx, |b, _| b.renders()), painted);

    // The second turns: one repaint, and the next tick is armed.
    *c.0.lock().unwrap() = jiff::Timestamp::from_second(T + 1).unwrap();
    vcx.executor().advance_clock(Duration::from_millis(600));
    vcx.run_until_parked();
    assert_eq!(b.read_with(vcx, |b, _| b.renders()), painted + 1);
    assert!(b.read_with(vcx, |b, _| b.timer_armed()));
    assert_eq!(
        vcx.update(|_, cx| b.read(cx).layout(cx)).elapsed.as_deref(),
        Some("06:13")
    );

    // Leaving: the timer goes and nothing repaints any more.
    let mut m = live_since(372);
    m.phase = CallBarPhase::Leaving;
    b.update(vcx, |b, cx| b.set_model(m, cx));
    vcx.run_until_parked();
    assert!(
        !b.read_with(vcx, |b, _| b.timer_armed()),
        "no timer outside a live call"
    );
    let painted = b.read_with(vcx, |b, _| b.renders());
    vcx.executor().advance_clock(Duration::from_secs(60));
    vcx.run_until_parked();
    assert_eq!(b.read_with(vcx, |b, _| b.renders()), painted);
}

#[gpui::test]
fn no_timer_without_a_start_or_with_frozen_motion(cx: &mut TestAppContext) {
    let (b, vcx) = bar(cx, model());
    vcx.run_until_parked();
    assert!(!b.read_with(vcx, |b, _| b.timer_armed()), "no start time");
    vcx.update(|_, cx| components::set_motion(cx, components::Motion::Frozen));
    b.update(vcx, |b, cx| b.set_model(live_since(10), cx));
    vcx.run_until_parked();
    assert!(
        !b.read_with(vcx, |b, _| b.timer_armed()),
        "screenshots hold still"
    );
}

#[gpui::test]
fn the_controls_are_icon_buttons_and_leave_matches_their_height(cx: &mut TestAppContext) {
    let mut m = picker_model(false);
    m.mic = MediaState::Muted;
    m.load_slow = true;
    let (_b, vcx) = bar(cx, m);
    vcx.run_until_parked();
    let size = themes::metrics::LAYOUT_CALL_BUTTON;
    for id in ["call-bar-mute", "call-bar-show", "call-bar-browser"] {
        let b = vcx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("{id} is drawn"));
        assert_eq!(
            b.size,
            gpui::size(size, size),
            "{id} is a square icon button"
        );
    }
    let chevron = vcx
        .debug_bounds("call-bar-mic-devices")
        .expect("the chevron");
    assert_eq!(chevron.size.height, size);
    let leave = vcx.debug_bounds("call-bar-leave").expect("Leave");
    assert_eq!(leave.size.height, size);
    let tile = vcx.debug_bounds("call-bar-tile").expect("the leading tile");
    assert_eq!(tile.size.width, themes::metrics::LAYOUT_CALL_TILE);
}

#[gpui::test]
fn the_avatars_overlap(cx: &mut TestAppContext) {
    let mut m = model();
    m.people = vec![person("Ada Lovelace", false), person("Bob Reyes", true)];
    let (_b, vcx) = bar(cx, m);
    vcx.run_until_parked();
    let a = vcx.debug_bounds("call-bar-avatar-0").expect("first avatar");
    let b = vcx
        .debug_bounds("call-bar-avatar-1")
        .expect("second avatar");
    assert_eq!(
        a.right() - b.left(),
        themes::metrics::SPACE_3,
        "the second avatar overlaps the first"
    );
}

#[gpui::test]
fn in_the_call_window_the_bar_is_a_row_of_larger_controls(cx: &mut TestAppContext) {
    let mut m = picker_model(false);
    m.in_window = true;
    m.show_window = false;
    let (b, vcx) = bar(cx, m);
    vcx.run_until_parked();
    let size = themes::metrics::LAYOUT_CALL_CONTROL;
    let mute = vcx.debug_bounds("call-bar-mute").expect("Mute");
    assert_eq!(mute.size, gpui::size(size, size));
    let leave = vcx.debug_bounds("call-bar-leave").expect("Leave");
    assert_eq!(leave.size.height, size);
    let row = vcx.debug_bounds("call-bar").expect("the row");
    assert_eq!(row.size.height, themes::metrics::LAYOUT_CALL_BAR_HEIGHT);
    // No tile; the title is in the window's top strip, not the row.
    assert!(vcx.debug_bounds("call-bar-tile").is_none());
    // The controls are centred in the row.
    let controls = vcx.debug_bounds("call-bar-controls").expect("the controls");
    let row_mid = row.left() + row.size.width / 2.0;
    let mid = controls.left() + controls.size.width / 2.0;
    assert!(
        (f32::from(row_mid) - f32::from(mid)).abs() <= f32::from(themes::metrics::SPACE_5),
        "centred: row {row:?}, controls {controls:?}"
    );
    // At the window's foot the picker opens above the mic's chevron.
    b.update(vcx, |b, cx| {
        let mut m = picker_model(true);
        m.in_window = true;
        b.set_model(m, cx)
    });
    vcx.run_until_parked();
    let devices = vcx
        .debug_bounds("call-bar-mic-devices")
        .expect("the chevron");
    let menu = vcx
        .debug_bounds("call-bar-device-menu")
        .expect("the picker");
    assert!(
        menu.bottom() <= devices.top(),
        "above: {menu:?} {devices:?}"
    );
}

#[gpui::test]
fn in_the_call_window_chat_opens_the_live_calls_conversation(cx: &mut TestAppContext) {
    let mut m = model();
    m.in_window = true;
    m.show_window = false;
    let (b, vcx) = bar(cx, m);
    vcx.run_until_parked();
    let seen = recorder(&b, vcx);
    click_on(vcx, "call-bar-chat");
    assert_eq!(*seen.lock().unwrap(), [CallBarEvent::OpenChat]);
    let chat = vcx.debug_bounds("call-bar-chat").expect("Chat");
    let leave = vcx.debug_bounds("call-bar-leave").expect("Leave");
    assert!(chat.right() <= leave.left(), "Chat comes before Leave");
    assert_eq!(
        chat.size.height,
        themes::metrics::LAYOUT_CALL_CONTROL,
        "a control like the others"
    );

    // The main window's bar has the conversation already: no Chat.
    b.update(vcx, |b, cx| b.set_model(model(), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-chat").is_none());
}

#[gpui::test]
fn the_chat_control_shows_the_panel_state_and_repaints_only_on_change(cx: &mut TestAppContext) {
    let mut m = model();
    m.in_window = true;
    m.show_window = false;
    let (b, vcx) = bar(cx, m);
    vcx.run_until_parked();
    assert_eq!(b.read_with(vcx, |b, _| b.chat()), None, "no thread known");

    // A known thread: the control is a toggle, closed at first.
    b.update(vcx, |b, cx| b.set_chat(Some(false), cx));
    vcx.run_until_parked();
    assert_eq!(b.read_with(vcx, |b, _| b.chat()), Some(false));
    let seen = recorder(&b, vcx);
    click_on(vcx, "call-bar-chat");
    assert_eq!(*seen.lock().unwrap(), [CallBarEvent::OpenChat]);

    // Open: pressed. The same state again does not repaint the bar.
    b.update(vcx, |b, cx| b.set_chat(Some(true), cx));
    vcx.run_until_parked();
    assert_eq!(b.read_with(vcx, |b, _| b.chat()), Some(true));
    let before = b.read_with(vcx, |b, _| b.renders());
    b.update(vcx, |b, cx| b.set_chat(Some(true), cx));
    vcx.run_until_parked();
    assert_eq!(b.read_with(vcx, |b, _| b.renders()), before);

    // The thread goes away: back to opening the conversation.
    b.update(vcx, |b, cx| b.set_chat(None, cx));
    vcx.run_until_parked();
    assert_eq!(b.read_with(vcx, |b, _| b.chat()), None);
}

#[gpui::test]
fn the_call_window_row_hints_the_bound_shortcuts(cx: &mut TestAppContext) {
    let mut m = model();
    m.in_window = true;
    m.show_window = false;
    let (b, vcx) = bar(cx, m);
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("call-bar-shortcuts").is_none(),
        "no binding, no hint"
    );
    let keys = format!(
        "{}{}M",
        components::keycap::COMMAND,
        components::keycap::SHIFT
    );
    b.update(vcx, |b, cx| {
        b.set_shortcuts(
            vec![CallShortcut {
                keys: keys.into(),
                kind: CallShortcutKind::Mute,
            }],
            cx,
        )
    });
    vcx.run_until_parked();
    let hint = vcx.debug_bounds("call-bar-shortcuts").expect("the hint");
    let mute = vcx
        .debug_bounds("call-bar-shortcut-mute")
        .expect("the mute hint");
    let controls = vcx.debug_bounds("call-bar-controls").expect("controls");
    let row = vcx.debug_bounds("call-bar").expect("the row");
    assert!(
        hint.left() >= controls.right() && hint.right() <= row.right(),
        "at the row's right, clear of the controls: {hint:?} {controls:?}"
    );
    assert!(mute.size.width > gpui::px(0.0));
    // The controls stay centred with the hint.
    let row_mid = row.left() + row.size.width / 2.0;
    let mid = controls.left() + controls.size.width / 2.0;
    assert!((f32::from(row_mid) - f32::from(mid)).abs() <= f32::from(themes::metrics::SPACE_5));

    // A narrow call window leaves the room to the controls.
    vcx.simulate_resize(gpui::size(
        themes::metrics::LAYOUT_CALL_WINDOW_MIN_WIDTH,
        themes::metrics::LAYOUT_CALL_WINDOW_MIN_HEIGHT,
    ));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-shortcuts").is_none());
    vcx.simulate_resize(gpui::size(
        themes::metrics::LAYOUT_CALL_WINDOW_WIDTH,
        themes::metrics::LAYOUT_CALL_WINDOW_HEIGHT,
    ));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-shortcuts").is_some());

    // The main window's bar has no room for it.
    b.update(vcx, |b, cx| b.set_model(model(), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-shortcuts").is_none());
}

#[gpui::test]
fn the_call_windows_header_counts_who_is_in_the_live_call(cx: &mut TestAppContext) {
    use gpui::prelude::*;
    setup(cx);
    struct Header(u32);
    impl gpui::Render for Header {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            gpui::div().children(components::call_window_people(self.0, cx))
        }
    }
    let (h, vcx) = cx.add_window_view(|_, _| Header(4));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-window-people").is_some());
    let label = vcx.update(|_, cx| components::call_window_people_label(4, cx));
    assert_eq!(label, "4 in the call");
    h.update(vcx, |h, cx| {
        h.0 = 0;
        cx.notify()
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("call-window-people").is_none(),
        "nobody known yet: no count"
    );
}

// header

struct Src {
    state: WorkspaceState,
    start_ok: bool,
    in_call: bool,
    joined: Vec<ConversationId>,
    started: Vec<ConversationId>,
}

impl LiveCallSource for Src {
    fn live_call(&self, c: &ConversationId) -> Option<&LiveCall> {
        self.state.live_calls.get(c)
    }
    fn self_user(&self) -> Option<&UserId> {
        self.state.self_user.as_ref()
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn join_live_call(&mut self, c: ConversationId, _: &mut App) {
        self.joined.push(c);
    }
    fn start_live_call(&mut self, c: ConversationId, _: &mut App) {
        self.started.push(c);
    }
    fn can_start_live_call(&self) -> bool {
        self.start_ok
    }
    fn in_call_here(&self, _: &ConversationId, _: &App) -> bool {
        self.in_call
    }
}

fn header(cx: &mut TestAppContext, live: bool, in_call: bool) -> Entity<Src> {
    setup(cx);
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    state.self_user = Some(uid("u1"));
    state.members.insert(uid("u2"), member("u2", "Bob"));
    if live {
        state.live_calls.insert(
            cid("C1"),
            LiveCall {
                id: LiveCallId(Arc::from("H1")),
                conversation: cid("C1"),
                participants: vec![uid("u2")].into(),
                started: 0,
                created_by: None,
                is_dm: false,
                webinar: None,
                thread: None,
                invited: Vec::new().into(),
                declined: Vec::new().into(),
            },
        );
    }
    cx.new(|_| Src {
        state,
        start_ok: true,
        in_call,
        joined: vec![],
        started: vec![],
    })
}

#[gpui::test]
fn header_says_start_without_live_call(cx: &mut TestAppContext) {
    let s = header(cx, false, false);
    let s2 = s.clone();
    let (b, vcx) = cx.add_window_view(move |_, cx| LiveCallBar::new(s2, cid("C1"), cx));
    let a = vcx.update(|_, cx| b.read(cx).action(cx));
    assert_eq!(a, Some(LiveCallAction::Start));
    assert_eq!(a.map(|a| a.label(&common::en())), Some("Start call".into()));
    b.update(vcx, |b, cx| b.start(cx));
    s.read_with(vcx, |s, _| {
        assert_eq!(s.started, [cid("C1")]);
        assert!(s.joined.is_empty());
    });
    // Without the capability nothing is offered.
    s.update(vcx, |s, _| s.start_ok = false);
    assert_eq!(vcx.update(|_, cx| b.read(cx).action(cx)), None);
}

#[gpui::test]
fn header_join_hidden_while_in_this_call(cx: &mut TestAppContext) {
    let s = header(cx, true, false);
    let s2 = s.clone();
    let (b, vcx) = cx.add_window_view(move |_, cx| LiveCallBar::new(s2, cid("C1"), cx));
    assert_eq!(
        vcx.update(|_, cx| b.read(cx).action(cx)),
        Some(LiveCallAction::Join)
    );
    s.update(vcx, |s, _| s.in_call = true);
    assert_eq!(vcx.update(|_, cx| b.read(cx).action(cx)), None);
    // A join or start the user cannot see does nothing.
    b.update(vcx, |b, cx| {
        b.join(cx);
        b.start(cx);
    });
    s.read_with(vcx, |s, _| assert!(s.joined.is_empty()));
    // Neither is Start offered while this conversation's call is open.
    let s = header(cx, false, true);
    let (b, vcx) = cx.add_window_view(move |_, cx| LiveCallBar::new(s, cid("C1"), cx));
    assert_eq!(vcx.update(|_, cx| b.read(cx).action(cx)), None);
}

#[gpui::test]
fn the_mini_window_shows_the_speaker_and_emits_the_bars_events(cx: &mut TestAppContext) {
    setup(cx);
    let mut m = model();
    m.people = vec![person("Ada", false), person("Bob Reyes", true)];
    m.video = Some(VideoControls {
        camera: VideoControl::Off,
        screen: VideoControl::Off,
        latest: None,
    });
    let (mini, vcx) = cx.add_window_view(move |_, _| components::CallMini::new(m, None));
    let l = mini.read_with(vcx, |v, cx| v.layout(cx));
    assert_eq!(l.face.line, "Bob Reyes is speaking");
    assert_eq!(l.face.initials, "BR");
    assert!(l.face.speaking);
    assert_eq!(l.mute, Some(("Mute".to_string(), false)));
    assert_eq!(l.camera, Some(("Start video".to_string(), false)));
    assert_eq!(l.title, "#general call");

    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let e = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&mini, move |_, ev: &CallBarEvent, _| {
            e.lock().unwrap().push(ev.clone())
        })
        .detach()
    });
    vcx.run_until_parked();
    for (sel, want) in [
        ("call-mini-mute", CallBarEvent::ToggleMute),
        ("call-mini-camera", CallBarEvent::ToggleCamera),
        ("call-mini-expand", CallBarEvent::ShowWindow),
        ("call-mini-leave", CallBarEvent::Leave),
    ] {
        let b = vcx
            .debug_bounds(sel)
            .unwrap_or_else(|| panic!("{sel} drawn"));
        vcx.simulate_click(b.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        assert_eq!(events.lock().unwrap().last(), Some(&want), "{sel}");
    }
}

fn guest_link(enabled: bool, note: Option<(&str, bool)>) -> GuestLinkControl {
    GuestLinkControl {
        label: "Copy guest link".into(),
        enabled,
        note: note.map(|(text, failed)| GuestLinkNote {
            text: text.to_string().into(),
            failed,
        }),
    }
}

fn seen_events(
    b: &Entity<CallBar>,
    vcx: &mut gpui::VisualTestContext,
) -> Arc<std::sync::Mutex<Vec<CallBarEvent>>> {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let s = seen.clone();
    vcx.update(|_, cx| {
        cx.subscribe(b, move |_, e: &CallBarEvent, _| {
            s.lock().unwrap().push(e.clone())
        })
        .detach();
    });
    seen
}

#[gpui::test]
fn a_bar_without_a_guest_link_draws_neither_its_button_nor_its_note(cx: &mut TestAppContext) {
    let (_b, vcx) = bar(cx, model());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar").is_some());
    assert!(vcx.debug_bounds("call-bar-guest-link").is_none());
    assert!(vcx.debug_bounds("call-bar-guest-link-status").is_none());
}

#[gpui::test]
fn the_guest_link_button_and_its_note_are_part_of_the_bar(cx: &mut TestAppContext) {
    let (b, vcx) = bar(cx, model());
    let seen = seen_events(&b, vcx);
    b.update(vcx, |b, cx| {
        b.set_guest_link(Some(guest_link(true, Some(("Copied.", false)))), cx)
    });
    vcx.run_until_parked();
    let bar_b = vcx.debug_bounds("call-bar-box").expect("the bar's box");
    let btn = vcx.debug_bounds("call-bar-guest-link").expect("the button");
    let note = vcx
        .debug_bounds("call-bar-guest-link-status")
        .expect("the note");
    // Inside the bar's own box, the note under the controls.
    assert!(bar_b.contains(&btn.center()) && bar_b.contains(&note.center()));
    assert!(note.origin.y >= btn.origin.y + btn.size.height);
    vcx.simulate_click(btn.center(), gpui::Modifiers::none());
    assert_eq!(*seen.lock().unwrap(), [CallBarEvent::GuestLink]);
    // Dropping the control takes both away again.
    b.update(vcx, |b, cx| b.set_guest_link(None, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-guest-link").is_none());
    assert!(vcx.debug_bounds("call-bar-guest-link-status").is_none());
}

#[gpui::test]
fn a_disabled_guest_link_button_does_not_click(cx: &mut TestAppContext) {
    let (b, vcx) = bar(cx, model());
    let seen = seen_events(&b, vcx);
    b.update(vcx, |b, cx| {
        b.set_guest_link(Some(guest_link(false, Some(("Making it...", false)))), cx)
    });
    vcx.run_until_parked();
    let btn = vcx.debug_bounds("call-bar-guest-link").expect("the button");
    vcx.simulate_click(btn.center(), gpui::Modifiers::none());
    assert!(seen.lock().unwrap().is_empty());
}

fn window_bar(cx: &mut TestAppContext) -> (Entity<CallBar>, &mut gpui::VisualTestContext) {
    let mut m = model();
    m.in_window = true;
    m.show_window = false;
    let (b, vcx) = bar(cx, m);
    vcx.run_until_parked();
    (b, vcx)
}

#[gpui::test]
fn raise_hand_and_react_only_appear_when_the_call_has_gestures(cx: &mut TestAppContext) {
    let (b, vcx) = window_bar(cx);
    assert!(vcx.debug_bounds("call-bar-hand").is_none());
    assert!(vcx.debug_bounds("call-bar-react").is_none());

    b.update(vcx, |b, cx| b.set_gestures(Some(false), cx));
    vcx.run_until_parked();
    let hand = vcx.debug_bounds("call-bar-hand").expect("Raise hand");
    let react = vcx.debug_bounds("call-bar-react").expect("React");
    let chat = vcx.debug_bounds("call-bar-chat").expect("Chat");
    assert!(hand.right() <= react.left() && react.right() <= chat.left());
    assert_eq!(hand.size.height, themes::metrics::LAYOUT_CALL_CONTROL);

    let seen = recorder(&b, vcx);
    click_on(vcx, "call-bar-hand");
    assert_eq!(*seen.lock().unwrap(), [CallBarEvent::ToggleHand]);

    // The main window's bar has neither.
    b.update(vcx, |b, cx| b.set_model(model(), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-hand").is_none());
}

#[gpui::test]
fn the_hand_control_is_pressed_while_up_and_repaints_only_on_change(cx: &mut TestAppContext) {
    let (b, vcx) = window_bar(cx);
    b.update(vcx, |b, cx| b.set_gestures(Some(true), cx));
    vcx.run_until_parked();
    assert_eq!(b.read_with(vcx, |b, _| b.gestures()), Some(true));
    let before = b.read_with(vcx, |b, _| b.renders());
    b.update(vcx, |b, cx| b.set_gestures(Some(true), cx));
    vcx.run_until_parked();
    assert_eq!(b.read_with(vcx, |b, _| b.renders()), before);
}

/// Hosts the bar at the window's foot, as the call window does, so a
/// popover above it is inside the window and takes clicks.
struct AtFoot(Entity<CallBar>);

impl gpui::Render for AtFoot {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        gpui::div()
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .child(self.0.clone())
    }
}

fn window_bar_at_foot(cx: &mut TestAppContext) -> (Entity<CallBar>, &mut gpui::VisualTestContext) {
    setup(cx);
    let mut m = model();
    m.in_window = true;
    m.show_window = false;
    let (host, vcx) = cx.add_window_view(move |_, cx| AtFoot(cx.new(|cx| CallBar::new(m, cx))));
    let b = host.read_with(vcx, |h, _| h.0.clone());
    vcx.run_until_parked();
    (b, vcx)
}

#[gpui::test]
fn react_opens_a_popover_of_six_and_a_pick_sends_and_closes(cx: &mut TestAppContext) {
    let (b, vcx) = window_bar_at_foot(cx);
    b.update(vcx, |b, cx| b.set_gestures(Some(false), cx));
    vcx.run_until_parked();
    let seen = recorder(&b, vcx);
    click_on(vcx, "call-bar-react");
    vcx.run_until_parked();
    assert!(b.read_with(vcx, |b, _| b.reactions_open()));
    let react = vcx.debug_bounds("call-bar-react").unwrap();
    let menu = vcx.debug_bounds("call-bar-reaction-menu").expect("popover");
    assert!(menu.bottom() <= react.top(), "above its button");
    for id in [
        "call-bar-reaction-0",
        "call-bar-reaction-1",
        "call-bar-reaction-2",
        "call-bar-reaction-3",
        "call-bar-reaction-4",
        "call-bar-reaction-5",
    ] {
        assert!(vcx.debug_bounds(id).is_some(), "{id}");
    }
    assert!(vcx.debug_bounds("call-bar-reaction-6").is_none());
    // The row keeps its width: every reaction is inside the popover.
    let last = vcx.debug_bounds("call-bar-reaction-5").unwrap();
    let first = vcx.debug_bounds("call-bar-reaction-0").unwrap();
    assert!(menu.left() <= first.left() && last.right() <= menu.right());

    click_on(vcx, "call-bar-reaction-4");
    vcx.run_until_parked();
    assert_eq!(*seen.lock().unwrap(), [CallBarEvent::React("+1".into())]);
    assert!(!b.read_with(vcx, |b, _| b.reactions_open()));
    assert!(vcx.debug_bounds("call-bar-reaction-menu").is_none());
}

#[gpui::test]
fn escape_closes_the_reaction_popover_and_a_second_press_on_react_does_not_reopen(
    cx: &mut TestAppContext,
) {
    let (b, vcx) = window_bar(cx);
    b.update(vcx, |b, cx| b.set_gestures(Some(false), cx));
    vcx.run_until_parked();
    click_on(vcx, "call-bar-react");
    vcx.run_until_parked();
    assert!(b.read_with(vcx, |b, _| b.reactions_open()));
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(!b.read_with(vcx, |b, _| b.reactions_open()));

    click_on(vcx, "call-bar-react");
    vcx.run_until_parked();
    assert!(b.read_with(vcx, |b, _| b.reactions_open()));
    click_on(vcx, "call-bar-react");
    vcx.run_until_parked();
    assert!(!b.read_with(vcx, |b, _| b.reactions_open()), "toggles shut");

    // Losing the gestures closes it too.
    click_on(vcx, "call-bar-react");
    vcx.run_until_parked();
    b.update(vcx, |b, cx| b.set_gestures(None, cx));
    assert!(!b.read_with(vcx, |b, _| b.reactions_open()));
}

#[gpui::test]
fn call_reactions_have_glyphs(_cx: &mut TestAppContext) {
    for code in domain::CALL_REACTIONS {
        assert!(components::call_reaction_glyph(code).is_some(), "{code}");
    }
    assert_eq!(components::call_reaction_glyph("clap"), Some("\u{1f44f}"));
    assert_eq!(components::call_reaction_glyph("no_such_emoji_x"), None);
}

#[gpui::test]
fn add_people_is_offered_only_when_the_host_says_so(cx: &mut TestAppContext) {
    let mut m = model();
    m.in_window = true;
    m.show_window = false;
    let (b, vcx) = bar(cx, m);
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("call-bar-add-people").is_none(),
        "the provider cannot ring: no control"
    );

    b.update(vcx, |b, cx| b.set_invite(true, cx));
    vcx.run_until_parked();
    assert!(b.read_with(vcx, |b, _| b.invite()));
    let seen = recorder(&b, vcx);
    click_on(vcx, "call-bar-add-people");
    assert_eq!(*seen.lock().unwrap(), [CallBarEvent::AddPeople]);

    // The same state again does not repaint the bar.
    let before = b.read_with(vcx, |b, _| b.renders());
    b.update(vcx, |b, cx| b.set_invite(true, cx));
    vcx.run_until_parked();
    assert_eq!(b.read_with(vcx, |b, _| b.renders()), before);

    b.update(vcx, |b, cx| b.set_invite(false, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-add-people").is_none());
}

#[gpui::test]
fn the_window_row_says_who_is_ringing_and_who_declined(cx: &mut TestAppContext) {
    use components::CallPending;
    let mut m = model();
    m.in_window = true;
    let (b, vcx) = bar(cx, m);
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("call-bar-pending").is_none(),
        "nobody rung"
    );

    let pending = vec![
        CallPending {
            name: "Bob Reyes".into(),
            declined: false,
        },
        CallPending {
            name: "Cleo Diaz".into(),
            declined: true,
        },
    ];
    b.update(vcx, |b, cx| b.set_pending(pending.clone(), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-pending").is_some());
    let labels: Vec<String> = vcx.update(|_, cx| {
        pending
            .iter()
            .map(|p| components::pending_label(p, cx))
            .collect()
    });
    assert_eq!(labels, ["Bob Reyes: Ringing", "Cleo Diaz: Declined"]);
}

#[gpui::test]
fn the_pending_row_takes_its_own_fixed_height_above_the_controls(cx: &mut TestAppContext) {
    use components::CallPending;
    let token = themes::metrics::LAYOUT_CALL_PENDING_HEIGHT;
    assert_eq!(components::call_pending_room(false), gpui::px(0.0));
    assert_eq!(components::call_pending_room(true), token);
    let mut m = model();
    m.in_window = true;
    let (b, vcx) = bar(cx, m);
    // Many people: the row stays one line, the stage never has to guess.
    let pending: Vec<CallPending> = (0..12)
        .map(|i| CallPending {
            name: format!("Person Number {i}").into(),
            declined: i % 2 == 0,
        })
        .collect();
    b.update(vcx, |b, cx| b.set_pending(pending, cx));
    vcx.run_until_parked();
    let row = vcx.debug_bounds("call-bar-pending").expect("the row");
    assert_eq!(row.size.height, token);
    let controls = vcx.debug_bounds("call-bar").expect("the controls");
    assert_eq!(
        controls.size.height,
        themes::metrics::LAYOUT_CALL_BAR_HEIGHT
    );
    assert_eq!(
        row.bottom(),
        controls.top(),
        "the row sits over the controls"
    );
}

#[gpui::test]
fn pending_people_lists_ringing_then_declined_and_skips_who_joined(cx: &mut TestAppContext) {
    let _ = cx;
    let call = LiveCall {
        id: LiveCallId(Arc::from("H1")),
        conversation: cid("C1"),
        participants: vec![uid("u1"), uid("u4")].into(),
        started: 0,
        created_by: None,
        is_dm: false,
        webinar: None,
        thread: None,
        invited: vec![uid("u2"), uid("u3"), uid("u4")].into(),
        declined: vec![uid("u3")].into(),
    };
    let rung = [uid("u2"), uid("u3"), uid("u4")];
    let got = components::pending_people(&call, &rung, |u| format!("name-{}", u.0));
    let got: Vec<(String, bool)> = got
        .into_iter()
        .map(|p| (p.name.to_string(), p.declined))
        .collect();
    // u4 joined: not pending. u3 declined: listed once, as declined.
    assert_eq!(
        got,
        [
            ("name-u2".to_string(), false),
            ("name-u3".to_string(), true)
        ]
    );
}

#[gpui::test]
fn pending_people_lists_only_who_this_client_rang(cx: &mut TestAppContext) {
    let _ = cx;
    let call = LiveCall {
        id: LiveCallId(Arc::from("H1")),
        conversation: cid("C1"),
        participants: vec![uid("u1")].into(),
        started: 0,
        created_by: None,
        is_dm: false,
        webinar: None,
        thread: None,
        invited: vec![uid("u2"), uid("u3")].into(),
        declined: vec![uid("u4")].into(),
    };
    let names = |rung: &[domain::UserId]| -> Vec<String> {
        components::pending_people(&call, rung, |u| u.0.to_string())
            .into_iter()
            .map(|p| p.name.to_string())
            .collect()
    };
    // u3 and u4 were rung by someone else: neither is listed.
    assert_eq!(names(&[uid("u2")]), ["u2"]);
    assert!(names(&[]).is_empty());
    assert_eq!(names(&[uid("u4")]), ["u4"]);
}

#[gpui::test]
fn the_guest_link_failure_text_reads_on_the_sidebar_ground(cx: &mut TestAppContext) {
    cx.update(themes::init_default);
    let registry = cx.read(themes::ThemeRegistry::global);
    for name in ["Parla Light", "Parla Dark"] {
        let theme = registry.get(name).unwrap();
        let tokens = themes::parla_tokens(&theme);
        let text = components::guest_link_failure_color(&tokens, theme.status().error);
        let ratio = themes::contrast(text, tokens.sidebar_background);
        assert!(ratio >= 4.5, "{name}: failure text is {ratio:.2}:1");
    }
}

fn camera_model(open: Option<DevicePanel>, camera: VideoControl) -> CallBarModel {
    let mut m = video_model(camera, VideoControl::Off);
    m.devices = Some(DeviceMenu {
        open,
        inputs: vec!["USB Mic".into()],
        outputs: vec![],
        input: None,
        output: None,
        cameras: vec!["FaceTime HD Camera".into(), "Logi 4K Stream Edition".into()],
        camera: Some("Logi 4K Stream Edition".into()),
    });
    m
}

#[gpui::test]
fn the_camera_list_has_the_default_and_checks_the_chosen_camera(cx: &mut TestAppContext) {
    let (b, vcx) = bar(
        cx,
        camera_model(Some(DevicePanel::Camera), VideoControl::Off),
    );
    let menu = vcx.update(|_, cx| b.read(cx).layout(cx)).devices.unwrap();
    let cameras: Vec<_> = menu
        .cameras
        .iter()
        .map(|r| (r.label.clone(), r.selected))
        .collect();
    assert_eq!(
        cameras,
        [
            ("System default".to_string(), false),
            ("FaceTime HD Camera".to_string(), false),
            ("Logi 4K Stream Edition".to_string(), true)
        ]
    );
    vcx.run_until_parked();
    // The camera menu lists cameras only.
    assert!(vcx.debug_bounds("call-bar-video-input-2").is_some());
    assert!(vcx.debug_bounds("call-bar-input-0").is_none());
    let seen = recorder(&b, vcx);
    click_on(vcx, "call-bar-video-input-1");
    assert_eq!(
        *seen.lock().unwrap(),
        [CallBarEvent::PickCamera(Some("FaceTime HD Camera".into()))]
    );
}

#[gpui::test]
fn split_buttons_toggle_on_the_main_part_and_list_on_the_chevron(cx: &mut TestAppContext) {
    let (b, vcx) = bar(cx, camera_model(None, VideoControl::Off));
    let seen = recorder(&b, vcx);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-devices").is_none());
    click_on(vcx, "call-bar-mute");
    click_on(vcx, "call-bar-mic-devices");
    click_on(vcx, "call-bar-camera-toggle");
    click_on(vcx, "call-bar-camera-devices");
    vcx.simulate_keystrokes("space");
    assert_eq!(
        *seen.lock().unwrap(),
        [
            CallBarEvent::ToggleMute,
            CallBarEvent::ToggleDevices(DevicePanel::Audio),
            CallBarEvent::ToggleCamera,
            CallBarEvent::ToggleDevices(DevicePanel::Camera),
            CallBarEvent::ToggleDevices(DevicePanel::Camera),
        ]
    );
}

#[gpui::test]
fn a_camera_the_join_forbids_has_no_camera_chevron(cx: &mut TestAppContext) {
    let (_b, vcx) = bar(cx, camera_model(None, VideoControl::Unavailable));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("call-bar-camera-devices").is_none());
    assert!(vcx.debug_bounds("call-bar-mic-devices").is_some());
}

/// The bar's title is `font.size.xs` at GPUI's own line height, which the
/// bar's height always holds: `line-height.body` does not move it.
#[gpui::test]
fn the_body_line_height_leaves_the_mini_windows_bar(cx: &mut TestAppContext) {
    setup(cx);
    let (_mini, vcx) = cx.add_window_view(move |_, _| components::CallMini::new(model(), None));
    vcx.update(|_, cx| {
        common::apply_theme(cx, r#""font.size.xs": 18, "line-height.body": 3"#);
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let bar = vcx.debug_bounds("call-mini-controls").expect("bar drawn");
    assert_eq!(bar.size.height, gpui::px(50.0));
}

#[gpui::test]
fn a_device_menu_row_holds_the_themes_text(cx: &mut TestAppContext) {
    let (_bar, vcx) = bar(cx, picker_model(true));
    vcx.update(|_, cx| common::apply_theme(cx, r#""font.size.sm": 20"#));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let row = vcx.debug_bounds("call-bar-input-0").expect("device row");
    assert_eq!(row.size.height, gpui::px(32.0));
}

#[gpui::test]
fn a_key_press_on_a_device_chevron_toggles_the_list_once(cx: &mut TestAppContext) {
    let (b, vcx) = bar(cx, picker_model(false));
    click_on(vcx, "call-bar-mic-devices");
    let seen = recorder(&b, vcx);
    for key in ["space", "enter"] {
        seen.lock().unwrap().clear();
        common::hold_key(vcx, key, 2);
        assert_eq!(
            *seen.lock().unwrap(),
            [CallBarEvent::ToggleDevices(DevicePanel::Audio)],
            "{key}"
        );
    }
}

#[gpui::test]
fn a_space_press_on_react_leaves_the_popover_open(cx: &mut TestAppContext) {
    let (b, vcx) = window_bar(cx);
    b.update(vcx, |b, cx| b.set_gestures(Some(false), cx));
    vcx.run_until_parked();
    common::focus_named(vcx, |name| name == "React");
    common::hold_key(vcx, "space", 0);
    assert!(b.read_with(vcx, |b, _| b.reactions_open()));
}

#[gpui::test]
fn a_held_space_press_on_react_closes_the_open_popover_once(cx: &mut TestAppContext) {
    let (b, vcx) = window_bar(cx);
    b.update(vcx, |b, cx| b.set_gestures(Some(false), cx));
    vcx.run_until_parked();
    common::focus_named(vcx, |name| name == "React");
    common::hold_key(vcx, "space", 0);
    assert!(b.read_with(vcx, |b, _| b.reactions_open()));
    common::focus_named(vcx, |name| name == "React");
    common::hold_key(vcx, "space", 2);
    assert!(!b.read_with(vcx, |b, _| b.reactions_open()));
}

#[gpui::test]
fn a_held_enter_press_on_react_closes_the_open_popover_once(cx: &mut TestAppContext) {
    let (b, vcx) = window_bar(cx);
    b.update(vcx, |b, cx| b.set_gestures(Some(false), cx));
    vcx.run_until_parked();
    common::focus_named(vcx, |name| name == "React");
    common::hold_key(vcx, "enter", 0);
    assert!(b.read_with(vcx, |b, _| b.reactions_open()));
    common::focus_named(vcx, |name| name == "React");
    common::hold_key(vcx, "enter", 2);
    assert!(!b.read_with(vcx, |b, _| b.reactions_open()));
}
