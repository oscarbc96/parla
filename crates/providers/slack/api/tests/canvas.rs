use std::time::Duration;

use serde_json::Value;
use slack_api::types::Conversation;
use slack_api::{ClientConfig, SessionCookie, WebClient, XoxcToken};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// The recorded `response.body.json` of a capture in `fixtures/canvas`.
fn capture(name: &str) -> Value {
    let raw = std::fs::read_to_string(format!(
        "{}/tests/fixtures/canvas/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: Value = serde_json::from_str(&raw).unwrap();
    v["response"]["body"]["json"].clone()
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

fn conv(v: Value) -> Conversation {
    serde_json::from_value(v).unwrap()
}

#[test]
fn channel_canvas_is_the_first_canvas_tab() {
    let c = conv(capture("conversations.info.json")["channel"].clone());
    assert_eq!(c.canvas_file_id().as_deref(), Some("F0000001"));
}

#[test]
fn canvas_file_ignores_meeting_notes_and_tolerates_gaps() {
    let notes = conv(serde_json::json!({
        "id": "C1",
        "properties": {"tabs": [{"id": "Ct1", "type": "list", "data": {"file_id": "F9"}},
                                 {"id": "Ct2", "type": "canvas"}],
                       "meeting_notes": {"file_id": "F2"}}
    }));
    // Only a canvas tab counts; meeting notes are not the channel canvas.
    assert_eq!(notes.canvas_file_id(), None);
    assert_eq!(conv(serde_json::json!({"id": "C1"})).canvas_file_id(), None);
    assert_eq!(
        conv(serde_json::json!({"id": "C1", "properties": {"tabs": "odd"}})).canvas_file_id(),
        None
    );
}

#[tokio::test]
async fn conversation_canvas_file_reads_conversations_info() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/conversations.info"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            capture("conversations.info.json").to_string(),
            "application/json",
        ))
        .expect(1)
        .mount(&server)
        .await;
    let id = client(&server)
        .conversation_canvas_file("C0000001")
        .await
        .unwrap();
    assert_eq!(id.as_deref(), Some("F0000001"));
    let reqs = server.received_requests().await.unwrap();
    let body = String::from_utf8_lossy(&reqs[0].body).to_string();
    assert!(body.contains("name=\"channel\"\r\n\r\nC0000001"));
}
