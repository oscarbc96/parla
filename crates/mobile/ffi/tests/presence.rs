//! `Session.watch_visible`: the rows on screen become the people the provider
//! watches, once per change, and a presence event reaches the app.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use domain::test_support::{Call, FakeFactory, FakeProvider, conv, member, uid};
use domain::{AccountInfo, Capabilities, Conversation, ConversationKind, ProviderEvent};
use parla_ffi::{
    ChangeKind, FirstSyncView, Session, SessionFailure, SessionListener, SessionProviders,
    Workspaces,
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

fn start(watch_cap: bool) -> (Arc<FakeProvider>, Arc<Session>, Arc<Rec>) {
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
    // Keep the runtime alive with the session.
    std::mem::forget(ws);
    (p, s, rec)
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
    let (p, s, _rec) = start(true);
    s.watch_visible(vec!["C1".into(), "D2".into(), "gone".into()]);
    wait_watches(&p, 1);
    assert_eq!(watches(&p), vec![vec![uid("U2")]]);
}

#[test]
fn an_unchanged_set_sends_nothing() {
    let (p, s, _rec) = start(true);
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
    let (p, s, rec) = start(true);
    s.watch_visible(vec!["D2".into()]);
    wait_watches(&p, 1);
    p.push_event(ProviderEvent::Presence {
        user: uid("U2"),
        active: true,
    });
    rec.wait("presence", |k, _| k.contains(&ChangeKind::Presence));
}

#[test]
fn without_the_capability_nothing_is_watched() {
    let (p, s, _rec) = start(false);
    s.watch_visible(vec!["D2".into()]);
    std::thread::sleep(QUIET);
    assert!(watches(&p).is_empty());
}

#[test]
fn paused_sessions_hold_the_set_until_resume() {
    let (p, s, _rec) = start(true);
    s.pause();
    s.watch_visible(vec!["D2".into()]);
    std::thread::sleep(QUIET);
    assert!(watches(&p).is_empty());
    s.resume();
    wait_watches(&p, 1);
    assert_eq!(watches(&p), vec![vec![uid("U2")]]);
}
