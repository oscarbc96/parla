//! Later items (`saved.*` with a due date): the reminders Slack's web client keeps. Form
//! params are the ones captured in `fixtures/reminders-web` and `fixtures/later-web`.

use std::time::Duration;

use slack_api::{ApiError, ClientConfig, LaterTarget, SessionCookie, WebClient, XoxcToken};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn client(server: &MockServer, timeout: Duration) -> WebClient {
    let mut cfg = ClientConfig::for_workspace(&Url::parse(&server.uri()).unwrap());
    cfg.timeout = timeout;
    cfg.retry_base_delay = Duration::from_millis(10);
    WebClient::new(
        cfg,
        XoxcToken::parse("xoxc-1-2-3-abcdef").unwrap(),
        SessionCookie::parse("xoxd-secretcookie%2Fvalue").unwrap(),
    )
    .unwrap()
}

fn ok(server: &MockServer) -> WebClient {
    client(server, Duration::from_secs(5))
}

/// The response body of a captured frame.
fn response(dir: &str, name: &str) -> ResponseTemplate {
    let raw = std::fs::read_to_string(format!(
        "{}/tests/fixtures/{dir}/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    ResponseTemplate::new(200).set_body_raw(
        v["response"]["body"]["json"].to_string(),
        "application/json",
    )
}

/// The request form of a captured frame without the token and the `_x_*` tail.
fn captured(dir: &str, name: &str) -> Vec<(String, String)> {
    let raw = std::fs::read_to_string(format!(
        "{}/tests/fixtures/{dir}/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    v["request"]["body"]["form"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p[0].as_str().unwrap().to_owned(),
                p[1].as_str().unwrap().to_owned(),
            )
        })
        .filter(|(k, _)| {
            k != "token" && !matches!(k.as_str(), "_x_mode" | "_x_app_name" | "_x_sonic")
        })
        .collect()
}

/// The form a request carries, in order, without the token and the shared `_x_*` tail.
fn sent(req: &Request) -> Vec<(String, String)> {
    let body = String::from_utf8_lossy(&req.body).into_owned();
    body.split("Content-Disposition: form-data; name=\"")
        .skip(1)
        .filter_map(|part| {
            let (name, rest) = part.split_once('"')?;
            let value = rest.split_once("\r\n\r\n")?.1;
            let value = value.rsplit_once("\r\n--").map_or(value, |v| v.0);
            Some((name.to_owned(), value.to_owned()))
        })
        .filter(|(k, _)| {
            k != "token" && !matches!(k.as_str(), "_x_mode" | "_x_app_name" | "_x_sonic")
        })
        .collect()
}

async fn expect_form(
    server: &MockServer,
    api: &str,
    form: Vec<(String, String)>,
    resp: ResponseTemplate,
) {
    Mock::given(method("POST"))
        .and(path(api))
        .and(move |r: &Request| sent(r) == form)
        .respond_with(resp)
        .expect(1)
        .mount(server)
        .await;
}

#[tokio::test]
async fn list_sends_the_web_params_and_parses_a_message_item() {
    let server = MockServer::start().await;
    let mut form = captured("reminders-web", "0004-saved.list.json");
    form.retain(|(k, _)| k != "limit");
    form.insert(0, ("limit".into(), "50".into()));
    expect_form(
        &server,
        "/api/saved.list",
        form,
        response("reminders-web", "0004-saved.list.json"),
    )
    .await;
    let page = ok(&server).later_list(None).await.unwrap();
    assert_eq!(page.next, None);
    assert_eq!(page.items.len(), 1);
    let it = &page.items[0];
    assert_eq!(it.item_type, "message");
    assert_eq!(it.item_id, "C0000002");
    assert_eq!(it.ts, "1797175347.642239");
    assert_eq!(it.date_due, 1_797_177_331);
    assert_eq!(it.state, "in_progress");
    assert_eq!(it.todo_state, "to_do");
    assert!(!it.is_archived);
}

#[tokio::test]
async fn list_sends_the_cursor() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/saved.list"))
        .and(|r: &Request| sent(r).contains(&("cursor".to_owned(), "c2".to_owned())))
        .respond_with(response("reminders-web", "0004-saved.list.json"))
        .expect(1)
        .mount(&server)
        .await;
    ok(&server).later_list(Some("c2")).await.unwrap();
}

#[tokio::test]
async fn add_reminder_sends_the_web_params_and_flattens_the_description() {
    let server = MockServer::start().await;
    expect_form(
        &server,
        "/api/saved.add",
        captured("reminders-web", "0006-saved.add.json"),
        response("reminders-web", "0006-saved.add.json"),
    )
    .await;
    let it = ok(&server)
        .later_add_reminder(
            "lorem ipsum",
            1_797_179_154,
            "5396b359-7285-47ba-9264-8725e21165be",
        )
        .await
        .unwrap();
    assert_eq!(it.item_type, "reminder");
    assert_eq!(it.item_id, "Sa0CRZRH7ZLM");
    assert_eq!(it.description, "lorem ipsum");
    assert_eq!(it.date_due, 1_797_179_154);
}

#[tokio::test]
async fn add_reminder_is_sent_once_on_a_5xx() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/saved.add"))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&server)
        .await;
    assert!(ok(&server).later_add_reminder("x", 1, "id").await.is_err());
}

#[tokio::test]
async fn add_message_with_due_sends_the_web_params() {
    let server = MockServer::start().await;
    expect_form(
        &server,
        "/api/saved.add",
        captured("later-web", "0001-saved.add.json"),
        response("later-web", "0001-saved.add.json"),
    )
    .await;
    let it = ok(&server)
        .later_add_message("C0000002", "1797175347.642239", 1_797_175_502)
        .await
        .unwrap();
    assert_eq!(it.item_type, "message");
    assert_eq!(it.date_due, 1_797_175_502);
}

#[tokio::test]
async fn set_due_sends_the_web_params() {
    let server = MockServer::start().await;
    expect_form(
        &server,
        "/api/saved.update",
        captured("reminders-web", "0003-saved.update.json"),
        response("reminders-web", "0003-saved.update.json"),
    )
    .await;
    let target = LaterTarget::Message {
        channel: "C0000002",
        ts: "1797175347.642239",
    };
    let it = ok(&server)
        .later_set_due(target, 1_797_177_331)
        .await
        .unwrap();
    assert_eq!(it.date_due, 1_797_177_331);
}

#[tokio::test]
async fn complete_a_message_sends_the_web_params() {
    let server = MockServer::start().await;
    expect_form(
        &server,
        "/api/saved.update",
        captured("reminders-web", "0005-saved.update.json"),
        response("reminders-web", "0005-saved.update.json"),
    )
    .await;
    let target = LaterTarget::Message {
        channel: "C0000002",
        ts: "1797175347.642239",
    };
    let it = ok(&server).later_complete(target).await.unwrap();
    assert_eq!(it.state, "completed");
}

#[tokio::test]
async fn complete_a_reminder_sends_the_web_params() {
    let server = MockServer::start().await;
    expect_form(
        &server,
        "/api/saved.update",
        captured("reminders-web", "0007-saved.update.json"),
        response("reminders-web", "0007-saved.update.json"),
    )
    .await;
    let it = ok(&server)
        .later_complete(LaterTarget::Reminder { id: "Sa0CRZRH7ZLM" })
        .await
        .unwrap();
    assert_eq!(it.description, "lorem ipsum");
    assert_eq!(it.todo_state, "completed");
}

#[tokio::test]
async fn delete_sends_item_type_id_and_ts() {
    let server = MockServer::start().await;
    let ok_body = ResponseTemplate::new(200).set_body_raw(r#"{"ok":true}"#, "application/json");
    expect_form(
        &server,
        "/api/saved.delete",
        vec![
            ("item_type".into(), "reminder".into()),
            ("item_id".into(), "Sa1".into()),
        ],
        ok_body,
    )
    .await;
    ok(&server)
        .later_delete(LaterTarget::Reminder { id: "Sa1" })
        .await
        .unwrap();
}

#[tokio::test]
async fn slack_errors_keep_their_code() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/saved.update"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(r#"{"ok":false,"error":"not_found"}"#, "application/json"),
        )
        .mount(&server)
        .await;
    match ok(&server)
        .later_complete(LaterTarget::Reminder { id: "Sa9" })
        .await
    {
        Err(ApiError::Slack { error, .. }) => assert_eq!(error, "not_found"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn updates_are_sent_once_on_a_5xx() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/saved.update"))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server, Duration::from_secs(5));
    assert!(
        c.later_complete(LaterTarget::Reminder { id: "Sa1" })
            .await
            .is_err()
    );
}
