//! Popups fade and slide from their anchor (PAR-188): the helper over
//! `Presence`, the popover, the value toggle and glide, the emoji category
//! highlight and tooltips. Under reduced motion or a frozen harness every one
//! is at its end on the first frame and asks for no frames.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use components::motion::{self, PopupSample, Slide};
use components::popover::Popover;
use components::{EmojiPicker, PickerCategory};
use gpui::{
    Bounds, Context, Entity, InteractiveElement as _, IntoElement, Modifiers, ParentElement as _,
    Pixels, Render, StatefulInteractiveElement as _, Styled as _, TestAppContext,
    VisualTestContext, Window, div, px,
};
use themes::metrics::{DURATION_FAST, SPACE_2};

use crate::common::{
    advance, assert_no_frames, frames_requested, painted_box, settle, top_of as top,
};

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

fn click(vcx: &mut VisualTestContext, sel: &'static str) {
    let b = vcx
        .debug_bounds(sel)
        .unwrap_or_else(|| panic!("{sel} is drawn"));
    vcx.simulate_click(b.center(), Modifiers::none());
    draw(vcx);
}

fn hold_still(cx: &mut TestAppContext, frozen: bool) {
    cx.update(|cx| {
        if frozen {
            components::set_motion(cx, components::Motion::Frozen);
        } else {
            cx.set_reduce_motion(true);
        }
    });
}

struct Host {
    open: bool,
    value: Option<Rc<()>>,
    sample: Option<PopupSample>,
    lingering: bool,
    toggle: f32,
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sample = motion::popup("popup", self.open, Slide::Below, window, cx);
        self.lingering =
            motion::linger("linger", self.value.as_ref(), Slide::Above, window, cx).is_some();
        self.toggle = motion::toggle("toggle", self.open, window, cx);
        div().size_full()
    }
}

fn host(cx: &mut TestAppContext) -> (Entity<Host>, &mut VisualTestContext) {
    init(cx);
    let (view, vcx) = cx.add_window_view(|_, _| Host {
        open: false,
        value: None,
        sample: None,
        lingering: false,
        toggle: 0.0,
    });
    draw(vcx);
    (view, vcx)
}

fn set_open(view: &Entity<Host>, open: bool, vcx: &mut VisualTestContext) {
    view.update(vcx, |v, cx| {
        v.open = open;
        cx.notify();
    });
    draw(vcx);
}

#[gpui::test]
fn a_popup_fades_and_slides_in_then_only_fades_out(cx: &mut TestAppContext) {
    let (view, vcx) = host(cx);
    assert_eq!(view.read_with(vcx, |v, _| v.sample), None);
    set_open(&view, true, vcx);
    let s = view.read_with(vcx, |v, _| v.sample).expect("shown");
    // The curve at 0 is not quite zero.
    assert!(s.opacity < 0.001, "{}", s.opacity);
    assert_eq!((s.offset.y, s.leaving), (-SPACE_2, false));
    assert!((s.scale - 0.96).abs() < 0.001, "{}", s.scale);
    assert_eq!(s.flat(), PopupSample { scale: 1.0, ..s });
    assert!(frames_requested(vcx) > 0);
    settle(vcx);
    let s = view.read_with(vcx, |v, _| v.sample).expect("shown");
    assert_eq!((s.opacity, s.offset.y, s.scale), (1.0, px(0.0), 1.0));
    assert_eq!(view.read_with(vcx, |v, _| v.toggle), 1.0);
    assert_no_frames(vcx);
    set_open(&view, false, vcx);
    advance(vcx, DURATION_FAST / 2);
    let s = view.read_with(vcx, |v, _| v.sample).expect("leaving");
    assert!(s.leaving && s.opacity > 0.0 && s.opacity < 1.0);
    assert_eq!(s.offset.y, px(0.0), "a close only fades");
    settle(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.sample), None);
    assert_eq!(view.read_with(vcx, |v, _| v.toggle), 0.0);
    assert_no_frames(vcx);
}

/// Flipping `open` mid-way goes on from the opacity and offset on screen.
#[gpui::test]
fn a_popup_interrupted_at_either_flip_does_not_jump(cx: &mut TestAppContext) {
    let (view, vcx) = host(cx);
    let sample = |vcx: &mut VisualTestContext| view.read_with(vcx, |v, _| v.sample).expect("shown");
    let same = |a: PopupSample, b: PopupSample| {
        assert!((a.opacity - b.opacity).abs() < 0.01, "{a:?} {b:?}");
        assert!((a.offset.y - b.offset.y).abs() < px(0.05), "{a:?} {b:?}");
        assert!((a.scale - b.scale).abs() < 0.001, "{a:?} {b:?}");
    };
    set_open(&view, true, vcx);
    advance(vcx, DURATION_FAST / 4);
    let opening = sample(vcx);
    assert!(
        opening.opacity < 1.0 && opening.offset.y < px(0.0),
        "{opening:?}"
    );
    set_open(&view, false, vcx);
    same(opening, sample(vcx));
    advance(vcx, DURATION_FAST / 8);
    let closing = sample(vcx);
    assert!(closing.opacity < opening.opacity, "{closing:?}");
    assert_eq!(closing.offset, opening.offset, "a close only fades");
    assert_eq!(closing.scale, opening.scale, "a close only fades");
    set_open(&view, true, vcx);
    same(closing, sample(vcx));
    settle(vcx);
    let end = sample(vcx);
    assert_eq!((end.opacity, end.offset.y, end.scale), (1.0, px(0.0), 1.0));
    assert_no_frames(vcx);
}

#[gpui::test]
fn linger_keeps_the_value_while_leaving_and_then_drops_it(cx: &mut TestAppContext) {
    let (view, vcx) = host(cx);
    let value = Rc::new(());
    let weak = Rc::downgrade(&value);
    view.update(vcx, |v, cx| {
        v.value = Some(value);
        cx.notify();
    });
    draw(vcx);
    settle(vcx);
    view.update(vcx, |v, cx| {
        v.value = None;
        cx.notify();
    });
    draw(vcx);
    assert!(view.read_with(vcx, |v, _| v.lingering));
    assert!(weak.upgrade().is_some(), "kept while leaving");
    settle(vcx);
    draw(vcx);
    assert!(!view.read_with(vcx, |v, _| v.lingering));
    assert!(weak.upgrade().is_none(), "nothing leaks");
    assert_no_frames(vcx);
}

fn helpers_finish_at_once(cx: &mut TestAppContext, frozen: bool) {
    let (view, vcx) = host(cx);
    vcx.update(|_, cx| {
        if frozen {
            components::set_motion(cx, components::Motion::Frozen);
        } else {
            cx.set_reduce_motion(true);
        }
    });
    set_open(&view, true, vcx);
    let s = view.read_with(vcx, |v, _| v.sample).expect("shown");
    assert_eq!((s.opacity, s.offset.y, s.scale), (1.0, px(0.0), 1.0));
    assert_eq!(view.read_with(vcx, |v, _| v.toggle), 1.0);
    assert_no_frames(vcx);
    set_open(&view, false, vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.sample), None);
    assert_eq!(view.read_with(vcx, |v, _| v.toggle), 0.0);
    assert_no_frames(vcx);
}

#[gpui::test]
fn helpers_finish_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    helpers_finish_at_once(cx, false);
}

#[gpui::test]
fn helpers_finish_at_once_when_frozen(cx: &mut TestAppContext) {
    helpers_finish_at_once(cx, true);
}

struct PopoverPage {
    picks: Rc<Cell<usize>>,
    /// Pressing the content closes the popover, as a menu's row does.
    closes: bool,
}

impl Render for PopoverPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let picks = self.picks.clone();
        let closes = self.closes;
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                Popover::new("motion-popover")
                    .trigger(
                        div()
                            .debug_selector(|| "trigger".into())
                            .w(px(120.))
                            .h(px(32.)),
                    )
                    .content(move |_, _, cx| {
                        let picks = picks.clone();
                        div()
                            .id("row")
                            .debug_selector(|| "content".into())
                            .bg(gpui::red())
                            .w(px(160.))
                            .h(px(80.))
                            .on_click(cx.listener(move |state, _, window, cx| {
                                picks.set(picks.get() + 1);
                                if closes {
                                    state.dismiss(window, cx);
                                }
                            }))
                    }),
            )
            .child(
                div()
                    .debug_selector(|| "sibling".into())
                    .w(px(40.))
                    .h(px(20.)),
            )
    }
}

fn popover_page(cx: &mut TestAppContext) -> (Rc<Cell<usize>>, &mut VisualTestContext) {
    popover_page_with(cx, false)
}

fn popover_page_with(
    cx: &mut TestAppContext,
    closes: bool,
) -> (Rc<Cell<usize>>, &mut VisualTestContext) {
    init(cx);
    let picks = Rc::new(Cell::new(0));
    let p = picks.clone();
    let (_, vcx) = cx.add_window_view(move |_, _| PopoverPage { picks: p, closes });
    draw(vcx);
    (picks, vcx)
}

#[gpui::test]
fn a_popover_slides_in_from_the_trigger_and_fades_out(cx: &mut TestAppContext) {
    let (picks, vcx) = popover_page(cx);
    let sibling = vcx.debug_bounds("sibling").expect("sibling");
    click(vcx, "trigger");
    let first = top(vcx, "content");
    assert_eq!(vcx.debug_bounds("sibling"), Some(sibling), "nothing moves");
    settle(vcx);
    let end = top(vcx, "content");
    assert_eq!(end - first, SPACE_2, "it starts 4 px nearer the trigger");
    assert_no_frames(vcx);

    click(vcx, "trigger");
    assert!(vcx.debug_bounds("content").is_some(), "drawn while leaving");
    click(vcx, "content");
    assert_eq!(picks.get(), 0, "a leaving popover takes no click");
    settle(vcx);
    assert!(vcx.debug_bounds("content").is_none());
    assert_eq!(vcx.debug_bounds("sibling"), Some(sibling));
    assert_no_frames(vcx);
}

#[gpui::test]
fn the_trigger_reopens_a_closing_popover(cx: &mut TestAppContext) {
    let (picks, vcx) = popover_page(cx);
    click(vcx, "trigger");
    settle(vcx);
    click(vcx, "trigger");
    advance(vcx, DURATION_FAST / 2);
    click(vcx, "trigger");
    settle(vcx);
    click(vcx, "content");
    assert_eq!(picks.get(), 1);
    assert_no_frames(vcx);
}

/// Where the popover's content is painted, whatever size it is laid out at.
fn painted(vcx: &mut VisualTestContext) -> Bounds<Pixels> {
    painted_box(vcx, "content", Some(gpui::red()))
}

fn near(a: Pixels, b: Pixels) -> bool {
    (a - b).abs() < px(0.3)
}

/// It grows from 0.96 of its size at the trigger's side. The layout, and so
/// where a click lands, is the final one from the first frame.
#[gpui::test]
fn a_popover_grows_from_its_trigger_and_closes_at_full_size(cx: &mut TestAppContext) {
    let (_, vcx) = popover_page(cx);
    click(vcx, "trigger");
    advance(vcx, DURATION_FAST / 8);
    let laid_out = vcx.debug_bounds("content").expect("content");
    let opening = painted(vcx);
    settle(vcx);
    let end = vcx.debug_bounds("content").expect("content");
    assert_eq!(laid_out.size, end.size, "the layout does not scale");
    let away = (end.origin.y - laid_out.origin.y) / SPACE_2;
    assert!(away > 0.1, "still on its way: {away}");
    let want = end.size.width * (1.0 - 0.04 * away);
    assert!(
        near(opening.size.width, want),
        "painted {opening:?}, want a width of {want:?}"
    );
    assert!(near(opening.center().x, end.center().x), "{opening:?}");
    assert!(
        opening.origin.y - laid_out.origin.y < px(0.3),
        "the trigger's side stays: {opening:?} {laid_out:?}"
    );
    assert_eq!(painted(vcx), end);
    assert_no_frames(vcx);

    click(vcx, "trigger");
    advance(vcx, DURATION_FAST / 2);
    assert_eq!(painted(vcx), end, "a close only fades");
}

/// Closed while it still grows, then opened again: no size it was not at.
#[gpui::test]
fn a_closing_popover_reopened_midway_grows_on_from_its_size(cx: &mut TestAppContext) {
    let (_, vcx) = popover_page(cx);
    click(vcx, "trigger");
    advance(vcx, DURATION_FAST / 8);
    let opening = painted(vcx).size.width;
    let full = vcx.debug_bounds("content").expect("content").size.width;
    assert!(opening < full - px(1.0), "still growing: {opening:?}");
    click(vcx, "trigger");
    assert!(near(painted(vcx).size.width, opening), "no jump on close");
    advance(vcx, DURATION_FAST / 4);
    let leaving = painted(vcx).size.width;
    assert!(near(leaving, opening), "a close only fades: {leaving:?}");
    click(vcx, "trigger");
    let reopened = painted(vcx).size.width;
    assert!(near(reopened, opening), "no jump on reopen: {reopened:?}");
    advance(vcx, DURATION_FAST / 8);
    let growing = painted(vcx).size.width;
    assert!(growing > reopened && growing < full, "{growing:?}");
    settle(vcx);
    assert_eq!(painted(vcx).size.width, full);
    assert_no_frames(vcx);
}

/// Opens the popover and stops while it is still growing.
fn partly_grown(vcx: &mut VisualTestContext) {
    click(vcx, "trigger");
    advance(vcx, DURATION_FAST / 8);
    let full = vcx.debug_bounds("content").expect("content").size.width;
    assert!(painted(vcx).size.width < full - px(1.0), "still growing");
}

fn assert_closes(vcx: &mut VisualTestContext) {
    settle(vcx);
    assert!(vcx.debug_bounds("content").is_none(), "closed");
    assert_no_frames(vcx);
}

#[gpui::test]
fn escape_closes_a_partly_grown_popover(cx: &mut TestAppContext) {
    let (_, vcx) = popover_page(cx);
    partly_grown(vcx);
    vcx.simulate_keystrokes("escape");
    draw(vcx);
    assert_closes(vcx);
}

#[gpui::test]
fn a_press_outside_closes_a_partly_grown_popover(cx: &mut TestAppContext) {
    let (_, vcx) = popover_page(cx);
    partly_grown(vcx);
    click(vcx, "sibling");
    assert_closes(vcx);
}

#[gpui::test]
fn pressing_an_item_closes_a_partly_grown_popover(cx: &mut TestAppContext) {
    let (picks, vcx) = popover_page_with(cx, true);
    partly_grown(vcx);
    click(vcx, "content");
    assert_eq!(picks.get(), 1);
    assert_closes(vcx);
}

fn popover_at_once(cx: &mut TestAppContext, frozen: bool) {
    hold_still(cx, frozen);
    let (_, vcx) = popover_page(cx);
    click(vcx, "trigger");
    let first = top(vcx, "content");
    let full = vcx.debug_bounds("content");
    assert_eq!(Some(painted(vcx)), full, "nothing scales");
    settle(vcx);
    assert_eq!(top(vcx, "content"), first);
    assert_no_frames(vcx);
    click(vcx, "trigger");
    assert!(vcx.debug_bounds("content").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_popover_is_at_its_end_under_reduce_motion(cx: &mut TestAppContext) {
    popover_at_once(cx, false);
}

#[gpui::test]
fn a_popover_is_at_its_end_when_frozen(cx: &mut TestAppContext) {
    popover_at_once(cx, true);
}

fn emoji_picker(cx: &mut TestAppContext) -> (Entity<EmojiPicker>, &mut VisualTestContext) {
    init(cx);
    let (view, vcx) = cx.add_window_view(|_, cx| EmojiPicker::new(vec![], false, cx));
    draw(vcx);
    (view, vcx)
}

fn pick_category(view: &Entity<EmojiPicker>, vcx: &mut VisualTestContext) {
    view.update(vcx, |v, cx| v.select_category(PickerCategory::Flags, cx));
    draw(vcx);
}

#[gpui::test]
fn the_category_highlight_slides_to_the_new_tab(cx: &mut TestAppContext) {
    let (view, vcx) = emoji_picker(cx);
    assert!(vcx.debug_bounds("picker-tab-highlight").is_none());
    let from = vcx.debug_bounds("picker-category-0").expect("tab").origin.x;
    pick_category(&view, vcx);
    let to = vcx.debug_bounds("picker-category-5").expect("tab").origin.x;
    advance(vcx, DURATION_FAST / 2);
    let at = vcx
        .debug_bounds("picker-tab-highlight")
        .expect("moving")
        .origin
        .x;
    assert!(at > from && at < to, "{from:?} {at:?} {to:?}");
    settle(vcx);
    assert!(vcx.debug_bounds("picker-tab-highlight").is_none());
    assert_no_frames(vcx);
}

fn category_at_once(cx: &mut TestAppContext, frozen: bool) {
    hold_still(cx, frozen);
    let (view, vcx) = emoji_picker(cx);
    pick_category(&view, vcx);
    assert!(vcx.debug_bounds("picker-tab-highlight").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn the_category_highlight_jumps_under_reduce_motion(cx: &mut TestAppContext) {
    category_at_once(cx, false);
}

#[gpui::test]
fn the_category_highlight_jumps_when_frozen(cx: &mut TestAppContext) {
    category_at_once(cx, true);
}

struct Tipped;

impl Render for Tipped {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            div()
                .id("tipped")
                .debug_selector(|| "tipped".into())
                .w(px(40.))
                .h(px(20.))
                .tooltip(components::tooltip_view("Hint".into())),
        )
    }
}

fn hover_tooltip(cx: &mut TestAppContext) -> &mut VisualTestContext {
    init(cx);
    let (_, vcx) = cx.add_window_view(|_, _| Tipped);
    draw(vcx);
    let b = vcx.debug_bounds("tipped").expect("target");
    vcx.simulate_mouse_move(b.center(), None, Modifiers::none());
    advance(vcx, Duration::from_millis(600));
    vcx
}

#[gpui::test]
fn a_tooltip_fades_in_and_stops(cx: &mut TestAppContext) {
    let vcx = hover_tooltip(cx);
    assert!(vcx.debug_bounds("tooltip-Hint").is_some());
    assert!(frames_requested(vcx) > 0, "fading in");
    settle(vcx);
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_tooltip_appears_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    hold_still(cx, false);
    let vcx = hover_tooltip(cx);
    assert!(vcx.debug_bounds("tooltip-Hint").is_some());
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_tooltip_appears_at_once_when_frozen(cx: &mut TestAppContext) {
    hold_still(cx, true);
    let vcx = hover_tooltip(cx);
    assert!(vcx.debug_bounds("tooltip-Hint").is_some());
    assert_no_frames(vcx);
}
