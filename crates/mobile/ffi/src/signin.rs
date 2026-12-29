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
use settings::WorkspaceKey;
use sign_in::{
    HostWindow, Keychain, KeychainError, LocalizerSource, RefreshOutcome, RefreshStep, SignIn,
    SignInError, SignInHost, SignInResult, SignInText,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use zeroize::Zeroizing;

mod picker;

pub use picker::{AddStateView, PickerListener, WorkspacePicker, WorkspaceRowView};

use crate::web::{CookiesResult, EvalResult, SignInWebView, WebFailure};
use crate::{ParlaError, localizer_for};
use sign_in::{CookieSnapshot, WebHandle, WebPolicy, WebSignIn, WebViewSetup};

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
    /// The entry is there and can never be read again: its bytes are broken or
    /// the key that sealed it is gone. A new sign-in may replace it, so an app
    /// reports it only for that, never for a store it could not open.
    #[error("the stored entry is damaged")]
    Damaged,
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

/// A failure as a `KeychainError`: the text, or that the entry is damaged.
pub(crate) fn keychain_error(f: KeychainFailure) -> KeychainError {
    match f {
        KeychainFailure::Damaged => KeychainError::Damaged,
        other => KeychainError::Failed(other.to_string()),
    }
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
    /// A web option: start it with [`SignInService::start_web`], not `start`.
    /// Only listed when the core was built with `web_view` true. Defaults to
    /// `false` where the bindings construct the record.
    #[uniffi(default = false)]
    pub web: bool,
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

/// The sign-in page is on another host than the address the user typed. The app
/// names `host` whole (never shortened) and offers Continue and Cancel.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostConfirmView {
    /// The host the user typed.
    pub typed: String,
    /// The host the browser opens after [`SignInSession::accept_host`].
    pub host: String,
}

/// Receives the outcome of [`SignInSession::run`].
///
/// Callbacks arrive on a bridge thread, never the main thread, so apps hop to
/// the main thread before touching the UI. The one exception is a refused
/// `run()` (a web session runs once): its `on_failed` arrives on the thread
/// that called `run()`, which may be the main thread. A callback must not block on
/// the thread that calls `cancel()`. A run ends with exactly one terminal
/// callback (`on_done`, `on_pick`, `on_switch` or `on_failed`); `on_progress` and
/// `on_confirm_host` may come before it. After `cancel()` returns, no callback fires and none is running;
/// a `cancel()` from inside a callback silences the callbacks after it.
/// Dropping the service mid-run ends its runs with no callback. A callback may
/// call back into the service (`start`, `form`, `field_status`, `run`,
/// `accept_host`, `cancel`); those calls are handled inline. A callback that panics is
/// contained and never retried. Strings are resolved at call time (`form()`,
/// `field_status()`) or when the callback fires, so call `form()` again after
/// `ParlaCore::set_locale`.
#[uniffi::export(with_foreign)]
pub trait SignInListener: Send + Sync {
    /// A progress line (resolved text). A refreshed workspace
    /// (`RefreshOutcome::Updated`) reports nothing here: it is in `on_done`, or
    /// in `SignInSession::take_refreshed` after a cancel, and the workspace
    /// picker (`on_pick`) shows refreshes as row text and in `refreshed`.
    fn on_progress(&self, text: String);
    /// The sign-in page is on another host than the typed address. Nothing has
    /// opened and the run waits: name `confirm.host`, then call
    /// `accept_host(confirm.host)` when the user continues or `cancel()` when
    /// they do not. Nothing opens without that call.
    fn on_confirm_host(&self, confirm: HostConfirmView);
    /// Terminal: the sign-in found these workspaces.
    fn on_done(&self, candidates: Vec<CandidateView>);
    /// Terminal: the sign-in found several workspaces to choose from. The
    /// `picker` is the next screen: it owns whatever the sign-in still needs
    /// (for a web session, the web view, hidden when this fires) until its own
    /// terminal callback or `cancel()`. Call `picker.start(..)` to begin. After
    /// this the session's `cancel()` or drop no longer ends the web view. For a
    /// web session the app keeps the `SignInService` and the `SignInSession`
    /// alive and keeps routing the view's events (`should_load`,
    /// `page_loaded`, `script_message`, `web_closed`) to that session until the
    /// picker ends. If the bridge ends first (the service was dropped), the
    /// picker fails once with `on_failed`.
    fn on_pick(&self, picker: Arc<WorkspacePicker>);
    /// Terminal: this option cannot work here; show `reason` and open
    /// `option_id`.
    fn on_switch(&self, option_id: String, reason: String);
    /// Terminal: failed; `text` is safe to show and holds no secret.
    fn on_failed(&self, text: String);
}

// ---------- the bridge thread ----------

/// One registered provider: its sign-in and, when it can sign in through a web
/// view, its neutral web sign-in.
pub struct ProviderEntry {
    pub id: String,
    pub sign_in: Rc<dyn SignIn>,
    pub web: Option<Rc<dyn WebSignIn>>,
}

impl ProviderEntry {
    pub fn new(id: impl Into<String>, sign_in: Rc<dyn SignIn>) -> Self {
        Self {
            id: id.into(),
            sign_in,
            web: None,
        }
    }

    pub fn with_web(mut self, web: Rc<dyn WebSignIn>) -> Self {
        self.web = Some(web);
        self
    }
}

impl From<(String, Rc<dyn SignIn>)> for ProviderEntry {
    fn from((id, sign_in): (String, Rc<dyn SignIn>)) -> Self {
        Self::new(id, sign_in)
    }
}

type Providers = Vec<ProviderEntry>;

/// Builds the providers on the bridge thread, given the network runtime handle.
pub type ProviderFactory = Box<dyn FnOnce(tokio::runtime::Handle) -> Providers + Send>;

/// Silences one run's callbacks. Delivery holds `lock` while it calls the
/// listener; a `cancel()` from another thread takes the same lock, so once it
/// returns no callback is running or can start.
pub(crate) struct RunGate {
    lock: Mutex<()>,
    cancelled: AtomicBool,
    /// The host the run asked about and waits for. Not under `lock`, so a
    /// callback may answer it.
    host: Mutex<Option<(String, tokio::sync::oneshot::Sender<()>)>>,
    /// Not held while a callback runs.
    reports: Mutex<Reports>,
}

/// What a run reported. One lock for both, so a step taken from the stream is
/// always in `saved` when a `cancel()` on another thread looks.
#[derive(Default)]
struct Reports {
    steps: Option<futures::channel::mpsc::UnboundedReceiver<RefreshStep>>,
    /// Workspaces the run saved and the app was not told about yet.
    saved: Vec<WorkspaceKey>,
}

impl Reports {
    fn record(&mut self, step: &RefreshStep) {
        if let RefreshOutcome::Updated(key) = &step.outcome
            && !self.saved.contains(key)
        {
            self.saved.push(key.clone());
        }
    }

    /// Takes the last steps; no more can be sent.
    fn stop(&mut self) -> Vec<RefreshStep> {
        let last = self.steps.take().map(|mut s| sign_in::stop_steps(&mut s));
        let last = last.unwrap_or_default();
        for step in &last {
            self.record(step);
        }
        last
    }
}

impl RunGate {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            lock: Mutex::new(()),
            cancelled: AtomicBool::new(false),
            host: Mutex::new(None),
            reports: Mutex::new(Reports::default()),
        })
    }

    fn reports(&self) -> std::sync::MutexGuard<'_, Reports> {
        self.reports.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Takes the run's steps from here on. A run cancelled before takes none.
    fn listen(&self, steps: futures::channel::mpsc::UnboundedReceiver<RefreshStep>) {
        let mut reports = self.reports();
        if !self.is_cancelled() {
            reports.steps = Some(steps);
        }
    }

    /// The next step, already recorded; `None` once no more can come.
    async fn next_step(&self) -> Option<RefreshStep> {
        std::future::poll_fn(|cx| {
            let mut reports = self.reports();
            let Some(steps) = reports.steps.as_mut() else {
                return std::task::Poll::Ready(None);
            };
            let next = futures::StreamExt::poll_next_unpin(steps, cx);
            if let std::task::Poll::Ready(Some(step)) = &next {
                reports.record(step);
            }
            next
        })
        .await
    }

    /// Ends the run's reports (the rule of [`sign_in::WorkspaceAdder`]).
    fn stop_steps(&self) -> Vec<RefreshStep> {
        self.reports().stop()
    }

    /// The app hears of what was saved from the run's own result.
    fn told(&self) {
        self.reports().saved.clear();
    }

    /// Starts waiting for [`accept_host`](Self::accept_host) on `host`. The
    /// receiver fails when the answer can no longer come.
    fn ask_host(&self, host: &str) -> tokio::sync::oneshot::Receiver<()> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        *self.host.lock().unwrap_or_else(|p| p.into_inner()) = Some((host.to_string(), tx));
        rx
    }

    /// Continues the run when it waits on exactly `host`; else does nothing.
    fn accept_host(&self, host: &str) {
        let waiting = self
            .host
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take_if(|(asked, _)| asked == host);
        if let Some((_, answer)) = waiting {
            let _ = answer.send(());
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Calls `f` unless cancelled, with the lock held. A panic in `f` is
    /// contained.
    pub(crate) fn deliver(&self, f: impl FnOnce()) {
        let _held = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        if !self.cancelled.load(Ordering::SeqCst) {
            let _ = catch_unwind(AssertUnwindSafe(f));
        }
    }

    /// Cancels. On the bridge thread (`on_bridge`, maybe inside a callback that
    /// holds the lock) it only sets the flag: deliveries happen on that thread
    /// alone, so none can be running elsewhere.
    pub(crate) fn cancel(&self, on_bridge: bool) {
        if on_bridge {
            self.cancelled.store(true, Ordering::SeqCst);
        } else {
            let _held = self.lock.lock().unwrap_or_else(|p| p.into_inner());
            self.cancelled.store(true, Ordering::SeqCst);
        }
    }
}

/// Sends commands to the bridge thread from any thread without keeping it
/// alive (a weak sender: the thread ends when the service is dropped).
#[derive(Clone)]
struct Link {
    tx: tokio::sync::mpsc::WeakUnboundedSender<Command>,
    thread: ThreadId,
}

impl Link {
    fn on_bridge_thread(&self) -> bool {
        std::thread::current().id() == self.thread
    }

    /// Hands `cmd` to the bridge thread's queue; false when the bridge is gone.
    /// It never runs inline, not even on the bridge thread: a command issued
    /// from inside a callback (which holds the delivery lock) may itself
    /// deliver one, and during shutdown there is no runtime to run it on.
    fn dispatch_later(&self, cmd: Command) -> bool {
        self.tx.upgrade().is_some_and(|tx| tx.send(cmd).is_ok())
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
        reply: mpsc::Sender<OptionKind>,
    },
    WebParts {
        provider: String,
        reply: mpsc::Sender<Option<WebParts>>,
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
    RunWeb {
        id: u64,
        provider: String,
        option: String,
        listener: Arc<dyn SignInListener>,
        gate: Arc<RunGate>,
        web: WebRun,
    },
    Cancel(u64),
    /// A call on an open workspace picker.
    Picker {
        id: u64,
        cmd: picker::PickerCmd,
    },
}

/// What an option id is for a provider.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OptionKind {
    Unknown,
    Plain,
    Web,
}

/// What `start_web` takes from the bridge thread.
struct WebParts {
    policy: Arc<dyn WebPolicy>,
    setup: WebViewSetup,
    urls: UnboundedReceiverOf,
}

type UnboundedReceiverOf = futures::channel::mpsc::UnboundedReceiver<String>;

/// What a web run takes along.
struct WebRun {
    shared: Arc<WebShared>,
    policy: Arc<dyn WebPolicy>,
    urls: UnboundedReceiverOf,
}

/// The state of one web sign-in shared by the session (any thread) and the run
/// (bridge thread). Its `Drop` tears the view down, so a dropped session or a
/// dropped run never leaves it alive.
struct WebShared {
    web: Arc<dyn SignInWebView>,
    torn: AtomicBool,
    /// A workspace picker owns the view: the sign-in run ending or its session
    /// being cancelled no longer tears it down (the picker does).
    handed_off: AtomicBool,
    closed: AtomicBool,
    closed_signal: tokio::sync::Notify,
    /// The https origins a per-URL cookie store is asked about.
    origins: Mutex<Origins>,
}

/// At most this many distinct origins are tracked for the cookie read; later
/// ones are ignored (the set never grows past it).
const MAX_COOKIE_ORIGINS: usize = 32;

/// The distinct https origins of a web session, in first-seen order, capped at
/// [`MAX_COOKIE_ORIGINS`]. Keyed by origin, never by full URL (a URL can carry
/// a one-time login link).
#[derive(Default)]
struct Origins(Vec<String>);

impl Origins {
    /// Adds the origin of `url` when it is https, new and there is room.
    fn insert_url(&mut self, url: &str) {
        let Some(origin) = origin_of(url).filter(|o| o.starts_with("https://")) else {
            return;
        };
        if self.0.len() < MAX_COOKIE_ORIGINS && !self.0.contains(&origin) {
            self.0.push(origin);
        }
    }
}

impl WebShared {
    fn new(web: Arc<dyn SignInWebView>, message_origins: &[String]) -> Self {
        let mut origins = Origins::default();
        for o in message_origins {
            origins.insert_url(o);
        }
        Self {
            web,
            torn: AtomicBool::new(false),
            handed_off: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            closed_signal: tokio::sync::Notify::new(),
            origins: Mutex::new(origins),
        }
    }

    fn cookie_origins(&self) -> Vec<String> {
        self.origins
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .0
            .clone()
    }

    /// Calls the view's `done` once; later calls do nothing.
    fn teardown(&self) {
        if !self.torn.swap(true, Ordering::SeqCst) {
            let _ = catch_unwind(AssertUnwindSafe(|| self.web.done()));
        }
    }

    /// Tears the view down unless a picker owns it.
    fn teardown_unless_handed_off(&self) {
        if !self.handed_off.load(Ordering::SeqCst) {
            self.teardown();
        }
    }

    fn is_torn(&self) -> bool {
        self.torn.load(Ordering::SeqCst)
    }
}

impl Drop for WebShared {
    fn drop(&mut self) {
        self.teardown();
    }
}

/// Tears the view down when the run's task ends or is dropped.
struct TeardownGuard(Arc<WebShared>);

impl Drop for TeardownGuard {
    fn drop(&mut self) {
        self.0.teardown_unless_handed_off();
    }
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
        Self::with_providers_web(locale, host, factory, false)
    }

    /// [`Self::with_providers`] with the web options listed when `web_view`.
    #[doc(hidden)]
    pub fn with_providers_web(
        locale: Arc<Mutex<String>>,
        host: Arc<dyn PlatformHost>,
        factory: ProviderFactory,
        web_view: bool,
    ) -> Result<Arc<Self>, ParlaError> {
        let (tx, rx) = unbounded_channel();
        let shared_locale = locale.clone();
        let weak_tx = tx.downgrade();
        let thread = std::thread::Builder::new()
            .name("parla-sign-in".into())
            .spawn(move || bridge_thread(rx, weak_tx, locale, host, factory, web_view))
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
    ///
    /// Blocks on round trips to the bridge thread: call it off the main thread.
    pub fn start(
        self: Arc<Self>,
        provider_id: String,
        option_id: String,
    ) -> Result<Arc<SignInSession>, ParlaError> {
        let kind = self.check(&provider_id, &option_id)?;
        if kind != OptionKind::Plain {
            return Err(ParlaError::InvalidInput {
                detail: format!("unknown sign-in option {provider_id}/{option_id}"),
            });
        }
        Ok(Arc::new(SignInSession {
            service: self,
            provider: provider_id,
            option: option_id,
            current: Mutex::new(None),
            saved: Mutex::new(Vec::new()),
            web: None,
        }))
    }

    /// Starts a session for the web option `option_id` of `provider_id`, driving
    /// `web`. Read `web_setup()` before building the view, forward its
    /// navigation events to the session, then call `run`. A non-web option, an
    /// unknown id or a core built without `web_view` is `InvalidInput`.
    ///
    /// Blocks on round trips to the bridge thread: call it off the main thread.
    pub fn start_web(
        self: Arc<Self>,
        provider_id: String,
        option_id: String,
        web: Arc<dyn SignInWebView>,
    ) -> Result<Arc<SignInSession>, ParlaError> {
        let kind = self.check(&provider_id, &option_id)?;
        let invalid = || ParlaError::InvalidInput {
            detail: format!("not a web sign-in option {provider_id}/{option_id}"),
        };
        if kind != OptionKind::Web {
            return Err(invalid());
        }
        let parts = self
            .ask(|reply| Command::WebParts {
                provider: provider_id.clone(),
                reply,
            })
            .ok_or_else(bridge_gone)?
            .ok_or_else(invalid)?;
        let allowed = parts
            .setup
            .allowed_message_origins
            .iter()
            .filter_map(|o| origin_of(o))
            .collect();
        let shared = Arc::new(WebShared::new(web, &parts.setup.allowed_message_origins));
        Ok(Arc::new(SignInSession {
            service: self,
            provider: provider_id,
            option: option_id,
            current: Mutex::new(None),
            saved: Mutex::new(Vec::new()),
            web: Some(WebSession {
                shared,
                policy: parts.policy,
                setup: parts.setup,
                allowed,
                urls: Mutex::new(Some(parts.urls)),
            }),
        }))
    }
}

impl SignInService {
    fn check(&self, provider: &str, option: &str) -> Result<OptionKind, ParlaError> {
        self.ask(|reply| Command::Check {
            provider: provider.to_string(),
            option: option.to_string(),
            reply,
        })
        .ok_or_else(bridge_gone)
    }
}

/// The origin (`scheme://host[:port]`) of `url`; `None` for an unparsable URL
/// or an opaque origin.
fn origin_of(url: &str) -> Option<String> {
    let origin = url::Url::parse(url).ok()?.origin();
    origin.is_tuple().then(|| origin.ascii_serialization())
}

/// Adds the keys that `all` does not hold yet.
fn add_new(all: &mut Vec<String>, keys: Vec<WorkspaceKey>) {
    for key in keys {
        let key = key.to_string();
        if !all.contains(&key) {
            all.push(key);
        }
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
    /// Workspaces that cancelled runs had already saved.
    saved: Mutex<Vec<String>>,
    /// The web view this session drives, for a web option.
    web: Option<WebSession>,
}

/// The web side of a session.
struct WebSession {
    shared: Arc<WebShared>,
    policy: Arc<dyn WebPolicy>,
    setup: WebViewSetup,
    /// `allowed_message_origins`, normalised.
    allowed: Vec<String>,
    /// The URL queue the run takes when it starts.
    urls: Mutex<Option<UnboundedReceiverOf>>,
}

impl SignInSession {
    fn stop(&self, run: Option<(u64, Arc<RunGate>)>) {
        if let Some((id, gate)) = run {
            gate.cancel(self.service.on_bridge_thread());
            // What was reported counts; what the provider stores from now on is
            // undone.
            let saved = {
                let mut reports = gate.reports();
                reports.stop();
                std::mem::take(&mut reports.saved)
            };
            add_new(
                &mut self.saved.lock().unwrap_or_else(|p| p.into_inner()),
                saved,
            );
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
        // A web session runs once (its URL queue is taken by the run): refuse a
        // second run before stopping the first, which goes on untouched.
        let web_urls = match &self.web {
            None => None,
            Some(web) => {
                let urls = web
                    .urls
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .take()
                    .filter(|_| !web.shared.is_torn());
                if urls.is_none() {
                    let code = self
                        .service
                        .locale
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .clone();
                    let text = SignInText::interrupted().resolve(&localizer_for(&code));
                    gate.deliver(|| listener.on_failed(text));
                    return;
                }
                urls
            }
        };
        let previous = self
            .current
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .replace((id, gate.clone()));
        self.stop(previous);
        let cmd = match (&self.web, web_urls) {
            (Some(web), Some(urls)) => Some(Command::RunWeb {
                id,
                provider: self.provider.clone(),
                option: self.option.clone(),
                listener: listener.clone(),
                gate: gate.clone(),
                web: WebRun {
                    shared: web.shared.clone(),
                    policy: web.policy.clone(),
                    urls,
                },
            }),
            _ => Some(Command::Run {
                id,
                provider: self.provider.clone(),
                option: self.option.clone(),
                values,
                listener: listener.clone(),
                gate: gate.clone(),
            }),
        };
        let sent = cmd.is_some_and(|cmd| self.service.dispatch(cmd));
        if !sent {
            let text = SignInText::interrupted().resolve(&localizer_for("en"));
            gate.deliver(|| listener.on_failed(text));
        }
    }

    /// The user agreed to sign in on `host`, the one `on_confirm_host` named:
    /// the run goes on and opens the browser. Does nothing unless the run waits
    /// on exactly that host, so a late or repeated tap accepts nothing else.
    pub fn accept_host(&self, host: String) {
        let gate = self
            .current
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|(_, gate)| gate.clone());
        if let Some(gate) = gate {
            gate.accept_host(&host);
        }
    }

    /// Stops the running task. When it returns, no callback is running and
    /// none fires afterwards. A no-op once the run has finished. A workspace
    /// the run saved before is in [`take_refreshed`](Self::take_refreshed); one
    /// still being saved then keeps its old sign-in.
    pub fn cancel(&self) {
        let current = self
            .current
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        self.stop(current);
        if let Some(web) = &self.web {
            web.shared.teardown_unless_handed_off();
        }
    }

    /// Workspaces (`<provider>/<id>`) that cancelled runs of this session had
    /// already saved, without a callback: ask after `cancel()` and restart them.
    /// Complete once `cancel()` returned; each one is returned once.
    pub fn take_refreshed(&self) -> Vec<String> {
        std::mem::take(&mut *self.saved.lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// Whether `run` can still start this session. A web session runs once:
    /// `false` once its run was taken or it was torn down (the app opens a new
    /// session then). Always `true` for a plain session.
    pub fn can_run(&self) -> bool {
        self.web.as_ref().is_none_or(|w| {
            !w.shared.is_torn() && w.urls.lock().unwrap_or_else(|p| p.into_inner()).is_some()
        })
    }

    /// How to build the web view of a web session; read it before the view
    /// exists. `None` for a session that is not a web session.
    pub fn web_setup(&self) -> Option<WebViewSetup> {
        self.web.as_ref().map(|w| w.setup.clone())
    }

    /// Whether the view may load `url`. Synchronous and non-blocking; `false`
    /// after the sign-in ended. `is_main_frame` says whether the navigation is
    /// the top frame's: a subframe navigation (a third-party iframe) is always
    /// allowed and never reaches the policy, so it is neither reported to the
    /// capture nor opened in the browser. The app does not filter.
    pub fn should_load(&self, url: String, is_main_frame: bool) -> bool {
        self.live_web()
            .is_some_and(|w| !is_main_frame || w.policy.should_load(&url))
    }

    /// The page asked for a new window onto `url`. The view never opens one.
    /// Returns `true` when the app should load `url` in the current view now
    /// (the app calls its own load, as for any navigation it initiates; the
    /// URL is already vetted and is not passed through `should_load` again).
    /// `false` when the core handled it (opened in the browser, handed off) or
    /// ignored it. An open the user did not start (`user_gesture` false), and
    /// an empty or `about:` URL (blank, srcdoc, ...), are ignored without reaching the policy.
    pub fn new_window(&self, url: String, user_gesture: bool) -> bool {
        let blank = {
            let u = url.trim();
            u.is_empty() || u.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("about:"))
        };
        if !user_gesture || blank {
            return false;
        }
        self.live_web().is_some_and(|w| w.policy.new_window(&url))
    }

    /// A page finished loading at `url`. The core remembers the origin of an
    /// https URL (at most 32 distinct origins) for `CookiesResult::urls`.
    pub fn page_loaded(&self, url: String) {
        if let Some(w) = self.live_web() {
            w.shared
                .origins
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert_url(&url);
            w.policy.page_loaded(&url);
        }
    }

    /// A script message posted by the frame at `frame_url`. The core drops it
    /// unless that frame's origin is in `allowed_message_origins`.
    pub fn script_message(&self, frame_url: String, body: String) {
        let body = Zeroizing::new(body);
        let Some(w) = self.live_web() else { return };
        let allowed = origin_of(&frame_url).is_some_and(|o| w.allowed.contains(&o));
        if allowed {
            w.policy.script_message(&frame_url, &body);
        }
    }

    /// The user closed the view. Ends the run as a failure; a no-op once the
    /// sign-in ended. (To abandon the sign-in without a callback, call
    /// `cancel`.)
    pub fn web_closed(&self) {
        if let Some(w) = self.live_web() {
            w.shared.closed.store(true, Ordering::SeqCst);
            w.shared.closed_signal.notify_one();
        }
    }
}

impl Drop for SignInSession {
    /// A web session that goes away stops its run (no callbacks) and tears the
    /// view down, so a view never outlives the session that drives it.
    fn drop(&mut self) {
        if self.web.is_some() {
            self.cancel();
        }
    }
}

impl SignInSession {
    /// The web side, unless torn down.
    fn live_web(&self) -> Option<&WebSession> {
        self.web.as_ref().filter(|w| !w.shared.is_torn())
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

/// A host with no window that opens nothing, for unit tests.
#[cfg(test)]
pub(crate) fn test_host(localizer: Arc<i18n::Localizer>) -> impl SignInHost {
    BridgeHost {
        localizer,
        opener: Rc::new(|_url: &str| {}),
        window: NoWindow,
    }
}

/// The localizer for the shared locale code, rebuilt only when the code changes.
struct Locale {
    code: Arc<Mutex<String>>,
    cached: Mutex<Option<(String, Arc<i18n::Localizer>)>>,
}

impl Locale {
    fn current(&self) -> Arc<i18n::Localizer> {
        let code = self.code.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let mut cached = self.cached.lock().unwrap_or_else(|p| p.into_inner());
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
    web_view: bool,
    locale: Arc<Locale>,
    host: Arc<dyn PlatformHost>,
    running: RefCell<HashMap<u64, tokio::task::AbortHandle>>,
    /// Reaches this bridge from any thread (a picker object's calls).
    link: Link,
    /// The workspace pickers that are open, by id.
    pickers: RefCell<HashMap<u64, picker::PickerRun>>,
    next_picker: std::cell::Cell<u64>,
}

impl Bridge {
    fn provider(&self, id: &str) -> Option<&Rc<dyn SignIn>> {
        self.providers
            .iter()
            .find(|p| p.id == id)
            .map(|p| &p.sign_in)
    }

    /// The provider's web sign-in, when the app asked for web options.
    fn web_provider(&self, id: &str) -> Option<&Rc<dyn WebSignIn>> {
        if !self.web_view {
            return None;
        }
        self.providers
            .iter()
            .find(|p| p.id == id)
            .and_then(|p| p.web.as_ref())
    }

    /// The provider's web options, minus any whose id a plain option of the
    /// same provider already has (the plain one wins).
    fn web_options(&self, provider: &str) -> Vec<sign_in::SignInOption> {
        let plain: Vec<String> = self
            .provider(provider)
            .map(|p| p.options().into_iter().map(|o| o.id).collect())
            .unwrap_or_default();
        self.web_provider(provider)
            .map(|w| w.options())
            .unwrap_or_default()
            .into_iter()
            .filter(|o| !plain.contains(&o.id))
            .collect()
    }

    fn option_kind(&self, provider: &str, option: &str) -> OptionKind {
        let Some(sign_in) = self.provider(provider) else {
            return OptionKind::Unknown;
        };
        if sign_in.options().iter().any(|o| o.id == option) {
            OptionKind::Plain
        } else if self.web_options(provider).iter().any(|o| o.id == option) {
            OptionKind::Web
        } else {
            OptionKind::Unknown
        }
    }

    fn options(&self, provider: &str) -> Vec<SignInChoice> {
        let Some(sign_in) = self.provider(provider) else {
            return Vec::new();
        };
        let l = self.locale.current();
        let plain = sign_in.options().into_iter().map(|o| (o, false));
        let web = self.web_options(provider).into_iter().map(|o| (o, true));
        plain
            .chain(web)
            .map(|(o, web)| SignInChoice {
                id: o.id,
                label: o.label.resolve(&l),
                web,
            })
            .collect()
    }

    fn web_parts(&self, provider: &str) -> Option<WebParts> {
        let web = self.web_provider(provider)?;
        let (tx, urls) = futures::channel::mpsc::unbounded();
        Some(WebParts {
            policy: web.policy(tx, {
                let platform = self.host.clone();
                Arc::new(move |url: &str| platform.open_url(url.to_string()))
            }),
            setup: web.setup(),
            urls,
        })
    }

    fn form(&self, provider: &str, option: &str) -> Option<SignInForm> {
        let sign_in = self.provider(provider)?;
        let l = self.locale.current();
        if let Some(o) = self
            .web_options(provider)
            .into_iter()
            .find(|o| o.id == option)
        {
            return Some(SignInForm {
                option_id: o.id,
                label: o.label.resolve(&l),
                fields: Vec::new(),
                help: None,
                steps: Vec::new(),
                warning: None,
                guide_url: None,
                copy: None,
            });
        }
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
                let _ = reply.send(self.option_kind(&provider, &option));
            }
            Command::WebParts { provider, reply } => {
                let _ = reply.send(self.web_parts(&provider));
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
            Command::RunWeb {
                id,
                provider,
                option,
                listener,
                gate,
                web,
            } => self.run_web(id, provider, option, listener, gate, web),
            Command::Cancel(id) => {
                let task = self.running.borrow_mut().remove(&id);
                if let Some(task) = task {
                    task.abort();
                }
            }
            Command::Picker { id, cmd } => self.picker_command(id, cmd),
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
        // The provider is started inside the task, so a panic in it is caught
        // with the rest of the run's body.
        self.spawn_run(
            id,
            listener,
            gate,
            move |this, listener, gate, sent| async move {
                this.drive(&provider, &option, values, &listener, &gate, &sent)
                    .await
            },
        );
    }

    fn run_web(
        self: &Rc<Self>,
        id: u64,
        provider: String,
        option: String,
        listener: Arc<dyn SignInListener>,
        gate: Arc<RunGate>,
        web: WebRun,
    ) {
        self.spawn_run(
            id,
            listener,
            gate,
            move |this, listener, gate, sent| async move {
                // Ends the view when this task ends or is dropped (cancel, panic).
                let _guard = TeardownGuard(web.shared.clone());
                this.drive_web(&provider, &option, web, &listener, &gate, &sent)
                    .await
            },
        );
    }

    /// Spawns one run's task: `body` runs inside it, a panic that left no
    /// terminal callback ends the run with one, and the task leaves the table
    /// when done.
    fn spawn_run<F, Fut>(
        self: &Rc<Self>,
        id: u64,
        listener: Arc<dyn SignInListener>,
        gate: Arc<RunGate>,
        body: F,
    ) where
        F: FnOnce(
                Rc<Self>,
                Arc<dyn SignInListener>,
                Arc<RunGate>,
                Rc<std::cell::Cell<bool>>,
            ) -> Fut
            + 'static,
        Fut: std::future::Future<Output = ()> + 'static,
    {
        let this = self.clone();
        let handle = tokio::task::spawn_local(async move {
            let terminal_sent = Rc::new(std::cell::Cell::new(false));
            let result = AssertUnwindSafe(body(
                this.clone(),
                listener.clone(),
                gate.clone(),
                terminal_sent.clone(),
            ))
            .catch_unwind()
            .await;
            if result.is_err() && !terminal_sent.get() {
                let text = SignInText::interrupted().resolve(&this.locale.current());
                gate.deliver(|| listener.on_failed(text));
            }
            let finished = this.running.borrow_mut().remove(&id);
            drop(finished);
        });
        self.running.borrow_mut().insert(id, handle.abort_handle());
    }

    /// Runs a web option: the provider's task, the cookie snapshot pump and the
    /// view-closed signal race; the first to end decides the run.
    async fn drive_web(
        self: &Rc<Self>,
        provider: &str,
        option: &str,
        web: WebRun,
        listener: &Arc<dyn SignInListener>,
        gate: &RunGate,
        terminal_sent: &std::cell::Cell<bool>,
    ) {
        let Some(web_signin) = self.web_provider(provider).cloned() else {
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
        let shared = web.shared.clone();
        let snapshot = Rc::new(RefCell::new(Rc::new(CookieSnapshot::new(Vec::new()))));
        let handle: Rc<dyn WebHandle> = Rc::new(CoreWebHandle {
            shared: shared.clone(),
            snapshot: snapshot.clone(),
        });
        let (fwd_tx, fwd_rx) = futures::channel::mpsc::unbounded();
        let (progress_tx, progress_rx) = futures::channel::mpsc::unbounded();
        let provider_task = web_signin.run(
            option,
            web.policy.clone(),
            handle,
            fwd_rx,
            progress_tx,
            &host,
        );
        drop(host);
        let closed_text = web_signin.closed_text();
        let keep: Rc<RefCell<Option<picker::Pump>>> = Rc::new(RefCell::new(None));
        let keep_in = keep.clone();
        let pick_shared = shared.clone();
        let task: sign_in::HostTask<Result<SignInResult, SignInError>> = Box::pin({
            let closed_text = closed_text.clone();
            async move {
                let mut pump: picker::Pump = Box::pin(cookie_pump(
                    shared.clone(),
                    snapshot,
                    web.urls,
                    fwd_tx,
                    COOKIE_READ_TIMEOUT,
                ));
                let closed = async {
                    loop {
                        if shared.closed.load(Ordering::SeqCst) {
                            break;
                        }
                        shared.closed_signal.notified().await;
                    }
                };
                tokio::pin!(closed, provider_task);
                let result = tokio::select! {
                    biased;
                    result = &mut provider_task => result,
                    () = &mut closed => Err(SignInError::Failed(closed_text)),
                    () = &mut pump => Err(SignInError::Failed(SignInText::interrupted())),
                };
                // A picker keeps the cookie pump going: the snapshot stays
                // fresh for the adder (the provider's forward channel is gone
                // by then; the pump does not depend on it).
                if matches!(result, Ok(SignInResult::Pick(_))) {
                    *keep_in.borrow_mut() = Some(pump);
                }
                result
            }
        });
        let web_pick = picker::WebPick {
            shared: pick_shared,
            pump: keep,
            closed_text,
        };
        self.drive_task(
            task,
            Some(web_pick),
            progress_rx,
            listener,
            gate,
            terminal_sent,
        )
        .await;
    }

    /// Runs the option and reports to `listener` through `gate`: progress as it
    /// comes, then exactly one terminal callback.
    async fn drive(
        self: &Rc<Self>,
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
        let (progress_tx, progress_rx) = futures::channel::mpsc::unbounded();
        // The values move into the provider; nothing of them stays here.
        let mut values: Vec<(String, String)> = values.into_iter().collect();
        values.sort();
        let task = sign_in.run(option, values, progress_tx, &host);
        drop(host);
        self.drive_task(task, None, progress_rx, listener, gate, terminal_sent)
            .await;
    }

    /// Drives a started provider `task`, reporting through `gate`: progress as
    /// it comes, then exactly one terminal callback.
    async fn drive_task(
        self: &Rc<Self>,
        mut task: sign_in::HostTask<Result<SignInResult, SignInError>>,
        web: Option<picker::WebPick>,
        progress_rx: futures::channel::mpsc::UnboundedReceiver<RefreshStep>,
        listener: &Arc<dyn SignInListener>,
        gate: &RunGate,
        terminal_sent: &std::cell::Cell<bool>,
    ) {
        gate.listen(progress_rx);
        let report = |step: RefreshStep| {
            if let Some(text) = progress_text(&step.outcome) {
                let text = text.resolve(&self.locale.current());
                gate.deliver(|| listener.on_progress(text));
            }
        };
        let result = loop {
            tokio::select! {
                biased;
                result = &mut task => match result {
                    // Nothing opens until the app accepts this host: only
                    // `proceed` opens the browser, and dropping it ends the run.
                    Ok(SignInResult::ConfirmHost(confirm)) => {
                        while let Some(Some(step)) = gate.next_step().now_or_never() {
                            report(step);
                        }
                        let answer = gate.ask_host(&confirm.host);
                        let view = HostConfirmView {
                            typed: confirm.typed,
                            host: confirm.host,
                        };
                        gate.deliver(|| listener.on_confirm_host(view));
                        if answer.await.is_err() || gate.is_cancelled() {
                            break Err(SignInError::Failed(SignInText::interrupted()));
                        }
                        task = (confirm.proceed)();
                    }
                    result => break result,
                },
                Some(step) = gate.next_step() => report(step),
            }
        };
        // Progress sent right before the result still comes first.
        for step in gate.stop_steps() {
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
                        gate.deliver(|| {
                            gate.told();
                            listener.on_done(views);
                        });
                    }
                }
            }
            // Continued in the loop above.
            Ok(SignInResult::ConfirmHost(_)) => {}
            Ok(SignInResult::Pick(session)) => {
                // The picker owns the session (and a web view) from here; the
                // view is hidden before the app is told.
                let picker = self.open_picker(session, web);
                terminal_sent.set(true);
                gate.deliver(|| listener.on_pick(picker));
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

/// The core's [`WebHandle`] over the app's [`SignInWebView`].
struct CoreWebHandle {
    shared: Arc<WebShared>,
    snapshot: Rc<RefCell<Rc<CookieSnapshot>>>,
}

impl WebHandle for CoreWebHandle {
    fn load(&self, url: &str) {
        if !self.shared.is_torn() {
            self.shared.web.load(url.to_string());
        }
    }

    fn eval(
        &self,
        script: &str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = sign_in::EvalOutcome>>> {
        if self.shared.is_torn() {
            return Box::pin(std::future::ready(Err(WebFailure::NoView.detail())));
        }
        let (done, reply) = EvalResult::channel();
        self.shared.web.eval(script.to_string(), done);
        Box::pin(await_eval(reply, EVAL_TIMEOUT))
    }

    fn cookies(&self) -> Rc<CookieSnapshot> {
        self.snapshot.borrow().clone()
    }

    fn set_visible(&self, visible: bool) {
        if !self.shared.is_torn() {
            self.shared.web.set_visible(visible);
        }
    }

    fn done(&self) {
        self.shared.teardown();
    }
}

/// How long a cookie read may take before it counts as failed.
const COOKIE_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// How long a script may take before it fails with "script timed out".
const EVAL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Waits for a script's completion: the app's failure text, "script cancelled"
/// when the completion was dropped unresolved, "script timed out" after
/// `limit`. The timer lives only as long as the pending script.
async fn await_eval(
    reply: tokio::sync::oneshot::Receiver<sign_in::EvalOutcome>,
    limit: std::time::Duration,
) -> sign_in::EvalOutcome {
    match tokio::time::timeout(limit, reply).await {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(_)) => Err("script cancelled".to_string()),
        Err(_) => Err("script timed out".to_string()),
    }
}

/// One cookie read: `None` when the app failed it, dropped the completion or
/// took longer than `limit`.
async fn read_cookies(shared: &WebShared, limit: std::time::Duration) -> Option<CookieSnapshot> {
    let (done, reply) = CookiesResult::channel(shared.cookie_origins());
    shared.web.cookies(done);
    match tokio::time::timeout(limit, reply).await {
        Ok(Ok(Ok(snapshot))) => Some(snapshot),
        _ => None,
    }
}

/// For each page URL the policy queues: reads the view's cookies into the
/// snapshot (a failed or slow read is retried once; the old snapshot stays when
/// both fail), then forwards the URL to the run, so the run always sees cookies
/// at least as new as the URL. Ends on teardown or when the URL queue closes;
/// a forward nobody reads any more is dropped, not an end.
async fn cookie_pump(
    shared: Arc<WebShared>,
    snapshot: Rc<RefCell<Rc<CookieSnapshot>>>,
    mut urls: UnboundedReceiverOf,
    forward: futures::channel::mpsc::UnboundedSender<String>,
    limit: std::time::Duration,
) {
    while let Some(url) = futures::StreamExt::next(&mut urls).await {
        if shared.is_torn() {
            break;
        }
        let mut read = read_cookies(&shared, limit).await;
        if read.is_none() && !shared.is_torn() {
            read = read_cookies(&shared, limit).await;
        }
        if let Some(fresh) = read {
            *snapshot.borrow_mut() = Rc::new(fresh);
        }
        // The run may be over (a picker keeps the pump for the snapshot and
        // the view's lifetime): a refused forward does not end the pump.
        let _ = forward.unbounded_send(url);
    }
}

/// The text of a refresh step, when it has one. A saved workspace (`Updated`)
/// has none: it is in `on_done`, or in `take_refreshed` after a cancel.
fn progress_text(outcome: &RefreshOutcome) -> Option<SignInText> {
    match outcome {
        RefreshOutcome::Updated(_) => None,
        RefreshOutcome::NeedsUser => Some(SignInText::expired()),
        RefreshOutcome::Failed => Some(SignInText::interrupted()),
    }
}

fn bridge_thread(
    mut rx: UnboundedReceiver<Command>,
    weak_tx: tokio::sync::mpsc::WeakUnboundedSender<Command>,
    locale: Arc<Mutex<String>>,
    host: Arc<dyn PlatformHost>,
    factory: ProviderFactory,
    web_view: bool,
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
        web_view,
        locale: Arc::new(Locale {
            code: locale,
            cached: Mutex::new(None),
        }),
        host,
        running: RefCell::new(HashMap::new()),
        link: Link {
            tx: weak_tx,
            thread: std::thread::current().id(),
        },
        pickers: RefCell::new(HashMap::new()),
        next_picker: std::cell::Cell::new(1),
    });
    BRIDGE.with(|b| *b.borrow_mut() = Some(bridge.clone()));
    local.block_on(&rt, async move {
        while let Some(cmd) = rx.recv().await {
            bridge.handle_guarded(cmd);
        }
    });
    // Runs still going end here with no callback: their tasks are dropped.
    drop(local);
    // Dropped outside the borrow: dropping the bridge ends its pickers, whose
    // listeners may call back into the library.
    let gone = BRIDGE.with(|b| b.borrow_mut().take());
    drop(gone);
    net.shutdown_background();
}

#[cfg(test)]
mod tests {
    use super::*;
    use sign_in::WebCookie;
    use std::time::Duration;

    const SHORT: Duration = Duration::from_millis(60);

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    /// A view that answers each cookie read as `plan` says, in order.
    struct Planned {
        plan: Mutex<std::collections::VecDeque<Option<Vec<WebCookie>>>>,
        asked: std::sync::atomic::AtomicUsize,
        held: Mutex<Vec<Arc<CookiesResult>>>,
    }

    impl Planned {
        fn new(plan: Vec<Option<Vec<WebCookie>>>) -> Arc<Self> {
            Arc::new(Self {
                plan: Mutex::new(plan.into()),
                asked: std::sync::atomic::AtomicUsize::new(0),
                held: Mutex::new(Vec::new()),
            })
        }
        fn asked(&self) -> usize {
            self.asked.load(Ordering::SeqCst)
        }
    }

    impl SignInWebView for Planned {
        fn load(&self, _url: String) {}
        fn eval(&self, _script: String, _done: Arc<EvalResult>) {}
        fn cookies(&self, done: Arc<CookiesResult>) {
            self.asked.fetch_add(1, Ordering::SeqCst);
            match self.plan.lock().unwrap().pop_front() {
                Some(Some(cookies)) => done.resolve(cookies),
                Some(None) => done.fail(WebFailure::Store),
                // Never answered: kept so the completion is not dropped.
                None => self.held.lock().unwrap().push(done),
            }
        }
        fn set_visible(&self, _visible: bool) {}
        fn done(&self) {}
    }

    fn shared(view: Arc<Planned>) -> Arc<WebShared> {
        Arc::new(WebShared::new(view, &[]))
    }

    fn jar(value: &str) -> Vec<WebCookie> {
        vec![WebCookie {
            name: "d".into(),
            domain: ".example.test".into(),
            value: value.into(),
        }]
    }

    /// Pumps one URL and gives how often the view was asked, the URL that came
    /// out and the snapshot at that moment.
    fn pump_one(view: Arc<Planned>) -> (usize, Option<String>, Vec<String>) {
        let rt = runtime();
        let shared = shared(view.clone());
        let snapshot = Rc::new(RefCell::new(Rc::new(CookieSnapshot::new(Vec::new()))));
        let (utx, urx) = futures::channel::mpsc::unbounded();
        let (ftx, mut frx) = futures::channel::mpsc::unbounded();
        utx.unbounded_send("https://x.example.test/".to_string())
            .unwrap();
        drop(utx);
        rt.block_on(cookie_pump(shared, snapshot.clone(), urx, ftx, SHORT));
        let url = frx.try_recv().ok();
        let values = snapshot
            .borrow()
            .cookies()
            .iter()
            .map(|c| c.value.clone())
            .collect();
        (view.asked(), url, values)
    }

    #[test]
    fn a_failed_cookie_read_is_retried_once_before_the_url_is_forwarded() {
        let view = Planned::new(vec![None, Some(jar("v2"))]);
        let (asked, url, values) = pump_one(view);
        assert_eq!(asked, 2);
        assert_eq!(url.as_deref(), Some("https://x.example.test/"));
        assert_eq!(values, ["v2"]);
    }

    #[test]
    fn a_cookie_read_that_times_out_is_retried_once_then_the_old_snapshot_stays() {
        // Never answered, twice: two reads, then the URL goes on anyway.
        let (asked, url, values) = pump_one(Planned::new(Vec::new()));
        assert_eq!(asked, 2);
        assert_eq!(url.as_deref(), Some("https://x.example.test/"));
        assert!(values.is_empty());
    }

    #[test]
    fn a_first_read_that_works_is_not_retried() {
        let (asked, _, values) = pump_one(Planned::new(vec![Some(jar("v1"))]));
        assert_eq!(asked, 1);
        assert_eq!(values, ["v1"]);
    }

    #[test]
    fn origins_keep_https_origins_once_in_order_and_stop_at_the_cap() {
        let mut o = Origins::default();
        for url in [
            "https://a.example.test/login?token=secret",
            "http://b.example.test/",
            "about:blank",
            "not a url",
            "https://a.example.test/other",
            "https://c.example.test:8443/x",
        ] {
            o.insert_url(url);
        }
        assert_eq!(
            o.0,
            ["https://a.example.test", "https://c.example.test:8443"]
        );
        for i in 0..100 {
            o.insert_url(&format!("https://h{i}.example.test/"));
        }
        assert_eq!(o.0.len(), MAX_COOKIE_ORIGINS);
    }

    #[test]
    fn the_cookie_read_offers_the_tracked_origins() {
        let shared = WebShared::new(Planned::new(Vec::new()), &["https://m.example.test".into()]);
        shared
            .origins
            .lock()
            .unwrap()
            .insert_url("https://p.example.test/x");
        let (done, _reply) = CookiesResult::channel(shared.cookie_origins());
        assert_eq!(
            done.urls(),
            ["https://m.example.test", "https://p.example.test"]
        );
    }

    #[test]
    fn an_eval_that_never_resolves_times_out() {
        let rt = runtime();
        let (_done, reply) = EvalResult::channel();
        let out = rt.block_on(await_eval(reply, SHORT));
        assert_eq!(out.unwrap_err(), "script timed out");
    }

    #[test]
    fn a_dropped_eval_completion_is_cancelled_and_a_resolved_one_passes() {
        let rt = runtime();
        let (done, reply) = EvalResult::channel();
        drop(done);
        assert_eq!(
            rt.block_on(await_eval(reply, SHORT)).unwrap_err(),
            "script cancelled"
        );
        let (done, reply) = EvalResult::channel();
        done.resolve_json(Some("\"x\"".into()));
        let got = rt.block_on(await_eval(reply, SHORT)).unwrap();
        assert_eq!(got.as_deref().map(String::as_str), Some("\"x\""));
    }

    #[test]
    fn a_completion_resolved_after_its_receiver_is_gone_does_not_panic() {
        let (done, reply) = CookiesResult::channel(Vec::new());
        drop(reply);
        done.resolve(jar("secret"));
        let (done, reply) = EvalResult::channel();
        drop(reply);
        done.resolve_json(Some("secret".into()));
    }
}
