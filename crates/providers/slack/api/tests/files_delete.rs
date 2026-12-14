use std::time::Duration;

use slack_api::{ApiError, ClientConfig, SessionCookie, WebClient, XoxcToken};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

/// The recorded answer of `files.delete` (body of the captured response).
fn recorded() -> String {
    let raw = std::fs::read_to_string(format!(
        "{}/tests/fixtures/files_delete/0001-files.delete.json",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    v["response"]["body"]["json"].to_string()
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

fn json(body: String) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body, "application/json")
}

fn field(req: &Request, name: &str, value: &str) -> bool {
    String::from_utf8_lossy(&req.body).contains(&format!("name=\"{name}\"\r\n\r\n{value}"))
}

#[tokio::test]
async fn files_delete_posts_the_file_id_and_accepts_ok() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/files.delete"))
        .and(|r: &Request| field(r, "file", "F0000004"))
        .respond_with(json(recorded()))
        .expect(1)
        .mount(&server)
        .await;
    client(&server).files_delete("F0000004").await.unwrap();
}

#[tokio::test]
async fn files_delete_error_is_an_api_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/files.delete"))
        .respond_with(json(
            r#"{"ok":false,"error":"cant_delete_file"}"#.to_string(),
        ))
        .expect(1)
        .mount(&server)
        .await;
    let e = client(&server).files_delete("F0000004").await.unwrap_err();
    assert!(matches!(e, ApiError::Slack { ref error, .. } if error == "cant_delete_file"));
}

#[tokio::test]
async fn files_delete_of_a_gone_file_is_success() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/files.delete"))
        .respond_with(json(r#"{"ok":false,"error":"file_not_found"}"#.to_string()))
        .mount(&server)
        .await;
    client(&server).files_delete("F0000004").await.unwrap();
}
