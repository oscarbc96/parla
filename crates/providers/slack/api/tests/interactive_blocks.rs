//! Interactive blocks, dialogs and app shortcuts send the fields of the
//! 2026-12-15 web-client capture (fixtures/interactive-blocks/).

use std::time::Duration;

use serde_json::Value;
use slack_api::{ApiError, BlockAction, ClientConfig, SessionCookie, WebClient, XoxcToken};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn capture(name: &str) -> Value {
    let raw = std::fs::read_to_string(format!(
        "{}/tests/fixtures/interactive-blocks/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    serde_json::from_str(&raw).unwrap()
}

/// The captured form field `name`.
fn captured(c: &Value, name: &str) -> String {
    c["request"]["body"]["form"]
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

fn value<'a>(body: &'a str, name: &str) -> Option<&'a str> {
    let head = format!("name=\"{name}\"\r\n\r\n");
    let rest = &body[body.find(&head)? + head.len()..];
    Some(&rest[..rest.find("\r\n").unwrap_or(rest.len())])
}

fn field(req: &Request, name: &str, want: &str) -> bool {
    value(&String::from_utf8_lossy(&req.body), name) == Some(want)
}

/// `name` holds the same JSON as `json`, whatever the key order.
fn json_field(req: &Request, name: &str, json: &str) -> bool {
    let want: Value = serde_json::from_str(json).unwrap();
    value(&String::from_utf8_lossy(&req.body), name)
        .and_then(|v| serde_json::from_str::<Value>(v).ok())
        == Some(want)
}

fn has(req: &Request, name: &str) -> bool {
    String::from_utf8_lossy(&req.body).contains(&format!("name=\"{name}\""))
}

async fn mount(
    server: &MockServer,
    p: &str,
    ok: impl Fn(&Request) -> bool + Send + Sync + 'static,
    body: &str,
) {
    Mock::given(method("POST"))
        .and(path(p))
        .and(move |r: &Request| ok(r))
        .respond_with(ResponseTemplate::new(200).set_body_raw(body.to_string(), "application/json"))
        .expect(1)
        .mount(server)
        .await;
}

#[tokio::test]
async fn a_pressed_button_sends_the_captured_blocks_actions_fields() {
    let c = capture("0001-blocks.actions.json");
    let server = MockServer::start().await;
    let (service, team) = (captured(&c, "service_id"), captured(&c, "service_team_id"));
    let (actions, container) = (captured(&c, "actions"), captured(&c, "container"));
    let els: Value = serde_json::from_str(&actions).unwrap();
    let mut element = els[0].clone();
    let block_id = element["block_id"].as_str().unwrap().to_string();
    element.as_object_mut().unwrap().remove("block_id");
    let ok = {
        let (service, team, actions) = (service.clone(), team.clone(), actions.clone());
        move |r: &Request| {
            field(r, "service_id", &service)
                && field(r, "service_team_id", &team)
                && field(r, "client_token", "tok-1")
                && json_field(r, "actions", &actions)
                && json_field(r, "container", &container)
                && field(r, "state", r#"{"values":{}}"#)
                && field(r, "_x_reason", "dispatch_action_to_developer")
        }
    };
    mount(&server, "/api/blocks.actions", ok, r#"{"ok":true}"#).await;
    let container = r#"{"type":"message_attachment","attachment_id":1,"bot_id":"B0000001"}"#;
    client(&server)
        .block_actions(&BlockAction {
            service_id: &service,
            service_team_id: &team,
            element: &element.to_string(),
            block_id: &block_id,
            selected_option: None,
            selected_date: None,
            container,
            channel_id: "C0000002",
            message_ts: "1797340866.849829",
            is_ephemeral: false,
            client_token: "tok-1",
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_choice_adds_the_selection_to_the_action() {
    let server = MockServer::start().await;
    let ok = |r: &Request| {
        json_field(
            r,
            "actions",
            r#"[{"type":"static_select","action_id":"s","block_id":"b","selected_option":{"text":{"type":"plain_text","text":"A"},"value":"a"}}]"#,
        )
    };
    mount(&server, "/api/blocks.actions", ok, r#"{"ok":true}"#).await;
    client(&server)
        .block_actions(&BlockAction {
            service_id: "B1",
            service_team_id: "T1",
            element: r#"{"type":"static_select","action_id":"s"}"#,
            block_id: "b",
            selected_option: Some(r#"{"text":{"type":"plain_text","text":"A"},"value":"a"}"#),
            selected_date: None,
            container: r#"{"type":"message"}"#,
            channel_id: "C1",
            message_ts: "1.2",
            is_ephemeral: true,
            client_token: "t",
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_refused_press_is_an_error_and_is_not_repeated() {
    let server = MockServer::start().await;
    mount(
        &server,
        "/api/blocks.actions",
        |_| true,
        r#"{"ok":false,"error":"channel_not_found"}"#,
    )
    .await;
    let e = client(&server)
        .block_actions(&BlockAction {
            service_id: "B1",
            service_team_id: "T1",
            element: r#"{"type":"button","action_id":"a"}"#,
            block_id: "b",
            selected_option: None,
            selected_date: None,
            container: r#"{"type":"message"}"#,
            channel_id: "C1",
            message_ts: "1.2",
            is_ephemeral: false,
            client_token: "t",
        })
        .await
        .unwrap_err();
    assert!(matches!(e, ApiError::Slack { .. }), "{e:?}");
}

#[tokio::test]
async fn views_submit_sends_the_captured_fields_and_reads_the_answer() {
    let c = capture("0003-views.submit.json");
    let server = MockServer::start().await;
    let (view, state) = (captured(&c, "view_id"), captured(&c, "state"));
    let ok = {
        let (view, state) = (view.clone(), state.clone());
        move |r: &Request| {
            field(r, "view_id", &view)
                && json_field(r, "state", &state)
                && field(r, "client_token", "tok-1")
                && field(r, "_x_reason", "submit-view")
        }
    };
    mount(
        &server,
        "/api/views.submit",
        ok,
        &serde_json::to_string(&c["response"]["body"]["json"]).unwrap(),
    )
    .await;
    let r = client(&server)
        .views_submit(&view, &state, "tok-1")
        .await
        .unwrap();
    assert_eq!(r.response_action.as_deref(), Some("clear"));
    assert!(r.view.is_none());
}

#[tokio::test]
async fn views_submit_reads_errors_and_a_replacement_view() {
    let server = MockServer::start().await;
    mount(
        &server,
        "/api/views.submit",
        |_| true,
        r#"{"ok":true,"response_action":"errors","errors":{"b1":"Too short"}}"#,
    )
    .await;
    let r = client(&server).views_submit("V1", "{}", "t").await.unwrap();
    assert_eq!(r.response_action.as_deref(), Some("errors"));
    assert_eq!(r.errors["b1"], "Too short");
}

#[tokio::test]
async fn app_commands_lists_the_shortcuts() {
    let c = capture("0004-client.appCommands.json");
    let server = MockServer::start().await;
    mount(
        &server,
        "/api/client.appCommands",
        |r| !has(r, "client_token"),
        &serde_json::to_string(&c["response"]["body"]["json"]).unwrap(),
    )
    .await;
    let apps = client(&server).app_commands().await.unwrap();
    assert_eq!(apps.len(), 1);
    assert_eq!(
        (apps[0].app_id.as_str(), apps[0].app_name.as_str()),
        ("A0000004", "Recon Shortcuts")
    );
    let kinds: Vec<_> = apps[0]
        .actions
        .iter()
        .map(|a| (a.action_id.as_str(), a.kind.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [
            ("12905082270485", "message_action"),
            ("Aa0000001", "global_action")
        ]
    );
    assert_eq!(apps[0].actions[0].desc, "Recon message shortcut");
}

#[tokio::test]
async fn a_message_shortcut_sends_the_captured_fields() {
    let c = capture("0005-apps.actions.v2.execute-message.json");
    let server = MockServer::start().await;
    let (action, app, context, reason) = (
        captured(&c, "action_id"),
        captured(&c, "app_id"),
        captured(&c, "context"),
        captured(&c, "_x_reason"),
    );
    let ok = {
        let (action, app, context, reason) =
            (action.clone(), app.clone(), context.clone(), reason.clone());
        move |r: &Request| {
            field(r, "action_id", &action)
                && field(r, "app_id", &app)
                && json_field(r, "context", &context)
                && field(r, "client_token", "tok-1")
                && field(r, "_x_reason", &reason)
                && !has(r, "team_id")
        }
    };
    mount(
        &server,
        "/api/apps.actions.v2.execute",
        ok,
        r#"{"ok":true}"#,
    )
    .await;
    client(&server)
        .apps_actions_execute(&action, &app, None, &context, "tok-1", &reason)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_global_shortcut_sends_the_team() {
    let c = capture("0006-apps.actions.v2.execute-global.json");
    let server = MockServer::start().await;
    let (action, app, team, context, reason) = (
        captured(&c, "action_id"),
        captured(&c, "app_id"),
        captured(&c, "team_id"),
        captured(&c, "context"),
        captured(&c, "_x_reason"),
    );
    let ok = {
        let (team, reason) = (team.clone(), reason.clone());
        move |r: &Request| field(r, "team_id", &team) && field(r, "_x_reason", &reason)
    };
    mount(
        &server,
        "/api/apps.actions.v2.execute",
        ok,
        r#"{"ok":true}"#,
    )
    .await;
    client(&server)
        .apps_actions_execute(&action, &app, Some(&team), &context, "tok-1", &reason)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_dispatch_failure_is_an_error_and_is_not_repeated() {
    let server = MockServer::start().await;
    mount(
        &server,
        "/api/apps.actions.v2.execute",
        |_| true,
        r#"{"ok":false,"error":"dispatch_failed"}"#,
    )
    .await;
    let e = client(&server)
        .apps_actions_execute("a", "A1", None, "{}", "t", "message-shortcuts-menu")
        .await
        .unwrap_err();
    assert!(
        matches!(&e, ApiError::Slack { error, .. } if error == "dispatch_failed"),
        "{e:?}"
    );
}
