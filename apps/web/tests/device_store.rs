//! The store on this device: the open/fallback decision, the database name,
//! the cache painted at start and the removal at sign-out.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use domain::ChatProvider;
use domain::PersistOp;
use domain::test_support::{FakeProvider, cid, conv, member, msg, uid};
use gpui::{AppContext as _, TestAppContext};
use native_web::{MemoryKeyValue, WebAccounts};
use parla_web::device_store::{
    Eraser, Kept, RETENTION_SECS, choose, database_for, database_name, open_store, prune_old,
    replaced_database,
};
use parla_web::{BootConfig, Resume, Started, Starter, WebRoot, WebSession};
use settings::WorkspaceKey;
use store::{MemoryStore, Store, StoreError};

use crate::support::{flow, keep_account};

fn ws() -> WorkspaceKey {
    WorkspaceKey::new("fake", "w1")
}

fn unavailable() -> StoreError {
    StoreError::Other("indexeddb: unavailable".into())
}

#[test]
fn an_opened_store_is_kept() {
    let opened: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (st, kept) = choose(Ok(opened.clone()), |_| true);
    assert_eq!(kept, Kept::Device);
    assert!(Arc::ptr_eq(&st, &opened));
}

#[test]
fn an_unavailable_or_blocked_store_falls_back_to_memory() {
    for e in [
        unavailable(),
        StoreError::Other("indexeddb: blocked by another connection".into()),
        StoreError::Other("some other failure".into()),
    ] {
        let (st, kept) = choose(Err(e), |_| true);
        assert_eq!(kept, Kept::Memory);
        // The fallback is a working store.
        futures::executor::block_on(async {
            st.apply(&ws(), PersistOp::Conversations(vec![conv("c1", "a")]))
                .await
                .unwrap();
            assert_eq!(st.conversations(&ws()).await.unwrap().len(), 1);
        });
    }
}

#[test]
fn each_account_on_each_server_has_its_own_database() {
    let w1 = WorkspaceKey::new("p", "w1");
    let a = database_name(&w1, "https://one.example.com", "u1");
    // Another workspace, provider, server, or user: another database.
    assert_ne!(
        a,
        database_name(
            &WorkspaceKey::new("p", "w2"),
            "https://one.example.com",
            "u1"
        )
    );
    assert_ne!(
        a,
        database_name(
            &WorkspaceKey::new("q", "w1"),
            "https://one.example.com",
            "u1"
        )
    );
    assert_ne!(a, database_name(&w1, "https://two.example.com", "u1"));
    assert_ne!(a, database_name(&w1, "https://one.example.com", "u2"));
    assert_eq!(a, database_name(&w1, "https://one.example.com", "u1"));
}

#[test]
fn the_parts_of_a_database_name_cannot_be_confused() {
    // Values that hold the separator, or that shift a boundary.
    let name = |p: &str, w: &str, server: &str, user: &str| {
        database_name(&WorkspaceKey::new(p, w), server, user)
    };
    let all = [
        name("a", "b", "c", "d"),
        name("a:b", "c", "d", "e"),
        name("a", "b:c", "d", "e"),
        name("a", "b", "c:d", "e"),
        name("a", "b", "c", "d:e"),
        name("a1:b", "c", "d", "e"),
        name("a", "1:bc", "d", "e"),
        name("", "ab", "c", "d"),
        name("ab", "", "c", "d"),
        name("a", "b", "", "cd"),
    ];
    for (i, x) in all.iter().enumerate() {
        for y in &all[i + 1..] {
            assert_ne!(x, y);
        }
    }
}

fn account(workspace: &str, address: &str, user: &str) -> native_web::WebAccount {
    native_web::WebAccount {
        workspace: workspace.into(),
        name: "n".into(),
        address: address.into(),
        user_id: user.into(),
        revocation_endpoint: None,
        client_id: None,
    }
}

#[test]
fn signing_in_as_another_user_or_server_orphans_the_earlier_database() {
    let w1 = WorkspaceKey::new("native", "w1");
    let old = [account("w1", "https://one.example.com", "u1")];
    let old_name = database_name(&w1, "https://one.example.com", "u1");
    // Another user on the same workspace and server.
    let other_user = [account("w1", "https://one.example.com", "u2")];
    assert_eq!(
        replaced_database(&old, &other_user, &w1),
        Some(old_name.clone())
    );
    // The same user at another address.
    let other_server = [account("w1", "https://two.example.com", "u1")];
    assert_eq!(replaced_database(&old, &other_server, &w1), Some(old_name));
    // The same account again (a fresh sign-in of the same user): kept.
    assert_eq!(replaced_database(&old, &old, &w1), None);
    // No earlier row: nothing to erase.
    assert_eq!(replaced_database(&[], &old, &w1), None);
    // Another workspace's row is not touched.
    let w2 = WorkspaceKey::new("native", "w2");
    assert_eq!(replaced_database(&old, &other_user, &w2), None);
}

#[test]
fn the_database_of_a_workspace_comes_from_its_account_row() {
    let w1 = WorkspaceKey::new("native", "w1");
    let accounts = [
        account("w0", "https://x.example.com", "u0"),
        account("w1", "https://one.example.com", "u1"),
    ];
    assert_eq!(
        database_for(&accounts, &w1),
        Some(database_name(&w1, "https://one.example.com", "u1"))
    );
    assert_eq!(
        database_for(&accounts, &WorkspaceKey::new("native", "w9")),
        None
    );
}

#[test]
fn messages_older_than_the_retention_are_dropped_at_open_and_the_rest_is_kept() {
    let day = 86_400;
    let now = 100 * day;
    let store = Arc::new(MemoryStore::default());
    let old = format!("{}.000001", now - RETENTION_SECS - 10);
    let fresh = format!("{}.000001", now - RETENTION_SECS + 10);
    futures::executor::block_on(async {
        for (ts, text) in [(&old, "old"), (&fresh, "fresh")] {
            store
                .apply(
                    &ws(),
                    PersistOp::Messages {
                        conversation: cid("c1"),
                        messages: vec![msg("c1", ts, text)],
                    },
                )
                .await
                .unwrap();
        }
        store
            .draft_put(
                &ws(),
                domain::DraftKey {
                    conversation: cid("c1"),
                    thread: None,
                },
                Some(domain::ComposedText::plain("draft")),
                1,
            )
            .await
            .unwrap();
    });
    let opened: Arc<dyn Store> = store.clone();
    let (st, kept) = futures::executor::block_on(open_store(
        async { Ok(opened) },
        std::future::pending(),
        |_| true,
    ));
    assert_eq!(kept, Kept::Device);
    futures::executor::block_on(prune_old(st.clone(), ws(), now));
    futures::executor::block_on(async {
        let texts: Vec<String> = st
            .messages_before(&ws(), &cid("c1"), None, 10)
            .await
            .unwrap()
            .iter()
            .map(|m| m.text.to_string())
            .collect();
        assert_eq!(texts, ["fresh"]);
        assert_eq!(st.drafts(&ws()).await.unwrap().len(), 1, "drafts are kept");
    });
}

#[test]
fn an_open_that_never_answers_falls_back_to_memory_after_the_timeout() {
    let (st, kept) = futures::executor::block_on(open_store(
        std::future::pending::<Result<Arc<dyn Store>, StoreError>>(),
        async {},
        |_| true,
    ));
    assert_eq!(kept, Kept::Memory);
    futures::executor::block_on(async {
        st.apply(&ws(), PersistOp::Conversations(vec![conv("c1", "a")]))
            .await
            .unwrap();
        assert_eq!(st.conversations(&ws()).await.unwrap().len(), 1);
    });
}

#[test]
fn a_slow_prune_never_causes_the_memory_fallback() {
    let store = crate::gate_store::GateStore::new();
    store.hang_prune();
    let opened: Arc<dyn Store> = store;
    let (st, kept) = futures::executor::block_on(open_store(
        async { Ok(opened.clone()) },
        // The timer has already fired when the open answers.
        async {},
        |_| true,
    ));
    assert_eq!(
        kept,
        Kept::Device,
        "only the open is raced against the timer"
    );
    assert!(Arc::ptr_eq(&st, &opened));
}

#[test]
fn an_open_that_answers_before_the_timeout_is_kept() {
    let opened: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (st, kept) = futures::executor::block_on(open_store(
        async { Ok(opened.clone()) },
        std::future::pending(),
        |_| true,
    ));
    assert_eq!(kept, Kept::Device);
    assert!(Arc::ptr_eq(&st, &opened));
}

#[test]
fn an_open_that_fails_falls_back_to_memory_whatever_the_error() {
    for e in [
        unavailable(),
        StoreError::Other("indexeddb: blocked by another connection".into()),
        StoreError::Other("some other failure".into()),
    ] {
        let (_, kept) = futures::executor::block_on(open_store(
            async { Err::<Arc<dyn Store>, _>(e) },
            std::future::pending(),
            |e: &StoreError| matches!(e, StoreError::Other(m) if m.contains("unavailable") || m.contains("blocked")),
        ));
        assert_eq!(kept, Kept::Memory);
    }
}

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
        i18n::gpui::add_catalog(cx, native::catalog());
    });
}

#[gpui::test]
fn the_cache_is_painted_before_the_server_answers(cx: &mut TestAppContext) {
    init(cx);
    let store = Arc::new(MemoryStore::default());
    futures::executor::block_on(async {
        store
            .apply(&ws(), PersistOp::Conversations(vec![conv("c1", "general")]))
            .await
            .unwrap();
        store
            .apply(&ws(), PersistOp::Members(vec![member("u2", "Bea")]))
            .await
            .unwrap();
        store
            .apply(
                &ws(),
                PersistOp::Messages {
                    conversation: cid("c1"),
                    messages: vec![msg("c1", "1.000001", "kept")],
                },
            )
            .await
            .unwrap();
    });
    let fake = FakeProvider::new("w1", uid("u1"));
    fake.hang_bootstrap();
    let p: Arc<dyn ChatProvider> = Arc::new(fake);
    let st: Arc<dyn Store> = store;
    let s = cx.new(|cx| WebSession::start_with_store(p, None, st, cx));
    cx.run_until_parked();
    s.read_with(cx, |s, _| {
        assert!(!s.ready(), "the server has not answered");
        assert!(s.state().conversations.contains_key(&cid("c1")));
        assert!(s.state().members.contains_key(&uid("u2")));
        // The kept window paints too, flagged as partial: the server's
        // newest page and the catch-up follow.
        let w = &s.state().windows[&cid("c1")];
        assert_eq!(w.messages().len(), 1);
        assert!(w.has_more_before() && !w.is_loaded());
    });
}

/// What the root asked to erase, and whether the store was already empty.
type Erased = Rc<RefCell<Vec<(String, bool)>>>;

/// An eraser that records the name and checks the wipe already happened.
fn eraser(store: &Arc<MemoryStore>) -> (Eraser, Erased) {
    let log: Erased = Rc::default();
    let seen = log.clone();
    let store = store.clone();
    let eraser: Eraser = Rc::new(move |name| {
        let empty = futures::executor::block_on(store.conversations(&ws()))
            .unwrap()
            .is_empty();
        seen.borrow_mut().push((name.to_string(), empty));
    });
    (eraser, log)
}

fn kept_store() -> Arc<MemoryStore> {
    let store = Arc::new(MemoryStore::default());
    futures::executor::block_on(
        store.apply(&ws(), PersistOp::Conversations(vec![conv("c1", "general")])),
    )
    .unwrap();
    store
}

/// The name the account of `keep_account` has its database under.
fn expected_name() -> String {
    database_name(&ws(), "https://chat.example.com", "u1")
}

/// A root whose starter hands out `provider` (or an ended session) on `store`.
fn erasing_root<'a>(
    cx: &'a mut TestAppContext,
    kv: &Arc<MemoryKeyValue>,
    provider: Option<Arc<FakeProvider>>,
    store: &Arc<MemoryStore>,
    eraser: Eraser,
) -> (gpui::Entity<WebRoot>, &'a mut gpui::VisualTestContext) {
    init(cx);
    let starter: Starter = {
        let store = store.clone();
        Rc::new(move |_, _| {
            gpui::Task::ready(match &provider {
                Some(p) => Ok(Started {
                    store: store.clone(),
                    ..Started::plain(p.clone() as Arc<dyn ChatProvider>)
                }),
                None => Err(domain::ProviderError::SessionExpired),
            })
        })
    };
    let config = BootConfig::from_page(
        Some("embedded"),
        "https://chat.example.com/app/",
        "https://chat.example.com",
    )
    .unwrap();
    let flow = flow(kv.clone());
    cx.add_window_view(|window, cx| WebRoot::new(config, flow, starter, eraser, window, cx))
}

#[gpui::test]
fn signing_out_erases_the_database_by_name_after_the_wipe(cx: &mut TestAppContext) {
    let kv = Arc::new(MemoryKeyValue::default());
    keep_account(&kv);
    let store = kept_store();
    let (eraser, erased) = eraser(&store);
    let (root, cx) = erasing_root(cx, &kv, Some(crate::support::fake()), &store, eraser);
    root.update(cx, |r, cx| r.resume(Resume::Kept(ws()), cx));
    cx.run_until_parked();
    assert!(
        erased.borrow().is_empty(),
        "nothing is removed while signed in"
    );
    let shell = root.read_with(cx, |r, _| r.shell().cloned().unwrap());
    shell.update(cx, |_, cx| cx.emit(parla_web::ShellEvent::SignOut));
    cx.run_until_parked();
    assert_eq!(*erased.borrow(), [(expected_name(), true)]);
    assert!(WebAccounts::new(kv).list().is_empty());
}

#[gpui::test]
fn a_session_the_server_ends_erases_the_database_after_the_wipe(cx: &mut TestAppContext) {
    let kv = Arc::new(MemoryKeyValue::default());
    keep_account(&kv);
    let store = kept_store();
    let (eraser, erased) = eraser(&store);
    let p = crate::support::fake();
    p.push_event(domain::ProviderEvent::SessionExpired);
    let (root, cx) = erasing_root(cx, &kv, Some(p), &store, eraser);
    root.update(cx, |r, cx| r.resume(Resume::Kept(ws()), cx));
    cx.run_until_parked();
    root.read_with(cx, |r, _| assert_eq!(r.notice(), Some("session-ended")));
    assert_eq!(*erased.borrow(), [(expected_name(), true)]);
    assert!(WebAccounts::new(kv).list().is_empty());
}

#[gpui::test]
fn a_session_that_expired_before_start_erases_the_database(cx: &mut TestAppContext) {
    let kv = Arc::new(MemoryKeyValue::default());
    keep_account(&kv);
    let store = kept_store();
    let (eraser, erased) = eraser(&store);
    let (root, cx) = erasing_root(cx, &kv, None, &store, eraser);
    root.update(cx, |r, cx| r.resume(Resume::Kept(ws()), cx));
    cx.run_until_parked();
    root.read_with(cx, |r, _| assert_eq!(r.notice(), Some("session-ended")));
    // No store was opened this visit: the name is all there is to erase by.
    let erased = erased.borrow();
    assert_eq!(erased.len(), 1);
    assert_eq!(erased[0].0, expected_name());
    assert!(WebAccounts::new(kv).list().is_empty());
}

/// A store that kept c1 (a conversation and one message) of w1.
fn seeded() -> Arc<crate::gate_store::GateStore> {
    let store = crate::gate_store::GateStore::new();
    futures::executor::block_on(async {
        store
            .apply(&ws(), PersistOp::Conversations(vec![conv("c1", "general")]))
            .await
            .unwrap();
        store
            .apply(
                &ws(),
                PersistOp::Messages {
                    conversation: cid("c1"),
                    messages: vec![msg("c1", "1.000001", "kept")],
                },
            )
            .await
            .unwrap();
    });
    store
}

#[gpui::test]
fn opening_a_painted_conversation_fetches_its_history_once_the_server_answers(
    cx: &mut TestAppContext,
) {
    init(cx);
    let store = seeded();
    let fake = Arc::new(FakeProvider::new("w1", uid("u1")));
    fake.add_member(member("u1", "Ana"));
    fake.add_conversation(conv("c1", "general"));
    fake.add_messages(&cid("c1"), vec![msg("c1", "1.000001", "kept")]);
    // The bootstrap answers late, and only once (so it is that answer, not a
    // reconnect, that sends the history request).
    fake.hold(domain::test_support::Op::Bootstrap);
    let p: Arc<dyn ChatProvider> = fake.clone();
    let st: Arc<dyn Store> = store;
    let s = cx.new(|cx| WebSession::start_with_store(p, None, st, cx));
    cx.run_until_parked();
    s.read_with(cx, |s, _| {
        assert!(s.state().conversations.contains_key(&cid("c1")));
        // The kept rows are on screen, but not taken for current.
        let w = &s.state().windows[&cid("c1")];
        assert_eq!(w.messages().len(), 1);
        assert!(!w.is_loaded());
    });
    let before = fake.request_count();
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(
        fake.request_count(),
        before,
        "nothing is asked while the server is unreachable"
    );
    fake.release();
    cx.run_until_parked();
    assert!(
        fake.request_count() > before,
        "the server answered: the history was asked for"
    );
    s.read_with(cx, |s, _| {
        assert!(s.state().windows[&cid("c1")].is_loaded());
    });
}

#[gpui::test]
fn a_cache_answer_after_the_bootstrap_is_ignored(cx: &mut TestAppContext) {
    init(cx);
    let store = seeded();
    // A conversation only the cache knows (the server's list is newer).
    futures::executor::block_on(
        store.apply(&ws(), PersistOp::Conversations(vec![conv("c9", "ghost")])),
    )
    .unwrap();
    let release = store.hold_conversations();
    let fake = crate::support::fake();
    let p: Arc<dyn ChatProvider> = fake.clone();
    let st: Arc<dyn Store> = store;
    let s = cx.new(|cx| WebSession::start_with_store(p, None, st, cx));
    cx.run_until_parked();
    assert!(s.read_with(cx, |s, _| s.ready()), "the bootstrap landed");
    release.send(()).unwrap();
    cx.run_until_parked();
    s.read_with(cx, |s, _| {
        assert!(
            !s.state().conversations.contains_key(&cid("c9")),
            "the late cache answer changed nothing"
        );
    });
}

#[gpui::test]
fn a_cache_answer_after_sign_out_is_ignored(cx: &mut TestAppContext) {
    init(cx);
    let store = seeded();
    let release = store.hold_conversations();
    let fake = Arc::new(FakeProvider::new("w1", uid("u1")));
    fake.hang_bootstrap();
    let p: Arc<dyn ChatProvider> = fake;
    let st: Arc<dyn Store> = store;
    let s = cx.new(|cx| WebSession::start_with_store(p, None, st, cx));
    cx.run_until_parked();
    let left = s.update(cx, |s, cx| s.teardown(cx));
    cx.run_until_parked();
    futures::executor::block_on(left);
    release.send(()).unwrap();
    cx.run_until_parked();
    s.read_with(cx, |s, _| {
        assert!(s.state().conversations.is_empty(), "nothing painted");
    });
}

#[gpui::test]
fn the_cache_paint_reads_one_bounded_window(cx: &mut TestAppContext) {
    init(cx);
    let store = seeded();
    let fake = Arc::new(FakeProvider::new("w1", uid("u1")));
    fake.hang_bootstrap();
    let p: Arc<dyn ChatProvider> = fake;
    let st: Arc<dyn Store> = store.clone();
    let s = cx.new(|cx| WebSession::start_with_store(p, None, st, cx));
    cx.run_until_parked();
    s.read_with(cx, |s, _| {
        assert!(s.state().conversations.contains_key(&cid("c1")));
    });
    // The newest stamps and one window of the most recent conversation.
    // The newest stamps, the ordered starts read and one window.
    assert_eq!(store.message_reads(), 3, "one window, no more");
}

#[gpui::test]
fn a_cached_conversation_the_server_no_longer_lists_is_dropped(cx: &mut TestAppContext) {
    init(cx);
    let store = seeded();
    // A channel deleted while the tab was closed: only the cache knows it.
    futures::executor::block_on(
        store.apply(&ws(), PersistOp::Conversations(vec![conv("c9", "ghost")])),
    )
    .unwrap();
    let fake = Arc::new(FakeProvider::new("w1", uid("u1")));
    fake.add_member(member("u1", "Ana"));
    fake.add_conversation(conv("c1", "general"));
    fake.hang_bootstrap();
    let p: Arc<dyn ChatProvider> = fake.clone();
    let st: Arc<dyn Store> = store.clone();
    let s = cx.new(|cx| WebSession::start_with_store(p, None, st, cx));
    cx.run_until_parked();
    s.read_with(cx, |s, _| {
        assert!(s.knows(&cid("c9")), "the cache painted the ghost");
        assert!(!s.ready());
    });
    fake.release_bootstrap();
    fake.push_event(domain::ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    s.read_with(cx, |s, _| {
        assert!(s.ready(), "the bootstrap landed");
        assert!(s.knows(&cid("c1")));
        assert!(!s.knows(&cid("c9")), "the ghost is gone from the state");
        assert!(!s.state().conversations.contains_key(&cid("c9")));
    });
    let kept: Vec<String> = futures::executor::block_on(store.conversations(&ws()))
        .unwrap()
        .iter()
        .map(|c| c.id.0.to_string())
        .collect();
    assert_eq!(kept, ["c1"], "and from the store");
}

#[gpui::test]
fn a_cached_conversation_with_an_unsent_message_survives_the_bootstrap(cx: &mut TestAppContext) {
    init(cx);
    let store = seeded();
    futures::executor::block_on(async {
        store
            .apply(&ws(), PersistOp::Conversations(vec![conv("c9", "ghost")]))
            .await
            .unwrap();
        store
            .draft_put(
                &ws(),
                domain::DraftKey {
                    conversation: cid("c9"),
                    thread: None,
                },
                Some(domain::ComposedText::plain("typed")),
                1,
            )
            .await
            .unwrap();
    });
    let fake = Arc::new(FakeProvider::new("w1", uid("u1")));
    fake.add_member(member("u1", "Ana"));
    fake.add_conversation(conv("c1", "general"));
    fake.push_event(domain::ProviderEvent::Connected { reconnect: false });
    let p: Arc<dyn ChatProvider> = fake;
    let st: Arc<dyn Store> = store;
    let s = cx.new(|cx| WebSession::start_with_store(p, None, st, cx));
    cx.run_until_parked();
    s.read_with(cx, |s, _| {
        assert!(s.knows(&cid("c9")), "typed work keeps the conversation");
    });
}
