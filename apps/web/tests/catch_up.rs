//! What the browser app does with the messages its store kept: paints them at
//! once, catches up with the server the way the desktop app does, and stays
//! correct when what was kept is stale.

use std::sync::Arc;

use components::TimelineSource;
use domain::test_support::{Call, FakeProvider, Op, cid, conv, member, mid, msg, ts, uid};
use domain::{ChatProvider, ConversationCounts, Gap, PersistOp, ProviderError, ProviderEvent};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use parla_web::{Route, Shell, WebSession};
use settings::WorkspaceKey;
use store::{MemoryStore, Store};

use crate::gate_store::GateStore;

fn ws() -> WorkspaceKey {
    WorkspaceKey::new("fake", "w1")
}

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
}

/// `n` messages "m<i>" of c1 at `base + i` seconds.
fn run(base: u32, n: u32) -> Vec<domain::Message> {
    (0..n)
        .map(|i| {
            let t = base + i;
            msg("c1", &format!("{t}.000001"), &format!("m{t}"))
        })
        .collect()
}

fn keep(store: &impl Store, messages: Vec<domain::Message>) {
    futures::executor::block_on(async {
        store
            .apply(&ws(), PersistOp::Conversations(vec![conv("c1", "general")]))
            .await
            .unwrap();
        store
            .apply(&ws(), PersistOp::Members(vec![member("u1", "Ana")]))
            .await
            .unwrap();
        store
            .apply(
                &ws(),
                PersistOp::Messages {
                    conversation: cid("c1"),
                    messages,
                },
            )
            .await
            .unwrap();
    });
}

fn server(messages: Vec<domain::Message>) -> Arc<FakeProvider> {
    let p = FakeProvider::new("w1", uid("u1"));
    p.add_member(member("u1", "Ana"));
    p.add_conversation(conv("c1", "general"));
    let latest = messages.last().map(|m| m.id.ts.clone());
    p.add_messages(&cid("c1"), messages);
    p.set_counts(vec![ConversationCounts {
        conversation: cid("c1"),
        latest,
        last_read: None,
        unread: false,
        mentions: 0,
        thread_mentions: 0,
    }]);
    Arc::new(p)
}

fn start(
    cx: &mut TestAppContext,
    fake: &Arc<FakeProvider>,
    store: &Arc<impl Store + 'static>,
) -> Entity<WebSession> {
    init(cx);
    let p: Arc<dyn ChatProvider> = fake.clone();
    let st: Arc<dyn Store> = store.clone();
    let s = cx.new(|cx| WebSession::start_with_store(p, None, st, cx));
    cx.run_until_parked();
    s
}

fn connect(cx: &mut TestAppContext, fake: &Arc<FakeProvider>) {
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
}

fn open_c1(cx: &mut TestAppContext, s: &Entity<WebSession>) {
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
}

fn texts(s: &Entity<WebSession>, cx: &TestAppContext) -> Vec<String> {
    s.read_with(cx, |s, _| {
        s.state()
            .windows
            .get(&cid("c1"))
            .map(|w| w.messages().iter().map(|m| m.text.to_string()).collect())
            .unwrap_or_default()
    })
}

fn stored(store: &impl Store) -> Vec<String> {
    let mut v = futures::executor::block_on(store.messages_before(&ws(), &cid("c1"), None, 10_000))
        .unwrap();
    v.reverse();
    v.iter().map(|m| m.text.to_string()).collect()
}

fn gaps(store: &impl Store) -> Vec<Gap> {
    futures::executor::block_on(store.gaps(&ws(), &cid("c1"))).unwrap()
}

#[gpui::test]
fn kept_messages_paint_before_the_provider_answers(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let fake = server(run(1, 3));
    fake.hang_bootstrap();
    let s = start(cx, &fake, &store);
    assert!(
        !s.read_with(cx, |s, _| s.ready()),
        "the server has not answered"
    );
    assert_eq!(texts(&s, cx), ["m1", "m2", "m3"]);
    assert!(
        !fake
            .calls()
            .iter()
            .any(|c| matches!(c, Call::HistoryBetween { .. })),
        "nothing was asked of the provider yet"
    );
}

#[gpui::test]
fn newer_messages_arrive_after_the_kept_ones(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let fake = server(run(1, 5));
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    open_c1(cx, &s);
    assert_eq!(texts(&s, cx), ["m1", "m2", "m3", "m4", "m5"]);
    assert!(
        fake.calls().iter().any(|c| matches!(
            c,
            Call::HistoryBetween { conversation, after, .. }
                if *conversation == cid("c1") && *after == ts("3.000001")
        )),
        "the catch-up started after the newest kept message: {:?}",
        fake.calls()
    );
    assert_eq!(
        stored(&*store),
        ["m1", "m2", "m3", "m4", "m5"],
        "and kept it"
    );
    assert!(gaps(&*store).is_empty());
}

#[gpui::test]
fn a_gap_is_marked_then_filled(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 2));
    // 600 newer messages: the catch-up's bound leaves the oldest 100 behind.
    let mut all = run(1, 2);
    all.extend(run(1000, 600));
    let fake = server(all);
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    open_c1(cx, &s);
    assert_eq!(
        gaps(&*store),
        vec![Gap {
            conversation: cid("c1"),
            after: ts("2.000001"),
            before: ts("1100.000001"),
        }],
        "what the bound left is marked"
    );
    for _ in 0..30 {
        if gaps(&*store).is_empty() {
            break;
        }
        s.update(cx, |s, cx| TimelineSource::load_older(s, cid("c1"), cx));
        cx.run_until_parked();
    }
    assert!(gaps(&*store).is_empty(), "scrolling up filled the gap");
    assert_eq!(stored(&*store).len(), 602, "every message is kept now");
}

#[gpui::test]
fn a_late_cache_load_does_not_overwrite_a_fresher_window(cx: &mut TestAppContext) {
    let store = GateStore::new();
    keep(&store.inner, vec![msg("c1", "1.000001", "stale")]);
    let release = store.hold_conversations();
    let fake = server(vec![msg("c1", "2.000001", "fresh")]);
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    open_c1(cx, &s);
    assert_eq!(texts(&s, cx), ["fresh"], "the server page came first");
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(
        texts(&s, cx),
        ["fresh"],
        "the late cache answer changed nothing"
    );
}

#[gpui::test]
fn a_store_that_cannot_be_read_leaves_the_network(cx: &mut TestAppContext) {
    let store = GateStore::new();
    keep(&store.inner, run(1, 3));
    store.fail_reads();
    let fake = server(run(1, 3));
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    open_c1(cx, &s);
    assert_eq!(texts(&s, cx), ["m1", "m2", "m3"], "from the server");
}

#[gpui::test]
fn what_changed_while_away_is_reconciled(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(
        &*store,
        vec![
            msg("c1", "1.000001", "old"),
            msg("c1", "2.000001", "doomed"),
            msg("c1", "3.000001", "three"),
        ],
    );
    // Edited and deleted while the tab was closed; nothing newer.
    let fake = server(vec![
        msg("c1", "1.000001", "edited"),
        msg("c1", "3.000001", "three"),
    ]);
    let s = start(cx, &fake, &store);
    assert_eq!(texts(&s, cx), ["old", "doomed", "three"], "kept rows first");
    connect(cx, &fake);
    open_c1(cx, &s);
    assert_eq!(texts(&s, cx), ["edited", "three"]);
    assert_eq!(stored(&*store), ["edited", "three"], "the store follows");
}

#[gpui::test]
fn a_slow_server_page_leaves_the_kept_window_on_screen(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let fake = server(run(1, 3));
    fake.hold(Op::History);
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    open_c1(cx, &s);
    assert_eq!(
        texts(&s, cx),
        ["m1", "m2", "m3"],
        "kept rows while it waits"
    );
    fake.release();
    cx.run_until_parked();
    assert_eq!(texts(&s, cx), ["m1", "m2", "m3"]);
}

fn counts_at(latest: &str) -> Vec<ConversationCounts> {
    vec![ConversationCounts {
        conversation: cid("c1"),
        latest: Some(ts(latest)),
        last_read: None,
        unread: false,
        mentions: 0,
        thread_mentions: 0,
    }]
}

fn calls_between(fake: &FakeProvider) -> usize {
    fake.calls()
        .iter()
        .filter(|c| matches!(c, Call::HistoryBetween { .. }))
        .count()
}

#[gpui::test]
fn what_arrived_while_offline_is_fetched_not_skipped(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let fake = server(run(1, 3));
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    open_c1(cx, &s);
    fake.push_event(ProviderEvent::Disconnected);
    cx.run_until_parked();
    // An hour offline: more than a page was posted.
    fake.add_messages(&cid("c1"), run(4, 120));
    fake.set_counts(counts_at("123.000001"));
    fake.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    fake.push_event(ProviderEvent::MessagePosted(msg(
        "c1",
        "124.000001",
        "m124",
    )));
    cx.run_until_parked();
    assert_eq!(
        stored(&*store).len(),
        124,
        "the reconnect caught up from the newest kept message: {:?}",
        fake.calls()
    );
    assert!(gaps(&*store).is_empty());
}

#[gpui::test]
fn the_bootstrap_before_the_cache_still_catches_up(cx: &mut TestAppContext) {
    let store = GateStore::new();
    keep(&store.inner, run(1, 3));
    let release = store.hold_conversations();
    let fake = server(run(1, 130));
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    open_c1(cx, &s);
    assert_eq!(
        stored(&store.inner).len(),
        130,
        "the starts came from the store, not from the late cache answer: {:?}",
        fake.calls()
    );
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(stored(&store.inner).len(), 130);
    assert_eq!(texts(&s, cx).last().map(String::as_str), Some("m130"));
}

#[gpui::test]
fn a_refetch_page_that_misses_every_kept_row_marks_the_hole(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 200));
    // The server no longer has what was kept and holds 300 newer messages.
    let fake = server(run(1000, 300));
    fake.set_counts(Vec::new());
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    open_c1(cx, &s);
    let shown = texts(&s, cx);
    assert_eq!(shown.len(), 200, "the whole painted window was refetched");
    assert_eq!(shown.first().map(String::as_str), Some("m1100"));
    assert_eq!(
        gaps(&*store),
        vec![Gap {
            conversation: cid("c1"),
            after: ts("200.000001"),
            before: ts("1100.000001"),
        }]
    );
}

#[gpui::test]
fn a_conversation_opened_empty_paints_from_the_store_and_is_reconciled(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 120));
    // A newer conversation takes the start paint.
    futures::executor::block_on(async {
        store
            .apply(&ws(), PersistOp::Conversations(vec![conv("c2", "random")]))
            .await
            .unwrap();
        store
            .apply(
                &ws(),
                PersistOp::Messages {
                    conversation: cid("c2"),
                    messages: vec![msg("c2", "5000.000001", "other")],
                },
            )
            .await
            .unwrap();
    });
    // The server lost m100 and shows the rest.
    let mut served = run(1, 120);
    served.retain(|m| &*m.text != "m100");
    let fake = server(served);
    fake.add_conversation(conv("c2", "random"));
    fake.set_counts(Vec::new());
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    fake.hold(Op::History);
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(texts(&s, cx).len(), 50, "the newest kept page, at once");
    // Scrolling up before the server answered: the store's next page.
    s.update(cx, |s, cx| TimelineSource::load_older(s, cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(texts(&s, cx).len(), 100);
    fake.release();
    cx.run_until_parked();
    let shown = texts(&s, cx);
    assert!(
        !shown.iter().any(|t| t == "m100"),
        "deleted on the server: reconciled although a store page landed first"
    );
    assert_eq!(shown.first().map(String::as_str), Some("m21"));
    assert!(!stored(&*store).iter().any(|t| t == "m100"));
}

#[gpui::test]
fn a_refetch_that_failed_is_retried_at_the_reconnect(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let mut served = run(1, 3);
    served.remove(1);
    let fake = server(served);
    fake.hold(Op::Bootstrap);
    let s = start(cx, &fake, &store);
    fake.fail_next(Op::History, ProviderError::Network("down".into()));
    fake.release();
    cx.run_until_parked();
    open_c1(cx, &s);
    assert_eq!(
        texts(&s, cx),
        ["m1", "m2", "m3"],
        "the failed page changed nothing"
    );
    fake.push_event(ProviderEvent::Disconnected);
    fake.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    assert_eq!(texts(&s, cx), ["m1", "m3"], "reconciled at the reconnect");
}

#[gpui::test]
fn counts_that_fail_leave_the_starts_for_the_next_try(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let fake = server(run(1, 130));
    fake.fail_next(Op::Counts, ProviderError::Network("down".into()));
    let _s = start(cx, &fake, &store);
    connect(cx, &fake);
    assert_eq!(calls_between(&fake), 0, "nothing planned without counts");
    fake.push_event(ProviderEvent::Disconnected);
    fake.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    assert_eq!(stored(&*store).len(), 130, "the next try caught up");
}

#[gpui::test]
fn a_job_that_fails_midway_leaves_a_gap_for_scrolling_up(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let fake = server(run(1, 253));
    fake.fail_after(Op::HistoryBetween, 1, ProviderError::Network("down".into()));
    let _s = start(cx, &fake, &store);
    connect(cx, &fake);
    assert_eq!(stored(&*store).len(), 103, "the first page landed");
    assert_eq!(gaps(&*store).len(), 1, "the rest is marked, not skipped");
    // As on desktop the rest is the gap's: a reconnect does not refetch it,
    // scrolling up fills it.
    fake.push_event(ProviderEvent::Disconnected);
    fake.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    assert_eq!(gaps(&*store).len(), 1, "still marked");
}

#[gpui::test]
fn a_job_that_failed_outright_is_retried_at_the_reconnect(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let fake = server(run(1, 253));
    fake.fail_next(Op::HistoryBetween, ProviderError::Network("down".into()));
    let _s = start(cx, &fake, &store);
    connect(cx, &fake);
    assert_eq!(stored(&*store).len(), 3, "nothing arrived");
    fake.push_event(ProviderEvent::Disconnected);
    fake.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    assert_eq!(stored(&*store).len(), 253, "{:?}", fake.calls());
    assert!(gaps(&*store).is_empty(), "the hole was closed");
}

#[gpui::test]
fn a_reconnect_during_a_catch_up_leaves_one_complete_history(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let fake = server(run(1, 130));
    fake.hold(Op::HistoryBetween);
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    fake.push_event(ProviderEvent::Disconnected);
    fake.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    fake.release();
    cx.run_until_parked();
    open_c1(cx, &s);
    assert_eq!(stored(&*store).len(), 130);
    assert!(gaps(&*store).is_empty());
}

#[gpui::test]
fn signing_out_stops_the_catch_up_and_leaves_nothing_behind(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    futures::executor::block_on(async {
        store
            .apply(&ws(), PersistOp::Conversations(vec![conv("c2", "random")]))
            .await
            .unwrap();
        store
            .apply(
                &ws(),
                PersistOp::Messages {
                    conversation: cid("c2"),
                    messages: vec![msg("c2", "1.000001", "kept")],
                },
            )
            .await
            .unwrap();
    });
    let fake = server(run(1, 10));
    fake.add_conversation(conv("c2", "random"));
    fake.add_messages(
        &cid("c2"),
        vec![msg("c2", "1.000001", "kept"), msg("c2", "2.000001", "new")],
    );
    let mut counts = counts_at("10.000001");
    counts.push(ConversationCounts {
        conversation: cid("c2"),
        latest: Some(ts("2.000001")),
        last_read: None,
        unread: false,
        mentions: 0,
        thread_mentions: 0,
    });
    fake.set_counts(counts);
    fake.hold(Op::HistoryBetween);
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    assert_eq!(calls_between(&fake), 1, "the first job is in flight");
    let gone = s.update(cx, |s, cx| s.teardown(cx));
    fake.release();
    cx.run_until_parked();
    futures::executor::block_on(gone);
    assert_eq!(calls_between(&fake), 1, "no job started after the sign-out");
    assert!(stored(&*store).is_empty());
}

#[gpui::test]
fn a_gap_fill_in_flight_is_not_asked_twice(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 2));
    let mut all = run(1, 2);
    all.extend(run(1000, 600));
    let fake = server(all);
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    open_c1(cx, &s);
    assert!(!gaps(&*store).is_empty());
    let base = calls_between(&fake);
    fake.hold(Op::HistoryBetween);
    // Up through the kept pages to the hole.
    for _ in 0..30 {
        if calls_between(&fake) > base {
            break;
        }
        s.update(cx, |s, cx| TimelineSource::load_older(s, cid("c1"), cx));
        cx.run_until_parked();
    }
    let first = calls_between(&fake);
    assert_eq!(first, base + 1, "one fill asked");
    s.update(cx, |s, cx| TimelineSource::load_older(s, cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(calls_between(&fake), first, "the fill is still in flight");
}

/// A newer conversation takes the start paint, so c1 is painted only when
/// it is opened.
fn newer_other(store: &impl Store) {
    futures::executor::block_on(async {
        store
            .apply(&ws(), PersistOp::Conversations(vec![conv("c2", "random")]))
            .await
            .unwrap();
        store
            .apply(
                &ws(),
                PersistOp::Messages {
                    conversation: cid("c2"),
                    messages: vec![msg("c2", "5000.000001", "other")],
                },
            )
            .await
            .unwrap();
    });
}

fn shell_on<'a>(
    cx: &'a mut TestAppContext,
    s: &Entity<WebSession>,
) -> (Entity<Shell>, &'a mut VisualTestContext) {
    let s = s.clone();
    cx.add_window_view(|window, cx| Shell::new(s, "w1".into(), window, cx))
}

fn go(shell: &Entity<Shell>, cx: &mut VisualTestContext, c: &str) {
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

#[gpui::test]
fn an_address_opens_a_kept_conversation_before_the_server_answers(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let fake = server(run(1, 3));
    fake.hang_bootstrap();
    let s = start(cx, &fake, &store);
    let (shell, vcx) = shell_on(cx, &s);
    go(&shell, vcx, "c1");
    assert!(!s.read_with(vcx, |s, _| s.ready()));
    assert_eq!(
        shell.read_with(vcx, |s, _| s.conversation().cloned()),
        Some(cid("c1")),
        "the pane is up with the kept messages"
    );
    assert_eq!(texts(&s, vcx), ["m1", "m2", "m3"]);
}

#[gpui::test]
fn an_unknown_address_waits_for_the_server_before_it_is_not_found(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let fake = server(run(1, 3));
    fake.hold(Op::Bootstrap);
    let s = start(cx, &fake, &store);
    let (shell, vcx) = shell_on(cx, &s);
    go(&shell, vcx, "nope");
    shell.read_with(vcx, |s, _| assert!(s.not_found().is_none()));
    fake.release();
    vcx.run_until_parked();
    shell.read_with(vcx, |s, _| assert_eq!(s.not_found(), Some(&cid("nope"))));
}

#[gpui::test]
fn a_kept_conversation_the_server_no_longer_lists_is_not_found(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    futures::executor::block_on(store.apply(
        &ws(),
        PersistOp::Conversations(vec![conv("c1", "general"), conv("c9", "old")]),
    ))
    .unwrap();
    let fake = server(run(1, 3));
    fake.hold(Op::Bootstrap);
    let s = start(cx, &fake, &store);
    let (shell, vcx) = shell_on(cx, &s);
    go(&shell, vcx, "c9");
    assert_eq!(
        shell.read_with(vcx, |s, _| s.conversation().cloned()),
        Some(cid("c9"))
    );
    fake.release();
    vcx.run_until_parked();
    shell.read_with(vcx, |s, _| {
        assert!(s.conversation().is_none());
        assert_eq!(s.not_found(), Some(&cid("c9")));
    });
}

#[gpui::test]
fn the_badges_do_not_wait_for_a_store_read(cx: &mut TestAppContext) {
    let store = GateStore::new();
    keep(&store.inner, run(1, 3));
    store.hang_latest();
    let fake = server(run(1, 3));
    let mut counts = counts_at("3.000001");
    counts[0].unread = true;
    counts[0].mentions = 2;
    fake.set_counts(counts);
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    let mentions = s.read_with(cx, |s, _| s.state().conversations[&cid("c1")].mentions);
    assert_eq!(mentions, 2, "counts applied while the starts are unread");
}

#[gpui::test]
fn a_page_stored_while_the_socket_is_down_does_not_move_the_catch_up_start(
    cx: &mut TestAppContext,
) {
    let store = GateStore::new();
    keep(&store.inner, run(1, 3));
    let fake = server(run(1, 3));
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    // A live post: the store ends at 4 when the socket drops.
    fake.push_event(ProviderEvent::MessagePosted(msg("c1", "4.000001", "m4")));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Disconnected);
    cx.run_until_parked();
    // Posted while away. The kept rows are still being read when the page
    // for c1 lands, so nothing flags a hole: only the start knows.
    fake.add_messages(&cid("c1"), run(5, 395));
    fake.set_counts(counts_at("399.000001"));
    let release = store.hold_messages();
    open_c1(cx, &s);
    cx.run_until_parked();
    assert!(
        stored(&store.inner).len() < 399,
        "only the newest page so far"
    );
    fake.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    assert_eq!(
        stored(&store.inner).len(),
        399,
        "the catch-up started where the store ended at the disconnect"
    );
    drop(release);
}

#[gpui::test]
fn a_catch_up_that_lands_after_a_window_replace_closes_its_gap(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let fake = server(run(1, 403));
    fake.hold(Op::HistoryBetween);
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    open_c1(cx, &s);
    assert!(
        !gaps(&*store).is_empty(),
        "the page misses the kept rows: {:?}",
        fake.calls()
    );
    fake.release();
    cx.run_until_parked();
    let shown = texts(&s, cx);
    assert_eq!(shown.len(), 200);
    assert_eq!(shown.last().map(String::as_str), Some("m403"));
    assert_eq!(stored(&*store).len(), 403);
    assert!(gaps(&*store).is_empty(), "the catch-up filled the hole");
}

#[gpui::test]
fn signing_out_during_a_store_read_paints_nothing(cx: &mut TestAppContext) {
    let store = GateStore::new();
    keep(&store.inner, run(1, 3));
    newer_other(&store.inner);
    let fake = server(run(1, 3));
    fake.add_conversation(conv("c2", "random"));
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    let release = store.hold_messages();
    fake.hold(Op::History);
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    assert!(texts(&s, cx).is_empty(), "the read is still out");
    let gone = s.update(cx, |s, cx| s.teardown(cx));
    release.send(()).unwrap();
    cx.run_until_parked();
    futures::executor::block_on(gone);
    assert!(
        texts(&s, cx).is_empty(),
        "the late read painted nothing: {:?}",
        texts(&s, cx)
    );
}

#[gpui::test]
fn scrolling_before_the_server_answers_is_reconciled_when_it_does(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 120));
    newer_other(&*store);
    let mut served = run(1, 120);
    served.retain(|m| &*m.text != "m100");
    let fake = server(served);
    fake.add_conversation(conv("c2", "random"));
    fake.hold(Op::Bootstrap);
    fake.hold(Op::History);
    let s = start(cx, &fake, &store);
    // A click in the sidebar, then scrolling up, before the list is known.
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    assert!(!s.read_with(cx, |s, _| s.ready()));
    assert_eq!(texts(&s, cx).len(), 50, "the first page");
    s.update(cx, |s, cx| TimelineSource::load_older(s, cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(texts(&s, cx).len(), 100, "the store's next page");
    fake.release();
    cx.run_until_parked();
    let shown = texts(&s, cx);
    assert!(!shown.iter().any(|t| t == "m100"), "deleted on the server");
    assert!(!stored(&*store).iter().any(|t| t == "m100"));
    assert!(
        !s.read_with(cx, |s, _| s.state().windows[&cid("c1")].is_painted()),
        "reconciled"
    );
}

#[gpui::test]
fn only_the_older_answer_frees_load_more(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(298, 3));
    let fake = server(run(1, 300));
    fake.hang_bootstrap();
    let s = start(cx, &fake, &store);
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    // The store has nothing older: the provider is asked, and slow.
    fake.hold(Op::History);
    s.update(cx, |s, cx| TimelineSource::load_older(s, cid("c1"), cx));
    cx.run_until_parked();
    // The connection comes back: the painted window's newest page is asked too.
    fake.release_bootstrap();
    fake.push_event(ProviderEvent::Disconnected);
    fake.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    let asked = fake.request_count();
    // The newest page answers; the older one is still out.
    fake.release_newest();
    cx.run_until_parked();
    s.update(cx, |s, cx| TimelineSource::load_older(s, cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(
        fake.request_count(),
        asked,
        "a second load more while the first is in flight asks nothing"
    );
}

#[gpui::test]
fn an_empty_older_answer_does_not_wipe_a_short_kept_conversation(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let mut served = run(1, 3);
    served.remove(1);
    let fake = server(served);
    fake.hold(Op::History);
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    open_c1(cx, &s);
    // The refetch page is out (slow); scrolling up asks the provider for
    // history older than the oldest kept row, and it has none.
    s.update(cx, |s, cx| TimelineSource::load_older(s, cid("c1"), cx));
    cx.run_until_parked();
    // The older answer (empty) lands first.
    fake.release_newest();
    cx.run_until_parked();
    assert_eq!(texts(&s, cx), ["m1", "m2", "m3"], "nothing forgotten");
    assert_eq!(stored(&*store), ["m1", "m2", "m3"], "nothing deleted");
    // Then the refetch page reconciles as usual.
    fake.release();
    cx.run_until_parked();
    assert_eq!(texts(&s, cx), ["m1", "m3"]);
    assert_eq!(stored(&*store), ["m1", "m3"]);
}

#[gpui::test]
fn a_stale_counts_answer_does_not_consume_the_fresh_starts(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let fake = server(run(1, 3));
    fake.hold(Op::Counts);
    let _s = start(cx, &fake, &store);
    connect(cx, &fake);
    // The first bootstrap's counts are still out (slow) when the socket drops
    // and comes back with more than a page posted meanwhile.
    fake.push_event(ProviderEvent::Disconnected);
    cx.run_until_parked();
    fake.add_messages(&cid("c1"), run(4, 120));
    fake.set_counts(counts_at("123.000001"));
    fake.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    // The older request answers last-but-first: its counts predate the posts.
    fake.release_oldest();
    cx.run_until_parked();
    fake.release();
    cx.run_until_parked();
    assert_eq!(
        stored(&*store).len(),
        123,
        "the reconnect still caught up: {:?}",
        fake.calls()
    );
}

#[gpui::test]
fn a_counts_answer_from_before_a_reconnect_does_not_consume_the_new_starts(
    cx: &mut TestAppContext,
) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let fake = server(run(1, 3));
    fake.hold(Op::Counts);
    let _s = start(cx, &fake, &store);
    connect(cx, &fake);
    fake.push_event(ProviderEvent::Disconnected);
    cx.run_until_parked();
    fake.add_messages(&cid("c1"), run(4, 120));
    fake.set_counts(counts_at("123.000001"));
    // The new bootstrap is slow: the old counts land before it answers.
    fake.hold(Op::Bootstrap);
    fake.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    fake.release_oldest();
    cx.run_until_parked();
    fake.release();
    cx.run_until_parked();
    assert_eq!(
        stored(&*store).len(),
        123,
        "the reconnect still caught up: {:?}",
        fake.calls()
    );
}

#[gpui::test]
fn a_held_counts_answer_is_not_planned_after_a_reconnect(cx: &mut TestAppContext) {
    let store = GateStore::new();
    keep(&store.inner, run(1, 3));
    let fake = server(run(1, 3));
    fake.hold(Op::Bootstrap);
    // The startup read of where the store ends is slow.
    let gate = store.hold_latest();
    let _s = start(cx, &fake, &store);
    connect(cx, &fake);
    // The first counts land while that read is out: they are held.
    fake.release();
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Disconnected);
    cx.run_until_parked();
    fake.add_messages(&cid("c1"), run(4, 120));
    fake.set_counts(counts_at("123.000001"));
    fake.hold(Op::Bootstrap);
    fake.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    // The startup read answers: the held counts must not be planned now.
    gate.send(()).ok();
    cx.run_until_parked();
    fake.release();
    cx.run_until_parked();
    assert_eq!(
        stored(&store.inner).len(),
        123,
        "the reconnect still caught up: {:?}",
        fake.calls()
    );
}

#[gpui::test]
fn a_stale_counts_answer_does_not_move_the_badges_back(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let fake = server(run(1, 3));
    fake.hold(Op::Counts);
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    fake.push_event(ProviderEvent::Disconnected);
    cx.run_until_parked();
    let mut fresh = counts_at("3.000001");
    fresh[0].mentions = 5;
    fake.set_counts(fresh);
    fake.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    // The fresh counts land, then the stale ones asked for earlier.
    fake.release_newest();
    cx.run_until_parked();
    fake.release_oldest();
    cx.run_until_parked();
    let mentions = s.read_with(cx, |s, _| s.state().conversations[&cid("c1")].mentions);
    assert_eq!(mentions, 5, "the stale answer was dropped");
}

#[gpui::test]
fn an_unreadable_store_page_does_not_stand_for_the_refetch_page(cx: &mut TestAppContext) {
    let store = GateStore::new();
    keep(&store.inner, run(1, 120));
    newer_other(&store.inner);
    let mut served = run(1, 120);
    served.retain(|m| &*m.text != "m100");
    let fake = server(served);
    fake.add_conversation(conv("c2", "random"));
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    fake.hold(Op::History);
    open_c1(cx, &s);
    assert_eq!(texts(&s, cx).len(), 50, "the kept page, refetch out");
    // Scrolling up: the store has older rows, but reading them fails.
    store.fail_message_read(2);
    s.update(cx, |s, cx| TimelineSource::load_older(s, cid("c1"), cx));
    cx.run_until_parked();
    fake.release();
    cx.run_until_parked();
    assert!(
        !texts(&s, cx).iter().any(|t| t == "m100"),
        "deleted on the server"
    );
    assert!(!stored(&store.inner).iter().any(|t| t == "m100"));
}

#[gpui::test]
fn counts_from_before_a_failed_reconnect_bootstrap_still_move_the_badges(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let fake = server(run(1, 3));
    let mut counts = counts_at("3.000001");
    counts[0].unread = true;
    counts[0].mentions = 4;
    fake.set_counts(counts);
    fake.hold(Op::Counts);
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    // The counts are still out when the socket drops and comes back, and the
    // bootstrap that follows fails (nothing asks again).
    fake.push_event(ProviderEvent::Disconnected);
    cx.run_until_parked();
    fake.fail_next(Op::Bootstrap, ProviderError::Network("down".into()));
    fake.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    fake.release();
    cx.run_until_parked();
    let mentions = s.read_with(cx, |s, _| s.state().conversations[&cid("c1")].mentions);
    assert_eq!(mentions, 4, "the old answer still moved the badges");
}

#[gpui::test]
fn a_load_more_page_that_lost_its_row_meanwhile_is_asked_again_and_shown(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    let fake = server(run(1, 120));
    fake.set_counts(Vec::new());
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    open_c1(cx, &s);
    assert_eq!(texts(&s, cx).first().map(String::as_str), Some("m71"));
    // Load more is out (slow) below m71 when m71 is deleted.
    fake.hold(Op::History);
    s.update(cx, |s, cx| TimelineSource::load_older(s, cid("c1"), cx));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::MessageDeleted(mid("c1", "71.000001")));
    cx.run_until_parked();
    fake.release();
    cx.run_until_parked();
    // No further scroll: the older rows are on screen already.
    let shown = texts(&s, cx);
    assert!(
        shown.iter().any(|t| t == "m30"),
        "older rows shown without scrolling again: {:?}",
        shown.first()
    );
}

#[gpui::test]
fn a_scroll_while_the_reducer_asks_again_adds_no_second_page(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    let fake = server(run(1, 300));
    fake.set_counts(Vec::new());
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    open_c1(cx, &s);
    assert_eq!(texts(&s, cx).len(), 50);
    fake.hold(Op::History);
    s.update(cx, |s, cx| TimelineSource::load_older(s, cid("c1"), cx));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::MessageDeleted(mid("c1", "251.000001")));
    cx.run_until_parked();
    // Only the first answer: it does not join, so the reducer asks again.
    fake.release_newest();
    cx.run_until_parked();
    let asked = fake.request_count();
    // The timeline re-renders and asks for older rows from the same anchor.
    s.update(cx, |s, cx| TimelineSource::load_older(s, cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(
        fake.request_count(),
        asked,
        "the re-ask is in flight: a second load more asks nothing"
    );
    fake.release();
    cx.run_until_parked();
    assert_eq!(texts(&s, cx).len(), 99, "exactly one page was added");
}

fn history_calls(fake: &FakeProvider) -> usize {
    fake.calls()
        .iter()
        .filter(|c| matches!(c, Call::HistoryBetween { .. }))
        .count()
}

/// A flapping link: a second reconnect while the first catch-up is still in
/// flight queues behind it instead of starting a second runner.
#[gpui::test]
fn overlapping_reconnects_run_one_catch_up_at_a_time(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let fake = server(run(1, 3));
    let _s = start(cx, &fake, &store);
    connect(cx, &fake);
    // Not open: an open conversation's refetched page would move the start.
    fake.push_event(ProviderEvent::Disconnected);
    cx.run_until_parked();
    fake.add_messages(&cid("c1"), run(4, 20));
    fake.set_counts(counts_at("23.000001"));
    fake.hold(Op::HistoryBetween);
    fake.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Disconnected);
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    assert_eq!(history_calls(&fake), 1, "one in flight: {:?}", fake.calls());
    fake.release();
    cx.run_until_parked();
    assert_eq!(stored(&*store).len(), 23);
    assert!(gaps(&*store).is_empty());
}

/// The sidebar's motion waits for the counts of each sync, the first and every
/// reconnect's (`docs/design/motion.md`).
#[gpui::test]
fn the_session_is_synced_only_once_the_counts_are_in(cx: &mut TestAppContext) {
    let store = Arc::new(MemoryStore::default());
    keep(&*store, run(1, 3));
    let fake = server(run(1, 3));
    fake.hold(Op::Counts);
    let s = start(cx, &fake, &store);
    connect(cx, &fake);
    let synced = |cx: &TestAppContext| s.read_with(cx, |s, _| components::SidebarSource::synced(s));
    assert!(!synced(cx), "the counts have not answered");
    fake.release();
    cx.run_until_parked();
    assert!(synced(cx));

    fake.hold(Op::Counts);
    fake.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    assert!(!synced(cx), "catching up");
    fake.release();
    cx.run_until_parked();
    assert!(synced(cx));
}
