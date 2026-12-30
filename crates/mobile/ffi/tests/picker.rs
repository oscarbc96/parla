//! The workspace picker of the sign-in bridge: a run that ends with `Pick`
//! hands the app a `WorkspacePicker`; the app toggles, confirms and cancels it.
//! A fake provider and a scripted adder stand in for a real service.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use parla_ffi::{
    AddStateView, CandidateView, PickerListener, PlatformHost, SignInListener, SignInService,
    WorkspacePicker, WorkspaceRowView,
};
use settings::WorkspaceKey;
use sign_in::{
    AddState, AddStep, Candidate, HostTask, RefreshOutcome, RefreshStep, SignIn, SignInError,
    SignInHost, SignInOption, SignInResult, SignInText, WorkspaceAdder, WorkspaceChoice,
    WorkspacePickerSession,
};

struct NoHost;
impl PlatformHost for NoHost {
    fn open_url(&self, _url: String) {}
}

#[derive(Clone, Copy)]
enum AddMode {
    /// Every ticked row is added.
    All,
    /// The first ticked row is added, the others fail.
    Partial,
    /// Every row fails.
    NoneAdded,
    /// The add fails as a whole.
    Error,
    /// Reports `SigningIn` for the first row and never ends.
    Hang,
    /// A refresh step arrives in the very poll that ends the add.
    LateRefresh,
    /// The refresh and the add run until the end; the test reports their steps.
    Held,
    /// `add()` itself panics, before it returns a future.
    PanicCall,
    /// The add future panics.
    Panic,
    /// The first row needs the user until `skip()`, then the rest go on.
    NeedsUser,
}

fn candidate(id: &str) -> Candidate {
    Candidate {
        key: WorkspaceKey::new("fake", id),
        name: format!("{id} Workspace"),
        ready: true,
    }
}

/// The progress senders of a run, for a test that reports a step itself.
#[derive(Clone, Default)]
struct Held {
    refresh: Arc<Mutex<Option<futures::channel::mpsc::UnboundedSender<RefreshStep>>>>,
    add: Arc<Mutex<Option<futures::channel::mpsc::UnboundedSender<AddStep>>>>,
}

impl Held {
    /// Reports that T2 was refreshed. `false` when nobody listens any more.
    fn refreshed_t2(&self) -> bool {
        let sent = self
            .refresh
            .lock()
            .unwrap()
            .as_ref()
            .expect("the refresh runs")
            .unbounded_send(RefreshStep {
                id: "T2".into(),
                outcome: RefreshOutcome::Updated(WorkspaceKey::new("fake", "T2")),
            });
        sent.is_ok()
    }

    /// Reports that the add stored T2. `false` when nobody listens any more.
    fn added_t2(&self) -> bool {
        let sent = self
            .add
            .lock()
            .unwrap()
            .as_ref()
            .expect("the add runs")
            .unbounded_send(AddStep {
                id: "T2".into(),
                state: AddState::Done,
                saved: Some(WorkspaceKey::new("fake", "T2")),
            });
        sent.is_ok()
    }
}

struct ScriptAdder {
    held: Held,
    mode: AddMode,
    skipped: Rc<tokio::sync::Notify>,
}

impl WorkspaceAdder for ScriptAdder {
    fn skip(&self) {
        self.skipped.notify_one();
    }

    fn refresh(
        &self,
        ids: Vec<String>,
        progress: futures::channel::mpsc::UnboundedSender<RefreshStep>,
        _host: &dyn SignInHost,
    ) -> HostTask<()> {
        if matches!(self.mode, AddMode::LateRefresh | AddMode::Held) {
            *self.held.refresh.lock().unwrap() = Some(progress);
            return Box::pin(std::future::pending());
        }
        Box::pin(async move {
            for id in ids {
                let outcome = RefreshOutcome::Updated(WorkspaceKey::new("fake", &id));
                let _ = progress.unbounded_send(RefreshStep { id, outcome });
                tokio::task::yield_now().await;
            }
        })
    }

    fn add(
        &self,
        ids: Vec<String>,
        progress: futures::channel::mpsc::UnboundedSender<AddStep>,
        _host: &dyn SignInHost,
    ) -> HostTask<Result<Vec<Candidate>, SignInError>> {
        let mode = self.mode;
        if matches!(mode, AddMode::PanicCall) {
            panic!("add broke");
        }
        let skipped = self.skipped.clone();
        let held = self.held.clone();
        Box::pin(async move {
            let step = |id: &str, state| {
                let _ = progress.unbounded_send(AddStep {
                    id: id.to_string(),
                    state,
                    saved: (state == AddState::Done).then(|| WorkspaceKey::new("fake", id)),
                });
            };
            match mode {
                AddMode::LateRefresh => {
                    for id in &ids {
                        step(id, AddState::Done);
                    }
                    held.refreshed_t2();
                    Ok(ids.iter().map(|i| candidate(i)).collect())
                }
                AddMode::Held => {
                    step(&ids[0], AddState::SigningIn);
                    *held.add.lock().unwrap() = Some(progress.clone());
                    std::future::pending().await
                }
                AddMode::PanicCall => unreachable!(),
                AddMode::Panic => panic!("the adder broke"),
                AddMode::Error => Err(SignInError::Failed(SignInText::from("it broke"))),
                AddMode::Hang => {
                    step(&ids[0], AddState::SigningIn);
                    std::future::pending().await
                }
                AddMode::All => {
                    for id in &ids {
                        step(id, AddState::SigningIn);
                        tokio::task::yield_now().await;
                        step(id, AddState::Done);
                    }
                    Ok(ids.iter().map(|i| candidate(i)).collect())
                }
                AddMode::Partial => {
                    step(&ids[0], AddState::Done);
                    for id in &ids[1..] {
                        step(id, AddState::Failed);
                    }
                    Ok(vec![candidate(&ids[0])])
                }
                AddMode::NoneAdded => {
                    for id in &ids {
                        step(id, AddState::Failed);
                    }
                    Ok(Vec::new())
                }
                AddMode::NeedsUser => {
                    step(&ids[0], AddState::SigningIn);
                    step(&ids[0], AddState::NeedsUser);
                    skipped.notified().await;
                    let mut added = Vec::new();
                    for id in &ids[1..] {
                        step(id, AddState::Done);
                        added.push(candidate(id));
                    }
                    Ok(added)
                }
            }
        })
    }
}

fn choice(id: &str, added: bool) -> WorkspaceChoice {
    WorkspaceChoice {
        id: id.into(),
        name: format!("{id} Workspace"),
        domain: format!("{id}.example"),
        icon: None,
        sso: false,
        two_factor: false,
        signed_out: false,
        added,
        updated: false,
        updating: added,
        update_error: false,
        needs_sign_in: false,
    }
}

struct Fake(AddMode, Held);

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
            label: SignInText::from("Only"),
            fields: Vec::new(),
            help: None,
            copy: None,
        }]
    }
    fn run(
        &self,
        _option: &str,
        _values: Vec<(String, String)>,
        _progress: futures::channel::mpsc::UnboundedSender<RefreshStep>,
        _host: &dyn SignInHost,
    ) -> HostTask<Result<SignInResult, SignInError>> {
        let mode = self.0;
        let held = self.1.clone();
        Box::pin(async move {
            Ok(SignInResult::Pick(WorkspacePickerSession {
                choices: vec![choice("T1", false), choice("T2", true), choice("T3", false)],
                adder: Rc::new(ScriptAdder {
                    held,
                    mode,
                    skipped: Rc::new(tokio::sync::Notify::new()),
                }),
                refreshed: vec![WorkspaceKey::new("fake", "T9")],
                refresh: vec!["T2".into()],
            }))
        })
    }
    fn sign_out(&self, _ws: &WorkspaceKey) -> HostTask<Result<(), String>> {
        sign_in::host_ready(Ok(()))
    }
}

enum Run {
    Picked(Arc<WorkspacePicker>),
    Other(String),
}

struct RunCollector(Sender<Run>);

impl SignInListener for RunCollector {
    fn on_progress(&self, text: String) {
        let _ = self.0.send(Run::Other(format!("progress {text}")));
    }
    fn on_confirm_host(&self, confirm: parla_ffi::HostConfirmView) {
        let _ = self.0.send(Run::Other(format!("confirm {}", confirm.host)));
    }
    fn on_done(&self, _candidates: Vec<CandidateView>) {
        let _ = self.0.send(Run::Other("done".into()));
    }
    fn on_switch(&self, option_id: String, _reason: String) {
        let _ = self.0.send(Run::Other(format!("switch {option_id}")));
    }
    fn on_failed(&self, text: String) {
        let _ = self.0.send(Run::Other(format!("failed {text}")));
    }
    fn on_pick(&self, picker: Arc<WorkspacePicker>) {
        let _ = self.0.send(Run::Picked(picker));
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Ev {
    Rows(Vec<WorkspaceRowView>, bool),
    Done(Vec<CandidateView>, Vec<String>),
    Failed(String),
}

struct Collector(Sender<Ev>);

impl PickerListener for Collector {
    fn on_rows(&self, rows: Vec<WorkspaceRowView>, can_confirm: bool) {
        let _ = self.0.send(Ev::Rows(rows, can_confirm));
    }
    fn on_done(&self, added: Vec<CandidateView>, refreshed: Vec<String>) {
        let _ = self.0.send(Ev::Done(added, refreshed));
    }
    fn on_failed(&self, text: String) {
        let _ = self.0.send(Ev::Failed(text));
    }
}

struct Open {
    picker: Arc<WorkspacePicker>,
    rx: Receiver<Ev>,
    _service: Arc<SignInService>,
    locale: Arc<Mutex<String>>,
}

/// Runs the fake option, takes the picker from `on_pick` and starts it.
fn open_with(mode: AddMode, locale: &str) -> Open {
    let locale = Arc::new(Mutex::new(locale.to_string()));
    let service = SignInService::with_providers(
        locale.clone(),
        Arc::new(NoHost),
        Box::new(move |_rt| {
            vec![
                (
                    "fake".to_string(),
                    Rc::new(Fake(mode, Held::default())) as Rc<dyn SignIn>,
                )
                    .into(),
            ]
        }),
    )
    .expect("service");
    let session = service
        .clone()
        .start("fake".into(), "only".into())
        .expect("session");
    let (tx, rx) = channel();
    session.run(HashMap::new(), Arc::new(RunCollector(tx)));
    let picker = match rx.recv_timeout(Duration::from_secs(5)).expect("on_pick") {
        Run::Picked(p) => p,
        Run::Other(e) => panic!("expected on_pick, got {e}"),
    };
    let (ptx, prx) = channel();
    picker.start(Arc::new(Collector(ptx)));
    Open {
        picker,
        rx: prx,
        _service: service,
        locale,
    }
}

fn open(mode: AddMode) -> Open {
    open_with(mode, "en")
}

impl Open {
    fn next(&self) -> Ev {
        self.rx
            .recv_timeout(Duration::from_secs(5))
            .expect("an event")
    }

    /// Events until `pick` returns something.
    fn until<T>(&self, mut pick: impl FnMut(&Ev) -> Option<T>) -> T {
        loop {
            let ev = self.next();
            if let Some(t) = pick(&ev) {
                return t;
            }
        }
    }

    fn until_rows(
        &self,
        mut ok: impl FnMut(&[WorkspaceRowView], bool) -> bool,
    ) -> Vec<WorkspaceRowView> {
        self.until(|e| match e {
            Ev::Rows(r, c) if ok(r, *c) => Some(r.clone()),
            _ => None,
        })
    }

    fn quiet(&self) {
        assert!(
            self.rx.recv_timeout(Duration::from_millis(400)).is_err(),
            "no further callback expected"
        );
    }
}

fn row<'a>(rows: &'a [WorkspaceRowView], id: &str) -> &'a WorkspaceRowView {
    rows.iter().find(|r| r.id == id).expect("row")
}

#[test]
fn a_pick_hands_over_rows_and_start_reports_them() {
    let o = open(AddMode::All);
    let rows = o.picker.rows();
    assert_eq!(rows.len(), 3);
    assert!(row(&rows, "T1").selected && row(&rows, "T1").enabled);
    assert!(!row(&rows, "T2").selected && !row(&rows, "T2").enabled);
    assert_eq!(row(&rows, "T1").initials, "TW");
    assert!(o.picker.can_confirm());
    // start() reports the rows once, with the confirm state.
    let Ev::Rows(first, can) = o.next() else {
        panic!("rows first")
    };
    assert!(can);
    assert_eq!(first.len(), 3);
    assert_eq!(o.picker.confirm_label(), "Add 2 workspaces");
    assert_eq!(o.picker.cancel_label(), "Cancel");
    assert_eq!(o.picker.skip_label(), "Skip");
}

#[test]
fn a_refresh_that_updated_a_workspace_shows_in_its_row_and_in_the_keys() {
    let o = open(AddMode::All);
    let rows = o.until_rows(|r, _| row(r, "T2").status.as_deref() == Some("Updated"));
    assert!(!row(&rows, "T2").status_is_error);
    assert_eq!(o.picker.refreshed(), ["fake/T9", "fake/T2"]);
}

#[test]
fn toggling_reports_rows_and_the_confirm_state() {
    let o = open(AddMode::All);
    o.until_rows(|r, _| row(r, "T2").status.as_deref() == Some("Updated"));
    o.picker.toggle("T1".into());
    let rows = o.until_rows(|r, _| !row(r, "T1").selected);
    assert!(row(&rows, "T3").selected);
    assert!(o.picker.can_confirm());
    o.picker.toggle("T3".into());
    o.until_rows(|r, can| !row(r, "T3").selected && !can);
    assert!(!o.picker.can_confirm());
    // An added row cannot be ticked.
    o.picker.toggle("T2".into());
    o.until_rows(|r, _| !row(r, "T2").selected);
    o.picker.toggle("T1".into());
    o.until_rows(|r, can| row(r, "T1").selected && can);
    assert_eq!(o.picker.confirm_label(), "Add one workspace");
}

#[test]
fn confirm_adds_the_ticked_rows_and_ends_with_done() {
    let o = open(AddMode::All);
    o.until_rows(|r, _| row(r, "T2").status.as_deref() == Some("Updated"));
    o.picker.confirm();
    let rows = o.until_rows(|r, can| row(r, "T1").status.as_deref() == Some("Signing in") && !can);
    assert!(!row(&rows, "T1").enabled, "rows are locked while adding");
    assert_eq!(row(&rows, "T1").add_state, AddStateView::SigningIn);
    let (added, refreshed) = o.until(|e| match e {
        Ev::Done(a, r) => Some((a.clone(), r.clone())),
        Ev::Failed(t) => panic!("failed: {t}"),
        _ => None,
    });
    let names: Vec<_> = added.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["T1 Workspace", "T3 Workspace"]);
    assert_eq!(added[0].key, "fake/T1");
    assert_eq!(refreshed, ["fake/T9", "fake/T2"]);
    o.quiet();
}

#[test]
fn a_partial_add_keeps_the_failed_rows_and_confirm_closes_with_the_rest() {
    let o = open(AddMode::Partial);
    o.picker.confirm();
    let rows = o.until_rows(|r, can| row(r, "T3").add_state == AddStateView::Failed && can);
    assert!(row(&rows, "T3").status_is_error);
    assert!(
        !row(&rows, "T3").enabled,
        "no more ticking after a partial add"
    );
    assert_eq!(o.picker.confirm_label(), "Close");
    assert!(o.picker.can_confirm());
    while o.rx.recv_timeout(Duration::from_millis(300)).is_ok() {}
    o.picker.confirm();
    let (added, _) = o.until(|e| match e {
        Ev::Done(a, r) => Some((a.clone(), r.clone())),
        _ => None,
    });
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].key, "fake/T1");
}

#[test]
fn an_add_that_adds_nothing_or_errors_ends_with_failed() {
    let o = open(AddMode::NoneAdded);
    o.picker.confirm();
    let text = o.until(|e| match e {
        Ev::Failed(t) => Some(t.clone()),
        _ => None,
    });
    assert_eq!(text, "No workspace could be added.");
    o.quiet();

    let o = open(AddMode::Error);
    o.picker.confirm();
    let text = o.until(|e| match e {
        Ev::Failed(t) => Some(t.clone()),
        _ => None,
    });
    assert_eq!(text, "it broke");
    o.quiet();
}

#[test]
fn skip_leaves_the_row_that_waits_and_the_add_goes_on() {
    let o = open(AddMode::NeedsUser);
    o.picker.skip(); // nobody waits yet: nothing happens
    o.picker.confirm();
    let rows = o.until_rows(|r, _| row(r, "T1").add_state == AddStateView::NeedsUser);
    assert_eq!(row(&rows, "T1").status.as_deref(), Some("Needs you"));
    o.picker.skip();
    let rows = o.until_rows(|r, _| row(r, "T1").add_state == AddStateView::Skipped);
    assert_eq!(row(&rows, "T1").status.as_deref(), Some("Skipped"));
    // The run ended normally with what was added; the skipped row stays in
    // view until confirm() closes.
    o.until_rows(|r, can| row(r, "T3").add_state == AddStateView::Done && can);
    o.picker.confirm();
    let added = o.until(|e| match e {
        Ev::Done(a, _) => Some(a.clone()),
        _ => None,
    });
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].key, "fake/T3");
}

#[test]
fn can_skip_is_true_only_while_a_row_needs_the_user() {
    let o = open(AddMode::NeedsUser);
    assert!(!o.picker.can_skip());
    o.picker.toggle("T1".into());
    assert!(!o.picker.can_skip());
    o.picker.toggle("T1".into());
    o.picker.confirm();
    o.until_rows(|r, _| row(r, "T1").add_state == AddStateView::NeedsUser);
    assert!(o.picker.can_skip());
    o.picker.skip();
    o.until_rows(|r, _| row(r, "T1").add_state == AddStateView::Skipped);
    assert!(!o.picker.can_skip());
}

#[test]
fn cancel_before_confirm_silences_everything_and_is_idempotent() {
    let o = open(AddMode::All);
    o.picker.cancel();
    o.picker.cancel();
    // Whatever the app does next fires nothing.
    while o.rx.try_recv().is_ok() {}
    o.picker.toggle("T1".into());
    o.picker.confirm();
    o.picker.skip();
    o.quiet();
    // The refreshed keys stay readable after cancel.
    assert!(o.picker.refreshed().starts_with(&["fake/T9".to_string()]));
}

#[test]
fn cancel_after_confirm_stops_the_add_and_fires_nothing() {
    let o = open(AddMode::Hang);
    o.picker.confirm();
    o.until_rows(|r, _| row(r, "T1").add_state == AddStateView::SigningIn);
    o.picker.cancel();
    while o.rx.try_recv().is_ok() {}
    o.picker.cancel();
    o.quiet();
}

#[test]
fn cancel_after_the_terminal_is_a_no_op() {
    let o = open(AddMode::All);
    o.picker.confirm();
    o.until(|e| matches!(e, Ev::Done(..)).then_some(()));
    o.picker.cancel();
    o.picker.cancel();
    o.quiet();
}

#[test]
fn text_follows_the_session_language() {
    let o = open_with(AddMode::All, "es");
    let rows = o.until_rows(|r, _| row(r, "T2").status.as_deref() == Some("Actualizado"));
    assert_eq!(row(&rows, "T2").name, "T2 Workspace");
    assert_eq!(o.picker.cancel_label(), "Cancelar");
    *o.locale.lock().unwrap() = "ca".into();
    assert_eq!(o.picker.cancel_label(), "Cancel·la");
    assert_eq!(o.picker.confirm_label(), "Afegir 2 espais de treball");
}

/// A listener that calls back into the picker from its callbacks.
struct Reentrant {
    picker: Mutex<Option<Arc<WorkspacePicker>>>,
    events: Sender<Ev>,
    toggled: Mutex<bool>,
}

impl PickerListener for Reentrant {
    fn on_rows(&self, rows: Vec<WorkspaceRowView>, can_confirm: bool) {
        let picker = self.picker.lock().unwrap().clone().expect("picker");
        let first = !std::mem::replace(&mut *self.toggled.lock().unwrap(), true);
        if first {
            picker.toggle("T3".into());
            let _ = picker.rows();
            let _ = picker.can_confirm();
        }
        let _ = self.events.send(Ev::Rows(rows, can_confirm));
    }
    fn on_done(&self, added: Vec<CandidateView>, refreshed: Vec<String>) {
        let picker = self.picker.lock().unwrap().clone().expect("picker");
        picker.cancel();
        let _ = self.events.send(Ev::Done(added, refreshed));
    }
    fn on_failed(&self, text: String) {
        let _ = self.events.send(Ev::Failed(text));
    }
}

#[test]
fn callbacks_may_call_back_into_the_picker() {
    let o = open(AddMode::All);
    // A fresh run, started with a re-entrant listener.
    drop(o);
    let locale = Arc::new(Mutex::new("en".to_string()));
    let service = SignInService::with_providers(
        locale,
        Arc::new(NoHost),
        Box::new(|_rt| {
            vec![
                (
                    "fake".to_string(),
                    Rc::new(Fake(AddMode::All, Held::default())) as Rc<dyn SignIn>,
                )
                    .into(),
            ]
        }),
    )
    .expect("service");
    let session = service.clone().start("fake".into(), "only".into()).unwrap();
    let (tx, rx) = channel();
    session.run(HashMap::new(), Arc::new(RunCollector(tx)));
    let Run::Picked(picker) = rx.recv_timeout(Duration::from_secs(5)).unwrap() else {
        panic!("a picker")
    };
    let (etx, erx) = channel();
    let listener = Arc::new(Reentrant {
        picker: Mutex::new(Some(picker.clone())),
        events: etx,
        toggled: Mutex::new(false),
    });
    picker.start(listener);
    // The toggle from inside the first callback produces its own on_rows.
    let mut saw_untick = false;
    for _ in 0..4 {
        if let Ok(Ev::Rows(rows, _)) = erx.recv_timeout(Duration::from_secs(5)) {
            saw_untick |= !row(&rows, "T3").selected;
        }
    }
    assert!(saw_untick);
    picker.confirm();
    loop {
        if let Ok(Ev::Done(..)) = erx.recv_timeout(Duration::from_secs(5)) {
            break;
        }
    }
}

/// Opens a picker and starts it with `listener`, built from the picker.
fn open_with_listener<L: PickerListener + 'static>(
    mode: AddMode,
    make: impl FnOnce(Arc<WorkspacePicker>) -> L,
) -> (Arc<WorkspacePicker>, Arc<SignInService>) {
    open_held(mode, Held::default(), make)
}

/// The same, with the senders of the run in `held`.
fn open_held<L: PickerListener + 'static>(
    mode: AddMode,
    held: Held,
    make: impl FnOnce(Arc<WorkspacePicker>) -> L,
) -> (Arc<WorkspacePicker>, Arc<SignInService>) {
    let locale = Arc::new(Mutex::new("en".to_string()));
    let service = SignInService::with_providers(
        locale,
        Arc::new(NoHost),
        Box::new(move |_rt| {
            vec![
                (
                    "fake".to_string(),
                    Rc::new(Fake(mode, held.clone())) as Rc<dyn SignIn>,
                )
                    .into(),
            ]
        }),
    )
    .expect("service");
    let session = service.clone().start("fake".into(), "only".into()).unwrap();
    let (tx, rx) = channel();
    session.run(HashMap::new(), Arc::new(RunCollector(tx)));
    let Run::Picked(picker) = rx.recv_timeout(Duration::from_secs(5)).unwrap() else {
        panic!("a picker")
    };
    picker.start(Arc::new(make(picker.clone())));
    (picker, service)
}

/// Calls `act` on the picker from inside `on_rows` once `when` holds.
struct InCallback {
    picker: Arc<WorkspacePicker>,
    when: Box<dyn Fn(&WorkspacePicker) -> bool + Send + Sync>,
    act: Box<dyn Fn(&WorkspacePicker) + Send + Sync>,
    acted: Mutex<bool>,
    events: Sender<Ev>,
}

impl PickerListener for InCallback {
    fn on_rows(&self, rows: Vec<WorkspaceRowView>, can_confirm: bool) {
        let _ = self.events.send(Ev::Rows(rows, can_confirm));
        if (self.when)(&self.picker) && !std::mem::replace(&mut *self.acted.lock().unwrap(), true) {
            (self.act)(&self.picker);
        }
    }
    fn on_done(&self, added: Vec<CandidateView>, refreshed: Vec<String>) {
        let _ = self.events.send(Ev::Done(added, refreshed));
    }
    fn on_failed(&self, text: String) {
        let _ = self.events.send(Ev::Failed(text));
    }
}

#[test]
fn confirm_inside_on_rows_in_the_close_state_does_not_deadlock() {
    let (etx, erx) = channel();
    let (picker, _svc) = open_with_listener(AddMode::Partial, |picker| InCallback {
        picker,
        when: Box::new(|p| p.confirm_label() == "Close"),
        act: Box::new(|p| p.confirm()),
        acted: Mutex::new(false),
        events: etx,
    });
    picker.confirm();
    let done = loop {
        match erx
            .recv_timeout(Duration::from_secs(5))
            .expect("on_done, not a deadlock")
        {
            Ev::Done(a, _) => break a,
            Ev::Failed(t) => panic!("failed: {t}"),
            Ev::Rows(..) => {}
        }
    };
    assert_eq!(done.len(), 1);
}

#[test]
fn cancel_inside_on_rows_does_not_deadlock_and_silences_the_rest() {
    let (etx, erx) = channel();
    let (picker, _svc) = open_with_listener(AddMode::All, |picker| InCallback {
        picker,
        when: Box::new(|_| true),
        act: Box::new(|p| p.cancel()),
        acted: Mutex::new(false),
        events: etx,
    });
    assert!(matches!(
        erx.recv_timeout(Duration::from_secs(5)),
        Ok(Ev::Rows(..))
    ));
    picker.confirm();
    assert!(erx.recv_timeout(Duration::from_millis(400)).is_err());
    picker.cancel();
}

#[test]
fn done_inside_a_terminal_callback_may_confirm_again() {
    let (etx, erx) = channel();
    let (picker, _svc) = open_with_listener(AddMode::All, |picker| InCallback {
        picker,
        when: Box::new(|_| false),
        act: Box::new(|_| {}),
        acted: Mutex::new(false),
        events: etx,
    });
    picker.confirm();
    loop {
        if let Ev::Done(..) = erx.recv_timeout(Duration::from_secs(5)).expect("done") {
            break;
        }
    }
    picker.confirm();
    picker.skip();
    assert!(erx.recv_timeout(Duration::from_millis(300)).is_err());
}

#[test]
fn a_bridge_that_ends_with_a_live_picker_fails_it_once() {
    let (etx, erx) = channel();
    let (picker, svc) = open_with_listener(AddMode::All, |picker| InCallback {
        picker,
        when: Box::new(|_| false),
        act: Box::new(|_| {}),
        acted: Mutex::new(false),
        events: etx,
    });
    assert!(matches!(
        erx.recv_timeout(Duration::from_secs(5)),
        Ok(Ev::Rows(..))
    ));
    drop(svc);
    let text = loop {
        match erx.recv_timeout(Duration::from_secs(5)).expect("on_failed") {
            Ev::Failed(t) => break t,
            Ev::Rows(..) => {}
            Ev::Done(..) => panic!("done"),
        }
    };
    assert_eq!(text, "Sign-in was interrupted.");
    picker.cancel();
    assert!(erx.recv_timeout(Duration::from_millis(300)).is_err());
}

fn released(weak: &std::sync::Weak<Collector>) -> bool {
    for _ in 0..50 {
        if weak.upgrade().is_none() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

fn open_weak(
    mode: AddMode,
) -> (
    Arc<WorkspacePicker>,
    Receiver<Ev>,
    std::sync::Weak<Collector>,
    Arc<SignInService>,
) {
    let locale = Arc::new(Mutex::new("en".to_string()));
    let service = SignInService::with_providers(
        locale,
        Arc::new(NoHost),
        Box::new(move |_rt| {
            vec![
                (
                    "fake".to_string(),
                    Rc::new(Fake(mode, Held::default())) as Rc<dyn SignIn>,
                )
                    .into(),
            ]
        }),
    )
    .expect("service");
    let session = service.clone().start("fake".into(), "only".into()).unwrap();
    let (tx, rx) = channel();
    session.run(HashMap::new(), Arc::new(RunCollector(tx)));
    let Run::Picked(picker) = rx.recv_timeout(Duration::from_secs(5)).unwrap() else {
        panic!("a picker")
    };
    let (ptx, prx) = channel();
    let listener = Arc::new(Collector(ptx));
    let weak = Arc::downgrade(&listener);
    picker.start(listener);
    (picker, prx, weak, service)
}

#[test]
fn the_listener_is_released_after_the_terminal_callback() {
    let (picker, rx, weak, _svc) = open_weak(AddMode::All);
    picker.confirm();
    loop {
        if let Ev::Done(..) = rx.recv_timeout(Duration::from_secs(5)).expect("done") {
            break;
        }
    }
    assert!(released(&weak), "the picker still holds its listener");
    drop(picker);
}

#[test]
fn the_listener_is_released_after_cancel() {
    let (picker, rx, weak, _svc) = open_weak(AddMode::All);
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(5)),
        Ok(Ev::Rows(..))
    ));
    picker.cancel();
    assert!(released(&weak), "the picker still holds its listener");
    drop(rx);
}

#[test]
fn a_panicking_add_ends_the_picker_with_failed() {
    let o = open(AddMode::Panic);
    o.picker.confirm();
    let text = o.until(|e| match e {
        Ev::Failed(t) => Some(t.clone()),
        _ => None,
    });
    assert_eq!(text, "Sign-in was interrupted.");
    o.quiet();
}

#[test]
fn refresh_steps_sent_just_before_the_add_ends_are_in_refreshed() {
    let o = open(AddMode::LateRefresh);
    o.until(|e| matches!(e, Ev::Rows(..)).then_some(()));
    o.picker.confirm();
    let refreshed = o.until(|e| match e {
        Ev::Done(_, r) => Some(r.clone()),
        _ => None,
    });
    assert!(refreshed.contains(&"fake/T2".to_string()), "{refreshed:?}");
}

#[test]
fn a_panicking_add_call_ends_the_picker_with_failed() {
    let o = open(AddMode::PanicCall);
    o.picker.confirm();
    let text = o.until(|e| match e {
        Ev::Failed(t) => Some(t.clone()),
        _ => None,
    });
    assert_eq!(text, "Sign-in was interrupted.");
    o.quiet();
}

/// Holds its picker and calls back into it from `on_failed`.
struct Clinger {
    picker: Mutex<Option<Arc<WorkspacePicker>>>,
    failed: Sender<String>,
}

impl PickerListener for Clinger {
    fn on_rows(&self, _rows: Vec<WorkspaceRowView>, _can: bool) {}
    fn on_done(&self, _a: Vec<CandidateView>, _r: Vec<String>) {}
    fn on_failed(&self, text: String) {
        if let Some(p) = self.picker.lock().unwrap().as_ref() {
            p.cancel();
            p.confirm();
            p.toggle("T1".into());
        }
        let _ = self.failed.send(text);
    }
}

#[test]
fn a_bridge_that_ends_with_pickers_that_call_back_does_not_panic() {
    let locale = Arc::new(Mutex::new("en".to_string()));
    let service = SignInService::with_providers(
        locale,
        Arc::new(NoHost),
        Box::new(|_rt| {
            vec![
                (
                    "fake".to_string(),
                    Rc::new(Fake(AddMode::All, Held::default())) as Rc<dyn SignIn>,
                )
                    .into(),
            ]
        }),
    )
    .expect("service");
    let (ftx, frx) = channel();
    let mut _keep = Vec::new();
    for _ in 0..2 {
        let session = service.clone().start("fake".into(), "only".into()).unwrap();
        let (tx, rx) = channel();
        session.run(HashMap::new(), Arc::new(RunCollector(tx)));
        let Run::Picked(picker) = rx.recv_timeout(Duration::from_secs(5)).unwrap() else {
            panic!("a picker")
        };
        let l = Arc::new(Clinger {
            picker: Mutex::new(Some(picker.clone())),
            failed: ftx.clone(),
        });
        picker.start(l);
        _keep.push((session, picker));
    }
    drop(service);
    drop(_keep);
    for _ in 0..2 {
        assert_eq!(
            frx.recv_timeout(Duration::from_secs(5)).expect("on_failed"),
            "Sign-in was interrupted."
        );
    }
    assert!(frx.recv_timeout(Duration::from_millis(400)).is_err());
}

/// Starts and cancels the picker right inside `on_pick`.
struct StartCancel {
    listener: Arc<Collector>,
    events: Sender<()>,
    /// The app keeps the picker (a view model owns it).
    kept: Mutex<Option<Arc<WorkspacePicker>>>,
}

impl SignInListener for StartCancel {
    fn on_progress(&self, _t: String) {}
    fn on_confirm_host(&self, _c: parla_ffi::HostConfirmView) {}
    fn on_done(&self, _c: Vec<CandidateView>) {}
    fn on_switch(&self, _o: String, _r: String) {}
    fn on_failed(&self, _t: String) {}
    fn on_pick(&self, picker: Arc<WorkspacePicker>) {
        picker.start(self.listener.clone());
        picker.cancel();
        *self.kept.lock().unwrap() = Some(picker);
        let _ = self.events.send(());
    }
}

#[test]
fn start_then_cancel_inside_on_pick_releases_the_listener_and_stays_silent() {
    let locale = Arc::new(Mutex::new("en".to_string()));
    let service = SignInService::with_providers(
        locale,
        Arc::new(NoHost),
        Box::new(|_rt| {
            vec![
                (
                    "fake".to_string(),
                    Rc::new(Fake(AddMode::All, Held::default())) as Rc<dyn SignIn>,
                )
                    .into(),
            ]
        }),
    )
    .expect("service");
    let session = service.clone().start("fake".into(), "only".into()).unwrap();
    let (ptx, prx) = channel();
    let listener = Arc::new(Collector(ptx));
    let weak = Arc::downgrade(&listener);
    let (etx, erx) = channel();
    session.run(
        HashMap::new(),
        Arc::new(StartCancel {
            listener,
            events: etx,
            kept: Mutex::new(None),
        }),
    );
    erx.recv_timeout(Duration::from_secs(5)).expect("on_pick");
    assert!(released(&weak), "the listener came back after cancel");
    assert!(prx.recv_timeout(Duration::from_millis(400)).is_err());
}

/// Runs `act` inside the first `on_rows` for which `when` holds, so the bridge
/// thread is busy and cannot apply a step before `act` ends, and returns what
/// `act` returned.
fn on_the_busy_bridge<T: Send + 'static>(
    held: Held,
    confirm: bool,
    when: impl Fn(&WorkspacePicker) -> bool + Send + Sync + 'static,
    act: impl Fn(&WorkspacePicker) -> T + Send + Sync + 'static,
) -> T {
    let (etx, _erx) = channel();
    let (out, result) = channel();
    let out = Mutex::new(out);
    let (picker, _svc) = open_held(AddMode::Held, held, |picker| InCallback {
        picker,
        when: Box::new(when),
        act: Box::new(move |p| {
            let _ = out.lock().unwrap().send(act(p));
        }),
        acted: Mutex::new(false),
        events: etx,
    });
    if confirm {
        picker.confirm();
    }
    result
        .recv_timeout(Duration::from_secs(5))
        .expect("the callback ran")
}

#[test]
fn a_refresh_reported_just_before_cancel_is_in_refreshed() {
    let held = Held::default();
    let run = held.clone();
    let (accepted, refreshed) = on_the_busy_bridge(
        held,
        false,
        |_| true,
        move |p| {
            let accepted = run.refreshed_t2();
            p.cancel();
            (accepted, p.refreshed())
        },
    );
    assert!(accepted, "the step was sent before the cancel");
    assert_eq!(refreshed, ["fake/T9", "fake/T2"]);
}

#[test]
fn nothing_can_be_reported_once_cancel_returned() {
    let held = Held::default();
    let run = held.clone();
    let accepted = on_the_busy_bridge(
        held,
        false,
        |_| true,
        move |p| {
            p.cancel();
            run.refreshed_t2()
        },
    );
    assert!(
        !accepted,
        "a step after the cancel is refused, so the provider undoes its save"
    );
}

#[test]
fn a_workspace_signed_in_again_by_the_add_before_cancel_is_in_refreshed() {
    let held = Held::default();
    let run = held.clone();
    let (accepted, refreshed, late) = on_the_busy_bridge(
        held.clone(),
        true,
        move |_| held.add.lock().unwrap().is_some(),
        move |p| {
            let accepted = run.added_t2();
            p.cancel();
            (accepted, p.refreshed(), run.added_t2())
        },
    );
    assert!(accepted, "the step was sent before the cancel");
    assert_eq!(refreshed, ["fake/T9", "fake/T2"]);
    assert!(!late, "a step after the cancel is refused");
}
