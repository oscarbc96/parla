//! What the session keeps in its store: the outbox of unsent messages and the
//! composers' drafts, shared by every session on the same store.

use std::sync::Arc;

use components::TimelineSource;
use domain::test_support::{Call, FakeProvider, Op, cid, conv, member, msg, uid};
use domain::{ChatProvider, OutboxState, ProviderError, ProviderEvent};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use parla_web::{Route, Shell, WebSession};
use settings::WorkspaceKey;
use store::{MemoryStore, Store};

use crate::gate_store::GateStore;

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
}

fn provider() -> Arc<FakeProvider> {
    let p = FakeProvider::new("w1", uid("u1"));
    p.add_member(member("u1", "Ana"));
    p.add_conversation(conv("c1", "general"));
    p.add_conversation(conv("c2", "random"));
    p.add_messages(&cid("c1"), vec![msg("c1", "1.000001", "hello")]);
    Arc::new(p)
}

fn ws() -> WorkspaceKey {
    WorkspaceKey::new("fake", "w1")
}

/// A session on `store`, connected and bootstrapped.
fn session<S: Store>(
    cx: &mut TestAppContext,
    fake: &Arc<FakeProvider>,
    store: &Arc<S>,
) -> Entity<WebSession> {
    init(cx);
    let p: Arc<dyn ChatProvider> = fake.clone();
    let st: Arc<dyn Store> = store.clone();
    let s = cx.new(|cx| WebSession::start_with_store(p, None, st, cx));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    s
}

fn outbox_states(s: &Entity<WebSession>, cx: &TestAppContext) -> Vec<(String, OutboxState)> {
    s.read_with(cx, |s, _| {
        s.state()
            .outbox()
            .iter()
            .map(|i| (i.text.to_string(), i.state.clone()))
            .collect()
    })
}

fn stored_outbox(store: &Arc<impl Store>) -> Vec<domain::OutboxItem> {
    futures::executor::block_on(store.outbox(&ws())).unwrap()
}

/// Sends "lost" in c1 and has the provider refuse it, on a fresh store.
fn failed_send(
    cx: &mut TestAppContext,
    store: &Arc<MemoryStore>,
) -> (Arc<FakeProvider>, Entity<WebSession>) {
    refused_send(cx, store, ProviderError::NotAllowed("read only".into()))
}

fn refused_send(
    cx: &mut TestAppContext,
    store: &Arc<MemoryStore>,
    err: ProviderError,
) -> (Arc<FakeProvider>, Entity<WebSession>) {
    let fake = provider();
    let s = session(cx, &fake, store);
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    fake.fail_next(Op::Send, err);
    s.update(cx, |s, cx| s.send(cid("c1"), "lost".into(), cx));
    cx.run_until_parked();
    (fake, s)
}

#[gpui::test]
fn a_failed_send_is_kept_in_the_store(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    failed_send(cx, &store);
    let kept = stored_outbox(&store);
    assert_eq!(kept.len(), 1);
    assert_eq!(&*kept[0].text, "lost");
    assert!(
        matches!(kept[0].state, OutboxState::Failed(_)),
        "{:?}",
        kept[0].state
    );
}

#[gpui::test]
fn the_next_session_sees_the_failed_send_and_retries_it(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    failed_send(cx, &store);

    let fake = provider();
    let s = session(cx, &fake, &store);
    let states = outbox_states(&s, cx);
    assert_eq!(states.len(), 1, "{states:?}");
    assert_eq!(states[0].0, "lost");
    assert!(matches!(states[0].1, OutboxState::Failed(_)));

    let id = s.read_with(cx, |s, _| s.state().outbox()[0].id.clone());
    s.update(cx, |s, cx| s.retry_send(id, cx));
    cx.run_until_parked();
    let sends = fake
        .calls()
        .into_iter()
        .filter(|c| matches!(c, Call::Send { .. }))
        .count();
    assert_eq!(sends, 1, "the retry reached the provider");
    assert!(outbox_states(&s, cx).is_empty());
    assert!(stored_outbox(&store).is_empty(), "and left the store");
}

#[gpui::test]
fn a_reconnect_resends_what_the_network_dropped(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    let (fake, _session) = refused_send(cx, &store, ProviderError::Network("down".into()));
    assert_eq!(stored_outbox(&store)[0].state, OutboxState::Queued);
    let sends = |fake: &Arc<FakeProvider>| {
        fake.calls()
            .into_iter()
            .filter(|c| matches!(c, Call::Send { .. }))
            .count()
    };
    assert_eq!(sends(&fake), 0, "the refused call is not counted");
    fake.push_event(ProviderEvent::Disconnected);
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    assert_eq!(sends(&fake), 1, "the outbox went out again");
    assert!(stored_outbox(&store).is_empty());
}

#[gpui::test]
fn a_discarded_send_leaves_the_store(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    failed_send(cx, &store);
    let fake = provider();
    let s = session(cx, &fake, &store);
    let id = s.read_with(cx, |s, _| s.state().outbox()[0].id.clone());
    s.update(cx, |s, cx| s.discard_send(id, cx));
    cx.run_until_parked();
    assert!(stored_outbox(&store).is_empty());
}

#[gpui::test]
fn sign_out_clears_what_the_store_kept(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    failed_send(cx, &store);
    let fake = provider();
    let s = session(cx, &fake, &store);
    s.update(cx, |s, cx| {
        s.set_draft(&cid("c2"), domain::ComposedText::plain("half"), cx)
    });
    cx.run_until_parked();
    assert_eq!(stored_outbox(&store).len(), 1);
    assert_eq!(
        futures::executor::block_on(store.drafts(&ws()))
            .unwrap()
            .len(),
        1
    );
    let done = s.update(cx, |s, cx| s.teardown(cx));
    cx.foreground_executor().block_test(done);
    assert!(stored_outbox(&store).is_empty());
    assert!(
        futures::executor::block_on(store.drafts(&ws()))
            .unwrap()
            .is_empty()
    );
}

fn shell<'a, S: Store>(
    cx: &'a mut TestAppContext,
    store: &Arc<S>,
) -> (Entity<Shell>, &'a mut VisualTestContext) {
    let fake = provider();
    let s = session(cx, &fake, store);
    let (shell, cx) = cx.add_window_view(|w, cx| Shell::new(s, "w1".into(), w, cx));
    (shell, cx)
}

fn open(shell: &Entity<Shell>, cx: &mut VisualTestContext, c: &str) {
    shell.update(cx, |s, cx| {
        s.set_route(
            &Route::Conversation {
                ws: "w1".into(),
                conv: c.into(),
            },
            cx,
        )
    });
    cx.run_until_parked();
}

fn composer_text(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> String {
    let composer = shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
    composer.read_with(cx, |c, cx| c.text(cx).to_string())
}

fn focus_composer(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
    let composer = shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
    let handle = composer.read_with(cx, gpui::Focusable::focus_handle);
    cx.update(|window, cx| window.focus(&handle, cx));
    cx.run_until_parked();
}

#[gpui::test]
fn a_draft_survives_a_conversation_switch(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    let (shell, cx) = shell(cx, &store);
    open(&shell, cx, "c1");
    focus_composer(&shell, cx);
    cx.simulate_input("half a thought");
    open(&shell, cx, "c2");
    assert_eq!(
        composer_text(&shell, cx),
        "",
        "the other conversation is empty"
    );
    let kept = futures::executor::block_on(store.drafts(&ws())).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].0.conversation, cid("c1"));
    open(&shell, cx, "c1");
    assert_eq!(composer_text(&shell, cx), "half a thought");
}

#[gpui::test]
fn a_draft_is_there_in_the_next_session(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    {
        let (shell, cx) = shell(cx, &store);
        open(&shell, cx, "c1");
        focus_composer(&shell, cx);
        cx.simulate_input("for later");
        open(&shell, cx, "c2");
    }
    let (shell, cx) = shell(cx, &store);
    open(&shell, cx, "c1");
    assert_eq!(composer_text(&shell, cx), "for later");
}

#[gpui::test]
fn an_emptied_draft_is_deleted(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    let (shell, cx) = shell(cx, &store);
    open(&shell, cx, "c1");
    focus_composer(&shell, cx);
    cx.simulate_input("oops");
    open(&shell, cx, "c2");
    open(&shell, cx, "c1");
    focus_composer(&shell, cx);
    assert_eq!(composer_text(&shell, cx), "oops");
    cx.simulate_keystrokes("backspace backspace backspace backspace");
    assert_eq!(composer_text(&shell, cx), "");
    open(&shell, cx, "c2");
    assert!(
        futures::executor::block_on(store.drafts(&ws()))
            .unwrap()
            .is_empty()
    );
}

fn key(c: &str) -> domain::DraftKey {
    domain::DraftKey {
        conversation: cid(c),
        thread: None,
    }
}

fn stored_drafts(store: &Arc<impl Store>) -> Vec<store::Draft> {
    futures::executor::block_on(store.drafts(&ws())).unwrap()
}

fn queued(id: &str) -> domain::OutboxItem {
    domain::OutboxItem {
        id: domain::test_support::cmid(id),
        conversation: cid("c1"),
        thread: None,
        broadcast: false,
        text: Arc::from("kept"),
        created_ms: 1,
        attempts: 0,
        state: OutboxState::Failed("no".into()),
    }
}

/// A store holding a draft for c1, whose drafts read answers late.
fn late_drafts() -> (Arc<GateStore>, futures::channel::oneshot::Sender<()>) {
    let store = GateStore::new();
    futures::executor::block_on(store.inner.draft_put(
        &ws(),
        key("c1"),
        Some(domain::ComposedText::plain("saved")),
        5,
    ))
    .unwrap();
    let release = store.hold_drafts();
    (store, release)
}

#[gpui::test]
fn drafts_arriving_after_the_conversation_opened_show_in_its_composer(cx: &mut TestAppContext) {
    let (store, release) = late_drafts();
    let (shell, cx) = shell(cx, &store);
    open(&shell, cx, "c1");
    assert_eq!(composer_text(&shell, cx), "");
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(composer_text(&shell, cx), "saved");
}

#[gpui::test]
fn what_the_user_typed_before_the_drafts_arrived_is_kept(cx: &mut TestAppContext) {
    let (store, release) = late_drafts();
    let (shell, cx) = shell(cx, &store);
    open(&shell, cx, "c1");
    focus_composer(&shell, cx);
    cx.simulate_input("typed");
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(composer_text(&shell, cx), "typed");
}

#[gpui::test]
fn leaving_before_the_drafts_arrived_does_not_delete_the_saved_one(cx: &mut TestAppContext) {
    let (store, release) = late_drafts();
    let (shell, cx) = shell(cx, &store);
    open(&shell, cx, "c1");
    open(&shell, cx, "c2");
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(
        stored_drafts(&store).len(),
        1,
        "the stored draft is still there"
    );
    open(&shell, cx, "c1");
    assert_eq!(composer_text(&shell, cx), "saved");
}

#[gpui::test]
fn sign_out_clears_rows_memory_never_read(cx: &mut TestAppContext) {
    let store = GateStore::new();
    futures::executor::block_on(store.inner.outbox_put(&ws(), queued("a"))).unwrap();
    futures::executor::block_on(store.inner.draft_put(
        &ws(),
        key("c1"),
        Some(domain::ComposedText::plain("saved")),
        5,
    ))
    .unwrap();
    // Both reads are still on their way when the user signs out.
    let _out = store.hold_outbox();
    let _dr = store.hold_drafts();
    let s = session(cx, &provider(), &store);
    let done = s.update(cx, |s, cx| s.teardown(cx));
    cx.foreground_executor().block_test(done);
    // Read the rows themselves: the gated reads would wait.
    assert!(
        futures::executor::block_on(store.inner.outbox(&ws()))
            .unwrap()
            .is_empty()
    );
    assert!(
        futures::executor::block_on(store.inner.drafts(&ws()))
            .unwrap()
            .is_empty()
    );
}

#[gpui::test]
fn sign_out_clears_the_store_when_the_bootstrap_failed(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    futures::executor::block_on(store.outbox_put(&ws(), queued("a"))).unwrap();
    let fake = provider();
    fake.fail_next(Op::Bootstrap, ProviderError::Network("down".into()));
    let s = session(cx, &fake, &store);
    let done = s.update(cx, |s, cx| s.teardown(cx));
    cx.foreground_executor().block_test(done);
    assert!(stored_outbox(&store).is_empty());
}

#[gpui::test]
fn reads_answering_after_sign_out_bring_nothing_back(cx: &mut TestAppContext) {
    let store = GateStore::new();
    futures::executor::block_on(store.inner.outbox_put(&ws(), queued("a"))).unwrap();
    futures::executor::block_on(store.inner.draft_put(
        &ws(),
        key("c1"),
        Some(domain::ComposedText::plain("saved")),
        5,
    ))
    .unwrap();
    let out = store.hold_outbox();
    let dr = store.hold_drafts();
    let s = session(cx, &provider(), &store);
    let done = s.update(cx, |s, cx| s.teardown(cx));
    cx.foreground_executor().block_test(done);
    out.send(()).unwrap();
    dr.send(()).unwrap();
    cx.run_until_parked();
    assert!(outbox_states(&s, cx).is_empty(), "the outbox stays empty");
    assert!(s.read_with(cx, |s, _| s.draft(&cid("c1")).is_none()));
    assert!(stored_outbox(&store).is_empty());
}

#[gpui::test]
fn a_send_settling_after_sign_out_writes_nothing(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    let fake = provider();
    let s = session(cx, &fake, &store);
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    fake.hold(Op::Send);
    fake.fail_next(Op::Send, ProviderError::NotAllowed("read only".into()));
    s.update(cx, |s, cx| s.send(cid("c1"), "late".into(), cx));
    cx.run_until_parked();
    let done = s.update(cx, |s, cx| s.teardown(cx));
    cx.foreground_executor().block_test(done);
    fake.release();
    cx.run_until_parked();
    assert!(
        stored_outbox(&store).is_empty(),
        "{:?}",
        stored_outbox(&store)
    );
}
