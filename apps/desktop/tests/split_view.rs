//! Splitting the main window: split, close and focus panes with the real keys
//! (`docs/design/split-panes.md`, T4). Panes are read through their focus
//! handles, in reading order.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use components::quick_switcher::Destination;
use components::{
    AggregateKind, ComposerSource as _, ConversationTab, DraftsSource, PickerDelegate as _,
    SidebarSource, SidebarView, SwitchTarget,
};
use domain::notify::Notification;
use domain::test_support::{
    Call, FakeFactory, FakeProvider, Op, cid, conv, member, mid, msg, ts, uid,
};
use domain::{
    Capabilities, ComposedText, ConversationId, ConversationKind, ConversationMeta, DraftKey,
    MAX_HELD_WINDOWS, MessageId, ProviderError, ProviderEvent,
};
use gpui::{App, Entity, TestAppContext, VisualTestContext};
use parla::notifications::{Notifications, Notifier, tag};
use parla::providers::ProviderRegistry;
use parla::root_view::{Pane, RootView};
use parla::session::WorkspaceSession;
use settings::{ConfigPaths, WorkspaceKey};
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
const FOCUS_RIGHT: &str = if MAC {
    "cmd-alt-right"
} else {
    "ctrl-alt-right"
};
const FOCUS_UP: &str = if MAC { "cmd-alt-up" } else { "ctrl-alt-up" };
const SWITCHER: &str = if MAC { "cmd-k" } else { "ctrl-k" };
const BACK: &str = if MAC { "cmd-[" } else { "ctrl-[" };
const FORWARD: &str = if MAC { "cmd-]" } else { "ctrl-]" };
const NEXT_UNREAD: &str = "alt-shift-down";
/// The message in C1 that has a thread.
const ROOT: &str = "1700000100.000000";
/// Later than anything the test writes itself.
const LATER: i64 = 9_999_999_999;

/// Keeps what was shown.
#[derive(Clone, Default)]
struct Shown(Rc<RefCell<Vec<Notification>>>);

impl Notifier for Shown {
    fn show(&self, n: &Notification, _: &mut App) {
        self.0.borrow_mut().push(n.clone());
    }
    fn dismiss_conversation(&self, _: &WorkspaceKey, _: &ConversationId, _: &mut App) {}
    fn set_badge(&self, _: Option<u32>, _: &mut App) {}
}

impl Shown {
    fn count(&self) -> usize {
        self.0.borrow().len()
    }
}

fn window(
    cx: &mut TestAppContext,
) -> (tempfile::TempDir, Entity<RootView>, &mut VisualTestContext) {
    let (dir, view, _, _, cx) = window_with(cx);
    (dir, view, cx)
}

/// C1 in the only pane, and the provider and the notifications behind it.
fn window_with(
    cx: &mut TestAppContext,
) -> (
    tempfile::TempDir,
    Entity<RootView>,
    Arc<FakeProvider>,
    Shown,
    &mut VisualTestContext,
) {
    window_on(Arc::new(MemoryStore::default()), 0, cx)
}

/// [`window_with`] on `store`, with `more` conversations: M0, M1...
fn window_on(
    store: Arc<MemoryStore>,
    more: usize,
    cx: &mut TestAppContext,
) -> (
    tempfile::TempDir,
    Entity<RootView>,
    Arc<FakeProvider>,
    Shown,
    &mut VisualTestContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    let shown = Shown::default();
    cx.update(|cx| Notifications::new(Rc::new(shown.clone())).install(cx));
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
            threads: true,
            thread_inbox: true,
            scheduled_send: true,
            drafts_sync: true,
            conversation_lookup: true,
            open_direct: true,
            ..Default::default()
        }),
    );
    p.add_conversation(conv("C1", "general"));
    p.add_conversation(conv("C2", "random"));
    let mut dm = conv("D1", "");
    dm.kind = ConversationKind::Direct;
    dm.peer = Some(uid("u2"));
    p.add_conversation(dm);
    for i in 0..more {
        p.add_conversation(conv(&format!("M{i}"), &format!("more-{i}")));
    }
    p.add_member(member("u1", "Me"));
    p.add_member(member("u2", "Ana"));
    // Nobody has written to Bo yet: there is no direct message.
    p.add_member(member("u3", "Bo"));
    p.add_member(member("u4", "Cy"));
    let mut root = msg("C1", ROOT, "pelican plans");
    root.author = Some(uid("u1"));
    root.reply_count = 2;
    p.add_message(root);
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p.clone()));
    let store: Arc<dyn Store> = store;
    let (view, cx) = cx.add_window_view(|w, cx| RootView::new(&registry, store, w, cx));
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    view.update_in(cx, |v, w, cx| v.focus_pane(Pane::Composer, w, cx));
    cx.run_until_parked();
    (dir, view, p, shown, cx)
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

fn ws() -> WorkspaceKey {
    WorkspaceKey::new("fake", "w1")
}

/// What each pane shows, in reading order (`RootView::split_contents`).
fn contents(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Vec<String> {
    view.read_with(cx, |v, cx| v.split_contents(cx))
}

fn thread_label() -> String {
    format!("thread:C1/{ROOT}")
}

fn session(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Entity<WorkspaceSession> {
    view.read_with(cx, |v, _| v.session().unwrap().clone())
}

fn selected(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Option<ConversationId> {
    session(view, cx).read_with(cx, |s, _| s.selected().cloned())
}

fn open(view: &Entity<RootView>, c: &str, cx: &mut VisualTestContext) {
    session(view, cx).update(cx, |s, cx| s.open(cid(c), cx));
    cx.run_until_parked();
}

/// Splits to the right and leaves the new pane empty.
fn split_empty(cx: &mut VisualTestContext) {
    keys(cx, SPLIT_RIGHT);
    keys(cx, "escape");
}

/// Splits to the right with `c` in the new, focused pane.
fn split_with(view: &Entity<RootView>, c: &str, cx: &mut VisualTestContext) {
    split_empty(cx);
    open(view, c, cx);
}

fn push(p: &FakeProvider, ev: ProviderEvent, cx: &mut VisualTestContext) {
    p.push_event(ev);
    cx.run_until_parked();
}

/// Someone else writes in `c`.
fn post(p: &FakeProvider, c: &str, t: &str, cx: &mut VisualTestContext) {
    push(p, ProviderEvent::MessagePosted(msg(c, t, "hello")), cx);
}

fn unread(view: &Entity<RootView>, c: &str, cx: &mut VisualTestContext) -> bool {
    session(view, cx).read_with(cx, |s, _| s.state().conversations[&cid(c)].unread)
}

fn archived(c: &str) -> ProviderEvent {
    let mut meta = ConversationMeta::new(cid(c));
    meta.is_archived = Some(true);
    ProviderEvent::ConversationMetaChanged(meta)
}

fn left(c: &str) -> ProviderEvent {
    let mut meta = ConversationMeta::new(cid(c));
    meta.is_member = Some(false);
    ProviderEvent::ConversationMetaChanged(meta)
}

fn draft_key(c: &str, thread: Option<&str>) -> DraftKey {
    DraftKey {
        conversation: cid(c),
        thread: thread.map(ts),
    }
}

fn set_draft(view: &Entity<RootView>, key: DraftKey, text: &str, cx: &mut VisualTestContext) {
    session(view, cx).update(cx, |s, cx| s.set_draft(key, ComposedText::plain(text), cx));
    cx.run_until_parked();
}

fn draft(view: &Entity<RootView>, key: DraftKey, cx: &mut VisualTestContext) -> Option<String> {
    session(view, cx).read_with(cx, |s, _| s.draft(&key).map(|d| d.text.to_string()))
}

/// What the focused pane's composer holds.
fn composer_text(view: &Entity<RootView>, cx: &mut VisualTestContext) -> String {
    let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
    composer.read_with(cx, |c, cx| c.text(cx).to_string())
}

fn type_text(view: &Entity<RootView>, text: &str, cx: &mut VisualTestContext) {
    let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
    composer.update(cx, |c, cx| c.set_text(text.into(), cx));
    cx.run_until_parked();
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
    assert_eq!(contents(&view, cx), ["C1", "C2"]);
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
    let root: MessageId = mid("C1", ROOT);
    assert!(picker.read_with(cx, |p, _| {
        p.delegate()
            .matches()
            .iter()
            .any(|i| i.target == SwitchTarget::Thread(root.clone()))
    }));
    keys(cx, "enter");
    assert_eq!(contents(&view, cx), ["C1".to_string(), thread_label()]);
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
    assert_eq!(contents(&view, cx), ["C1", "screen:Scheduled"]);
    assert_eq!(focused_pane(&view, cx), Some(1));
    // The other pane still shows its conversation.
    keys(cx, FOCUS_LEFT);
    assert_eq!(focused_pane(&view, cx), Some(0));
}

/// One conversation is in one pane, whatever opens it.
mod one_pane_per_conversation {
    use super::*;

    /// C1 beside C2, with the focus in C2; `open` must find C1's pane.
    #[track_caller]
    fn found(view: &Entity<RootView>, cx: &mut VisualTestContext) {
        assert_eq!(contents(view, cx), ["C1", "C2"]);
        assert_eq!(focused_pane(view, cx), Some(0));
        assert_eq!(selected(view, cx), Some(cid("C1")));
    }

    #[gpui::test]
    async fn from_the_sidebar(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        split_with(&view, "C2", cx);
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
        session(&view, cx).update(cx, |s, cx| SidebarSource::open(s, cid("C1"), cx));
        cx.run_until_parked();
        found(&view, cx);
    }

    #[gpui::test]
    async fn the_pane_left_keeps_its_screen(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        split_with(&view, "C2", cx);
        keys(cx, SWITCHER);
        pick(cx, "Scheduled");
        assert_eq!(contents(&view, cx), ["C1", "C2 screen:Scheduled"]);
        session(&view, cx).update(cx, |s, cx| SidebarSource::open(s, cid("C1"), cx));
        cx.run_until_parked();
        assert_eq!(contents(&view, cx), ["C1", "C2 screen:Scheduled"]);
        assert_eq!(focused_pane(&view, cx), Some(0));
    }

    #[gpui::test]
    async fn from_the_switcher(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        split_with(&view, "C2", cx);
        keys(cx, SWITCHER);
        pick(cx, "general");
        found(&view, cx);
    }

    #[gpui::test]
    async fn from_a_link(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        split_with(&view, "C2", cx);
        view.update_in(cx, |v, w, cx| {
            v.navigate(ws(), cid("C1"), Some(mid("C1", ROOT)), w, cx)
        });
        cx.run_until_parked();
        found(&view, cx);
    }

    #[gpui::test]
    async fn from_a_thread_link(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        split_with(&view, "C2", cx);
        view.update_in(cx, |v, w, cx| {
            v.navigate_thread(ws(), mid("C1", ROOT), None, w, cx)
        });
        cx.run_until_parked();
        assert_eq!(
            contents(&view, cx),
            [format!("C1 {}", thread_label()), "C2".to_string()]
        );
        assert_eq!(focused_pane(&view, cx), Some(0));
    }

    #[gpui::test]
    async fn from_a_notification(cx: &mut TestAppContext) {
        let (_dir, view, p, shown, cx) = window_with(cx);
        open(&view, "D1", cx);
        split_with(&view, "C2", cx);
        post(&p, "D1", "1700000200.000000", cx);
        assert_eq!(shown.count(), 1);
        let clicked = tag(&shown.0.borrow()[0]);
        assert!(cx.update(|_, cx| Notifications::handle_response(&clicked, cx)));
        cx.run_until_parked();
        assert_eq!(contents(&view, cx), ["D1", "C2"]);
        assert_eq!(focused_pane(&view, cx), Some(0));
    }

    #[gpui::test]
    async fn from_the_next_unread(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        split_with(&view, "C2", cx);
        post(&p, "C1", "1700000200.000000", cx);
        assert!(unread(&view, "C1", cx));
        keys(cx, NEXT_UNREAD);
        found(&view, cx);
    }
}

/// Nothing is read, and nothing silenced, but in the focused pane.
mod read_state {
    use super::*;

    /// A message for D1, shown without the focus: unread, with its notification.
    #[track_caller]
    fn stays_unread(
        view: &Entity<RootView>,
        p: &FakeProvider,
        shown: &Shown,
        cx: &mut VisualTestContext,
    ) {
        post(p, "D1", "1700000200.000000", cx);
        assert!(unread(view, "D1", cx), "read by itself");
        assert_eq!(shown.count(), 1, "the notification comes");
    }

    #[gpui::test]
    async fn the_focused_pane_is_read(cx: &mut TestAppContext) {
        let (_dir, view, p, shown, cx) = window_with(cx);
        open(&view, "D1", cx);
        post(&p, "D1", "1700000200.000000", cx);
        assert!(!unread(&view, "D1", cx));
        assert_eq!(shown.count(), 0);
    }

    #[gpui::test]
    async fn an_empty_pane_has_the_focus(cx: &mut TestAppContext) {
        let (_dir, view, p, shown, cx) = window_with(cx);
        open(&view, "D1", cx);
        split_empty(cx);
        assert_eq!(contents(&view, cx), ["D1", "empty"]);
        stays_unread(&view, &p, &shown, cx);
        // Back in its pane, at the bottom, it is read.
        keys(cx, FOCUS_LEFT);
        assert!(!unread(&view, "D1", cx));
    }

    #[gpui::test]
    async fn a_thread_has_the_focus(cx: &mut TestAppContext) {
        let (_dir, view, p, shown, cx) = window_with(cx);
        let mut root = msg("D1", "1700000150.000000", "zebra plans");
        root.author = Some(uid("u1"));
        root.reply_count = 2;
        p.add_message(root);
        open(&view, "D1", cx);
        split_empty(cx);
        view.update_in(cx, |v, w, cx| {
            v.navigate_thread(ws(), mid("D1", "1700000150.000000"), None, w, cx)
        });
        cx.run_until_parked();
        assert_eq!(contents(&view, cx), ["D1", "thread:D1/1700000150.000000"]);
        stays_unread(&view, &p, &shown, cx);
    }

    #[gpui::test]
    async fn a_screen_has_the_focus(cx: &mut TestAppContext) {
        let (_dir, view, p, shown, cx) = window_with(cx);
        open(&view, "D1", cx);
        keys(cx, SPLIT_RIGHT);
        pick(cx, "Scheduled");
        assert_eq!(contents(&view, cx), ["D1", "screen:Scheduled"]);
        stays_unread(&view, &p, &shown, cx);
    }

    #[gpui::test]
    async fn another_conversation_has_the_focus(cx: &mut TestAppContext) {
        let (_dir, view, p, shown, cx) = window_with(cx);
        open(&view, "D1", cx);
        split_with(&view, "C2", cx);
        stays_unread(&view, &p, &shown, cx);
    }

    #[gpui::test]
    async fn another_app_is_in_front_of_an_empty_pane(cx: &mut TestAppContext) {
        let (_dir, view, p, shown, cx) = window_with(cx);
        open(&view, "D1", cx);
        split_empty(cx);
        cx.deactivate_window();
        cx.run_until_parked();
        stays_unread(&view, &p, &shown, cx);
        // The window is back, but its focus is still in the empty pane.
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert!(unread(&view, "D1", cx));
    }

    #[gpui::test]
    async fn another_app_is_in_front_of_the_focused_pane(cx: &mut TestAppContext) {
        let (_dir, view, p, shown, cx) = window_with(cx);
        split_with(&view, "D1", cx);
        cx.deactivate_window();
        cx.run_until_parked();
        stays_unread(&view, &p, &shown, cx);
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert!(!unread(&view, "D1", cx));
    }
}

/// Moving the focus, splitting and closing read nothing by themselves.
mod moving_reads_nothing {
    use super::*;

    const NEW: &str = "1700000200.000000";

    /// What the provider was told about the read state of `c`.
    fn marks(p: &FakeProvider, c: &str) -> usize {
        p.calls()
            .iter()
            .filter(|call| matches!(call, Call::MarkRead { conversation, .. } if *conversation == cid(c)))
            .count()
    }

    /// C1, D1 and C2 side by side, with the focus in C2.
    fn three(view: &Entity<RootView>, cx: &mut VisualTestContext) {
        cx.simulate_resize(gpui::size(gpui::px(2400.0), gpui::px(1400.0)));
        split_with(view, "D1", cx);
        split_with(view, "C2", cx);
        assert_eq!(contents(view, cx), ["C1", "D1", "C2"]);
    }

    fn mark_unread(view: &Entity<RootView>, c: &str, cx: &mut VisualTestContext) {
        session(view, cx).update(cx, |s, cx| s.mark_unread(mid(c, NEW), cx));
        cx.run_until_parked();
        assert!(unread(view, c, cx));
    }

    #[gpui::test]
    async fn in_a_pane_that_was_not_visited(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        three(&view, cx);
        post(&p, "C1", NEW, cx);
        let before = marks(&p, "C1");
        keys(cx, FOCUS_LEFT);
        assert_eq!(selected(&view, cx), Some(cid("D1")));
        assert!(unread(&view, "C1", cx));
        assert_eq!(marks(&p, "C1"), before);
        // Closing the pane in the middle does not go near it either.
        keys(cx, FOCUS_RIGHT);
        keys(cx, CLOSE);
        assert_eq!(contents(&view, cx), ["C1", "D1"]);
        assert!(unread(&view, "C1", cx));
        assert_eq!(marks(&p, "C1"), before);
    }

    #[gpui::test]
    async fn marked_unread_and_left(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        split_with(&view, "C2", cx);
        post(&p, "C2", NEW, cx);
        mark_unread(&view, "C2", cx);
        let before = marks(&p, "C2");
        keys(cx, FOCUS_LEFT);
        assert_eq!(selected(&view, cx), Some(cid("C1")));
        assert!(unread(&view, "C2", cx), "leaving clears the mark");
        keys(cx, FOCUS_RIGHT);
        assert_eq!(selected(&view, cx), Some(cid("C2")));
        assert!(unread(&view, "C2", cx), "coming back clears the mark");
        assert_eq!(marks(&p, "C2"), before);
        // Opening it does read it.
        open(&view, "C2", cx);
        assert!(!unread(&view, "C2", cx));
    }

    #[gpui::test]
    async fn scrolled_up_and_left(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        split_with(&view, "C2", cx);
        session(&view, cx).update(cx, |s, cx| s.focus(cid("C2"), false, true, cx));
        post(&p, "C2", NEW, cx);
        assert!(unread(&view, "C2", cx));
        let before = marks(&p, "C2");
        keys(cx, FOCUS_LEFT);
        assert!(unread(&view, "C2", cx));
        assert_eq!(marks(&p, "C2"), before);
    }

    #[gpui::test]
    async fn between_empty_panes(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        cx.simulate_resize(gpui::size(gpui::px(2400.0), gpui::px(1400.0)));
        split_with(&view, "D1", cx);
        split_empty(cx);
        keys(cx, SPLIT_DOWN);
        keys(cx, "escape");
        assert_eq!(contents(&view, cx), ["C1", "D1", "empty", "empty"]);
        post(&p, "C1", NEW, cx);
        post(&p, "D1", NEW, cx);
        let before = (marks(&p, "C1"), marks(&p, "D1"));
        keys(cx, FOCUS_UP);
        assert_eq!(focused_pane(&view, cx), Some(2));
        assert!(unread(&view, "C1", cx));
        assert!(unread(&view, "D1", cx));
        assert_eq!((marks(&p, "C1"), marks(&p, "D1")), before);
    }

    #[gpui::test]
    async fn on_a_split(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        open(&view, "D1", cx);
        post(&p, "D1", NEW, cx);
        mark_unread(&view, "D1", cx);
        let before = marks(&p, "D1");
        split_empty(cx);
        assert_eq!(contents(&view, cx), ["D1", "empty"]);
        assert!(unread(&view, "D1", cx));
        // Nor on the way back, or when the empty pane closes.
        keys(cx, CLOSE);
        assert_eq!(contents(&view, cx), ["D1"]);
        assert!(unread(&view, "D1", cx));
        assert_eq!(marks(&p, "D1"), before);
    }

    #[gpui::test]
    async fn with_another_app_in_front(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        three(&view, cx);
        cx.deactivate_window();
        cx.run_until_parked();
        post(&p, "C1", NEW, cx);
        post(&p, "D1", NEW, cx);
        let before = (marks(&p, "C1"), marks(&p, "D1"));
        keys(cx, FOCUS_LEFT);
        assert_eq!(selected(&view, cx), Some(cid("D1")));
        assert!(unread(&view, "C1", cx));
        assert!(unread(&view, "D1", cx), "nobody looks at the window");
        keys(cx, CLOSE);
        assert_eq!(pane_count(&view, cx), 2);
        assert!(unread(&view, "C1", cx));
        assert_eq!((marks(&p, "C1"), marks(&p, "D1")), before);
    }

    /// The conversation shown next is in another pane: only the focus moves.
    #[gpui::test]
    async fn when_the_focused_one_is_archived(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        three(&view, cx);
        cx.deactivate_window();
        cx.run_until_parked();
        post(&p, "C1", NEW, cx);
        post(&p, "D1", NEW, cx);
        let before = (marks(&p, "C1"), marks(&p, "D1"));
        push(&p, archived("C2"), cx);
        assert_eq!(contents(&view, cx), ["C1", "D1", "empty"]);
        assert!(matches!(focused_pane(&view, cx), Some(0 | 1)));
        assert!(unread(&view, "C1", cx));
        assert!(unread(&view, "D1", cx));
        assert_eq!((marks(&p, "C1"), marks(&p, "D1")), before);
    }
}

/// A conversation is held for its pane only while the pane shows it.
mod held {
    use super::*;

    #[gpui::test]
    async fn switching_a_pane_leaves_nothing_behind(cx: &mut TestAppContext) {
        let more = MAX_HELD_WINDOWS + 10;
        let (_dir, view, _, _, cx) = window_on(Arc::default(), more, cx);
        split_with(&view, "C2", cx);
        for i in 0..more {
            open(&view, &format!("M{i}"), cx);
            // Each one is left for a moment, so it is held for its pane.
            keys(cx, FOCUS_LEFT);
            keys(cx, FOCUS_RIGHT);
        }
        assert_eq!(
            contents(&view, cx),
            ["C1".to_string(), format!("M{}", more - 1)]
        );
        let held = session(&view, cx).read_with(cx, |s, _| s.state().windows.len());
        assert!(held <= MAX_HELD_WINDOWS, "{held} windows held");
    }

    #[gpui::test]
    async fn closing_a_pane_leaves_the_pop_out_its_own(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        split_with(&view, "C2", cx);
        let s = session(&view, cx);
        // As a pop-out of C2 does.
        s.update(cx, |s, cx| s.open_unfocused(cid("C2"), cx));
        keys(cx, FOCUS_LEFT);
        keys(cx, FOCUS_RIGHT);
        keys(cx, CLOSE);
        assert_eq!(contents(&view, cx), ["C1"]);
        assert!(s.read_with(cx, |s, _| s.state().popout_marker(&cid("C2")).is_some()));
    }

    /// The order the store keeps conversations by.
    #[gpui::test]
    async fn moving_the_focus_counts_as_opening_only_where_it_goes(cx: &mut TestAppContext) {
        let store = Arc::new(MemoryStore::default());
        let (_dir, view, _, _, cx) = window_on(store.clone(), 0, cx);
        cx.simulate_resize(gpui::size(gpui::px(2400.0), gpui::px(1400.0)));
        split_with(&view, "D1", cx);
        split_with(&view, "C2", cx);
        assert_eq!(store.opened_order(&ws()), [cid("C1"), cid("D1"), cid("C2")]);
        keys(cx, FOCUS_LEFT);
        assert_eq!(selected(&view, cx), Some(cid("D1")));
        assert_eq!(store.opened_order(&ws()), [cid("C1"), cid("C2"), cid("D1")]);
    }
}

/// The last pane is empty: no conversation is highlighted in the sidebar.
#[gpui::test]
async fn closing_down_to_an_empty_pane_clears_the_highlight(cx: &mut TestAppContext) {
    let (_dir, view, cx) = window(cx);
    let highlighted = |view: &Entity<RootView>, cx: &mut VisualTestContext| {
        view.read_with(cx, |v, cx| {
            v.sidebar().unwrap().read(cx).selected_row().cloned()
        })
    };
    split_empty(cx);
    keys(cx, FOCUS_LEFT);
    assert_eq!(highlighted(&view, cx), Some(cid("C1")));
    keys(cx, CLOSE);
    assert_eq!(contents(&view, cx), ["empty"]);
    assert_eq!(highlighted(&view, cx), None);
    // The same conversation opens in it again.
    open(&view, "C1", cx);
    assert_eq!(contents(&view, cx), ["C1"]);
    assert_eq!(highlighted(&view, cx), Some(cid("C1")));
}

/// A draft changed elsewhere reaches every pane that shows it.
mod drafts {
    use super::*;

    /// C1 with the stored draft "old words" on the left, C2 focused.
    fn beside(view: &Entity<RootView>, cx: &mut VisualTestContext) {
        set_draft(view, draft_key("C1", None), "old words", cx);
        assert_eq!(composer_text(view, cx), "old words");
        split_with(view, "C2", cx);
    }

    #[gpui::test]
    async fn a_deleted_one_does_not_come_back(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        beside(&view, cx);
        session(&view, cx).update(cx, |s, cx| {
            DraftsSource::delete_draft(s, draft_key("C1", None), cx)
        });
        cx.run_until_parked();
        keys(cx, FOCUS_LEFT);
        assert_eq!(composer_text(&view, cx), "");
        keys(cx, CLOSE);
        assert_eq!(draft(&view, draft_key("C1", None), cx), None);
    }

    #[gpui::test]
    async fn a_newer_one_from_another_device_is_kept(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        beside(&view, cx);
        push(
            &p,
            ProviderEvent::DraftChanged {
                key: draft_key("C1", None),
                text: Some(Arc::from("from the phone")),
                updated: LATER,
            },
            cx,
        );
        keys(cx, FOCUS_LEFT);
        assert_eq!(composer_text(&view, cx), "from the phone");
        keys(cx, CLOSE);
        assert_eq!(
            draft(&view, draft_key("C1", None), cx).as_deref(),
            Some("from the phone")
        );
    }

    #[gpui::test]
    async fn a_late_editor_reaches_its_pane(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        beside(&view, cx);
        session(&view, cx).update(cx, |s, cx| {
            let park = s.park_editor(&cid("C1"), None, cx);
            s.late_editor_draft(
                cid("C1"),
                None,
                park,
                ComposedText::plain("old words"),
                ComposedText::plain("edited words"),
                cx,
            )
        });
        cx.run_until_parked();
        keys(cx, FOCUS_LEFT);
        assert_eq!(composer_text(&view, cx), "edited words");
        keys(cx, CLOSE);
        assert_eq!(
            draft(&view, draft_key("C1", None), cx).as_deref(),
            Some("edited words")
        );
    }

    #[gpui::test]
    async fn a_thread_beside_takes_its_change(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        let key = draft_key("C1", Some(ROOT));
        view.update_in(cx, |v, w, cx| {
            v.navigate_thread(ws(), mid("C1", ROOT), None, w, cx)
        });
        cx.run_until_parked();
        set_draft(&view, key.clone(), "old reply", cx);
        let composer = view.read_with(cx, |v, cx| {
            v.thread_panel(cx).unwrap().read(cx).composer().clone()
        });
        let text =
            |cx: &mut VisualTestContext| composer.read_with(cx, |c, cx| c.text(cx).to_string());
        assert_eq!(text(cx), "old reply");
        split_with(&view, "C2", cx);
        push(
            &p,
            ProviderEvent::DraftChanged {
                key: key.clone(),
                text: Some(Arc::from("reply from the phone")),
                updated: LATER,
            },
            cx,
        );
        assert_eq!(text(cx), "reply from the phone");
        session(&view, cx).update(cx, |s, cx| DraftsSource::delete_draft(s, key, cx));
        cx.run_until_parked();
        assert_eq!(text(cx), "");
    }

    #[gpui::test]
    async fn quitting_saves_the_text_of_every_pane(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        type_text(&view, "half a thought", cx);
        split_with(&view, "C2", cx);
        view.update(cx, |v, cx| v.save_drafts(cx)).detach();
        cx.run_until_parked();
        assert_eq!(
            draft(&view, draft_key("C1", None), cx).as_deref(),
            Some("half a thought")
        );
    }
}

/// A conversation that is gone leaves its pane, focused or not.
mod gone {
    use super::*;

    #[gpui::test]
    async fn archived_in_the_other_pane(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        split_with(&view, "C2", cx);
        push(&p, archived("C1"), cx);
        assert_eq!(contents(&view, cx), ["empty", "C2"]);
        assert_eq!(focused_pane(&view, cx), Some(1));
    }

    #[gpui::test]
    async fn left_in_the_other_pane(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        split_with(&view, "C2", cx);
        push(&p, left("C1"), cx);
        assert_eq!(contents(&view, cx), ["empty", "C2"]);
        assert_eq!(focused_pane(&view, cx), Some(1));
        // The pane is a real empty one: it takes the next conversation.
        keys(cx, FOCUS_LEFT);
        open(&view, "D1", cx);
        assert_eq!(contents(&view, cx), ["D1", "C2"]);
    }

    #[gpui::test]
    async fn deleted_in_the_other_pane(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        split_with(&view, "C2", cx);
        p.remove_conversation(&cid("C1"));
        let s = session(&view, cx);
        s.update(cx, |s, cx| s.retry_bootstrap(cx));
        cx.run_until_parked();
        assert!(s.read_with(cx, |s, _| !s.state().conversations.contains_key(&cid("C1"))));
        assert_eq!(contents(&view, cx), ["empty", "C2"]);
        assert_eq!(focused_pane(&view, cx), Some(1));
    }

    #[gpui::test]
    async fn an_empty_focused_pane_stays_empty(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        split_empty(cx);
        push(&p, archived("C1"), cx);
        assert_eq!(contents(&view, cx), ["empty", "empty"]);
        assert_eq!(focused_pane(&view, cx), Some(1));
        open(&view, "C2", cx);
        assert_eq!(contents(&view, cx), ["empty", "C2"]);
    }

    /// The next conversation is on screen already: its pane takes the focus.
    #[gpui::test]
    async fn the_focused_one_does_not_double_the_next(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        cx.simulate_resize(gpui::size(gpui::px(2400.0), gpui::px(1400.0)));
        split_with(&view, "D1", cx);
        split_with(&view, "C2", cx);
        assert_eq!(contents(&view, cx), ["C1", "D1", "C2"]);
        push(&p, archived("C2"), cx);
        assert_eq!(contents(&view, cx), ["C1", "D1", "empty"]);
        assert!(matches!(focused_pane(&view, cx), Some(0 | 1)));
    }

    #[gpui::test]
    async fn what_was_typed_is_kept(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        type_text(&view, "half a thought", cx);
        split_with(&view, "C2", cx);
        push(&p, archived("C1"), cx);
        assert_eq!(contents(&view, cx), ["empty", "C2"]);
        assert_eq!(
            draft(&view, draft_key("C1", None), cx).as_deref(),
            Some("half a thought")
        );
    }

    /// As on a switch of conversation: the edit goes, the draft behind it stays.
    #[gpui::test]
    async fn an_edit_ends_with_its_pane(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        type_text(&view, "half a thought", cx);
        split_with(&view, "C2", cx);
        keys(cx, FOCUS_LEFT);
        let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
        composer.update(cx, |c, cx| {
            c.begin_edit(mid("C1", ROOT), "pelican plans, edited".into(), cx)
        });
        keys(cx, CLOSE);
        assert_eq!(contents(&view, cx), ["C2"]);
        assert_eq!(
            draft(&view, draft_key("C1", None), cx).as_deref(),
            Some("half a thought")
        );
    }
}

/// All unreads and its like cover the panes: their keys leave them alone.
#[gpui::test]
async fn the_pane_keys_leave_hidden_panes_alone(cx: &mut TestAppContext) {
    let (_dir, view, cx) = window(cx);
    split_with(&view, "C2", cx);
    view.update_in(cx, |v, w, cx| {
        v.open_aggregate(AggregateKind::Unreads, w, cx)
    });
    cx.run_until_parked();
    keys(cx, FOCUS_LEFT);
    assert_eq!(selected(&view, cx), Some(cid("C2")));
    keys(cx, CLOSE);
    assert_eq!(contents(&view, cx), ["C1", "C2"]);
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
    assert_eq!(
        view.read_with(cx, |v, _| v.aggregate_kind()),
        Some(AggregateKind::Unreads)
    );
}

#[gpui::test]
async fn a_late_canvas_reaches_the_pane_that_asked(cx: &mut TestAppContext) {
    let (_dir, view, cx) = window(cx);
    split_with(&view, "C2", cx);
    view.update(cx, |v, cx| {
        let session = v.session().cloned().unwrap();
        v.set_canvas(
            session,
            cid("C1"),
            Some(domain::FileId(Arc::from("F9"))),
            cx,
        )
    });
    keys(cx, FOCUS_LEFT);
    view.update_in(cx, |v, w, cx| v.show_tab(ConversationTab::Canvas, w, cx));
    assert_eq!(
        view.read_with(cx, |v, cx| v.conversation_tab(cx)),
        ConversationTab::Canvas
    );
}

/// What opens goes to the focused pane (T5): per-pane history and ⌘Enter.
mod routing {
    use super::*;

    const CONFIRM_IN_SPLIT: &str = if MAC { "cmd-enter" } else { "ctrl-enter" };

    /// Opens the switcher and takes the first match of `query` in a new pane.
    fn pick_in_split(cx: &mut VisualTestContext, query: &str) {
        keys(cx, SWITCHER);
        cx.simulate_input(query);
        cx.run_until_parked();
        keys(cx, CONFIRM_IN_SPLIT);
    }

    #[gpui::test]
    async fn the_sidebar_opens_in_the_focused_pane_only(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        split_with(&view, "C2", cx);
        session(&view, cx).update(cx, |s, cx| SidebarSource::open(s, cid("D1"), cx));
        cx.run_until_parked();
        assert_eq!(contents(&view, cx), ["C1", "D1"]);
        assert_eq!(focused_pane(&view, cx), Some(1));
    }

    #[gpui::test]
    async fn back_and_forward_stay_in_their_pane(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        split_with(&view, "C2", cx);
        open(&view, "D1", cx);
        keys(cx, FOCUS_LEFT);
        // The left pane only ever showed C1: nothing to go back to.
        keys(cx, BACK);
        assert_eq!(contents(&view, cx), ["C1", "D1"]);
        assert_eq!(focused_pane(&view, cx), Some(0));
        keys(cx, FOCUS_RIGHT);
        keys(cx, BACK);
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
        assert_eq!(focused_pane(&view, cx), Some(1));
        keys(cx, FORWARD);
        assert_eq!(contents(&view, cx), ["C1", "D1"]);
        assert_eq!(focused_pane(&view, cx), Some(1));
    }

    #[gpui::test]
    async fn a_new_pane_has_no_history(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        open(&view, "D1", cx);
        split_empty(cx);
        keys(cx, BACK);
        assert_eq!(contents(&view, cx), ["D1", "empty"]);
    }

    /// C2 on the left, and the focused right pane on D1 after `first` and C2.
    fn shown_elsewhere<'a>(
        first: &str,
        cx: &'a mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        Entity<RootView>,
        &'a mut VisualTestContext,
    ) {
        let (dir, view, _, _, cx) = window_on(Arc::new(MemoryStore::default()), 1, cx);
        split_with(&view, first, cx);
        if first != "C2" {
            open(&view, "C2", cx);
        }
        open(&view, "D1", cx);
        keys(cx, FOCUS_LEFT);
        open(&view, "C2", cx);
        keys(cx, FOCUS_RIGHT);
        assert_eq!(contents(&view, cx), ["C2", "D1"]);
        (dir, view, cx)
    }

    #[gpui::test]
    async fn back_and_forward_skip_what_another_pane_shows(cx: &mut TestAppContext) {
        let (_dir, view, cx) = shown_elsewhere("M0", cx);
        keys(cx, BACK);
        assert_eq!(contents(&view, cx), ["C2", "M0"]);
        assert_eq!(focused_pane(&view, cx), Some(1));
        keys(cx, FORWARD);
        assert_eq!(contents(&view, cx), ["C2", "D1"]);
        assert_eq!(focused_pane(&view, cx), Some(1));
    }

    #[gpui::test]
    async fn moving_the_focus_keeps_the_pane_history(cx: &mut TestAppContext) {
        let (_dir, view, cx) = shown_elsewhere("M0", cx);
        keys(cx, BACK);
        keys(cx, FOCUS_LEFT);
        keys(cx, FOCUS_RIGHT);
        keys(cx, FORWARD);
        assert_eq!(contents(&view, cx), ["C2", "D1"]);
        keys(cx, BACK);
        assert_eq!(contents(&view, cx), ["C2", "M0"]);
        assert_eq!(focused_pane(&view, cx), Some(1));
    }

    #[gpui::test]
    async fn back_is_disabled_when_only_another_pane_has_it(cx: &mut TestAppContext) {
        let (_dir, view, cx) = shown_elsewhere("C2", cx);
        assert!(!view.update(cx, |v, cx| v.titlebar_actions(cx)).can_back);
        keys(cx, BACK);
        assert_eq!(contents(&view, cx), ["C2", "D1"]);
        assert_eq!(focused_pane(&view, cx), Some(1));
        // The entry is still there once the other pane shows something else.
        keys(cx, FOCUS_LEFT);
        open(&view, "C1", cx);
        keys(cx, FOCUS_RIGHT);
        keys(cx, BACK);
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
    }

    /// The right pane's history is D1, C2, D1, and the left pane shows C2.
    fn twice_on_d1(
        cx: &mut TestAppContext,
    ) -> (tempfile::TempDir, Entity<RootView>, &mut VisualTestContext) {
        let (dir, view, cx) = window(cx);
        split_with(&view, "D1", cx);
        open(&view, "C2", cx);
        open(&view, "D1", cx);
        keys(cx, FOCUS_LEFT);
        open(&view, "C2", cx);
        keys(cx, FOCUS_RIGHT);
        assert_eq!(contents(&view, cx), ["C2", "D1"]);
        (dir, view, cx)
    }

    /// Whether the Back and Forward buttons are enabled. On macOS the menu
    /// items must agree: the menu bar, which only macOS has, disables an item
    /// whose action no view in the focus path handles.
    fn back_forward(view: &Entity<RootView>, cx: &mut VisualTestContext) -> (bool, bool) {
        let bar = view.update(cx, |v, cx| v.titlebar_actions(cx));
        let buttons = (bar.can_back, bar.can_forward);
        if cfg!(target_os = "macos") {
            let menu = cx.update(|window, cx| {
                (
                    window.is_action_available(&components::GoBack, cx),
                    window.is_action_available(&components::GoForward, cx),
                )
            });
            assert_eq!(menu, buttons, "the menu items follow the buttons");
        }
        buttons
    }

    #[gpui::test]
    async fn back_never_lands_on_the_conversation_shown_now(cx: &mut TestAppContext) {
        let (_dir, view, cx) = twice_on_d1(cx);
        assert_eq!(back_forward(&view, cx), (false, false));
        keys(cx, BACK);
        // The press did nothing and kept the place: once C2 is free, Back
        // goes to it.
        keys(cx, FOCUS_LEFT);
        open(&view, "C1", cx);
        keys(cx, FOCUS_RIGHT);
        keys(cx, BACK);
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
    }

    #[gpui::test]
    async fn forward_never_lands_on_the_conversation_shown_now(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        split_with(&view, "D1", cx);
        open(&view, "C2", cx);
        open(&view, "D1", cx);
        keys(cx, BACK);
        keys(cx, BACK);
        assert_eq!(contents(&view, cx), ["C1", "D1"]);
        keys(cx, FOCUS_LEFT);
        open(&view, "C2", cx);
        keys(cx, FOCUS_RIGHT);
        assert_eq!(back_forward(&view, cx), (false, false));
        keys(cx, FORWARD);
        keys(cx, FOCUS_LEFT);
        open(&view, "C1", cx);
        keys(cx, FOCUS_RIGHT);
        keys(cx, FORWARD);
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
    }

    #[gpui::test]
    async fn the_menu_items_follow_the_buttons(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        assert_eq!(back_forward(&view, cx), (false, false));
        open(&view, "D1", cx);
        assert_eq!(back_forward(&view, cx), (true, false));
        keys(cx, BACK);
        assert_eq!(back_forward(&view, cx), (false, true));
        // And with entries another pane shows.
        keys(cx, FORWARD);
        split_with(&view, "C1", cx);
        assert_eq!(back_forward(&view, cx), (false, false));
    }

    #[gpui::test]
    async fn back_stays_enabled_over_a_screen(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        keys(cx, SWITCHER);
        pick(cx, "Scheduled");
        assert!(view.read_with(cx, |v, cx| v.collection_open(cx)));
        assert_eq!(back_forward(&view, cx), (true, false));
        keys(cx, BACK);
        assert!(!view.read_with(cx, |v, cx| v.collection_open(cx)));
    }

    #[gpui::test]
    async fn confirm_in_split_from_an_empty_pane_fills_it(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        split_empty(cx);
        pick_in_split(cx, "random");
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
        assert_eq!(focused_pane(&view, cx), Some(1));
        assert_eq!(selected(&view, cx), Some(cid("C2")));
    }

    #[gpui::test]
    async fn a_failed_direct_message_leaves_no_empty_pane(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        p.fail_next(Op::OpenDirect, ProviderError::RateLimited);
        pick_in_split(cx, "Bo");
        let said = cx.update(|_, cx| crate::support::toast_title(cx, "shell-dm-failed"));
        assert!(said.is_some(), "the direct message failed");
        assert_eq!(contents(&view, cx), ["C1"]);
        assert_eq!(focused_pane(&view, cx), Some(0));
        assert_eq!(selected(&view, cx), Some(cid("C1")));
    }

    #[gpui::test]
    async fn a_direct_message_failing_under_all_workspaces_leaves_no_empty_pane(
        cx: &mut TestAppContext,
    ) {
        let (_dir, view, p, _, cx) = window_with(cx);
        p.hold(Op::OpenDirect);
        p.fail_next(Op::OpenDirect, ProviderError::RateLimited);
        pick_in_split(cx, "Bo");
        all_scheduled(&view, cx);
        p.release();
        cx.run_until_parked();
        all_scheduled(&view, cx);
        assert_eq!(contents(&view, cx), ["C1"]);
        assert_eq!(focused_pane(&view, cx), Some(0));
        assert_eq!(selected(&view, cx), Some(cid("C1")));
    }

    /// Opens All Scheduled, or closes it when open.
    fn all_scheduled(view: &Entity<RootView>, cx: &mut VisualTestContext) {
        view.update_in(cx, |v, w, cx| {
            v.open_aggregate(AggregateKind::Scheduled, w, cx)
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    async fn each_failed_direct_message_removes_its_own_pane(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        cx.simulate_resize(gpui::size(gpui::px(2400.0), gpui::px(1400.0)));
        p.hold(Op::OpenDirect);
        p.fail_next(Op::OpenDirect, ProviderError::RateLimited);
        p.fail_next(Op::OpenDirect, ProviderError::RateLimited);
        pick_in_split(cx, "Bo");
        keys(cx, FOCUS_LEFT);
        pick_in_split(cx, "Cy");
        assert_eq!(contents(&view, cx), ["C1", "empty", "empty"]);
        p.release();
        cx.run_until_parked();
        assert_eq!(contents(&view, cx), ["C1"]);
    }

    #[gpui::test]
    async fn a_failed_direct_message_keeps_the_open_switcher(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        p.hold(Op::OpenDirect);
        p.fail_next(Op::OpenDirect, ProviderError::RateLimited);
        pick_in_split(cx, "Bo");
        keys(cx, SWITCHER);
        cx.simulate_input("ran");
        cx.run_until_parked();
        p.release();
        cx.run_until_parked();
        assert_eq!(contents(&view, cx), ["C1"]);
        let typed = view.read_with(cx, |v, cx| {
            v.quick_switcher().map(|s| s.read(cx).query().to_string())
        });
        assert_eq!(typed.as_deref(), Some("ran"));
        // The switcher still has the keyboard: the pick opens what was typed.
        keys(cx, "enter");
        assert_eq!(selected(&view, cx), Some(cid("C2")));
    }

    #[gpui::test]
    async fn confirm_in_split_opens_to_the_right(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        pick_in_split(cx, "random");
        assert!(!switcher_open(&view, cx));
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
        assert_eq!(focused_pane(&view, cx), Some(1));
        assert_eq!(selected(&view, cx), Some(cid("C2")));
    }

    #[gpui::test]
    async fn confirm_in_split_focuses_the_pane_that_shows_it(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        split_with(&view, "C2", cx);
        pick_in_split(cx, "general");
        assert!(!switcher_open(&view, cx));
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
        assert_eq!(focused_pane(&view, cx), Some(0));
    }

    #[gpui::test]
    async fn confirm_in_split_is_refused_at_the_cap(cx: &mut TestAppContext) {
        let (_dir, view, _, _, cx) = window_on(Arc::new(MemoryStore::default()), 3, cx);
        cx.simulate_resize(gpui::size(gpui::px(2400.0), gpui::px(1400.0)));
        for (keystroke, c) in [(SPLIT_RIGHT, "C2"), (SPLIT_DOWN, "M0"), (SPLIT_RIGHT, "M1")] {
            keys(cx, keystroke);
            keys(cx, "escape");
            open(&view, c, cx);
        }
        let before = contents(&view, cx);
        assert_eq!(before.len(), 4);
        pick_in_split(cx, "more-2");
        assert_eq!(contents(&view, cx), before);
        assert!(switcher_open(&view, cx), "the pick can still be taken here");
        assert_eq!(toast_titles(cx), ["Pane limit reached (4)"]);
    }

    #[gpui::test]
    async fn confirm_in_split_is_refused_without_room(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        cx.simulate_resize(gpui::size(gpui::px(600.0), gpui::px(700.0)));
        pick_in_split(cx, "random");
        assert_eq!(contents(&view, cx), ["C1"]);
        assert!(switcher_open(&view, cx), "the pick can still be taken here");
        assert_eq!(toast_titles(cx), ["Not enough room to split"]);
    }

    fn toast_titles(cx: &mut VisualTestContext) -> Vec<String> {
        cx.update(|_, cx| {
            components::Toasts::target(cx)
                .map(|s| {
                    let stack = s.read(cx);
                    stack
                        .visible()
                        .iter()
                        .map(|t| t.title.to_string())
                        .collect()
                })
                .unwrap_or_default()
        })
    }
}

const RESIZE_LEFT: &str = if MAC {
    "cmd-alt-shift-left"
} else {
    "ctrl-alt-shift-left"
};
const RESIZE_UP: &str = if MAC {
    "cmd-alt-shift-up"
} else {
    "ctrl-alt-shift-up"
};
const EQUALIZE: &str = if MAC { "cmd-alt-=" } else { "ctrl-alt-=" };
/// The narrowest and the shortest a pane gets, and one arrow step.
const MIN_W: f32 = 320.0;
const MIN_H: f32 = 240.0;
const STEP: f32 = 32.0;

fn resize_window(cx: &mut VisualTestContext, width: f32, height: f32) {
    cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(height)));
    cx.run_until_parked();
}

/// The drawn bounds as `(x, y, width, height)`.
fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> (f32, f32, f32, f32) {
    let b = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    (
        f32::from(b.origin.x),
        f32::from(b.origin.y),
        f32::from(b.size.width),
        f32::from(b.size.height),
    )
}

fn width(cx: &mut VisualTestContext, selector: &'static str) -> f32 {
    bounds(cx, selector).2
}

fn height(cx: &mut VisualTestContext, selector: &'static str) -> f32 {
    bounds(cx, selector).3
}

#[track_caller]
fn about(got: f32, want: f32) {
    assert!((got - want).abs() <= 2.0, "got {got}, want {want}");
}

/// Presses the divider, moves to `(x, y)` in two steps and releases there.
fn drag_divider(cx: &mut VisualTestContext, selector: &'static str, x: f32, y: f32) {
    use gpui::{Modifiers, MouseButton, point, px};
    let from = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
        .center();
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    let to = point(px(x), px(y));
    for p in [point(from.x + px(6.0), from.y + px(6.0)), to] {
        cx.simulate_mouse_move(p, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
    }
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

/// Clicks the divider `count` times in a row, which also focuses it.
fn click_divider(cx: &mut VisualTestContext, selector: &'static str, count: usize) {
    use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent};
    let at = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
        .center();
    for click_count in 1..=count {
        cx.simulate_event(MouseDownEvent {
            position: at,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: at,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count,
        });
    }
    cx.run_until_parked();
}

/// Two panes side by side in a 1400 by 900 window.
fn two_panes(cx: &mut VisualTestContext) {
    resize_window(cx, 1400.0, 900.0);
    split_empty(cx);
}

/// Two columns of two rows: top left, bottom left, top right, bottom right,
/// with the focus on the last.
fn grid(cx: &mut VisualTestContext) {
    two_panes(cx);
    keys(cx, SPLIT_DOWN);
    keys(cx, "escape");
    keys(cx, FOCUS_LEFT);
    keys(cx, SPLIT_DOWN);
    keys(cx, "escape");
    keys(cx, FOCUS_RIGHT);
}

#[gpui::test]
async fn dragging_a_divider_changes_the_ratio_and_stops_at_the_minimum(cx: &mut TestAppContext) {
    let (_dir, _view, cx) = window(cx);
    two_panes(cx);
    let (left, y, _, h) = bounds(cx, "pane-0");
    let total = width(cx, "pane-0") + width(cx, "pane-1");
    let mid = y + h / 2.0;
    drag_divider(cx, "pane-divider-0", left + 400.0, mid);
    about(width(cx, "pane-0"), 400.0);
    drag_divider(cx, "pane-divider-0", 0.0, mid);
    about(width(cx, "pane-0"), MIN_W);
    drag_divider(cx, "pane-divider-0", 1400.0, mid);
    about(width(cx, "pane-1"), MIN_W);
    about(width(cx, "pane-0") + width(cx, "pane-1"), total);
}

#[gpui::test]
async fn keys_on_a_focused_divider_move_it_and_reset_it(cx: &mut TestAppContext) {
    let (_dir, _view, cx) = window(cx);
    two_panes(cx);
    let half = width(cx, "pane-0");
    click_divider(cx, "pane-divider-0", 1);
    keys(cx, "left");
    about(width(cx, "pane-0"), half - STEP);
    keys(cx, "right");
    keys(cx, "right");
    about(width(cx, "pane-0"), half + STEP);
    keys(cx, "home");
    about(width(cx, "pane-0"), MIN_W);
    keys(cx, "end");
    about(width(cx, "pane-1"), MIN_W);
    keys(cx, "enter");
    about(width(cx, "pane-0"), half);
    keys(cx, "left");
    click_divider(cx, "pane-divider-0", 2);
    about(width(cx, "pane-0"), half);
}

#[gpui::test]
async fn the_divider_behind_a_split_first_half_resizes_its_own_column(cx: &mut TestAppContext) {
    let (_dir, _view, cx) = window(cx);
    grid(cx);
    let left = height(cx, "pane-0");
    let (x, top, w, _) = bounds(cx, "pane-2");
    drag_divider(cx, "pane-divider-2", x + w / 2.0, top + 300.0);
    about(height(cx, "pane-2"), 300.0);
    about(height(cx, "pane-0"), left);
    drag_divider(cx, "pane-divider-2", x + w / 2.0, 0.0);
    about(height(cx, "pane-2"), MIN_H);
}

#[gpui::test]
async fn the_resize_keys_move_the_nearest_divider_from_inside_a_pane(cx: &mut TestAppContext) {
    let (_dir, view, cx) = window(cx);
    grid(cx);
    assert_eq!(focused_pane(&view, cx), Some(3));
    let (top, bottom) = (height(cx, "pane-2"), height(cx, "pane-3"));
    let (left, column) = (height(cx, "pane-0"), width(cx, "pane-0"));
    keys(cx, RESIZE_UP);
    about(height(cx, "pane-2"), top - STEP);
    about(height(cx, "pane-3"), bottom + STEP);
    about(height(cx, "pane-0"), left);
    keys(cx, RESIZE_LEFT);
    about(width(cx, "pane-0"), column - STEP);
    assert_eq!(focused_pane(&view, cx), Some(3));
}

#[gpui::test]
async fn equalize_puts_every_divider_back_in_the_middle(cx: &mut TestAppContext) {
    let (_dir, _view, cx) = window(cx);
    grid(cx);
    let (w, h) = (width(cx, "pane-0"), height(cx, "pane-0"));
    keys(cx, RESIZE_UP);
    keys(cx, RESIZE_LEFT);
    keys(cx, EQUALIZE);
    about(width(cx, "pane-0"), w);
    about(height(cx, "pane-2"), h);
    about(height(cx, "pane-3"), h);
}

#[gpui::test]
async fn a_window_resize_keeps_the_proportions_within_the_minimums(cx: &mut TestAppContext) {
    let (_dir, _view, cx) = window(cx);
    two_panes(cx);
    let (left, y, _, h) = bounds(cx, "pane-0");
    drag_divider(cx, "pane-divider-0", left + 340.0, y + h / 2.0);
    let total = width(cx, "pane-0") + width(cx, "pane-1");
    let share = width(cx, "pane-0") / total;
    resize_window(cx, 2000.0, 900.0);
    let wide = width(cx, "pane-0") + width(cx, "pane-1");
    about(width(cx, "pane-0"), share * wide);
    resize_window(cx, 1200.0, 900.0);
    about(width(cx, "pane-0"), MIN_W);
    resize_window(cx, 1400.0, 900.0);
    about(width(cx, "pane-0"), 340.0);
}

#[gpui::test]
async fn dividers_stay_in_a_window_under_the_minimums(cx: &mut TestAppContext) {
    let (_dir, _view, cx) = window(cx);
    two_panes(cx);
    resize_window(cx, 900.0, 900.0);
    let (left, y, narrow, h) = bounds(cx, "pane-0");
    assert!(narrow < MIN_W, "{narrow}");
    drag_divider(cx, "pane-divider-0", left + 100.0, y + h / 2.0);
    about(width(cx, "pane-0"), narrow);
    click_divider(cx, "pane-divider-0", 1);
    keys(cx, "left");
    about(width(cx, "pane-0"), narrow);
}

/// Three panes on one axis with the middle one at its minimum, in a window
/// that then shrank: the inner divider is drawn away from its stored ratio.
fn squeezed_three(cx: &mut VisualTestContext) {
    resize_window(cx, 2100.0, 900.0);
    split_empty(cx);
    split_empty(cx);
    let (x, y, _, h) = bounds(cx, "pane-1");
    drag_divider(cx, "pane-divider-1", x + 100.0, y + h / 2.0);
    about(width(cx, "pane-1"), MIN_W);
    resize_window(cx, 1900.0, 900.0);
    about(width(cx, "pane-1"), MIN_W);
}

#[gpui::test]
async fn a_divider_beside_a_squeezed_pane_steps_both_ways(cx: &mut TestAppContext) {
    let (_dir, _view, cx) = window(cx);
    squeezed_three(cx);
    let first = width(cx, "pane-0");
    click_divider(cx, "pane-divider-0", 1);
    keys(cx, "right");
    about(width(cx, "pane-0"), first + STEP);
    about(width(cx, "pane-1"), MIN_W);
    keys(cx, "left");
    about(width(cx, "pane-0"), first);
    keys(cx, "left");
    about(width(cx, "pane-0"), first - STEP);
    about(width(cx, "pane-1"), MIN_W);
}

#[gpui::test]
async fn a_divider_beside_a_squeezed_pane_drags_both_ways(cx: &mut TestAppContext) {
    let (_dir, _view, cx) = window(cx);
    squeezed_three(cx);
    let (left, y, first, h) = bounds(cx, "pane-0");
    let mid = y + h / 2.0;
    drag_divider(cx, "pane-divider-0", left + first + 100.0, mid);
    about(width(cx, "pane-0"), first + 100.0);
    drag_divider(cx, "pane-divider-0", left + first - 100.0, mid);
    about(width(cx, "pane-0"), first - 100.0);
    about(width(cx, "pane-1"), MIN_W);
}

/// Presses the divider, pushes the pointer `by` in two steps, both the same
/// way, and releases.
fn push_divider(cx: &mut VisualTestContext, selector: &'static str, by: f32) {
    use gpui::{Modifiers, MouseButton, point, px};
    let from = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
        .center();
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    let to = point(from.x + px(by), from.y);
    for p in [point(from.x + px(by / 2.0), from.y), to] {
        cx.simulate_mouse_move(p, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
    }
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

/// Sets the left of two panes to `left` wide, or to all but `-left`, then
/// shrinks the window until a pane is held at its minimum, pushes further
/// into that limit with `press` and grows the window back.
fn press_into_the_limit(cx: &mut VisualTestContext, left: f32, press: fn(&mut VisualTestContext)) {
    resize_window(cx, 1400.0, 900.0);
    let (x, y, _, h) = bounds(cx, "pane-0");
    let total = width(cx, "pane-0") + width(cx, "pane-1");
    let want = if left > 0.0 { left } else { total + left };
    drag_divider(cx, "pane-divider-0", x + want, y + h / 2.0);
    about(width(cx, "pane-0"), want);
    resize_window(cx, 1400.0 - total + 700.0, 900.0);
    let held = if left > 0.0 { "pane-0" } else { "pane-1" };
    about(width(cx, held), MIN_W);
    press(cx);
    about(width(cx, held), MIN_W);
    resize_window(cx, 1400.0, 900.0);
    about(width(cx, "pane-0"), want);
    about(width(cx, "pane-1"), total - want);
}

#[gpui::test]
async fn an_arrow_into_the_limit_keeps_the_proportions(cx: &mut TestAppContext) {
    let (_dir, _view, cx) = window(cx);
    two_panes(cx);
    press_into_the_limit(cx, 400.0, |cx| {
        click_divider(cx, "pane-divider-0", 1);
        keys(cx, "left");
    });
    press_into_the_limit(cx, -400.0, |cx| {
        click_divider(cx, "pane-divider-0", 1);
        keys(cx, "right");
    });
}

#[gpui::test]
async fn a_drag_into_the_limit_keeps_the_proportions(cx: &mut TestAppContext) {
    let (_dir, _view, cx) = window(cx);
    two_panes(cx);
    press_into_the_limit(cx, 400.0, |cx| push_divider(cx, "pane-divider-0", -60.0));
    press_into_the_limit(cx, -400.0, |cx| push_divider(cx, "pane-divider-0", 60.0));
}

#[gpui::test]
async fn a_reset_where_the_middle_does_not_fit_is_remembered(cx: &mut TestAppContext) {
    let (_dir, _view, cx) = window(cx);
    resize_window(cx, 2100.0, 900.0);
    split_empty(cx);
    split_empty(cx);
    let (x, y, _, h) = bounds(cx, "pane-0");
    let total = width(cx, "pane-0") + width(cx, "pane-1") + width(cx, "pane-2");
    drag_divider(cx, "pane-divider-0", x + 400.0, y + h / 2.0);
    about(width(cx, "pane-0"), 400.0);
    resize_window(cx, 2100.0 - total + 1100.0, 900.0);
    click_divider(cx, "pane-divider-0", 1);
    keys(cx, "enter");
    // As near the middle as the two panes on the right allow.
    about(width(cx, "pane-0"), 1100.0 - 2.0 * MIN_W);
    resize_window(cx, 2100.0, 900.0);
    about(width(cx, "pane-0"), total / 2.0);
}

#[gpui::test]
async fn a_divider_reports_a_value_inside_its_range(cx: &mut TestAppContext) {
    let (_dir, _view, cx) = window(cx);
    squeezed_three(cx);
    cx.simulate_accessibility_activation();
    cx.update(|w, _| w.refresh());
    cx.run_until_parked();
    let json = cx
        .update(|w, _| w.debug_a11y_tree_json())
        .expect("accessibility is active");
    let tree: serde_json::Value = serde_json::from_str(&json).unwrap();
    let splitters: Vec<_> = tree["nodes"]
        .as_object()
        .expect("nodes")
        .values()
        .map(|n| &n["aria"])
        .filter(|n| n["role"] == "Splitter" && n["label"] == "Resize panes")
        .collect();
    assert_eq!(splitters.len(), 2, "{tree:#}");
    for s in splitters {
        let n = |key: &str| s[key].as_f64().unwrap_or_else(|| panic!("no {key}: {s:#}"));
        let value = n("numeric_value");
        assert!(
            n("min_numeric_value") <= value && value <= n("max_numeric_value"),
            "{s:#}"
        );
    }
}

#[gpui::test]
async fn a_split_panel_lets_go_of_its_thread_at_once(cx: &mut TestAppContext) {
    let (_dir, view, cx) = window(cx);
    // Motion on: a split window's panes do not slide their panels.
    cx.update(|_, cx| cx.set_reduce_motion(false));
    split_with(&view, "C1", cx);
    let root = msg("C1", ROOT, "").id;
    view.update_in(cx, |v, w, cx| v.open_thread_panel(root.clone(), w, cx));
    cx.run_until_parked();
    let held = |cx: &mut VisualTestContext| {
        session(&view, cx).read_with(cx, |s, _| s.state().threads.contains_key(&root))
    };
    assert!(held(cx));
    view.update_in(cx, |v, w, cx| v.open_profile_panel(w, cx));
    cx.run_until_parked();
    assert!(!held(cx));
}

/// Whether the session still holds the thread under `ROOT`.
fn thread_held(view: &Entity<RootView>, cx: &mut VisualTestContext) -> bool {
    let root = msg("C1", ROOT, "").id;
    session(view, cx).read_with(cx, |s, _| s.state().threads.contains_key(&root))
}

fn open_thread(view: &Entity<RootView>, cx: &mut VisualTestContext) {
    view.update_in(cx, |v, w, cx| {
        v.open_thread_panel(msg("C1", ROOT, "").id, w, cx)
    });
    cx.run_until_parked();
}

/// What a popped-out window of the same thread does, and undoes on closing.
fn pop_out_thread(view: &Entity<RootView>, open: bool, cx: &mut VisualTestContext) {
    let root = msg("C1", ROOT, "").id;
    session(view, cx).update(cx, |s, cx| {
        if open {
            s.open_thread(root, cx)
        } else {
            s.close_thread(root, cx)
        }
    });
    cx.run_until_parked();
}

/// Run with and without a pop-out: the panel lets go of the thread exactly
/// once, so the pop-out keeps it until it closes too.
fn released_once(
    cx: &mut TestAppContext,
    popped: bool,
    act: fn(&Entity<RootView>, &mut VisualTestContext),
) {
    let (_dir, view, cx) = window(cx);
    // Motion on whatever the host's "Reduce motion" switch says.
    cx.update(|_, cx| {
        components::set_motion(cx, components::Motion::Live);
        cx.set_reduce_motion(false);
    });
    if popped {
        pop_out_thread(&view, true, cx);
    }
    act(&view, cx);
    assert_eq!(thread_held(&view, cx), popped);
    if popped {
        pop_out_thread(&view, false, cx);
        assert!(!thread_held(&view, cx), "no viewer left over");
    }
}

/// The Close button's action, then half of the slide out, then a split.
fn split_mid_slide(view: &Entity<RootView>, cx: &mut VisualTestContext) {
    open_thread(view, cx);
    // Slid in, so that closing has somewhere to slide from.
    cx.executor()
        .advance_clock(themes::metrics::DURATION_BASE * 2);
    cx.dispatch_action(components::ClosePanel);
    cx.run_until_parked();
    cx.executor()
        .advance_clock(themes::metrics::DURATION_FAST / 2);
    assert!(thread_held(view, cx), "still sliding");
    split_empty(cx);
}

fn close_the_pane_of_a_thread(view: &Entity<RootView>, cx: &mut VisualTestContext) {
    split_with(view, "C1", cx);
    open_thread(view, cx);
    assert!(thread_held(view, cx));
    keys(cx, CLOSE);
}

#[gpui::test]
async fn splitting_mid_slide_releases_the_thread(cx: &mut TestAppContext) {
    released_once(cx, false, split_mid_slide);
}

#[gpui::test]
async fn splitting_mid_slide_leaves_a_pop_out_its_thread(cx: &mut TestAppContext) {
    released_once(cx, true, split_mid_slide);
}

#[gpui::test]
async fn closing_a_pane_releases_its_thread(cx: &mut TestAppContext) {
    released_once(cx, false, close_the_pane_of_a_thread);
}

#[gpui::test]
async fn closing_a_pane_leaves_a_pop_out_its_thread(cx: &mut TestAppContext) {
    released_once(cx, true, close_the_pane_of_a_thread);
}

#[gpui::test]
async fn closing_the_only_thing_in_a_pane_leaves_the_keyboard_there(cx: &mut TestAppContext) {
    let (_dir, view, cx) = window(cx);
    split_empty(cx);
    open_thread(&view, cx);
    assert_eq!(focused_pane(&view, cx), Some(1));
    cx.dispatch_action(components::ClosePanel);
    cx.run_until_parked();
    assert_eq!(focused_pane(&view, cx), Some(1));
}

#[gpui::test]
async fn a_reconnect_shows_offline_changes_in_the_pane_without_focus(cx: &mut TestAppContext) {
    let (_dir, view, p, _, cx) = window_on(Arc::new(MemoryStore::default()), 1, cx);
    let history = Arc::new(Mutex::new(vec![
        msg("M0", "1700000001.000000", "before"),
        msg("M0", "1700000002.000000", "doomed"),
        msg("M0", "1700000003.000000", "last"),
    ]));
    let served = history.clone();
    p.add_generated_messages(&cid("M0"), move || served.lock().unwrap().clone());
    open(&view, "M0", cx);
    split_with(&view, "C2", cx);
    let texts = |cx: &mut VisualTestContext| {
        session(&view, cx).read_with(cx, |s, _| {
            s.state().windows[&cid("M0")]
                .messages()
                .iter()
                .map(|m| m.text.to_string())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(texts(cx), ["before", "doomed", "last"]);

    push(&p, ProviderEvent::Disconnected, cx);
    {
        let mut h = history.lock().unwrap();
        // Not the newest: a refetch keeps rows above its page.
        h.remove(1);
        h[0].text = "after".into();
        h[0].edited = Some(ts("1700000004.000000"));
    }
    push(&p, ProviderEvent::Connected { reconnect: true }, cx);
    assert_eq!(texts(cx), ["after", "last"]);
}

/// Threads and screens in panes (PAR-169): where a thread opens, "Open thread
/// in split", "Open in Split" and what a thread pane does.
mod pane_threads {
    use super::*;
    use gpui::{Focusable as _, Modifiers, MouseButton, point, px};

    fn frames(cx: &mut VisualTestContext) {
        for _ in 0..2 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
    }

    #[track_caller]
    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let b = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is drawn"));
        cx.simulate_click(b.center(), Modifiers::none());
        frames(cx);
    }

    #[track_caller]
    fn right_click(cx: &mut VisualTestContext, selector: &'static str) {
        let b = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is drawn"));
        let at = point(b.left() + px(120.0).min(b.size.width / 2.0), b.center().y);
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        frames(cx);
    }

    fn thread_link() -> &'static str {
        format!("thread-open-{ROOT}").leak()
    }

    /// The root message's menu, then "Open thread in split".
    #[track_caller]
    fn open_thread_in_split(cx: &mut VisualTestContext) {
        right_click(cx, format!("timeline-row-{ROOT}").leak());
        click(cx, "message-action-OpenThreadInSplit");
    }

    /// What a screen reader hears about the focused pane.
    fn announced(cx: &mut VisualTestContext) -> String {
        cx.simulate_accessibility_activation();
        frames(cx);
        let json = cx
            .update(|w, _| w.debug_a11y_tree_json())
            .expect("accessibility is active");
        let tree: serde_json::Value = serde_json::from_str(&json).unwrap();
        tree["nodes"]
            .as_object()
            .expect("nodes")
            .values()
            .filter(|n| n["aria"]["role"] == "Status")
            .filter_map(|n| n["aria"]["label"].as_str())
            .find(|label| label.starts_with("Pane "))
            .unwrap_or_default()
            .replace(['\u{2068}', '\u{2069}'], "")
    }

    #[gpui::test]
    async fn a_thread_opens_in_the_panel_of_the_pane_it_was_opened_from(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        resize_window(cx, 2100.0, 900.0);
        split_with(&view, "C2", cx);
        frames(cx);
        click(cx, thread_link());
        assert_eq!(
            contents(&view, cx),
            [format!("C1 {}", thread_label()), "C2".to_string()]
        );
        assert_eq!(focused_pane(&view, cx), Some(0));
    }

    #[gpui::test]
    async fn a_thread_covers_a_narrow_pane_and_closing_it_returns(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        resize_window(cx, 1400.0, 900.0);
        split_with(&view, "C2", cx);
        frames(cx);
        click(cx, thread_link());
        assert_eq!(contents(&view, cx)[0], format!("C1 {}", thread_label()));
        // The panel has the whole pane: the timeline behind it is not drawn.
        assert!(cx.debug_bounds(thread_link()).is_none());
        let (pane_x, _, pane_w, _) = bounds(cx, "pane-0");
        let (close_x, _, close_w, _) = bounds(cx, "thread-close");
        assert!(close_x > pane_x && close_x + close_w <= pane_x + pane_w);
        // Nor does F6 stop on what is covered.
        for _ in 0..8 {
            keys(cx, "f6");
            let at = view.update_in(cx, |v, w, cx| v.focused_pane(w, cx));
            assert!(
                focused_pane(&view, cx) != Some(0)
                    || !matches!(at, Some(Pane::Timeline | Pane::Composer)),
                "F6 reached the covered {at:?}"
            );
        }
        click(cx, "thread-close");
        assert!(cx.debug_bounds(thread_link()).is_some());
        assert!(!thread_held(&view, cx));
    }

    #[gpui::test]
    async fn open_thread_in_split_adds_a_thread_pane(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        resize_window(cx, 2100.0, 900.0);
        frames(cx);
        open_thread_in_split(cx);
        assert_eq!(contents(&view, cx), ["C1".to_string(), thread_label()]);
        assert_eq!(focused_pane(&view, cx), Some(1));
        assert!(thread_held(&view, cx));
        assert_eq!(announced(cx), "Pane 2 of 2, Thread in general");
        // A second time focuses the pane that has it.
        keys(cx, FOCUS_LEFT);
        open_thread_in_split(cx);
        assert_eq!(contents(&view, cx), ["C1".to_string(), thread_label()]);
        assert_eq!(focused_pane(&view, cx), Some(1));
        keys(cx, CLOSE);
        assert_eq!(pane_count(&view, cx), 1);
        assert!(!thread_held(&view, cx));
    }

    #[gpui::test]
    async fn open_thread_in_split_moves_the_thread_out_of_the_panel(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        resize_window(cx, 2100.0, 900.0);
        frames(cx);
        click(cx, thread_link());
        assert_eq!(contents(&view, cx), [format!("C1 {}", thread_label())]);
        open_thread_in_split(cx);
        assert_eq!(contents(&view, cx), ["C1".to_string(), thread_label()]);
        keys(cx, CLOSE);
        assert!(!thread_held(&view, cx));
    }

    #[gpui::test]
    async fn closing_an_unfocused_thread_pane_panel_empties_it(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        resize_window(cx, 2100.0, 900.0);
        split_empty(cx);
        open_thread(&view, cx);
        keys(cx, FOCUS_LEFT);
        frames(cx);
        click(cx, "thread-close");
        assert_eq!(contents(&view, cx), ["C1", "empty"]);
        assert!(!thread_held(&view, cx));
    }

    #[gpui::test]
    async fn a_conversation_opened_in_a_thread_pane_replaces_the_thread(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        split_empty(cx);
        open_thread(&view, cx);
        open(&view, "C2", cx);
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
        assert!(!thread_held(&view, cx));
    }

    #[gpui::test]
    async fn a_left_conversation_empties_its_thread_pane(cx: &mut TestAppContext) {
        let (_dir, view, p, _, cx) = window_with(cx);
        resize_window(cx, 2100.0, 900.0);
        frames(cx);
        split_empty(cx);
        open_thread(&view, cx);
        // Another pane takes the focus, so no conversation is opened for it.
        split_with(&view, "C2", cx);
        push(&p, left("C1"), cx);
        assert_eq!(contents(&view, cx), ["empty", "empty", "C2"]);
        assert!(!thread_held(&view, cx));
    }

    #[gpui::test]
    async fn open_in_split_from_the_sidebar(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        resize_window(cx, 2100.0, 900.0);
        frames(cx);
        right_click(cx, "sidebar-row-C2");
        click(cx, "notify-extra-5");
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
        assert_eq!(focused_pane(&view, cx), Some(1));
        // One already on screen is focused, not shown twice.
        right_click(cx, "sidebar-row-C1");
        click(cx, "notify-extra-5");
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
        assert_eq!(focused_pane(&view, cx), Some(0));
    }

    fn open_screen(view: &Entity<RootView>, cx: &mut VisualTestContext) {
        view.update_in(cx, |v, w, cx| v.open_scheduled(w, cx));
        cx.run_until_parked();
    }

    #[gpui::test]
    async fn open_in_split_reveals_a_conversation_under_the_focused_screen(
        cx: &mut TestAppContext,
    ) {
        let (_dir, view, cx) = window(cx);
        resize_window(cx, 2100.0, 900.0);
        open_screen(&view, cx);
        frames(cx);
        right_click(cx, "sidebar-row-C1");
        click(cx, "notify-extra-5");
        assert_eq!(contents(&view, cx), ["C1"]);
        assert_eq!(focused_pane(&view, cx), Some(0));
    }

    #[gpui::test]
    async fn open_in_split_reveals_a_conversation_under_another_panes_screen(
        cx: &mut TestAppContext,
    ) {
        let (_dir, view, cx) = window(cx);
        resize_window(cx, 2100.0, 900.0);
        open_screen(&view, cx);
        split_with(&view, "C2", cx);
        frames(cx);
        right_click(cx, "sidebar-row-C1");
        click(cx, "notify-extra-5");
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
        assert_eq!(focused_pane(&view, cx), Some(0));
    }

    #[gpui::test]
    async fn open_in_split_closes_an_all_workspaces_view(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        resize_window(cx, 2100.0, 900.0);
        view.update_in(cx, |v, w, cx| {
            v.open_aggregate(AggregateKind::Unreads, w, cx)
        });
        frames(cx);
        right_click(cx, "sidebar-row-C2");
        click(cx, "notify-extra-5");
        assert_eq!(view.read_with(cx, |v, _| v.aggregate_kind()), None);
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
        assert_eq!(focused_pane(&view, cx), Some(1));
    }

    #[gpui::test]
    async fn closing_a_screen_beside_a_thread_leaves_a_thread_pane(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        resize_window(cx, 3200.0, 900.0);
        split_empty(cx);
        open_screen(&view, cx);
        open_thread(&view, cx);
        frames(cx);
        assert_eq!(
            contents(&view, cx),
            [
                "C1".to_string(),
                format!("screen:Scheduled {}", thread_label())
            ]
        );
        // Escape in the screen closes it, as its close button does.
        view.update_in(cx, |v, w, cx| {
            let screen = v.scheduled_view(cx).unwrap().clone();
            w.focus(&screen.focus_handle(cx), cx);
        });
        frames(cx);
        keys(cx, "escape");
        assert_eq!(contents(&view, cx), ["C1".to_string(), thread_label()]);
        assert_eq!(announced(cx), "Pane 2 of 2, Thread in general");
        // A conversation opened there does not keep the other one's thread.
        open(&view, "C2", cx);
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
        assert!(!thread_held(&view, cx));
    }

    #[gpui::test]
    async fn a_screen_pane_is_announced_by_name(cx: &mut TestAppContext) {
        let (_dir, view, cx) = window(cx);
        split_empty(cx);
        session(&view, cx).update(cx, |s, cx| s.open_scheduled(cx));
        cx.run_until_parked();
        assert_eq!(contents(&view, cx), ["C1", "screen:Scheduled"]);
        assert_eq!(announced(cx), "Pane 2 of 2, Scheduled");
    }
}
