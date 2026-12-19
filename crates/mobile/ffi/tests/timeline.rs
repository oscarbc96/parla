//! `Session.open`, `focus`, `load_older` and `retry_history`: the core runs the
//! conversation's history and read marker through `effects::Runner`.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use domain::test_support::{Call, FakeFactory, FakeProvider, Op, conv, member, msg, ts, uid};
use domain::{AccountInfo, Conversation, ProviderError};
use parla_ffi::{
    ChangeKind, FirstSyncView, Session, SessionFailure, SessionListener, SessionProviders,
    Workspaces, timeline_affected,
};
use settings::WorkspaceKey;

const WAIT: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(300);

#[derive(Default)]
struct Rec {
    ready: Mutex<bool>,
    batches: Mutex<Vec<Vec<ChangeKind>>>,
    cv: Condvar,
}

impl Rec {
    fn wait(&self, what: &str, pred: impl Fn(&[Vec<ChangeKind>], bool) -> bool) {
        let deadline = Instant::now() + WAIT;
        let mut g = self.batches.lock().unwrap();
        while !pred(&g, *self.ready.lock().unwrap()) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "timed out waiting for {what}");
            g = self.cv.wait_timeout(g, left).unwrap().0;
        }
    }

    /// The batches that touched the timeline of `c`.
    fn timeline_batches(&self, c: &str) -> usize {
        self.batches
            .lock()
            .unwrap()
            .iter()
            .filter(|k| timeline_affected(k.to_vec(), c.into()))
            .count()
    }

    fn wait_timeline(&self, c: &str, n: usize) {
        self.wait(&format!("{n} timeline batches of {c}"), |b, _| {
            b.iter()
                .filter(|k| timeline_affected(k.to_vec(), c.into()))
                .count()
                >= n
        });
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
    /// Kept so the session thread outlives the test body.
    _ws: Arc<Workspaces>,
}

/// `count` messages in C1, ascending; C2 has one.
fn start(count: usize) -> Up {
    start_with(count, false)
}

/// As `start`; with `latest` the bootstrap says C1's newest message and that
/// it is unread, as a real provider's does.
fn start_with(count: usize, latest: bool) -> Up {
    let p = Arc::new(FakeProvider::new("acme", uid("U1")));
    p.add_conversation(if latest {
        Conversation {
            latest: Some(ts(&format!("{count:010}.000000"))),
            unread: true,
            ..conv("C1", "general")
        }
    } else {
        conv("C1", "general")
    });
    p.add_conversation(conv("C2", "random"));
    p.add_member(member("U1", "Ann"));
    p.add_member(member("U2", "Bo"));
    for i in 1..=count {
        p.add_message(msg("C1", &format!("{i:010}.000000"), &format!("m{i}")));
    }
    p.add_message(msg("C2", "0000000001.000000", "hi"));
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
    rec.wait("ready", |_, ready| ready);
    Up { p, s, rec, _ws: ws }
}

fn marks(p: &FakeProvider) -> usize {
    p.calls()
        .iter()
        .filter(|c| matches!(c, Call::MarkRead { .. }))
        .count()
}

fn wait_marks(p: &FakeProvider, n: usize) {
    let deadline = Instant::now() + WAIT;
    while marks(p) < n {
        assert!(Instant::now() < deadline, "no mark read: {:?}", p.calls());
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn open_emits_timeline_for_that_conversation_only() {
    let Up { s, rec, _ws, .. } = start(3);
    s.open("C1".into());
    // The open itself, then the first page.
    rec.wait_timeline("C1", 2);
    assert_eq!(rec.timeline_batches("C2"), 0);
    let all: Vec<ChangeKind> = rec.batches.lock().unwrap().concat();
    assert!(timeline_affected(all.clone(), "C1".into()));
    assert!(!timeline_affected(all, "C2".into()));
}

#[test]
fn timeline_affected_filters_by_conversation() {
    let kinds = vec![
        ChangeKind::Presence,
        ChangeKind::Timeline {
            conversation: "C1".into(),
        },
    ];
    assert!(timeline_affected(kinds.clone(), "C1".into()));
    assert!(!timeline_affected(kinds, "C2".into()));
    assert!(!timeline_affected(
        vec![ChangeKind::Conversations],
        "C1".into()
    ));
}

#[test]
fn focus_at_bottom_while_resumed_marks_read_once() {
    let Up { p, s, rec, _ws, .. } = start(3);
    s.open("C1".into());
    rec.wait_timeline("C1", 2);
    s.focus("C1".into(), true);
    wait_marks(&p, 1);
    s.focus("C1".into(), true);
    std::thread::sleep(QUIET);
    assert_eq!(marks(&p), 1);
}

#[test]
fn focus_while_paused_does_not_mark_read_until_resume() {
    let Up { p, s, rec, _ws, .. } = start(3);
    s.pause();
    s.open("C1".into());
    s.focus("C1".into(), true);
    std::thread::sleep(QUIET);
    assert_eq!(marks(&p), 0);
    s.resume();
    wait_marks(&p, 1);
    rec.wait_timeline("C1", 1);
    std::thread::sleep(QUIET);
    assert_eq!(marks(&p), 1);
}

#[test]
fn load_older_fetches_a_page_and_emits_timeline() {
    // The first page holds 50 messages; 10 more are older.
    let Up { s, rec, _ws, .. } = start(60);
    s.open("C1".into());
    rec.wait_timeline("C1", 2);
    std::thread::sleep(QUIET);
    let before = rec.timeline_batches("C1");
    s.load_older("C1".into());
    rec.wait_timeline("C1", before + 1);
}

#[test]
fn a_failed_first_page_waits_for_retry_history() {
    let Up { p, s, rec, _ws, .. } = start(3);
    p.fail_next(Op::History, ProviderError::Other("offline".into()));
    s.open("C1".into());
    // The open, then the failure.
    rec.wait_timeline("C1", 2);
    s.focus("C1".into(), true);
    std::thread::sleep(QUIET);
    assert_eq!(marks(&p), 0, "nothing was loaded to read");
    s.retry_history("C1".into());
    // The retry loaded the page under the focus, which read it.
    wait_marks(&p, 1);
}

#[test]
fn retry_history_without_a_failure_does_nothing() {
    let Up { p, s, rec, _ws, .. } = start(3);
    s.open("C1".into());
    rec.wait_timeline("C1", 2);
    std::thread::sleep(QUIET);
    s.focus("C1".into(), true);
    wait_marks(&p, 1);
    s.retry_history("C1".into());
    std::thread::sleep(QUIET);
    assert_eq!(marks(&p), 1);
}

#[test]
fn open_reads_up_to_the_latest_message_whatever_the_focus() {
    let Up { p, s, _ws, .. } = start_with(3, true);
    s.open("C1".into());
    wait_marks(&p, 1);
    let Some(Call::MarkRead { ts: t, .. }) = p
        .calls()
        .into_iter()
        .find(|c| matches!(c, Call::MarkRead { .. }))
    else {
        unreachable!()
    };
    assert_eq!(t, ts("0000000003.000000"));
}

#[test]
fn open_while_paused_sends_its_read_marker_on_resume() {
    let Up { p, s, _ws, .. } = start_with(3, true);
    s.pause();
    s.open("C1".into());
    std::thread::sleep(QUIET);
    assert_eq!(marks(&p), 0);
    s.resume();
    wait_marks(&p, 1);
}

#[test]
fn load_older_reports_when_it_starts_and_when_the_page_arrives() {
    let Up { s, rec, _ws, .. } = start(60);
    s.open("C1".into());
    rec.wait_timeline("C1", 2);
    let before = rec.timeline_batches("C1");
    s.load_older("C1".into());
    // The loading state, then the page.
    rec.wait_timeline("C1", before + 2);
}

#[test]
fn paging_past_the_window_returns_it_live_so_the_bottom_reads() {
    // Five pages of 50: the fourth older page pushes the newest rows out of
    // the 200-row window, which the core brings back with a newer fetch once
    // the focus is at the bottom.
    let Up { p, s, rec, _ws, .. } = start(260);
    s.open("C1".into());
    rec.wait_timeline("C1", 2);
    for _ in 0..4 {
        let n = rec.timeline_batches("C1");
        s.load_older("C1".into());
        rec.wait_timeline("C1", n + 2);
    }
    s.focus("C1".into(), true);
    wait_marks(&p, 1);
}
