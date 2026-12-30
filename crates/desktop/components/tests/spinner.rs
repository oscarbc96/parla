//! The shared loading spinner: shown only after a short delay, animated only
//! while drawn, a static glyph under reduced motion, one fixed label.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use components::Spinner;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext,
    VisualTestContext, Window, div,
};
use themes::metrics;

use crate::common::assert_no_frames;

struct Host {
    show: bool,
    renders: Rc<Cell<usize>>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        div().size_full().when(self.show, |d| {
            d.child(Spinner::new("spin", "Loading", metrics::ICON_SIZE_MD))
        })
    }
}

fn host(
    cx: &mut TestAppContext,
    show: bool,
) -> (gpui::Entity<Host>, Rc<Cell<usize>>, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let renders = Rc::new(Cell::new(0));
    let r = renders.clone();
    let (view, vcx) = cx.add_window_view(move |_, _| Host { show, renders: r });
    vcx.run_until_parked();
    (view, renders, vcx)
}

fn past_delay(vcx: &mut VisualTestContext) {
    vcx.executor()
        .advance_clock(metrics::DURATION_SPINNER_DELAY + Duration::from_millis(1));
    vcx.run_until_parked();
}

#[gpui::test]
fn nothing_is_drawn_before_the_delay_and_the_glyph_after(cx: &mut TestAppContext) {
    let (_h, _r, vcx) = host(cx, true);
    assert!(vcx.debug_bounds("spinner-glyph").is_none());
    vcx.executor()
        .advance_clock(metrics::DURATION_SPINNER_DELAY - Duration::from_millis(10));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("spinner-glyph").is_none());
    past_delay(vcx);
    let glyph = vcx.debug_bounds("spinner-glyph").expect("drawn");
    assert_eq!(glyph.size.width, metrics::ICON_SIZE_MD);
    assert_eq!(glyph.size.height, metrics::ICON_SIZE_MD);
}

#[gpui::test]
fn the_placeholder_keeps_the_size_so_the_layout_does_not_jump(cx: &mut TestAppContext) {
    let (_h, _r, vcx) = host(cx, true);
    let before = vcx.debug_bounds("spinner").expect("placeholder");
    past_delay(vcx);
    let after = vcx.debug_bounds("spinner").expect("spinner");
    assert_eq!(before.size, after.size);
    assert_eq!(after.size.width, metrics::ICON_SIZE_MD);
}

#[gpui::test]
fn a_spinner_gone_before_the_delay_is_never_drawn(cx: &mut TestAppContext) {
    let (h, _r, vcx) = host(cx, true);
    h.update(vcx, |h, cx| {
        h.show = false;
        cx.notify();
    });
    vcx.run_until_parked();
    past_delay(vcx);
    assert!(vcx.debug_bounds("spinner").is_none());
    assert!(vcx.debug_bounds("spinner-glyph").is_none());
}

#[gpui::test]
fn the_spinner_animates_while_drawn_and_stops_when_gone(cx: &mut TestAppContext) {
    let (h, renders, vcx) = host(cx, true);
    past_delay(vcx);
    let drawn = renders.get();
    vcx.executor().advance_clock(Duration::from_millis(500));
    vcx.run_until_parked();
    assert!(renders.get() > drawn, "frames while spinning");
    h.update(vcx, |h, cx| {
        h.show = false;
        cx.notify();
    });
    vcx.run_until_parked();
    let gone = renders.get();
    vcx.executor().advance_clock(Duration::from_secs(5));
    vcx.run_until_parked();
    assert_eq!(renders.get(), gone, "no frames once the spinner is gone");
    assert_no_frames(vcx);
}

#[gpui::test]
fn reduced_motion_draws_a_static_glyph(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (_h, renders, vcx) = host(cx, true);
    vcx.update(|_, cx| crate::common::apply_theme(cx, r#""motion.duration.spinner-turn": 3000"#));
    past_delay(vcx);
    assert!(vcx.debug_bounds("spinner-glyph").is_some());
    let drawn = renders.get();
    vcx.executor().advance_clock(Duration::from_secs(2));
    vcx.run_until_parked();
    assert_eq!(renders.get(), drawn, "no animation frames");
    assert_no_frames(vcx);
}

#[gpui::test]
fn frozen_motion_draws_a_static_glyph(cx: &mut TestAppContext) {
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
    let (_h, renders, vcx) = host(cx, true);
    past_delay(vcx);
    assert!(vcx.debug_bounds("spinner-glyph").is_some());
    let drawn = renders.get();
    vcx.executor().advance_clock(Duration::from_secs(2));
    vcx.run_until_parked();
    assert_eq!(renders.get(), drawn, "no animation frames");
    assert_no_frames(vcx);
}

#[test]
fn it_is_a_progress_indicator_with_one_fixed_label() {
    let spinner = Spinner::new("spin", "Loading", metrics::ICON_SIZE_SM);
    assert_eq!(Spinner::ROLE, gpui::Role::ProgressIndicator);
    assert_eq!(spinner.label().as_ref(), "Loading");
}

#[test]
fn a_decorative_spinner_is_not_announced_on_its_own() {
    // Inside a control that already says it is busy (a Status row, a busy
    // button) the spinner adds no second "Loading" for a screen reader.
    let spinner = Spinner::new("spin", "Loading", metrics::ICON_SIZE_SM);
    assert!(spinner.is_announced());
    assert!(!spinner.decorative().is_announced());
}
