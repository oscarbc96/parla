use std::sync::Arc;

use crate::support::*;
use domain::ChatProvider as _;
use domain::test_support::{FakeProvider, Op, cid, conv, member, uid};
use gpui::{AppContext as _, Bounds, Focusable as _, TestAppContext, point, px, size};
use parla::root_view::{Phase, RootView};
use parla::window_state::{self, PopOutTarget, SavedWindow};
use parla::workspaces::{Workspaces, WorkspacesHandle};
use settings::ConfigPaths;
use store::{MemoryStore, Store};

#[test]
fn window_state_round_trips_and_tolerates_garbage() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("windows.json");
    let ws = settings::WorkspaceKey::new("fake", "w1");
    let saved = vec![
        SavedWindow {
            target: PopOutTarget::conversation(ws.clone(), cid("D1")),
            bounds: Some(Bounds {
                origin: point(px(10.0), px(20.0)),
                size: size(px(800.0), px(600.0)),
            }),
        },
        SavedWindow {
            target: PopOutTarget::thread(ws, cid("D1"), domain::MessageTs("1.000000".into())),
            bounds: None,
        },
    ];
    window_state::save(&path, &saved).unwrap();
    let loaded = window_state::load(&path);
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0].target, saved[0].target);
    assert!(loaded[0].bounds.is_some());
    assert_eq!(loaded[1].target, saved[1].target);

    std::fs::write(&path, b"not json {{{").unwrap();
    assert!(window_state::load(&path).is_empty(), "corrupt -> empty");

    std::fs::remove_file(&path).unwrap();
    assert!(window_state::load(&path).is_empty(), "missing -> empty");
}

fn init(cx: &mut TestAppContext, dir: &tempfile::TempDir) {
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let paths = ConfigPaths::at(&config);
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
}

#[gpui::test]
async fn popout_shares_state_with_main(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);
    view.read_with(cxv, |v, _| assert_eq!(*v.phase(), Phase::Ready));

    let session = view.read_with(cxv, |v, _| v.session().unwrap().clone());
    e.providers[0].push_event(domain::ProviderEvent::Connected { reconnect: false });
    session.update(cxv, |s, cx| s.open(cid("D1"), cx));
    settle(cxv);

    let ws = e.providers[0].workspace().clone();
    let target = PopOutTarget::conversation(ws, cid("D1"));
    cxv.update(|_window, cx| parla::popout::open(target, cx));
    let handle = last_popout(cxv);
    settle(cxv);

    // Same session entity as main window.
    let pop_session =
        cxv.update(|_window, cx| handle.update(cx, |v, _, _| v.session().clone()).unwrap());
    assert_eq!(
        view.read_with(cxv, |v, _| v.session().cloned()),
        Some(pop_session)
    );

    // Send in the pop-out -> visible in main, one provider call.
    let before = e.providers[0].calls().len();
    cxv.update(|_window, cx| {
        handle
            .update(cx, |v, _window, cx| {
                if let Some(composer) = v.composer() {
                    composer.update(cx, |c, cx| c.set_text("hello".into(), cx));
                }
                v.send(cx);
            })
            .unwrap();
    });
    settle(cxv);

    session.read_with(cxv, |s, _| {
        let msgs = s.state().windows[&cid("D1")].messages();
        assert!(
            msgs.iter().any(|m| m.text.as_ref() == "hello"),
            "message visible in main session"
        );
    });
    let sends = e.providers[0].calls()[before..]
        .iter()
        .filter(|c| matches!(c, domain::test_support::Call::Send { .. }))
        .count();
    assert_eq!(sends, 1, "one provider call");
}

#[gpui::test]
async fn second_popout_of_same_target_focuses_existing(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (_view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);

    let ws = e.providers[0].workspace().clone();
    let target = PopOutTarget::conversation(ws, cid("D1"));
    cxv.update(|_window, cx| parla::popout::open(target.clone(), cx));
    let a = last_popout(cxv);
    settle(cxv);
    cxv.update(|_window, cx| parla::popout::open(target, cx));
    let b = last_popout(cxv);
    assert_eq!(a, b, "same window handle");
}

#[gpui::test]
async fn same_turn_duplicate_opens_make_one_popout_and_close_all_cancels_a_pending_one(
    cx: &mut TestAppContext,
) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (_view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);
    let ws = e.providers[0].workspace().clone();
    let target = PopOutTarget::conversation(ws, cid("D1"));
    cxv.update(|_window, cx| {
        parla::popout::open(target.clone(), cx);
        parla::popout::open(target.clone(), cx);
    });
    settle(cxv);
    assert_eq!(
        cxv.update(|_, cx| cx.windows().len()),
        2,
        "root + one popout"
    );
    cxv.update(|_, cx| parla::popout::close_all(cx, false));
    settle(cxv);
    assert_eq!(cxv.update(|_, cx| cx.windows().len()), 1);
    cxv.update(|_window, cx| {
        parla::popout::open(target.clone(), cx);
        parla::popout::close_all(cx, false);
    });
    settle(cxv);
    assert_eq!(
        cxv.update(|_, cx| cx.windows().len()),
        1,
        "closed while opening leaves no popout"
    );
}

#[gpui::test]
async fn closing_popout_releases_window(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: data.clone(),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (_view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);

    let ws = e.providers[0].workspace().clone();
    let target = PopOutTarget::conversation(ws.clone(), cid("D1"));
    let path = window_state::path_in(&data);
    cxv.update(|_window, cx| parla::popout::open(target.clone(), cx));
    let handle = last_popout(cxv);
    settle(cxv);
    assert_eq!(window_state::load(&path).len(), 1, "saved while open");
    w.read_with(cxv, |w, _| assert_eq!(w.popout_count(&ws), 1));

    cxv.update(|_window, cx| {
        handle
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    });
    settle(cxv);

    assert_eq!(
        window_state::load(&path).len(),
        0,
        "windows.json cleared on close"
    );
    w.read_with(cxv, |w, _| assert_eq!(w.popout_count(&ws), 0));

    cxv.update(|_window, cx| parla::popout::open(target, cx));
    let again = last_popout(cxv);
    assert_ne!(handle, again, "closed window is released");
}

#[gpui::test]
async fn popout_keeps_workspace_out_of_lean(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (_view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);

    let k1 = e.providers[0].workspace().clone();
    let k2 = e.providers[1].workspace().clone();
    w.update(cxv, |w, cx| w.activate(&k2, cx));
    settle(cxv);

    let s1 = w.read_with(cxv, |w, _| w.session(&k1).unwrap());
    s1.update(cxv, |s, cx| s.set_lean(false, cx));
    let target = PopOutTarget::conversation(k1.clone(), cid("D1"));
    cxv.update(|_window, cx| parla::popout::open(target.clone(), cx));
    let handle = last_popout(cxv);
    settle(cxv);

    w.read_with(cxv, |w, _| assert_eq!(w.popout_count(&k1), 1));
    s1.read_with(cxv, |s, _| {
        assert!(!s.is_lean(), "pop-out keeps workspace out of lean")
    });

    // Real close must release the pop-out count.
    cxv.update(|_window, cx| {
        handle
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    });
    settle(cxv);
    w.read_with(cxv, |w, _| assert_eq!(w.popout_count(&k1), 0));
}

#[gpui::test]
async fn quit_preserves_popouts_for_restore(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: data.clone(),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (_view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);

    let ws = e.providers[0].workspace().clone();
    let target = PopOutTarget::conversation(ws, cid("D1"));
    cxv.update(|_window, cx| parla::popout::open(target, cx));
    let handle = last_popout(cxv);
    settle(cxv);

    let path = window_state::path_in(&data);
    assert_eq!(window_state::load(&path).len(), 1, "saved while open");

    cxv.update(|_window, cx| parla::popout::prepare_for_quit(cx));
    cxv.update(|_window, cx| {
        handle
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    });
    settle(cxv);

    assert_eq!(
        window_state::load(&path).len(),
        1,
        "quit keeps windows.json for restore"
    );
}

#[gpui::test]
async fn add_session_restores_pending_popouts_without_panic(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let path = window_state::path_in(&data);
    let k1 = e.providers[0].workspace().clone();
    let target = PopOutTarget::conversation(k1.clone(), cid("D1"));
    window_state::save(
        &path,
        &[SavedWindow {
            target: target.clone(),
            bounds: None,
        }],
    )
    .unwrap();
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: data.clone(),
            cache: dir.path().join("cache"),
        });
        let _ = parla::popout::restore(&path, cx);
    });
    let (registry, data_d, cache_d) = (e.registry.clone(), e.data.clone(), e.cache.clone());
    let w = cx.new(|cx| {
        let store: Arc<dyn Store> = Arc::new(MemoryStore::default());
        let mut w = Workspaces::new(&registry, store, cx).with_dirs(data_d, cache_d);
        w.start_all(cx);
        w
    });
    cx.update(|cx| cx.set_global(WorkspacesHandle(w.clone())));
    settle_until(cx, |cx| {
        cx.update(|cx| parla::popout::find(&target, cx).is_some())
    });
}

#[gpui::test]
async fn conversation_popout_loads_history_without_main_open(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);
    view.read_with(cxv, |v, _| assert_eq!(*v.phase(), Phase::Ready));

    let session = view.read_with(cxv, |v, _| v.session().unwrap().clone());
    let selected_before = session.read_with(cxv, |s, _| s.selected().cloned());
    // Deliberately do not open in main window.
    let ws = e.providers[0].workspace().clone();
    cxv.update(|_window, cx| parla::popout::open(PopOutTarget::conversation(ws, cid("D1")), cx));
    let _handle = last_popout(cxv);
    settle(cxv);

    session.read_with(cxv, |s, _| {
        assert!(
            !s.state().windows[&cid("D1")].is_empty(),
            "history loaded for pop-out"
        );
        assert_eq!(
            s.selected().cloned(),
            selected_before,
            "main window selection unchanged"
        );
    });
}

/// The pop-out's "New" divider follows its own marker, not the main view's,
/// which arrived later with everything read.
#[gpui::test]
async fn conversation_popout_keeps_its_own_new_divider(cx: &mut TestAppContext) {
    use domain::test_support::{msg, ts};
    let p = Arc::new(FakeProvider::new("w1", uid("u1")));
    p.add_conversation(conv("C1", "general"));
    let mut dm = conv("D1", "dm");
    dm.kind = domain::ConversationKind::Direct;
    dm.unread = true;
    dm.last_read = Some(ts("1.000000"));
    p.add_conversation(dm);
    p.add_member(member("u1", "Me"));
    p.add_member(member("u2", "Other"));
    for t in ["1.000000", "2.000000", "3.000000"] {
        p.add_message(msg("D1", t, "hi"));
    }
    let e = env_with(cx, "{}", vec![p]);
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    cxv.update(|window, _| window.activate_window());
    settle(cxv);
    let session = view.read_with(cxv, |v, _| v.session().unwrap().clone());
    let open = |c: &str, cxv: &mut gpui::VisualTestContext| {
        session.update(cxv, |s, cx| s.open(cid(c), cx));
        settle(cxv);
    };
    open("C1", cxv);
    // The pop-out's marker is taken while D1 is unread.
    session.update(cxv, |s, cx| s.open_unfocused(cid("D1"), cx));
    settle(cxv);
    // The main view reads D1, leaves and comes back: its marker is "read".
    open("D1", cxv);
    open("C1", cxv);
    open("D1", cxv);
    session.read_with(cxv, |s, _| {
        assert_eq!(
            s.state().popout_marker(&cid("D1")),
            Some(Some(ts("1.000000")))
        );
        assert_eq!(s.state().opened_marker(&cid("D1")), Some(None));
    });

    let ws = e.providers[0].workspace().clone();
    cxv.update(|_, cx| parla::popout::open(PopOutTarget::conversation(ws, cid("D1")), cx));
    let handle = last_popout(cxv);
    settle(cxv);
    let mut pop = gpui::VisualTestContext::from_window(handle.into(), cxv);
    pop.update(|window, _| window.refresh());
    pop.run_until_parked();
    assert!(pop.debug_bounds("timeline-new-divider").is_some());
}

#[gpui::test]
async fn thread_popout_shares_viewers_with_main_panel(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);
    let session = view.read_with(cxv, |v, _| v.session().unwrap().clone());
    session.update(cxv, |s, cx| s.open(cid("D1"), cx));
    settle(cxv);

    let root = domain::MessageId {
        conversation: cid("D1"),
        ts: domain::MessageTs("1.000000".into()),
    };
    view.update_in(cxv, |v, window, cx| {
        v.open_thread_panel(root.clone(), window, cx)
    });
    settle(cxv);

    let ws = e.providers[0].workspace().clone();
    cxv.update(|_window, cx| {
        parla::popout::open_thread(ws, cid("D1"), domain::MessageTs("1.000000".into()), cx)
    });
    let pop = last_popout(cxv);
    settle(cxv);

    // Closing the main panel the real way must not remove the thread while the
    // pop-out still views it.
    let panel = view.read_with(cxv, |v, cx| v.thread_panel(cx).unwrap().clone());
    let focus = panel.read_with(cxv, |p, cx| p.composer().read(cx).focus_handle(cx));
    cxv.update(|window, cx| window.focus(&focus, cx));
    cxv.dispatch_action(components::ClosePanel);
    settle(cxv);
    view.read_with(cxv, |v, cx| {
        assert!(v.thread_panel(cx).is_none(), "main panel closed")
    });
    session.read_with(cxv, |s, _| {
        assert!(
            s.state().threads.contains_key(&root),
            "thread stays while pop-out views it"
        );
    });

    // Closing the pop-out releases its ref.
    cxv.update(|_window, cx| {
        pop.update(cx, |_, window, _| window.remove_window())
            .unwrap();
    });
    settle(cxv);
    session.read_with(cxv, |s, _| {
        assert!(
            !s.state().threads.contains_key(&root),
            "thread removed when no viewers remain"
        );
    });
}

#[gpui::test]
async fn thread_popout_close_releases_only_its_viewer(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);
    let session = view.read_with(cxv, |v, _| v.session().unwrap().clone());
    session.update(cxv, |s, cx| s.open(cid("D1"), cx));
    settle(cxv);

    let root = domain::MessageId {
        conversation: cid("D1"),
        ts: domain::MessageTs("1.000000".into()),
    };
    view.update_in(cxv, |v, window, cx| {
        v.open_thread_panel(root.clone(), window, cx)
    });
    settle(cxv);

    let ws = e.providers[0].workspace().clone();
    cxv.update(|_window, cx| {
        parla::popout::open_thread(ws, cid("D1"), domain::MessageTs("1.000000".into()), cx)
    });
    let pop = last_popout(cxv);
    settle(cxv);

    cxv.update(|_window, cx| {
        pop.update(cx, |_, window, _| window.remove_window())
            .unwrap();
    });
    settle(cxv);
    session.read_with(cxv, |s, _| {
        assert!(
            s.state().threads.contains_key(&root),
            "thread stays while main panel views it"
        );
    });

    let panel = view.read_with(cxv, |v, cx| v.thread_panel(cx).unwrap().clone());
    let focus = panel.read_with(cxv, |p, cx| p.composer().read(cx).focus_handle(cx));
    cxv.update(|window, cx| window.focus(&focus, cx));
    cxv.dispatch_action(components::ClosePanel);
    settle(cxv);
    session.read_with(cxv, |s, _| {
        assert!(
            !s.state().threads.contains_key(&root),
            "thread removed when no viewers remain"
        );
    });
}

#[gpui::test]
async fn remove_workspace_closes_its_popouts(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: data.clone(),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (_view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);

    let k1 = e.providers[0].workspace().clone();
    cxv.update(|_window, cx| {
        parla::popout::open(PopOutTarget::conversation(k1.clone(), cid("D1")), cx)
    });
    let _handle = last_popout(cxv);
    settle(cxv);
    let path = window_state::path_in(&data);
    assert_eq!(window_state::load(&path).len(), 1);

    w.update(cxv, |w, cx| {
        drop(w.remove(&k1, cx));
    });
    settle(cxv);

    assert_eq!(
        window_state::load(&path).len(),
        0,
        "removed workspace pop-out dropped"
    );
    w.read_with(cxv, |w, _| assert_eq!(w.popout_count(&k1), 0));
}

#[gpui::test]
async fn delete_all_closes_popouts_without_repersist(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: e.data.clone(),
            cache: e.cache.clone(),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (_view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);

    let k1 = e.providers[0].workspace().clone();
    let path = window_state::path_in(&e.data);
    cxv.update(|_window, cx| {
        parla::popout::open(PopOutTarget::conversation(k1.clone(), cid("D1")), cx)
    });
    let _handle = last_popout(cxv);
    settle(cxv);
    assert_eq!(window_state::load(&path).len(), 1);

    let task = w.update(cxv, |w, cx| w.delete_all(cx));
    task.await.unwrap();
    settle(cxv);
    cxv.update(|_window, cx| parla::popout::prepare_for_quit(cx));
    settle(cxv);

    assert!(
        !path.exists(),
        "windows.json not re-persisted after delete-all"
    );
}

#[gpui::test]
async fn restore_skips_removed_workspace(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: data.clone(),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (_view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);

    let path = window_state::path_in(&data);
    let k1 = e.providers[0].workspace().clone();
    let k2 = e.providers[1].workspace().clone();
    let gone = settings::WorkspaceKey::new("fake", "gone");
    let windows = vec![
        SavedWindow {
            target: PopOutTarget::conversation(k1, cid("D1")),
            bounds: None,
        },
        SavedWindow {
            target: PopOutTarget::conversation(gone, cid("D1")),
            bounds: None,
        },
        SavedWindow {
            target: PopOutTarget::conversation(k2, cid("D1")),
            bounds: None,
        },
    ];
    window_state::save(&path, &windows).unwrap();

    let restored = cxv.update(|_window, cx| parla::popout::restore(&path, cx));
    settle(cxv);
    assert_eq!(restored, 2, "skips removed workspace");
}

#[gpui::test]
async fn quit_after_delete_all_does_not_recreate_windows(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: e.data.clone(),
            cache: e.cache.clone(),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (_view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);

    let k1 = e.providers[0].workspace().clone();
    let path = window_state::path_in(&e.data);
    cxv.update(|_window, cx| {
        parla::popout::open(PopOutTarget::conversation(k1.clone(), cid("D1")), cx)
    });
    let _handle = last_popout(cxv);
    settle(cxv);

    let task = w.update(cxv, |w, cx| w.delete_all(cx));
    task.await.unwrap();
    settle(cxv);

    cxv.update(|_window, cx| parla::popout::prepare_for_quit(cx));
    settle(cxv);
    assert!(
        !path.exists(),
        "quit after delete-all must not recreate windows.json"
    );
}

#[gpui::test]
async fn persistence_resumes_after_new_session(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: e.data.clone(),
            cache: e.cache.clone(),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (_view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);

    let k1 = e.providers[0].workspace().clone();
    let path = window_state::path_in(&e.data);
    cxv.update(|_window, cx| {
        parla::popout::open(PopOutTarget::conversation(k1.clone(), cid("D1")), cx)
    });
    let _handle = last_popout(cxv);
    settle(cxv);
    assert_eq!(window_state::load(&path).len(), 1);

    let task = w.update(cxv, |w, cx| w.delete_all(cx));
    task.await.unwrap();
    settle(cxv);
    cxv.update(|_window, cx| parla::popout::prepare_for_quit(cx));
    settle(cxv);
    assert!(!path.exists(), "windows.json cleared by delete-all");

    w.update(cxv, |w, cx| w.adopt(k1.clone(), cx));
    settle_until(cxv, |cx| w.read_with(cx, |w, _| w.session(&k1).is_some()));
    cxv.update(|_window, cx| {
        parla::popout::open(PopOutTarget::conversation(k1.clone(), cid("D1")), cx)
    });
    let _handle = last_popout(cxv);
    settle(cxv);
    assert_eq!(
        window_state::load(&path).len(),
        1,
        "windows.json written after a new session"
    );
}

#[gpui::test]
async fn quit_handler_registered_once(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (_view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);

    let k1 = e.providers[0].workspace().clone();
    let k2 = e.providers[1].workspace().clone();
    let k3 = e.providers[2].workspace().clone();
    for (k, c) in [(k1, "D1"), (k2, "D1"), (k3, "D1")] {
        cxv.update(|_window, cx| parla::popout::open(PopOutTarget::conversation(k, cid(c)), cx));
        let _ = last_popout(cxv);
    }
    settle(cxv);
    cxv.read(|cx| {
        assert_eq!(
            parla::popout::quit_handler_registrations(cx),
            1,
            "quit handler installed once"
        );
    });
}

#[gpui::test]
async fn popout_thread_close_releases_only_its_viewer_once(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);
    let session = view.read_with(cxv, |v, _| v.session().unwrap().clone());
    session.update(cxv, |s, cx| s.open(cid("D1"), cx));
    settle(cxv);

    let root = domain::MessageId {
        conversation: cid("D1"),
        ts: domain::MessageTs("1.000000".into()),
    };
    view.update_in(cxv, |v, window, cx| {
        v.open_thread_panel(root.clone(), window, cx)
    });
    settle(cxv);

    let ws = e.providers[0].workspace().clone();
    cxv.update(|_window, cx| {
        parla::popout::open_thread(ws, cid("D1"), domain::MessageTs("1.000000".into()), cx)
    });
    let pop = last_popout(cxv);
    settle(cxv);

    pop.update(cxv, |v, window, cx| {
        let panel = v.thread_panel().expect("expected thread popout");
        let focus = panel.read(cx).composer().read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        window.dispatch_action(Box::new(components::ClosePanel), cx);
    })
    .unwrap();
    settle(cxv);

    session.read_with(cxv, |s, _| {
        assert!(
            s.state().threads.contains_key(&root),
            "thread stays while main panel views it"
        );
    });
}

#[gpui::test]
async fn sign_out_closes_workspace_popouts(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: data.clone(),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (_view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);

    let k1 = e.providers[0].workspace().clone();
    let path = window_state::path_in(&data);
    let target = PopOutTarget::conversation(k1.clone(), cid("D1"));
    cxv.update(|_window, cx| parla::popout::open(target.clone(), cx));
    let _handle = last_popout(cxv);
    settle(cxv);
    assert_eq!(window_state::load(&path).len(), 1);

    w.update(cxv, |w, cx| w.forget(&k1, cx));
    for _ in 0..400 {
        settle(cxv);
        if cxv.update(|_, cx| parla::popout::find(&target, cx).is_none()) {
            break;
        }
    }
    assert!(
        cxv.update(|_, cx| parla::popout::find(&target, cx).is_none()),
        "sign-out closes workspace pop-outs"
    );
    assert_eq!(window_state::load(&path).len(), 0);
    w.read_with(cxv, |w, _| assert_eq!(w.popout_count(&k1), 0));
}

#[gpui::test]
async fn re_sign_in_closes_old_workspace_popouts(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: data.clone(),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (_view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);

    let k1 = e.providers[0].workspace().clone();
    let path = window_state::path_in(&data);
    let target = PopOutTarget::conversation(k1.clone(), cid("D1"));
    cxv.update(|_window, cx| parla::popout::open(target.clone(), cx));
    let _handle = last_popout(cxv);
    settle(cxv);
    assert_eq!(window_state::load(&path).len(), 1);
    w.read_with(cxv, |w, _| assert_eq!(w.popout_count(&k1), 1));

    w.update(cxv, |w, cx| w.adopt(k1.clone(), cx));
    for _ in 0..800 {
        settle(cxv);
        if cxv.update(|_, cx| parla::popout::find(&target, cx).is_none()) {
            break;
        }
    }
    assert!(
        cxv.update(|_, cx| parla::popout::find(&target, cx).is_none()),
        "re-sign-in closes old session pop-outs"
    );
    assert_eq!(window_state::load(&path).len(), 0);
    w.read_with(cxv, |w, _| assert_eq!(w.popout_count(&k1), 0));
}

#[gpui::test]
async fn popout_saves_its_draft_on_close_and_restores_it(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);
    let session = view.read_with(cxv, |v, _| v.session().unwrap().clone());
    session.update(cxv, |s, cx| s.open(cid("D1"), cx));
    settle(cxv);

    let ws = e.providers[0].workspace().clone();
    let target = PopOutTarget::conversation(ws, cid("D1"));
    cxv.update(|_window, cx| parla::popout::open(target.clone(), cx));
    let handle = last_popout(cxv);
    settle(cxv);
    cxv.update(|_window, cx| {
        handle
            .update(cx, |v, _, cx| {
                let c = v.composer().unwrap();
                c.update(cx, |c, cx| c.set_text("wip".into(), cx));
            })
            .unwrap();
        handle
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    });
    settle(cxv);
    let key = domain::DraftKey {
        conversation: cid("D1"),
        thread: None,
    };
    assert_eq!(
        session.read_with(cxv, |s, _| s.draft(&key).map(|d| d.text.to_string())),
        Some("wip".to_string()),
        "saved when the pop-out closed"
    );

    cxv.update(|_window, cx| parla::popout::open(target, cx));
    let handle = last_popout(cxv);
    settle(cxv);
    let text = cxv.update(|_window, cx| {
        handle
            .update(cx, |v, _, cx| {
                v.composer().unwrap().read(cx).text(cx).to_string()
            })
            .unwrap()
    });
    assert_eq!(text, "wip", "restored on open");
}

#[gpui::test]
async fn switching_workspace_saves_drafts_and_closes_the_thread(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);
    let first = view.read_with(cxv, |v, _| v.session().unwrap().clone());
    first.update(cxv, |s, cx| s.open(cid("D1"), cx));
    settle(cxv);
    let root = domain::MessageId {
        conversation: cid("D1"),
        ts: domain::MessageTs("1.000000".into()),
    };
    view.update_in(cxv, |v, window, cx| {
        v.open_thread_panel(root.clone(), window, cx)
    });
    settle(cxv);
    let composer = view.read_with(cxv, |v, cx| v.composer(cx).unwrap().clone());
    composer.update(cxv, |c, cx| c.set_text("unsent".into(), cx));

    w.update(cxv, |w, cx| w.activate(&key("w2"), cx));
    settle(cxv);

    let second = view.read_with(cxv, |v, _| v.session().unwrap().clone());
    assert_ne!(first, second, "switched");
    assert!(view.read_with(cxv, |v, cx| v.thread_panel(cx).is_none()));
    let dkey = domain::DraftKey {
        conversation: cid("D1"),
        thread: None,
    };
    assert_eq!(
        first.read_with(cxv, |s, _| s.draft(&dkey).map(|d| d.text.to_string())),
        Some("unsent".to_string())
    );
    first.read_with(cxv, |s, _| {
        assert!(!s.state().threads.contains_key(&root), "thread closed");
    });
}

#[gpui::test]
async fn restore_is_off_with_windows_restore_false(cx: &mut TestAppContext) {
    let e = env(cx, r#"{ "windows": { "restore": false } }"#);
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("settings.json"),
        r#"{ "windows": { "restore": false } }"#,
    )
    .unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: data.clone(),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (_view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);
    let path = window_state::path_in(&data);
    let k1 = e.providers[0].workspace().clone();
    window_state::save(
        &path,
        &[SavedWindow {
            target: PopOutTarget::conversation(k1, cid("D1")),
            bounds: None,
        }],
    )
    .unwrap();
    let restored = cxv.update(|_window, cx| parla::popout::restore(&path, cx));
    settle(cxv);
    assert_eq!(restored, 0);
}

struct HeaderHost {
    actions: parla::popout::ThreadHeaderActions,
}

impl gpui::Render for HeaderHost {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        gpui::div().size_full().child(parla::popout::thread_header(
            "#general \u{b7} Example Workspace",
            &self.actions,
            cx,
        ))
    }
}

/// The popped-out thread's header has the board's back button, bell and More
/// (board PopoutThread); More opens its menu.
#[gpui::test]
fn the_thread_window_header_has_back_bell_and_more(cx: &mut TestAppContext) {
    use std::cell::Cell;
    use std::rc::Rc;
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let clicks: Rc<Cell<(u32, u32, u32)>> = Rc::default();
    let action = |which: usize| -> parla::popout::HeaderAction {
        let c = clicks.clone();
        Rc::new(move |_: &mut gpui::Window, _: &mut gpui::App| {
            let (mut b, mut f, mut m) = c.get();
            match which {
                0 => b += 1,
                1 => f += 1,
                _ => m += 1,
            }
            c.set((b, f, m));
        })
    };
    let actions = parla::popout::ThreadHeaderActions {
        back: Some(action(0)),
        follow: Some(false),
        toggle_follow: Some(action(1)),
        more_open: false,
        toggle_more: Some(action(2)),
        more: Vec::new(),
    };
    let (view, vcx) = cx.add_window_view(|_, _| HeaderHost { actions });
    vcx.run_until_parked();
    for id in ["thread-back", "thread-notify", "thread-more"] {
        let b = vcx.debug_bounds(id).unwrap_or_else(|| panic!("{id} drawn"));
        vcx.simulate_click(b.center(), gpui::Modifiers::none());
    }
    assert_eq!(clicks.get(), (1, 1, 1));
    assert!(vcx.debug_bounds("thread-more-menu").is_none());
    view.update(vcx, |h, cx| {
        h.actions.more_open = true;
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("thread-more-menu").is_some());
}

/// A pop-out of workspace A keeps loading A's images through A's provider (and
/// A's disk cache) after the main window switches to workspace B.
#[gpui::test]
async fn popout_images_load_through_their_own_workspace(cx: &mut TestAppContext) {
    use domain::test_support::{Call, FakeProvider, conv, member, msg, uid};
    let avatar = domain::RemoteUrl("https://files.example.test/w1-avatar.png".into());
    let providers = ["w1", "w2"]
        .iter()
        .map(|id| {
            let p = Arc::new(FakeProvider::new(id, uid("u1")));
            let mut dm = conv("D1", "dm");
            dm.kind = domain::ConversationKind::Direct;
            p.add_conversation(dm);
            p.add_member(member("u1", "Me"));
            let mut other = member("u2", "Other");
            if *id == "w1" {
                other.avatar =
                    domain::Avatar::new(Some(domain::ImageRef::Provider(avatar.clone())), None);
            }
            p.add_member(other);
            p.add_message(msg("D1", "1.000000", "hi"));
            // Both answer, so a fetch through the wrong one is seen, not refused.
            p.add_file(avatar.clone(), tiny_png());
            p
        })
        .collect();
    let e = env_with(cx, "{}", providers);
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (_view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);

    let (k1, k2) = (key("w1"), key("w2"));
    w.update(cxv, |w, cx| w.activate(&k1, cx));
    settle(cxv);
    cxv.update(|_window, cx| {
        parla::popout::open(PopOutTarget::conversation(k1.clone(), cid("D1")), cx)
    });
    let handle = last_popout(cxv);
    settle(cxv);
    let fetched = |p: &FakeProvider| {
        p.calls()
            .iter()
            .filter(|c| **c == Call::Fetch(avatar.clone()))
            .count()
    };
    assert_eq!(fetched(&e.providers[0]), 1, "the pop-out shows A's avatar");

    w.update(cxv, |w, cx| w.activate(&k2, cx));
    settle(cxv);
    cxv.update(|_window, cx| {
        handle.update(cx, |_, window, _| window.refresh()).unwrap();
        cx.refresh_windows();
    });
    settle(cxv);
    assert_eq!(
        fetched(&e.providers[1]),
        0,
        "workspace B's provider never fetches A's avatar"
    );
    let b_dir = parla::media::workspace_media_dir(&e.cache, &k2);
    let has_files =
        |d: &std::path::Path| std::fs::read_dir(d).is_ok_and(|mut r| r.next().is_some());
    assert!(!has_files(&b_dir), "nothing of A lands in B's cache folder");
}

/// A 2x2 PNG.
fn tiny_png() -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, 2, 2);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&[9u8; 16]).unwrap();
    }
    out
}

/// Where no live call runs, no "Start call" row sits above the timeline: the
/// main window and the pop-out both start one from the header's LiveCall button.
#[gpui::test]
async fn start_live_call_lives_in_the_header_not_a_bar(cx: &mut TestAppContext) {
    let p = Arc::new(
        domain::test_support::FakeProvider::new("w1", domain::test_support::uid("u1"))
            .with_capabilities(domain::Capabilities {
                live_calls: true,
                ..Default::default()
            }),
    );
    p.add_conversation(domain::test_support::conv("C1", "general"));
    p.add_member(domain::test_support::member("u1", "Me"));
    let e = env_with(cx, "{}", vec![p]);
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);
    let session = view.read_with(cxv, |v, _| v.session().unwrap().clone());
    e.providers[0].push_event(domain::ProviderEvent::Connected { reconnect: false });
    session.update(cxv, |s, cx| s.open(cid("C1"), cx));
    settle(cxv);
    cxv.update(|window, _| window.refresh());
    cxv.run_until_parked();
    assert!(
        cxv.debug_bounds("header-live-call").is_some(),
        "header live call"
    );
    assert!(
        cxv.debug_bounds("live-call-bar-idle").is_none(),
        "no Start row"
    );
    assert!(
        cxv.debug_bounds("live-call-start").is_none(),
        "no Start button"
    );

    let ws = e.providers[0].workspace().clone();
    cxv.update(|_, cx| parla::popout::open(PopOutTarget::conversation(ws, cid("C1")), cx));
    let handle = last_popout(cxv);
    settle(cxv);
    let mut pop = gpui::VisualTestContext::from_window(handle.into(), cxv);
    pop.update(|window, _| window.refresh());
    pop.run_until_parked();
    assert!(
        pop.debug_bounds("header-live-call").is_some(),
        "pop-out live call"
    );
    assert!(
        pop.debug_bounds("live-call-bar-idle").is_none(),
        "no Start row"
    );
    assert!(
        pop.debug_bounds("live-call-start").is_none(),
        "no Start button"
    );
}

/// A native engine that only counts joins: what the Start tests install.
#[derive(Clone, Default)]
struct CountingEngine(Arc<std::sync::atomic::AtomicUsize>);

struct IdleHandle;

impl parla::call_manager::NativeHandle for IdleHandle {
    fn mute(&self, _: bool) {}
    fn reopen(&self, _: &parla::call_manager::CallDevices, _: bool, _: bool) {}
    fn leave(self: Box<Self>) {}
}

impl parla::call_manager::NativeEngine for CountingEngine {
    fn join(
        &self,
        _: domain::NativeCallJoin,
        _: &parla::call_manager::CallDevices,
    ) -> (
        Box<dyn parla::call_manager::NativeHandle>,
        calls::native::CallEvents,
    ) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let (_tx, rx) = calls::native::call_events();
        (Box::new(IdleHandle), rx)
    }
}

/// The main window on a conversation of a provider with live calls, none
/// running: what the Start tests click. `$manager` installs a call manager
/// with a counting native engine (the provider can then start natively).
macro_rules! start_window {
    ($cx:ident, $dir:ident, $e:ident, $cxv:ident, $engine:ident, $session:ident, $manager:expr) => {
        let p = Arc::new(
            domain::test_support::FakeProvider::new("w1", domain::test_support::uid("u1"))
                .with_capabilities(domain::Capabilities {
                    live_calls: true,
                    native_calls: true,
                    ..Default::default()
                }),
        );
        p.add_conversation(domain::test_support::conv("C1", "general"));
        p.add_member(domain::test_support::member("u1", "Me"));
        let $e = env_with($cx, "{}", vec![p]);
        let $dir = tempfile::tempdir().unwrap();
        init($cx, &$dir);
        let $engine = CountingEngine::default();
        if $manager {
            let en = $engine.clone();
            $cx.update(|cx| {
                parla::call_manager::CallManager::install(
                    Box::new(crate::support::call_fake::Fake::default()),
                    cx,
                )
                .update(cx, |m, _| m.set_native_engine(Some(Arc::new(en))));
            });
        }
        let w = workspaces($cx, &$e);
        $cx.update(|cx| {
            cx.set_global(parla::removal::AppDirs {
                data: $dir.path().join("data"),
                cache: $dir.path().join("cache"),
            });
            cx.set_global(WorkspacesHandle(w.clone()));
        });
        let (view, $cxv) = $cx.add_window_view(|window, cx| {
            let w = cx.global::<WorkspacesHandle>().0.clone();
            RootView::with_workspaces(&$e.registry, w, window, cx)
        });
        settle($cxv);
        let $session = view.read_with($cxv, |v, _| v.session().unwrap().clone());
        $e.providers[0].push_event(domain::ProviderEvent::Connected { reconnect: false });
        $session.update($cxv, |s, cx| s.open(cid("C1"), cx));
        settle($cxv);
        $cxv.update(|window, _| window.refresh());
        $cxv.run_until_parked();
    };
}

fn native_starts(p: &domain::test_support::FakeProvider) -> usize {
    p.calls()
        .iter()
        .filter(|c| matches!(c, domain::test_support::Call::NativeCallStart(x) if *x == cid("C1")))
        .count()
}

fn native_joins(p: &domain::test_support::FakeProvider) -> usize {
    p.calls()
        .iter()
        .filter(|c| matches!(c, domain::test_support::Call::NativeCallJoin(_)))
        .count()
}

/// PAR-031: the main window's header LiveCall button, where no live call runs,
/// starts one through the call manager: a native start, never a browser URL.
#[gpui::test]
async fn header_start_live_call_opens_the_call(cx: &mut TestAppContext) {
    start_window!(cx, dir, e, cxv, engine, session, true);
    assert_eq!(cxv.opened_url(), None);
    let b = cxv
        .debug_bounds("header-live-call")
        .expect("header live call");
    cxv.simulate_click(b.center(), gpui::Modifiers::none());
    cxv.run_until_parked();
    assert_eq!(native_starts(&e.providers[0]), 1);
    assert_eq!(native_joins(&e.providers[0]), 0);
    assert_eq!(engine.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(cxv.opened_url(), None);
}

/// PAR-031: the pop-out's LiveCall button starts one the same way.
#[gpui::test]
async fn popout_start_live_call_opens_the_call(cx: &mut TestAppContext) {
    start_window!(cx, dir, e, cxv, engine, session, true);
    let ws = e.providers[0].workspace().clone();
    cxv.update(|_, cx| parla::popout::open(PopOutTarget::conversation(ws, cid("C1")), cx));
    let handle = last_popout(cxv);
    settle(cxv);
    let mut pop = gpui::VisualTestContext::from_window(handle.into(), cxv);
    pop.update(|window, _| window.refresh());
    pop.run_until_parked();
    assert_eq!(pop.opened_url(), None);
    let b = pop
        .debug_bounds("header-live-call")
        .expect("pop-out header live call");
    pop.simulate_click(b.center(), gpui::Modifiers::none());
    pop.run_until_parked();
    assert_eq!(native_starts(&e.providers[0]), 1);
    assert_eq!(native_joins(&e.providers[0]), 0);
    assert_eq!(engine.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(pop.opened_url(), None);
}

/// PAR-031: with no way to start (no call manager here), Start is never a
/// silent no-op: an error notice shows and no URL opens.
#[gpui::test]
async fn start_live_call_without_a_way_shows_the_error(cx: &mut TestAppContext) {
    start_window!(cx, dir, e, cxv, engine, session, false);
    let b = cxv
        .debug_bounds("header-live-call")
        .expect("header live call");
    cxv.simulate_click(b.center(), gpui::Modifiers::none());
    cxv.run_until_parked();
    assert_eq!(cxv.opened_url(), None);
    assert_eq!(native_starts(&e.providers[0]), 0);
    assert_eq!(engine.0.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(
        cxv.read(crate::support::newest_toast).as_deref(),
        Some("live-call-start-failed")
    );
}

/// A pop-out of a conversation opened on `ids` (channel `C1` "general" with a
/// topic, DM `D1` with peer `u2`), in a window of its own.
fn open_conversation_popout(
    cx: &mut TestAppContext,
    id: &str,
) -> (
    Env,
    gpui::VisualTestContext,
    gpui::WindowHandle<parla::popout::PopoutView>,
) {
    use domain::test_support::{FakeProvider, conv, member, uid};
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(domain::Capabilities {
            live_calls: true,
            ..Default::default()
        }),
    );
    let mut ch = conv("C1", "general");
    ch.topic = "Ship the pop-out header".into();
    p.add_conversation(ch);
    let mut dm = conv("D1", "Other");
    dm.kind = domain::ConversationKind::Direct;
    dm.peer = Some(uid("u2"));
    p.add_conversation(dm);
    p.add_member(member("u1", "Me"));
    p.add_member(member("u2", "Other"));
    let e = env_with(cx, "{}", vec![p]);
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    std::mem::forget(dir);
    let (_view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);
    let ws = e.providers[0].workspace().clone();
    let id = cid(id);
    cxv.update(|_, cx| parla::popout::open(PopOutTarget::conversation(ws, id), cx));
    let handle = last_popout(cxv);
    settle(cxv);
    let mut pop = gpui::VisualTestContext::from_window(handle.into(), cxv);
    pop.update(|window, _| window.refresh());
    pop.run_until_parked();
    (e, pop, handle)
}

#[gpui::test]
async fn dm_popout_shows_the_conversation_header(cx: &mut TestAppContext) {
    let (_e, mut pop, _h) = open_conversation_popout(cx, "D1");
    for id in [
        "conversation-header",
        "header-dm-avatar",
        "header-star",
        "header-notify",
    ] {
        assert!(pop.debug_bounds(id).is_some(), "{id} drawn");
    }
    for id in [
        "header-details",
        "header-more",
        "header-title-menu",
        "header-pins",
    ] {
        assert!(pop.debug_bounds(id).is_none(), "{id} hidden in the pop-out");
    }
    let header = pop.debug_bounds("conversation-header").unwrap();
    assert_eq!(header.top(), px(0.0), "the header is the titlebar");
    if cfg!(target_os = "macos") {
        let avatar = pop.debug_bounds("header-dm-avatar").unwrap();
        assert!(avatar.left() >= themes::metrics::LAYOUT_TITLEBAR_LIGHTS);
    }
}

#[gpui::test]
async fn channel_popout_header_shows_name_and_topic(cx: &mut TestAppContext) {
    let (_e, mut pop, _h) = open_conversation_popout(cx, "C1");
    assert!(pop.debug_bounds("conversation-header").is_some());
    assert!(pop.debug_bounds("conversation-title").is_some());
    assert!(pop.debug_bounds("conversation-topic").is_some(), "topic");
    assert!(pop.debug_bounds("header-title-menu").is_none());
}

#[gpui::test]
async fn popout_bell_toggles_its_notification_menu(cx: &mut TestAppContext) {
    let (_e, mut pop, _h) = open_conversation_popout(cx, "D1");
    let bell = pop.debug_bounds("header-notify").unwrap();
    pop.simulate_click(bell.center(), gpui::Modifiers::none());
    pop.run_until_parked();
    assert!(pop.debug_bounds("notify-menu-host").is_some(), "opens");
    pop.simulate_click(bell.center(), gpui::Modifiers::none());
    pop.run_until_parked();
    assert!(pop.debug_bounds("notify-menu-host").is_none(), "closes");
}

#[gpui::test]
async fn popout_star_stars_the_conversation(cx: &mut TestAppContext) {
    let (_e, mut pop, h) = open_conversation_popout(cx, "D1");
    let session = cx.update(|cx| h.read(cx).unwrap().session().clone());
    assert!(!session.read_with(&pop, |s, _| s.is_starred(&cid("D1"))));
    let star = pop.debug_bounds("header-star").unwrap();
    pop.simulate_click(star.center(), gpui::Modifiers::none());
    pop.run_until_parked();
    assert!(session.read_with(&pop, |s, _| s.is_starred(&cid("D1"))));
}

/// A workspace whose cache still has `C2`, which the service no longer lists,
/// with the question whether it is gone held unanswered.
fn gone_channel_under_check(cx: &mut TestAppContext) -> (Env, gpui::Entity<Workspaces>) {
    let caps = domain::Capabilities {
        conversation_lookup: true,
        files: true,
        forward: true,
        bookmarks: true,
        ..Default::default()
    };
    let p = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps));
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    p.add_message(domain::Message::new(
        domain::MessageId {
            conversation: cid("C2"),
            ts: domain::MessageTs("1.000000".into()),
        },
        Some(uid("u1")),
        Arc::from("hi"),
    ));
    p.hold(Op::Conversation);
    let settings = r#"{"composer":{"external_editor":"zed --wait"}}"#;
    let e = env_with(cx, settings, vec![p]);
    let ws = e.providers[0].workspace().clone();
    futures::executor::block_on(e.sqlite.open(&ws, Arc::new(domain::NoExtCodec))).unwrap();
    futures::executor::block_on(e.sqlite.apply(
        &ws,
        domain::PersistOp::Conversations(vec![conv("C1", "general"), conv("C2", "random")]),
    ))
    .unwrap();
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: e.data.clone(),
            cache: e.cache.clone(),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    (e, w)
}

#[gpui::test]
async fn a_restored_popout_does_not_keep_a_gone_channel(cx: &mut TestAppContext) {
    let (e, w) = gone_channel_under_check(cx);
    let ws = e.providers[0].workspace().clone();
    let target = PopOutTarget::conversation(ws.clone(), cid("C2"));
    let path = window_state::path_in(&e.data);
    let saved = SavedWindow {
        target: target.clone(),
        bounds: None,
    };
    window_state::save(&path, &[saved]).unwrap();

    assert_eq!(cx.update(|cx| parla::popout::restore(&path, cx)), 1);
    settle_until(cx, |cx| {
        cx.update(|cx| parla::popout::find(&target, cx).is_some())
    });
    e.providers[0].release();
    let session = w.read_with(cx, |w, _| w.session(&ws).unwrap());
    settle_until(cx, |cx| {
        session.read_with(cx, |s, _| !s.state().conversations.contains_key(&cid("C2")))
    });
}

#[gpui::test]
async fn a_popout_opened_by_hand_keeps_the_channel_under_check(cx: &mut TestAppContext) {
    let (e, w) = gone_channel_under_check(cx);
    let ws = e.providers[0].workspace().clone();
    let target = PopOutTarget::conversation(ws.clone(), cid("C2"));

    open_popout(cx, &target);
    e.providers[0].release();
    settle(cx);
    let session = w.read_with(cx, |w, _| w.session(&ws).unwrap());
    session.read_with(cx, |s, _| {
        assert!(s.state().conversations.contains_key(&cid("C2")));
    });
}

#[gpui::test]
async fn a_thread_popout_opened_by_hand_keeps_the_channel_under_check(cx: &mut TestAppContext) {
    let (e, w) = gone_channel_under_check(cx);
    let ws = e.providers[0].workspace().clone();
    let root = domain::MessageTs("1.000000".into());
    let target = PopOutTarget::thread(ws.clone(), cid("C2"), root);

    open_popout(cx, &target);
    e.providers[0].release();
    settle(cx);
    let session = w.read_with(cx, |w, _| w.session(&ws).unwrap());
    session.read_with(cx, |s, _| {
        assert!(s.state().conversations.contains_key(&cid("C2")));
    });
}

type Popout = gpui::WindowHandle<parla::popout::PopoutView>;

fn open_popout(cx: &mut TestAppContext, target: &PopOutTarget) -> Popout {
    cx.update(|cx| parla::popout::open(target.clone(), cx));
    settle_until(cx, |cx| {
        cx.update(|cx| parla::popout::find(target, cx).is_some())
    });
    cx.update(|cx| parla::popout::find(target, cx).unwrap())
}

#[gpui::test]
async fn popouts_of_a_dropped_channel_close_and_are_not_restored(cx: &mut TestAppContext) {
    let (e, w) = gone_channel_under_check(cx);
    let ws = e.providers[0].workspace().clone();
    let other = PopOutTarget::conversation(ws.clone(), cid("C1"));
    let gone = PopOutTarget::conversation(ws.clone(), cid("C2"));
    let root = domain::MessageTs("1.000000".into());
    let gone_thread = PopOutTarget::thread(ws.clone(), cid("C2"), root);
    let path = window_state::path_in(&e.data);
    let saved: Vec<SavedWindow> = [&other, &gone, &gone_thread]
        .into_iter()
        .map(|target| SavedWindow {
            target: target.clone(),
            bounds: None,
        })
        .collect();
    window_state::save(&path, &saved).unwrap();
    assert_eq!(cx.update(|cx| parla::popout::restore(&path, cx)), 3);
    settle_until(cx, |cx| {
        cx.update(|cx| {
            saved
                .iter()
                .all(|s| parla::popout::find(&s.target, cx).is_some())
        })
    });
    let kept = cx.update(|cx| parla::popout::find(&other, cx).unwrap());
    cx.update(|cx| kept.update(cx, |_, window, _| window.activate_window()))
        .unwrap();
    cx.run_until_parked();

    e.providers[0].release();
    settle_until(cx, |cx| {
        cx.update(|cx| {
            parla::popout::find(&gone, cx).is_none()
                && parla::popout::find(&gone_thread, cx).is_none()
        })
    });
    settle(cx);
    assert!(cx.update(|cx| parla::popout::find(&other, cx).is_some()));
    assert_eq!(
        cx.update(|cx| cx.active_window().map(|w| w.window_id())),
        Some(kept.window_id()),
        "focus stays where it was"
    );
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    let left: Vec<_> = window_state::load(&path)
        .into_iter()
        .map(|w| w.target)
        .collect();
    assert_eq!(left, vec![other]);
    let session = w.read_with(cx, |w, _| w.session(&ws).unwrap());
    session.read_with(cx, |s, _| {
        assert!(!s.state().conversations.contains_key(&cid("C2")));
    });
}

/// `prepare` puts something of the user's in a pop-out of the channel under
/// check; the provider then says the channel is gone.
fn assert_popout_with_work_stays(
    cx: &mut TestAppContext,
    thread: bool,
    prepare: impl FnOnce(&mut TestAppContext, &Env, Popout),
) -> (Popout, gpui::Entity<Workspaces>) {
    let (e, w) = gone_channel_under_check(cx);
    let ws = e.providers[0].workspace().clone();
    let target = if thread {
        let root = domain::MessageTs("1.000000".into());
        PopOutTarget::thread(ws.clone(), cid("C2"), root)
    } else {
        PopOutTarget::conversation(ws.clone(), cid("C2"))
    };
    let path = window_state::path_in(&e.data);
    let saved = SavedWindow {
        target: target.clone(),
        bounds: None,
    };
    window_state::save(&path, &[saved]).unwrap();
    assert_eq!(cx.update(|cx| parla::popout::restore(&path, cx)), 1);
    settle_until(cx, |cx| {
        cx.update(|cx| parla::popout::find(&target, cx).is_some())
    });
    let handle = cx.update(|cx| parla::popout::find(&target, cx).unwrap());
    prepare(cx, &e, handle);
    e.providers[0].release();
    settle(cx);
    settle(cx);
    assert!(cx.update(|cx| parla::popout::find(&target, cx).is_some()));
    let session = w.read_with(cx, |w, _| w.session(&ws).unwrap());
    session.read_with(cx, |s, _| {
        assert!(s.state().conversations.contains_key(&cid("C2")));
    });
    (handle, w)
}

fn composer_of(
    v: &parla::popout::PopoutView,
    cx: &gpui::App,
) -> gpui::Entity<components::Composer<parla::session::WorkspaceSession>> {
    v.composer()
        .unwrap_or_else(|| v.thread_panel().unwrap().read(cx).composer().clone())
}

fn type_text(cx: &mut TestAppContext, handle: Popout) {
    cx.update(|cx| {
        handle.update(cx, |v, _, cx| {
            composer_of(v, cx).update(cx, |c, cx| c.set_text("wip".into(), cx));
        })
    })
    .unwrap();
}

fn text_in(cx: &mut TestAppContext, handle: Popout) -> String {
    cx.update(|cx| {
        handle.update(cx, |v, _, cx| {
            composer_of(v, cx).read(cx).composed(cx).text.to_string()
        })
    })
    .unwrap()
}

#[gpui::test]
async fn a_popout_with_typed_text_keeps_the_channel(cx: &mut TestAppContext) {
    let (handle, _w) = assert_popout_with_work_stays(cx, false, |cx, _, h| type_text(cx, h));
    assert_eq!(text_in(cx, handle), "wip");
}

#[gpui::test]
async fn a_thread_popout_with_typed_text_keeps_the_channel(cx: &mut TestAppContext) {
    let (handle, _w) = assert_popout_with_work_stays(cx, true, |cx, _, h| type_text(cx, h));
    assert_eq!(text_in(cx, handle), "wip");
}

#[gpui::test]
async fn a_popout_with_an_edit_in_progress_keeps_the_channel(cx: &mut TestAppContext) {
    let (handle, _w) = assert_popout_with_work_stays(cx, false, |cx, _, h| {
        cx.update(|cx| {
            h.update(cx, |v, _, cx| {
                let id = domain::MessageId {
                    conversation: cid("C2"),
                    ts: domain::MessageTs("1.000000".into()),
                };
                composer_of(v, cx).update(cx, |c, cx| c.begin_edit(id, "old".into(), cx));
            })
        })
        .unwrap();
    });
    assert_eq!(text_in(cx, handle), "old");
    let editing = cx
        .update(|cx| {
            handle.update(cx, |v, _, cx| {
                composer_of(v, cx).read(cx).editing().is_some()
            })
        })
        .unwrap();
    assert!(editing);
}

#[gpui::test]
async fn a_popout_with_staged_files_keeps_the_channel(cx: &mut TestAppContext) {
    let (handle, _w) = assert_popout_with_work_stays(cx, false, |cx, e, h| {
        let file = e.data.join("note.txt");
        std::fs::write(&file, "x").unwrap();
        cx.update(|cx| {
            h.update(cx, |v, _, cx| {
                v.session()
                    .clone()
                    .update(cx, |s, cx| s.stage_files(cid("C2"), None, vec![file], cx));
            })
        })
        .unwrap();
        settle(cx);
    });
    let staged = cx
        .update(|cx| {
            handle.update(cx, |v, _, cx| {
                v.session().read(cx).staged_files(&cid("C2"), None).len()
            })
        })
        .unwrap();
    assert_eq!(staged, 1);
}

fn with_composer<R>(
    cx: &mut TestAppContext,
    handle: Popout,
    f: impl FnOnce(
        &mut components::Composer<parla::session::WorkspaceSession>,
        &mut gpui::Window,
        &mut gpui::Context<components::Composer<parla::session::WorkspaceSession>>,
    ) -> R,
) -> R {
    cx.update(|cx| {
        handle.update(cx, |v, window, cx| {
            composer_of(v, cx).update(cx, |c, cx| f(c, window, cx))
        })
    })
    .unwrap()
}

#[gpui::test]
async fn a_popout_with_an_open_external_editor_keeps_the_channel(cx: &mut TestAppContext) {
    let (handle, _w) = assert_popout_with_work_stays(cx, false, |cx, e, h| {
        cx.executor().allow_parking();
        let host = components::external_editor::EditorHost {
            // An editor that stays open past the test.
            spawn: Arc::new(|_: &[String], _: &std::path::Path| {
                let wait: components::external_editor::Waiter =
                    Box::new(|| std::thread::sleep(std::time::Duration::from_secs(600)));
                Ok(wait)
            }),
            open: None,
            var: Arc::new(|_| None),
            dir: e.data.join("editor"),
        };
        cx.update(|cx| cx.set_global(host));
        with_composer(cx, h, |c, _, cx| c.open_in_editor(cx));
        assert!(with_composer(cx, h, |c, _, _| c.external_editing()));
    });
    assert!(with_composer(cx, handle, |c, _, _| c.external_editing()));
}

#[gpui::test]
async fn a_popout_with_a_long_paste_waiting_keeps_the_channel(cx: &mut TestAppContext) {
    let (handle, _w) = assert_popout_with_work_stays(cx, false, |cx, _, h| {
        with_composer(cx, h, |c, window, cx| {
            c.offer_snippet("line\n".repeat(200), window, cx)
        });
    });
    assert_eq!(
        with_composer(cx, handle, |c, _, _| c.snippet_offer_lines()),
        Some(200)
    );
}

/// A recorder that records nothing.
struct SilentClips;

/// Its capture: the events stay open, or the take reads as failed.
struct SilentCapture {
    _events: components::clip_recorder::RecorderEvents,
}

impl components::clip_recorder::ClipCapture for SilentCapture {
    fn stop(&mut self) {}
    fn cancel(&mut self) {}
}

impl components::clip_recorder::ClipBackend for SilentClips {
    fn kinds(&self) -> &[components::clip_recorder::RecordKind] {
        &[components::clip_recorder::RecordKind::Audio]
    }
    fn device_name(&self, _: &gpui::App) -> Option<String> {
        None
    }
    fn start(
        &self,
        _: components::clip_recorder::ClipRequest,
        events: components::clip_recorder::RecorderEvents,
        _: &gpui::App,
    ) -> Box<dyn components::clip_recorder::ClipCapture> {
        Box::new(SilentCapture { _events: events })
    }
}

#[gpui::test]
async fn a_popout_recording_a_clip_keeps_the_channel(cx: &mut TestAppContext) {
    let (handle, _w) = assert_popout_with_work_stays(cx, false, |cx, e, h| {
        let backend = components::clip_recorder::ClipRecorderBackend(std::rc::Rc::new(SilentClips));
        cx.update(|cx| cx.set_global(backend));
        let uploads = e.data.join("uploads");
        with_composer(cx, h, |c, _, cx| {
            c.set_upload_dir(uploads);
            c.open_recorder(cx);
        });
        assert!(with_composer(cx, h, |c, _, _| c.recorder_state().is_open()));
    });
    assert!(with_composer(cx, handle, |c, _, _| c
        .recorder_state()
        .is_open()));
}

/// Only a channel dropped as gone takes its pop-outs: after a leave or an
/// archive the channel is still known, and they stay.
#[gpui::test]
async fn leaving_or_archiving_a_channel_keeps_its_popout(cx: &mut TestAppContext) {
    let caps = domain::Capabilities {
        channel_admin: true,
        ..Default::default()
    };
    let p = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps));
    p.add_conversation(conv("C1", "general"));
    p.add_conversation(conv("C2", "random"));
    p.add_member(member("u1", "Me"));
    let e = env_with(cx, "{}", vec![p]);
    let ws = e.providers[0].workspace().clone();
    let w = workspaces(cx, &e);
    cx.update(|cx| cx.set_global(WorkspacesHandle(w.clone())));
    let left = PopOutTarget::conversation(ws.clone(), cid("C1"));
    let archived = PopOutTarget::conversation(ws.clone(), cid("C2"));
    open_popout(cx, &left);
    open_popout(cx, &archived);

    let session = w.read_with(cx, |w, _| w.session(&ws).unwrap());
    session.update(cx, |s, cx| {
        s.admin(domain::AdminCall::Leave(cid("C1")), cx);
        s.admin(domain::AdminCall::Archive(cid("C2")), cx);
    });
    settle_until(cx, |cx| {
        session.read_with(cx, |s, _| {
            let c = &s.state().conversations;
            c.get(&cid("C1")).is_some_and(|c| !c.is_member)
                && c.get(&cid("C2")).is_some_and(|c| c.is_archived)
        })
    });
    settle(cx);
    for target in [&left, &archived] {
        assert!(cx.update(|cx| parla::popout::find(target, cx).is_some()));
    }
}

#[gpui::test]
async fn a_popout_with_the_forward_dialog_open_keeps_the_channel(cx: &mut TestAppContext) {
    let (handle, _w) = assert_popout_with_work_stays(cx, false, |cx, _, h| {
        settle(cx);
        cx.update(|cx| {
            h.update(cx, |v, window, cx| {
                let id = domain::MessageId {
                    conversation: cid("C2"),
                    ts: domain::MessageTs("1.000000".into()),
                };
                v.timeline().unwrap().update(cx, |t, cx| {
                    t.run_action(components::MessageAction::Forward, id, window, cx)
                });
            })
        })
        .unwrap();
        settle(cx);
        cx.update(|cx| {
            h.update(cx, |v, _, cx| {
                let dialog = v.forward_dialog().expect("the dialog opens").clone();
                dialog.update(cx, |d, cx| d.set_note("fyi", cx));
            })
        })
        .unwrap();
    });
    let open = cx.update(|cx| handle.update(cx, |v, _, _| v.forward_dialog().is_some()));
    assert!(open.unwrap());
}

#[gpui::test]
async fn a_popout_with_the_link_editor_open_keeps_the_channel(cx: &mut TestAppContext) {
    let (handle, _w) = assert_popout_with_work_stays(cx, false, |cx, _, h| {
        with_composer(cx, h, |c, window, cx| c.begin_link(window, cx));
        settle(cx);
        assert!(with_composer(cx, h, |c, _, _| c.link_prompt_open()));
    });
    assert!(with_composer(cx, handle, |c, _, _| c.link_prompt_open()));
}

#[gpui::test]
async fn a_popout_with_the_bookmark_form_open_keeps_the_channel(cx: &mut TestAppContext) {
    let (_handle, _w) = assert_popout_with_work_stays(cx, false, |cx, _, h| {
        cx.update(|cx| {
            h.update(cx, |v, _, cx| {
                let bar = v.bookmarks().expect("the bar");
                bar.update(cx, |b, cx| b.toggle_add(cx));
            })
        })
        .unwrap();
    });
}

/// The thread pop-out draws the files of the root and of a file-only reply.
#[gpui::test]
async fn thread_popout_draws_file_cards(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let file = |id: &str| domain::FileRef {
        id: domain::FileId(Arc::from(id)),
        name: Arc::from("backup.zip"),
        title: None,
        mime: Arc::from("application/zip"),
        size: 2048,
        kind: domain::FileKind::Other,
        thumbs: Arc::from([]),
        animated: Arc::from([]),
        download: Some(domain::RemoteUrl(Arc::from("https://files.example/dl"))),
        lines: None,
        preview: None,
        video: None,
        tombstone: false,
        ext: domain::ProviderExt::none(),
    };
    let mut root = domain::test_support::msg("D1", "2.000000", "the root");
    root.reply_count = 1;
    root.files = Arc::from([file("R")]);
    let mut reply = domain::test_support::msg("D1", "3.000000", "");
    reply.thread_root = Some(root.id.ts.clone());
    reply.files = Arc::from([file("Z")]);
    e.providers[0].add_message(root);
    e.providers[0].add_message(reply);

    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);
    let session = view.read_with(cxv, |v, _| v.session().unwrap().clone());
    session.update(cxv, |s, cx| s.open(cid("D1"), cx));
    settle(cxv);

    let ws = e.providers[0].workspace().clone();
    cxv.update(|_window, cx| {
        parla::popout::open_thread(ws, cid("D1"), domain::MessageTs("2.000000".into()), cx)
    });
    let pop = last_popout(cxv);
    settle(cxv);

    let mut pcx = gpui::VisualTestContext::from_window(pop.into(), cxv);
    pcx.run_until_parked();
    pcx.update(|window, cx| window.draw(cx).clear(cx));
    for sel in ["file-card-R", "file-card-Z", "file-download-Z"] {
        assert!(pcx.debug_bounds(sel).is_some(), "{sel} is drawn");
    }
}

/// Resizes the window until the strip's column is `column` wide, then checks
/// that the tiles sit in one row and each is brought inside by an arrow.
fn assert_tiles_inside_column(cx: &mut gpui::VisualTestContext, ids: &[&str], column: f32) {
    let draw = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        cx.update(|w, cx| w.draw(cx).clear(cx));
    };
    let strip =
        |cx: &mut gpui::VisualTestContext| cx.debug_bounds("attachment-strip").expect("strip");
    let mut width = 600.0;
    for _ in 0..3 {
        cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(900.)));
        draw(cx);
        width += column - strip(cx).size.width.as_f32();
    }
    let strip = strip(cx);
    assert_eq!(strip.size.width, gpui::px(column), "the column");
    let window = cx.update(|w, _| w.viewport_size().width);
    assert!(strip.right() <= window, "{strip:?} outside the window");
    let tile = themes::metrics::LAYOUT_ATTACHMENT_TILE_HEIGHT;
    let pad = themes::metrics::SPACE_2;
    assert_eq!(strip.size.height, tile + pad + pad, "one tile tall");
    let mut top = None;
    for (n, id) in ids.iter().enumerate() {
        if n > 0 {
            let next = cx.debug_bounds("attachments-next").expect("next arrow");
            cx.simulate_click(next.center(), gpui::Modifiers::none());
            draw(cx);
        }
        for part in ["file-card", "file-download"] {
            let selector: &'static str = format!("{part}-{id}").leak();
            let b = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} drawn"));
            assert!(
                b.left() >= strip.left() && b.right() <= strip.right(),
                "{selector} {b:?} outside the column {strip:?}"
            );
            if part == "file-card" {
                assert_eq!(b.top(), *top.get_or_insert(b.top()), "one row");
            }
        }
    }
}

/// A thread pop-out whose reply has the files `ids`, in a column `column` wide.
fn assert_popout_tiles(cx: &mut TestAppContext, ids: &[&str], column: f32) {
    let e = env(cx, "{}");
    let file = |id: &str| domain::FileRef {
        id: domain::FileId(Arc::from(id)),
        name: Arc::from("backup.zip"),
        title: None,
        mime: Arc::from("application/zip"),
        size: 2048,
        kind: domain::FileKind::Other,
        thumbs: Arc::from([]),
        animated: Arc::from([]),
        download: Some(domain::RemoteUrl(Arc::from("https://files.example/dl"))),
        lines: None,
        preview: None,
        video: None,
        tombstone: false,
        ext: domain::ProviderExt::none(),
    };
    let mut root = domain::test_support::msg("D1", "2.000000", "the root");
    root.reply_count = 1;
    let mut reply = domain::test_support::msg("D1", "3.000000", "");
    reply.thread_root = Some(root.id.ts.clone());
    reply.files = ids.iter().map(|id| file(id)).collect();
    e.providers[0].add_message(root);
    e.providers[0].add_message(reply);

    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);
    let session = view.read_with(cxv, |v, _| v.session().unwrap().clone());
    session.update(cxv, |s, cx| s.open(cid("D1"), cx));
    settle(cxv);

    let ws = e.providers[0].workspace().clone();
    cxv.update(|_window, cx| {
        parla::popout::open_thread(ws, cid("D1"), domain::MessageTs("2.000000".into()), cx)
    });
    let pop = last_popout(cxv);
    settle(cxv);

    let mut pcx = gpui::VisualTestContext::from_window(pop.into(), cxv);
    pcx.run_until_parked();
    pcx.update(|window, cx| window.draw(cx).clear(cx));
    assert_tiles_inside_column(&mut pcx, ids, column);
}

#[gpui::test]
async fn thread_popout_scrolls_two_tiles_in_a_150_px_column(cx: &mut TestAppContext) {
    assert_popout_tiles(cx, &["A", "B"], 150.0);
}

#[gpui::test]
async fn thread_popout_scrolls_two_tiles_in_a_250_px_column(cx: &mut TestAppContext) {
    assert_popout_tiles(cx, &["A", "B"], 250.0);
}

#[gpui::test]
async fn thread_popout_scrolls_three_tiles_in_a_150_px_column(cx: &mut TestAppContext) {
    assert_popout_tiles(cx, &["A", "B", "C"], 150.0);
}

#[gpui::test]
async fn thread_popout_scrolls_three_tiles_in_a_250_px_column(cx: &mut TestAppContext) {
    assert_popout_tiles(cx, &["A", "B", "C"], 250.0);
}

#[gpui::test]
fn a_thread_window_menu_row_holds_the_themes_text(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let actions = parla::popout::ThreadHeaderActions {
        back: None,
        follow: None,
        toggle_follow: None,
        more_open: true,
        toggle_more: Some(std::rc::Rc::new(
            |_: &mut gpui::Window, _: &mut gpui::App| {},
        )),
        more: vec![(
            "Copy link".into(),
            std::rc::Rc::new(|_: &mut gpui::Window, _: &mut gpui::App| {}),
        )],
    };
    let paths = settings::ConfigPaths::at(dir.path());
    std::fs::create_dir_all(&paths.themes_dir).unwrap();
    std::fs::write(
        paths.themes_dir.join("sized.json"),
        r#"{ "name": "Sized", "themes": [ { "name": "Sized", "appearance": "dark",
             "style": { "font.size.sm": 20 } } ] }"#,
    )
    .unwrap();
    cx.update(|cx| {
        let registry = themes::ThemeRegistry::global(cx);
        assert!(themes::load_user_themes(&registry, &paths.themes_dir).is_empty());
        let mut settings = settings::Settings::default();
        settings.theme.mode = settings::ThemeMode::Dark;
        settings.theme.dark = "Sized".into();
        themes::apply(cx, &settings);
    });
    let (_view, vcx) = cx.add_window_view(|_, _| HeaderHost { actions });
    vcx.run_until_parked();
    let row = vcx.debug_bounds("thread-more-item-0").expect("menu row");
    assert_eq!(row.size.height, gpui::px(32.0));
}

/// Loads and applies a dark theme whose `style` holds `style`.
pub(crate) fn sized_theme(cx: &mut TestAppContext, dir: &tempfile::TempDir, style: &str) {
    let themes_dir = dir.path().join("sized-themes");
    std::fs::create_dir_all(&themes_dir).unwrap();
    std::fs::write(
        themes_dir.join("sized.json"),
        format!(
            r#"{{ "name": "Sized", "themes": [ {{ "name": "Sized", "appearance": "dark",
                 "style": {{ {style} }} }} ] }}"#
        ),
    )
    .unwrap();
    cx.update(|cx| {
        let registry = themes::ThemeRegistry::global(cx);
        assert!(themes::load_user_themes(&registry, &themes_dir).is_empty());
        let mut settings = settings::Settings::default();
        settings.theme.mode = settings::ThemeMode::Dark;
        settings.theme.dark = "Sized".into();
        themes::apply(cx, &settings);
    });
}

/// Two lines (`font.size.lg` over `font.size.xs`) and the 1 px rule, with the
/// menu hanging under all of it.
#[gpui::test]
fn the_thread_window_header_holds_both_of_its_lines(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    init(cx, &dir);
    let actions = parla::popout::ThreadHeaderActions {
        back: None,
        follow: None,
        toggle_follow: None,
        more_open: true,
        toggle_more: Some(std::rc::Rc::new(
            |_: &mut gpui::Window, _: &mut gpui::App| {},
        )),
        more: vec![(
            "Copy link".into(),
            std::rc::Rc::new(|_: &mut gpui::Window, _: &mut gpui::App| {}),
        )],
    };
    sized_theme(cx, &dir, r#""font.size.lg": 23, "font.size.xs": 18"#);
    let (_view, vcx) = cx.add_window_view(|_, _| HeaderHost { actions });
    vcx.run_until_parked();
    let header = vcx.debug_bounds("thread-window-header").expect("header");
    assert_eq!(header.size.height, gpui::px(67.0));
    let menu = vcx.debug_bounds("thread-more-menu").expect("menu");
    assert_eq!(menu.top(), header.bottom(), "menu anchor");
}
