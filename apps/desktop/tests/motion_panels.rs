//! The side panels and the sidebar slide: they end at full size after their
//! duration, are there on the first frame when motion holds still, reverse
//! from where they are, and draw no more frames once settled.

use std::sync::Arc;
use std::time::Duration;

use components::{AggregateKind, GroupSource as _, TimelineSource as _};
use domain::test_support::{Call, FakeFactory, FakeProvider, cid, conv, member, msg, uid};
use domain::{Capabilities, DraftKey, MessageId, UserGroup};
use gpui::{
    Entity, Modifiers, MouseButton, Pixels, ScrollDelta, ScrollEvent, ScrollSource, TestAppContext,
    TouchPhase, VisualTestContext, point, px, size,
};
use parla::actions::pane;
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use store::{MemoryStore, Store};
use themes::metrics::{DURATION_BASE, DURATION_FAST, DURATION_SLOW, layout_sidebar};

fn mid() -> MessageId {
    msg("C1", "1700000100.000000", "").id
}

fn window(cx: &mut TestAppContext) -> (Entity<RootView>, &mut VisualTestContext) {
    let (view, _, vcx) = window_with(cx, 0);
    (view, vcx)
}

/// The window on #general, holding one message with a reply and `more`
/// messages after it.
fn window_with(
    cx: &mut TestAppContext,
    more: usize,
) -> (Entity<RootView>, Arc<FakeProvider>, &mut VisualTestContext) {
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
            user_groups: true,
            ..Default::default()
        }),
    );
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    p.add_message(msg("C1", "1700000100.000000", "hello"));
    let mut reply = msg("C1", "1700000101.000000", "a reply");
    reply.thread_root = Some(mid().ts);
    p.add_message(reply);
    for i in 0..more {
        let ts = format!("{}.000000", 1_700_000_200 + i);
        p.add_message(msg("C1", &ts, "line"));
    }
    p.add_user_group(UserGroup {
        id: "S1".into(),
        handle: "design".into(),
        name: "design".into(),
        member_count: 1,
        is_member: false,
        description: "".into(),
    });
    p.add_user_group_members("S1", vec![uid("u1")]);
    let provider = p.clone();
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
    (view, provider, vcx)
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
    Group,
}

const PANELS: [Panel; 4] = [Panel::Thread, Panel::Details, Panel::Profile, Panel::Group];

fn open(view: &Entity<RootView>, panel: Panel, vcx: &mut VisualTestContext) {
    view.update_in(vcx, |v, w, cx| match panel {
        Panel::Thread => v.open_thread_panel(mid(), w, cx),
        Panel::Details => v.toggle_details(w, cx),
        Panel::Profile => v.open_profile_panel(w, cx),
        Panel::Group => {
            let session = v.session().unwrap().clone();
            session.update(cx, |s, cx| s.open_user_group("S1".into(), cx));
        }
    });
    frame(vcx);
}

fn close(view: &Entity<RootView>, panel: Panel, vcx: &mut VisualTestContext) {
    match panel {
        Panel::Details => view.update_in(vcx, |v, w, cx| v.toggle_details(w, cx)),
        Panel::Group => {
            let panel = view.read_with(vcx, |v, cx| v.group_panel(cx).unwrap().clone());
            panel.update(vcx, |p, cx| p.close(cx));
        }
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
    slides_in_window(&view, panel, vcx);
}

fn slides_in_window(view: &Entity<RootView>, panel: Panel, vcx: &mut VisualTestContext) {
    open(view, panel, vcx);
    let first = width(vcx, "side-panel");
    advance(vcx, DURATION_BASE / 2);
    let half = width(vcx, "side-panel");
    let full = full_width(vcx);
    assert!(
        first < half && half < full,
        "{panel:?} {first:?} {half:?} {full:?}"
    );
    assert_no_frames(vcx);

    close(view, panel, vcx);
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
fn the_group_panel_slides_in_and_out(cx: &mut TestAppContext) {
    slides_in_and_out(Panel::Group, cx);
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
fn the_centre_is_laid_out_at_its_final_width(cx: &mut TestAppContext) {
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
        shrinking > px(0.0) && shrinking < layout_sidebar(),
        "{shrinking:?}"
    );
    assert_eq!(width(vcx, "sidebar-content"), layout_sidebar() - px(1.0));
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
    assert!(
        growing > px(0.0) && growing < layout_sidebar(),
        "{growing:?}"
    );
    settle(vcx);
    assert_eq!(width(vcx, "workspace-sidebar"), layout_sidebar());
    assert_no_frames(vcx);
}

fn sidebar_is_at_once(cx: &mut TestAppContext, set: impl Fn(&mut gpui::App)) {
    let (view, vcx) = window(cx);
    vcx.update(|_, cx| set(cx));
    toggle(&view, vcx);
    assert!(vcx.debug_bounds("workspace-sidebar").is_none());
    toggle(&view, vcx);
    assert_eq!(width(vcx, "workspace-sidebar"), layout_sidebar());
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
    // The pointer passed over messages on the way: move it again, now that
    // the sidebar is under it, so no row is left waiting to show its hover
    // bar, and let what already fades finish.
    vcx.simulate_mouse_move(
        point(px(68.0 + 300.0), from.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    settle(vcx);
    assert_eq!(width(vcx, "workspace-sidebar"), px(300.0));
    assert_no_frames(vcx);
    vcx.simulate_mouse_up(
        point(px(68.0 + 300.0), from.y),
        MouseButton::Left,
        Modifiers::none(),
    );
}

type Held = fn(&Entity<RootView>, &mut VisualTestContext) -> bool;

/// Whether the session still holds the thread under the first message.
fn thread_held(view: &Entity<RootView>, vcx: &mut VisualTestContext) -> bool {
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    session.read_with(vcx, |s, _| s.state().threads.contains_key(&mid()))
}

/// Whether the session still holds the member list of the group.
fn members_held(view: &Entity<RootView>, vcx: &mut VisualTestContext) -> bool {
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    session.read_with(vcx, |s, _| {
        s.group_state()
            .user_group_members
            .as_ref()
            .is_some_and(|m| m.members.is_some())
    })
}

fn thread_texts(view: &Entity<RootView>, vcx: &mut VisualTestContext) -> Vec<String> {
    let panel = view.read_with(vcx, |v, cx| v.thread_panel(cx).unwrap().clone());
    panel.read_with(vcx, |p, cx| p.texts(cx))
}

/// Opens `panel`, closes it and stops half way through the slide out.
fn mid_close(view: &Entity<RootView>, panel: Panel, vcx: &mut VisualTestContext) {
    open(view, panel, vcx);
    settle(vcx);
    close(view, panel, vcx);
    advance(vcx, DURATION_FAST / 2);
    assert!(width(vcx, "side-panel") > px(0.0), "still sliding");
}

#[gpui::test]
fn a_closing_thread_panel_keeps_its_messages(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    open(&view, Panel::Thread, vcx);
    settle(vcx);
    let panel = view.read_with(vcx, |v, cx| v.thread_panel(cx).unwrap().clone());
    close(&view, Panel::Thread, vcx);
    advance(vcx, DURATION_FAST / 2);
    assert!(width(vcx, "side-panel") > px(0.0), "still sliding");
    assert_eq!(
        panel.read_with(vcx, |p, cx| p.texts(cx)),
        ["hello", "a reply"]
    );
    settle(vcx);
    assert!(!thread_held(&view, vcx), "released when the slide ends");
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_closing_group_panel_keeps_its_members(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    mid_close(&view, Panel::Group, vcx);
    assert!(members_held(&view, vcx));
    settle(vcx);
    assert!(!members_held(&view, vcx), "released when the slide ends");
    assert_no_frames(vcx);
}

#[gpui::test]
fn another_viewer_of_the_thread_keeps_it(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    // What a popped-out window of the same thread does.
    session.update(vcx, |s, cx| s.open_thread(mid(), cx));
    mid_close(&view, Panel::Thread, vcx);
    settle(vcx);
    assert!(thread_held(&view, vcx));
}

#[gpui::test]
fn a_replaced_closing_panel_is_released(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    let cases: [(Panel, Held); 2] = [(Panel::Thread, thread_held), (Panel::Group, members_held)];
    for (panel, held) in cases {
        mid_close(&view, panel, vcx);
        open(&view, Panel::Details, vcx);
        assert!(!held(&view, vcx), "{panel:?}");
        close(&view, Panel::Details, vcx);
        settle(vcx);
    }
}

#[gpui::test]
fn reopening_a_closing_thread_shows_its_messages(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    mid_close(&view, Panel::Thread, vcx);
    open(&view, Panel::Thread, vcx);
    assert_eq!(thread_texts(&view, vcx), ["hello", "a reply"]);
    settle(vcx);
    assert_eq!(thread_texts(&view, vcx), ["hello", "a reply"]);
    // Opened twice, one viewer: closing once lets go.
    close(&view, Panel::Thread, vcx);
    settle(vcx);
    assert!(!thread_held(&view, vcx));
}

fn released_at_once(cx: &mut TestAppContext, set: impl Fn(&mut gpui::App)) {
    let (view, vcx) = window(cx);
    vcx.update(|_, cx| set(cx));
    open(&view, Panel::Thread, vcx);
    close(&view, Panel::Thread, vcx);
    assert!(!thread_held(&view, vcx));
    open(&view, Panel::Group, vcx);
    close(&view, Panel::Group, vcx);
    assert!(!members_held(&view, vcx));
}

#[gpui::test]
fn closed_panels_are_released_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    released_at_once(cx, |cx| cx.set_reduce_motion(true));
}

#[gpui::test]
fn closed_panels_are_released_at_once_when_frozen(cx: &mut TestAppContext) {
    released_at_once(cx, |cx| {
        components::set_motion(cx, components::Motion::Frozen)
    });
}

#[gpui::test]
fn a_closing_thread_takes_no_keys(cx: &mut TestAppContext) {
    let (view, p, vcx) = window_with(cx, 0);
    open(&view, Panel::Thread, vcx);
    settle(vcx);
    let thread = view.read_with(vcx, |v, cx| {
        v.thread_panel(cx).unwrap().read(cx).composer().clone()
    });
    let main = view.read_with(vcx, |v, cx| v.composer(cx).unwrap().clone());
    vcx.simulate_input("half reply");
    close(&view, Panel::Thread, vcx);
    advance(vcx, DURATION_FAST / 2);
    assert!(width(vcx, "side-panel") > px(0.0), "still sliding");

    vcx.simulate_input("abc");
    assert_eq!(
        main.read_with(vcx, |c, cx| c.draft_text(cx).text.to_string()),
        "abc"
    );
    vcx.simulate_keystrokes("escape enter");
    frame(vcx);
    settle(vcx);

    assert_eq!(
        thread.read_with(vcx, |c, cx| c.draft_text(cx).text.to_string()),
        "half reply"
    );
    assert!(
        !p.calls().iter().any(|c| matches!(c, Call::Reply { .. })),
        "nothing is sent from the closed thread"
    );
    let key = DraftKey {
        conversation: cid("C1"),
        thread: Some(mid().ts),
    };
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    assert_eq!(
        session.read_with(vcx, |s, _| s.draft(&key).map(|d| d.text.to_string())),
        Some("half reply".to_string())
    );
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

#[gpui::test]
fn the_timeline_is_drawn_at_most_once_a_frame_of_a_slide(cx: &mut TestAppContext) {
    let (view, vcx) = window(cx);
    let timeline = view.read_with(vcx, |v, cx| v.timeline(cx).unwrap().clone());
    let renders = |vcx: &mut VisualTestContext| timeline.read_with(vcx, |t, _| t.renders());
    for _ in 0..2 {
        view.update_in(vcx, |v, w, cx| v.toggle_details(w, cx));
        vcx.run_until_parked();
        let mut during = 0;
        for _ in 0..DURATION_BASE.as_millis() / 16 {
            let before = renders(vcx);
            tick(vcx, Duration::from_millis(16));
            let drawn = renders(vcx) - before;
            assert!(drawn <= 1, "{drawn} renders in one frame");
            during += drawn;
        }
        assert!(during > 0, "the slide draws the timeline");
        tick(vcx, DURATION_BASE);
        tick(vcx, Duration::from_millis(16));
        let settled = renders(vcx);
        for _ in 0..3 {
            tick(vcx, Duration::from_millis(16));
        }
        assert_eq!(renders(vcx), settled, "none after the slide");
    }
}

/// The top of the timeline row of message `ts`, if it is drawn.
fn row_top(vcx: &mut VisualTestContext, ts: &'static str) -> Option<Pixels> {
    vcx.debug_bounds(ts).map(|b| b.origin.y)
}

#[gpui::test]
fn a_slide_does_not_move_the_timeline(cx: &mut TestAppContext) {
    let (view, _, vcx) = window_with(cx, 60);
    let timeline = view.read_with(vcx, |v, cx| v.timeline(cx).unwrap().clone());
    let at = vcx.debug_bounds("center-pane").unwrap().center();
    vcx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.0), px(400.0))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    frame(vcx);
    assert!(!timeline.read_with(vcx, |t, _| t.is_at_bottom()));
    let row: &'static str = (0..60)
        .map(|i| &*format!("timeline-row-{}.000000", 1_700_000_200 + i).leak())
        .find(|r| row_top(vcx, r).is_some_and(|y| y > px(150.0) && y < px(450.0)))
        .expect("a row on screen");
    let before = row_top(vcx, row);
    for _ in 0..2 {
        view.update_in(vcx, |v, w, cx| v.toggle_details(w, cx));
        frame(vcx);
        advance(vcx, DURATION_FAST / 2);
        assert_eq!(row_top(vcx, row), before, "during");
        settle(vcx);
        assert_eq!(row_top(vcx, row), before, "after");
    }
}

/// The window active, as the pane actions reach only the active one.
fn active_window(cx: &mut TestAppContext) -> (Entity<RootView>, &mut VisualTestContext) {
    let (view, vcx) = window(cx);
    vcx.update(|w, _| w.activate_window());
    frame(vcx);
    (view, vcx)
}

/// The panel is `full` wide on the first frame, holds still, and still slides
/// when it closes and opens again.
fn was_there_all_along(
    view: &Entity<RootView>,
    panel: Panel,
    full: Pixels,
    vcx: &mut VisualTestContext,
) {
    assert_eq!(width(vcx, "side-panel"), full, "full on the first frame");
    assert_no_frames(vcx);
    close(view, panel, vcx);
    advance(vcx, DURATION_FAST / 2);
    let leaving = width(vcx, "side-panel");
    assert!(leaving > px(0.0) && leaving < full, "{leaving:?}");
    settle(vcx);
    slides_in_window(view, panel, vcx);
}

#[gpui::test]
fn an_open_panel_does_not_slide_in_when_a_split_window_goes_back_to_one_pane(
    cx: &mut TestAppContext,
) {
    let (view, vcx) = active_window(cx);
    open(&view, Panel::Details, vcx);
    let full = full_width(vcx);
    vcx.dispatch_action(pane::SplitRight);
    frame(vcx);
    // The switcher of the new pane.
    vcx.simulate_keystrokes("escape");
    settle(vcx);
    vcx.dispatch_action(pane::Close);
    frame(vcx);
    assert_eq!(width(vcx, "side-panel"), full, "full on the first frame");
    // The divider still slides over the place the pane had.
    advance(vcx, DURATION_SLOW);
    was_there_all_along(&view, Panel::Details, full, vcx);
}

#[gpui::test]
fn an_open_panel_does_not_slide_in_when_an_all_workspaces_view_closes(cx: &mut TestAppContext) {
    let (view, vcx) = active_window(cx);
    open(&view, Panel::Details, vcx);
    let full = full_width(vcx);
    let toggle = |vcx: &mut VisualTestContext| {
        view.update_in(vcx, |v, w, cx| {
            v.open_aggregate(AggregateKind::Unreads, w, cx)
        });
        frame(vcx);
    };
    toggle(vcx);
    settle(vcx);
    assert!(vcx.debug_bounds("side-panel").is_none(), "covered");
    toggle(vcx);
    was_there_all_along(&view, Panel::Details, full, vcx);
}
