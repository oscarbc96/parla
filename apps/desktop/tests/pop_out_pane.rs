//! Popping a split pane out into its own window and moving it back
//! (`docs/design/split-panes.md`, "Pop a pane out and back").

use std::sync::Arc;

use crate::support::*;
use domain::test_support::{Call, FakeFactory, FakeProvider, cid, conv, member, mid, msg, ts, uid};
use domain::{Capabilities, DraftKey, Message, MessageId, ProviderEvent};
use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext, WindowHandle};
use parla::popout::PopoutView;
use parla::root_view::{Pane, RootView};
use parla::session::WorkspaceSession;
use parla::window_state::PopOutTarget;
use parla::workspaces::{Workspaces, WorkspacesHandle};
use settings::{ConfigPaths, WorkspaceKey};

const MAC: bool = cfg!(target_os = "macos");
const SPLIT_RIGHT: &str = if MAC { "cmd-d" } else { "ctrl-alt-d" };
const FOCUS_LEFT: &str = if MAC { "cmd-alt-left" } else { "ctrl-alt-left" };
const CLOSE: &str = if MAC { "cmd-w" } else { "ctrl-w" };
const ZOOM: &str = if MAC {
    "cmd-alt-enter"
} else {
    "ctrl-alt-enter"
};
const POP: &str = if MAC { "cmd-shift-o" } else { "ctrl-shift-o" };
/// The message in C1 that has a thread.
const ROOT: &str = "1700000100.000000";
const BOTH: &str = "in the pane\n\noutside";

struct Main {
    _e: Env,
    _dir: tempfile::TempDir,
    w: Entity<Workspaces>,
    window: WindowHandle<RootView>,
    p: Arc<FakeProvider>,
}

/// C1 in the only pane of a window wide enough for four.
fn main_window(cx: &mut TestAppContext) -> Main {
    main_window_with(cx, Vec::new())
}

/// [`main_window`] with more messages in C1.
fn main_window_with(cx: &mut TestAppContext, more: Vec<Message>) -> Main {
    main_window_set(cx, more, "{}")
}

/// [`main_window_with`] with `settings` as the settings file.
fn main_window_set(cx: &mut TestAppContext, more: Vec<Message>, settings: &str) -> Main {
    main_window_on(cx, more, settings, &[])
}

/// [`main_window_set`] with more, empty workspaces `others` signed in.
fn main_window_on(
    cx: &mut TestAppContext,
    more: Vec<Message>,
    settings: &str,
    others: &[&str],
) -> Main {
    let caps = Capabilities {
        threads: true,
        pins: true,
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
    for m in more {
        p.add_message(m);
    }
    let mut providers = vec![p.clone()];
    for id in others {
        let other = Arc::new(FakeProvider::new(id, uid("u1")));
        other.add_conversation(conv("C1", "elsewhere"));
        other.add_member(member("u1", "Me"));
        providers.push(other);
    }
    let e = env_with_factory(cx, "{}", providers, FakeFactory::default());
    let dir = tempfile::tempdir().unwrap();
    let w = workspaces(cx, &e);
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let paths = ConfigPaths::at(&config);
    std::fs::write(&paths.settings, settings).unwrap();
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
        p,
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
    type_in_thread(cx, &m, "a reply");
    keys(cx, &m, POP);
    assert_eq!(contents(cx, &m), ["C1"]);
    let pop = thread_popout(cx).expect("the thread is in a pop-out");
    assert_eq!(popout_text(cx, pop), "a reply");
    move_back(cx, pop);
    assert_eq!(contents(cx, &m), ["C1".to_string(), thread]);
    assert!(thread_popout(cx).is_none());
    assert_eq!(holders(cx, &m), 0);
    assert_eq!(thread_text(cx, &m), "a reply");
}

/// Types into the thread composer of the focused pane, as the keyboard does.
fn type_in_thread(cx: &mut TestAppContext, m: &Main, text: &str) {
    m.window
        .update(cx, |v, window, cx| {
            let panel = v.thread_panel(cx).expect("a thread");
            let handle = panel.read(cx).composer().focus_handle(cx);
            window.focus(&handle, cx);
        })
        .unwrap();
    settle(cx);
    vcx(cx, m).simulate_input(text);
    settle(cx);
}

fn thread_text(cx: &mut TestAppContext, m: &Main) -> String {
    m.window
        .update(cx, |v, _, cx| {
            let panel = v.thread_panel(cx).expect("a thread");
            let composer = panel.read(cx).composer().clone();
            composer.read(cx).text(cx).to_string()
        })
        .unwrap()
}

/// Types into the focused pane's composer, as the keyboard does.
fn write_in_pane(cx: &mut TestAppContext, m: &Main, text: &str) {
    m.window
        .update(cx, |v, window, cx| v.focus_pane(Pane::Composer, window, cx))
        .unwrap();
    settle(cx);
    vcx(cx, m).simulate_input(text);
    settle(cx);
}

/// Types into the composer of a pop-out, as the keyboard does.
fn write_in_popout(cx: &mut TestAppContext, pop: WindowHandle<PopoutView>, text: &str) {
    pop.update(cx, |v, window, cx| {
        window.activate_window();
        let composer = v.composer().unwrap_or_else(|| {
            let panel = v.thread_panel().expect("a thread pop-out");
            panel.read(cx).composer().clone()
        });
        let handle = composer.focus_handle(cx);
        window.focus(&handle, cx);
    })
    .unwrap();
    settle(cx);
    VisualTestContext::from_window(pop.into(), cx).simulate_input(text);
    settle(cx);
}

fn draft_of(cx: &mut TestAppContext, m: &Main, c: &str) -> Option<String> {
    session(cx, m).read_with(cx, |s, _| {
        s.draft(&key_of(c, None)).map(|d| d.text.to_string())
    })
}

#[gpui::test]
async fn move_back_into_a_narrow_pane_replaces_it(cx: &mut TestAppContext) {
    let m = main_window(cx);
    // The default width: two panes leave neither wide enough to split.
    vcx(cx, &m).simulate_resize(gpui::size(gpui::px(1100.0), gpui::px(800.0)));
    settle(cx);
    split_with(cx, &m, "C2");
    keys(cx, &m, POP);
    split_with(cx, &m, "C3");
    type_in_main(cx, &m, "left behind");
    let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
    move_back(cx, pop);
    assert_eq!(contents(cx, &m), ["C1", "C2"]);
    assert_eq!(focused(cx, &m), Some(1));
    assert!(popout_of(cx, "C2").is_none());
    assert_eq!(holders(cx, &m), 0);
    assert_eq!(
        toast_titles(cx),
        ["Not enough room to split: replaced the focused pane"]
    );
    assert_eq!(draft_of(cx, &m, "C3").as_deref(), Some("left behind"));
}

#[gpui::test]
async fn the_thread_menu_item_pops_out_a_side_panel_thread(cx: &mut TestAppContext) {
    let m = main_window(cx);
    split_with(cx, &m, "C2");
    keys(cx, &m, FOCUS_LEFT);
    m.window
        .update(cx, |v, window, cx| {
            v.open_thread_panel(mid("C1", ROOT), window, cx)
        })
        .unwrap();
    settle(cx);
    let before = contents(cx, &m);
    m.window
        .update(cx, |_, window, cx| {
            let action = cx.build_action("workspace::PopOutThread", None).unwrap();
            window.dispatch_action(action, cx);
        })
        .unwrap();
    settle(cx);
    assert!(thread_popout(cx).is_some(), "the thread is in a pop-out");
    assert!(popout_of(cx, "C1").is_none(), "not the conversation");
    assert_eq!(contents(cx, &m), before);
    // The shortcut takes the pane's main content.
    activate(cx, &m);
    keys(cx, &m, POP);
    assert!(popout_of(cx, "C1").is_some());
    assert_eq!(contents(cx, &m), ["C2"]);
}

#[gpui::test]
async fn move_back_to_a_shown_conversation_closes_what_covers_it(cx: &mut TestAppContext) {
    let m = main_window(cx);
    vcx(cx, &m).simulate_resize(gpui::size(gpui::px(1400.0), gpui::px(900.0)));
    settle(cx);
    split_with(cx, &m, "C2");
    keys(cx, &m, POP);
    split_with(cx, &m, "C2");
    m.window
        .update(cx, |v, window, cx| {
            v.toggle_details(window, cx);
            v.toggle_pins(cid("C2"), window, cx);
        })
        .unwrap();
    settle(cx);
    let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
    move_back(cx, pop);
    let (pins, panel) = m
        .window
        .update(cx, |v, _, cx| {
            (v.pins_popover(cx).is_some(), v.right_panel_open(cx))
        })
        .unwrap();
    assert!(!pins, "the pins are closed");
    assert!(!panel, "nothing covers the conversation");
}

#[gpui::test]
async fn move_back_keeps_the_text_of_the_pane_and_of_the_pop_out(cx: &mut TestAppContext) {
    let m = main_window(cx);
    split_with(cx, &m, "C2");
    keys(cx, &m, POP);
    split_with(cx, &m, "C2");
    write_in_pane(cx, &m, "in the pane");
    let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
    write_in_popout(cx, pop, "outside");
    move_back(cx, pop);
    let both = "in the pane\n\noutside";
    assert_eq!(main_text(cx, &m), both);
    assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some(both));
}

#[gpui::test]
async fn move_back_to_an_empty_composer_takes_the_pop_out_text(cx: &mut TestAppContext) {
    let m = main_window(cx);
    split_with(cx, &m, "C2");
    keys(cx, &m, POP);
    split_with(cx, &m, "C2");
    let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
    write_in_popout(cx, pop, "outside");
    move_back(cx, pop);
    assert_eq!(main_text(cx, &m), "outside");
    assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some("outside"));
}

#[gpui::test]
async fn pop_out_onto_an_open_pop_out_keeps_both_texts(cx: &mut TestAppContext) {
    let m = main_window(cx);
    split_with(cx, &m, "C2");
    keys(cx, &m, POP);
    split_with(cx, &m, "C2");
    write_in_pane(cx, &m, "in the pane");
    let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
    write_in_popout(cx, pop, "outside");
    activate(cx, &m);
    keys(cx, &m, POP);
    assert_eq!(contents(cx, &m), ["C1"]);
    let both = "in the pane\n\noutside";
    assert_eq!(popout_text(cx, pop), both);
    assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some(both));
    pop.update(cx, |_, window, _| window.remove_window())
        .unwrap();
    settle(cx);
    assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some(both));
}

#[gpui::test]
async fn pop_out_of_a_thread_onto_its_pop_out_keeps_both_texts(cx: &mut TestAppContext) {
    let m = main_window(cx);
    let open_thread_pane = |cx: &mut TestAppContext| {
        keys(cx, &m, SPLIT_RIGHT);
        vcx(cx, &m).simulate_input("pelican");
        settle(cx);
        keys(cx, &m, "enter");
    };
    open_thread_pane(cx);
    keys(cx, &m, POP);
    let pop = thread_popout(cx).expect("the thread is in a pop-out");
    activate(cx, &m);
    open_thread_pane(cx);
    type_in_thread(cx, &m, "in the pane");
    write_in_popout(cx, pop, "outside");
    activate(cx, &m);
    keys(cx, &m, POP);
    assert_eq!(contents(cx, &m), ["C1"]);
    let both = "in the pane\n\noutside";
    assert_eq!(popout_text(cx, pop), both);
    pop.update(cx, |_, window, _| window.remove_window())
        .unwrap();
    settle(cx);
    let draft = session(cx, &m).read_with(cx, |s, _| {
        s.draft(&key_of("C1", Some(ROOT)))
            .map(|d| d.text.to_string())
    });
    assert_eq!(draft.as_deref(), Some(both));
}

/// A stored draft the composer reads back in another form is still one text.
#[gpui::test]
async fn move_back_does_not_double_an_untouched_draft_with_markup(cx: &mut TestAppContext) {
    let m = main_window(cx);
    // The composer drops a span that covers no text.
    let stored = domain::ComposedText::new(
        "hello",
        vec![domain::ComposedSpan {
            range: 5..5,
            inline: domain::Inline::User {
                id: uid("U1"),
                label: None,
            },
        }],
    );
    session(cx, &m).update(cx, |s, cx| {
        s.set_draft(key_of("C2", None), stored.clone(), cx)
    });
    settle(cx);
    split_with(cx, &m, "C2");
    keys(cx, &m, POP);
    split_with(cx, &m, "C2");
    let shown = main_text(cx, &m);
    let composer = m
        .window
        .update(cx, |v, _, cx| v.composer(cx).unwrap().clone())
        .unwrap();
    let read_back = composer.read_with(cx, |c, cx| c.composed(cx));
    assert_ne!(read_back, stored, "the markup must not read back the same");
    let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
    write_in_popout(cx, pop, " and more");
    let typed = popout_text(cx, pop);
    assert_ne!(typed, shown);
    move_back(cx, pop);
    assert_eq!(main_text(cx, &m), typed);
}

#[gpui::test]
async fn move_back_with_no_main_window_opens_one(cx: &mut TestAppContext) {
    let m = main_window(cx);
    split_with(cx, &m, "C2");
    keys(cx, &m, POP);
    let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
    write_in_popout(cx, pop, "outside");
    m.window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    settle(cx);
    move_back(cx, pop);
    assert!(popout_of(cx, "C2").is_none());
    let opened = cx
        .windows()
        .into_iter()
        .find_map(|w| w.downcast::<RootView>())
        .expect("a main window opened");
    let text = opened
        .update(cx, |v, _, cx| {
            v.composer(cx)
                .expect("a composer")
                .read(cx)
                .text(cx)
                .to_string()
        })
        .unwrap();
    assert_eq!(text, "outside");
}

/// Sixty messages in C1, after the thread's root.
fn history() -> Vec<Message> {
    (0..60)
        .map(|i| msg("C1", &format!("17000002{i:02}.000000"), "one more line"))
        .collect()
}

/// Sixty replies to the thread's root.
fn replies() -> Vec<Message> {
    (0..60)
        .map(|i| {
            let mut m = msg("C1", &format!("17000003{i:02}.000000"), "a reply line");
            m.thread_root = Some(ts(ROOT));
            m
        })
        .collect()
}

fn main_top(cx: &mut TestAppContext, m: &Main) -> Option<MessageId> {
    m.window
        .update(cx, |v, _, cx| {
            v.timeline(cx).unwrap().read(cx).top_message()
        })
        .unwrap()
}

#[gpui::test]
async fn the_timeline_keeps_its_place_both_ways(cx: &mut TestAppContext) {
    let m = main_window_with(cx, history());
    split_with(cx, &m, "C2");
    keys(cx, &m, FOCUS_LEFT);
    let at = mid("C1", "1700000210.000000");
    m.window
        .update(cx, |v, _, cx| {
            let timeline = v.timeline(cx).unwrap().clone();
            timeline.update(cx, |t, cx| t.scroll_to_top_message(at.clone(), cx));
        })
        .unwrap();
    settle(cx);
    assert_eq!(main_top(cx, &m), Some(at.clone()));
    keys(cx, &m, POP);
    let pop = popout_of(cx, "C1").expect("C1 is in a pop-out");
    let top = pop
        .update(cx, |v, _, cx| v.timeline().unwrap().read(cx).top_message())
        .unwrap();
    assert_eq!(top, Some(at.clone()));
    move_back(cx, pop);
    assert_eq!(main_top(cx, &m), Some(at));
}

#[gpui::test]
async fn a_thread_keeps_its_place_both_ways(cx: &mut TestAppContext) {
    let m = main_window_with(cx, replies());
    keys(cx, &m, SPLIT_RIGHT);
    vcx(cx, &m).simulate_input("pelican");
    settle(cx);
    keys(cx, &m, "enter");
    let at = mid("C1", "1700000310.000000");
    let main_top = |cx: &mut TestAppContext| {
        m.window
            .update(cx, |v, _, cx| {
                v.thread_panel(cx).unwrap().read(cx).top_message()
            })
            .unwrap()
    };
    m.window
        .update(cx, |v, _, cx| {
            let panel = v.thread_panel(cx).unwrap().clone();
            panel.update(cx, |p, cx| p.scroll_to_top_message(at.clone(), cx));
        })
        .unwrap();
    settle(cx);
    assert_eq!(main_top(cx), Some(at.clone()));
    keys(cx, &m, POP);
    let pop = thread_popout(cx).expect("the thread is in a pop-out");
    let top = pop
        .update(cx, |v, _, cx| {
            v.thread_panel().unwrap().read(cx).top_message()
        })
        .unwrap();
    assert_eq!(top, Some(at.clone()));
    let kept = pop
        .update(cx, |v, window, cx| {
            window.activate_window();
            v.thread_panel().unwrap().read(cx).top_message()
        })
        .unwrap();
    assert_eq!(kept, Some(at.clone()), "the pop-out keeps its place");
    move_back(cx, pop);
    let rows = m
        .window
        .update(cx, |v, _, cx| {
            v.thread_panel(cx).unwrap().read(cx).texts(cx).len()
        })
        .unwrap();
    assert_eq!(main_top(cx), Some(at), "the pane shows {rows} rows");
}

#[gpui::test]
async fn reading_follows_the_pane_after_a_round_trip(cx: &mut TestAppContext) {
    let m = main_window(cx);
    split_with(cx, &m, "C2");
    keys(cx, &m, POP);
    let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
    move_back(cx, pop);
    let marks = || {
        let calls = m.p.calls();
        calls
            .iter()
            .filter(|c| matches!(c, Call::MarkRead { .. }))
            .count()
    };
    let unread = |cx: &mut TestAppContext| {
        session(cx, &m).read_with(cx, |s, _| s.state().conversations[&cid("C2")].unread)
    };
    let before = marks();
    m.p.push_event(ProviderEvent::MessagePosted(msg(
        "C2",
        "1800000000.000000",
        "hello",
    )));
    settle(cx);
    assert!(!unread(cx), "the focused pane reads it");
    assert!(marks() > before);
    keys(cx, &m, FOCUS_LEFT);
    let before = marks();
    m.p.push_event(ProviderEvent::MessagePosted(msg(
        "C2",
        "1800000001.000000",
        "again",
    )));
    settle(cx);
    assert!(unread(cx), "no window has it in front");
    assert_eq!(marks(), before);
}

/// Motion on: this harness follows the host's own "Reduce motion" switch (on
/// for a Windows runner), which must not decide a test about slides.
fn let_panes_move(cx: &mut TestAppContext) {
    cx.update(|cx| {
        components::set_motion(cx, components::Motion::Live);
        cx.set_reduce_motion(false);
    });
}

/// Whether the main window keeps a slide. What is drawn would not do: this
/// harness allows parking, so the clock moves with real time while a thread is
/// waited for, and a slide may have arrived by the first look.
fn slide_kept(cx: &mut TestAppContext, m: &Main) -> bool {
    m.window.update(cx, |v, _, _| v.slide_kept()).unwrap()
}

/// Lets a slide of the main window arrive.
fn arrive(cx: &mut TestAppContext, m: &Main) {
    cx.executor()
        .advance_clock(themes::metrics::DURATION_SLOW * 2);
    m.window
        .update(cx, |_, window, _| window.refresh())
        .unwrap();
    settle(cx);
}

#[gpui::test]
async fn popping_out_a_zoomed_pane_starts_no_slide(cx: &mut TestAppContext) {
    let m = main_window(cx);
    let_panes_move(cx);
    split_with(cx, &m, "C2");
    assert!(slide_kept(cx, &m), "moves by default");
    keys(cx, &m, ZOOM);
    keys(cx, &m, POP);
    assert!(!slide_kept(cx, &m), "no slide from the whole area");
    assert_eq!(contents(cx, &m), ["C1"]);
    assert!(popout_of(cx, "C2").is_some());
}

#[gpui::test]
async fn move_back_into_a_zoomed_window_ends_the_zoom(cx: &mut TestAppContext) {
    let m = main_window(cx);
    let_panes_move(cx);
    split_with(cx, &m, "C2");
    keys(cx, &m, POP);
    split_with(cx, &m, "C3");
    arrive(cx, &m);
    keys(cx, &m, ZOOM);
    assert_eq!(vcx(cx, &m).debug_bounds("pane-0"), None, "zoomed");
    let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
    move_back(cx, pop);
    assert_eq!(contents(cx, &m), ["C1", "C3", "C2"]);
    arrive(cx, &m);
    assert_eq!(vcx(cx, &m).debug_bounds("pane-ground-0"), None);
    let panes = ["pane-0", "pane-1", "pane-2"]
        .map(|p| vcx(cx, &m).debug_bounds(p).expect("every pane is drawn"));
    assert!(
        panes[0].right() <= panes[1].left() && panes[1].right() <= panes[2].left(),
        "side by side: {panes:?}"
    );
}

/// C1 in the focused left pane with its side thread open, that thread also in
/// a pop-out, and other unsent text typed in each.
fn a_side_thread_typed_in_twice(cx: &mut TestAppContext, m: &Main) -> WindowHandle<PopoutView> {
    split_with(cx, m, "C2");
    keys(cx, m, FOCUS_LEFT);
    let open_panel = |cx: &mut TestAppContext| {
        m.window
            .update(cx, |v, window, cx| {
                v.open_thread_panel(mid("C1", ROOT), window, cx)
            })
            .unwrap();
        settle(cx);
    };
    open_panel(cx);
    m.window
        .update(cx, |_, window, cx| {
            let action = cx.build_action("workspace::PopOutThread", None).unwrap();
            window.dispatch_action(action, cx);
        })
        .unwrap();
    settle(cx);
    let pop = thread_popout(cx).expect("the thread is in a pop-out");
    write_in_popout(cx, pop, "outside");
    activate(cx, m);
    open_panel(cx);
    type_in_thread(cx, m, "in the pane");
    pop
}

/// The open pop-out shows both texts, and they are stored, also after it goes.
fn assert_thread_keeps_both(cx: &mut TestAppContext, m: &Main, pop: WindowHandle<PopoutView>) {
    let draft = |cx: &mut TestAppContext| {
        session(cx, m).read_with(cx, |s, _| {
            s.draft(&key_of("C1", Some(ROOT)))
                .map(|d| d.text.to_string())
        })
    };
    assert_eq!(popout_text(cx, pop), BOTH);
    assert_eq!(draft(cx).as_deref(), Some(BOTH));
    pop.update(cx, |_, window, _| window.remove_window())
        .unwrap();
    settle(cx);
    assert_eq!(draft(cx).as_deref(), Some(BOTH));
}

#[gpui::test]
async fn pop_out_keeps_the_side_thread_text_its_pop_out_also_has(cx: &mut TestAppContext) {
    let m = main_window(cx);
    let pop = a_side_thread_typed_in_twice(cx, &m);
    m.window
        .update(cx, |v, window, cx| v.focus_pane(Pane::Timeline, window, cx))
        .unwrap();
    settle(cx);
    keys(cx, &m, POP);
    assert_eq!(contents(cx, &m), ["C2"]);
    assert_thread_keeps_both(cx, &m, pop);
}

#[gpui::test]
async fn closing_a_pane_keeps_the_side_thread_text_its_pop_out_also_has(cx: &mut TestAppContext) {
    let m = main_window(cx);
    let pop = a_side_thread_typed_in_twice(cx, &m);
    keys(cx, &m, CLOSE);
    assert_eq!(contents(cx, &m), ["C2"]);
    assert_thread_keeps_both(cx, &m, pop);
}

#[gpui::test]
async fn a_replaced_pane_keeps_the_side_thread_text_its_pop_out_also_has(cx: &mut TestAppContext) {
    let m = main_window(cx);
    split_with(cx, &m, "C2");
    keys(cx, &m, POP);
    for c in ["C3", "C4", "C5"] {
        split_with(cx, &m, c);
    }
    for _ in 0..3 {
        keys(cx, &m, FOCUS_LEFT);
    }
    let open_panel = |cx: &mut TestAppContext| {
        m.window
            .update(cx, |v, window, cx| {
                v.open_thread_panel(mid("C1", ROOT), window, cx)
            })
            .unwrap();
        settle(cx);
    };
    open_panel(cx);
    m.window
        .update(cx, |_, window, cx| {
            let action = cx.build_action("workspace::PopOutThread", None).unwrap();
            window.dispatch_action(action, cx);
        })
        .unwrap();
    settle(cx);
    let pop = thread_popout(cx).expect("the thread is in a pop-out");
    write_in_popout(cx, pop, "outside");
    activate(cx, &m);
    open_panel(cx);
    type_in_thread(cx, &m, "in the pane");
    let taken = popout_of(cx, "C2").expect("C2 is in a pop-out");
    move_back(cx, taken);
    assert_eq!(contents(cx, &m), ["C2", "C3", "C4", "C5"]);
    assert_thread_keeps_both(cx, &m, pop);
}

#[gpui::test]
async fn closing_a_zoomed_pane_keeps_the_text_its_pop_out_also_has(cx: &mut TestAppContext) {
    let m = main_window(cx);
    split_with(cx, &m, "C2");
    keys(cx, &m, POP);
    split_with(cx, &m, "C2");
    write_in_pane(cx, &m, "in the pane");
    let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
    write_in_popout(cx, pop, "outside");
    activate(cx, &m);
    keys(cx, &m, ZOOM);
    assert_eq!(vcx(cx, &m).debug_bounds("pane-0"), None, "zoomed");
    keys(cx, &m, CLOSE);
    assert_eq!(contents(cx, &m), ["C1"]);
    assert_eq!(popout_text(cx, pop), BOTH);
    assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some(BOTH));
}

/// C2 typed in a pane ("in the pane") and in its pop-out ("outside").
fn typed_in_pane_and_pop_out(cx: &mut TestAppContext, m: &Main) -> WindowHandle<PopoutView> {
    split_with(cx, m, "C2");
    keys(cx, m, POP);
    split_with(cx, m, "C2");
    write_in_pane(cx, m, "in the pane");
    let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
    write_in_popout(cx, pop, "outside");
    activate(cx, m);
    pop
}

/// The open pop-out shows `text`, and it is stored, also after it goes.
fn assert_c2_keeps(cx: &mut TestAppContext, m: &Main, pop: WindowHandle<PopoutView>, text: &str) {
    assert_eq!(popout_text(cx, pop), text);
    assert_eq!(draft_of(cx, m, "C2").as_deref(), Some(text));
    pop.update(cx, |_, window, _| window.remove_window())
        .unwrap();
    settle(cx);
    assert_eq!(draft_of(cx, m, "C2").as_deref(), Some(text));
}

fn close_thread_panel(cx: &mut TestAppContext, m: &Main) {
    let panel = m
        .window
        .update(cx, |v, _, cx| v.thread_panel(cx).unwrap().clone())
        .unwrap();
    panel.update(cx, |_, cx| {
        cx.emit(components::ThreadPanelEvent::Close(mid("C1", ROOT)));
    });
    settle(cx);
}

#[gpui::test]
async fn closing_the_side_panel_keeps_the_text_its_pop_out_also_has(cx: &mut TestAppContext) {
    let m = main_window(cx);
    let pop = a_side_thread_typed_in_twice(cx, &m);
    close_thread_panel(cx, &m);
    assert_eq!(contents(cx, &m), ["C1", "C2"]);
    assert_thread_keeps_both(cx, &m, pop);
}

/// The side thread stays through the switch and is closed after it.
#[gpui::test]
async fn closing_a_side_thread_over_another_conversation_keeps_both_texts(cx: &mut TestAppContext) {
    let m = main_window(cx);
    let pop = a_side_thread_typed_in_twice(cx, &m);
    open(cx, &m, "C3");
    close_thread_panel(cx, &m);
    assert_eq!(contents(cx, &m), ["C3", "C2"]);
    assert_thread_keeps_both(cx, &m, pop);
}

#[gpui::test]
async fn switching_conversation_keeps_the_text_the_pop_out_also_has(cx: &mut TestAppContext) {
    let m = main_window(cx);
    let pop = typed_in_pane_and_pop_out(cx, &m);
    open(cx, &m, "C3");
    assert_c2_keeps(cx, &m, pop, BOTH);
}

/// The pane comes back to the joined draft, edits it and leaves again.
#[gpui::test]
async fn switching_conversation_twice_does_not_double_the_text(cx: &mut TestAppContext) {
    let m = main_window(cx);
    let pop = typed_in_pane_and_pop_out(cx, &m);
    open(cx, &m, "C3");
    open(cx, &m, "C2");
    assert_eq!(main_text(cx, &m), BOTH);
    type_in_main(cx, &m, "in the pane\n\noutside!");
    open(cx, &m, "C3");
    assert_c2_keeps(cx, &m, pop, "in the pane\n\noutside!");
}

/// The pane did not touch what it shows and the pop-out typed over it.
#[gpui::test]
async fn switching_an_untouched_pane_keeps_only_the_pop_out_text(cx: &mut TestAppContext) {
    let m = main_window(cx);
    let pop = typed_in_pane_and_pop_out(cx, &m);
    open(cx, &m, "C3");
    open(cx, &m, "C2");
    write_in_popout(cx, pop, "rewritten");
    activate(cx, &m);
    open(cx, &m, "C3");
    assert_c2_keeps(cx, &m, pop, &format!("{BOTH}rewritten"));
}

#[gpui::test]
async fn switching_an_empty_pane_leaves_the_pop_out_text_alone(cx: &mut TestAppContext) {
    let m = main_window(cx);
    split_with(cx, &m, "C2");
    keys(cx, &m, POP);
    split_with(cx, &m, "C2");
    let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
    write_in_popout(cx, pop, "outside");
    activate(cx, &m);
    open(cx, &m, "C3");
    assert_eq!(popout_text(cx, pop), "outside");
    pop.update(cx, |_, window, _| window.remove_window())
        .unwrap();
    settle(cx);
    assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some("outside"));
}

fn close_popout(cx: &mut TestAppContext, pop: WindowHandle<PopoutView>) {
    pop.update(cx, |_, window, _| window.remove_window())
        .unwrap();
    settle(cx);
}

/// Shows workspace w2 in the focused pane of the main window.
fn switch_workspace(cx: &mut TestAppContext, m: &Main) {
    let window = m.window.window_id();
    let key = WorkspaceKey::new("fake", "w2");
    m.w.update(cx, |w, cx| w.activate_in(Some(window), &key, cx));
    settle(cx);
}

#[gpui::test]
async fn switching_workspace_keeps_the_text_the_pop_out_also_has(cx: &mut TestAppContext) {
    let m = main_window_on(cx, Vec::new(), "{}", &["w2"]);
    let pop = typed_in_pane_and_pop_out(cx, &m);
    switch_workspace(cx, &m);
    assert_c2_keeps(cx, &m, pop, BOTH);
}

/// Pane and pop-out typed, then the pop-out closed: the pane still shows its
/// own text and the pop-out's is stored.
fn pop_out_closed_first(cx: &mut TestAppContext, m: &Main) {
    let pop = typed_in_pane_and_pop_out(cx, m);
    close_popout(cx, pop);
    assert_eq!(main_text(cx, m), "in the pane");
    assert_eq!(draft_of(cx, m, "C2").as_deref(), Some("outside"));
}

/// Leaves C2 and comes back twice: one copy of each text.
fn assert_joined_once(cx: &mut TestAppContext, m: &Main, text: &str) {
    for _ in 0..2 {
        open(cx, m, "C3");
        assert_eq!(draft_of(cx, m, "C2").as_deref(), Some(text));
        open(cx, m, "C2");
        assert_eq!(main_text(cx, m), text);
    }
}

#[gpui::test]
async fn closing_the_pop_out_first_keeps_both_once_the_pane_leaves(cx: &mut TestAppContext) {
    let m = main_window(cx);
    pop_out_closed_first(cx, &m);
    assert_joined_once(cx, &m, BOTH);
}

#[gpui::test]
async fn typing_after_the_pop_out_closed_keeps_its_text(cx: &mut TestAppContext) {
    let m = main_window(cx);
    pop_out_closed_first(cx, &m);
    type_in_main(cx, &m, "in the pane, more");
    assert_joined_once(cx, &m, "in the pane, more\n\noutside");
}

#[gpui::test]
async fn switching_workspace_after_the_pop_out_closed_keeps_both(cx: &mut TestAppContext) {
    let m = main_window_on(cx, Vec::new(), "{}", &["w2"]);
    pop_out_closed_first(cx, &m);
    let first = session(cx, &m);
    switch_workspace(cx, &m);
    let stored = first.read_with(cx, |s, _| {
        s.draft(&key_of("C2", None)).map(|d| d.text.to_string())
    });
    assert_eq!(stored.as_deref(), Some(BOTH));
}

#[gpui::test]
async fn closing_the_pane_after_the_pop_out_closed_keeps_both(cx: &mut TestAppContext) {
    let m = main_window(cx);
    pop_out_closed_first(cx, &m);
    keys(cx, &m, CLOSE);
    assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some(BOTH));
}

#[gpui::test]
async fn closing_the_window_after_the_pop_out_closed_keeps_both(cx: &mut TestAppContext) {
    let m = main_window(cx);
    pop_out_closed_first(cx, &m);
    let session = session(cx, &m);
    // The test platform keeps a removed window, and so its view, while it is
    // the active one: another window comes forward, as on a desktop.
    let other = cx.add_window(|_, _| gpui::Empty);
    m.window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    other
        .update(cx, |_, window, _| window.activate_window())
        .unwrap();
    settle(cx);
    let stored = session.read_with(cx, |s, _| {
        s.draft(&key_of("C2", None)).map(|d| d.text.to_string())
    });
    assert_eq!(stored.as_deref(), Some(BOTH));
}

#[gpui::test]
async fn quitting_after_the_pop_out_closed_keeps_both(cx: &mut TestAppContext) {
    let m = main_window(cx);
    pop_out_closed_first(cx, &m);
    let session = session(cx, &m);
    cx.quit();
    let stored = session.read_with(cx, |s, _| {
        s.draft(&key_of("C2", None)).map(|d| d.text.to_string())
    });
    assert_eq!(stored.as_deref(), Some(BOTH));
}

#[gpui::test]
async fn closing_the_side_panel_after_its_pop_out_closed_keeps_both(cx: &mut TestAppContext) {
    let m = main_window(cx);
    let pop = a_side_thread_typed_in_twice(cx, &m);
    close_popout(cx, pop);
    close_thread_panel(cx, &m);
    let stored = session(cx, &m).read_with(cx, |s, _| {
        s.draft(&key_of("C1", Some(ROOT)))
            .map(|d| d.text.to_string())
    });
    assert_eq!(stored.as_deref(), Some(BOTH));
}

#[gpui::test]
async fn a_send_after_the_pop_out_closed_leaves_its_text(cx: &mut TestAppContext) {
    let m = main_window(cx);
    pop_out_closed_first(cx, &m);
    write_in_pane(cx, &m, "!");
    keys(cx, &m, "enter");
    assert_eq!(main_text(cx, &m), "");
    assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some("outside"));
    open(cx, &m, "C3");
    assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some("outside"));
    open(cx, &m, "C2");
    assert_eq!(main_text(cx, &m), "outside");
}

#[gpui::test]
async fn emptying_the_pane_after_the_pop_out_closed_leaves_its_text(cx: &mut TestAppContext) {
    let m = main_window(cx);
    pop_out_closed_first(cx, &m);
    type_in_main(cx, &m, "");
    open(cx, &m, "C3");
    assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some("outside"));
    open(cx, &m, "C2");
    assert_eq!(main_text(cx, &m), "outside");
}

#[gpui::test]
async fn an_untouched_pane_takes_the_text_of_a_closing_pop_out(cx: &mut TestAppContext) {
    let m = main_window(cx);
    split_with(cx, &m, "C2");
    keys(cx, &m, POP);
    split_with(cx, &m, "C2");
    let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
    write_in_popout(cx, pop, "outside");
    activate(cx, &m);
    close_popout(cx, pop);
    assert_eq!(main_text(cx, &m), "outside");
    assert_joined_once(cx, &m, "outside");
}

/// A second pop-out, opened while the pane still holds its own text.
fn open_second_pop_out(cx: &mut TestAppContext, m: &Main) -> WindowHandle<PopoutView> {
    cx.update(|cx| {
        parla::popout::open_conversation(ws(), cid("C2"), cx);
    });
    settle(cx);
    let pop = popout_of(cx, "C2").expect("C2 is in a pop-out again");
    assert_eq!(popout_text(cx, pop), "outside");
    write_in_popout(cx, pop, "!");
    activate(cx, m);
    pop
}

#[gpui::test]
async fn closing_a_second_pop_out_does_not_double_the_text(cx: &mut TestAppContext) {
    let m = main_window(cx);
    pop_out_closed_first(cx, &m);
    let pop = open_second_pop_out(cx, &m);
    close_popout(cx, pop);
    assert_joined_once(cx, &m, "in the pane\n\noutside!");
}

#[gpui::test]
async fn leaving_over_a_second_pop_out_does_not_double_the_text(cx: &mut TestAppContext) {
    let m = main_window(cx);
    pop_out_closed_first(cx, &m);
    let pop = open_second_pop_out(cx, &m);
    open(cx, &m, "C3");
    assert_c2_keeps(cx, &m, pop, "in the pane\n\noutside!");
}

/// A send in `pop`, or in the focused pane, that stops at the pre-send strip.
mod strip {
    use super::*;
    use crate::plugins_presend::{Harness, TODO_MANIFEST, runtime};
    use parla::plugins::manager::PluginManager;

    struct Checked {
        m: Main,
        _h: Harness,
        _rt: tokio::runtime::Runtime,
    }

    /// [`main_window`] with the TODO check installed and started.
    fn checked_window(cx: &mut TestAppContext) -> Checked {
        cx.executor().allow_parking();
        let rt = runtime();
        let h = Harness::installed(&rt, TODO_MANIFEST, "todo_check");
        let settings = std::fs::read_to_string(&h.paths.settings).unwrap();
        let m = main_window_set(cx, Vec::new(), &settings);
        rt.block_on(h.manager.run_presend_checks(
            &h.plugins(),
            "TODO",
            std::time::Duration::from_secs(30),
        ));
        let manager: PluginManager = h.manager.clone();
        cx.update(|cx| {
            parla::runtime::init_runtime(cx);
            cx.set_global(manager);
        });
        Checked { m, _h: h, _rt: rt }
    }

    fn strip_shown(cx: &mut TestAppContext, pop: WindowHandle<PopoutView>) -> bool {
        pop.update(cx, |v, _, cx| {
            v.composer().unwrap().read(cx).presend_text(cx).is_some()
        })
        .unwrap()
    }

    #[gpui::test]
    async fn pop_out_onto_a_pre_send_strip_keeps_both_texts(cx: &mut TestAppContext) {
        let c = checked_window(cx);
        let m = &c.m;
        split_with(cx, m, "C2");
        keys(cx, m, POP);
        split_with(cx, m, "C2");
        write_in_pane(cx, m, "in the pane");
        let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
        write_in_popout(cx, pop, "outside TODO");
        VisualTestContext::from_window(pop.into(), cx).simulate_keystrokes("enter");
        settle_until(cx, |cx| strip_shown(cx, pop));
        activate(cx, m);
        keys(cx, m, POP);
        assert!(!strip_shown(cx, pop), "the text it was about changed");
        assert_c2_keeps(cx, m, pop, "in the pane\n\noutside TODO");
    }

    #[gpui::test]
    async fn move_back_onto_a_pre_send_strip_keeps_both_texts(cx: &mut TestAppContext) {
        let c = checked_window(cx);
        let m = &c.m;
        split_with(cx, m, "C2");
        keys(cx, m, POP);
        split_with(cx, m, "C2");
        write_in_pane(cx, m, "in the TODO pane");
        let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
        write_in_popout(cx, pop, "outside");
        activate(cx, m);
        keys(cx, m, "enter");
        settle_until(cx, |cx| {
            m.window
                .update(cx, |v, _, cx| {
                    v.composer(cx).unwrap().read(cx).presend_text(cx).is_some()
                })
                .unwrap()
        });
        move_back(cx, pop);
        let both = "in the TODO pane\n\noutside";
        assert_eq!(main_text(cx, m), both);
        open(cx, m, "C3");
        assert_eq!(draft_of(cx, m, "C2").as_deref(), Some(both));
    }
}

// Popping a pane out onto a pop-out whose draft is in an external editor.
mod editor {
    use std::path::PathBuf;
    use std::sync::Mutex;

    use super::*;
    use components::external_editor::{EditorHost, Waiter};

    /// Writes nothing by itself and stays open until `exit`.
    struct Editor {
        file: Arc<Mutex<Option<PathBuf>>>,
        release: std::sync::mpsc::Sender<()>,
    }

    impl Editor {
        fn save(&self, text: &str) {
            let p = self.file.lock().unwrap().clone().expect("editor started");
            std::fs::write(p, text).unwrap();
        }
        fn exit(&self) {
            self.release.send(()).unwrap();
        }
    }

    const WAITING: &str = r#"{"composer":{"external_editor":"zed --wait"}}"#;

    /// Fakes the editor of `m`: a waiting one, or (without a setting) the
    /// default app.
    fn fake_editor(cx: &mut TestAppContext, m: &Main) -> Editor {
        let file = Arc::new(Mutex::new(None));
        let (release, rx) = std::sync::mpsc::channel();
        let rx = Arc::new(Mutex::new(Some(rx)));
        let (f, opened) = (file.clone(), file.clone());
        let host = EditorHost {
            spawn: Arc::new(move |_: &[String], path: &std::path::Path| {
                *f.lock().unwrap() = Some(path.to_path_buf());
                let rx = rx.lock().unwrap().take();
                let wait: Waiter = Box::new(move || {
                    if let Some(rx) = rx {
                        let _ = rx.recv();
                    }
                });
                Ok(wait)
            }),
            open: Some(Arc::new(move |path: &std::path::Path| {
                *opened.lock().unwrap() = Some(path.to_path_buf());
            })),
            var: Arc::new(|_| None),
            dir: m._dir.path().join("editor"),
        };
        cx.update(|cx| cx.set_global(host));
        Editor { file, release }
    }

    fn open_editor(cx: &mut TestAppContext, pop: WindowHandle<PopoutView>) {
        pop.update(cx, |v, _, cx| {
            let composer = v.composer().unwrap().clone();
            composer.update(cx, |c, cx| c.open_in_editor(cx));
        })
        .unwrap();
        settle(cx);
        assert!(editing(cx, pop));
    }

    /// Ends the editor session with Done (`apply`) or Cancel.
    fn finish(cx: &mut TestAppContext, pop: WindowHandle<PopoutView>, apply: bool) {
        pop.update(cx, |v, _, cx| {
            let composer = v.composer().unwrap().clone();
            composer.update(cx, |c, cx| c.finish_external(apply, cx));
        })
        .unwrap();
        settle(cx);
    }

    /// C2 typed in a pane and in its pop-out, the pop-out's draft out in an
    /// editor, then the pane popped out onto it.
    fn popped_onto(
        cx: &mut TestAppContext,
        settings: &str,
    ) -> (Main, WindowHandle<PopoutView>, Editor) {
        cx.executor().allow_parking();
        let m = main_window_set(cx, Vec::new(), settings);
        let editor = fake_editor(cx, &m);
        split_with(cx, &m, "C2");
        keys(cx, &m, POP);
        split_with(cx, &m, "C2");
        write_in_pane(cx, &m, "in the pane");
        let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
        write_in_popout(cx, pop, "outside");
        open_editor(cx, pop);
        activate(cx, &m);
        keys(cx, &m, POP);
        assert_eq!(contents(cx, &m), ["C1"]);
        (m, pop, editor)
    }

    fn popped_onto_an_editor(cx: &mut TestAppContext) -> (Main, WindowHandle<PopoutView>, Editor) {
        popped_onto(cx, WAITING)
    }

    /// A pane replaces the text of an untouched pop-out whose draft is out in
    /// an editor: "outside" becomes "outside more".
    fn replaced_under_an_editor(
        cx: &mut TestAppContext,
        settings: &str,
    ) -> (Main, WindowHandle<PopoutView>, Editor) {
        cx.executor().allow_parking();
        let m = main_window_set(cx, Vec::new(), settings);
        let editor = fake_editor(cx, &m);
        split_with(cx, &m, "C2");
        write_in_pane(cx, &m, "outside");
        keys(cx, &m, POP);
        let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
        assert_eq!(popout_text(cx, pop), "outside");
        open_editor(cx, pop);
        activate(cx, &m);
        split_with(cx, &m, "C2");
        type_in_main(cx, &m, "outside more");
        keys(cx, &m, POP);
        assert_eq!(popout_text(cx, pop), "outside more");
        (m, pop, editor)
    }

    /// The pane of C2 shows the joined draft, is edited and popped out again
    /// while the editor is still open.
    fn popped_again(cx: &mut TestAppContext) -> (Main, WindowHandle<PopoutView>, Editor) {
        let (m, pop, editor) = popped_onto_an_editor(cx);
        activate(cx, &m);
        split_with(cx, &m, "C2");
        assert_eq!(main_text(cx, &m), BOTH);
        type_in_main(cx, &m, "in the pane\n\noutside!");
        keys(cx, &m, POP);
        assert_eq!(popout_text(cx, pop), "in the pane\n\noutside!");
        (m, pop, editor)
    }

    /// An empty pop-out opens its editor, then takes the text of a pane twice:
    /// "in the pane", then "in the pane!".
    fn popped_twice_onto_an_empty_editor(
        cx: &mut TestAppContext,
    ) -> (Main, WindowHandle<PopoutView>, Editor) {
        cx.executor().allow_parking();
        let m = main_window_set(cx, Vec::new(), WAITING);
        let editor = fake_editor(cx, &m);
        split_with(cx, &m, "C2");
        keys(cx, &m, POP);
        let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
        open_editor(cx, pop);
        activate(cx, &m);
        split_with(cx, &m, "C2");
        write_in_pane(cx, &m, "in the pane");
        keys(cx, &m, POP);
        assert_eq!(popout_text(cx, pop), "in the pane");
        activate(cx, &m);
        split_with(cx, &m, "C2");
        assert_eq!(main_text(cx, &m), "in the pane");
        type_in_main(cx, &m, "in the pane!");
        keys(cx, &m, POP);
        assert_eq!(popout_text(cx, pop), "in the pane!");
        (m, pop, editor)
    }

    fn assert_keeps(cx: &mut TestAppContext, m: &Main, pop: WindowHandle<PopoutView>, text: &str) {
        assert!(!editing(cx, pop));
        assert_eq!(popout_text(cx, pop), text);
        close(cx, pop);
        assert_eq!(draft_of(cx, m, "C2").as_deref(), Some(text));
    }

    fn editing(cx: &mut TestAppContext, pop: WindowHandle<PopoutView>) -> bool {
        pop.update(cx, |v, _, cx| {
            v.composer().unwrap().read(cx).external_editing()
        })
        .unwrap()
    }

    fn close(cx: &mut TestAppContext, pop: WindowHandle<PopoutView>) {
        pop.update(cx, |_, window, _| window.remove_window())
            .unwrap();
        settle(cx);
    }

    #[gpui::test]
    async fn an_editor_left_unchanged_keeps_both_texts(cx: &mut TestAppContext) {
        let (m, pop, editor) = popped_onto_an_editor(cx);
        assert_eq!(popout_text(cx, pop), BOTH);
        assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some(BOTH));
        editor.exit();
        settle_until(cx, |cx| !editing(cx, pop));
        assert_eq!(popout_text(cx, pop), BOTH);
        close(cx, pop);
        assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some(BOTH));
    }

    #[gpui::test]
    async fn the_next_editor_save_keeps_the_text_of_the_pane(cx: &mut TestAppContext) {
        let (m, pop, editor) = popped_onto_an_editor(cx);
        editor.save("outside, edited");
        editor.exit();
        settle_until(cx, |cx| !editing(cx, pop));
        let both = "in the pane\n\noutside, edited";
        assert_eq!(popout_text(cx, pop), both);
        close(cx, pop);
        assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some(both));
    }

    #[gpui::test]
    async fn an_editor_that_outlives_the_pop_out_keeps_the_text_of_the_pane(
        cx: &mut TestAppContext,
    ) {
        let (m, pop, editor) = popped_onto_an_editor(cx);
        close(cx, pop);
        assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some(BOTH));
        editor.save("outside, edited");
        editor.exit();
        let both = "in the pane\n\noutside, edited";
        settle_until(cx, |cx| draft_of(cx, &m, "C2").as_deref() == Some(both));
    }

    #[gpui::test]
    async fn cancel_after_the_pane_replaced_the_draft_keeps_its_text(cx: &mut TestAppContext) {
        let (m, pop, _editor) = replaced_under_an_editor(cx, WAITING);
        finish(cx, pop, false);
        assert_keeps(cx, &m, pop, "outside more");
    }

    #[gpui::test]
    async fn an_unchanged_editor_keeps_the_replacing_text(cx: &mut TestAppContext) {
        let (m, pop, _editor) = replaced_under_an_editor(cx, WAITING);
        finish(cx, pop, true);
        assert_keeps(cx, &m, pop, "outside more");
    }

    #[gpui::test]
    async fn a_save_after_a_replacement_loses_neither_text(cx: &mut TestAppContext) {
        let (m, pop, editor) = replaced_under_an_editor(cx, WAITING);
        editor.save("outside, edited");
        finish(cx, pop, true);
        assert_keeps(cx, &m, pop, "outside more\n\noutside, edited");
    }

    #[gpui::test]
    async fn a_second_pop_out_does_not_add_the_first_text_again(cx: &mut TestAppContext) {
        let (m, pop, editor) = popped_again(cx);
        editor.save("outside, edited");
        finish(cx, pop, true);
        assert_keeps(cx, &m, pop, "in the pane\n\noutside!\n\noutside, edited");
    }

    #[gpui::test]
    async fn cancel_after_a_second_pop_out_keeps_the_pane_text(cx: &mut TestAppContext) {
        let (m, pop, _editor) = popped_again(cx);
        finish(cx, pop, false);
        assert_keeps(cx, &m, pop, "in the pane\n\noutside!");
    }

    #[gpui::test]
    async fn cancel_after_a_join_keeps_both_texts(cx: &mut TestAppContext) {
        let (m, pop, editor) = popped_onto_an_editor(cx);
        editor.save("outside, edited");
        finish(cx, pop, false);
        assert_keeps(cx, &m, pop, BOTH);
    }

    #[gpui::test]
    async fn done_after_a_join_keeps_the_text_of_the_pane(cx: &mut TestAppContext) {
        let (m, pop, editor) = popped_onto_an_editor(cx);
        editor.save("outside, edited");
        finish(cx, pop, true);
        assert_keeps(cx, &m, pop, "in the pane\n\noutside, edited");
    }

    #[gpui::test]
    async fn a_default_app_save_after_a_join_keeps_the_text_of_the_pane(cx: &mut TestAppContext) {
        let (m, pop, editor) = popped_onto(cx, "{}");
        editor.save("outside, edited");
        let both = "in the pane\n\noutside, edited";
        settle_until(cx, |cx| popout_text(cx, pop) == both);
        assert_eq!(popout_text(cx, pop), both);
        editor.save("outside");
        settle_until(cx, |cx| popout_text(cx, pop) == BOTH);
        finish(cx, pop, true);
        assert_keeps(cx, &m, pop, BOTH);
    }

    #[gpui::test]
    async fn cancel_after_two_pop_outs_onto_an_empty_editor_keeps_the_last_text(
        cx: &mut TestAppContext,
    ) {
        let (m, pop, _editor) = popped_twice_onto_an_empty_editor(cx);
        finish(cx, pop, false);
        assert_keeps(cx, &m, pop, "in the pane!");
    }

    #[gpui::test]
    async fn a_save_after_two_pop_outs_onto_an_empty_editor_keeps_the_last_text(
        cx: &mut TestAppContext,
    ) {
        let (m, pop, editor) = popped_twice_onto_an_empty_editor(cx);
        editor.save("E");
        finish(cx, pop, true);
        assert_keeps(cx, &m, pop, "in the pane!\n\nE");
    }

    /// The editor saved since the first join and the pane holds another text:
    /// the second join keeps what the first one added.
    #[gpui::test]
    async fn a_second_join_keeps_the_text_of_the_first(cx: &mut TestAppContext) {
        let (m, pop, editor) = popped_onto_an_editor(cx);
        editor.save("outside, edited");
        activate(cx, &m);
        split_with(cx, &m, "C2");
        type_in_main(cx, &m, "later");
        keys(cx, &m, POP);
        assert_eq!(
            popout_text(cx, pop),
            "later\n\nin the pane\n\noutside, edited"
        );
        editor.save("outside, again");
        finish(cx, pop, true);
        assert_keeps(cx, &m, pop, "later\n\nin the pane\n\noutside, again");
    }

    #[gpui::test]
    async fn a_default_app_revert_after_a_replacement_keeps_the_replacing_text(
        cx: &mut TestAppContext,
    ) {
        let (m, pop, editor) = replaced_under_an_editor(cx, "{}");
        editor.save("outside, edited");
        let both = "outside more\n\noutside, edited";
        settle_until(cx, |cx| popout_text(cx, pop) == both);
        editor.save("outside");
        settle_until(cx, |cx| popout_text(cx, pop) == "outside more");
        finish(cx, pop, true);
        assert_keeps(cx, &m, pop, "outside more");
    }

    /// C2 typed in a pane and in its pop-out, the pop-out's draft out in an
    /// editor, then Move Back.
    fn moved_back_under_an_editor(cx: &mut TestAppContext) -> (Main, Editor) {
        cx.executor().allow_parking();
        let m = main_window_set(cx, Vec::new(), WAITING);
        let editor = fake_editor(cx, &m);
        let pop = typed_in_pane_and_pop_out(cx, &m);
        open_editor(cx, pop);
        move_back(cx, pop);
        assert!(popout_of(cx, "C2").is_none());
        assert_eq!(main_text(cx, &m), BOTH);
        assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some(BOTH));
        (m, editor)
    }

    /// The pane of C2 shows `text`, and leaving it stores `text`.
    fn assert_pane_keeps(cx: &mut TestAppContext, m: &Main, text: &str) {
        assert_eq!(main_text(cx, m), text);
        open(cx, m, "C3");
        assert_eq!(draft_of(cx, m, "C2").as_deref(), Some(text));
    }

    #[gpui::test]
    async fn a_save_after_move_back_keeps_both_texts(cx: &mut TestAppContext) {
        let (m, editor) = moved_back_under_an_editor(cx);
        editor.save("outside, edited");
        editor.exit();
        let both = "in the pane\n\noutside, edited";
        settle_until(cx, |cx| main_text(cx, &m) == both);
        assert_pane_keeps(cx, &m, both);
    }

    #[gpui::test]
    async fn an_editor_left_unchanged_after_move_back_keeps_both_texts(cx: &mut TestAppContext) {
        let (m, editor) = moved_back_under_an_editor(cx);
        editor.exit();
        settle(cx);
        assert_pane_keeps(cx, &m, BOTH);
    }

    /// The pop-out did not change its draft: the pane's text takes its place,
    /// and the editor's later save is not lost.
    #[gpui::test]
    async fn a_save_after_move_back_of_an_untouched_pop_out_keeps_both_texts(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let m = main_window_set(cx, Vec::new(), WAITING);
        let editor = fake_editor(cx, &m);
        split_with(cx, &m, "C2");
        write_in_pane(cx, &m, "outside");
        keys(cx, &m, POP);
        let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
        open_editor(cx, pop);
        activate(cx, &m);
        split_with(cx, &m, "C2");
        type_in_main(cx, &m, "outside more");
        move_back(cx, pop);
        editor.save("outside, edited");
        editor.exit();
        let both = "outside more\n\noutside, edited";
        settle_until(cx, |cx| main_text(cx, &m) == both);
        assert_pane_keeps(cx, &m, both);
    }

    /// C2 typed in a pane whose draft is out in an editor, and in its pop-out.
    fn pane_editor_and_pop_out(
        cx: &mut TestAppContext,
    ) -> (Main, WindowHandle<PopoutView>, Editor) {
        cx.executor().allow_parking();
        let m = main_window_set(cx, Vec::new(), WAITING);
        let editor = fake_editor(cx, &m);
        let pop = typed_in_pane_and_pop_out(cx, &m);
        let composer = m
            .window
            .update(cx, |v, _, cx| v.composer(cx).unwrap().clone())
            .unwrap();
        composer.update(cx, |c, cx| c.open_in_editor(cx));
        settle(cx);
        (m, pop, editor)
    }

    #[gpui::test]
    async fn closing_a_pane_under_its_editor_keeps_both_texts(cx: &mut TestAppContext) {
        let (m, pop, editor) = pane_editor_and_pop_out(cx);
        keys(cx, &m, CLOSE);
        assert_eq!(popout_text(cx, pop), BOTH);
        editor.save("in the pane, edited");
        editor.exit();
        let both = "in the pane, edited\n\noutside";
        settle_until(cx, |cx| popout_text(cx, pop) == both);
        assert_c2_keeps_after_save(cx, &m, pop, both);
    }

    fn assert_c2_keeps_after_save(
        cx: &mut TestAppContext,
        m: &Main,
        pop: WindowHandle<PopoutView>,
        text: &str,
    ) {
        close(cx, pop);
        assert_eq!(draft_of(cx, m, "C2").as_deref(), Some(text));
    }

    #[gpui::test]
    async fn a_save_of_the_pane_editor_after_move_back_keeps_both_texts(cx: &mut TestAppContext) {
        let (m, pop, editor) = pane_editor_and_pop_out(cx);
        move_back(cx, pop);
        assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some(BOTH));
        editor.save("in the pane, edited");
        editor.exit();
        let both = "in the pane, edited\n\noutside";
        settle_until(cx, |cx| main_text(cx, &m) == both);
        assert_pane_keeps(cx, &m, both);
    }

    #[gpui::test]
    async fn cancel_in_the_pane_editor_after_move_back_keeps_both_texts(cx: &mut TestAppContext) {
        let (m, pop, editor) = pane_editor_and_pop_out(cx);
        move_back(cx, pop);
        let composer = m
            .window
            .update(cx, |v, _, cx| v.composer(cx).unwrap().clone())
            .unwrap();
        composer.update(cx, |c, cx| c.finish_external(false, cx));
        settle(cx);
        editor.exit();
        assert_pane_keeps(cx, &m, BOTH);
    }

    /// C2 typed in a pane and in its pop-out, whose draft goes out in an
    /// editor; then the pane closes.
    fn pane_closed_over_a_pop_out_editor(
        cx: &mut TestAppContext,
    ) -> (Main, WindowHandle<PopoutView>, Editor) {
        cx.executor().allow_parking();
        let m = main_window_set(cx, Vec::new(), WAITING);
        let editor = fake_editor(cx, &m);
        let pop = typed_in_pane_and_pop_out(cx, &m);
        open_editor(cx, pop);
        activate(cx, &m);
        keys(cx, &m, CLOSE);
        assert_eq!(popout_text(cx, pop), BOTH);
        (m, pop, editor)
    }

    #[gpui::test]
    async fn cancel_after_a_pane_closed_keeps_both_texts(cx: &mut TestAppContext) {
        let (m, pop, _editor) = pane_closed_over_a_pop_out_editor(cx);
        finish(cx, pop, false);
        assert_keeps(cx, &m, pop, BOTH);
    }

    #[gpui::test]
    async fn done_after_a_pane_closed_keeps_the_text_of_the_pane(cx: &mut TestAppContext) {
        let (m, pop, editor) = pane_closed_over_a_pop_out_editor(cx);
        editor.save("outside, edited");
        finish(cx, pop, true);
        assert_keeps(cx, &m, pop, "in the pane\n\noutside, edited");
    }

    /// Pane C2 empty and out in an editor; its pop-out holds "outside".
    fn empty_pane_editor_and_pop_out(
        cx: &mut TestAppContext,
    ) -> (Main, WindowHandle<PopoutView>, Editor) {
        cx.executor().allow_parking();
        let m = main_window_set(cx, Vec::new(), WAITING);
        let editor = fake_editor(cx, &m);
        split_with(cx, &m, "C2");
        keys(cx, &m, POP);
        split_with(cx, &m, "C2");
        let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
        open_pane_editor(cx, &m);
        write_in_popout(cx, pop, "outside");
        activate(cx, &m);
        (m, pop, editor)
    }

    fn open_pane_editor(cx: &mut TestAppContext, m: &Main) {
        let composer = m
            .window
            .update(cx, |v, _, cx| v.composer(cx).unwrap().clone())
            .unwrap();
        composer.update(cx, |c, cx| c.open_in_editor(cx));
        settle(cx);
    }

    fn save_and_exit(cx: &mut TestAppContext, editor: &Editor, pop: WindowHandle<PopoutView>) {
        editor.save("edited");
        editor.exit();
        settle_until(cx, |cx| popout_text(cx, pop).contains("edited"));
    }

    #[gpui::test]
    async fn closing_an_empty_pane_under_its_editor_keeps_the_save(cx: &mut TestAppContext) {
        let (m, pop, editor) = empty_pane_editor_and_pop_out(cx);
        keys(cx, &m, CLOSE);
        save_and_exit(cx, &editor, pop);
        assert_eq!(popout_text(cx, pop), "edited\n\noutside");
        assert_c2_keeps_after_save(cx, &m, pop, "edited\n\noutside");
    }

    #[gpui::test]
    async fn switching_an_empty_pane_under_its_editor_keeps_the_save(cx: &mut TestAppContext) {
        let (m, pop, editor) = empty_pane_editor_and_pop_out(cx);
        open(cx, &m, "C3");
        save_and_exit(cx, &editor, pop);
        assert_eq!(popout_text(cx, pop), "edited\n\noutside");
        assert_c2_keeps_after_save(cx, &m, pop, "edited\n\noutside");
    }

    #[gpui::test]
    async fn an_empty_pane_editor_left_unchanged_keeps_the_pop_out_text(cx: &mut TestAppContext) {
        let (m, pop, editor) = empty_pane_editor_and_pop_out(cx);
        keys(cx, &m, CLOSE);
        editor.exit();
        settle(cx);
        assert_eq!(popout_text(cx, pop), "outside");
        assert_c2_keeps_after_save(cx, &m, pop, "outside");
    }

    #[gpui::test]
    async fn a_save_in_an_empty_pane_editor_after_move_back_goes_first(cx: &mut TestAppContext) {
        let (m, pop, editor) = empty_pane_editor_and_pop_out(cx);
        move_back(cx, pop);
        editor.save("edited");
        editor.exit();
        settle_until(cx, |cx| main_text(cx, &m).contains("edited"));
        assert_pane_keeps(cx, &m, "edited\n\noutside");
    }

    /// The pane's editor was opened on a draft it had not changed.
    #[gpui::test]
    async fn a_save_in_an_untouched_pane_editor_after_move_back_goes_first(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let m = main_window_set(cx, Vec::new(), WAITING);
        let editor = fake_editor(cx, &m);
        let pop = typed_in_pane_and_pop_out(cx, &m);
        open(cx, &m, "C3");
        open(cx, &m, "C2");
        write_in_popout(cx, pop, "!");
        activate(cx, &m);
        open_pane_editor(cx, &m);
        move_back(cx, pop);
        editor.save("edited");
        editor.exit();
        settle_until(cx, |cx| main_text(cx, &m).contains("edited"));
        assert_pane_keeps(cx, &m, &format!("edited\n\n{BOTH}!"));
    }

    /// Saved, the editor still running, when the pane goes.
    #[gpui::test]
    async fn a_save_made_before_the_pane_closed_is_kept(cx: &mut TestAppContext) {
        let (m, pop, editor) = pane_editor_and_pop_out(cx);
        editor.save("edited");
        keys(cx, &m, CLOSE);
        editor.exit();
        settle_until(cx, |cx| popout_text(cx, pop).contains("edited"));
        assert_c2_keeps_after_save(cx, &m, pop, "edited\n\noutside");
    }

    #[gpui::test]
    async fn closing_the_pop_out_first_keeps_both_under_the_pane_editor(cx: &mut TestAppContext) {
        let (m, pop, editor) = pane_editor_and_pop_out(cx);
        close_popout(cx, pop);
        editor.save("edited");
        editor.exit();
        settle_until(cx, |cx| main_text(cx, &m) == "edited");
        open(cx, &m, "C3");
        assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some("edited\n\noutside"));
    }

    #[gpui::test]
    async fn a_pane_closed_under_its_editor_after_the_pop_out_keeps_both(cx: &mut TestAppContext) {
        let (m, pop, editor) = pane_editor_and_pop_out(cx);
        close_popout(cx, pop);
        keys(cx, &m, CLOSE);
        assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some(BOTH));
        editor.save("edited");
        editor.exit();
        let both = Some("edited\n\noutside");
        settle_until(cx, |cx| draft_of(cx, &m, "C2").as_deref() == both);
    }

    #[gpui::test]
    async fn cancel_after_closing_the_pop_out_keeps_both(cx: &mut TestAppContext) {
        let (m, pop, editor) = pane_editor_and_pop_out(cx);
        close_popout(cx, pop);
        let composer = m
            .window
            .update(cx, |v, _, cx| v.composer(cx).unwrap().clone())
            .unwrap();
        composer.update(cx, |c, cx| c.finish_external(false, cx));
        settle(cx);
        editor.exit();
        assert_eq!(main_text(cx, &m), "in the pane");
        open(cx, &m, "C3");
        assert_eq!(draft_of(cx, &m, "C2").as_deref(), Some(BOTH));
    }

    #[gpui::test]
    async fn closing_a_pop_out_under_its_editor_keeps_both(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let m = main_window_set(cx, Vec::new(), WAITING);
        let editor = fake_editor(cx, &m);
        let pop = typed_in_pane_and_pop_out(cx, &m);
        open_editor(cx, pop);
        close_popout(cx, pop);
        assert_eq!(main_text(cx, &m), "in the pane");
        editor.save("edited");
        editor.exit();
        settle_until(cx, |cx| draft_of(cx, &m, "C2").as_deref() == Some("edited"));
        open(cx, &m, "C3");
        let both = Some("in the pane\n\nedited");
        assert_eq!(draft_of(cx, &m, "C2").as_deref(), both);
    }

    /// An editor of an earlier visit ends while a second one is open in the
    /// pop-out; the pane then joins. Its result is not lost.
    #[gpui::test]
    async fn a_waiting_late_editor_result_survives_a_join(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let m = main_window_set(cx, Vec::new(), WAITING);
        let first = fake_editor(cx, &m);
        split_with(cx, &m, "C2");
        write_in_pane(cx, &m, "outside");
        keys(cx, &m, POP);
        let pop = popout_of(cx, "C2").expect("C2 is in a pop-out");
        open_editor(cx, pop);
        close(cx, pop);
        activate(cx, &m);
        split_with(cx, &m, "C2");
        keys(cx, &m, POP);
        let pop = popout_of(cx, "C2").expect("C2 is in a pop-out again");
        let second = fake_editor(cx, &m);
        open_editor(cx, pop);
        let arrived = std::rc::Rc::new(std::cell::Cell::new(false));
        let flag = arrived.clone();
        let session = session(cx, &m);
        let _sub = cx.update(|cx| {
            cx.subscribe(&session, move |_, ev: &parla::session::SessionEvent, _| {
                if matches!(ev, parla::session::SessionEvent::LateEditorDraft(_)) {
                    flag.set(true);
                }
            })
        });
        first.save("outside one");
        first.exit();
        settle_until(cx, |_| arrived.get());
        activate(cx, &m);
        split_with(cx, &m, "C2");
        type_in_main(cx, &m, "in the pane");
        keys(cx, &m, POP);
        finish(cx, pop, true);
        drop(second);
        assert_keeps(cx, &m, pop, "in the pane\n\noutside one");
    }
}
