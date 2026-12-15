//! In-app web sign-in over the FFI: the foreign web view the apps implement,
//! the completions it resolves, and the neutral [`WebSignIn`] a provider
//! implements to drive it. Nothing here names a provider.
//!
//! Secrets (cookie values, script results, page messages) are held in
//! zeroizing buffers and never logged; a URL is never logged either, because a
//! one-time login link passes through it.

use std::any::Any;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender};
use sign_in::{
    HostTask, RefreshStep, SignInError, SignInHost, SignInOption, SignInResult, SignInText,
};
use tokio::sync::oneshot;
use zeroize::{Zeroize, Zeroizing};

use crate::signin::PlatformHost;

/// A web view the app owns and the core drives during a web sign-in.
///
/// Threading contract: every call from the app into the core (the session's
/// `should_load`, `new_window`, `page_loaded`, `script_message`, `web_closed`)
/// may come on the main thread and never blocks. The core calls the methods of
/// this trait from its bridge thread, or from whichever thread drops the last
/// reference to the session, and expects them to return at once: post to the
/// main thread. The completions ([`EvalResult`], [`CookiesResult`]) may be
/// resolved on any thread.
///
/// `done` may be called on any thread: synchronously inside the session's
/// `cancel()`, from the bridge thread when the run ends, or when the last
/// reference to the session (or the service) drops. The app must not block in
/// it and must not call back into the core expecting a lock to be free: post
/// the teardown to the main thread. The core calls it once; the app should
/// still treat it as idempotent.
#[uniffi::export(with_foreign)]
pub trait SignInWebView: Send + Sync {
    /// Navigates to `url`. Fire and forget.
    fn load(&self, url: String);
    /// Evaluates `script` in the top frame and resolves `done` with the JSON
    /// text of its result (`EvalResult::resolve_json`), or `None` when there is
    /// none. The core does not wrap the script: the app returns JSON text.
    /// iOS wraps the script in `JSON.stringify(...)` itself (`callAsyncJavaScript`
    /// and `evaluateJavaScript` give native values); Android passes the raw
    /// result of `evaluateJavascript` through unchanged (it already is JSON
    /// text: a string result arrives quoted, no value as `null`).
    fn eval(&self, script: String, done: Arc<EvalResult>);
    /// Reads every cookie of the view's store (including HTTP-only ones) and
    /// resolves `done`.
    fn cookies(&self, done: Arc<CookiesResult>);
    /// Shows or hides the view.
    fn set_visible(&self, visible: bool);
    /// Tears the view down and clears its data. Called once by the core after
    /// success, failure, cancel, `web_closed` or when the session drops. See the
    /// threading contract above: it may run on any thread and must not block.
    fn done(&self);
}

/// One cookie of the web view's store. The value is a secret: `Debug`
/// redacts it.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct WebCookie {
    pub name: String,
    pub domain: String,
    pub value: String,
}

impl std::fmt::Debug for WebCookie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebCookie")
            .field("name", &self.name)
            .field("domain", &self.domain)
            .field("value", &"<redacted>")
            .finish()
    }
}

/// How the app builds the web view, read before the view exists.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct WebViewSetup {
    /// The user agent to set, or `None` for the platform default.
    pub user_agent: Option<String>,
    /// Scripts to inject at document start in every frame.
    pub init_scripts: Vec<String>,
    /// The name of the script message handler (`window.<name>.postMessage`).
    pub message_handler: String,
    /// A non-persistent data store: nothing outlives the sign-in.
    pub ephemeral: bool,
    /// Origins (`https://host`) whose frames may post messages; the core
    /// drops messages from any other frame.
    pub allowed_message_origins: Vec<String>,
}

type EvalReply = Result<Option<Zeroizing<String>>, String>;

/// The completion of [`SignInWebView::eval`]. Resolve it once, on any thread;
/// dropping it unresolved fails the script.
#[derive(uniffi::Object)]
pub struct EvalResult(Mutex<Option<oneshot::Sender<EvalReply>>>);

impl EvalResult {
    pub(crate) fn channel() -> (Arc<Self>, oneshot::Receiver<EvalReply>) {
        let (tx, rx) = oneshot::channel();
        (Arc::new(Self(Mutex::new(Some(tx)))), rx)
    }

    fn send(&self, reply: EvalReply) {
        let tx = self.0.lock().unwrap_or_else(|p| p.into_inner()).take();
        match tx {
            Some(tx) => {
                // The receiver is gone: the value comes back here and is wiped
                // (`Zeroizing`) as it drops.
                if let Err(Ok(Some(mut value))) = tx.send(reply) {
                    value.zeroize();
                }
            }
            None => {
                if let Ok(Some(mut value)) = reply {
                    value.zeroize();
                }
            }
        }
    }
}

#[uniffi::export]
impl EvalResult {
    /// The script finished: `raw` is the JSON text of its result (`None` for
    /// no value). A second call is ignored.
    pub fn resolve_json(&self, raw: Option<String>) {
        self.send(Ok(raw.map(Zeroizing::new)));
    }

    /// The script failed. `detail` must hold no secret.
    pub fn fail(&self, detail: String) {
        self.send(Err(detail));
    }
}

type CookiesReply = Result<CookieSnapshot, String>;

/// The completion of [`SignInWebView::cookies`]. Resolve it once, on any
/// thread; dropping it unresolved fails the read.
#[derive(uniffi::Object)]
pub struct CookiesResult(Mutex<Option<oneshot::Sender<CookiesReply>>>);

impl CookiesResult {
    pub(crate) fn channel() -> (Arc<Self>, oneshot::Receiver<CookiesReply>) {
        let (tx, rx) = oneshot::channel();
        (Arc::new(Self(Mutex::new(Some(tx)))), rx)
    }

    /// Undelivered values (a second call, a gone receiver) are wiped: the
    /// reply holds a [`CookieSnapshot`], which wipes on drop.
    fn send(&self, reply: CookiesReply) {
        let tx = self.0.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(tx) = tx {
            let _ = tx.send(reply);
        }
    }
}

#[uniffi::export]
impl CookiesResult {
    /// The cookies of the view's store. A second call is ignored.
    pub fn resolve(&self, cookies: Vec<WebCookie>) {
        self.send(Ok(CookieSnapshot::new(cookies)));
    }

    /// The read failed. `detail` must hold no secret.
    pub fn fail(&self, detail: String) {
        self.send(Err(detail));
    }
}

/// A cookie snapshot whose values are wiped when the last holder drops it.
pub struct CookieSnapshot(Vec<WebCookie>);

impl CookieSnapshot {
    pub fn new(cookies: Vec<WebCookie>) -> Self {
        Self(cookies)
    }

    pub fn cookies(&self) -> &[WebCookie] {
        &self.0
    }
}

impl Drop for CookieSnapshot {
    fn drop(&mut self) {
        for c in &mut self.0 {
            c.value.zeroize();
        }
    }
}

impl std::fmt::Debug for CookieSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(&self.0).finish()
    }
}

/// The neutral handle on the web view a provider's web run drives. Lives on the
/// bridge thread.
pub trait WebHandle {
    /// Navigates to `url`.
    fn load(&self, url: &str);
    /// Evaluates `script` and gives the JSON text of its result. Fails with a
    /// detail when the app fails it, drops the completion or the view is gone.
    fn eval(&self, script: &str) -> Pin<Box<dyn Future<Output = EvalOutcome>>>;
    /// The last cookie snapshot, taken before the most recent page URL was
    /// forwarded to the run.
    fn cookies(&self) -> Rc<CookieSnapshot>;
    /// Shows or hides the view.
    fn set_visible(&self, visible: bool);
    /// Tears the view down (idempotent).
    fn done(&self);
}

/// What an [`WebHandle::eval`] gave.
pub type EvalOutcome = Result<Option<Zeroizing<String>>, String>;

/// The navigation policy of one web sign-in. Called from the app's threads
/// (maybe the main thread) through the session, so it must not block; the core
/// has already dropped calls after teardown and script messages from frames
/// outside the allowed origins.
pub trait WebPolicy: Send + Sync + 'static {
    /// The policy as `Any`, so the provider's `run` can recover its own type
    /// from the `Arc<dyn WebPolicy>` it is handed (`fn as_any(self: Arc<Self>)
    /// -> Arc<dyn Any + Send + Sync> { self }`).
    fn as_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync>;
    /// Whether the view may load `url`. Allowed page URLs are queued for the run.
    fn should_load(&self, url: &str) -> bool;
    /// The page asked for a new window onto `url`. Returns `true` when the app
    /// should load `url` in the current view now; any other verdict (open in
    /// the browser, hand off, ignore) is handled inside and returns `false`.
    fn new_window(&self, url: &str) -> bool;
    /// A page finished loading.
    fn page_loaded(&self, url: &str);
    /// A script message from the frame at `frame_url`. `body` is a secret.
    fn script_message(&self, frame_url: &str, body: &str);
}

/// What a provider implements to sign in through a web view. Provider-neutral:
/// the registry (`providers.rs`) carries one per provider that offers it.
pub trait WebSignIn: 'static {
    /// The web options this provider lists when the app supports a web view.
    fn options(&self) -> Vec<SignInOption>;
    /// How the app builds the view.
    fn setup(&self) -> WebViewSetup;
    /// The failure text when the user closes the view.
    fn closed_text(&self) -> SignInText;
    /// The navigation policy of one session, made when the session starts: the
    /// session keeps it and hands the same `Arc` to [`Self::run`]. Allowed page
    /// URLs go to `urls`; `host` opens links in the user's browser.
    fn policy(
        &self,
        urls: UnboundedSender<String>,
        host: Arc<dyn PlatformHost>,
    ) -> Arc<dyn WebPolicy>;
    /// Runs the web option over `web`. `urls` carries each allowed page URL
    /// once the cookie snapshot taken at it is readable from `web.cookies()`.
    /// Dropping the task cancels the run.
    fn run(
        &self,
        option: &str,
        policy: Arc<dyn WebPolicy>,
        web: Rc<dyn WebHandle>,
        urls: UnboundedReceiver<String>,
        progress: UnboundedSender<RefreshStep>,
        host: &dyn SignInHost,
    ) -> HostTask<Result<SignInResult, SignInError>>;
}
