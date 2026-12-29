//! The sign-in bridge: keychain adapter, forms, runs and cancellation. Real
//! providers are used for forms (no network); runs use a fake `SignIn`.

use parla_ffi::MANUAL_FORM;
use std::collections::HashMap;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use parla_ffi::{
    CandidateView, HostConfirmView, KeychainEntry, KeychainFailure, ParlaCore, ParlaError,
    PlatformHost, PlatformKeychain, SignInChoice, SignInFieldKind, SignInListener, SignInService,
};
use sign_in::{
    Candidate, HostTask, RefreshOutcome, RefreshStep, SignIn, SignInError, SignInHost,
    SignInOption, SignInResult, SignInText, WorkspacePickerSession,
};

// ---- platform fakes ----

#[derive(Default)]
struct MemoryKeychain {
    items: Mutex<HashMap<String, (String, Vec<u8>)>>,
    fail: Mutex<Option<KeychainFailure>>,
}

impl MemoryKeychain {
    fn failing(failure: KeychainFailure) -> Arc<Self> {
        let k = Self::default();
        *k.fail.lock().unwrap() = Some(failure);
        Arc::new(k)
    }
    fn check(&self) -> Result<(), KeychainFailure> {
        match self.fail.lock().unwrap().as_ref() {
            Some(KeychainFailure::Locked) => Err(KeychainFailure::Locked),
            Some(KeychainFailure::Denied) => Err(KeychainFailure::Denied),
            Some(KeychainFailure::Damaged) => Err(KeychainFailure::Damaged),
            Some(KeychainFailure::Failed { detail }) => Err(KeychainFailure::Failed {
                detail: detail.clone(),
            }),
            None => Ok(()),
        }
    }
}

impl PlatformKeychain for MemoryKeychain {
    fn read(&self, url: String) -> Result<Option<KeychainEntry>, KeychainFailure> {
        self.check()?;
        Ok(self
            .items
            .lock()
            .unwrap()
            .get(&url)
            .map(|(account, secret)| KeychainEntry {
                account: account.clone(),
                secret: secret.clone(),
            }))
    }
    fn write(&self, url: String, account: String, secret: Vec<u8>) -> Result<(), KeychainFailure> {
        self.check()?;
        self.items.lock().unwrap().insert(url, (account, secret));
        Ok(())
    }
    fn delete(&self, url: String) -> Result<(), KeychainFailure> {
        self.check()?;
        self.items.lock().unwrap().remove(&url);
        Ok(())
    }
}

#[derive(Default)]
struct RecordingHost {
    opened: Mutex<Vec<String>>,
}

impl PlatformHost for RecordingHost {
    fn open_url(&self, url: String) {
        self.opened.lock().unwrap().push(url);
    }
}

/// A picker the app was handed (compared by identity).
#[derive(Clone)]
struct PickerHandle(Arc<parla_ffi::WorkspacePicker>);

impl std::fmt::Debug for PickerHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PickerHandle")
    }
}

impl PartialEq for PickerHandle {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Event {
    Pick(PickerHandle),
    ConfirmHost(HostConfirmView),
    Progress(String),
    Done(Vec<CandidateView>),
    Switch(String, String),
    Failed(String),
}

struct Collector(Sender<Event>);

impl SignInListener for Collector {
    fn on_progress(&self, text: String) {
        let _ = self.0.send(Event::Progress(text));
    }
    fn on_confirm_host(&self, confirm: HostConfirmView) {
        let _ = self.0.send(Event::ConfirmHost(confirm));
    }
    fn on_done(&self, candidates: Vec<CandidateView>) {
        let _ = self.0.send(Event::Done(candidates));
    }
    fn on_switch(&self, option_id: String, reason: String) {
        let _ = self.0.send(Event::Switch(option_id, reason));
    }
    fn on_failed(&self, text: String) {
        let _ = self.0.send(Event::Failed(text));
    }
    fn on_pick(&self, picker: Arc<parla_ffi::WorkspacePicker>) {
        let _ = self.0.send(Event::Pick(PickerHandle(picker)));
    }
}

fn listener() -> (Arc<Collector>, Receiver<Event>) {
    let (tx, rx) = channel();
    (Arc::new(Collector(tx)), rx)
}

fn next(rx: &Receiver<Event>) -> Event {
    rx.recv_timeout(Duration::from_secs(5)).expect("an event")
}

// ---- fake provider ----

#[derive(Clone)]
enum Behavior {
    Done,
    Switch,
    Failed,
    Restart,
    /// Verification failed for every workspace.
    Unready,
    /// One ready and one unverified workspace.
    Mixed,
    Pick,
    /// Signs in on another host than the typed one.
    OtherHost,
    ProgressThenDone,
    /// Reports a saved workspace and opens a page, then never ends.
    SavedThenHang,
    /// Reports a saved workspace and ends with it.
    SavedThenDone,
    /// Finishes with `Done` after a short delay (to be cancelled before).
    SlowDone,
    /// Panics before the run future is returned.
    PanicSync,
    /// Panics while the run future is polled.
    PanicAsync,
}

/// One behavior per run, in order; the last one repeats.
struct Fake(Arc<Mutex<VecDeque<Behavior>>>);

impl Fake {
    fn next(&self) -> Behavior {
        let mut q = self.0.lock().unwrap();
        if q.len() > 1 {
            q.pop_front().unwrap()
        } else {
            q.front().cloned().unwrap()
        }
    }
}

fn plain(s: &str) -> SignInText {
    SignInText::Plain(s.to_string())
}

fn candidate() -> Candidate {
    Candidate {
        key: settings::WorkspaceKey::new("fake", "w1"),
        name: "Acme".into(),
        ready: true,
    }
}

fn unready(id: &str) -> Candidate {
    Candidate {
        key: settings::WorkspaceKey::new("fake", id),
        name: "Made up".into(),
        ready: false,
    }
}

struct NoAdder;
impl sign_in::WorkspaceAdder for NoAdder {
    fn add(
        &self,
        _ids: Vec<String>,
        _progress: futures::channel::mpsc::UnboundedSender<sign_in::AddStep>,
        _host: &dyn SignInHost,
    ) -> HostTask<Result<Vec<Candidate>, SignInError>> {
        sign_in::host_ready(Ok(Vec::new()))
    }
}

impl SignIn for Fake {
    fn provider_name(&self) -> String {
        "Fake".into()
    }
    fn notice(&self) -> Vec<SignInText> {
        Vec::new()
    }
    fn options(&self) -> Vec<SignInOption> {
        vec![SignInOption {
            id: "only".into(),
            label: plain("Only"),
            fields: Vec::new(),
            help: None,
            copy: None,
        }]
    }
    fn run(
        &self,
        _option: &str,
        _values: Vec<(String, String)>,
        progress: futures::channel::mpsc::UnboundedSender<RefreshStep>,
        host: &dyn SignInHost,
    ) -> HostTask<Result<SignInResult, SignInError>> {
        // The host may only be used before the task is returned.
        let open = host.url_opener();
        let behavior = self.next();
        // Another host opens its page only once the person agreed.
        if !matches!(behavior, Behavior::OtherHost) {
            open("https://example.test/auth");
        }
        if matches!(behavior, Behavior::PanicSync) {
            panic!("provider panic (test)");
        }
        Box::pin(async move {
            match behavior {
                Behavior::PanicSync => unreachable!(),
                Behavior::PanicAsync => panic!("provider task panic (test)"),
                Behavior::Done => Ok(SignInResult::Workspaces(vec![candidate()])),
                Behavior::Switch => Err(SignInError::SwitchTo {
                    option: "other".into(),
                    reason: plain("use the other one"),
                }),
                Behavior::Failed => Err(SignInError::Failed(plain("it broke"))),
                Behavior::Restart => Ok(SignInResult::Restart(vec![candidate()])),
                Behavior::Unready => Ok(SignInResult::Workspaces(vec![unready("w2")])),
                Behavior::Mixed => Ok(SignInResult::Workspaces(vec![unready("w2"), candidate()])),
                Behavior::OtherHost => Ok(SignInResult::ConfirmHost(sign_in::HostConfirm {
                    typed: "chat.example.org".into(),
                    host: "id.example.net".into(),
                    proceed: Box::new(move || {
                        open("https://id.example.net/authorize");
                        sign_in::host_ready(Ok(SignInResult::Workspaces(vec![candidate()])))
                    }),
                })),
                Behavior::Pick => Ok(SignInResult::Pick(WorkspacePickerSession {
                    choices: Vec::new(),
                    adder: Rc::new(NoAdder),
                    refreshed: Vec::new(),
                    refresh: Vec::new(),
                })),
                Behavior::ProgressThenDone => {
                    let _ = progress.unbounded_send(RefreshStep {
                        id: "w1".into(),
                        outcome: RefreshOutcome::NeedsUser,
                    });
                    Ok(SignInResult::Workspaces(vec![candidate()]))
                }
                Behavior::SavedThenHang | Behavior::SavedThenDone => {
                    let _ = progress.unbounded_send(RefreshStep {
                        id: "w1".into(),
                        outcome: RefreshOutcome::Updated(candidate().key),
                    });
                    if matches!(behavior, Behavior::SavedThenDone) {
                        return Ok(SignInResult::Workspaces(vec![candidate()]));
                    }
                    open("https://example.test/saved");
                    std::future::pending().await
                }
                Behavior::SlowDone => {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    Ok(SignInResult::Workspaces(vec![candidate()]))
                }
            }
        })
    }
    fn sign_out(&self, _ws: &settings::WorkspaceKey) -> HostTask<Result<(), String>> {
        sign_in::host_ready(Ok(()))
    }
}

fn fake_service_seq(b: Vec<Behavior>, host: Arc<dyn PlatformHost>) -> Arc<SignInService> {
    let locale = Arc::new(Mutex::new("en".to_string()));
    let queue = Arc::new(Mutex::new(VecDeque::from(b)));
    SignInService::with_providers(
        locale,
        host,
        Box::new(move |_rt| {
            vec![("fake".to_string(), Rc::new(Fake(queue)) as Rc<dyn SignIn>).into()]
        }),
    )
    .expect("service")
}

fn fake_service(b: Behavior) -> (Arc<SignInService>, Arc<RecordingHost>) {
    let host = Arc::new(RecordingHost::default());
    (fake_service_seq(vec![b], host.clone()), host)
}

/// The session is returned so the service (and its thread) outlives the run.
fn run_fake(b: Behavior) -> (Receiver<Event>, Arc<parla_ffi::SignInSession>) {
    let (svc, _host) = fake_service(b);
    let session = svc.start("fake".into(), "only".into()).expect("session");
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    (rx, session)
}

fn no_more(rx: &Receiver<Event>) {
    assert!(
        rx.recv_timeout(Duration::from_millis(500)).is_err(),
        "no further callback expected"
    );
}

// ---- keychain adapter ----

fn block_on<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(f)
}

#[test]
fn keychain_adapter_round_trips_and_deletes() {
    use sign_in::Keychain;
    let adapter = parla_ffi::KeychainAdapter::new(Arc::new(MemoryKeychain::default()));
    block_on(async {
        assert_eq!(adapter.read("parla://x").await.unwrap(), None);
        adapter.write("parla://x", "me", b"secret").await.unwrap();
        assert_eq!(
            adapter.read("parla://x").await.unwrap(),
            Some(("me".to_string(), b"secret".to_vec()))
        );
        adapter.delete("parla://x").await.unwrap();
        assert_eq!(adapter.read("parla://x").await.unwrap(), None);
    });
}

#[test]
fn keychain_adapter_maps_failures_to_keychain_errors() {
    use sign_in::Keychain;
    let cases = [
        (KeychainFailure::Locked, "keychain is locked"),
        (KeychainFailure::Denied, "keychain access was denied"),
        (
            KeychainFailure::Failed {
                detail: "boom".into(),
            },
            "boom",
        ),
    ];
    for (failure, text) in cases {
        let adapter = parla_ffi::KeychainAdapter::new(MemoryKeychain::failing(failure));
        block_on(async {
            assert_eq!(adapter.read("u").await.unwrap_err().to_string(), text);
            assert_eq!(
                adapter.write("u", "a", b"s").await.unwrap_err().to_string(),
                text
            );
            assert_eq!(adapter.delete("u").await.unwrap_err().to_string(), text);
        });
    }
}

/// Only a damaged entry may be replaced, so nothing else may look like one.
#[test]
fn keychain_adapter_tells_a_damaged_entry_from_a_locked_one() {
    use sign_in::{Keychain, KeychainError};
    let read = |failure| {
        let adapter = parla_ffi::KeychainAdapter::new(MemoryKeychain::failing(failure));
        block_on(async { adapter.read("u").await.unwrap_err() })
    };
    assert_eq!(read(KeychainFailure::Damaged), KeychainError::Damaged);
    for failure in [
        KeychainFailure::Locked,
        KeychainFailure::Denied,
        KeychainFailure::Failed {
            detail: "boom".into(),
        },
    ] {
        let text = failure.to_string();
        assert_eq!(read(failure), KeychainError::Failed(text));
    }
}

// ---- forms (real providers, no network) ----

fn real_core() -> (tempfile::TempDir, Arc<ParlaCore>, Arc<RecordingHost>) {
    let dir = tempfile::tempdir().unwrap();
    let core = ParlaCore::new(dir.path().display().to_string()).unwrap();
    let host = Arc::new(RecordingHost::default());
    (dir, core, host)
}

#[test]
fn the_manual_form_has_fields_steps_warning_and_copy() {
    let (_dir, core, host) = real_core();
    let service = core
        .sign_in(host, Arc::new(MemoryKeychain::default()), false)
        .unwrap();
    let session = service
        .start(MANUAL_FORM.0.into(), MANUAL_FORM.1.into())
        .unwrap();
    let form = session.form();
    assert_eq!(form.option_id, MANUAL_FORM.1);
    let ids: Vec<&str> = form.fields.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, ["cookie", "config"]);
    assert!(
        form.fields
            .iter()
            .all(|f| f.kind == SignInFieldKind::Secret)
    );
    assert!(!form.steps.is_empty());
    assert!(form.warning.is_some());
    assert!(form.guide_url.is_some());
    assert!(form.copy.is_some());
}

#[test]
fn form_strings_follow_set_locale_when_asked_again() {
    let (_dir, core, host) = real_core();
    let service = core
        .sign_in(host, Arc::new(MemoryKeychain::default()), false)
        .unwrap();
    let session = service
        .start(MANUAL_FORM.0.into(), MANUAL_FORM.1.into())
        .unwrap();
    let en = session.form();
    core.set_locale("es".into());
    let es = session.form();
    assert_ne!(en.steps, es.steps);
    assert_ne!(en.warning, es.warning);
    assert_eq!(en.fields[0].id, es.fields[0].id);
}

#[test]
fn field_status_confirms_shape_and_ignores_garbage() {
    let (_dir, core, host) = real_core();
    let service = core
        .sign_in(host, Arc::new(MemoryKeychain::default()), false)
        .unwrap();
    let session = service
        .start(MANUAL_FORM.0.into(), MANUAL_FORM.1.into())
        .unwrap();
    let ok = session.field_status("cookie".into(), "xoxd-abc".into());
    assert!(ok.is_some_and(|t| !t.is_empty()));
    assert_eq!(
        session.field_status("cookie".into(), "garbage".into()),
        None
    );
}

#[test]
fn unknown_provider_or_option_is_invalid_input() {
    let (_dir, core, host) = real_core();
    let service = core
        .sign_in(host, Arc::new(MemoryKeychain::default()), false)
        .unwrap();
    for (p, o) in [("nope", MANUAL_FORM.1), (MANUAL_FORM.0, "nope")] {
        match service.clone().start(p.into(), o.into()) {
            Err(ParlaError::InvalidInput { .. }) => {}
            Err(other) => panic!("wrong error {other:?}"),
            Ok(_) => panic!("{p}/{o} must not start"),
        }
    }
    // Native is wired too.
    assert!(service.start("native".into(), "browser".into()).is_ok());
}

#[test]
fn options_list_a_providers_choices_in_its_order() {
    let (svc, _host) = fake_service(Behavior::Done);
    assert_eq!(
        svc.options("fake".into()),
        vec![SignInChoice {
            id: "only".into(),
            label: "Only".into(),
            web: false
        }]
    );
}

#[test]
fn options_of_an_unknown_provider_are_empty() {
    let (svc, _host) = fake_service(Behavior::Done);
    assert!(svc.options("nope".into()).is_empty());
}

#[test]
fn options_match_each_forms_label_and_follow_set_locale() {
    let (_dir, core, host) = real_core();
    let service = core
        .sign_in(host, Arc::new(MemoryKeychain::default()), false)
        .unwrap();
    let en = service.options(MANUAL_FORM.0.into());
    assert!(en.iter().any(|c| c.id == MANUAL_FORM.1));
    for c in &en {
        let form = service
            .clone()
            .start(MANUAL_FORM.0.into(), c.id.clone())
            .unwrap()
            .form();
        assert_eq!(form.label, c.label);
        assert!(!c.label.is_empty());
    }
    core.set_locale("es".into());
    let es = service.options(MANUAL_FORM.0.into());
    let ids = |v: &[SignInChoice]| v.iter().map(|c| c.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&en), ids(&es));
    assert_ne!(en, es);
}

// ---- runs (fake provider) ----

#[test]
fn done_reports_candidates_once() {
    let (rx, _session) = run_fake(Behavior::Done);
    assert_eq!(
        next(&rx),
        Event::Done(vec![CandidateView {
            key: "fake/w1".into(),
            name: "Acme".into(),
            ready: true
        }])
    );
    no_more(&rx);
}

#[test]
fn unverified_candidates_never_end_in_done() {
    let (rx, _session) = run_fake(Behavior::Unready);
    assert_eq!(
        next(&rx),
        Event::Failed("No workspace could be verified.".into())
    );
    no_more(&rx);
}

#[test]
fn done_keeps_only_the_ready_candidates() {
    let (rx, _session) = run_fake(Behavior::Mixed);
    assert_eq!(
        next(&rx),
        Event::Done(vec![CandidateView {
            key: "fake/w1".into(),
            name: "Acme".into(),
            ready: true
        }])
    );
    no_more(&rx);
}

#[test]
fn switch_reports_option_and_resolved_reason_once() {
    let (rx, _session) = run_fake(Behavior::Switch);
    assert_eq!(
        next(&rx),
        Event::Switch("other".into(), "use the other one".into())
    );
    no_more(&rx);
}

#[test]
fn failure_reports_resolved_text_once() {
    let (rx, _session) = run_fake(Behavior::Failed);
    assert_eq!(next(&rx), Event::Failed("it broke".into()));
    no_more(&rx);
}

#[test]
fn restart_reports_its_saved_workspaces_as_done() {
    let (rx, _session) = run_fake(Behavior::Restart);
    assert_eq!(
        next(&rx),
        Event::Done(vec![CandidateView {
            key: "fake/w1".into(),
            name: "Acme".into(),
            ready: true
        }])
    );
    no_more(&rx);
}

const OTHER_HOST: &str = "id.example.net";
const OTHER_PAGE: &str = "https://id.example.net/authorize";

/// Starts a run that signs in on another host and reads its question.
fn asked() -> (
    Arc<SignInService>,
    Arc<RecordingHost>,
    Arc<parla_ffi::SignInSession>,
    Receiver<Event>,
) {
    let (svc, host) = fake_service(Behavior::OtherHost);
    let session = svc
        .clone()
        .start("fake".into(), "only".into())
        .expect("session");
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    assert_eq!(
        next(&rx),
        Event::ConfirmHost(HostConfirmView {
            typed: "chat.example.org".into(),
            host: OTHER_HOST.into(),
        })
    );
    (svc, host, session, rx)
}

fn opened(host: &RecordingHost) -> Vec<String> {
    host.opened.lock().unwrap().clone()
}

#[test]
fn another_sign_in_host_opens_nothing_by_itself() {
    let (_svc, host, _session, rx) = asked();
    no_more(&rx);
    assert!(opened(&host).is_empty(), "opened by itself");
}

#[test]
fn accepting_the_named_host_opens_its_page_once() {
    let (_svc, host, session, rx) = asked();
    session.accept_host(OTHER_HOST.into());
    session.accept_host(OTHER_HOST.into());
    assert!(matches!(next(&rx), Event::Done(_)));
    no_more(&rx);
    assert_eq!(opened(&host), [OTHER_PAGE]);
}

#[test]
fn accepting_any_other_host_opens_nothing() {
    let (_svc, host, session, rx) = asked();
    for wrong in ["chat.example.org", "ID.example.net", ""] {
        session.accept_host(wrong.into());
    }
    no_more(&rx);
    assert!(opened(&host).is_empty());
    // The question still stands.
    session.accept_host(OTHER_HOST.into());
    assert!(matches!(next(&rx), Event::Done(_)));
}

#[test]
fn cancelling_the_question_opens_nothing_and_stays_silent() {
    let (_svc, host, session, rx) = asked();
    session.cancel();
    session.accept_host(OTHER_HOST.into());
    no_more(&rx);
    assert!(opened(&host).is_empty());
}

#[test]
fn a_new_run_asks_again() {
    let (_svc, host, session, rx) = asked();
    let (l, again) = listener();
    session.run(HashMap::new(), l);
    assert!(matches!(next(&again), Event::ConfirmHost(_)));
    no_more(&rx);
    assert!(opened(&host).is_empty());
    session.accept_host(OTHER_HOST.into());
    assert!(matches!(next(&again), Event::Done(_)));
    assert_eq!(opened(&host), [OTHER_PAGE]);
}

#[test]
fn a_host_accepted_before_the_question_does_not_answer_it() {
    let (svc, host) = fake_service(Behavior::OtherHost);
    let session = svc.start("fake".into(), "only".into()).unwrap();
    session.accept_host(OTHER_HOST.into());
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    assert!(matches!(next(&rx), Event::ConfirmHost(_)));
    no_more(&rx);
    assert!(opened(&host).is_empty());
}

/// Answers the question from inside the callback, on the bridge thread.
struct AnsweringListener {
    session: Arc<parla_ffi::SignInSession>,
    accept: bool,
    events: Collector,
}

impl SignInListener for AnsweringListener {
    fn on_progress(&self, text: String) {
        self.events.on_progress(text)
    }
    fn on_confirm_host(&self, confirm: HostConfirmView) {
        self.session.accept_host(confirm.host);
        if !self.accept {
            self.session.cancel();
        }
    }
    fn on_done(&self, candidates: Vec<CandidateView>) {
        self.events.on_done(candidates)
    }
    fn on_switch(&self, option_id: String, reason: String) {
        self.events.on_switch(option_id, reason)
    }
    fn on_failed(&self, text: String) {
        self.events.on_failed(text)
    }
    fn on_pick(&self, picker: Arc<parla_ffi::WorkspacePicker>) {
        self.events.on_pick(picker)
    }
}

#[test]
fn the_question_may_be_answered_inside_the_callback() {
    for accept in [true, false] {
        let (svc, host) = fake_service(Behavior::OtherHost);
        let session = svc.start("fake".into(), "only".into()).unwrap();
        let (tx, rx) = channel();
        session.run(
            HashMap::new(),
            Arc::new(AnsweringListener {
                session: session.clone(),
                accept,
                events: Collector(tx),
            }),
        );
        if accept {
            assert!(matches!(next(&rx), Event::Done(_)));
            assert_eq!(opened(&host), [OTHER_PAGE]);
        } else {
            // A cancel right after wins over the accept.
            no_more(&rx);
            assert!(opened(&host).is_empty());
        }
    }
}

#[test]
fn the_question_names_both_hosts_in_every_language() {
    let (_dir, core, _host) = real_core();
    let args = HashMap::from([
        ("typed".to_string(), "chat.example.org".to_string()),
        ("host".to_string(), OTHER_HOST.to_string()),
    ]);
    let mut seen = std::collections::HashSet::new();
    for code in ["en", "es", "ca"] {
        core.set_locale(code.into());
        let label = core.localize("mobile-signin-other-host-label".into(), args.clone());
        assert!(label.contains("chat.example.org"), "{label}");
        assert!(label.contains(OTHER_HOST), "{label}");
        assert!(seen.insert(label));
        for id in ["mobile-signin-other-host", "mobile-signin-other-host-hint"] {
            assert!(seen.insert(core.localize(id.into(), args.clone())));
        }
    }
}

#[test]
fn pick_hands_the_app_a_picker() {
    let (rx, _session) = run_fake(Behavior::Pick);
    assert!(matches!(next(&rx), Event::Pick(_)));
    no_more(&rx);
}

#[test]
fn progress_is_forwarded_before_the_terminal_callback() {
    let (rx, _session) = run_fake(Behavior::ProgressThenDone);
    assert!(matches!(next(&rx), Event::Progress(t) if !t.is_empty()));
    assert!(matches!(next(&rx), Event::Done(_)));
    no_more(&rx);
}

#[test]
fn cancel_silences_every_callback() {
    let (svc, _host) = fake_service(Behavior::SlowDone);
    let session = svc.clone().start("fake".into(), "only".into()).unwrap();
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    session.cancel();
    no_more(&rx);
}

/// PAR-450: what a run saved and reported counts, whenever it is cancelled.
#[test]
fn a_cancelled_run_lists_the_workspaces_it_reported() {
    let (svc, host) = fake_service(Behavior::SavedThenHang);
    let session = svc.clone().start("fake".into(), "only".into()).unwrap();
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    let started = std::time::Instant::now();
    while host.opened.lock().unwrap().len() < 2 {
        assert!(started.elapsed() < Duration::from_secs(5), "never saved");
        std::thread::yield_now();
    }
    session.cancel();
    assert_eq!(session.take_refreshed(), ["fake/w1"]);
    assert!(session.take_refreshed().is_empty(), "each one once");
    no_more(&rx);
}

#[test]
fn a_run_that_told_the_app_itself_lists_nothing() {
    let (svc, _host) = fake_service(Behavior::SavedThenDone);
    let session = svc.clone().start("fake".into(), "only".into()).unwrap();
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    assert!(matches!(next(&rx), Event::Done(_)));
    session.cancel();
    assert!(session.take_refreshed().is_empty());
}

#[test]
fn run_opens_urls_through_the_host() {
    let (svc, host) = fake_service(Behavior::Done);
    let session = svc.clone().start("fake".into(), "only".into()).unwrap();
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    next(&rx);
    assert_eq!(*host.opened.lock().unwrap(), ["https://example.test/auth"]);
}

// ---- re-entry from the bridge thread ----

/// Calls back into the service from `open_url`, which runs on the bridge thread.
struct ReentrantHost {
    service: Mutex<Weak<SignInService>>,
    labels: Sender<String>,
}

impl PlatformHost for ReentrantHost {
    fn open_url(&self, _url: String) {
        let service = self.service.lock().unwrap().upgrade().expect("service");
        let form = service.start("fake".into(), "only".into()).unwrap().form();
        let _ = self.labels.send(form.label);
    }
}

#[test]
fn open_url_may_call_back_into_the_service() {
    let (labels_tx, labels) = channel();
    let host = Arc::new(ReentrantHost {
        service: Mutex::new(Weak::new()),
        labels: labels_tx,
    });
    let svc = fake_service_seq(vec![Behavior::Done], host.clone());
    *host.service.lock().unwrap() = Arc::downgrade(&svc);
    let session = svc.clone().start("fake".into(), "only".into()).unwrap();
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    assert_eq!(labels.recv_timeout(Duration::from_secs(5)).unwrap(), "Only");
    assert!(matches!(next(&rx), Event::Done(_)));
}

/// Calls every service entry point from `on_switch`.
struct ReentrantListener {
    service: Weak<SignInService>,
    events: Sender<Event>,
    other: Mutex<Option<Arc<parla_ffi::SignInSession>>>,
}

impl SignInListener for ReentrantListener {
    fn on_progress(&self, _text: String) {}
    fn on_confirm_host(&self, _confirm: HostConfirmView) {}
    fn on_done(&self, _candidates: Vec<CandidateView>) {}
    fn on_failed(&self, _text: String) {}
    fn on_pick(&self, _picker: Arc<parla_ffi::WorkspacePicker>) {}
    fn on_switch(&self, option_id: String, reason: String) {
        let service = self.service.upgrade().expect("service");
        let session = service.start("fake".into(), "only".into()).unwrap();
        let form = session.form();
        assert_eq!(form.option_id, "only");
        assert_eq!(session.field_status("x".into(), "y".into()), None);
        // run and cancel from inside the callback.
        let (inner, _inner_rx) = listener();
        session.run(HashMap::new(), inner);
        session.cancel();
        if let Some(other) = self.other.lock().unwrap().as_ref() {
            other.cancel();
        }
        let _ = self.events.send(Event::Switch(option_id, reason));
    }
}

#[test]
fn a_callback_may_start_form_field_status_run_and_cancel() {
    let (svc, _host) = fake_service(Behavior::Switch);
    let session = svc.clone().start("fake".into(), "only".into()).unwrap();
    let (tx, rx) = channel();
    session.run(
        HashMap::new(),
        Arc::new(ReentrantListener {
            service: Arc::downgrade(&svc),
            events: tx,
            other: Mutex::new(Some(session.clone())),
        }),
    );
    // The run completes: the callback did not wait for its own thread.
    assert!(matches!(next(&rx), Event::Switch(..)));
}

// ---- cancel guarantee ----

struct StressListener {
    returned: Arc<AtomicBool>,
    violations: Arc<AtomicUsize>,
}

impl StressListener {
    fn seen(&self) {
        if self.returned.load(Ordering::SeqCst) {
            self.violations.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl SignInListener for StressListener {
    fn on_progress(&self, _text: String) {
        self.seen()
    }
    fn on_confirm_host(&self, _confirm: HostConfirmView) {
        self.seen()
    }
    fn on_done(&self, _candidates: Vec<CandidateView>) {
        self.seen()
    }
    fn on_switch(&self, _option_id: String, _reason: String) {
        self.seen()
    }
    fn on_failed(&self, _text: String) {
        self.seen()
    }
    fn on_pick(&self, _picker: Arc<parla_ffi::WorkspacePicker>) {
        self.seen()
    }
}

#[test]
fn no_callback_is_seen_after_cancel_returns() {
    let (svc, _host) = fake_service(Behavior::ProgressThenDone);
    let violations = Arc::new(AtomicUsize::new(0));
    for i in 0..400 {
        let session = svc.clone().start("fake".into(), "only".into()).unwrap();
        let returned = Arc::new(AtomicBool::new(false));
        session.run(
            HashMap::new(),
            Arc::new(StressListener {
                returned: returned.clone(),
                violations: violations.clone(),
            }),
        );
        for _ in 0..(i % 64) * 200 {
            std::hint::spin_loop();
        }
        session.cancel();
        returned.store(true, Ordering::SeqCst);
    }
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(violations.load(Ordering::SeqCst), 0);
}

#[test]
fn cancel_after_completion_is_a_no_op() {
    let (rx, session) = run_fake(Behavior::Done);
    assert!(matches!(next(&rx), Event::Done(_)));
    session.cancel();
    session.cancel();
    no_more(&rx);
}

#[test]
fn a_new_run_silences_the_live_one() {
    let host = Arc::new(RecordingHost::default());
    let svc = fake_service_seq(vec![Behavior::SlowDone, Behavior::Done], host);
    let session = svc.start("fake".into(), "only".into()).unwrap();
    let (old, old_rx) = listener();
    let (new, new_rx) = listener();
    session.run(HashMap::new(), old);
    session.run(HashMap::new(), new);
    assert!(matches!(next(&new_rx), Event::Done(_)));
    no_more(&new_rx);
    no_more(&old_rx);
}

#[test]
fn dropping_the_service_mid_run_ends_the_run_with_no_callback() {
    let (svc, _host) = fake_service(Behavior::SlowDone);
    let session = svc.clone().start("fake".into(), "only".into()).unwrap();
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    drop(session);
    drop(svc);
    assert!(rx.recv_timeout(Duration::from_millis(800)).is_err());
}

// ---- panics ----

#[test]
fn a_provider_panic_ends_the_run_with_one_interrupted_failure_and_the_bridge_lives() {
    for first in [Behavior::PanicSync, Behavior::PanicAsync] {
        let host = Arc::new(RecordingHost::default());
        let svc = fake_service_seq(vec![first, Behavior::Done], host);
        let session = svc.start("fake".into(), "only".into()).unwrap();
        let (l, rx) = listener();
        session.run(HashMap::new(), l);
        assert_eq!(next(&rx), Event::Failed("Sign-in was interrupted.".into()));
        no_more(&rx);
        // The bridge thread survived: the next run completes.
        let (l, rx) = listener();
        session.run(HashMap::new(), l);
        assert!(matches!(next(&rx), Event::Done(_)));
    }
}

struct PanickingListener(Arc<AtomicUsize>);

impl SignInListener for PanickingListener {
    fn on_progress(&self, _text: String) {}
    fn on_confirm_host(&self, _confirm: HostConfirmView) {}
    fn on_done(&self, _candidates: Vec<CandidateView>) {
        self.0.fetch_add(1, Ordering::SeqCst);
        panic!("listener panic (test)");
    }
    fn on_switch(&self, _option_id: String, _reason: String) {}
    fn on_failed(&self, _text: String) {
        self.0.fetch_add(100, Ordering::SeqCst);
    }
    fn on_pick(&self, _picker: Arc<parla_ffi::WorkspacePicker>) {}
}

#[test]
fn a_listener_panic_is_contained_and_not_retried() {
    let host = Arc::new(RecordingHost::default());
    let svc = fake_service_seq(vec![Behavior::Done, Behavior::Done], host);
    let session = svc.start("fake".into(), "only".into()).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    session.run(HashMap::new(), Arc::new(PanickingListener(calls.clone())));
    std::thread::sleep(Duration::from_millis(300));
    // One terminal attempt, no on_failed afterwards.
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    assert!(matches!(next(&rx), Event::Done(_)));
}

#[test]
fn a_dead_bridge_is_an_io_error_not_an_unknown_option() {
    let svc = SignInService::with_providers(
        Arc::new(Mutex::new("en".to_string())),
        Arc::new(RecordingHost::default()),
        Box::new(|_rt| panic!("provider construction panics (test)")),
    )
    .unwrap();
    match svc.start("fake".into(), "only".into()) {
        Err(ParlaError::Io { .. }) => {}
        Err(other) => panic!("wrong error {other:?}"),
        Ok(_) => panic!("a dead bridge must not start"),
    }
}

// ---- secrets and the keychain contract ----

#[test]
fn keychain_entry_debug_redacts_the_secret() {
    let entry = KeychainEntry {
        account: "me".into(),
        secret: b"hunter2".to_vec(),
    };
    let shown = format!("{entry:?}");
    assert!(shown.contains("me") && shown.contains("redacted"));
    assert!(!shown.contains("hunter2") && !shown.contains("104"));
}

#[test]
fn keychain_write_replaces_and_delete_of_a_missing_entry_is_ok() {
    let kc = MemoryKeychain::default();
    kc.write("u".into(), "a".into(), b"one".to_vec()).unwrap();
    kc.write("u".into(), "b".into(), b"two".to_vec()).unwrap();
    assert_eq!(
        kc.read("u".into()).unwrap().unwrap(),
        KeychainEntry {
            account: "b".into(),
            secret: b"two".to_vec()
        }
    );
    kc.delete("missing".into()).unwrap();
}

#[test]
fn the_native_secret_store_uses_the_shared_entry_layout() {
    let kc = Arc::new(MemoryKeychain::default());
    let store = parla_ffi::wired_secret_store(kc.clone());
    let ws = settings::WorkspaceKey::new("native", "acct1");
    block_on(async {
        assert!(store.load(&ws).await.unwrap().is_none());
        store.save(&ws, b"s3").await.unwrap();
        // Replaced, not duplicated.
        store.save(&ws, b"s4").await.unwrap();
        {
            let items = kc.items.lock().unwrap();
            assert_eq!(items.len(), 1);
            assert_eq!(
                items.get(&native::keychain_url(&ws)),
                Some(&(native::KEYCHAIN_ACCOUNT.to_string(), b"s4".to_vec()))
            );
        }
        assert_eq!(&**store.load(&ws).await.unwrap().unwrap(), b"s4");
        store.delete(&ws).await.unwrap();
        store.delete(&ws).await.unwrap();
        assert!(store.load(&ws).await.unwrap().is_none());
    });
}

#[test]
fn the_native_secret_store_maps_keychain_failures_to_text() {
    let ws = settings::WorkspaceKey::new("native", "acct1");
    let cases = [
        (KeychainFailure::Locked, "keychain is locked"),
        (KeychainFailure::Denied, "keychain access was denied"),
        (
            KeychainFailure::Failed {
                detail: "boom".into(),
            },
            "boom",
        ),
    ];
    for (failure, text) in cases {
        let store = parla_ffi::wired_secret_store(MemoryKeychain::failing(failure));
        block_on(async {
            assert_eq!(store.load(&ws).await.err().unwrap(), text);
            assert_eq!(store.save(&ws, b"s").await.unwrap_err(), text);
            assert_eq!(store.delete(&ws).await.unwrap_err(), text);
        });
    }
}

#[test]
fn the_native_address_field_is_a_url() {
    let (_dir, core, host) = real_core();
    let service = core
        .sign_in(host, Arc::new(MemoryKeychain::default()), false)
        .unwrap();
    let choices = service.options("native".into());
    assert!(!choices.is_empty());
    let session = service
        .start("native".into(), choices[0].id.clone())
        .unwrap();
    let form = session.form();
    assert_eq!(form.fields.len(), 1);
    assert_eq!(form.fields[0].kind, SignInFieldKind::Url);
}

#[test]
fn error_text_is_localized_for_each_error() {
    let (svc, _host) = fake_service(Behavior::Done);
    let io = || ParlaError::Io { detail: "x".into() };
    let bad = || ParlaError::InvalidInput { detail: "x".into() };
    let other = || ParlaError::Settings { detail: "x".into() };
    assert_eq!(svc.error_text(io()), "Sign-in was interrupted.");
    assert_eq!(
        svc.error_text(bad()),
        "This way of signing in is not available."
    );
    assert_eq!(svc.error_text(other()), "Sign-in was interrupted.");
}

#[test]
fn error_text_follows_the_locale_and_works_with_a_dead_bridge() {
    let locale = Arc::new(Mutex::new("es".to_string()));
    let svc = SignInService::with_providers(
        locale.clone(),
        Arc::new(RecordingHost::default()),
        Box::new(|_rt| panic!("provider construction panics (test)")),
    )
    .unwrap();
    // The bridge thread is dead after the panic; the text still resolves.
    assert!(svc.clone().start("fake".into(), "only".into()).is_err());
    assert_eq!(
        svc.error_text(ParlaError::Io { detail: "x".into() }),
        "El inicio de sesión se ha interrumpido."
    );
    assert_eq!(
        svc.error_text(ParlaError::InvalidInput { detail: "x".into() }),
        "Esta forma de iniciar sesión no está disponible."
    );
    *locale.lock().unwrap() = "ca".into();
    assert_eq!(
        svc.error_text(ParlaError::InvalidInput { detail: "x".into() }),
        "Aquesta manera d'iniciar la sessió no està disponible."
    );
}
