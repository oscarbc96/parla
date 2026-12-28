//! The workspace picker of the sign-in bridge: a sign-in that found several
//! workspaces ends with `SignInListener::on_pick`, and the app drives the
//! [`WorkspacePicker`] it gets as a thin view over the shared core model
//! (`sign_in::picker`). Rows, labels and their text come from the core in the
//! session language; the apps count and translate nothing.
//!
//! The model lives behind a mutex shared by the object (any thread) and the
//! bridge thread, where the provider's adder runs. Every callback is delivered
//! on the bridge thread from a task, never inline in a call, so a callback may
//! call back into the picker.

use std::cell::RefCell;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use sign_in::picker::{self as core_picker, WorkspacePickerModel};
use sign_in::{
    AddState, AddStep, RefreshOutcome, RefreshStep, SignInError, WorkspaceAdder,
    WorkspacePickerSession, stop_steps,
};

use super::{
    Bridge, BridgeHost, CandidateView, Command, Link, Locale, NoWindow, RunGate, WebShared,
};

/// Where adding one row stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AddStateView {
    Waiting,
    SigningIn,
    Done,
    /// The row waits for the user (sign in to it, or `skip()` it).
    NeedsUser,
    Failed,
    Skipped,
}

impl From<AddState> for AddStateView {
    fn from(s: AddState) -> Self {
        match s {
            AddState::Waiting => Self::Waiting,
            AddState::SigningIn => Self::SigningIn,
            AddState::Done => Self::Done,
            AddState::NeedsUser => Self::NeedsUser,
            AddState::Failed => Self::Failed,
            AddState::Skipped => Self::Skipped,
        }
    }
}

/// One workspace row, ready to show. All text is resolved in the session
/// language when the rows are built.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct WorkspaceRowView {
    /// The provider's workspace id: pass it to `toggle`.
    pub id: String,
    pub name: String,
    /// Subdomain, shown under the name.
    pub domain: String,
    /// Two letters for a tile.
    pub initials: String,
    /// "SSO", "2FA", "signed out": small chips next to the name.
    pub badges: Vec<String>,
    /// The state line ("Updated", "Signing in", "Already added"), if any.
    pub status: Option<String>,
    /// The status is a failure: show it as an error.
    pub status_is_error: bool,
    pub selected: bool,
    /// The tick can change now.
    pub enabled: bool,
    /// Progress of the current add for this row.
    pub add_state: AddStateView,
}

impl From<core_picker::PickerRow> for WorkspaceRowView {
    fn from(r: core_picker::PickerRow) -> Self {
        Self {
            id: r.id,
            name: r.name,
            domain: r.domain,
            initials: r.initials,
            badges: r.badges,
            status: r.status,
            status_is_error: r.status_is_error,
            selected: r.selected,
            enabled: r.enabled,
            add_state: r.add_state.into(),
        }
    }
}

/// Receives a picker's progress. Callbacks arrive on a bridge thread, never
/// the main thread, so apps hop to the main thread before touching the UI.
///
/// `on_rows` fires once when `start()` is called, after every `toggle`, and
/// whenever the adder or the background refresh changes a row; `can_confirm`
/// is the state of the confirm button at that moment. A picker ends with
/// exactly one terminal callback (`on_done` or `on_failed`); nothing fires
/// after it, and nothing fires after `cancel()`. A callback may call back into
/// the picker.
#[uniffi::export(with_foreign)]
pub trait PickerListener: Send + Sync {
    /// The rows changed: show them all again.
    fn on_rows(&self, rows: Vec<WorkspaceRowView>, can_confirm: bool);
    /// Terminal: `added` are the workspaces that were added (verified and
    /// saved), `refreshed` the keys (`<provider>/<id>`) of workspaces already
    /// in the app whose credentials this sign-in refreshed. The app restarts
    /// both.
    fn on_done(&self, added: Vec<CandidateView>, refreshed: Vec<String>);
    /// Terminal: nothing was added; `text` is safe to show and holds no secret.
    /// `WorkspacePicker::refreshed` still lists any refreshed workspaces.
    fn on_failed(&self, text: String);
}

// ---------- state shared by the object and the bridge ----------

/// The picker's state, readable from any thread.
pub(super) struct PickerShared {
    model: Mutex<WorkspacePickerModel>,
    locale: Arc<Locale>,
    /// Silences the listener once the picker is cancelled.
    gate: Arc<RunGate>,
    listener: Mutex<Option<Arc<dyn PickerListener>>>,
    /// A terminal callback was delivered (or the picker was cancelled).
    ended: AtomicBool,
    /// Workspaces already in the app that this sign-in refreshed
    /// (`<provider>/<id>`).
    refreshed: Mutex<Vec<String>>,
    /// Added workspaces held back while failed rows stay in view: `confirm()`
    /// then reports them ("Close").
    pending: Mutex<Option<Vec<CandidateView>>>,
    /// The steps of the refresh and of the add. A step is taken and applied
    /// under its lock, so whoever stops them ([`PickerShared::stop_steps`])
    /// finds every earlier step applied. Locked before `model`.
    refresh_steps: Steps<RefreshStep>,
    add_steps: Steps<AddStep>,
}

type Steps<T> = Mutex<Option<UnboundedReceiver<T>>>;

impl PickerShared {
    /// Listens to a run's steps, unless the picker ended meanwhile: then the
    /// run can report nothing.
    fn listen<T>(&self, steps: &Steps<T>, mut rx: UnboundedReceiver<T>) {
        let mut slot = steps.lock().unwrap_or_else(|p| p.into_inner());
        if self.ended.load(Ordering::SeqCst) {
            rx.close();
        }
        *slot = Some(rx);
    }

    /// Waits for the next step and applies it. `false` when there are no more.
    async fn next_step<T>(&self, steps: &Steps<T>, apply: impl Fn(&Self, T)) -> bool {
        std::future::poll_fn(|cx| {
            let mut slot = steps.lock().unwrap_or_else(|p| p.into_inner());
            let Some(rx) = slot.as_mut() else {
                return std::task::Poll::Ready(false);
            };
            rx.poll_next_unpin(cx).map(|step| match step {
                Some(step) => {
                    apply(self, step);
                    true
                }
                None => false,
            })
        })
        .await
    }

    /// Applies the steps reported so far without waiting.
    fn take_steps<T>(&self, steps: &Steps<T>, apply: impl Fn(&Self, T)) {
        let mut slot = steps.lock().unwrap_or_else(|p| p.into_inner());
        while let Some(Ok(step)) = slot.as_mut().map(|rx| rx.try_recv()) {
            apply(self, step);
        }
    }

    /// Applies every step reported so far and takes no more: what the provider
    /// stores from now on is undone (the rule of [`WorkspaceAdder`]).
    fn stop_steps(&self) {
        fn stop<T>(shared: &PickerShared, steps: &Steps<T>, apply: impl Fn(&PickerShared, T)) {
            let mut slot = steps.lock().unwrap_or_else(|p| p.into_inner());
            for step in slot.as_mut().map(stop_steps).unwrap_or_default() {
                apply(shared, step);
            }
        }
        stop(self, &self.refresh_steps, apply_refresh);
        stop(self, &self.add_steps, apply_add);
    }

    /// `on_done`, with every workspace once: one the add signed in again is in
    /// `added` only.
    fn finish_done(&self, added: Vec<CandidateView>) {
        self.finish(|l| {
            let mut refreshed = self.refreshed();
            refreshed.retain(|key| !added.iter().any(|a| &a.key == key));
            l.on_done(added, refreshed);
        });
    }

    fn add_refreshed(&self, key: String) {
        let mut refreshed = self.refreshed.lock().unwrap_or_else(|p| p.into_inner());
        if !refreshed.contains(&key) {
            refreshed.push(key);
        }
    }

    fn closing(&self) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some()
    }

    fn rows(&self) -> Vec<WorkspaceRowView> {
        let l = self.locale.current();
        let closing = self.closing();
        let model = self.model.lock().unwrap_or_else(|p| p.into_inner());
        model
            .rows(&l)
            .into_iter()
            .map(|r| {
                let mut row = WorkspaceRowView::from(r);
                row.enabled &= !closing;
                row
            })
            .collect()
    }

    fn can_confirm(&self) -> bool {
        self.closing()
            || self
                .model
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .can_confirm()
    }

    fn can_skip(&self) -> bool {
        !self.closing()
            && self
                .model
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .needs_user()
                .is_some()
    }

    fn refreshed(&self) -> Vec<String> {
        self.refreshed
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn listener(&self) -> Option<Arc<dyn PickerListener>> {
        self.listener
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Lets go of the app's listener (once the picker ended or was cancelled).
    fn release_listener(&self) -> Option<Arc<dyn PickerListener>> {
        self.listener
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
    }

    /// Delivers the current rows to a started, unfinished picker.
    fn emit_rows(&self) {
        if self.ended.load(Ordering::SeqCst) {
            return;
        }
        let Some(listener) = self.listener() else {
            return;
        };
        let (rows, can) = (self.rows(), self.can_confirm());
        self.gate.deliver(|| listener.on_rows(rows, can));
    }

    /// Delivers a terminal callback once; later ones are dropped. The steps end
    /// first, so `refreshed()` is complete when the app hears of the end.
    fn finish(&self, f: impl FnOnce(&dyn PickerListener)) -> bool {
        if self.ended.swap(true, Ordering::SeqCst) {
            return false;
        }
        self.stop_steps();
        // Taken, not cloned: the app's listener usually owns the picker, so
        // keeping it would be a cycle.
        let taken = self.release_listener();
        if let Some(listener) = taken {
            self.gate.deliver(|| f(listener.as_ref()));
        }
        true
    }

    fn texts(&self) -> Arc<i18n::Localizer> {
        self.locale.current()
    }
}

// ---------- the object the app drives ----------

/// The workspace picker: a list with a tick per row, then an add that reports
/// per-row progress. Obtained from `SignInListener::on_pick`; call `start()`
/// to begin, `toggle()` to (un)tick a row, `confirm()` to add the ticked rows
/// (or, after a partial add, to close) and `cancel()` to leave. Dropping it
/// cancels it.
#[derive(uniffi::Object)]
pub struct WorkspacePicker {
    link: Link,
    id: u64,
    shared: Arc<PickerShared>,
}

impl WorkspacePicker {
    fn send(&self, cmd: PickerCmd) {
        self.link
            .dispatch_later(Command::Picker { id: self.id, cmd });
    }
}

#[uniffi::export]
impl WorkspacePicker {
    /// Every row as it is now, in order.
    pub fn rows(&self) -> Vec<WorkspaceRowView> {
        self.shared.rows()
    }

    /// Whether `confirm()` does something: at least one row ticked and no add
    /// running, or a partial add waiting to be closed.
    pub fn can_confirm(&self) -> bool {
        self.shared.can_confirm()
    }

    /// The confirm button's text: "Add 2 workspaces", or "Close" after a
    /// partial add. Read it again after every `on_rows`.
    pub fn confirm_label(&self) -> String {
        let l = self.shared.texts();
        if self.shared.closing() {
            core_picker::close_label(&l)
        } else {
            self.shared
                .model
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .confirm_label(&l)
        }
    }

    /// The cancel button's text.
    pub fn cancel_label(&self) -> String {
        core_picker::cancel_label(&self.shared.texts())
    }

    /// Whether `skip()` does something: a row waits for the user (`NeedsUser`).
    /// Show the skip button only while it is true; read it again after every
    /// `on_rows`.
    pub fn can_skip(&self) -> bool {
        self.shared.can_skip()
    }

    /// The skip button's text (shown while a row is `NeedsUser`).
    pub fn skip_label(&self) -> String {
        core_picker::skip_label(&self.shared.texts())
    }

    /// Workspaces already in the app whose credentials this sign-in refreshed
    /// (`<provider>/<id>`), so far. They are saved whatever happens next, even
    /// after `cancel()`: this is how the app learns them when it cancels (it
    /// restarts them). After `cancel()` the list is complete: a sign-in that is
    /// not in it did not change. `on_done` repeats them.
    pub fn refreshed(&self) -> Vec<String> {
        self.shared.refreshed()
    }

    /// Starts the picker: begins the background refresh of the workspaces
    /// already in the app and delivers the first `on_rows`. A second call does
    /// nothing.
    pub fn start(&self, listener: Arc<dyn PickerListener>) {
        self.send(PickerCmd::Start(listener));
    }

    /// Ticks or unticks a row while choosing (an added workspace stays
    /// unticked). `on_rows` follows.
    pub fn toggle(&self, id: String) {
        if self.shared.closing() {
            return;
        }
        {
            let mut model = self.shared.model.lock().unwrap_or_else(|p| p.into_inner());
            if model.phase() == core_picker::Phase::Choosing {
                model.toggle(&id);
            }
        }
        self.send(PickerCmd::Changed);
    }

    /// Adds the ticked rows (progress arrives as `on_rows`), then ends with
    /// `on_done`, or `on_failed` when nothing was added. When only some rows
    /// were added, the failed rows stay in view and `confirm()` closes with
    /// `on_done` for the ones that were. Returns at once; does nothing while
    /// `can_confirm()` is false.
    pub fn confirm(&self) {
        self.send(PickerCmd::Confirm);
    }

    /// Skips the workspace that waits for the user (`NeedsUser`): the add goes
    /// on with the next row and ends normally with what was added. Does
    /// nothing when no row waits.
    pub fn skip(&self) {
        self.send(PickerCmd::Skip);
    }

    /// Leaves the picker: stops the add and the refresh, releases the web view
    /// and fires no more callbacks (when it returns none is running). Safe to
    /// call again, after `confirm()` and after the terminal callback. Workspaces
    /// already refreshed or added stay saved; `refreshed()` lists the refreshed
    /// ones, also one refreshed a moment ago. A save still running does not
    /// count: it stores nothing, or it puts the old sign-in back.
    pub fn cancel(&self) {
        self.shared.gate.cancel(self.link.on_bridge_thread());
        self.shared.ended.store(true, Ordering::SeqCst);
        self.shared.stop_steps();
        drop(self.shared.release_listener());
        self.send(PickerCmd::Cancel);
    }
}

impl Drop for WorkspacePicker {
    fn drop(&mut self) {
        self.cancel();
    }
}

// ---------- bridge side ----------

/// A call on an open picker, run on the bridge thread.
pub(super) enum PickerCmd {
    Start(Arc<dyn PickerListener>),
    Changed,
    Confirm,
    Skip,
    Cancel,
}

pub(super) type Pump = Pin<Box<dyn std::future::Future<Output = ()>>>;

/// What a web run hands over when it ends with a picker.
pub(super) struct WebPick {
    pub(super) shared: Arc<WebShared>,
    /// The cookie pump the run stopped polling, taken when the run ended with
    /// a picker (the adder reads the URLs it forwards).
    pub(super) pump: Rc<RefCell<Option<Pump>>>,
    pub(super) closed_text: sign_in::SignInText,
}

/// Ends the web view when the picker goes away.
struct WebOwner(Arc<WebShared>);

impl Drop for WebOwner {
    fn drop(&mut self) {
        self.0.teardown();
    }
}

/// One open picker on the bridge thread.
pub(super) struct PickerRun {
    adder: Rc<dyn WorkspaceAdder>,
    shared: Arc<PickerShared>,
    refresh_ids: Vec<String>,
    started: bool,
    adding: bool,
    tasks: Vec<tokio::task::AbortHandle>,
    _web: Option<WebOwner>,
}

impl Drop for PickerRun {
    fn drop(&mut self) {
        for t in self.tasks.drain(..) {
            t.abort();
        }
        // The run goes away without a terminal (the bridge ended, for one):
        // the app still hears exactly one.
        let text = sign_in::SignInText::interrupted().resolve(&self.shared.texts());
        self.shared.finish(|l| l.on_failed(text));
        // Whatever ended the run, the app's listener goes with it.
        drop(self.shared.release_listener());
    }
}

impl Bridge {
    /// Registers the picker of `session` and returns the object for the app.
    /// A web view is hidden and handed to the picker.
    pub(super) fn open_picker(
        self: &Rc<Self>,
        session: WorkspacePickerSession,
        web: Option<WebPick>,
    ) -> Arc<WorkspacePicker> {
        let id = self.next_picker.get();
        self.next_picker.set(id + 1);
        let gate = RunGate::new();
        let shared = Arc::new(PickerShared {
            model: Mutex::new(WorkspacePickerModel::new(session.choices)),
            locale: self.locale.clone(),
            gate,
            listener: Mutex::new(None),
            ended: AtomicBool::new(false),
            refreshed: Mutex::new(session.refreshed.iter().map(|k| k.to_string()).collect()),
            pending: Mutex::new(None),
            refresh_steps: Mutex::new(None),
            add_steps: Mutex::new(None),
        });
        let mut tasks = Vec::new();
        let mut owner = None;
        if let Some(web) = web {
            if !web.shared.is_torn() {
                // Hidden before the app hears of the picker; the adder may
                // show it again for a row that needs the user.
                web.shared.web.set_visible(false);
            }
            web.shared.handed_off.store(true, Ordering::SeqCst);
            owner = Some(WebOwner(web.shared.clone()));
            let pump = web.pump.borrow_mut().take();
            if let Some(pump) = pump {
                tasks.push(self.watch_web(shared.clone(), web, pump, id));
            }
        }
        self.pickers.borrow_mut().insert(
            id,
            PickerRun {
                adder: session.adder,
                shared: shared.clone(),
                refresh_ids: session.refresh,
                started: false,
                adding: false,
                tasks,
                _web: owner,
            },
        );
        Arc::new(WorkspacePicker {
            link: self.link.clone(),
            id,
            shared,
        })
    }

    /// Keeps the web run's cookie pump going while the picker lives, and ends
    /// the picker when the user closes the view.
    fn watch_web(
        self: &Rc<Self>,
        shared: Arc<PickerShared>,
        web: WebPick,
        mut pump: Pump,
        id: u64,
    ) -> tokio::task::AbortHandle {
        let this = self.clone();
        tokio::task::spawn_local(async move {
            let view = web.shared.clone();
            let closed = async {
                loop {
                    if view.closed.load(Ordering::SeqCst) {
                        break;
                    }
                    view.closed_signal.notified().await;
                }
            };
            tokio::pin!(closed);
            // The pump only keeps the cookie snapshot fresh; it ending (view
            // gone) never ends the watch: only the view closing does.
            let pumping = async {
                (&mut pump).await;
                std::future::pending::<()>().await;
            };
            tokio::select! {
                biased;
                () = pumping => {}
                () = &mut closed => {
                    let text = web.closed_text.resolve(&shared.texts());
                    shared.finish(|l| l.on_failed(text));
                    this.end_picker(id);
                }
            }
        })
        .abort_handle()
    }

    /// Stops an open picker and releases what it holds (tasks, adder, web
    /// view). Does nothing for one that is gone.
    pub(super) fn end_picker(&self, id: u64) {
        let run = self.pickers.borrow_mut().remove(&id);
        drop(run);
    }

    pub(super) fn picker_command(self: &Rc<Self>, id: u64, cmd: PickerCmd) {
        match cmd {
            PickerCmd::Cancel => self.end_picker(id),
            PickerCmd::Start(listener) => self.picker_start(id, listener),
            PickerCmd::Changed => self.picker_notify(id),
            PickerCmd::Skip => {
                let Some((shared, adder)) = self.picker_parts(id) else {
                    return;
                };
                let waiting = shared
                    .model
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .skip_waiting();
                if waiting {
                    adder.skip();
                }
                self.picker_notify(id);
            }
            PickerCmd::Confirm => self.picker_confirm(id),
        }
    }

    fn picker_parts(&self, id: u64) -> Option<(Arc<PickerShared>, Rc<dyn WorkspaceAdder>)> {
        self.pickers
            .borrow()
            .get(&id)
            .map(|r| (r.shared.clone(), r.adder.clone()))
    }

    /// Delivers the rows from a task: never inline, so a callback that calls
    /// back into the picker cannot deadlock on the delivery lock.
    fn picker_notify(&self, id: u64) {
        let Some((shared, _)) = self.picker_parts(id) else {
            return;
        };
        tokio::task::spawn_local(async move { shared.emit_rows() });
    }

    fn host(&self) -> BridgeHost {
        let platform = self.host.clone();
        BridgeHost {
            localizer: self.locale.current(),
            opener: Rc::new(move |url: &str| platform.open_url(url.to_string())),
            window: NoWindow,
        }
    }

    fn picker_start(self: &Rc<Self>, id: u64, listener: Arc<dyn PickerListener>) {
        let (shared, adder, ids) = {
            let mut pickers = self.pickers.borrow_mut();
            let Some(run) = pickers.get_mut(&id) else {
                return;
            };
            if run.started || run.shared.ended.load(Ordering::SeqCst) {
                return;
            }
            run.started = true;
            (
                run.shared.clone(),
                run.adder.clone(),
                std::mem::take(&mut run.refresh_ids),
            )
        };
        *shared.listener.lock().unwrap_or_else(|p| p.into_inner()) = Some(listener);
        let mut handles = Vec::new();
        if !ids.is_empty() {
            let (tx, rx) = futures::channel::mpsc::unbounded::<RefreshStep>();
            shared.listen(&shared.refresh_steps, rx);
            let host = self.host();
            let work = adder.refresh(ids, tx, &host);
            drop(host);
            handles.push(
                tokio::task::spawn_local(async move {
                    work.await;
                })
                .abort_handle(),
            );
            let pump_shared = shared.clone();
            handles.push(
                tokio::task::spawn_local(async move {
                    let steps = &pump_shared.refresh_steps;
                    while pump_shared.next_step(steps, apply_refresh).await {
                        pump_shared.emit_rows();
                    }
                })
                .abort_handle(),
            );
        }
        if let Some(run) = self.pickers.borrow_mut().get_mut(&id) {
            run.tasks.extend(handles);
        }
        self.picker_notify(id);
    }

    fn picker_confirm(self: &Rc<Self>, id: u64) {
        let Some((shared, adder)) = self.picker_parts(id) else {
            return;
        };
        if shared.ended.load(Ordering::SeqCst) {
            return;
        }
        // After a partial add, confirm closes with what was added.
        let held = shared
            .pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some(added) = held {
            shared.finish_done(added);
            self.end_picker(id);
            return;
        }
        {
            let mut pickers = self.pickers.borrow_mut();
            let Some(run) = pickers.get_mut(&id) else {
                return;
            };
            if run.adding {
                return;
            }
        }
        let ids = shared
            .model
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .begin_add();
        if ids.is_empty() {
            self.picker_notify(id);
            return;
        }
        let (tx, rx) = futures::channel::mpsc::unbounded::<AddStep>();
        shared.listen(&shared.add_steps, rx);
        let host = self.host();
        let called =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| adder.add(ids, tx, &host)));
        drop(host);
        let Ok(future) = called else {
            // The call itself panicked: the add failed before it began.
            self.picker_finished(
                id,
                &shared,
                Err(SignInError::Failed(sign_in::SignInText::interrupted())),
            );
            return;
        };
        let mut work = futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(future));
        let this = self.clone();
        let task = tokio::task::spawn_local(async move {
            let result = loop {
                tokio::select! {
                    biased;
                    result = &mut work => break result,
                    true = shared.next_step(&shared.add_steps, apply_add) => shared.emit_rows(),
                }
            };
            // A panic in the adder is a failed add, not a stuck picker.
            let result = result
                .unwrap_or_else(|_| Err(SignInError::Failed(sign_in::SignInText::interrupted())));
            shared.take_steps(&shared.add_steps, apply_add);
            shared.emit_rows();
            this.picker_finished(id, &shared, result);
        });
        if let Some(run) = self.pickers.borrow_mut().get_mut(&id) {
            run.adding = true;
            run.tasks.push(task.abort_handle());
        }
        self.picker_notify(id);
    }

    /// An add run ended: the desktop's `finished`, as callbacks.
    fn picker_finished(
        &self,
        id: u64,
        shared: &Arc<PickerShared>,
        result: Result<Vec<sign_in::Candidate>, SignInError>,
    ) {
        if let Some(run) = self.pickers.borrow_mut().get_mut(&id) {
            run.adding = false;
        }
        // Refresh steps the pump task has not applied yet still count.
        shared.take_steps(&shared.refresh_steps, apply_refresh);
        let l = shared.texts();
        match result {
            Ok(candidates) => {
                let ready: Vec<sign_in::Candidate> =
                    candidates.into_iter().filter(|c| c.ready).collect();
                let ids: Vec<String> = ready.iter().map(|c| c.key.id.0.to_string()).collect();
                let views: Vec<CandidateView> = ready
                    .into_iter()
                    .map(|c| CandidateView {
                        key: c.key.to_string(),
                        name: c.name,
                        ready: c.ready,
                    })
                    .collect();
                let unfinished = {
                    let mut model = shared.model.lock().unwrap_or_else(|p| p.into_inner());
                    model.finish_add(&ids);
                    model.has_unfinished()
                };
                if views.is_empty() {
                    let text = core_picker::nothing_added_text(&l);
                    shared.finish(|p| p.on_failed(text));
                    self.end_picker(id);
                } else if unfinished {
                    // Failed rows stay in view; confirm() closes with the rest.
                    *shared.pending.lock().unwrap_or_else(|p| p.into_inner()) = Some(views);
                    shared.emit_rows();
                } else {
                    shared.finish_done(views);
                    self.end_picker(id);
                }
            }
            Err(e) => {
                shared
                    .model
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .finish_add(&[]);
                let text = match e {
                    SignInError::Failed(text) => text,
                    SignInError::SwitchTo { reason, .. } => reason,
                }
                .resolve(&l);
                shared.finish(|p| p.on_failed(text));
                self.end_picker(id);
            }
        }
    }
}

fn apply_add(shared: &PickerShared, step: AddStep) {
    let mut model = shared.model.lock().unwrap_or_else(|p| p.into_inner());
    model.progress(&step.id, step.state);
    // A workspace already in the app was signed in again: a cancel reports it
    // like a refreshed one, so its session restarts.
    let known = model
        .workspaces()
        .iter()
        .any(|w| w.id == step.id && w.added);
    if let Some(key) = step.saved.filter(|_| known) {
        shared.add_refreshed(key.to_string());
    }
}

fn apply_refresh(shared: &PickerShared, step: RefreshStep) {
    let mut model = shared.model.lock().unwrap_or_else(|p| p.into_inner());
    match step.outcome {
        RefreshOutcome::Updated(key) => {
            model.refresh_updated(&step.id);
            shared.add_refreshed(key.to_string());
        }
        RefreshOutcome::NeedsUser => model.refresh_needs_user(&step.id),
        RefreshOutcome::Failed => model.refresh_failed(&step.id),
    }
}
