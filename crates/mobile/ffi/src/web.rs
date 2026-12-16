//! In-app web sign-in over the FFI: the foreign web view the apps implement and
//! the completions it resolves. The neutral traits a provider implements to
//! drive it live in `sign_in::web`. Nothing here names a provider.
//!
//! Secrets (cookie values, script results, page messages) are held in
//! zeroizing buffers and never logged; a URL is never logged either, because a
//! one-time login link passes through it.

use std::sync::{Arc, Mutex};

use sign_in::{CookieHeader, CookieSnapshot, EvalOutcome, WebCookie, WebViewSetup};
use tokio::sync::oneshot;
use zeroize::{Zeroize, Zeroizing};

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

/// One cookie of the web view's store (the core type, exposed as a record).
/// The value is a secret: `Debug` redacts it.
#[uniffi::remote(Record)]
pub struct WebCookie {
    pub name: String,
    pub domain: String,
    pub value: String,
}

/// The `Cookie` header a per-URL cookie store returned for `url` (the core
/// type, exposed as a record). The header is a secret: `Debug` redacts it.
#[uniffi::remote(Record)]
pub struct CookieHeader {
    /// The URL the header was read for (`CookiesResult::urls`).
    pub url: String,
    /// The `a=b; c=d` header; empty when the store has no cookie for `url`.
    pub header: String,
}

/// Why the app could not finish an eval or a cookie read. Carries no text, so
/// nothing secret can travel in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum WebFailure {
    /// The view does not exist (never built, or already gone).
    NoView,
    /// The script threw, was rejected or could not run.
    Script,
    /// The cookie store could not be read.
    Store,
    /// The view was closed while the call was pending.
    Closed,
}

impl WebFailure {
    /// The internal detail the run sees. Fixed text: it holds no secret.
    pub(crate) fn detail(self) -> String {
        match self {
            Self::NoView => "no web view",
            Self::Script => "script failed",
            Self::Store => "cookie store failed",
            Self::Closed => "web view closed",
        }
        .to_string()
    }
}

/// How the app builds the web view, read before the view exists (the core
/// type, exposed as a record).
#[uniffi::remote(Record)]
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
    /// An init script for WKWebView hosts, added before `init_scripts`: it
    /// makes `window.<message_handler>.postMessage(b)` forward to
    /// `window.webkit.messageHandlers.<message_handler>.postMessage(b)`.
    /// Android ignores it: `addWebMessageListener` injects the object itself.
    pub webkit_bridge_script: String,
}

type EvalReply = EvalOutcome;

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

    /// The script failed.
    pub fn fail(&self, reason: WebFailure) {
        self.send(Err(reason.detail()));
    }
}

type CookiesReply = Result<CookieSnapshot, String>;

/// The completion of [`SignInWebView::cookies`]. Resolve it once, on any
/// thread; dropping it unresolved fails the read.
#[derive(uniffi::Object)]
pub struct CookiesResult {
    tx: Mutex<Option<oneshot::Sender<CookiesReply>>>,
    urls: Vec<String>,
}

impl CookiesResult {
    /// `urls` are the origins [`CookiesResult::urls`] lists.
    pub(crate) fn channel(urls: Vec<String>) -> (Arc<Self>, oneshot::Receiver<CookiesReply>) {
        let (tx, rx) = oneshot::channel();
        (
            Arc::new(Self {
                tx: Mutex::new(Some(tx)),
                urls,
            }),
            rx,
        )
    }

    /// Undelivered values (a second call, a gone receiver) are wiped: the
    /// reply holds a [`CookieSnapshot`], which wipes on drop.
    fn send(&self, reply: CookiesReply) {
        let tx = self.tx.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(tx) = tx {
            let _ = tx.send(reply);
        }
    }
}

#[uniffi::export]
impl CookiesResult {
    /// The https origins whose cookies the core needs, for a store that reads
    /// cookies per URL (Android `CookieManager`): the origins of the https
    /// pages loaded so far plus the message origins, in first-seen order, at
    /// most 32 distinct origins (further ones are not tracked). Read the
    /// cookie header of each with the store and call `resolve_headers`.
    pub fn urls(&self) -> Vec<String> {
        self.urls.clone()
    }

    /// The cookies of the view's store, for a store that returns whole
    /// cookies (iOS). A second call is ignored.
    pub fn resolve(&self, cookies: Vec<WebCookie>) {
        self.send(Ok(CookieSnapshot::new(cookies)));
    }

    /// The `Cookie` headers a per-URL store returned, one per URL of `urls()`
    /// (an empty header for a URL with no cookies). The core parses them (the
    /// first cookie of a domain and name wins; a non-https or unparsable URL
    /// is skipped) and wipes the header buffers. A second call is ignored.
    pub fn resolve_headers(&self, headers: Vec<CookieHeader>) {
        self.send(Ok(CookieSnapshot::from_headers(headers)));
    }

    /// The read failed.
    pub fn fail(&self, reason: WebFailure) {
        self.send(Err(reason.detail()));
    }
}
