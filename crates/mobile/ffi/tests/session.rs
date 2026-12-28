//! The workspace Session bridge over fake providers: list, open, first sync,
//! failure and retry, pause and resume, close, reopen and callback threads.

use std::sync::{Arc, Condvar, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use domain::test_support::{Call, FakeFactory, FakeProvider, Op, member, uid};
use domain::{AccountInfo, Conversation, ProviderError, ProviderEvent};
use parla_ffi::{
    CandidateView, ChangeKind, FirstSyncList, FirstSyncPhase, FirstSyncView, ParlaCore, ParlaError,
    Session, SessionFailure, SessionListener, SessionProviders, SidebarRequest, SidebarSectionKey,
    SyncStepKind, SyncStepState, WorkspaceStatus, Workspaces, sidebar_affected,
};
use settings::WorkspaceKey;

const WAIT: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(150);

#[derive(Clone, Debug, PartialEq)]
enum Ev {
    FirstSync(FirstSyncView),
    Ready,
    Failed(SessionFailure),
    Changed(Vec<ChangeKind>),
}

/// A test's extra step on the callback thread.
type Hook = Box<dyn Fn(&Ev) + Send>;

#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<(Ev, ThreadId)>>,
    cv: Condvar,
    /// Run on the callback thread after each event is recorded.
    hook: Mutex<Option<Hook>>,
}

impl Recorder {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn push(&self, ev: Ev) {
        let hook_ev = ev.clone();
        {
            let mut g = self.events.lock().unwrap();
            g.push((ev, std::thread::current().id()));
            self.cv.notify_all();
        }
        if let Some(h) = &*self.hook.lock().unwrap() {
            h(&hook_ev);
        }
    }

    fn all(&self) -> Vec<Ev> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .map(|(e, _)| e.clone())
            .collect()
    }

    fn count(&self, pred: impl Fn(&Ev) -> bool) -> usize {
        self.all().iter().filter(|e| pred(e)).count()
    }

    fn threads(&self) -> Vec<ThreadId> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .map(|(_, t)| *t)
            .collect()
    }

    /// Waits until some event after index `from` satisfies `pred`; returns it.
    fn wait_after(&self, from: usize, pred: impl Fn(&Ev) -> bool) -> Ev {
        let deadline = Instant::now() + WAIT;
        let mut g = self.events.lock().unwrap();
        loop {
            if let Some((e, _)) = g.iter().skip(from).find(|(e, _)| pred(e)) {
                return e.clone();
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "timed out; saw {:?}", g);
            g = self.cv.wait_timeout(g, left).unwrap().0;
        }
    }

    fn wait(&self, pred: impl Fn(&Ev) -> bool) -> Ev {
        self.wait_after(0, pred)
    }

    fn len(&self) -> usize {
        self.events.lock().unwrap().len()
    }
}

struct Listener(Arc<Recorder>);

impl SessionListener for Listener {
    fn on_first_sync(&self, view: FirstSyncView) {
        self.0.push(Ev::FirstSync(view));
    }
    fn on_ready(&self) {
        self.0.push(Ev::Ready);
    }
    fn on_failed(&self, failure: SessionFailure) {
        self.0.push(Ev::Failed(failure));
    }
    fn on_changed(&self, kinds: Vec<ChangeKind>) {
        self.0.push(Ev::Changed(kinds));
    }
}

fn is_ready(e: &Ev) -> bool {
    matches!(e, Ev::Ready)
}
fn is_failed(e: &Ev) -> bool {
    matches!(e, Ev::Failed(_))
}
fn is_changed(e: &Ev) -> bool {
    matches!(e, Ev::Changed(_))
}

fn fake(id: &str) -> Arc<FakeProvider> {
    let p = Arc::new(FakeProvider::new(id, uid("U1")));
    p.add_conversation(domain::test_support::conv("C1", "general"));
    p.add_member(member("U1", "Ann"));
    p
}

struct Fixture {
    ws: Arc<Workspaces>,
    acme: Arc<FakeProvider>,
    globex: Arc<FakeProvider>,
}

fn fixture_with(timeout: Option<Duration>) -> Fixture {
    fixture_in(timeout, None)
}

/// A fixture whose "last opened" record lives in `dir` (in memory when none).
fn fixture_in(timeout: Option<Duration>, dir: Option<&std::path::Path>) -> Fixture {
    let (providers, acme, globex) = fake_providers(timeout);
    let ws = Workspaces::with_providers_at(
        Arc::new(Mutex::new("en".to_string())),
        Box::new(move |_rt| providers),
        dir.map(std::path::Path::to_path_buf),
    )
    .expect("the session thread starts");
    Fixture { ws, acme, globex }
}

fn fake_providers(
    timeout: Option<Duration>,
) -> (SessionProviders, Arc<FakeProvider>, Arc<FakeProvider>) {
    let acme = fake("acme");
    let globex = fake("globex");
    let factory = FakeFactory::default()
        .with_provider(acme.clone())
        .with_provider(globex.clone())
        // globex has no credential.
        .with_missing_credential(WorkspaceKey::new("fake", "globex"));
    factory.set_accounts(vec![
        AccountInfo {
            key: WorkspaceKey::new("fake", "acme"),
            name: Arc::from("Acme Inc"),
            org: Some(domain::OrgInfo {
                id: Arc::from("O1"),
                name: Arc::from("Big Org"),
            }),
            icon: None,
        },
        AccountInfo {
            key: WorkspaceKey::new("fake", "globex"),
            name: Arc::from("Globex"),
            org: None,
            icon: None,
        },
    ]);
    let factory = Arc::new(factory);
    let mut providers = SessionProviders::new(vec![factory as Arc<dyn domain::ProviderFactory>]);
    if let Some(t) = timeout {
        providers = providers.with_bootstrap_timeout(t);
    }
    (providers, acme, globex)
}

fn fixture() -> Fixture {
    fixture_with(None)
}

fn open(f: &Fixture, key: &str) -> (Arc<Session>, Arc<Recorder>) {
    let rec = Recorder::new();
    let s =
        f.ws.open(key.to_string(), Arc::new(Listener(rec.clone())))
            .expect("open");
    (s, rec)
}

fn ready(f: &Fixture, key: &str) -> (Arc<Session>, Arc<Recorder>) {
    let (s, rec) = open(f, key);
    rec.wait(is_ready);
    (s, rec)
}

#[test]
fn list_marks_a_missing_credential_expired() {
    let f = fixture();
    let list = f.ws.list();
    assert_eq!(list.len(), 2);
    let acme = &list[0];
    assert_eq!(acme.key, "fake/acme");
    assert_eq!(acme.provider, "fake");
    assert_eq!(acme.name, "Acme Inc");
    assert_eq!(acme.org.as_deref(), Some("Big Org"));
    assert_eq!(acme.initials, "AI");
    assert_eq!(acme.status, WorkspaceStatus::Ready);
    assert_eq!(list[1].org, None);
    assert_eq!(list[1].status, WorkspaceStatus::Expired);
}

#[test]
fn list_marks_a_workspace_expired_once_its_session_expired() {
    let f = fixture();
    f.acme
        .fail_next(Op::Bootstrap, ProviderError::SessionExpired);
    let (_s, rec) = open(&f, "fake/acme");
    let Ev::Failed(fail) = rec.wait(is_failed) else {
        unreachable!()
    };
    assert!(fail.expired);
    assert!(!fail.can_retry);
    assert_eq!(f.ws.list()[0].status, WorkspaceStatus::Expired);
}

#[test]
fn open_rejects_malformed_unknown_and_unsaved_keys() {
    let f = fixture();
    for key in ["", "acme", "fake/", "/acme", "fake/nobody", "other/acme"] {
        let r =
            f.ws.open(key.to_string(), Arc::new(Listener(Recorder::new())));
        assert!(
            matches!(r, Err(ParlaError::InvalidInput { .. })),
            "{key:?} should be refused"
        );
    }
    let text =
        f.ws.error_text(ParlaError::InvalidInput { detail: "x".into() });
    assert!(!text.is_empty());
}

#[test]
fn first_sync_reports_progress_then_ready_once() {
    let f = fixture();
    let (s, rec) = open(&f, "fake/acme");
    assert_eq!(s.key(), "fake/acme");
    rec.wait(is_ready);
    std::thread::sleep(QUIET);
    assert_eq!(rec.count(is_ready), 1);

    let views: Vec<FirstSyncView> = rec
        .all()
        .into_iter()
        .filter_map(|e| match e {
            Ev::FirstSync(v) => Some(v),
            _ => None,
        })
        .collect();
    assert!(views.len() >= 2, "a start and an end: {views:?}");
    assert!(views.windows(2).all(|w| w[0].percent <= w[1].percent));
    assert!(!views[0].done);
    assert!(views[0].title.contains("Acme Inc"));
    let last = views.last().unwrap();
    assert!(last.done);
    assert_eq!(last.percent, 100);
    assert_eq!(last.percent_text, "100%");
    assert_eq!(last.failed_text, None);
    assert!(last.steps.iter().all(|s| s.state == SyncStepState::Done));
    assert_eq!(last.steps[0].kind, SyncStepKind::Channels);
    assert!(last.steps[0].detail.contains('1'));
    // The last first-sync view arrives before on_ready.
    let order = rec.all();
    let ready_at = order.iter().position(is_ready).unwrap();
    assert!(matches!(order[ready_at - 1], Ev::FirstSync(_)));
    assert_eq!(s.first_sync(), *last);
}

#[test]
fn a_failed_start_offers_retry_and_retry_succeeds() {
    let f = fixture();
    f.acme
        .fail_next(Op::Bootstrap, ProviderError::Network("down".into()));
    let (s, rec) = open(&f, "fake/acme");
    let Ev::Failed(fail) = rec.wait(is_failed) else {
        unreachable!()
    };
    assert!(fail.can_retry);
    assert!(!fail.expired);
    assert!(fail.text.contains("down"), "{}", fail.text);
    let view = s.first_sync();
    assert!(view.failed_text.is_some());
    assert!(!rec.all().iter().any(is_ready));

    let at = rec.len();
    s.retry();
    rec.wait_after(at, is_ready);
    assert_eq!(rec.count(is_ready), 1);
    assert_eq!(s.first_sync().failed_text, None);
}

#[test]
fn a_bootstrap_that_never_answers_fails_after_the_timeout_and_can_retry() {
    let f = fixture_with(Some(Duration::from_millis(100)));
    f.acme.hang_bootstrap();
    let (s, rec) = open(&f, "fake/acme");
    let Ev::Failed(fail) = rec.wait(is_failed) else {
        unreachable!()
    };
    assert!(fail.can_retry && !fail.expired);
    assert_eq!(fail.text, "the server did not answer in time");
    f.acme.release_bootstrap();
    let at = rec.len();
    s.retry();
    rec.wait_after(at, is_ready);
}

#[test]
fn realtime_changes_arrive_coalesced_without_data() {
    let f = fixture();
    let (_s, rec) = ready(&f, "fake/acme");
    std::thread::sleep(QUIET);
    let at = rec.len();
    f.acme
        .push_event(ProviderEvent::MemberUpdated(member("U2", "Bo")));
    f.acme.push_event(ProviderEvent::Disconnected);
    let Ev::Changed(kinds) = rec.wait_after(at, is_changed) else {
        unreachable!()
    };
    assert!(kinds.contains(&ChangeKind::Members));
    let mut sorted = kinds.clone();
    sorted.dedup();
    assert_eq!(sorted, kinds, "each kind once per batch");
}

#[test]
fn the_reducer_decides_what_a_realtime_event_changes() {
    let f = fixture();
    let (_s, rec) = ready(&f, "fake/acme");
    std::thread::sleep(QUIET);
    let at = rec.len();
    f.acme
        .push_event(ProviderEvent::Connected { reconnect: false });
    let Ev::Changed(kinds) = rec.wait_after(at, is_changed) else {
        unreachable!()
    };
    assert_eq!(kinds, vec![ChangeKind::Connection]);
}

#[test]
fn a_session_expired_event_fails_the_session_and_marks_the_workspace_expired() {
    let f = fixture();
    let (_s, rec) = ready(&f, "fake/acme");
    std::thread::sleep(QUIET);
    let at = rec.len();
    f.acme.push_event(ProviderEvent::SessionExpired);
    let Ev::Failed(fail) = rec.wait_after(at, is_failed) else {
        unreachable!()
    };
    assert!(fail.expired && !fail.can_retry);
    let Ev::Changed(kinds) = rec.wait_after(at, is_changed) else {
        unreachable!()
    };
    assert!(kinds.contains(&ChangeKind::Session));
    assert_eq!(f.ws.list()[0].status, WorkspaceStatus::Expired);
}

#[test]
fn pause_silences_callbacks_and_resume_catches_up() {
    let f = fixture();
    let (s, rec) = ready(&f, "fake/acme");
    std::thread::sleep(QUIET);
    s.pause();
    std::thread::sleep(QUIET);
    let at = rec.len();
    f.acme
        .push_event(ProviderEvent::MemberUpdated(member("U2", "Bo")));
    std::thread::sleep(QUIET);
    assert_eq!(rec.len(), at, "nothing while paused");
    s.resume();
    // The reconnect catch-up, then what was held while paused.
    let Ev::Changed(first) = rec.wait_after(at, is_changed) else {
        unreachable!()
    };
    assert!(first.contains(&ChangeKind::Connection));
    rec.wait_after(
        at,
        |e| matches!(e, Ev::Changed(k) if k.contains(&ChangeKind::Members)),
    );
    assert_eq!(rec.count(is_ready), 1, "resume does not repeat on_ready");
    let calls = f.acme.calls();
    let count = |want: fn(&Call) -> bool| calls.iter().filter(|c| want(c)).count();
    assert_eq!(count(|c| matches!(c, Call::Suspend)), 1, "pause suspends");
    assert_eq!(
        count(|c| matches!(c, Call::ReconnectNow)),
        1,
        "resume reconnects"
    );
}

#[test]
fn resume_retries_a_failed_start() {
    let f = fixture();
    f.acme
        .fail_next(Op::Bootstrap, ProviderError::Network("down".into()));
    let (s, rec) = open(&f, "fake/acme");
    rec.wait(is_failed);
    s.pause();
    let at = rec.len();
    s.resume();
    rec.wait_after(at, is_ready);
}

#[test]
fn end_is_idempotent_and_nothing_arrives_after_it() {
    let f = fixture();
    let (s, rec) = ready(&f, "fake/acme");
    std::thread::sleep(QUIET);
    s.end();
    s.end();
    let at = rec.len();
    f.acme
        .push_event(ProviderEvent::MemberUpdated(member("U2", "Bo")));
    s.retry();
    s.resume();
    s.pause();
    std::thread::sleep(QUIET);
    assert_eq!(rec.len(), at);
}

#[test]
fn dropping_a_session_closes_it() {
    let f = fixture();
    let (s, rec) = ready(&f, "fake/acme");
    std::thread::sleep(QUIET);
    drop(s);
    let at = rec.len();
    f.acme
        .push_event(ProviderEvent::MemberUpdated(member("U2", "Bo")));
    std::thread::sleep(QUIET);
    assert_eq!(rec.len(), at);
}

#[test]
fn reopening_a_key_silences_the_old_session() {
    let f = fixture();
    let (_old, old_rec) = ready(&f, "fake/acme");
    std::thread::sleep(QUIET);
    let old_at = old_rec.len();
    let (_new, new_rec) = ready(&f, "fake/acme");
    std::thread::sleep(QUIET);
    let new_at = new_rec.len();
    f.acme
        .push_event(ProviderEvent::MemberUpdated(member("U2", "Bo")));
    new_rec.wait_after(new_at, is_changed);
    std::thread::sleep(QUIET);
    assert_eq!(old_rec.len(), old_at, "the old listener hears nothing");
}

#[test]
fn another_key_is_not_silenced_by_opening() {
    let f = fixture();
    let (_a, a_rec) = ready(&f, "fake/acme");
    let (_g, _g_rec) = ready(&f, "fake/globex");
    std::thread::sleep(QUIET);
    let at = a_rec.len();
    f.acme
        .push_event(ProviderEvent::MemberUpdated(member("U2", "Bo")));
    a_rec.wait_after(at, is_changed);
    let _ = &f.globex;
}

#[test]
fn callbacks_run_on_one_thread_never_inline_in_a_call() {
    let f = fixture();
    let caller = std::thread::current().id();
    let (s, rec) = ready(&f, "fake/acme");
    std::thread::sleep(QUIET);
    f.acme
        .push_event(ProviderEvent::MemberUpdated(member("U2", "Bo")));
    let at = rec.len();
    s.pause();
    s.resume();
    rec.wait_after(at, is_changed);
    let threads = rec.threads();
    assert!(threads.iter().all(|t| *t != caller));
    assert!(
        threads.windows(2).all(|w| w[0] == w[1]),
        "one bridge thread"
    );
}

#[test]
fn a_session_call_from_a_callback_does_not_deadlock() {
    let f = fixture();
    let rec = Recorder::new();
    let slot: Arc<Mutex<Option<Arc<Session>>>> = Arc::default();
    let s2 = slot.clone();
    *rec.hook.lock().unwrap() = Some(Box::new(move |ev| {
        if matches!(ev, Ev::Ready)
            && let Some(s) = &*s2.lock().unwrap()
        {
            s.pause();
            s.resume();
            s.end();
            s.end();
        }
    }));
    let s =
        f.ws.open("fake/acme".to_string(), Arc::new(Listener(rec.clone())))
            .unwrap();
    *slot.lock().unwrap() = Some(s.clone());
    rec.wait(is_ready);
    // end() ran inside on_ready; it is idempotent from here too.
    s.end();
    let at = rec.len();
    f.acme
        .push_event(ProviderEvent::MemberUpdated(member("U2", "Bo")));
    std::thread::sleep(QUIET);
    assert_eq!(rec.len(), at);
}

fn cand(key: &str, name: &str, ready: bool) -> CandidateView {
    CandidateView {
        key: key.into(),
        name: name.into(),
        ready,
    }
}

fn two_workspaces(f: &Fixture) -> Arc<FirstSyncList> {
    let list = f.ws.first_sync_list();
    assert!(list.add(
        vec![
            cand("fake/acme", "Acme Inc", true),
            cand("fake/globex", "Globex", true)
        ],
        vec![]
    ));
    list
}

#[test]
fn view_has_phase_and_state_text() {
    let f = fixture();
    let (s, rec) = open(&f, "fake/acme");
    rec.wait(is_ready);
    let first = rec
        .all()
        .into_iter()
        .find_map(|e| match e {
            Ev::FirstSync(v) => Some(v),
            _ => None,
        })
        .unwrap();
    assert_eq!(first.phase, FirstSyncPhase::Syncing);
    assert_eq!(first.steps[0].state_text, "In progress");
    assert_eq!(first.steps[2].state_text, "Waiting");
    let last = s.first_sync();
    assert_eq!(last.phase, FirstSyncPhase::Ready);
    assert!(last.steps.iter().all(|s| s.state_text == "Done"));

    f.globex
        .fail_next(Op::Bootstrap, ProviderError::Network("down".into()));
    let (g, rec) = open(&f, "fake/globex");
    rec.wait(is_failed);
    assert_eq!(g.first_sync().phase, FirstSyncPhase::Failed);
}

#[test]
fn list_tracks_session_and_moves_on() {
    let f = fixture();
    let list = two_workspaces(&f);
    let v = list.view();
    assert_eq!(v.current.as_deref(), Some("fake/acme"));
    assert_eq!(v.others.len(), 1);
    assert_eq!(v.others[0].key, "fake/globex");
    assert_eq!(v.others[0].status_text, "Waiting");
    assert!(!v.others[0].done);
    assert!(!v.next_text.is_empty());
    assert!(!v.finished);
    assert!(v.ready_names.is_empty());

    let (acme, rec) = open(&f, "fake/acme");
    list.track(acme.clone());
    rec.wait(is_ready);
    let v = list.view();
    assert_eq!(v.current.as_deref(), Some("fake/globex"));
    assert_eq!(v.others[0].key, "fake/acme");
    assert_eq!(v.others[0].status_text, "Done");
    assert!(v.others[0].done);
    assert_eq!(v.ready_names, vec!["Acme Inc".to_string()]);
    assert!(!v.finished);

    let (globex, rec) = open(&f, "fake/globex");
    list.track(globex.clone());
    rec.wait(is_ready);
    let v = list.view();
    assert!(v.finished);
    assert_eq!(
        v.ready_names,
        vec!["Acme Inc".to_string(), "Globex".to_string()]
    );
}

#[test]
fn a_failed_row_stays_marked_while_the_others_go_on() {
    let f = fixture();
    let list = two_workspaces(&f);
    f.acme
        .fail_next(Op::Bootstrap, ProviderError::Network("down".into()));
    let (acme, rec) = open(&f, "fake/acme");
    list.track(acme.clone());
    rec.wait(is_failed);
    let v = list.view();
    // The next workspace goes on.
    assert_eq!(v.current.as_deref(), Some("fake/globex"));
    // The failed row stays marked: not done, and its line says it did not
    // finish.
    assert_eq!(v.others.len(), 1);
    assert_eq!(v.others[0].key, "fake/acme");
    assert!(!v.others[0].done);
    assert!(v.others[0].failed);
    assert!(
        v.others[0].status_text.contains("Did not finish"),
        "{}",
        v.others[0].status_text
    );
    assert!(!v.current_failed);
    assert!(!v.finished);
    assert!(v.ready_names.is_empty());
}

#[test]
fn the_failed_row_comes_back_for_try_again_when_the_others_finish() {
    let f = fixture();
    let list = f.ws.first_sync_list();
    assert!(list.add(
        vec![
            cand("fake/globex", "Globex", true),
            cand("fake/acme", "Acme Inc", true)
        ],
        vec![]
    ));
    let (globex, rec) = open(&f, "fake/globex");
    list.track(globex.clone());
    rec.wait(is_ready);
    assert_eq!(list.view().current.as_deref(), Some("fake/acme"));
    f.acme
        .fail_next(Op::Bootstrap, ProviderError::Network("down".into()));
    let (acme, rec) = open(&f, "fake/acme");
    list.track(acme.clone());
    rec.wait(is_failed);
    let v = list.view();
    assert_eq!(v.current.as_deref(), Some("fake/acme"));
    assert!(v.current_failed);
    assert!(v.finished);
    assert_eq!(v.ready_names, vec!["Globex".to_string()]);
    // Skipping the failed row ends it: nothing left to set up.
    list.skip("fake/acme".to_string());
    let v = list.view();
    assert!(!v.current_failed);
    assert!(v.finished);
    assert!(v.ready_names == vec!["Globex".to_string()]);
}

#[test]
fn list_add_keeps_only_ready() {
    let f = fixture();
    let list = f.ws.first_sync_list();
    assert!(!list.add(vec![cand("fake/globex", "Globex", false)], vec![]));
    assert!(list.view().current.is_none());
    assert!(list.add(
        vec![
            cand("fake/acme", "Acme Inc", true),
            cand("fake/globex", "Globex", false)
        ],
        vec![]
    ));
    let v = list.view();
    assert_eq!(v.current.as_deref(), Some("fake/acme"));
    assert!(v.others.is_empty());
    // The same workspace again brings nothing.
    assert!(!list.add(vec![cand("fake/acme", "Acme Inc", true)], vec![]));
}

#[test]
fn list_skip_and_sign_in_again() {
    let f = fixture();
    let list = two_workspaces(&f);
    list.skip("fake/acme".to_string());
    let v = list.view();
    assert_eq!(v.current.as_deref(), Some("fake/globex"));
    assert!(v.ready_names.is_empty());
    assert!(v.others[0].done);

    f.globex
        .fail_next(Op::Bootstrap, ProviderError::SessionExpired);
    let (g, rec) = open(&f, "fake/globex");
    list.track(g.clone());
    rec.wait(is_failed);
    assert!(list.view().finished);

    list.await_sign_in("fake/globex".to_string());
    assert!(list.add(vec![], vec!["fake/globex".to_string()]));
    let v = list.view();
    assert!(!v.finished);
    assert_eq!(v.current.as_deref(), Some("fake/globex"));

    let (g, rec) = open(&f, "fake/globex");
    list.track(g.clone());
    rec.wait(is_ready);
    let v = list.view();
    assert!(v.finished);
    assert_eq!(v.ready_names, vec!["Globex".to_string()]);
}

#[test]
fn launch_key_is_the_first_saved_before_anything_opened() {
    let f = fixture();
    assert_eq!(f.ws.launch_key().as_deref(), Some("fake/acme"));
}

#[test]
fn launch_key_follows_the_last_ready_session() {
    let f = fixture();
    let (_s, _rec) = ready(&f, "fake/globex");
    assert_eq!(f.ws.launch_key().as_deref(), Some("fake/globex"));
}

#[test]
fn a_failed_open_is_not_recorded() {
    let f = fixture();
    let (_a, _) = ready(&f, "fake/acme");
    f.globex
        .fail_next(Op::Bootstrap, ProviderError::Network("down".into()));
    let (_g, rec) = open(&f, "fake/globex");
    rec.wait(is_failed);
    assert_eq!(f.ws.launch_key().as_deref(), Some("fake/acme"));
}

#[test]
fn a_session_records_only_its_first_ready() {
    let f = fixture();
    let (_g, _) = ready(&f, "fake/globex");
    let (_a, _) = ready(&f, "fake/acme");
    assert_eq!(f.ws.launch_key().as_deref(), Some("fake/acme"));
}

#[test]
fn launch_key_survives_a_new_workspaces() {
    let dir = tempfile::tempdir().unwrap();
    let f = fixture_in(None, Some(dir.path()));
    let (_g, _) = ready(&f, "fake/globex");
    drop(f);
    let again = fixture_in(None, Some(dir.path()));
    assert_eq!(again.ws.launch_key().as_deref(), Some("fake/globex"));
    // A record of a workspace no longer saved is ignored.
    std::fs::write(dir.path().join("last_workspace"), "fake/gone").unwrap();
    let again = fixture_in(None, Some(dir.path()));
    assert_eq!(again.ws.launch_key().as_deref(), Some("fake/acme"));
}

#[test]
fn an_ended_session_does_not_record_its_ready() {
    let f = fixture();
    let (_a, _) = ready(&f, "fake/acme");
    f.globex.hold(Op::Bootstrap);
    let (g, rec) = open(&f, "fake/globex");
    g.end();
    f.globex.release();
    std::thread::sleep(QUIET);
    assert_eq!(rec.count(is_ready), 0);
    assert_eq!(f.ws.launch_key().as_deref(), Some("fake/acme"));
}

#[test]
fn a_blank_last_workspace_file_falls_back_to_the_first_saved() {
    let dir = tempfile::tempdir().unwrap();
    for text in ["", "  \n\t "] {
        std::fs::write(dir.path().join("last_workspace"), text).unwrap();
        let f = fixture_in(None, Some(dir.path()));
        assert_eq!(f.ws.launch_key().as_deref(), Some("fake/acme"));
    }
}

#[test]
fn an_unwritable_state_dir_keeps_the_record_in_memory() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("not").join("there");
    let f = fixture_in(None, Some(&missing));
    let (_g, _) = ready(&f, "fake/globex");
    assert_eq!(f.ws.launch_key().as_deref(), Some("fake/globex"));
    assert!(!missing.join("last_workspace").exists());
}

#[test]
fn a_preferred_workspace_wins_over_the_last_ready_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let f = fixture_in(None, Some(dir.path()));
    let (_a, _) = ready(&f, "fake/globex");
    f.ws.prefer("fake/acme".into());
    drop(f);
    // The process died before the new workspace was current.
    let again = fixture_in(None, Some(dir.path()));
    assert_eq!(again.ws.launch_key().as_deref(), Some("fake/acme"));
    let kept = std::fs::read_to_string(dir.path().join("preferred_workspace")).unwrap();
    assert_eq!(kept, "fake/acme");
}

#[test]
fn a_preferred_workspace_is_kept_until_it_is_ready() {
    let dir = tempfile::tempdir().unwrap();
    let f = fixture_in(None, Some(dir.path()));
    let (_a, _) = ready(&f, "fake/globex");
    f.ws.prefer("fake/acme".into());
    f.acme
        .fail_next(Op::Bootstrap, ProviderError::Network("down".into()));
    let (_g, rec) = open(&f, "fake/acme");
    rec.wait(is_failed);
    assert_eq!(f.ws.launch_key().as_deref(), Some("fake/acme"));
    let (_g2, _) = ready(&f, "fake/acme");
    assert!(!dir.path().join("preferred_workspace").exists());
    let (_a2, _) = ready(&f, "fake/globex");
    assert_eq!(f.ws.launch_key().as_deref(), Some("fake/globex"));
}

#[test]
fn a_preferred_workspace_that_is_signed_out_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let f = fixture_in(None, Some(dir.path()));
    let (_a, _) = ready(&f, "fake/globex");
    f.ws.prefer("fake/acme".into());
    assert!(dir.path().join("preferred_workspace").exists());
    f.acme
        .fail_next(Op::Bootstrap, ProviderError::SessionExpired);
    let (_g, rec) = open(&f, "fake/acme");
    rec.wait(is_failed);
    assert!(!dir.path().join("preferred_workspace").exists());
    assert_eq!(f.ws.launch_key().as_deref(), Some("fake/globex"));
}

#[test]
fn a_preferred_workspace_without_a_credential_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let f = fixture_in(None, Some(dir.path()));
    // The fixture's globex has no credential: it is signed out.
    f.ws.prefer("fake/globex".into());
    assert!(dir.path().join("preferred_workspace").exists());
    assert_eq!(f.ws.launch_key().as_deref(), Some("fake/acme"));
    assert!(!dir.path().join("preferred_workspace").exists());
}

#[test]
fn a_preferred_workspace_no_longer_saved_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let f = fixture_in(None, Some(dir.path()));
    f.ws.prefer("fake/gone".into());
    assert!(dir.path().join("preferred_workspace").exists());
    assert_eq!(f.ws.launch_key().as_deref(), Some("fake/acme"));
    assert!(!dir.path().join("preferred_workspace").exists());
}

#[test]
fn only_a_workspace_key_is_kept_as_preferred() {
    let dir = tempfile::tempdir().unwrap();
    let f = fixture_in(None, Some(dir.path()));
    f.ws.prefer("not a key".into());
    assert!(!dir.path().join("preferred_workspace").exists());
}

#[test]
fn a_skipped_workspace_is_no_longer_preferred() {
    let dir = tempfile::tempdir().unwrap();
    let f = fixture_in(None, Some(dir.path()));
    f.ws.prefer("fake/acme".into());
    f.acme
        .fail_next(Op::Bootstrap, ProviderError::Network("down".into()));
    let (_a, rec) = open(&f, "fake/acme");
    rec.wait(is_failed);
    f.ws.first_sync_list().skip("fake/acme".into());
    let (_g, _) = ready(&f, "fake/globex");
    assert_eq!(f.ws.launch_key().as_deref(), Some("fake/globex"));
}

#[test]
fn choosing_another_workspace_drops_the_preferred_one() {
    let dir = tempfile::tempdir().unwrap();
    let f = fixture_in(None, Some(dir.path()));
    let (_g, _) = ready(&f, "fake/globex");
    f.ws.prefer("fake/acme".into());
    f.ws.chose("fake/acme".into());
    assert!(dir.path().join("preferred_workspace").exists());
    f.ws.chose("fake/globex".into());
    assert!(!dir.path().join("preferred_workspace").exists());
    assert_eq!(f.ws.launch_key().as_deref(), Some("fake/globex"));
}

/// A list of acme and globex, acme preferred, whose acme setup failed.
fn prefer_acme_that_failed(f: &Fixture) -> (Arc<FirstSyncList>, Arc<Session>) {
    let list = two_workspaces(f);
    f.ws.prefer("fake/acme".into());
    f.acme
        .fail_next(Op::Bootstrap, ProviderError::Network("down".into()));
    let (acme, rec) = open(f, "fake/acme");
    list.track(acme.clone());
    rec.wait(is_failed);
    (list, acme)
}

#[test]
fn a_finished_list_drops_the_preferred_workspace_that_failed_in_it() {
    let dir = tempfile::tempdir().unwrap();
    let f = fixture_in(None, Some(dir.path()));
    let (list, _acme) = prefer_acme_that_failed(&f);
    assert_eq!(list.view().current.as_deref(), Some("fake/globex"));
    let (globex, rec) = open(&f, "fake/globex");
    list.track(globex.clone());
    rec.wait(is_ready);
    assert!(list.view().finished);
    assert_eq!(f.ws.launch_key().as_deref(), Some("fake/globex"));
}

#[test]
fn a_list_with_nothing_ready_keeps_the_preferred_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let f = fixture_in(None, Some(dir.path()));
    let (list, _acme) = prefer_acme_that_failed(&f);
    f.globex
        .fail_next(Op::Bootstrap, ProviderError::Network("down".into()));
    let (globex, rec) = open(&f, "fake/globex");
    list.track(globex.clone());
    rec.wait(is_failed);
    assert!(list.view().finished);
    assert!(dir.path().join("preferred_workspace").exists());
    assert_eq!(f.ws.launch_key().as_deref(), Some("fake/acme"));
}

#[test]
fn a_list_without_the_preferred_workspace_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let f = fixture_in(None, Some(dir.path()));
    f.ws.prefer("fake/acme".into());
    let list = f.ws.first_sync_list();
    assert!(list.add(vec![cand("fake/globex", "Globex", true)], vec![]));
    let (globex, rec) = open(&f, "fake/globex");
    list.track(globex.clone());
    rec.wait(is_ready);
    assert!(list.view().finished);
    assert_eq!(f.ws.launch_key().as_deref(), Some("fake/acme"));
}

#[test]
fn list_sign_in_again_adds_the_saved_workspace_and_awaits() {
    let f = fixture();
    let list = f.ws.first_sync_list();
    assert!(list.sign_in_again("fake/globex".to_string()));
    let v = list.view();
    assert_eq!(v.current.as_deref(), Some("fake/globex"));
    assert!(!v.finished);
    assert!(list.add(vec![], vec!["fake/globex".to_string()]));
    let (g, rec) = open(&f, "fake/globex");
    list.track(g.clone());
    rec.wait(is_ready);
    let v = list.view();
    assert!(v.finished);
    assert_eq!(v.ready_names, vec!["Globex".to_string()]);
    assert!(!list.sign_in_again("fake/unknown".to_string()));
    assert!(!list.sign_in_again("bad".to_string()));
}

#[test]
fn list_sign_in_again_skips_when_another_account_signed_in() {
    let f = fixture();
    let list = f.ws.first_sync_list();
    assert!(list.sign_in_again("fake/globex".to_string()));
    assert!(list.add(vec![cand("fake/acme", "Acme Inc", true)], vec![]));
    let v = list.view();
    assert_eq!(v.current.as_deref(), Some("fake/acme"));
    assert_eq!(v.others[0].key, "fake/globex");
    assert!(v.others[0].done);
    assert!(v.ready_names.is_empty());
}

/// A core over `dir` (its settings files) whose saved workspaces are the
/// fakes'; acme has a second, unread channel so "Unreads" has something.
fn core_fixture(dir: &std::path::Path) -> (Arc<ParlaCore>, Fixture) {
    let core = ParlaCore::new(dir.display().to_string()).unwrap();
    let (providers, acme, globex) = fake_providers(None);
    acme.add_conversation(Conversation {
        unread: true,
        ..domain::test_support::conv("C2", "alpha")
    });
    let ws = core
        .workspaces_with(Box::new(move |_rt| providers), None)
        .expect("the session thread starts");
    (core, Fixture { ws, acme, globex })
}

fn write_acme_settings(dir: &std::path::Path, text: &str) {
    let ws = dir.join("workspaces").join("fake");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(ws.join("acme.json"), text).unwrap();
}

fn section_keys(s: &Session) -> Vec<SidebarSectionKey> {
    s.sidebar(SidebarRequest::default())
        .sections
        .iter()
        .map(|s| s.key)
        .collect()
}

fn is_settings_changed(e: &Ev) -> bool {
    matches!(e, Ev::Changed(k) if k.contains(&ChangeKind::SidebarSettings))
}

#[test]
fn the_sidebar_follows_the_stored_sidebar_settings() {
    let dir = tempfile::tempdir().unwrap();
    write_acme_settings(
        dir.path(),
        r#"{ "sidebar": { "show_unreads_section": false,
             "sections": [{ "id": 1, "name": "Team", "conversations": ["C1"] }] } }"#,
    );
    let (_core, f) = core_fixture(dir.path());
    let (s, _rec) = ready(&f, "fake/acme");
    let view = s.sidebar(SidebarRequest::default());
    let team = view
        .sections
        .iter()
        .find(|s| s.key == SidebarSectionKey::Custom { id: 1 })
        .expect("the stored section");
    assert_eq!(team.title, "Team");
    assert_eq!(
        team.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        ["C1"]
    );
    assert!(!section_keys(&s).contains(&SidebarSectionKey::Unreads));
}

#[test]
fn a_sidebar_settings_change_is_reported_once_and_applied() {
    let dir = tempfile::tempdir().unwrap();
    let (core, f) = core_fixture(dir.path());
    let (s, rec) = ready(&f, "fake/acme");
    assert!(section_keys(&s).contains(&SidebarSectionKey::Unreads));
    core.set_setting("/sidebar/show_unreads_section".into(), "false".into())
        .unwrap();
    rec.wait(is_settings_changed);
    assert!(!section_keys(&s).contains(&SidebarSectionKey::Unreads));
    assert!(sidebar_affected(vec![ChangeKind::SidebarSettings]));

    // A workspace file edited outside the app counts from the next reload.
    let from = rec.len();
    write_acme_settings(
        dir.path(),
        r#"{ "sidebar": { "sections": [{ "id": 2, "name": "Ops", "conversations": [] }] } }"#,
    );
    core.reload().unwrap();
    rec.wait_after(from, is_settings_changed);
    assert!(section_keys(&s).contains(&SidebarSectionKey::Custom { id: 2 }));

    // Nothing the sidebar reads changed: no report.
    let from = rec.len();
    core.set_setting("/theme/mode".into(), r#""dark""#.into())
        .unwrap();
    core.reload().unwrap();
    std::thread::sleep(QUIET);
    assert!(!rec.all().iter().skip(from).any(is_settings_changed));
}

#[test]
fn a_sidebar_settings_change_while_paused_is_reported_on_resume() {
    let dir = tempfile::tempdir().unwrap();
    let (core, f) = core_fixture(dir.path());
    let (s, rec) = ready(&f, "fake/acme");
    s.pause();
    std::thread::sleep(QUIET);
    let from = rec.len();
    core.set_setting("/sidebar/sort".into(), r#""recent""#.into())
        .unwrap();
    std::thread::sleep(QUIET);
    assert!(!rec.all().iter().skip(from).any(is_changed));
    s.resume();
    rec.wait_after(from, is_settings_changed);
}

#[test]
fn navigation_follows_the_stored_sidebar_settings() {
    let dir = tempfile::tempdir().unwrap();
    let (core, f) = core_fixture(dir.path());
    let (s, _rec) = ready(&f, "fake/acme");
    let rows = |s: &Session| {
        s.sidebar(SidebarRequest::default())
            .sections
            .into_iter()
            .flat_map(|x| x.rows)
            .map(|r| r.id)
            .collect::<Vec<_>>()
    };
    let first = rows(&s)[0].clone();
    core.set_setting(
        "/sidebar/sections".into(),
        r#"[{ "id": 1, "name": "Team", "conversations": ["C1"] }]"#.into(),
    )
    .unwrap();
    core.set_setting("/sidebar/show_unreads_section".into(), "false".into())
        .unwrap();
    assert_ne!(
        rows(&s)[0],
        first,
        "the fixture must move another row first"
    );
    assert_eq!(
        s.adjacent_conversation(SidebarRequest::default(), true),
        Some(rows(&s)[0].clone())
    );
}

/// I-16: the phone words its own sign-in and failure, not the desktop's.
///
/// PAR-395: phones keep messages in `MemoryStore`, so no step may claim to
/// encrypt or save them. Restore the store step and the claim when the
/// persistent store lands.
#[test]
fn first_sync_claims_no_encrypted_or_saved_messages() {
    let f = fixture();
    let (s, rec) = open(&f, "fake/acme");
    rec.wait(is_ready);
    let view = s.first_sync();
    assert!(
        view.steps.iter().all(|s| s.kind != SyncStepKind::Store),
        "{:?}",
        view.steps
    );
    assert!(view.body.contains("Android Keystore"), "{}", view.body);
    assert!(view.body.contains("in memory"), "{}", view.body);

    let f = fixture();
    f.acme
        .fail_next(Op::Bootstrap, ProviderError::Network("down".into()));
    let (s, rec) = open(&f, "fake/acme");
    rec.wait(is_failed);
    assert_eq!(
        s.first_sync().failed_text.as_deref(),
        Some("Acme Inc did not finish setting up. Try again.")
    );
}
