//! A conversation nobody can see: covered by its pane's right panel, or under
//! a screen, another tab or an all-workspaces view. It marks nothing read, and
//! opening it brings it back with the keyboard
//! (`docs/design/split-panes.md`, "Right panel inside a pane").

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use components::{AggregateKind, ConversationTab, TimelineEvent};
use domain::notify::Notification;
use domain::test_support::{
    Call, FakeFactory, FakeProvider, cid, conv, member, mid, msg, sample_canvas, uid,
};
use domain::{Capabilities, ConversationId, Mention, ProviderEvent};
use gpui::{App, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};
use parla::notifications::{Notifications, Notifier};
use parla::providers::ProviderRegistry;
use parla::root_view::{Pane, RootView};
use settings::{ConfigPaths, WorkspaceKey};
use store::MemoryStore;

const MAC: bool = cfg!(target_os = "macos");
const SPLIT_RIGHT: &str = if MAC { "cmd-d" } else { "ctrl-alt-d" };
const FOCUS_LEFT: &str = if MAC { "cmd-alt-left" } else { "ctrl-alt-left" };
const FOCUS_RIGHT: &str = if MAC {
    "cmd-alt-right"
} else {
    "ctrl-alt-right"
};
/// The message in C1 that has a thread.
const ROOT: &str = "1700000100.000000";
/// Its button, drawn with the timeline.
const THREAD_LINK: &str = "thread-open-1700000100.000000";
/// Two panes side by side in it are too narrow for a panel beside the
/// conversation.
const NARROW_SPLIT: f32 = 1400.0;
/// Two panes in it have room for one.
const WIDE_SPLIT: f32 = 2400.0;
/// The narrowest window.
const NARROW_WINDOW: f32 = 800.0;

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

type Window<'a> = (
    tempfile::TempDir,
    Entity<RootView>,
    Arc<FakeProvider>,
    &'a mut VisualTestContext,
);

/// C1, which has a thread, in the only pane of a window `width` wide.
fn window(width: f32, cx: &mut TestAppContext) -> Window<'_> {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1"))
            .with_canvas(&cid("C1"), sample_canvas("F9"))
            .with_capabilities(Capabilities {
                threads: true,
                thread_inbox: true,
                scheduled_send: true,
                canvases: true,
                ..Default::default()
            }),
    );
    p.add_conversation(conv("C1", "general"));
    p.add_conversation(conv("C2", "random"));
    p.add_conversation(conv("C3", "garden"));
    p.add_member(member("u1", "Me"));
    p.add_member(member("u2", "Ana"));
    let mut root = msg("C1", ROOT, "pelican plans");
    root.author = Some(uid("u1"));
    root.reply_count = 2;
    p.add_message(root);
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p.clone()));
    let (view, cx) = cx
        .add_window_view(|w, cx| RootView::new(&registry, Arc::new(MemoryStore::default()), w, cx));
    cx.update(|window, _| window.activate_window());
    resize(width, cx);
    open(&view, "C1", cx);
    view.update_in(cx, |v, w, cx| v.focus_pane(Pane::Composer, w, cx));
    frames(cx);
    (dir, view, p, cx)
}

/// C1 left with its thread, C2 right with the focus, both narrow: the thread
/// covers C1.
fn covered_left(cx: &mut TestAppContext) -> Window<'_> {
    let (dir, view, p, cx) = covered(cx);
    keys(cx, FOCUS_RIGHT);
    assert_eq!(contents(&view, cx), [c1_with_thread(), "C2".into()]);
    (dir, view, p, cx)
}

/// [`covered_left`] with the focus in the covered pane.
fn covered(cx: &mut TestAppContext) -> Window<'_> {
    let (dir, view, p, cx) = window(NARROW_SPLIT, cx);
    keys(cx, SPLIT_RIGHT);
    keys(cx, "escape");
    open(&view, "C2", cx);
    click(cx, THREAD_LINK);
    assert_eq!(contents(&view, cx), [c1_with_thread(), "C2".into()]);
    assert!(!drawn(cx), "the thread covers the conversation");
    (dir, view, p, cx)
}

fn c1_with_thread() -> String {
    format!("C1 thread:C1/{ROOT}")
}

fn resize(width: f32, cx: &mut VisualTestContext) {
    cx.simulate_resize(gpui::size(px(width), px(900.0)));
    frames(cx);
}

fn frames(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    for _ in 0..2 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

fn keys(cx: &mut VisualTestContext, keystrokes: &str) {
    cx.simulate_keystrokes(keystrokes);
    frames(cx);
}

#[track_caller]
fn at(cx: &mut VisualTestContext, selector: &'static str) -> gpui::Bounds<gpui::Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
}

#[track_caller]
fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let b = at(cx, selector);
    cx.simulate_click(b.center(), Modifiers::none());
    frames(cx);
}

/// "Open in Split" in the menu of a conversation in the sidebar.
#[track_caller]
fn open_in_split(cx: &mut VisualTestContext, row: &'static str) {
    let b = at(cx, row);
    let to = point(b.left() + px(120.0).min(b.size.width / 2.0), b.center().y);
    cx.simulate_mouse_move(to, None, Modifiers::none());
    cx.simulate_mouse_down(to, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Right, Modifiers::none());
    frames(cx);
    click(cx, "notify-extra-5");
}

fn open(view: &Entity<RootView>, c: &str, cx: &mut VisualTestContext) {
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid(c), cx));
    frames(cx);
}

fn contents(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Vec<String> {
    view.read_with(cx, |v, cx| v.split_contents(cx))
}

/// Whether C1's timeline is on screen.
fn drawn(cx: &mut VisualTestContext) -> bool {
    cx.debug_bounds(THREAD_LINK).is_some()
}

/// Someone else writes in C1.
fn post(p: &FakeProvider, t: &str, cx: &mut VisualTestContext) {
    p.push_event(ProviderEvent::MessagePosted(msg("C1", t, "hello")));
    frames(cx);
}

fn unread(view: &Entity<RootView>, cx: &mut VisualTestContext) -> bool {
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.read_with(cx, |s, _| s.state().conversations[&cid("C1")].unread)
}

/// How often C1 was marked read at the provider.
fn marks(p: &FakeProvider) -> usize {
    let c1 = cid("C1");
    let calls = p.calls();
    let marks = calls
        .iter()
        .filter(|call| matches!(call, Call::MarkRead { conversation, .. } if *conversation == c1));
    marks.count()
}

/// A message in C1, which its thread covers, stays unread through going to
/// that thread.
#[track_caller]
fn assert_thread_step_reads_nothing(
    view: &Entity<RootView>,
    p: &FakeProvider,
    cx: &mut VisualTestContext,
) {
    post(p, "1700000200.000000", cx);
    assert!(unread(view, cx));
    let before = marks(p);
    let ws = WorkspaceKey::new("fake", "w1");
    view.update_in(cx, |v, w, cx| {
        v.navigate_thread(ws, mid("C1", ROOT), None, w, cx)
    });
    frames(cx);
    assert!(!drawn(cx));
    assert!(unread(view, cx), "a conversation nobody can see was read");
    assert_eq!(marks(p), before);
    click(cx, "thread-close");
    assert!(!unread(view, cx), "back on screen it is read");
}

/// Types with the keyboard where it is: the text lands in the composer of the
/// focused pane's conversation, which is on screen.
#[track_caller]
fn assert_typing_reaches_the_conversation(view: &Entity<RootView>, cx: &mut VisualTestContext) {
    cx.simulate_input("reed");
    frames(cx);
    let at = view.update_in(cx, |v, w, cx| v.focused_pane(w, cx));
    assert_eq!(at, Some(Pane::Composer));
    let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
    assert_eq!(
        composer.read_with(cx, |c, cx| c.text(cx).to_string()),
        "reed"
    );
}

/// While `cover` hides C1 a new message there stays unread; `uncover` reads it.
#[track_caller]
fn assert_reads_only_when_seen(
    view: &Entity<RootView>,
    p: &FakeProvider,
    cx: &mut VisualTestContext,
    cover: impl FnOnce(&mut VisualTestContext),
    uncover: impl FnOnce(&mut VisualTestContext),
) {
    post(p, "1700000200.000000", cx);
    assert!(!unread(view, cx), "a message on screen is read");
    cover(cx);
    assert!(!drawn(cx));
    let before = marks(p);
    post(p, "1700000300.000000", cx);
    assert!(unread(view, cx), "a message nobody can see was read");
    assert_eq!(marks(p), before);
    uncover(cx);
    assert!(drawn(cx));
    assert!(!unread(view, cx), "back on screen it is read");
    assert_eq!(marks(p), before + 1);
}

mod marks_nothing_read {
    use super::*;

    #[gpui::test]
    async fn under_a_thread(cx: &mut TestAppContext) {
        let (_dir, view, p, cx) = window(NARROW_SPLIT, cx);
        keys(cx, SPLIT_RIGHT);
        keys(cx, "escape");
        keys(cx, FOCUS_LEFT);
        assert_reads_only_when_seen(
            &view,
            &p,
            cx,
            |cx| click(cx, THREAD_LINK),
            |cx| click(cx, "thread-close"),
        );
    }

    #[gpui::test]
    async fn under_the_details(cx: &mut TestAppContext) {
        let (_dir, view, p, cx) = window(NARROW_SPLIT, cx);
        keys(cx, SPLIT_RIGHT);
        keys(cx, "escape");
        keys(cx, FOCUS_LEFT);
        let toggle = |cx: &mut VisualTestContext| {
            view.update_in(cx, |v, w, cx| v.toggle_details(w, cx));
            frames(cx);
        };
        assert_reads_only_when_seen(&view, &p, cx, toggle, toggle);
    }

    #[gpui::test]
    async fn when_the_window_gets_too_narrow(cx: &mut TestAppContext) {
        let (_dir, view, p, cx) = window(WIDE_SPLIT, cx);
        keys(cx, SPLIT_RIGHT);
        keys(cx, "escape");
        keys(cx, FOCUS_LEFT);
        click(cx, THREAD_LINK);
        assert!(drawn(cx), "a wide pane has the thread beside");
        assert_reads_only_when_seen(
            &view,
            &p,
            cx,
            |cx| resize(NARROW_SPLIT, cx),
            |cx| resize(WIDE_SPLIT, cx),
        );
    }

    #[gpui::test]
    async fn when_the_focus_comes_to_a_covered_pane(cx: &mut TestAppContext) {
        let (_dir, view, p, cx) = covered_left(cx);
        let before = marks(&p);
        post(&p, "1700000200.000000", cx);
        assert!(unread(&view, cx));
        keys(cx, FOCUS_LEFT);
        assert!(!drawn(cx));
        assert!(unread(&view, cx), "coming back read what is covered");
        assert_eq!(marks(&p), before);
        // The keyboard is in what is on screen.
        let at = view.update_in(cx, |v, w, cx| v.focused_pane(w, cx));
        assert_eq!(at, Some(Pane::RightPanel));
        click(cx, "thread-close");
        assert!(!unread(&view, cx));
    }

    #[gpui::test]
    async fn in_a_narrow_window_under_a_screen(cx: &mut TestAppContext) {
        let (_dir, view, p, cx) = window(NARROW_WINDOW, cx);
        // Asking for the open one closes it.
        let toggle = |cx: &mut VisualTestContext| {
            view.update_in(cx, |v, w, cx| v.open_catch_up(w, cx));
            frames(cx);
        };
        assert_reads_only_when_seen(&view, &p, cx, toggle, toggle);
    }

    #[gpui::test]
    async fn in_a_narrow_window_under_all_workspaces(cx: &mut TestAppContext) {
        let (_dir, view, p, cx) = window(NARROW_WINDOW, cx);
        let toggle = |cx: &mut VisualTestContext| {
            view.update_in(cx, |v, w, cx| {
                v.open_aggregate(AggregateKind::Unreads, w, cx)
            });
            frames(cx);
        };
        assert_reads_only_when_seen(&view, &p, cx, toggle, toggle);
    }

    #[gpui::test]
    async fn in_a_narrow_window_on_the_files_tab(cx: &mut TestAppContext) {
        let (_dir, view, p, cx) = window(NARROW_WINDOW, cx);
        let show = |tab: ConversationTab| {
            let view = view.clone();
            move |cx: &mut VisualTestContext| {
                view.update_in(cx, |v, w, cx| v.show_tab(tab, w, cx));
                frames(cx);
            }
        };
        assert_reads_only_when_seen(
            &view,
            &p,
            cx,
            show(ConversationTab::Files),
            show(ConversationTab::Messages),
        );
    }

    #[gpui::test]
    async fn in_a_narrow_window_on_the_canvas_tab(cx: &mut TestAppContext) {
        let (_dir, view, p, cx) = window(NARROW_WINDOW, cx);
        let show = |tab: ConversationTab| {
            let view = view.clone();
            move |cx: &mut VisualTestContext| {
                view.update_in(cx, |v, w, cx| v.show_tab(tab, w, cx));
                frames(cx);
            }
        };
        assert_reads_only_when_seen(
            &view,
            &p,
            cx,
            show(ConversationTab::Canvas),
            show(ConversationTab::Messages),
        );
    }

    /// Going to a thread of the covered conversation, from a notification,
    /// a link or the thread list, shows the thread and not the conversation.
    #[gpui::test]
    async fn going_to_a_thread_of_the_covered_pane(cx: &mut TestAppContext) {
        let (_dir, view, p, cx) = covered(cx);
        assert_thread_step_reads_nothing(&view, &p, cx);
    }

    #[gpui::test]
    async fn going_to_a_thread_of_a_covered_pane_from_another(cx: &mut TestAppContext) {
        let (_dir, view, p, cx) = covered_left(cx);
        assert_thread_step_reads_nothing(&view, &p, cx);
    }

    /// Nor is a conversation that was in no pane, which the thread covers as
    /// soon as the pane takes it.
    #[gpui::test]
    async fn going_to_a_thread_of_a_conversation_not_shown(cx: &mut TestAppContext) {
        let (_dir, view, p, cx) = window(NARROW_SPLIT, cx);
        keys(cx, SPLIT_RIGHT);
        keys(cx, "escape");
        open(&view, "C2", cx);
        let mut root = msg("C3", ROOT, "heron notes");
        root.reply_count = 1;
        p.push_event(ProviderEvent::MessagePosted(root));
        frames(cx);
        let unread_c3 = |cx: &mut VisualTestContext| {
            let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
            session.read_with(cx, |s, _| s.state().conversations[&cid("C3")].unread)
        };
        assert!(unread_c3(cx));
        let ws = WorkspaceKey::new("fake", "w1");
        view.update_in(cx, |v, w, cx| {
            v.navigate_thread(ws, mid("C3", ROOT), None, w, cx)
        });
        frames(cx);
        assert_eq!(
            contents(&view, cx),
            ["C1".to_string(), format!("C3 thread:C3/{ROOT}")]
        );
        assert!(unread_c3(cx), "a conversation under its thread was read");
        click(cx, "thread-close");
        assert!(!unread_c3(cx), "back on screen it is read");
    }

    /// The panel of a window that is not split leaves the conversation on
    /// screen, down to the narrowest window.
    #[gpui::test]
    async fn but_a_panel_in_a_narrow_window_hides_nothing(cx: &mut TestAppContext) {
        let (_dir, view, p, cx) = window(NARROW_WINDOW, cx);
        click(cx, THREAD_LINK);
        assert_eq!(contents(&view, cx), [c1_with_thread()]);
        assert!(drawn(cx));
        post(&p, "1700000200.000000", cx);
        assert!(!unread(&view, cx));
    }
}

mod the_keyboard_stays_on_screen {
    use super::*;

    #[track_caller]
    fn focused(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Option<Pane> {
        view.update_in(cx, |v, w, cx| v.focused_pane(w, cx))
    }

    #[gpui::test]
    async fn when_the_window_gets_too_narrow(cx: &mut TestAppContext) {
        let (_dir, view, _p, cx) = window(WIDE_SPLIT, cx);
        keys(cx, SPLIT_RIGHT);
        keys(cx, "escape");
        keys(cx, FOCUS_LEFT);
        click(cx, THREAD_LINK);
        view.update_in(cx, |v, w, cx| v.focus_pane(Pane::Composer, w, cx));
        frames(cx);
        assert_eq!(focused(&view, cx), Some(Pane::Composer));
        resize(NARROW_SPLIT, cx);
        assert!(!drawn(cx));
        assert_eq!(focused(&view, cx), Some(Pane::RightPanel));
        click(cx, "thread-close");
        assert_typing_reaches_the_conversation(&view, cx);
    }

    #[gpui::test]
    async fn when_the_view_over_all_workspaces_closes(cx: &mut TestAppContext) {
        let (_dir, view, _p, cx) = covered(cx);
        // Asking for the open one closes it.
        for _ in 0..2 {
            view.update_in(cx, |v, w, cx| {
                v.open_aggregate(AggregateKind::Unreads, w, cx)
            });
            frames(cx);
        }
        assert!(!drawn(cx));
        assert_eq!(focused(&view, cx), Some(Pane::RightPanel));
    }
}

mod notifies {
    use super::*;

    /// Someone else names the user in C1.
    fn mention(p: &FakeProvider, t: &str, cx: &mut VisualTestContext) {
        let mut m = msg("C1", t, "hello");
        m.mentions = vec![Mention::User(uid("u1"))].into();
        p.push_event(ProviderEvent::MessagePosted(m));
        frames(cx);
    }

    #[gpui::test]
    async fn for_a_conversation_under_its_panel(cx: &mut TestAppContext) {
        let shown = Shown::default();
        let (_dir, _view, p, cx) = window(NARROW_SPLIT, cx);
        cx.update(|_, cx| Notifications::new(Rc::new(shown.clone())).install(cx));
        keys(cx, SPLIT_RIGHT);
        keys(cx, "escape");
        keys(cx, FOCUS_LEFT);
        mention(&p, "1700000200.000000", cx);
        assert_eq!(shown.0.borrow().len(), 0, "on screen: nothing to say");
        click(cx, THREAD_LINK);
        assert!(!drawn(cx));
        mention(&p, "1700000300.000000", cx);
        assert_eq!(shown.0.borrow().len(), 1);
        click(cx, "thread-close");
        assert!(drawn(cx));
        mention(&p, "1700000400.000000", cx);
        assert_eq!(shown.0.borrow().len(), 1, "back on screen");
    }

    /// A second thread of C1 that the user follows.
    const OTHER: &str = "1700000150.000000";

    /// Someone else replies in the thread `root` of C1.
    fn reply(p: &FakeProvider, root: &str, t: &str, broadcast: bool, cx: &mut VisualTestContext) {
        let mut m = msg("C1", t, "hello");
        m.thread_root = Some(mid("C1", root).ts);
        m.broadcast = broadcast;
        p.push_event(ProviderEvent::MessagePosted(m));
        frames(cx);
    }

    /// The user follows both threads of C1.
    fn follow(p: &FakeProvider, cx: &mut VisualTestContext) {
        for root in [ROOT, OTHER] {
            p.push_event(ProviderEvent::ThreadFollowChanged {
                root: mid("C1", root),
                followed: true,
            });
        }
        frames(cx);
    }

    /// The open thread rings only for what the channel gets too.
    #[track_caller]
    fn assert_only_what_is_off_screen_notifies(
        shown: &Shown,
        p: &FakeProvider,
        cx: &mut VisualTestContext,
    ) {
        follow(p, cx);
        reply(p, ROOT, "1700000200.000000", false, cx);
        assert_eq!(shown.0.borrow().len(), 0, "a reply the user is reading");
        reply(p, OTHER, "1700000300.000000", false, cx);
        assert_eq!(shown.0.borrow().len(), 1, "a reply in another thread");
        reply(p, ROOT, "1700000400.000000", true, cx);
        assert_eq!(shown.0.borrow().len(), 2, "also sent to the channel");
    }

    #[gpui::test]
    async fn not_for_a_reply_in_the_thread_over_it(cx: &mut TestAppContext) {
        let shown = Shown::default();
        let (_dir, _view, p, cx) = window(NARROW_SPLIT, cx);
        cx.update(|_, cx| Notifications::new(Rc::new(shown.clone())).install(cx));
        keys(cx, SPLIT_RIGHT);
        keys(cx, "escape");
        keys(cx, FOCUS_LEFT);
        click(cx, THREAD_LINK);
        assert!(!drawn(cx));
        assert_only_what_is_off_screen_notifies(&shown, &p, cx);
    }

    #[gpui::test]
    async fn not_for_a_reply_in_a_thread_alone_in_its_pane(cx: &mut TestAppContext) {
        let shown = Shown::default();
        let (_dir, view, p, cx) = window(WIDE_SPLIT, cx);
        cx.update(|_, cx| Notifications::new(Rc::new(shown.clone())).install(cx));
        let timeline = view.read_with(cx, |v, cx| v.timeline(cx).unwrap().clone());
        timeline.update(cx, |_, cx| {
            cx.emit(TimelineEvent::OpenThreadInSplit(mid("C1", ROOT)))
        });
        frames(cx);
        assert_eq!(
            contents(&view, cx),
            ["C1".to_string(), format!("thread:C1/{ROOT}")]
        );
        assert_only_what_is_off_screen_notifies(&shown, &p, cx);
    }
}

mod opening_it_shows_it {
    use super::*;

    #[gpui::test]
    async fn from_the_sidebar(cx: &mut TestAppContext) {
        let (_dir, view, _p, cx) = covered(cx);
        click(cx, "sidebar-row-C1");
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
        assert!(drawn(cx));
        assert_typing_reaches_the_conversation(&view, cx);
    }

    #[gpui::test]
    async fn from_the_sidebar_and_another_pane(cx: &mut TestAppContext) {
        let (_dir, view, p, cx) = covered_left(cx);
        post(&p, "1700000200.000000", cx);
        assert!(unread(&view, cx));
        click(cx, "sidebar-row-C1");
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
        assert!(drawn(cx));
        assert!(!unread(&view, cx));
        assert_typing_reaches_the_conversation(&view, cx);
    }

    #[gpui::test]
    async fn with_open_in_split(cx: &mut TestAppContext) {
        let (_dir, view, _p, cx) = covered(cx);
        open_in_split(cx, "sidebar-row-C1");
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
        assert!(drawn(cx));
        assert_typing_reaches_the_conversation(&view, cx);
    }

    #[gpui::test]
    async fn with_open_in_split_from_another_pane(cx: &mut TestAppContext) {
        let (_dir, view, _p, cx) = covered_left(cx);
        open_in_split(cx, "sidebar-row-C1");
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
        assert!(drawn(cx));
        assert_typing_reaches_the_conversation(&view, cx);
    }

    /// What the quick switcher, a link and a notification do.
    #[gpui::test]
    async fn from_anywhere_else(cx: &mut TestAppContext) {
        let (_dir, view, _p, cx) = covered(cx);
        let ws = WorkspaceKey::new("fake", "w1");
        view.update_in(cx, |v, w, cx| v.navigate(ws, cid("C1"), None, w, cx));
        frames(cx);
        assert_eq!(contents(&view, cx), ["C1", "C2"]);
        assert!(drawn(cx));
        assert_typing_reaches_the_conversation(&view, cx);
    }

    #[gpui::test]
    async fn also_another_conversation(cx: &mut TestAppContext) {
        let (_dir, view, _p, cx) = covered(cx);
        click(cx, "sidebar-row-C3");
        assert_eq!(contents(&view, cx), ["C3", "C2"]);
        assert_typing_reaches_the_conversation(&view, cx);
    }

    /// A thread asked for by itself stays on top of the conversation that is
    /// opened with it.
    #[gpui::test]
    async fn but_not_over_the_thread_that_was_asked_for(cx: &mut TestAppContext) {
        let (_dir, view, _p, cx) = covered(cx);
        let ws = WorkspaceKey::new("fake", "w1");
        view.update_in(cx, |v, w, cx| {
            v.navigate_thread(ws, mid("C1", ROOT), None, w, cx)
        });
        frames(cx);
        assert_eq!(contents(&view, cx), [c1_with_thread(), "C2".into()]);
        let at = view.update_in(cx, |v, w, cx| v.focused_pane(w, cx));
        assert_eq!(at, Some(Pane::RightPanel));
    }

    /// With room for both, the thread stays beside the conversation.
    #[gpui::test]
    async fn and_a_wide_pane_keeps_its_thread(cx: &mut TestAppContext) {
        let (_dir, view, _p, cx) = window(WIDE_SPLIT, cx);
        keys(cx, SPLIT_RIGHT);
        keys(cx, "escape");
        open(&view, "C2", cx);
        click(cx, THREAD_LINK);
        for _ in 0..2 {
            click(cx, "sidebar-row-C1");
            assert_eq!(contents(&view, cx), [c1_with_thread(), "C2".into()]);
            keys(cx, FOCUS_RIGHT);
        }
        click(cx, "sidebar-row-C1");
        assert_typing_reaches_the_conversation(&view, cx);
    }

    #[gpui::test]
    async fn and_so_does_a_narrow_window(cx: &mut TestAppContext) {
        let (_dir, view, _p, cx) = window(NARROW_WINDOW, cx);
        click(cx, THREAD_LINK);
        click(cx, "sidebar-row-C1");
        assert_eq!(contents(&view, cx), [c1_with_thread()]);
        assert!(drawn(cx));
        assert_typing_reaches_the_conversation(&view, cx);
    }
}

mod a_screen_is_shown {
    use super::*;

    #[gpui::test]
    async fn catch_up_in_a_narrow_pane(cx: &mut TestAppContext) {
        let (_dir, view, _p, cx) = covered(cx);
        view.update_in(cx, |v, w, cx| v.open_catch_up(w, cx));
        frames(cx);
        at(cx, "catch-up");
    }

    #[gpui::test]
    async fn catch_up_of_every_workspace_in_a_narrow_pane(cx: &mut TestAppContext) {
        let (_dir, view, _p, cx) = covered(cx);
        view.update_in(cx, |v, w, cx| v.open_catch_up_all(w, cx));
        frames(cx);
        at(cx, "catch-up-all");
    }

    #[gpui::test]
    async fn threads_and_later_in_a_narrow_pane(cx: &mut TestAppContext) {
        let (_dir, view, _p, cx) = covered(cx);
        for threads in [true, false] {
            view.update_in(cx, |v, w, cx| {
                v.open_thread_panel(mid("C1", ROOT), w, cx);
                v.open_collection(threads, w, cx);
            });
            frames(cx);
            assert!(view.read_with(cx, |v, cx| v.collection_open(cx)));
            assert!(!view.read_with(cx, |v, cx| v.right_panel_open(cx)));
        }
    }

    /// Both fit: the thread stays.
    #[gpui::test]
    async fn catch_up_beside_a_thread_in_a_wide_pane(cx: &mut TestAppContext) {
        let (_dir, view, _p, cx) = window(WIDE_SPLIT, cx);
        keys(cx, SPLIT_RIGHT);
        keys(cx, "escape");
        keys(cx, FOCUS_LEFT);
        click(cx, THREAD_LINK);
        view.update_in(cx, |v, w, cx| v.open_catch_up(w, cx));
        frames(cx);
        at(cx, "catch-up");
        at(cx, "thread-close");
    }

    #[gpui::test]
    async fn catch_up_beside_a_thread_in_a_narrow_window(cx: &mut TestAppContext) {
        let (_dir, view, _p, cx) = window(NARROW_WINDOW, cx);
        click(cx, THREAD_LINK);
        view.update_in(cx, |v, w, cx| v.open_catch_up(w, cx));
        frames(cx);
        at(cx, "catch-up");
        at(cx, "thread-close");
    }
}
