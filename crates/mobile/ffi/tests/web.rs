//! The web sign-in bridge: a fake web view that resolves its completions from
//! another thread, and a neutral fake `WebSignIn` injected through the
//! provider factory. No network, no provider.

use std::any::Any;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender};
use parla_ffi::{
    CandidateView, CookieHeader, CookiesResult, EvalResult, ParlaError, PlatformHost,
    ProviderEntry, SignInListener, SignInService, SignInSession, SignInWebView, WebCookie,
    WebFailure, WebHandle, WebPolicy, WebSignIn, WebViewSetup,
};
use sign_in::{
    Candidate, HostTask, RefreshStep, SignIn, SignInError, SignInHost, SignInOption, SignInResult,
    SignInText,
};

const ALLOWED: &str = "https://login.example.test";
const PAGE: &str = "https://login.example.test/page";

fn plain(s: &str) -> SignInText {
    SignInText::Plain(s.to_string())
}

// ---- the fake web view ----

#[derive(Clone, Copy, PartialEq)]
enum Completion {
    /// Resolve from another thread.
    Resolve,
    /// Drop the completion unresolved.
    Drop,
    /// Keep the completion; the test resolves it later.
    Hold,
}

struct FakeView {
    eval: Completion,
    cookies: Completion,
    done_calls: AtomicUsize,
    done_tx: Mutex<Sender<()>>,
    held_cookies: Mutex<Vec<Arc<CookiesResult>>>,
    held_evals: Mutex<Vec<Arc<EvalResult>>>,
    cookies_asked: Mutex<Sender<()>>,
    eval_asked: Mutex<Sender<()>>,
    loads: Mutex<Vec<String>>,
    /// Every `set_visible` call, in order.
    visible: Mutex<Vec<bool>>,
    /// Runs inside `done`, to check re-entrancy.
    on_done: Mutex<Option<Box<dyn Fn() + Send>>>,
}

struct ViewProbe {
    done: Receiver<()>,
    cookies_asked: Receiver<()>,
    eval_asked: Receiver<()>,
}

impl FakeView {
    fn new(eval: Completion, cookies: Completion) -> (Arc<Self>, ViewProbe) {
        let (done_tx, done) = channel();
        let (asked_tx, cookies_asked) = channel();
        let (eval_tx, eval_asked) = channel();
        let view = Arc::new(Self {
            eval,
            cookies,
            done_calls: AtomicUsize::new(0),
            done_tx: Mutex::new(done_tx),
            held_cookies: Mutex::new(Vec::new()),
            held_evals: Mutex::new(Vec::new()),
            cookies_asked: Mutex::new(asked_tx),
            eval_asked: Mutex::new(eval_tx),
            loads: Mutex::new(Vec::new()),
            visible: Mutex::new(Vec::new()),
            on_done: Mutex::new(None),
        });
        (
            view,
            ViewProbe {
                done,
                cookies_asked,
                eval_asked,
            },
        )
    }

    fn done_calls(&self) -> usize {
        self.done_calls.load(Ordering::SeqCst)
    }
}

fn jar() -> Vec<WebCookie> {
    vec![WebCookie {
        name: "d".into(),
        domain: ".example.test".into(),
        value: "secret-value".into(),
    }]
}

impl SignInWebView for FakeView {
    fn load(&self, url: String) {
        self.loads.lock().unwrap().push(url);
    }
    fn eval(&self, _script: String, done: Arc<EvalResult>) {
        match self.eval {
            Completion::Resolve => {
                std::thread::spawn(move || done.resolve_json(Some("{\"n\":7}".into())));
            }
            Completion::Drop => drop(done),
            Completion::Hold => self.held_evals.lock().unwrap().push(done),
        }
        // Signal after storing a held completion, so the test finds it.
        let _ = self.eval_asked.lock().unwrap().send(());
    }
    fn cookies(&self, done: Arc<CookiesResult>) {
        match self.cookies {
            Completion::Resolve => {
                std::thread::spawn(move || done.resolve(jar()));
            }
            Completion::Drop => drop(done),
            Completion::Hold => self.held_cookies.lock().unwrap().push(done),
        }
        // Signal after storing a held completion, so the test finds it.
        let _ = self.cookies_asked.lock().unwrap().send(());
    }
    fn set_visible(&self, visible: bool) {
        self.visible.lock().unwrap().push(visible);
    }
    fn done(&self) {
        self.done_calls.fetch_add(1, Ordering::SeqCst);
        let _ = self.done_tx.lock().unwrap().send(());
        let hook = self.on_done.lock().unwrap().take();
        if let Some(hook) = hook {
            hook();
        }
    }
}

// ---- the neutral fake provider ----

#[derive(Clone, Copy)]
enum Behavior {
    /// After the first page URL: eval, read the cookies, finish.
    Complete,
    /// Never finishes by itself.
    Wait,
    /// Returns a picker.
    Pick,
}

#[derive(Default)]
struct PolicyLog {
    messages: Mutex<Vec<String>>,
    windows: Mutex<Vec<String>>,
}

struct FakePolicy {
    urls: UnboundedSender<String>,
    log: Arc<PolicyLog>,
    /// Which session made it.
    tag: usize,
}

impl WebPolicy for FakePolicy {
    fn as_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }
    fn should_load(&self, url: &str) -> bool {
        if url.starts_with("https://blocked.") {
            return false;
        }
        let _ = self.urls.unbounded_send(url.to_string());
        true
    }
    fn new_window(&self, url: &str) -> bool {
        self.log.windows.lock().unwrap().push(url.to_string());
        url.starts_with("https://load.")
    }
    fn page_loaded(&self, url: &str) {
        let _ = self.urls.unbounded_send(url.to_string());
    }
    fn script_message(&self, frame_url: &str, body: &str) {
        self.log
            .messages
            .lock()
            .unwrap()
            .push(format!("{frame_url}|{body}"));
    }
}

struct FakeWeb {
    behavior: Behavior,
    log: Arc<PolicyLog>,
    made: AtomicUsize,
}

struct NoAdder;
impl sign_in::WorkspaceAdder for NoAdder {
    fn add(
        &self,
        _ids: Vec<String>,
        _progress: UnboundedSender<sign_in::AddStep>,
        _host: &dyn SignInHost,
    ) -> HostTask<Result<Vec<Candidate>, SignInError>> {
        sign_in::host_ready(Ok(Vec::new()))
    }
}

impl WebSignIn for FakeWeb {
    fn options(&self) -> Vec<SignInOption> {
        vec![SignInOption {
            id: "window".into(),
            label: plain("In-app window"),
            fields: Vec::new(),
            help: None,
            copy: None,
        }]
    }
    fn setup(&self) -> WebViewSetup {
        WebViewSetup::new(
            Some("UA".into()),
            vec!["init();".into()],
            "ipc".into(),
            true,
            vec![ALLOWED.into()],
        )
    }
    fn closed_text(&self) -> SignInText {
        plain("closed")
    }
    fn policy(
        &self,
        urls: UnboundedSender<String>,
        _opener: parla_ffi::UrlOpener,
    ) -> Arc<dyn WebPolicy> {
        Arc::new(FakePolicy {
            urls,
            log: self.log.clone(),
            tag: self.made.fetch_add(1, Ordering::SeqCst),
        })
    }
    fn run(
        &self,
        _option: &str,
        policy: Arc<dyn WebPolicy>,
        web: Rc<dyn WebHandle>,
        mut urls: UnboundedReceiver<String>,
        _progress: UnboundedSender<RefreshStep>,
        _host: &dyn SignInHost,
    ) -> HostTask<Result<SignInResult, SignInError>> {
        let behavior = self.behavior;
        let tag = policy
            .as_any()
            .downcast::<FakePolicy>()
            .map(|p| p.tag)
            .unwrap_or(usize::MAX);
        Box::pin(async move {
            match behavior {
                Behavior::Wait => std::future::pending().await,
                Behavior::Pick => {
                    let _ = urls.next().await;
                    Ok(SignInResult::Pick(sign_in::WorkspacePickerSession {
                        choices: Vec::new(),
                        adder: Rc::new(NoAdder),
                        refreshed: Vec::new(),
                        refresh: Vec::new(),
                    }))
                }
                Behavior::Complete => {
                    let _ = urls.next().await;
                    let value = match web.eval("1").await {
                        Ok(v) => v.map(|v| v.to_string()).unwrap_or_default(),
                        Err(detail) => return Err(SignInError::Failed(plain(&detail))),
                    };
                    let names: Vec<String> = web
                        .cookies()
                        .cookies()
                        .iter()
                        .map(|c| c.name.clone())
                        .collect();
                    web.done();
                    Ok(SignInResult::Workspaces(vec![Candidate {
                        key: settings::WorkspaceKey::new("fake", "w1"),
                        name: format!("{value}|{}|{tag}", names.join(",")),
                        ready: true,
                    }]))
                }
            }
        })
    }
}

struct PlainFake;
impl SignIn for PlainFake {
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
        _progress: UnboundedSender<RefreshStep>,
        _host: &dyn SignInHost,
    ) -> HostTask<Result<SignInResult, SignInError>> {
        sign_in::host_ready(Err(SignInError::Failed(plain("unused"))))
    }
    fn sign_out(&self, _ws: &settings::WorkspaceKey) -> HostTask<Result<(), String>> {
        sign_in::host_ready(Ok(()))
    }
}

struct NoHost;
impl PlatformHost for NoHost {
    fn open_url(&self, _url: String) {}
}

fn service(b: Behavior, web_view: bool) -> (Arc<SignInService>, Arc<PolicyLog>) {
    service_in(b, web_view, Arc::new(Mutex::new("en".to_string())))
}

fn service_in(
    b: Behavior,
    web_view: bool,
    locale: Arc<Mutex<String>>,
) -> (Arc<SignInService>, Arc<PolicyLog>) {
    let log = Arc::new(PolicyLog::default());
    let shared_log = log.clone();
    let svc = SignInService::with_providers_web(
        locale,
        Arc::new(NoHost),
        Box::new(move |_rt| {
            let web = Rc::new(FakeWeb {
                behavior: b,
                log: shared_log,
                made: AtomicUsize::new(0),
            });
            vec![ProviderEntry::new("fake", Rc::new(PlainFake) as Rc<dyn SignIn>).with_web(web)]
        }),
        web_view,
    )
    .expect("service");
    (svc, log)
}

fn start(
    b: Behavior,
    eval: Completion,
    cookies: Completion,
) -> (Arc<SignInSession>, Arc<FakeView>, ViewProbe, Arc<PolicyLog>) {
    let (svc, log) = service(b, true);
    let (view, probe) = FakeView::new(eval, cookies);
    let session = svc
        .start_web("fake".into(), "window".into(), view.clone())
        .expect("web session");
    (session, view, probe, log)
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
    fn on_confirm_host(&self, confirm: parla_ffi::HostConfirmView) {
        let _ = self.0.send(Event::Failed(confirm.host));
    }
    fn on_done(&self, c: Vec<CandidateView>) {
        let _ = self.0.send(Event::Done(c));
    }
    fn on_switch(&self, o: String, r: String) {
        let _ = self.0.send(Event::Switch(o, r));
    }
    fn on_failed(&self, t: String) {
        let _ = self.0.send(Event::Failed(t));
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

fn quiet<T>(rx: &Receiver<T>) {
    assert!(rx.recv_timeout(Duration::from_millis(400)).is_err());
}

// ---- options, ids and the form ----

#[test]
fn web_options_are_listed_only_when_the_app_supports_a_web_view() {
    let (off, _) = service(Behavior::Wait, false);
    let plain_only = off.options("fake".into());
    assert_eq!(plain_only.len(), 1);
    assert!(!plain_only[0].web);

    let (on, _) = service(Behavior::Wait, true);
    let all = on.options("fake".into());
    assert_eq!(
        all.iter()
            .map(|o| (o.id.as_str(), o.web))
            .collect::<Vec<_>>(),
        [("only", false), ("window", true)]
    );
    assert_eq!(all[1].label, "In-app window");
}

#[test]
fn start_and_start_web_check_the_kind_of_option() {
    let (svc, _) = service(Behavior::Wait, true);
    let (view, _probe) = FakeView::new(Completion::Resolve, Completion::Resolve);
    assert!(matches!(
        svc.clone().start("fake".into(), "window".into()),
        Err(ParlaError::InvalidInput { .. })
    ));
    assert!(matches!(
        svc.clone()
            .start_web("fake".into(), "only".into(), view.clone()),
        Err(ParlaError::InvalidInput { .. })
    ));
    assert!(matches!(
        svc.start_web("fake".into(), "nope".into(), view),
        Err(ParlaError::InvalidInput { .. })
    ));
    // Without web_view the web option does not exist.
    let (off, _) = service(Behavior::Wait, false);
    let (view, _probe) = FakeView::new(Completion::Resolve, Completion::Resolve);
    assert!(matches!(
        off.start_web("fake".into(), "window".into(), view),
        Err(ParlaError::InvalidInput { .. })
    ));
}

#[test]
fn a_web_options_form_has_no_fields_or_steps() {
    let (session, _view, _probe, _log) =
        start(Behavior::Wait, Completion::Resolve, Completion::Resolve);
    let form = session.form();
    assert_eq!(form.option_id, "window");
    assert_eq!(form.label, "In-app window");
    assert!(form.fields.is_empty() && form.steps.is_empty());
    assert!(form.help.is_none() && form.warning.is_none() && form.copy.is_none());
    let setup = session.web_setup().expect("a web setup");
    assert_eq!(setup.message_handler, "ipc");
    assert_eq!(setup.allowed_message_origins, [ALLOWED]);
    assert!(setup.webkit_bridge_script.contains("var n=\"ipc\";"));
}

#[test]
fn a_plain_session_has_no_web_setup() {
    let (svc, _) = service(Behavior::Wait, true);
    let session = svc.start("fake".into(), "only".into()).unwrap();
    assert!(session.web_setup().is_none());
    assert!(!session.should_load(PAGE.into(), true));
}

// ---- a run ----

#[test]
fn completions_resolved_from_another_thread_finish_the_run() {
    let (session, view, probe, _log) =
        start(Behavior::Complete, Completion::Resolve, Completion::Resolve);
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    assert!(session.should_load(PAGE.into(), true));
    match next(&rx) {
        // The eval result and the cookie snapshot taken at the page URL.
        Event::Done(c) => assert_eq!(c[0].name, "{\"n\":7}|d|0"),
        other => panic!("unexpected {other:?}"),
    }
    probe
        .done
        .recv_timeout(Duration::from_secs(5))
        .expect("done");
    assert_eq!(view.done_calls(), 1);
    assert!(
        !session.should_load(PAGE.into(), true),
        "false after teardown"
    );
    quiet(&probe.done);
    assert_eq!(view.done_calls(), 1);
}

#[test]
fn a_dropped_eval_completion_fails_the_run() {
    let (session, view, probe, _log) =
        start(Behavior::Complete, Completion::Drop, Completion::Resolve);
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    assert!(session.should_load(PAGE.into(), true));
    assert_eq!(next(&rx), Event::Failed("script cancelled".into()));
    probe
        .done
        .recv_timeout(Duration::from_secs(5))
        .expect("done");
    assert_eq!(view.done_calls(), 1);
}

#[test]
fn a_failed_cookie_read_keeps_the_old_snapshot_and_still_forwards_the_url() {
    let (session, _view, _probe, _log) =
        start(Behavior::Complete, Completion::Resolve, Completion::Drop);
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    assert!(session.should_load(PAGE.into(), true));
    match next(&rx) {
        Event::Done(c) => assert_eq!(c[0].name, "{\"n\":7}||0"),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn cancel_fires_no_callback_and_one_done() {
    let (session, view, probe, _log) =
        start(Behavior::Wait, Completion::Resolve, Completion::Resolve);
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    session.cancel();
    assert_eq!(view.done_calls(), 1);
    quiet(&rx);
    probe
        .done
        .recv_timeout(Duration::from_secs(1))
        .expect("done");
    quiet(&probe.done);
    assert_eq!(view.done_calls(), 1);
    assert!(!session.should_load(PAGE.into(), true));
}

#[test]
fn a_late_completion_after_cancel_is_ignored() {
    let (session, view, probe, _log) =
        start(Behavior::Complete, Completion::Resolve, Completion::Hold);
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    assert!(session.should_load(PAGE.into(), true));
    probe
        .cookies_asked
        .recv_timeout(Duration::from_secs(5))
        .expect("the cookies were asked for");
    session.cancel();
    let held: Vec<_> = view.held_cookies.lock().unwrap().drain(..).collect();
    std::thread::spawn(move || {
        for h in held {
            h.resolve(jar());
        }
    })
    .join()
    .unwrap();
    quiet(&rx);
    assert_eq!(view.done_calls(), 1);
}

#[test]
fn dropping_the_service_mid_run_tears_the_view_down() {
    let (session, view, probe, _log) =
        start(Behavior::Wait, Completion::Resolve, Completion::Resolve);
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    drop(session);
    probe
        .done
        .recv_timeout(Duration::from_secs(5))
        .expect("done");
    assert_eq!(view.done_calls(), 1);
    quiet(&rx);
}

#[test]
fn a_session_dropped_before_running_tears_the_view_down() {
    let (session, view, probe, _log) =
        start(Behavior::Wait, Completion::Resolve, Completion::Resolve);
    drop(session);
    probe
        .done
        .recv_timeout(Duration::from_secs(5))
        .expect("done");
    assert_eq!(view.done_calls(), 1);
}

#[test]
fn closing_the_view_ends_the_run_as_a_failure_with_the_providers_text() {
    let (session, view, probe, _log) =
        start(Behavior::Wait, Completion::Resolve, Completion::Resolve);
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    session.web_closed();
    assert_eq!(next(&rx), Event::Failed("closed".into()));
    probe
        .done
        .recv_timeout(Duration::from_secs(5))
        .expect("done");
    assert_eq!(view.done_calls(), 1);
    // After teardown this is a no-op.
    session.web_closed();
    quiet(&rx);
    assert_eq!(view.done_calls(), 1);
}

#[test]
fn web_closed_after_the_run_finished_is_a_no_op() {
    let (session, view, probe, _log) =
        start(Behavior::Complete, Completion::Resolve, Completion::Resolve);
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    assert!(session.should_load(PAGE.into(), true));
    assert!(matches!(next(&rx), Event::Done(_)));
    probe
        .done
        .recv_timeout(Duration::from_secs(5))
        .expect("done");
    session.web_closed();
    quiet(&rx);
    assert_eq!(view.done_calls(), 1);
}

#[test]
fn a_picker_outcome_hands_the_view_to_the_picker_until_it_ends() {
    // The service outlives the session: the picker needs the bridge.
    let (svc, _log) = service(Behavior::Pick, true);
    let (view, probe) = FakeView::new(Completion::Resolve, Completion::Resolve);
    let session = svc
        .clone()
        .start_web("fake".into(), "window".into(), view.clone())
        .expect("web session");
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    assert!(session.should_load(PAGE.into(), true));
    let Event::Pick(picker) = next(&rx) else {
        panic!("a picker")
    };
    // The view is hidden before the app hears of the picker, and the run
    // ending does not tear it down: the picker owns it.
    assert_eq!(view.visible.lock().unwrap().last(), Some(&false));
    quiet(&probe.done);
    assert_eq!(view.done_calls(), 0);
    // Cancelling or dropping the session leaves the picker's view alone.
    session.cancel();
    drop(session);
    quiet(&probe.done);
    assert_eq!(view.done_calls(), 0);
    // Cancelling the picker releases the view, once.
    picker.0.cancel();
    probe
        .done
        .recv_timeout(Duration::from_secs(5))
        .expect("done");
    picker.0.cancel();
    assert_eq!(view.done_calls(), 1);
}

#[test]
fn closing_the_view_while_picking_fails_the_picker() {
    // The service outlives the session: the picker needs the bridge.
    let (svc, _log) = service(Behavior::Pick, true);
    let (view, probe) = FakeView::new(Completion::Resolve, Completion::Resolve);
    let session = svc
        .clone()
        .start_web("fake".into(), "window".into(), view.clone())
        .expect("web session");
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    assert!(session.should_load(PAGE.into(), true));
    let Event::Pick(picker) = next(&rx) else {
        panic!("a picker")
    };
    let (ptx, prx) = channel();
    picker.0.start(Arc::new(PickerCollector(ptx)));
    assert!(matches!(
        prx.recv_timeout(Duration::from_secs(5)),
        Ok(PickerEvent::Rows(..))
    ));
    session.web_closed();
    assert_eq!(
        prx.recv_timeout(Duration::from_secs(5)),
        Ok(PickerEvent::Failed("closed".into()))
    );
    probe
        .done
        .recv_timeout(Duration::from_secs(5))
        .expect("done");
    assert_eq!(view.done_calls(), 1);
}

#[test]
fn the_picker_keeps_reading_cookies_and_watching_the_view_after_pages_load() {
    let (svc, _log) = service(Behavior::Pick, true);
    let (view, probe) = FakeView::new(Completion::Resolve, Completion::Resolve);
    let session = svc
        .clone()
        .start_web("fake".into(), "window".into(), view.clone())
        .expect("web session");
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    assert!(session.should_load(PAGE.into(), true));
    let Event::Pick(picker) = next(&rx) else {
        panic!("a picker")
    };
    let (ptx, prx) = channel();
    picker.0.start(Arc::new(PickerCollector(ptx)));
    assert!(matches!(
        prx.recv_timeout(Duration::from_secs(5)),
        Ok(PickerEvent::Rows(..))
    ));
    while probe.cookies_asked.try_recv().is_ok() {}
    // The run's provider is gone, so nobody reads the forwarded URLs; pages
    // loading now must still refresh the snapshot, every time.
    for _ in 0..3 {
        assert!(session.should_load(PAGE.into(), true));
        probe
            .cookies_asked
            .recv_timeout(Duration::from_secs(5))
            .expect("a cookie read after on_pick");
    }
    session.web_closed();
    assert_eq!(
        prx.recv_timeout(Duration::from_secs(5)),
        Ok(PickerEvent::Failed("closed".into()))
    );
}

#[derive(Debug, Clone, PartialEq)]
enum PickerEvent {
    Rows(Vec<parla_ffi::WorkspaceRowView>, bool),
    Done(Vec<CandidateView>, Vec<String>),
    Failed(String),
}

struct PickerCollector(Sender<PickerEvent>);

impl parla_ffi::PickerListener for PickerCollector {
    fn on_rows(&self, rows: Vec<parla_ffi::WorkspaceRowView>, can_confirm: bool) {
        let _ = self.0.send(PickerEvent::Rows(rows, can_confirm));
    }
    fn on_done(&self, added: Vec<CandidateView>, refreshed: Vec<String>) {
        let _ = self.0.send(PickerEvent::Done(added, refreshed));
    }
    fn on_failed(&self, text: String) {
        let _ = self.0.send(PickerEvent::Failed(text));
    }
}

// ---- navigation policy and secrets ----

#[test]
fn the_policy_decides_navigation_and_is_silent_after_teardown() {
    let (session, _view, _probe, log) =
        start(Behavior::Wait, Completion::Resolve, Completion::Resolve);
    assert!(session.should_load(PAGE.into(), true));
    assert!(!session.should_load("https://blocked.example.test/".into(), true));
    assert!(!session.new_window("https://other.example.test/".into(), true));
    assert!(session.new_window("https://load.example.test/".into(), true));
    assert_eq!(
        *log.windows.lock().unwrap(),
        ["https://other.example.test/", "https://load.example.test/"]
    );
    session.cancel();
    assert!(!session.new_window("https://load.late.example.test/".into(), true));
    assert_eq!(log.windows.lock().unwrap().len(), 2);
}

#[test]
fn messages_from_frames_outside_the_allowed_origins_are_dropped() {
    let (session, _view, _probe, log) =
        start(Behavior::Wait, Completion::Resolve, Completion::Resolve);
    session.script_message("https://evil.example.test/p".into(), "x".into());
    session.script_message("https://login.example.test.evil.test/p".into(), "x".into());
    session.script_message("http://login.example.test/p".into(), "x".into());
    session.script_message("not a url".into(), "x".into());
    assert!(log.messages.lock().unwrap().is_empty());
    session.script_message(format!("{ALLOWED}/inner"), "hello".into());
    assert_eq!(
        *log.messages.lock().unwrap(),
        [format!("{ALLOWED}/inner|hello")]
    );
}

#[test]
fn a_web_cookie_debug_redacts_the_value() {
    let c = WebCookie {
        name: "d".into(),
        domain: ".example.test".into(),
        value: "secret-value".into(),
    };
    let shown = format!("{c:?}");
    assert!(!shown.contains("secret-value"));
    assert!(shown.contains("<redacted>"));
}

// ---- one policy per session, drop, duplicate ids ----

#[test]
fn two_sessions_started_before_either_runs_keep_their_own_policy() {
    let (svc, _log) = service(Behavior::Complete, true);
    let (view_a, _pa) = FakeView::new(Completion::Resolve, Completion::Resolve);
    let (view_b, _pb) = FakeView::new(Completion::Resolve, Completion::Resolve);
    let a = svc
        .clone()
        .start_web("fake".into(), "window".into(), view_a)
        .unwrap();
    let b = svc
        .start_web("fake".into(), "window".into(), view_b)
        .unwrap();
    // The later session runs first: each run still gets the policy made for
    // its own session (tags 0 and 1, in the order the sessions started).
    let (lb, rxb) = listener();
    b.run(HashMap::new(), lb);
    assert!(b.should_load(PAGE.into(), true));
    match next(&rxb) {
        Event::Done(c) => assert!(c[0].name.ends_with("|1"), "{}", c[0].name),
        other => panic!("unexpected {other:?}"),
    }
    let (la, rxa) = listener();
    a.run(HashMap::new(), la);
    assert!(a.should_load(PAGE.into(), true));
    match next(&rxa) {
        Event::Done(c) => assert!(c[0].name.ends_with("|0"), "{}", c[0].name),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn dropping_a_running_session_stops_its_run_and_tears_the_view_down_while_the_service_lives() {
    let (svc, _log) = service(Behavior::Wait, true);
    let (view, probe) = FakeView::new(Completion::Resolve, Completion::Resolve);
    let session = svc
        .clone()
        .start_web("fake".into(), "window".into(), view.clone())
        .unwrap();
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    drop(session);
    probe
        .done
        .recv_timeout(Duration::from_secs(5))
        .expect("done");
    assert_eq!(view.done_calls(), 1);
    quiet(&rx);
    quiet(&probe.done);
    assert_eq!(view.done_calls(), 1);
    // The service is still usable.
    assert_eq!(svc.options("fake".into()).len(), 2);
}

/// A provider whose plain option has the id of its web option.
struct DupFake;
impl SignIn for DupFake {
    fn provider_name(&self) -> String {
        "Dup".into()
    }
    fn notice(&self) -> Vec<SignInText> {
        Vec::new()
    }
    fn options(&self) -> Vec<SignInOption> {
        vec![SignInOption {
            id: "window".into(),
            label: plain("Plain window"),
            fields: Vec::new(),
            help: None,
            copy: None,
        }]
    }
    fn run(
        &self,
        _option: &str,
        _values: Vec<(String, String)>,
        _progress: UnboundedSender<RefreshStep>,
        _host: &dyn SignInHost,
    ) -> HostTask<Result<SignInResult, SignInError>> {
        sign_in::host_ready(Err(SignInError::Failed(plain("unused"))))
    }
    fn sign_out(&self, _ws: &settings::WorkspaceKey) -> HostTask<Result<(), String>> {
        sign_in::host_ready(Ok(()))
    }
}

#[test]
fn a_web_option_with_the_id_of_a_plain_option_of_the_provider_is_skipped() {
    let svc = SignInService::with_providers_web(
        Arc::new(Mutex::new("en".to_string())),
        Arc::new(NoHost),
        Box::new(|_rt| {
            let web = Rc::new(FakeWeb {
                behavior: Behavior::Wait,
                log: Arc::new(PolicyLog::default()),
                made: AtomicUsize::new(0),
            });
            vec![ProviderEntry::new("dup", Rc::new(DupFake) as Rc<dyn SignIn>).with_web(web)]
        }),
        true,
    )
    .expect("service");
    let options = svc.options("dup".into());
    assert_eq!(options.len(), 1);
    assert_eq!((options[0].id.as_str(), options[0].web), ("window", false));
    assert_eq!(options[0].label, "Plain window");
    let (view, _probe) = FakeView::new(Completion::Resolve, Completion::Resolve);
    assert!(matches!(
        svc.clone().start_web("dup".into(), "window".into(), view),
        Err(ParlaError::InvalidInput { .. })
    ));
    assert!(svc.start("dup".into(), "window".into()).is_ok());
}

// ---- review round: completions, re-entrancy, closed before run, second run ----

fn recv_done(probe: &ViewProbe) {
    probe
        .done
        .recv_timeout(Duration::from_secs(5))
        .expect("done");
}

fn cookie_names(event: Event) -> String {
    match event {
        Event::Done(c) => c[0].name.clone(),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn an_eval_completion_resolved_twice_or_resolved_then_failed_keeps_the_first() {
    for second_fails in [false, true] {
        let (session, view, probe, _log) =
            start(Behavior::Complete, Completion::Hold, Completion::Resolve);
        let (l, rx) = listener();
        session.run(HashMap::new(), l);
        assert!(session.should_load(PAGE.into(), true));
        probe
            .eval_asked
            .recv_timeout(Duration::from_secs(5))
            .expect("eval asked");
        let held: Vec<_> = view.held_evals.lock().unwrap().drain(..).collect();
        assert_eq!(held.len(), 1);
        held[0].resolve_json(Some("{\"n\":1}".into()));
        if second_fails {
            held[0].fail(WebFailure::Script);
        } else {
            held[0].resolve_json(Some("{\"n\":2}".into()));
        }
        assert_eq!(cookie_names(next(&rx)), "{\"n\":1}|d|0");
    }
}

#[test]
fn a_cookies_completion_resolved_twice_or_resolved_then_failed_keeps_the_first() {
    for second_fails in [false, true] {
        let (session, view, probe, _log) =
            start(Behavior::Complete, Completion::Resolve, Completion::Hold);
        let (l, rx) = listener();
        session.run(HashMap::new(), l);
        assert!(session.should_load(PAGE.into(), true));
        probe
            .cookies_asked
            .recv_timeout(Duration::from_secs(5))
            .expect("cookies asked");
        let held: Vec<_> = view.held_cookies.lock().unwrap().drain(..).collect();
        held[0].resolve(jar());
        if second_fails {
            held[0].fail(WebFailure::Script);
        } else {
            held[0].resolve(Vec::new());
        }
        assert_eq!(cookie_names(next(&rx)), "{\"n\":7}|d|0");
    }
}

/// Runs `f` on a thread and fails the test if it does not return (a deadlock).
fn finishes(f: impl FnOnce() + Send + 'static) {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        f();
        let _ = tx.send(());
    });
    rx.recv_timeout(Duration::from_secs(5))
        .expect("no deadlock");
}

#[test]
fn done_that_cancels_or_closes_the_session_again_does_not_deadlock_and_runs_once() {
    for close in [false, true] {
        let (session, view, probe, _log) =
            start(Behavior::Wait, Completion::Resolve, Completion::Resolve);
        let again = session.clone();
        *view.on_done.lock().unwrap() = Some(Box::new(move || {
            if close {
                again.web_closed();
            } else {
                again.cancel();
            }
        }));
        let (l, rx) = listener();
        session.run(HashMap::new(), l);
        let s = session.clone();
        finishes(move || s.cancel());
        recv_done(&probe);
        quiet(&probe.done);
        assert_eq!(view.done_calls(), 1);
        quiet(&rx);
    }
}

/// The run ends by itself, so the bridge thread's own `TeardownGuard` (not a
/// drop from `cancel`) calls `done`, and `done` re-enters the session.
#[test]
fn done_from_the_bridge_teardown_that_cancels_or_closes_again_does_not_deadlock_and_runs_once() {
    for close in [false, true] {
        let (session, view, probe, _log) =
            start(Behavior::Complete, Completion::Resolve, Completion::Resolve);
        let again = session.clone();
        *view.on_done.lock().unwrap() = Some(Box::new(move || {
            if close {
                again.web_closed();
            } else {
                again.cancel();
            }
        }));
        let (l, rx) = listener();
        session.run(HashMap::new(), l);
        assert!(session.should_load(PAGE.into(), true));
        recv_done(&probe);
        // The bridge thread is still alive and answers: no deadlock.
        let s = session.clone();
        finishes(move || s.cancel());
        quiet(&probe.done);
        assert_eq!(view.done_calls(), 1);
        let _ = rx.recv_timeout(Duration::from_secs(1));
    }
}

#[test]
fn done_that_drops_the_last_session_reference_does_not_deadlock_and_runs_once() {
    let (session, view, probe, _log) =
        start(Behavior::Complete, Completion::Resolve, Completion::Resolve);
    let slot = Mutex::new(Some(session.clone()));
    *view.on_done.lock().unwrap() = Some(Box::new(move || {
        drop(slot.lock().unwrap().take());
    }));
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    assert!(session.should_load(PAGE.into(), true));
    drop(session);
    recv_done(&probe);
    let _ = rx.recv_timeout(Duration::from_secs(1));
    assert_eq!(view.done_calls(), 1);
}

#[test]
fn web_closed_before_run_fails_the_run_with_the_closed_text_and_ends_the_view_once() {
    let (session, view, probe, _log) =
        start(Behavior::Wait, Completion::Resolve, Completion::Resolve);
    session.web_closed();
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    assert_eq!(next(&rx), Event::Failed("closed".into()));
    recv_done(&probe);
    quiet(&probe.done);
    assert_eq!(view.done_calls(), 1);
}

#[test]
fn a_second_run_is_refused_in_the_session_locale_and_the_first_run_goes_on() {
    let locale = Arc::new(Mutex::new("es".to_string()));
    let (svc, _log) = service_in(Behavior::Wait, true, locale);
    let (view, probe) = FakeView::new(Completion::Resolve, Completion::Resolve);
    let session = svc
        .clone()
        .start_web("fake".into(), "window".into(), view.clone())
        .expect("web session");
    let (first, first_rx) = listener();
    session.run(HashMap::new(), first);
    let (second, second_rx) = listener();
    session.run(HashMap::new(), second);
    let expected = svc.error_text(ParlaError::Io {
        detail: String::new(),
    });
    assert_eq!(next(&second_rx), Event::Failed(expected));
    quiet(&first_rx);
    assert_eq!(view.done_calls(), 0);
    assert!(session.should_load(PAGE.into(), true));
    session.cancel();
    recv_done(&probe);
    assert_eq!(view.done_calls(), 1);
}

// ---- navigation rules the core owns ----

#[test]
fn subframes_are_allowed_without_reaching_the_policy() {
    let (session, _view, _probe, _log) =
        start(Behavior::Wait, Completion::Resolve, Completion::Resolve);
    // The policy would block this host; a subframe never asks it.
    assert!(session.should_load("https://blocked.example.test/".into(), false));
    assert!(!session.should_load("https://blocked.example.test/".into(), true));
    session.cancel();
    assert!(!session.should_load("https://x.example.test/".into(), false));
}

#[test]
fn new_windows_without_a_gesture_or_with_a_blank_url_are_ignored_by_the_core() {
    let (session, _view, _probe, log) =
        start(Behavior::Wait, Completion::Resolve, Completion::Resolve);
    assert!(!session.new_window("https://load.example.test/".into(), false));
    assert!(!session.new_window("about:blank".into(), true));
    assert!(!session.new_window("ABOUT:BLANK".into(), true));
    assert!(!session.new_window("about:blank#blocked".into(), true));
    assert!(!session.new_window("about:srcdoc".into(), true));
    assert!(!session.new_window(" About:srcdoc".into(), true));
    assert!(!session.new_window("".into(), true));
    assert!(!session.new_window("  ".into(), true));
    assert!(log.windows.lock().unwrap().is_empty());
    assert!(session.new_window("https://load.example.test/".into(), true));
    assert_eq!(log.windows.lock().unwrap().len(), 1);
}

#[test]
fn a_web_session_can_run_once_and_a_plain_one_always() {
    let (session, _view, _probe, _log) =
        start(Behavior::Wait, Completion::Resolve, Completion::Resolve);
    assert!(session.can_run());
    let (l, _rx) = listener();
    session.run(HashMap::new(), l);
    assert!(!session.can_run());
    session.cancel();
    assert!(!session.can_run());

    let (session, _view, _probe, _log) =
        start(Behavior::Wait, Completion::Resolve, Completion::Resolve);
    session.cancel();
    assert!(!session.can_run(), "torn down before run");

    let (svc, _log) = service(Behavior::Wait, true);
    let plain = svc.start("fake".into(), "only".into()).expect("plain");
    assert!(plain.can_run());
    let (l, _rx) = listener();
    plain.run(HashMap::new(), l);
    assert!(plain.can_run());
}

#[test]
fn the_cookie_read_lists_the_loaded_https_origins_and_takes_headers() {
    let (session, view, probe, _log) =
        start(Behavior::Complete, Completion::Resolve, Completion::Hold);
    let (l, rx) = listener();
    session.run(HashMap::new(), l);
    session.page_loaded("about:blank".into());
    session.page_loaded("http://plain.example.test/".into());
    session.page_loaded("https://idp.example.test/login?token=secret".into());
    session.page_loaded(PAGE.into());
    probe
        .cookies_asked
        .recv_timeout(Duration::from_secs(5))
        .expect("cookies asked");
    let held: Vec<_> = view.held_cookies.lock().unwrap().drain(..).collect();
    // The first read happens after the first reported page; the message
    // origin is always there.
    assert!(held[0].urls().contains(&ALLOWED.to_string()));
    assert!(held[0].urls().iter().all(|u| u.starts_with("https://")));
    assert!(!held[0].urls().iter().any(|u| u.contains("secret")));
    held[0].resolve_headers(vec![CookieHeader {
        url: format!("{ALLOWED}/"),
        header: "d=a=b; d=2".into(),
    }]);
    assert_eq!(cookie_names(next(&rx)), "{\"n\":7}|d|0");
}
