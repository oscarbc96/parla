//! The typing dots: a view of their own that animates while drawn, repaints
//! nothing around it, stops when gone and holds still under reduced motion.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use components::TypingDots;
use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, VisualTestContext, Window, div,
};

use crate::common::assert_no_frames;

struct Host {
    dots: Option<Entity<TypingDots>>,
    renders: Rc<Cell<usize>>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        div().size_full().children(self.dots.clone())
    }
}

fn host(
    cx: &mut TestAppContext,
) -> (
    Entity<Host>,
    Entity<TypingDots>,
    Rc<Cell<usize>>,
    &mut VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let renders = Rc::new(Cell::new(0));
    let r = renders.clone();
    let (host, vcx) = cx.add_window_view(move |_, cx| Host {
        dots: Some(cx.new(|_| TypingDots::new())),
        renders: r,
    });
    vcx.run_until_parked();
    let dots = host.read_with(vcx, |h, _| h.dots.clone().unwrap());
    (host, dots, renders, vcx)
}

fn count(d: &Entity<TypingDots>, vcx: &mut VisualTestContext) -> usize {
    d.read_with(vcx, |d, _| d.renders())
}

#[gpui::test]
fn the_dots_animate_without_repainting_the_host(cx: &mut TestAppContext) {
    let (_h, dots, host_renders, vcx) = host(cx);
    assert!(vcx.debug_bounds("typing-dots").is_some());
    let (d0, h0) = (count(&dots, vcx), host_renders.get());
    vcx.executor().advance_clock(Duration::from_millis(600));
    vcx.run_until_parked();
    assert!(count(&dots, vcx) > d0, "the dots get frames");
    assert_eq!(host_renders.get(), h0, "the host is not repainted");
}

#[gpui::test]
fn no_frames_once_the_dots_are_removed(cx: &mut TestAppContext) {
    let (h, dots, host_renders, vcx) = host(cx);
    h.update(vcx, |h, cx| {
        h.dots = None;
        cx.notify();
    });
    vcx.run_until_parked();
    let (d, r) = (count(&dots, vcx), host_renders.get());
    vcx.executor().advance_clock(Duration::from_secs(5));
    vcx.run_until_parked();
    assert_eq!(count(&dots, vcx), d);
    assert_eq!(host_renders.get(), r);
    assert!(vcx.debug_bounds("typing-dots").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn reduced_motion_draws_still_dots(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (_h, dots, _r, vcx) = host(cx);
    vcx.update(|_, cx| crate::common::apply_theme(cx, r#""motion.duration.typing-pulse": 3000"#));
    assert!(vcx.debug_bounds("typing-dots").is_some());
    let d = count(&dots, vcx);
    vcx.executor().advance_clock(Duration::from_secs(2));
    vcx.run_until_parked();
    assert_eq!(count(&dots, vcx), d, "no frames");
    assert_no_frames(vcx);
}

#[gpui::test]
fn frozen_motion_draws_still_dots(cx: &mut TestAppContext) {
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
    let (_h, dots, _r, vcx) = host(cx);
    assert!(vcx.debug_bounds("typing-dots").is_some());
    let d = count(&dots, vcx);
    vcx.executor().advance_clock(Duration::from_secs(2));
    vcx.run_until_parked();
    assert_eq!(count(&dots, vcx), d, "no frames");
    assert_no_frames(vcx);
}
