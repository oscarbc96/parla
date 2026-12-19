//! Marking read, the typing signal and indicator, and presence watching, on
//! the web session against the fake provider.

use std::sync::Arc;
use std::time::Duration;

use components::{ComposerSource, TimelineSource};
use domain::test_support::Op;
use domain::test_support::{Call, FakeProvider, cid, conv, member, msg, uid};
use domain::{
    Capabilities, ChatProvider, ConversationCounts, ConversationKind, MessageTs, ProviderError,
    ProviderEvent, TYPING_TTL,
};
use gpui::{AppContext as _, Entity, TestAppContext};
use parla_web::WebSession;

fn caps(on: bool) -> Capabilities {
    Capabilities {
        read_state: on,
        typing: on,
        presence_watch: on,
        ..Capabilities::default()
    }
}

fn provider(on: bool) -> Arc<FakeProvider> {
    let p = FakeProvider::new("w1", uid("u1")).with_capabilities(caps(on));
    p.add_member(member("u1", "Ana"));
    p.add_member(member("u2", "Ben"));
    p.add_member(member("u3", "Cy"));
    p.add_conversation(conv("c1", "general"));
    for (id, peer) in [("d2", "u2"), ("d3", "u3")] {
        let mut d = conv(id, peer);
        d.kind = ConversationKind::Direct;
        d.peer = Some(uid(peer));
        p.add_conversation(d);
    }
    p.add_messages(&cid("c1"), vec![msg("c1", "1.000001", "hello")]);
    Arc::new(p)
}

fn session(cx: &mut TestAppContext, fake: &Arc<FakeProvider>) -> Entity<WebSession> {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
    let p: Arc<dyn ChatProvider> = fake.clone();
    let s = cx.new(|cx| WebSession::start(p, cx));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    s
}

fn focus(s: &Entity<WebSession>, cx: &mut TestAppContext, c: &str) {
    s.update(cx, |s, cx| {
        s.open(cid(c), cx);
        TimelineSource::focus(s, cid(c), true, true, cx);
    });
    cx.run_until_parked();
}

fn mark_reads(p: &FakeProvider) -> Vec<MessageTs> {
    p.calls()
        .into_iter()
        .filter_map(|c| match c {
            Call::MarkRead { ts, .. } => Some(ts),
            _ => None,
        })
        .collect()
}

fn typings(p: &FakeProvider) -> usize {
    p.calls()
        .iter()
        .filter(|c| matches!(c, Call::Typing { .. }))
        .count()
}

fn watches(p: &FakeProvider) -> Vec<Vec<domain::UserId>> {
    p.calls()
        .into_iter()
        .filter_map(|c| match c {
            Call::WatchPresence(u) => Some(u),
            _ => None,
        })
        .collect()
}

fn type_in(s: &Entity<WebSession>, cx: &mut TestAppContext, c: &str) {
    cx.update(|cx| {
        s.update(cx, |s, cx| ComposerSource::typed(s, cid(c), None, cx));
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_burst_of_reads_makes_one_call_with_the_latest(cx: &mut TestAppContext) {
    let p = provider(true);
    let s = session(cx, &p);
    focus(&s, cx, "c1");
    let before = mark_reads(&p).len();
    // Four posts in one batch: four read requests while one is on the wire.
    for t in ["2.000001", "3.000001", "4.000001", "5.000001"] {
        p.push_event(ProviderEvent::MessagePosted(msg("c1", t, "x")));
    }
    cx.run_until_parked();
    let reads = mark_reads(&p);
    let new = &reads[before..];
    assert!(new.len() <= 2, "coalesced, got {new:?}");
    assert_eq!(new.last().map(|t| &*t.0), Some("5.000001"));
    // The reducer is told the last one settled: unread stays clear.
    s.read_with(cx, |s, _| {
        assert!(!s.state().conversations[&cid("c1")].unread)
    });
}

#[gpui::test]
fn reads_without_the_capability_make_no_call(cx: &mut TestAppContext) {
    let p = provider(false);
    let s = session(cx, &p);
    focus(&s, cx, "c1");
    p.push_event(ProviderEvent::MessagePosted(msg("c1", "2.000001", "x")));
    cx.run_until_parked();
    assert!(mark_reads(&p).is_empty());
    // The reducer keeps nothing for what the provider cannot do.
    s.read_with(cx, |s, _| assert!(s.state().presence_watch.is_empty()));
}

#[gpui::test]
fn typing_is_sent_at_most_once_per_window(cx: &mut TestAppContext) {
    let p = provider(true);
    let s = session(cx, &p);
    type_in(&s, cx, "c1");
    type_in(&s, cx, "c1");
    type_in(&s, cx, "c1");
    assert_eq!(typings(&p), 1);
    // Another conversation has its own window.
    type_in(&s, cx, "d2");
    assert_eq!(typings(&p), 2);
}

#[gpui::test]
fn a_typing_indicator_shows_and_expires_with_one_wake(cx: &mut TestAppContext) {
    let p = provider(true);
    let s = session(cx, &p);
    let typers = |cx: &TestAppContext| {
        s.read_with(cx, |s, _| ComposerSource::typing(s, &cid("c1"), None).len())
    };
    assert!(!s.read_with(cx, |s, _| s.typing_wake_armed()));
    let ev = || ProviderEvent::Typing {
        conversation: cid("c1"),
        user: uid("u2"),
        thread: None,
    };
    p.push_event(ev());
    cx.run_until_parked();
    assert_eq!(typers(cx), 1);
    assert!(s.read_with(cx, |s, _| s.typing_wake_armed()));
    // A second person: still one wake, at the earliest expiry.
    p.push_event(ProviderEvent::Typing {
        conversation: cid("c1"),
        user: uid("u3"),
        thread: None,
    });
    cx.run_until_parked();
    assert_eq!(typers(cx), 2);
    assert!(s.read_with(cx, |s, _| s.typing_wake_armed()));
    // The first expires; the second, a hair later, keeps one wake armed.
    cx.executor()
        .advance_clock(TYPING_TTL + Duration::from_millis(10));
    cx.run_until_parked();
    assert_eq!(typers(cx), 1);
    assert!(s.read_with(cx, |s, _| s.typing_wake_armed()));
    cx.executor()
        .advance_clock(TYPING_TTL + Duration::from_millis(10));
    cx.run_until_parked();
    s.read_with(cx, |s, _| {
        assert!(s.state().typers(&cid("c1"), None).is_empty());
        assert!(!s.typing_wake_armed(), "no wake left when nobody types");
    });
}

#[gpui::test]
fn the_presence_watch_follows_the_visible_rows(cx: &mut TestAppContext) {
    let p = provider(true);
    let s = session(cx, &p);
    assert_eq!(watches(&p), vec![vec![uid("u2"), uid("u3")]]);
    // Unrelated activity and opening a row in the set: no new call.
    p.push_event(ProviderEvent::MessagePosted(msg("c1", "2.000001", "x")));
    cx.run_until_parked();
    s.update(cx, |s, cx| s.open(cid("d2"), cx));
    cx.run_until_parked();
    assert_eq!(watches(&p).len(), 1);
    // A direct message that leaves the list leaves the set.
    let mut gone = domain::ConversationMeta::new(cid("d3"));
    gone.is_archived = Some(true);
    p.push_event(ProviderEvent::ConversationMetaChanged(gone));
    cx.run_until_parked();
    assert_eq!(watches(&p).last(), Some(&vec![uid("u2")]));
}

fn focus_with(
    s: &Entity<WebSession>,
    cx: &mut TestAppContext,
    c: &str,
    bottom: bool,
    active: bool,
) {
    s.update(cx, |s, cx| {
        s.open(cid(c), cx);
        TimelineSource::focus(s, cid(c), bottom, active, cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn closing_the_conversation_stops_reading_it(cx: &mut TestAppContext) {
    let p = provider(true);
    let s = session(cx, &p);
    focus(&s, cx, "c1");
    s.update(cx, |s, cx| s.close(cx));
    cx.run_until_parked();
    let before = mark_reads(&p).len();
    p.push_event(ProviderEvent::MessagePosted(msg("c1", "2.000001", "x")));
    cx.run_until_parked();
    assert_eq!(
        mark_reads(&p).len(),
        before,
        "nothing on screen, nothing read"
    );
    s.read_with(cx, |s, _| {
        assert!(s.state().conversations[&cid("c1")].unread)
    });
}

#[gpui::test]
fn an_inactive_window_or_a_scrolled_up_view_reads_nothing(cx: &mut TestAppContext) {
    for (bottom, active) in [(true, false), (false, true)] {
        let p = provider(true);
        let s = session(cx, &p);
        focus_with(&s, cx, "c1", bottom, active);
        let before = mark_reads(&p).len();
        p.push_event(ProviderEvent::MessagePosted(msg("c1", "2.000001", "x")));
        cx.run_until_parked();
        assert_eq!(
            mark_reads(&p).len(),
            before,
            "bottom {bottom} active {active}"
        );
        s.read_with(cx, |s, _| {
            assert!(s.state().conversations[&cid("c1")].unread)
        });
    }
}

#[gpui::test]
fn a_failed_mark_is_settled_as_failed(cx: &mut TestAppContext) {
    let p = provider(true);
    let s = session(cx, &p);
    // Focus first: the loaded page is marked read once it lands (core's
    // `history_loaded`), so the failure is injected for the next mark.
    focus(&s, cx, "c1");
    p.fail_next(Op::MarkRead, ProviderError::Network("down".into()));
    p.push_event(ProviderEvent::MessagePosted(msg("c1", "2.000001", "x")));
    cx.run_until_parked();
    s.read_with(cx, |s, _| assert_eq!(s.state().read_mark(&cid("c1")), None));
}

#[gpui::test]
fn a_successful_mark_is_settled_as_confirmed(cx: &mut TestAppContext) {
    let p = provider(true);
    let s = session(cx, &p);
    focus(&s, cx, "c1");
    p.push_event(ProviderEvent::MessagePosted(msg("c1", "2.000001", "x")));
    cx.run_until_parked();
    s.read_with(cx, |s, _| {
        assert_eq!(s.state().read_mark(&cid("c1")), Some(true))
    });
}

#[gpui::test]
fn a_mark_the_provider_cannot_take_is_settled_as_failed(cx: &mut TestAppContext) {
    let p = provider(false);
    let s = session(cx, &p);
    focus(&s, cx, "c1");
    p.push_event(ProviderEvent::MessagePosted(msg("c1", "2.000001", "x")));
    cx.run_until_parked();
    assert!(mark_reads(&p).is_empty());
    s.read_with(cx, |s, _| assert_eq!(s.state().read_mark(&cid("c1")), None));
}

fn counts(c: &str, unread: bool, mentions: u32) -> ConversationCounts {
    ConversationCounts {
        conversation: cid(c),
        latest: None,
        last_read: None,
        unread,
        mentions,
        thread_mentions: 0,
    }
}

#[gpui::test]
fn counts_load_after_bootstrap_and_after_reconnect(cx: &mut TestAppContext) {
    let p = provider(true);
    p.set_counts(vec![counts("c1", true, 2)]);
    let s = session(cx, &p);
    s.read_with(cx, |s, _| {
        let c = &s.state().conversations[&cid("c1")];
        assert!(c.unread);
        assert_eq!(c.mentions, 2);
    });
    p.set_counts(vec![counts("c1", true, 5)]);
    p.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    s.read_with(cx, |s, _| {
        assert_eq!(s.state().conversations[&cid("c1")].mentions, 5)
    });
}

#[gpui::test]
fn counts_that_leave_the_people_alone_make_no_presence_call(cx: &mut TestAppContext) {
    let p = provider(true);
    let s = session(cx, &p);
    let _ = &s;
    assert_eq!(watches(&p).len(), 1);
    p.set_counts(vec![counts("c1", true, 1)]);
    p.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    assert_eq!(watches(&p).len(), 1);
}

#[gpui::test]
fn a_batch_of_list_changes_makes_one_presence_call(cx: &mut TestAppContext) {
    let p = provider(true);
    p.add_member(member("u4", "Di"));
    let mut d = conv("d4", "u4");
    d.kind = ConversationKind::Direct;
    d.peer = Some(uid("u4"));
    p.add_conversation(d);
    let s = session(cx, &p);
    let _ = &s;
    let before = watches(&p).len();
    for id in ["d2", "d3", "d4"] {
        let mut gone = domain::ConversationMeta::new(cid(id));
        gone.is_archived = Some(true);
        p.push_event(ProviderEvent::ConversationMetaChanged(gone));
    }
    cx.run_until_parked();
    let w = watches(&p);
    assert_eq!(w.len() - before, 1, "one call per batch, got {w:?}");
    assert_eq!(w.last(), Some(&Vec::new()));
}

#[gpui::test]
fn closing_a_direct_message_unwatches_its_peer(cx: &mut TestAppContext) {
    let p = provider(true);
    let s = session(cx, &p);
    s.update(cx, |s, cx| s.open(cid("d2"), cx));
    cx.run_until_parked();
    let mut gone = domain::ConversationMeta::new(cid("d2"));
    gone.is_archived = Some(true);
    p.push_event(ProviderEvent::ConversationMetaChanged(gone));
    cx.run_until_parked();
    // Still on screen as the open conversation: u2 stays watched.
    assert_eq!(watches(&p).last(), Some(&vec![uid("u2"), uid("u3")]));
    s.update(cx, |s, cx| s.close(cx));
    cx.run_until_parked();
    assert_eq!(watches(&p).last(), Some(&vec![uid("u3")]));
}
