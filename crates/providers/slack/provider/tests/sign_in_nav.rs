//! The sign-in view's navigation is permissive only while an add or a refresh
//! runs: a second add in the same picker can load another host, and between
//! runs other hosts are refused.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use futures::channel::mpsc::UnboundedSender;
use futures::future::LocalBoxFuture;
use slack::CredentialBackend;
use slack_auth::webview::{
    AdderWebview, NavDecision, NavPolicy, RawCookie, WebviewDriver, allow_navigation,
};
use slack_auth::{AuthError, MemoryStore};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const OK: &str = r#"{"ok":true,"url":"https://example.invalid/","team":"Example Team","user":"alice","team_id":"T0000001","user_id":"U0000001","is_enterprise_install":false}"#;
const COOKIE: &str = "xoxd-synthetic";

struct Driver {
    config: String,
    nav: Arc<NavPolicy>,
    tx: RefCell<Option<UnboundedSender<Url>>>,
    auto_emit: RefCell<bool>,
    /// Whether navigation was permissive when each load happened.
    armed_at_load: RefCell<Vec<bool>>,
}

impl WebviewDriver for &Driver {
    fn eval(&self, _script: &'static str) -> LocalBoxFuture<'_, Result<Option<String>, AuthError>> {
        let cfg = self.config.clone();
        Box::pin(async move { Ok(Some(cfg)) })
    }

    fn cookies(&self) -> Result<Vec<RawCookie>, AuthError> {
        Ok(vec![RawCookie::new("d", ".slack.com", COOKIE)])
    }

    fn load(&self, url: &Url) -> Result<(), AuthError> {
        self.armed_at_load
            .borrow_mut()
            .push(self.nav.is_signing_in());
        if *self.auto_emit.borrow()
            && let Some(tx) = self.tx.borrow().as_ref()
        {
            tx.unbounded_send(url.clone()).expect("receiver alive");
        }
        Ok(())
    }

    fn show_handoff_page(&self, _url: &Url) -> Result<(), AuthError> {
        Ok(())
    }
}

struct View {
    driver: Driver,
}

impl AdderWebview for View {
    type Driver<'a> = &'a Driver;

    fn driver(&self) -> Self::Driver<'_> {
        &self.driver
    }

    fn set_visible(&self, _visible: bool) -> Result<(), AuthError> {
        Ok(())
    }

    fn sign_in_done(&self) {
        self.driver.nav.sign_in_done();
    }

    fn sign_in_resumed(&self) {
        self.driver.nav.sign_in_resumed();
    }

    fn sign_in_run_ended(&self) {
        self.driver.nav.sign_in_run_ended();
    }
}

struct Rig {
    _server: MockServer,
    _dir: tempfile::TempDir,
    view: Rc<View>,
    tx: UnboundedSender<Url>,
    adder: Rc<slack::sign_in::SlackAdder<View>>,
}

async fn rig() -> Rig {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/auth.test"))
        .respond_with(ResponseTemplate::new(200).set_body_string(OK))
        .mount(&server)
        .await;
    let config = format!(
        r#"{{"teams":{{"T0000001":{{"name":"Acme","url":"{0}/","token":"xoxc-1111-2222-3333-aaaa"}},"T0000002":{{"name":"Beta","url":"{0}/","token":"xoxc-4444-5555-6666-bbbb"}}}}}}"#,
        server.uri()
    );
    let dir = tempfile::tempdir().unwrap();
    let (tx, urls) = futures::channel::mpsc::unbounded();
    let view = Rc::new(View {
        driver: Driver {
            config,
            nav: Arc::new(NavPolicy::default()),
            tx: RefCell::new(Some(tx.clone())),
            auto_emit: RefCell::new(true),
            armed_at_load: RefCell::new(Vec::new()),
        },
    });
    let backend: Arc<dyn CredentialBackend> = Arc::new(MemoryStore::default());
    let adder = Rc::new(slack::sign_in::SlackAdder::new(
        tokio::runtime::Handle::current(),
        backend,
        dir.path().join("accounts.json"),
        view.clone(),
        urls,
        zeroize::Zeroizing::new(format!("d={COOKIE}")),
    ));
    Rig {
        _server: server,
        _dir: dir,
        view,
        tx,
        adder,
    }
}

fn idp_allowed(nav: &NavPolicy) -> bool {
    let url = Url::parse("https://idp.example.test/login").unwrap();
    allow_navigation(&url, nav.is_signing_in()) == NavDecision::Allow
}

async fn add(rig: &Rig, id: &str) {
    let (tx, _rx) = futures::channel::mpsc::unbounded();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        rig.adder.run_add(vec![id.to_string()], tx),
    )
    .await
    .expect("add timeout")
    .expect("add result");
}

async fn settle() {
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_second_add_in_the_same_picker_can_load_another_host() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let r = rig().await;
            add(&r, "T0000001").await;
            add(&r, "T0000002").await;
            assert_eq!(*r.view.driver.armed_at_load.borrow(), vec![true, true]);
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn between_adds_other_hosts_are_refused() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let r = rig().await;
            add(&r, "T0000001").await;
            assert!(!idp_allowed(&r.view.driver.nav));
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn overlapping_refresh_and_add_keep_it_armed_until_both_end() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let r = rig().await;
            *r.view.driver.auto_emit.borrow_mut() = false;
            let nav = r.view.driver.nav.clone();
            nav.sign_in_done();
            assert!(!idp_allowed(&nav));

            let (rtx, _rrx) = futures::channel::mpsc::unbounded();
            let a = r.adder.clone();
            let refresh = tokio::task::spawn_local(async move {
                a.run_refresh(vec!["T0000001".to_string()], rtx).await;
            });
            settle().await;
            assert!(idp_allowed(&nav), "refresh armed it");

            let (atx, _arx) = futures::channel::mpsc::unbounded();
            let a = r.adder.clone();
            let add = tokio::task::spawn_local(async move {
                a.run_add(vec!["T0000002".to_string()], atx).await
            });
            settle().await;

            r.tx.unbounded_send(Url::parse("https://app.slack.com/client/T0000001").unwrap())
                .unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(5), refresh)
                .await
                .expect("refresh timeout")
                .unwrap();
            settle().await;
            assert!(idp_allowed(&nav), "the add still runs");

            add.abort();
            let _ = add.await;
            assert!(!idp_allowed(&nav), "the last run ended");
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn cancelling_an_add_clears_the_flag() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let r = rig().await;
            *r.view.driver.auto_emit.borrow_mut() = false;
            let nav = r.view.driver.nav.clone();
            nav.sign_in_done();
            let (atx, _arx) = futures::channel::mpsc::unbounded();
            let a = r.adder.clone();
            let add = tokio::task::spawn_local(async move {
                a.run_add(vec!["T0000001".to_string()], atx).await
            });
            settle().await;
            assert!(idp_allowed(&nav));
            add.abort();
            let _ = add.await;
            assert!(!idp_allowed(&nav));
        })
        .await;
}
