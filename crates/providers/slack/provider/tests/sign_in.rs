//! Provider sign-in pipeline: paste, capture completion, picker candidates and
//! sign out, against a mock `auth.test` and an in-memory credential store.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use futures::channel::mpsc::UnboundedSender;
use futures::future::LocalBoxFuture;
use settings::WorkspaceKey;
use sign_in::SignIn as _;
use sign_in::SignInError;
use slack::CredentialBackend;
use slack::sign_in::{SlackSignIn, capture_failure, complete_manual, early_session, sign_out};
use slack_api::{SessionCookie, SigninWorkspace, XoxcToken};
use slack_auth::webview::{CaptureFailure, RawCookie, WebviewDriver};
use slack_auth::{
    Account, AccountIndex, AuthError, CredentialStore, MemoryStore, WorkspaceCredentials,
};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const OK: &str = r#"{"ok":true,"url":"https://example.invalid/","team":"Example Team","user":"alice","team_id":"T0000001","user_id":"U0000001","is_enterprise_install":false}"#;
const BAD: &str = r#"{"ok":false,"error":"invalid_auth"}"#;
const TOKEN: &str = "xoxc-1-2-3-aaaa";
const COOKIE: &str = "xoxd-synthetic";

fn config(url: &str) -> String {
    format!(r#"{{"teams":{{"T0000001":{{"name":"Example","url":"{url}/","token":"{TOKEN}"}}}}}}"#)
}

async fn server(body: &'static str) -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/auth.test"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&s)
        .await;
    s
}

#[tokio::test]
async fn manual_paste_verifies_and_saves() {
    let s = server(OK).await;
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let store = MemoryStore::default();
    let (progress, _steps) = futures::channel::mpsc::unbounded();
    let found = complete_manual(&store, &accounts, COOKIE, &config(&s.uri()), progress)
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "Example");
    assert!(found[0].ready);
    let ws = WorkspaceKey::new("slack", "T0000001");
    assert!(CredentialStore::load(&store, &ws).await.unwrap().is_some());
    let idx = AccountIndex::load(&accounts).unwrap();
    assert_eq!(idx.accounts().len(), 1);
    assert_eq!(idx.accounts()[0].user_id, "U0000001");
}

#[tokio::test]
async fn manual_paste_bad_token_shows_error_without_value() {
    let s = server(BAD).await;
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let store = MemoryStore::default();
    let (progress, _steps) = futures::channel::mpsc::unbounded();
    let found = complete_manual(
        &store,
        &accounts,
        COOKIE,
        &config(&s.uri()),
        progress.clone(),
    )
    .await
    .unwrap();
    assert!(!found[0].ready, "expired token is not ready");
    // Malformed input: the error text carries no pasted value.
    let err = complete_manual(
        &store,
        &accounts,
        COOKIE,
        "{\"teams\": nope xoxc-secret-value",
        progress.clone(),
    )
    .await
    .unwrap_err();
    let SignInError::Failed(msg) = err else {
        panic!("expected Failed");
    };
    let msg = format!("{msg:?}");
    assert!(
        !msg.contains("secret-value") && !msg.contains(COOKIE),
        "the error shows what was pasted"
    );
    let err = complete_manual(
        &store,
        &accounts,
        "not-a-cookie-xoxc-leak",
        &config(&s.uri()),
        progress,
    )
    .await
    .unwrap_err();
    let SignInError::Failed(msg) = err else {
        panic!("expected Failed");
    };
    let msg = format!("{msg:?}");
    assert!(!msg.contains("leak"), "the error shows what was pasted");
    assert!(AccountIndex::load(&accounts).unwrap().accounts().is_empty());
}

#[tokio::test]
async fn sign_out_deletes_secrets_and_account() {
    let s = server(OK).await;
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let store = MemoryStore::default();
    let (progress, _steps) = futures::channel::mpsc::unbounded();
    complete_manual(&store, &accounts, COOKIE, &config(&s.uri()), progress)
        .await
        .unwrap();
    let ws = WorkspaceKey::new("slack", "T0000001");
    sign_out(&store, &accounts, &ws).await.unwrap();
    assert!(CredentialStore::load(&store, &ws).await.unwrap().is_none());
    assert!(AccountIndex::load(&accounts).unwrap().accounts().is_empty());
}

#[test]
fn disallowed_user_agent_switches_to_manual() {
    let e = capture_failure(CaptureFailure::DisallowedUserAgent);
    assert!(matches!(e, SignInError::SwitchTo { ref option, .. } if option == "paste"));
    assert!(matches!(
        capture_failure(CaptureFailure::NoCookie),
        SignInError::Failed(_)
    ));
}

#[test]
fn notice_and_options() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let s = SlackSignIn::new(
        rt.handle().clone(),
        std::path::PathBuf::from("accounts.json"),
        Arc::new(MemoryStore::default()),
    );
    let l = i18n::Localizer::new(
        i18n::chain(
            &i18n::LocalePref::Code("en".parse().unwrap()),
            &[],
            i18n::LocaleSet::embedded(),
        ),
        &[slack::catalog()],
    )
    .unwrap();
    let notice = s
        .notice()
        .iter()
        .map(|t| t.resolve(&l))
        .collect::<Vec<_>>()
        .join("\n");
    for needle in [
        "unofficial",
        "your own slack web session",
        "full access to your account",
        "employer",
        "may change",
        "16",
        "https://justparla.com/docs/privacy/",
        "https://justparla.com/docs/terms/",
    ] {
        assert!(notice.to_lowercase().contains(needle), "missing {needle}");
    }
    let ids: Vec<String> = s.options().into_iter().map(|o| o.id).collect();
    assert!(ids.contains(&"paste".to_string()));
    let paste = s.options().into_iter().find(|o| o.id == "paste").unwrap();
    assert_eq!(paste.fields.len(), 2);
    assert!(
        paste
            .fields
            .iter()
            .all(|f| f.kind == sign_in::SignInFieldKind::Secret)
    );
    assert_eq!(
        paste.copy.as_deref(),
        Some(slack_auth::MANUAL_CONSOLE_SNIPPET)
    );
}

#[test]
fn manual_entry_help_and_field_checks() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let s = SlackSignIn::new(
        rt.handle().clone(),
        std::path::PathBuf::from("accounts.json"),
        Arc::new(MemoryStore::default()),
    );
    assert_eq!(s.manual_option().as_deref(), Some("paste"));
    assert_eq!(s.option_steps("paste").len(), 4);
    assert!(s.option_steps("window").is_empty());
    assert!(s.option_warning("paste").is_some());
    assert!(s.option_warning("window").is_none());
    assert!(s.field_status("paste", "cookie", COOKIE).is_some());
    assert!(s.field_status("paste", "cookie", "nonsense").is_none());
    assert!(
        s.field_status("paste", "config", &config("https://example.invalid"))
            .is_some()
    );
    assert!(s.field_status("paste", "config", "").is_none());
    assert!(s.field_status("window", "cookie", COOKIE).is_none());
}

// The early session path: SessionReady lists workspaces and decides whether to
// open the picker, refresh hidden, or save directly.

struct FakeDriver {
    config: String,
    tx: RefCell<Option<UnboundedSender<Url>>>,
    loads: RefCell<Vec<String>>,
    needs_user: RefCell<bool>,
    /// Team ids that should require the user to sign in.
    needs_user_ids: RefCell<std::collections::HashSet<String>>,
    /// Workspaces the chooser page lists, once, before the session cookie exists.
    chooser: RefCell<Option<Vec<SigninWorkspace>>>,
    /// The token is only there once a client page was loaded.
    token_after_load: std::cell::Cell<bool>,
}

impl FakeDriver {
    fn new(config: &str) -> Self {
        Self {
            config: config.to_string(),
            tx: RefCell::new(None),
            loads: RefCell::new(Vec::new()),
            needs_user: RefCell::new(false),
            needs_user_ids: RefCell::new(std::collections::HashSet::new()),
            chooser: RefCell::new(None),
            token_after_load: std::cell::Cell::new(false),
        }
    }
}

impl WebviewDriver for FakeDriver {
    fn eval(&self, _script: &'static str) -> LocalBoxFuture<'_, Result<Option<String>, AuthError>> {
        let hidden = self.token_after_load.get() && self.loads.borrow().is_empty();
        Box::pin(async move { Ok((!hidden).then(|| self.config.clone())) })
    }

    fn chooser_workspaces(&self) -> Option<Vec<SigninWorkspace>> {
        self.chooser.borrow_mut().take()
    }

    fn cookies(&self) -> Result<Vec<RawCookie>, AuthError> {
        if self.chooser.borrow().is_some() {
            return Ok(Vec::new());
        }
        Ok(vec![RawCookie::new("d", ".slack.com", COOKIE)])
    }

    fn load(&self, url: &Url) -> Result<(), AuthError> {
        self.loads.borrow_mut().push(url.to_string());
        let team = url.path_segments().and_then(|mut s| {
            (s.next() == Some("client"))
                .then(|| s.next().map(str::to_string))
                .flatten()
        });
        let needs_user = *self.needs_user.borrow()
            || team
                .as_ref()
                .is_some_and(|id| self.needs_user_ids.borrow().contains(id));
        if needs_user {
            if let Some(tx) = self.tx.borrow().as_ref() {
                tx.unbounded_send(Url::parse("https://slack.com/sign_in").expect("valid url"))
                    .expect("receiver alive");
            }
            return Ok(());
        }
        if let Some(tx) = self.tx.borrow().as_ref() {
            tx.unbounded_send(url.clone()).expect("receiver alive");
        }
        Ok(())
    }

    fn show_handoff_page(&self, _url: &Url) -> Result<(), AuthError> {
        Ok(())
    }
}

fn listed(id: &str, domain: &str) -> SigninWorkspace {
    SigninWorkspace {
        id: id.into(),
        name: format!("{id} Workspace"),
        domain: domain.into(),
        icon: None,
        sso_required: false,
        two_factor_required: false,
        is_logged_out: false,
    }
}

async fn seed_added(accounts: &std::path::Path, store: &Arc<MemoryStore>) {
    AccountIndex::update(accounts, |idx| {
        idx.upsert(Account {
            workspace: WorkspaceKey::new("slack", "T0000001"),
            name: "Old".into(),
            url: Url::parse("https://one.slack.com/").unwrap(),
            user_id: "U-old".into(),
            enterprise_id: None,
            enterprise_name: None,
            icon_url: None,
        });
    })
    .unwrap();
    CredentialStore::save(
        store.as_ref(),
        &WorkspaceCredentials {
            workspace: WorkspaceKey::new("slack", "T0000001"),
            user_id: "U-old".into(),
            url: Url::parse("https://one.slack.com/").unwrap(),
            token: XoxcToken::parse("xoxc-old").unwrap(),
            cookie: SessionCookie::parse(COOKIE).unwrap(),
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn early_session_picker_for_new_workspace_starts_added_refresh_in_background() {
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let store = Arc::new(MemoryStore::default());
    seed_added(&accounts, &store).await;

    let prepared = early_session(
        &accounts,
        Some(vec![listed("T0000001", "one"), listed("T0000002", "two")]),
    )
    .expect("a listed session opens the picker");

    assert_eq!(prepared.rows.len(), 2);
    assert!(prepared.rows[0].added);
    assert!(prepared.rows[0].updating, "added row starts Updating");
    assert!(!prepared.rows[0].updated);
    assert_eq!(prepared.refresh, vec!["T0000001".to_string()]);
    assert!(!prepared.rows[1].added);
    assert!(!prepared.rows[1].updating);

    // No refresh capture has run yet, so the saved credential is unchanged.
    let saved = CredentialStore::load(store.as_ref(), &WorkspaceKey::new("slack", "T0000001"))
        .await
        .unwrap()
        .unwrap();
    assert!(saved.token.expose() == "xoxc-old", "still the old one");
}

#[tokio::test]
async fn added_row_refresh_reports_updated_per_team() {
    let s = server(OK).await;
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let store = Arc::new(MemoryStore::default());
    seed_added(&accounts, &store).await;

    let driver = FakeDriver::new(&config(&s.uri()));
    let (tx, mut urls) = futures::channel::mpsc::unbounded();
    *driver.tx.borrow_mut() = Some(tx);
    let backend: Arc<dyn CredentialBackend> = store.clone();
    let (progress_tx, mut progress_rx) = futures::channel::mpsc::unbounded();
    slack::sign_in::refresh_teams(
        &driver,
        &mut urls,
        &tokio::runtime::Handle::current(),
        &backend,
        &accounts,
        &format!("d={COOKIE}"),
        &["T0000001".to_string()],
        &progress_tx,
    )
    .await;

    let step = progress_rx.try_recv().expect("refresh outcome");
    assert_eq!(step.id, "T0000001");
    match step.outcome {
        sign_in::RefreshOutcome::Updated(key) => {
            assert_eq!(key, WorkspaceKey::new("slack", "T0000001"));
        }
        other => panic!("expected Updated, got {other:?}"),
    }

    let saved = CredentialStore::load(store.as_ref(), &WorkspaceKey::new("slack", "T0000001"))
        .await
        .unwrap()
        .unwrap();
    assert!(saved.token.expose() == TOKEN, "the new one is stored");
}

#[tokio::test]
async fn added_row_refresh_reports_needs_user() {
    let s = server(OK).await;
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let store = Arc::new(MemoryStore::default());
    seed_added(&accounts, &store).await;

    let driver = FakeDriver::new(&config(&s.uri()));
    driver.needs_user.replace(true);
    let (tx, mut urls) = futures::channel::mpsc::unbounded();
    *driver.tx.borrow_mut() = Some(tx);
    let backend: Arc<dyn CredentialBackend> = store.clone();
    let (progress_tx, mut progress_rx) = futures::channel::mpsc::unbounded();
    slack::sign_in::refresh_teams(
        &driver,
        &mut urls,
        &tokio::runtime::Handle::current(),
        &backend,
        &accounts,
        &format!("d={COOKIE}"),
        &["T0000001".to_string()],
        &progress_tx,
    )
    .await;

    let step = progress_rx.try_recv().expect("refresh outcome");
    assert_eq!(step.id, "T0000001");
    assert!(matches!(step.outcome, sign_in::RefreshOutcome::NeedsUser));
}

#[tokio::test(flavor = "current_thread")]
async fn refresh_reports_each_updated_before_the_next_team_starts() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async move {
            let s = server(OK).await;
            let config2 = format!(
                r#"{{"teams":{{"T0000001":{{"name":"Acme","url":"{}/","token":"xoxc-1111-2222-3333-aaaa"}},"T0000002":{{"name":"Beta","url":"{}/","token":"xoxc-4444-5555-6666-bbbb"}}}}}}"#,
                s.uri(),
                s.uri()
            );
            let dir = tempfile::tempdir().unwrap();
            let accounts = dir.path().join("accounts.json");
            let store = Arc::new(MemoryStore::default());
            AccountIndex::update(&accounts, |idx| {
                for (id, user) in [("T0000001", "U-old1"), ("T0000002", "U-old2")] {
                    idx.upsert(Account {
                        workspace: WorkspaceKey::new("slack", id),
                        name: "Old".into(),
                        url: Url::parse(&format!("{}/", s.uri())).unwrap(),
                        user_id: user.into(),
                        enterprise_id: None,
                        enterprise_name: None,
                        icon_url: None,
                    });
                }
            })
            .unwrap();
            for id in ["T0000001", "T0000002"] {
                CredentialStore::save(
                    store.as_ref(),
                    &WorkspaceCredentials {
                        workspace: WorkspaceKey::new("slack", id),
                        user_id: "U-old".into(),
                        url: Url::parse(&format!("{}/", s.uri())).unwrap(),
                        token: XoxcToken::parse("xoxc-old").unwrap(),
                        cookie: SessionCookie::parse(COOKIE).unwrap(),
                    },
                )
                .await
                .unwrap();
            }

            struct SeqDriver {
                config: String,
                tx: RefCell<Option<UnboundedSender<Url>>>,
                loads: Rc<RefCell<Vec<String>>>,
                auto_emit: RefCell<bool>,
            }
            impl WebviewDriver for SeqDriver {
                fn eval(
                    &self,
                    _script: &'static str,
                ) -> LocalBoxFuture<'_, Result<Option<String>, AuthError>> {
                    let cfg = self.config.clone();
                    Box::pin(async move { Ok(Some(cfg)) })
                }
                fn cookies(&self) -> Result<Vec<RawCookie>, AuthError> {
                    Ok(vec![RawCookie::new("d", ".slack.com", COOKIE)])
                }
                fn load(&self, url: &Url) -> Result<(), AuthError> {
                    self.loads.borrow_mut().push(url.to_string());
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

            let loads = Rc::new(RefCell::new(Vec::new()));
            let (tx, urls) = futures::channel::mpsc::unbounded();
            let driver = Rc::new(SeqDriver {
                config: config2,
                tx: RefCell::new(Some(tx.clone())),
                loads: loads.clone(),
                auto_emit: RefCell::new(false),
            });
            let backend: Arc<dyn CredentialBackend> = store.clone();
            let (progress_tx, mut progress_rx) = futures::channel::mpsc::unbounded();
            let path = accounts.clone();
            let driver_task = driver.clone();
            let refresh = tokio::task::spawn_local(async move {
                let mut urls = urls;
                let driver_ref: &SeqDriver = &driver_task;
                slack::sign_in::refresh_teams(
                    driver_ref,
                    &mut urls,
                    &tokio::runtime::Handle::current(),
                    &backend,
                    &path,
                    &format!("d={COOKIE}"),
                    &["T0000001".to_string(), "T0000002".to_string()],
                    &progress_tx,
                )
                .await;
            });

            tokio::task::yield_now().await;
            tokio::task::yield_now().await;
            assert_eq!(
                *loads.borrow(),
                vec!["https://app.slack.com/client/T0000001".to_string()],
                "T1 started first"
            );

            tx.unbounded_send(Url::parse("https://app.slack.com/client/T0000001").unwrap())
                .unwrap();
            let step = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                futures::StreamExt::next(&mut progress_rx),
            )
            .await
            .expect("T1 outcome timeout")
            .expect("T1 outcome");
            assert_eq!(step.id, "T0000001");
            assert!(
                matches!(
                    step.outcome,
                    sign_in::RefreshOutcome::Updated(_)
                ),
                "T1 outcome: {:?}",
                step.outcome
            );
            // T1's Updated is reported before refresh_teams moves on to T2.
            assert!(
                !loads
                    .borrow()
                    .iter()
                    .any(|u| u == "https://app.slack.com/client/T0000002"),
                "T1 Updated arrived before T2 started"
            );

            let t2 = Url::parse("https://app.slack.com/client/T0000002").unwrap();
            for _ in 0..50 {
                tokio::task::yield_now().await;
                if loads
                    .borrow()
                    .iter()
                    .any(|u| u == "https://app.slack.com/client/T0000002")
                {
                    break;
                }
            }
            assert!(
                loads
                    .borrow()
                    .iter()
                    .any(|u| u == "https://app.slack.com/client/T0000002"),
                "T2 started"
            );
            tx.unbounded_send(t2).unwrap();
            let step = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                futures::StreamExt::next(&mut progress_rx),
            )
            .await
            .expect("T2 outcome timeout")
            .expect("T2 outcome");
            assert_eq!(step.id, "T0000002");
            let _ = refresh.await;
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn add_queues_behind_a_running_refresh() {
    use slack_auth::webview::AdderWebview;

    struct TestDriver {
        config: String,
        tx: RefCell<Option<UnboundedSender<Url>>>,
        loads: Rc<RefCell<Vec<String>>>,
        auto_emit: RefCell<bool>,
    }

    impl WebviewDriver for TestDriver {
        fn eval(
            &self,
            _script: &'static str,
        ) -> LocalBoxFuture<'_, Result<Option<String>, AuthError>> {
            let cfg = self.config.clone();
            Box::pin(async move { Ok(Some(cfg)) })
        }

        fn cookies(&self) -> Result<Vec<RawCookie>, AuthError> {
            Ok(vec![RawCookie::new("d", ".slack.com", COOKIE)])
        }

        fn load(&self, url: &Url) -> Result<(), AuthError> {
            self.loads.borrow_mut().push(url.to_string());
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

    impl WebviewDriver for &TestDriver {
        fn eval(
            &self,
            script: &'static str,
        ) -> LocalBoxFuture<'_, Result<Option<String>, AuthError>> {
            (**self).eval(script)
        }

        fn cookies(&self) -> Result<Vec<RawCookie>, AuthError> {
            (**self).cookies()
        }

        fn load(&self, url: &Url) -> Result<(), AuthError> {
            (**self).load(url)
        }

        fn show_handoff_page(&self, url: &Url) -> Result<(), AuthError> {
            (**self).show_handoff_page(url)
        }
    }

    struct TestWebview {
        driver: TestDriver,
    }

    impl AdderWebview for TestWebview {
        type Driver<'a> = &'a TestDriver;

        fn driver(&self) -> Self::Driver<'_> {
            &self.driver
        }

        fn set_visible(&self, _visible: bool) -> Result<(), AuthError> {
            Ok(())
        }

        fn sign_in_done(&self) {}

        fn sign_in_resumed(&self) {}

        fn sign_in_run_ended(&self) {}
    }

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async move {
            let s = server(OK).await;
            let config2 = format!(
                r#"{{"teams":{{"T0000001":{{"name":"Acme","url":"{0}/","token":"xoxc-1111-2222-3333-aaaa"}},"T0000002":{{"name":"Beta","url":"{0}/","token":"xoxc-4444-5555-6666-bbbb"}}}}}}"#,
                s.uri()
            );
            let dir = tempfile::tempdir().unwrap();
            let accounts = dir.path().join("accounts.json");
            let store = Arc::new(MemoryStore::default());
            seed_added(&accounts, &store).await;

            let loads = Rc::new(RefCell::new(Vec::new()));
            let (tx, urls) = futures::channel::mpsc::unbounded();
            let webview = Rc::new(TestWebview {
                driver: TestDriver {
                    config: config2,
                    tx: RefCell::new(Some(tx.clone())),
                    loads: loads.clone(),
                    auto_emit: RefCell::new(false),
                },
            });

            let backend: Arc<dyn CredentialBackend> = store.clone();
            let adder = Rc::new(slack::sign_in::SlackAdder::new(
                tokio::runtime::Handle::current(),
                backend,
                accounts.clone(),
                webview.clone(),
                urls,
                zeroize::Zeroizing::new(format!("d={COOKIE}")),
            ));

            let (refresh_tx, mut refresh_rx) = futures::channel::mpsc::unbounded();
            let adder_refresh = adder.clone();
            let refresh = tokio::task::spawn_local(async move {
                adder_refresh
                    .run_refresh(vec!["T0000001".to_string()], refresh_tx)
                    .await;
            });

            tokio::task::yield_now().await;
            tokio::task::yield_now().await;
            assert_eq!(
                *loads.borrow(),
                vec!["https://app.slack.com/client/T0000001".to_string()],
                "refresh started"
            );

            let (add_tx, _add_rx) = futures::channel::mpsc::unbounded();
            let adder_add = adder.clone();
            let add = tokio::task::spawn_local(async move {
                adder_add
                    .run_add(vec!["T0000002".to_string()], add_tx)
                    .await
            });

            tokio::task::yield_now().await;
            tokio::task::yield_now().await;
            assert_eq!(
                loads.borrow().len(),
                1,
                "add must wait for refresh: no add navigation before refresh's last result"
            );

            webview.driver.auto_emit.replace(true);
            tx.unbounded_send(Url::parse("https://app.slack.com/client/T0000001").unwrap())
                .unwrap();
            let step = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                futures::StreamExt::next(&mut refresh_rx),
            )
            .await
            .expect("refresh outcome timeout")
            .expect("refresh outcome");
            assert_eq!(step.id, "T0000001");
            refresh.await.unwrap();

            let result = tokio::time::timeout(std::time::Duration::from_secs(5), add)
                .await
                .expect("add timeout")
                .unwrap()
                .expect("add result");
            assert_eq!(result.len(), 1);
            assert_eq!(result[0].key, WorkspaceKey::new("slack", "T0000002"));
            assert!(result[0].ready);

            let saved =
                CredentialStore::load(store.as_ref(), &WorkspaceKey::new("slack", "T0000002"))
                    .await
                    .unwrap();
            assert!(saved.is_some(), "added workspace saved");
            let idx = AccountIndex::load(&accounts).unwrap();
            assert!(
                idx.accounts()
                    .iter()
                    .any(|a| a.workspace == WorkspaceKey::new("slack", "T0000002")),
                "added workspace in account index"
            );
        })
        .await;
}

#[tokio::test]
async fn refresh_reports_the_refreshed_key_without_a_pick() {
    // Equivalent to main: a refreshed added workspace yields its key without
    // the user picking a new workspace (the picker reports it on cancel/close).
    let s = server(OK).await;
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let store = Arc::new(MemoryStore::default());
    seed_added(&accounts, &store).await;

    let driver = FakeDriver::new(&config(&s.uri()));
    let (tx, mut urls) = futures::channel::mpsc::unbounded();
    *driver.tx.borrow_mut() = Some(tx);
    let backend: Arc<dyn CredentialBackend> = store.clone();
    let (progress_tx, mut progress_rx) = futures::channel::mpsc::unbounded();
    slack::sign_in::refresh_teams(
        &driver,
        &mut urls,
        &tokio::runtime::Handle::current(),
        &backend,
        &accounts,
        &format!("d={COOKIE}"),
        &["T0000001".to_string()],
        &progress_tx,
    )
    .await;

    let step = progress_rx.try_recv().expect("refresh outcome");
    assert!(
        matches!(
            step.outcome,
            sign_in::RefreshOutcome::Updated(ref key)
                if *key == WorkspaceKey::new("slack", "T0000001")
        ),
        "refreshed key reported without a pick"
    );
}

/// A host a paste run never asks anything of.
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

impl sign_in::SignInHost for IdleHost {
    fn window(&self) -> &dyn sign_in::HostWindow {
        &NoWindow
    }
    fn url_opener(&self) -> Rc<dyn Fn(&str)> {
        Rc::new(|_| {})
    }
}

/// The picker card shows the provider's own mark, shipped in this crate.
#[test]
fn the_picker_logo_is_this_crates_own_mark() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let s = SlackSignIn::new(
        rt.handle().clone(),
        std::path::PathBuf::from("accounts.json"),
        Arc::new(MemoryStore::default()),
    );
    let Some(sign_in::ProviderLogo::Svg(svg)) = s.provider_logo() else {
        panic!("an SVG logo");
    };
    assert_eq!(svg, include_bytes!("../assets/provider-logo.svg"));
}

// ---- PAR-421: a cancelled list and a sign-in that is being saved ----

/// Holds a step open: it says when it started and waits for the release.
struct Gate {
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            started: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        })
    }
}

/// Answers `auth.test` with [`OK`], but only once the test lets it.
struct HeldVerify {
    gate: Arc<Gate>,
    answer: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl wiremock::Respond for HeldVerify {
    fn respond(&self, _: &wiremock::Request) -> ResponseTemplate {
        self.gate.started.notify_one();
        // The mock server runs on a thread of its own. A test that failed drops
        // the sender, which also ends the wait.
        let _ = self.answer.lock().unwrap().recv();
        ResponseTemplate::new(200).set_body_string(OK)
    }
}

/// A memory store whose first save is written and then held open.
struct HeldStore {
    store: MemoryStore,
    gate: Option<Arc<Gate>>,
    saves: std::sync::atomic::AtomicU32,
}

impl HeldStore {
    fn new(gate: Option<Arc<Gate>>) -> Arc<Self> {
        Arc::new(Self {
            store: MemoryStore::default(),
            gate,
            saves: std::sync::atomic::AtomicU32::new(0),
        })
    }

    async fn token(&self) -> Option<String> {
        CredentialStore::load(&self.store, &WorkspaceKey::new("slack", "T0000001"))
            .await
            .unwrap()
            .map(|c| c.token.expose().to_string())
    }
}

impl slack::CredentialSource for HeldStore {
    fn load<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> futures::future::BoxFuture<'a, Result<Option<WorkspaceCredentials>, AuthError>> {
        slack::CredentialSource::load(&self.store, ws)
    }
}

impl CredentialBackend for HeldStore {
    fn save<'a>(
        &'a self,
        c: &'a WorkspaceCredentials,
    ) -> futures::future::BoxFuture<'a, Result<(), AuthError>> {
        Box::pin(async move {
            CredentialBackend::save(&self.store, c).await?;
            let first = self.saves.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
            if let Some(gate) = self.gate.as_ref().filter(|_| first) {
                gate.started.notify_one();
                gate.release.notified().await;
            }
            Ok(())
        })
    }

    fn delete<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> futures::future::BoxFuture<'a, Result<(), AuthError>> {
        CredentialBackend::delete(&self.store, ws)
    }
}

/// The account row of the workspace, if it has one.
fn account_name(accounts: &std::path::Path) -> Option<String> {
    let index = AccountIndex::load(accounts).unwrap();
    index.accounts().first().map(|a| a.name.clone())
}

/// Puts the workspace in the app with an old sign-in.
async fn seed_old(accounts: &std::path::Path, store: &HeldStore) {
    let seeded = Arc::new(MemoryStore::default());
    seed_added(accounts, &seeded).await;
    let old = CredentialStore::load(seeded.as_ref(), &WorkspaceKey::new("slack", "T0000001"))
        .await
        .unwrap()
        .unwrap();
    CredentialStore::save(&store.store, &old).await.unwrap();
}

/// Waits until the work a cancelled run left behind let go of the store.
async fn left_behind_work_ends<S>(store: &Arc<S>, mine: usize) {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while Arc::strong_count(store) > mine {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the save ends");
}

/// Runs a refresh of the workspace and cancels it (the task and the receiver
/// go away, as in a host) once `gate` says the held step started.
async fn cancel_refresh_at<S: CredentialBackend + 'static>(
    gate: &Gate,
    url: &str,
    accounts: &std::path::Path,
    store: &Arc<S>,
) {
    let driver = FakeDriver::new(&config(url));
    let (tx, mut urls) = futures::channel::mpsc::unbounded();
    *driver.tx.borrow_mut() = Some(tx);
    let backend: Arc<dyn CredentialBackend> = store.clone();
    let (progress, steps) = futures::channel::mpsc::unbounded();
    let (rt, header) = (tokio::runtime::Handle::current(), format!("d={COOKIE}"));
    let ids = ["T0000001".to_string()];
    let run = slack::sign_in::refresh_teams(
        &driver, &mut urls, &rt, &backend, accounts, &header, &ids, &progress,
    );
    tokio::select! {
        () = run => panic!("the save is held open"),
        () = gate.started.notified() => {}
        () = tokio::time::sleep(std::time::Duration::from_secs(10)) => panic!("no save started"),
    }
    drop(steps);
}

#[tokio::test]
async fn a_refresh_cancelled_while_it_verifies_stores_nothing() {
    let gate = Gate::new();
    let (answer, wait) = std::sync::mpsc::channel();
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/auth.test"))
        .respond_with(HeldVerify {
            gate: gate.clone(),
            answer: std::sync::Mutex::new(wait),
        })
        .mount(&s)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let store = HeldStore::new(None);
    seed_old(&accounts, &store).await;

    cancel_refresh_at(&gate, &s.uri(), &accounts, &store).await;
    answer.send(()).unwrap();
    left_behind_work_ends(&store, 1).await;

    assert!(
        store.token().await.as_deref() == Some("xoxc-old"),
        "nobody was told about a new sign-in, so none is stored"
    );
    assert_eq!(account_name(&accounts).as_deref(), Some("Old"));
}

#[tokio::test]
async fn a_refresh_cancelled_while_it_stores_puts_the_old_sign_in_back() {
    let s = server(OK).await;
    let gate = Gate::new();
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let store = HeldStore::new(Some(gate.clone()));
    seed_old(&accounts, &store).await;

    cancel_refresh_at(&gate, &s.uri(), &accounts, &store).await;
    gate.release.notify_one();
    left_behind_work_ends(&store, 1).await;

    assert!(
        store.token().await.as_deref() == Some("xoxc-old"),
        "nobody was told about the new sign-in, so the old one is back"
    );
    assert_eq!(account_name(&accounts).as_deref(), Some("Old"));
}

impl WebviewDriver for &FakeDriver {
    fn eval(&self, script: &'static str) -> LocalBoxFuture<'_, Result<Option<String>, AuthError>> {
        (**self).eval(script)
    }

    fn chooser_workspaces(&self) -> Option<Vec<SigninWorkspace>> {
        (**self).chooser_workspaces()
    }

    fn cookies(&self) -> Result<Vec<RawCookie>, AuthError> {
        (**self).cookies()
    }

    fn load(&self, url: &Url) -> Result<(), AuthError> {
        (**self).load(url)
    }

    fn show_handoff_page(&self, url: &Url) -> Result<(), AuthError> {
        (**self).show_handoff_page(url)
    }
}

struct FakeWebview(FakeDriver);

impl slack_auth::webview::AdderWebview for FakeWebview {
    type Driver<'a> = &'a FakeDriver;

    fn driver(&self) -> Self::Driver<'_> {
        &self.0
    }

    fn set_visible(&self, _visible: bool) -> Result<(), AuthError> {
        Ok(())
    }

    fn sign_in_done(&self) {}

    fn sign_in_resumed(&self) {}

    fn sign_in_run_ended(&self) {}
}

/// The adder of an open list over `store`.
fn adder(
    url: &str,
    accounts: &std::path::Path,
    store: &Arc<HeldStore>,
) -> slack::sign_in::SlackAdder<FakeWebview> {
    let driver = FakeDriver::new(&config(url));
    let (tx, urls) = futures::channel::mpsc::unbounded();
    *driver.tx.borrow_mut() = Some(tx);
    slack::sign_in::SlackAdder::new(
        tokio::runtime::Handle::current(),
        store.clone(),
        accounts.to_path_buf(),
        Rc::new(FakeWebview(driver)),
        urls,
        zeroize::Zeroizing::new(format!("d={COOKIE}")),
    )
}

#[tokio::test]
async fn a_new_workspace_cancelled_while_it_is_stored_is_removed_again() {
    let s = server(OK).await;
    let gate = Gate::new();
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let store = HeldStore::new(Some(gate.clone()));

    {
        let adder = adder(&s.uri(), &accounts, &store);
        let (progress, steps) = futures::channel::mpsc::unbounded();
        tokio::select! {
            _ = adder.run_add(vec!["T0000001".to_string()], progress) => {
                panic!("the save is held open")
            }
            () = gate.started.notified() => {}
            () = tokio::time::sleep(std::time::Duration::from_secs(10)) => {
                panic!("no save started")
            }
        }
        drop(steps);
    }
    gate.release.notify_one();
    left_behind_work_ends(&store, 1).await;

    assert!(store.token().await.is_none(), "no sign-in without a report");
    assert_eq!(account_name(&accounts), None);
}

#[tokio::test]
async fn an_added_workspace_is_reported_with_its_key() {
    let s = server(OK).await;
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let store = HeldStore::new(None);
    let adder = adder(&s.uri(), &accounts, &store);
    let (progress, mut steps) = futures::channel::mpsc::unbounded();
    let added = adder
        .run_add(vec!["T0000001".to_string()], progress)
        .await
        .unwrap();

    let key = WorkspaceKey::new("slack", "T0000001");
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].key, key);
    let mut saved = Vec::new();
    while let Ok(step) = steps.try_recv() {
        if step.state == sign_in::AddState::Done {
            saved.push(step.saved);
        }
    }
    assert_eq!(saved, vec![Some(key)]);
    assert!(
        store.token().await.as_deref() == Some(TOKEN),
        "the new sign-in is stored"
    );
    assert_eq!(account_name(&accounts).as_deref(), Some("Example"));
}

fn denied() -> AuthError {
    AuthError::Keychain("denied".into())
}

/// A store whose sign-ins cannot be read because of `error`, like a keychain
/// whose prompt was denied. With a gate, the first read is held open.
struct UnreadableStore {
    error: fn() -> AuthError,
    inner: Arc<HeldStore>,
    gate: Option<Arc<Gate>>,
    save_fails: bool,
}

impl slack::CredentialSource for UnreadableStore {
    fn load<'a>(
        &'a self,
        _: &'a WorkspaceKey,
    ) -> futures::future::BoxFuture<'a, Result<Option<WorkspaceCredentials>, AuthError>> {
        Box::pin(async move {
            if let Some(gate) = &self.gate {
                gate.started.notify_one();
                gate.release.notified().await;
            }
            Err((self.error)())
        })
    }
}

impl CredentialBackend for UnreadableStore {
    fn save<'a>(
        &'a self,
        c: &'a WorkspaceCredentials,
    ) -> futures::future::BoxFuture<'a, Result<(), AuthError>> {
        if self.save_fails {
            return Box::pin(async { Err(denied()) });
        }
        CredentialBackend::save(self.inner.as_ref(), c)
    }

    fn delete<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> futures::future::BoxFuture<'a, Result<(), AuthError>> {
        CredentialBackend::delete(self.inner.as_ref(), ws)
    }
}

#[tokio::test]
async fn a_failed_save_keeps_an_old_sign_in_that_cannot_be_read() {
    let s = server(OK).await;
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let old = HeldStore::new(None);
    seed_old(&accounts, &old).await;
    let backend: Arc<dyn CredentialBackend> = Arc::new(UnreadableStore {
        error: denied,
        inner: old.clone(),
        gate: None,
        save_fails: true,
    });

    let driver = FakeDriver::new(&config(&s.uri()));
    let (tx, mut urls) = futures::channel::mpsc::unbounded();
    *driver.tx.borrow_mut() = Some(tx);
    let (progress, mut steps) = futures::channel::mpsc::unbounded();
    let (rt, header) = (tokio::runtime::Handle::current(), format!("d={COOKIE}"));
    let ids = ["T0000001".to_string()];
    slack::sign_in::refresh_teams(
        &driver, &mut urls, &rt, &backend, &accounts, &header, &ids, &progress,
    )
    .await;

    assert!(
        old.token().await.as_deref() == Some("xoxc-old"),
        "a failed save never deletes the sign-in it could not read"
    );
    assert_eq!(account_name(&accounts).as_deref(), Some("Old"));
    let step = steps.try_recv().expect("the row ends");
    assert_eq!(step.outcome, sign_in::RefreshOutcome::Failed);
}

#[tokio::test]
async fn a_cancelled_save_keeps_an_old_sign_in_that_cannot_be_read() {
    let s = server(OK).await;
    let gate = Gate::new();
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let old = HeldStore::new(None);
    seed_old(&accounts, &old).await;
    let store = Arc::new(UnreadableStore {
        error: denied,
        inner: old.clone(),
        gate: Some(gate.clone()),
        save_fails: false,
    });

    cancel_refresh_at(&gate, &s.uri(), &accounts, &store).await;
    gate.release.notify_one();
    left_behind_work_ends(&store, 1).await;

    assert!(
        old.token().await.as_deref() == Some("xoxc-old"),
        "a sign-in that cannot be put back is not replaced"
    );
    assert_eq!(account_name(&accounts).as_deref(), Some("Old"));
}

// ---- PAR-450: the same rule for a sign-in that shows no list ----

/// The ways a sign-in saves without a list.
#[derive(Clone, Copy, PartialEq)]
enum NoList {
    /// Every workspace is in Parla already: all are refreshed.
    AllAdded,
    /// One new workspace, opened to be read.
    OneNew,
    /// One new workspace, already on the page.
    OnThePage,
    /// A pasted sign-in for a workspace that is in Parla already.
    PastedAgain,
    /// A pasted sign-in for a new workspace.
    PastedNew,
}

impl NoList {
    /// Whether the workspace has an old sign-in when the run starts.
    fn has_old(self) -> bool {
        matches!(self, NoList::AllAdded | NoList::PastedAgain)
    }
}

type WindowRun = LocalBoxFuture<'static, Result<sign_in::SignInResult, SignInError>>;

/// Starts the paste option with a sign-in for `T0000001`.
fn paste_run<S: CredentialBackend + 'static>(
    url: &str,
    accounts: &std::path::Path,
    store: &Arc<S>,
    progress: UnboundedSender<sign_in::RefreshStep>,
) -> WindowRun {
    let backend: Arc<dyn CredentialBackend> = store.clone();
    let localizer =
        Arc::new(i18n::Localizer::new(vec!["en".parse().unwrap()], &[slack::catalog()]).unwrap());
    SlackSignIn::new(
        tokio::runtime::Handle::current(),
        accounts.to_path_buf(),
        backend,
    )
    .run(
        "paste",
        vec![
            ("cookie".to_string(), COOKIE.to_string()),
            ("config".to_string(), config(url)),
        ],
        progress,
        &IdleHost(localizer),
    )
}

/// Starts a sign-in that finds `T0000001` and shows no list.
fn window_run<S: CredentialBackend + 'static>(
    flow: NoList,
    url: &str,
    accounts: &std::path::Path,
    store: &Arc<S>,
    progress: UnboundedSender<sign_in::RefreshStep>,
) -> WindowRun {
    if matches!(flow, NoList::PastedAgain | NoList::PastedNew) {
        return paste_run(url, accounts, store, progress);
    }
    let driver = FakeDriver::new(&config(url));
    *driver.chooser.borrow_mut() = Some(vec![listed("T0000001", "one")]);
    driver.token_after_load.set(flow != NoList::OnThePage);
    let (tx, urls) = futures::channel::mpsc::unbounded();
    tx.unbounded_send(Url::parse("https://slack.com/signin").unwrap())
        .unwrap();
    *driver.tx.borrow_mut() = Some(tx);
    let backend: Arc<dyn CredentialBackend> = store.clone();
    SlackSignIn::new(
        tokio::runtime::Handle::current(),
        accounts.to_path_buf(),
        backend,
    )
    .run_with_webview(Rc::new(FakeWebview(driver)), urls, progress)
}

/// Runs a window sign-in and cancels it like a host once `gate` says that the
/// held step started: it stops the steps, then drops the task.
async fn cancel_window_at<S: CredentialBackend + 'static>(
    flow: NoList,
    gate: &Gate,
    url: &str,
    accounts: &std::path::Path,
    store: &Arc<S>,
) {
    let (progress, mut steps) = futures::channel::mpsc::unbounded();
    let mut run = window_run(flow, url, accounts, store, progress);
    tokio::select! {
        _ = &mut run => panic!("the save is held open"),
        () = gate.started.notified() => {}
        () = tokio::time::sleep(std::time::Duration::from_secs(10)) => panic!("no save started"),
    }
    assert!(
        sign_in::stop_steps(&mut steps).is_empty(),
        "nothing reported"
    );
    drop(run);
}

/// Cancels `flow` while `auth.test` is held open, then lets it finish.
async fn cancelled_while_it_verifies(flow: NoList) {
    let gate = Gate::new();
    let (answer, wait) = std::sync::mpsc::channel();
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/auth.test"))
        .respond_with(HeldVerify {
            gate: gate.clone(),
            answer: std::sync::Mutex::new(wait),
        })
        .mount(&s)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let store = HeldStore::new(None);
    if flow.has_old() {
        seed_old(&accounts, &store).await;
    }
    let before = (store.token().await, account_name(&accounts));

    cancel_window_at(flow, &gate, &s.uri(), &accounts, &store).await;
    answer.send(()).unwrap();
    left_behind_work_ends(&store, 1).await;

    // Not `assert_eq`: a failure must not print a sign-in.
    assert!(
        (store.token().await, account_name(&accounts)) == before,
        "nobody was told about a new sign-in, so none is stored"
    );
}

#[tokio::test]
async fn refreshing_every_workspace_cancelled_while_it_verifies_stores_nothing() {
    cancelled_while_it_verifies(NoList::AllAdded).await;
}

#[tokio::test]
async fn the_one_new_workspace_cancelled_while_it_verifies_stores_nothing() {
    cancelled_while_it_verifies(NoList::OneNew).await;
}

#[tokio::test]
async fn the_workspace_on_the_page_cancelled_while_it_verifies_stores_nothing() {
    cancelled_while_it_verifies(NoList::OnThePage).await;
}

/// Cancels `flow` while the new sign-in is already written, then lets it finish.
async fn cancelled_while_it_stores(flow: NoList) {
    let s = server(OK).await;
    let gate = Gate::new();
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let store = HeldStore::new(Some(gate.clone()));
    if flow.has_old() {
        seed_old(&accounts, &store).await;
    }
    let before = (store.token().await, account_name(&accounts));

    cancel_window_at(flow, &gate, &s.uri(), &accounts, &store).await;
    gate.release.notify_one();
    left_behind_work_ends(&store, 1).await;

    assert!(
        (store.token().await, account_name(&accounts)) == before,
        "nobody was told about the new sign-in, so it is undone"
    );
}

#[tokio::test]
async fn a_window_sign_in_cancelled_while_it_stores_is_undone() {
    for flow in [NoList::AllAdded, NoList::OneNew, NoList::OnThePage] {
        cancelled_while_it_stores(flow).await;
    }
}

#[tokio::test]
async fn a_window_sign_in_without_a_list_reports_what_it_saved_once() {
    for flow in [NoList::AllAdded, NoList::OneNew, NoList::OnThePage] {
        reports_what_it_saved_once(flow).await;
    }
}

/// Runs `flow` to its end: the workspace is stored, reported once and in the
/// result.
async fn reports_what_it_saved_once(flow: NoList) {
    let s = server(OK).await;
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let store = HeldStore::new(None);
    if flow.has_old() {
        seed_old(&accounts, &store).await;
    }
    let (progress, mut steps) = futures::channel::mpsc::unbounded();
    let result = window_run(flow, &s.uri(), &accounts, &store, progress)
        .await
        .unwrap();
    let (sign_in::SignInResult::Workspaces(found) | sign_in::SignInResult::Restart(found)) = result
    else {
        panic!("no list");
    };
    let key = WorkspaceKey::new("slack", "T0000001");
    assert_eq!(found.len(), 1);
    assert!(found[0].ready);
    assert_eq!(found[0].key, key);
    assert_eq!(
        sign_in::stop_steps(&mut steps),
        vec![sign_in::RefreshStep {
            id: "T0000001".into(),
            outcome: sign_in::RefreshOutcome::Updated(key),
        }],
        "a cancel from here on still tells the app"
    );
    assert!(
        store.token().await.as_deref() == Some(TOKEN),
        "the new sign-in is stored"
    );
}

/// Runs `flow` over an old sign-in that cannot be read, cancelled or not.
async fn unreadable_is_kept(flow: NoList, cancel: bool) {
    let s = server(OK).await;
    let gate = Gate::new();
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let old = HeldStore::new(None);
    seed_old(&accounts, &old).await;
    if !flow.has_old() {
        // The account list lost it, the store did not.
        AccountIndex::update(&accounts, |index| {
            index.remove(&WorkspaceKey::new("slack", "T0000001"));
        })
        .unwrap();
    }
    let listed = account_name(&accounts);
    let store = Arc::new(UnreadableStore {
        error: denied,
        inner: old.clone(),
        gate: cancel.then(|| gate.clone()),
        save_fails: false,
    });

    if cancel {
        cancel_window_at(flow, &gate, &s.uri(), &accounts, &store).await;
        gate.release.notify_one();
    } else {
        let (progress, mut steps) = futures::channel::mpsc::unbounded();
        let _ = window_run(flow, &s.uri(), &accounts, &store, progress).await;
        assert!(sign_in::stop_steps(&mut steps).is_empty(), "nothing saved");
    }
    left_behind_work_ends(&store, 1).await;

    assert!(
        old.token().await.as_deref() == Some("xoxc-old"),
        "a sign-in that cannot be put back is not replaced"
    );
    assert_eq!(account_name(&accounts), listed);
}

#[tokio::test]
async fn a_window_sign_in_keeps_an_old_one_that_cannot_be_read() {
    for flow in [NoList::AllAdded, NoList::OneNew, NoList::OnThePage] {
        unreadable_is_kept(flow, false).await;
    }
}

#[tokio::test]
async fn a_cancelled_window_sign_in_keeps_an_old_one_that_cannot_be_read() {
    for flow in [NoList::AllAdded, NoList::OneNew, NoList::OnThePage] {
        unreadable_is_kept(flow, true).await;
    }
}

// ---- PAR-454: a damaged sign-in is replaced, a locked one never ----

#[tokio::test]
async fn a_refresh_replaces_a_damaged_sign_in() {
    let s = server(OK).await;
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let old = HeldStore::new(None);
    seed_old(&accounts, &old).await;
    let backend: Arc<dyn CredentialBackend> = Arc::new(UnreadableStore {
        error: || AuthError::Damaged,
        inner: old.clone(),
        gate: None,
        save_fails: false,
    });

    let driver = FakeDriver::new(&config(&s.uri()));
    let (tx, mut urls) = futures::channel::mpsc::unbounded();
    *driver.tx.borrow_mut() = Some(tx);
    let (progress, mut steps) = futures::channel::mpsc::unbounded();
    let (rt, header) = (tokio::runtime::Handle::current(), format!("d={COOKIE}"));
    let ids = ["T0000001".to_string()];
    slack::sign_in::refresh_teams(
        &driver, &mut urls, &rt, &backend, &accounts, &header, &ids, &progress,
    )
    .await;

    let step = steps.try_recv().expect("the row ends");
    assert_eq!(
        step.outcome,
        sign_in::RefreshOutcome::Updated(WorkspaceKey::new("slack", "T0000001"))
    );
    assert!(
        old.token().await.as_deref() == Some(TOKEN),
        "the new sign-in is stored"
    );
    assert_eq!(account_name(&accounts).as_deref(), Some("Example"));
}

/// The damaged one cannot be put back, and an unreported one never stays.
#[tokio::test]
async fn a_cancelled_replacement_of_a_damaged_sign_in_leaves_none() {
    let s = server(OK).await;
    let gate = Gate::new();
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let old = HeldStore::new(None);
    seed_old(&accounts, &old).await;
    let store = Arc::new(UnreadableStore {
        error: || AuthError::Damaged,
        inner: old.clone(),
        gate: Some(gate.clone()),
        save_fails: false,
    });

    cancel_refresh_at(&gate, &s.uri(), &accounts, &store).await;
    gate.release.notify_one();
    left_behind_work_ends(&store, 1).await;

    assert!(old.token().await.is_none(), "no sign-in is stored");
    assert_eq!(account_name(&accounts).as_deref(), Some("Old"));
}

/// Pastes a sign-in over an old one whose read fails with `error`: whether it
/// was saved, and the stored token.
async fn paste_over(error: fn() -> AuthError) -> (bool, Option<String>) {
    let s = server(OK).await;
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let old = HeldStore::new(None);
    seed_old(&accounts, &old).await;
    let store = UnreadableStore {
        error,
        inner: old.clone(),
        gate: None,
        save_fails: false,
    };
    let (progress, _steps) = futures::channel::mpsc::unbounded();
    let done = complete_manual(&store, &accounts, COOKIE, &config(&s.uri()), progress).await;
    (done.is_ok(), old.token().await)
}

#[tokio::test]
async fn a_paste_never_overwrites_a_sign_in_the_store_would_not_open() {
    assert!(
        paste_over(denied).await == (false, Some("xoxc-old".into())),
        "the old sign-in stays"
    );
}

#[tokio::test]
async fn a_paste_replaces_a_damaged_sign_in() {
    assert!(
        paste_over(|| AuthError::Damaged).await == (true, Some(TOKEN.into())),
        "the new sign-in is stored"
    );
}

/// Every log line of the process, except those of the mock HTTP server, which
/// sees the request on purpose.
struct LogLines(std::sync::Mutex<Vec<String>>);

static LOG_LINES: LogLines = LogLines(std::sync::Mutex::new(Vec::new()));

impl log::Log for LogLines {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        let target = record.target();
        if !target.starts_with("wiremock") && !target.starts_with("hyper") {
            let line = format!("{target}: {}", record.args());
            self.0.lock().unwrap().push(line);
        }
    }
    fn flush(&self) {}
}

/// A keychain with one item. Locked, it refuses every call.
#[derive(Default)]
struct OneItem {
    item: std::sync::Mutex<Option<(String, Vec<u8>)>>,
    locked: std::sync::atomic::AtomicBool,
}

impl OneItem {
    fn open(&self) -> Result<(), sign_in::KeychainError> {
        if self.locked.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(sign_in::KeychainError::Failed("locked".into()));
        }
        Ok(())
    }

    fn put(&self, secret: &str) {
        *self.item.lock().unwrap() = Some(("U0000001".into(), secret.into()));
    }

    fn secret(&self) -> Option<String> {
        let item = self.item.lock().unwrap();
        item.as_ref()
            .map(|(_, secret)| String::from_utf8(secret.clone()).unwrap())
    }
}

impl sign_in::Keychain for &'static OneItem {
    async fn read(&self, _: &str) -> Result<Option<(String, Vec<u8>)>, sign_in::KeychainError> {
        self.open()?;
        Ok(self.item.lock().unwrap().clone())
    }
    async fn write(
        &self,
        _: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<(), sign_in::KeychainError> {
        self.open()?;
        *self.item.lock().unwrap() = Some((account.into(), secret.into()));
        Ok(())
    }
    async fn delete(&self, _: &str) -> Result<(), sign_in::KeychainError> {
        self.open()?;
        *self.item.lock().unwrap() = None;
        Ok(())
    }
}

impl sign_in::ImmediateKeychain for &'static OneItem {}

#[tokio::test]
async fn replacing_and_removing_a_damaged_sign_in_logs_no_token() {
    use domain::ProviderFactory as _;
    const DAMAGED: &str = r#"{"v":1,"token":"xoxc-old","cookie":"xoxd-old","url":"broken"}"#;
    log::set_logger(&LOG_LINES).unwrap();
    log::set_max_level(log::LevelFilter::Trace);

    let s = server(OK).await;
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let keychain: &'static OneItem = Box::leak(Box::<OneItem>::default());
    let store = Arc::new(slack_auth::KeychainStore::new(keychain));
    let ws = WorkspaceKey::new("slack", "T0000001");
    let factory = slack::SlackFactory::new(
        tokio::runtime::Handle::current(),
        accounts.clone(),
        store.clone(),
    )
    .with_backend(store.clone());
    let (progress, _steps) = futures::channel::mpsc::unbounded();
    let mut shown = Vec::new();

    keychain.put(DAMAGED);
    let error = CredentialStore::load(store.as_ref(), &ws)
        .await
        .unwrap_err();
    assert!(matches!(error, AuthError::Damaged), "{error:?}");
    shown.push(format!("{error} {error:?}"));

    // Signing in again replaces it.
    complete_manual(
        store.as_ref(),
        &accounts,
        COOKIE,
        &config(&s.uri()),
        progress.clone(),
    )
    .await
    .unwrap();
    assert!(keychain.secret().unwrap().contains(TOKEN));

    // A locked store keeps it, whether signing in or removing.
    keychain.put(DAMAGED);
    keychain
        .locked
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let error = complete_manual(
        store.as_ref(),
        &accounts,
        COOKIE,
        &config(&s.uri()),
        progress,
    )
    .await
    .unwrap_err();
    shown.push(format!("{error:?}"));
    let error = factory.remove(&ws).await.unwrap_err();
    shown.push(format!("{error} {error:?}"));
    assert!(
        keychain.secret().as_deref() == Some(DAMAGED),
        "a locked store keeps it"
    );

    // Open again, removing deletes it.
    keychain
        .locked
        .store(false, std::sync::atomic::Ordering::SeqCst);
    factory.remove(&ws).await.unwrap();
    assert!(keychain.secret().is_none(), "removed");

    log::trace!("the capture works");
    let lines = LOG_LINES.0.lock().unwrap().join("\n");
    assert!(lines.contains("the capture works"));
    for text in [lines, shown.join("\n")] {
        // The text is not printed: it would hold the token.
        assert!(
            !text.contains("xoxc") && !text.contains("xoxd"),
            "a token was logged or shown"
        );
    }
}

// ---- PAR-505: the same rule for a pasted sign-in ----

#[tokio::test]
async fn a_pasted_sign_in_cancelled_while_it_verifies_stores_nothing() {
    for flow in [NoList::PastedAgain, NoList::PastedNew] {
        cancelled_while_it_verifies(flow).await;
    }
}

#[tokio::test]
async fn a_pasted_sign_in_cancelled_while_it_stores_puts_the_old_one_back() {
    cancelled_while_it_stores(NoList::PastedAgain).await;
}

#[tokio::test]
async fn a_new_pasted_sign_in_cancelled_while_it_stores_is_removed_again() {
    cancelled_while_it_stores(NoList::PastedNew).await;
}

#[tokio::test]
async fn a_pasted_sign_in_reports_what_it_saved_once() {
    for flow in [NoList::PastedAgain, NoList::PastedNew] {
        reports_what_it_saved_once(flow).await;
    }
}

#[tokio::test]
async fn a_pasted_sign_in_keeps_an_old_one_that_cannot_be_read() {
    for flow in [NoList::PastedAgain, NoList::PastedNew] {
        unreadable_is_kept(flow, false).await;
    }
}

#[tokio::test]
async fn a_cancelled_pasted_sign_in_keeps_an_old_one_that_cannot_be_read() {
    for flow in [NoList::PastedAgain, NoList::PastedNew] {
        unreadable_is_kept(flow, true).await;
    }
}

// ---- PAR-509: a cancelled sign-in never undoes a newer one ----

/// Cancels `flow` while its save is held open, signs in to the same workspace
/// again with `token`, and only then lets the first save go on. The second
/// sign-in may end before that or wait for the first one: both are fine, as
/// long as it is the one that stays.
async fn cancelled_before_a_newer_one(flow: NoList, token: &str) {
    let s = server(OK).await;
    let gate = Gate::new();
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let store = HeldStore::new(Some(gate.clone()));
    seed_old(&accounts, &store).await;
    cancel_window_at(flow, &gate, &s.uri(), &accounts, &store).await;

    let pasted = config(&s.uri()).replace(TOKEN, token);
    let (progress, mut steps) = futures::channel::mpsc::unbounded();
    let second = complete_manual(store.as_ref(), &accounts, COOKIE, &pasted, progress);
    tokio::pin!(second);
    let early = tokio::time::timeout(std::time::Duration::from_secs(1), &mut second).await;
    gate.release.notify_one();
    let found = match early {
        Ok(found) => found,
        Err(_) => tokio::time::timeout(std::time::Duration::from_secs(10), &mut second)
            .await
            .expect("the second sign-in ends"),
    }
    .unwrap();
    left_behind_work_ends(&store, 1).await;

    assert!(found[0].ready);
    assert_eq!(
        sign_in::stop_steps(&mut steps).len(),
        1,
        "the app was told about the second sign-in"
    );
    assert!(
        store.token().await.as_deref() == Some(token),
        "the undo of the cancelled sign-in replaced the newer one"
    );
    assert_eq!(account_name(&accounts).as_deref(), Some("Example"));
}

#[tokio::test]
async fn a_cancelled_window_sign_in_never_undoes_a_newer_one() {
    cancelled_before_a_newer_one(NoList::AllAdded, "xoxc-1-2-3-bbbb").await;
}

#[tokio::test]
async fn a_cancelled_pasted_sign_in_never_undoes_a_newer_one() {
    cancelled_before_a_newer_one(NoList::PastedAgain, "xoxc-1-2-3-bbbb").await;
}

/// Signing in again in the same browser session finds the same token.
#[tokio::test]
async fn a_cancelled_sign_in_never_undoes_a_newer_one_with_the_same_token() {
    cancelled_before_a_newer_one(NoList::PastedAgain, TOKEN).await;
}

// ---- PAR-511: a removed sign-in stays removed ----

/// Cancels a sign-in while its save is held open, runs `removal` of the same
/// workspace, and only then lets the save go on. The removal may end before
/// that or wait for the save: both are fine, as long as nothing comes back.
async fn removed_while_a_cancelled_one_saves(
    removal: impl AsyncFnOnce(Arc<HeldStore>, std::path::PathBuf, WorkspaceKey) -> bool,
) {
    let s = server(OK).await;
    let gate = Gate::new();
    let dir = tempfile::tempdir().unwrap();
    let accounts = dir.path().join("accounts.json");
    let store = HeldStore::new(Some(gate.clone()));
    seed_old(&accounts, &store).await;
    cancel_window_at(NoList::AllAdded, &gate, &s.uri(), &accounts, &store).await;

    let ws = WorkspaceKey::new("slack", "T0000001");
    let removal = removal(store.clone(), accounts.clone(), ws);
    tokio::pin!(removal);
    let early = tokio::time::timeout(std::time::Duration::from_secs(1), &mut removal).await;
    gate.release.notify_one();
    let removed = match early {
        Ok(removed) => removed,
        Err(_) => tokio::time::timeout(std::time::Duration::from_secs(10), &mut removal)
            .await
            .expect("the removal ends"),
    };
    left_behind_work_ends(&store, 1).await;

    assert!(removed, "the removal works");
    assert!(
        store.token().await.is_none(),
        "the undo of the cancelled sign-in stored the removed one again"
    );
    assert!(
        account_name(&accounts).is_none(),
        "the undo of the cancelled sign-in listed the removed workspace again"
    );
}

#[tokio::test]
async fn a_cancelled_sign_in_never_undoes_a_sign_out() {
    removed_while_a_cancelled_one_saves(async |store, accounts, ws| {
        sign_out(store.as_ref(), &accounts, &ws).await.is_ok()
    })
    .await;
}

/// The two steps of the app: the sign-in first, the account row last.
#[tokio::test]
async fn a_cancelled_sign_in_never_undoes_a_removal() {
    use domain::ProviderFactory as _;
    removed_while_a_cancelled_one_saves(async |store, accounts, ws| {
        let rt = tokio::runtime::Handle::current();
        let factory = slack::SlackFactory::new(rt, accounts, store.clone()).with_backend(store);
        factory.delete_sign_in(&ws).await.is_ok() && factory.remove(&ws).await.is_ok()
    })
    .await;
}
