//! The success mark: a check that pops beside a control for
//! `DURATION_FEEDBACK` after an action, on the copy confirmation's one timer.

use std::time::Duration;

use components::copy_feedback;
use gpui::{
    Context, IntoElement, Render, TestAppContext, VisualTestContext, Window, div, prelude::*,
};
use themes::ActiveTheme as _;
use themes::metrics::{DURATION_BASE, DURATION_FEEDBACK, ICON_SIZE_LG};

use crate::common::{assert_no_frames, frames_requested};

struct Host;

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div().size_full().child(copy_feedback::glyph(
            "saved",
            components::icon::IconName::Bookmark,
            ICON_SIZE_LG,
            theme.colors().text_muted,
            theme.status().success,
            cx,
        ))
    }
}

fn open(cx: &mut TestAppContext) -> &mut VisualTestContext {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_view, vcx) = cx.add_window_view(|_, _| Host);
    vcx.run_until_parked();
    vcx
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

fn advance(vcx: &mut VisualTestContext, by: Duration) {
    vcx.executor().advance_clock(by);
    draw(vcx);
}

fn check(vcx: &mut VisualTestContext) -> Option<gpui::Pixels> {
    vcx.debug_bounds("copy-feedback-check")
        .map(|b| b.size.width)
}

fn succeed(vcx: &mut VisualTestContext) {
    vcx.update(|_, cx| copy_feedback::succeed("saved", cx));
    draw(vcx);
}

#[gpui::test]
fn the_check_pops_holds_and_goes_back(cx: &mut TestAppContext) {
    let vcx = open(cx);
    assert!(check(vcx).is_none());
    succeed(vcx);
    // The pop is a scale, so the check is laid out at its full size.
    assert_eq!(check(vcx), Some(ICON_SIZE_LG), "drawn at once");
    assert!(frames_requested(vcx) > 0, "popping");
    advance(vcx, DURATION_BASE + Duration::from_millis(1));
    assert_eq!(check(vcx), Some(ICON_SIZE_LG));
    assert_no_frames(vcx);
    assert!(vcx.read_from_clipboard().is_none(), "nothing is copied");
    advance(vcx, DURATION_FEEDBACK);
    assert!(check(vcx).is_none(), "the control went back");
    assert!(!vcx.update(|_, cx| copy_feedback::pending(cx)), "no timer");
    assert_no_frames(vcx);
}

fn the_check_shows_without_the_pop(cx: &mut TestAppContext) {
    let vcx = open(cx);
    succeed(vcx);
    assert_eq!(check(vcx), Some(ICON_SIZE_LG));
    assert_no_frames(vcx);
}

#[gpui::test]
fn no_pop_under_reduce_motion(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    the_check_shows_without_the_pop(cx);
}

#[gpui::test]
fn no_pop_when_frozen(cx: &mut TestAppContext) {
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
    the_check_shows_without_the_pop(cx);
}
