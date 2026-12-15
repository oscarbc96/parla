//! The provider registry of the mobile bridge: the only file in this crate that
//! names a provider (the core boundary test exempts it, like
//! `apps/desktop/src/providers.rs`). Wired providers come from their
//! `sign_in::SignIn` impls, the same source as the desktop provider picker;
//! planned ones are neutral data
//! (`sign_in::PLANNED_SERVICES`).

use std::any::Any;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use futures::future::LocalBoxFuture;
use sign_in::{HostTask, RefreshStep, SignIn, SignInError, SignInHost, SignInResult, SignInText};
use slack_auth::webview::{
    AdderWebview, CHOOSER_HOOK_SCRIPT, CHOOSER_PREFIX, ChooserList, NavDecision, NewWindowAction,
    ROUTE_HOOK_SCRIPT, RawCookie, WebviewDriver, allow_navigation, chooser_list, decode_eval,
    new_window_action, spa_route, web_user_agent,
};
use slack_auth::{AuthError, KeychainStore};
use url::Url;

use crate::signin::{KeychainAdapter, PlatformHost, PlatformKeychain, ProviderEntry};
use crate::web::{WebHandle, WebPolicy, WebSignIn, WebViewSetup};

/// One service on the "Choose where you chat" screen, ready to show.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SignInOption {
    /// A stable id (`slack`, `native`, `teams`...), never shown.
    pub id: String,
    /// The brand name, shown as is.
    pub name: String,
    /// Two letters for the tile.
    pub initials: String,
    /// One line under the name, in the current language.
    pub description: String,
    /// Wired providers can be signed in to; planned ones are listed dimmed.
    pub available: bool,
    /// Capability chip labels in the current language; empty for planned ones.
    pub capabilities: Vec<String>,
}

/// The provider catalogs the descriptions and labels resolve through.
pub(crate) fn catalogs() -> Vec<&'static i18n::Catalog> {
    vec![slack::catalog(), native::catalog()]
}

/// What a wired provider's sign-in says about itself, before localising: read
/// once per core, then turned into view-ready text on every call so a language
/// change shows without rebuilding anything.
pub(crate) struct ProviderMeta {
    id: &'static str,
    name: String,
    initials: String,
    description: Option<sign_in::SignInText>,
    capabilities: &'static [sign_in::Capability],
}

fn meta_of(id: &'static str, sign_in: &dyn SignIn) -> ProviderMeta {
    let name = sign_in.provider_name();
    ProviderMeta {
        id,
        initials: sign_in::provider_initials(&name),
        description: sign_in.provider_description(),
        capabilities: sign_in.provider_capabilities(),
        name,
    }
}

/// The metadata of the wired providers. Only names, descriptions and
/// capabilities are read: no sign-in runs, so the runtime handle, paths and
/// stores are never used. The sign-ins are built on a thread of their own with
/// its own current-thread runtime, so this cannot panic inside the caller's
/// tokio context, and nothing of them outlives the call.
pub(crate) fn provider_meta() -> Vec<ProviderMeta> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .build()
                    .expect("a current-thread runtime");
                let handle = rt.handle().clone();
                let slack_in = slack::SlackSignIn::new(
                    handle.clone(),
                    std::path::PathBuf::new(),
                    Arc::new(slack_auth::MemoryStore::default()),
                );
                let native_in = native::NativeSignIn::new(
                    handle,
                    std::path::PathBuf::new(),
                    Arc::new(native::MemorySecrets::default()),
                );
                vec![meta_of("slack", &slack_in), meta_of("native", &native_in)]
            })
            .join()
            .expect("the provider metadata thread")
    })
}

/// The sign-in screen's content: what can be picked, what is only planned, and
/// the service selected when the screen opens.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SignInSections {
    /// Wired providers, in order.
    pub available: Vec<SignInOption>,
    /// Roadmap services, shown dimmed and never selectable.
    pub planned: Vec<SignInOption>,
    /// The first available provider; `None` when nothing is wired.
    pub default_id: Option<String>,
}

/// The selection after the user picks `picked`: `Some(picked)` when it is the
/// id of an available service, otherwise `current` unchanged. A planned or
/// unknown id never becomes the selection; both apps call this instead of
/// repeating the rule.
#[uniffi::export]
pub fn sign_in_selection(
    sections: SignInSections,
    current: Option<String>,
    picked: String,
) -> Option<String> {
    if sections.available.iter().any(|o| o.id == picked) {
        Some(picked)
    } else {
        current
    }
}

/// The sections in the language of `l`.
pub(crate) fn sign_in_sections(meta: &[ProviderMeta], l: &i18n::Localizer) -> SignInSections {
    let (available, planned): (Vec<_>, Vec<_>) = sign_in_options(meta, l)
        .into_iter()
        .partition(|o| o.available);
    SignInSections {
        default_id: available.first().map(|o| o.id.clone()),
        available,
        planned,
    }
}

/// The options in the language of `l`: wired providers first, then the planned.
fn sign_in_options(meta: &[ProviderMeta], l: &i18n::Localizer) -> Vec<SignInOption> {
    let mut out: Vec<SignInOption> = meta
        .iter()
        .map(|m| SignInOption {
            id: m.id.into(),
            name: m.name.clone(),
            initials: m.initials.clone(),
            description: m
                .description
                .as_ref()
                .map(|d| d.resolve(l))
                .unwrap_or_default(),
            available: true,
            capabilities: m.capabilities.iter().map(|c| c.label(l)).collect(),
        })
        .collect();
    out.extend(sign_in::PLANNED_SERVICES.iter().map(|p| SignInOption {
        id: p.id.into(),
        name: p.name.into(),
        initials: sign_in::provider_initials(p.name),
        description: p.description(l),
        available: false,
        capabilities: Vec::new(),
    }));
    out
}

/// The wired providers' sign-ins over the app's keychain, with their account
/// files under `data_dir` (`accounts.json`, `native_accounts.json`, as the
/// desktop). Built on the bridge thread: the sign-ins are `!Send`.
pub(crate) fn wired(
    rt: tokio::runtime::Handle,
    data_dir: &Path,
    keychain: Arc<dyn PlatformKeychain>,
) -> Vec<ProviderEntry> {
    let adapter = KeychainAdapter::new(keychain);
    let slack_in = slack::SlackSignIn::new(
        rt.clone(),
        data_dir.join("accounts.json"),
        Arc::new(KeychainStore::new(adapter.clone())),
    );
    let native_in = native::NativeSignIn::new(
        rt,
        data_dir.join("native_accounts.json"),
        Arc::new(native::KeychainSecrets::new(adapter)),
    );
    let slack_in = Rc::new(slack_in);
    let slack_web = SlackWeb {
        sign_in: slack_in.clone(),
    };
    vec![
        ProviderEntry::new("slack", slack_in as Rc<dyn SignIn>).with_web(Rc::new(slack_web)),
        ProviderEntry::new("native", Rc::new(native_in)),
    ]
}

/// The origins whose frames may post script messages: the ones the policy
/// accepts ([`spa_route`], [`chooser_list`]).
const MESSAGE_ORIGINS: [&str; 2] = ["https://slack.com", "https://app.slack.com"];

/// The state of one web sign-in the app's threads and the run share (what the
/// desktop webview keeps in its handler closures).
struct SlackPolicy {
    during_sign_in: AtomicBool,
    /// Set to let one handoff page load as is.
    show_handoff: AtomicBool,
    /// The workspaces the provider's chooser listed, with their one-time links.
    chooser: Mutex<Option<ChooserList>>,
    urls: UnboundedSender<String>,
    host: Arc<dyn PlatformHost>,
}

impl SlackPolicy {
    fn queue(&self, url: &Url) {
        let _ = self.urls.unbounded_send(url.to_string());
    }

    fn chooser(&self) -> std::sync::MutexGuard<'_, Option<ChooserList>> {
        self.chooser.lock().unwrap_or_else(|p| p.into_inner())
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
        match allow_navigation(&url, self.during_sign_in.load(Ordering::Relaxed)) {
            NavDecision::Allow => {
                self.queue(&url);
                true
            }
            NavDecision::OpenExternally => {
                self.host.open_url(url.to_string());
                false
            }
            NavDecision::Block => false,
            NavDecision::Handoff => {
                // Not loaded: the capture sends the view to the web client. The
                // one fallback load of the page itself passes through. Scheme
                // first, so a deep link cannot use up the flag.
                let page =
                    url.scheme() == "https" && self.show_handoff.swap(false, Ordering::Relaxed);
                if !page {
                    self.queue(&url);
                }
                page
            }
        }
    }

    fn new_window(&self, url: &str) -> bool {
        let Ok(url) = Url::parse(url) else {
            return false;
        };
        match new_window_action(&url, self.during_sign_in.load(Ordering::Relaxed)) {
            NewWindowAction::LoadHere => return true,
            NewWindowAction::Handoff => self.queue(&url),
            NewWindowAction::OpenExternally => self.host.open_url(url.to_string()),
            NewWindowAction::Drop => {}
        }
        false
    }

    fn page_loaded(&self, url: &str) {
        // Only https pages are sign-in pages: `about:blank`, `data:` and other
        // schemes the view reports are not.
        if let Ok(url) = Url::parse(url)
            && url.scheme() == "https"
        {
            self.queue(&url);
        }
    }

    fn script_message(&self, frame_url: &str, body: &str) {
        if body.starts_with(CHOOSER_PREFIX) {
            if let Some(list) = chooser_list(frame_url, body) {
                *self.chooser() = Some(list);
            }
            return;
        }
        if let Some(url) = spa_route(frame_url, body) {
            self.queue(&url);
        }
    }
}

/// The Slack provider's web sign-in: the shared sign-in plus the neutral
/// per-session pieces. The policy state lives in the session (`policy` makes
/// it, `run` receives it back), so any number of sessions can be started.
struct SlackWeb {
    sign_in: Rc<slack::SlackSignIn>,
}

impl WebSignIn for SlackWeb {
    fn options(&self) -> Vec<sign_in::SignInOption> {
        vec![slack::sign_in::web_option()]
    }

    fn setup(&self) -> WebViewSetup {
        WebViewSetup {
            user_agent: Some(web_user_agent()),
            init_scripts: vec![ROUTE_HOOK_SCRIPT.into(), CHOOSER_HOOK_SCRIPT.into()],
            message_handler: "ipc".into(),
            ephemeral: true,
            allowed_message_origins: MESSAGE_ORIGINS.map(String::from).to_vec(),
        }
    }

    fn closed_text(&self) -> SignInText {
        i18n::LocalizedText::new("slack", "signin-error-closed").into()
    }

    fn policy(
        &self,
        urls: UnboundedSender<String>,
        host: Arc<dyn PlatformHost>,
    ) -> Arc<dyn WebPolicy> {
        Arc::new(SlackPolicy {
            during_sign_in: AtomicBool::new(true),
            show_handoff: AtomicBool::new(false),
            chooser: Mutex::new(None),
            urls,
            host,
        })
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
        let view = Rc::new(FfiLoginWebview { web, policy });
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

/// The provider's webview over the app's [`WebHandle`].
struct FfiLoginWebview {
    web: Rc<dyn WebHandle>,
    policy: Arc<SlackPolicy>,
}

impl AdderWebview for FfiLoginWebview {
    type Driver<'a> = FfiDriver<'a>;

    fn driver(&self) -> FfiDriver<'_> {
        FfiDriver {
            web: &*self.web,
            policy: &self.policy,
        }
    }

    fn set_visible(&self, visible: bool) -> Result<(), AuthError> {
        self.web.set_visible(visible);
        Ok(())
    }

    fn sign_in_done(&self) {
        self.policy.during_sign_in.store(false, Ordering::Relaxed);
    }
}

impl Drop for FfiLoginWebview {
    fn drop(&mut self) {
        // The last owner closes the view (idempotent).
        self.web.done();
    }
}

struct FfiDriver<'a> {
    web: &'a dyn WebHandle,
    policy: &'a SlackPolicy,
}

impl WebviewDriver for FfiDriver<'_> {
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
        self.policy.chooser().as_ref().map(|c| c.teams.clone())
    }

    fn open_team(&self, team_id: &str) -> Result<bool, AuthError> {
        // A one-time link: taken out so it is followed once.
        let link = self
            .policy
            .chooser()
            .as_mut()
            .and_then(|c| c.links.remove(team_id));
        if let Some(link) = link {
            let url = Url::parse(&link).map_err(|_| AuthError::Webview("bad link".into()))?;
            self.load(&url)?;
            return Ok(true);
        }
        let target = Url::parse(&format!("https://app.slack.com/client/{team_id}"))
            .map_err(|_| AuthError::Webview("bad team id".into()))?;
        self.load(&target).map(|()| false)
    }

    fn show_handoff_page(&self, url: &Url) -> Result<(), AuthError> {
        if url.scheme() != "https" {
            return Ok(());
        }
        self.policy.show_handoff.store(true, Ordering::Relaxed);
        self.load(url)
    }
}

/// The wired provider and option whose form is a manual entry with fields,
/// steps, a warning and a copy snippet, so tests outside this file need not
/// name a provider.
#[doc(hidden)]
pub const MANUAL_FORM: (&str, &str) = ("slack", "paste");

/// The native provider's secret store over `keychain`, for tests of its layout.
#[doc(hidden)]
pub fn wired_secret_store(keychain: Arc<dyn PlatformKeychain>) -> Arc<dyn native::SecretStore> {
    Arc::new(native::KeychainSecrets::new(KeychainAdapter::new(keychain)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::{CookieSnapshot, EvalOutcome, WebCookie};
    use slack_auth::webview::{CaptureState, NoLookup, run_capture_with};
    use std::cell::RefCell;
    use zeroize::Zeroizing;

    fn english() -> i18n::Localizer {
        let mut catalogs = catalogs();
        catalogs.push(&crate::CATALOG);
        i18n::Localizer::new(vec!["en".parse().unwrap()], &catalogs).unwrap()
    }

    #[test]
    fn available_options_come_from_the_registered_sign_ins() {
        let options = sign_in_options(&provider_meta(), &english());
        let slack = options.iter().find(|o| o.id == "slack").expect("slack");
        assert_eq!(slack.name, "Slack");
        assert_eq!(slack.description, "Workspaces and Enterprise Grid");
        assert_eq!(
            slack.capabilities,
            ["Messages", "Threads", "Live calls", "Files"]
        );
        let native = options.iter().find(|o| o.id == "native").expect("native");
        assert_eq!(native.name, "Parla Server");
        assert_eq!(native.initials, "PS");
        assert_eq!(
            native.capabilities,
            ["Messages", "Threads", "Calls", "Files"]
        );
    }

    #[test]
    fn sections_list_wired_providers_then_planned_in_order() {
        let options = sign_in_options(&provider_meta(), &english());
        let ids: Vec<&str> = options.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(ids[..2], ["slack", "native"]);
        assert_eq!(ids[2], "teams");
    }

    #[test]
    fn metadata_builds_inside_a_tokio_runtime() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let meta = rt.block_on(async { provider_meta() });
        assert!(meta.iter().any(|m| m.id == "slack"));
    }

    #[derive(Default)]
    struct Host(Mutex<Vec<String>>);

    impl PlatformHost for Host {
        fn open_url(&self, url: String) {
            self.0.lock().unwrap().push(url);
        }
    }

    #[derive(Default)]
    struct FakeWeb {
        loads: RefCell<Vec<String>>,
        jar: RefCell<Vec<WebCookie>>,
        eval: RefCell<Option<EvalOutcome>>,
        done: std::cell::Cell<u32>,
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
        }
    }

    struct Rig {
        policy: Arc<SlackPolicy>,
        host: Arc<Host>,
        queued: UnboundedReceiver<String>,
        web: Rc<FakeWeb>,
    }

    fn rig() -> Rig {
        let (tx, queued) = mpsc::unbounded();
        let host = Arc::new(Host::default());
        let policy = Arc::new(SlackPolicy {
            during_sign_in: AtomicBool::new(true),
            show_handoff: AtomicBool::new(false),
            chooser: Mutex::new(None),
            urls: tx,
            host: host.clone(),
        });
        Rig {
            policy,
            host,
            queued,
            web: Rc::new(FakeWeb::default()),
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
        assert!(r.host.0.lock().unwrap().is_empty());
    }

    #[test]
    fn policy_opens_other_hosts_in_the_browser_after_sign_in() {
        let mut r = rig();
        r.policy.during_sign_in.store(false, Ordering::Relaxed);
        assert!(!r.policy.should_load("https://idp.example.test/login"));
        assert_eq!(r.host.0.lock().unwrap().len(), 1);
        assert!(queued(&mut r).is_empty());
    }

    #[test]
    fn policy_queues_a_handoff_instead_of_loading_it_and_lets_one_page_through() {
        let mut r = rig();
        assert!(!r.policy.should_load("slack://T01ABCDEF/open"));
        assert_eq!(queued(&mut r).len(), 1);
        r.policy.show_handoff.store(true, Ordering::Relaxed);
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
        r.policy.during_sign_in.store(false, Ordering::Relaxed);
        assert!(!r.policy.new_window("https://idp.example.test/"));
        assert!(!r.policy.new_window("http://app.slack.com/"));
        assert!(!r.policy.new_window("garbage"));
        assert_eq!(r.host.0.lock().unwrap().len(), 1);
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
        let view = FfiLoginWebview {
            web: r.web.clone(),
            policy: r.policy.clone(),
        };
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
        assert!(r.policy.chooser().is_none());
    }

    /// The result `evaluateJavascript` gives on Android is already JSON text,
    /// with no extra wrapping: the provider's scripts return strings, so a
    /// string result arrives quoted (its content may itself be JSON), a missing
    /// value as `null`; a non-string result is not one the provider reads.
    #[test]
    fn an_android_shaped_eval_result_decodes_as_the_provider_expects() {
        let r = rig();
        let view = FfiLoginWebview {
            web: r.web.clone(),
            policy: r.policy.clone(),
        };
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
        let view = FfiLoginWebview {
            web: r.web.clone(),
            policy: r.policy.clone(),
        };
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
        let view = FfiLoginWebview {
            web: r.web.clone(),
            policy: r.policy.clone(),
        };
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
        let view = FfiLoginWebview {
            web: r.web.clone(),
            policy: r.policy.clone(),
        };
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

    #[test]
    fn the_view_is_closed_when_the_last_owner_drops_it() {
        let r = rig();
        let view = FfiLoginWebview {
            web: r.web.clone(),
            policy: r.policy.clone(),
        };
        view.sign_in_done();
        assert!(!r.policy.during_sign_in.load(Ordering::Relaxed));
        drop(view);
        assert_eq!(r.web.done.get(), 1);
    }

    fn slack_web(rt: &tokio::runtime::Runtime) -> SlackWeb {
        SlackWeb {
            sign_in: Rc::new(slack::SlackSignIn::new(
                rt.handle().clone(),
                std::path::PathBuf::new(),
                Arc::new(slack_auth::MemoryStore::default()),
            )),
        }
    }

    /// Runs `web.run` with `policy` over `urls` until the URL queue closes.
    fn run_to_end(
        rt: &tokio::runtime::Runtime,
        web: &SlackWeb,
        policy: Arc<dyn WebPolicy>,
        fake: Rc<FakeWeb>,
        urls: Vec<&str>,
    ) -> Result<SignInResult, SignInError> {
        let (tx, rx) = mpsc::unbounded();
        for u in urls {
            tx.unbounded_send(u.to_string()).unwrap();
        }
        drop(tx);
        let (progress, _progress_rx) = mpsc::unbounded();
        let host = crate::signin::test_host(Arc::new(english()));
        let task = web.run("window", policy, fake, rx, progress, &host);
        rt.block_on(task)
    }

    #[test]
    fn two_sessions_keep_their_own_policy_and_a_foreign_one_is_refused() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let web = slack_web(&rt);
        let host = Arc::new(Host::default());
        let (tx_a, mut rx_a) = mpsc::unbounded();
        let (tx_b, mut rx_b) = mpsc::unbounded();
        let a = web.policy(tx_a, host.clone());
        let b = web.policy(tx_b, host);
        assert!(!Arc::ptr_eq(&a, &b));
        assert!(a.should_load("https://app.slack.com/signin"));
        assert!(rx_a.try_recv().is_ok());
        assert!(rx_b.try_recv().is_err());
        // `run` recovers its own policy from the Arc it is handed.
        assert!(b.clone().as_any().downcast::<SlackPolicy>().is_ok());
        // A policy of another provider is not one this run can drive.
        struct Foreign;
        impl WebPolicy for Foreign {
            fn as_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
                self
            }
            fn should_load(&self, _: &str) -> bool {
                false
            }
            fn new_window(&self, _: &str) -> bool {
                false
            }
            fn page_loaded(&self, _: &str) {}
            fn script_message(&self, _: &str, _: &str) {}
        }
        let out = run_to_end(
            &rt,
            &web,
            Arc::new(Foreign),
            Rc::new(FakeWeb::default()),
            vec![],
        );
        assert!(matches!(out, Err(SignInError::Failed(_))));
    }

    #[test]
    fn the_forward_future_drops_unparsable_urls_and_the_run_goes_on_alone() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let web = slack_web(&rt);
        let r = rig();
        let policy = web.policy(mpsc::unbounded().0, r.host.clone());
        // The queue holds an unparsable URL and a harmless page, then closes:
        // the forward future ends first and the run is still awaited to its
        // own end (the capture ends with its URL stream), never cut short.
        let out = run_to_end(
            &rt,
            &web,
            policy,
            r.web.clone(),
            vec!["not a url", "https://app.slack.com/signin"],
        );
        assert!(matches!(out, Err(SignInError::Failed(_))), "the run ended");
        assert!(r.web.loads.borrow().is_empty());
    }

    #[test]
    fn the_setup_mirrors_the_desktop_webview() {
        let web = SlackWeb {
            sign_in: Rc::new(slack::SlackSignIn::new(
                tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap()
                    .handle()
                    .clone(),
                std::path::PathBuf::new(),
                Arc::new(slack_auth::MemoryStore::default()),
            )),
        };
        let s = web.setup();
        assert_eq!(s.init_scripts.len(), 2);
        assert!(s.ephemeral);
        assert_eq!(s.message_handler, "ipc");
        assert_eq!(web.options()[0].id, "window");
    }
}
