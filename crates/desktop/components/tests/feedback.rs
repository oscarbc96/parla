//! Press, hover and toggle feedback (PAR-194): each element ends where it
//! should after the token duration, ends at once when motion holds still
//! (reduced motion or a frozen harness) and then asks for no more frames.

use std::time::Duration;

use components::controls::{ButtonKind, button, check_box, icon_button};
use components::icon::IconName;
use components::settings_controls::switch;
use gpui::{
    Background, Bounds, Context, InteractiveElement as _, IntoElement, Modifiers, MouseButton,
    ParentElement as _, Pixels, Quad, Render, Styled as _, TestAppContext, VisualTestContext,
    Window, div, point, prelude::FluentBuilder as _, px,
};
use themes::ActiveTheme as _;
use themes::metrics::{self, DURATION_FAST};

use crate::common::assert_no_frames;

const PAST_FAST: Duration = Duration::from_millis(121);

#[derive(Default)]
struct Host {
    on: bool,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_start()
            .gap(metrics::SPACE_8)
            .p(metrics::SPACE_8)
            .child(
                button("press", "Go", ButtonKind::Primary, true, &colors)
                    .debug_selector(|| "press".into()),
            )
            .child(
                icon_button("hover", IconName::More, "More", &colors, |_, _| {})
                    .debug_selector(|| "hover".into()),
            )
            .child(switch("sw", self.on, &colors, tokens.switch_thumb))
            .child(check_box("cb", self.on, &colors, tokens.border_control))
    }
}

#[derive(Clone, Copy)]
enum Still {
    No,
    Reduced,
    Frozen,
}

fn host(
    cx: &mut TestAppContext,
    still: Still,
    on: bool,
) -> (gpui::Entity<Host>, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        match still {
            Still::No => {}
            Still::Reduced => cx.set_reduce_motion(true),
            Still::Frozen => components::set_motion(cx, components::Motion::Frozen),
        }
    });
    let (view, vcx) = cx.add_window_view(move |_, _| Host { on });
    vcx.run_until_parked();
    (view, vcx)
}

fn redraw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

fn advance(vcx: &mut VisualTestContext, by: Duration) {
    vcx.executor().advance_clock(by);
    redraw(vcx);
}

fn bounds(vcx: &mut VisualTestContext, sel: &'static str) -> Bounds<Pixels> {
    vcx.debug_bounds(sel).expect(sel)
}

/// The quad that paints the ground of the element laid out at `b`, with its
/// bounds in logical pixels.
fn ground(vcx: &mut VisualTestContext, b: Bounds<Pixels>) -> Option<(Bounds<f32>, Quad)> {
    let (scale, quads) = vcx.update(|w, _| (w.scale_factor(), w.painted_quads()));
    let (x, y) = (
        f32::from(b.center().x) * scale,
        f32::from(b.center().y) * scale,
    );
    let area = f32::from(b.size.width) * f32::from(b.size.height) * scale * scale;
    quads.into_iter().find_map(|q| {
        let c = q.bounds.center();
        let a = q.bounds.size.width.0 * q.bounds.size.height.0;
        ((c.x.0 - x).abs() < 1.0 && (c.y.0 - y).abs() < 1.0 && a > area * 0.5 && a < area * 1.1)
            .then(|| (q.bounds.map(|v| v.0 / scale), q))
    })
}

/// How much of its laid out width the button's fill is painted at, about its
/// middle.
fn pressed_to(vcx: &mut VisualTestContext) -> f32 {
    let b = bounds(vcx, "press");
    let painted = ground(vcx, b).expect("the button's fill").0;
    painted.size.width / f32::from(b.size.width)
}

fn press(vcx: &mut VisualTestContext, down: bool) {
    let at = bounds(vcx, "press").center();
    if down {
        vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    } else {
        vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    }
    redraw(vcx);
}

/// One button that can be disabled, with or without a mouse listener of its
/// own: without one a disabled button takes no mouse events.
struct Toggled {
    enabled: bool,
    listening: bool,
}

impl Render for Toggled {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        div()
            .size_full()
            .flex()
            .items_start()
            .p(metrics::SPACE_8)
            .child(
                button("press", "Go", ButtonKind::Primary, self.enabled, &colors)
                    .debug_selector(|| "press".into())
                    .when(self.listening, |b| {
                        b.on_mouse_up(MouseButton::Left, |_, _, _| {})
                    }),
            )
    }
}

/// Press, disable, release, enable: the button comes back at its own size.
fn disabled_while_held(cx: &mut TestAppContext, listening: bool) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (view, vcx) = cx.add_window_view(move |_, _| Toggled {
        enabled: true,
        listening,
    });
    let set_enabled = |enabled: bool, vcx: &mut VisualTestContext| {
        view.update(vcx, |v, cx| {
            v.enabled = enabled;
            cx.notify();
        });
        redraw(vcx);
    };
    redraw(vcx);
    press(vcx, true);
    advance(vcx, PAST_FAST);
    assert_about(pressed_to(vcx), 0.97);
    set_enabled(false, vcx);
    press(vcx, false);
    advance(vcx, PAST_FAST);
    set_enabled(true, vcx);
    assert_about(pressed_to(vcx), 1.0);
    advance(vcx, PAST_FAST);
    assert_about(pressed_to(vcx), 1.0);
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_button_disabled_while_held_does_not_come_back_small(cx: &mut TestAppContext) {
    disabled_while_held(cx, false);
}

#[gpui::test]
fn a_listening_button_disabled_while_held_does_not_come_back_small(cx: &mut TestAppContext) {
    disabled_while_held(cx, true);
}

#[track_caller]
fn assert_about(got: f32, want: f32) {
    assert!((got - want).abs() < 0.002, "{got}, want {want}");
}

#[gpui::test]
fn a_pressed_button_scales_down_and_returns_then_stops(cx: &mut TestAppContext) {
    let (_, vcx) = host(cx, Still::No, false);
    let laid_out = bounds(vcx, "press");
    assert_about(pressed_to(vcx), 1.0);
    press(vcx, true);
    advance(vcx, PAST_FAST);
    assert_about(pressed_to(vcx), 0.97);
    assert_eq!(bounds(vcx, "press"), laid_out, "no layout shift");
    assert_no_frames(vcx);
    press(vcx, false);
    advance(vcx, PAST_FAST);
    assert_about(pressed_to(vcx), 1.0);
    assert_no_frames(vcx);
}

/// The hit area is the laid out one, also outside the shrunk paint.
#[gpui::test]
fn a_pressed_button_keeps_its_hit_area(cx: &mut TestAppContext) {
    let (_, vcx) = host(cx, Still::No, false);
    let b = bounds(vcx, "press");
    let edge = point(b.origin.x + px(0.5), b.center().y);
    vcx.simulate_mouse_down(edge, MouseButton::Left, Modifiers::none());
    redraw(vcx);
    advance(vcx, PAST_FAST);
    assert_about(pressed_to(vcx), 0.97);
}

fn no_press_scale(cx: &mut TestAppContext, still: Still) {
    let (_, vcx) = host(cx, still, false);
    press(vcx, true);
    assert_about(pressed_to(vcx), 1.0);
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_pressed_button_holds_still_under_reduce_motion(cx: &mut TestAppContext) {
    no_press_scale(cx, Still::Reduced);
}

#[gpui::test]
fn a_pressed_button_holds_still_when_frozen(cx: &mut TestAppContext) {
    no_press_scale(cx, Still::Frozen);
}

/// A button in a box that is itself painted at half size.
struct Halved;

impl Render for Halved {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        div().size_full().p(metrics::SPACE_8).child(
            div()
                .flex()
                .items_start()
                .scale(0.5, point(0.5, 0.5))
                .child(
                    button("press", "Go", ButtonKind::Primary, true, &colors)
                        .debug_selector(|| "press".into()),
                ),
        )
    }
}

#[gpui::test]
fn a_pressed_button_composes_with_a_scale_around_it(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_, vcx) = cx.add_window_view(|_, _| Halved);
    redraw(vcx);
    press(vcx, true);
    advance(vcx, PAST_FAST);
    let b = bounds(vcx, "press");
    let (scale, quads) = vcx.update(|w, _| (w.scale_factor(), w.painted_quads()));
    let want = f32::from(b.size.width) * 0.5 * 0.97 * scale;
    assert!(
        quads
            .iter()
            .any(|q| (q.bounds.size.width.0 - want).abs() < 0.2),
        "no quad {want} wide"
    );
    assert_no_frames(vcx);
}

fn hover_ground(vcx: &mut VisualTestContext) -> Option<Background> {
    let b = bounds(vcx, "hover");
    ground(vcx, b).map(|(_, q)| q.background)
}

fn full_hover(vcx: &mut VisualTestContext) -> Background {
    vcx.update(|_, cx| cx.theme().colors().element_hover.into())
}

fn move_to(vcx: &mut VisualTestContext, at: gpui::Point<Pixels>) {
    vcx.simulate_mouse_move(at, None, Modifiers::none());
    redraw(vcx);
}

#[gpui::test]
fn a_hover_ground_fades_in_and_leaves_at_once(cx: &mut TestAppContext) {
    let (_, vcx) = host(cx, Still::No, false);
    let full = full_hover(vcx);
    let at = bounds(vcx, "hover").center();
    move_to(vcx, at);
    advance(vcx, DURATION_FAST / 2);
    let mid = hover_ground(vcx).expect("fading in");
    assert_ne!(mid, full);
    advance(vcx, PAST_FAST);
    assert_eq!(hover_ground(vcx), Some(full));
    assert_no_frames(vcx);
    move_to(vcx, point(px(0.0), px(0.0)));
    assert_eq!(hover_ground(vcx), None, "out at once");
    assert_no_frames(vcx);
}

fn hover_at_once(cx: &mut TestAppContext, still: Still) {
    let (_, vcx) = host(cx, still, false);
    let full = full_hover(vcx);
    let at = bounds(vcx, "hover").center();
    move_to(vcx, at);
    assert_eq!(hover_ground(vcx), Some(full));
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_hover_ground_swaps_under_reduce_motion(cx: &mut TestAppContext) {
    hover_at_once(cx, Still::Reduced);
}

#[gpui::test]
fn a_hover_ground_swaps_when_frozen(cx: &mut TestAppContext) {
    hover_at_once(cx, Still::Frozen);
}

/// Where the thumb and the check mark are: the thumb's offset in its track
/// and the width of the drawn mark.
fn toggled(vcx: &mut VisualTestContext) -> (f32, f32) {
    let thumb = bounds(vcx, "sw-thumb").origin.x - bounds(vcx, "sw").origin.x;
    (
        f32::from(thumb),
        f32::from(bounds(vcx, "cb-mark").size.width),
    )
}

fn off_and_on() -> ((f32, f32), (f32, f32)) {
    let off = f32::from(metrics::SPACE_1);
    let travel = f32::from(metrics::LAYOUT_SWITCH_WIDTH - metrics::SPACE_6) - 2.0 * off;
    ((off, 0.0), (off + travel, f32::from(metrics::ICON_SIZE_SM)))
}

fn set_on(view: &gpui::Entity<Host>, on: bool, vcx: &mut VisualTestContext) {
    view.update(vcx, |h, cx| {
        h.on = on;
        cx.notify();
    });
    redraw(vcx);
}

#[gpui::test]
fn a_toggle_slides_and_draws_then_stops(cx: &mut TestAppContext) {
    let (view, vcx) = host(cx, Still::No, false);
    let (off, on) = off_and_on();
    assert_eq!(toggled(vcx).0, off.0);
    set_on(&view, true, vcx);
    let start = toggled(vcx);
    assert!(start.0 < on.0 && start.1 < on.1, "not there yet: {start:?}");
    advance(vcx, PAST_FAST);
    assert_eq!(toggled(vcx), on);
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_toggle_already_on_draws_on_at_once(cx: &mut TestAppContext) {
    let (_, vcx) = host(cx, Still::No, true);
    assert_eq!(toggled(vcx), off_and_on().1);
    assert_no_frames(vcx);
}

fn toggle_at_once(cx: &mut TestAppContext, still: Still) {
    let (view, vcx) = host(cx, still, false);
    set_on(&view, true, vcx);
    assert_eq!(toggled(vcx), off_and_on().1);
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_toggle_swaps_under_reduce_motion(cx: &mut TestAppContext) {
    toggle_at_once(cx, Still::Reduced);
}

#[gpui::test]
fn a_toggle_swaps_when_frozen(cx: &mut TestAppContext) {
    toggle_at_once(cx, Still::Frozen);
}
