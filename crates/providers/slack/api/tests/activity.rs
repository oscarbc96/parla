//! The activity feed on the 2026-12-15 web-client capture (fixtures/activity,
//! docs/providers/slack/web-client/activity.md).

use std::time::Duration;

use serde_json::Value;
use slack_api::{ActivityRaw, ClientConfig, SessionCookie, WebClient, XoxcToken};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn capture(name: &str) -> Value {
    let text = std::fs::read_to_string(format!(
        "{}/tests/fixtures/activity/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    serde_json::from_str(&text).unwrap()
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

fn reply(cap: &Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(
        cap["response"]["body"]["json"].to_string(),
        "application/json",
    )
}

fn has(req: &Request, name: &str, value: &str) -> bool {
    String::from_utf8_lossy(&req.body).contains(&format!("name=\"{name}\"\r\n\r\n{value}\r\n"))
}

/// Every captured form field but the token and the client's own `_x_` tail (it adds those
/// itself) is in the request.
fn same_params(req: &Request, cap: &Value) -> bool {
    let fields = cap["request"]["body"]["form"].as_array().unwrap();
    fields
        .iter()
        .filter(|f| {
            let n = f[0].as_str().unwrap();
            n != "token" && (n == "_x_reason" || !n.starts_with("_x_"))
        })
        .all(|f| has(req, f[0].as_str().unwrap(), f[1].as_str().unwrap()))
}

#[tokio::test]
async fn activity_feed_replays_the_all_tab_capture() {
    let cap = capture("activity-feed-all.json");
    let server = MockServer::start().await;
    let want = cap.clone();
    Mock::given(method("POST"))
        .and(path("/api/activity.feed"))
        .and(move |r: &Request| same_params(r, &want))
        .respond_with(reply(&cap))
        .expect(1)
        .mount(&server)
        .await;
    let items = client(&server).activity_feed().await.unwrap();
    let kinds: Vec<&str> = items.iter().map(|i| i.kind.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "message_reaction",
            "thread_v2",
            "thread_v2",
            "at_user",
            "at_user",
            "internal_channel_invite",
            "dm"
        ]
    );
    let r = &items[0];
    assert_eq!(r.key, "message_reaction-C0000001-1795874867.218769");
    assert_eq!(r.feed_ts, "1797339874.000000");
    assert!(!r.unread && !r.archived);
    assert_eq!(r.reaction.as_ref().unwrap().user, "U0000003");
    assert_eq!(r.message.as_ref().unwrap().ts, "1795874867.218769");
    let t = items[2].thread.as_ref().unwrap();
    assert_eq!(
        (t.channel.as_str(), t.thread_ts.as_str(), t.unread),
        ("C0000008", "1797339810.429649", 4)
    );
    assert_eq!(t.latest_ts, "1797339842.426399");
    let m = items[3].message.as_ref().unwrap();
    assert_eq!(m.thread_ts.as_deref(), Some("1797339810.429649"));
    assert_eq!(m.author.as_deref(), Some("U0000003"));
    assert_eq!(items[4].message.as_ref().unwrap().thread_ts, None);
    let d = items[6].dm.as_ref().unwrap();
    assert_eq!(
        (d.channel.as_str(), d.ts.as_str()),
        ("D0000003", "1797283963.964889")
    );
}

#[tokio::test]
async fn activity_feed_sends_the_all_tab_types_with_duplicates() {
    let cap = capture("activity-feed-all.json");
    let types = cap["request"]["body"]["form"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f[0] == "types")
        .unwrap()[1]
        .as_str()
        .unwrap()
        .to_string();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/activity.feed"))
        .and(move |r: &Request| has(r, "types", &types))
        .respond_with(reply(&cap))
        .expect(1)
        .mount(&server)
        .await;
    client(&server).activity_feed().await.unwrap();
}

#[tokio::test]
async fn activity_mark_read_replays_the_capture() {
    let cap = capture("activity-markRead.json");
    let server = MockServer::start().await;
    let want = cap.clone();
    Mock::given(method("POST"))
        .and(path("/api/activity.markRead"))
        .and(move |r: &Request| same_params(r, &want))
        .respond_with(reply(&cap))
        .expect(1)
        .mount(&server)
        .await;
    client(&server)
        .activity_mark_read(
            "thread_v2-C0000001-1795874867.218769",
            "thread_v2",
            "1797339870.191349",
        )
        .await
        .unwrap();
}

#[test]
fn raw_item_tolerates_missing_and_unknown_fields() {
    let v: Value = serde_json::json!({
        "key": "bot_dm_bundle-D0000001", "feed_ts": "1.0", "new_field": [1],
        "item": {"type": "bot_dm_bundle", "bundle_info": {"payload": {"other": {}}}}
    });
    let r = ActivityRaw::from_json(&v).unwrap();
    assert_eq!(r.kind, "bot_dm_bundle");
    assert!(r.message.is_none() && r.thread.is_none() && r.dm.is_none());
    assert!(ActivityRaw::from_json(&serde_json::json!({"item": {}})).is_none());
}
