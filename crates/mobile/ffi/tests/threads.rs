//! Thread replies: `open_thread`, `thread`, `close_thread`, `focus_thread`,
//! `thread_affected` and the thread composer, over a fake provider.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use domain::test_support::{Call, FakeFactory, FakeProvider, Op, conv, member, msg, uid};
use domain::{AccountInfo, Capabilities, Message, MessageTs, ProviderError, ProviderEvent};
use parla_ffi::{
    ChangeKind, ComposerRequest, FirstSyncView, ScrollTo, Session, SessionFailure, SessionListener,
    SessionProviders, SidebarRequest, ThreadRequest, ThreadView, TimelineItemKind, TimelineRequest,
    TopEdgeView, Workspaces, thread_affected,
};
use settings::WorkspaceKey;

const WAIT: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(300);
const ROOT: &str = "0000000001.000000";

#[derive(Default)]
struct Rec {
    ready: Mutex<bool>,
    batches: Mutex<Vec<Vec<ChangeKind>>>,
    cv: Condvar,
}

impl Rec {
    fn wait(&self, what: &str, pred: impl Fn(&[Vec<ChangeKind>]) -> bool) {
        let deadline = Instant::now() + WAIT;
        let mut g = self.batches.lock().unwrap();
        while !(*self.ready.lock().unwrap() && pred(&g)) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "timed out waiting for {what}");
            g = self.cv.wait_timeout(g, left).unwrap().0;
        }
    }

    fn any(&self, f: impl Fn(&ChangeKind) -> bool) -> bool {
        self.batches.lock().unwrap().iter().flatten().any(f)
    }
}

struct L(Arc<Rec>);

impl SessionListener for L {
    fn on_first_sync(&self, _: FirstSyncView) {}
    fn on_ready(&self) {
        *self.0.ready.lock().unwrap() = true;
        let _g = self.0.batches.lock().unwrap();
        self.0.cv.notify_all();
    }
    fn on_failed(&self, _: SessionFailure) {}
    fn on_changed(&self, kinds: Vec<ChangeKind>) {
        self.0.batches.lock().unwrap().push(kinds);
        self.0.cv.notify_all();
    }
}

struct Up {
    p: Arc<FakeProvider>,
    s: Arc<Session>,
    rec: Arc<Rec>,
    _ws: Arc<Workspaces>,
}

fn reply(ts: &str, text: &str) -> Message {
    Message {
        thread_root: Some(MessageTs(Arc::from(ROOT))),
        ..msg("C1", ts, text)
    }
}

/// C1 holds a root with two replies, `reply_count` 2.
fn start() -> Up {
    start_with(|_| {})
}

fn start_with(setup: impl FnOnce(&FakeProvider)) -> Up {
    let p = FakeProvider::new("acme", uid("U1")).with_capabilities(Capabilities {
        threads: true,
        ..Capabilities::default()
    });
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("U1", "Ann"));
    p.add_member(member("U2", "Bo"));
    p.add_message(Message {
        reply_count: 2,
        ..msg("C1", ROOT, "root")
    });
    p.add_message(reply("0000000002.000000", "first"));
    p.add_message(reply("0000000003.000000", "second"));
    setup(&p);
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
    let rec = Arc::new(Rec::default());
    let s = ws
        .open("fake/acme".into(), Arc::new(L(rec.clone())))
        .unwrap();
    rec.wait("ready", |_| true);
    Up { p, s, rec, _ws: ws }
}

fn req() -> ThreadRequest {
    ThreadRequest {
        conversation: "C1".into(),
        root: ROOT.into(),
        now: 1_700_000_000,
        tz: "UTC".into(),
    }
}

fn texts(v: &ThreadView) -> Vec<String> {
    v.items
        .iter()
        .filter_map(|i| match &i.kind {
            TimelineItemKind::Message { row } => Some(row.ts.clone()),
            _ => None,
        })
        .collect()
}

/// Pulls the thread until `pred` holds.
fn wait_view(s: &Session, what: &str, pred: impl Fn(&ThreadView) -> bool) -> ThreadView {
    let deadline = Instant::now() + WAIT;
    loop {
        let v = s.thread(req());
        if pred(&v) {
            return v;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn thread_marks(p: &FakeProvider) -> Vec<Call> {
    p.calls()
        .into_iter()
        .filter(|c| matches!(c, Call::MarkThreadRead { .. }))
        .collect()
}

#[test]
fn open_thread_shows_the_root_the_replies_and_the_title() {
    let u = start();
    u.s.open("C1".into());
    u.rec.wait("history", |b| {
        b.iter()
            .flatten()
            .any(|k| matches!(k, ChangeKind::Timeline { .. }))
    });
    u.s.open_thread("C1".into(), ROOT.into(), None);
    let v = wait_view(&u.s, "the replies", |v| texts(v).len() == 2);
    assert_eq!(v.title, "Thread in #general");
    assert_eq!(v.top, TopEdgeView::None);
    assert_eq!(texts(&v), ["0000000002.000000", "0000000003.000000"]);
    assert_eq!(v.root.as_ref().map(|r| r.ts.as_str()), Some(ROOT));
    assert!(v.live);
    assert_eq!(v.scroll_to, None);
    // The first item is the day divider, as in the timeline.
    assert!(matches!(v.items[0].kind, TimelineItemKind::Day { .. }));
    assert!(u.rec.any(|k| matches!(
        k,
        ChangeKind::Thread { conversation, root } if conversation == "C1" && root == ROOT
    )));
}

/// I-20: the bar's second line names the conversation as the sidebar does.
fn subtitle_of(u: &Up, c: &str) -> String {
    let deadline = Instant::now() + WAIT;
    loop {
        let v = u.s.thread(ThreadRequest {
            conversation: c.into(),
            ..req()
        });
        if !v.subtitle.is_empty() && v.subtitle != c {
            return v.subtitle;
        }
        assert!(Instant::now() < deadline, "no name: {:?}", v.subtitle);
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_group_thread_is_subtitled_with_its_people() {
    let u = start_with(|p| {
        p.add_member(member("U3", "Cy"));
        p.add_conversation(domain::Conversation {
            kind: domain::ConversationKind::Group,
            member_ids: vec![uid("U1"), uid("U2"), uid("U3")].into(),
            ..conv("G1", "mpdm-ann--bo--cy-1")
        });
    });
    u.rec.wait("ready", |_| true);
    let deadline = Instant::now() + WAIT;
    while subtitle_of(&u, "G1") != "Bo, Cy" {
        assert!(Instant::now() < deadline, "{}", subtitle_of(&u, "G1"));
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_thread_with_an_unknown_person_shows_no_id() {
    let u = start_with(|p| {
        p.add_conversation(domain::Conversation {
            kind: domain::ConversationKind::Direct,
            peer: Some(uid("U9")),
            ..conv("D9", "")
        });
    });
    assert_eq!(subtitle_of(&u, "D9"), "Unknown");
}

#[test]
fn thread_affected_matches_its_thread_and_members_only() {
    let t = |c: &str, r: &str| ChangeKind::Thread {
        conversation: c.into(),
        root: r.into(),
    };
    assert!(thread_affected(
        vec![t("C1", ROOT)],
        "C1".into(),
        ROOT.into()
    ));
    assert!(!thread_affected(
        vec![t("C1", "9.0")],
        "C1".into(),
        ROOT.into()
    ));
    assert!(!thread_affected(
        vec![t("C2", ROOT)],
        "C1".into(),
        ROOT.into()
    ));
    assert!(thread_affected(
        vec![ChangeKind::Conversations],
        "C1".into(),
        ROOT.into()
    ));
    assert!(thread_affected(
        vec![ChangeKind::Members],
        "C1".into(),
        ROOT.into()
    ));
    assert!(!thread_affected(
        vec![ChangeKind::Timeline {
            conversation: "C1".into()
        }],
        "C1".into(),
        ROOT.into()
    ));
}

#[test]
fn a_reply_jump_scrolls_once_per_seq_and_the_viewers_stay_balanced() {
    let u = start();
    u.s.open_thread("C1".into(), ROOT.into(), Some("0000000003.000000".into()));
    let v = wait_view(&u.s, "the jump", |v| v.scroll_to.is_some());
    assert_eq!(
        v.scroll_to,
        Some(ScrollTo {
            key: "m/0000000003.000000".into(),
            seq: 1
        })
    );
    // Pulling again does not move the seq.
    assert_eq!(u.s.thread(req()).scroll_to.map(|s| s.seq), Some(1));
    // A second jump within the open thread counts again; each call is a viewer.
    u.s.open_thread("C1".into(), ROOT.into(), Some("0000000002.000000".into()));
    let v = u.s.thread(req());
    assert_eq!(
        v.scroll_to,
        Some(ScrollTo {
            key: "m/0000000002.000000".into(),
            seq: 2
        })
    );
    // A call without a jump leaves the pending jump alone, and blur too.
    u.s.open_thread("C1".into(), ROOT.into(), None);
    u.s.blur();
    assert_eq!(u.s.thread(req()).scroll_to.map(|s| s.seq), Some(2));
    // One close per open ends the thread: the core dropped it.
    u.s.close_thread("C1".into(), ROOT.into());
    u.s.close_thread("C1".into(), ROOT.into());
    std::thread::sleep(QUIET);
    assert_eq!(texts(&u.s.thread(req())).len(), 2);
    u.s.close_thread("C1".into(), ROOT.into());
    wait_view(&u.s, "the thread dropped", |v| {
        v.root.is_none() && v.items.is_empty()
    });
    assert_eq!(u.s.thread(req()).scroll_to, None);
}

#[test]
fn each_open_needs_its_own_close_and_a_stray_close_is_ignored() {
    let u = start();
    u.s.close_thread("C1".into(), ROOT.into());
    u.s.open_thread("C1".into(), ROOT.into(), None);
    u.s.open_thread("C1".into(), ROOT.into(), None);
    wait_view(&u.s, "the replies", |v| texts(v).len() == 2);
    u.s.close_thread("C1".into(), ROOT.into());
    std::thread::sleep(QUIET);
    assert_eq!(texts(&u.s.thread(req())).len(), 2);
    u.s.close_thread("C1".into(), ROOT.into());
    wait_view(&u.s, "the thread dropped", |v| v.items.is_empty());
    u.s.end();
}

#[test]
fn a_failed_first_page_shows_failed_and_retry_loads_it() {
    let u = start_with(|p| p.fail_next(Op::Replies, ProviderError::Network("down".into())));
    u.s.open_thread("C1".into(), ROOT.into(), None);
    let v = wait_view(&u.s, "the failure", |v| {
        matches!(v.top, TopEdgeView::Failed { .. })
    });
    assert!(v.items.is_empty());
    u.s.retry_thread("C1".into(), ROOT.into());
    let v = wait_view(&u.s, "the retry", |v| texts(v).len() == 2);
    assert_eq!(v.top, TopEdgeView::None);
}

#[test]
fn focus_thread_marks_read_only_at_the_bottom_and_once() {
    let u = start();
    u.s.open_thread("C1".into(), ROOT.into(), None);
    wait_view(&u.s, "the replies", |v| texts(v).len() == 2);
    u.s.focus_thread("C1".into(), ROOT.into(), false);
    std::thread::sleep(QUIET);
    assert!(thread_marks(&u.p).is_empty(), "{:?}", u.p.calls());

    u.s.focus_thread("C1".into(), ROOT.into(), true);
    let deadline = Instant::now() + WAIT;
    while thread_marks(&u.p).is_empty() {
        assert!(
            Instant::now() < deadline,
            "no thread mark: {:?}",
            u.p.calls()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let Some(Call::MarkThreadRead { ts, .. }) = thread_marks(&u.p).pop() else {
        unreachable!()
    };
    assert_eq!(&*ts.0, "0000000003.000000");
    u.s.focus_thread("C1".into(), ROOT.into(), true);
    std::thread::sleep(QUIET);
    assert_eq!(thread_marks(&u.p).len(), 1);
}

fn wait_marks(p: &FakeProvider, n: usize) {
    let deadline = Instant::now() + WAIT;
    while thread_marks(p).len() < n {
        assert!(Instant::now() < deadline, "no thread mark: {:?}", p.calls());
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn badge(s: &Session) -> i32 {
    s.sidebar(SidebarRequest::default())
        .sections
        .iter()
        .flat_map(|sec| sec.rows.iter())
        .find(|r| r.id == "C1")
        .map_or(0, |r| r.mentions)
}

#[test]
fn blur_ends_the_thread_focus() {
    let u = start();
    u.s.open_thread("C1".into(), ROOT.into(), None);
    wait_view(&u.s, "the replies", |v| texts(v).len() == 2);
    u.s.focus_thread("C1".into(), ROOT.into(), true);
    wait_marks(&u.p, 1);
    u.s.blur();
    // A page with a newer reply lands after the blur: not marked read.
    u.p.add_message(reply("0000000004.000000", "third"));
    u.s.open_thread("C1".into(), ROOT.into(), None);
    wait_view(&u.s, "the new reply", |v| texts(v).len() == 3);
    std::thread::sleep(QUIET);
    assert_eq!(thread_marks(&u.p).len(), 1, "{:?}", u.p.calls());
}

#[test]
fn a_paused_session_marks_nothing_until_it_resumes() {
    let u = start();
    u.s.open_thread("C1".into(), ROOT.into(), None);
    wait_view(&u.s, "the replies", |v| texts(v).len() == 2);
    u.s.pause();
    u.s.focus_thread("C1".into(), ROOT.into(), true);
    std::thread::sleep(QUIET);
    assert!(thread_marks(&u.p).is_empty(), "{:?}", u.p.calls());
    u.s.resume();
    wait_marks(&u.p, 1);
}

#[test]
fn end_releases_every_viewer() {
    let u = start();
    u.s.open_thread("C1".into(), ROOT.into(), None);
    u.s.open_thread("C1".into(), ROOT.into(), None);
    wait_view(&u.s, "the replies", |v| texts(v).len() == 2);
    u.s.end();
    wait_view(&u.s, "the thread dropped", |v| {
        v.root.is_none() && v.items.is_empty()
    });
}

#[test]
fn a_failed_page_arriving_after_close_does_not_set_failed() {
    let u = start_with(|p| {
        p.hold(Op::Replies);
        p.fail_next(Op::Replies, ProviderError::Network("down".into()));
    });
    u.s.open_thread("C1".into(), ROOT.into(), None);
    std::thread::sleep(QUIET);
    u.s.close_thread("C1".into(), ROOT.into());
    std::thread::sleep(QUIET);
    u.p.release();
    std::thread::sleep(QUIET);
    let v = u.s.thread(req());
    assert!(!matches!(v.top, TopEdgeView::Failed { .. }), "{:?}", v.top);
}

#[test]
fn at_bottom_false_leaves_the_thread_mentions_alone_and_true_clears_them() {
    let u = start_with(|p| {
        let mut c = conv("C1", "general");
        c.thread_mentions = 2;
        p.add_conversation(c);
        for t in ["0000000002.000000", "0000000003.000000"] {
            p.add_message(Message {
                mentions: vec![domain::Mention::User(uid("U1"))].into(),
                author: Some(uid("U2")),
                ..reply(t, "hi @Ann")
            });
        }
    });
    assert_eq!(badge(&u.s), 2);
    u.s.open_thread("C1".into(), ROOT.into(), None);
    wait_view(&u.s, "the replies", |v| texts(v).len() == 2);
    u.s.focus_thread("C1".into(), ROOT.into(), false);
    std::thread::sleep(QUIET);
    assert_eq!(badge(&u.s), 2);
    assert!(thread_marks(&u.p).is_empty());
    u.s.focus_thread("C1".into(), ROOT.into(), true);
    wait_marks(&u.p, 1);
    let deadline = Instant::now() + WAIT;
    while badge(&u.s) != 0 {
        assert!(Instant::now() < deadline, "badge stays {}", badge(&u.s));
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_thread_composer_has_the_also_send_label_and_the_reply_placeholder() {
    let u = start();
    let thread = u.s.composer(ComposerRequest {
        conversation: "C1".into(),
        thread: Some(ROOT.into()),
    });
    assert_eq!(thread.placeholder, "Reply…");
    assert_eq!(
        thread.also_send_label.as_deref(),
        Some("Also send to #general")
    );
    let chan = u.s.composer(ComposerRequest {
        conversation: "C1".into(),
        thread: None,
    });
    assert_eq!(chan.also_send_label, None);
    assert_eq!(chan.placeholder, "Message #general");
}

#[test]
fn a_reply_changes_the_thread_and_the_parent_timeline() {
    let u = start();
    u.s.open("C1".into());
    u.rec.wait("history", |b| {
        b.iter()
            .flatten()
            .any(|k| matches!(k, ChangeKind::Timeline { .. }))
    });
    u.s.open_thread("C1".into(), ROOT.into(), None);
    wait_view(&u.s, "the replies", |v| texts(v).len() == 2);
    let before = u.rec.batches.lock().unwrap().len();
    u.p.push_event(ProviderEvent::MessagePosted(reply(
        "0000000004.000000",
        "third",
    )));
    u.rec.wait("the reply batch", |b| {
        let new: Vec<&ChangeKind> = b[before..].iter().flatten().collect();
        new.iter().any(|k| matches!(k, ChangeKind::Thread { .. }))
            && new
                .iter()
                .any(|k| matches!(k, ChangeKind::Timeline { conversation } if conversation == "C1"))
    });
    let t = u.s.timeline(TimelineRequest {
        conversation: "C1".into(),
        now: 1_700_000_000,
        tz: "UTC".into(),
    });
    let count = t.items.iter().find_map(|i| match &i.kind {
        TimelineItemKind::Message { row } if row.ts == ROOT => {
            row.thread.as_ref().map(|s| s.reply_count)
        }
        _ => None,
    });
    assert_eq!(count, Some(3));
}

/// I-11: "Thread" with the conversation under it; `title` stays for Android.
#[test]
fn a_thread_has_a_heading_and_the_conversation_under_it() {
    let u = start();
    u.s.open("C1".into());
    u.s.open_thread("C1".into(), ROOT.into(), None);
    let v = wait_view(&u.s, "the replies", |v| texts(v).len() == 2);
    assert_eq!(v.heading, "Thread");
    assert_eq!(v.subtitle, "#general");
    assert_eq!(v.title, "Thread in #general");
}
