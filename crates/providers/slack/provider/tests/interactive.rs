//! Interactive controls, dialogs and app shortcuts through the provider
//! (fixtures: api and realtime `tests/fixtures/interactive-blocks/`).

use std::sync::Arc;
use std::time::Duration;

use domain::{
    ChatProvider, ContentParser, ControlInput, ControlKind, ConversationId, FormFieldKind,
    FormFieldValue, FormId, FormOutcome, FormValue, MessageId, MessageTs, ProviderError,
    ProviderEvent, ShortcutScope,
};
use settings::{ProviderId, WorkspaceId, WorkspaceKey};
use slack::{SlackProvider, WsOptions};
use slack_api::{ClientConfig, SessionCookie, XoxcToken};
use slack_auth::WorkspaceCredentials;
use slack_realtime::fake_server::{FakeServer, Script, Step};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

fn json(body: String) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body, "application/json")
}

struct Field(&'static str, &'static str);

impl Match for Field {
    fn matches(&self, r: &Request) -> bool {
        String::from_utf8_lossy(&r.body)
            .contains(&format!("name=\"{}\"\r\n\r\n{}\r\n", self.0, self.1))
    }
}

fn creds(server: &MockServer) -> WorkspaceCredentials {
    WorkspaceCredentials {
        workspace: WorkspaceKey {
            provider: ProviderId("slack".into()),
            id: WorkspaceId("T0000001".into()),
        },
        user_id: "U0000001".into(),
        url: Url::parse(&server.uri()).unwrap(),
        token: XoxcToken::parse("xoxc-1-2-3-abcdef").unwrap(),
        cookie: SessionCookie::parse("xoxd-secretcookie%2Fvalue").unwrap(),
    }
}

async fn provider(server: &MockServer) -> (SlackProvider, FakeServer) {
    for (p, body) in [
        (
            "client.shouldReload",
            r#"{"ok":true,"should_reload":false,"recommended_version":"1794525555.123"}"#,
        ),
        (
            "auth.test",
            r#"{"ok":true,"url":"https://example.slack.com/","team":"Example","user":"alice","team_id":"T0000001","user_id":"U0000001"}"#,
        ),
        (
            "client.userBoot",
            r#"{"ok":true,"self":{"id":"U0000001","name":"alice"},"team":{"id":"T0000001","name":"Example","domain":"example","url":"https://app.slack.com/"},"channels":[],"ims":[]}"#,
        ),
        (
            "users.list",
            r#"{"ok":true,"members":[],"response_metadata":{"next_cursor":""}}"#,
        ),
    ] {
        Mock::given(method("POST"))
            .and(path(format!("/api/{p}")))
            .respond_with(json(body.to_string()))
            .mount(server)
            .await;
    }
    let ws = FakeServer::start(vec![Script {
        steps: vec![
            Step::Send(r#"{"type":"hello"}"#.into()),
            Step::Sleep(Duration::from_millis(500)),
        ],
        ..Script::default()
    }])
    .await;
    let mut cfg = ClientConfig::for_workspace(&Url::parse(&server.uri()).unwrap());
    cfg.timeout = Duration::from_secs(5);
    cfg.retry_base_delay = Duration::from_millis(10);
    let p = SlackProvider::start_with(
        creds(server),
        cfg,
        WsOptions {
            base: Some(ws.url()),
            conn: None,
        },
        &tokio::runtime::Handle::current(),
    );
    (p, ws)
}

fn capture(dir: &str, name: &str) -> serde_json::Value {
    let raw = std::fs::read_to_string(format!(
        "{}/../{dir}/tests/fixtures/interactive-blocks/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    serde_json::from_str(&raw).unwrap()
}

fn cid(s: &str) -> ConversationId {
    ConversationId(Arc::from(s))
}

fn mid(c: &str, ts: &str) -> MessageId {
    MessageId {
        conversation: cid(c),
        ts: MessageTs(Arc::from(ts)),
    }
}

/// The realtime fixture's message through the provider's mapping.
fn fixture_message() -> domain::Message {
    let m = capture("realtime", "0001-message-interactive.json")["data"]["json"].clone();
    let m: slack_api::types::Message = serde_json::from_value(m).unwrap();
    slack::map_message_as("C0000002", m, None)
}

fn first_control(m: &domain::Message) -> domain::Control {
    let rich = slack::SlackParser.parse(m);
    rich.blocks
        .iter()
        .find_map(|b| match b {
            domain::Block::Actions(c) => c.first().cloned(),
            _ => None,
        })
        .expect("a control")
}

#[tokio::test]
async fn the_message_controls_carry_the_sending_app() {
    let m = fixture_message();
    let c = first_control(&m);
    assert_eq!(c.kind, ControlKind::Button);
    let a = c.action.expect("pressable");
    let container: serde_json::Value = serde_json::from_str(&a.container).unwrap();
    assert_eq!(container["bot_id"], "B0000001");
    assert_eq!(container["attachment_id"], 1);
}

#[tokio::test]
async fn pressing_a_button_sends_blocks_actions() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/blocks.actions"))
        .and(Field("service_id", "B0000001"))
        .and(Field("service_team_id", "T0000001"))
        .and(FieldHas("actions", "e3a33d20-7516-4489-a7a7-b1a7b778e5a2"))
        .and(FieldHas("actions", "B5U6V"))
        .and(FieldHas("container", "\"channel_id\":\"C0000002\""))
        .and(FieldHas(
            "container",
            "\"message_ts\":\"1797340866.849829\"",
        ))
        .and(Field("_x_reason", "dispatch_action_to_developer"))
        .respond_with(json(r#"{"ok":true}"#.to_string()))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    assert!(p.capabilities().interactive_controls);
    let a = first_control(&fixture_message()).action.unwrap();
    p.press_control(
        &mid("C0000002", "1797340866.849829"),
        &a,
        &ControlInput::Press,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_control_of_a_message_without_an_app_is_refused_before_any_call() {
    let server = MockServer::start().await;
    let (p, _ws) = provider(&server).await;
    let a = domain::ControlRef {
        action_id: "a".into(),
        block_id: "b".into(),
        payload: r#"{"type":"button"}"#.into(),
        container: r#"{"type":"message"}"#.into(),
    };
    let e = p
        .press_control(&mid("C1", "1.2"), &a, &ControlInput::Press)
        .await
        .unwrap_err();
    assert!(matches!(e, ProviderError::Other(_)), "{e:?}");
}

/// A message with old-style attachment buttons. Hand-written, not captured: the
/// shape of `chat.attachmentAction` is read from the official client's code.
fn legacy_message() -> domain::Message {
    let m = serde_json::json!({
        "type": "message",
        "subtype": "bot_message",
        "bot_id": "B0000001",
        "app_id": "A0000001",
        "ts": "1797340866.000100",
        "thread_ts": "1797340800.000100",
        "text": "",
        "attachments": [{"id": 1, "callback_id": "lunch", "actions": [
            {"id": "1", "name": "pick", "type": "button", "text": "Pick", "value": "v1"}
        ]}]
    });
    let m: slack_api::types::Message = serde_json::from_value(m).unwrap();
    slack::map_message_as("C0000002", m, None)
}

#[tokio::test]
async fn pressing_an_old_style_button_sends_attachment_action() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat.attachmentAction"))
        .and(Field("service_id", "B0000001"))
        .and(Field("app_id", "A0000001"))
        .and(FieldHas("payload", "\"callback_id\":\"lunch\""))
        .and(FieldHas("payload", "\"attachment_id\":1"))
        .and(FieldHas("payload", "\"channel_id\":\"C0000002\""))
        .and(FieldHas("payload", "\"message_ts\":\"1797340866.000100\""))
        .and(FieldHas("payload", "\"thread_ts\":\"1797340800.000100\""))
        .and(FieldHas("payload", "\"name\":\"pick\""))
        .and(FieldHas("payload", "\"value\":\"v1\""))
        .respond_with(json(r#"{"ok":true}"#.to_string()))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    let m = legacy_message();
    let a = first_control(&m).action.expect("pressable");
    p.press_control(&m.id, &a, &ControlInput::Press)
        .await
        .unwrap();
}

#[tokio::test]
async fn choosing_from_an_old_style_menu_sends_the_selected_option() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat.attachmentAction"))
        .and(FieldHas("payload", "\"name\":\"move\""))
        .and(FieldHas(
            "payload",
            "\"selected_options\":[{\"value\":\"mon\"}]",
        ))
        .respond_with(json(r#"{"ok":true}"#.to_string()))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    // Hand-written, not captured.
    let m = serde_json::json!({
        "type": "message",
        "subtype": "bot_message",
        "bot_id": "B0000001",
        "ts": "1797340866.000100",
        "text": "",
        "attachments": [{"id": 1, "callback_id": "room", "actions": [
            {"id": "1", "name": "move", "type": "select", "text": "Move to",
             "options": [{"text": "Monday", "value": "mon"}]}
        ]}]
    });
    let m: slack_api::types::Message = serde_json::from_value(m).unwrap();
    let m = slack::map_message_as("C0000002", m, None);
    let control = first_control(&m);
    let option = control.options[0].clone();
    p.press_control(
        &m.id,
        &control.action.expect("pressable"),
        &ControlInput::Option(option),
    )
    .await
    .unwrap();
}

#[test]
fn view_opened_becomes_a_form() {
    let frame = capture("realtime", "0002-view_opened.json")["data"]["json"].to_string();
    let ev = slack_realtime::event::parse_frame(&frame).unwrap();
    let events = slack::map_events_as(ev, None);
    let [ProviderEvent::FormOpened(f)] = &events[..] else {
        panic!("{events:?}")
    };
    assert_eq!(&*f.id.0, "V0000001");
    assert_eq!(&*f.title, "lorem ipsum");
    assert_eq!(f.submit.as_deref(), Some("lorem"));
    assert_eq!(f.close.as_deref(), Some("lorem"));
    assert_eq!(f.fields.len(), 3);
    assert_eq!(&*f.fields[0].block_id, "iy29");
    assert_eq!(&*f.fields[0].label, "lorem ipsum");
    assert!(!f.fields[0].optional);
    assert!(matches!(
        &f.fields[0].kind,
        FormFieldKind::Text {
            multiline: false,
            ..
        }
    ));
    let FormFieldKind::Select {
        options,
        placeholder,
        ..
    } = &f.fields[1].kind
    else {
        panic!("{:?}", f.fields[1])
    };
    assert_eq!(placeholder.as_deref(), Some("lorem ipsum dolor"));
    let o: Vec<_> = options.iter().map(|o| (&*o.label, &*o.value)).collect();
    assert_eq!(o, [("lorem", "Alpha"), ("lorem", "Beta")]);
    assert_eq!(
        &*f.fields[1].action_id,
        "1911aa22-61ef-489b-a134-1c29b1b9e066"
    );
    assert!(matches!(
        &f.fields[2].kind,
        FormFieldKind::Date { initial: None }
    ));
}

#[test]
fn view_updated_becomes_a_form_update() {
    let frame = capture("realtime", "0002-view_opened.json")["data"]["json"]
        .to_string()
        .replace("view_opened", "view_updated");
    let ev = slack_realtime::event::parse_frame(&frame).unwrap();
    assert!(matches!(
        &slack::map_events_as(ev, None)[..],
        [ProviderEvent::FormUpdated(_)]
    ));
}

fn values() -> Vec<FormValue> {
    vec![
        FormValue {
            block_id: "iy29".into(),
            action_id: "76b4f556-5e31-4485-8cf0-969fe5fc6e2a".into(),
            value: FormFieldValue::Text("Recon tester".into()),
        },
        FormValue {
            block_id: "DrJbw".into(),
            action_id: "1911aa22-61ef-489b-a134-1c29b1b9e066".into(),
            value: FormFieldValue::Option(domain::ControlOption {
                label: "lorem".into(),
                value: "Alpha".into(),
            }),
        },
        FormValue {
            block_id: "piI0i".into(),
            action_id: "ddefc12c-6411-413a-8806-3d8d9601352d".into(),
            value: FormFieldValue::Date("2026-12-18".into()),
        },
        FormValue {
            block_id: "skipped".into(),
            action_id: "x".into(),
            value: FormFieldValue::Empty,
        },
    ]
}

#[tokio::test]
async fn submitting_a_form_sends_the_values_as_view_state() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/views.submit"))
        .and(Field("view_id", "V0000001"))
        .and(Field("_x_reason", "submit-view"))
        .and(FieldJsonHas("state", r#""iy29":{"76b4f556-5e31-4485-8cf0-969fe5fc6e2a":{"type":"plain_text_input","value":"Recon tester"}}"#))
        .and(FieldJsonHas("state", r#""selected_date":"2026-12-18","type":"datepicker""#))
        .and(FieldJsonHas(
            "state",
            r#""selected_option":{"text":{"text":"lorem","type":"plain_text"},"value":"Alpha"}"#,
        ))
        .respond_with(json(r#"{"ok":true,"response_action":"clear","view":null}"#.to_string()))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    let out = p
        .submit_form(&FormId("V0000001".into()), &values())
        .await
        .unwrap();
    assert_eq!(out, FormOutcome::Closed);
}

#[tokio::test]
async fn a_form_answer_maps_errors_and_a_replacement() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/views.submit"))
        .and(Field("view_id", "V1"))
        .respond_with(json(
            r#"{"ok":true,"response_action":"errors","errors":{"b1":"Too short"}}"#.to_string(),
        ))
        .mount(&server)
        .await;
    let view = capture("api", "0002-views.get.json")["response"]["body"]["json"]["view"].clone();
    Mock::given(method("POST"))
        .and(path("/api/views.submit"))
        .and(Field("view_id", "V2"))
        .respond_with(json(
            serde_json::json!({"ok":true,"response_action":"update","view":view}).to_string(),
        ))
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    let out = p.submit_form(&FormId("V1".into()), &[]).await.unwrap();
    assert_eq!(
        out,
        FormOutcome::Errors(vec![("b1".into(), "Too short".into())])
    );
    let out = p.submit_form(&FormId("V2".into()), &[]).await.unwrap();
    let FormOutcome::Replaced(f) = out else {
        panic!("{out:?}")
    };
    assert_eq!(&*f.id.0, "V0000001");
}

#[tokio::test]
async fn shortcuts_come_from_client_app_commands() {
    let server = MockServer::start().await;
    let c = capture("api", "0004-client.appCommands.json");
    Mock::given(method("POST"))
        .and(path("/api/client.appCommands"))
        .respond_with(json(c["response"]["body"]["json"].to_string()))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    assert!(p.capabilities().app_shortcuts);
    let s = p.app_shortcuts().await.unwrap();
    assert_eq!(s.len(), 2);
    assert_eq!(s[0].scope, ShortcutScope::Message);
    assert_eq!(&*s[0].id, "12905082270485");
    assert_eq!(&*s[0].app_id, "A0000004");
    assert_eq!(&*s[0].app_name, "Recon Shortcuts");
    assert_eq!(&*s[0].name, "Name 126");
    assert_eq!(s[0].description.as_deref(), Some("Recon message shortcut"));
    assert_eq!(s[1].scope, ShortcutScope::Global);
}

#[tokio::test]
async fn running_shortcuts_sends_the_captured_fields() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/apps.actions.v2.execute"))
        .and(Field("action_id", "12905082270485"))
        .and(Field("app_id", "A0000004"))
        .and(Field(
            "context",
            r#"{"channel_id":"C0000002","message_ts":"1797339582.152649"}"#,
        ))
        .and(Field("_x_reason", "message-shortcuts-menu"))
        .respond_with(json(r#"{"ok":true}"#.to_string()))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/apps.actions.v2.execute"))
        .and(Field("action_id", "Aa0000001"))
        .and(Field("team_id", "T0000001"))
        .and(Field("context", r#"{"channel_id":"C0000001"}"#))
        .and(Field("_x_reason", "command-autocomplete-menu"))
        .respond_with(json(r#"{"ok":true}"#.to_string()))
        .expect(1)
        .mount(&server)
        .await;
    let c = capture("api", "0004-client.appCommands.json");
    Mock::given(method("POST"))
        .and(path("/api/client.appCommands"))
        .respond_with(json(c["response"]["body"]["json"].to_string()))
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    let s = p.app_shortcuts().await.unwrap();
    p.run_shortcut(
        &s[0],
        &cid("C0000002"),
        Some(&mid("C0000002", "1797339582.152649")),
    )
    .await
    .unwrap();
    p.run_shortcut(&s[1], &cid("C0000001"), None).await.unwrap();
    let e = p
        .run_shortcut(&s[0], &cid("C0000002"), None)
        .await
        .unwrap_err();
    assert!(matches!(e, ProviderError::Other(_)), "{e:?}");
}

#[tokio::test]
async fn a_dispatch_failure_is_a_catalog_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/apps.actions.v2.execute"))
        .respond_with(json(
            r#"{"ok":false,"error":"dispatch_failed"}"#.to_string(),
        ))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    let s = domain::AppShortcut {
        id: "a".into(),
        app_id: "A1".into(),
        app_name: "App".into(),
        name: "Go".into(),
        description: None,
        scope: ShortcutScope::Global,
    };
    let e = p.run_shortcut(&s, &cid("C1"), None).await.unwrap_err();
    let ProviderError::Localized(t) = e else {
        panic!("{e:?}")
    };
    assert_eq!((&*t.ns, &*t.id), ("slack", "error-dispatch-failed"));
}

/// Multipart field `name` whose value contains `needle`.
struct FieldHas(&'static str, &'static str);

impl Match for FieldHas {
    fn matches(&self, r: &Request) -> bool {
        let body = String::from_utf8_lossy(&r.body);
        let head = format!("name=\"{}\"\r\n\r\n", self.0);
        body.find(&head).is_some_and(|i| {
            let value = &body[i + head.len()..];
            value[..value.find("\r\n").unwrap_or(value.len())].contains(self.1)
        })
    }
}

/// A form field whose JSON value holds an object with every key of
/// `{fragment}`, compared as JSON: key order does not matter (serde_json's
/// `preserve_order` may be on in a workspace build).
struct FieldJsonHas(&'static str, &'static str);

impl Match for FieldJsonHas {
    fn matches(&self, r: &Request) -> bool {
        let body = String::from_utf8_lossy(&r.body);
        let head = format!("name=\"{}\"\r\n\r\n", self.0);
        let Some(i) = body.find(&head) else {
            return false;
        };
        let value = &body[i + head.len()..];
        let value = &value[..value.find("\r\n").unwrap_or(value.len())];
        let (Ok(actual), Ok(serde_json::Value::Object(want))) = (
            serde_json::from_str::<serde_json::Value>(value),
            serde_json::from_str::<serde_json::Value>(&format!("{{{}}}", self.1)),
        ) else {
            return false;
        };
        holds(&actual, &want)
    }
}

/// Whether `v` or any value nested in it is an object with every entry of `want`.
fn holds(v: &serde_json::Value, want: &serde_json::Map<String, serde_json::Value>) -> bool {
    match v {
        serde_json::Value::Object(m) => {
            want.iter().all(|(k, x)| m.get(k) == Some(x)) || m.values().any(|c| holds(c, want))
        }
        serde_json::Value::Array(a) => a.iter().any(|c| holds(c, want)),
        _ => false,
    }
}

fn view_opened_event() -> slack_realtime::event::SlackEvent {
    let frame = capture("realtime", "0002-view_opened.json")["data"]["json"].to_string();
    slack_realtime::event::parse_frame(&frame).unwrap()
}

#[test]
fn a_view_opened_by_another_app_flow_is_not_shown() {
    let sent = slack::SentTokens::default();
    // The fixture's token is `REDACTED`; none was sent by Parla.
    assert!(!sent.admits(&view_opened_event()));
    sent.note("some-other-token");
    assert!(!sent.admits(&view_opened_event()));
}

#[test]
fn a_view_opened_by_a_request_parla_sent_is_shown_once() {
    let sent = slack::SentTokens::default();
    sent.note("REDACTED");
    assert!(sent.admits(&view_opened_event()));
    // The token is consumed.
    assert!(!sent.admits(&view_opened_event()));
}

#[test]
fn only_the_last_sixteen_tokens_are_kept() {
    let sent = slack::SentTokens::default();
    sent.note("REDACTED");
    for i in 0..16 {
        sent.note(&format!("t{i}"));
    }
    assert!(!sent.admits(&view_opened_event()), "the oldest was dropped");
}

#[test]
fn updates_and_other_events_pass_the_filter() {
    let sent = slack::SentTokens::default();
    let frame = capture("realtime", "0002-view_opened.json")["data"]["json"]
        .to_string()
        .replace("view_opened", "view_updated");
    let ev = slack_realtime::event::parse_frame(&frame).unwrap();
    assert!(sent.admits(&ev));
    assert!(sent.admits(&slack_realtime::event::SlackEvent::Hello));
}

#[tokio::test]
async fn a_press_names_the_team_of_the_sending_app() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/blocks.actions"))
        .and(Field("service_id", "B1"))
        .and(Field("service_team_id", "T9"))
        .respond_with(json(r#"{"ok":true}"#.to_string()))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    let a = domain::ControlRef {
        action_id: "a".into(),
        block_id: "b".into(),
        payload: r#"{"type":"button"}"#.into(),
        container: r#"{"type":"message","bot_id":"B1","bot_team_id":"T9"}"#.into(),
    };
    p.press_control(&mid("C1", "1.2"), &a, &ControlInput::Press)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_submit_echoes_the_option_as_the_app_sent_it() {
    let server = MockServer::start().await;
    let view = capture("realtime", "0002-view_opened.json")["data"]["json"]["view"].clone();
    // The first answer shows the view (and so remembers it) ...
    Mock::given(method("POST"))
        .and(path("/api/views.submit"))
        .and(Field("view_id", "V1"))
        .respond_with(json(
            serde_json::json!({"ok":true,"response_action":"update","view":view}).to_string(),
        ))
        .mount(&server)
        .await;
    // ... the second must send the option with its original text object.
    Mock::given(method("POST"))
        .and(path("/api/views.submit"))
        .and(Field("view_id", "V0000001"))
        .and(FieldJsonHas(
            "state",
            r#""selected_option":{"text":{"block_id":"53e433e8-80ed-43b2-ab43-3b65e173b260","elements":[{"elements":[{"text":"lorem","type":"text"}],"type":"rich_text_section"}],"type":"rich_text"},"value":"Alpha"}"#,
        ))
        .respond_with(json(r#"{"ok":true,"response_action":"clear","view":null}"#.to_string()))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    p.submit_form(&FormId("V1".into()), &[]).await.unwrap();
    let out = p
        .submit_form(&FormId("V0000001".into()), &values())
        .await
        .unwrap();
    assert_eq!(out, FormOutcome::Closed);
}

/// An invented lunch order dialog with every kind of field.
fn lunch_view() -> serde_json::Value {
    use serde_json::json;
    let plain = |t: &str| json!({"type": "plain_text", "text": t});
    let option = |t: &str, v: &str| json!({"text": plain(t), "value": v});
    let input = |id: &str, label: &str, element: serde_json::Value| json!({"type": "input", "block_id": id, "label": plain(label), "element": element});
    let dishes = json!([option("Soup", "soup"), option("Salad", "salad")]);
    json!({
        "id": "V9",
        "title": plain("Lunch order"),
        "blocks": [
            input("size", "Portion", json!({"type": "radio_buttons", "action_id": "size-a",
                "options": dishes, "initial_option": option("Soup", "soup")})),
            input("extras", "Extras", json!({"type": "checkboxes", "action_id": "extras-a",
                "options": dishes})),
            input("sides", "Sides", json!({"type": "multi_static_select", "action_id": "sides-a",
                "options": dishes})),
            input("mail", "Receipt email", json!({"type": "email_text_input", "action_id": "mail-a"})),
            input("menu", "Recipe link", json!({"type": "url_text_input", "action_id": "menu-a"})),
            input("count", "Portions", json!({"type": "number_input", "action_id": "count-a",
                "is_decimal_allowed": false})),
            input("when", "Pickup time", json!({"type": "timepicker", "action_id": "when-a",
                "initial_time": "12:30"})),
            input("main", "Main dish", json!({"type": "static_select", "action_id": "main-a",
                "option_groups": [{"label": plain("Warm"), "options": dishes}]})),
            input("who", "Deliver to", json!({"type": "users_select", "action_id": "who-a"})),
            input("chat", "Announce in", json!({"type": "conversations_select", "action_id": "chat-a"})),
            input("room", "Eat in", json!({"type": "channels_select", "action_id": "room-a"})),
            input("team", "Eating with", json!({"type": "multi_users_select", "action_id": "team-a"})),
            input("tell", "Also tell", json!({"type": "multi_conversations_select", "action_id": "tell-a",
                "default_to_current_conversation": true, "initial_conversations": ["C9"]})),
            input("post", "Post to", json!({"type": "multi_channels_select", "action_id": "post-a",
                "initial_channels": ["C9"]})),
            {"type": "section", "block_id": "drink", "text": plain("Pick a drink"),
             "accessory": {"type": "static_select", "action_id": "drink-a",
                "options": [option("Water", "water")]}},
            {"type": "actions", "block_id": "more", "elements": [
                {"type": "datepicker", "action_id": "day-a", "initial_date": "2030-01-15"}]},
        ]
    })
}

/// The lunch dialog as the app sends it: in answer to a submitted form.
async fn lunch_form(server: &MockServer, p: &SlackProvider) -> domain::Form {
    Mock::given(method("POST"))
        .and(path("/api/views.submit"))
        .and(Field("view_id", "V0"))
        .respond_with(json(
            serde_json::json!({"ok":true,"response_action":"update","view":lunch_view()})
                .to_string(),
        ))
        .mount(server)
        .await;
    let out = p.submit_form(&FormId("V0".into()), &[]).await.unwrap();
    let FormOutcome::Replaced(f) = out else {
        panic!("{out:?}")
    };
    f
}

#[tokio::test]
async fn every_kind_of_field_in_a_dialog_is_an_input() {
    let server = MockServer::start().await;
    let (p, _ws) = provider(&server).await;
    let f = lunch_form(&server, &p).await;
    let inputs: Vec<&str> = f
        .fields
        .iter()
        .filter(|f| !matches!(f.kind, FormFieldKind::Info(_)))
        .map(|f| &*f.action_id)
        .collect();
    assert_eq!(
        inputs,
        [
            "size-a", "extras-a", "sides-a", "mail-a", "menu-a", "count-a", "when-a", "main-a",
            "who-a", "chat-a", "room-a", "team-a", "tell-a", "post-a", "drink-a", "day-a",
        ]
    );
}

#[tokio::test]
async fn each_answer_is_sent_in_the_shape_of_its_element() {
    let server = MockServer::start().await;
    let (p, _ws) = provider(&server).await;
    lunch_form(&server, &p).await;
    let soup = domain::ControlOption {
        label: "Soup".into(),
        value: "soup".into(),
    };
    let value = |block: &str, value| FormValue {
        block_id: block.into(),
        action_id: format!("{block}-a").into(),
        value,
    };
    Mock::given(method("POST"))
        .and(path("/api/views.submit"))
        .and(Field("view_id", "V9"))
        .and(FieldJsonHas("state", r#""selected_option":{"text":{"text":"Soup","type":"plain_text"},"value":"soup"},"type":"radio_buttons""#))
        .and(FieldJsonHas("state", r#""mail-a":{"type":"email_text_input","value":"ana@example.com"}"#))
        .and(FieldJsonHas("state", r#""menu-a":{"type":"url_text_input","value":"https://example.com/soup"}"#))
        .and(FieldJsonHas("state", r#""count-a":{"type":"number_input","value":"2"}"#))
        .respond_with(json(r#"{"ok":true,"response_action":"clear"}"#.to_string()))
        .expect(1)
        .mount(&server)
        .await;
    let out = p
        .submit_form(
            &FormId("V9".into()),
            &[
                value("size", FormFieldValue::Option(soup)),
                value("mail", FormFieldValue::Text("ana@example.com".into())),
                value(
                    "menu",
                    FormFieldValue::Text("https://example.com/soup".into()),
                ),
                value("count", FormFieldValue::Text("2".into())),
            ],
        )
        .await
        .unwrap();
    assert_eq!(out, FormOutcome::Closed);
}

#[tokio::test]
async fn several_answers_and_picks_are_sent_as_lists_and_ids() {
    let server = MockServer::start().await;
    let (p, _ws) = provider(&server).await;
    lunch_form(&server, &p).await;
    let value = |block: &str, action: &str, value| FormValue {
        block_id: block.into(),
        action_id: action.into(),
        value,
    };
    Mock::given(method("POST"))
        .and(path("/api/views.submit"))
        .and(Field("view_id", "V9"))
        .and(FieldJsonHas("state", r#""extras-a":{"selected_options":[{"text":{"text":"Salad","type":"plain_text"},"value":"salad"}],"type":"checkboxes"}"#))
        .and(FieldJsonHas("state", r#""who-a":{"selected_user":"U1","type":"users_select"}"#))
        .and(FieldJsonHas("state", r#""chat-a":{"selected_conversation":"D1","type":"conversations_select"}"#))
        .and(FieldJsonHas("state", r#""room-a":{"selected_channel":"C1","type":"channels_select"}"#))
        .and(FieldJsonHas("state", r#""team-a":{"selected_users":["U1","U2"],"type":"multi_users_select"}"#))
        .and(FieldJsonHas("state", r#""tell-a":{"selected_conversations":["C1","D1"],"type":"multi_conversations_select"}"#))
        .and(FieldJsonHas("state", r#""post-a":{"selected_channels":["C1"],"type":"multi_channels_select"}"#))
        .and(FieldJsonHas("state", r#""sides-a":{"selected_options":[{"text":{"text":"Soup","type":"plain_text"},"value":"soup"}],"type":"multi_static_select"}"#))
        .and(FieldJsonHas("state", r#""when-a":{"selected_time":"12:45","type":"timepicker"}"#))
        .and(FieldJsonHas("state", r#""drink-a":{"selected_option":{"text":{"text":"Water","type":"plain_text"},"value":"water"},"type":"static_select"}"#))
        .respond_with(json(r#"{"ok":true,"response_action":"clear"}"#.to_string()))
        .expect(1)
        .mount(&server)
        .await;
    let option = |label: &str, v: &str| domain::ControlOption {
        label: label.into(),
        value: v.into(),
    };
    let out = p
        .submit_form(
            &FormId("V9".into()),
            &[
                value(
                    "extras",
                    "extras-a",
                    FormFieldValue::Options(vec![option("Salad", "salad")]),
                ),
                value("who", "who-a", FormFieldValue::Picked(vec!["U1".into()])),
                value("chat", "chat-a", FormFieldValue::Picked(vec!["D1".into()])),
                value("room", "room-a", FormFieldValue::Picked(vec!["C1".into()])),
                value(
                    "team",
                    "team-a",
                    FormFieldValue::Picked(vec!["U1".into(), "U2".into()]),
                ),
                value(
                    "tell",
                    "tell-a",
                    FormFieldValue::Picked(vec!["C1".into(), "D1".into()]),
                ),
                value("post", "post-a", FormFieldValue::Picked(vec!["C1".into()])),
                value(
                    "sides",
                    "sides-a",
                    FormFieldValue::Options(vec![option("Soup", "soup")]),
                ),
                value("when", "when-a", FormFieldValue::Time("12:45".into())),
                value(
                    "drink",
                    "drink-a",
                    FormFieldValue::Option(option("Water", "water")),
                ),
            ],
        )
        .await
        .unwrap();
    assert_eq!(out, FormOutcome::Closed);
}

#[tokio::test]
async fn the_current_conversation_replaces_the_listed_ones_of_a_multi_select() {
    let server = MockServer::start().await;
    let (p, _ws) = provider(&server).await;
    let f = lunch_form(&server, &p).await;
    let starts = |action: &str| {
        let field = f.fields.iter().find(|f| &*f.action_id == action).unwrap();
        let FormFieldKind::Pick {
            initial, current, ..
        } = &field.kind
        else {
            panic!("{field:?}")
        };
        (initial.clone(), *current)
    };
    assert_eq!(starts("tell-a"), (Vec::new(), true));
    assert_eq!(starts("post-a"), (vec![std::sync::Arc::from("C9")], false));
}

/// The dialog of the fixture's `view_opened` frame, with `title` and `blocks`.
fn form_of(title: &str, blocks: serde_json::Value) -> domain::Form {
    let mut frame = capture("realtime", "0002-view_opened.json")["data"]["json"].clone();
    frame["view"]["title"] = serde_json::json!({ "type": "plain_text", "text": title });
    frame["view"]["blocks"] = blocks;
    let ev = slack_realtime::event::parse_frame(&frame.to_string()).unwrap();
    let mut events = slack::map_events_as(ev, None);
    match events.pop() {
        Some(ProviderEvent::FormOpened(f)) => f,
        other => panic!("{other:?}"),
    }
}

fn plain(text: &str) -> serde_json::Value {
    serde_json::json!({ "type": "plain_text", "text": text })
}

#[test]
fn emoji_codes_in_dialog_labels_become_emoji() {
    let f = form_of(
        ":pizza: Lunch",
        serde_json::json!([
            {"type": "input", "block_id": "a", "label": plain(":cup_with_straw: Drink :blue_widget:"),
             "hint": plain("One only :pizza:"),
             "element": {"type": "plain_text_input", "action_id": "a1",
                         "placeholder": plain(":pizza: Cheese")}},
            {"type": "input", "block_id": "b", "label": plain("Size"),
             "element": {"type": "static_select", "action_id": "b1",
                         "placeholder": plain(":cup_with_straw: Choose"),
                         "options": [{"text": plain(":pizza: Tea"), "value": "tea"}]}},
            {"type": "input", "block_id": "c",
             "label": {"type": "plain_text", "text": ":pizza: as written", "emoji": false},
             "element": {"type": "plain_text_input", "action_id": "c1"}}
        ]),
    );
    assert_eq!(&*f.title, "\u{1f355} Lunch");
    assert_eq!(&*f.fields[0].label, "\u{1f964} Drink :blue_widget:");
    assert_eq!(f.fields[0].hint.as_deref(), Some("One only \u{1f355}"));
    let FormFieldKind::Text { placeholder, .. } = &f.fields[0].kind else {
        panic!("{:?}", f.fields[0]);
    };
    assert_eq!(placeholder.as_deref(), Some("\u{1f355} Cheese"));
    let FormFieldKind::Select {
        options,
        placeholder,
        ..
    } = &f.fields[1].kind
    else {
        panic!("{:?}", f.fields[1]);
    };
    assert_eq!(placeholder.as_deref(), Some("\u{1f964} Choose"));
    assert_eq!(&*options[0].label, "\u{1f355} Tea");
    assert_eq!(&*f.fields[2].label, ":pizza: as written");
}

#[test]
fn an_unsupported_input_with_emoji_off_keeps_its_codes() {
    let f = form_of(
        "Lunch",
        serde_json::json!([
            {"type": "input", "block_id": "a",
             "label": {"type": "plain_text", "text": ":pizza: as written", "emoji": false},
             "element": {"type": "file_input", "action_id": "a1"}}
        ]),
    );
    assert_eq!(f.fields[0].kind, FormFieldKind::Unsupported);
    assert_eq!(&*f.fields[0].label, ":pizza: as written");
    assert_eq!(f.literal_texts.len(), 1);
}

#[test]
fn a_dialog_lists_its_custom_emoji_and_literal_texts() {
    let f = form_of(
        "Lunch",
        serde_json::json!([
            {"type": "input", "block_id": "a", "label": plain("Dish :team_soup:"),
             "element": {"type": "plain_text_input", "action_id": "a1"}},
            {"type": "input", "block_id": "b",
             "label": {"type": "plain_text", "text": "Soup :team_soup:", "emoji": false},
             "element": {"type": "plain_text_input", "action_id": "b1"}}
        ]),
    );
    let names: Vec<&str> = f.custom_emoji.iter().map(|n| &**n).collect();
    let literal: Vec<&str> = f.literal_texts.iter().map(|n| &**n).collect();
    assert_eq!(names, ["team_soup"]);
    assert_eq!(literal, ["Soup :team_soup:"]);
}

#[test]
fn plain_text_in_dialog_info_shows_emoji() {
    let f = form_of(
        "Lunch",
        serde_json::json!([
            {"type": "header", "text": plain(":pizza: Order by noon")},
            {"type": "header",
             "text": {"type": "plain_text", "text": ":pizza: as written", "emoji": false}}
        ]),
    );
    let text: Vec<String> = f
        .fields
        .iter()
        .map(|field| {
            let FormFieldKind::Info(blocks) = &field.kind else {
                panic!("{field:?}");
            };
            domain::RichText {
                blocks: blocks.clone().into(),
            }
            .plain_text()
        })
        .collect();
    assert_eq!(text, ["\u{1f355} Order by noon", ":pizza: as written"]);
}

#[test]
fn emoji_in_every_kind_of_option_become_emoji() {
    let option = serde_json::json!({"text": plain(":pizza: Tea :team_soup:"), "value": "tea"});
    let input = |id: &str, element: serde_json::Value| {
        serde_json::json!({"type": "input", "block_id": id, "label": plain("Pick"),
            "element": element})
    };
    let f = form_of(
        "Lunch",
        serde_json::json!([
            input(
                "a",
                serde_json::json!({"type": "radio_buttons", "action_id": "a1",
                "options": [option]})
            ),
            input(
                "b",
                serde_json::json!({"type": "checkboxes", "action_id": "b1",
                "options": [option]})
            ),
            input(
                "c",
                serde_json::json!({"type": "multi_static_select", "action_id": "c1",
                "placeholder": plain(":pizza: Choose"),
                "option_groups": [{"label": plain(":pizza: Warm"), "options": [option]}]})
            )
        ]),
    );
    let want = "\u{1f355} Tea :team_soup:";
    for field in &f.fields {
        let options = match &field.kind {
            FormFieldKind::Radio { options, .. }
            | FormFieldKind::Checkboxes { options, .. }
            | FormFieldKind::MultiSelect { options, .. } => options,
            other => panic!("{other:?}"),
        };
        assert_eq!(&*options[0].label, want);
    }
    let FormFieldKind::MultiSelect {
        headings,
        placeholder,
        ..
    } = &f.fields[2].kind
    else {
        panic!("{:?}", f.fields[2]);
    };
    assert_eq!(&*headings[0].1, "\u{1f355} Warm");
    assert_eq!(placeholder.as_deref(), Some("\u{1f355} Choose"));
    assert_eq!(f.custom_emoji.len(), 1);
}
