//! The web session: the channel list, a conversation's live history and sending,
//! against the fake provider (the same reducer the desktop app runs).

use std::sync::Arc;

use components::{SidebarSource, TimelineSource};
use domain::test_support::{Call, FakeProvider, cid, conv, member, msg, uid};
use domain::{ChatProvider, ProviderEvent};
use gpui::{AppContext as _, Entity, TestAppContext};
use parla_web::WebSession;

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
}

fn provider() -> Arc<FakeProvider> {
    let p = FakeProvider::new("w1", uid("u1"));
    p.set_workspace_name("Acme");
    p.add_member(member("u1", "Ana"));
    p.add_member(member("u2", "Ben"));
    p.add_conversation(conv("c1", "general"));
    p.add_conversation(conv("c2", "random"));
    p.add_messages(
        &cid("c1"),
        vec![
            msg("c1", "1.000001", "hello"),
            msg("c1", "2.000001", "world"),
        ],
    );
    Arc::new(p)
}

fn session(cx: &mut TestAppContext, fake: &Arc<FakeProvider>) -> Entity<WebSession> {
    init(cx);
    let p: Arc<dyn ChatProvider> = fake.clone();
    let s = cx.new(|cx| WebSession::start(p, cx));
    cx.run_until_parked();
    // The socket is up (the real provider says so itself).
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    s
}

fn texts(s: &Entity<WebSession>, cx: &TestAppContext, c: &str) -> Vec<String> {
    s.read_with(cx, |s, _| {
        s.state()
            .windows
            .get(&cid(c))
            .map(|w| w.messages().iter().map(|m| m.text.to_string()).collect())
            .unwrap_or_default()
    })
}

#[gpui::test]
fn the_channel_list_comes_from_the_bootstrap(cx: &mut TestAppContext) {
    let s = session(cx, &provider());
    let names = cx.update(|cx| {
        s.read(cx)
            .rows(cx)
            .iter()
            .filter_map(|r| match r {
                components::SidebarRow::Conversation { label, .. } => Some(label.to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(names, vec!["general", "random"]);
    s.read_with(cx, |s, cx| {
        assert_eq!(s.workspace_name(cx).as_deref(), Some("Acme"));
    });
}

#[gpui::test]
fn opening_a_conversation_loads_its_history(cx: &mut TestAppContext) {
    let s = session(cx, &provider());
    assert!(
        texts(&s, cx, "c1").is_empty(),
        "not loaded before it is opened"
    );
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(texts(&s, cx, "c1"), ["hello", "world"]);
    s.read_with(cx, |s, _| assert_eq!(s.selected(), Some(&cid("c1"))));
}

#[gpui::test]
fn a_sent_message_goes_to_the_provider_and_shows(cx: &mut TestAppContext) {
    let p = provider();
    let s = session(cx, &p);
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    s.update(cx, |s, cx| s.send(cid("c1"), "hi there".into(), cx));
    cx.run_until_parked();
    assert!(
        p.calls()
            .iter()
            .any(|c| matches!(c, Call::Send { text, .. } if text == "hi there"))
    );
    assert_eq!(
        texts(&s, cx, "c1").last().map(String::as_str),
        Some("hi there")
    );
}

#[gpui::test]
fn a_live_message_appears_in_the_open_conversation(cx: &mut TestAppContext) {
    let p = provider();
    let s = session(cx, &p);
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    p.push_event(ProviderEvent::MessagePosted(msg("c1", "3.000001", "live")));
    cx.run_until_parked();
    assert_eq!(texts(&s, cx, "c1").last().map(String::as_str), Some("live"));
}

#[gpui::test]
fn a_failed_history_page_is_reported_and_can_be_retried(cx: &mut TestAppContext) {
    let p = provider();
    p.fail_next(
        domain::test_support::Op::History,
        domain::ProviderError::Network("x".into()),
    );
    let s = session(cx, &p);
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    s.read_with(cx, |s, _| {
        assert!(components::TimelineSource::history_failed(s, &cid("c1")))
    });
    s.update(cx, |s, cx| {
        components::TimelineSource::retry_history(s, cid("c1"), cx)
    });
    cx.run_until_parked();
    assert_eq!(texts(&s, cx, "c1"), ["hello", "world"]);
}

#[gpui::test]
fn a_refused_send_is_marked_failed_and_nothing_else_changes(cx: &mut TestAppContext) {
    let p = provider();
    let s = session(cx, &p);
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    p.fail_next(
        domain::test_support::Op::Send,
        domain::ProviderError::NotAllowed("read only".into()),
    );
    s.update(cx, |s, cx| s.send(cid("c1"), "lost".into(), cx));
    cx.run_until_parked();
    let state = s.read_with(cx, |s, _| {
        s.state().windows.get(&cid("c1")).and_then(|w| {
            w.messages()
                .last()
                .map(|m| (m.text.to_string(), m.state.clone()))
        })
    });
    let (text, delivery) = state.unwrap();
    assert_eq!(text, "lost", "it stays in the timeline to retry");
    assert!(
        matches!(delivery, domain::DeliveryState::Failed(_)),
        "{delivery:?}"
    );
    assert_eq!(texts(&s, cx, "c1").len(), 3);
}

#[gpui::test]
fn a_reconnect_fetches_what_came_while_the_socket_was_away(cx: &mut TestAppContext) {
    let p = provider();
    let s = session(cx, &p);
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(texts(&s, cx, "c1"), ["hello", "world"]);
    p.push_event(ProviderEvent::Disconnected);
    cx.run_until_parked();
    p.add_messages(&cid("c1"), vec![msg("c1", "3.000001", "missed")]);
    let before = p.request_count();
    p.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    assert!(p.request_count() > before, "bootstrap and history again");
    assert_eq!(
        texts(&s, cx, "c1").last().map(String::as_str),
        Some("missed")
    );
}

#[gpui::test]
fn a_failed_first_page_stops_loading(cx: &mut TestAppContext) {
    let p = provider();
    p.fail_next(
        domain::test_support::Op::History,
        domain::ProviderError::Network("x".into()),
    );
    let s = session(cx, &p);
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    s.read_with(cx, |s, _| assert!(!s.loading(&cid("c1"))));
}

struct Bracket;

impl domain::ContentEncoder for Bracket {
    fn encode(&self, t: &domain::ComposedText) -> String {
        format!("[{}]", t.text)
    }
}

#[gpui::test]
fn the_providers_encoder_makes_the_wire_text(cx: &mut TestAppContext) {
    let s = session(cx, &provider());
    let t = domain::ComposedText::plain("hi");
    s.read_with(cx, |s, _| {
        assert_eq!(components::ComposerSource::encode(s, &t), "hi");
    });
    s.update(cx, |s, _| s.set_encoder(Arc::new(Bracket)));
    s.read_with(cx, |s, _| {
        assert_eq!(components::ComposerSource::encode(s, &t), "[hi]");
    });
}

#[gpui::test]
fn a_conversation_the_workspace_lacks_is_known_after_the_bootstrap(cx: &mut TestAppContext) {
    let s = session(cx, &provider());
    s.read_with(cx, |s, _| {
        assert!(s.ready());
        assert!(s.knows(&cid("c1")));
        assert!(!s.knows(&cid("nope")));
    });
}

fn sends(p: &FakeProvider, text: &str) -> usize {
    p.calls()
        .iter()
        .filter(|c| matches!(c, Call::Send { text: t, .. } if t == text))
        .count()
}

fn last_state(
    s: &Entity<WebSession>,
    cx: &TestAppContext,
    c: &str,
) -> Vec<(String, domain::DeliveryState)> {
    s.read_with(cx, |s, _| {
        s.state()
            .windows
            .get(&cid(c))
            .map(|w| {
                w.messages()
                    .iter()
                    .map(|m| (m.text.to_string(), m.state.clone()))
                    .collect()
            })
            .unwrap_or_default()
    })
}

#[gpui::test]
fn a_send_lost_to_the_network_goes_again_on_its_own(cx: &mut TestAppContext) {
    let p = provider();
    let s = session(cx, &p);
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    p.fail_next(
        domain::test_support::Op::Send,
        domain::ProviderError::Network("down".into()),
    );
    s.update(cx, |s, cx| s.send(cid("c1"), "again".into(), cx));
    cx.run_until_parked();
    assert_eq!(sends(&p, "again"), 0, "the failed call is not recorded");
    // The outbox arms one retry timer; it fires once and the send goes out.
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(10));
    cx.run_until_parked();
    assert_eq!(sends(&p, "again"), 1, "retried");
    let rows = last_state(&s, cx, "c1");
    let mine: Vec<_> = rows.iter().filter(|(t, _)| t == "again").collect();
    assert_eq!(mine.len(), 1, "one row, no duplicate: {rows:?}");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(120));
    cx.run_until_parked();
    assert_eq!(sends(&p, "again"), 1, "nothing more is sent");
}

#[gpui::test]
fn a_send_lost_while_offline_goes_out_when_the_connection_returns(cx: &mut TestAppContext) {
    let p = provider();
    let s = session(cx, &p);
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    p.push_event(ProviderEvent::Disconnected);
    cx.run_until_parked();
    s.update(cx, |s, cx| s.send(cid("c1"), "later".into(), cx));
    cx.run_until_parked();
    assert_eq!(sends(&p, "later"), 0, "held while offline");
    let rows = last_state(&s, cx, "c1");
    assert!(
        rows.iter()
            .any(|(t, d)| t == "later" && matches!(d, domain::DeliveryState::Pending)),
        "{rows:?}"
    );
    p.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    assert_eq!(sends(&p, "later"), 1);
    let rows = last_state(&s, cx, "c1");
    assert_eq!(
        rows.iter().filter(|(t, _)| t == "later").count(),
        1,
        "{rows:?}"
    );
}

#[gpui::test]
fn a_refused_send_can_be_retried_and_not_duplicated(cx: &mut TestAppContext) {
    let p = provider();
    let s = session(cx, &p);
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    p.fail_next(
        domain::test_support::Op::Send,
        domain::ProviderError::NotAllowed("no".into()),
    );
    s.update(cx, |s, cx| s.send(cid("c1"), "retry me".into(), cx));
    cx.run_until_parked();
    let id = s
        .read_with(cx, |s, _| {
            s.state().windows[&cid("c1")]
                .messages()
                .iter()
                .find(|m| matches!(m.state, domain::DeliveryState::Failed(_)))
                .and_then(|m| m.client_msg_id.clone())
        })
        .expect("failed row");
    s.update(cx, |s, cx| TimelineSource::retry_send(s, id.clone(), cx));
    cx.run_until_parked();
    assert_eq!(sends(&p, "retry me"), 1);
    let rows = last_state(&s, cx, "c1");
    let mine: Vec<_> = rows.iter().filter(|(t, _)| t == "retry me").collect();
    assert_eq!(mine.len(), 1, "{rows:?}");
    assert!(!matches!(mine[0].1, domain::DeliveryState::Failed(_)));
}

#[gpui::test]
fn a_failed_send_can_be_discarded(cx: &mut TestAppContext) {
    let p = provider();
    let s = session(cx, &p);
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    p.fail_next(
        domain::test_support::Op::Send,
        domain::ProviderError::NotAllowed("no".into()),
    );
    s.update(cx, |s, cx| s.send(cid("c1"), "drop me".into(), cx));
    cx.run_until_parked();
    let id = s
        .read_with(cx, |s, _| {
            s.state().windows[&cid("c1")]
                .messages()
                .iter()
                .find(|m| matches!(m.state, domain::DeliveryState::Failed(_)))
                .and_then(|m| m.client_msg_id.clone())
        })
        .expect("failed row");
    s.update(cx, |s, cx| TimelineSource::discard_send(s, id, cx));
    cx.run_until_parked();
    assert!(!texts(&s, cx, "c1").iter().any(|t| t == "drop me"));
    assert_eq!(sends(&p, "drop me"), 0);
}

fn failed_id(s: &Entity<WebSession>, cx: &TestAppContext, c: &str) -> Option<domain::ClientMsgId> {
    s.read_with(cx, |s, _| {
        s.state().windows.get(&cid(c)).and_then(|w| {
            w.messages()
                .iter()
                .find(|m| matches!(m.state, domain::DeliveryState::Failed(_)))
                .and_then(|m| m.client_msg_id.clone())
        })
    })
}

#[gpui::test]
fn a_failed_send_survives_switching_channel_and_back(cx: &mut TestAppContext) {
    let p = provider();
    let s = session(cx, &p);
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    p.fail_next(
        domain::test_support::Op::Send,
        domain::ProviderError::NotAllowed("no".into()),
    );
    s.update(cx, |s, cx| s.send(cid("c1"), "keep me".into(), cx));
    cx.run_until_parked();
    s.update(cx, |s, cx| s.open(cid("c2"), cx));
    cx.run_until_parked();
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    let id = failed_id(&s, cx, "c1").expect("the failed row is still there");
    assert_eq!(sends(&p, "keep me"), 0);
    s.update(cx, |s, cx| TimelineSource::retry_send(s, id, cx));
    cx.run_until_parked();
    assert_eq!(sends(&p, "keep me"), 1);
    assert!(failed_id(&s, cx, "c1").is_none(), "failed state cleared");
}

#[gpui::test]
fn retrying_twice_in_a_row_sends_once(cx: &mut TestAppContext) {
    let p = provider();
    let s = session(cx, &p);
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    p.fail_next(
        domain::test_support::Op::Send,
        domain::ProviderError::NotAllowed("no".into()),
    );
    s.update(cx, |s, cx| s.send(cid("c1"), "once".into(), cx));
    cx.run_until_parked();
    let id = failed_id(&s, cx, "c1").expect("failed row");
    s.update(cx, |s, cx| {
        TimelineSource::retry_send(s, id.clone(), cx);
        TimelineSource::retry_send(s, id, cx);
    });
    cx.run_until_parked();
    assert_eq!(sends(&p, "once"), 1);
    let rows = last_state(&s, cx, "c1");
    assert_eq!(
        rows.iter().filter(|(t, _)| t == "once").count(),
        1,
        "{rows:?}"
    );
}
