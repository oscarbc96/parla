//! Removing a member sends `DELETE .../conversations/{c}/members/{u}`, and the
//! provider advertises the capability, against a mock server.

use std::sync::Arc;

use domain::{ChatProvider, ConversationId, ProviderFactory as _, UserId};
use native::{NativeAccount, NativeFactory};
use serde_json::json;
use settings::WorkspaceKey;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn provider(s: &MockServer) -> Arc<dyn ChatProvider> {
    let key = WorkspaceKey::new("native", "w1");
    let a = NativeAccount::with_token(key.clone(), s.uri(), "tok".repeat(11));
    NativeFactory::new(tokio::runtime::Handle::current(), vec![a])
        .start(&key)
        .await
        .expect("provider starts")
}

async fn server() -> MockServer {
    let s = MockServer::start().await;
    let uri = s.uri();
    Mock::given(method("GET"))
        .and(path("/.well-known/parla"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "protocol": {"versions": [1], "preferred": 1},
            "server": {"name": "s", "version": "0"},
            "organisation": {"id": "o", "name": "O"},
            "api_url": uri, "events_url": uri.replace("http", "ws"),
            "auth": {"issuer": uri, "client_id": "parla-desktop"}
        })))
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
    Mock::given(method("GET"))
        .and(path("/v1/workspaces/w1/bootstrap"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "self": "u1", "workspace": {"id": "w1", "name": "Acme"},
            "epoch": "e", "seq": 0
        })))
        .mount(&s)
        .await;
    s
}

#[tokio::test]
async fn removing_a_member_sends_a_delete_for_that_member() {
    let s = server().await;
    Mock::given(method("DELETE"))
        .and(path("/v1/workspaces/w1/conversations/c1/members/u2"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&s)
        .await;
    let p = provider(&s).await;
    assert!(p.capabilities().remove_member);
    p.remove_member(&ConversationId("c1".into()), &UserId("u2".into()))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_refused_removal_is_an_error() {
    let s = server().await;
    Mock::given(method("DELETE"))
        .and(path("/v1/workspaces/w1/conversations/c1/members/u2"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "error": {"code": "forbidden", "message": "not allowed"}
        })))
        .expect(1)
        .mount(&s)
        .await;
    let p = provider(&s).await;
    let r = p
        .remove_member(&ConversationId("c1".into()), &UserId("u2".into()))
        .await;
    assert!(r.is_err(), "{r:?}");
}
