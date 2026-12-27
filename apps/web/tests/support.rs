//! Shared test helpers: a sign-in flow over memory, and a provider starter.

use std::sync::Arc;
use std::time::Duration;

use domain::test_support::{FakeProvider, cid, conv, member, msg, uid};
use domain::{ChatProvider, ProviderError, ProviderEvent};
use futures::future::BoxFuture;
use native_web::sign_in::Navigator;
use native_web::{MemoryKeyValue, WebAccount, WebAccounts};
use parla_web::{Started, Starter};
use settings::WorkspaceKey;

pub struct NoNav;
impl Navigator for NoNav {
    fn go(&self, _: &str) {}
}

/// Nothing runs: the tests that use it never reach the network.
pub struct NoRuntime;
impl native::Runtime for NoRuntime {
    fn spawn(&self, _: BoxFuture<'static, ()>) {}
    fn sleep(&self, _: Duration) -> BoxFuture<'static, ()> {
        Box::pin(std::future::pending())
    }
}

pub fn flow(kv: Arc<MemoryKeyValue>) -> native_web::WebSignIn {
    native_web::WebSignIn::new(
        "https://chat.example.com/app/callback/",
        kv,
        Arc::new(NoNav),
        Arc::new(NoRuntime),
    )
}

pub fn keep_account(kv: &Arc<MemoryKeyValue>) {
    WebAccounts::new(kv.clone())
        .upsert(WebAccount {
            workspace: "w1".into(),
            name: "Acme".into(),
            address: "https://chat.example.com".into(),
            user_id: "u1".into(),
            revocation_endpoint: None,
            client_id: None,
        })
        .unwrap();
}

pub fn fake() -> Arc<FakeProvider> {
    let p = FakeProvider::new("w1", uid("u1"));
    p.add_member(member("u1", "Ana"));
    p.add_conversation(conv("c1", "general"));
    p.add_messages(&cid("c1"), vec![msg("c1", "1.000001", "hello")]);
    p.push_event(ProviderEvent::Connected { reconnect: false });
    Arc::new(p)
}

/// An eraser for the tests that do not look at the device database.
pub fn no_eraser() -> parla_web::device_store::Eraser {
    std::rc::Rc::new(|_| {})
}

pub fn starter(result: Result<Arc<FakeProvider>, ProviderError>) -> Starter {
    starter_seq(vec![result])
}

/// Answers each start in turn.
pub fn starter_seq(results: Vec<Result<Arc<FakeProvider>, ProviderError>>) -> Starter {
    let results = std::cell::RefCell::new(std::collections::VecDeque::from(results));
    std::rc::Rc::new(move |_: WorkspaceKey, _: &mut gpui::App| {
        let r = results.borrow_mut().pop_front().expect("started too often");
        gpui::Task::ready(r.map(|p| Started::plain(p as Arc<dyn ChatProvider>)))
    })
}

/// The sign-in left in the tab when the page went to the server's pages
/// (`PendingSignIn` as it is stored), pointing at `issuer`.
pub fn keep_pending(kv: &Arc<MemoryKeyValue>, state: &str, issuer: &str) {
    use native_web::KeyValue as _;
    let pending = serde_json::json!({
        "begin": {
            "url": format!("{issuer}/oauth/authorize"),
            "state": state,
            "redirect_uri": "https://chat.example.com/app/callback/",
            "verifier": "v".repeat(43),
            "issuer": {
                "issuer": issuer,
                "client_id": "parla-web",
                "authorization_endpoint": format!("{issuer}/oauth/authorize"),
                "token_endpoint": format!("{issuer}/oauth/token"),
                "revocation_endpoint": serde_json::Value::Null,
            }
        },
        "address": issuer,
    });
    kv.set("parla.native.signin.pending", &pending.to_string())
        .unwrap();
}

pub fn has_pending(kv: &Arc<MemoryKeyValue>) -> bool {
    use native_web::KeyValue as _;
    kv.get("parla.native.signin.pending").is_some()
}

/// A server that issues tokens for `the-code` and knows one workspace.
pub async fn mock_server() -> wiremock::MockServer {
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let s = MockServer::start().await;
    let uri = s.uri();
    Mock::given(method("GET"))
        .and(path("/.well-known/parla"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "protocol": {"versions": [1], "preferred": 1},
            "server": {"name": "s", "version": "0"},
            "organisation": {"id": "o", "name": "O"},
            "api_url": uri, "events_url": uri.replace("http", "ws"),
            "auth": {"issuer": uri, "client_id": "parla-desktop"}
        })))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .and(body_string_contains("code=the-code"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "a".repeat(32), "token_type": "Bearer", "expires_in": 3600,
            "refresh_token": "r".repeat(32), "device_id": "d1", "user_id": "u1"
        })))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/session"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "user": {"id": "u1", "handle": "ana"}, "device_id": "d1",
            "workspaces": [{"id": "w1", "name": "Acme"}]
        })))
        .mount(&s)
        .await;
    s
}

/// Lets a network future the test did not start itself finish: runs the
/// app's queue until `done`, for at most a few seconds.
pub fn wait_for(
    cx: &mut gpui::VisualTestContext,
    mut done: impl FnMut(&mut gpui::VisualTestContext) -> bool,
) {
    cx.executor().allow_parking();
    for _ in 0..500 {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("did not finish in time");
}

/// Turns accessibility on, draws again and returns the accessibility tree as
/// `(role, label)` pairs.
pub fn a11y_nodes(vcx: &mut gpui::VisualTestContext) -> Vec<(String, String)> {
    if !vcx.update(|w, _| w.is_a11y_active()) {
        vcx.simulate_accessibility_activation();
    }
    vcx.update(|w, _| w.refresh());
    vcx.run_until_parked();
    let json = vcx
        .update(|w, _| w.debug_a11y_tree_json())
        .expect("accessibility is active");
    let tree: serde_json::Value = serde_json::from_str(&json).expect("tree dump is json");
    tree["nodes"]
        .as_object()
        .expect("nodes")
        .values()
        .map(|n| {
            let s = |k: &str| n["aria"][k].as_str().unwrap_or_default().to_string();
            (s("role"), s("label"))
        })
        .collect()
}
