//! The composer: drafts, sends, replies, typing, retry and discard, all
//! decided by the core over a fake provider and the sessions' store.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use domain::test_support::{Call, FakeFactory, FakeProvider, Op, conv, member, uid};
use domain::{
    AccountInfo, Capabilities, ComposedText, Conversation, ConversationId, ConversationKind,
    DraftKey, MessageTs, ProviderError, ProviderEvent,
};
use parla_ffi::{
    ChangeKind, ComposerRequest, Delivery, FirstSyncView, SendOutcome, Session, SessionFailure,
    SessionListener, SessionProviders, TimelineItemKind, TimelineRequest, Workspaces,
};
use settings::WorkspaceKey;

const WAIT: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(300);

#[derive(Default)]
struct Ready {
    ready: Mutex<bool>,
    cv: Condvar,
}

struct L(Arc<Ready>);

impl SessionListener for L {
    fn on_first_sync(&self, _: FirstSyncView) {}
    fn on_ready(&self) {
        *self.0.ready.lock().unwrap() = true;
        self.0.cv.notify_all();
    }
    fn on_failed(&self, _: SessionFailure) {}
    fn on_changed(&self, _: Vec<ChangeKind>) {}
}

struct Up {
    p: Arc<FakeProvider>,
    s: Arc<Session>,
    ws: Arc<Workspaces>,
    ready: Arc<Ready>,
}

/// Holds `on_first_sync` (so the session loop) until released.
#[derive(Default)]
struct Held {
    open: Mutex<bool>,
    cv: Condvar,
}

impl Held {
    fn release(&self) {
        *self.open.lock().unwrap() = true;
        self.cv.notify_all();
    }
}

struct HeldListener(Arc<Ready>, Arc<Held>);

impl SessionListener for HeldListener {
    fn on_first_sync(&self, _: FirstSyncView) {
        let mut g = self.1.open.lock().unwrap();
        while !*g {
            g = self.1.cv.wait(g).unwrap();
        }
    }
    fn on_ready(&self) {
        L(self.0.clone()).on_ready();
    }
    fn on_failed(&self, _: SessionFailure) {}
    fn on_changed(&self, _: Vec<ChangeKind>) {}
}

fn wait_ready(ready: &Ready) {
    let deadline = Instant::now() + WAIT;
    let mut g = ready.ready.lock().unwrap();
    while !*g {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "timed out waiting for ready");
        g = ready.cv.wait_timeout(g, left).unwrap().0;
    }
}

fn start() -> Up {
    let u = start_with(|ready| Arc::new(L(ready)));
    wait_ready(&u.ready);
    u.p.push_event(ProviderEvent::Connected { reconnect: false });
    std::thread::sleep(QUIET);
    u
}

/// A session opened with the listener `listener` builds; it may not be ready.
fn start_with(listener: impl FnOnce(Arc<Ready>) -> Arc<dyn SessionListener>) -> Up {
    let p = FakeProvider::new("acme", uid("U1")).with_capabilities(Capabilities {
        typing: true,
        threads: true,
        ..Capabilities::default()
    });
    p.add_conversation(conv("C1", "general"));
    p.add_conversation(Conversation {
        kind: ConversationKind::Direct,
        ..conv("D1", "Bo")
    });
    p.add_member(member("U1", "Ann"));
    p.add_member(member("U2", "Bo"));
    let p = Arc::new(p);
    let factory = FakeFactory::default().with_provider(p.clone());
    factory.set_accounts(vec![AccountInfo {
        key: WorkspaceKey::new("fake", "acme"),
        name: Arc::from("Acme"),
        org: None,
        icon: None,
    }]);
    let providers =
        SessionProviders::new(vec![Arc::new(factory) as Arc<dyn domain::ProviderFactory>]);
    let ws = Workspaces::with_providers(
        Arc::new(Mutex::new("en".to_string())),
        Box::new(move |_| providers),
    )
    .unwrap();
    let ready = Arc::new(Ready::default());
    let s = ws
        .open("fake/acme".into(), listener(ready.clone()))
        .unwrap();
    Up { p, s, ws, ready }
}

fn chan() -> ComposerRequest {
    ComposerRequest {
        conversation: "C1".into(),
        thread: None,
    }
}

fn thread() -> ComposerRequest {
    ComposerRequest {
        conversation: "C1".into(),
        thread: Some("1000000001.000000".into()),
    }
}

fn key(r: &ComposerRequest) -> DraftKey {
    DraftKey {
        conversation: ConversationId(Arc::from(r.conversation.as_str())),
        thread: r.thread.as_deref().map(|t| MessageTs(Arc::from(t))),
    }
}

fn stored(u: &Up, r: &ComposerRequest) -> Option<(ComposedText, i64)> {
    let all = futures::executor::block_on(u.ws.store().drafts(&WorkspaceKey::new("fake", "acme")))
        .unwrap();
    all.into_iter()
        .find(|(k, _, _)| *k == key(r))
        .map(|(_, b, at)| (b, at))
}

fn eventually(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn calls(u: &Up) -> Vec<Call> {
    u.p.calls()
}

fn rows(u: &Up) -> Vec<parla_ffi::MessageRow> {
    u.s.timeline(TimelineRequest {
        conversation: "C1".into(),
        now: 1_000_000_100,
        tz: "UTC".into(),
    })
    .items
    .into_iter()
    .filter_map(|i| match i.kind {
        TimelineItemKind::Message { row } => Some(row),
        _ => None,
    })
    .collect()
}

#[test]
fn the_placeholder_names_the_conversation_and_the_thread() {
    let u = start();
    assert_eq!(u.s.composer(chan()).placeholder, "Message #general");
    let dm = ComposerRequest {
        conversation: "D1".into(),
        thread: None,
    };
    assert_eq!(u.s.composer(dm).placeholder, "Message Bo");
    assert_eq!(u.s.composer(thread()).placeholder, "Reply…");
}

#[test]
fn a_blank_draft_cannot_be_sent() {
    let u = start();
    assert!(!u.s.composer(chan()).can_send);
    assert!(!u.s.set_draft(chan(), " \n ".into()).can_send);
    assert!(u.s.set_draft(chan(), " hi ".into()).can_send);
    let SendOutcome::Rejected { text } = u.s.send(chan(), "  ".into(), false) else {
        panic!("a blank text is not sent");
    };
    assert_eq!(text, "Write a message first");
    std::thread::sleep(QUIET);
    assert!(!calls(&u).iter().any(|c| matches!(c, Call::Send { .. })));
}

#[test]
fn a_draft_survives_leaving_the_composer() {
    let u = start();
    assert!(u.s.set_draft(chan(), "half a thought".into()).can_send);
    assert_eq!(stored(&u, &chan()), None, "nothing is written while typing");
    assert_eq!(u.s.composer(chan()).draft, "half a thought");
    u.s.leave_composer(chan());
    let (body, _) = stored(&u, &chan()).expect("saved on leave");
    assert_eq!(&*body.text, "half a thought");
    let v = u.s.composer(chan());
    assert_eq!((v.draft.as_str(), v.can_send), ("half a thought", true));
    // The thread's composer is another draft.
    assert_eq!(u.s.composer(thread()).draft, "");
}

#[test]
fn a_blank_text_deletes_the_saved_draft() {
    let u = start();
    u.s.set_draft(chan(), "keep".into());
    u.s.leave_composer(chan());
    assert!(stored(&u, &chan()).is_some());
    assert!(!u.s.set_draft(chan(), "   ".into()).can_send);
    u.s.leave_composer(chan());
    assert_eq!(stored(&u, &chan()), None);
}

#[test]
fn an_unchanged_body_keeps_its_edit_time() {
    let u = start();
    let ws = WorkspaceKey::new("fake", "acme");
    futures::executor::block_on(u.ws.store().draft_put(
        &ws,
        key(&chan()),
        Some(ComposedText::plain("same")),
        1,
    ))
    .unwrap();
    assert_eq!(u.s.composer(chan()).draft, "same");
    // Typed away and back: the body is the saved one when the composer ends.
    u.s.set_draft(chan(), "same!".into());
    u.s.set_draft(chan(), "same".into());
    u.s.leave_composer(chan());
    assert_eq!(stored(&u, &chan()).unwrap().1, 1);
    // A real change takes the current time.
    u.s.set_draft(chan(), "other".into());
    u.s.leave_composer(chan());
    assert!(stored(&u, &chan()).unwrap().1 > 1);
}

#[test]
fn pause_and_end_save_the_unsaved_drafts() {
    let u = start();
    u.s.set_draft(chan(), "one".into());
    u.s.pause();
    assert_eq!(&*stored(&u, &chan()).unwrap().0.text, "one");
    u.s.set_draft(thread(), "two".into());
    u.s.end();
    assert_eq!(&*stored(&u, &thread()).unwrap().0.text, "two");
}

#[test]
fn typing_is_told_only_for_a_changed_non_blank_text() {
    let u = start();
    let ws = WorkspaceKey::new("fake", "acme");
    futures::executor::block_on(u.ws.store().draft_put(
        &ws,
        key(&chan()),
        Some(ComposedText::plain("saved")),
        1,
    ))
    .unwrap();
    let typing = |u: &Up| {
        calls(u)
            .iter()
            .filter(|c| matches!(c, Call::Typing { .. }))
            .count()
    };
    // The text the composer already holds, and a blank one: nothing.
    u.s.set_draft(chan(), "saved".into());
    u.s.set_draft(chan(), "  ".into());
    std::thread::sleep(QUIET);
    assert_eq!(typing(&u), 0);
    // A changed one: told.
    u.s.set_draft(chan(), "saved more".into());
    eventually("the typing call", || typing(&u) == 1);
}

#[test]
fn a_plain_message_goes_out_and_clears_the_draft() {
    let u = start();
    u.s.set_draft(chan(), " a < b & c ".into());
    u.s.leave_composer(chan());
    assert!(stored(&u, &chan()).is_some());
    let SendOutcome::Sent { client_id } = u.s.send(chan(), " a < b & c ".into(), false) else {
        panic!("sent");
    };
    eventually("the send", || {
        calls(&u).iter().any(|c| {
            matches!(c, Call::Send { conversation, text, thread: None, id }
                if conversation.0.as_ref() == "C1" && text == "a < b & c" && id.0.as_ref() == client_id)
        })
    });
    assert_eq!(stored(&u, &chan()), None, "the draft is deleted");
    assert_eq!(u.s.composer(chan()).draft, "");
}

#[test]
fn a_reply_goes_to_the_thread() {
    let u = start();
    let SendOutcome::Sent { client_id } = u.s.send(thread(), "in thread".into(), false) else {
        panic!("sent");
    };
    eventually("the reply", || {
        calls(&u).iter().any(|c| {
            matches!(c, Call::Reply { root, text, broadcast: false, id, .. }
                if root.0.as_ref() == "1000000001.000000" && text == "in thread" && id.0.as_ref() == client_id)
        })
    });
}

#[test]
fn a_slash_command_is_rejected_and_keeps_the_draft() {
    let u = start();
    u.s.set_draft(chan(), "/dnd 20m".into());
    let SendOutcome::Rejected { text } = u.s.send(chan(), "/dnd 20m".into(), false) else {
        panic!("a command is not sent as a message");
    };
    assert_eq!(text, "/dnd is not supported in Parla");
    let SendOutcome::Rejected { text } = u.s.send(chan(), "/nope".into(), false) else {
        panic!("unknown");
    };
    assert_eq!(text, "/nope is not supported in Parla");
    assert_eq!(u.s.composer(chan()).draft, "/dnd 20m");
    std::thread::sleep(QUIET);
    assert!(!calls(&u).iter().any(|c| matches!(c, Call::Send { .. })));
}

#[test]
fn a_sending_row_carries_its_client_id_and_a_failed_one_can_retry_or_go() {
    let u = start();
    u.p.fail_next(Op::Send, ProviderError::Other("boom".into()));
    let SendOutcome::Sent { client_id } = u.s.send(chan(), "will fail".into(), false) else {
        panic!("sent");
    };
    let failed = |u: &Up, id: &str| {
        rows(u).iter().any(|r| {
            r.client_id.as_deref() == Some(id) && matches!(r.delivery, Delivery::Failed { .. })
        })
    };
    eventually("the failed row", || failed(&u, &client_id));
    u.s.retry_send(client_id.clone());
    eventually("the second send", || {
        calls(&u)
            .iter()
            .filter(|c| matches!(c, Call::Send { id, .. } if id.0.as_ref() == client_id))
            .count()
            == 1
    });
    // The retried message itself is delivered: its row loses the client id
    // and shows the text it was sent with.
    eventually("the delivered row", || {
        rows(&u).iter().any(|r| {
            r.client_id.is_none()
                && matches!(r.delivery, Delivery::Sent)
                && format!("{:?}", r.blocks).contains("will fail")
        })
    });
    // Discard: a failed send leaves the timeline.
    u.p.fail_next(Op::Send, ProviderError::Other("boom".into()));
    let SendOutcome::Sent { client_id } = u.s.send(chan(), "never mind".into(), false) else {
        panic!("sent");
    };
    eventually("the second failure", || failed(&u, &client_id));
    u.s.discard_send(client_id.clone());
    eventually("the row gone", || {
        !rows(&u)
            .iter()
            .any(|r| r.client_id.as_deref() == Some(client_id.as_str()))
    });
}

#[test]
fn a_send_that_is_not_taken_keeps_the_draft() {
    // Held in `on_first_sync`, the session loop is not ready yet.
    let held = Arc::new(Held::default());
    let u = start_with(|ready| Arc::new(HeldListener(ready, held.clone())));
    u.s.set_draft(chan(), "wait for me".into());
    let SendOutcome::Rejected { text } = u.s.send(chan(), "wait for me".into(), false) else {
        panic!("a session that is not ready takes no message");
    };
    assert_eq!(text, "Not connected yet. Try again in a moment.");
    assert_eq!(u.s.composer(chan()).draft, "wait for me");
    held.release();
    wait_ready(&u.ready);
    std::thread::sleep(QUIET);
    assert!(!calls(&u).iter().any(|c| matches!(c, Call::Send { .. })));
    // Ended: nothing is taken either.
    u.s.end();
    let SendOutcome::Rejected { .. } = u.s.send(chan(), "wait for me".into(), false) else {
        panic!("an ended session takes no message");
    };
    assert_eq!(u.s.composer(chan()).draft, "wait for me");
}

#[test]
fn a_flush_or_late_draft_does_not_bring_a_sent_draft_back() {
    let u = start();
    u.s.set_draft(chan(), "gone".into());
    let SendOutcome::Sent { .. } = u.s.send(chan(), "gone".into(), false) else {
        panic!("sent");
    };
    // The app's last change event and its leave arrive after the send.
    u.s.set_draft(chan(), "gone".into());
    u.s.leave_composer(chan());
    u.s.pause();
    assert_eq!(stored(&u, &chan()), None);
    assert_eq!(u.s.composer(chan()).draft, "");
    // Typing something else, even the same words later, is a new draft.
    assert!(u.s.set_draft(chan(), "new".into()).can_send);
    u.s.leave_composer(chan());
    assert_eq!(&*stored(&u, &chan()).unwrap().0.text, "new");
}

#[test]
fn a_shrug_is_sent_with_its_text_and_a_bare_slash_is_refused() {
    let u = start();
    let SendOutcome::Sent { .. } = u.s.send(chan(), "/shrug no idea".into(), false) else {
        panic!("/shrug is a message");
    };
    let SendOutcome::Sent { .. } = u.s.send(chan(), "/SHRUG".into(), false) else {
        panic!("/shrug alone is a message");
    };
    let shrug = "\u{af}\\_(\u{30c4})_/\u{af}";
    eventually("both shrugs", || {
        let sent: Vec<String> = calls(&u)
            .iter()
            .filter_map(|c| match c {
                Call::Send { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        sent.contains(&format!("no idea {shrug}")) && sent.contains(&shrug.to_string())
    });
    let SendOutcome::Rejected { text } = u.s.send(chan(), "/".into(), false) else {
        panic!("a bare slash is not a message");
    };
    assert_eq!(text, "/ is not supported in Parla");
}

#[test]
fn a_reply_can_also_go_to_the_conversation() {
    let u = start();
    let SendOutcome::Sent { client_id } = u.s.send(thread(), "both".into(), true) else {
        panic!("sent");
    };
    eventually("the broadcast reply", || {
        calls(&u).iter().any(|c| {
            matches!(c, Call::Reply { text, broadcast: true, id, .. }
                if text == "both" && id.0.as_ref() == client_id)
        })
    });
    // Outside a thread the flag is ignored.
    let SendOutcome::Sent { client_id } = u.s.send(chan(), "plain".into(), true) else {
        panic!("sent");
    };
    eventually("the plain send", || {
        calls(&u).iter().any(|c| {
            matches!(c, Call::Send { text, id, .. } if text == "plain" && id.0.as_ref() == client_id)
        })
    });
}

#[test]
fn a_network_failure_while_online_is_retried_without_a_resume() {
    let u = start();
    u.p.fail_next(Op::Send, ProviderError::Network("down".into()));
    let SendOutcome::Sent { client_id } = u.s.send(chan(), "later".into(), false) else {
        panic!("sent");
    };
    // The retry timer waits the core's backoff (5 s for the first attempt).
    let deadline = Instant::now() + Duration::from_secs(20);
    while !calls(&u).iter().any(|c| {
        matches!(c, Call::Send { id, text, .. } if id.0.as_ref() == client_id && text == "later")
    }) {
        assert!(Instant::now() < deadline, "the outbox was not retried");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn expire(u: &Up) {
    u.p.push_event(ProviderEvent::SessionExpired);
    std::thread::sleep(QUIET);
}

/// What "Sign in again" does to the workspace: the same one is opened anew.
fn sign_in_again(u: &Up) -> Arc<Session> {
    let ready = Arc::new(Ready::default());
    let s =
        u.ws.open("fake/acme".into(), Arc::new(L(ready.clone())))
            .unwrap();
    wait_ready(&ready);
    s
}

#[test]
fn an_expired_session_refuses_a_send_and_keeps_the_text() {
    let u = start();
    expire(&u);
    for request in [chan(), thread()] {
        u.s.set_draft(request.clone(), "keep me".into());
        assert_eq!(
            u.s.send(request.clone(), "keep me".into(), false),
            SendOutcome::Rejected {
                text: "Your session expired. Sign in again to send.".into()
            }
        );
        assert_eq!(u.s.composer(request).draft, "keep me");
    }
    assert!(rows(&u).iter().all(|r| r.client_id.is_none()));
}

#[test]
fn unsent_messages_of_an_expired_session_come_back_as_drafts() {
    let u = start();
    u.p.push_event(ProviderEvent::Disconnected);
    std::thread::sleep(QUIET);
    for (request, text) in [(chan(), "a < b"), (chan(), "second"), (thread(), "reply")] {
        assert!(matches!(
            u.s.send(request, text.into(), false),
            SendOutcome::Sent { .. }
        ));
    }
    std::thread::sleep(QUIET);
    // Typed after those sends: newer, so it comes last.
    u.s.set_draft(chan(), "newer".into());
    expire(&u);
    let again = sign_in_again(&u);
    u.s.end();
    assert_eq!(again.composer(chan()).draft, "a < b\nsecond\nnewer");
    assert_eq!(again.composer(thread()).draft, "reply");
    std::thread::sleep(QUIET);
    assert!(
        !calls(&u)
            .iter()
            .any(|c| matches!(c, Call::Send { .. } | Call::Reply { .. })),
        "nothing is resent by itself"
    );
}

#[test]
fn ending_an_expired_session_saves_its_unsent_message() {
    let u = start();
    u.p.push_event(ProviderEvent::Disconnected);
    std::thread::sleep(QUIET);
    u.s.send(chan(), "pending".into(), false);
    std::thread::sleep(QUIET);
    expire(&u);
    u.s.end();
    u.s.end();
    assert_eq!(stored(&u, &chan()).unwrap().0.text.as_ref(), "pending");
}

#[test]
fn ending_a_live_session_makes_no_draft_of_a_pending_message() {
    let u = start();
    u.p.push_event(ProviderEvent::Disconnected);
    std::thread::sleep(QUIET);
    u.s.send(chan(), "pending".into(), false);
    std::thread::sleep(QUIET);
    u.s.end();
    assert_eq!(stored(&u, &chan()), None);
}

/// Unsent messages and typed drafts in a conversation and in a thread, then
/// an expired sign-in.
fn expire_with_unsent(u: &Up) {
    u.p.push_event(ProviderEvent::Disconnected);
    std::thread::sleep(QUIET);
    u.s.send(chan(), "pending".into(), false);
    u.s.send(thread(), "pending reply".into(), false);
    std::thread::sleep(QUIET);
    u.s.set_draft(chan(), "typed".into());
    u.s.set_draft(thread(), "typed reply".into());
    expire(u);
}

#[test]
fn an_expired_sessions_drafts_come_back_to_the_same_user() {
    let u = start();
    expire_with_unsent(&u);
    let again = sign_in_again(&u);
    assert_eq!(again.composer(chan()).draft, "pending\ntyped");
    assert_eq!(again.composer(thread()).draft, "pending reply\ntyped reply");
}

#[test]
fn drafts_are_never_shown_to_another_user_of_the_workspace() {
    let u = start();
    expire_with_unsent(&u);
    u.p.set_self_user(uid("U2"));
    let other = sign_in_again(&u);
    // A late keystroke of the first user's screen reaches nobody.
    u.s.set_draft(chan(), "late".into());
    u.s.leave_composer(chan());
    assert_eq!(other.composer(chan()).draft, "");
    assert_eq!(other.composer(thread()).draft, "");
    other.end();
    // Dropped, not kept for later.
    u.p.set_self_user(uid("U1"));
    let again = sign_in_again(&u);
    assert_eq!(again.composer(chan()).draft, "");
    assert_eq!(again.composer(thread()).draft, "");
    std::thread::sleep(QUIET);
    assert!(
        !calls(&u)
            .iter()
            .any(|c| matches!(c, Call::Send { .. } | Call::Reply { .. })),
        "nothing is sent"
    );
}

#[test]
fn drafts_wait_until_the_user_is_known() {
    let u = start();
    expire_with_unsent(&u);
    u.p.fail_next(Op::Bootstrap, ProviderError::Network("offline".into()));
    let offline =
        u.ws.open("fake/acme".into(), Arc::new(L(Arc::new(Ready::default()))))
            .unwrap();
    std::thread::sleep(QUIET);
    assert_eq!(offline.composer(chan()).draft, "");
    assert_eq!(offline.composer(thread()).draft, "");
    offline.end();
    let again = sign_in_again(&u);
    assert_eq!(again.composer(chan()).draft, "pending\ntyped");
    assert_eq!(again.composer(thread()).draft, "pending reply\ntyped reply");
}

#[test]
fn a_late_keystroke_after_the_close_keeps_the_restored_text() {
    let u = start();
    u.p.push_event(ProviderEvent::Disconnected);
    std::thread::sleep(QUIET);
    u.s.send(chan(), "pending".into(), false);
    std::thread::sleep(QUIET);
    expire(&u);
    u.s.end();
    u.s.set_draft(chan(), "late".into());
    u.s.leave_composer(chan());
    assert_eq!(
        stored(&u, &chan()).unwrap().0.text.as_ref(),
        "pending\nlate"
    );
}

/// How the app leaves a session before the workspace opens again.
#[derive(Clone, Copy, Debug)]
enum Leave {
    /// The workspace is opened again over the open session (the workspace
    /// list refreshed it).
    Reopen,
    /// The session ends (the user switched to another workspace) and the
    /// workspace opens again later.
    Switch,
}

const LEAVES: [Leave; 2] = [Leave::Reopen, Leave::Switch];

/// Leaves the session of `u` as `how` says and opens the workspace again.
fn come_back(mut u: Up, how: Leave) -> Up {
    if matches!(how, Leave::Switch) {
        u.s.end();
        std::thread::sleep(QUIET);
    }
    u.s = sign_in_again(&u);
    u
}

fn sent_id(u: &Up, request: ComposerRequest, text: &str) -> String {
    match u.s.send(request, text.into(), false) {
        SendOutcome::Sent { client_id } => client_id,
        SendOutcome::Rejected { text } => panic!("rejected: {text}"),
    }
}

/// The delivery of the row that still carries `id`, if any.
fn delivery(u: &Up, id: &str) -> Option<Delivery> {
    rows(u)
        .into_iter()
        .find(|r| r.client_id.as_deref() == Some(id))
        .map(|r| r.delivery)
}

fn is_failed(u: &Up, id: &str) -> bool {
    matches!(delivery(u, id), Some(Delivery::Failed { .. }))
}

/// How often `id` reached the provider.
fn times_sent(u: &Up, id: &str) -> usize {
    calls(u)
        .iter()
        .filter(|c| match c {
            Call::Send { id: i, .. } | Call::Reply { id: i, .. } => i.0.as_ref() == id,
            _ => false,
        })
        .count()
}

/// How many delivered rows show `text`.
fn delivered_rows(u: &Up, text: &str) -> usize {
    rows(u)
        .iter()
        .filter(|r| {
            r.client_id.is_none()
                && matches!(r.delivery, Delivery::Sent)
                && format!("{:?}", r.blocks).contains(text)
        })
        .count()
}

#[test]
fn a_failed_message_is_still_there_with_retry_after_coming_back() {
    for how in LEAVES {
        let u = start();
        u.p.fail_next(Op::Send, ProviderError::Other("boom".into()));
        let id = sent_id(&u, chan(), "will fail");
        eventually("the failed row", || is_failed(&u, &id));
        let u = come_back(u, how);
        eventually(&format!("the failed row after {how:?}"), || {
            is_failed(&u, &id)
        });
        // Nothing goes out by itself, and Retry sends it once.
        u.p.push_event(ProviderEvent::Connected { reconnect: false });
        std::thread::sleep(QUIET);
        assert_eq!(times_sent(&u, &id), 0, "{how:?}");
        u.s.retry_send(id.clone());
        eventually("the delivered row", || delivered_rows(&u, "will fail") == 1);
        assert_eq!(times_sent(&u, &id), 1, "{how:?}");
    }
}

#[test]
fn a_waiting_retry_is_still_there_and_goes_out_once_after_coming_back() {
    for how in LEAVES {
        let u = start();
        u.p.fail_next(Op::Send, ProviderError::Network("down".into()));
        let first = sent_id(&u, chan(), "first");
        std::thread::sleep(QUIET);
        u.p.push_event(ProviderEvent::Disconnected);
        std::thread::sleep(QUIET);
        let reply = sent_id(&u, thread(), "a reply");
        let second = sent_id(&u, chan(), "second");
        std::thread::sleep(QUIET);
        assert_eq!(times_sent(&u, &first), 0, "it waits for its retry");
        let u = come_back(u, how);
        for id in [&first, &second] {
            eventually(&format!("the waiting row after {how:?}"), || {
                matches!(delivery(&u, id), Some(Delivery::Sending))
            });
        }
        u.p.push_event(ProviderEvent::Connected { reconnect: false });
        for id in [&first, &reply, &second] {
            eventually(&format!("the send after {how:?}"), || {
                times_sent(&u, id) == 1
            });
        }
        eventually("no row waits", || {
            rows(&u).iter().all(|r| r.client_id.is_none())
        });
        std::thread::sleep(QUIET);
        for id in [&first, &reply, &second] {
            assert_eq!(times_sent(&u, id), 1, "{how:?}: sent twice");
        }
        assert_eq!(delivered_rows(&u, "first"), 1, "{how:?}");
        assert_eq!(delivered_rows(&u, "second"), 1, "{how:?}");
    }
}

#[test]
fn a_send_in_flight_ends_as_sent_once_after_coming_back() {
    for how in LEAVES {
        let u = start();
        u.p.hold(Op::Send);
        let id = sent_id(&u, chan(), "on its way");
        eventually("the call", || times_sent(&u, &id) == 1);
        let u = come_back(u, how);
        u.p.push_event(ProviderEvent::Connected { reconnect: false });
        eventually(&format!("the sending row after {how:?}"), || {
            matches!(delivery(&u, &id), Some(Delivery::Sending))
        });
        // It is not failed, so Retry does nothing.
        u.s.retry_send(id.clone());
        std::thread::sleep(QUIET);
        u.p.release();
        eventually("the delivered row", || {
            delivered_rows(&u, "on its way") == 1 && delivery(&u, &id).is_none()
        });
        u.p.push_event(ProviderEvent::Connected { reconnect: true });
        std::thread::sleep(QUIET);
        assert_eq!(times_sent(&u, &id), 1, "{how:?}: sent twice");
    }
}

#[test]
fn a_send_in_flight_that_fails_can_be_retried_after_coming_back() {
    for how in LEAVES {
        let u = start();
        u.p.hold(Op::Send);
        u.p.fail_next(Op::Send, ProviderError::Other("boom".into()));
        let id = sent_id(&u, chan(), "refused late");
        std::thread::sleep(QUIET);
        let u = come_back(u, how);
        u.p.push_event(ProviderEvent::Connected { reconnect: false });
        u.p.release();
        eventually(&format!("the failed row after {how:?}"), || {
            is_failed(&u, &id)
        });
        assert_eq!(times_sent(&u, &id), 0, "{how:?}");
        u.s.retry_send(id.clone());
        eventually("the delivered row", || {
            delivered_rows(&u, "refused late") == 1
        });
        assert_eq!(times_sent(&u, &id), 1, "{how:?}");
    }
}

#[test]
fn a_send_that_ends_while_the_workspace_is_closed_is_settled_on_the_way_back() {
    // Taken by the server, then refused by it.
    for fails in [false, true] {
        let mut u = start();
        u.p.hold(Op::Send);
        if fails {
            u.p.fail_next(Op::Send, ProviderError::Other("boom".into()));
        }
        let id = sent_id(&u, chan(), "while away");
        std::thread::sleep(QUIET);
        u.s.end();
        std::thread::sleep(QUIET);
        u.p.release();
        std::thread::sleep(QUIET);
        u.s = sign_in_again(&u);
        u.p.push_event(ProviderEvent::Connected { reconnect: false });
        if fails {
            eventually("the failed row", || is_failed(&u, &id));
        } else {
            eventually("the delivered row", || {
                delivered_rows(&u, "while away") == 1
            });
            assert_eq!(delivery(&u, &id), None);
        }
        std::thread::sleep(QUIET);
        assert_eq!(times_sent(&u, &id), usize::from(!fails));
    }
}

#[test]
fn a_kept_message_survives_a_second_way_back_and_a_discard_is_final() {
    let u = start();
    u.p.fail_next(Op::Send, ProviderError::Other("boom".into()));
    let id = sent_id(&u, chan(), "stubborn");
    eventually("the failed row", || is_failed(&u, &id));
    let u = come_back(come_back(u, Leave::Switch), Leave::Reopen);
    eventually("the failed row", || is_failed(&u, &id));
    u.s.discard_send(id.clone());
    eventually("the row gone", || delivery(&u, &id).is_none());
    let u = come_back(u, Leave::Switch);
    std::thread::sleep(QUIET);
    assert_eq!(delivery(&u, &id), None);
}

#[test]
fn unsent_messages_are_never_shown_to_another_user_of_the_workspace() {
    let mut u = start();
    u.p.push_event(ProviderEvent::Disconnected);
    std::thread::sleep(QUIET);
    let id = sent_id(&u, chan(), "mine");
    std::thread::sleep(QUIET);
    u.s.end();
    std::thread::sleep(QUIET);
    for user in ["U2", "U1"] {
        u.p.set_self_user(uid(user));
        u.s = sign_in_again(&u);
        u.p.push_event(ProviderEvent::Connected { reconnect: false });
        std::thread::sleep(QUIET);
        assert_eq!(delivery(&u, &id), None, "{user}");
        assert_eq!(times_sent(&u, &id), 0, "{user}");
        u.s.end();
        std::thread::sleep(QUIET);
    }
}

#[test]
fn a_session_that_was_replaced_takes_no_message() {
    let u = start();
    u.s.set_draft(chan(), "too late".into());
    let again = sign_in_again(&u);
    assert!(matches!(
        u.s.send(chan(), "too late".into(), false),
        SendOutcome::Rejected { .. }
    ));
    assert_eq!(again.composer(chan()).draft, "too late");
}

#[test]
fn a_send_in_flight_outlives_two_ways_back() {
    let u = start();
    u.p.hold(Op::Send);
    let id = sent_id(&u, chan(), "long trip");
    eventually("the call", || times_sent(&u, &id) == 1);
    let u = come_back(come_back(u, Leave::Reopen), Leave::Switch);
    u.p.push_event(ProviderEvent::Connected { reconnect: false });
    eventually("the sending row", || {
        matches!(delivery(&u, &id), Some(Delivery::Sending))
    });
    u.p.release();
    eventually("the delivered row", || {
        delivered_rows(&u, "long trip") == 1 && delivery(&u, &id).is_none()
    });
    std::thread::sleep(QUIET);
    assert_eq!(times_sent(&u, &id), 1);
}
