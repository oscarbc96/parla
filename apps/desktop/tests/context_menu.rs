//! Right-click menus open with their top left at the pointer, in window
//! coordinates, and stay inside the window near its edges.

use std::sync::Arc;

use domain::test_support::*;
use domain::*;
use gpui::{
    Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point, px, size,
};
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use settings::ConfigPaths;
use store::{MemoryStore, Store};

fn init(cx: &mut TestAppContext) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        parla::init_without_watcher(cx, ConfigPaths::at(dir.path()));
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    dir
}

/// Two frames: a deferred menu lays out on the frame after it opens.
fn frames(cx: &mut VisualTestContext) {
    for _ in 0..2 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

async fn start(cx: &mut TestAppContext) -> (gpui::Entity<RootView>, &mut VisualTestContext) {
    let p = Arc::new(FakeProvider::new("w1", uid("u1")));
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    p.add_member(member("u2", "Ada"));
    for i in 0..60 {
        p.add_message(msg("C1", &format!("{}.000001", 2_000_000 + i * 600), "hi"));
    }
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p));
    let store: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, store, window, cx));
    cx.run_until_parked();
    cx.simulate_resize(size(px(1200.), px(900.)));
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| {
        components::SidebarSource::open(s, cid("C1"), cx)
    });
    frames(cx);
    (view, cx)
}

fn right_click(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_move(at, None, Modifiers::none());
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    frames(cx);
}

#[track_caller]
fn assert_opens_at(cx: &mut VisualTestContext, menu: &'static str, at: Point<Pixels>) {
    let b = cx.debug_bounds(menu).unwrap_or_else(|| panic!("{menu}"));
    assert!(
        (b.origin.x - at.x).abs() <= px(1.) && (b.origin.y - at.y).abs() <= px(1.),
        "{menu} at {:?}, clicked {at:?}",
        b.origin
    );
}

#[gpui::test]
async fn a_message_menu_opens_at_the_pointer(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx).await;
    // A row of the scrolled list, right of the sidebar, high enough for the
    // menu to fit under the pointer.
    let row = (0..60)
        .filter_map(|i| {
            let sel = format!("timeline-row-{}.000001", 2_000_000 + i * 600);
            cx.debug_bounds(sel.leak())
        })
        .find(|b| b.top() > px(100.) && b.top() < px(300.))
        .expect("a row in the upper part of the window");
    let at = point(row.left() + px(120.), row.center().y);
    right_click(cx, at);
    cx.update(|w, _| eprintln!("DBG window {:?} row {row:?} at {at:?}", w.viewport_size()));
    let t = view.read_with(cx, |v, _| v.timeline().unwrap().clone());
    t.read_with(cx, |t, _| {
        eprintln!(
            "DBG menu {:?} selected {:?}",
            t.menu_open_for(),
            t.selected()
        )
    });
    for s in [
        "timeline-row-2000000.000001",
        "message-actions",
        "message-more",
        "header-title-menu",
    ] {
        let b = cx.debug_bounds(s);
        eprintln!("DBG {s} {b:?}");
    }
    assert_opens_at(cx, "message-actions", at);
}

#[gpui::test]
async fn a_sidebar_row_menu_opens_at_the_pointer(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (_view, cx) = start(cx).await;
    let row = cx.debug_bounds("sidebar-row-C1").expect("the row");
    let at = point(row.left() + px(40.), row.center().y);
    right_click(cx, at);
    assert_opens_at(cx, "notify-menu-host", at);
}

#[gpui::test]
async fn a_rail_menu_opens_at_the_pointer(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (_view, cx) = start(cx).await;
    let badge = cx.debug_bounds("rail-workspace-w1").expect("the badge");
    let at = badge.center() + point(px(3.), px(2.));
    right_click(cx, at);
    assert_opens_at(cx, "notify-menu-host", at);
}
