//! One main window per workspace: each main window shows its own workspace,
//! switches independently, keeps its workspace awake while presented, and
//! clicks from outside (notifications, the tray) go to the window that shows
//! the workspace.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use crate::support::*;
use domain::notify::Notification;
use domain::test_support::{Call, FakeProvider, cid, conv, member, msg, uid};
use domain::{
    Capabilities, ConversationId, ConversationKind, ConversationMeta, MessageId, MessageTs,
    ProviderEvent, UserGroup,
};
use gpui::{
    AnyWindowHandle, App, AppContext as _, Entity, TestAppContext, VisualTestContext, WindowHandle,
    WindowVisibility,
};
use parla::notifications::{Notifications, Notifier};
use parla::root_view::RootView;
use parla::session::WorkspaceSession;
use parla::window_state::PopOutTarget;
use parla::workspaces::{Workspaces, WorkspacesHandle};
use settings::{ConfigPaths, WorkspaceKey};

const TEN_MIN: &str = r#"{ "performance": { "lean_after_minutes": 10 } }"#;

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

fn init(cx: &mut TestAppContext, dir: &tempfile::TempDir, w: &Entity<Workspaces>) {
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let paths = ConfigPaths::at(&config);
    let w = w.clone();
    let data = dir.path().join("data");
    let cache = dir.path().join("cache");
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        cx.set_global(parla::removal::AppDirs { data, cache });
        cx.set_global(WorkspacesHandle(w));
    });
}

/// A main window on `ws` (the manager picks one when `None`).
fn main_window(
    cx: &mut TestAppContext,
    e: &Env,
    ws: Option<WorkspaceKey>,
) -> WindowHandle<RootView> {
    let registry = e.registry.clone();
    let h = cx.add_window(move |window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces_on(&registry, w, ws, window, cx)
    });
    settle(cx);
    h
}

/// The workspace whose session `h` shows.
fn shown(cx: &mut TestAppContext, w: &Entity<Workspaces>, h: WindowHandle<RootView>) -> String {
    let session = h
        .update(cx, |v, _, _| v.session().cloned())
        .unwrap()
        .expect("a session is shown");
    let keys: Vec<WorkspaceKey> = w.read_with(cx, |w, _| {
        w.accounts().iter().map(|a| a.key.clone()).collect()
    });
    let found = keys
        .into_iter()
        .find(|k| w.read_with(cx, |w, _| w.session(k)) == Some(session.clone()))
        .expect("the session belongs to a workspace");
    found.id.0
}

fn wait_lean(cx: &mut TestAppContext, w: &Entity<Workspaces>, id: &str, lean: bool) {
    let (w, k) = (w.clone(), key(id));
    settle_until(cx, move |cx| {
        w.read_with(cx, |w, cx| {
            w.session(&k).is_some_and(|s| s.read(cx).is_lean() == lean)
        })
    });
}

#[gpui::test]
async fn two_windows_stay_on_their_workspaces_when_either_switches(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    let w = workspaces(cx, &e);
    init(cx, &dir, &w);
    let one = main_window(cx, &e, None);
    let two = main_window(cx, &e, Some(key("w2")));
    assert_eq!(shown(cx, &w, one), "w1");
    assert_eq!(shown(cx, &w, two), "w2");
    w.read_with(cx, |w, _| assert_eq!(w.main_windows(), 2));

    // The first window switches: the second keeps its workspace.
    w.update(cx, |w, cx| {
        w.activate_in(Some(one.window_id()), &key("w3"), cx)
    });
    settle(cx);
    assert_eq!(shown(cx, &w, one), "w3");
    assert_eq!(shown(cx, &w, two), "w2");

    // And the other way round.
    w.update(cx, |w, cx| {
        w.activate_in(Some(two.window_id()), &key("w1"), cx)
    });
    settle(cx);
    assert_eq!(shown(cx, &w, one), "w3");
    assert_eq!(shown(cx, &w, two), "w1");
}

#[gpui::test]
async fn picking_a_workspace_open_in_another_window_focuses_that_window(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    let w = workspaces(cx, &e);
    init(cx, &dir, &w);
    let one = main_window(cx, &e, None);
    let two = main_window(cx, &e, Some(key("w2")));
    // The rail of window one picks w2, which window two shows.
    w.update(cx, |w, cx| {
        w.activate_in(Some(one.window_id()), &key("w2"), cx)
    });
    settle(cx);
    assert_eq!(shown(cx, &w, one), "w1", "window one keeps its workspace");
    assert_eq!(shown(cx, &w, two), "w2");
    let front = w.read_with(cx, |w, _| w.front_window().map(|h| h.window_id()));
    assert_eq!(front, Some(two.window_id()));
    assert_eq!(w.read_with(cx, |w, _| w.active().cloned()), Some(key("w2")));
}

#[gpui::test]
async fn a_click_from_outside_goes_to_the_window_showing_the_workspace(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    let w = workspaces(cx, &e);
    init(cx, &dir, &w);
    let one = main_window(cx, &e, None);
    let two = main_window(cx, &e, Some(key("w2")));
    // Window one is in front.
    w.update(cx, |w, cx| w.window_focused(one.window_id(), cx));
    // A notification of w2 is clicked: what its click handler does.
    w.update(cx, |w, cx| w.activate(&key("w2"), cx));
    settle(cx);
    assert_eq!(shown(cx, &w, one), "w1");
    assert_eq!(shown(cx, &w, two), "w2");
    let front = w.read_with(cx, |w, _| w.front_window().map(|h| h.window_id()));
    assert_eq!(
        front,
        Some(two.window_id()),
        "the window of w2 comes forward"
    );

    // A workspace no window shows opens in the window in front.
    w.update(cx, |w, cx| w.activate(&key("w3"), cx));
    settle(cx);
    assert_eq!(shown(cx, &w, two), "w3");
    assert_eq!(shown(cx, &w, one), "w1");
}

#[gpui::test]
async fn every_presented_window_keeps_its_workspace_awake(cx: &mut TestAppContext) {
    let e = env(cx, TEN_MIN);
    let dir = tempfile::tempdir().unwrap();
    let w = workspaces(cx, &e);
    init(cx, &dir, &w);
    let _one = main_window(cx, &e, None);
    let two = main_window(cx, &e, Some(key("w2")));
    cx.executor().advance_clock(Duration::from_secs(10 * 60));
    settle(cx);
    wait_lean(cx, &w, "w3", true);
    w.read_with(cx, |w, cx| {
        assert!(!w.session(&key("w1")).unwrap().read(cx).is_lean());
        assert!(!w.session(&key("w2")).unwrap().read(cx).is_lean());
        assert_eq!(w.lean_timers(), 0, "no timer for the shown workspaces");
    });
    // Window two is hidden: only its workspace starts the timer.
    w.update(cx, |w, cx| {
        w.set_window_visible_in(two.window_id(), false, cx)
    });
    w.read_with(cx, |w, _| assert_eq!(w.lean_timers(), 1));
    cx.executor().advance_clock(Duration::from_secs(10 * 60));
    settle(cx);
    wait_lean(cx, &w, "w2", true);
    w.read_with(cx, |w, cx| {
        assert!(!w.session(&key("w1")).unwrap().read(cx).is_lean());
    });
    // Shown again: it wakes.
    w.update(cx, |w, cx| {
        w.set_window_visible_in(two.window_id(), true, cx)
    });
    wait_lean(cx, &w, "w2", false);
}

#[gpui::test]
async fn a_closed_window_stops_keeping_its_workspace_awake(cx: &mut TestAppContext) {
    let e = env(cx, TEN_MIN);
    let dir = tempfile::tempdir().unwrap();
    let w = workspaces(cx, &e);
    init(cx, &dir, &w);
    let _one = main_window(cx, &e, None);
    let two = main_window(cx, &e, Some(key("w2")));
    two.update(cx, |_, window, _| window.remove_window())
        .unwrap();
    settle(cx);
    w.read_with(cx, |w, _| assert_eq!(w.main_windows(), 1));
    cx.executor().advance_clock(Duration::from_secs(10 * 60));
    settle(cx);
    wait_lean(cx, &w, "w2", true);
}

#[gpui::test]
async fn closing_a_split_window_releases_its_panes(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let p = e.providers[1].clone();
    p.add_conversation(conv("C1", "general"));
    p.add_conversation(conv("C2", "random"));
    let dir = tempfile::tempdir().unwrap();
    let w = workspaces(cx, &e);
    init(cx, &dir, &w);
    let shown = Shown::default();
    cx.update(|cx| Notifications::new(Rc::new(shown.clone())).install(cx));
    let one = main_window(cx, &e, None);
    let two = main_window(cx, &e, Some(key("w2")));
    let session = two
        .update(cx, |v, _, _| v.session().cloned())
        .unwrap()
        .expect("a session is shown");
    session.update(cx, |s, cx| s.open(cid("D1"), cx));
    settle(cx);
    {
        let vcx = &mut VisualTestContext::from_window(two.into(), cx);
        // The pane keys go to the active window.
        vcx.update(|window, _| window.activate_window());
        vcx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-d"
        } else {
            "ctrl-alt-d"
        });
        vcx.run_until_parked();
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
    }
    assert!(session.read_with(cx, |s, _| s.state().is_in_pane(&cid("D1"))));
    drop(session);

    two.update(cx, |_, window, _| window.remove_window())
        .unwrap();
    settle(cx);
    // Another window comes forward, as on a desktop. The test platform holds
    // the removed window, and so its root, while it is still the active one.
    one.update(cx, |_, window, _| window.activate_window())
        .unwrap();
    settle(cx);
    w.read_with(cx, |w, _| assert_eq!(w.main_windows(), 1));
    let session = w
        .read_with(cx, |w, _| w.session(&key("w2")))
        .expect("the session survives its window");
    assert_eq!(
        session.read_with(cx, |s, _| s.state().in_panes().count()),
        0
    );

    w.update(cx, |w, cx| {
        w.activate_in(Some(one.window_id()), &key("w2"), cx)
    });
    settle(cx);
    p.push_event(ProviderEvent::MessagePosted(msg("D1", "2.000000", "hello")));
    settle(cx);
    assert_eq!(shown.count(), 0, "the conversation on screen stays read");

    let mut meta = ConversationMeta::new(cid("D1"));
    meta.is_archived = Some(true);
    p.push_event(ProviderEvent::ConversationMetaChanged(meta));
    settle(cx);
    assert_eq!(
        session.read_with(cx, |s, _| s.selected().cloned()),
        Some(cid("C2")),
        "archiving the conversation on screen opens the next one"
    );
}

#[gpui::test]
async fn new_window_opens_on_a_workspace_no_window_shows(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    let w = workspaces(cx, &e);
    init(cx, &dir, &w);
    let one = main_window(cx, &e, None);
    cx.update(|cx| parla::main_window::open_new(None, cx));
    settle(cx);
    w.read_with(cx, |w, _| assert_eq!(w.main_windows(), 2));
    let two = w
        .read_with(cx, |w, _| w.front_window())
        .and_then(|h| h.downcast::<RootView>())
        .expect("the new main window is in front");
    assert_ne!(two.window_id(), one.window_id());
    assert_eq!(shown(cx, &w, two), "w2");
    // A chosen workspace (the "Open Workspace in New Window" submenu).
    cx.update(|cx| parla::main_window::open_new(Some(key("w3")), cx));
    settle(cx);
    let three = w
        .read_with(cx, |w, _| w.front_window())
        .and_then(|h| h.downcast::<RootView>())
        .unwrap();
    assert_eq!(shown(cx, &w, three), "w3");
    assert_eq!(shown(cx, &w, one), "w1");
}

#[gpui::test]
async fn the_rail_dims_workspaces_open_elsewhere_and_pins_its_own(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    let w = workspaces(cx, &e);
    init(cx, &dir, &w);
    let one = main_window(cx, &e, None);
    {
        let vcx = &mut VisualTestContext::from_window(one.into(), cx);
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(
            vcx.debug_bounds("rail-pinned").is_none(),
            "one window: no pin"
        );
        assert!(vcx.debug_bounds("rail-elsewhere").is_none());
    }
    let _two = main_window(cx, &e, Some(key("w2")));
    let vcx = &mut VisualTestContext::from_window(one.into(), cx);
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("rail-pinned").is_some(),
        "own workspace pinned"
    );
    let dim = vcx.debug_bounds("rail-elsewhere").expect("w2 is dimmed");
    let w2 = vcx
        .debug_bounds("rail-workspace-w2")
        .expect("w2 on the rail");
    assert!(w2.intersects(&dim), "the dimmed entry is w2's");
}

/// The app's (and the perf driver's) first window: opened over a manager
/// that has not started yet, with no saved workspace. It shows the first
/// workspace once it starts and keeps it looked at (no lean timer).
#[gpui::test]
async fn the_first_window_opened_before_the_start_keeps_its_workspace_awake(
    cx: &mut TestAppContext,
) {
    let e = env(cx, TEN_MIN);
    let dir = tempfile::tempdir().unwrap();
    let (registry, data, cache) = (e.registry.clone(), e.data.clone(), e.cache.clone());
    let w = cx.new(|cx| {
        let store: std::sync::Arc<dyn store::Store> =
            std::sync::Arc::new(store::MemoryStore::default());
        Workspaces::new(&registry, store, cx).with_dirs(data, cache)
    });
    init(cx, &dir, &w);
    let one = main_window(cx, &e, None);
    let (ws, done) = (w.clone(), w.clone());
    settle_until(cx, move |cx| {
        done.read_with(cx, |w, cx| {
            w.sessions().count() == 3
                && w.sessions().all(|s| s.read(cx).sync_progress().store_ready)
        })
    });
    assert_eq!(
        ws.read_with(cx, |w, _| w.shown_in(one.window_id()).cloned()),
        Some(key("w1"))
    );
    assert_eq!(shown(cx, &w, one), "w1");
    // Only the two workspaces no window shows wait to go lean.
    w.read_with(cx, |w, _| assert_eq!(w.lean_timers(), 2));
    cx.executor().advance_clock(Duration::from_secs(10 * 60));
    settle(cx);
    wait_lean(cx, &w, "w2", true);
    w.read_with(cx, |w, cx| {
        assert!(!w.session(&key("w1")).unwrap().read(cx).is_lean());
    });
}

/// macOS lists open windows in the Window menu by their titles, so each main
/// window is titled after the workspace it shows.
#[gpui::test]
async fn a_main_window_is_titled_after_the_workspace_it_shows(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    // The server's name, which the sidebar header shows too.
    let (n1, n2, n3) = ("Acme", "Beta", "Gamma");
    for (p, name) in e.providers.iter().zip([n1, n2, n3]) {
        p.set_workspace_name(name);
    }
    let dir = tempfile::tempdir().unwrap();
    let w = workspaces(cx, &e);
    init(cx, &dir, &w);
    let one = main_window(cx, &e, None);
    let two = main_window(cx, &e, Some(key("w2")));
    let title = |cx: &mut TestAppContext, h: WindowHandle<RootView>| {
        VisualTestContext::from_window(h.into(), cx)
            .window_title()
            .unwrap_or_default()
    };
    assert_eq!(title(cx, one), n1);
    assert_eq!(title(cx, two), n2);
    w.update(cx, |w, cx| {
        w.activate_in(Some(one.window_id()), &key("w3"), cx)
    });
    settle(cx);
    assert_eq!(title(cx, one), n3);
    assert_eq!(title(cx, two), n2);
}

/// A rename from the server reaches the title, which names the workspace as
/// the sidebar header does.
#[gpui::test]
async fn a_renamed_workspace_retitles_its_window(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    let w = workspaces(cx, &e);
    init(cx, &dir, &w);
    let one = main_window(cx, &e, None);
    e.providers[0].push(domain::ProviderEvent::WorkspaceRenamed {
        name: "Acme Renamed".into(),
    });
    settle_until(cx, |cx| {
        w.read_with(cx, |w, cx| {
            w.session(&key("w1"))
                .is_some_and(|s| &*s.read(cx).state().name == "Acme Renamed")
        })
    });
    settle(cx);
    let title = VisualTestContext::from_window(one.into(), cx).window_title();
    assert_eq!(title.as_deref(), Some("Acme Renamed"));
}

/// The root of the thread on the direct message, which has one reply.
const ROOT: &str = "1.000000";

fn root() -> MessageId {
    msg("D1", ROOT, "").id
}

fn reply(ts: &str) -> domain::Message {
    let mut m = msg("D1", ts, "a reply");
    m.thread_root = Some(MessageTs(ROOT.into()));
    m.author = Some(uid("u2"));
    m
}

/// A first window and a second one on `w2`, whose direct message holds a
/// thread and whose workspace holds the user group `S1`.
struct Threaded {
    w: Entity<Workspaces>,
    p: Arc<FakeProvider>,
    one: WindowHandle<RootView>,
    two: WindowHandle<RootView>,
    session: Entity<WorkspaceSession>,
    _dir: tempfile::TempDir,
}

fn threaded(cx: &mut TestAppContext) -> Threaded {
    let providers = ["w1", "w2"]
        .iter()
        .map(|id| {
            let p = Arc::new(
                FakeProvider::new(id, uid("u1")).with_capabilities(Capabilities {
                    threads: true,
                    user_groups: true,
                    ..Default::default()
                }),
            );
            let mut dm = conv("D1", "dm");
            dm.kind = ConversationKind::Direct;
            p.add_conversation(dm);
            p.add_member(member("u1", "Me"));
            p.add_member(member("u2", "Other"));
            p.add_message(msg("D1", ROOT, "hi"));
            p.add_message(reply("1.500000"));
            p.add_user_group(UserGroup {
                id: "S1".into(),
                handle: "design".into(),
                name: "design".into(),
                member_count: 1,
                is_member: false,
                description: "".into(),
            });
            p.add_user_group_members("S1", vec![uid("u1")]);
            p
        })
        .collect();
    let e = env_with(cx, "{}", providers);
    let p = e.providers[1].clone();
    let dir = tempfile::tempdir().unwrap();
    let w = workspaces(cx, &e);
    init(cx, &dir, &w);
    // The host's own "Reduce motion" switch must not decide these tests.
    cx.update(|cx| {
        components::set_motion(cx, components::Motion::Live);
        cx.set_reduce_motion(false);
    });
    let one = main_window(cx, &e, None);
    let two = main_window(cx, &e, Some(key("w2")));
    let session = two
        .update(cx, |v, _, _| v.session().cloned())
        .unwrap()
        .expect("a session is shown");
    session.update(cx, |s, cx| s.open(cid("D1"), cx));
    settle(cx);
    Threaded {
        w,
        p,
        one,
        two,
        session,
        _dir: dir,
    }
}

impl Threaded {
    fn open_thread(&self, cx: &mut TestAppContext) {
        self.two
            .update(cx, |v, w, cx| v.open_thread_panel(root(), w, cx))
            .unwrap();
        settle(cx);
        assert!(self.thread_held(cx));
    }

    fn open_group(&self, cx: &mut TestAppContext) {
        self.session
            .update(cx, |s, cx| s.show_user_group("S1".into(), cx));
        settle(cx);
        assert!(self.group_held(cx));
    }

    fn thread_held(&self, cx: &mut TestAppContext) -> bool {
        self.session
            .read_with(cx, |s, _| s.state().threads.contains_key(&root()))
    }

    fn group_held(&self, cx: &mut TestAppContext) -> bool {
        self.session
            .read_with(cx, |s, _| s.state().user_group_members.is_some())
    }

    fn close(&self, window: AnyWindowHandle, cx: &mut TestAppContext) {
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        settle(cx);
        // Another window comes forward, as on a desktop: the test platform
        // holds a removed window while it is still the active one.
        self.one
            .update(cx, |_, window, _| window.activate_window())
            .unwrap();
        settle(cx);
    }

    /// The window on `w2`, drawn, with half of a closing panel's slide done.
    fn close_panel_mid_slide(&self, cx: &mut TestAppContext) -> VisualTestContext {
        let mut vcx = VisualTestContext::from_window(self.two.into(), cx);
        vcx.update(|window, _| window.activate_window());
        draw(&mut vcx);
        vcx.executor()
            .advance_clock(themes::metrics::DURATION_BASE * 2);
        draw(&mut vcx);
        let full = vcx.debug_bounds("side-panel").expect("open").size.width;
        // The group panel closes by its own button, a thread by the action.
        let group = self
            .two
            .update(&mut vcx, |v, _, cx| v.group_panel(cx).cloned())
            .unwrap();
        match group {
            Some(panel) => panel.update(&mut vcx, |p, cx| p.close(cx)),
            None => vcx.dispatch_action(components::ClosePanel),
        }
        draw(&mut vcx);
        vcx.executor()
            .advance_clock(themes::metrics::DURATION_FAST / 2);
        vcx.update(|window, cx| {
            window.simulate_next_frame(cx);
        });
        draw(&mut vcx);
        let leaving = vcx.debug_bounds("side-panel").expect("sliding").size.width;
        assert!(leaving < full, "{leaving:?} of {full:?}");
        vcx
    }
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    vcx.run_until_parked();
}

#[gpui::test]
async fn a_reply_missed_after_its_window_closed_is_not_marked_read(cx: &mut TestAppContext) {
    let t = threaded(cx);
    t.open_thread(cx);
    t.close(t.two.into(), cx);

    // It arrived while offline: the reconnect fetches it.
    t.p.add_message(reply("2.000000"));
    t.p.push_event(ProviderEvent::Connected { reconnect: true });
    settle(cx);
    let marked = t.p.calls().into_iter().any(
        |c| matches!(c, Call::MarkThreadRead { ts, .. } if ts == MessageTs("2.000000".into())),
    );
    assert!(!marked, "nobody saw the reply");
}

#[gpui::test]
async fn closing_a_window_releases_its_thread(cx: &mut TestAppContext) {
    let t = threaded(cx);
    t.open_thread(cx);
    t.close(t.two.into(), cx);
    assert!(!t.thread_held(cx));
    assert_eq!(t.w.read_with(cx, |w, _| w.main_windows()), 1);
}

#[gpui::test]
async fn closing_a_window_releases_its_group_panel(cx: &mut TestAppContext) {
    let t = threaded(cx);
    t.open_group(cx);
    t.close(t.two.into(), cx);
    assert!(!t.group_held(cx));
}

#[gpui::test]
async fn closing_a_split_window_releases_the_thread_of_each_pane(cx: &mut TestAppContext) {
    let t = threaded(cx);
    t.open_thread(cx);
    {
        let vcx = &mut VisualTestContext::from_window(t.two.into(), cx);
        vcx.update(|window, _| window.activate_window());
        vcx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-d"
        } else {
            "ctrl-alt-d"
        });
        vcx.run_until_parked();
    }
    assert!(t.thread_held(cx), "the first pane still shows it");
    t.close(t.two.into(), cx);
    assert!(!t.thread_held(cx));
}

#[gpui::test]
async fn a_thread_in_a_window_and_a_popout_stays_until_both_close(cx: &mut TestAppContext) {
    let t = threaded(cx);
    t.open_thread(cx);
    let before = cx.windows();
    let target = PopOutTarget::thread(key("w2"), cid("D1"), MessageTs(ROOT.into()));
    cx.update(|cx| parla::popout::open(target, cx));
    settle(cx);
    let popout = cx
        .windows()
        .into_iter()
        .find(|h| !before.contains(h))
        .expect("the pop-out opened");

    t.close(t.two.into(), cx);
    assert!(t.thread_held(cx), "the pop-out still shows it");
    t.close(popout, cx);
    assert!(!t.thread_held(cx));
}

#[gpui::test]
async fn closing_a_window_mid_slide_releases_the_thread(cx: &mut TestAppContext) {
    let t = threaded(cx);
    t.open_thread(cx);
    drop(t.close_panel_mid_slide(cx));
    assert!(t.thread_held(cx), "still sliding");
    t.close(t.two.into(), cx);
    assert!(!t.thread_held(cx));
}

#[gpui::test]
async fn closing_a_window_mid_slide_releases_the_group_panel(cx: &mut TestAppContext) {
    let t = threaded(cx);
    t.open_group(cx);
    drop(t.close_panel_mid_slide(cx));
    assert!(t.group_held(cx), "still sliding");
    t.close(t.two.into(), cx);
    assert!(!t.group_held(cx));
}

#[gpui::test]
async fn hiding_a_window_keeps_its_panel_but_lets_go_of_a_closing_one(cx: &mut TestAppContext) {
    let t = threaded(cx);
    t.open_thread(cx);
    let vcx = VisualTestContext::from_window(t.two.into(), cx);
    // Shown again, the window has the same panel: it keeps its thread.
    vcx.simulate_visibility_change(WindowVisibility::Hidden);
    vcx.run_until_parked();
    assert!(t.thread_held(cx));
    vcx.simulate_visibility_change(WindowVisibility::Visible);
    vcx.run_until_parked();

    // A hidden window draws no frames, so its slide would never end.
    let vcx = t.close_panel_mid_slide(cx);
    assert!(t.thread_held(cx), "still sliding");
    vcx.simulate_visibility_change(WindowVisibility::Hidden);
    vcx.run_until_parked();
    assert!(!t.thread_held(cx));
}
