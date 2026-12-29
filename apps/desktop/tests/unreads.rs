//! Sidebar unreads, mark unread and draft markers on the session, and the
//! composer drafts kept by the main window.

use std::sync::Arc;

use components::{ClosePanel, SidebarSource as _};
use domain::test_support::{Call, FakeFactory, FakeProvider, cid, conv, member, msg, ts, uid};
use domain::{DraftKey, MessageId};
use gpui::{AppContext as _, Focusable as _, TestAppContext};
use parla::actions::RebuildCache;
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use parla::session::{StoreHealth, WorkspaceSession};
use settings::ConfigPaths;
use store::{MemoryStore, Store};
use store_sqlite::{KeySource as _, MemoryKeySource, SqliteConfig, SqliteStore};

fn init(cx: &mut TestAppContext) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        // Tests never depend on the OS language.
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    dir
}

fn provider() -> Arc<FakeProvider> {
    let p = Arc::new(FakeProvider::new("w1", uid("u1")));
    p.add_conversation(conv("C1", "general"));
    p.add_conversation(conv("C2", "random"));
    p.add_member(member("u1", "Me"));
    p.add_member(member("u2", "Other"));
    p.add_message(msg("C1", "1.000000", "one"));
    p.add_message(msg("C1", "2.000000", "two"));
    p.add_message(msg("C2", "1.000000", "other"));
    p
}

fn key(c: &str) -> DraftKey {
    DraftKey {
        conversation: cid(c),
        thread: None,
    }
}

fn store() -> Arc<dyn Store> {
    Arc::new(MemoryStore::default())
}

#[gpui::test]
async fn draft_marker_in_sidebar_rows(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let p = provider();
    let s = cx.new(|cx| WorkspaceSession::new(p, store(), cx));
    cx.run_until_parked();
    s.update(cx, |s, cx| s.set_draft(key("C2"), "wip", cx));
    let rows = s.read_with(cx, |s, cx| s.rows(cx));
    let marked: Vec<_> = rows
        .iter()
        .filter_map(|r| match r {
            components::SidebarRow::Conversation {
                id, draft: true, ..
            } => Some(id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(marked, vec![cid("C2")]);
    s.update(cx, |s, cx| s.set_draft(key("C2"), "  ", cx));
    let rows = s.read_with(cx, |s, cx| s.rows(cx));
    assert!(
        rows.iter()
            .all(|r| !matches!(r, components::SidebarRow::Conversation { draft: true, .. }))
    );
}

#[gpui::test]
async fn mark_unread_moves_the_marker_on_the_provider(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let p = provider();
    let s = cx.new(|cx| WorkspaceSession::new(p.clone(), store(), cx));
    cx.run_until_parked();
    s.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    s.update(cx, |s, cx| {
        s.mark_unread(
            MessageId {
                conversation: cid("C1"),
                ts: ts("2.000000"),
            },
            cx,
        )
    });
    cx.run_until_parked();
    assert!(
        p.calls().iter().any(|c| matches!(
            c,
            Call::MarkRead { conversation, ts: t } if *conversation == cid("C1") && *t == ts("1.000000")
        )),
        "{:?}",
        p.calls()
    );
    assert!(s.read_with(cx, |s, _| s.state().conversations[&cid("C1")].unread));
}

async fn ready_view(
    cx: &mut TestAppContext,
    p: Arc<FakeProvider>,
    st: Arc<dyn Store>,
) -> (gpui::Entity<RootView>, &mut gpui::VisualTestContext) {
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p));
    let (view, vcx) = cx.add_window_view(|window, cx| RootView::new(&registry, st, window, cx));
    vcx.run_until_parked();
    (view, vcx)
}

#[gpui::test]
async fn composer_draft_saved_on_switch_and_restored(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = ready_view(cx, provider(), store()).await;
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
    composer.update(cx, |c, cx| c.set_text("half a thought".into(), cx));
    session.update(cx, |s, cx| s.open(cid("C2"), cx));
    cx.run_until_parked();
    assert_eq!(
        session.read_with(cx, |s, _| s.draft(&key("C1")).map(|d| d.text.to_string())),
        Some("half a thought".to_string())
    );
    assert_eq!(composer.read_with(cx, |c, cx| c.text(cx).to_string()), "");
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    assert_eq!(
        composer.read_with(cx, |c, cx| c.text(cx).to_string()),
        "half a thought"
    );
}

#[gpui::test]
async fn quit_flushes_the_open_drafts(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let st = Arc::new(MemoryStore::default());
    let (view, cx) = ready_view(cx, provider(), st.clone()).await;
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
    composer.update(cx, |c, cx| c.set_text("typed".into(), cx));
    let task = view.update(cx, |v, cx| v.save_drafts(cx));
    task.await;
    let ws = session.read_with(cx, |s, _| s.state().workspace.clone());
    let saved = st.drafts(&ws).await.unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(&*saved[0].1.text, "typed");
}

#[gpui::test]
async fn thread_draft_saved_on_close_and_restored(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = ready_view(cx, provider(), store()).await;
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    let root = MessageId {
        conversation: cid("C1"),
        ts: ts("1.000000"),
    };
    view.update_in(cx, |v, window, cx| {
        v.open_thread_panel(root.clone(), window, cx)
    });
    cx.run_until_parked();
    let panel = view.read_with(cx, |v, cx| v.thread_panel(cx).unwrap().clone());
    let composer = panel.read_with(cx, |p, _| p.composer().clone());
    composer.update(cx, |c, cx| c.set_text("reply wip".into(), cx));
    cx.dispatch_action(ClosePanel);
    cx.run_until_parked();
    let tkey = DraftKey {
        conversation: cid("C1"),
        thread: Some(ts("1.000000")),
    };
    assert_eq!(
        session.read_with(cx, |s, _| s.draft(&tkey).map(|d| d.text.to_string())),
        Some("reply wip".to_string())
    );
    view.update_in(cx, |v, window, cx| {
        v.open_thread_panel(root.clone(), window, cx)
    });
    cx.run_until_parked();
    let panel = view.read_with(cx, |v, cx| v.thread_panel(cx).unwrap().clone());
    let composer = panel.read_with(cx, |p, _| p.composer().clone());
    assert_eq!(
        composer.read_with(cx, |c, cx| c.text(cx).to_string()),
        "reply wip"
    );
}

/// Closes the store when the test ends. gpui keeps a test's entities (and so
/// their store clones) alive to process exit, and SQLCipher's `atexit` hook
/// frees its crypto state under a still-running store thread (SIGSEGV).
struct Shutdown(SqliteStore);

impl Drop for Shutdown {
    fn drop(&mut self) {
        self.0.shutdown();
    }
}

fn sqlite(dir: &std::path::Path, keys: &Arc<MemoryKeySource>) -> SqliteStore {
    SqliteStore::start(
        SqliteConfig {
            dir: dir.to_path_buf(),
            cache_mb: 8,
        },
        keys.clone(),
    )
}

fn settle_until(
    cx: &mut gpui::VisualTestContext,
    mut done: impl FnMut(&mut gpui::VisualTestContext) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while std::time::Instant::now() < deadline {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("condition not reached");
}

#[gpui::test]
async fn rebuild_cache_action_rebuilds_an_unreadable_store(cx: &mut TestAppContext) {
    let _dir = init(cx);
    cx.executor().allow_parking();
    let data = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryKeySource::default());
    let ws = settings::WorkspaceKey::new("fake", "w1");
    // A first launch creates the file under the first key, then the key is lost.
    let db = sqlite(data.path(), &keys);
    futures::executor::block_on(db.open(&ws, Arc::new(domain::NoExtCodec))).unwrap();
    futures::executor::block_on(db.close(&ws)).unwrap();
    drop(db);
    futures::executor::block_on(keys.replace(&store_sqlite::DbId::Workspace(ws.clone()))).unwrap();

    let db = sqlite(data.path(), &keys);
    let _shutdown = Shutdown(db.clone());
    cx.update(|cx| cx.set_global(parla::root_view::SqliteHandle(db.clone())));
    let (view, cx) = ready_view(cx, provider(), Arc::new(db) as Arc<dyn Store>).await;
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    settle_until(cx, |cx| {
        session.read_with(cx, |s, _| s.store_health() == StoreHealth::Unreadable)
    });
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    cx.dispatch_action(RebuildCache);
    settle_until(cx, |cx| {
        session.read_with(cx, |s, _| s.store_health() == StoreHealth::Ok)
    });
}

/// "Clear cache" deletes the stored drafts, not the text on screen: that is
/// stored again when the conversation is left.
#[gpui::test]
async fn clear_cache_keeps_the_draft_on_screen(cx: &mut TestAppContext) {
    let _dir = init(cx);
    cx.executor().allow_parking();
    let data = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryKeySource::default());
    let db = sqlite(data.path(), &keys);
    let _shutdown = Shutdown(db.clone());
    cx.update(|cx| cx.set_global(parla::root_view::SqliteHandle(db.clone())));
    let (view, cx) = ready_view(cx, provider(), Arc::new(db) as Arc<dyn Store>).await;
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    settle_until(cx, |cx| {
        session.read_with(cx, |s, _| s.store_health() == StoreHealth::Ok)
    });
    session.update(cx, |s, cx| {
        s.set_draft(key("C1"), "half a thought", cx);
        s.open(cid("C1"), cx);
    });
    cx.run_until_parked();
    let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
    let shown =
        |cx: &mut gpui::VisualTestContext| composer.read_with(cx, |c, cx| c.text(cx).to_string());
    assert_eq!(shown(cx), "half a thought");
    session.update(cx, |s, cx| s.clear_cache(cx));
    settle_until(cx, |cx| {
        session.read_with(cx, |s, _| s.draft(&key("C1")).is_none())
    });
    cx.run_until_parked();
    assert_eq!(shown(cx), "half a thought");
    session.update(cx, |s, cx| s.open(cid("C2"), cx));
    cx.run_until_parked();
    assert_eq!(
        session.read_with(cx, |s, _| s.draft(&key("C1")).map(|d| d.text.to_string())),
        Some("half a thought".to_string()),
        "the text left on screen was dropped"
    );
}

#[gpui::test]
async fn next_unread_opens_from_anywhere(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = ready_view(cx, provider(), store()).await;
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    session.update(cx, |s, cx| {
        s.mark_unread(
            MessageId {
                conversation: cid("C1"),
                ts: ts("2.000000"),
            },
            cx,
        )
    });
    session.update(cx, |s, cx| s.open(cid("C2"), cx));
    cx.run_until_parked();
    cx.dispatch_action(components::NextUnread);
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |v, cx| v.shown_conversation(cx).cloned()),
        Some(cid("C1"))
    );
}

#[gpui::test]
async fn read_marker_requests_of_one_conversation_go_out_one_at_a_time(cx: &mut TestAppContext) {
    use domain::test_support::Op;
    let _dir = init(cx);
    let p = provider();
    p.add_message(msg("C1", "3.000000", "three"));
    let s = cx.new(|cx| WorkspaceSession::new(p.clone(), store(), cx));
    cx.run_until_parked();
    s.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    let unread_at = |c: &str, t: &str| MessageId {
        conversation: cid(c),
        ts: ts(t),
    };
    let marks = |p: &FakeProvider, c: &str| -> Vec<_> {
        p.calls()
            .into_iter()
            .filter_map(|k| match k {
                Call::MarkRead { conversation, ts } if conversation == cid(c) => Some(ts),
                _ => None,
            })
            .collect()
    };
    let before = marks(&p, "C1").len();
    p.hold(Op::MarkRead);
    s.update(cx, |s, cx| s.mark_unread(unread_at("C1", "3.000000"), cx));
    cx.run_until_parked();
    s.update(cx, |s, cx| s.mark_unread(unread_at("C1", "2.000000"), cx));
    s.update(cx, |s, cx| s.mark_unread(unread_at("C1", "1.000000"), cx));
    cx.run_until_parked();
    assert_eq!(marks(&p, "C1").len(), before + 1, "{:?}", p.calls());
    // Another conversation is not blocked by the held one.
    s.update(cx, |s, cx| s.mark_unread(unread_at("C2", "1.000000"), cx));
    cx.run_until_parked();
    assert_eq!(marks(&p, "C2").len(), 1);
    p.release();
    cx.run_until_parked();
    let c1 = marks(&p, "C1");
    assert_eq!(c1.len(), before + 2, "{c1:?}");
    assert_eq!(c1.last().unwrap(), &ts("1.000000").just_before());
}

fn c1_counts(last_read: &str, unread: bool) -> Vec<domain::ConversationCounts> {
    vec![domain::ConversationCounts {
        conversation: cid("C1"),
        latest: Some(ts("2.000000")),
        last_read: Some(ts(last_read)),
        unread,
        mentions: 0,
        thread_mentions: 0,
    }]
}

/// Opens C1 and looks at its bottom: Parla marks it read up to its newest.
fn read_c1(s: &gpui::Entity<WorkspaceSession>, cx: &mut TestAppContext) {
    s.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    s.update(cx, |s, cx| s.focus(cid("C1"), true, true, cx));
}

fn c1_unread(s: &gpui::Entity<WorkspaceSession>, cx: &mut TestAppContext) -> (bool, String) {
    s.read_with(cx, |s, _| {
        let c = &s.state().conversations[&cid("C1")];
        (
            c.unread,
            c.last_read
                .as_ref()
                .map(|t| t.0.to_string())
                .unwrap_or_default(),
        )
    })
}

/// A read the provider refused never reached the server: the counts after the
/// next reconnect win, as the official client shows them.
#[gpui::test]
async fn a_failed_mark_read_gives_way_to_the_next_counts(cx: &mut TestAppContext) {
    use domain::ProviderError;
    use domain::ProviderEvent;
    use domain::test_support::Op;
    let _dir = init(cx);
    let p = provider();
    p.set_counts(c1_counts("1.000000", true));
    let s = cx.new(|cx| WorkspaceSession::new(p.clone(), store(), cx));
    cx.run_until_parked();
    p.fail_next(Op::MarkRead, ProviderError::Network("down".into()));
    read_c1(&s, cx);
    cx.run_until_parked();
    assert_eq!(c1_unread(&s, cx), (false, "2.000000".into()));
    p.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    assert_eq!(c1_unread(&s, cx), (true, "1.000000".into()));
}

/// A read that is still on its way keeps the conversation read against a
/// snapshot that does not know it yet.
#[gpui::test]
async fn a_mark_read_on_its_way_outlives_an_older_snapshot(cx: &mut TestAppContext) {
    use domain::ProviderEvent;
    use domain::test_support::Op;
    let _dir = init(cx);
    let p = provider();
    p.set_counts(c1_counts("1.000000", true));
    let s = cx.new(|cx| WorkspaceSession::new(p.clone(), store(), cx));
    cx.run_until_parked();
    p.hold(Op::MarkRead);
    read_c1(&s, cx);
    cx.run_until_parked();
    p.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    assert_eq!(c1_unread(&s, cx), (false, "2.000000".into()));
    p.release();
    cx.run_until_parked();
}

async fn two_unread_view(
    cx: &mut TestAppContext,
) -> (
    gpui::Entity<RootView>,
    gpui::Entity<WorkspaceSession>,
    Arc<FakeProvider>,
    &mut gpui::VisualTestContext,
) {
    let p = provider();
    let (view, cx) = ready_view(cx, p.clone(), store()).await;
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    (view, session, p, cx)
}

fn mark_unread(
    session: &gpui::Entity<WorkspaceSession>,
    cx: &mut gpui::VisualTestContext,
    c: &str,
) {
    session.update(cx, |s, cx| {
        s.mark_unread(
            MessageId {
                conversation: cid(c),
                ts: ts("2.000000"),
            },
            cx,
        )
    });
    cx.run_until_parked();
}

fn mark_reads(p: &FakeProvider, c: &str) -> usize {
    p.calls()
        .into_iter()
        .filter(|k| matches!(k, Call::MarkRead { conversation, .. } if *conversation == cid(c)))
        .count()
}

fn focus_composer(view: &gpui::Entity<RootView>, cx: &mut gpui::VisualTestContext) {
    let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
    cx.update(|w, cx| w.focus(&composer.read(cx).focus_handle(cx), cx));
    cx.run_until_parked();
}

#[gpui::test]
async fn prev_unread_and_conversation_steps_work_from_anywhere(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, session, _p, cx) = two_unread_view(cx).await;
    mark_unread(&session, cx, "C2");
    let shown = |cx: &mut gpui::VisualTestContext| {
        view.read_with(cx, |v, cx| v.shown_conversation(cx).cloned())
    };
    assert_eq!(shown(cx), Some(cid("C1")));
    cx.dispatch_action(components::PrevUnread);
    cx.run_until_parked();
    assert_eq!(shown(cx), Some(cid("C2")));
    cx.dispatch_action(components::NextConversation);
    cx.run_until_parked();
    assert_eq!(shown(cx), Some(cid("C1")));
    cx.dispatch_action(components::PrevConversation);
    cx.run_until_parked();
    assert_eq!(shown(cx), Some(cid("C2")));
}

#[gpui::test]
async fn escape_in_the_composer_marks_an_unread_conversation_read(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, session, p, cx) = two_unread_view(cx).await;
    mark_unread(&session, cx, "C1");
    assert!(session.read_with(cx, |s, _| s.state().conversations[&cid("C1")].unread));
    focus_composer(&view, cx);
    let before = mark_reads(&p, "C1");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!session.read_with(cx, |s, _| s.state().conversations[&cid("C1")].unread));
    assert!(mark_reads(&p, "C1") > before);
}

#[gpui::test]
async fn escape_on_a_read_conversation_marks_nothing(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, _session, p, cx) = two_unread_view(cx).await;
    focus_composer(&view, cx);
    let before = mark_reads(&p, "C1");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(mark_reads(&p, "C1"), before);
}

#[gpui::test]
async fn escape_with_the_thread_panel_open_closes_it_and_marks_nothing(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, session, p, cx) = two_unread_view(cx).await;
    mark_unread(&session, cx, "C1");
    let root = MessageId {
        conversation: cid("C1"),
        ts: ts("1.000000"),
    };
    view.update_in(cx, |v, window, cx| v.open_thread_panel(root, window, cx));
    cx.run_until_parked();
    let panel = view.read_with(cx, |v, cx| v.thread_panel(cx).unwrap().clone());
    cx.update(|w, cx| w.focus(&panel.read(cx).composer().read(cx).focus_handle(cx), cx));
    let before = mark_reads(&p, "C1");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, cx| v.thread_panel(cx).is_none()));
    assert_eq!(mark_reads(&p, "C1"), before);
    assert!(session.read_with(cx, |s, _| s.state().conversations[&cid("C1")].unread));
}

#[gpui::test]
async fn shift_escape_asks_before_marking_everything_read(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, session, p, cx) = two_unread_view(cx).await;
    mark_unread(&session, cx, "C2");
    focus_composer(&view, cx);
    let before = mark_reads(&p, "C2");
    cx.simulate_keystrokes("shift-escape");
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |v, _| v.aggregate_kind()),
        Some(components::AggregateKind::Unreads)
    );
    let agg = view.read_with(cx, |v, _| v.aggregate_view().unwrap().clone());
    assert!(agg.read_with(cx, |a, _| a.confirming()));
    assert_eq!(mark_reads(&p, "C2"), before);
    // Again with the view open: it stays open, still asking.
    cx.simulate_keystrokes("shift-escape");
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |v, _| v.aggregate_kind()),
        Some(components::AggregateKind::Unreads)
    );
}

#[gpui::test]
async fn the_navigation_keys_move_between_conversations_and_unreads(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, session, _p, cx) = two_unread_view(cx).await;
    mark_unread(&session, cx, "C2");
    focus_composer(&view, cx);
    let shown = |cx: &mut gpui::VisualTestContext| {
        view.read_with(cx, |v, cx| v.shown_conversation(cx).cloned())
    };
    assert_eq!(shown(cx), Some(cid("C1")));
    cx.simulate_keystrokes("alt-shift-up");
    cx.run_until_parked();
    assert_eq!(shown(cx), Some(cid("C2")));
    cx.simulate_keystrokes("alt-down");
    cx.run_until_parked();
    assert_eq!(shown(cx), Some(cid("C1")));
    cx.simulate_keystrokes("alt-up");
    cx.run_until_parked();
    assert_eq!(shown(cx), Some(cid("C2")));
}

#[gpui::test]
async fn escape_closes_the_message_menu_and_leaves_the_conversation_unread(
    cx: &mut TestAppContext,
) {
    let _dir = init(cx);
    let (view, session, p, cx) = two_unread_view(cx).await;
    mark_unread(&session, cx, "C1");
    let timeline = view.read_with(cx, |v, cx| v.timeline(cx).unwrap().clone());
    let id = MessageId {
        conversation: cid("C1"),
        ts: ts("1.000000"),
    };
    cx.update(|w, cx| w.focus(&timeline.read(cx).focus_handle(cx), cx));
    timeline.update(cx, |t, cx| t.open_menu(id, cx));
    cx.run_until_parked();
    assert!(timeline.read_with(cx, |t, _| t.menu_open_for().is_some()));
    let before = mark_reads(&p, "C1");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(timeline.read_with(cx, |t, _| t.menu_open_for().is_none()));
    assert_eq!(mark_reads(&p, "C1"), before);
    assert!(session.read_with(cx, |s, _| s.state().conversations[&cid("C1")].unread));
}

#[gpui::test]
async fn shift_escape_with_an_overlay_open_does_not_open_unreads(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, _session, _p, cx) = two_unread_view(cx).await;
    focus_composer(&view, cx);
    view.update_in(cx, |v, window, cx| v.open_command_palette(window, cx));
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, _| v.command_palette().is_some()));
    cx.simulate_keystrokes("shift-escape");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |v, _| v.aggregate_kind()), None);
}

#[gpui::test]
async fn the_find_key_opens_search_in_the_conversation(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, _session, _p, cx) = two_unread_view(cx).await;
    focus_composer(&view, cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-f"
    } else {
        "ctrl-f"
    });
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, cx| v.search_panel(cx).is_some()));
}
