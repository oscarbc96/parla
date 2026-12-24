//! The blinking caret: the pure frame function, the platform rate parsers,
//! and the `TextInput` wiring (restart on input, the idle stop, no blink when
//! unfocused, inactive, reduced motion or frozen, and no re-render of the
//! input itself on a tick).

use std::time::Duration;

use components::caret::{BlinkRate, FADE_STEPS, IDLE_STOP, frame, set_caret_blink};
use components::text_input::TextInput;
use components::{Motion, set_motion};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};

const MS: fn(u64) -> Duration = Duration::from_millis;
const R: BlinkRate = BlinkRate::DEFAULT;

// Pure frame function. Default rate: cycle 1060 ms, fade 120 ms.

#[test]
fn solid_until_the_fade_out_starts() {
    let f = frame(R, MS(0));
    assert_eq!(f.opacity, 1.0);
    assert_eq!(f.next, Some(MS(410)));
    let f = frame(R, MS(400));
    assert_eq!(f.opacity, 1.0);
    assert_eq!(f.next, Some(MS(10)));
}

#[test]
fn fades_out_in_quantized_steps_then_is_hidden() {
    let mut seen = Vec::new();
    let mut t = MS(410);
    while t < MS(530) {
        let f = frame(R, t);
        assert!(f.opacity > 0.0 && f.opacity < 1.0, "{t:?} {}", f.opacity);
        seen.push(f.opacity);
        t += f.next.unwrap();
    }
    assert_eq!(t, MS(530));
    assert_eq!(seen.len(), FADE_STEPS as usize);
    assert!(seen.windows(2).all(|w| w[0] > w[1]), "{seen:?}");
    let f = frame(R, MS(530));
    assert_eq!(f.opacity, 0.0);
    assert_eq!(f.next, Some(MS(410)));
}

#[test]
fn fades_in_then_is_solid_in_the_next_cycle() {
    let f = frame(R, MS(940));
    assert!(f.opacity > 0.0 && f.opacity < 1.0);
    let mut last = 0.0;
    let mut t = MS(940);
    while t < MS(1060) {
        let f = frame(R, t);
        assert!(f.opacity > last);
        last = f.opacity;
        t += f.next.unwrap();
    }
    assert_eq!(t, MS(1060));
    assert_eq!(frame(R, MS(1060)).opacity, 1.0);
    assert_eq!(frame(R, MS(1070)).opacity, 1.0);
}

#[test]
fn stops_solid_at_the_first_cycle_boundary_after_the_idle_limit() {
    // 10 s rounds up to 10 cycles of 1060 ms.
    let stop = MS(10_600);
    assert!(stop >= IDLE_STOP);
    let before = frame(R, stop - MS(1));
    assert!(before.next.is_some());
    let at = frame(R, stop);
    assert_eq!(at.opacity, 1.0);
    assert_eq!(at.next, None);
    assert_eq!(frame(R, MS(60_000)).next, None);
}

#[test]
fn next_never_runs_past_the_stop() {
    let f = frame(R, MS(10_599));
    assert_eq!(f.next, Some(Duration::from_nanos(1_000_000)));
    let f = frame(R, MS(10_500));
    assert!(f.next.unwrap() <= MS(100));
}

#[test]
fn a_short_blink_period_shrinks_the_fade() {
    let r = BlinkRate {
        on: MS(50),
        off: MS(50),
    };
    // The fade takes the second half of the on phase: hidden by 50 ms.
    assert_eq!(frame(r, MS(10)).opacity, 1.0);
    assert!(frame(r, MS(35)).opacity < 1.0);
    assert_eq!(frame(r, MS(50)).opacity, 0.0);
}

#[test]
fn windows_rates() {
    assert_eq!(BlinkRate::from_windows_ms(u32::MAX), None);
    assert_eq!(BlinkRate::from_windows_ms(0), Some(BlinkRate::DEFAULT));
    assert_eq!(
        BlinkRate::from_windows_ms(500),
        Some(BlinkRate {
            on: MS(500),
            off: MS(500)
        })
    );
}

#[test]
fn gtk_rates() {
    assert_eq!(BlinkRate::from_gtk_settings(""), Some(BlinkRate::DEFAULT));
    assert_eq!(
        BlinkRate::from_gtk_settings("[Settings]\ngtk-cursor-blink=false\n"),
        None
    );
    assert_eq!(
        BlinkRate::from_gtk_settings("[Settings]\ngtk-cursor-blink = 0\n"),
        None
    );
    assert_eq!(
        BlinkRate::from_gtk_settings(
            "[Settings]\ngtk-cursor-blink=true\ngtk-cursor-blink-time=1200\n"
        ),
        Some(BlinkRate {
            on: MS(600),
            off: MS(600)
        })
    );
    // Another section's keys do not count.
    assert_eq!(
        BlinkRate::from_gtk_settings("[Other]\ngtk-cursor-blink=false\n[Settings]\n"),
        Some(BlinkRate::DEFAULT)
    );
}

// The input.

fn setup_with(
    cx: &mut TestAppContext,
    focus: bool,
    configure: impl FnOnce(&mut gpui::App),
) -> (Entity<TextInput>, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        configure(cx);
    });
    let (input, vcx) = cx.add_window_view(|_w, cx| TextInput::new(cx));
    input.update(vcx, |t, cx| t.set_text("hello", cx));
    if focus {
        vcx.update(|w, cx| {
            let handle = input.read(cx).focus_handle_for_test();
            w.focus(&handle, cx);
        });
    }
    vcx.run_until_parked();
    // The test window starts inactive; activate it once the input observes it.
    vcx.update(|w, _| w.activate_window());
    vcx.run_until_parked();
    (input, vcx)
}

fn setup(cx: &mut TestAppContext) -> (Entity<TextInput>, &mut VisualTestContext) {
    setup_with(cx, true, |_| {})
}

fn advance(vcx: &mut VisualTestContext, ms: u64) {
    vcx.executor().advance_clock(MS(ms));
    vcx.run_until_parked();
}

fn opacity(i: &Entity<TextInput>, vcx: &mut VisualTestContext) -> f32 {
    i.read_with(vcx, |t, cx| t.caret_opacity_for_test(cx))
}

fn armed(i: &Entity<TextInput>, vcx: &mut VisualTestContext) -> bool {
    i.read_with(vcx, |t, cx| t.caret_timer_armed_for_test(cx))
}

fn caret_renders(i: &Entity<TextInput>, vcx: &mut VisualTestContext) -> usize {
    i.read_with(vcx, |t, cx| t.caret_renders_for_test(cx))
}

#[gpui::test]
fn a_focused_caret_blinks_with_a_fade(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    assert_eq!(opacity(&i, vcx), 1.0);
    assert!(armed(&i, vcx));
    advance(vcx, 420);
    let mid = opacity(&i, vcx);
    assert!(mid > 0.0 && mid < 1.0, "{mid}");
    advance(vcx, 180);
    assert_eq!(opacity(&i, vcx), 0.0);
    advance(vcx, 530);
    assert_eq!(opacity(&i, vcx), 1.0);
}

#[gpui::test]
fn typing_restarts_the_blink_solid(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    advance(vcx, 600);
    assert_eq!(opacity(&i, vcx), 0.0);
    vcx.simulate_input("a");
    vcx.run_until_parked();
    assert_eq!(opacity(&i, vcx), 1.0);
    advance(vcx, 300);
    assert_eq!(opacity(&i, vcx), 1.0);
}

#[gpui::test]
fn a_caret_move_restarts_the_blink_solid(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    i.update(vcx, |t, cx| t.select(5..5, cx));
    advance(vcx, 600);
    assert_eq!(opacity(&i, vcx), 0.0);
    i.update(vcx, |t, cx| t.select(2..2, cx));
    vcx.run_until_parked();
    assert_eq!(opacity(&i, vcx), 1.0);
}

#[gpui::test]
fn a_key_that_changes_nothing_still_restarts_the_blink(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    i.update(vcx, |t, cx| t.select(0..0, cx));
    advance(vcx, 600);
    assert_eq!(opacity(&i, vcx), 0.0);
    vcx.simulate_keystrokes("left");
    vcx.run_until_parked();
    assert_eq!(opacity(&i, vcx), 1.0);
}

#[gpui::test]
fn a_click_restarts_the_blink_solid(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    advance(vcx, 600);
    assert_eq!(opacity(&i, vcx), 0.0);
    // The view fills the window; the text sits on its first row.
    let b = vcx.debug_bounds("text-input").expect("drawn");
    vcx.simulate_click(
        b.origin + gpui::point(gpui::px(2.0), gpui::px(2.0)),
        Modifiers::none(),
    );
    vcx.run_until_parked();
    assert_eq!(opacity(&i, vcx), 1.0);
}

#[gpui::test]
fn the_blink_stops_solid_when_idle_and_schedules_nothing(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    for _ in 0..110 {
        advance(vcx, 100);
    }
    assert_eq!(opacity(&i, vcx), 1.0);
    assert!(!armed(&i, vcx));
    let before = caret_renders(&i, vcx);
    advance(vcx, 30_000);
    assert_eq!(caret_renders(&i, vcx), before);
    // The next input starts it again.
    vcx.simulate_input("a");
    vcx.run_until_parked();
    assert!(armed(&i, vcx));
    advance(vcx, 600);
    assert_eq!(opacity(&i, vcx), 0.0);
}

#[gpui::test]
fn frozen_motion_keeps_the_caret_solid(cx: &mut TestAppContext) {
    let (i, vcx) = setup_with(cx, true, |cx| set_motion(cx, Motion::Frozen));
    advance(vcx, 600);
    assert_eq!(opacity(&i, vcx), 1.0);
    assert!(!armed(&i, vcx));
}

#[gpui::test]
fn reduced_motion_keeps_the_caret_solid(cx: &mut TestAppContext) {
    let (i, vcx) = setup_with(cx, true, |cx| cx.set_reduce_motion(true));
    advance(vcx, 600);
    assert_eq!(opacity(&i, vcx), 1.0);
    assert!(!armed(&i, vcx));
}

#[gpui::test]
fn the_system_turning_blinking_off_keeps_the_caret_solid(cx: &mut TestAppContext) {
    let (i, vcx) = setup_with(cx, true, |cx| set_caret_blink(cx, None));
    advance(vcx, 600);
    assert_eq!(opacity(&i, vcx), 1.0);
    assert!(!armed(&i, vcx));
}

#[gpui::test]
fn an_inactive_window_does_not_blink_and_activation_restarts(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    advance(vcx, 600);
    assert_eq!(opacity(&i, vcx), 0.0);
    vcx.deactivate_window();
    advance(vcx, 10);
    assert_eq!(opacity(&i, vcx), 1.0);
    assert!(!armed(&i, vcx));
    advance(vcx, 5_000);
    assert_eq!(opacity(&i, vcx), 1.0);
    vcx.update(|w, _| w.activate_window());
    vcx.run_until_parked();
    assert_eq!(opacity(&i, vcx), 1.0);
    assert!(armed(&i, vcx));
    advance(vcx, 600);
    assert_eq!(opacity(&i, vcx), 0.0);
}

#[gpui::test]
fn an_unfocused_input_schedules_nothing(cx: &mut TestAppContext) {
    let (i, vcx) = setup_with(cx, false, |_| {});
    let before = caret_renders(&i, vcx);
    advance(vcx, 600);
    assert!(!armed(&i, vcx));
    assert_eq!(caret_renders(&i, vcx), before);
}

#[gpui::test]
fn losing_focus_drops_the_timer(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    assert!(armed(&i, vcx));
    vcx.update(|w, cx| w.blur(cx));
    vcx.run_until_parked();
    assert!(!armed(&i, vcx));
}

#[gpui::test]
fn a_selection_has_no_caret_and_no_timer(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    assert!(armed(&i, vcx));
    i.update(vcx, |t, cx| t.select(1..3, cx));
    vcx.run_until_parked();
    assert!(!armed(&i, vcx));
    let before = caret_renders(&i, vcx);
    advance(vcx, 5_000);
    assert_eq!(caret_renders(&i, vcx), before);
}

#[gpui::test]
fn a_blink_tick_rebuilds_the_caret_and_not_the_input(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    let input_before = i.read_with(vcx, |t, _| t.renders_for_test());
    let caret_before = caret_renders(&i, vcx);
    for _ in 0..8 {
        advance(vcx, 130);
    }
    assert!(caret_renders(&i, vcx) > caret_before + 3);
    assert_eq!(i.read_with(vcx, |t, _| t.renders_for_test()), input_before);
}

/// A key restarts the blink before its frame is drawn, so that frame shows the
/// caret solid at its new place: a second frame for the caret alone would
/// double what every key costs.
#[gpui::test]
fn a_typed_key_is_one_frame(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    // Not `simulate_input`: it also sends an empty key before and after each.
    vcx.simulate_keystrokes("a");
    let input_before = i.read_with(vcx, |t, _| t.renders_for_test());
    let caret_before = caret_renders(&i, vcx);
    for key in ["b", "c", "d", "e"] {
        vcx.simulate_keystrokes(key);
    }
    assert_eq!(
        i.read_with(vcx, |t, _| t.renders_for_test()) - input_before,
        4
    );
    assert_eq!(caret_renders(&i, vcx) - caret_before, 4);
    // The one frame restarted the blink too.
    assert!(armed(&i, vcx));
    advance(vcx, 600);
    assert_eq!(opacity(&i, vcx), 0.0);
}
