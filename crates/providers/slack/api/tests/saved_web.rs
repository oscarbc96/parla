//! Saved items (Later) on the 2026-12-13 web-client captures (fixtures/later-web and
//! reminders-web, docs/providers/slack/web-client/saved.md).

use std::time::Duration;

use serde_json::Value;
use slack_api::{ApiError, ClientConfig, SavedUpdate, SessionCookie, WebClient, XoxcToken};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn capture(dir: &str, name: &str) -> Value {
    let text = std::fs::read_to_string(format!(
        "{}/tests/fixtures/{dir}/{name}",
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

fn form(cap: &Value, name: &str) -> String {
    cap["request"]["body"]["form"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f[0] == name)
        .unwrap_or_else(|| panic!("no form field {name}"))[1]
        .as_str()
        .unwrap()
        .to_string()
}

fn has(req: &Request, name: &str, value: &str) -> bool {
    String::from_utf8_lossy(&req.body).contains(&format!("name=\"{name}\"\r\n\r\n{value}\r\n"))
}

fn lacks(req: &Request, name: &str) -> bool {
    !String::from_utf8_lossy(&req.body).contains(&format!("name=\"{name}\""))
}

#[tokio::test]
async fn saved_list_replays_the_later_capture() {
    let cap = capture("later-web", "0005-saved.list.json");
    let filter = form(&cap, "filter");
    assert_eq!(filter, "todo_with_completed");
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/saved.list"))
        .and(|r: &Request| {
            has(r, "filter", "todo_with_completed")
                && has(r, "limit", "50")
                && lacks(r, "include_tombstones")
                && lacks(r, "cursor")
        })
        .respond_with(reply(&cap))
        .expect(1)
        .mount(&server)
        .await;
    let page = client(&server).saved_list(&filter, None).await.unwrap();
    assert_eq!(page.items.len(), 1);
    let i = &page.items[0];
    assert_eq!(i.channel, "C0000002");
    assert_eq!(i.ts, "1797175347.642239");
    assert_eq!(i.due, Some(1_797_175_502));
    assert!(!i.done && !i.archived);
    assert_eq!(page.next, None);
}

#[tokio::test]
async fn saved_list_reads_completed_and_archived() {
    let mut cap = capture("later-web", "0005-saved.list.json");
    let items = cap["response"]["body"]["json"]["saved_items"][0].clone();
    let mut done = items.clone();
    done["state"] = "completed".into();
    done["todo_state"] = "completed".into();
    let mut arch = items.clone();
    arch["is_archived"] = true.into();
    cap["response"]["body"]["json"]["saved_items"] = Value::Array(vec![done, arch]);
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/saved.list"))
        .and(|r: &Request| has(r, "filter", "saved_with_archived"))
        .respond_with(reply(&cap))
        .expect(1)
        .mount(&server)
        .await;
    let page = client(&server)
        .saved_list("saved_with_archived", None)
        .await
        .unwrap();
    assert!(page.items[0].done && !page.items[0].archived);
    assert!(page.items[1].archived && !page.items[1].done);
}

async fn replay_update(dir: &str, name: &str, update: SavedUpdate) {
    let cap = capture(dir, name);
    let (id, ts) = (form(&cap, "item_id"), form(&cap, "ts"));
    let (due, mark, todo) = (
        form(&cap, "date_due"),
        form(&cap, "mark"),
        form(&cap, "todo_state"),
    );
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/saved.update"))
        .and(move |r: &Request| {
            has(r, "item_type", "message")
                && has(r, "item_id", &id)
                && has(r, "ts", &ts)
                && has(r, "date_due", &due)
                && has(r, "mark", &mark)
                && has(r, "todo_state", &todo)
                && lacks(r, "is_archived")
        })
        .respond_with(reply(&cap))
        .expect(1)
        .mount(&server)
        .await;
    client(&server)
        .saved_update("C0000002", "1797175347.642239", update)
        .await
        .unwrap();
}

#[tokio::test]
async fn saved_update_completes_like_the_web_client() {
    let u = SavedUpdate {
        done: Some(true),
        due: Some(0),
        archived: None,
    };
    replay_update("later-web", "0007-saved.update.json", u).await;
    let u = SavedUpdate {
        done: Some(true),
        due: Some(0),
        archived: None,
    };
    replay_update("reminders-web", "0005-saved.update.json", u).await;
}

#[tokio::test]
async fn saved_update_reopens_and_sets_a_due_date_like_the_web_client() {
    let u = SavedUpdate {
        done: Some(false),
        due: Some(1_797_177_331),
        archived: None,
    };
    replay_update("reminders-web", "0003-saved.update.json", u).await;
}

#[tokio::test]
async fn a_due_only_update_sends_neither_mark_nor_todo_state() {
    let cap = capture("reminders-web", "0003-saved.update.json");
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/saved.update"))
        .and(|r: &Request| {
            has(r, "date_due", "1797177331") && lacks(r, "mark") && lacks(r, "todo_state")
        })
        .respond_with(reply(&cap))
        .expect(1)
        .mount(&server)
        .await;
    client(&server)
        .saved_update(
            "C0000002",
            "1797175347.642239",
            SavedUpdate {
                due: Some(1_797_177_331),
                ..Default::default()
            },
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn an_archive_only_update_is_refused_without_a_request() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/saved.update"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;
    let e = client(&server)
        .saved_update(
            "C0000002",
            "1797175347.642239",
            SavedUpdate {
                archived: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(e, ApiError::Config(_)), "{e:?}");
}
