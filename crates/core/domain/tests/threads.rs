use std::sync::Arc;

use domain::test_support::{cid, cmid, conv, mid, msg, ts, uid};
use domain::{
    Connection, DeliveryState, Effect, HistoryPage, Input, Message, ProviderEvent, WorkspaceState,
    reduce,
};
use settings::WorkspaceKey;

fn state(online: bool) -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.self_user = Some(uid("me"));
    s.conversations.insert(cid("c1"), conv("c1", "general"));
    if online {
        reduce(
            &mut s,
            Input::Provider(ProviderEvent::Connected { reconnect: false }),
        );
        assert_eq!(s.connection, Connection::Online);
    }
    // The root sits in the conversation window.
    reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("c1"),
            page: HistoryPage {
                messages: vec![msg("c1", "1.000000", "root")],
                has_more: false,
                thread_read: None,
            },
        },
    );
    s
}

fn reply_msg(t: &str, broadcast: bool) -> Message {
    let mut m = msg("c1", t, "r");
    m.thread_root = Some(ts("1.000000"));
    m.broadcast = broadcast;
    m
}

fn post(s: &mut WorkspaceState, m: Message) -> Vec<Effect> {
    reduce(s, Input::Provider(ProviderEvent::MessagePosted(m)))
}

fn root() -> domain::MessageId {
    mid("c1", "1.000000")
}

fn open(s: &mut WorkspaceState) -> Vec<Effect> {
    reduce(s, Input::OpenThread(root()))
}

fn conv_root(s: &WorkspaceState) -> Message {
    s.windows[&cid("c1")].messages()[0].clone()
}

#[test]
fn reply_goes_to_thread_not_channel() {
    let mut s = state(true);
    open(&mut s);
    post(&mut s, reply_msg("2.000000", false));
    assert_eq!(s.threads[&root()].replies.messages().len(), 1);
    let ch: Vec<_> = s.windows[&cid("c1")].messages().iter().collect();
    assert_eq!(ch.len(), 1, "non-broadcast reply stays out of the channel");
    assert_eq!(s.conversations[&cid("c1")].latest, None);
}

#[test]
fn broadcast_reply_in_both() {
    let mut s = state(true);
    open(&mut s);
    post(&mut s, reply_msg("2.000000", true));
    assert_eq!(s.threads[&root()].replies.messages().len(), 1);
    assert_eq!(s.windows[&cid("c1")].messages().len(), 2);
}

#[test]
fn root_summary_updates_on_reply() {
    let mut s = state(true);
    open(&mut s);
    let mut r = reply_msg("2.000000", false);
    r.author = Some(uid("u3"));
    let fx = post(&mut s, r.clone());
    let m = conv_root(&s);
    assert_eq!(m.reply_count, 1);
    assert_eq!(m.latest_reply, Some(ts("2.000000")));
    assert_eq!(&*m.reply_users, &[uid("u3")]);
    assert_eq!(s.threads[&root()].root.as_ref().unwrap().reply_count, 1);
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Persist(domain::PersistOp::ThreadSummary { reply_count: 1, .. })
    )));
    // The same reply again does not count twice.
    post(&mut s, r);
    assert_eq!(conv_root(&s).reply_count, 1);
}

#[test]
fn a_live_reply_from_a_new_user_persists_every_reply_author() {
    let mut s = state(true);
    open(&mut s);
    let mut a = reply_msg("2.000000", false);
    a.author = Some(uid("u3"));
    post(&mut s, a);
    let mut b = reply_msg("3.000000", false);
    b.author = Some(uid("u4"));
    let fx = post(&mut s, b);
    let users = fx.iter().find_map(|e| match e {
        Effect::Persist(domain::PersistOp::ThreadSummary { reply_users, .. }) => {
            Some(reply_users.to_vec())
        }
        _ => None,
    });
    assert_eq!(users, Some(vec![uid("u3"), uid("u4")]));
}

#[test]
fn open_thread_fetches_and_marks_read() {
    let mut s = state(true);
    let fx = open(&mut s);
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::FetchReplies { root: r, after: None } if *r == root()
    )));
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::MarkThreadRead { .. }))
    );
    reduce(
        &mut s,
        Input::RepliesLoaded {
            root: root(),
            page: HistoryPage {
                messages: vec![
                    msg("c1", "1.000000", "root"),
                    reply_msg("2.000000", false),
                    reply_msg("3.000000", false),
                ],
                has_more: false,
                thread_read: None,
            },
        },
    );
    assert_eq!(s.threads[&root()].replies.messages().len(), 2);
    assert!(s.threads[&root()].root.is_some());
    let fx = open(&mut s);
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::FetchReplies { after: Some(a), .. } if *a == ts("3.000000")
    )));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::MarkThreadRead { ts: t, .. } if *t == ts("3.000000")
    )));
    // Two opens (viewers) require two closes.
    reduce(&mut s, Input::CloseThread(root()));
    assert!(s.threads.contains_key(&root()));
    reduce(&mut s, Input::CloseThread(root()));
    assert!(!s.threads.contains_key(&root()));
}

#[test]
fn thread_reply_offline_queues() {
    let mut s = state(false);
    let fx = reduce(
        &mut s,
        Input::Reply {
            root: root(),
            text: Arc::from("hi"),
            broadcast: true,
            id: cmid("a"),
            now: ts("10.000000"),
            now_ms: 10_000,
        },
    );
    assert!(!fx.iter().any(|e| matches!(e, Effect::CallReply { .. })));
    let it = s.outbox().iter().find(|i| i.id == cmid("a")).unwrap();
    assert_eq!(it.thread, Some(ts("1.000000")));
    assert!(it.broadcast);
    let pending = &s.threads[&root()].replies.messages()[0];
    assert_eq!(pending.state, DeliveryState::Pending);
    assert!(pending.broadcast);
    // Broadcast pending shows in the channel too.
    assert_eq!(s.windows[&cid("c1")].messages().len(), 2);

    // Going online sends it as a reply, then the result lands in the thread.
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::Connected { reconnect: false }),
    );
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::CallReply { root: r, broadcast: true, id, .. } if *r == root() && *id == cmid("a")
    )));
    let mut done = msg("c1", "11.000000", "hi");
    done.thread_root = Some(ts("1.000000"));
    done.broadcast = true;
    reduce(
        &mut s,
        Input::SendFinished {
            conversation: cid("c1"),
            id: cmid("a"),
            result: Ok(done),
        },
    );
    // Nobody views the thread, so no window is kept for the delivered reply.
    assert!(!s.threads.contains_key(&root()));
    assert_eq!(conv_root(&s).reply_count, 1);
}

fn send_reply(s: &mut WorkspaceState) {
    reduce(
        s,
        Input::Reply {
            root: root(),
            text: Arc::from("hi"),
            broadcast: false,
            id: cmid("a"),
            now: ts("10.000000"),
            now_ms: 10_000,
        },
    );
    let mut done = msg("c1", "11.000000", "hi");
    done.thread_root = Some(ts("1.000000"));
    reduce(
        s,
        Input::SendFinished {
            conversation: cid("c1"),
            id: cmid("a"),
            result: Ok(done),
        },
    );
}

#[test]
fn delivered_reply_keeps_the_window_while_viewed() {
    let mut s = state(true);
    open(&mut s);
    send_reply(&mut s);
    let r = s.threads[&root()].replies.messages();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].state, DeliveryState::Delivered);
}

#[test]
fn send_with_the_panel_closed_leaves_no_window() {
    let mut s = state(true);
    send_reply(&mut s);
    assert!(!s.threads.contains_key(&root()));
    assert_eq!(conv_root(&s).reply_count, 1);
    // The realtime echo of the same reply is not a second reply.
    let fx = post(&mut s, own_echo());
    assert_eq!(conv_root(&s).reply_count, 1);
    assert!(!s.threads.contains_key(&root()));
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::Persist(domain::PersistOp::ThreadSummary { .. }))),
        "the echo persists no second summary"
    );
}

/// The echo can beat the send's answer: the reply still counts once and the
/// window made for the pending row is dropped when the answer lands.
#[test]
fn echo_before_the_send_answer_counts_once_and_leaves_no_window() {
    let mut s = state(true);
    reduce(
        &mut s,
        Input::Reply {
            root: root(),
            text: Arc::from("hi"),
            broadcast: false,
            id: cmid("a"),
            now: ts("10.000000"),
            now_ms: 10_000,
        },
    );
    post(&mut s, own_echo());
    assert_eq!(conv_root(&s).reply_count, 1);
    let mut done = msg("c1", "11.000000", "hi");
    done.thread_root = Some(ts("1.000000"));
    reduce(
        &mut s,
        Input::SendFinished {
            conversation: cid("c1"),
            id: cmid("a"),
            result: Ok(done),
        },
    );
    assert_eq!(conv_root(&s).reply_count, 1);
    assert!(!s.threads.contains_key(&root()));
}

/// The realtime copy of the reply `send_reply` sends.
fn own_echo() -> Message {
    let mut m = msg("c1", "11.000000", "hi");
    m.thread_root = Some(ts("1.000000"));
    m.client_msg_id = Some(cmid("a"));
    m
}

#[test]
fn late_replies_loaded_after_close_leave_no_window() {
    let mut s = state(true);
    open(&mut s);
    reduce(&mut s, Input::CloseThread(root()));
    reduce(
        &mut s,
        Input::RepliesLoaded {
            root: root(),
            page: HistoryPage {
                messages: vec![reply_msg("2.000000", false)],
                has_more: false,
                thread_read: None,
            },
        },
    );
    assert!(!s.threads.contains_key(&root()));
}

#[test]
fn deleted_reply_leaves_the_open_thread() {
    let mut s = state(true);
    open(&mut s);
    post(&mut s, reply_msg("2.000000", false));
    assert_eq!(s.threads[&root()].replies.messages().len(), 1);
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::MessageDeleted(mid("c1", "2.000000"))),
    );
    assert!(s.threads[&root()].replies.messages().is_empty());
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Changed(domain::Changed::Thread(r)) if *r == root()))
    );
}

/// Rapid replies: a confirmed reply with a later server ts stays above the
/// replies still pending, which keep their send order.
#[test]
fn pending_thread_replies_stay_below_confirmed_ones() {
    let mut s = state(true);
    open(&mut s);
    for (id, t, ms) in [
        ("a", "10.000000", 10_000),
        ("b", "11.000000", 11_000),
        ("c", "12.000000", 12_000),
    ] {
        reduce(
            &mut s,
            Input::Reply {
                root: root(),
                text: Arc::from(format!("t-{id}")),
                broadcast: false,
                id: cmid(id),
                now: ts(t),
                now_ms: ms,
            },
        );
    }
    let mut m = reply_msg("20.000001", false);
    m.text = Arc::from("t-a");
    m.author = Some(uid("me"));
    m.client_msg_id = Some(cmid("a"));
    reduce(
        &mut s,
        Input::SendFinished {
            conversation: cid("c1"),
            id: cmid("a"),
            result: Ok(m),
        },
    );
    let r: Vec<(String, bool)> = s.threads[&root()]
        .replies
        .messages()
        .iter()
        .map(|m| (m.text.to_string(), m.state == DeliveryState::Delivered))
        .collect();
    let want: Vec<(String, bool)> = [("t-a", true), ("t-b", false), ("t-c", false)]
        .iter()
        .map(|(t, d)| (t.to_string(), *d))
        .collect();
    assert_eq!(r, want);
}

#[test]
fn reconnect_refetches_open_threads_only() {
    let mut s = state(true);
    open(&mut s);
    reduce(
        &mut s,
        Input::RepliesLoaded {
            root: root(),
            page: HistoryPage {
                messages: vec![reply_msg("2.000000", false)],
                has_more: false,
                thread_read: None,
            },
        },
    );
    // A second thread that nobody views (kept only for a pending reply).
    let other = mid("c1", "9.000000");
    reduce(&mut s, Input::OpenThread(other.clone()));
    reduce(&mut s, Input::CloseThread(other.clone()));
    reduce(&mut s, Input::Provider(ProviderEvent::Disconnected));
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::Connected { reconnect: true }),
    );
    let fetched: Vec<_> = fx
        .iter()
        .filter_map(|e| match e {
            Effect::FetchReplies { root, after } => Some((root.clone(), after.clone())),
            _ => None,
        })
        .collect();
    // Whole thread again, so edits and reactions in the gap land too.
    assert_eq!(fetched, vec![(root(), None)]);
    // A first connect fetches nothing.
    let mut s2 = state(false);
    open(&mut s2);
    let fx = reduce(
        &mut s2,
        Input::Provider(ProviderEvent::Connected { reconnect: false }),
    );
    assert!(!fx.iter().any(|e| matches!(e, Effect::FetchReplies { .. })));
}

fn mention_reply(t: &str) -> Message {
    let mut m = reply_msg(t, false);
    m.mentions = vec![domain::Mention::User(uid("me"))].into();
    m
}

fn load_mentions(s: &mut WorkspaceState) -> Vec<Effect> {
    reduce(
        s,
        Input::RepliesLoaded {
            root: root(),
            page: HistoryPage {
                messages: vec![
                    msg("c1", "1.000000", "root"),
                    mention_reply("2.000000"),
                    mention_reply("3.000000"),
                ],
                has_more: false,
                thread_read: None,
            },
        },
    )
}

fn marks(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| matches!(e, Effect::MarkThreadRead { .. }))
        .count()
}

fn thread_mentions(s: &WorkspaceState) -> u32 {
    s.conversations[&cid("c1")].thread_mentions
}

#[test]
fn flag_off_open_and_load_read_the_thread_as_before() {
    let mut s = state(true);
    s.conversations.get_mut(&cid("c1")).unwrap().thread_mentions = 2;
    open(&mut s);
    let fx = load_mentions(&mut s);
    assert_eq!(marks(&fx), 1);
    assert_eq!(thread_mentions(&s), 0);
}

#[test]
fn flag_on_open_and_load_leave_the_thread_unread() {
    let mut s = state(true);
    s.thread_reads_by_focus = true;
    s.conversations.get_mut(&cid("c1")).unwrap().thread_mentions = 2;
    open(&mut s);
    let fx = load_mentions(&mut s);
    assert_eq!(marks(&fx), 0);
    assert_eq!(thread_mentions(&s), 2);
    // Opening again with replies held does not mark either.
    let fx = open(&mut s);
    assert_eq!(marks(&fx), 0);
    assert_eq!(thread_mentions(&s), 2);
}

#[test]
fn thread_seen_lowers_the_count_and_marks_once() {
    let mut s = state(true);
    s.thread_reads_by_focus = true;
    s.conversations.get_mut(&cid("c1")).unwrap().thread_mentions = 2;
    open(&mut s);
    load_mentions(&mut s);
    let seen = |s: &mut WorkspaceState| {
        reduce(
            s,
            Input::ThreadSeen {
                root: root(),
                ts: ts("3.000000"),
            },
        )
    };
    let fx = seen(&mut s);
    assert_eq!(marks(&fx), 1);
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::MarkThreadRead { ts: t, .. } if *t == ts("3.000000")
    )));
    assert_eq!(thread_mentions(&s), 0);
    assert_eq!(marks(&seen(&mut s)), 0);
}
