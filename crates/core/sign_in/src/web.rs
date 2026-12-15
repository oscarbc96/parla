//! The provider-neutral side of a web sign-in: the neutral traits a provider
//! implements to sign in through a web view an app owns ([`WebSignIn`],
//! [`WebPolicy`], [`WebHandle`]) and the plain data they exchange. Nothing here
//! names a provider or a UI toolkit; the FFI bridge supplies the web view.
//!
//! Secrets (cookie values, script results, page messages) are held in
//! zeroizing buffers and never logged; a URL is never logged either, because a
//! one-time login link passes through it.

use std::any::Any;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender};
use zeroize::{Zeroize, Zeroizing};

use crate::{
    HostTask, RefreshStep, SignInError, SignInHost, SignInOption, SignInResult, SignInText,
};

/// Opens a URL in the user's browser. Fire and forget; may be called from any
/// thread.
pub type UrlOpener = Arc<dyn Fn(&str) + Send + Sync>;

/// One cookie of the web view's store. The value is a secret: `Debug`
/// redacts it.
#[derive(Clone, PartialEq, Eq)]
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
#[derive(Debug, Clone, PartialEq, Eq)]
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
/// the app bridge's registry carries one per provider that offers it.
pub trait WebSignIn: 'static {
    /// The web options this provider lists when the app supports a web view.
    fn options(&self) -> Vec<SignInOption>;
    /// How the app builds the view.
    fn setup(&self) -> WebViewSetup;
    /// The failure text when the user closes the view.
    fn closed_text(&self) -> SignInText;
    /// The navigation policy of one session, made when the session starts: the
    /// session keeps it and hands the same `Arc` to [`Self::run`]. Allowed page
    /// URLs go to `urls`; `opener` opens links in the user's browser.
    fn policy(&self, urls: UnboundedSender<String>, opener: UrlOpener) -> Arc<dyn WebPolicy>;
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
