//! `Session.watch_visible`: the rows on screen become the people the provider
//! watches, once per change, and a presence event reaches the app.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use domain::test_support::{Call, FakeFactory, FakeProvider, conv, member, uid};
use domain::{AccountInfo, Capabilities, Conversation, ConversationKind, ProviderEvent};
use parla_ffi::{
    ChangeKind, FirstSyncView, Session, SessionFailure, SessionListener, SessionProviders,
    Workspaces, header_affected, timeline_affected,
};
use settings::WorkspaceKey;

const WAIT: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(200);

#[derive(Default)]
struct Rec {
    ready: Mutex<bool>,
    kinds: Mutex<Vec<ChangeKind>>,
    cv: Condvar,
}

impl Rec {
    fn wait(&self, what: &str, pred: impl Fn(&[ChangeKind], bool) -> bool) {
        let deadline = Instant::now() + WAIT;
        let mut g = self.kinds.lock().unwrap();
        while !pred(&g, *self.ready.lock().unwrap()) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "timed out waiting for {what}");
            g = self.cv.wait_timeout(g, left).unwrap().0;
        }
    }
}

struct L(Arc<Rec>);

impl SessionListener for L {
    fn on_first_sync(&self, _: FirstSyncView) {}
    fn on_ready(&self) {
        *self.0.ready.lock().unwrap() = true;
        let _g = self.0.kinds.lock().unwrap();
        self.0.cv.notify_all();
    }
    fn on_failed(&self, _: SessionFailure) {}
    fn on_changed(&self, kinds: Vec<ChangeKind>) {
        self.0.kinds.lock().unwrap().extend(kinds);
        self.0.cv.notify_all();
    }
}

fn dm(id: &str, peer: &str) -> Conversation {
    Conversation {
        kind: ConversationKind::Direct,
        peer: Some(uid(peer)),
        ..conv(id, "")
    }
}

struct Up {
    p: Arc<FakeProvider>,
    s: Arc<Session>,
    rec: Arc<Rec>,
    /// Kept so the session thread outlives the test body.
    _ws: Arc<Workspaces>,
}

fn start(watch_cap: bool) -> Up {
    start_with(watch_cap, Duration::from_millis(20), true)
}

fn start_with(watch_cap: bool, debounce: Duration, wait_ready: bool) -> Up {
    let p = Arc::new(
        FakeProvider::new("acme", uid("U1")).with_capabilities(Capabilities {
            presence_watch: watch_cap,
            ..Default::default()
        }),
    );
    p.add_conversation(conv("C1", "general"));
    p.add_conversation(dm("D2", "U2"));
    p.add_conversation(dm("D3", "U3"));
    p.add_member(member("U1", "Ann"));
    p.add_member(member("U2", "Bo"));
    p.add_member(member("U3", "Cy"));
    let factory = FakeFactory::default().with_provider(p.clone());
    factory.set_accounts(vec![AccountInfo {
        key: WorkspaceKey::new("fake", "acme"),
        name: Arc::from("Acme"),
        org: None,
        icon: None,
    }]);
    let providers =
        SessionProviders::new(vec![Arc::new(factory) as Arc<dyn domain::ProviderFactory>])
            .with_presence_debounce(debounce);
    let ws = Workspaces::with_providers(
        Arc::new(Mutex::new("en".to_string())),
        Box::new(move |_| providers),
    )
    .unwrap();
    let rec = Arc::new(Rec::default());
    let s = ws
        .open("fake/acme".into(), Arc::new(L(rec.clone())))
        .unwrap();
    if wait_ready {
        rec.wait("ready", |_, ready| ready);
    }
    Up { p, s, rec, _ws: ws }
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

fn wait_watches(p: &FakeProvider, n: usize) {
    let deadline = Instant::now() + WAIT;
    while watches(p).len() < n {
        assert!(
            Instant::now() < deadline,
            "no watch_presence: {:?}",
            p.calls()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn watch_visible_sends_the_people_of_the_direct_message_rows() {
    let Up { p, s, _ws, .. } = start(true);
    s.watch_visible(vec!["C1".into(), "D2".into(), "gone".into()]);
    wait_watches(&p, 1);
    assert_eq!(watches(&p), vec![vec![uid("U2")]]);
}

#[test]
fn an_unchanged_set_sends_nothing() {
    let Up { p, s, _ws, .. } = start(true);
    s.watch_visible(vec!["D2".into()]);
    wait_watches(&p, 1);
    s.watch_visible(vec!["D2".into()]);
    s.watch_visible(vec!["C1".into(), "D2".into()]);
    std::thread::sleep(QUIET);
    assert_eq!(watches(&p).len(), 1);
    s.watch_visible(vec!["D2".into(), "D3".into()]);
    wait_watches(&p, 2);
    assert_eq!(watches(&p)[1], vec![uid("U2"), uid("U3")]);
}

#[test]
fn a_presence_event_for_a_watched_person_fires_presence() {
    let Up { p, s, rec, _ws } = start(true);
    s.watch_visible(vec!["D2".into()]);
    wait_watches(&p, 1);
    p.push_event(ProviderEvent::Presence {
        user: uid("U2"),
        active: true,
    });
    rec.wait("presence", |k, _| k.contains(&ChangeKind::Presence));
}

fn subtitle(s: &Session) -> String {
    s.header("D2".into())
        .map(|h| h.subtitle)
        .unwrap_or_default()
}

fn presence(p: &FakeProvider, user: &str, active: bool) {
    p.push_event(ProviderEvent::Presence {
        user: uid(user),
        active,
    });
}

fn header_changes(kinds: &[ChangeKind]) -> usize {
    kinds
        .iter()
        .filter(|k| header_affected(vec![(*k).clone()], "D2".into()))
        .count()
}

/// I-07: the open direct message watches its peer, and only the bar is told.
#[test]
fn an_open_direct_message_header_follows_its_peer() {
    let Up { p, s, rec, _ws } = start(true);
    s.focus("D2".into(), true);
    wait_watches(&p, 1);
    assert_eq!(watches(&p), vec![vec![uid("U2")]]);
    presence(&p, "U2", true);
    rec.wait("header", |k, _| header_changes(k) == 1);
    assert_eq!(subtitle(&s), "Active");
    rec.kinds.lock().unwrap().clear();
    presence(&p, "U2", false);
    rec.wait("header", |k, _| header_changes(k) == 1);
    assert_eq!(subtitle(&s), "Away");
    // Nothing here asks for the timeline to be built again.
    let kinds = rec.kinds.lock().unwrap().clone();
    assert!(!timeline_affected(kinds, "D2".into()));
}

#[test]
fn another_persons_presence_leaves_the_header_alone() {
    let Up { p, s, rec, _ws } = start(true);
    s.watch_visible(vec!["D3".into()]);
    s.focus("D2".into(), true);
    wait_watches(&p, 1);
    // The sidebar's people stay watched beside the open conversation's.
    assert_eq!(watches(&p).last(), Some(&vec![uid("U2"), uid("U3")]));
    rec.kinds.lock().unwrap().clear();
    presence(&p, "U3", true);
    rec.wait("presence", |k, _| k.contains(&ChangeKind::Presence));
    std::thread::sleep(QUIET);
    assert_eq!(header_changes(&rec.kinds.lock().unwrap()), 0);
}

#[test]
fn closing_the_conversation_stops_watching_its_peer() {
    let Up { p, s, _ws, .. } = start(true);
    s.watch_visible(vec!["D3".into()]);
    s.focus("D2".into(), true);
    wait_watches(&p, 1);
    s.blur();
    wait_watches(&p, 2);
    assert_eq!(watches(&p)[1], vec![uid("U3")]);
}

#[test]
fn without_the_capability_nothing_is_watched() {
    let Up { p, s, _ws, .. } = start(false);
    s.watch_visible(vec!["D2".into()]);
    std::thread::sleep(QUIET);
    assert!(watches(&p).is_empty());
}

#[test]
fn paused_sessions_hold_the_set_until_resume() {
    let Up { p, s, _ws, .. } = start(true);
    s.pause();
    s.watch_visible(vec!["D2".into()]);
    std::thread::sleep(QUIET);
    assert!(watches(&p).is_empty());
    s.resume();
    wait_watches(&p, 1);
    assert_eq!(watches(&p), vec![vec![uid("U2")]]);
}

#[test]
fn quick_changes_are_one_watch_with_the_last_set() {
    let Up { p, s, _ws, .. } = start_with(true, Duration::from_millis(300), true);
    s.watch_visible(vec!["D2".into()]);
    s.watch_visible(vec!["D2".into(), "D3".into()]);
    s.watch_visible(vec!["D3".into()]);
    std::thread::sleep(Duration::from_millis(100));
    assert!(watches(&p).is_empty(), "still settling");
    wait_watches(&p, 1);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(watches(&p), vec![vec![uid("U3")]]);
}

#[test]
fn a_set_sent_before_ready_is_applied_at_bootstrap() {
    let Up { p, s, rec, _ws } = start_with(true, Duration::from_secs(60), false);
    s.watch_visible(vec!["D3".into()]);
    rec.wait("ready", |_, ready| ready);
    // The 60 s settle timer is never armed: the start applied it.
    wait_watches(&p, 1);
    assert_eq!(watches(&p), vec![vec![uid("U3")]]);
}

#[test]
fn a_conversation_change_leaves_a_settled_set_alone() {
    let Up { p, s, rec, _ws } = start(true);
    s.watch_visible(vec!["D2".into(), "D9".into()]);
    wait_watches(&p, 1);
    // A new message in a watched direct message changes conversations; the
    // set is the same, so nothing more is sent. (D9 is unknown to the core:
    // the phone bridge does not load unknown conversations yet.)
    p.push_event(ProviderEvent::MessagePosted(domain::test_support::msg(
        "D2", "1.1", "hi",
    )));
    rec.wait("conversations", |k, _| {
        k.contains(&ChangeKind::Conversations)
    });
    std::thread::sleep(QUIET);
    assert_eq!(watches(&p).len(), 1);
}
