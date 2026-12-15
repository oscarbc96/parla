//! The sign-in bridge: drives the registered `sign_in::SignIn` providers for the
//! mobile apps. The apps render the form and forward input; URL building,
//! token parsing, validation and retry all stay in the providers.
//!
//! `SignIn` objects and `HostTask` futures are `!Send` (they hold `Rc`), so a
//! [`SignInService`] owns one bridge thread (a current-thread tokio runtime and
//! a `LocalSet`) where the providers are built and live. App calls become
//! commands to that thread; synchronous queries wait for a reply. A call made
//! from the bridge thread itself (a listener callback, `open_url`) is handled
//! inline, so it never waits for the thread it runs on. Network work runs on a
//! small multi-thread runtime the same thread owns.

use std::cell::RefCell;
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;

use futures::FutureExt;
use raw_window_handle::{HandleError, HasWindowHandle, WindowHandle};
use sign_in::{
    HostWindow, Keychain, KeychainError, LocalizerSource, RefreshOutcome, SignIn, SignInError,
    SignInHost, SignInResult, SignInText,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use zeroize::Zeroizing;

use crate::{ParlaError, localizer_for};

// ---------- platform traits implemented by the app ----------

/// What the app gives the bridge to reach the platform UI.
#[uniffi::export(with_foreign)]
pub trait PlatformHost: Send + Sync {
    /// Opens `url` in the user's browser. Fire and forget: the bridge never
    /// waits for it, so return quickly (post to the main thread). It may be
    /// called on the bridge thread.
    fn open_url(&self, url: String);
}

/// One keychain item: the account label and the secret payload.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct KeychainEntry {
    pub account: String,
    pub secret: Vec<u8>,
}

impl std::fmt::Debug for KeychainEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeychainEntry")
            .field("account", &self.account)
            .field("secret", &"<redacted>")
            .finish()
    }
}

/// Why a platform keychain call failed. Never carries a secret.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum KeychainFailure {
    /// The keychain or keystore is locked (the device is locked).
    #[error("keychain is locked")]
    Locked,
    /// The user or the system denied access.
    #[error("keychain access was denied")]
    Denied,
    #[error("{detail}")]
    Failed { detail: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for KeychainFailure {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        KeychainFailure::Failed { detail: e.reason }
    }
}

/// The app's secure storage (iOS Keychain, Android Keystore-backed store). One
/// entry per `url`. Called on a bridge thread, never the main thread.
///
/// Contract: `write` replaces an existing entry for `url` (upsert), and
/// `delete` of a missing entry is `Ok`. `read` of a missing entry is `Ok(None)`.
#[uniffi::export(with_foreign)]
pub trait PlatformKeychain: Send + Sync {
    fn read(&self, url: String) -> Result<Option<KeychainEntry>, KeychainFailure>;
    fn write(&self, url: String, account: String, secret: Vec<u8>) -> Result<(), KeychainFailure>;
    fn delete(&self, url: String) -> Result<(), KeychainFailure>;
}

/// [`PlatformKeychain`] as the neutral `sign_in::Keychain`.
#[derive(Clone)]
pub struct KeychainAdapter(Arc<dyn PlatformKeychain>);

impl KeychainAdapter {
    pub fn new(inner: Arc<dyn PlatformKeychain>) -> Self {
        Self(inner)
    }

    /// Writes `secret`, which stays in a zeroizing buffer until it is handed to
    /// the platform call.
    pub(crate) fn write_secret(
        &self,
        url: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<(), KeychainFailure> {
        let mut secret = Zeroizing::new(secret.to_vec());
        self.0.write(
            url.to_string(),
            account.to_string(),
            std::mem::take(&mut *secret),
        )
    }
}

/// A failure as the text `KeychainError` carries.
pub(crate) fn keychain_error(f: KeychainFailure) -> KeychainError {
    KeychainError(f.to_string())
}

impl sign_in::ImmediateKeychain for KeychainAdapter {}

impl Keychain for KeychainAdapter {
    async fn read(&self, url: &str) -> Result<Option<(String, Vec<u8>)>, KeychainError> {
        self.0
            .read(url.to_string())
            .map(|found| found.map(|e| (e.account, e.secret)))
            .map_err(keychain_error)
    }

    async fn write(&self, url: &str, account: &str, secret: &[u8]) -> Result<(), KeychainError> {
        self.write_secret(url, account, secret)
            .map_err(keychain_error)
    }

    async fn delete(&self, url: &str) -> Result<(), KeychainError> {
        self.0.delete(url.to_string()).map_err(keychain_error)
    }
}

// ---------- records and the listener ----------

/// What a sign-in field holds: it picks the keyboard and whether the field is
/// masked (only `Secret` is). Mirrors `sign_in::SignInFieldKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SignInFieldKind {
    Text,
    Url,
    Email,
    Secret,
}

impl From<sign_in::SignInFieldKind> for SignInFieldKind {
    fn from(k: sign_in::SignInFieldKind) -> Self {
        match k {
            sign_in::SignInFieldKind::Text => Self::Text,
            sign_in::SignInFieldKind::Url => Self::Url,
            sign_in::SignInFieldKind::Email => Self::Email,
            sign_in::SignInFieldKind::Secret => Self::Secret,
        }
    }
}

/// One input of a sign-in form, in the current language.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SignInFormField {
    pub id: String,
    pub label: String,
    /// Picks the keyboard; `Secret` is shown masked.
    pub kind: SignInFieldKind,
}

/// One entry of a provider's sign-in option list: the id to pass to
/// [`SignInService::start`] and its label in the core's current language.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SignInChoice {
    /// The option id, as `start(provider_id, option_id)` takes it.
    pub id: String,
    /// The option's name, resolved when [`SignInService::options`] is called.
    pub label: String,
}

/// What the app renders for one sign-in option, resolved in the core's current
/// language when [`SignInSession::form`] is called.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SignInForm {
    pub option_id: String,
    pub label: String,
    pub fields: Vec<SignInFormField>,
    /// Instructions above the fields.
    pub help: Option<String>,
    /// Numbered steps beside the form (where to find the credentials).
    pub steps: Vec<String>,
    pub warning: Option<String>,
    /// A web page with a step-by-step guide.
    pub guide_url: Option<String>,
    /// Text for a "Copy" button (a console snippet).
    pub copy: Option<String>,
}

/// A workspace a finished sign-in found.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CandidateView {
    /// `<provider>/<id>`, the workspace key.
    pub key: String,
    pub name: String,
    /// Credentials were verified and saved.
    pub ready: bool,
}

/// Receives the outcome of [`SignInSession::run`].
///
/// Callbacks arrive on a bridge thread, never the main thread, so apps hop to
/// the main thread before touching the UI, and a callback must not block on
/// the thread that calls `cancel()`. A run ends with exactly one terminal
/// callback (`on_done`, `on_switch` or `on_failed`); `on_progress` may come
/// before it. After `cancel()` returns, no callback fires and none is running;
/// a `cancel()` from inside a callback silences the callbacks after it.
/// Dropping the service mid-run ends its runs with no callback. A callback may
/// call back into the service (`start`, `form`, `field_status`, `run`,
/// `cancel`); those calls are handled inline. A callback that panics is
/// contained and never retried. Strings are resolved at call time (`form()`,
/// `field_status()`) or when the callback fires, so call `form()` again after
/// `ParlaCore::set_locale`.
#[uniffi::export(with_foreign)]
pub trait SignInListener: Send + Sync {
    /// A progress line (resolved text). A refreshed workspace
    /// (`RefreshOutcome::Updated`) reports nothing until S3 (the workspace
    /// picker) shows refreshes.
    fn on_progress(&self, text: String);
    /// Terminal: the sign-in found these workspaces.
    fn on_done(&self, candidates: Vec<CandidateView>);
    /// Terminal: this option cannot work here; show `reason` and open
    /// `option_id`.
    fn on_switch(&self, option_id: String, reason: String);
    /// Terminal: failed; `text` is safe to show and holds no secret.
    fn on_failed(&self, text: String);
}

// ---------- the bridge thread ----------

type Providers = Vec<(String, Rc<dyn SignIn>)>;

/// Builds the providers on the bridge thread, given the network runtime handle.
pub type ProviderFactory = Box<dyn FnOnce(tokio::runtime::Handle) -> Providers + Send>;

/// Silences one run's callbacks. Delivery holds `lock` while it calls the
/// listener; a `cancel()` from another thread takes the same lock, so once it
/// returns no callback is running or can start.
struct RunGate {
    lock: Mutex<()>,
    cancelled: AtomicBool,
}

impl RunGate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            lock: Mutex::new(()),
            cancelled: AtomicBool::new(false),
        })
    }

    /// Calls `f` unless cancelled, with the lock held. A panic in `f` is
    /// contained.
    fn deliver(&self, f: impl FnOnce()) {
        let _held = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        if !self.cancelled.load(Ordering::SeqCst) {
            let _ = catch_unwind(AssertUnwindSafe(f));
        }
    }

    /// Cancels. On the bridge thread (`on_bridge`, maybe inside a callback that
    /// holds the lock) it only sets the flag: deliveries happen on that thread
    /// alone, so none can be running elsewhere.
    fn cancel(&self, on_bridge: bool) {
        if on_bridge {
            self.cancelled.store(true, Ordering::SeqCst);
        } else {
            let _held = self.lock.lock().unwrap_or_else(|p| p.into_inner());
            self.cancelled.store(true, Ordering::SeqCst);
        }
    }
}

enum Command {
    Options {
        provider: String,
        reply: mpsc::Sender<Vec<SignInChoice>>,
    },
    Check {
        provider: String,
        option: String,
        reply: mpsc::Sender<bool>,
    },
    Form {
        provider: String,
        option: String,
        reply: mpsc::Sender<Option<SignInForm>>,
    },
    FieldStatus {
        provider: String,
        option: String,
        field: String,
        value: Zeroizing<String>,
        reply: mpsc::Sender<Option<String>>,
    },
    Run {
        id: u64,
        provider: String,
        option: String,
        values: HashMap<String, String>,
        listener: Arc<dyn SignInListener>,
        gate: Arc<RunGate>,
    },
    Cancel(u64),
}

thread_local! {
    /// The bridge of the current thread, set on a bridge thread only.
    static BRIDGE: RefCell<Option<Rc<Bridge>>> = const { RefCell::new(None) };
}

/// Owns the bridge thread; shared by every session it starts.
#[derive(uniffi::Object)]
pub struct SignInService {
    /// The shared locale code, read directly by `error_text` so it works even
    /// when the bridge thread is gone.
    locale: Arc<Mutex<String>>,
    tx: UnboundedSender<Command>,
    thread: ThreadId,
    next_run: AtomicU64,
}

impl SignInService {
    /// A service over `factory`'s providers. The real service passes the wired
    /// providers; tests pass fakes so nothing touches the network.
    #[doc(hidden)]
    pub fn with_providers(
        locale: Arc<Mutex<String>>,
        host: Arc<dyn PlatformHost>,
        factory: ProviderFactory,
    ) -> Result<Arc<Self>, ParlaError> {
        let (tx, rx) = unbounded_channel();
        let shared_locale = locale.clone();
        let thread = std::thread::Builder::new()
            .name("parla-sign-in".into())
            .spawn(move || bridge_thread(rx, locale, host, factory))
            .map_err(|e| ParlaError::Io {
                detail: format!("the sign-in thread did not start: {e}"),
            })?;
        Ok(Arc::new(Self {
            locale: shared_locale,
            tx,
            thread: thread.thread().id(),
            next_run: AtomicU64::new(1),
        }))
    }

    fn on_bridge_thread(&self) -> bool {
        std::thread::current().id() == self.thread
    }

    /// Hands `cmd` to the bridge thread, or runs it inline when called from it.
    /// False when the bridge is gone.
    fn dispatch(&self, cmd: Command) -> bool {
        if self.on_bridge_thread() {
            // Release the thread-local borrow before the command runs: it may
            // call back into the service.
            let bridge = BRIDGE.with(|b| b.borrow().clone());
            match bridge {
                Some(bridge) => {
                    bridge.handle_guarded(cmd);
                    true
                }
                None => false,
            }
        } else {
            self.tx.send(cmd).is_ok()
        }
    }

    /// A query: its reply, or `None` when the bridge is gone or the command
    /// panicked.
    fn ask<T>(&self, make: impl FnOnce(mpsc::Sender<T>) -> Command) -> Option<T> {
        let (reply, rx) = mpsc::channel();
        if !self.dispatch(make(reply)) {
            return None;
        }
        // Inline commands have answered already; others are answered by the
        // thread, or the sender is dropped.
        rx.recv().ok()
    }
}

fn bridge_gone() -> ParlaError {
    ParlaError::Io {
        detail: "the sign-in bridge is not running".into(),
    }
}

#[uniffi::export]
impl SignInService {
    /// The line to show for a failed `start` or any other sign-in call, in the
    /// core's current language: "This way of signing in is not available." for
    /// `InvalidInput`, "Sign-in was interrupted." for every other error. Works
    /// even when the bridge is not running.
    pub fn error_text(&self, error: ParlaError) -> String {
        let code = self
            .locale
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let l = localizer_for(&code);
        let text = match error {
            ParlaError::InvalidInput { .. } => SignInText::unavailable(),
            _ => SignInText::interrupted(),
        };
        text.resolve(&l)
    }

    /// The sign-in options of `provider_id`, in the provider's order (the first
    /// is the default), labelled in the core's current language. Call again
    /// after `set_locale`. Empty for an unknown provider or a bridge that is
    /// not running.
    pub fn options(&self, provider_id: String) -> Vec<SignInChoice> {
        self.ask(|reply| Command::Options {
            provider: provider_id,
            reply,
        })
        .unwrap_or_default()
    }

    /// Starts a session for `option_id` of `provider_id`. An unknown id is
    /// `ParlaError::InvalidInput`; a bridge that is not running is `Io`.
    pub fn start(
        self: Arc<Self>,
        provider_id: String,
        option_id: String,
    ) -> Result<Arc<SignInSession>, ParlaError> {
        let known = self
            .ask(|reply| Command::Check {
                provider: provider_id.clone(),
                option: option_id.clone(),
                reply,
            })
            .ok_or_else(bridge_gone)?;
        if !known {
            return Err(ParlaError::InvalidInput {
                detail: format!("unknown sign-in option {provider_id}/{option_id}"),
            });
        }
        Ok(Arc::new(SignInSession {
            service: self,
            provider: provider_id,
            option: option_id,
            current: Mutex::new(None),
        }))
    }
}

/// One option's form and run.
#[derive(uniffi::Object)]
pub struct SignInSession {
    service: Arc<SignInService>,
    provider: String,
    option: String,
    /// The active run: its id and the gate that silences its callbacks.
    current: Mutex<Option<(u64, Arc<RunGate>)>>,
}

impl SignInSession {
    fn stop(&self, run: Option<(u64, Arc<RunGate>)>) {
        if let Some((id, gate)) = run {
            gate.cancel(self.service.on_bridge_thread());
            self.service.dispatch(Command::Cancel(id));
        }
    }
}

#[uniffi::export]
impl SignInSession {
    /// The form in the core's current language. Call again after `set_locale`.
    /// An empty form comes back when the bridge is not running.
    pub fn form(&self) -> SignInForm {
        let (provider, option) = (self.provider.clone(), self.option.clone());
        self.service
            .ask(|reply| Command::Form {
                provider,
                option,
                reply,
            })
            .flatten()
            .unwrap_or_else(|| SignInForm {
                option_id: self.option.clone(),
                label: String::new(),
                fields: Vec::new(),
                help: None,
                steps: Vec::new(),
                warning: None,
                guide_url: None,
                copy: None,
            })
    }

    /// A short "looks right" line for `field_id` holding `value`, when it has
    /// the shape the provider expects. Never echoes the value.
    pub fn field_status(&self, field_id: String, value: String) -> Option<String> {
        let (provider, option) = (self.provider.clone(), self.option.clone());
        let value = Zeroizing::new(value);
        self.service
            .ask(|reply| Command::FieldStatus {
                provider,
                option,
                field: field_id,
                value,
                reply,
            })
            .flatten()
    }

    /// Runs the option with the typed `values` (field id to value). Returns at
    /// once; the outcome arrives on `listener`. A run still active is
    /// cancelled and goes silent first. If the bridge is not running, the
    /// listener gets one `on_failed` right away.
    pub fn run(&self, values: HashMap<String, String>, listener: Arc<dyn SignInListener>) {
        let id = self.service.next_run.fetch_add(1, Ordering::Relaxed);
        let gate = RunGate::new();
        let previous = self
            .current
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .replace((id, gate.clone()));
        self.stop(previous);
        let sent = self.service.dispatch(Command::Run {
            id,
            provider: self.provider.clone(),
            option: self.option.clone(),
            values,
            listener: listener.clone(),
            gate: gate.clone(),
        });
        if !sent {
            let text = SignInText::interrupted().resolve(&localizer_for("en"));
            gate.deliver(|| listener.on_failed(text));
        }
    }

    /// Stops the running task. When it returns, no callback is running and
    /// none fires afterwards. A no-op once the run has finished.
    pub fn cancel(&self) {
        let current = self
            .current
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        self.stop(current);
    }
}

// ---------- bridge-thread internals ----------

/// A host window that cannot show anything: the mobile apps own their UI.
struct NoWindow;

impl HasWindowHandle for NoWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        Err(HandleError::NotSupported)
    }
}

impl HostWindow for NoWindow {
    fn size(&self) -> (f32, f32) {
        (0.0, 0.0)
    }
}

struct BridgeHost {
    localizer: Arc<i18n::Localizer>,
    opener: Rc<dyn Fn(&str)>,
    window: NoWindow,
}

impl LocalizerSource for BridgeHost {
    fn localizer(&self) -> Arc<i18n::Localizer> {
        self.localizer.clone()
    }
}

impl SignInHost for BridgeHost {
    fn window(&self) -> &dyn HostWindow {
        &self.window
    }
    fn url_opener(&self) -> Rc<dyn Fn(&str)> {
        self.opener.clone()
    }
}

/// The localizer for the shared locale code, rebuilt only when the code changes.
struct Locale {
    code: Arc<Mutex<String>>,
    cached: RefCell<Option<(String, Arc<i18n::Localizer>)>>,
}

impl Locale {
    fn current(&self) -> Arc<i18n::Localizer> {
        let code = self.code.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let mut cached = self.cached.borrow_mut();
        match &*cached {
            Some((c, l)) if *c == code => l.clone(),
            _ => {
                let l = Arc::new(localizer_for(&code));
                *cached = Some((code, l.clone()));
                l
            }
        }
    }
}

/// The providers and run table. Its `RefCell`s are only borrowed for one
/// statement at a time, never across a provider or listener call, so a call
/// from a callback can re-enter.
struct Bridge {
    providers: Providers,
    locale: Locale,
    host: Arc<dyn PlatformHost>,
    running: RefCell<HashMap<u64, tokio::task::AbortHandle>>,
}

impl Bridge {
    fn provider(&self, id: &str) -> Option<&Rc<dyn SignIn>> {
        self.providers.iter().find(|(p, _)| p == id).map(|(_, s)| s)
    }

    fn options(&self, provider: &str) -> Vec<SignInChoice> {
        let Some(sign_in) = self.provider(provider) else {
            return Vec::new();
        };
        let l = self.locale.current();
        sign_in
            .options()
            .into_iter()
            .map(|o| SignInChoice {
                id: o.id,
                label: o.label.resolve(&l),
            })
            .collect()
    }

    fn form(&self, provider: &str, option: &str) -> Option<SignInForm> {
        let sign_in = self.provider(provider)?;
        let l = self.locale.current();
        let o = sign_in.options().into_iter().find(|o| o.id == option)?;
        Some(SignInForm {
            option_id: o.id,
            label: o.label.resolve(&l),
            fields: o
                .fields
                .iter()
                .map(|f| SignInFormField {
                    id: f.id.clone(),
                    label: f.label.resolve(&l),
                    kind: f.kind.into(),
                })
                .collect(),
            help: o.help.map(|h| h.resolve(&l)),
            steps: sign_in
                .option_steps(option)
                .iter()
                .map(|s| s.resolve(&l))
                .collect(),
            warning: sign_in.option_warning(option).map(|w| w.resolve(&l)),
            guide_url: sign_in.option_guide(option),
            copy: o.copy,
        })
    }

    /// Handles `cmd`; a panic is contained (a query's reply sender is dropped,
    /// so its caller gets `None`) and the bridge goes on.
    fn handle_guarded(self: &Rc<Self>, cmd: Command) {
        let _ = catch_unwind(AssertUnwindSafe(|| self.handle(cmd)));
    }

    fn handle(self: &Rc<Self>, cmd: Command) {
        match cmd {
            Command::Options { provider, reply } => {
                let _ = reply.send(self.options(&provider));
            }
            Command::Check {
                provider,
                option,
                reply,
            } => {
                let known = self
                    .provider(&provider)
                    .is_some_and(|s| s.options().iter().any(|o| o.id == option));
                let _ = reply.send(known);
            }
            Command::Form {
                provider,
                option,
                reply,
            } => {
                let _ = reply.send(self.form(&provider, &option));
            }
            Command::FieldStatus {
                provider,
                option,
                field,
                value,
                reply,
            } => {
                let l = self.locale.current();
                let status = self
                    .provider(&provider)
                    .and_then(|s| s.field_status(&option, &field, &value))
                    .map(|t| t.resolve(&l));
                let _ = reply.send(status);
            }
            Command::Run {
                id,
                provider,
                option,
                values,
                listener,
                gate,
            } => self.run(id, provider, option, values, listener, gate),
            Command::Cancel(id) => {
                let task = self.running.borrow_mut().remove(&id);
                if let Some(task) = task {
                    task.abort();
                }
            }
        }
    }

    fn run(
        self: &Rc<Self>,
        id: u64,
        provider: String,
        option: String,
        values: HashMap<String, String>,
        listener: Arc<dyn SignInListener>,
        gate: Arc<RunGate>,
    ) {
        let this = self.clone();
        // The provider is started inside the task, so a panic in it is caught
        // with the rest of the run's body.
        let handle = tokio::task::spawn_local(async move {
            let terminal_sent = std::cell::Cell::new(false);
            let body = AssertUnwindSafe(this.drive(
                &provider,
                &option,
                values,
                &listener,
                &gate,
                &terminal_sent,
            ))
            .catch_unwind()
            .await;
            if body.is_err() && !terminal_sent.get() {
                let text = SignInText::interrupted().resolve(&this.locale.current());
                gate.deliver(|| listener.on_failed(text));
            }
            let finished = this.running.borrow_mut().remove(&id);
            drop(finished);
        });
        self.running.borrow_mut().insert(id, handle.abort_handle());
    }

    /// Runs the option and reports to `listener` through `gate`: progress as it
    /// comes, then exactly one terminal callback.
    async fn drive(
        &self,
        provider: &str,
        option: &str,
        values: HashMap<String, String>,
        listener: &Arc<dyn SignInListener>,
        gate: &RunGate,
        terminal_sent: &std::cell::Cell<bool>,
    ) {
        let Some(sign_in) = self.provider(provider).cloned() else {
            let text = SignInText::interrupted().resolve(&self.locale.current());
            terminal_sent.set(true);
            gate.deliver(|| listener.on_failed(text));
            return;
        };
        let platform = self.host.clone();
        let host = BridgeHost {
            localizer: self.locale.current(),
            opener: Rc::new(move |url: &str| platform.open_url(url.to_string())),
            window: NoWindow,
        };
        let (progress_tx, mut progress_rx) = futures::channel::mpsc::unbounded();
        // The values move into the provider; nothing of them stays here.
        let mut values: Vec<(String, String)> = values.into_iter().collect();
        values.sort();
        let mut task = sign_in.run(option, values, progress_tx, &host);
        drop(host);
        let report = |step: sign_in::RefreshStep| {
            if let Some(text) = progress_text(&step.outcome) {
                let text = text.resolve(&self.locale.current());
                gate.deliver(|| listener.on_progress(text));
            }
        };
        let result = loop {
            tokio::select! {
                biased;
                result = &mut task => break result,
                Some(step) = futures::StreamExt::next(&mut progress_rx) => report(step),
            }
        };
        // Progress sent right before the result still comes first.
        while let Ok(step) = progress_rx.try_recv() {
            report(step);
        }
        let l = self.locale.current();
        match result {
            // `Restart` carries saved, ready workspaces: the same as `Workspaces`.
            // Only verified workspaces are offered; a run that verified none fails.
            Ok(SignInResult::Workspaces(found) | SignInResult::Restart(found)) => {
                match sign_in::ready_candidates(found) {
                    Err(text) => {
                        let text = text.resolve(&l);
                        terminal_sent.set(true);
                        gate.deliver(|| listener.on_failed(text));
                    }
                    Ok(ready) => {
                        let views: Vec<CandidateView> = ready
                            .into_iter()
                            .map(|c| CandidateView {
                                key: c.key.to_string(),
                                name: c.name,
                                ready: c.ready,
                            })
                            .collect();
                        terminal_sent.set(true);
                        gate.deliver(|| listener.on_done(views));
                    }
                }
            }
            Ok(SignInResult::Pick(_)) => {
                // The S2 options never return a picker session; S3 (workspace
                // picker) will handle it. Until then it ends the run as a
                // generic interruption.
                let text = SignInText::interrupted().resolve(&l);
                terminal_sent.set(true);
                gate.deliver(|| listener.on_failed(text));
            }
            Err(SignInError::SwitchTo { option, reason }) => {
                let reason = reason.resolve(&l);
                terminal_sent.set(true);
                gate.deliver(|| listener.on_switch(option, reason));
            }
            Err(SignInError::Failed(text)) => {
                let text = text.resolve(&l);
                terminal_sent.set(true);
                gate.deliver(|| listener.on_failed(text));
            }
        }
    }
}

/// The text of a refresh step, when it has one. A refreshed workspace
/// (`Updated`) is left unreported until S3 (the workspace picker) shows it.
fn progress_text(outcome: &RefreshOutcome) -> Option<SignInText> {
    match outcome {
        RefreshOutcome::Updated(_) => None,
        RefreshOutcome::NeedsUser => Some(SignInText::expired()),
        RefreshOutcome::Failed => Some(SignInText::interrupted()),
    }
}

fn bridge_thread(
    mut rx: UnboundedReceiver<Command>,
    locale: Arc<Mutex<String>>,
    host: Arc<dyn PlatformHost>,
    factory: ProviderFactory,
) {
    // Network work for the providers: a small multi-thread runtime.
    let Ok(net) = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("parla-sign-in-net")
        .enable_all()
        .build()
    else {
        return;
    };
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    let local = tokio::task::LocalSet::new();
    let bridge = Rc::new(Bridge {
        providers: factory(net.handle().clone()),
        locale: Locale {
            code: locale,
            cached: RefCell::new(None),
        },
        host,
        running: RefCell::new(HashMap::new()),
    });
    BRIDGE.with(|b| *b.borrow_mut() = Some(bridge.clone()));
    local.block_on(&rt, async move {
        while let Some(cmd) = rx.recv().await {
            bridge.handle_guarded(cmd);
        }
    });
    // Runs still going end here with no callback: their tasks are dropped.
    drop(local);
    BRIDGE.with(|b| *b.borrow_mut() = None);
    net.shutdown_background();
}
