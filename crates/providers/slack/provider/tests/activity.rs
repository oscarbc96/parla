//! The activity feed through the provider (fixtures `activity` in the api crate,
//! docs/providers/slack/web-client/activity.md).

use std::time::Duration;

use domain::{ActivityKind, ChatProvider};
use settings::{ProviderId, WorkspaceId, WorkspaceKey};
use slack::{SlackProvider, WsOptions};
use slack_api::{ClientConfig, SessionCookie, XoxcToken};
use slack_auth::WorkspaceCredentials;
use slack_realtime::fake_server::FakeServer;
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

/// The response body of a captured frame.
fn captured(name: &str) -> String {
    let raw = std::fs::read_to_string(format!(
        "{}/../api/tests/fixtures/activity/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    v["response"]["body"]["json"].to_string()
}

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
    let ws = FakeServer::start(vec![]).await;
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

#[tokio::test]
async fn the_capabilities_say_there_is_an_activity_feed() {
    let server = MockServer::start().await;
    let (p, _ws) = provider(&server).await;
    assert!(p.capabilities().activity);
}

#[tokio::test]
async fn activity_maps_the_captured_feed_in_order() {
    let server = MockServer::start().await;
    let (p, _ws) = provider(&server).await;
    Mock::given(method("POST"))
        .and(path("/api/activity.feed"))
        .respond_with(json(captured("activity-feed-all.json")))
        .expect(1)
        .mount(&server)
        .await;
    let page = p.activity(None).await.unwrap();
    assert!(page.next.is_none());
    let kinds: Vec<ActivityKind> = page.items.iter().map(|i| i.kind).collect();
    assert_eq!(
        kinds,
        [
            ActivityKind::Reaction,
            ActivityKind::Thread,
            ActivityKind::Thread,
            ActivityKind::Mention,
            ActivityKind::Mention,
            ActivityKind::Invite,
            ActivityKind::DirectMessage,
        ]
    );
    assert_eq!(&*page.items[1].key, "thread_v2-C0000001-1795874867.218769");
    assert!(page.items[1].unread && page.items[1].count == 1);
    assert!(!page.items[6].unread);
}

#[tokio::test]
async fn marking_an_item_read_sends_its_type_key_and_feed_time() {
    let server = MockServer::start().await;
    let (p, _ws) = provider(&server).await;
    Mock::given(method("POST"))
        .and(path("/api/activity.feed"))
        .respond_with(json(captured("activity-feed-all.json")))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/activity.markRead"))
        .and(Field("key", "thread_v2-C0000001-1795874867.218769"))
        .and(Field("type", "thread_v2"))
        .and(Field("feed_ts", "1797339870.191349"))
        .respond_with(json(captured("activity-markRead.json")))
        .expect(1)
        .mount(&server)
        .await;
    let page = p.activity(None).await.unwrap();
    p.mark_activity_read(&page.items[1]).await.unwrap();
}
