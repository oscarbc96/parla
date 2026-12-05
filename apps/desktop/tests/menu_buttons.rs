//! Buttons that open the shared notification menu toggle it: a press on the
//! button while its menu is open closes the menu (the press outside closes it,
//! and the button must not open it again on the same click), and the next
//! press opens it again.

use std::sync::Arc;

use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, uid};
use gpui::{Entity, TestAppContext, VisualTestContext};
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

/// The app with channel C1 shown.
async fn start(cx: &mut TestAppContext) -> (Entity<RootView>, &mut VisualTestContext) {
    let p = Arc::new(FakeProvider::new("w1", uid("u1")));
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p));
    let store: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, store, window, cx));
    cx.run_until_parked();
    let s = view.read_with(cx, |v, _| v.session().unwrap().clone());
    s.update(cx, |s, cx| {
        components::SidebarSource::open(s, cid("C1"), cx)
    });
    frames(cx);
    (view, cx)
}

/// Two frames: a deferred menu lays out on the frame after it opens.
fn frames(cx: &mut VisualTestContext) {
    for _ in 0..2 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

fn click(cx: &mut VisualTestContext, sel: &'static str) {
    frames(cx);
    let b = cx
        .debug_bounds(sel)
        .unwrap_or_else(|| panic!("{sel} is drawn"));
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    frames(cx);
}

fn open(view: &Entity<RootView>, cx: &mut VisualTestContext) -> bool {
    view.read_with(cx, |v, _| v.notify_menu().is_some())
}

/// Opens the menu from `button`, presses it again, and again.
async fn toggles(cx: &mut TestAppContext, button: &'static str) {
    let _dir = init(cx);
    let (view, cx) = start(cx).await;
    click(cx, button);
    assert!(open(&view, cx), "{button} opens its menu");
    click(cx, button);
    assert!(!open(&view, cx), "{button} closes its open menu");
    click(cx, button);
    assert!(open(&view, cx), "{button} opens its menu again");
}

#[gpui::test]
async fn the_header_bell_toggles_its_menu(cx: &mut TestAppContext) {
    toggles(cx, "header-notify").await;
}

#[gpui::test]
async fn the_header_more_button_toggles_its_menu(cx: &mut TestAppContext) {
    toggles(cx, "header-more").await;
}

#[gpui::test]
async fn the_sidebar_workspace_name_toggles_its_menu(cx: &mut TestAppContext) {
    toggles(cx, "sidebar-workspace-name").await;
}

/// The titlebar is drawn only on macOS.
#[cfg(target_os = "macos")]
#[gpui::test]
async fn the_titlebar_bell_toggles_its_menu(cx: &mut TestAppContext) {
    toggles(cx, "titlebar-pause").await;
}

/// The bell's menu open, a press on More closes it and opens More's.
#[gpui::test]
async fn another_button_swaps_the_menu(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx).await;
    click(cx, "header-notify");
    let first = view.read_with(cx, |v, _| v.notify_menu().unwrap().entity_id());
    click(cx, "header-more");
    let second = view.read_with(cx, |v, _| v.notify_menu().map(|m| m.entity_id()));
    assert!(
        second.is_some_and(|s| s != first),
        "More opens its own menu"
    );
}
