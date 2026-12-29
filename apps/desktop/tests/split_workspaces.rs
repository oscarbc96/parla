//! Split panes of different workspaces in one window: the chrome follows the
//! focused pane, a workspace shown in any pane stays awake, and each pane
//! reads and writes with its own workspace.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use crate::support::*;
use domain::notify::Notification;
use domain::test_support::{Call, FakeProvider, cid, conv, member, msg, uid};
use domain::{ConversationId, ConversationKind, DraftKey, ProviderEvent};
use gpui::{App, Entity, TestAppContext, VisualTestContext, WindowHandle};
use parla::notifications::{Notifications, Notifier, tag};
use parla::root_view::{Pane, RootView};
use parla::session::WorkspaceSession;
use parla::workspaces::{Workspaces, WorkspacesHandle};
use settings::{ConfigPaths, WorkspaceKey};

const TEN_MIN: &str = r#"{ "performance": { "lean_after_minutes": 10 } }"#;
const MAC: bool = cfg!(target_os = "macos");
const SPLIT_RIGHT: &str = if MAC { "cmd-d" } else { "ctrl-alt-d" };
const CLOSE: &str = if MAC { "cmd-w" } else { "ctrl-w" };
const FOCUS_LEFT: &str = if MAC { "cmd-alt-left" } else { "ctrl-alt-left" };
const FOCUS_RIGHT: &str = if MAC {
    "cmd-alt-right"
} else {
    "ctrl-alt-right"
};

#[derive(Clone, Default)]
struct Shown(Rc<RefCell<Vec<Notification>>>);

impl Notifier for Shown {
    fn show(&self, n: &Notification, _: &mut App) {
        self.0.borrow_mut().push(n.clone());
    }
    fn dismiss_conversation(&self, _: &WorkspaceKey, _: &ConversationId, _: &mut App) {}
    fn set_badge(&self, _: Option<u32>, _: &mut App) {}
}

/// Workspaces w1..w3, each with a DM `D1`: the same id in all of them, so
/// only the workspace tells the panes apart.
struct Two {
    e: Env,
    _dir: tempfile::TempDir,
    w: Entity<Workspaces>,
    shown: Shown,
    window: WindowHandle<RootView>,
}

/// A window with w1's `D1` in the left pane and w2's `D1` in the focused
/// right one.
fn two_panes(cx: &mut TestAppContext, settings_json: &str) -> Two {
    let providers: Vec<Arc<FakeProvider>> = ["w1", "w2", "w3"]
        .iter()
        .map(|id| {
            let p = Arc::new(FakeProvider::new(id, uid("u1")));
            let mut dm = conv("D1", "");
            dm.kind = ConversationKind::Direct;
            dm.peer = Some(uid("u2"));
            p.add_conversation(dm);
            p.add_member(member("u1", "Me"));
            p.add_member(member("u2", "Ana"));
            p.add_message(msg("D1", "1.000000", "hi"));
            p
        })
        .collect();
    let e = env_with(cx, settings_json, providers);
    let dir = tempfile::tempdir().unwrap();
    let w = workspaces(cx, &e);
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let paths = ConfigPaths::at(&config);
    let (data, cache) = (dir.path().join("data"), dir.path().join("cache"));
    let shown = Shown::default();
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        cx.set_global(parla::removal::AppDirs { data, cache });
        cx.set_global(WorkspacesHandle(w.clone()));
        Notifications::new(Rc::new(shown.clone())).install(cx);
    });
    let registry = e.registry.clone();
    let window = cx.add_window(move |window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces_on(&registry, w, Some(key("w1")), window, cx)
    });
    settle(cx);
    let t = Two {
        e,
        _dir: dir,
        w,
        shown,
        window,
    };
    window
        .update(cx, |_, window, _| window.activate_window())
        .unwrap();
    open(cx, &t, "w1");
    window
        .update(cx, |v, window, cx| v.focus_pane(Pane::Composer, window, cx))
        .unwrap();
    settle(cx);
    keys(cx, &t, SPLIT_RIGHT);
    keys(cx, &t, "escape");
    switch(cx, &t, "w2");
    open(cx, &t, "w2");
    t
}

fn vcx(cx: &mut TestAppContext, t: &Two) -> VisualTestContext {
    VisualTestContext::from_window(t.window.into(), cx)
}

fn keys(cx: &mut TestAppContext, t: &Two, keystrokes: &str) {
    vcx(cx, t).simulate_keystrokes(keystrokes);
    settle(cx);
}

/// A rail click in the window.
fn switch(cx: &mut TestAppContext, t: &Two, id: &str) {
    let window = t.window.window_id();
    t.w.update(cx, |w, cx| w.activate_in(Some(window), &key(id), cx));
    settle(cx);
}

fn session(cx: &mut TestAppContext, t: &Two, id: &str) -> Entity<WorkspaceSession> {
    t.w.read_with(cx, |w, _| w.session(&key(id)))
        .expect("the workspace has a session")
}

/// Opens `D1` of `id`, which the focused pane shows.
fn open(cx: &mut TestAppContext, t: &Two, id: &str) {
    session(cx, t, id).update(cx, |s, cx| s.open(cid("D1"), cx));
    settle(cx);
}

/// The workspace whose session the window's chrome shows.
fn chrome(cx: &mut TestAppContext, t: &Two) -> String {
    let shown = t
        .window
        .update(cx, |v, _, _| v.session().cloned())
        .unwrap()
        .expect("a session is shown");
    ["w1", "w2", "w3"]
        .into_iter()
        .find(|id| session(cx, t, id) == shown)
        .expect("the session belongs to a workspace")
        .to_string()
}

fn contents(cx: &mut TestAppContext, t: &Two) -> Vec<String> {
    t.window
        .update(cx, |v, _, cx| v.split_contents(cx))
        .unwrap()
}

fn focused_pane(cx: &mut TestAppContext, t: &Two) -> Option<usize> {
    t.window
        .update(cx, |v, window, cx| {
            v.split_focus_handles(cx)
                .iter()
                .position(|h| h.contains_focused(window, cx))
        })
        .unwrap()
}

/// Puts `text` in the focused pane's composer.
fn type_text(cx: &mut TestAppContext, t: &Two, text: &str) {
    let composer = t
        .window
        .update(cx, |v, _, cx| v.composer(cx).unwrap().clone())
        .unwrap();
    composer.update(cx, |c, cx| c.set_text(text.into(), cx));
    settle(cx);
}

fn draft(cx: &mut TestAppContext, t: &Two, id: &str) -> Option<String> {
    let key = DraftKey {
        conversation: cid("D1"),
        thread: None,
    };
    session(cx, t, id).read_with(cx, |s, _| s.draft(&key).map(|d| d.text.to_string()))
}

fn marks(p: &FakeProvider) -> usize {
    p.calls()
        .iter()
        .filter(|c| matches!(c, Call::MarkRead { .. }))
        .count()
}

/// Someone else writes in `D1` of the `i`th workspace.
fn post(cx: &mut TestAppContext, t: &Two, i: usize, ts: &str) {
    t.e.providers[i].push_event(ProviderEvent::MessagePosted(msg("D1", ts, "hello")));
    settle(cx);
}

fn unread(cx: &mut TestAppContext, t: &Two, id: &str) -> bool {
    session(cx, t, id).read_with(cx, |s, _| s.state().conversations[&cid("D1")].unread)
}

#[gpui::test]
async fn focusing_a_pane_of_another_workspace_swaps_the_sidebar(cx: &mut TestAppContext) {
    let t = two_panes(cx, "{}");
    assert_eq!(contents(cx, &t), ["D1", "D1"]);
    assert_eq!(chrome(cx, &t), "w2");
    let sidebar = |cx: &mut TestAppContext, t: &Two| {
        t.window
            .update(cx, |v, _, _| v.sidebar().cloned())
            .unwrap()
            .expect("a sidebar is shown")
    };
    let second = sidebar(cx, &t);

    keys(cx, &t, FOCUS_LEFT);
    assert_eq!(chrome(cx, &t), "w1");
    assert_ne!(sidebar(cx, &t), second);
    let window = t.window.window_id();
    assert_eq!(
        t.w.read_with(cx, |w, _| w.shown_in(window).cloned()),
        Some(key("w1"))
    );
    assert_eq!(contents(cx, &t), ["D1", "D1"], "the panes stay");

    keys(cx, &t, FOCUS_RIGHT);
    assert_eq!(chrome(cx, &t), "w2");
    assert_eq!(
        sidebar(cx, &t),
        second,
        "the sidebar is swapped, not rebuilt"
    );
}

#[gpui::test]
async fn a_workspace_in_an_unfocused_pane_does_not_go_lean(cx: &mut TestAppContext) {
    let t = two_panes(cx, TEN_MIN);
    keys(cx, &t, FOCUS_LEFT);
    assert_eq!(contents(cx, &t), ["D1", "D1"]);

    cx.executor().advance_clock(Duration::from_secs(10 * 60));
    settle(cx);
    let w3 = session(cx, &t, "w3");
    settle_until(cx, move |cx| w3.read_with(cx, |s, _| s.is_lean()));
    let w2 = session(cx, &t, "w2");
    assert!(
        !w2.read_with(cx, |s, _| s.is_lean()),
        "w2 is on screen in the other pane"
    );

    // No pane shows it any more: it goes lean like any other.
    keys(cx, &t, FOCUS_RIGHT);
    keys(cx, &t, CLOSE);
    assert_eq!(contents(cx, &t), ["D1"]);
    assert_eq!(chrome(cx, &t), "w1");
    cx.executor().advance_clock(Duration::from_secs(10 * 60));
    settle(cx);
    let w2 = session(cx, &t, "w2");
    settle_until(cx, move |cx| w2.read_with(cx, |s, _| s.is_lean()));
}

#[gpui::test]
async fn a_notification_for_a_shown_conversation_focuses_its_pane(cx: &mut TestAppContext) {
    let t = two_panes(cx, "{}");
    keys(cx, &t, FOCUS_LEFT);
    post(cx, &t, 1, "2.000000");
    assert_eq!(t.shown.0.borrow().len(), 1);
    let clicked = tag(&t.shown.0.borrow()[0]);
    assert!(cx.update(|cx| Notifications::handle_response(&clicked, cx)));
    settle(cx);
    assert_eq!(contents(cx, &t), ["D1", "D1"], "both panes stay");
    assert_eq!(focused_pane(cx, &t), Some(1));
    assert_eq!(chrome(cx, &t), "w2");
}

#[gpui::test]
async fn each_pane_saves_its_draft_in_its_own_workspace(cx: &mut TestAppContext) {
    let t = two_panes(cx, "{}");
    type_text(cx, &t, "right words");
    keys(cx, &t, FOCUS_LEFT);
    assert_eq!(chrome(cx, &t), "w1");
    type_text(cx, &t, "left words");

    // A rail click switches the focused pane and leaves the other alone.
    switch(cx, &t, "w3");
    assert_eq!(contents(cx, &t).len(), 2);
    assert_eq!(draft(cx, &t, "w1").as_deref(), Some("left words"));
    keys(cx, &t, FOCUS_RIGHT);
    assert_eq!(draft(cx, &t, "w2").as_deref(), Some("right words"));
    assert_eq!(draft(cx, &t, "w3"), None);
}

#[gpui::test]
async fn only_the_focused_pane_marks_read_in_its_own_workspace(cx: &mut TestAppContext) {
    let t = two_panes(cx, "{}");
    keys(cx, &t, FOCUS_LEFT);
    assert_eq!(contents(cx, &t), ["D1", "D1"]);
    let (one, two) = (t.e.providers[0].clone(), t.e.providers[1].clone());
    let before = (marks(&one), marks(&two));

    post(cx, &t, 1, "2.000000");
    assert!(unread(cx, &t, "w2"));
    assert_eq!(marks(&two), before.1, "an unfocused pane reads nothing");
    post(cx, &t, 0, "2.000000");
    assert!(!unread(cx, &t, "w1"));
    assert!(marks(&one) > before.0);

    let first = marks(&one);
    keys(cx, &t, FOCUS_RIGHT);
    assert!(!unread(cx, &t, "w2"));
    assert!(marks(&two) > before.1);
    assert_eq!(marks(&one), first);
}
