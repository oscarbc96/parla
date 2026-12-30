//! With panes of two or more workspaces in one window, each pane header says
//! which workspace its conversation, thread or screen belongs to.

use std::sync::Arc;

use crate::support::*;
use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, msg, uid};
use domain::{Capabilities, ConversationId};
use gpui::{
    Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, WindowHandle, point, px,
};
use parla::root_view::{Pane, RootView};
use parla::session::WorkspaceSession;
use parla::workspaces::{Workspaces, WorkspacesHandle};
use settings::ConfigPaths;

const MAC: bool = cfg!(target_os = "macos");
const SPLIT_RIGHT: &str = if MAC { "cmd-d" } else { "ctrl-alt-d" };
const CLOSE: &str = if MAC { "cmd-w" } else { "ctrl-w" };

/// Each workspace is named like its id.
const SHORT: [&str; 2] = ["Northwind", "Contoso"];

/// A conversation name no narrow header has room for.
const LONG_NAME: &str = "quarterly-planning-and-vendor-onboarding-review";

/// Window widths, the last one for two panes near `LAYOUT_TIMELINE_MIN`.
const WIDTHS: [f32; 7] = [2400.0, 1500.0, 1300.0, 1150.0, 1060.0, 1000.0, 972.0];

struct Window {
    _e: Env,
    _dir: tempfile::TempDir,
    w: Entity<Workspaces>,
    window: WindowHandle<RootView>,
    ids: [&'static str; 2],
}

/// A window showing `#general` of the first workspace, in one pane.
fn one_pane(cx: &mut TestAppContext, ids: [&'static str; 2]) -> Window {
    let providers: Vec<Arc<FakeProvider>> = ids
        .iter()
        .map(|id| {
            let caps = Capabilities {
                threads: true,
                scheduled_send: true,
                ..Default::default()
            };
            let p = Arc::new(FakeProvider::new(id, uid("u1")).with_capabilities(caps));
            p.set_workspace_name(id);
            p.add_conversation(conv("C1", "general"));
            p.add_conversation(conv("C2", "random"));
            let mut long = conv("C3", LONG_NAME);
            long.member_count = Some(42);
            p.add_conversation(long);
            p.add_member(member("u1", "Me"));
            p.add_message(msg("C1", "1.000000", "hi"));
            p.add_message(msg("C2", "1.000000", "hello"));
            p
        })
        .collect();
    let e = env_with_factory(cx, "{}", providers, FakeFactory::default());
    let dir = tempfile::tempdir().unwrap();
    let w = workspaces(cx, &e);
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let (data, cache) = (dir.path().join("data"), dir.path().join("cache"));
    cx.update(|cx| {
        parla::init_without_watcher(cx, ConfigPaths::at(&config));
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        cx.set_global(parla::removal::AppDirs { data, cache });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let registry = e.registry.clone();
    let first = ids[0];
    let window = cx.add_window(move |window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces_on(&registry, w, Some(key(first)), window, cx)
    });
    settle(cx);
    let t = Window {
        _e: e,
        _dir: dir,
        w,
        window,
        ids,
    };
    window
        .update(cx, |_, window, _| window.activate_window())
        .unwrap();
    open(cx, &t, 0, "C1");
    window
        .update(cx, |v, window, cx| v.focus_pane(Pane::Composer, window, cx))
        .unwrap();
    settle(cx);
    t
}

/// The first workspace's `#general` on the left, the second's on the focused
/// right.
fn two_workspaces(cx: &mut TestAppContext, ids: [&'static str; 2]) -> Window {
    let t = one_pane(cx, ids);
    split(cx, &t);
    switch(cx, &t, 1);
    open(cx, &t, 1, "C1");
    t
}

fn vcx(cx: &mut TestAppContext, t: &Window) -> VisualTestContext {
    VisualTestContext::from_window(t.window.into(), cx)
}

fn keys(cx: &mut TestAppContext, t: &Window, keystrokes: &str) {
    vcx(cx, t).simulate_keystrokes(keystrokes);
    settle(cx);
}

fn split(cx: &mut TestAppContext, t: &Window) {
    keys(cx, t, SPLIT_RIGHT);
    keys(cx, t, "escape");
}

/// A rail click in the window.
fn switch(cx: &mut TestAppContext, t: &Window, i: usize) {
    let window = t.window.window_id();
    let ws = key(t.ids[i]);
    t.w.update(cx, |w, cx| w.activate_in(Some(window), &ws, cx));
    settle(cx);
}

fn session(cx: &mut TestAppContext, t: &Window, i: usize) -> Entity<WorkspaceSession> {
    let ws = key(t.ids[i]);
    t.w.read_with(cx, |w, _| w.session(&ws))
        .expect("the workspace has a session")
}

fn open(cx: &mut TestAppContext, t: &Window, i: usize, c: &str) {
    let c: ConversationId = cid(c);
    session(cx, t, i).update(cx, |s, cx| s.open(c, cx));
    settle(cx);
}

fn frames(cx: &mut TestAppContext, t: &Window) {
    for _ in 0..2 {
        vcx(cx, t).update(|window, _| window.refresh());
        settle(cx);
    }
}

/// The bounds of the name of `ws` in a pane header, when one is drawn.
fn mark(cx: &mut TestAppContext, t: &Window, ws: &str) -> Option<gpui::Bounds<gpui::Pixels>> {
    frames(cx, t);
    vcx(cx, t).debug_bounds(format!("pane-workspace-{ws}").leak())
}

fn bounds(cx: &mut TestAppContext, t: &Window, id: &'static str) -> gpui::Bounds<gpui::Pixels> {
    frames(cx, t);
    vcx(cx, t)
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"))
}

fn inside(a: gpui::Bounds<gpui::Pixels>, b: gpui::Bounds<gpui::Pixels>) -> bool {
    a.left() >= b.left() && a.right() <= b.right() && a.top() >= b.top() && a.bottom() <= b.bottom()
}

/// Every accessible label in the window, without Fluent's isolation marks.
fn labels(cx: &mut TestAppContext, t: &Window) -> Vec<String> {
    let mut vcx = vcx(cx, t);
    vcx.simulate_accessibility_activation();
    frames(cx, t);
    let json = vcx
        .update(|w, _| w.debug_a11y_tree_json())
        .expect("accessibility is active");
    let tree: serde_json::Value = serde_json::from_str(&json).unwrap();
    tree["nodes"]
        .as_object()
        .expect("nodes")
        .values()
        .filter_map(|n| n["aria"]["label"].as_str())
        .map(|l| l.replace(['\u{2068}', '\u{2069}'], ""))
        .collect()
}

#[gpui::test]
async fn panes_of_two_workspaces_each_name_theirs(cx: &mut TestAppContext) {
    let t = two_workspaces(cx, SHORT);
    for (ws, pane) in [(SHORT[0], "pane-0"), (SHORT[1], "pane-1")] {
        let name = mark(cx, &t, ws).unwrap_or_else(|| panic!("{ws} is named"));
        assert!(inside(name, bounds(cx, &t, pane)), "{ws} in {pane}");
    }
    let labels = labels(cx, &t);
    for expected in [
        "Pane 1 of 2, general, Northwind",
        "Pane 2 of 2, general, Contoso",
        "Conversation options for general, Contoso",
    ] {
        assert!(
            labels.iter().any(|l| l == expected),
            "{expected}: {labels:?}"
        );
    }
}

#[gpui::test]
async fn panes_of_one_workspace_name_none(cx: &mut TestAppContext) {
    let t = one_pane(cx, SHORT);
    assert!(mark(cx, &t, SHORT[0]).is_none(), "one pane");
    split(cx, &t);
    open(cx, &t, 0, "C2");
    assert!(mark(cx, &t, SHORT[0]).is_none(), "one workspace, two panes");
    let labels = labels(cx, &t);
    assert!(
        labels.iter().any(|l| l == "Pane 2 of 2, random"),
        "{labels:?}"
    );
}

#[gpui::test]
async fn the_name_follows_what_the_pane_shows(cx: &mut TestAppContext) {
    let t = one_pane(cx, SHORT);
    split(cx, &t);
    open(cx, &t, 0, "C2");
    assert!(mark(cx, &t, SHORT[0]).is_none(), "one workspace");
    // The focused pane moves to the second workspace.
    switch(cx, &t, 1);
    open(cx, &t, 1, "C1");
    assert!(mark(cx, &t, SHORT[0]).is_some());
    assert!(mark(cx, &t, SHORT[1]).is_some());
    keys(cx, &t, CLOSE);
    assert!(mark(cx, &t, SHORT[0]).is_none(), "one pane left");
    assert!(mark(cx, &t, SHORT[1]).is_none(), "one pane left");
}

#[gpui::test]
async fn a_screen_pane_names_its_workspace(cx: &mut TestAppContext) {
    let t = two_workspaces(cx, SHORT);
    t.window
        .update(cx, |v, window, cx| v.open_scheduled(window, cx))
        .unwrap();
    settle(cx);
    let name = mark(cx, &t, SHORT[1]).expect("the screen names its workspace");
    assert!(inside(name, bounds(cx, &t, "pane-1")));
    let labels = labels(cx, &t);
    assert!(
        labels
            .iter()
            .any(|l| l == "Pane 2 of 2, Scheduled, Contoso"),
        "{labels:?}"
    );
}

#[gpui::test]
async fn a_thread_pane_names_its_workspace(cx: &mut TestAppContext) {
    let t = two_workspaces(cx, SHORT);
    let row = bounds(cx, &t, "timeline-row-1.000000");
    let at = point(row.left() + px(120.0), row.center().y);
    let mut v = vcx(cx, &t);
    v.simulate_mouse_move(at, None, Modifiers::none());
    v.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    v.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    let item = bounds(cx, &t, "message-action-OpenThreadInSplit");
    vcx(cx, &t).simulate_click(item.center(), Modifiers::none());
    settle(cx);
    let header = bounds(cx, &t, "thread-header");
    let name = mark(cx, &t, SHORT[1]).expect("the thread names its workspace");
    // The conversation pane beside it names it too: this is the thread's.
    assert!(inside(name, header), "{name:?} in {header:?}");
    let natural = bounds(cx, &t, "thread-title").size.width;
    for width in title_widths(cx, &t, "thread-title") {
        assert!(width >= natural - px(0.5), "{width:?} of {natural:?}");
    }
}

#[gpui::test]
async fn a_narrow_header_cuts_the_workspace_name_first(cx: &mut TestAppContext) {
    const LONG: &str = "Northwind Traders International Purchasing Department";
    let t = one_pane(cx, ["Contoso", LONG]);
    split(cx, &t);
    let natural = bounds(cx, &t, "header-name").size.width;
    switch(cx, &t, 1);
    open(cx, &t, 1, "C1");
    vcx(cx, &t).simulate_resize(gpui::size(px(1300.0), px(800.0)));
    settle(cx);
    let pane = bounds(cx, &t, "pane-1");
    let name = mark(cx, &t, LONG).expect("the workspace is named");
    assert!(inside(name, pane), "{name:?} in {pane:?}");
    assert_eq!(
        bounds(cx, &t, "header-name").size.width,
        natural,
        "the conversation's name is whole"
    );
}

fn resize(cx: &mut TestAppContext, t: &Window, width: f32) {
    vcx(cx, t).simulate_resize(gpui::size(px(width), px(800.0)));
    settle(cx);
}

/// Whether the name of `ws` is on screen: with no room it is drawn below its
/// box, which clips it away.
fn shown(cx: &mut TestAppContext, t: &Window, ws: &str) -> bool {
    let Some(name) = mark(cx, t, ws) else {
        return false;
    };
    let room = vcx(cx, t).debug_bounds(format!("pane-workspace-box-{ws}").leak());
    room.is_none_or(|room| name.top() < room.bottom() && room.size.width > px(0.0))
}

/// The width of `title` at each of [`WIDTHS`].
fn title_widths(cx: &mut TestAppContext, t: &Window, title: &'static str) -> Vec<gpui::Pixels> {
    WIDTHS
        .iter()
        .map(|&w| {
            resize(cx, t, w);
            bounds(cx, t, title).size.width
        })
        .collect()
}

/// The conversation name's width and how far the star reaches past its column.
fn title_room(cx: &mut TestAppContext, t: &Window, width: f32) -> (gpui::Pixels, gpui::Pixels) {
    resize(cx, t, width);
    let name = bounds(cx, t, "header-name").size.width;
    let column = bounds(cx, t, "conversation-title");
    let star = bounds(cx, t, "header-star");
    (name, (star.right() - column.right()).max(px(0.0)))
}

#[gpui::test]
async fn the_conversation_name_always_wins(cx: &mut TestAppContext) {
    let t = one_pane(cx, SHORT);
    split(cx, &t);
    open(cx, &t, 0, "C3");
    let without: Vec<_> = WIDTHS.iter().map(|&w| title_room(cx, &t, w)).collect();
    resize(cx, &t, WIDTHS[0]);
    switch(cx, &t, 1);
    open(cx, &t, 1, "C3");
    for (w, (name, past)) in WIDTHS.into_iter().zip(without) {
        let (now_name, now_past) = title_room(cx, &t, w);
        assert!(
            now_name >= name - px(0.5),
            "at {w}: the name is {now_name:?} with the workspace, {name:?} without"
        );
        assert!(
            now_past <= past + px(0.5),
            "at {w}: the star is {now_past:?} past its column, {past:?} without"
        );
        if w == WIDTHS[0] {
            assert!(shown(cx, &t, SHORT[1]), "room to spare: named");
        }
    }
    let pane = bounds(cx, &t, "pane-1").size.width;
    assert!(pane < px(340.0), "near the minimum: {pane:?}");
    assert!(!shown(cx, &t, SHORT[1]), "no room: left out");
    let labels = labels(cx, &t);
    let expected = format!("Pane 2 of 2, {LONG_NAME}, Contoso");
    assert!(labels.contains(&expected), "{expected}: {labels:?}");
}

#[gpui::test]
async fn a_screen_title_always_wins(cx: &mut TestAppContext) {
    let t = two_workspaces(cx, SHORT);
    t.window
        .update(cx, |v, window, cx| v.open_scheduled(window, cx))
        .unwrap();
    settle(cx);
    resize(cx, &t, WIDTHS[0]);
    let natural = bounds(cx, &t, "scheduled-title").size.width;
    for (w, width) in WIDTHS
        .into_iter()
        .zip(title_widths(cx, &t, "scheduled-title"))
    {
        assert!(
            width >= natural - px(0.5),
            "at {w}: {width:?} of {natural:?}"
        );
    }
}

#[gpui::test]
async fn closing_a_window_forgets_its_screen_names(cx: &mut TestAppContext) {
    let t = two_workspaces(cx, SHORT);
    t.window
        .update(cx, |v, window, cx| v.open_scheduled(window, cx))
        .unwrap();
    settle(cx);
    assert_eq!(cx.update(|cx| components::pane_workspace::count(cx)), 1);
    t.window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    settle(cx);
    // The test platform holds a removed window while it is still the active
    // one: another comes forward, as on a desktop.
    let other = cx.add_window(|_, _| gpui::Empty);
    other
        .update(cx, |_, window, _| window.activate_window())
        .unwrap();
    settle(cx);
    assert_eq!(cx.update(|cx| components::pane_workspace::count(cx)), 0);
}
