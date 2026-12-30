//! Panes slide: a new one grows from the divider, a closed one leaves the same
//! way, and the focus border fades between them (`docs/design/motion.md`). Only
//! the drawing moves: the panes have their final bounds, focus and clicks from
//! the first frame. What still covers a pane is `pane-ground-N`.

use std::sync::Arc;
use std::time::Duration;

use domain::test_support::{FakeFactory, FakeProvider, conv, member, msg, uid};
use gpui::{
    Bounds, Entity, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext, point, px,
    size,
};
use parla::actions::pane;
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use store::{MemoryStore, Store};
use themes::ActiveTheme as _;
use themes::metrics::{DURATION_FAST, DURATION_SLOW};

const FRAME: Duration = Duration::from_millis(16);
/// Early enough in a slide that most of the way is still to go.
const EARLY: Duration = Duration::from_millis(40);

/// #general in the only pane of a wide window.
fn window(cx: &mut TestAppContext) -> (Entity<RootView>, &mut VisualTestContext) {
    let dir = tempfile::tempdir().unwrap();
    // The host's own "Reduce motion" switch must not decide these tests.
    std::fs::write(
        dir.path().join("settings.json"),
        r#"{ "reduce_motion": "off" }"#,
    )
    .unwrap();
    cx.update(|cx| {
        parla::init_without_watcher(cx, settings::ConfigPaths::at(dir.path()));
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    let p = Arc::new(FakeProvider::new("w1", uid("u1")));
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    p.add_message(msg("C1", "1700000100.000000", "hello"));
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.update(|w, _| w.activate_window());
    vcx.simulate_resize(size(px(2400.0), px(1000.0)));
    vcx.run_until_parked();
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    session.update(vcx, |s, cx| s.open(domain::test_support::cid("C1"), cx));
    vcx.run_until_parked();
    settle(vcx);
    (view, vcx)
}

/// Lets `by` pass and draws only what asked to be drawn.
fn tick(vcx: &mut VisualTestContext, by: Duration) {
    vcx.executor().advance_clock(by);
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.simulate_next_frame(cx);
    });
    vcx.run_until_parked();
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..3 {
        tick(vcx, DURATION_SLOW);
    }
}

#[track_caller]
fn assert_no_frames(vcx: &mut VisualTestContext) {
    tick(vcx, Duration::ZERO);
    assert_eq!(
        vcx.update(|w, cx| w.simulate_next_frame(cx)),
        0,
        "frames still requested"
    );
}

#[track_caller]
fn bounds(vcx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    vcx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
}

fn ground(vcx: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
    vcx.debug_bounds("pane-ground-0")
}

/// How wide the last pane of a row looks: from the moving line to its far edge.
fn drawn_width(vcx: &mut VisualTestContext, pane: &'static str) -> f32 {
    let from = bounds(vcx, pane);
    let line = ground(vcx).map_or(from.left(), |g| g.right());
    f32::from(from.right() - line)
}

/// Splits and closes the switcher of the new pane; no time passes.
fn split(vcx: &mut VisualTestContext) {
    vcx.dispatch_action(pane::SplitRight);
    vcx.run_until_parked();
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
}

fn close(vcx: &mut VisualTestContext) {
    vcx.dispatch_action(pane::Close);
    vcx.run_until_parked();
}

fn focused_pane(view: &Entity<RootView>, vcx: &mut VisualTestContext) -> Option<usize> {
    view.update_in(vcx, |v, window, cx| {
        v.split_focus_handles(cx)
            .iter()
            .position(|h| h.contains_focused(window, cx))
    })
}

fn panes(view: &Entity<RootView>, vcx: &mut VisualTestContext) -> usize {
    view.read_with(vcx, |v, cx| v.split_focus_handles(cx).len())
}

#[gpui::test]
fn a_new_pane_grows_from_the_divider(cx: &mut TestAppContext) {
    let (_view, vcx) = window(cx);
    split(vcx);
    let laid_out = (bounds(vcx, "pane-0"), bounds(vcx, "pane-1"));
    let first = drawn_width(vcx, "pane-1");
    tick(vcx, EARLY);
    let early = drawn_width(vcx, "pane-1");
    tick(vcx, EARLY);
    let later = drawn_width(vcx, "pane-1");
    let full = f32::from(laid_out.1.size.width);
    assert!(
        first < 2.0 && first < early && early < later && later < full,
        "{first} {early} {later} of {full}"
    );
    settle(vcx);
    assert!(ground(vcx).is_none(), "nothing covers it at the end");
    assert_eq!(
        (bounds(vcx, "pane-0"), bounds(vcx, "pane-1")),
        laid_out,
        "laid out at its final size all along"
    );
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_pane_split_down_grows_upwards(cx: &mut TestAppContext) {
    let (_view, vcx) = window(cx);
    vcx.dispatch_action(pane::SplitDown);
    vcx.run_until_parked();
    vcx.simulate_keystrokes("escape");
    tick(vcx, EARLY);
    let pane = bounds(vcx, "pane-1");
    let ground = ground(vcx).expect("part way");
    assert!(
        ground.bottom() > pane.top() && ground.bottom() < pane.bottom(),
        "{ground:?} {pane:?}"
    );
    assert!((ground.size.width - pane.size.width).abs() < px(2.0));
    settle(vcx);
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_closed_pane_leaves_the_way_it_came(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    split(vcx);
    settle(vcx);
    let pane = bounds(vcx, "pane-1");
    close(vcx);
    assert_eq!(panes(&view, vcx), 1, "it is gone at once");
    let first = ground(vcx).expect("its ground is still there");
    assert!((first.left() - pane.left()).abs() < px(3.0), "{first:?}");
    assert!((first.right() - pane.right()).abs() < px(3.0), "{first:?}");
    tick(vcx, EARLY);
    let later = ground(vcx).expect("part way");
    assert!(later.left() > first.left(), "{first:?} {later:?}");
    assert!((later.right() - pane.right()).abs() < px(3.0), "{later:?}");
    settle(vcx);
    assert!(ground(vcx).is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn closing_the_first_pane_moves_the_line_to_the_left(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    split(vcx);
    settle(vcx);
    vcx.dispatch_action(pane::FocusLeft);
    settle(vcx);
    let pane = bounds(vcx, "pane-0");
    close(vcx);
    assert_eq!(panes(&view, vcx), 1);
    tick(vcx, EARLY);
    let ground = ground(vcx).expect("part way");
    assert!((ground.left() - pane.left()).abs() < px(3.0), "{ground:?}");
    assert!(ground.right() < pane.right(), "{ground:?} {pane:?}");
    settle(vcx);
    assert_no_frames(vcx);
}

fn at_once(cx: &mut TestAppContext, set: impl Fn(&mut gpui::App)) {
    let (_view, vcx) = window(cx);
    // It moves without the setting: the frames below are still for a reason.
    split(vcx);
    tick(vcx, EARLY);
    assert!(ground(vcx).is_some(), "moves by default");
    settle(vcx);
    close(vcx);
    settle(vcx);

    vcx.update(|_, cx| set(cx));
    split(vcx);
    assert!(ground(vcx).is_none(), "open on the first frame");
    assert_eq!(border(vcx, "pane-1"), 1.0);
    assert_eq!(border(vcx, "pane-0"), 0.0);
    assert_no_frames(vcx);
    vcx.dispatch_action(pane::FocusLeft);
    vcx.run_until_parked();
    assert_eq!(border(vcx, "pane-0"), 1.0);
    assert_eq!(border(vcx, "pane-1"), 0.0);
    close(vcx);
    assert!(ground(vcx).is_none(), "gone on the first frame");
    assert_no_frames(vcx);
}

#[gpui::test]
fn panes_are_there_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    at_once(cx, |cx| cx.set_reduce_motion(true));
}

#[gpui::test]
fn panes_are_there_at_once_when_frozen(cx: &mut TestAppContext) {
    at_once(cx, |cx| {
        components::set_motion(cx, components::Motion::Frozen)
    });
}

/// How much of the focus colour the border of `pane` is painted with, 0 to 1.
/// A square border is painted as four strips; this reads the bottom one.
fn border(vcx: &mut VisualTestContext, pane: &'static str) -> f32 {
    let at = bounds(vcx, pane);
    vcx.update(|w, cx| {
        let focus = cx.theme().colors().border_focused;
        let scale = w.scale_factor();
        w.painted_quads()
            .into_iter()
            .filter_map(|q| {
                let strip = q.bounds.intersect(&q.content_mask.bounds);
                let strip = strip.map(|v| px(v.0 / scale));
                let color = q.background.as_solid()?;
                ((strip.left() - at.left()).abs() < px(1.5)
                    && (strip.right() - at.right()).abs() < px(1.5)
                    && (strip.bottom() - at.bottom()).abs() < px(1.5)
                    && strip.size.height < px(1.5)
                    && (color.h - focus.h).abs() < 0.01
                    && (color.s - focus.s).abs() < 0.01)
                    .then_some(color.a / focus.a)
            })
            .fold(0.0, f32::max)
    })
}

#[gpui::test]
fn the_focus_border_fades_between_the_panes(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    split(vcx);
    settle(vcx);
    assert_eq!((border(vcx, "pane-0"), border(vcx, "pane-1")), (0.0, 1.0));
    vcx.dispatch_action(pane::FocusLeft);
    vcx.run_until_parked();
    assert_eq!(
        focused_pane(&view, vcx),
        Some(0),
        "the keyboard moves at once"
    );
    tick(vcx, DURATION_FAST / 6);
    let (to, from) = (border(vcx, "pane-0"), border(vcx, "pane-1"));
    assert!(to > 0.0 && to < 1.0, "comes in: {to}");
    assert!(from > 0.0 && from < 1.0, "goes out: {from}");
    settle(vcx);
    assert_eq!((border(vcx, "pane-0"), border(vcx, "pane-1")), (1.0, 0.0));
    assert_no_frames(vcx);
}

#[gpui::test]
fn clicks_and_keys_go_to_the_final_panes_while_they_move(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    split(vcx);
    assert_eq!(focused_pane(&view, vcx), Some(1));
    tick(vcx, FRAME);
    let covered = ground(vcx).expect("part way");
    vcx.dispatch_action(pane::FocusLeft);
    vcx.run_until_parked();
    assert_eq!(focused_pane(&view, vcx), Some(0));
    let new = bounds(vcx, "pane-1");
    let at = point(new.left() + px(24.0), new.bottom() - px(24.0));
    assert!(covered.contains(&at), "still under the ground");
    vcx.simulate_click(at, Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(focused_pane(&view, vcx), Some(1), "the click acts on it");

    // The closed pane takes no click: its place is the other pane's already.
    settle(vcx);
    close(vcx);
    assert!(ground(vcx).is_some(), "its ground is still there");
    assert_eq!(focused_pane(&view, vcx), Some(0));
    vcx.simulate_click(at, Modifiers::none());
    vcx.run_until_parked();
    assert_eq!((panes(&view, vcx), focused_pane(&view, vcx)), (1, Some(0)));
}

#[gpui::test]
fn two_quick_splits_end_right(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    split(vcx);
    tick(vcx, EARLY);
    let before = ground(vcx).expect("the first one moves").right();
    split(vcx);
    let after = ground(vcx).expect("and goes on").right();
    assert!((before - after).abs() < px(1.0), "{before:?} {after:?}");
    let second = vcx.debug_bounds("pane-ground-1").expect("the second one");
    assert!((second.right() - bounds(vcx, "pane-2").right()).abs() < px(3.0));
    settle(vcx);
    assert_eq!(panes(&view, vcx), 3);
    assert!(ground(vcx).is_none() && vcx.debug_bounds("pane-ground-1").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_close_part_way_goes_on_from_where_the_line_is(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    split(vcx);
    tick(vcx, EARLY);
    let before = ground(vcx).expect("opening").right();
    close(vcx);
    let after = ground(vcx).expect("closing").left();
    assert!((before - after).abs() < px(2.0), "{before:?} {after:?}");
    // And a split part way through that close, the same.
    tick(vcx, EARLY);
    let before = ground(vcx).expect("closing").left();
    split(vcx);
    let after = ground(vcx).expect("opening again").right();
    assert!((before - after).abs() < px(2.0), "{before:?} {after:?}");
    assert!(vcx.debug_bounds("pane-ground-1").is_none(), "one line");
    settle(vcx);
    assert_eq!(panes(&view, vcx), 2);
    assert!(ground(vcx).is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_resize_puts_the_panes_in_place_at_once(cx: &mut TestAppContext) {
    let (_view, vcx) = window(cx);
    let moves: [fn(&mut VisualTestContext); 3] = [
        |vcx| vcx.simulate_resize(size(px(2300.0), px(1000.0))),
        |vcx| vcx.dispatch_action(pane::ResizeLeft),
        |vcx| vcx.dispatch_action(pane::Equalize),
    ];
    for (i, resize) in moves.into_iter().enumerate() {
        split(vcx);
        tick(vcx, EARLY);
        assert!(ground(vcx).is_some(), "{i}: part way");
        resize(vcx);
        vcx.run_until_parked();
        assert!(ground(vcx).is_none(), "{i}: in place");
        settle(vcx);
        assert_no_frames(vcx);
        close(vcx);
        settle(vcx);
    }
}

#[gpui::test]
fn a_slide_does_not_rebuild_the_timelines(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    let timeline = view.read_with(vcx, |v, cx| v.timeline(cx).unwrap().clone());
    let renders = |vcx: &mut VisualTestContext| timeline.read_with(vcx, |t, _| t.renders());
    let still_moving = |vcx: &mut VisualTestContext| {
        // The frame that gives the timeline its new width.
        tick(vcx, FRAME);
        tick(vcx, FRAME);
        let before = renders(vcx);
        for _ in 0..8 {
            tick(vcx, FRAME);
            assert!(ground(vcx).is_some(), "part way");
        }
        assert_eq!(renders(vcx), before, "not laid out again while it moves");
    };
    split(vcx);
    still_moving(vcx);
    settle(vcx);
    close(vcx);
    still_moving(vcx);
}

/// Shows a toast and closes the focused pane, as a direct message that fails
/// does, and stops part way.
fn close_with_a_toast(vcx: &mut VisualTestContext) {
    vcx.update(|_, cx| {
        let toast = components::Toast::new(components::ToastKind::Error, "Not sent");
        components::Toasts::push(cx, toast);
    });
    settle(vcx);
    close(vcx);
    tick(vcx, EARLY);
}

/// Where in the drawing order the ground of `selector` is painted: of two that
/// overlap, the higher one covers the other.
#[track_caller]
fn painted_at(vcx: &mut VisualTestContext, selector: &'static str) -> u32 {
    let at = bounds(vcx, selector);
    let (scale, quads) = vcx.update(|w, _| (w.scale_factor(), w.painted_quads()));
    let at = at.map(|v| f32::from(v) * scale);
    quads
        .into_iter()
        .filter(|q| {
            let (quad, near) = (q.bounds.map(|v| v.0), 2.0 * scale);
            (quad.left() - at.left()).abs() < near
                && (quad.right() - at.right()).abs() < near
                && (quad.top() - at.top()).abs() < near
                && (quad.bottom() - at.bottom()).abs() < near
        })
        .map(|q| q.order)
        .max()
        .unwrap_or_else(|| panic!("{selector} has a ground"))
}

#[track_caller]
fn assert_toast_over_ground(vcx: &mut VisualTestContext) {
    let (toast, ground) = (bounds(vcx, "toast-0"), bounds(vcx, "pane-ground-0"));
    let both = toast.intersect(&ground);
    assert!(
        both.size.width > px(1.0) && both.size.height > px(1.0),
        "they overlap: {toast:?} {ground:?}"
    );
    let (toast, ground) = (painted_at(vcx, "toast-0"), painted_at(vcx, "pane-ground-0"));
    assert!(toast > ground, "the ground covers the toast");
}

#[gpui::test]
fn a_toast_above_the_composer_stays_over_the_ground_of_the_last_close(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    split(vcx);
    close_with_a_toast(vcx);
    assert_eq!(panes(&view, vcx), 1);
    assert_toast_over_ground(vcx);
    settle(vcx);
    assert!(vcx.debug_bounds("toast-0").is_some(), "it stays");
    assert!(ground(vcx).is_none());
}

#[gpui::test]
fn a_toast_without_a_composer_stays_over_the_ground_of_the_last_close(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    split(vcx);
    split(vcx);
    vcx.dispatch_action(pane::FocusLeft);
    vcx.dispatch_action(pane::FocusLeft);
    close(vcx);
    settle(vcx);
    // Two empty panes are left; the right one goes.
    vcx.dispatch_action(pane::FocusRight);
    vcx.run_until_parked();
    assert_eq!((panes(&view, vcx), focused_pane(&view, vcx)), (2, Some(1)));
    close_with_a_toast(vcx);
    assert_eq!(panes(&view, vcx), 1);
    assert_toast_over_ground(vcx);
}

#[gpui::test]
fn a_toast_above_the_composer_stays_over_the_ground_with_two_panes_left(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    split(vcx);
    vcx.dispatch_action(pane::FocusLeft);
    vcx.run_until_parked();
    // Next to #general, which takes the place and the focus back.
    split(vcx);
    close_with_a_toast(vcx);
    assert_eq!((panes(&view, vcx), focused_pane(&view, vcx)), (2, Some(0)));
    assert_toast_over_ground(vcx);
}

#[gpui::test]
fn a_toast_without_a_composer_stays_over_the_ground_with_two_panes_left(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    split(vcx);
    split(vcx);
    close_with_a_toast(vcx);
    assert_eq!((panes(&view, vcx), focused_pane(&view, vcx)), (2, Some(1)));
    assert_toast_over_ground(vcx);
}

#[gpui::test]
fn a_dialog_still_covers_the_toast_while_a_pane_closes(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    split(vcx);
    close_with_a_toast(vcx);
    view.update_in(vcx, |v, window, cx| v.open_quick_switcher(window, cx));
    vcx.run_until_parked();
    assert!(ground(vcx).is_some(), "still on its way");
    let dialog = painted_at(vcx, "quick-switcher");
    assert!(dialog > painted_at(vcx, "toast-0"), "the dialog is on top");
}

fn zoom(vcx: &mut VisualTestContext) {
    vcx.dispatch_action(pane::ToggleZoom);
    vcx.run_until_parked();
}

#[gpui::test]
fn a_zoom_part_way_ends_the_slide(cx: &mut TestAppContext) {
    let (_view, vcx) = window(cx);
    split(vcx);
    tick(vcx, EARLY);
    assert!(ground(vcx).is_some(), "part way");
    zoom(vcx);
    assert!(ground(vcx).is_none(), "nothing over the zoomed pane");
    assert_no_frames(vcx);
    // And back before the slide would have been over.
    zoom(vcx);
    assert!(ground(vcx).is_none(), "in place");
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_swap_part_way_ends_the_slide(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    split(vcx);
    // Only the pane with a conversation has a header to drag. Its focus
    // border has faded in before the slide is over.
    vcx.dispatch_action(pane::FocusLeft);
    vcx.run_until_parked();
    tick(vcx, DURATION_FAST);
    assert!(ground(vcx).is_some(), "part way");
    let (left, right) = (bounds(vcx, "pane-0"), bounds(vcx, "pane-1"));
    let from = point(left.center().x, left.top() + px(22.0));
    vcx.simulate_mouse_move(from, None, Modifiers::none());
    vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    for to in [left.center(), right.center()] {
        vcx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        vcx.run_until_parked();
    }
    vcx.simulate_mouse_up(right.center(), MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(focused_pane(&view, vcx), Some(1), "swapped");
    assert!(ground(vcx).is_none(), "in place");
    assert_no_frames(vcx);
}

#[gpui::test]
fn closing_a_zoomed_pane_brings_the_other_back_at_once(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    split(vcx);
    settle(vcx);
    zoom(vcx);
    close(vcx);
    assert_eq!(panes(&view, vcx), 1);
    assert!(ground(vcx).is_none(), "no slide from the whole area");
    assert_no_frames(vcx);
}

#[gpui::test]
fn closing_a_zoomed_pane_of_three_brings_two_back_at_once(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    split(vcx);
    split(vcx);
    settle(vcx);
    zoom(vcx);
    close(vcx);
    assert_eq!(panes(&view, vcx), 2);
    let (left, right) = (bounds(vcx, "pane-0"), bounds(vcx, "pane-1"));
    assert!(left.right() <= right.left(), "{left:?} {right:?}");
    assert!(ground(vcx).is_none(), "no slide from the whole area");
    assert_no_frames(vcx);
}
