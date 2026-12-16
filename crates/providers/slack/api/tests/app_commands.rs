//! App slash commands: `commands.list` and `chat.command` with the shape of the
//! web-client capture (fixtures/app-commands).

use std::time::Duration;

use serde_json::Value;
use slack_api::{AppCommandFailure, ClientConfig, SessionCookie, WebClient, XoxcToken};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn fixture(name: &str) -> Value {
    let raw = std::fs::read_to_string(format!(
        "{}/tests/fixtures/app-commands/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    serde_json::from_str(&raw).unwrap()
}

/// The captured form field `name` of fixture `file`.
fn captured(file: &str, name: &str) -> String {
    fixture(file)["request"]["body"]["form"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f[0] == name)
        .unwrap_or_else(|| panic!("{name} not captured"))[1]
        .as_str()
        .unwrap()
        .to_string()
}

fn response(file: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(
        serde_json::to_string(&fixture(file)["response"]["body"]["json"]).unwrap(),
        "application/json",
    )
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

fn has(req: &Request, name: &str) -> bool {
    String::from_utf8_lossy(&req.body).contains(&format!("name=\"{name}\""))
}

fn value<'a>(body: &'a str, name: &str) -> Option<&'a str> {
    let head = format!("name=\"{name}\"\r\n\r\n");
    let rest = &body[body.find(&head)? + head.len()..];
    Some(&rest[..rest.find("\r\n").unwrap_or(rest.len())])
}

fn json_field(req: &Request, name: &str, json: &str) -> bool {
    let body = String::from_utf8_lossy(&req.body);
    let want: Value = serde_json::from_str(json).unwrap();
    value(&body, name).and_then(|v| serde_json::from_str::<Value>(v).ok()) == Some(want)
}

#[tokio::test]
async fn commands_list_keeps_only_app_commands() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/commands.list"))
        .respond_with(response("0001-commands.list.json"))
        .expect(1)
        .mount(&server)
        .await;
    let all = client(&server).commands_list().await.unwrap();
    assert_eq!(all.len(), 1, "{all:?}");
    let c = &all[0];
    assert_eq!(c.name, "parla-echo");
    assert_eq!(c.desc, "Echoes the text back");
    assert_eq!(c.usage, "[text]");
    assert_eq!(c.app, "A0000003");
    assert_eq!(c.app_name, "parla-recon");
}

#[tokio::test]
async fn app_command_sends_the_captured_fields() {
    let file = "0002-chat.command.json";
    let server = MockServer::start().await;
    let (channel, team, app) = (
        captured(file, "channel"),
        captured(file, "team_id"),
        captured(file, "app_id"),
    );
    let blocks = captured(file, "blocks");
    let ok = {
        let (channel, team, app, blocks) =
            (channel.clone(), team.clone(), app.clone(), blocks.clone());
        move |r: &Request| {
            field(r, "command", "/parla-echo")
                && field(r, "disp", "/parla-echo")
                && field(r, "channel", &channel)
                && field(r, "team_id", &team)
                && field(r, "app_id", &app)
                && field(r, "_x_reason", "executeCommand")
                && field(r, "client_token", "web-1")
                && json_field(r, "blocks", &blocks)
                && !has(r, "text")
                && !has(r, "thread_ts")
        }
    };
    Mock::given(method("POST"))
        .and(path("/api/chat.command"))
        .and(move |r: &Request| ok(r))
        .respond_with(response(file))
        .expect(1)
        .mount(&server)
        .await;
    client(&server)
        .app_command(&channel, &team, "parla-echo", &app, &blocks, None, "web-1")
        .await
        .unwrap();
}

#[tokio::test]
async fn app_command_in_a_thread_sends_thread_ts() {
    let file = "0004-chat.command-restricted_in_threads.json";
    let server = MockServer::start().await;
    let thread = "1700000000.000100";
    Mock::given(method("POST"))
        .and(path("/api/chat.command"))
        .and(move |r: &Request| field(r, "thread_ts", thread))
        .respond_with(response("0002-chat.command.json"))
        .expect(1)
        .mount(&server)
        .await;
    client(&server)
        .app_command(
            &captured(file, "channel"),
            &captured(file, "team_id"),
            "/parla-echo",
            &captured(file, "app_id"),
            &captured(file, "blocks"),
            Some(thread),
            "web-2",
        )
        .await
        .unwrap();
}

async fn failure(fixture_file: &str) -> AppCommandFailure {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat.command"))
        .respond_with(response(fixture_file))
        .expect(1)
        .mount(&server)
        .await;
    client(&server)
        .app_command("C1", "T1", "parla-echo", "A1", "[]", None, "web-3")
        .await
        .unwrap_err()
}

#[tokio::test]
async fn each_refusal_is_its_own_error_and_is_not_repeated() {
    assert_eq!(
        failure("0003-chat.command-dispatch_failed.json").await,
        AppCommandFailure::NoAnswer
    );
    assert_eq!(
        failure("0004-chat.command-restricted_in_threads.json").await,
        AppCommandFailure::NotInThreads
    );
    assert_eq!(
        failure("0005-chat.command-unknown_command.json").await,
        AppCommandFailure::Unknown
    );
}

#[tokio::test]
async fn another_slack_error_stays_an_api_error() {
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
        .app_command("C1", "T1", "parla-echo", "A1", "[]", None, "web-4")
        .await
        .unwrap_err();
    assert!(matches!(e, AppCommandFailure::Api(_)), "{e:?}");
}
