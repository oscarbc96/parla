use std::time::Duration;

use slack_api::{ClientConfig, RateLimits, SessionCookie, WebClient, XoxcToken};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

/// The response body of a captured exchange (`tests/fixtures/lists/<name>`).
fn fixture(name: &str) -> String {
    let raw = std::fs::read_to_string(format!(
        "{}/tests/fixtures/lists/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    v["response"]["body"]["json"].to_string()
}

fn client(server: &MockServer) -> WebClient {
    client_with_limits(server, RateLimits::default())
}

fn client_with_limits(server: &MockServer, limits: RateLimits) -> WebClient {
    let mut cfg = ClientConfig::for_workspace(&Url::parse(&server.uri()).unwrap());
    cfg.timeout = Duration::from_secs(5);
    cfg.retry_base_delay = Duration::from_millis(10);
    cfg.limits = limits;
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

fn has(req: &Request, name: &str, value: &str) -> bool {
    String::from_utf8_lossy(&req.body).contains(&format!("name=\"{name}\"\r\n\r\n{value}"))
}

fn lacks(req: &Request, name: &str) -> bool {
    !String::from_utf8_lossy(&req.body).contains(&format!("name=\"{name}\""))
}

/// A records page of `n` rows with an optional continuation cursor.
fn page(n: usize, start: usize, next: &str) -> String {
    let records: Vec<_> = (start..start + n)
        .map(|i| serde_json::json!({"id": format!("Rec{i}"), "fields": []}))
        .collect();
    serde_json::json!({"ok": true, "records": records,
        "response_metadata": {"next_cursor": next}})
    .to_string()
}

#[tokio::test]
async fn list_info_sends_web_client_params_and_parses_schema_and_views() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/files.info"))
        .and(|r: &Request| {
            has(r, "file", "F0000005")
                && has(r, "page", "1")
                && has(r, "count", "500")
                && has(r, "truncate", "true")
        })
        .respond_with(json(fixture("0009-files.info.json")))
        .expect(1)
        .mount(&server)
        .await;
    let info = client(&server).list_info("F0000005").await.unwrap();
    assert_eq!(info.title.as_deref(), Some("lorem"));
    assert_eq!(
        info.permalink.as_deref(),
        Some("https://files.example.test/file/11")
    );
    assert_eq!(info.schema.len(), 19);
    let name = &info.schema[0];
    assert_eq!(
        (
            name.key.as_str(),
            name.kind.as_str(),
            name.is_primary_column
        ),
        ("name", "text", true)
    );
    let status = &info.schema[3];
    assert_eq!(status.kind, "select");
    assert_eq!(status.options.format.as_deref(), Some("single_select"));
    assert_eq!(status.options.choices.len(), 2);
    assert_eq!(
        (
            status.options.choices[0].value.as_str(),
            status.options.choices[0].label.as_str()
        ),
        ("todo", "lorem")
    );
    assert_eq!(info.views.len(), 2);
    let all = info.views.iter().find(|v| v.is_all_items_view).unwrap();
    assert_eq!(all.id, "View0CSM101ELA");
    assert_eq!(all.columns.len(), 19);
    assert!(all.columns.iter().all(|c| c.visible));
    assert_eq!(all.columns[1].key, "who");
}

#[tokio::test]
async fn records_send_web_client_params_and_parse_every_payload() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/lists.records.list"))
        .and(|r: &Request| {
            has(r, "list_id", "F0000005")
                && has(r, "include_subtasks", "true")
                && has(r, "archived", "false")
                && has(r, "include_suggested", "false")
                && has(r, "exclude_deprecated_values", "true")
                && has(r, "include_is_subscribed", "true")
                && lacks(r, "cursor")
        })
        .respond_with(json(fixture("0010-lists.records.list.json")))
        .expect(1)
        .mount(&server)
        .await;
    let (records, truncated) = client(&server)
        .list_records("F0000005", 5000)
        .await
        .unwrap();
    assert!(!truncated);
    assert_eq!(records.len(), 3);
    let full = &records[1];
    assert_eq!(full.id, "Rec0CSFT5Q1M3");
    let f = |key: &str| full.fields.iter().find(|f| f.key == key).unwrap();
    assert_eq!(f("name").text.as_deref(), Some("lorem ipsum"));
    assert!(!f("name").rich_text.is_empty());
    assert_eq!(f("who").user, ["U0000001"]);
    assert_eq!(f("due").date, ["2026-12-20"]);
    assert_eq!(f("status").select, ["todo"]);
    assert_eq!(f("tags").select, ["a", "b"]);
    assert_eq!(f("num").number, [42.5]);
    assert_eq!(f("chk").checkbox, Some(true));
    assert_eq!(f("url").link[0].original_url, "https://example.com/a");
    assert_eq!(f("mail").email, ["a@example.com"]);
    assert_eq!(f("tel").phone, ["Contact 1"]);
    assert_eq!(f("rate").rating, [4.0]);
    assert_eq!(f("chan").channel, ["C0000001"]);
    assert_eq!(f("cdate").timestamp, [1797302654.0]);
    // A cell with no value has no field at all.
    assert!(records[2].fields.iter().all(|f| f.key != "who"));
}

#[tokio::test]
async fn records_follow_next_cursor_until_empty() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/lists.records.list"))
        .and(|r: &Request| has(r, "cursor", "c2"))
        .respond_with(json(page(2, 3, "")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/lists.records.list"))
        .and(|r: &Request| has(r, "cursor", "c1"))
        .respond_with(json(page(3, 0, "c2")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/lists.records.list"))
        .and(|r: &Request| lacks(r, "cursor"))
        .respond_with(json(page(1, 100, "c1")))
        .expect(1)
        .mount(&server)
        .await;
    let (records, truncated) = client(&server).list_records("F1", 5000).await.unwrap();
    assert!(!truncated);
    assert_eq!(records.len(), 6);
}

#[tokio::test]
async fn records_stop_at_the_row_cap_and_say_so() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/lists.records.list"))
        .and(|r: &Request| has(r, "cursor", "c1"))
        .respond_with(json(page(4, 4, "c2")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/lists.records.list"))
        .and(|r: &Request| lacks(r, "cursor"))
        .respond_with(json(page(4, 0, "c1")))
        .expect(1)
        .mount(&server)
        .await;
    // c2 is never requested: the cap of 6 is passed after the second page.
    let (records, truncated) = client(&server).list_records("F1", 6).await.unwrap();
    assert!(truncated);
    assert_eq!(records.len(), 6);
    assert_eq!(records[5].id, "Rec5");
}

#[tokio::test]
async fn records_exactly_at_the_cap_are_not_truncated() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/lists.records.list"))
        .respond_with(json(page(6, 0, "")))
        .expect(1)
        .mount(&server)
        .await;
    let (records, truncated) = client(&server).list_records("F1", 6).await.unwrap();
    assert!(!truncated);
    assert_eq!(records.len(), 6);
}

#[tokio::test]
async fn hitting_the_page_cap_with_a_cursor_left_is_truncated() {
    let server = MockServer::start().await;
    // A cursor that never ends: only the page cap stops the reads.
    Mock::given(method("POST"))
        .and(path("/api/lists.records.list"))
        .respond_with(json(page(1, 0, "again")))
        .mount(&server)
        .await;
    // 200 pages at the default rate limit took three real minutes; the pacing
    // itself is tested in limit.rs.
    let unpaced = RateLimits {
        t1: 60_000,
        t2: 60_000,
        t3: 60_000,
        t4: 60_000,
    };
    let (records, truncated) = client_with_limits(&server, unpaced)
        .list_records("F1", 5000)
        .await
        .unwrap();
    assert!(truncated);
    assert_eq!(records.len(), 200);
}
