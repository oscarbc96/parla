//! The side panels and the sidebar slide: they end at full size after their
//! duration, are there on the first frame when motion holds still, reverse
//! from where they are, and draw no more frames once settled.

use std::sync::Arc;
use std::time::Duration;

use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, msg, uid};
use domain::{Capabilities, MessageId};
use gpui::{
    Entity, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext, point, px, size,
};
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use store::{MemoryStore, Store};
use themes::metrics::{DURATION_BASE, DURATION_FAST, LAYOUT_SIDEBAR};

fn mid() -> MessageId {
    msg("C1", "1700000100.000000", "").id
}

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
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
            threads: true,
            ..Default::default()
        }),
    );
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    p.add_message(msg("C1", "1700000100.000000", "hello"));
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.simulate_resize(size(px(1200.0), px(700.0)));
    vcx.run_until_parked();
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    session.update(vcx, |s, cx| s.open(cid("C1"), cx));
    vcx.run_until_parked();
    frame(vcx);
    (view, vcx)
}

fn frame(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

fn advance(vcx: &mut VisualTestContext, by: Duration) {
    vcx.executor().advance_clock(by);
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.simulate_next_frame(cx);
    });
    frame(vcx);
}

fn settle(vcx: &mut VisualTestContext) {
    advance(vcx, DURATION_BASE + Duration::from_millis(1));
    advance(vcx, Duration::from_millis(1));
}

fn assert_no_frames(vcx: &mut VisualTestContext) {
    frame(vcx);
    vcx.update(|w, cx| {
        w.simulate_next_frame(cx);
    });
    frame(vcx);
    assert_eq!(
        vcx.update(|w, cx| w.simulate_next_frame(cx)),
        0,
        "frames still requested"
    );
}

fn width(vcx: &mut VisualTestContext, selector: &'static str) -> Pixels {
    vcx.debug_bounds(selector).map_or(px(0.0), |b| b.size.width)
}

#[derive(Clone, Copy, Debug)]
enum Panel {
    Thread,
    Details,
    Profile,
}

const PANELS: [Panel; 3] = [Panel::Thread, Panel::Details, Panel::Profile];

fn open(view: &Entity<RootView>, panel: Panel, vcx: &mut VisualTestContext) {
    view.update_in(vcx, |v, w, cx| match panel {
        Panel::Thread => v.open_thread_panel(mid(), w, cx),
        Panel::Details => v.toggle_details(w, cx),
        Panel::Profile => v.open_profile_panel(w, cx),
    });
    frame(vcx);
}

fn close(view: &Entity<RootView>, panel: Panel, vcx: &mut VisualTestContext) {
    match panel {
        Panel::Details => view.update_in(vcx, |v, w, cx| v.toggle_details(w, cx)),
        _ => vcx.simulate_keystrokes("escape"),
    }
    frame(vcx);
}

/// The panel's settled width.
fn full_width(vcx: &mut VisualTestContext) -> Pixels {
    settle(vcx);
    let w = width(vcx, "side-panel");
    assert!(w > px(0.0), "panel is open");
    w
}

fn slides_in_and_out(panel: Panel, cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    open(&view, panel, vcx);
    let first = width(vcx, "side-panel");
    advance(vcx, DURATION_BASE / 2);
    let half = width(vcx, "side-panel");
    let full = full_width(vcx);
    assert!(
        first < half && half < full,
        "{panel:?} {first:?} {half:?} {full:?}"
    );
    assert_no_frames(vcx);

    close(&view, panel, vcx);
    advance(vcx, DURATION_FAST / 2);
    let leaving = width(vcx, "side-panel");
    assert!(leaving > px(0.0) && leaving < full, "{panel:?} {leaving:?}");
    advance(vcx, DURATION_FAST);
    assert!(vcx.debug_bounds("side-panel").is_none(), "{panel:?} gone");
    assert_no_frames(vcx);
}

#[gpui::test]
fn the_thread_panel_slides_in_and_out(cx: &mut TestAppContext) {
    slides_in_and_out(Panel::Thread, cx);
}

#[gpui::test]
fn the_details_panel_slides_in_and_out(cx: &mut TestAppContext) {
    slides_in_and_out(Panel::Details, cx);
}

#[gpui::test]
fn the_profile_panel_slides_in_and_out(cx: &mut TestAppContext) {
    slides_in_and_out(Panel::Profile, cx);
}

fn panels_are_at_once(cx: &mut TestAppContext, set: impl Fn(&mut gpui::App)) {
    let (view, vcx) = window(cx);
    vcx.update(|_, cx| set(cx));
    for panel in PANELS {
        open(&view, panel, vcx);
        let first = width(vcx, "side-panel");
        assert_eq!(first, full_width(vcx), "{panel:?} full on the first frame");
        close(&view, panel, vcx);
        assert!(vcx.debug_bounds("side-panel").is_none(), "{panel:?} gone");
        assert_no_frames(vcx);
    }
}

#[gpui::test]
fn panels_appear_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    panels_are_at_once(cx, |cx| cx.set_reduce_motion(true));
}

#[gpui::test]
fn panels_appear_at_once_when_frozen(cx: &mut TestAppContext) {
    panels_are_at_once(cx, |cx| {
        components::set_motion(cx, components::Motion::Frozen)
    });
}

#[gpui::test]
fn opening_twice_fast_ends_fully_open_or_closed(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    open(&view, Panel::Details, vcx);
    let full = full_width(vcx);
    close(&view, Panel::Details, vcx);
    settle(vcx);

    open(&view, Panel::Details, vcx);
    advance(vcx, DURATION_BASE / 3);
    let before = width(vcx, "side-panel");
    close(&view, Panel::Details, vcx);
    let after = width(vcx, "side-panel");
    assert!(
        (f32::from(before) - f32::from(after)).abs() < 1.0,
        "reverses from where it is: {before:?} {after:?}"
    );
    advance(vcx, DURATION_FAST / 3);
    open(&view, Panel::Details, vcx);
    settle(vcx);
    assert_eq!(width(vcx, "side-panel"), full);
    assert_no_frames(vcx);

    close(&view, Panel::Details, vcx);
    open(&view, Panel::Details, vcx);
    close(&view, Panel::Details, vcx);
    settle(vcx);
    assert!(vcx.debug_bounds("side-panel").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn the_centre_is_laid_out_at_its_final_width_once(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    open(&view, Panel::Details, vcx);
    advance(vcx, DURATION_BASE / 3);
    let mid_way = width(vcx, "center-content");
    settle(vcx);
    let settled = width(vcx, "center-pane");
    assert!(
        (f32::from(mid_way) - f32::from(settled)).abs() < 1.0,
        "{mid_way:?} {settled:?}"
    );
}

fn toggle(view: &Entity<RootView>, vcx: &mut VisualTestContext) {
    view.update(vcx, |v, cx| v.toggle_sidebar(cx));
    frame(vcx);
}

#[gpui::test]
fn the_sidebar_collapses_and_reopens_clipped_not_reflowed(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    toggle(&view, vcx);
    advance(vcx, DURATION_BASE / 3);
    let shrinking = width(vcx, "workspace-sidebar");
    assert!(
        shrinking > px(0.0) && shrinking < LAYOUT_SIDEBAR,
        "{shrinking:?}"
    );
    assert_eq!(width(vcx, "sidebar-content"), LAYOUT_SIDEBAR - px(1.0));
    // It collapses over `base`, not the `fast` of something that leaves.
    advance(
        vcx,
        DURATION_FAST - DURATION_BASE / 3 + Duration::from_millis(10),
    );
    assert!(width(vcx, "workspace-sidebar") > px(0.0));
    settle(vcx);
    assert!(vcx.debug_bounds("workspace-sidebar").is_none());
    assert_no_frames(vcx);

    toggle(&view, vcx);
    advance(vcx, DURATION_BASE / 3);
    let growing = width(vcx, "workspace-sidebar");
    assert!(growing > px(0.0) && growing < LAYOUT_SIDEBAR, "{growing:?}");
    settle(vcx);
    assert_eq!(width(vcx, "workspace-sidebar"), LAYOUT_SIDEBAR);
    assert_no_frames(vcx);
}

fn sidebar_is_at_once(cx: &mut TestAppContext, set: impl Fn(&mut gpui::App)) {
    let (view, vcx) = window(cx);
    vcx.update(|_, cx| set(cx));
    toggle(&view, vcx);
    assert!(vcx.debug_bounds("workspace-sidebar").is_none());
    toggle(&view, vcx);
    assert_eq!(width(vcx, "workspace-sidebar"), LAYOUT_SIDEBAR);
    assert_no_frames(vcx);
}

#[gpui::test]
fn the_sidebar_toggles_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    sidebar_is_at_once(cx, |cx| cx.set_reduce_motion(true));
}

#[gpui::test]
fn the_sidebar_toggles_at_once_when_frozen(cx: &mut TestAppContext) {
    sidebar_is_at_once(cx, |cx| {
        components::set_motion(cx, components::Motion::Frozen)
    });
}

#[gpui::test]
fn a_drag_of_the_sidebar_edge_is_not_animated(cx: &mut TestAppContext) {
    let (_view, vcx) = window(cx);
    let from = vcx
        .debug_bounds("sidebar-resize-handle")
        .expect("handle")
        .center();
    vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    for x in [f32::from(from.x) + 6.0, 68.0 + 20.0] {
        vcx.simulate_mouse_move(point(px(x), from.y), MouseButton::Left, Modifiers::none());
    }
    frame(vcx);
    assert!(
        vcx.debug_bounds("workspace-sidebar").is_none(),
        "the preview of the close is at once"
    );
    vcx.simulate_mouse_move(
        point(px(68.0 + 300.0), from.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    frame(vcx);
    assert_eq!(
        width(vcx, "workspace-sidebar"),
        px(300.0),
        "live while held"
    );
    assert_no_frames(vcx);
    vcx.simulate_mouse_up(
        point(px(68.0 + 300.0), from.y),
        MouseButton::Left,
        Modifiers::none(),
    );
}
