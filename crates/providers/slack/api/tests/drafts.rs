//! Draft calls replay the 2026-12-15 web-client capture (fixtures/drafts,
//! docs/providers/slack/web-client/drafts.md): Parla sends the params the web
//! client sent.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::Value;
use slack_api::{ClientConfig, SessionCookie, WebClient, XoxcToken};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn text(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/drafts/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn exchange(name: &str) -> Value {
    serde_json::from_str(&text(name)).unwrap()
}

/// The form the web client sent, without the token.
fn sent_form(name: &str) -> BTreeMap<String, String> {
    exchange(name)["request"]["body"]["form"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p[0].as_str().unwrap().to_string(),
                p[1].as_str().unwrap().to_string(),
            )
        })
        .filter(|(k, _)| k != "token")
        .collect()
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

/// Whether the request carries exactly the fixture's form (plus the token);
/// `skip` names fields not compared.
fn matches(req: &Request, want: &BTreeMap<String, String>, skip: &[&str]) -> bool {
    let body = String::from_utf8_lossy(&req.body);
    let names = body.matches("name=\"").count();
    let all = want.iter().filter(|(k, _)| !skip.contains(&k.as_str()));
    let hit = all
        .clone()
        .all(|(k, v)| body.contains(&format!("name=\"{k}\"\r\n\r\n{v}\r\n")));
    let extra = skip
        .iter()
        .filter(|k| body.contains(&format!("name=\"{k}\"")))
        .count();
    hit && names == all.count() + extra + 1
}

async fn mount(
    server: &MockServer,
    m: &str,
    fixture: &str,
    skip: &'static [&'static str],
    body: String,
) {
    let want = sent_form(fixture);
    Mock::given(method("POST"))
        .and(path(format!("/api/{m}")))
        .and(move |r: &Request| matches(r, &want, skip))
        .respond_with(ResponseTemplate::new(200).set_body_raw(body, "application/json"))
        .expect(1)
        .mount(server)
        .await;
}

fn answer(name: &str) -> String {
    exchange(name)["response"]["body"]["json"].to_string()
}

fn blocks_of(name: &str) -> String {
    sent_form(name)["blocks"].clone()
}

#[tokio::test]
async fn list_asks_for_the_active_drafts_and_reads_both_kinds() {
    let server = MockServer::start().await;
    mount(
        &server,
        "drafts.list",
        "0011-drafts.list.json",
        &[],
        answer("0011-drafts.list.json"),
    )
    .await;
    let got = client(&server).list_drafts().await.unwrap();
    assert_eq!(got.len(), 2);
    let thread = got.iter().find(|d| d.id == "Dr0000005").unwrap();
    assert_eq!(thread.destinations[0].channel_id, "C0000002");
    assert_eq!(
        thread.destinations[0].thread_ts.as_deref(),
        Some("1797175347.642239")
    );
    assert_eq!(thread.last_updated_ts, "1797302950.943459");
    assert_eq!(thread.date_scheduled, 0.0);
    let chan = got.iter().find(|d| d.id == "Dr0000004").unwrap();
    assert_eq!(chan.destinations[0].thread_ts, None);
    assert_eq!(chan.blocks.len(), 1);
}

#[tokio::test]
async fn an_empty_list_is_empty() {
    let server = MockServer::start().await;
    mount(
        &server,
        "drafts.list",
        "0007-drafts.list.json",
        &[],
        answer("0007-drafts.list.json"),
    )
    .await;
    assert!(client(&server).list_drafts().await.unwrap().is_empty());
}

#[tokio::test]
async fn create_sends_blocks_a_channel_destination_and_the_client_msg_id() {
    let server = MockServer::start().await;
    mount(
        &server,
        "drafts.create",
        "0001-drafts.create.json",
        &[],
        answer("0001-drafts.create.json"),
    )
    .await;
    let want = sent_form("0001-drafts.create.json");
    let d = client(&server)
        .create_draft(
            &blocks_of("0001-drafts.create.json"),
            "C0000002",
            None,
            &want["client_msg_id"],
        )
        .await
        .unwrap();
    assert_eq!(d.id, "Dr0000001");
}

#[tokio::test]
async fn create_in_a_thread_sends_the_parent_and_no_broadcast() {
    let server = MockServer::start().await;
    mount(
        &server,
        "drafts.create",
        "0004-drafts.create.json",
        &[],
        answer("0004-drafts.create.json"),
    )
    .await;
    let want = sent_form("0004-drafts.create.json");
    client(&server)
        .create_draft(
            &blocks_of("0004-drafts.create.json"),
            "C0000002",
            Some("1797175347.642239"),
            &want["client_msg_id"],
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn update_sends_the_id_the_edit_time_and_the_files() {
    let server = MockServer::start().await;
    mount(
        &server,
        "drafts.update",
        "0002-drafts.update.json",
        &[],
        answer("0002-drafts.update.json"),
    )
    .await;
    let d = client(&server)
        .update_draft(
            "Dr0000001",
            &blocks_of("0002-drafts.update.json"),
            "C0000002",
            None,
            1797302652584,
            &[],
        )
        .await
        .unwrap();
    assert_eq!(d.last_updated_ts, "1797302662.774424");
}

#[tokio::test]
async fn delete_from_the_composer_keeps_the_files() {
    let server = MockServer::start().await;
    mount(
        &server,
        "drafts.delete",
        "0003-drafts.delete.json",
        &[],
        answer("0003-drafts.delete.json"),
    )
    .await;
    client(&server)
        .delete_draft("Dr0000001", 1797302652584)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_missing_draft_is_a_slack_error_the_caller_can_match() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/drafts.delete"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            r#"{"ok":false,"error":"draft_not_found"}"#,
            "application/json",
        ))
        .mount(&server)
        .await;
    let e = client(&server).delete_draft("Dr9", 1).await.unwrap_err();
    assert!(matches!(
        e,
        slack_api::ApiError::Slack { ref error, .. } if error == "draft_not_found"
    ));
}
