//! Group DMs: `conversations.open` with several users, `conversations.close`
//! and the `conversations.leave` refusal, replayed from the 2026-12-14
//! capture (fixtures/group-dms; public methods called with the session token
//! in the test workspace, see docs/providers/slack/web-client/conversations.md
//! "Group DMs").

use std::time::Duration;

use slack_api::{ApiError, ClientConfig, SessionCookie, WebClient, XoxcToken};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn captured(name: &str) -> serde_json::Value {
    let s = std::fs::read_to_string(format!(
        "{}/tests/fixtures/group-dms/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    serde_json::from_str(&s).unwrap()
}

/// The response body of a captured exchange, `ok` included.
fn response(name: &str) -> ResponseTemplate {
    let mut body = captured(name)["response"]["body"]["json"].clone();
    if body.get("ok").is_none() {
        body["ok"] = true.into();
    }
    ResponseTemplate::new(200).set_body_raw(body.to_string(), "application/json")
}

fn client(server: &MockServer) -> WebClient {
    let mut cfg = ClientConfig::for_workspace(&Url::parse(&server.uri()).unwrap());
    cfg.timeout = Duration::from_secs(5);
    cfg.retry_base_delay = Duration::from_millis(10);
    WebClient::new(
        cfg,
        XoxcToken::parse("xoxc-1-2-3-abcdef").unwrap(),
        SessionCookie::parse("xoxd-secretcookie%2Fvalue").unwrap(),
    )
    .unwrap()
}

fn field(req: &Request, name: &str, value: &str) -> bool {
    String::from_utf8_lossy(&req.body).contains(&format!("name=\"{name}\"\r\n\r\n{value}\r\n"))
}

#[tokio::test]
async fn open_group_sends_the_comma_list_and_return_im() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/conversations.open"))
        .and(|r: &Request| field(r, "users", "U0000003,U0000002") && field(r, "return_im", "true"))
        .respond_with(response("0003-conversations.open-group.json"))
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server)
        .conversations_open_group(&["U0000003", "U0000002"])
        .await
        .unwrap();
    assert_eq!(c.id, "C0000006");
    assert!(c.is_mpim);
    assert_eq!(c.is_open, Some(true));
    assert_eq!(c.members.as_ref().map(Vec::len), Some(3));
}

#[tokio::test]
async fn one_to_one_open_is_unchanged() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/conversations.open"))
        .and(|r: &Request| field(r, "users", "U0000002") && field(r, "return_im", "true"))
        .respond_with(response("0003-conversations.open-group.json"))
        .expect(1)
        .mount(&server)
        .await;
    client(&server)
        .conversations_open("U0000002")
        .await
        .unwrap();
}

#[tokio::test]
async fn close_sends_the_channel() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/conversations.close"))
        .and(|r: &Request| field(r, "channel", "C0000006"))
        .respond_with(response("0005-conversations.close.json"))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/conversations.close"))
        .and(|r: &Request| field(r, "channel", "D0000003"))
        .respond_with(response("0006-conversations.close.json"))
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server);
    c.close_conversation("C0000006").await.unwrap();
    c.close_conversation("D0000003").await.unwrap();
}

#[tokio::test]
async fn leaving_a_group_dm_is_refused() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/conversations.leave"))
        .respond_with(response("0009-conversations.leave.json"))
        .mount(&server)
        .await;
    match client(&server).leave_channel("C0000006").await {
        Err(ApiError::Slack { error, .. }) => {
            assert_eq!(error, "method_not_supported_for_channel_type");
        }
        other => panic!("{other:?}"),
    }
}
