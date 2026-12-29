//! The window follows the manager, and removal asks first. Scratch dirs only.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::reconnect_gap::GateStore;
use crate::support::*;
use domain::ChatProvider as _;
use gpui::TestAppContext;
use parla::removal::AppDirs;
use parla::root_view::{Phase, RootView, SqliteHandle};
use parla::session::StoreHealth;
use parla::workspaces::WorkspacesHandle;
use store::{MemoryStore, Store};

fn view<'a>(
    cx: &'a mut TestAppContext,
    e: &Env,
) -> (gpui::Entity<RootView>, &'a mut gpui::VisualTestContext) {
    view_with(cx, e, Arc::new(MemoryStore::default()))
}

/// [`view`] over `st`, which the sessions use when no cache is installed.
fn view_with<'a>(
    cx: &'a mut TestAppContext,
    e: &Env,
    st: Arc<dyn Store>,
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
    let (view, vcx) = cx.add_window_view(|window, cx| RootView::new(&r, st, window, cx));
    // The accounts start on their own threads: the window only shows one once
    // its session exists, and a removal before that has no workspace to ask
    // about. Every store must exist before a removal asserts on its file.
    let (shown, w) = (
        view.clone(),
        vcx.update(|_, cx| cx.global::<WorkspacesHandle>().0.clone()),
    );
    settle_visual_until(vcx, move |vcx| {
        shown.read_with(vcx, |v, _| v.session().is_some())
            && w.read_with(vcx, |w, cx| w.ready_to_lock(cx))
    });
    (view, vcx)
}

fn settle_visual(cx: &mut gpui::VisualTestContext) {
    for _ in 0..30 {
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn shown(view: &gpui::Entity<RootView>, cx: &mut gpui::VisualTestContext) -> String {
    view.read_with(cx, |v, cx| {
        v.session().unwrap().read(cx).state().workspace.id.0.clone()
    })
}

/// Draws the frame the confirmation was created in, then clicks its button.
fn answer(cx: &mut gpui::VisualTestContext, confirm: bool) {
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let id = if confirm {
        "confirm-ok"
    } else {
        "confirm-cancel"
    };
    let b = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"));
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
async fn window_follows_the_active_workspace(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let (view, cx) = view(cx, &e);
    assert_eq!(shown(&view, cx), "w1");
    let ws = cx.update(|_, cx| cx.global::<WorkspacesHandle>().0.clone());
    ws.update(cx, |w, cx| w.activate(&key("w3"), cx));
    settle_visual(cx);
    assert_eq!(shown(&view, cx), "w3");
}

#[gpui::test]
async fn remove_asks_first_and_cancel_removes_nothing(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let (view, cx) = view(cx, &e);
    view.update_in(cx, |v, window, cx| v.remove_workspace(window, cx));
    cx.run_until_parked();
    let dialog = view
        .read_with(cx, |v, cx| {
            v.app_confirm_dialog()
                .map(|d| (d.read(cx).is_danger(), d.read(cx).title().to_string()))
        })
        .expect("a confirmation is shown");
    assert!(dialog.0, "the confirm button is the danger one");
    assert!(dialog.1.contains("Remove"), "asks about the workspace");
    answer(cx, false);
    settle_visual(cx);
    assert_eq!(e.registry.accounts().len(), 3);
    assert!(e.sqlite.path(&key("w1")).exists());
}

#[gpui::test]
async fn confirmed_remove_deletes_and_shows_the_next_workspace(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let (view, cx) = view(cx, &e);
    view.update_in(cx, |v, window, cx| v.remove_workspace(window, cx));
    cx.run_until_parked();
    // Remove stays off until the workspace's name is typed (it opens in
    // the field).
    answer(cx, true);
    assert!(e.sqlite.path(&key("w1")).exists(), "nothing removed yet");
    let name = cx.update(|_, cx| {
        let w = cx.global::<WorkspacesHandle>().0.read(cx);
        w.accounts()
            .iter()
            .find(|a| a.key.id.0 == "w1")
            .map(|a| a.name.to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "w1".into())
    });
    cx.simulate_input(&name);
    cx.run_until_parked();
    answer(cx, true);
    // The database, its key and the media cache go on the store's threads.
    let (v, gone) = (view.clone(), e.sqlite.path(&key("w1")));
    settle_visual_until(cx, move |cx| {
        !gone.exists()
            && v.read_with(cx, |v, cx| {
                v.session()
                    .is_some_and(|s| s.read(cx).state().workspace.id.0 == "w2")
            })
    });
    assert!(!e.sqlite.path(&key("w1")).exists());
    assert!(e.sqlite.path(&key("w2")).exists());
    assert_eq!(shown(&view, cx), "w2");
}

/// The open confirmation's checklist labels.
fn rows(view: &gpui::Entity<RootView>, cx: &mut gpui::VisualTestContext) -> Vec<String> {
    view.read_with(cx, |v, cx| {
        v.app_confirm_dialog()
            .expect("a confirmation is shown")
            .read(cx)
            .row_labels()
    })
}

#[gpui::test]
async fn remove_lists_the_draft_and_scheduled_counts(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let (view, cx) = view(cx, &e);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    settle_visual_until(cx, {
        let s = session.clone();
        move |cx| s.read_with(cx, |s, _| s.unsent_counts().is_some())
    });
    session.update(cx, |s, cx| {
        for c in ["C1", "C2"] {
            let key = domain::DraftKey {
                conversation: domain::test_support::cid(c),
                thread: None,
            };
            s.set_draft(key, "not sent yet", cx);
        }
        // With a file the schedule stays on this device.
        let file = domain::Upload {
            source: domain::UploadSource::Path("/tmp/parla-test-report.pdf".into()),
            name: "report.pdf".into(),
            mime: "application/pdf".into(),
            size: 10,
            filetype: None,
            clip: None,
        };
        s.schedule(
            domain::test_support::cid("C1"),
            None,
            "later".into(),
            vec![file],
            i64::from(u32::MAX),
            cx,
        );
    });
    cx.run_until_parked();
    view.update_in(cx, |v, window, cx| v.remove_workspace(window, cx));
    cx.run_until_parked();
    let rows = rows(&view, cx);
    assert!(
        rows.iter()
            .any(|r| r.contains("2 drafts") && r.contains("1 scheduled message")),
        "{rows:?}"
    );
}

const UNKNOWN_DRAFTS: &str = "Its drafts and queued messages that were not sent";

fn assert_no_counts(view: &gpui::Entity<RootView>, cx: &mut gpui::VisualTestContext) {
    view.update_in(cx, |v, window, cx| v.remove_workspace(window, cx));
    cx.run_until_parked();
    let rows = rows(view, cx);
    assert!(rows.iter().any(|r| r == UNKNOWN_DRAFTS), "{rows:?}");
}

/// A cache that did not open may still hold drafts and scheduled messages: no
/// count until Try again has read them.
#[gpui::test]
async fn remove_counts_nothing_until_an_unopened_store_is_read(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    // A directory where the database belongs: the open fails.
    let path = e.sqlite.path(e.providers[0].workspace());
    std::fs::create_dir_all(&path).unwrap();
    let (view, cx) = view(cx, &e);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    settle_visual_until(cx, {
        let s = session.clone();
        move |cx| {
            s.read_with(cx, |s, _| {
                s.store_health() == StoreHealth::Unavailable && s.local_schedules_loaded()
            })
        }
    });
    settle_visual(cx);
    assert_no_counts(&view, cx);
    answer(cx, false);

    std::fs::remove_dir(&path).unwrap();
    session.update(cx, |s, cx| s.retry_store(cx));
    settle_visual_until(cx, {
        let s = session.clone();
        move |cx| s.read_with(cx, |s, _| s.unsent_counts().is_some())
    });
    view.update_in(cx, |v, window, cx| v.remove_workspace(window, cx));
    cx.run_until_parked();
    let rows = rows(&view, cx);
    assert!(rows.iter().any(|r| r.contains("0 drafts")), "{rows:?}");
}

/// A view whose sessions use `st` directly, with no encrypted cache.
fn view_without_cache<'a>(
    cx: &'a mut TestAppContext,
    e: &Env,
    st: Arc<GateStore>,
) -> (gpui::Entity<RootView>, &'a mut gpui::VisualTestContext) {
    cx.update(|cx| {
        cx.remove_global::<SqliteHandle>();
    });
    view_with(cx, e, st)
}

#[gpui::test]
async fn remove_counts_nothing_after_a_failed_drafts_read(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let st = GateStore::new();
    st.fail_drafts.store(true, Ordering::SeqCst);
    let (view, cx) = view_without_cache(cx, &e, st);
    settle_visual(cx);
    assert_no_counts(&view, cx);
}

#[gpui::test]
async fn remove_counts_nothing_after_a_failed_schedules_read(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let st = GateStore::new();
    st.fail_schedules.store(true, Ordering::SeqCst);
    let (view, cx) = view_without_cache(cx, &e, st);
    settle_visual(cx);
    assert_no_counts(&view, cx);
}

#[gpui::test]
async fn remove_counts_nothing_while_schedules_are_being_read(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let st = GateStore::new();
    let (open, gate) = futures::channel::oneshot::channel();
    *st.schedules_gate.lock().unwrap() = Some(gate);
    let (view, cx) = view_without_cache(cx, &e, st);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    settle_visual_until(cx, {
        let s = session.clone();
        move |cx| s.read_with(cx, |s, _| s.local_schedules_loaded())
    });
    assert_no_counts(&view, cx);
    answer(cx, false);

    open.send(()).unwrap();
    settle_visual_until(cx, {
        let s = session.clone();
        move |cx| s.read_with(cx, |s, _| s.unsent_counts().is_some())
    });
}

#[gpui::test]
async fn delete_all_lists_the_workspace_count_and_the_ai_index(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let (view, cx) = view(cx, &e);
    view.update_in(cx, |v, window, cx| v.delete_all_data(window, cx));
    cx.run_until_parked();
    let rows = rows(&view, cx);
    assert!(rows.iter().any(|r| r.contains("3 workspaces")), "{rows:?}");
    assert!(rows.iter().any(|r| r == "AI search index"), "{rows:?}");
}

/// Counts quit requests instead of quitting the test app.
fn count_quits(cx: &mut gpui::VisualTestContext) -> std::rc::Rc<std::cell::Cell<u32>> {
    let n = std::rc::Rc::new(std::cell::Cell::new(0));
    let seen = n.clone();
    cx.update(|_, cx| {
        cx.set_global(parla::removal::QuitHook(std::rc::Rc::new(move |_| {
            seen.set(seen.get() + 1)
        })))
    });
    n
}

#[gpui::test]
async fn delete_all_keeps_settings_and_quits(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let (view, cx) = view(cx, &e);
    let quits = count_quits(cx);
    view.update_in(cx, |v, window, cx| v.delete_all_data(window, cx));
    cx.run_until_parked();
    answer(cx, true);
    let (q, data) = (quits.clone(), e.data.clone());
    settle_visual_until(cx, move |_| !data.exists() && q.get() == 1);
    assert!(!e.data.exists());
    assert!(e.config.join("settings.json").exists(), "unticked: kept");
    assert_eq!(quits.get(), 1, "Remove and quit quits");
    view.read_with(cx, |v, _| assert_eq!(v.phase(), &Phase::NoAccounts));
}

/// Ticking "Settings, keymap and your themes" removes them too.
#[gpui::test]
async fn delete_all_ticked_settings_row_removes_settings(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let (view, cx) = view(cx, &e);
    let quits = count_quits(cx);
    view.update_in(cx, |v, window, cx| v.delete_all_data(window, cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let row = cx
        .debug_bounds("confirm-checklist-4")
        .expect("the settings row");
    cx.simulate_click(row.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    answer(cx, true);
    let (q, settings) = (quits.clone(), e.config.join("settings.json"));
    settle_visual_until(cx, move |_| !settings.exists() && q.get() == 1);
    assert!(!e.config.join("settings.json").exists(), "ticked: removed");
    assert_eq!(quits.get(), 1);
}

/// Cancel removes nothing and does not quit.
#[gpui::test]
async fn delete_all_cancel_keeps_everything(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let (view, cx) = view(cx, &e);
    let quits = count_quits(cx);
    view.update_in(cx, |v, window, cx| v.delete_all_data(window, cx));
    cx.run_until_parked();
    answer(cx, false);
    settle_visual(cx);
    assert!(e.data.exists());
    assert_eq!(quits.get(), 0);
}

/// The shown `D1` of `w1` with its counts read, so the dialog states a number.
fn shown_d1<'a>(
    cx: &'a mut TestAppContext,
    e: &Env,
) -> (gpui::Entity<RootView>, &'a mut gpui::VisualTestContext) {
    let (view, cx) = view(cx, e);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(domain::test_support::cid("D1"), cx));
    settle_visual_until(cx, {
        let v = view.clone();
        move |cx| {
            session.read_with(cx, |s, _| s.unsent_counts().is_some())
                && v.read_with(cx, |v, cx| v.composer(cx).is_some())
        }
    });
    (view, cx)
}

type ComposerHandle = gpui::Entity<components::Composer<parla::session::WorkspaceSession>>;

fn type_in(composer: &ComposerHandle, text: &str, cx: &mut gpui::VisualTestContext) {
    composer.update(cx, |c, cx| c.set_text(text.into(), cx));
    cx.run_until_parked();
}

/// Opens the dialog, expects `count` in its drafts row, cancels and expects
/// `composer` to still hold `text`.
fn assert_counted(
    view: &gpui::Entity<RootView>,
    composer: &ComposerHandle,
    count: &str,
    text: &str,
    cx: &mut gpui::VisualTestContext,
) {
    view.update_in(cx, |v, window, cx| v.remove_workspace(window, cx));
    cx.run_until_parked();
    let rows = rows(view, cx);
    assert!(rows.iter().any(|r| r.contains(count)), "{rows:?}");
    answer(cx, false);
    assert_eq!(composer.read_with(cx, |c, cx| c.text(cx).to_string()), text);
}

fn main_composer(
    view: &gpui::Entity<RootView>,
    cx: &mut gpui::VisualTestContext,
) -> ComposerHandle {
    view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone())
}

#[gpui::test]
async fn remove_counts_the_text_in_the_open_composer(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let (view, cx) = shown_d1(cx, &e);
    let composer = main_composer(&view, cx);
    type_in(&composer, "half a message", cx);
    assert_counted(&view, &composer, "1 draft,", "half a message", cx);
}

#[gpui::test]
async fn remove_counts_no_draft_for_an_empty_composer(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let (view, cx) = shown_d1(cx, &e);
    let composer = main_composer(&view, cx);
    assert_counted(&view, &composer, "0 drafts", "", cx);
}

#[gpui::test]
async fn remove_counts_the_text_in_a_thread_composer(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let (view, cx) = shown_d1(cx, &e);
    let root = domain::MessageId {
        conversation: domain::test_support::cid("D1"),
        ts: domain::test_support::ts("1.000000"),
    };
    view.update_in(cx, |v, window, cx| v.open_thread_panel(root, window, cx));
    cx.run_until_parked();
    let panel = view.read_with(cx, |v, cx| v.thread_panel(cx).cloned().unwrap());
    let composer = panel.read_with(cx, |p, _| p.composer().clone());
    type_in(&composer, "half a reply", cx);
    assert_counted(&view, &composer, "1 draft,", "half a reply", cx);
}

/// The draft waits while a message is edited: it is still a draft.
#[gpui::test]
async fn remove_counts_a_draft_waiting_behind_an_edit(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let (view, cx) = shown_d1(cx, &e);
    let composer = main_composer(&view, cx);
    type_in(&composer, "half a message", cx);
    composer.update(cx, |c, cx| {
        c.handle_timeline_event(
            &components::TimelineEvent::EditRequested {
                id: domain::MessageId {
                    conversation: domain::test_support::cid("D1"),
                    ts: domain::test_support::ts("1.000000"),
                },
                text: "the message".into(),
            },
            cx,
        )
    });
    cx.run_until_parked();
    assert_counted(&view, &composer, "1 draft,", "the message", cx);
}

/// The main window shows the same conversation with an empty composer, which
/// must not delete what the pop-out holds.
#[gpui::test]
async fn remove_counts_the_text_in_a_popout_composer(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let (view, cx) = shown_d1(cx, &e);
    let d1 = domain::test_support::cid("D1");
    cx.update(|_, cx| parla::popout::open_conversation(key("w1"), d1.clone(), cx));
    cx.run_until_parked();
    let draft = domain::DraftKey {
        conversation: d1,
        thread: None,
    };
    let composer = cx
        .update(|_, cx| parla::popout::composers_for(&key("w1"), &draft, cx))
        .pop()
        .expect("popout composer");
    type_in(&composer, "typed in the pop-out", cx);
    assert_counted(&view, &composer, "1 draft,", "typed in the pop-out", cx);
}

fn d1_draft(thread: bool) -> domain::DraftKey {
    domain::DraftKey {
        conversation: domain::test_support::cid("D1"),
        thread: thread.then(|| domain::test_support::ts("1.000000")),
    }
}

fn stored(view: &gpui::Entity<RootView>, thread: bool, cx: &mut gpui::VisualTestContext) -> String {
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.read_with(cx, |s, _| {
        s.draft(&d1_draft(thread))
            .map(|d| d.text.to_string())
            .unwrap_or_default()
    })
}

/// Types in the pop-out of `D1`, or of its thread, and closes it: the draft is
/// stored while the main window's composer for it stays empty.
fn leave_a_popout_draft(thread: bool, text: &str, cx: &mut gpui::VisualTestContext) {
    cx.update(|_, cx| {
        let d1 = domain::test_support::cid("D1");
        if thread {
            let root = domain::test_support::ts("1.000000");
            parla::popout::open_thread(key("w1"), d1, root, cx);
        } else {
            parla::popout::open_conversation(key("w1"), d1, cx);
        }
    });
    cx.run_until_parked();
    let composer = cx
        .update(|_, cx| parla::popout::composers_for(&key("w1"), &d1_draft(thread), cx))
        .pop()
        .expect("popout composer");
    type_in(&composer, text, cx);
    cx.update(|_, cx| {
        for window in cx.windows() {
            if let Some(popout) = window.downcast::<parla::popout::PopoutView>() {
                popout
                    .update(cx, |_, window, _| window.remove_window())
                    .unwrap();
            }
        }
    });
    cx.run_until_parked();
}

/// Opening the dialog and cancelling it must change no draft.
fn assert_counted_and_kept(
    view: &gpui::Entity<RootView>,
    thread: bool,
    text: &str,
    cx: &mut gpui::VisualTestContext,
) {
    view.update_in(cx, |v, window, cx| v.remove_workspace(window, cx));
    cx.run_until_parked();
    let rows = rows(view, cx);
    assert!(rows.iter().any(|r| r.contains("1 draft,")), "{rows:?}");
    answer(cx, false);
    assert_eq!(stored(view, thread, cx), text);
}

#[gpui::test]
async fn remove_keeps_the_draft_a_closed_popout_left(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let (view, cx) = shown_d1(cx, &e);
    leave_a_popout_draft(false, "left by the pop-out", cx);
    assert_eq!(stored(&view, false, cx), "left by the pop-out");
    assert_counted_and_kept(&view, false, "left by the pop-out", cx);
}

#[gpui::test]
async fn remove_keeps_the_draft_a_closed_thread_popout_left(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let (view, cx) = shown_d1(cx, &e);
    let root = domain::MessageId {
        conversation: domain::test_support::cid("D1"),
        ts: domain::test_support::ts("1.000000"),
    };
    view.update_in(cx, |v, window, cx| v.open_thread_panel(root, window, cx));
    cx.run_until_parked();
    leave_a_popout_draft(true, "left by the thread pop-out", cx);
    assert_eq!(stored(&view, true, cx), "left by the thread pop-out");
    assert_counted_and_kept(&view, true, "left by the thread pop-out", cx);
}

#[gpui::test]
async fn remove_keeps_a_stored_draft_newer_than_the_composer(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let (view, cx) = shown_d1(cx, &e);
    let composer = main_composer(&view, cx);
    type_in(&composer, "older", cx);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.set_draft(d1_draft(false), "newer", cx));
    cx.run_until_parked();
    assert_counted_and_kept(&view, false, "newer", cx);
}

/// Confirms the removal of the workspace on show by typing its name.
fn confirm_removal(view: &gpui::Entity<RootView>, name: &str, cx: &mut gpui::VisualTestContext) {
    view.update_in(cx, |v, window, cx| v.remove_workspace(window, cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.simulate_input(name);
    cx.run_until_parked();
    answer(cx, true);
}

/// The keychain refuses to delete the sign-in of the only workspace: the error
/// is shown, the workspace is back (not the welcome screen), and removing it
/// again works.
#[gpui::test]
async fn a_refused_removal_of_the_only_workspace_shows_it_again(cx: &mut TestAppContext) {
    use std::sync::atomic::AtomicBool;
    let provider = Arc::new(domain::test_support::FakeProvider::new(
        "w1",
        domain::test_support::uid("u1"),
    ));
    provider.add_member(domain::test_support::member("u1", "Me"));
    let mut e = env_with(cx, "{}", vec![provider]);
    e.registry
        .add_sign_in(std::rc::Rc::new(crate::sign_in::FakeSignIn {
            key: key("w1"),
            signed_in: Arc::new(AtomicBool::new(true)),
            expired: Arc::new(AtomicBool::new(false)),
            runs: Default::default(),
            outs: Default::default(),
        }));
    let (view, cx) = view(cx, &e);
    let db = e.sqlite.path(&key("w1"));
    e.refusals.refuse(key("w1"));
    confirm_removal(&view, "w1", cx);
    settle_visual_until(cx, |cx| {
        cx.update(|_, cx| toast_keys(cx).iter().any(|k| k == "shell-removal-failed"))
    });
    settle_visual(cx);
    assert!(db.exists(), "its data stays");
    assert_eq!(e.registry.accounts().len(), 1);
    view.read_with(cx, |v, _| {
        assert_eq!(v.phase(), &Phase::Ready);
        assert!(v.sign_in_screen().is_none() && v.onboarding().is_none());
    });
    assert_eq!(shown(&view, cx), "w1");

    e.refusals.allow(&key("w1"));
    confirm_removal(&view, "w1", cx);
    let gone = db.clone();
    settle_visual_until(cx, move |_| !gone.exists());
    settle_visual(cx);
    assert!(e.registry.accounts().is_empty());
    view.read_with(cx, |v, _| assert_eq!(v.phase(), &Phase::NoAccounts));
}
