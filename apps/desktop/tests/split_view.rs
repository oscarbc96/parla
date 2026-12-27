//! Splitting the main window: split, close and focus panes with the real keys
//! (`docs/design/split-panes.md`, T4). Panes are read through their focus
//! handles, in reading order.

use std::sync::Arc;

use components::quick_switcher::Destination;
use components::{PickerDelegate as _, SidebarView, SwitchTarget};
use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, msg, uid};
use domain::{Capabilities, MessageId};
use gpui::{Entity, TestAppContext, VisualTestContext};
use parla::providers::ProviderRegistry;
use parla::root_view::{Pane, RootView};
use settings::ConfigPaths;
use store::{MemoryStore, Store};

const MAC: bool = cfg!(target_os = "macos");
const SPLIT_RIGHT: &str = if MAC { "cmd-d" } else { "ctrl-alt-d" };
const SPLIT_DOWN: &str = if MAC {
    "cmd-shift-d"
} else {
    "ctrl-alt-shift-d"
};
const CLOSE: &str = if MAC { "cmd-w" } else { "ctrl-w" };
const FOCUS_LEFT: &str = if MAC { "cmd-alt-left" } else { "ctrl-alt-left" };

fn window(
    cx: &mut TestAppContext,
) -> (tempfile::TempDir, Entity<RootView>, &mut VisualTestContext) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
            threads: true,
            thread_inbox: true,
            scheduled_send: true,
            ..Default::default()
        }),
    );
    p.add_conversation(conv("C1", "general"));
    p.add_conversation(conv("C2", "random"));
    p.add_member(member("u1", "Me"));
    let mut root = msg("C1", "1700000100.000000", "pelican plans");
    root.author = Some(uid("u1"));
    root.reply_count = 2;
    p.add_message(root);
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p));
    let store: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, cx) = cx.add_window_view(|w, cx| RootView::new(&registry, store, w, cx));
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    view.update_in(cx, |v, w, cx| v.focus_pane(Pane::Composer, w, cx));
    cx.run_until_parked();
    (dir, view, cx)
}

fn keys(cx: &mut VisualTestContext, keystrokes: &str) {
    cx.simulate_keystrokes(keystrokes);
    cx.run_until_parked();
}

fn pane_count(view: &Entity<RootView>, cx: &mut VisualTestContext) -> usize {
    view.read_with(cx, |v, cx| v.split_focus_handles(cx).len())
}

/// The reading-order index of the pane that holds the keyboard focus.
fn focused_pane(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Option<usize> {
    view.update_in(cx, |v, window, cx| {
        v.split_focus_handles(cx)
            .iter()
            .position(|h| h.contains_focused(window, cx))
    })
}

/// Types into the switcher and takes the first match.
fn pick(cx: &mut VisualTestContext, query: &str) {
    cx.simulate_input(query);
    cx.run_until_parked();
    keys(cx, "enter");
}

fn switcher_open(view: &Entity<RootView>, cx: &mut VisualTestContext) -> bool {
    view.read_with(cx, |v, _| v.quick_switcher().is_some())
}

#[gpui::test]
async fn split_right_gives_two_panes_and_focuses_the_new_one(cx: &mut TestAppContext) {
    let (_dir, view, cx) = window(cx);
    keys(cx, SPLIT_RIGHT);
    assert_eq!(pane_count(&view, cx), 2);
    assert!(
        switcher_open(&view, cx),
        "the empty pane opens the switcher"
    );
    keys(cx, "escape");
    assert!(!switcher_open(&view, cx));
    assert_eq!(focused_pane(&view, cx), Some(1));
}

#[gpui::test]
async fn split_down_gives_two_panes(cx: &mut TestAppContext) {
    let (_dir, view, cx) = window(cx);
    keys(cx, SPLIT_DOWN);
    assert_eq!(pane_count(&view, cx), 2);
}

#[gpui::test]
async fn close_removes_the_focused_pane_and_focus_returns(cx: &mut TestAppContext) {
    let (_dir, view, cx) = window(cx);
    keys(cx, SPLIT_RIGHT);
    keys(cx, "escape");
    keys(cx, CLOSE);
    assert_eq!(pane_count(&view, cx), 1);
    assert_eq!(focused_pane(&view, cx), Some(0));
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
}

#[gpui::test]
async fn close_on_the_last_pane_closes_the_window(cx: &mut TestAppContext) {
    let (_dir, _view, cx) = window(cx);
    cx.simulate_keystrokes(CLOSE);
    cx.run_until_parked();
    assert_eq!(cx.cx.update(|cx| cx.windows().len()), 0);
}

#[gpui::test]
async fn focus_left_moves_to_the_other_pane(cx: &mut TestAppContext) {
    let (_dir, view, cx) = window(cx);
    keys(cx, SPLIT_RIGHT);
    keys(cx, "escape");
    keys(cx, FOCUS_LEFT);
    assert_eq!(focused_pane(&view, cx), Some(0));
}

#[gpui::test]
async fn a_fifth_split_is_refused(cx: &mut TestAppContext) {
    let (_dir, view, cx) = window(cx);
    cx.simulate_resize(gpui::size(gpui::px(2400.0), gpui::px(1400.0)));
    for keystroke in [SPLIT_RIGHT, SPLIT_DOWN, SPLIT_RIGHT, SPLIT_DOWN] {
        keys(cx, keystroke);
        keys(cx, "escape");
    }
    assert_eq!(pane_count(&view, cx), 4);
}

#[gpui::test]
async fn picking_a_conversation_fills_the_empty_pane(cx: &mut TestAppContext) {
    let (_dir, view, cx) = window(cx);
    keys(cx, SPLIT_RIGHT);
    pick(cx, "random");
    assert_eq!(pane_count(&view, cx), 2);
    assert_eq!(focused_pane(&view, cx), Some(1));
    // Both conversations stay on screen: moving back selects the first one.
    keys(cx, FOCUS_LEFT);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    assert_eq!(
        session.read_with(cx, |s, _| s.selected().cloned()),
        Some(cid("C1"))
    );
}

#[gpui::test]
async fn picking_a_thread_fills_the_empty_pane(cx: &mut TestAppContext) {
    let (_dir, view, cx) = window(cx);
    keys(cx, SPLIT_RIGHT);
    let picker = view.read_with(cx, |v, _| v.quick_switcher().cloned().unwrap());
    cx.simulate_input("pelican");
    cx.run_until_parked();
    let root: MessageId = msg("C1", "1700000100.000000", "").id;
    assert!(picker.read_with(cx, |p, _| {
        p.delegate()
            .matches()
            .iter()
            .any(|i| i.target == SwitchTarget::Thread(root.clone()))
    }));
    keys(cx, "enter");
    assert_eq!(pane_count(&view, cx), 2);
    assert_eq!(focused_pane(&view, cx), Some(1));
}

#[gpui::test]
async fn picking_a_screen_fills_the_empty_pane(cx: &mut TestAppContext) {
    let (_dir, view, cx) = window(cx);
    keys(cx, SPLIT_RIGHT);
    let picker = view.read_with(cx, |v, _| v.quick_switcher().cloned().unwrap());
    cx.simulate_input("Scheduled");
    cx.run_until_parked();
    let screen = SwitchTarget::Go(Destination::Screen(SidebarView::Scheduled));
    assert_eq!(
        picker.read_with(cx, |p, _| p.delegate().matches()[0].target.clone()),
        screen
    );
    keys(cx, "enter");
    assert_eq!(pane_count(&view, cx), 2);
    assert_eq!(focused_pane(&view, cx), Some(1));
    // The other pane still shows its conversation.
    keys(cx, FOCUS_LEFT);
    assert_eq!(focused_pane(&view, cx), Some(0));
}
