//! A split window's panes are saved in `main_window.json` and come back at the
//! next launch, one by one as their workspaces and conversations are known.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use crate::support::*;
use domain::test_support::{Call, FakeFactory, FakeProvider, cid, conv, member, msg, uid};
use domain::{Capabilities, ConversationKind, MessageId, MessageTs, ProviderError};
use gpui::{Entity, FocusHandle, TestAppContext, VisualTestContext, WindowHandle};
use parla::root_view::{Pane, RootView};
use parla::session::WorkspaceSession;
use parla::window_state::{load_mains, main_path_in};
use parla::workspaces::{Workspaces, WorkspacesHandle};
use serde_json::{Value, json};
use settings::ConfigPaths;

const MAC: bool = cfg!(target_os = "macos");
const SPLIT_RIGHT: &str = if MAC { "cmd-d" } else { "ctrl-alt-d" };
const SPLIT_DOWN: &str = if MAC {
    "cmd-shift-d"
} else {
    "ctrl-alt-shift-d"
};

const SWITCHER: &str = if MAC { "cmd-k" } else { "ctrl-k" };
const FOCUS_RIGHT: &str = if MAC {
    "cmd-alt-right"
} else {
    "ctrl-alt-right"
};

pub(crate) struct App {
    e: Env,
    dir: tempfile::TempDir,
    w: Entity<Workspaces>,
}

/// Workspaces w1 and w2, each with the direct messages D1..D5.
pub(crate) fn app(cx: &mut TestAppContext, factory: FakeFactory) -> App {
    let providers: Vec<Arc<FakeProvider>> = ["w1", "w2"]
        .iter()
        .map(|id| {
            let caps = Capabilities {
                open_direct: true,
                ..Default::default()
            };
            let p = Arc::new(FakeProvider::new(id, uid("u1")).with_capabilities(caps));
            p.add_member(member("u1", "Me"));
            for n in 1..=5 {
                let (c, u) = (format!("D{n}"), format!("u{}", n + 1));
                let mut dm = conv(&c, "");
                dm.kind = ConversationKind::Direct;
                dm.peer = Some(uid(&u));
                p.add_conversation(dm);
                p.add_member(member(&u, &format!("Peer{n}")));
                p.add_message(msg(&c, "1.000000", "secretive words"));
            }
            p
        })
        .collect();
    let e = env_with_factory(cx, "{}", providers, factory);
    let dir = tempfile::tempdir().unwrap();
    let w = workspaces(cx, &e);
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    let paths = ConfigPaths::at(&config);
    let (data, cache) = (dir.path().join("data"), dir.path().join("cache"));
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        cx.set_global(parla::removal::AppDirs { data, cache });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    App { e, dir, w }
}

fn file(a: &App) -> PathBuf {
    main_path_in(&a.dir.path().join("data"))
}

/// The launch: opens the saved windows.
pub(crate) fn launch(cx: &mut TestAppContext) -> WindowHandle<RootView> {
    let got = Rc::new(Cell::new(None));
    let sink = got.clone();
    cx.update(|cx| parla::main_window::open_saved(true, cx, move |w, _| sink.set(w)));
    settle(cx);
    let window = got.get().expect("a window opens");
    window
        .update(cx, |_, window, _| window.activate_window())
        .unwrap();
    settle(cx);
    window
}

/// Lets the delayed write happen and closes the window.
pub(crate) fn quit(cx: &mut TestAppContext, window: WindowHandle<RootView>) {
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    settle(cx);
}

pub(crate) fn keys(cx: &mut TestAppContext, window: WindowHandle<RootView>, keystrokes: &str) {
    VisualTestContext::from_window(window.into(), cx).simulate_keystrokes(keystrokes);
    settle(cx);
}

fn session(cx: &mut TestAppContext, a: &App, id: &str) -> Entity<WorkspaceSession> {
    a.w.read_with(cx, |w, _| w.session(&key(id)))
        .expect("the workspace has a session")
}

pub(crate) fn open(cx: &mut TestAppContext, a: &App, ws: &str, c: &str) {
    session(cx, a, ws).update(cx, |s, cx| s.open(cid(c), cx));
    settle(cx);
}

fn contents(cx: &mut TestAppContext, window: WindowHandle<RootView>) -> Vec<String> {
    window.update(cx, |v, _, cx| v.split_contents(cx)).unwrap()
}

#[track_caller]
pub(crate) fn wait_contents(
    cx: &mut TestAppContext,
    window: WindowHandle<RootView>,
    want: &[&str],
) {
    let want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while contents(cx, window) != want && std::time::Instant::now() < deadline {
        settle(cx);
    }
    assert_eq!(contents(cx, window), want);
}

fn focused(cx: &mut TestAppContext, window: WindowHandle<RootView>) -> Option<usize> {
    window
        .update(cx, |v, window, cx| {
            v.split_focus_handles(cx)
                .iter()
                .position(|h| h.contains_focused(window, cx))
        })
        .unwrap()
}

/// The saved panes of the front window.
pub(crate) fn saved_panes(a: &App) -> Value {
    let v: Value = serde_json::from_slice(&std::fs::read(file(a)).unwrap()).unwrap();
    v["windows"][0]["panes"].clone()
}

pub(crate) const WS1: &str = "fake/w1";
const WS2: &str = "fake/w2";

fn ws(id: &str) -> String {
    key(id).to_string()
}

pub(crate) fn leaf(id: u32) -> Value {
    json!({ "leaf": id })
}

pub(crate) fn row(ratio: f32, first: Value, second: Value) -> Value {
    json!({ "split": { "axis": "row", "ratio": ratio, "first": first, "second": second } })
}

pub(crate) fn conversation(ws: &str, id: &str) -> Value {
    json!({ "ws": ws, "kind": "conversation", "id": id })
}

/// A saved panes value: `root` over panes 0.. holding `contents`.
pub(crate) fn panes(root: Value, focused: u32, contents: &[Value]) -> Value {
    let map: serde_json::Map<String, Value> = contents
        .iter()
        .enumerate()
        .map(|(i, c)| (i.to_string(), c.clone()))
        .collect();
    json!({
        "tree": { "root": root, "focused": focused, "zoomed": null, "next_id": contents.len() },
        "contents": map,
    })
}

/// Writes a `main_window.json` of one window on w1 with `panes`.
pub(crate) fn write(a: &App, panes: Option<Value>) {
    let bounds = json!({ "x": 10.0, "y": 10.0, "width": 1200.0, "height": 800.0 });
    let mut entry = json!({ "workspace": ws("w1"), "bounds": bounds });
    if let Some(panes) = panes {
        entry["panes"] = panes;
    }
    let file_json = json!({ "bounds": bounds, "windows": [entry], "sidebar": { "width": 300.0 } });
    std::fs::write(file(a), serde_json::to_vec(&file_json).unwrap()).unwrap();
}

#[test]
fn workspace_keys_print_as_the_tests_write_them() {
    assert_eq!((ws("w1").as_str(), ws("w2").as_str()), (WS1, WS2));
}

#[gpui::test]
async fn three_panes_come_back_after_a_restart(cx: &mut TestAppContext) {
    let a = app(cx, FakeFactory::default());
    let window = launch(cx);
    open(cx, &a, "w1", "D1");
    keys(cx, window, SPLIT_RIGHT);
    keys(cx, window, "escape");
    open(cx, &a, "w1", "D2");
    keys(cx, window, SPLIT_DOWN);
    keys(cx, window, "escape");
    let id = window.window_id();
    a.w.update(cx, |w, cx| w.activate_in(Some(id), &key("w2"), cx));
    settle(cx);
    open(cx, &a, "w2", "D3");
    assert_eq!(contents(cx, window), ["D1", "D2", "D3"]);
    quit(cx, window);

    let saved = saved_panes(&a);
    assert_eq!(saved["contents"].as_object().map(|m| m.len()), Some(3));
    assert_eq!(saved["contents"]["0"], conversation(WS1, "D1"));
    assert_eq!(saved["contents"]["2"], conversation(WS2, "D3"));
    let text = String::from_utf8(std::fs::read(file(&a)).unwrap()).unwrap();
    assert!(
        !text.contains("secretive") && !text.contains("Peer"),
        "{text}"
    );

    let window = launch(cx);
    wait_contents(cx, window, &["D1", "D2", "D3"]);
    assert_eq!(focused(cx, window), Some(2));
    let selected = |cx: &mut TestAppContext, id: &str| {
        session(cx, &a, id).read_with(cx, |s, _| s.selected().cloned())
    };
    assert_eq!(selected(cx, "w2"), Some(cid("D3")));
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    assert_eq!(saved_panes(&a), saved, "what came back is what is saved");
}

/// Only a split of yours slides: panes that come back are just there.
#[gpui::test]
async fn restored_panes_do_not_slide_in(cx: &mut TestAppContext) {
    let a = app(cx, FakeFactory::default());
    let contents_saved = [conversation(WS1, "D1"), conversation(WS1, "D2")];
    write(
        &a,
        Some(panes(row(0.5, leaf(0), leaf(1)), 0, &contents_saved)),
    );
    // The host's own "Reduce motion" switch must not decide this test.
    cx.update(|cx| {
        components::set_motion(cx, components::Motion::Live);
        cx.set_reduce_motion(false);
    });
    let window = launch(cx);
    wait_contents(cx, window, &["D1", "D2"]);
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    assert!(vcx.debug_bounds("pane-1").is_some());
    assert!(vcx.debug_bounds("pane-ground-0").is_none(), "at once");
    vcx.simulate_keystrokes(SPLIT_DOWN);
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("pane-ground-0").is_some(),
        "a split slides"
    );
}

#[gpui::test]
async fn a_popped_out_pane_does_not_come_back_as_a_pane(cx: &mut TestAppContext) {
    let pop = if cfg!(target_os = "macos") {
        "cmd-shift-o"
    } else {
        "ctrl-shift-o"
    };
    let a = app(cx, FakeFactory::default());
    let window = launch(cx);
    open(cx, &a, "w1", "D1");
    keys(cx, window, SPLIT_RIGHT);
    keys(cx, window, "escape");
    open(cx, &a, "w1", "D2");
    window
        .update(cx, |v, window, cx| v.focus_pane(Pane::Composer, window, cx))
        .unwrap();
    settle(cx);
    keys(cx, window, pop);
    assert_eq!(contents(cx, window), ["D1"]);
    quit(cx, window);

    let window = launch(cx);
    wait_contents(cx, window, &["D1"]);
}

#[gpui::test]
async fn an_old_file_gives_one_pane(cx: &mut TestAppContext) {
    let a = app(cx, FakeFactory::default());
    write(&a, None);
    let window = launch(cx);
    assert_eq!(contents(cx, window).len(), 1);
}

#[gpui::test]
async fn an_unknown_kind_restores_an_empty_pane(cx: &mut TestAppContext) {
    let a = app(cx, FakeFactory::default());
    let hologram = json!({ "ws": WS1, "kind": "hologram", "beam": 3 });
    let tree = row(0.3, leaf(0), leaf(1));
    write(
        &a,
        Some(panes(tree, 0, &[conversation(WS1, "D2"), hologram])),
    );
    let window = launch(cx);
    wait_contents(cx, window, &["D2", "empty"]);
    assert_eq!(focused(cx, window), Some(0));
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    let ratio = saved_panes(&a)["tree"]["root"]["split"]["ratio"].as_f64();
    assert!(ratio.is_some_and(|r| (r - 0.3).abs() < 1e-6), "{ratio:?}");
}

#[gpui::test]
async fn a_conversation_or_workspace_that_is_gone_restores_empty(cx: &mut TestAppContext) {
    let a = app(cx, FakeFactory::default());
    let tree = row(0.5, leaf(0), row(0.5, leaf(1), leaf(2)));
    let contents_saved = [
        conversation(WS1, "D1"),
        conversation(WS1, "D99"),
        conversation("fake/removed", "D1"),
    ];
    write(&a, Some(panes(tree, 0, &contents_saved)));
    let window = launch(cx);
    wait_contents(cx, window, &["D1", "empty", "empty"]);
}

#[gpui::test]
async fn damaged_panes_leave_the_rest_of_the_file(cx: &mut TestAppContext) {
    let a = app(cx, FakeFactory::default());
    write(&a, Some(json!({ "tree": 7, "contents": "no" })));
    assert_eq!(load_mains(&file(&a)).len(), 1);
    let window = launch(cx);
    assert_eq!(contents(cx, window).len(), 1);
    let kept = load_mains(&file(&a));
    assert_eq!(kept[0].workspace, Some(key("w1")));
    assert_eq!(f32::from(kept[0].window.bounds.size.width), 1200.0);
    assert_eq!(
        parla::window_state::load_sidebar(&file(&a)).and_then(|s| s.width),
        Some(300.0)
    );
}

#[gpui::test]
async fn panes_beyond_the_cap_are_dropped_and_the_focused_one_kept(cx: &mut TestAppContext) {
    let a = app(cx, FakeFactory::default());
    let tree = row(
        0.5,
        row(0.5, leaf(0), leaf(1)),
        row(0.5, leaf(2), row(0.5, leaf(3), leaf(4))),
    );
    let five: Vec<Value> = (1..=5)
        .map(|n| conversation(WS1, &format!("D{n}")))
        .collect();
    write(&a, Some(panes(tree, 4, &five)));
    let window = launch(cx);
    wait_contents(cx, window, &["D1", "D2", "D3", "D5"]);
    assert_eq!(focused(cx, window), Some(3));
}

#[gpui::test]
async fn a_screen_and_a_thread_come_back(cx: &mut TestAppContext) {
    let a = app(cx, FakeFactory::default());
    let tree = row(0.5, leaf(0), row(0.5, leaf(1), leaf(2)));
    let contents_saved = [
        conversation(WS1, "D1"),
        json!({ "ws": WS1, "kind": "screen", "screen": "drafts" }),
        json!({ "ws": WS1, "kind": "thread", "conversation": "D2", "root": "1.000000" }),
    ];
    write(&a, Some(panes(tree, 0, &contents_saved)));
    let window = launch(cx);
    wait_contents(cx, window, &["D1", "screen:Drafts", "thread:D2/1.000000"]);
    assert_eq!(focused(cx, window), Some(0));
}

#[gpui::test]
async fn an_unfocused_pane_is_loaded_and_not_read(cx: &mut TestAppContext) {
    let a = app(cx, FakeFactory::default());
    let tree = row(0.5, leaf(0), leaf(1));
    let two = [conversation(WS1, "D1"), conversation(WS2, "D2")];
    write(&a, Some(panes(tree, 0, &two)));
    let window = launch(cx);
    wait_contents(cx, window, &["D1", "D2"]);
    let w2 = session(cx, &a, "w2");
    settle_until(cx, move |cx| {
        w2.read_with(cx, |s, _| {
            s.state()
                .windows
                .get(&cid("D2"))
                .is_some_and(|w| !w.messages().is_empty())
        })
    });
    let read = a.e.providers[1]
        .calls()
        .iter()
        .any(|c| matches!(c, Call::MarkRead { conversation, .. } if *conversation == cid("D2")));
    assert!(!read);
}

#[gpui::test]
async fn a_pane_of_a_workspace_that_cannot_start_waits(cx: &mut TestAppContext) {
    let factory =
        FakeFactory::default().with_first_start_error(key("w2"), ProviderError::SessionExpired);
    let a = app(cx, factory);
    let tree = row(0.5, leaf(0), leaf(1));
    let two = [conversation(WS1, "D1"), conversation(WS2, "D2")];
    write(&a, Some(panes(tree, 0, &two)));
    let window = launch(cx);
    wait_contents(cx, window, &["D1", "empty"]);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    assert_eq!(saved_panes(&a)["contents"]["1"], conversation(WS2, "D2"));

    a.w.update(cx, |w, cx| w.retry(&key("w2"), cx));
    wait_contents(cx, window, &["D1", "D2"]);
}

/// Panes of w2 that wait (its start failed): a conversation, a screen and a
/// thread, beside the focused D1.
fn waiting_beside(cx: &mut TestAppContext) -> (App, WindowHandle<RootView>) {
    let factory =
        FakeFactory::default().with_first_start_error(key("w2"), ProviderError::SessionExpired);
    let a = app(cx, factory);
    let tree = row(
        0.25,
        leaf(0),
        row(0.33, leaf(1), row(0.5, leaf(2), leaf(3))),
    );
    let four = [
        conversation(WS1, "D1"),
        conversation(WS2, "D2"),
        json!({ "ws": WS2, "kind": "screen", "screen": "drafts" }),
        json!({ "ws": WS2, "kind": "thread", "conversation": "D3", "root": "1.000000" }),
    ];
    write(&a, Some(panes(tree, 0, &four)));
    let window = launch(cx);
    wait_contents(cx, window, &["D1", "empty", "empty", "empty"]);
    (a, window)
}

/// w2 starts at last and its three panes fill.
fn fill_late(cx: &mut TestAppContext, a: &App, window: WindowHandle<RootView>) {
    a.w.update(cx, |w, cx| w.retry(&key("w2"), cx));
    let want = ["D2", "screen:Drafts", "thread:D3/1.000000"];
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while contents(cx, window)[1..] != want && std::time::Instant::now() < deadline {
        settle(cx);
    }
    assert_eq!(contents(cx, window)[1..], want);
    settle(cx);
}

fn keyboard(cx: &mut TestAppContext, window: WindowHandle<RootView>) -> Option<FocusHandle> {
    window
        .update(cx, |_, window, cx| window.focused(cx))
        .unwrap()
}

fn type_in(cx: &mut TestAppContext, window: WindowHandle<RootView>, text: &str) {
    VisualTestContext::from_window(window.into(), cx).simulate_input(text);
    settle(cx);
}

#[gpui::test]
async fn panes_filling_late_leave_the_quick_switcher_the_keyboard(cx: &mut TestAppContext) {
    let (a, window) = waiting_beside(cx);
    keys(cx, window, SWITCHER);
    type_in(cx, window, "Pe");
    let before = keyboard(cx, window);
    fill_late(cx, &a, window);
    assert!(keyboard(cx, window) == before);
    type_in(cx, window, "er");
    let query = window
        .update(cx, |v, _, cx| {
            v.quick_switcher().map(|s| s.read(cx).query().to_string())
        })
        .unwrap();
    assert_eq!(query.as_deref(), Some("Peer"));
}

#[gpui::test]
async fn panes_filling_late_leave_a_thread_reply_the_keyboard(cx: &mut TestAppContext) {
    let (a, window) = waiting_beside(cx);
    let root = MessageId {
        conversation: cid("D1"),
        ts: MessageTs("1.000000".into()),
    };
    window
        .update(cx, |v, window, cx| v.open_thread_panel(root, window, cx))
        .unwrap();
    settle(cx);
    type_in(cx, window, "hel");
    let before = keyboard(cx, window);
    fill_late(cx, &a, window);
    assert!(keyboard(cx, window) == before);
    type_in(cx, window, "lo");
    let text = window
        .update(cx, |v, _, cx| {
            let composer = v.thread_panel(cx).unwrap().read(cx).composer().clone();
            composer.read(cx).text(cx).to_string()
        })
        .unwrap();
    assert_eq!(text, "hello");
}

#[gpui::test]
async fn at_launch_the_focused_pane_has_the_keyboard(cx: &mut TestAppContext) {
    let a = app(cx, FakeFactory::default());
    let tree = row(0.5, leaf(0), leaf(1));
    let two = [conversation(WS1, "D1"), conversation(WS2, "D2")];
    write(&a, Some(panes(tree, 1, &two)));
    let window = launch(cx);
    wait_contents(cx, window, &["D1", "D2"]);
    type_in(cx, window, "hi");
    let text = window
        .update(cx, |v, _, cx| {
            v.composer(cx).unwrap().read(cx).text(cx).to_string()
        })
        .unwrap();
    assert_eq!(text, "hi");
}

#[gpui::test]
async fn an_unfocused_thread_is_read_only_once_focused(cx: &mut TestAppContext) {
    let a = app(cx, FakeFactory::default());
    let mut reply = msg("D2", "2.000000", "a reply");
    reply.thread_root = Some(MessageTs("1.000000".into()));
    a.e.providers[1].add_message(reply);
    let tree = row(0.5, leaf(0), leaf(1));
    let two = [
        conversation(WS1, "D1"),
        json!({ "ws": WS2, "kind": "thread", "conversation": "D2", "root": "1.000000" }),
    ];
    write(&a, Some(panes(tree, 0, &two)));
    let window = launch(cx);
    wait_contents(cx, window, &["D1", "thread:D2/1.000000"]);
    let w2 = session(cx, &a, "w2");
    let root = MessageId {
        conversation: cid("D2"),
        ts: MessageTs("1.000000".into()),
    };
    settle_until(cx, move |cx| {
        w2.read_with(cx, |s, _| {
            s.state()
                .threads
                .get(&root)
                .is_some_and(|t| !t.replies.messages().is_empty())
        })
    });
    settle(cx);
    let read = || {
        a.e.providers[1]
            .calls()
            .iter()
            .any(|c| matches!(c, Call::MarkThreadRead { .. }))
    };
    assert!(!read(), "nobody looked at the thread");

    keys(cx, window, FOCUS_RIGHT);
    settle_until(cx, |_| read());
}
