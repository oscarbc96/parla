//! `/me` goes out as `chat.command` with the shape of the 2026-12-13 web-client
//! capture (fixtures/me-command/0004-chat.command.json).

use std::time::Duration;

use serde_json::Value;
use slack_api::{ApiError, ClientConfig, SessionCookie, WebClient, XoxcToken};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn capture() -> Value {
    let raw = std::fs::read_to_string(format!(
        "{}/tests/fixtures/me-command/0004-chat.command.json",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    serde_json::from_str(&raw).unwrap()
}

/// The captured form field `name`.
fn captured(name: &str) -> String {
    capture()["request"]["body"]["form"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f[0] == name)
        .unwrap_or_else(|| panic!("{name} not captured"))[1]
        .as_str()
        .unwrap()
        .to_string()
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

/// The form field `name` of `req`, if sent.
fn value<'a>(body: &'a str, name: &str) -> Option<&'a str> {
    let head = format!("name=\"{name}\"\r\n\r\n");
    let rest = &body[body.find(&head)? + head.len()..];
    Some(&rest[..rest.find("\r\n").unwrap_or(rest.len())])
}

/// `name` holds the same JSON as `json`, whatever the key order.
fn json_field(req: &Request, name: &str, json: &str) -> bool {
    let body = String::from_utf8_lossy(&req.body);
    let want: Value = serde_json::from_str(json).unwrap();
    value(&body, name).and_then(|v| serde_json::from_str::<Value>(v).ok()) == Some(want)
}

fn has(req: &Request, name: &str) -> bool {
    String::from_utf8_lossy(&req.body).contains(&format!("name=\"{name}\""))
}

#[tokio::test]
async fn me_sends_the_captured_chat_command_fields() {
    let server = MockServer::start().await;
    let (command, disp, channel, team) = (
        captured("command"),
        captured("disp"),
        captured("channel"),
        captured("team_id"),
    );
    let (reason, blocks) = (captured("_x_reason"), captured("blocks"));
    let ok = {
        let (command, disp, channel, team) =
            (command.clone(), disp.clone(), channel.clone(), team.clone());
        move |r: &Request| {
            field(r, "command", &command)
                && field(r, "disp", &disp)
                && field(r, "channel", &channel)
                && field(r, "team_id", &team)
                && field(r, "_x_reason", &reason)
                && field(r, "client_token", "tok-1")
                && json_field(r, "blocks", &blocks)
                && !has(r, "text")
        }
    };
    Mock::given(method("POST"))
        .and(path("/api/chat.command"))
        .and(move |r: &Request| ok(r))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            serde_json::to_string(&capture()["response"]["body"]["json"]).unwrap(),
            "application/json",
        ))
        .expect(1)
        .mount(&server)
        .await;
    client(&server)
        .me_command(&channel, &team, "lorem", None, "tok-1")
        .await
        .unwrap();
}

#[tokio::test]
async fn a_refused_command_is_an_error_and_is_not_repeated() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat.command"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            r#"{"ok":false,"error":"channel_not_found"}"#,
            "application/json",
        ))
        .expect(1)
        .mount(&server)
        .await;
    let e = client(&server)
        .me_command("C1", "T1", "waves", None, "tok-2")
        .await
        .unwrap_err();
    assert!(matches!(e, ApiError::Slack { .. }), "{e:?}");
}
