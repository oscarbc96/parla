//! Section calls replay the 2026-12-11 web-client capture
//! (fixtures/sections, docs/providers/slack/web-client/sections.md): Parla
//! sends the params the web client sent. The list fixture is hand-built.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::Value;
use slack_api::{ClientConfig, SessionCookie, WebClient, XoxcToken};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn text(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/sections/{name}",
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

#[tokio::test]
async fn create_sends_name_emoji_and_next() {
    let server = MockServer::start().await;
    mount(
        &server,
        "users.channelSections.create",
        "0001-users.channelSections.create.json",
        &[],
        answer("0001-users.channelSections.create.json"),
    )
    .await;
    let id = client(&server)
        .create_channel_section("Name 1", Some("L0000001"))
        .await
        .unwrap();
    assert_eq!(id, "L0000002");
}

#[tokio::test]
async fn rename_sends_id_name_emoji_and_next() {
    let server = MockServer::start().await;
    mount(
        &server,
        "users.channelSections.set",
        "0003-users.channelSections.set.json",
        &[],
        answer("0003-users.channelSections.set.json"),
    )
    .await;
    client(&server)
        .rename_channel_section("L0000002", "Name 2", "", Some("L0000001"))
        .await
        .unwrap();
}

#[tokio::test]
async fn move_sends_only_id_and_next() {
    let server = MockServer::start().await;
    mount(
        &server,
        "users.channelSections.set",
        "0004-users.channelSections.set.json",
        &[],
        answer("0004-users.channelSections.set.json"),
    )
    .await;
    client(&server)
        .move_channel_section("L0000002", Some("L0000003"))
        .await
        .unwrap();
}

#[tokio::test]
async fn moving_to_the_end_still_names_the_hidden_section_below_the_dms() {
    // 2026-12-12 capture: a section dragged below Direct messages still sent a
    // non-empty next (a hidden system section always follows).
    let server = MockServer::start().await;
    mount(
        &server,
        "users.channelSections.set",
        "0007-users.channelSections.set.json",
        &[],
        answer("0007-users.channelSections.set.json"),
    )
    .await;
    let next = sent_form("0007-users.channelSections.set.json")["next_channel_section_id"].clone();
    assert!(!next.is_empty());
    client(&server)
        .move_channel_section("L0000001", Some(&next))
        .await
        .unwrap();
}

#[tokio::test]
async fn delete_sends_the_id() {
    let server = MockServer::start().await;
    mount(
        &server,
        "users.channelSections.delete",
        "0006-users.channelSections.delete.json",
        &[],
        answer("0006-users.channelSections.delete.json"),
    )
    .await;
    client(&server)
        .delete_channel_section("L0000002")
        .await
        .unwrap();
}

#[tokio::test]
async fn adding_channels_sends_insert_and_an_empty_remove() {
    let server = MockServer::start().await;
    mount(
        &server,
        "users.channelSections.channels.bulkUpdate",
        "0002-users.channelSections.channels.bulkUpdate.json",
        // Parla always sends `channel-sidebar-channel-drop`; the capture's
        // `add-conversations-to-newly-created-channel-section` is a telemetry
        // tag it does not replay (docs/providers/slack/web-client/sections.md).
        &["_x_reason"],
        answer("0002-users.channelSections.channels.bulkUpdate.json"),
    )
    .await;
    client(&server)
        .update_section_channels(&["C0000001"], None, Some("L0000002"))
        .await
        .unwrap();
}

#[tokio::test]
async fn removing_channels_sends_remove_and_an_empty_insert() {
    let server = MockServer::start().await;
    mount(
        &server,
        "users.channelSections.channels.bulkUpdate",
        "0005-users.channelSections.channels.bulkUpdate.json",
        &[],
        answer("0005-users.channelSections.channels.bulkUpdate.json"),
    )
    .await;
    client(&server)
        .update_section_channels(&["C0000001"], Some("L0000002"), None)
        .await
        .unwrap();
}

#[tokio::test]
async fn the_list_comes_back_in_link_order_with_system_sections() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/users.channelSections.list"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(text("hand-built-list.json"), "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;
    let list = client(&server).channel_sections().await.unwrap();
    let ids: Vec<_> = list.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "L0000010", "L0000001", "L0000002", "L0000003", "L0000004", "L0000005"
        ]
    );
    let work = &list[2];
    assert_eq!(work.name, "Work");
    assert_eq!(work.emoji, "briefcase");
    assert!(work.is_standard());
    assert!(!list[0].is_standard());
    assert_eq!(work.channel_ids, ["C0000001", "D0000001"]);
    assert_eq!(work.next.as_deref(), Some("L0000003"));
    assert_eq!(list[5].next, None);
}

async fn list_with_page(page: &str) -> Result<Vec<slack_api::ChannelSection>, slack_api::ApiError> {
    let server = MockServer::start().await;
    let body = format!(
        r#"{{"ok":true,"channel_sections":[{{"channel_section_id":"L1","channel_section_type":"standard","name":"A","emoji":"","next_channel_section_id":"","channel_ids_page":{page}}}]}}"#
    );
    Mock::given(method("POST"))
        .and(path("/api/users.channelSections.list"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(body, "application/json"))
        .mount(&server)
        .await;
    client(&server).channel_sections().await
}

#[tokio::test]
async fn a_list_page_that_says_more_follows_fails_the_read() {
    // A cursor (or a count above what came) means channels are missing; the
    // paging call is unknown, so the whole read fails rather than truncate.
    for page in [
        r#"{"channel_ids":["C0000001"],"count":1,"cursor":"abc"}"#,
        r#"{"channel_ids":["C0000001"],"count":1,"next_cursor":"abc"}"#,
        r#"{"channel_ids":["C0000001"],"count":5}"#,
        // Both names at once, one of them empty or null.
        r#"{"channel_ids":["C0000001"],"cursor":"","next_cursor":"abc"}"#,
        r#"{"channel_ids":["C0000001"],"cursor":"abc","next_cursor":null}"#,
        r#"{"channel_ids":["C0000001"],"cursor":"abc","next_cursor":"def"}"#,
    ] {
        assert!(list_with_page(page).await.is_err(), "{page}");
    }
}

#[tokio::test]
async fn a_list_page_with_no_more_to_come_reads() {
    // A null or empty cursor is "no more", not a parse failure.
    for page in [
        r#"{"channel_ids":["C0000001"],"count":1,"cursor":null}"#,
        r#"{"channel_ids":["C0000001"],"cursor":""}"#,
        r#"{"channel_ids":["C0000001"],"cursor":"","next_cursor":""}"#,
        r#"{"channel_ids":["C0000001"],"cursor":null,"next_cursor":null,"count":1}"#,
    ] {
        let list = list_with_page(page)
            .await
            .unwrap_or_else(|e| panic!("{page}: {e}"));
        assert_eq!(list[0].channel_ids, ["C0000001"], "{page}");
    }
}

#[tokio::test]
async fn a_null_next_ends_the_list() {
    // Real lists (0.0.20, PAR-120) end with `"next_channel_section_id": null`,
    // not "": the tail is the last section and the list still reads.
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/users.channelSections.list"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(text("hand-built-list-null-tail.json"), "application/json"),
        )
        .mount(&server)
        .await;
    let list = client(&server).channel_sections().await.unwrap();
    let ids: Vec<_> = list.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["L0000001", "L0000002"]);
    assert_eq!(list[0].next.as_deref(), Some("L0000002"));
    assert_eq!(list[1].next, None);
}
