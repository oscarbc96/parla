//! `components::motion`: the one reduced-motion check, the presets, the
//! presence wrapper and the page slide that uses them. Each animated thing
//! ends, draws no more frames, and holds still under reduced motion.

use std::time::Duration;

use components::motion::{enter, exit, pop, presence, still};
use components::nav_stack::{self, NavStack};
use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled as _, TestAppContext, VisualTestContext, Window, div,
};
use gpui_base::{NavMotion, NavStackState, PresencePhase};
use themes::metrics::{self, DURATION_BASE, DURATION_FAST};

use crate::common::{assert_no_frames, frames_requested};

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
}

#[gpui::test]
fn still_under_frozen_or_reduce_motion_only(cx: &mut TestAppContext) {
    init(cx);
    assert!(!cx.update(|cx| still(cx)));
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
    assert!(cx.update(|cx| still(cx)));
    cx.update(|cx| components::set_motion(cx, components::Motion::Live));
    assert!(!cx.update(|cx| still(cx)));
    cx.update(|cx| cx.set_reduce_motion(true));
    assert!(cx.update(|cx| still(cx)));
}

#[test]
fn the_presets_use_the_motion_tokens() {
    for (anim, duration, curve) in [
        (enter(), DURATION_BASE, metrics::EASING_STANDARD),
        (exit(), DURATION_FAST, metrics::EASING_EXIT),
        (pop(), DURATION_BASE, metrics::EASING_POP),
    ] {
        assert_eq!(anim.duration, duration);
        assert!(anim.oneshot);
        for t in [0.25, 0.5, 0.75] {
            assert_eq!((anim.easing)(t), metrics::cubic_bezier(curve, t));
        }
    }
}

struct PresenceHost {
    open: bool,
    phase: Option<PresencePhase>,
    progress: f32,
}

impl Render for PresenceHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sample = presence("panel", self.open, cx).sample(window, cx);
        self.phase = Some(sample.phase);
        self.progress = sample.progress;
        let root = div().size_full();
        if sample.should_render() {
            root.child(
                div()
                    .debug_selector(|| "panel".into())
                    .size(metrics::SPACE_4),
            )
        } else {
            root
        }
    }
}

fn presence_host(cx: &mut TestAppContext) -> (Entity<PresenceHost>, &mut VisualTestContext) {
    init(cx);
    let (view, vcx) = cx.add_window_view(|_, _| PresenceHost {
        open: false,
        phase: None,
        progress: 0.0,
    });
    vcx.run_until_parked();
    (view, vcx)
}

fn set_open(view: &Entity<PresenceHost>, open: bool, vcx: &mut VisualTestContext) {
    view.update(vcx, |v, cx| {
        v.open = open;
        cx.notify();
    });
    vcx.run_until_parked();
}

fn advance(vcx: &mut VisualTestContext, by: Duration) {
    vcx.executor().advance_clock(by);
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

fn phase(view: &Entity<PresenceHost>, vcx: &mut VisualTestContext) -> (PresencePhase, f32) {
    view.read_with(vcx, |v, _| (v.phase.expect("rendered"), v.progress))
}

#[gpui::test]
fn presence_enters_and_exits_over_the_tokens_then_stops(cx: &mut TestAppContext) {
    let (view, vcx) = presence_host(cx);
    set_open(&view, true, vcx);
    assert_eq!(phase(&view, vcx).0, PresencePhase::Entering);
    assert!(frames_requested(vcx) > 0, "the helper sees a running one");
    advance(vcx, DURATION_BASE + Duration::from_millis(1));
    assert_eq!(phase(&view, vcx), (PresencePhase::Present, 1.0));
    assert_no_frames(vcx);
    set_open(&view, false, vcx);
    assert_eq!(phase(&view, vcx).0, PresencePhase::Exiting);
    assert!(vcx.debug_bounds("panel").is_some(), "drawn while leaving");
    advance(vcx, DURATION_FAST + Duration::from_millis(1));
    assert_eq!(phase(&view, vcx), (PresencePhase::Absent, 0.0));
    assert!(vcx.debug_bounds("panel").is_none());
    assert_no_frames(vcx);
}

fn presence_finishes_at_once(cx: &mut TestAppContext) {
    let (view, vcx) = presence_host(cx);
    set_open(&view, true, vcx);
    assert_eq!(phase(&view, vcx), (PresencePhase::Present, 1.0));
    assert_no_frames(vcx);
    set_open(&view, false, vcx);
    assert_eq!(phase(&view, vcx), (PresencePhase::Absent, 0.0));
    assert!(vcx.debug_bounds("panel").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn presence_finishes_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    presence_finishes_at_once(cx);
}

#[gpui::test]
fn presence_finishes_at_once_when_frozen(cx: &mut TestAppContext) {
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
    presence_finishes_at_once(cx);
}

struct Page(&'static str);

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let name = self.0;
        div().debug_selector(move || name.into()).size_full()
    }
}

struct NavHost {
    nav: Entity<NavStackState>,
}

impl Render for NavHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(NavStack::new(&self.nav).size_full())
    }
}

fn push_second(cx: &mut TestAppContext) -> &mut VisualTestContext {
    let (host, vcx) = cx.add_window_view(|_, cx| {
        let nav = cx.new(|_| NavStackState::new());
        let first = cx.new(|_| Page("page-one"));
        nav.update(cx, |nav, cx| nav.push(first, NavMotion::Immediate, cx));
        NavHost { nav }
    });
    vcx.run_until_parked();
    let nav = host.read_with(vcx, |h, _| h.nav.clone());
    vcx.update(|_, cx| {
        let second = cx.new(|_| Page("page-two"));
        nav_stack::push(&nav, second, cx);
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx
}

#[gpui::test]
fn a_page_slide_ends_on_the_new_page_and_stops(cx: &mut TestAppContext) {
    init(cx);
    let vcx = push_second(cx);
    assert!(vcx.debug_bounds("page-one").is_some(), "sliding out");
    advance(vcx, DURATION_BASE + Duration::from_millis(1));
    advance(vcx, Duration::from_millis(1));
    assert!(vcx.debug_bounds("page-one").is_none());
    assert_eq!(
        vcx.debug_bounds("page-two").map(|b| b.origin.x),
        Some(gpui::px(0.0))
    );
    assert_no_frames(vcx);
}

fn page_switches_at_once(cx: &mut TestAppContext) {
    let vcx = push_second(cx);
    assert!(vcx.debug_bounds("page-one").is_none());
    assert_eq!(
        vcx.debug_bounds("page-two").map(|b| b.origin.x),
        Some(gpui::px(0.0))
    );
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_page_switches_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    init(cx);
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        assert_eq!(nav_stack::motion(cx), NavMotion::Immediate);
    });
    page_switches_at_once(cx);
}

#[gpui::test]
fn a_page_switches_at_once_when_frozen(cx: &mut TestAppContext) {
    init(cx);
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
    page_switches_at_once(cx);
}
