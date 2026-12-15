//! Forwarding goes out as `chat.shareMessage` with the shape of the
//! 2026-12-15 web-client capture (fixtures/forward/share_*.json).

use std::time::Duration;

use serde_json::Value;
use slack_api::{ApiError, ClientConfig, SessionCookie, WebClient, XoxcToken};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn capture(name: &str) -> Value {
    let raw = std::fs::read_to_string(format!(
        "{}/tests/fixtures/forward/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    serde_json::from_str(&raw).unwrap()
}

/// The captured form field `name`, if the capture sent it.
fn captured(cap: &Value, name: &str) -> Option<String> {
    cap["request"]["body"]["form"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f[0] == name)
        .map(|f| f[1].as_str().unwrap().to_string())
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

fn value<'a>(body: &'a str, name: &str) -> Option<&'a str> {
    let head = format!("name=\"{name}\"\r\n\r\n");
    let rest = &body[body.find(&head)? + head.len()..];
    Some(&rest[..rest.find("\r\n").unwrap_or(rest.len())])
}

/// Every captured field except the token and the `_x_*` client tags (bar
/// `_x_reason`) is sent with the captured value; `blocks` compares as JSON.
fn matches_capture(req: &Request, cap: &Value) -> bool {
    let body = String::from_utf8_lossy(&req.body);
    let form = cap["request"]["body"]["form"].as_array().unwrap();
    let wanted: Vec<&str> = form
        .iter()
        .map(|f| f[0].as_str().unwrap())
        .filter(|n| *n != "token" && (!n.starts_with("_x_") || *n == "_x_reason"))
        .collect();
    wanted.iter().all(|name| {
        let want = captured(cap, name).unwrap();
        let got = value(&body, name);
        if *name == "blocks" {
            let a: Option<Value> = got.and_then(|g| serde_json::from_str(g).ok());
            a == serde_json::from_str(&want).ok()
        } else if *name == "client_msg_id" {
            got.is_some_and(|g| !g.is_empty())
        } else {
            got == Some(want.as_str())
        }
    }) && (captured(cap, "blocks").is_some() || value(&body, "blocks").is_none())
}

async fn replay(name: &str) {
    let cap = capture(name);
    let server = MockServer::start().await;
    let c = cap.clone();
    Mock::given(method("POST"))
        .and(path("/api/chat.shareMessage"))
        .and(move |r: &Request| matches_capture(r, &c))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            serde_json::to_string(&cap["response"]["body"]["json"]).unwrap(),
            "application/json",
        ))
        .expect(1)
        .mount(&server)
        .await;
    let blocks = captured(&cap, "blocks");
    client(&server)
        .share_message(
            &captured(&cap, "channel").unwrap(),
            &captured(&cap, "timestamp").unwrap(),
            &captured(&cap, "share_channel").unwrap(),
            blocks.as_deref(),
            "9f8e7d6c-0000-4000-8000-000000000001",
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn forward_with_a_note_sends_the_captured_fields() {
    replay("share_with_note").await;
}

#[tokio::test]
async fn forward_without_a_note_sends_no_blocks() {
    replay("share_no_note").await;
}

#[tokio::test]
async fn a_refused_forward_is_an_error_and_is_not_repeated() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat.shareMessage"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            r#"{"ok":false,"error":"cant_share_message"}"#,
            "application/json",
        ))
        .expect(1)
        .mount(&server)
        .await;
    let e = client(&server)
        .share_message("C1", "1.2", "C2", None, "id-1")
        .await
        .unwrap_err();
    assert!(matches!(e, ApiError::Slack { .. }), "{e:?}");
}
