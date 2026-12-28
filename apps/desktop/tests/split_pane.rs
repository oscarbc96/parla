//! The main window as a tree of panes: one leaf holds the timeline, the
//! composer and the right panel (`docs/design/split-panes.md`).

use std::sync::Arc;

use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, msg, uid};
use gpui::TestAppContext;
use parla::providers::ProviderRegistry;
use parla::root_view::{Pane, RootView};
use settings::ConfigPaths;
use store::MemoryStore;

/// Whether the window's one pane contains the keyboard focus after it moved
/// to `part`.
fn pane_holds(view: &gpui::Entity<RootView>, part: Pane, cx: &mut gpui::VisualTestContext) -> bool {
    view.update_in(cx, |v, window, cx| v.focus_pane(part, window, cx));
    cx.run_until_parked();
    view.update_in(cx, |v, window, cx| {
        assert_eq!(v.focused_pane(window, cx), Some(part));
        let panes = v.split_focus_handles(cx);
        assert_eq!(panes.len(), 1, "the window has one pane");
        panes[0].contains_focused(window, cx)
    })
}

#[gpui::test]
async fn the_window_has_one_pane_that_contains_the_composer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    cx.update(|cx| parla::init_without_watcher(cx, paths));
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")));
    provider.add_conversation(conv("C1", "general"));
    provider.add_member(member("u2", "Other"));
    provider.add_message(msg("C1", "1.000000", "hi"));
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(provider));
    let (view, cx) = cx.add_window_view(|window, cx| {
        RootView::new(&registry, Arc::new(MemoryStore::default()), window, cx)
    });
    cx.run_until_parked();
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();

    assert!(pane_holds(&view, Pane::Composer, cx));
    assert!(pane_holds(&view, Pane::Timeline, cx));
    view.update_in(cx, |v, window, cx| v.toggle_details(window, cx));
    cx.run_until_parked();
    assert!(pane_holds(&view, Pane::RightPanel, cx));
    // The sidebar and the rail are the window's, not the pane's.
    assert!(!pane_holds(&view, Pane::Sidebar, cx));
    assert!(!pane_holds(&view, Pane::Rail, cx));
}
