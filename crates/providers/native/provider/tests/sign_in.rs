//! The browser sign-in against a mock server: the test plays the browser by
//! calling the loopback redirect itself.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use domain::ProviderFactory as _;
use native::sign_in::{FlowError, browser_flow};
use native::{MemorySecrets, NativeFactory, SecretStore};
use serde_json::json;
use settings::WorkspaceKey;
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn access() -> String {
    "a".repeat(32)
}
fn refresh() -> String {
    "r".repeat(32)
}

async fn server() -> MockServer {
    server_on(str::to_owned, str::to_owned).await
}

/// A server whose issuer and sign-in page are where `issuer` and `page` put
/// them, given the server's own address.
async fn server_on(issuer: fn(&str) -> String, page: fn(&str) -> String) -> MockServer {
    let s = MockServer::start().await;
    let uri = s.uri();
    let (issuer, page) = (issuer(&uri), page(&uri));
    Mock::given(method("GET"))
        .and(path("/.well-known/parla"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "protocol": {"versions": [1], "preferred": 1},
            "server": {"name": "s", "version": "0"},
            "organisation": {"id": "o", "name": "O"},
            "api_url": uri, "events_url": uri.replace("http", "ws"),
            "auth": {"issuer": issuer, "client_id": "parla-desktop"}
        })))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/.well-known/oauth-authorization-server"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "issuer": issuer,
            "authorization_endpoint": format!("{page}/oauth/authorize"),
            "token_endpoint": format!("{uri}/oauth/token"),
            "code_challenge_methods_supported": ["S256"]
        })))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .and(body_string_contains("grant_type=authorization_code"))
        .and(body_string_contains("code=the-code"))
        .and(body_string_contains("code_verifier="))
        .and(body_string_contains("device_kind=desktop"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": access(), "token_type": "Bearer", "expires_in": 3600,
            "refresh_token": refresh(), "device_id": "d1", "user_id": "u1"
        })))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/session"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "user": {"id": "u1", "handle": "ana"}, "device_id": "d1",
            "workspaces": [{"id": "w1", "name": "Acme"}, {"id": "w2", "name": "Other"}]
        })))
        .mount(&s)
        .await;
    s
}

/// Plays the browser: junk first (which must be ignored), then the answer.
fn browser(issuer: String, answer: &'static str) -> impl FnOnce(String) {
    move |url: String| {
        let u = url::Url::parse(&url).unwrap();
        let q = |k: &str| {
            u.query_pairs()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.into_owned())
                .unwrap()
        };
        assert_eq!(q("client_id"), "parla-desktop");
        assert_eq!(q("code_challenge_method"), "S256");
        let (redirect, state) = (q("redirect_uri"), q("state"));
        tokio::spawn(async move {
            let c = reqwest::Client::new();
            let stray = c.get(redirect.replace("/callback", "/other")).send().await;
            assert_eq!(stray.unwrap().status(), 404);
            let wrong = c
                .get(format!("{redirect}?code=bad&state=nope&iss={issuer}"))
                .send()
                .await;
            assert_eq!(wrong.unwrap().status(), 404);
            let _ = c
                .get(format!("{redirect}?{answer}&state={state}&iss={issuer}"))
                .send()
                .await;
        });
    }
}

#[tokio::test]
async fn sign_in_keeps_the_account_and_the_tokens() {
    let s = server().await;
    let dir = tempfile::tempdir().unwrap();
    let index = dir.path().join("native_accounts.json");
    let secrets = Arc::new(MemorySecrets::default());
    let found = browser_flow(
        &s.uri().replace("http://", ""),
        &index,
        &*secrets,
        "done <b>",
        Duration::from_secs(10),
        browser(s.uri(), "code=the-code"),
    )
    .await
    .unwrap();
    let key = WorkspaceKey::new("native", "w1");
    assert_eq!(
        (found.key.clone(), found.name.as_str(), found.ready),
        (key.clone(), "Acme", true)
    );
    let stored = secrets.load(&key).await.unwrap().unwrap();
    let text = String::from_utf8(stored.to_vec()).unwrap();
    assert!(text.contains(&access()) && text.contains(&refresh()));

    // The factory the app builds sees the account.
    let secrets: Arc<dyn SecretStore> = secrets;
    let f = NativeFactory::stored(tokio::runtime::Handle::current(), index, secrets);
    assert_eq!(f.accounts(), vec![key.clone()]);
    assert_eq!(f.account_info()[0].name.as_ref(), "Acme");
    // Signing the account out forgets the row and the tokens.
    f.remove(&key).await.unwrap();
    assert!(f.accounts().is_empty());
}

#[tokio::test]
async fn no_address_is_asked_for_again() {
    let dir = tempfile::tempdir().unwrap();
    let e = browser_flow(
        "  ",
        &dir.path().join("a.json"),
        &MemorySecrets::default(),
        "",
        Duration::from_secs(1),
        |_| panic!("no browser without an address"),
    )
    .await
    .unwrap_err();
    assert_eq!(e, FlowError::Address);
}

#[tokio::test]
async fn a_browser_that_never_answers_times_out_and_saves_nothing() {
    let s = server().await;
    let dir = tempfile::tempdir().unwrap();
    let index = dir.path().join("a.json");
    let secrets = MemorySecrets::default();
    let e = browser_flow(
        &s.uri(),
        &index,
        &secrets,
        "",
        Duration::from_millis(200),
        |_| {},
    )
    .await
    .unwrap_err();
    assert_eq!(e, FlowError::Timeout);
    assert!(!index.exists());
}

#[tokio::test]
async fn a_refusal_in_the_browser_is_reported() {
    let s = server().await;
    let dir = tempfile::tempdir().unwrap();
    let secrets = MemorySecrets::default();
    let e = browser_flow(
        &s.uri(),
        &dir.path().join("a.json"),
        &secrets,
        "",
        Duration::from_secs(10),
        browser(
            s.uri(),
            "error=access_denied&error_description=not%20allowed",
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(e, FlowError::Denied("not allowed".into()));
    assert!(
        secrets
            .load(&WorkspaceKey::new("native", "w1"))
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn an_address_that_is_not_a_parla_server_is_an_error() {
    let s = MockServer::start().await; // serves nothing: 404
    let dir = tempfile::tempdir().unwrap();
    let e = browser_flow(
        &s.uri(),
        &dir.path().join("a.json"),
        &MemorySecrets::default(),
        "",
        Duration::from_secs(1),
        |_| panic!("no browser for a server that is not Parla"),
    )
    .await
    .unwrap_err();
    assert!(matches!(e, FlowError::Other(_)), "{e:?}");
}

#[tokio::test]
async fn has_credential_follows_the_secret_store() {
    let dir = tempfile::tempdir().unwrap();
    let key = WorkspaceKey::new("native", "w1");
    let secrets = Arc::new(MemorySecrets::default());
    let store: Arc<dyn SecretStore> = secrets.clone();
    let f = NativeFactory::stored(
        tokio::runtime::Handle::current(),
        dir.path().join("native_accounts.json"),
        store,
    );
    assert!(!f.has_credential(&key));
    secrets.save(&key, b"secret").await.unwrap();
    assert!(f.has_credential(&key));
}

/// The picker card shows Parla's own mark for Parla Server.
#[test]
fn the_picker_logo_is_parlas_mark() {
    use sign_in::SignIn as _;
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let s = native::sign_in::NativeSignIn::new(
        rt.handle().clone(),
        std::path::PathBuf::from("accounts.json"),
        Arc::new(MemorySecrets::default()),
    );
    assert_eq!(s.provider_logo(), Some(sign_in::ProviderLogo::Parla));
}

/// The host of a sign-in call: no window, and every address it opens is noted.
#[derive(Default)]
struct Host(Rc<RefCell<Vec<String>>>);

impl raw_window_handle::HasWindowHandle for Host {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        Err(raw_window_handle::HandleError::Unavailable)
    }
}
impl sign_in::HostWindow for Host {
    fn size(&self) -> (f32, f32) {
        (640.0, 480.0)
    }
}
impl sign_in::LocalizerSource for Host {
    fn localizer(&self) -> Arc<i18n::Localizer> {
        Arc::new(i18n::Localizer::new(vec!["en".parse().unwrap()], &[]).unwrap())
    }
}
impl sign_in::SignInHost for Host {
    fn window(&self) -> &dyn sign_in::HostWindow {
        self
    }
    fn url_opener(&self) -> Rc<dyn Fn(&str)> {
        let opened = self.0.clone();
        Rc::new(move |url| opened.borrow_mut().push(url.to_owned()))
    }
}

/// Runs the option of the screen with `address` typed, for a short while.
async fn run_typed(
    address: &str,
    dir: &std::path::Path,
    host: &Host,
) -> Option<Result<sign_in::SignInResult, sign_in::SignInError>> {
    use sign_in::SignIn as _;
    let s = native::sign_in::NativeSignIn::new(
        tokio::runtime::Handle::current(),
        dir.join("a.json"),
        Arc::new(MemorySecrets::default()),
    );
    let run = s.run(
        native::sign_in::OPTION_BROWSER,
        vec![(native::sign_in::FIELD_ADDRESS.into(), address.into())],
        futures::channel::mpsc::unbounded().0,
        host,
    );
    tokio::time::timeout(Duration::from_secs(2), run).await.ok()
}

/// The mock server's issuer is on `127.0.0.1`; the person typed `localhost`.
#[tokio::test]
async fn another_issuer_host_is_named_before_the_browser_opens() {
    let s = server().await;
    let dir = tempfile::tempdir().unwrap();
    let host = Host::default();
    let typed = s.uri().replace("127.0.0.1", "localhost");
    let run = run_typed(&typed, dir.path(), &host).await;
    assert!(
        host.0.borrow().is_empty(),
        "the browser opened before the other host was named"
    );
    let Some(Ok(sign_in::SignInResult::ConfirmHost(confirm))) = run else {
        panic!("the other host is named");
    };
    assert_eq!(
        (confirm.typed.as_str(), confirm.host.as_str()),
        ("localhost", "127.0.0.1")
    );

    // Going on opens the browser, and its answer finishes the sign-in.
    let answer = async {
        while host.0.borrow().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let url = host.0.borrow()[0].clone();
        browser(s.uri(), "code=the-code")(url);
    };
    let (done, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!((confirm.proceed)(), answer)
    })
    .await
    .unwrap();
    let Ok(sign_in::SignInResult::Workspaces(found)) = done else {
        panic!("signed in");
    };
    assert_eq!(found[0].key, WorkspaceKey::new("native", "w1"));
    assert_eq!(host.0.borrow().len(), 1);
}

/// `address` on the other name of this machine.
fn on_localhost(address: &str) -> String {
    address.replace("127.0.0.1", "localhost")
}

fn host_of(url: &str) -> String {
    let url = url::Url::parse(url).unwrap();
    url.host_str().unwrap().to_owned()
}

/// Signs in at `s` and checks that the step names `page` and that going on
/// opens that very host.
async fn names_the_opened_host(s: &MockServer, page: &str) {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::default();
    let run = run_typed(&s.uri(), dir.path(), &host).await;
    assert!(
        host.0.borrow().is_empty(),
        "the browser opened before the host of the page was named"
    );
    let Some(Ok(sign_in::SignInResult::ConfirmHost(confirm))) = run else {
        panic!("the host of the page is named");
    };
    assert_eq!(
        (confirm.typed.as_str(), confirm.host.as_str()),
        ("127.0.0.1", page)
    );
    let wait = tokio::time::timeout(Duration::from_secs(1), (confirm.proceed)()).await;
    assert!(wait.is_err(), "it waits for the browser");
    let opened = host.0.borrow();
    assert_eq!(opened.len(), 1);
    assert_eq!(
        host_of(&opened[0]),
        page,
        "the named host is the opened one"
    );
}

#[tokio::test]
async fn a_page_on_another_host_than_the_typed_issuer_is_named() {
    let s = server_on(str::to_owned, |_| "https://id.example.net".into()).await;
    names_the_opened_host(&s, "id.example.net").await;
}

#[tokio::test]
async fn a_page_on_a_third_host_is_named_instead_of_the_issuer() {
    let s = server_on(on_localhost, |_| "https://login.example.com".into()).await;
    names_the_opened_host(&s, "login.example.com").await;
}

#[tokio::test]
async fn a_page_on_the_typed_host_opens_at_once_whatever_the_issuer() {
    let s = server_on(on_localhost, str::to_owned).await;
    let dir = tempfile::tempdir().unwrap();
    let host = Host::default();
    let run = run_typed(&s.uri(), dir.path(), &host).await;
    assert!(run.is_none(), "it waits for the browser");
    let opened = host.0.borrow();
    assert_eq!(opened.len(), 1);
    assert_eq!(host_of(&opened[0]), "127.0.0.1");
}

#[tokio::test]
async fn the_typed_host_opens_the_browser_at_once() {
    let s = server().await;
    let dir = tempfile::tempdir().unwrap();
    let host = Host::default();
    let run = run_typed(&s.uri(), dir.path(), &host).await;
    assert!(run.is_none(), "it waits for the browser");
    assert_eq!(host.0.borrow().len(), 1);
}

#[test]
fn hosts_are_compared_without_case_scheme_port_or_path() {
    let other = |typed: &str, issuer: &str| native::auth::other_host(typed, issuer).unwrap();
    for typed in [
        "chat.example.org",
        "Chat.Example.ORG",
        "chat.example.org:8443",
        "https://chat.example.org/team",
    ] {
        assert_eq!(other(typed, "https://chat.example.org"), None, "{typed}");
    }
    assert_eq!(
        other("b\u{fc}cher.example", "https://xn--bcher-kva.example"),
        None,
        "one name in two spellings"
    );
    let found = other("chat.example.org:8443", "https://id.example.org/a").unwrap();
    assert_eq!(
        (found.typed.as_str(), found.issuer.as_str()),
        ("chat.example.org", "id.example.org")
    );
}

#[test]
fn a_look_alike_host_is_named_in_punycode() {
    // The first letter is a Cyrillic "a".
    let found = native::auth::other_host("apple.example", "https://\u{430}pple.example")
        .unwrap()
        .expect("another host");
    assert_eq!(found.typed, "apple.example");
    assert!(found.issuer.starts_with("xn--"), "{}", found.issuer);
}
