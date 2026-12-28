//! Sign-in screen, expiry banner and sign out in the main window, against a
//! fake provider and a fake `SignIn`: no webview, network or keychain.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use components::onboarding::OnboardingStep;
use components::sign_in::{Candidate, SignIn, SignInError, SignInOption, SignInResult, SignInText};
use components::workspace_picker::{RefreshOutcome, RefreshStep};
use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, msg, uid};
use domain::{
    ChatProvider, ContentParser, ExtCodec, ProviderError, ProviderEvent, ProviderFactory,
};
use futures::channel::mpsc::UnboundedSender;
use futures::future::BoxFuture;
use gpui::{App, AppContext as _, TestAppContext, VisualContext as _, VisualTestContext};
use parla::providers::ProviderRegistry;
use parla::root_view::{Phase, RootView};
use parla::workspaces::{Workspaces, WorkspacesHandle};
use settings::{ConfigPaths, ProviderId, WorkspaceKey};
use store::{MemoryStore, Store};

/// Accounts appear after `signed_in` is set; `start` fails with an expired
/// session while `expired` is set.
struct LateFactory {
    inner: FakeFactory,
    provider: Arc<FakeProvider>,
    signed_in: Arc<AtomicBool>,
    expired: Arc<AtomicBool>,
    offline: Arc<AtomicBool>,
    starts: Arc<AtomicU32>,
}

impl ProviderFactory for LateFactory {
    fn catalog(&self) -> &'static i18n::Catalog {
        domain::test_support::fake_catalog()
    }

    fn id(&self) -> &ProviderId {
        self.inner.id()
    }
    fn display_name(&self) -> &str {
        "Fake"
    }
    fn accounts(&self) -> Vec<WorkspaceKey> {
        if self.signed_in.load(Ordering::SeqCst) {
            vec![self.provider.workspace().clone()]
        } else {
            vec![]
        }
    }
    fn start(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Arc<dyn ChatProvider>, ProviderError>> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        if self.expired.load(Ordering::SeqCst) {
            return Box::pin(async { Err(ProviderError::SessionExpired) });
        }
        if self.offline.load(Ordering::SeqCst) {
            return Box::pin(async { Err(ProviderError::Network("offline".into())) });
        }
        let p = self.provider.clone() as Arc<dyn ChatProvider>;
        let ws = ws.clone();
        Box::pin(async move {
            assert_eq!(&ws, p.workspace());
            Ok(p)
        })
    }
    fn ext_codec(&self) -> Arc<dyn ExtCodec> {
        self.inner.ext_codec()
    }
    fn content_parser(&self) -> Arc<dyn ContentParser> {
        self.inner.content_parser()
    }
}

pub(crate) struct FakeSignIn {
    pub(crate) key: WorkspaceKey,
    pub(crate) signed_in: Arc<AtomicBool>,
    pub(crate) expired: Arc<AtomicBool>,
    pub(crate) runs: Rc<RefCell<u32>>,
    pub(crate) outs: Rc<RefCell<Vec<WorkspaceKey>>>,
}

impl SignIn for FakeSignIn {
    fn provider_name(&self) -> String {
        "Fake".into()
    }
    fn notice(&self) -> Vec<SignInText> {
        vec![]
    }
    fn options(&self) -> Vec<SignInOption> {
        vec![SignInOption {
            id: "window".into(),
            label: "Sign in with browser window".into(),
            fields: vec![],
            help: None,
            copy: None,
        }]
    }
    fn run(
        &self,
        _: &str,
        _: Vec<(String, String)>,
        _: UnboundedSender<RefreshStep>,
        _: &dyn components::sign_in::SignInHost,
    ) -> components::sign_in::HostTask<Result<SignInResult, SignInError>> {
        *self.runs.borrow_mut() += 1;
        self.signed_in.store(true, Ordering::SeqCst);
        self.expired.store(false, Ordering::SeqCst);
        components::sign_in::host_ready(Ok(SignInResult::Workspaces(vec![Candidate {
            key: self.key.clone(),
            name: "w1".into(),
            ready: true,
        }])))
    }
    fn sign_out(&self, ws: &WorkspaceKey) -> components::sign_in::HostTask<Result<(), String>> {
        self.outs.borrow_mut().push(ws.clone());
        self.signed_in.store(false, Ordering::SeqCst);
        components::sign_in::host_ready(Ok(()))
    }
}

struct Fixture {
    registry: ProviderRegistry,
    provider: Arc<FakeProvider>,
    signed_in: Arc<AtomicBool>,
    expired: Arc<AtomicBool>,
    offline: Arc<AtomicBool>,
    starts: Arc<AtomicU32>,
    runs: Rc<RefCell<u32>>,
    outs: Rc<RefCell<Vec<WorkspaceKey>>>,
}

fn fixture(signed_in: bool, expired: bool) -> Fixture {
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")));
    provider.add_conversation(conv("C1", "general"));
    provider.add_member(member("u1", "Me"));
    let signed_in = Arc::new(AtomicBool::new(signed_in));
    let expired = Arc::new(AtomicBool::new(expired));
    let starts = Arc::new(AtomicU32::new(0));
    let offline = Arc::new(AtomicBool::new(false));
    let runs = Rc::default();
    let outs = Rc::default();
    let mut registry = ProviderRegistry::new();
    registry.add(LateFactory {
        inner: FakeFactory::default(),
        provider: provider.clone(),
        signed_in: signed_in.clone(),
        expired: expired.clone(),
        offline: offline.clone(),
        starts: starts.clone(),
    });
    registry.add_sign_in(Rc::new(FakeSignIn {
        key: provider.workspace().clone(),
        signed_in: signed_in.clone(),
        expired: expired.clone(),
        runs: Rc::clone(&runs),
        outs: Rc::clone(&outs),
    }));
    Fixture {
        registry,
        provider,
        signed_in,
        expired,
        offline,
        starts,
        runs,
        outs,
    }
}

fn init(cx: &mut TestAppContext) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        // Tests never depend on the OS language.
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    dir
}

fn store() -> Arc<dyn Store> {
    Arc::new(MemoryStore::default())
}

#[gpui::test]
async fn no_accounts_shows_sign_in_and_success_starts_session(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let f = fixture(false, false);
    let (view, cx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert_eq!(*v.phase(), Phase::NoAccounts);
        assert!(v.sign_in_screen().is_some());
    });
    let screen = view.read_with(cx, |v, _| v.sign_in_screen().unwrap().clone());
    screen.update_in(cx, |s, window, cx| s.choose("window", window, cx));
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert_eq!(*v.phase(), Phase::Ready);
        assert!(v.session().is_some());
        assert!(v.sign_in_screen().is_none());
    });
}

#[gpui::test]
async fn expired_shows_banner_and_reauth_restarts_keeping_conversation(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let f = fixture(true, false);
    let (view, cx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    cx.run_until_parked();
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    assert!(!view.update(cx, |v, cx| v.expiry_banner_visible(cx)));

    f.expired.store(true, Ordering::SeqCst);
    f.provider.push_event(ProviderEvent::SessionExpired);
    cx.run_until_parked();
    assert!(view.update(cx, |v, cx| v.expiry_banner_visible(cx)));

    view.update_in(cx, |v, window, cx| v.sign_in_again(window, cx));
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, _| v.sign_in_screen().is_some()));
    let screen = view.read_with(cx, |v, _| v.sign_in_screen().unwrap().clone());
    screen.update_in(cx, |s, window, cx| s.choose("window", window, cx));
    cx.run_until_parked();
    assert_eq!(*f.runs.borrow(), 1);
    view.read_with(cx, |v, cx| {
        assert_eq!(*v.phase(), Phase::Ready);
        assert!(v.sign_in_screen().is_none());
        assert_eq!(v.shown_conversation(cx), Some(&cid("C1")));
    });
    assert!(!view.update(cx, |v, cx| v.expiry_banner_visible(cx)));
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

#[gpui::test]
async fn ending_soon_shows_the_warning_banner_and_expiry_replaces_it(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let f = fixture(true, false);
    let (view, cx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    cx.run_until_parked();
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    assert!(!view.update(cx, |v, cx| v.expiring_banner_visible(cx)));

    f.provider
        .push_event(ProviderEvent::SessionExpiresAt(Some(unix_now() + 600)));
    cx.run_until_parked();
    assert!(view.update(cx, |v, cx| v.expiring_banner_visible(cx)));
    assert!(!session.read_with(cx, |s, _| s.expiry_wake_pending()));

    f.provider.push_event(ProviderEvent::SessionExpired);
    cx.run_until_parked();
    assert!(!view.update(cx, |v, cx| v.expiring_banner_visible(cx)));
    assert!(view.update(cx, |v, cx| v.expiry_banner_visible(cx)));
}

#[gpui::test]
async fn a_far_deadline_arms_one_timer_and_no_banner(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let f = fixture(true, false);
    let (view, cx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    cx.run_until_parked();
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());

    let far = unix_now() + domain::SESSION_EXPIRY_LEAD_SECS + 3600;
    f.provider
        .push_event(ProviderEvent::SessionExpiresAt(Some(far)));
    cx.run_until_parked();
    assert!(!view.update(cx, |v, cx| v.expiring_banner_visible(cx)));
    assert!(session.read_with(cx, |s, _| s.expiry_wake_pending()));

    // A new deadline replaces the timer; no deadline drops it.
    f.provider.push_event(ProviderEvent::SessionExpiresAt(None));
    cx.run_until_parked();
    assert!(!session.read_with(cx, |s, _| s.expiry_wake_pending()));
}

#[derive(Clone, Default)]
struct ExpiredNotifier(Rc<RefCell<Vec<WorkspaceKey>>>);

impl parla::notifications::Notifier for ExpiredNotifier {
    fn show(&self, _: &domain::notify::Notification, _: &mut App) {}
    fn dismiss_conversation(&self, _: &WorkspaceKey, _: &domain::ConversationId, _: &mut App) {}
    fn set_badge(&self, _: Option<u32>, _: &mut App) {}
    fn show_session_expired(&self, n: &domain::notify::SessionExpiredNotice, _: &mut App) {
        self.0.borrow_mut().push(n.workspace.clone());
    }
}

#[gpui::test]
async fn expired_at_startup_posts_one_notification(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let notifier = ExpiredNotifier::default();
    cx.update(|cx| parla::notifications::Notifications::new(Rc::new(notifier.clone())).install(cx));
    let f = fixture(true, true);
    let (_view, cx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    cx.run_until_parked();
    assert_eq!(*notifier.0.borrow(), vec![f.provider.workspace().clone()]);
}

#[gpui::test]
async fn expired_at_startup_offers_sign_in_again(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let f = fixture(true, true);
    let (view, cx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |v, _| v.phase().clone()), Phase::Expired);
    assert!(view.update(cx, |v, cx| v.expiry_banner_visible(cx)));
    view.update_in(cx, |v, window, cx| v.sign_in_again(window, cx));
    cx.run_until_parked();
    let screen = view.read_with(cx, |v, _| v.sign_in_screen().unwrap().clone());
    screen.update_in(cx, |s, window, cx| s.choose("window", window, cx));
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |v, _| v.phase().clone()), Phase::Ready);
}

#[gpui::test]
async fn sign_out_deletes_secrets_and_returns_to_sign_in(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let f = fixture(true, false);
    let (view, cx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    cx.run_until_parked();
    view.update_in(cx, |v, window, cx| v.sign_out(window, cx));
    cx.run_until_parked();
    assert_eq!(*f.outs.borrow(), vec![f.provider.workspace().clone()]);
    assert!(!f.signed_in.load(Ordering::SeqCst));
    view.read_with(cx, |v, _| {
        assert_eq!(*v.phase(), Phase::NoAccounts);
        assert!(v.session().is_none());
        assert!(v.sign_in_screen().is_some());
    });
}

#[gpui::test]
async fn add_workspace_opens_its_own_window_and_the_main_window_keeps_working(
    cx: &mut TestAppContext,
) {
    let _dir = init(cx);
    let f = fixture(true, false);
    let (view, cx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);

    view.update_in(cx, |v, window, cx| v.add_workspace(window, cx));
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 2, "sign-in window");
    view.read_with(cx, |v, _| {
        assert_eq!(*v.phase(), Phase::Ready);
        assert!(v.session().is_some(), "the main window keeps the workspace");
        assert!(v.sign_in_screen().is_some());
    });
    // The main window still renders the workspace, not the sign-in screen.
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("workspace-rail").is_some());
    assert!(cx.debug_bounds("sign-in-screen").is_none());

    // A second request focuses the open window instead of opening another.
    view.update_in(cx, |v, window, cx| v.add_workspace(window, cx));
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 2);
}

#[gpui::test]
async fn two_add_workspace_calls_in_one_turn_open_one_window(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let f = fixture(true, false);
    let (view, cx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    cx.run_until_parked();
    view.update_in(cx, |v, window, cx| {
        v.add_workspace(window, cx);
        v.add_workspace(window, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| cx.windows().len()),
        2,
        "main plus one sign-in"
    );
}

#[gpui::test]
async fn cancelling_the_sign_in_window_closes_it_and_keeps_the_workspace(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let f = fixture(true, false);
    let (view, cx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    cx.run_until_parked();
    view.update_in(cx, |v, window, cx| v.add_workspace(window, cx));
    cx.run_until_parked();
    let screen = view.read_with(cx, |v, _| v.sign_in_screen().unwrap().clone());
    screen.update(cx, |s, cx| s.cancel(cx));
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
    view.read_with(cx, |v, _| {
        assert!(v.sign_in_screen().is_none());
        assert_eq!(*v.phase(), Phase::Ready);
    });
    // It can be opened again afterwards.
    view.update_in(cx, |v, window, cx| v.add_workspace(window, cx));
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 2);
}

#[gpui::test]
async fn signing_in_through_the_window_closes_it_and_shows_the_workspace(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let f = fixture(true, false);
    let (view, cx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    cx.run_until_parked();
    view.update_in(cx, |v, window, cx| v.add_workspace(window, cx));
    cx.run_until_parked();
    let screen = view.read_with(cx, |v, _| v.sign_in_screen().unwrap().clone());
    screen.update_in(cx, |s, window, cx| s.choose("window", window, cx));
    cx.run_until_parked();
    assert_eq!(*f.runs.borrow(), 1);
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
    view.read_with(cx, |v, _| {
        assert_eq!(*v.phase(), Phase::Ready);
        assert!(v.session().is_some());
        assert!(v.sign_in_screen().is_none());
    });
}
struct ReportingSignIn {
    key: WorkspaceKey,
}

impl SignIn for ReportingSignIn {
    fn provider_name(&self) -> String {
        "Fake".into()
    }
    fn notice(&self) -> Vec<SignInText> {
        vec![]
    }
    fn options(&self) -> Vec<SignInOption> {
        vec![SignInOption {
            id: "window".into(),
            label: "Sign in with browser window".into(),
            fields: vec![],
            help: None,
            copy: None,
        }]
    }
    fn run(
        &self,
        _: &str,
        _: Vec<(String, String)>,
        progress: UnboundedSender<RefreshStep>,
        _: &dyn components::sign_in::SignInHost,
    ) -> components::sign_in::HostTask<Result<SignInResult, SignInError>> {
        let _ = progress.unbounded_send(RefreshStep {
            id: self.key.id.0.clone(),
            outcome: RefreshOutcome::Updated(self.key.clone()),
        });
        Box::pin(std::future::pending())
    }
    fn sign_out(&self, _: &WorkspaceKey) -> components::sign_in::HostTask<Result<(), String>> {
        components::sign_in::host_ready(Ok(()))
    }
}

#[gpui::test]
async fn closing_the_sign_in_window_by_hand_restarts_a_reported_refresh(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")));
    provider.add_conversation(conv("C1", "general"));
    provider.add_member(member("u1", "Me"));
    let signed_in = Arc::new(AtomicBool::new(true));
    let expired = Arc::new(AtomicBool::new(false));
    let starts = Arc::new(AtomicU32::new(0));
    let mut registry = ProviderRegistry::new();
    registry.add(LateFactory {
        inner: FakeFactory::default(),
        provider: provider.clone(),
        signed_in: signed_in.clone(),
        expired: expired.clone(),
        offline: Arc::default(),
        starts: starts.clone(),
    });
    registry.add_sign_in(Rc::new(ReportingSignIn {
        key: provider.workspace().clone(),
    }));

    let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, store(), window, cx));
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |v, _| v.phase().clone()), Phase::Ready);
    let started = starts.load(Ordering::SeqCst);
    assert!(started >= 1);

    view.update_in(cx, |v, window, cx| v.add_workspace(window, cx));
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 2, "sign-in window");

    let screen = view.read_with(cx, |v, _| v.sign_in_screen().unwrap().clone());
    screen.update_in(cx, |s, window, cx| s.choose("window", window, cx));
    cx.run_until_parked();

    let sign_in_window = cx
        .update(|_, cx| {
            cx.windows().into_iter().find(|w| {
                w.downcast::<parla::sign_in_window::SignInWindow>()
                    .is_some()
            })
        })
        .expect("sign-in window handle");
    sign_in_window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();

    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
    assert!(
        starts.load(Ordering::SeqCst) > started,
        "workspace restarted"
    );
    assert_eq!(view.read_with(cx, |v, _| v.phase().clone()), Phase::Ready);
}

#[gpui::test]
async fn add_workspace_starts_at_welcome_then_the_provider_picker(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let f = fixture(true, false);
    let (view, cx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    cx.run_until_parked();
    view.update_in(cx, |v, window, cx| v.add_workspace(window, cx));
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 2, "sign-in window");
    let ob = view
        .read_with(cx, |v, _| v.sign_in_window_onboarding().cloned())
        .expect("the window starts with the first-run screens");
    assert_eq!(ob.read_with(cx, |o, _| o.step()), OnboardingStep::Welcome);
    // Get started, then the picker.
    view.update_in(cx, |v, _window, cx| {
        let ob = v.sign_in_window_onboarding().unwrap().clone();
        ob.update(cx, |o, cx| o.next(cx));
    });
    assert_eq!(ob.read_with(cx, |o, _| o.step()), OnboardingStep::Provider);
    // Back to Welcome, and back again from Welcome closes the window.
    view.update_in(cx, |v, _window, cx| {
        let ob = v.sign_in_window_onboarding().unwrap().clone();
        ob.update(cx, |o, cx| o.back(cx));
    });
    assert_eq!(ob.read_with(cx, |o, _| o.step()), OnboardingStep::Welcome);
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 2);
    view.update_in(cx, |v, _window, cx| {
        let ob = v.sign_in_window_onboarding().unwrap().clone();
        ob.update(cx, |o, cx| o.back(cx));
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
    view.read_with(cx, |v, _| {
        assert!(v.sign_in_window_onboarding().is_none());
        assert_eq!(*v.phase(), Phase::Ready);
    });
}

#[gpui::test]
async fn sign_in_again_skips_the_welcome(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let f = fixture(true, false);
    let (view, cx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    cx.run_until_parked();
    view.update_in(cx, |v, window, cx| v.sign_in_again(window, cx));
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 2);
    view.read_with(cx, |v, _| {
        assert!(v.sign_in_window_onboarding().is_none());
        assert!(v.sign_in_screen().is_some());
    });
}

/// A context on the add-workspace window, drawn once so selectors resolve.
fn sign_in_window_cx(cx: &mut VisualTestContext) -> VisualTestContext {
    cx.run_until_parked();
    let handle = cx
        .update(|_, cx| {
            cx.windows().into_iter().find(|w| {
                w.downcast::<parla::sign_in_window::SignInWindow>()
                    .is_some()
            })
        })
        .expect("sign-in window handle");
    let mut wcx = VisualTestContext::from_window(handle, cx);
    wcx.run_until_parked();
    wcx.update(|window, cx| window.draw(cx).clear(cx));
    wcx
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let b = cx.debug_bounds(selector).expect(selector);
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    if selector != "onboarding-cancel" {
        // The page push is a slide: draw to start its clock, then let it
        // settle before the next click.
        cx.update(|window, cx| window.draw(cx).clear(cx));
        for _ in 0..2 {
            cx.executor().advance_clock(
                themes::metrics::DURATION_BASE + std::time::Duration::from_millis(1),
            );
            cx.update(|window, cx| {
                window.simulate_next_frame(cx);
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
    }
}

#[gpui::test]
async fn escape_on_welcome_closes_the_add_workspace_window(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let f = fixture(true, false);
    let (view, vcx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    vcx.run_until_parked();
    view.update_in(vcx, |v, window, cx| v.add_workspace(window, cx));
    let mut wcx = sign_in_window_cx(vcx);
    assert!(wcx.debug_bounds("onboarding-next").is_some(), "Welcome");
    wcx.simulate_keystrokes("escape");
    wcx.run_until_parked();
    assert_eq!(vcx.update(|_, cx| cx.windows().len()), 1);
    view.read_with(vcx, |v, _| {
        assert!(v.sign_in_window_onboarding().is_none());
        assert_eq!(*v.phase(), Phase::Ready);
    });
}

#[gpui::test]
async fn welcome_has_a_cancel_button_and_a_four_step_flow(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let f = fixture(true, false);
    let (view, vcx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    vcx.run_until_parked();
    view.update_in(vcx, |v, window, cx| v.add_workspace(window, cx));
    let mut wcx = sign_in_window_cx(vcx);
    let ob = view
        .read_with(vcx, |v, _| v.sign_in_window_onboarding().cloned())
        .unwrap();
    assert!(ob.read_with(&wcx, |o, _| o.is_added_workspace()));
    // Get started goes to the picker, whose Back returns to Welcome.
    click(&mut wcx, "onboarding-next");
    assert_eq!(
        ob.read_with(&wcx, |o, _| o.step()),
        OnboardingStep::Provider
    );
    click(&mut wcx, "onboarding-back");
    assert_eq!(ob.read_with(&wcx, |o, _| o.step()), OnboardingStep::Welcome);
    // Cancel closes the window.
    click(&mut wcx, "onboarding-cancel");
    assert_eq!(vcx.update(|_, cx| cx.windows().len()), 1);
    view.read_with(vcx, |v, _| assert_eq!(*v.phase(), Phase::Ready));
}

#[gpui::test]
async fn picking_a_provider_and_signing_in_through_the_window_adds_the_workspace(
    cx: &mut TestAppContext,
) {
    let _dir = init(cx);
    let mut f = fixture(true, false);
    f.registry.add_sign_in(Rc::new(FakeSignIn {
        key: f.provider.workspace().clone(),
        signed_in: f.signed_in.clone(),
        expired: f.expired.clone(),
        runs: Rc::clone(&f.runs),
        outs: Rc::clone(&f.outs),
    }));
    let (view, vcx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    vcx.run_until_parked();
    view.update_in(vcx, |v, window, cx| v.add_workspace(window, cx));
    let mut wcx = sign_in_window_cx(vcx);
    let first = view.read_with(vcx, |v, _| v.sign_in_screen().unwrap().clone());
    click(&mut wcx, "onboarding-next");
    click(&mut wcx, "provider-card-1");
    click(&mut wcx, "onboarding-next");
    let ob = view
        .read_with(vcx, |v, _| v.sign_in_window_onboarding().cloned())
        .unwrap();
    assert_eq!(ob.read_with(&wcx, |o, _| o.step()), OnboardingStep::SignIn);
    let screen = view.read_with(vcx, |v, _| v.sign_in_screen().unwrap().clone());
    assert_ne!(screen.entity_id(), first.entity_id(), "the chosen provider");
    // The new screen holds the focus, not the dropped one.
    wcx.update(|window, cx| {
        let focus = gpui::Focusable::focus_handle(screen.read(cx), cx);
        assert!(focus.contains_focused(window, cx));
    });
    screen.update_in(&mut wcx, |s, window, cx| s.choose("window", window, cx));
    wcx.run_until_parked();
    assert_eq!(*f.runs.borrow(), 1);
    assert_eq!(vcx.update(|_, cx| cx.windows().len()), 1, "window closed");
    view.read_with(vcx, |v, _| {
        assert_eq!(*v.phase(), Phase::Ready);
        assert!(v.session().is_some(), "account started");
        assert!(v.sign_in_screen().is_none());
        assert!(v.sign_in_window_onboarding().is_none());
        assert_eq!(v.first_sync_pending(), 0, "no first sync");
        assert!(v.onboarding().is_none());
        assert!(v.tour().is_none(), "no tour");
    });
}

/// PAR-218: a sign-in that ends in the workspace list. The list holds the
/// workspaces already in Parla (the service calls them signed out, refreshed in
/// the background in order) and one that was never added.
struct PickerSignIn {
    keys: Vec<WorkspaceKey>,
    expired: Arc<AtomicBool>,
    /// Keeps the background refresh from ending while set.
    held: Option<Rc<RefCell<Vec<UnboundedSender<RefreshStep>>>>>,
    /// The refresh reports nothing itself: the test does, through `held`.
    silent: bool,
}

struct PickerAdder {
    keys: Vec<WorkspaceKey>,
    expired: Arc<AtomicBool>,
    held: Option<Rc<RefCell<Vec<UnboundedSender<RefreshStep>>>>>,
    /// The refresh reports nothing itself: the test does, through `held`.
    silent: bool,
}

impl components::workspace_picker::WorkspaceAdder for PickerAdder {
    fn refresh(
        &self,
        ids: Vec<String>,
        progress: UnboundedSender<RefreshStep>,
        _: &dyn components::sign_in::SignInHost,
    ) -> components::sign_in::HostTask<()> {
        self.expired.store(false, Ordering::SeqCst);
        for id in ids.into_iter().filter(|_| !self.silent) {
            let key = self.keys.iter().find(|k| k.id.0 == id).unwrap().clone();
            let _ = progress.unbounded_send(RefreshStep {
                id,
                outcome: RefreshOutcome::Updated(key),
            });
        }
        if let Some(held) = &self.held {
            held.borrow_mut().push(progress);
        }
        components::sign_in::host_ready(())
    }
    fn add(
        &self,
        _: Vec<String>,
        _: UnboundedSender<components::workspace_picker::AddStep>,
        _: &dyn components::sign_in::SignInHost,
    ) -> components::sign_in::HostTask<Result<Vec<Candidate>, SignInError>> {
        components::sign_in::host_ready(Ok(Vec::new()))
    }
}

impl SignIn for PickerSignIn {
    fn provider_name(&self) -> String {
        "Fake".into()
    }
    fn notice(&self) -> Vec<SignInText> {
        vec![]
    }
    fn options(&self) -> Vec<SignInOption> {
        vec![SignInOption {
            id: "window".into(),
            label: "Sign in with browser window".into(),
            fields: vec![],
            help: None,
            copy: None,
        }]
    }
    fn run(
        &self,
        _: &str,
        _: Vec<(String, String)>,
        _: UnboundedSender<RefreshStep>,
        _: &dyn components::sign_in::SignInHost,
    ) -> components::sign_in::HostTask<Result<SignInResult, SignInError>> {
        let row = |id: &str, added: bool| components::workspace_picker::WorkspaceChoice {
            id: id.into(),
            name: id.into(),
            domain: id.into(),
            icon: None,
            sso: false,
            two_factor: false,
            signed_out: added,
            added,
            updated: false,
            updating: added,
            update_error: false,
            needs_sign_in: false,
        };
        let ids: Vec<String> = self.keys.iter().map(|k| k.id.0.to_string()).collect();
        let mut choices: Vec<_> = ids.iter().map(|id| row(id, true)).collect();
        choices.push(row("never-added", false));
        components::sign_in::host_ready(Ok(SignInResult::Pick(
            components::sign_in::WorkspacePickerSession {
                choices,
                adder: Rc::new(PickerAdder {
                    keys: self.keys.clone(),
                    expired: self.expired.clone(),
                    held: self.held.clone(),
                    silent: self.silent,
                }),
                refreshed: vec![],
                refresh: ids,
            },
        )))
    }
    fn sign_out(&self, _: &WorkspaceKey) -> components::sign_in::HostTask<Result<(), String>> {
        components::sign_in::host_ready(Ok(()))
    }
}

/// Signs in through the open sign-in window up to its workspace list, and draws
/// the list so its background refresh runs.
fn sign_in_to_the_list(
    view: &gpui::Entity<RootView>,
    cx: &mut VisualTestContext,
) -> gpui::AnyWindowHandle {
    let wcx = sign_in_window_cx(cx);
    let handle = wcx.window_handle();
    let screen = view.read_with(cx, |v, _| v.sign_in_screen().unwrap().clone());
    handle
        .update(cx, |_, window, cx| {
            screen.update(cx, |s, cx| s.choose("window", window, cx))
        })
        .unwrap();
    cx.run_until_parked();
    // The window is already gone when the list closed by itself.
    let _ = handle.update(cx, |_, window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
    handle
}

fn picker_registry(
    held: Option<Rc<RefCell<Vec<UnboundedSender<RefreshStep>>>>>,
    expired: bool,
) -> (ProviderRegistry, Arc<FakeProvider>, Arc<AtomicU32>) {
    picker_registry_with(held, expired, false)
}

fn picker_registry_with(
    held: Option<Rc<RefCell<Vec<UnboundedSender<RefreshStep>>>>>,
    expired: bool,
    silent: bool,
) -> (ProviderRegistry, Arc<FakeProvider>, Arc<AtomicU32>) {
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")));
    provider.add_conversation(conv("C1", "general"));
    provider.add_member(member("u1", "Me"));
    let expired = Arc::new(AtomicBool::new(expired));
    let starts = Arc::new(AtomicU32::new(0));
    let mut registry = ProviderRegistry::new();
    registry.add(LateFactory {
        inner: FakeFactory::default(),
        provider: provider.clone(),
        signed_in: Arc::new(AtomicBool::new(true)),
        expired: expired.clone(),
        offline: Arc::default(),
        starts: starts.clone(),
    });
    registry.add_sign_in(Rc::new(PickerSignIn {
        keys: vec![provider.workspace().clone()],
        expired,
        held,
        silent,
    }));
    (registry, provider, starts)
}

#[gpui::test]
async fn sign_in_again_revives_the_expired_workspace_and_closes_the_list(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (registry, _provider, starts) = picker_registry(None, true);
    let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, store(), window, cx));
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |v, _| v.phase().clone()), Phase::Expired);
    let started = starts.load(Ordering::SeqCst);

    view.update_in(cx, |v, window, cx| v.sign_in_again(window, cx));
    sign_in_to_the_list(&view, cx);

    assert_eq!(
        cx.update(|_, cx| cx.windows().len()),
        1,
        "the sign-in window closes by itself"
    );
    assert!(starts.load(Ordering::SeqCst) > started, "session restarted");
    assert_eq!(view.read_with(cx, |v, _| v.phase().clone()), Phase::Ready);
    assert!(!view.update(cx, |v, cx| v.expiry_banner_visible(cx)));
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.read_with(cx, |s, _| {
        assert!(
            s.state().conversations.contains_key(&cid("C1")),
            "the sidebar has its conversations"
        );
    });
}

#[gpui::test]
async fn closing_the_list_by_hand_revives_the_refreshed_workspace(cx: &mut TestAppContext) {
    let _dir = init(cx);
    // The refresh of the rest never ends: the list stays until it is closed.
    let held = Rc::new(RefCell::new(Vec::new()));
    let (registry, _provider, starts) = picker_registry(Some(held), true);
    let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, store(), window, cx));
    cx.run_until_parked();
    let started = starts.load(Ordering::SeqCst);

    view.update_in(cx, |v, window, cx| v.sign_in_again(window, cx));
    let handle = sign_in_to_the_list(&view, cx);
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 2, "still refreshing");
    handle
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();

    assert!(starts.load(Ordering::SeqCst) > started, "session restarted");
    assert_eq!(view.read_with(cx, |v, _| v.phase().clone()), Phase::Ready);
    assert!(!view.update(cx, |v, cx| v.expiry_banner_visible(cx)));
}

/// PAR-421: the refresh is saved and reported at the very moment the list
/// closes, before the app could look at the report.
#[gpui::test]
async fn a_refresh_reported_as_the_list_closes_restarts_the_open_session(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let held = Rc::new(RefCell::new(Vec::new()));
    let (registry, provider, starts) = picker_registry_with(Some(held.clone()), false, true);
    let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, store(), window, cx));
    cx.run_until_parked();
    let started = starts.load(Ordering::SeqCst);

    view.update_in(cx, |v, window, cx| v.sign_in_again(window, cx));
    let handle = sign_in_to_the_list(&view, cx);
    let progress = held.borrow().first().cloned().expect("the refresh runs");
    let step = RefreshStep {
        id: provider.workspace().id.0.to_string(),
        outcome: RefreshOutcome::Updated(provider.workspace().clone()),
    };
    handle
        .update(cx, |_, window, _| {
            progress.unbounded_send(step.clone()).unwrap();
            window.remove_window();
        })
        .unwrap();
    assert!(
        progress.unbounded_send(step).is_err(),
        "a step after the list closed is refused, so the provider undoes its save"
    );
    cx.run_until_parked();

    assert!(starts.load(Ordering::SeqCst) > started, "session restarted");
    assert_eq!(view.read_with(cx, |v, _| v.phase().clone()), Phase::Ready);
}

#[gpui::test]
async fn adding_a_workspace_keeps_the_list_open_after_the_refresh(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (registry, _provider, _) = picker_registry(None, false);
    let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, store(), window, cx));
    cx.run_until_parked();
    view.update_in(cx, |v, window, cx| v.add_workspace(window, cx));
    cx.run_until_parked();
    // Past Welcome and the provider: only the screen of the window matters here.
    view.update_in(cx, |v, _, cx| {
        let ob = v.sign_in_window_onboarding().unwrap().clone();
        ob.update(cx, |o, cx| {
            o.next(cx);
            o.next(cx);
        });
    });
    sign_in_to_the_list(&view, cx);
    assert_eq!(
        cx.update(|_, cx| cx.windows().len()),
        2,
        "the user still has to choose what to add"
    );
}

#[gpui::test]
async fn sign_in_again_ends_on_the_expired_workspace_when_others_refresh_too(
    cx: &mut TestAppContext,
) {
    let _dir = init(cx);
    let first = Arc::new(FakeProvider::new("w1", uid("u1")));
    let second = Arc::new(FakeProvider::new("w2", uid("u1")));
    let mut registry = ProviderRegistry::new();
    registry.add(
        FakeFactory::default()
            .with_provider(first.clone())
            .with_provider(second.clone()),
    );
    registry.add_sign_in(Rc::new(PickerSignIn {
        keys: vec![first.workspace().clone(), second.workspace().clone()],
        expired: Arc::default(),
        held: None,
        silent: false,
    }));
    let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, store(), window, cx));
    cx.run_until_parked();
    first.push_event(ProviderEvent::SessionExpired);
    cx.run_until_parked();
    assert!(view.update(cx, |v, cx| v.expiry_banner_visible(cx)));

    view.update_in(cx, |v, window, cx| v.sign_in_again(window, cx));
    sign_in_to_the_list(&view, cx);

    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.read_with(cx, |s, _| {
        assert_eq!(&s.state().workspace, first.workspace());
    });
    assert!(!view.update(cx, |v, cx| v.expiry_banner_visible(cx)));
}

/// `w1` runs; `w2` is saved but its start fails with `error`.
fn registry_with_failed_second(
    error: ProviderError,
) -> (ProviderRegistry, WorkspaceKey, WorkspaceKey) {
    let first = Arc::new(FakeProvider::new("w1", uid("u1")));
    let second = Arc::new(FakeProvider::new("w2", uid("u1")));
    let keys = (first.workspace().clone(), second.workspace().clone());
    let mut registry = ProviderRegistry::new();
    registry.add(
        FakeFactory::default()
            .with_provider(first)
            .with_provider(second)
            .with_start_error(keys.1.clone(), error),
    );
    (registry, keys.0, keys.1)
}

#[gpui::test]
async fn an_expired_background_workspace_offers_sign_in_again_when_selected(
    cx: &mut TestAppContext,
) {
    let _dir = init(cx);
    let (registry, first, second) = registry_with_failed_second(ProviderError::SessionExpired);
    let w = cx.new(|cx| Workspaces::new(&registry, store(), cx));
    let (view, cx) = cx
        .add_window_view(|window, cx| RootView::with_workspaces(&registry, w.clone(), window, cx));
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |v, _| v.phase().clone()), Phase::Ready);

    w.update(cx, |w, cx| w.activate(&second, cx));
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |v, _| v.phase().clone()), Phase::Expired);
    assert!(view.update(cx, |v, cx| v.expiry_banner_visible(cx)));

    // The running one is not affected, and coming back shows the state again.
    w.update(cx, |w, cx| w.activate(&first, cx));
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |v, _| v.phase().clone()), Phase::Ready);
    assert!(!view.update(cx, |v, cx| v.expiry_banner_visible(cx)));
    w.update(cx, |w, cx| w.activate(&second, cx));
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |v, _| v.phase().clone()), Phase::Expired);
}

#[gpui::test]
async fn a_failed_background_workspace_shows_its_error_when_selected(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (registry, _, second) =
        registry_with_failed_second(ProviderError::Other("no credential".into()));
    let w = cx.new(|cx| Workspaces::new(&registry, store(), cx));
    let (view, cx) = cx
        .add_window_view(|window, cx| RootView::with_workspaces(&registry, w.clone(), window, cx));
    cx.run_until_parked();

    w.update(cx, |w, cx| w.activate(&second, cx));
    cx.run_until_parked();
    let phase = view.read_with(cx, |v, _| v.phase().clone());
    assert!(matches!(phase, Phase::Failed(_)), "{phase:?}");
}

#[gpui::test]
async fn a_window_opened_after_the_failed_start_offers_sign_in_again(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let f = fixture(true, true);
    // Headless: the workspaces start, and fail, before any window exists.
    let w = cx.new(|cx| {
        let mut w = Workspaces::new(&f.registry, store(), cx);
        w.start_all(cx);
        w
    });
    cx.run_until_parked();
    let (view, cx) = cx.add_window_view(|window, cx| {
        RootView::with_workspaces(&f.registry, w.clone(), window, cx)
    });
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |v, _| v.phase().clone()), Phase::Expired);
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

#[gpui::test]
async fn a_workspace_that_never_started_does_not_offer_cached_messages(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let f = fixture(true, true);
    let (view, cx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    draw(cx);
    assert_eq!(view.read_with(cx, |v, _| v.phase().clone()), Phase::Expired);
    assert!(cx.debug_bounds("expiry-banner").is_some());
    assert!(cx.debug_bounds("expiry-detail").is_none());
}

#[gpui::test]
async fn an_expired_session_offers_cached_messages_only_when_it_shows_some(
    cx: &mut TestAppContext,
) {
    let _dir = init(cx);
    for messages in [false, true] {
        let f = fixture(true, false);
        if messages {
            f.provider.add_message(msg("C1", "1.000001", "hello"));
        }
        let (view, cx) =
            cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
        cx.run_until_parked();
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        session.update(cx, |s, cx| s.open(cid("C1"), cx));
        cx.run_until_parked();
        f.provider.push_event(ProviderEvent::SessionExpired);
        draw(cx);
        assert!(cx.debug_bounds("expiry-banner").is_some());
        assert_eq!(
            cx.debug_bounds("expiry-detail").is_some(),
            messages,
            "messages: {messages}"
        );
    }
}

#[gpui::test]
async fn a_failed_start_has_a_retry_that_starts_once_per_click(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let f = fixture(true, false);
    f.offline.store(true, Ordering::SeqCst);
    let (view, cx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    draw(cx);
    let phase = view.read_with(cx, |v, _| v.phase().clone());
    assert!(matches!(phase, Phase::Failed(_)), "{phase:?}");
    assert_eq!(f.starts.load(Ordering::SeqCst), 1);

    // Still offline: one start, the error again, and Retry again.
    click(cx, "retry-start");
    draw(cx);
    assert_eq!(f.starts.load(Ordering::SeqCst), 2);
    let phase = view.read_with(cx, |v, _| v.phase().clone());
    assert!(matches!(phase, Phase::Failed(_)), "{phase:?}");

    f.offline.store(false, Ordering::SeqCst);
    click(cx, "retry-start");
    draw(cx);
    assert_eq!(f.starts.load(Ordering::SeqCst), 3);
    assert_eq!(view.read_with(cx, |v, _| v.phase().clone()), Phase::Ready);
    assert!(cx.debug_bounds("retry-start").is_none());
}

#[gpui::test]
async fn an_expired_start_has_no_retry(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let f = fixture(true, true);
    let (_view, cx) =
        cx.add_window_view(|window, cx| RootView::new(&f.registry, store(), window, cx));
    draw(cx);
    assert!(cx.debug_bounds("sign-in-again").is_some());
    assert!(cx.debug_bounds("retry-start").is_none());
}

#[gpui::test]
async fn mcp_names_include_a_workspace_that_is_not_running(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (registry, first, second) =
        registry_with_failed_second(ProviderError::Network("offline".into()));
    let w = cx.new(|cx| {
        let mut w = Workspaces::new(&registry, store(), cx);
        w.start_all(cx);
        w
    });
    cx.update(|cx| cx.set_global(WorkspacesHandle(w)));
    cx.run_until_parked();
    let names = cx.update(|cx| parla::mcp_status::workspace_names(cx));
    let keys: Vec<_> = names.iter().map(|(k, _)| k.clone()).collect();
    assert_eq!(keys, [first, second]);
    assert!(names.iter().all(|(_, n)| !n.is_empty()), "{names:?}");
}
