//! The Dock icon of a call (`parla::call_dock`): when it is there, what its
//! menu says and what its commands do. A fake helper over in-memory pipes.

use super::*;
use ::call_dock::{Command, Menu};
use calls::{CaptureState, HelperMsg, MediaKind, encode_helper};
use gpui::App;
use parla::call_dock::CallDock;
use parla::instance::ShowFallback;
use std::cell::Cell;
use std::rc::Rc;

fn dock(cx: &mut TestAppContext) -> Fake {
    let icon = Fake::default();
    let f = icon.clone();
    cx.update(|cx| CallDock::install(Box::new(f), cx));
    cx.run_until_parked();
    icon
}

/// A native call rig with the icon installed.
fn rig(cx: &mut TestAppContext) -> (Rig, FakeEngine, Fake) {
    let (r, e) = native_setup(cx, "native", true);
    let icon = dock(cx);
    (r, e, icon)
}

fn last_menu(icon: &Fake) -> Menu {
    let lines = icon.lines();
    Menu::decode(lines.last().expect("a menu was sent")).expect("the line is a menu")
}

fn press(icon: &Fake, c: Command, cx: &mut TestAppContext) {
    icon.say_line(c.encode());
    cx.run_until_parked();
}

fn write_calls(r: &Rig, calls: &str, cx: &mut TestAppContext) {
    std::fs::write(
        &ConfigPaths::at(r._dir.path()).settings,
        format!(r#"{{ "locale": "en", "calls": {{ {calls} }} }}"#),
    )
    .unwrap();
    cx.update(|cx| cx.global_mut::<settings::SettingsStore>().reload());
    cx.run_until_parked();
}

#[gpui::test]
async fn the_icon_comes_with_the_call_and_goes_when_it_is_left(cx: &mut TestAppContext) {
    let (r, e, icon) = rig(cx);
    assert_eq!(icon.spawns(), 0, "no icon without a call");
    join(&r.session, "C1", cx);
    assert_eq!((icon.spawns(), icon.alive()), (1, 1));
    e.say(CallEvent::Live);
    cx.run_until_parked();
    cx.update(CallManager::leave);
    cx.run_until_parked();
    assert_eq!((icon.spawns(), icon.alive()), (1, 0));
}

#[gpui::test]
async fn the_icon_goes_when_the_call_ends_by_itself(cx: &mut TestAppContext) {
    let (r, e, icon) = rig(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    e.say(CallEvent::Left);
    cx.run_until_parked();
    assert_eq!(icon.alive(), 0);
}

#[gpui::test]
async fn two_calls_in_a_row_leave_one_icon(cx: &mut TestAppContext) {
    let (r, _e, icon) = rig(cx);
    join(&r.session, "C1", cx);
    cx.update(CallManager::leave);
    cx.run_until_parked();
    live_call(&r.provider, "D1", false);
    cx.run_until_parked();
    join(&r.session, "D1", cx);
    assert_eq!((icon.spawns(), icon.alive()), (2, 1));
}

#[gpui::test]
async fn a_call_in_the_provider_window_has_the_icon_too(cx: &mut TestAppContext) {
    let (_dir, fake) = init(cx, "window", true);
    let (provider, session) = session(cx, "w1", caps());
    let icon = dock(cx);
    live_call(&provider, "C1", false);
    cx.run_until_parked();
    join(&session, "C1", cx);
    fake.live();
    cx.run_until_parked();
    assert_eq!(icon.alive(), 1);
    assert_eq!(last_menu(&icon).mute, "Mute");
    // A microphone that Parla cannot mute has no row, as in the call bar.
    fake.say_line(&encode_helper(&HelperMsg::Capture {
        kind: MediaKind::Microphone,
        state: CaptureState::Unsupported,
    }));
    cx.run_until_parked();
    assert_eq!(last_menu(&icon).mute, "");
    press(&icon, Command::Show, cx);
    assert!(
        fake.lines().iter().any(|l| l.contains("show")),
        "the window is asked to come forward: {:?}",
        fake.lines().len()
    );
    fake.exit();
    cx.run_until_parked();
    assert_eq!(icon.alive(), 0);
}

/// macOS puts its own Quit row under ours: "Salir" in Spanish, "Surt" in
/// Catalan. The row that leaves the call must not read the same.
#[test]
fn leave_does_not_read_like_the_quit_row_of_macos() {
    for (locale, leave) in [
        ("en", "Leave"),
        ("es", "Salir de la llamada"),
        ("ca", "Surt de la trucada"),
    ] {
        let chain = i18n::chain(
            &i18n::LocalePref::Code(locale.parse().unwrap()),
            &[],
            i18n::LocaleSet::embedded(),
        );
        let l = i18n::Localizer::new(chain, &[parla::catalog()]).unwrap();
        assert_eq!(l.format("parla", "call-dock-leave", None), leave);
    }
}

#[gpui::test]
async fn the_menu_says_mute_or_unmute_and_the_command_toggles(cx: &mut TestAppContext) {
    let (r, e, icon) = rig(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    assert_eq!(
        last_menu(&icon),
        Menu {
            mute: "Unmute".into(),
            show: "Show call".into(),
            leave: "Leave".into(),
        }
    );
    press(&icon, Command::ToggleMute, cx);
    assert_eq!(*e.0.mutes.lock().unwrap(), vec![true, false]);
    e.say(CallEvent::Muted(false));
    cx.run_until_parked();
    assert_eq!(last_menu(&icon).mute, "Mute");
    assert_eq!(icon.spawns(), 1, "a menu change keeps the process");
}

/// Speakers and people change all the time; the pipe carries menu changes only.
#[gpui::test]
async fn a_change_that_is_not_in_the_menu_sends_nothing(cx: &mut TestAppContext) {
    let (r, e, icon) = rig(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    let before = icon.lines().len();
    e.say(CallEvent::Participants(vec![attendee("a", false)]));
    cx.run_until_parked();
    e.say(CallEvent::Participants(vec![
        attendee("a", false),
        attendee("b", false),
    ]));
    cx.run_until_parked();
    assert_eq!((before, icon.lines().len()), (1, 1));
}

#[gpui::test]
async fn leave_on_the_icon_leaves_the_call(cx: &mut TestAppContext) {
    let (r, e, icon) = rig(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    press(&icon, Command::Leave, cx);
    assert!(bar(cx).is_none(), "the call is left");
    assert_eq!(icon.alive(), 0);
}

/// Quit on the icon: the call goes on and the icon stays away until the next.
#[gpui::test]
async fn quitting_the_icon_keeps_the_call(cx: &mut TestAppContext) {
    let (r, e, icon) = rig(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    press(&icon, Command::Hide, cx);
    e.say(CallEvent::Muted(false));
    cx.run_until_parked();
    assert!(bar(cx).is_some(), "the call is still running");
    assert_eq!((icon.spawns(), icon.alive()), (1, 0));

    cx.update(CallManager::leave);
    cx.run_until_parked();
    join(&r.session, "C1", cx);
    assert_eq!((icon.spawns(), icon.alive()), (2, 1));
}

/// Force quit, or a crash of the helper: the same, and no restart loop.
#[gpui::test]
async fn a_helper_that_dies_is_not_restarted_during_the_call(cx: &mut TestAppContext) {
    let (r, e, icon) = rig(cx);
    join(&r.session, "C1", cx);
    icon.exit();
    cx.run_until_parked();
    e.say(CallEvent::Live);
    cx.run_until_parked();
    assert!(bar(cx).is_some());
    assert_eq!((icon.spawns(), icon.alive()), (1, 0));
}

#[gpui::test]
async fn a_helper_that_cannot_start_does_not_touch_the_call(cx: &mut TestAppContext) {
    let (r, e, icon) = rig(cx);
    icon.fail_next_spawn();
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    assert_eq!(bar(cx).unwrap().phase, CallBarPhase::Live);
    assert_eq!(icon.spawns(), 0, "not tried again for this call");
}

#[gpui::test]
async fn the_setting_applies_to_the_running_call(cx: &mut TestAppContext) {
    let (r, _e, icon) = rig(cx);
    join(&r.session, "C1", cx);
    write_calls(&r, r#""join_with": "native", "dock_icon": false"#, cx);
    assert_eq!(icon.alive(), 0);
    write_calls(&r, r#""join_with": "native", "dock_icon": true"#, cx);
    assert_eq!((icon.spawns(), icon.alive()), (2, 1));
}

#[gpui::test]
async fn show_opens_the_call_window(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    let icon = dock(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    press(&icon, Command::Show, cx);
    assert!(manager(cx).read_with(cx, |m, _| m.video_window_open()));
}

/// An audio call has no window of its own: Show brings Parla's main window.
#[gpui::test]
async fn show_brings_the_main_window_for_an_audio_only_call(cx: &mut TestAppContext) {
    let (r, e, icon) = rig(cx);
    let shown = Rc::new(Cell::new(0));
    let count = shown.clone();
    let opener = move |_: &mut App| count.set(count.get() + 1);
    cx.update(|cx| cx.set_global(ShowFallback(Rc::new(opener))));
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    let windows = cx.windows().len();
    press(&icon, Command::Show, cx);
    assert_eq!(shown.get(), 1, "the main window is asked for once");
    assert_eq!(cx.windows().len(), windows, "no call window opens");
    manager(cx).read_with(cx, |m, _| assert!(!m.video_window_open()));
}

/// The mini window is where the call is: Show raises it and does not swap it
/// for the call window.
#[gpui::test]
async fn show_keeps_the_mini_window(cx: &mut TestAppContext) {
    let (r, e) = video_setup(cx);
    let icon = dock(cx);
    join(&r.session, "C1", cx);
    e.say(CallEvent::Live);
    cx.run_until_parked();
    cx.update(CallManager::show_mini_window);
    cx.run_until_parked();
    press(&icon, Command::Show, cx);
    manager(cx).read_with(cx, |m, _| {
        assert!(m.mini_window_open());
        assert!(!m.video_window_open());
    });
}
