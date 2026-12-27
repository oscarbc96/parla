//! History back and forward, and the quick switcher wired to the window.

use std::sync::Arc;

use crate::support::*;
use components::SwitchTarget;
use components::media_viewer::{Gallery, ViewerItem};
use domain::test_support::{cid, conv, mid};
use gpui::TestAppContext;
use parla::nav_history::{CAPACITY, NavEntry, NavHistory, Opened, RECENT};
use parla::removal::AppDirs;
use parla::root_view::RootView;
use parla::workspaces::WorkspacesHandle;
use store::{MemoryStore, Store};

fn entry(w: &str, c: &str) -> NavEntry {
    NavEntry {
        workspace: key(w),
        conversation: cid(c),
        message: None,
    }
}

#[test]
fn back_and_forward_walk_the_entries() {
    let mut h = NavHistory::new();
    for c in ["A", "B", "C"] {
        h.visit(entry("w1", c));
    }
    assert_eq!(h.back(|_| true), Some(entry("w1", "B")));
    assert_eq!(h.back(|_| true), Some(entry("w1", "A")));
    assert_eq!(h.back(|_| true), None);
    assert_eq!(h.forward(|_| true), Some(entry("w1", "B")));
    assert_eq!(h.current(), Some(&entry("w1", "B")));
}

#[test]
fn new_open_drops_forward() {
    let mut h = NavHistory::new();
    for c in ["A", "B", "C"] {
        h.visit(entry("w1", c));
    }
    h.back(|_| true);
    h.back(|_| true);
    h.visit(entry("w1", "D"));
    assert_eq!(h.forward(|_| true), None);
    assert_eq!(h.back(|_| true), Some(entry("w1", "A")));
}

#[test]
fn revisiting_the_current_one_adds_nothing() {
    let mut h = NavHistory::new();
    h.visit(entry("w1", "A"));
    h.visit(entry("w1", "A"));
    assert_eq!(h.len(), 1);
    // The message of a jump is kept.
    let mut jump = entry("w1", "A");
    jump.message = Some(mid("A", "1.000000"));
    h.visit(jump.clone());
    assert_eq!(h.len(), 1);
    assert_eq!(h.current(), Some(&jump));
}

#[test]
fn same_id_in_two_workspaces_is_two_entries() {
    let mut h = NavHistory::new();
    h.visit(entry("w1", "D1"));
    h.visit(entry("w2", "D1"));
    assert_eq!(h.len(), 2);
    assert_eq!(h.back(|_| true), Some(entry("w1", "D1")));
}

#[test]
fn capacity_is_bounded() {
    let mut h = NavHistory::new();
    for i in 0..CAPACITY + 30 {
        h.visit(entry("w1", &format!("C{i}")));
    }
    assert_eq!(h.len(), CAPACITY);
    assert_eq!(
        h.current(),
        Some(&entry("w1", &format!("C{}", CAPACITY + 29)))
    );
    // The oldest were dropped.
    let mut n = 0;
    while h.back(|_| true).is_some() {
        n += 1;
    }
    assert_eq!(n, CAPACITY - 1);
}

#[test]
fn invalid_entries_are_skipped() {
    let mut h = NavHistory::new();
    for c in ["A", "B", "C"] {
        h.visit(entry("w1", c));
    }
    assert_eq!(
        h.back(|e| e.conversation != cid("B")),
        Some(entry("w1", "A"))
    );
    // Nothing valid behind: the position stays.
    assert_eq!(h.back(|_| false), None);
    assert_eq!(h.current(), Some(&entry("w1", "A")));
}

#[test]
fn recent_is_newest_first_without_duplicates() {
    let mut h = NavHistory::new();
    for c in ["A", "B", "A", "C"] {
        h.visit(entry("w1", c));
    }
    let r: Vec<_> = h.recent().into_iter().map(|(_, t)| t).collect();
    assert_eq!(
        r,
        [
            SwitchTarget::Conversation(cid("C")),
            SwitchTarget::Conversation(cid("A")),
            SwitchTarget::Conversation(cid("B")),
        ]
    );
}

fn viewer_file(id: &str) -> Gallery {
    let file = domain::FileRef {
        id: domain::FileId(Arc::from(id)),
        name: Arc::from(format!("{id}.pdf")),
        title: None,
        mime: Arc::from("application/pdf"),
        size: 1,
        kind: domain::FileKind::Pdf,
        thumbs: Arc::from([]),
        animated: [].into(),
        download: None,
        preview: None,
        video: None,
        tombstone: false,
        lines: None,
        ext: domain::ProviderExt::none(),
    };
    Gallery::new(
        vec![ViewerItem {
            file,
            message: mid("C1", "1.000000"),
            sender: "Ana".into(),
            created: None,
        }],
        0,
    )
}

#[test]
fn threads_and_files_join_the_recents_newest_first_once() {
    let mut h = NavHistory::new();
    h.visit(entry("w1", "A"));
    h.opened_thread(key("w1"), mid("A", "1.000000"), Some("plan".into()));
    h.opened_file(key("w2"), viewer_file("F1"), false);
    h.visit(entry("w1", "B"));
    // Opening the thread again moves it to the front, keeping its snippet.
    h.opened_thread(key("w1"), mid("A", "1.000000"), None);
    let r: Vec<_> = h.recent();
    assert_eq!(
        r,
        [
            (key("w1"), SwitchTarget::Thread(mid("A", "1.000000"))),
            (key("w1"), SwitchTarget::Conversation(cid("B"))),
            (
                key("w2"),
                SwitchTarget::File(domain::FileId(Arc::from("F1")))
            ),
            (key("w1"), SwitchTarget::Conversation(cid("A"))),
        ]
    );
    let snippet = h.opened().find_map(|(_, o)| match o {
        Opened::Thread { snippet, .. } => snippet.clone(),
        _ => None,
    });
    assert_eq!(snippet.as_deref(), Some("plan"));
    // The same file id in another workspace is another file.
    h.opened_file(key("w1"), viewer_file("F1"), true);
    assert_eq!(h.recent().len(), 5);
}

#[test]
fn recents_are_bounded() {
    let mut h = NavHistory::new();
    for i in 0..RECENT + 10 {
        h.opened_thread(key("w1"), mid("A", &format!("{i}.000000")), None);
        h.opened_file(key("w1"), viewer_file(&format!("F{i}")), false);
    }
    let r = h.recent();
    assert_eq!(r.len(), RECENT);
    assert_eq!(
        r[0],
        (
            key("w1"),
            SwitchTarget::File(domain::FileId(Arc::from(format!("F{}", RECENT + 9))))
        )
    );
}

// ---- the window ----

fn view<'a>(
    cx: &'a mut TestAppContext,
    e: &Env,
) -> (gpui::Entity<RootView>, &'a mut gpui::VisualTestContext) {
    let dirs = AppDirs {
        data: e.data.clone(),
        cache: e.cache.clone(),
    };
    cx.update(|cx| {
        cx.set_global(dirs);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    let r = e.registry.clone();
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|window, cx| RootView::new(&r, st, window, cx));
    let ws = vcx.update(|_, cx| cx.global::<WorkspacesHandle>().0.clone());
    settle_visual_until(vcx, |cx| ws.read_with(cx, |w, cx| w.ready_to_lock(cx)));
    (view, vcx)
}

fn settle_visual(cx: &mut gpui::VisualTestContext) {
    for _ in 0..30 {
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn where_am_i(view: &gpui::Entity<RootView>, cx: &mut gpui::VisualTestContext) -> (String, String) {
    view.read_with(cx, |v, cx| {
        (
            v.session().unwrap().read(cx).state().workspace.id.0.clone(),
            v.shown_conversation(cx)
                .map(|c| c.0.to_string())
                .unwrap_or_default(),
        )
    })
}

/// Each workspace gets a channel `C<n>` besides the DM `D1`.
fn add_channels(e: &Env) {
    for (i, p) in e.providers.iter().enumerate() {
        p.add_conversation(conv(&format!("C{}", i + 1), &format!("chan{}", i + 1)));
    }
}

fn open(view: &gpui::Entity<RootView>, w: &str, c: &str, cx: &mut gpui::VisualTestContext) {
    let (w, c) = (key(w), cid(c));
    let want = (w.id.0.clone(), c.0.to_string());
    view.update_in(cx, |v, window, cx| v.navigate(w, c, None, window, cx));
    settle_visual_until(cx, |cx| where_am_i(view, cx) == want);
}

/// Wait until every workspace has loaded its channel from its provider (the
/// switcher lists what the sessions hold when it opens).
fn wait_channels_loaded(cx: &mut gpui::VisualTestContext) {
    let ws = cx.update(|_, cx| cx.global::<WorkspacesHandle>().0.clone());
    settle_visual_until(cx, |cx| {
        ws.read_with(cx, |w, cx| {
            (1..=3).all(|i| {
                w.session(&key(&format!("w{i}"))).is_some_and(|s| {
                    s.read(cx)
                        .state()
                        .conversations
                        .contains_key(&cid(&format!("C{i}")))
                })
            })
        })
    });
}

/// Opens the switcher; the window ignores the request until it is ready.
fn open_switcher_when_ready(view: &gpui::Entity<RootView>, cx: &mut gpui::VisualTestContext) {
    settle_visual_until(cx, |cx| {
        if view.read_with(cx, |v, _| v.quick_switcher().is_none()) {
            view.update_in(cx, |v, window, cx| v.open_quick_switcher(window, cx));
        }
        view.read_with(cx, |v, _| v.quick_switcher().is_some())
    });
}

/// Wait (real time, bounded) until the window shows `c` of workspace `w`,
/// then assert it: the store and providers answer from their own threads.
fn expect_at(view: &gpui::Entity<RootView>, cx: &mut gpui::VisualTestContext, w: &str, c: &str) {
    let want = (w.to_string(), c.to_string());
    settle_visual_until(cx, |cx| where_am_i(view, cx) == want);
    assert_eq!(where_am_i(view, cx), want);
}

#[gpui::test]
async fn back_forward_across_workspaces(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    add_channels(&e);
    let (view, cx) = view(cx, &e);
    wait_channels_loaded(cx);
    open(&view, "w1", "D1", cx);
    open(&view, "w2", "C2", cx);
    open(&view, "w3", "D1", cx);
    assert_eq!(where_am_i(&view, cx), ("w3".into(), "D1".into()));
    view.update_in(cx, |v, window, cx| v.go_back(window, cx));
    expect_at(&view, cx, "w2", "C2");
    view.update_in(cx, |v, window, cx| v.go_back(window, cx));
    expect_at(&view, cx, "w1", "D1");
    view.update_in(cx, |v, window, cx| v.go_forward(window, cx));
    expect_at(&view, cx, "w2", "C2");
    view.update_in(cx, |v, window, cx| v.go_forward(window, cx));
    expect_at(&view, cx, "w3", "D1");
}

/// The mouse's back and forward side buttons walk the history from anywhere
/// in the window: the sidebar, the conversation and the composer.
#[gpui::test]
async fn mouse_back_and_forward_buttons_walk_the_history(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, NavigationDirection, point};
    let e = env(cx, "{}");
    add_channels(&e);
    let (view, cx) = view(cx, &e);
    wait_channels_loaded(cx);
    open(&view, "w1", "D1", cx);
    open(&view, "w1", "C1", cx);
    open(&view, "w2", "C2", cx);
    let size = cx.update(|window, _| window.viewport_size());
    let press = |cx: &mut gpui::VisualTestContext, x: f32, y: f32, d: NavigationDirection| {
        let at = point(size.width * x, size.height * y);
        let button = MouseButton::Navigate(d);
        cx.simulate_mouse_down(at, button, Modifiers::none());
        cx.simulate_mouse_up(at, button, Modifiers::none());
    };
    // The sidebar, the middle of the conversation, the composer at the bottom.
    press(cx, 0.1, 0.5, NavigationDirection::Back);
    expect_at(&view, cx, "w1", "C1");
    press(cx, 0.6, 0.5, NavigationDirection::Back);
    expect_at(&view, cx, "w1", "D1");
    press(cx, 0.6, 0.95, NavigationDirection::Forward);
    expect_at(&view, cx, "w1", "C1");
    press(cx, 0.6, 0.5, NavigationDirection::Forward);
    expect_at(&view, cx, "w2", "C2");
    // A forward press with nothing ahead stays put.
    press(cx, 0.6, 0.5, NavigationDirection::Forward);
    settle_visual(cx);
    assert_eq!(where_am_i(&view, cx), ("w2".into(), "C2".into()));
}

/// The titlebar's callbacks and labels are built once and reused by every
/// redraw; a language switch rewrites the labels and keeps the callbacks.
#[gpui::test]
async fn titlebar_actions_are_built_once(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    add_channels(&e);
    let (view, cx) = view(cx, &e);
    wait_channels_loaded(cx);
    open(&view, "w1", "D1", cx);
    let first = view.update(cx, |v, cx| v.titlebar_actions(cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let second = view.update(cx, |v, cx| v.titlebar_actions(cx));
    for (a, b) in [
        (&first.back, &second.back),
        (&first.forward, &second.forward),
        (&first.search, &second.search),
        (&first.pause, &second.pause),
        (&first.help, &second.help),
    ] {
        assert!(std::rc::Rc::ptr_eq(a, b));
    }
    assert_eq!(first.back_label.as_ref(), "Back");
    assert_eq!(first.search_label, second.search_label);
    let name = view.read_with(cx, |v, cx| {
        v.session().unwrap().read(cx).state().name.clone()
    });
    assert!(!name.is_empty());
    assert_eq!(first.search_label.as_ref(), format!("Search {name}"));
    // The flags are read on every call.
    assert!(!first.can_back);
    open(&view, "w1", "C1", cx);
    assert!(view.update(cx, |v, cx| v.titlebar_actions(cx)).can_back);

    cx.update(|_, cx| {
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("ca".parse().unwrap()));
    });
    let ca = view.update(cx, |v, cx| v.titlebar_actions(cx));
    assert_eq!(ca.back_label.as_ref(), "Enrere");
    assert_eq!(ca.search_label.as_ref(), format!("Cerca a {name}"));
    assert!(std::rc::Rc::ptr_eq(&first.back, &ca.back));
}

#[gpui::test]
async fn new_open_after_back_drops_forward(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    add_channels(&e);
    let (view, cx) = view(cx, &e);
    wait_channels_loaded(cx);
    open(&view, "w1", "D1", cx);
    open(&view, "w1", "C1", cx);
    view.update_in(cx, |v, window, cx| v.go_back(window, cx));
    expect_at(&view, cx, "w1", "D1");
    open(&view, "w2", "C2", cx);
    view.update_in(cx, |v, window, cx| v.go_forward(window, cx));
    expect_at(&view, cx, "w2", "C2"); // forward is empty
    view.update_in(cx, |v, window, cx| v.go_back(window, cx));
    expect_at(&view, cx, "w1", "D1");
}

#[gpui::test]
async fn pick_activates_owning_workspace(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    add_channels(&e);
    let (view, cx) = view(cx, &e);
    wait_channels_loaded(cx);
    assert_eq!(where_am_i(&view, cx).0, "w1");
    // Open the switcher, find a channel that only workspace 3 has, confirm.
    open_switcher_when_ready(&view, cx);
    let picker = view
        .read_with(cx, |v, _| v.quick_switcher().cloned())
        .expect("open");
    let all = picker.read_with(cx, |p, _| p.delegate().chosen().is_none());
    assert!(all);
    cx.simulate_input("chan3");
    // Enter picks the highlighted match, so wait until the list is filtered.
    settle_visual_until(cx, |cx| {
        picker.read_with(cx, |p, _| {
            use components::PickerDelegate as _;
            let m = p.delegate().matches();
            // The "Search messages" row belongs to the shown workspace.
            let mut m = m
                .iter()
                .filter(|i| !matches!(i.target, components::SwitchTarget::Go(_)))
                .peekable();
            m.peek().is_some() && m.all(|i| i.workspace.id.0 == "w3")
        })
    });
    cx.simulate_keystrokes("enter");
    expect_at(&view, cx, "w3", "C3");
    view.read_with(cx, |v, _| {
        assert!(v.quick_switcher().is_none(), "closed after confirm")
    });
    // The window's active workspace is the owner.
    let ws = cx.update(|_, cx| cx.global::<WorkspacesHandle>().0.clone());
    assert_eq!(
        ws.read_with(cx, |w, _| w.active().cloned()),
        Some(key("w3"))
    );
}

#[gpui::test]
async fn switcher_lists_every_workspace_and_escape_closes(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    add_channels(&e);
    let (view, cx) = view(cx, &e);
    wait_channels_loaded(cx);
    open_switcher_when_ready(&view, cx);
    let picker = view
        .read_with(cx, |v, _| v.quick_switcher().cloned())
        .unwrap();
    let listed = |cx: &mut gpui::VisualTestContext| -> std::collections::BTreeSet<String> {
        picker.read_with(cx, |p, _| {
            use components::PickerDelegate as _;
            p.delegate()
                .matches()
                .iter()
                .map(|i| i.workspace.id.0.clone())
                .collect()
        })
    };
    settle_visual_until(cx, |cx| listed(cx).len() == 3);
    let workspaces = listed(cx);
    assert_eq!(workspaces.len(), 3);
    cx.simulate_keystrokes("escape");
    settle_visual(cx);
    view.read_with(cx, |v, _| assert!(v.quick_switcher().is_none()));
}

#[test]
fn shipped_keymaps_bind_the_switcher_and_history() {
    use settings::{parse_keymap, resolve_bindings};
    for (name, text, m) in [
        (
            "macos",
            include_str!("../../../assets/keymaps/default-macos.json"),
            "cmd",
        ),
        (
            "linux",
            include_str!("../../../assets/keymaps/default-linux.json"),
            "ctrl",
        ),
        (
            "windows",
            include_str!("../../../assets/keymaps/default-windows.json"),
            "ctrl",
        ),
    ] {
        let blocks = parse_keymap(std::path::Path::new(name), text).unwrap();
        let (bindings, warnings) = resolve_bindings(&blocks, &[], &parla::actions::is_known);
        assert!(warnings.is_empty(), "{name}: {warnings:?}");
        let has = |k: String, a: &str| bindings.iter().any(|b| b.keystrokes == k && b.action == a);
        assert!(has(format!("{m}-k"), "workspace::QuickSwitch"), "{name}");
        assert!(has(format!("{m}-["), "workspace::GoBack"), "{name}");
        assert!(has(format!("{m}-]"), "workspace::GoForward"), "{name}");
        // No chord starts with the switcher key (it would delay it).
        assert!(
            !bindings
                .iter()
                .any(|b| b.keystrokes.starts_with(&format!("{m}-k "))),
            "{name}"
        );
    }
}

#[gpui::test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "macOS keymap: Linux and Windows bind ctrl-k"
)]
async fn cmd_k_works_before_any_conversation_is_open(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let (view, cx) = view(cx, &e);
    view.read_with(cx, |v, cx| assert!(v.shown_conversation(cx).is_none()));
    cx.simulate_keystrokes("cmd-k");
    settle_visual(cx);
    view.read_with(cx, |v, _| assert!(v.quick_switcher().is_some()));
    cx.simulate_keystrokes("cmd-k");
    settle_visual(cx);
    view.read_with(cx, |v, _| {
        assert!(v.quick_switcher().is_none(), "toggles closed")
    });
}

#[test]
fn can_back_and_forward_follow_the_cursor() {
    let mut h = NavHistory::new();
    assert!(!h.can_back() && !h.can_forward());
    h.visit(entry("w1", "A"));
    h.visit(entry("w1", "B"));
    assert!(h.can_back() && !h.can_forward());
    h.back(|_| true);
    assert!(!h.can_back() && h.can_forward());
}

#[test]
fn buttons_are_enabled_only_when_a_valid_entry_is_reachable() {
    let mut h = NavHistory::new();
    for c in ["A", "B", "GONE"] {
        h.visit(entry("w1", c));
    }
    let gone = |e: &NavEntry| &*e.conversation.0 != "GONE";
    assert!(h.can_back_to(gone));
    h.back(|_| true);
    h.back(|_| true);
    // At "A": nothing behind.
    assert!(!h.can_back_to(gone));
    assert!(h.can_forward_to(gone), "B is valid");
    h.forward(|_| true);
    h.forward(|_| true);
    assert!(h.can_back_to(gone));
    assert!(!h.can_forward_to(gone));
    let mut g = NavHistory::new();
    for c in ["GONE", "B"] {
        g.visit(entry("w1", c));
    }
    assert!(
        g.can_back() && !g.can_back_to(gone),
        "only a gone entry behind"
    );
}

/// A thread opened in the panel is listed under Recent when the switcher
/// opens, and confirming it opens it again in the panel.
#[gpui::test]
async fn a_thread_opened_lately_is_in_the_switcher_and_reopens(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    add_channels(&e);
    let (view, cx) = view(cx, &e);
    wait_channels_loaded(cx);
    open(&view, "w1", "D1", cx);
    let root = mid("D1", "1.000000");
    view.update_in(cx, |v, window, cx| {
        v.open_thread_panel(root.clone(), window, cx)
    });
    view.read_with(cx, |v, cx| assert!(v.thread_panel(cx).is_some()));
    // Elsewhere, without the thread.
    open(&view, "w2", "C2", cx);
    view.read_with(cx, |v, cx| assert!(v.thread_panel(cx).is_none()));
    open_switcher_when_ready(&view, cx);
    let picker = view
        .read_with(cx, |v, _| v.quick_switcher().cloned())
        .expect("open");
    let thread = picker.read_with(cx, |p, _| {
        use components::PickerDelegate as _;
        p.delegate()
            .matches()
            .iter()
            .find(|i| i.target == SwitchTarget::Thread(root.clone()))
            .cloned()
    });
    let thread = thread.expect("the thread is listed");
    assert_eq!(thread.workspace, key("w1"));
    assert_eq!(thread.group, components::SwitchGroup::Recent);
    assert_eq!(thread.kind, components::SwitchKind::Thread);
    assert!(thread.label.ends_with(": hi"), "{}", thread.label);
    cx.simulate_input("thread hi");
    settle_visual_until(cx, |cx| {
        picker.read_with(cx, |p, _| {
            use components::PickerDelegate as _;
            p.delegate().matches().first().map(|i| i.target.clone())
                == Some(SwitchTarget::Thread(root.clone()))
        })
    });
    cx.simulate_keystrokes("enter");
    expect_at(&view, cx, "w1", "D1");
    settle_visual_until(cx, |cx| {
        view.read_with(cx, |v, cx| {
            v.thread_panel(cx)
                .is_some_and(|p| p.read(cx).root() == &root)
        })
    });
    view.read_with(cx, |v, cx| {
        let p = v.thread_panel(cx).expect("the thread panel is open again");
        assert_eq!(p.read(cx).root(), &root);
    });
}

/// A file shown in a viewer is listed under Recent with its name and kind.
#[gpui::test]
async fn a_file_opened_lately_is_in_the_switcher(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    add_channels(&e);
    let (view, cx) = view(cx, &e);
    wait_channels_loaded(cx);
    open(&view, "w1", "D1", cx);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| {
        components::TimelineSource::open_media(s, viewer_file("F1"), cx)
    });
    settle_visual_until(cx, |cx| {
        view.read_with(cx, |v, _| {
            v.recent_targets().contains(&(
                key("w1"),
                SwitchTarget::File(domain::FileId(Arc::from("F1"))),
            ))
        })
    });
    open_switcher_when_ready(&view, cx);
    let picker = view
        .read_with(cx, |v, _| v.quick_switcher().cloned())
        .expect("open");
    let file = picker.read_with(cx, |p, _| {
        use components::PickerDelegate as _;
        p.delegate()
            .matches()
            .iter()
            .find(|i| matches!(i.target, SwitchTarget::File(_)))
            .cloned()
    });
    let file = file.expect("the file is listed");
    assert_eq!(file.label.as_ref(), "F1.pdf");
    assert_eq!(file.kind, components::SwitchKind::File);
    assert_eq!(file.group, components::SwitchGroup::Recent);
}

/// ">" first turns the switcher into the command palette, with what follows
/// it as the palette's search (board QuickSwitcher).
#[gpui::test]
async fn gt_opens_the_command_palette(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    add_channels(&e);
    let (view, cx) = view(cx, &e);
    wait_channels_loaded(cx);
    open_switcher_when_ready(&view, cx);
    cx.simulate_input(">");
    settle_visual_until(cx, |cx| {
        view.read_with(cx, |v, _| v.command_palette().is_some())
    });
    view.read_with(cx, |v, _| {
        assert!(v.quick_switcher().is_none(), "the switcher closed");
    });
    cx.simulate_input("theme");
    let palette = view
        .read_with(cx, |v, _| v.command_palette().cloned())
        .expect("palette open");
    assert_eq!(palette.read_with(cx, |p, _| p.query().to_string()), "theme");
}

/// Hosts the root view and records the history actions that reach it, so a
/// press can be shown to go through the keymap actions (`workspace::GoBack`
/// and `workspace::GoForward`) and not around them.
struct ActionProbe {
    root: gpui::Entity<RootView>,
    seen: std::rc::Rc<std::cell::RefCell<Vec<&'static str>>>,
}

impl gpui::Render for ActionProbe {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement, ParentElement, Styled};
        let (back, forward) = (self.seen.clone(), self.seen.clone());
        gpui::div()
            .size_full()
            .capture_action(move |_: &components::GoBack, _, _| back.borrow_mut().push("back"))
            .capture_action(move |_: &components::GoForward, _, _| {
                forward.borrow_mut().push("forward")
            })
            .child(self.root.clone())
    }
}

/// The side buttons run the same commands as the keymap and the menu: each
/// press dispatches `GoBack` or `GoForward` to the window.
#[gpui::test]
async fn mouse_back_and_forward_buttons_dispatch_the_actions(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, NavigationDirection, point};
    let e = env(cx, "{}");
    add_channels(&e);
    let dirs = AppDirs {
        data: e.data.clone(),
        cache: e.cache.clone(),
    };
    cx.update(|cx| {
        cx.set_global(dirs);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    let r = e.registry.clone();
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen_in = seen.clone();
    let (probe, cx) = cx.add_window_view(move |window, cx| {
        let root = gpui::AppContext::new(cx, |cx| RootView::new(&r, st, window, cx));
        ActionProbe {
            root,
            seen: seen_in,
        }
    });
    let view = probe.read_with(cx, |p, _| p.root.clone());
    let ws = cx.update(|_, cx| cx.global::<WorkspacesHandle>().0.clone());
    settle_visual_until(cx, |cx| ws.read_with(cx, |w, cx| w.ready_to_lock(cx)));
    wait_channels_loaded(cx);
    open(&view, "w1", "D1", cx);
    open(&view, "w1", "C1", cx);
    let size = cx.update(|window, _| window.viewport_size());
    let at = point(size.width * 0.6, size.height * 0.5);
    for (d, name, want) in [
        (NavigationDirection::Back, "back", "D1"),
        (NavigationDirection::Forward, "forward", "C1"),
    ] {
        let button = MouseButton::Navigate(d);
        cx.simulate_mouse_down(at, button, Modifiers::none());
        cx.simulate_mouse_up(at, button, Modifiers::none());
        settle_visual(cx);
        assert_eq!(seen.borrow().last().copied(), Some(name));
        assert_eq!(where_am_i(&view, cx), ("w1".into(), want.into()));
    }
    assert_eq!(*seen.borrow(), vec!["back", "forward"]);
}
