//! Popping a split pane out into its own window and moving it back
//! (`docs/design/split-panes.md`, "Pop a pane out and back").

use std::sync::Arc;

use crate::support::*;
use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, msg, ts, uid};
use domain::{Capabilities, ComposedText, DraftKey};
use gpui::{Entity, TestAppContext, VisualTestContext, WindowHandle};
use parla::popout::PopoutView;
use parla::root_view::{Pane, RootView};
use parla::session::WorkspaceSession;
use parla::window_state::PopOutTarget;
use parla::workspaces::{Workspaces, WorkspacesHandle};
use settings::{ConfigPaths, WorkspaceKey};

const MAC: bool = cfg!(target_os = "macos");
const SPLIT_RIGHT: &str = if MAC { "cmd-d" } else { "ctrl-alt-d" };
const FOCUS_LEFT: &str = if MAC { "cmd-alt-left" } else { "ctrl-alt-left" };
const POP: &str = if MAC { "cmd-shift-o" } else { "ctrl-shift-o" };
/// The message in C1 that has a thread.
const ROOT: &str = "1700000100.000000";

struct Main {
    _e: Env,
    _dir: tempfile::TempDir,
    w: Entity<Workspaces>,
    window: WindowHandle<RootView>,
}

/// C1 in the only pane of a window wide enough for four.
fn main_window(cx: &mut TestAppContext) -> Main {
    let caps = Capabilities {
        threads: true,
        ..Default::default()
    };
    let p = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps));
    for i in 1..=6 {
        p.add_conversation(conv(&format!("C{i}"), &format!("room-{i}")));
    }
    p.add_member(member("u1", "Me"));
    let mut root = msg("C1", ROOT, "pelican plans");
    root.reply_count = 2;
    p.add_message(root);
    let e = env_with_factory(cx, "{}", vec![p], FakeFactory::default());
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
    });
    let registry = e.registry.clone();
    let window = cx.add_window(move |window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces_on(&registry, w, Some(ws()), window, cx)
    });
    settle(cx);
    let m = Main {
        _e: e,
        _dir: dir,
        w,
        window,
    };
    let vcx = vcx(cx, &m);
    vcx.simulate_resize(gpui::size(gpui::px(4800.0), gpui::px(1400.0)));
    activate(cx, &m);
    open(cx, &m, "C1");
    m.window
        .update(cx, |v, window, cx| v.focus_pane(Pane::Composer, window, cx))
        .unwrap();
    settle(cx);
    m
}

fn ws() -> WorkspaceKey {
    WorkspaceKey::new("fake", "w1")
}

fn vcx(cx: &mut TestAppContext, m: &Main) -> VisualTestContext {
    VisualTestContext::from_window(m.window.into(), cx)
}

fn activate(cx: &mut TestAppContext, m: &Main) {
    m.window
        .update(cx, |_, window, _| window.activate_window())
        .unwrap();
    settle(cx);
}

fn keys(cx: &mut TestAppContext, m: &Main, keystrokes: &str) {
    vcx(cx, m).simulate_keystrokes(keystrokes);
    settle(cx);
}

fn session(cx: &mut TestAppContext, m: &Main) -> Entity<WorkspaceSession> {
    m.w.read_with(cx, |w, _| w.session(&ws()).unwrap())
}

fn open(cx: &mut TestAppContext, m: &Main, c: &str) {
    session(cx, m).update(cx, |s, cx| s.open(cid(c), cx));
    settle(cx);
}

/// Splits to the right with `c` in the new, focused pane.
fn split_with(cx: &mut TestAppContext, m: &Main, c: &str) {
    keys(cx, m, SPLIT_RIGHT);
    keys(cx, m, "escape");
    open(cx, m, c);
}

fn contents(cx: &mut TestAppContext, m: &Main) -> Vec<String> {
    m.window
        .update(cx, |v, _, cx| v.split_contents(cx))
        .unwrap()
}

fn focused(cx: &mut TestAppContext, m: &Main) -> Option<usize> {
    m.window
        .update(cx, |v, window, cx| {
            v.split_focus_handles(cx)
                .iter()
                .position(|h| h.contains_focused(window, cx))
        })
        .unwrap()
}

fn key_of(c: &str, thread: Option<&str>) -> DraftKey {
    DraftKey {
        conversation: cid(c),
        thread: thread.map(ts),
    }
}

/// Types into the focused pane's composer.
fn type_in_main(cx: &mut TestAppContext, m: &Main, text: &str) {
    let composer = m
        .window
        .update(cx, |v, _, cx| v.composer(cx).unwrap().clone())
        .unwrap();
    composer.update(cx, |c, cx| c.set_text(text.into(), cx));
    settle(cx);
}

fn main_text(cx: &mut TestAppContext, m: &Main) -> String {
    let composer = m
        .window
        .update(cx, |v, _, cx| v.composer(cx).unwrap().clone())
        .unwrap();
    composer.read_with(cx, |c, cx| c.text(cx).to_string())
}

fn popout_of(cx: &mut TestAppContext, c: &str) -> Option<WindowHandle<PopoutView>> {
    cx.update(|cx| parla::popout::find(&PopOutTarget::conversation(ws(), cid(c)), cx))
}

fn thread_popout(cx: &mut TestAppContext) -> Option<WindowHandle<PopoutView>> {
    let target = PopOutTarget::thread(ws(), cid("C1"), ts(ROOT));
    cx.update(|cx| parla::popout::find(&target, cx))
}

fn popout_text(cx: &mut TestAppContext, pop: WindowHandle<PopoutView>) -> String {
    pop.update(cx, |v, _, cx| {
        let composer = v.composer().unwrap_or_else(|| {
            let panel = v.thread_panel().expect("a thread pop-out");
            panel.read(cx).composer().clone()
        });
        composer.read(cx).text(cx).to_string()
    })
    .unwrap()
}

fn holders(cx: &mut TestAppContext, m: &Main) -> usize {
    m.w.read_with(cx, |w, _| w.popout_count(&ws()))
}

/// Presses the pop-out shortcut in `pop`: Move Back.
fn move_back(cx: &mut TestAppContext, pop: WindowHandle<PopoutView>) {
    pop.update(cx, |_, window, _| window.activate_window())
        .unwrap();
    settle(cx);
    VisualTestContext::from_window(pop.into(), cx).simulate_keystrokes(POP);
    settle(cx);
}

fn toast_titles(cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| {
        components::Toasts::stacks(cx)
            .iter()
            .flat_map(|s| s.read(cx).visible())
            .map(|t| t.title.to_string())
            .collect()
    })
}

#[gpui::test]
async fn pop_out_closes_the_pane_and_takes_its_draft(cx: &mut TestAppContext) {
    let m = main_window(cx);
    split_with(cx, &m, "C2");
    type_in_main(cx, &m, "half a thought");
    keys(cx, &m, POP);
    assert_eq!(contents(cx, &m), ["C1"]);
    let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
    assert_eq!(popout_text(cx, pop), "half a thought");
    assert_eq!(holders(cx, &m), 1);
}

#[gpui::test]
async fn pop_out_with_one_pane_keeps_the_main_window(cx: &mut TestAppContext) {
    let m = main_window(cx);
    m.window
        .update(cx, |v, window, cx| v.focus_pane(Pane::Timeline, window, cx))
        .unwrap();
    settle(cx);
    keys(cx, &m, POP);
    assert_eq!(contents(cx, &m), ["C1"]);
    assert!(popout_of(cx, "C1").is_some());
}

#[gpui::test]
async fn an_empty_pane_cannot_pop_out(cx: &mut TestAppContext) {
    let m = main_window(cx);
    keys(cx, &m, SPLIT_RIGHT);
    keys(cx, &m, "escape");
    let available = m
        .window
        .update(cx, |_, window, cx| {
            let action = cx.build_action("pane::PopOut", None).ok()?;
            Some(window.is_action_available(action.as_ref(), cx))
        })
        .unwrap();
    assert_eq!(available, Some(false), "pane::PopOut exists, disabled");
    keys(cx, &m, POP);
    assert_eq!(contents(cx, &m), ["C1", "empty"]);
    assert_eq!(holders(cx, &m), 0);
}

#[gpui::test]
async fn move_back_adds_a_pane_right_of_the_focused_one(cx: &mut TestAppContext) {
    let m = main_window(cx);
    split_with(cx, &m, "C2");
    keys(cx, &m, POP);
    split_with(cx, &m, "C3");
    keys(cx, &m, FOCUS_LEFT);
    let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
    pop.update(cx, |v, _, cx| {
        let composer = v.composer().unwrap().clone();
        composer.update(cx, |c, cx| c.set_text("written outside".into(), cx));
    })
    .unwrap();
    settle(cx);
    move_back(cx, pop);
    assert_eq!(contents(cx, &m), ["C1", "C2", "C3"]);
    assert_eq!(focused(cx, &m), Some(1));
    assert!(popout_of(cx, "C2").is_none());
    assert_eq!(holders(cx, &m), 0);
    assert_eq!(main_text(cx, &m), "written outside");
    let draft = session(cx, &m).read_with(cx, |s, _| {
        s.draft(&key_of("C2", None)).map(|d| d.text.to_string())
    });
    assert_eq!(draft.as_deref(), Some("written outside"));
}

#[gpui::test]
async fn move_back_at_the_cap_replaces_the_focused_pane(cx: &mut TestAppContext) {
    let m = main_window(cx);
    split_with(cx, &m, "C2");
    keys(cx, &m, POP);
    for c in ["C3", "C4", "C5"] {
        split_with(cx, &m, c);
    }
    assert_eq!(contents(cx, &m), ["C1", "C3", "C4", "C5"]);
    type_in_main(cx, &m, "left behind");
    let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
    move_back(cx, pop);
    assert_eq!(contents(cx, &m), ["C1", "C3", "C4", "C2"]);
    assert_eq!(focused(cx, &m), Some(3));
    assert!(popout_of(cx, "C2").is_none());
    assert_eq!(
        toast_titles(cx),
        ["Pane limit reached: replaced the focused pane"]
    );
    let draft = session(cx, &m).read_with(cx, |s, _| {
        s.draft(&key_of("C5", None)).map(|d| d.text.to_string())
    });
    assert_eq!(draft.as_deref(), Some("left behind"));
}

#[gpui::test]
async fn move_back_of_a_shown_conversation_focuses_its_pane(cx: &mut TestAppContext) {
    let m = main_window(cx);
    split_with(cx, &m, "C2");
    keys(cx, &m, POP);
    split_with(cx, &m, "C2");
    keys(cx, &m, FOCUS_LEFT);
    let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
    move_back(cx, pop);
    assert_eq!(contents(cx, &m), ["C1", "C2"]);
    assert_eq!(focused(cx, &m), Some(1));
    assert!(popout_of(cx, "C2").is_none());
}

#[gpui::test]
async fn a_thread_pane_pops_out_and_moves_back(cx: &mut TestAppContext) {
    let m = main_window(cx);
    keys(cx, &m, SPLIT_RIGHT);
    let mut v = vcx(cx, &m);
    v.simulate_input("pelican");
    settle(cx);
    keys(cx, &m, "enter");
    let thread = format!("thread:C1/{ROOT}");
    assert_eq!(contents(cx, &m), ["C1".to_string(), thread.clone()]);
    session(cx, &m).update(cx, |s, cx| {
        s.set_draft(key_of("C1", Some(ROOT)), ComposedText::plain("a reply"), cx)
    });
    settle(cx);
    keys(cx, &m, POP);
    assert_eq!(contents(cx, &m), ["C1"]);
    let pop = thread_popout(cx).expect("the thread is in a pop-out");
    assert_eq!(popout_text(cx, pop), "a reply");
    move_back(cx, pop);
    assert_eq!(contents(cx, &m), ["C1".to_string(), thread]);
    assert!(thread_popout(cx).is_none());
    assert_eq!(holders(cx, &m), 0);
}
