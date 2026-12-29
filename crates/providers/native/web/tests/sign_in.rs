//! The redirect sign-in against a mock server: the test plays the browser by
//! reading the URL the navigator was given and calling back with a code.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use native::SecretStore as _;
use native_web::sign_in::{FlowError, Navigator};
use native_web::{KeyValue, MemoryKeyValue, WebSignIn};
use serde_json::json;
use settings::WorkspaceKey;
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[derive(Default)]
struct Nav(Mutex<Vec<String>>);

impl Navigator for Nav {
    fn go(&self, url: &str) {
        self.0.lock().unwrap().push(url.to_owned());
    }
}

async fn server() -> MockServer {
    server_with(None).await
}

/// A server whose discovery names the browser client (`auth.web_client_id`), or not.
async fn server_with(web_client_id: Option<&str>) -> MockServer {
    server_on(web_client_id, str::to_owned, str::to_owned).await
}

/// A server whose issuer and sign-in page are where `issuer` and `page` put
/// them, given the server's own address.
async fn server_on(
    web_client_id: Option<&str>,
    issuer: fn(&str) -> String,
    page: fn(&str) -> String,
) -> MockServer {
    let s = MockServer::start().await;
    let (issuer, page) = (issuer(&s.uri()), page(&s.uri()));
    let client = web_client_id.unwrap_or("parla-web").to_owned();
    let mut auth = json!({"issuer": issuer, "client_id": "parla-desktop"});
    if let Some(id) = web_client_id {
        auth["web_client_id"] = json!(id);
    }
    let uri = s.uri();
    Mock::given(method("GET"))
        .and(path("/.well-known/parla"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "protocol": {"versions": [1], "preferred": 1},
            "server": {"name": "s", "version": "0"},
            "organisation": {"id": "o", "name": "O"},
            "api_url": uri, "events_url": uri.replace("http", "ws"),
            "auth": auth
        })))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/.well-known/oauth-authorization-server"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "issuer": issuer,
            "authorization_endpoint": format!("{page}/oauth/authorize"),
            "token_endpoint": format!("{uri}/oauth/token"),
            "revocation_endpoint": format!("{uri}/oauth/revoke"),
            "code_challenge_methods_supported": ["S256"]
        })))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .and(body_string_contains("code=the-code"))
        .and(body_string_contains(format!("client_id={client}")))
        .and(body_string_contains("device_kind=web"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "a".repeat(32), "token_type": "Bearer", "expires_in": 3600,
            "refresh_token": "r".repeat(32), "device_id": "d1", "user_id": "u1"
        })))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/oauth/revoke"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/session"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "user": {"id": "u1", "handle": "ana"}, "device_id": "d1",
            "workspaces": [{"id": "w1", "name": "Acme"}]
        })))
        .mount(&s)
        .await;
    s
}

fn flow(kv: Arc<MemoryKeyValue>, nav: Arc<Nav>) -> WebSignIn {
    WebSignIn::new(
        "https://chat.example.org/app/callback/",
        kv,
        nav,
        Arc::new(tokio::runtime::Handle::current()),
    )
}

#[tokio::test]
async fn a_redirect_sign_in_keeps_the_account_and_the_tokens() {
    let s = server().await;
    let (kv, nav) = (
        Arc::new(MemoryKeyValue::default()),
        Arc::new(Nav::default()),
    );
    let f = flow(kv.clone(), nav.clone());
    f.begin(&s.uri().replace("http://", "")).await.unwrap();

    let url = nav.0.lock().unwrap()[0].clone();
    let u = url::Url::parse(&url).unwrap();
    let q = |k: &str| {
        u.query_pairs()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.into_owned())
            .unwrap()
    };
    assert_eq!(q("client_id"), "parla-web");
    assert_eq!(q("redirect_uri"), "https://chat.example.org/app/callback/");
    assert_eq!(q("scope"), "chat");
    assert!(f.pending().is_some(), "the state waits in storage");

    // The page comes back (a new WebSignIn over the same storage).
    let back = flow(kv.clone(), nav);
    let answer = format!(
        "https://chat.example.org/app/callback/?code=the-code&state={}&iss={}",
        q("state"),
        s.uri()
    );
    let c = back.complete(&answer).await.unwrap();
    let key = WorkspaceKey::new("native", "w1");
    assert_eq!(
        (c.key.clone(), c.name.as_str(), c.ready),
        (key.clone(), "Acme", true)
    );
    assert!(back.pending().is_none(), "used once");
    assert_eq!(back.accounts().len(), 1);
    // The tab keeps the refresh token, not the access token.
    let stored = native_web::WebSecrets::new(kv)
        .load(&key)
        .await
        .unwrap()
        .unwrap();
    let (access, refresh) = native::decode_tokens(&stored).unwrap();
    assert_eq!(access.as_str(), "");
    assert_eq!(
        refresh.as_deref().map(String::as_str),
        Some("r".repeat(32).as_str())
    );
}

#[tokio::test]
async fn the_browser_client_is_the_one_the_server_names() {
    let s = server_with(Some("custom-web")).await;
    let (kv, nav) = (
        Arc::new(MemoryKeyValue::default()),
        Arc::new(Nav::default()),
    );
    let f = flow(kv.clone(), nav.clone());
    f.begin(&s.uri()).await.unwrap();
    let url = url::Url::parse(&nav.0.lock().unwrap()[0]).unwrap();
    let pairs: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(pairs["client_id"], "custom-web");
    // The code is redeemed as that client, and signing out revokes as it.
    let answer = format!(
        "https://chat.example.org/app/callback/?code=the-code&state={}&iss={}",
        pairs["state"],
        s.uri()
    );
    let back = flow(kv, nav);
    let c = back.complete(&answer).await.unwrap();
    assert_eq!(back.accounts()[0].client_id.as_deref(), Some("custom-web"));
    back.sign_out_account(&c.key).await.unwrap();
    let reqs = s.received_requests().await.unwrap();
    let revoke = reqs
        .iter()
        .find(|r| r.url.path() == "/oauth/revoke")
        .unwrap();
    assert!(
        String::from_utf8_lossy(&revoke.body).contains("client_id=custom-web"),
        "revoked as the named client"
    );
}

#[tokio::test]
async fn an_answer_with_another_state_is_not_ours() {
    let s = server().await;
    let (kv, nav) = (
        Arc::new(MemoryKeyValue::default()),
        Arc::new(Nav::default()),
    );
    let f = flow(kv.clone(), nav);
    f.begin(&s.uri().replace("http://", "")).await.unwrap();
    let answer = format!(
        "https://chat.example.org/app/callback/?code=the-code&state=forged&iss={}",
        s.uri()
    );
    assert_eq!(
        f.complete(&answer).await.unwrap_err(),
        FlowError::NotStarted
    );
    assert!(
        f.pending().is_none(),
        "a forged answer burns the pending state"
    );
}

#[tokio::test]
async fn no_pending_sign_in_and_no_address() {
    let f = flow(Arc::default(), Arc::default());
    assert_eq!(
        f.complete("https://h/app/callback/?code=x")
            .await
            .unwrap_err(),
        FlowError::NotStarted
    );
    assert_eq!(f.begin("  ").await.unwrap_err(), FlowError::Address);
}

#[tokio::test]
async fn a_refusal_the_server_redirects_with_is_a_clear_error() {
    let s = server().await;
    let kv = Arc::new(MemoryKeyValue::default());
    let f = flow(kv.clone(), Arc::default());
    f.begin(&s.uri().replace("http://", "")).await.unwrap();
    let state =
        serde_json::from_str::<serde_json::Value>(&kv.get("parla.native.signin.pending").unwrap())
            .unwrap()["begin"]["state"]
            .as_str()
            .unwrap()
            .to_owned();
    let answer = format!(
        "https://chat.example.org/app/callback/?error=access_denied&error_description=No.&state={state}&iss={}",
        s.uri()
    );
    assert_eq!(
        f.complete(&answer).await.unwrap_err(),
        FlowError::Denied("No.".into())
    );
}

#[tokio::test]
async fn signing_out_revokes_the_refresh_token_then_clears_the_tab() {
    let s = server().await;
    let (kv, nav) = (
        Arc::new(MemoryKeyValue::default()),
        Arc::new(Nav::default()),
    );
    let f = flow(kv.clone(), nav.clone());
    f.begin(&s.uri().replace("http://", "")).await.unwrap();
    let url = nav.0.lock().unwrap()[0].clone();
    let state = url::Url::parse(&url)
        .unwrap()
        .query_pairs()
        .find(|(n, _)| n == "state")
        .unwrap()
        .1
        .into_owned();
    let back = flow(kv.clone(), nav);
    let answer = format!(
        "https://chat.example.org/app/callback/?code=the-code&state={state}&iss={}",
        s.uri()
    );
    let c = back.complete(&answer).await.unwrap();

    back.sign_out_account(&c.key).await.unwrap();

    let revoked: Vec<String> = s
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.url.path() == "/oauth/revoke")
        .map(|r| String::from_utf8(r.body).unwrap())
        .collect();
    assert_eq!(revoked.len(), 1, "{revoked:?}");
    assert!(
        revoked[0].contains(&format!("token={}", "r".repeat(32))),
        "{}",
        revoked[0]
    );
    assert!(revoked[0].contains("client_id=parla-web"));
    assert!(back.accounts().is_empty());
    assert!(
        native_web::WebSecrets::new(kv)
            .load(&c.key)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn signing_out_clears_the_tab_even_when_the_server_cannot_be_reached() {
    let s = server().await;
    let (kv, nav) = (
        Arc::new(MemoryKeyValue::default()),
        Arc::new(Nav::default()),
    );
    let f = flow(kv.clone(), nav.clone());
    f.begin(&s.uri().replace("http://", "")).await.unwrap();
    let url = nav.0.lock().unwrap()[0].clone();
    let state = url::Url::parse(&url)
        .unwrap()
        .query_pairs()
        .find(|(n, _)| n == "state")
        .unwrap()
        .1
        .into_owned();
    let back = flow(kv.clone(), nav);
    let answer = format!(
        "https://chat.example.org/app/callback/?code=the-code&state={state}&iss={}",
        s.uri()
    );
    let c = back.complete(&answer).await.unwrap();
    drop(s); // the server goes away
    assert!(back.sign_out_account(&c.key).await.is_ok());
    assert!(back.accounts().is_empty());
    assert!(
        native_web::WebSecrets::new(kv)
            .load(&c.key)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_kept_account_starts_a_provider_without_signing_in_again() {
    let s = server().await;
    // Only the renewed access token is let in: the tab kept the refresh token only.
    let gate = |ok: serde_json::Value, also: Option<char>| {
        let good = format!("Bearer {}", "b".repeat(32));
        let other = also.map(|c| format!("Bearer {}", c.to_string().repeat(32)));
        move |r: &wiremock::Request| {
            let granted = r.headers.get("authorization").is_some_and(|v| {
                v.to_str()
                    .is_ok_and(|v| v == good || Some(v) == other.as_deref())
            });
            // Like the server: an empty bearer is `unauthenticated`, only a
            // well-formed stale token is `token_expired`.
            let empty = r
                .headers
                .get("authorization")
                .is_none_or(|v| v.to_str().is_ok_and(|v| v.trim() == "Bearer"));
            if granted {
                ResponseTemplate::new(200).set_body_json(ok.clone())
            } else if empty {
                ResponseTemplate::new(401)
                    .set_body_json(json!({"error": {"code": "unauthenticated", "message": "x"}}))
            } else {
                ResponseTemplate::new(401)
                    .set_body_json(json!({"error": {"code": "token_expired", "message": "x"}}))
            }
        }
    };
    Mock::given(method("GET"))
        .and(path("/v1/session"))
        .respond_with(gate(
            json!({
                "user": {"id": "u1", "handle": "ana"}, "device_id": "d1",
                "workspaces": [{"id": "w1", "name": "Acme"}]
            }),
            Some('a'),
        ))
        .with_priority(1)
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(wiremock::matchers::path_regex(r"/bootstrap$"))
        .respond_with(gate(
            json!({
                "self": "u1", "workspace": {"id": "w1", "name": "Acme"},
                "conversations": [], "members": [], "epoch": "e", "seq": 0
            }),
            None,
        ))
        .mount(&s)
        .await;
    // A renewed access token for the refresh the restore has to do.
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .and(body_string_contains("grant_type=refresh_token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "b".repeat(32), "token_type": "Bearer", "expires_in": 3600,
            "refresh_token": "s".repeat(32)
        })))
        .mount(&s)
        .await;
    let (kv, nav) = (
        Arc::new(MemoryKeyValue::default()),
        Arc::new(Nav::default()),
    );
    let f = flow(kv.clone(), nav.clone());
    f.begin(&s.uri().replace("http://", "")).await.unwrap();
    let state = url::Url::parse(&nav.0.lock().unwrap()[0])
        .unwrap()
        .query_pairs()
        .find(|(n, _)| n == "state")
        .unwrap()
        .1
        .into_owned();
    let answer = format!(
        "https://chat.example.org/app/callback/?code=the-code&state={state}&iss={}",
        s.uri()
    );
    let c = flow(kv.clone(), nav.clone())
        .complete(&answer)
        .await
        .unwrap();

    // A reload: a new value over the same storage.
    let again = flow(kv.clone(), nav);
    let transport = native::Transport::desktop(tokio::runtime::Handle::current());
    let p = again.start(&c.key, transport).await.unwrap();
    assert_eq!(domain::ChatProvider::workspace(&*p), &c.key);
    // The rotated refresh token was saved back to the tab.
    let stored = native_web::WebSecrets::new(kv)
        .load(&c.key)
        .await
        .unwrap()
        .unwrap();
    let (_, refresh) = native::decode_tokens(&stored).unwrap();
    assert_eq!(
        refresh.as_deref().map(String::as_str),
        Some("s".repeat(32).as_str())
    );
}

/// A store whose writes can be made to fail.
#[derive(Default)]
struct FlakyKv {
    inner: MemoryKeyValue,
    broken: std::sync::atomic::AtomicBool,
}

impl KeyValue for FlakyKv {
    fn get(&self, key: &str) -> Option<String> {
        self.inner.get(key)
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        if self.broken.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("storage is full".into());
        }
        self.inner.set(key, value)
    }
    fn remove(&self, key: &str) {
        self.inner.remove(key)
    }
}

#[tokio::test]
async fn the_tokens_go_even_when_the_account_row_cannot_be_rewritten() {
    let kv = Arc::new(FlakyKv::default());
    let ws = WorkspaceKey::new("native", "w1");
    let secrets = native_web::WebSecrets::new(kv.clone());
    secrets
        .save(
            &ws,
            &native::encode_tokens(&native::auth::Tokens {
                access: "a".repeat(32),
                refresh: Some("r".repeat(32)),
                expires_in: None,
                device_id: None,
                user_id: None,
            }),
        )
        .await
        .unwrap();
    native_web::WebAccounts::new(kv.clone())
        .upsert(native_web::WebAccount {
            workspace: "w1".into(),
            name: "Acme".into(),
            address: "https://chat.example.org".into(),
            user_id: "u1".into(),
            revocation_endpoint: None,
            client_id: None,
        })
        .unwrap();
    kv.broken.store(true, std::sync::atomic::Ordering::SeqCst);
    let f = WebSignIn::new(
        "https://chat.example.org/app/callback/",
        kv.clone(),
        Arc::new(Nav::default()),
        Arc::new(tokio::runtime::Handle::current()),
    );
    assert!(f.sign_out_account(&ws).await.is_err(), "the row stays");
    assert!(
        native_web::WebSecrets::new(kv.clone())
            .load(&ws)
            .await
            .unwrap()
            .is_none(),
        "the refresh token must not outlive a sign-out"
    );
}

#[tokio::test]
async fn a_started_provider_keeps_its_call_key_in_the_tab() {
    let s = server().await;
    // The server offers encrypted relay calls, so a join asks for the key first.
    Mock::given(method("GET"))
        .and(wiremock::matchers::path_regex(r"/bootstrap$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "self": "u1", "workspace": {"id": "w1", "name": "Acme"},
            "conversations": [], "members": [], "epoch": "e", "seq": 0,
            "capabilities": ["calls_relay", "call_e2ee"]
        })))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .and(body_string_contains("grant_type=refresh_token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "b".repeat(32), "token_type": "Bearer", "expires_in": 3600,
            "refresh_token": "s".repeat(32)
        })))
        .mount(&s)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/devices/current/call-identity"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&s)
        .await;
    let (kv, nav) = (
        Arc::new(MemoryKeyValue::default()),
        Arc::new(Nav::default()),
    );
    let f = flow(kv.clone(), nav.clone());
    f.begin(&s.uri().replace("http://", "")).await.unwrap();
    let state = url::Url::parse(&nav.0.lock().unwrap()[0])
        .unwrap()
        .query_pairs()
        .find(|(n, _)| n == "state")
        .unwrap()
        .1
        .into_owned();
    let answer = format!(
        "https://chat.example.org/app/callback/?code=the-code&state={state}&iss={}",
        s.uri()
    );
    let c = flow(kv.clone(), nav.clone())
        .complete(&answer)
        .await
        .unwrap();

    // Two page loads, each joining a call: the server sees one key.
    for _ in 0..2 {
        let again = flow(kv.clone(), nav.clone());
        let transport = native::Transport::desktop(tokio::runtime::Handle::current());
        let p = again.start(&c.key, transport).await.unwrap();
        let _ =
            domain::ChatProvider::relay_call_join(&*p, &domain::ConversationId("c1".into())).await;
    }
    let keys: Vec<String> = s
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.url.path() == "/v1/devices/current/call-identity")
        .map(|r| String::from_utf8(r.body).unwrap())
        .collect();
    assert_eq!(keys.len(), 2, "{keys:?}");
    assert_eq!(keys[0], keys[1], "a reload keeps the key");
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
    kv: Arc<MemoryKeyValue>,
    nav: Arc<Nav>,
) -> Option<Result<sign_in::SignInResult, sign_in::SignInError>> {
    use sign_in::SignIn as _;
    let run = flow(kv, nav).run(
        native_web::sign_in::OPTION_BROWSER,
        vec![(native_web::sign_in::FIELD_ADDRESS.into(), address.into())],
        futures::channel::mpsc::unbounded().0,
        &Host::default(),
    );
    tokio::time::timeout(Duration::from_secs(2), run).await.ok()
}

/// The mock server's sign-in page is on `127.0.0.1`; the person typed `localhost`.
#[tokio::test]
async fn another_sign_in_host_is_named_before_the_page_is_left() {
    let s = server().await;
    let (kv, nav) = (
        Arc::new(MemoryKeyValue::default()),
        Arc::new(Nav::default()),
    );
    let typed = s.uri().replace("127.0.0.1", "localhost");
    let run = run_typed(&typed, kv.clone(), nav.clone()).await;
    assert!(
        nav.0.lock().unwrap().is_empty(),
        "the page was left before the other host was named"
    );
    let Some(Ok(sign_in::SignInResult::ConfirmHost(confirm))) = run else {
        panic!("the other host is named");
    };
    assert_eq!(
        (confirm.typed.as_str(), confirm.host.as_str()),
        ("localhost", "127.0.0.1")
    );
    let f = flow(kv, nav.clone());
    assert!(f.pending().is_none(), "nothing is kept yet");

    let left = tokio::time::timeout(Duration::from_millis(50), (confirm.proceed)()).await;
    assert!(left.is_err(), "the page is being left");
    assert_eq!(nav.0.lock().unwrap().len(), 1);
    assert_eq!(f.pending().unwrap().address, typed);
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
/// leaves for that very host.
async fn names_the_opened_host(s: &MockServer, page: &str) {
    let nav = Arc::new(Nav::default());
    let run = run_typed(&s.uri(), Arc::new(MemoryKeyValue::default()), nav.clone()).await;
    assert!(
        nav.0.lock().unwrap().is_empty(),
        "the page was left before the host of the next one was named"
    );
    let Some(Ok(sign_in::SignInResult::ConfirmHost(confirm))) = run else {
        panic!("the host of the page is named");
    };
    assert_eq!(
        (confirm.typed.as_str(), confirm.host.as_str()),
        ("127.0.0.1", page)
    );
    let left = tokio::time::timeout(Duration::from_millis(50), (confirm.proceed)()).await;
    assert!(left.is_err(), "the page is being left");
    let opened = nav.0.lock().unwrap();
    assert_eq!(opened.len(), 1);
    assert_eq!(
        host_of(&opened[0]),
        page,
        "the named host is the opened one"
    );
}

#[tokio::test]
async fn a_page_on_another_host_than_the_typed_issuer_is_named() {
    let s = server_on(None, str::to_owned, |_| "https://id.example.net".into()).await;
    names_the_opened_host(&s, "id.example.net").await;
}

#[tokio::test]
async fn a_page_on_a_third_host_is_named_instead_of_the_issuer() {
    let s = server_on(None, on_localhost, |_| "https://login.example.com".into()).await;
    names_the_opened_host(&s, "login.example.com").await;
}

#[tokio::test]
async fn a_page_on_the_typed_host_opens_at_once_whatever_the_issuer() {
    let s = server_on(None, on_localhost, str::to_owned).await;
    let nav = Arc::new(Nav::default());
    let run = run_typed(&s.uri(), Arc::new(MemoryKeyValue::default()), nav.clone()).await;
    assert!(run.is_none(), "the page is being left");
    let opened = nav.0.lock().unwrap();
    assert_eq!(opened.len(), 1);
    assert_eq!(host_of(&opened[0]), "127.0.0.1");
}

#[tokio::test]
async fn the_typed_host_leaves_the_page_at_once() {
    let s = server().await;
    let (kv, nav) = (
        Arc::new(MemoryKeyValue::default()),
        Arc::new(Nav::default()),
    );
    let run = run_typed(&s.uri(), kv, nav.clone()).await;
    assert!(run.is_none(), "the page is being left");
    assert_eq!(nav.0.lock().unwrap().len(), 1);
}
