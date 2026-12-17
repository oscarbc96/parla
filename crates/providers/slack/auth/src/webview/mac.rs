//! wry/WKWebView implementation (macOS). The webview is not `Send`: it lives on the
//! main thread, where `cookies()` pumps the run loop (1 s limit) and is safe.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use futures::channel::{mpsc, oneshot};
use futures::future::LocalBoxFuture;
use url::Url;
use web_view::{Bounds, ChildWebView, PageLoad, open_external};

use super::capture::{RawCookie, WebviewDriver, decode_eval};
use super::policy::{NavEffects, NavPolicy, SIGNIN};
use super::ua::{os_major, safari_user_agent};
use crate::AuthError;

/// The desktop's side effects of a navigation verdict: URLs go to the capture,
/// other hosts open in the default browser.
#[derive(Clone)]
struct MacEffects(mpsc::UnboundedSender<Url>);

impl NavEffects for MacEffects {
    fn report(&self, url: &Url) {
        let _ = self.0.unbounded_send(url.clone());
    }

    fn open_externally(&self, url: &Url) {
        open_external(url);
    }
}

pub struct LoginWebview {
    webview: Rc<ChildWebView>,
    urls: Option<mpsc::UnboundedReceiver<Url>>,
    /// The navigation rules and the chooser list, shared with the handlers.
    policy: Arc<NavPolicy>,
}

impl super::capture::AdderWebview for LoginWebview {
    type Driver<'a> = WryDriver<'a>;

    fn driver(&self) -> Self::Driver<'_> {
        LoginWebview::driver(self)
    }

    fn set_visible(&self, visible: bool) -> Result<(), AuthError> {
        LoginWebview::set_visible(self, visible)
    }

    fn sign_in_done(&self) {
        LoginWebview::sign_in_done(self)
    }

    fn sign_in_resumed(&self) {
        self.policy.sign_in_resumed();
    }

    fn sign_in_run_ended(&self) {
        self.policy.sign_in_run_ended();
    }
}

impl LoginWebview {
    /// Attaches a non-persistent webview to `window` and loads the sign-in page.
    pub fn open(window: &dyn sign_in::HostWindow) -> Result<LoginWebview, AuthError> {
        let (tx, rx) = mpsc::unbounded();
        let policy = Arc::new(NavPolicy::default());
        let fx = MacEffects(tx.clone());
        let ipc_policy = policy.clone();
        let ipc_fx = fx.clone();
        let nav_policy = policy.clone();
        let nav_fx = fx.clone();
        let win_policy = policy.clone();
        // The new-window handler runs on the main thread, like the webview.
        let this: Rc<RefCell<Weak<ChildWebView>>> = Rc::default();
        let win_this = this.clone();
        let load_tx = tx;
        let webview = ChildWebView::builder(SIGNIN)
            .user_agent(safari_user_agent(os_major()))
            .incognito(true)
            .initialization_script(super::policy::ROUTE_HOOK_SCRIPT)
            .initialization_script(super::policy::CHOOSER_HOOK_SCRIPT)
            .ipc_handler(move |uri, body| ipc_policy.script_message(uri, body, &ipc_fx))
            .navigation_handler(move |url| nav_policy.should_load(url, &nav_fx))
            .new_window_handler(move |url| {
                // Slack's workspace chooser opens "Open" through a new window.
                // Never open one: run the navigation policy and act in this webview.
                if win_policy.new_window(url, &fx)
                    && let Some(wv) = win_this.borrow().upgrade()
                {
                    let _ = wv.load_url(url.as_str());
                }
            })
            .page_load_handler(move |ev, url| {
                if ev == PageLoad::Finished {
                    let _ = load_tx.unbounded_send(url.clone());
                }
            })
            .build_as_child(&window)
            .map_err(|e| AuthError::Webview(e.to_string()))?;
        let webview = Rc::new(webview);
        *this.borrow_mut() = Rc::downgrade(&webview);
        Ok(LoginWebview {
            webview,
            urls: Some(rx),
            policy,
        })
    }

    /// Navigation events for `run_capture`. Can be taken once.
    pub fn take_urls(&mut self) -> Option<mpsc::UnboundedReceiver<Url>> {
        self.urls.take()
    }

    /// After capture, other hosts open in the browser instead of the login window.
    pub fn sign_in_done(&self) {
        self.policy.sign_in_done();
    }

    pub fn set_bounds(&self, b: sign_in::Rect) {
        let _ = self.webview.set_bounds(Bounds::new(b.x, b.y, b.w, b.h));
    }

    /// Hides the native view while the host shows a native list over it, and
    /// shows it again for a workspace that needs the user.
    pub fn set_visible(&self, visible: bool) -> Result<(), AuthError> {
        self.webview
            .set_visible(visible)
            .map_err(|e| AuthError::Webview(e.to_string()))
    }

    pub fn driver(&self) -> WryDriver<'_> {
        WryDriver {
            webview: &self.webview,
            policy: &self.policy,
        }
    }

    /// Drops the webview (and its incognito store) to release WebKit memory.
    pub fn close(self) {
        drop(self);
    }
}

pub struct WryDriver<'a> {
    webview: &'a ChildWebView,
    policy: &'a NavPolicy,
}

impl WebviewDriver for WryDriver<'_> {
    fn eval(&self, script: &'static str) -> LocalBoxFuture<'_, Result<Option<String>, AuthError>> {
        let (tx, rx) = oneshot::channel();
        let tx = std::sync::Mutex::new(Some(tx));
        let sent = self
            .webview
            .evaluate_script_with_callback(script, move |raw| {
                if let Some(tx) = tx.lock().ok().and_then(|mut g| g.take()) {
                    let _ = tx.send(decode_eval(&raw));
                }
            });
        Box::pin(async move {
            sent.map_err(|e| AuthError::Webview(e.to_string()))?;
            rx.await
                .map_err(|_| AuthError::Webview("script cancelled".into()))
        })
    }

    fn cookies(&self) -> Result<Vec<RawCookie>, AuthError> {
        let all = self
            .webview
            .inner()
            .cookies()
            .map_err(|e| AuthError::Webview(e.to_string()))?;
        Ok(all
            .iter()
            .map(|c| RawCookie::new(c.name(), c.domain().unwrap_or(""), c.value()))
            .collect())
    }

    fn load(&self, url: &Url) -> Result<(), AuthError> {
        self.webview
            .load_url(url.as_str())
            .map_err(|e| AuthError::Webview(e.to_string()))
    }

    fn chooser_workspaces(&self) -> Option<Vec<slack_api::SigninWorkspace>> {
        self.policy.chooser_workspaces()
    }

    fn open_team(&self, team_id: &str) -> Result<bool, AuthError> {
        self.policy.open_team(team_id, &|url| self.load(url))
    }

    fn show_handoff_page(&self, url: &Url) -> Result<(), AuthError> {
        self.policy.show_handoff_page(url, &|url| self.load(url))
    }
}
