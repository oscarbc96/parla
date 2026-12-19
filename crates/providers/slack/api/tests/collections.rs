//! Pins, bookmarks, saved items, the Threads inbox and single-message fetch
//! (bookmarks follow the 2026-12-13 capture, docs/providers/slack/web-client/bookmarks.md;
//! the rest are synthetic fixtures, the endpoints unverified, see
//! docs/providers/slack/web-client/messages.md).

use std::time::Duration;

use slack_api::{ApiError, ClientConfig, SessionCookie, WebClient, XoxcToken};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn fixture(dir: &str, name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/{dir}/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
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

fn json(body: String) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body, "application/json")
}

fn has(req: &Request, name: &str, value: &str) -> bool {
    String::from_utf8_lossy(&req.body).contains(&format!("name=\"{name}\"\r\n\r\n{value}\r\n"))
}

fn lacks(req: &Request, name: &str) -> bool {
    !String::from_utf8_lossy(&req.body).contains(&format!("name=\"{name}\""))
}

#[tokio::test]
async fn pins_list_add_remove() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/pins.list"))
        .and(|r: &Request| has(r, "channel", "C0000001"))
        .respond_with(json(fixture("pins", "list.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/pins.add"))
        .and(|r: &Request| {
            has(r, "channel", "C0000001") && has(r, "timestamp", "1800000000.000100")
        })
        .respond_with(json(fixture("pins", "ok.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/pins.remove"))
        .and(|r: &Request| {
            has(r, "channel", "C0000001") && has(r, "timestamp", "1800000000.000100")
        })
        .respond_with(json(fixture("pins", "ok.json")))
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server);
    let pins = c.pins_list("C0000001").await.unwrap();
    assert_eq!(pins.len(), 2, "the file pin is skipped");
    assert_eq!(pins[0].ts, "1800000000.000100");
    assert_eq!(pins[0].by.as_deref(), Some("U0000002"));
    assert_eq!(pins[0].at, 1_800_000_100);
    assert_eq!(pins[1].by, None, "no created_by");
    c.pins_add("C0000001", "1800000000.000100").await.unwrap();
    c.pins_remove("C0000001", "1800000000.000100")
        .await
        .unwrap();
}

#[tokio::test]
async fn pin_errors_keep_their_code() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/pins.add"))
        .respond_with(json(fixture("pins", "already_pinned.json")))
        .mount(&server)
        .await;
    match client(&server).pins_add("C0000001", "1.2").await {
        Err(ApiError::Slack { error, .. }) => assert_eq!(error, "already_pinned"),
        other => panic!("{other:?}"),
    }
}

/// The response body of a captured exchange (fixtures/bookmarks-web).
fn captured(name: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(&fixture("bookmarks-web", name)).unwrap();
    v["response"]["body"]["json"].to_string()
}

#[tokio::test]
async fn bookmarks_list_add_edit_remove() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/bookmarks.list"))
        .and(|r: &Request| {
            has(r, "channel", "C0000001")
                && has(r, "include_folders", "true")
                && has(r, "include_legacy_workflows", "true")
                && has(r, "_x_reason", "bookmarks-store/conditional-fetching")
        })
        .respond_with(json(fixture("bookmarks", "list.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/bookmarks.add"))
        .and(|r: &Request| {
            has(r, "channel", "C0000002")
                && has(r, "title", "lorem ipsum")
                && has(r, "link", "https://example.com")
                && has(r, "type", "link")
                && has(r, "_x_reason", "bookmarks-add-api")
        })
        .respond_with(json(captured("0006-bookmarks.add.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/bookmarks.edit"))
        .and(|r: &Request| {
            has(r, "channel", "C0000002")
                && has(r, "bookmark", "Bk0CS8R5RAMA")
                && has(r, "title", "lorem ipsum")
                && has(r, "link", "https://example.com")
                && has(r, "_x_reason", "bookmarks-edit-api")
        })
        .respond_with(json(captured("0008-bookmarks.edit.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/bookmarks.remove"))
        .and(|r: &Request| {
            has(r, "channel", "C0000002")
                && has(r, "bookmark", "Bk0CS8R5RAMA")
                && has(r, "_x_reason", "bookmarks-remove-api")
        })
        .respond_with(json(captured("0009-bookmarks.remove.json")))
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server);
    let list = c.bookmarks_list("C0000001").await.unwrap();
    let ids: Vec<_> = list.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(
        ids,
        ["Bk0000001", "Bk0000002", "Bk0000011", "Bk0000013"],
        "links only (also inside a folder, and untyped); folders, canvases and no id skipped"
    );
    assert_eq!(list[0].title, "Runbook");
    assert_eq!(list[0].link, "https://example.com/runbook");
    assert_eq!(list[0].emoji.as_deref(), Some(":book:"));
    assert_eq!(list[1].emoji, None);
    let b = c
        .bookmarks_add("C0000002", "lorem ipsum", "https://example.com")
        .await
        .unwrap();
    assert_eq!(b.id, "Bk0CS8R5RAMA");
    assert_eq!(b.channel, "C0000002");
    let e = c
        .bookmarks_edit(
            "C0000002",
            "Bk0CS8R5RAMA",
            "lorem ipsum",
            "https://example.com",
        )
        .await
        .unwrap();
    assert_eq!(e.id, "Bk0CS8R5RAMA");
    assert_eq!(e.title, "lorem ipsum");
    c.bookmarks_remove("C0000002", "Bk0CS8R5RAMA")
        .await
        .unwrap();
}

#[tokio::test]
async fn bookmark_edit_without_bookmark_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/bookmarks.edit"))
        .respond_with(json(fixture("bookmarks", "add_no_bookmark.json")))
        .mount(&server)
        .await;
    match client(&server)
        .bookmarks_edit("C0000001", "Bk1", "x", "https://example.com")
        .await
    {
        Err(ApiError::Slack { error, .. }) => assert_eq!(error, "no_bookmark_in_response"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn bookmark_add_without_bookmark_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/bookmarks.add"))
        .respond_with(json(fixture("bookmarks", "add_no_bookmark.json")))
        .mount(&server)
        .await;
    assert!(
        client(&server)
            .bookmarks_add("C0000001", "x", "https://example.com")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn saved_list_pages_and_toggles() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/saved.list"))
        .and(|r: &Request| lacks(r, "cursor"))
        .respond_with(json(fixture("saved", "list_p1.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/saved.list"))
        .and(|r: &Request| has(r, "cursor", "c2"))
        .respond_with(json(fixture("saved", "list_p2.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/saved.add"))
        .and(|r: &Request| {
            has(r, "item_type", "message")
                && has(r, "item_id", "C0000001")
                && has(r, "ts", "1800000000.000100")
        })
        .respond_with(json(fixture("saved", "ok.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/saved.delete"))
        .and(|r: &Request| {
            has(r, "item_type", "message")
                && has(r, "item_id", "C0000001")
                && has(r, "ts", "1800000000.000100")
        })
        .respond_with(json(fixture("saved", "ok.json")))
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server);
    let p1 = c.saved_list("todo_with_completed", None).await.unwrap();
    assert_eq!(p1.next.as_deref(), Some("c2"));
    assert_eq!(p1.items.len(), 2, "the file item is skipped");
    assert_eq!(p1.items[0].channel, "C0000001");
    assert_eq!(p1.items[0].ts, "1800000000.000100");
    assert_eq!(p1.items[0].saved_at, 1_800_000_200);
    assert_eq!(p1.items[0].due, None, "0 means no due date");
    assert!(!p1.items[0].done && !p1.items[0].archived);
    assert_eq!(p1.items[1].due, Some(1_800_009_999));
    assert!(p1.items[1].done);
    let p2 = c
        .saved_list("todo_with_completed", Some("c2"))
        .await
        .unwrap();
    assert_eq!(p2.next, None, "an empty cursor is the last page");
    assert_eq!(p2.items.len(), 1);
    assert_eq!(p2.items[0].due, None, "null due");
    c.saved_add("C0000001", "1800000000.000100").await.unwrap();
    c.saved_remove("C0000001", "1800000000.000100")
        .await
        .unwrap();
}

#[tokio::test]
async fn inbox_lists_timestamps_and_hydrates_only_unread_threads() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/subscriptions.thread.getTimestamps"))
        .and(|r: &Request| {
            lacks(r, "cursor")
                && has(r, "mode", "all_subscriptions")
                && has(r, "limit", "20")
                && has(r, "priority_mode", "all")
                && has(r, "fetch_threads_state", "false")
        })
        .respond_with(json(fixture("inbox", "timestamps_unread.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/subscriptions.thread.getTimestamps"))
        .and(|r: &Request| has(r, "cursor", "t1"))
        .respond_with(json(fixture("inbox", "timestamps_paged.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/conversations.replies"))
        .and(|r: &Request| {
            has(r, "channel", "D0000003")
                && has(r, "ts", "1797015690.872359")
                && has(r, "latest", "1797015730.825599")
                && has(r, "inclusive", "true")
                && has(r, "limit", "50")
                && has(r, "cached_latest_updates", "{}")
        })
        .respond_with(json(fixture("inbox", "replies_unread.json")))
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server);
    let p = c.inbox_list(None).await.unwrap();
    assert_eq!(p.next, None, "an empty cursor is the last page");
    assert_eq!(p.threads.len(), 3);
    assert_eq!(p.threads[0].channel, "C0000002");
    assert_eq!(p.threads[0].root_ts, "1797175347.642239");
    assert!(p.threads[0].unread_replies.is_empty());
    let t = &p.threads[2];
    assert_eq!(t.latest, "1797015730.825599");
    assert_eq!(
        t.unread_replies.len(),
        3,
        "replies newer than last_read, not the root"
    );
    assert!(t.unread_replies[1].text.contains("<@U0000001>"));
    let paged = c.inbox_list(Some("t1")).await.unwrap();
    assert_eq!(paged.next.as_deref(), Some("t2"));
    assert_eq!(
        paged.threads.len(),
        3,
        "a subscription without a channel is skipped"
    );
}

#[tokio::test]
async fn inbox_drops_a_thread_that_is_gone_and_propagates_other_errors() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/subscriptions.thread.getTimestamps"))
        .respond_with(json(fixture("inbox", "timestamps_unread.json")))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/conversations.replies"))
        .respond_with(json(fixture("messages", "not_found.json")))
        .mount(&server)
        .await;
    let p = client(&server).inbox_list(None).await.unwrap();
    assert_eq!(
        p.threads.len(),
        2,
        "the hydration that failed thread_not_found is dropped"
    );

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/subscriptions.thread.getTimestamps"))
        .respond_with(json(fixture("inbox", "timestamps_unread.json")))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/conversations.replies"))
        .respond_with(json(r#"{"ok":false,"error":"internal_error"}"#.into()))
        .mount(&server)
        .await;
    assert!(client(&server).inbox_list(None).await.is_err());
}

#[tokio::test]
async fn message_get_root_and_reply() {
    let server = MockServer::start().await;
    // A root: history with latest=ts, inclusive, limit=1 answers it.
    Mock::given(method("POST"))
        .and(path("/api/conversations.history"))
        .and(|r: &Request| {
            has(r, "latest", "1800000000.000100")
                && has(r, "inclusive", "true")
                && has(r, "limit", "1")
        })
        .respond_with(json(fixture("messages", "root.json")))
        .expect(1)
        .mount(&server)
        .await;
    // A reply is not in history: the newest older root comes back, then replies answers.
    Mock::given(method("POST"))
        .and(path("/api/conversations.history"))
        .and(|r: &Request| has(r, "latest", "1800000050.000100"))
        .respond_with(json(fixture("messages", "older_instead.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/conversations.replies"))
        .and(|r: &Request| has(r, "ts", "1800000050.000100") && has(r, "limit", "1"))
        .respond_with(json(fixture("messages", "reply.json")))
        .expect(1)
        .mount(&server)
        .await;
    // Gone: history is empty and replies has no such thread.
    Mock::given(method("POST"))
        .and(path("/api/conversations.history"))
        .and(|r: &Request| has(r, "latest", "1700000000.000100"))
        .respond_with(json(fixture("messages", "empty.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/conversations.replies"))
        .and(|r: &Request| has(r, "ts", "1700000000.000100"))
        .respond_with(json(fixture("messages", "not_found.json")))
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server);
    let root = c
        .message_get("C0000001", "1800000000.000100")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(root.text, "an old message");
    let reply = c
        .message_get("C0000001", "1800000050.000100")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply.text, "a reply");
    assert_eq!(reply.thread_ts.as_deref(), Some("1800000000.000100"));
    assert!(
        c.message_get("C0000001", "1700000000.000100")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn message_get_maps_channel_not_found_from_history() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/conversations.history"))
        .respond_with(json(
            r#"{"ok":false,"error":"channel_not_found"}"#.to_string(),
        ))
        .expect(1)
        .mount(&server)
        .await;
    assert!(
        client(&server)
            .message_get("C0000001", "1700000000.000100")
            .await
            .unwrap()
            .is_none()
    );
}
