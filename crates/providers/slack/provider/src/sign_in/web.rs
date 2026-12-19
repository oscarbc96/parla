//! The provider's web sign-in for hosts that own the web view (the mobile
//! apps): the neutral [`WebSignIn`] over the shared navigation policy and the
//! capture, with the platform's web view behind [`WebHandle`].

use std::any::Any;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use futures::future::LocalBoxFuture;
use sign_in::{
    HostTask, RefreshStep, SignInError, SignInHost, SignInOption, SignInResult, SignInText,
    UrlOpener, WebHandle, WebPolicy, WebSignIn, WebViewSetup,
};
use slack_auth::AuthError;
use slack_auth::webview::{
    AdderWebview, CHOOSER_HOOK_SCRIPT, MESSAGE_ORIGINS, NavEffects, NavPolicy, ROUTE_HOOK_SCRIPT,
    RawCookie, SIGNIN, WebviewDriver, decode_eval, web_user_agent,
};
use url::Url;

use super::SlackSignIn;

/// The Slack provider's web sign-in over `sign_in`, to register with a host that
/// supplies a web view.
pub fn web_sign_in(sign_in: Rc<SlackSignIn>) -> Rc<dyn WebSignIn> {
    Rc::new(SlackWeb { sign_in })
}

/// The state of one web sign-in the host's threads and the run share (what the
/// desktop webview keeps in its handler closures).
struct SlackPolicy {
    nav: NavPolicy,
    urls: UnboundedSender<String>,
    opener: UrlOpener,
    /// The handoff page the core itself loaded in the view. Android's `loadUrl`
    /// does not come back through `should_load` while iOS's load does, so the
    /// core never relies on the echo: this page is allowed (without a report)
    /// whenever it comes back, and any other URL forgets it.
    shown_handoff: Mutex<Option<Url>>,
}

impl SlackPolicy {
    fn new(urls: UnboundedSender<String>, opener: UrlOpener) -> Self {
        Self {
            nav: NavPolicy::default(),
            urls,
            opener,
            shown_handoff: Mutex::new(None),
        }
    }

    fn shown(&self) -> std::sync::MutexGuard<'_, Option<Url>> {
        self.shown_handoff.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl NavEffects for SlackPolicy {
    fn report(&self, url: &Url) {
        let _ = self.urls.unbounded_send(url.to_string());
    }

    fn open_externally(&self, url: &Url) {
        (self.opener)(url.as_str());
    }
}

impl WebPolicy for SlackPolicy {
    fn as_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }

    fn should_load(&self, url: &str) -> bool {
        let Ok(url) = Url::parse(url) else {
            return false;
        };
        {
            let mut shown = self.shown();
            // The remembered handoff page is still allowed after the sign-in
            // ended (nothing clears it on teardown). That is harmless: the core
            // answers `false` for a finished run before this policy is asked
            // (`SignInSession::should_load` checks the live state first), and
            // the URL is an https page the core itself chose to show, so no
            // other page gains access to anything.
            if shown.as_ref() == Some(&url) {
                return true;
            }
            *shown = None;
        }
        self.nav.should_load(&url, self)
    }

    fn new_window(&self, url: &str) -> bool {
        Url::parse(url).is_ok_and(|url| self.nav.new_window(&url, self))
    }

    fn page_loaded(&self, url: &str) {
        // Only https pages are sign-in pages: `about:blank`, `data:` and other
        // schemes the view reports are not.
        if let Ok(url) = Url::parse(url)
            && url.scheme() == "https"
        {
            self.report(&url);
        }
    }

    fn script_message(&self, frame_url: &str, body: &str) {
        self.nav.script_message(frame_url, body, self);
    }
}

/// The Slack provider's web sign-in: the shared sign-in plus the neutral
/// per-session pieces. The policy state lives in the session (`policy` makes
/// it, `run` receives it back), so any number of sessions can be started.
struct SlackWeb {
    sign_in: Rc<SlackSignIn>,
}

impl WebSignIn for SlackWeb {
    fn options(&self) -> Vec<SignInOption> {
        vec![super::web_option()]
    }

    fn setup(&self) -> WebViewSetup {
        WebViewSetup::new(
            Some(web_user_agent()),
            vec![ROUTE_HOOK_SCRIPT.into(), CHOOSER_HOOK_SCRIPT.into()],
            "ipc".into(),
            true,
            MESSAGE_ORIGINS.map(String::from).to_vec(),
        )
    }

    fn closed_text(&self) -> SignInText {
        super::closed_text()
    }

    fn policy(&self, urls: UnboundedSender<String>, opener: UrlOpener) -> Arc<dyn WebPolicy> {
        Arc::new(SlackPolicy::new(urls, opener))
    }

    fn run(
        &self,
        _option: &str,
        policy: Arc<dyn WebPolicy>,
        web: Rc<dyn WebHandle>,
        urls: UnboundedReceiver<String>,
        progress: UnboundedSender<RefreshStep>,
        _host: &dyn SignInHost,
    ) -> HostTask<Result<SignInResult, SignInError>> {
        let Ok(policy) = policy.as_any().downcast::<SlackPolicy>() else {
            return Box::pin(std::future::ready(Err(SignInError::Failed(
                SignInText::interrupted(),
            ))));
        };
        let (tx, forwarded) = mpsc::unbounded::<Url>();
        // The desktop view starts on the sign-in page; the app's view is blank
        // until the core loads it.
        web.load(SIGNIN);
        let view = Rc::new(WebLoginWebview { web, policy });
        let task = self.sign_in.run_with_webview(view, forwarded, progress);
        Box::pin(forward_urls(task, urls, tx))
    }
}

/// Runs `task` while the page URLs the policy queued are parsed and forwarded
/// to it (an unparsable one is dropped). When the queue ends, the run goes on
/// alone: it sees its URL stream close and decides how it ends.
async fn forward_urls(
    task: HostTask<Result<SignInResult, SignInError>>,
    mut urls: UnboundedReceiver<String>,
    tx: UnboundedSender<Url>,
) -> Result<SignInResult, SignInError> {
    let forward = async {
        while let Some(raw) = urls.next().await {
            if let Ok(url) = Url::parse(&raw)
                && tx.unbounded_send(url).is_err()
            {
                break;
            }
        }
        drop(tx);
    };
    futures::pin_mut!(task, forward);
    match futures::future::select(task, forward).await {
        futures::future::Either::Left((result, _)) => result,
        futures::future::Either::Right(((), task)) => task.await,
    }
}

/// The provider's webview over the host's [`WebHandle`].
struct WebLoginWebview {
    web: Rc<dyn WebHandle>,
    policy: Arc<SlackPolicy>,
}

impl AdderWebview for WebLoginWebview {
    type Driver<'a> = WebDriver<'a>;

    fn driver(&self) -> WebDriver<'_> {
        WebDriver {
            web: &*self.web,
            policy: &self.policy,
        }
    }

    fn set_visible(&self, visible: bool) -> Result<(), AuthError> {
        self.web.set_visible(visible);
        Ok(())
    }

    fn sign_in_done(&self) {
        self.policy.nav.sign_in_done();
    }

    fn sign_in_resumed(&self) {
        self.policy.nav.sign_in_resumed();
    }

    fn sign_in_run_ended(&self) {
        self.policy.nav.sign_in_run_ended();
    }
}

impl Drop for WebLoginWebview {
    fn drop(&mut self) {
        // Sign-in ends first, so no page loads in a closing view; then the last
        // owner closes it (idempotent).
        self.policy.nav.sign_in_done();
        self.web.done();
    }
}

struct WebDriver<'a> {
    web: &'a dyn WebHandle,
    policy: &'a SlackPolicy,
}

impl WebviewDriver for WebDriver<'_> {
    fn eval(&self, script: &'static str) -> LocalBoxFuture<'_, Result<Option<String>, AuthError>> {
        let reply = self.web.eval(script);
        Box::pin(async move {
            match reply.await {
                Ok(Some(raw)) => Ok(decode_eval(&raw)),
                Ok(None) => Ok(None),
                Err(_) => Err(AuthError::Webview("script cancelled".into())),
            }
        })
    }

    fn cookies(&self) -> Result<Vec<RawCookie>, AuthError> {
        Ok(self
            .web
            .cookies()
            .cookies()
            .iter()
            .map(|c| RawCookie::new(&c.name, &c.domain, &c.value))
            .collect())
    }

    fn load(&self, url: &Url) -> Result<(), AuthError> {
        self.web.load(url.as_str());
        Ok(())
    }

    fn chooser_workspaces(&self) -> Option<Vec<slack_api::SigninWorkspace>> {
        self.policy.nav.chooser_workspaces()
    }

    fn open_team(&self, team_id: &str) -> Result<bool, AuthError> {
        self.policy.nav.open_team(team_id, &|url| self.load(url))
    }

    fn show_handoff_page(&self, url: &Url) -> Result<(), AuthError> {
        if url.scheme() != "https" {
            return Ok(());
        }
        // Remembered here, not in `NavPolicy`: see `SlackPolicy::shown_handoff`.
        *self.policy.shown() = Some(url.clone());
        self.load(url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sign_in::{CookieSnapshot, EvalOutcome, WebCookie};
    use slack_auth::webview::{CHOOSER_PREFIX, CaptureState, NoLookup, run_capture_with};
    use std::cell::RefCell;
    use std::sync::Mutex;
    use zeroize::Zeroizing;

    #[derive(Default)]
    struct FakeWeb {
        loads: RefCell<Vec<String>>,
        jar: RefCell<Vec<WebCookie>>,
        eval: RefCell<Option<EvalOutcome>>,
        done: std::cell::Cell<u32>,
        /// Watched policy and whether it was still armed when `done` ran.
        watch: RefCell<Option<Arc<SlackPolicy>>>,
        armed_at_done: std::cell::Cell<Option<bool>>,
    }

    impl WebHandle for FakeWeb {
        fn load(&self, url: &str) {
            self.loads.borrow_mut().push(url.into());
        }
        fn eval(
            &self,
            _script: &str,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = EvalOutcome>>> {
            let r = self.eval.borrow_mut().take().unwrap_or(Ok(None));
            Box::pin(std::future::ready(r))
        }
        fn cookies(&self) -> Rc<CookieSnapshot> {
            Rc::new(CookieSnapshot::new(self.jar.borrow().clone()))
        }
        fn set_visible(&self, _visible: bool) {}
        fn done(&self) {
            self.done.set(self.done.get() + 1);
            if let Some(p) = self.watch.borrow().as_ref() {
                self.armed_at_done.set(Some(p.nav.is_signing_in()));
            }
        }
    }

    struct Rig {
        policy: Arc<SlackPolicy>,
        opened: Arc<Mutex<Vec<String>>>,
        queued: UnboundedReceiver<String>,
        web: Rc<FakeWeb>,
    }

    fn rig() -> Rig {
        let (tx, queued) = mpsc::unbounded();
        let opened = Arc::new(Mutex::new(Vec::new()));
        let sink = opened.clone();
        let policy = Arc::new(SlackPolicy::new(
            tx,
            Arc::new(move |url: &str| sink.lock().unwrap().push(url.to_string())),
        ));
        Rig {
            policy,
            opened,
            queued,
            web: Rc::new(FakeWeb::default()),
        }
    }

    fn view(r: &Rig) -> WebLoginWebview {
        WebLoginWebview {
            web: r.web.clone(),
            policy: r.policy.clone(),
        }
    }

    fn queued(r: &mut Rig) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(u) = r.queued.try_recv() {
            out.push(u);
        }
        out
    }

    #[test]
    fn policy_allows_provider_pages_and_identity_providers_while_signing_in() {
        let mut r = rig();
        assert!(r.policy.should_load("https://app.slack.com/signin"));
        assert!(r.policy.should_load("https://idp.example.test/login"));
        assert!(!r.policy.should_load("http://app.slack.com/"));
        assert!(!r.policy.should_load("not a url"));
        assert_eq!(queued(&mut r).len(), 2);
        assert!(r.opened.lock().unwrap().is_empty());
    }

    #[test]
    fn policy_opens_other_hosts_in_the_browser_after_sign_in() {
        let mut r = rig();
        r.policy.nav.sign_in_done();
        assert!(!r.policy.should_load("https://idp.example.test/login"));
        assert_eq!(r.opened.lock().unwrap().len(), 1);
        assert!(queued(&mut r).is_empty());
    }

    #[test]
    fn policy_queues_a_handoff_instead_of_loading_it_and_lets_one_page_through() {
        let mut r = rig();
        assert!(!r.policy.should_load("slack://T01ABCDEF/open"));
        assert_eq!(queued(&mut r).len(), 1);
        let handoff = Url::parse("https://acme.slack.com/ssb/redirect").unwrap();
        r.policy
            .nav
            .show_handoff_page(&handoff, &|_| Ok(()))
            .unwrap();
        assert!(r.policy.should_load("https://acme.slack.com/ssb/redirect"));
        assert!(queued(&mut r).is_empty());
        assert!(!r.policy.should_load("https://acme.slack.com/ssb/redirect"));
    }

    #[test]
    fn new_window_says_to_load_here_reports_handoffs_and_opens_others_outside() {
        let mut r = rig();
        // Load here: nothing queued, the app loads the URL itself.
        assert!(
            r.policy
                .new_window("https://app.slack.com/client/T01ABCDEF")
        );
        assert!(queued(&mut r).is_empty());
        assert!(!r.policy.new_window("slack://T01ABCDEF/open"));
        assert_eq!(queued(&mut r).len(), 1);
        r.policy.nav.sign_in_done();
        assert!(!r.policy.new_window("https://idp.example.test/"));
        assert!(!r.policy.new_window("http://app.slack.com/"));
        assert!(!r.policy.new_window("garbage"));
        assert_eq!(r.opened.lock().unwrap().len(), 1);
        assert!(queued(&mut r).is_empty());
    }

    #[test]
    fn page_loaded_ignores_pages_that_are_not_https() {
        let mut r = rig();
        r.policy.page_loaded("about:blank");
        r.policy.page_loaded("data:text/html,hi");
        r.policy
            .page_loaded("http://app.slack.com/client/T01ABCDEF");
        r.policy.page_loaded("slack://T01ABCDEF/open");
        assert!(queued(&mut r).is_empty());
        r.policy
            .page_loaded("https://app.slack.com/client/T01ABCDEF");
        assert_eq!(queued(&mut r).len(), 1);
    }

    #[test]
    fn page_loaded_and_routes_from_a_provider_frame_are_queued() {
        let mut r = rig();
        r.policy
            .page_loaded("https://app.slack.com/client/T01ABCDEF/C1");
        r.policy.page_loaded("garbage");
        r.policy.script_message(
            "https://app.slack.com/signin",
            "https://app.slack.com/client/T01ABCDEF/C1",
        );
        // A frame on another origin cannot report a route.
        r.policy.script_message(
            "https://evil.example.test/",
            "https://app.slack.com/client/T01ABCDEF/C1",
        );
        assert_eq!(queued(&mut r).len(), 2);
    }

    fn chooser_message() -> String {
        format!(
            "{CHOOSER_PREFIX}{}",
            r#"[{"id":"T01ABCDEF","name":"Acme","domain":"acme","link":"https://acme.slack.com/ssb/magic?t=1"}]"#
        )
    }

    #[test]
    fn a_chooser_message_lists_workspaces_and_open_team_follows_its_link_once() {
        let r = rig();
        r.policy
            .script_message("https://app.slack.com/signin", &chooser_message());
        let view = view(&r);
        let driver = view.driver();
        let teams = driver.chooser_workspaces().expect("a list");
        assert_eq!(teams[0].id, "T01ABCDEF");
        assert!(driver.open_team("T01ABCDEF").unwrap());
        assert_eq!(r.web.loads.borrow().len(), 1);
        assert!(r.web.loads.borrow()[0].contains("magic"));
        // The one-time link is gone: the client URL is loaded instead.
        assert!(!driver.open_team("T01ABCDEF").unwrap());
        assert_eq!(
            r.web.loads.borrow()[1],
            "https://app.slack.com/client/T01ABCDEF"
        );
    }

    #[test]
    fn a_chooser_message_from_another_frame_is_dropped() {
        let r = rig();
        r.policy
            .script_message("https://evil.example.test/", &chooser_message());
        assert!(r.policy.nav.chooser_workspaces().is_none());
    }

    /// The result `evaluateJavascript` gives on Android is already JSON text,
    /// with no extra wrapping: the provider's scripts return strings, so a
    /// string result arrives quoted (its content may itself be JSON), a missing
    /// value as `null`; a non-string result is not one the provider reads.
    #[test]
    fn an_android_shaped_eval_result_decodes_as_the_provider_expects() {
        let r = rig();
        let view = view(&r);
        let run = |raw: &str| {
            *r.web.eval.borrow_mut() = Some(Ok(Some(Zeroizing::new(raw.into()))));
            futures::executor::block_on(view.driver().eval("1")).unwrap()
        };
        assert_eq!(run(r#""{\"a\":1}""#), Some(r#"{"a":1}"#.into()));
        assert_eq!(run(r#"{"a":1}"#), None);
        assert_eq!(run("null"), None);
        assert_eq!(run(r#""""#), Some(String::new()));
        assert_eq!(run("42"), None);
    }

    #[test]
    fn the_snapshot_converts_to_provider_cookies_without_leaking_values() {
        let r = rig();
        *r.web.jar.borrow_mut() = vec![WebCookie {
            name: "d".into(),
            domain: ".slack.com".into(),
            value: "xoxd-secret".into(),
        }];
        let view = view(&r);
        let cookies = view.driver().cookies().unwrap();
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].name, "d");
        assert_eq!(cookies[0].domain, ".slack.com");
        assert!(!format!("{:?}", cookies[0]).contains("secret"));
    }

    #[test]
    fn a_client_page_with_the_snapshot_cookie_makes_the_session_ready() {
        let r = rig();
        *r.web.jar.borrow_mut() = vec![WebCookie {
            name: "d".into(),
            domain: ".slack.com".into(),
            value: "xoxd-abc%2Fdef".into(),
        }];
        let view = view(&r);
        let urls = futures::stream::iter([
            Url::parse("https://app.slack.com/client/T01ABCDEF/C1").unwrap()
        ]);
        let state = futures::executor::block_on(run_capture_with(
            &view.driver(),
            urls,
            &NoLookup,
            &mut Default::default(),
        ));
        assert!(matches!(state, CaptureState::SessionReady(_)), "{state:?}");
    }

    #[test]
    fn eval_decodes_the_json_text_of_the_script_result() {
        let r = rig();
        let view = view(&r);
        let run = |reply: EvalOutcome| {
            *r.web.eval.borrow_mut() = Some(reply);
            futures::executor::block_on(view.driver().eval("1"))
        };
        assert_eq!(
            run(Ok(Some(Zeroizing::new("\"hello\"".into())))).unwrap(),
            Some("hello".into())
        );
        assert_eq!(run(Ok(Some(Zeroizing::new("null".into())))).unwrap(), None);
        assert_eq!(run(Ok(None)).unwrap(), None);
        assert!(run(Err("gone".into())).is_err());
    }

    struct IdleHost(Arc<i18n::Localizer>);
    struct NoWindow;
    impl raw_window_handle::HasWindowHandle for NoWindow {
        fn window_handle(
            &self,
        ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
            Err(raw_window_handle::HandleError::NotSupported)
        }
    }
    impl sign_in::HostWindow for NoWindow {
        fn size(&self) -> (f32, f32) {
            (0.0, 0.0)
        }
    }
    impl sign_in::LocalizerSource for IdleHost {
        fn localizer(&self) -> Arc<i18n::Localizer> {
            self.0.clone()
        }
    }
    impl SignInHost for IdleHost {
        fn window(&self) -> &dyn sign_in::HostWindow {
            &NoWindow
        }
        fn url_opener(&self) -> Rc<dyn Fn(&str)> {
            Rc::new(|_| {})
        }
    }

    #[test]
    fn run_loads_the_sign_in_page_first() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let sign_in = Rc::new(SlackSignIn::new(
            rt.handle().clone(),
            std::path::PathBuf::from("accounts.json"),
            Arc::new(slack_auth::MemoryStore::default()),
        ));
        let web = SlackWeb { sign_in };
        let (urls_tx, urls) = mpsc::unbounded();
        let (progress, _rx) = mpsc::unbounded();
        let policy = web.policy(urls_tx, Arc::new(|_: &str| {}));
        let handle = Rc::new(FakeWeb::default());
        let localizer = Arc::new(
            i18n::Localizer::new(vec!["en".parse().unwrap()], &[crate::catalog()]).unwrap(),
        );
        let task = web.run(
            "window",
            policy,
            handle.clone(),
            urls,
            progress,
            &IdleHost(localizer),
        );
        assert_eq!(*handle.loads.borrow(), [slack_auth::webview::SIGNIN]);
        drop(task);
    }

    #[test]
    fn a_handoff_page_the_app_never_echoes_does_not_swallow_a_later_handoff() {
        let mut r = rig();
        let view = view(&r);
        let page = Url::parse("https://acme.slack.com/ssb/redirect").unwrap();
        view.driver().show_handoff_page(&page).unwrap();
        assert_eq!(r.web.loads.borrow()[0], page.as_str());
        // Android: `loadUrl` does not come back through `should_load`. The next
        // handoff reaches the capture instead of loading in the view.
        assert!(!r.policy.should_load("https://other.slack.com/ssb/redirect"));
        assert_eq!(queued(&mut r).len(), 1);
        assert!(!r.policy.should_load("https://third.slack.com/ssb/redirect"));
        assert_eq!(queued(&mut r).len(), 1);
    }

    #[test]
    fn a_handoff_page_the_app_echoes_loads_again_without_a_report() {
        let mut r = rig();
        let view = view(&r);
        let page = Url::parse("https://acme.slack.com/ssb/redirect").unwrap();
        view.driver().show_handoff_page(&page).unwrap();
        // iOS: the load comes back through the delegate, possibly more than once.
        assert!(r.policy.should_load(page.as_str()));
        assert!(r.policy.should_load(page.as_str()));
        assert!(queued(&mut r).is_empty());
    }

    #[test]
    fn the_view_is_closed_when_the_last_owner_drops_it() {
        let r = rig();
        let view = view(&r);
        view.sign_in_done();
        assert!(!r.policy.nav.is_signing_in());
        drop(view);
        assert_eq!(r.web.done.get(), 1);
    }

    #[test]
    fn dropping_the_view_ends_sign_in_before_it_closes_the_web_view() {
        let r = rig();
        *r.web.watch.borrow_mut() = Some(r.policy.clone());
        let view = view(&r);
        assert!(r.policy.nav.is_signing_in());
        drop(view);
        assert_eq!(r.web.done.get(), 1);
        assert_eq!(r.web.armed_at_done.get(), Some(false));
    }
}
