//! Split panes of different workspaces in one window: the chrome follows the
//! focused pane, a workspace shown in any pane stays awake, and each pane
//! reads and writes with its own workspace.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use crate::support::*;
use client_plugin_host::backend::{ApiError, HttpRequest, HttpResponse, UiReply, UiRequest};
use client_plugin_view::{Node, NodeKind, ViewEvent, ViewTree};
use components::plugin_panel::PluginPanelEvent;
use domain::notify::Notification;
use domain::test_support::{Call, FakeFactory, FakeProvider, Op, cid, conv, member, msg, uid};
use domain::{
    Capabilities, ConversationId, ConversationKind, DraftKey, ProviderError, ProviderEvent,
};
use futures::future::BoxFuture;
use gpui::{App, Entity, TestAppContext, VisualTestContext, WindowHandle};
use parla::notifications::{Notifications, Notifier, tag};
use parla::plugins::backend::Transport;
use parla::plugins::manager::{ManagerConfig, PluginManager};
use parla::plugins::previews::LinkPreviews;
use parla::plugins::secrets::MemorySecrets;
use parla::plugins::ui::{PluginUiEvent, PluginUiHandle, UiBridge, UiSink as _};
use parla::root_view::{Pane, RootView};
use parla::session::WorkspaceSession;
use parla::workspaces::{Workspaces, WorkspacesHandle};
use settings::{ConfigPaths, WorkspaceKey};

const TEN_MIN: &str = r#"{ "performance": { "lean_after_minutes": 10 } }"#;
const MAC: bool = cfg!(target_os = "macos");
const SPLIT_RIGHT: &str = if MAC { "cmd-d" } else { "ctrl-alt-d" };
const SWITCHER: &str = if MAC { "cmd-k" } else { "ctrl-k" };
const CONFIRM_IN_SPLIT: &str = if MAC { "cmd-enter" } else { "ctrl-enter" };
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
    two_panes_with(cx, settings_json, FakeFactory::default(), |_, _| {})
}

/// [`two_panes`] on a scripted factory; `before` installs app globals the
/// window reads when it opens, given a scratch directory.
fn two_panes_with(
    cx: &mut TestAppContext,
    settings_json: &str,
    factory: FakeFactory,
    before: impl FnOnce(&mut App, &std::path::Path),
) -> Two {
    let providers: Vec<Arc<FakeProvider>> = ["w1", "w2", "w3"]
        .iter()
        .map(|id| {
            let caps = Capabilities {
                open_direct: true,
                ..Default::default()
            };
            let p = Arc::new(FakeProvider::new(id, uid("u1")).with_capabilities(caps));
            let mut dm = conv("D1", "");
            dm.kind = ConversationKind::Direct;
            dm.peer = Some(uid("u2"));
            p.add_conversation(dm);
            p.add_member(member("u1", "Me"));
            p.add_member(member("u2", "Ana"));
            // Nobody has written to Bo yet: there is no direct message.
            p.add_member(member("u3", "Bo"));
            p.add_message(msg("D1", "1.000000", "hi"));
            if *id == "w1" {
                // A conversation no pane shows.
                let mut dm = conv("D5", "");
                dm.kind = ConversationKind::Direct;
                dm.peer = Some(uid("u3"));
                p.add_conversation(dm);
                p.add_message(msg("D5", "1.000000", "hello"));
            }
            p
        })
        .collect();
    let e = env_with_factory(cx, settings_json, providers, factory);
    // First, as in the app: a session registers for clicks when it is made.
    let shown = Shown::default();
    cx.update(|cx| Notifications::new(Rc::new(shown.clone())).install(cx));
    let dir = tempfile::tempdir().unwrap();
    let w = workspaces(cx, &e);
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let paths = ConfigPaths::at(&config);
    let (data, cache) = (dir.path().join("data"), dir.path().join("cache"));
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        cx.set_global(parla::removal::AppDirs { data, cache });
        cx.set_global(WorkspacesHandle(w.clone()));
        before(cx, dir.path());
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

#[gpui::test]
async fn a_rail_click_on_a_shown_workspace_focuses_its_pane(cx: &mut TestAppContext) {
    let t = two_panes(cx, "{}");
    switch(cx, &t, "w1");
    assert_eq!(contents(cx, &t), ["D1", "D1"], "no pane is emptied");
    assert_eq!(focused_pane(cx, &t), Some(0));
    assert_eq!(chrome(cx, &t), "w1");
    keys(cx, &t, FOCUS_RIGHT);
    assert_eq!(chrome(cx, &t), "w2", "the other pane stayed as it was");
}

#[gpui::test]
async fn each_pane_keeps_the_canvas_its_own_workspace_answered(cx: &mut TestAppContext) {
    let t = two_panes(cx, "{}");
    let (w1, w2) = (session(cx, &t, "w1"), session(cx, &t, "w2"));
    t.window
        .update(cx, |v, _, cx| {
            let file = |id: &str| Some(domain::FileId(Arc::from(id)));
            v.set_canvas(w1, cid("D1"), file("F1"), cx);
            v.set_canvas(w2, cid("D1"), file("F2"), cx);
        })
        .unwrap();
    let canvases = t
        .window
        .update(cx, |v, _, cx| v.split_canvases(cx))
        .unwrap();
    assert_eq!(canvases, [Some("F1".into()), Some("F2".into())]);
}

struct NoHttp;

impl Transport for NoHttp {
    fn fetch<'a>(
        &'a self,
        _plugin: &str,
        _request: HttpRequest,
        _max_body: usize,
    ) -> BoxFuture<'a, Result<HttpResponse, ApiError>> {
        Box::pin(async { Err(ApiError::Offline) })
    }
}

fn install_plugins(cx: &mut App, dir: &std::path::Path) {
    let paths = ConfigPaths::at(dir.join("config"));
    parla::plugins::ui::install(cx);
    LinkPreviews::install(cx);
    let secrets = Arc::new(MemorySecrets::new());
    let config = ManagerConfig::new(dir.join("plugin-cache"), paths.settings.clone())
        .with_deadline_scale(crate::support::TEST_DEADLINE_SCALE)
        .with_plugins_dir(paths.plugins_dir.clone());
    cx.set_global(PluginManager::with_parts(
        config,
        secrets.clone(),
        secrets,
        Arc::new(NoHttp),
    ));
}

#[gpui::test]
async fn a_plugin_panel_talks_to_the_workspace_of_its_pane(cx: &mut TestAppContext) {
    let t = two_panes_with(cx, "{}", FakeFactory::default(), install_plugins);
    let bridge = cx.update(|cx| cx.global::<UiBridge>().clone());
    let call = bridge.call(
        "github",
        UiRequest::OpenPanel {
            panel_id: "pull-request".into(),
            tree: ViewTree {
                nodes: vec![Node {
                    id: Some("title".into()),
                    parent: None,
                    kind: NodeKind::Heading("A pull request".into()),
                }],
                header: None,
            },
        },
    );
    settle(cx);
    let Ok(UiReply::View(view)) = futures::executor::block_on(call) else {
        panic!("no panel");
    };
    let panel = t
        .window
        .update(cx, |v, _, cx| v.plugin_panel(cx).cloned())
        .unwrap()
        .expect("the panel is in the focused pane");
    keys(cx, &t, FOCUS_LEFT);
    assert_eq!(chrome(cx, &t), "w1");

    let notified = Rc::new(RefCell::new(Vec::new()));
    let _subs: Vec<_> = ["w1", "w2"]
        .into_iter()
        .map(|id| {
            let (s, log) = (session(cx, &t, id), notified.clone());
            cx.update(|cx| cx.observe(&s, move |_, _| log.borrow_mut().push(id)))
        })
        .collect();
    let ui = cx.update(|cx| cx.global::<PluginUiHandle>().0.clone());
    ui.update(cx, |_, cx| cx.emit(PluginUiEvent::Refresh(view.clone())));
    let log = notified.clone();
    settle_until(cx, move |_| !log.borrow().is_empty());
    assert_eq!(*notified.borrow(), ["w2"], "a refresh");

    notified.borrow_mut().clear();
    panel.update(cx, |_, cx| {
        cx.emit(PluginPanelEvent::View(ViewEvent::Tab {
            node: "tabs".into(),
            index: 1,
        }))
    });
    let log = notified.clone();
    settle_until(cx, move |_| !log.borrow().is_empty());
    assert_eq!(*notified.borrow(), ["w2"], "a click in the panel");
}

#[gpui::test]
async fn a_pane_filled_by_a_rail_click_is_no_longer_beside(cx: &mut TestAppContext) {
    let t = two_panes(cx, "{}");
    keys(cx, &t, CLOSE);
    keys(cx, &t, SPLIT_RIGHT);
    keys(cx, &t, "escape");
    keys(cx, &t, FOCUS_LEFT);
    switch(cx, &t, "w2");
    keys(cx, &t, FOCUS_RIGHT);
    switch(cx, &t, "w3");
    switch(cx, &t, "w1");
    assert_eq!(focused_pane(cx, &t), Some(1));
    assert_eq!(chrome(cx, &t), "w1");

    post(cx, &t, 0, "2.000000");
    assert_eq!(t.shown.0.borrow().len(), 0, "the message is on screen");
    assert!(!unread(cx, &t, "w1"));
}

#[gpui::test]
async fn a_rail_click_on_a_workspace_that_cannot_start_keeps_the_other_panes(
    cx: &mut TestAppContext,
) {
    let factory = FakeFactory::default()
        .with_start_error(key("w3"), ProviderError::Network("offline".into()));
    let t = two_panes_with(cx, "{}", factory, |_, _| {});
    switch(cx, &t, "w3");
    let shown = contents(cx, &t);
    assert_eq!(shown.len(), 2, "no pane is closed");
    assert_eq!(shown[0], "D1");
    keys(cx, &t, FOCUS_LEFT);
    assert_eq!(chrome(cx, &t), "w1");
    assert_eq!(contents(cx, &t)[0], "D1");
}

/// A direct message asked for in one workspace fails after the focus moved to
/// a pane of another: it is still said, and its empty pane still goes.
#[gpui::test]
async fn a_direct_message_failing_beside_leaves_no_empty_pane(cx: &mut TestAppContext) {
    let t = two_panes(cx, "{}");
    let p = t.e.providers[1].clone();
    p.hold(Op::OpenDirect);
    p.fail_next(Op::OpenDirect, ProviderError::RateLimited);
    keys(cx, &t, SWITCHER);
    vcx(cx, &t).simulate_input("Bo");
    settle(cx);
    keys(cx, &t, CONFIRM_IN_SPLIT);
    assert_eq!(contents(cx, &t), ["D1", "D1", "empty"]);
    keys(cx, &t, FOCUS_LEFT);
    keys(cx, &t, FOCUS_LEFT);
    assert_eq!(chrome(cx, &t), "w1");
    p.release();
    settle(cx);
    assert_eq!(contents(cx, &t), ["D1", "D1"]);
    assert_eq!(focused_pane(cx, &t), Some(0));
    let said = cx.update(|cx| crate::support::toast_title(cx, "shell-dm-failed"));
    assert!(said.is_some(), "the direct message failed");
}

/// The focused right pane shows w1's `D5` and the left one kept its `D1`.
#[track_caller]
fn assert_filled(cx: &mut TestAppContext, t: &Two) {
    assert_eq!(contents(cx, t)[0], "D1", "the pane of w1 keeps its own");
    assert!(
        contents(cx, t)[1].starts_with("D5"),
        "{:?}",
        contents(cx, t)
    );
    assert_eq!(focused_pane(cx, t), Some(1));
    assert_eq!(chrome(cx, t), "w1");
}

#[gpui::test]
async fn navigating_to_another_workspace_fills_the_focused_pane(cx: &mut TestAppContext) {
    let t = two_panes(cx, "{}");
    t.window
        .update(cx, |v, window, cx| {
            v.navigate(key("w1"), cid("D5"), None, window, cx)
        })
        .unwrap();
    settle(cx);
    assert_filled(cx, &t);
}

#[gpui::test]
async fn a_notification_of_another_workspace_fills_the_focused_pane(cx: &mut TestAppContext) {
    let t = two_panes(cx, "{}");
    t.e.providers[0].push_event(ProviderEvent::MessagePosted(msg("D5", "2.000000", "hey")));
    settle(cx);
    assert_eq!(t.shown.0.borrow().len(), 1);
    let clicked = tag(&t.shown.0.borrow()[0]);
    assert!(cx.update(|cx| Notifications::handle_response(&clicked, cx)));
    settle(cx);
    assert_filled(cx, &t);
}

#[gpui::test]
async fn a_thread_link_to_another_workspace_fills_the_focused_pane(cx: &mut TestAppContext) {
    let t = two_panes(cx, "{}");
    let link = format!("parla://{}/w1/thread/D5/1.000000", key("w1").provider.0);
    t.window
        .update(cx, |v, window, cx| v.open_link_url(link, window, cx))
        .unwrap();
    settle(cx);
    assert_filled(cx, &t);
    assert_eq!(contents(cx, &t)[1], "D5 thread:D5/1.000000");
}

fn offline() -> ProviderError {
    ProviderError::Network("offline".into())
}

/// Two panes with w3, which could not start, in the focused right one.
fn two_panes_and_w3(cx: &mut TestAppContext, factory: FakeFactory) -> Two {
    let t = two_panes_with(cx, "{}", factory, |_, _| {});
    switch(cx, &t, "w3");
    t
}

/// The window's workspace: the focused pane's, with or without a session.
fn window_workspace(cx: &mut TestAppContext, t: &Two) -> Option<WorkspaceKey> {
    let window = t.window.window_id();
    t.w.read_with(cx, |w, _| w.shown_in(window).cloned())
}

/// Whether the right pane, and no other, says that its workspace failed.
fn right_pane_says_it_failed(cx: &mut TestAppContext, t: &Two) -> bool {
    let mut vcx = vcx(cx, t);
    let pane = vcx.debug_bounds("pane-1").expect("a right pane");
    let strip = vcx.debug_bounds("error-banner");
    strip.is_some_and(|strip| pane.contains(&strip.center()))
}

#[gpui::test]
async fn a_pane_whose_workspace_cannot_start_keeps_it_and_the_focus(cx: &mut TestAppContext) {
    let factory = FakeFactory::default().with_start_error(key("w3"), offline());
    let t = two_panes_and_w3(cx, factory);
    assert!(right_pane_says_it_failed(cx, &t), "with the focus");
    keys(cx, &t, FOCUS_LEFT);
    assert_eq!(chrome(cx, &t), "w1");
    assert!(right_pane_says_it_failed(cx, &t), "without the focus");

    let click = |cx: &mut TestAppContext, t: &Two| {
        let mut vcx = vcx(cx, t);
        let pane = vcx.debug_bounds("pane-1").expect("a right pane");
        vcx.simulate_click(pane.center(), Default::default());
        settle(cx);
    };
    for by_key in [true, false] {
        if by_key {
            keys(cx, &t, FOCUS_RIGHT);
        } else {
            keys(cx, &t, FOCUS_LEFT);
            click(cx, &t);
        }
        assert_eq!(focused_pane(cx, &t), Some(1), "by key: {by_key}");
        assert_eq!(window_workspace(cx, &t), Some(key("w3")));
        assert_eq!(contents(cx, &t), ["D1", "empty"]);
        assert!(right_pane_says_it_failed(cx, &t));
    }
    // A rail click on it from the other pane comes back to it.
    keys(cx, &t, FOCUS_LEFT);
    switch(cx, &t, "w3");
    assert_eq!(focused_pane(cx, &t), Some(1));
    assert_eq!(contents(cx, &t), ["D1", "empty"]);
}

#[gpui::test]
async fn quitting_beside_a_workspace_that_cannot_start_saves_every_draft(cx: &mut TestAppContext) {
    let factory = FakeFactory::default().with_start_error(key("w3"), offline());
    let t = two_panes_with(cx, "{}", factory, |_, _| {});
    keys(cx, &t, FOCUS_LEFT);
    let left = t
        .window
        .update(cx, |v, _, cx| v.composer(cx).unwrap().clone())
        .unwrap();
    keys(cx, &t, FOCUS_RIGHT);
    type_text(cx, &t, "right words");
    switch(cx, &t, "w3");
    assert_eq!(draft(cx, &t, "w2").as_deref(), Some("right words"));

    left.update(cx, |c, cx| c.set_text("left words".into(), cx));
    settle(cx);
    let quit = t.window.update(cx, |v, _, cx| v.save_drafts(cx)).unwrap();
    settle(cx);
    drop(quit);
    assert_eq!(draft(cx, &t, "w1").as_deref(), Some("left words"));
}

#[gpui::test]
async fn a_focused_pane_fills_when_its_workspace_starts_late(cx: &mut TestAppContext) {
    let factory = FakeFactory::default().with_first_start_error(key("w3"), offline());
    let t = two_panes_and_w3(cx, factory);
    assert!(right_pane_says_it_failed(cx, &t));
    t.w.update(cx, |w, cx| w.retry(&key("w3"), cx));
    settle(cx);
    assert!(!right_pane_says_it_failed(cx, &t));
    assert_eq!(focused_pane(cx, &t), Some(1));
    assert_eq!(chrome(cx, &t), "w3");
    open(cx, &t, "w3");
    assert_eq!(contents(cx, &t), ["D1", "D1"]);
}

#[gpui::test]
async fn an_unfocused_pane_fills_when_its_workspace_starts_late(cx: &mut TestAppContext) {
    let factory = FakeFactory::default().with_first_start_error(key("w3"), offline());
    let t = two_panes_and_w3(cx, factory);
    keys(cx, &t, FOCUS_LEFT);
    t.w.update(cx, |w, cx| w.retry(&key("w3"), cx));
    settle(cx);
    assert!(!right_pane_says_it_failed(cx, &t));
    // What the session opens when it knows its last conversation.
    open(cx, &t, "w3");
    assert_eq!(contents(cx, &t), ["D1", "D1"]);
    assert_eq!(focused_pane(cx, &t), Some(0), "the focus stays");
    assert_eq!(chrome(cx, &t), "w1");
    keys(cx, &t, FOCUS_RIGHT);
    assert_eq!(chrome(cx, &t), "w3");
    assert_eq!(contents(cx, &t), ["D1", "D1"]);
}

const THREAD: &str = "thread:D1/1.000000";

fn root() -> domain::MessageId {
    msg("D1", "1.000000", "").id
}

fn timeline(cx: &mut TestAppContext, t: &Two) -> Entity<components::Timeline<WorkspaceSession>> {
    t.window
        .update(cx, |v, _, cx| v.timeline(cx).unwrap().clone())
        .unwrap()
}

/// What a message of `from`'s timeline asks for, wherever the focus is.
fn ask(
    cx: &mut TestAppContext,
    from: &Entity<components::Timeline<WorkspaceSession>>,
    event: components::TimelineEvent,
) {
    from.update(cx, |_, cx| cx.emit(event));
    settle(cx);
}

fn thread_draft(cx: &mut TestAppContext, t: &Two, id: &str) -> Option<String> {
    let key = DraftKey {
        conversation: cid("D1"),
        thread: Some(root().ts),
    };
    session(cx, t, id).read_with(cx, |s, _| s.draft(&key).map(|d| d.text.to_string()))
}

fn thread_held(cx: &mut TestAppContext, t: &Two, id: &str) -> bool {
    session(cx, t, id).read_with(cx, |s, _| s.state().threads.contains_key(&root()))
}

/// w1's `D1`, w2's `D1` and, in the focused third pane, a thread of w2's with
/// text in its composer. It was asked for while w1's pane had the focus.
fn three_panes_with_a_thread(cx: &mut TestAppContext, factory: FakeFactory) -> Two {
    let t = two_panes_with(cx, "{}", factory, |_, _| {});
    vcx(cx, &t).simulate_resize(gpui::size(gpui::px(2400.0), gpui::px(900.0)));
    settle(cx);
    let right = timeline(cx, &t);
    keys(cx, &t, FOCUS_LEFT);
    ask(
        cx,
        &right,
        components::TimelineEvent::OpenThreadInSplit(root()),
    );
    assert_eq!(contents(cx, &t), ["D1", "D1", THREAD]);
    assert_eq!(focused_pane(cx, &t), Some(2));
    assert_eq!(chrome(cx, &t), "w2");
    assert!(thread_held(cx, &t, "w2") && !thread_held(cx, &t, "w1"));
    t.window
        .update(cx, |v, _, cx| {
            let composer = v.thread_panel(cx).unwrap().read(cx).composer().clone();
            composer.update(cx, |c, cx| c.set_text("a reply".into(), cx));
        })
        .unwrap();
    settle(cx);
    t
}

#[gpui::test]
async fn a_thread_opens_beside_the_timeline_and_in_the_workspace_it_was_asked_from(
    cx: &mut TestAppContext,
) {
    let t = two_panes(cx, "{}");
    let right = timeline(cx, &t);
    keys(cx, &t, FOCUS_LEFT);
    let left = timeline(cx, &t);
    // The same conversation id in both: only the workspace tells them apart.
    ask(cx, &right, components::TimelineEvent::OpenThread(root()));
    assert_eq!(contents(cx, &t), ["D1".to_string(), format!("D1 {THREAD}")]);
    assert_eq!(focused_pane(cx, &t), Some(1));
    assert_eq!(chrome(cx, &t), "w2");
    ask(cx, &left, components::TimelineEvent::OpenThread(root()));
    let both = format!("D1 {THREAD}");
    assert_eq!(contents(cx, &t), [both.clone(), both]);
    assert_eq!(focused_pane(cx, &t), Some(0));
    assert_eq!(chrome(cx, &t), "w1");
}

#[gpui::test]
async fn a_thread_pane_keeps_to_its_own_workspace(cx: &mut TestAppContext) {
    let t = three_panes_with_a_thread(cx, FakeFactory::default());
    keys(cx, &t, FOCUS_LEFT);
    keys(cx, &t, FOCUS_LEFT);
    assert_eq!(chrome(cx, &t), "w1");
    let quit = t.window.update(cx, |v, _, cx| v.save_drafts(cx)).unwrap();
    settle(cx);
    drop(quit);
    assert_eq!(thread_draft(cx, &t, "w2").as_deref(), Some("a reply"));
    assert_eq!(thread_draft(cx, &t, "w1"), None);

    // w1's conversation goes: w2's thread has the same id and stays.
    session(cx, &t, "w1").update(cx, |_, cx| {
        cx.emit(parla::session::SessionEvent::ConversationsClosed(vec![
            cid("D1"),
        ]))
    });
    settle(cx);
    assert_eq!(contents(cx, &t)[1..], ["D1", THREAD]);

    keys(cx, &t, FOCUS_RIGHT);
    keys(cx, &t, FOCUS_RIGHT);
    assert_eq!(focused_pane(cx, &t), Some(2));
    assert_eq!(chrome(cx, &t), "w2");
}

#[gpui::test]
async fn back_and_forward_in_a_thread_pane_cross_workspaces(cx: &mut TestAppContext) {
    let t = three_panes_with_a_thread(cx, FakeFactory::default());
    let go = |cx: &mut TestAppContext, ws: &str, c: &str| {
        t.window
            .update(cx, |v, window, cx| {
                v.navigate(key(ws), cid(c), None, window, cx)
            })
            .unwrap();
        settle(cx);
    };
    go(cx, "w1", "D5");
    assert_eq!(contents(cx, &t), ["D1", "D1", "D5"]);
    assert_eq!(chrome(cx, &t), "w1");
    assert!(!thread_held(cx, &t, "w2"), "the thread is let go");
    assert_eq!(thread_draft(cx, &t, "w2").as_deref(), Some("a reply"));
    go(cx, "w3", "D1");
    assert_eq!(chrome(cx, &t), "w3");
    for (back, ws, shown) in [(true, "w1", "D5"), (false, "w3", "D1")] {
        t.window
            .update(cx, |v, window, cx| {
                if back {
                    v.go_back(window, cx)
                } else {
                    v.go_forward(window, cx)
                }
            })
            .unwrap();
        settle(cx);
        assert_eq!(contents(cx, &t), ["D1", "D1", shown], "back: {back}");
        assert_eq!(focused_pane(cx, &t), Some(2), "back: {back}");
        assert_eq!(chrome(cx, &t), ws, "back: {back}");
    }
}

#[gpui::test]
async fn a_thread_pane_moved_to_a_workspace_that_cannot_start_keeps_its_draft(
    cx: &mut TestAppContext,
) {
    let factory = FakeFactory::default().with_start_error(key("w3"), offline());
    let t = three_panes_with_a_thread(cx, factory);
    switch(cx, &t, "w3");
    assert_eq!(contents(cx, &t), ["D1", "D1", "empty"]);
    assert_eq!(focused_pane(cx, &t), Some(2));
    assert_eq!(window_workspace(cx, &t), Some(key("w3")));
    assert!(!thread_held(cx, &t, "w2"), "the thread is let go");
    assert_eq!(thread_draft(cx, &t, "w2").as_deref(), Some("a reply"));
}

#[gpui::test]
async fn a_rail_click_goes_to_the_pane_with_a_screen_of_that_workspace(cx: &mut TestAppContext) {
    let t = two_panes(cx, "{}");
    keys(cx, &t, FOCUS_LEFT);
    t.window
        .update(cx, |v, window, cx| v.open_scheduled(window, cx))
        .unwrap();
    settle(cx);
    keys(cx, &t, FOCUS_RIGHT);
    assert_eq!(chrome(cx, &t), "w2");
    assert_eq!(contents(cx, &t), ["D1 screen:Scheduled", "D1"]);
    switch(cx, &t, "w1");
    assert_eq!(focused_pane(cx, &t), Some(0));
    assert_eq!(chrome(cx, &t), "w1");
    assert_eq!(contents(cx, &t), ["D1 screen:Scheduled", "D1"]);
}
