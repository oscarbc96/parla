//! Reminders through the provider: Slack keeps them as Later items with a due date (captured
//! fixtures `reminders-web` and `later-web`, docs/providers/slack/web-client/saved.md).

use std::sync::Arc;
use std::time::Duration;

use domain::{
    ChatProvider, ConversationId, Due, MessageId, MessageTs, ProviderError, ReminderId, UserId,
};
use settings::{ProviderId, WorkspaceId, WorkspaceKey};
use slack::{SlackProvider, WsOptions};
use slack_api::{ClientConfig, SessionCookie, XoxcToken};
use slack_auth::WorkspaceCredentials;
use slack_realtime::fake_server::FakeServer;
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

/// The response body of a captured frame.
fn captured(dir: &str, name: &str) -> String {
    let raw = std::fs::read_to_string(format!(
        "{}/../api/tests/fixtures/{dir}/{name}",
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

fn rid(s: &str) -> ReminderId {
    ReminderId(Arc::from(s))
}

fn due(at: i64) -> Due {
    Due {
        at,
        recurring: false,
        interval_secs: 0,
    }
}

const LIST: &str = r#"{"ok":true,"response_metadata":{"next_cursor":""},"saved_items":[
  {"item_type":"reminder","item_id":"Sa1","state":"in_progress","todo_state":"to_do","date_due":1800000100,"is_archived":false,
   "description":[{"type":"rich_text","elements":[{"type":"rich_text_section","elements":[{"type":"text","text":"stretch"}]}]}]},
  {"item_type":"reminder","item_id":"Sa2","state":"completed","todo_state":"completed","date_due":0,"is_archived":false,
   "description":[{"type":"rich_text","elements":[{"type":"rich_text_section","elements":[{"type":"text","text":"done one"}]}]}]},
  {"item_type":"reminder","item_id":"Sa3","state":"in_progress","todo_state":"to_do","date_due":1800000300,"is_archived":true},
  {"item_type":"message","item_id":"C0000002","ts":"1.5","state":"in_progress","todo_state":"to_do","date_due":1800000200,"is_archived":false},
  {"item_type":"message","item_id":"C0000003","ts":"2.5","state":"in_progress","todo_state":"to_do","date_due":0,"is_archived":false},
  {"item_type":"message","item_id":"C0000004","ts":"3.5","state":"completed","todo_state":"completed","date_due":0,"is_archived":false,"date_completed":5},
  {"item_type":"reminder","item_id":"","state":"in_progress","todo_state":"to_do","date_due":9}
]}"#;

#[tokio::test]
async fn capabilities_turn_reminders_on() {
    let server = MockServer::start().await;
    let (p, _ws) = provider(&server).await;
    let c = p.capabilities();
    assert!(c.reminders && c.reminder_snooze && c.message_reminders);
}

#[tokio::test]
async fn list_keeps_reminders_and_dated_messages() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/saved.list"))
        .and(Field("filter", "todo_with_completed"))
        .respond_with(json(LIST.to_string()))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    let all = p.reminders().await.unwrap();
    let ids: Vec<&str> = all.iter().map(|r| &*r.id.0).collect();
    assert_eq!(
        ids,
        ["reminder:Sa1", "reminder:Sa2", "message:C0000002:1.5"]
    );
    assert_eq!(&*all[0].text, "stretch");
    assert_eq!(all[0].due, Some(1_800_000_100));
    assert!(!all[0].completed && !all[0].recurring && all[0].link.is_none());
    assert_eq!(&*all[0].for_user.0, "U0000001");
    assert!(all[1].completed);
    assert_eq!(all[1].due, None, "a completed item has no date");
    let m = &all[2];
    assert_eq!(&*m.text, "");
    let link = m.link.as_ref().unwrap();
    assert_eq!(&*link.message.conversation.0, "C0000002");
    assert_eq!(&*link.message.ts.0, "1.5");
    assert!(link.author.is_none() && link.excerpt.is_empty());
}

#[tokio::test]
async fn list_follows_the_cursor() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/saved.list"))
        .and(Field("cursor", "c2"))
        .respond_with(json(captured("reminders-web", "0004-saved.list.json")))
        .expect(1)
        .mount(&server)
        .await;
    let first = LIST.replace(r#""next_cursor":"""#, r#""next_cursor":"c2""#);
    Mock::given(method("POST"))
        .and(path("/api/saved.list"))
        .respond_with(json(first))
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    let all = p.reminders().await.unwrap();
    assert_eq!(all.len(), 4);
    assert_eq!(&*all[3].id.0, "message:C0000002:1797175347.642239");
}

#[tokio::test]
async fn add_sends_a_reminder_item_with_a_fresh_client_id() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/saved.add"))
        .and(Field("item_type", "reminder"))
        .and(Field("description", "lorem ipsum"))
        .and(Field("date_due", "1797179154"))
        .respond_with(json(captured("reminders-web", "0006-saved.add.json")))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    let r = p
        .add_reminder("lorem ipsum", "in 1 hour", Some(&due(1_797_179_154)), None)
        .await
        .unwrap();
    assert_eq!(&*r.id.0, "reminder:Sa0CRZRH7ZLM");
    assert_eq!(&*r.text, "lorem ipsum");
    assert_eq!(r.due, Some(1_797_179_154));
    assert_eq!(&*r.for_user.0, "U0000001");
    // Startup sends its own requests in the background, so the add need not be the first.
    let requests = server.received_requests().await.unwrap();
    let add = requests
        .iter()
        .find(|r| r.url.path() == "/api/saved.add")
        .unwrap();
    let body = String::from_utf8_lossy(&add.body).into_owned();
    let id = body
        .split("name=\"client_id\"\r\n\r\n")
        .nth(1)
        .and_then(|r| r.split("\r\n").next())
        .unwrap()
        .to_string();
    assert_eq!(id.len(), 36, "a uuid: {id}");
}

#[tokio::test]
async fn add_refuses_what_slack_later_cannot_keep() {
    let server = MockServer::start().await;
    let (p, _ws) = provider(&server).await;
    let me = UserId(Arc::from("U0000001"));
    let other = UserId(Arc::from("U0000002"));
    let rec = Due {
        at: 1,
        recurring: true,
        interval_secs: 60,
    };
    assert!(matches!(
        p.add_reminder("x", "soonish", None, None).await,
        Err(ProviderError::Other(_))
    ));
    assert!(matches!(
        p.add_reminder("x", "every day", Some(&rec), None).await,
        Err(ProviderError::NotAllowed(_))
    ));
    assert!(matches!(
        p.add_reminder("x", "in 1 hour", Some(&due(5)), Some(&other))
            .await,
        Err(ProviderError::NotAllowed(_))
    ));
    // Reminding oneself explicitly is fine and sends nothing here (no mock): it fails on
    // transport, not on the refusal.
    assert!(!matches!(
        p.add_reminder("x", "in 1 hour", Some(&due(5)), Some(&me))
            .await,
        Err(ProviderError::NotAllowed(_))
    ));
}

#[tokio::test]
async fn remind_message_saves_it_with_a_due_date() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/saved.add"))
        .and(Field("item_type", "message"))
        .and(Field("item_id", "C0000002"))
        .and(Field("ts", "1797175347.642239"))
        .and(Field("date_due", "1797175502"))
        .and(Field("todo_state", "to_do"))
        .respond_with(json(captured("later-web", "0001-saved.add.json")))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    let id = MessageId {
        conversation: ConversationId(Arc::from("C0000002")),
        ts: MessageTs(Arc::from("1797175347.642239")),
    };
    let r = p.remind_message(&id, 1_797_175_502).await.unwrap();
    assert_eq!(&*r.id.0, "message:C0000002:1797175347.642239");
    assert_eq!(r.due, Some(1_797_175_502));
    assert_eq!(r.link.unwrap().message, id);
}

#[tokio::test]
async fn remind_message_already_saved_sets_the_date_instead() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/saved.add"))
        .respond_with(json(r#"{"ok":false,"error":"already_saved"}"#.into()))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/saved.update"))
        .and(Field("date_due", "1797177331"))
        .and(Field("mark", "uncompleted"))
        .and(Field("todo_state", "to_do"))
        .respond_with(json(captured("reminders-web", "0003-saved.update.json")))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    let id = MessageId {
        conversation: ConversationId(Arc::from("C0000002")),
        ts: MessageTs(Arc::from("1797175347.642239")),
    };
    let r = p.remind_message(&id, 1_797_177_331).await.unwrap();
    assert_eq!(r.due, Some(1_797_177_331));
}

#[tokio::test]
async fn remind_message_does_not_retry_other_errors_as_an_update() {
    for error in ["channel_not_found", "not_authed", "ratelimited_by_slack"] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/saved.add"))
            .respond_with(json(format!(r#"{{"ok":false,"error":"{error}"}}"#)))
            .expect(1)
            .mount(&server)
            .await;
        // No second write: the update must never be sent.
        Mock::given(method("POST"))
            .and(path("/api/saved.update"))
            .respond_with(json(captured("reminders-web", "0003-saved.update.json")))
            .expect(0)
            .mount(&server)
            .await;
        let (p, _ws) = provider(&server).await;
        let id = MessageId {
            conversation: ConversationId(Arc::from("C0000002")),
            ts: MessageTs(Arc::from("1797175347.642239")),
        };
        assert!(
            p.remind_message(&id, 1_797_177_331).await.is_err(),
            "{error}"
        );
        server.verify().await;
    }
}

#[tokio::test]
async fn complete_snooze_and_delete_send_saved_updates() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/saved.update"))
        .and(Field("item_type", "reminder"))
        .and(Field("item_id", "Sa0CRZRH7ZLM"))
        .and(Field("mark", "completed"))
        .respond_with(json(captured("reminders-web", "0007-saved.update.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/saved.update"))
        .and(Field("item_type", "message"))
        .and(Field("mark", "completed"))
        .respond_with(json(captured("reminders-web", "0005-saved.update.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/saved.update"))
        .and(Field("item_type", "reminder"))
        .and(Field("date_due", "1800000000"))
        .and(Field("mark", "uncompleted"))
        .respond_with(json(captured("reminders-web", "0003-saved.update.json")))
        .expect(1)
        .mount(&server)
        .await;
    // A message reminder is deleted by dropping its date: it stays in Later.
    Mock::given(method("POST"))
        .and(path("/api/saved.update"))
        .and(Field("item_type", "message"))
        .and(Field("date_due", "0"))
        .and(Field("mark", "uncompleted"))
        .respond_with(json(captured("reminders-web", "0003-saved.update.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/saved.delete"))
        .and(Field("item_type", "reminder"))
        .and(Field("item_id", "Sa1"))
        .respond_with(json(r#"{"ok":true}"#.into()))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    p.complete_reminder(&rid("reminder:Sa0CRZRH7ZLM"))
        .await
        .unwrap();
    p.complete_reminder(&rid("message:C0000002:1797175347.642239"))
        .await
        .unwrap();
    p.snooze_reminder(&rid("reminder:Sa0CRZRH7ZLM"), 1_800_000_000)
        .await
        .unwrap();
    p.delete_reminder(&rid("message:C0000002:1797175347.642239"))
        .await
        .unwrap();
    p.delete_reminder(&rid("reminder:Sa1")).await.unwrap();
}

#[tokio::test]
async fn gone_and_unknown_ids_are_not_allowed() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/saved.delete"))
        .respond_with(json(r#"{"ok":false,"error":"not_found"}"#.into()))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/saved.update"))
        .respond_with(json(r#"{"ok":false,"error":"not_found"}"#.into()))
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    assert!(matches!(
        p.delete_reminder(&rid("reminder:Sa9")).await,
        Err(ProviderError::NotAllowed(e)) if e == "not_found"
    ));
    assert!(matches!(
        p.complete_reminder(&rid("reminder:Sa9")).await,
        Err(ProviderError::NotAllowed(e)) if e == "not_found"
    ));
    assert!(matches!(
        p.snooze_reminder(&rid("message:C1:1.5"), 5).await,
        Err(ProviderError::NotAllowed(e)) if e == "not_found"
    ));
    for bad in ["Rm0000001", "reminder:", "message:C1", "message::1.5"] {
        assert!(
            matches!(
                p.complete_reminder(&rid(bad)).await,
                Err(ProviderError::NotAllowed(_))
            ),
            "{bad}"
        );
    }
}

#[test]
fn later_item_frames_mean_the_reminders_and_the_later_list_changed() {
    use domain::ProviderEvent;
    let raw = std::fs::read_to_string(format!(
        "{}/../realtime/tests/fixtures/reminders-web/ws-0013-saved_added.json",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let ev = slack_realtime::event::parse_frame(&v["data"]["json"].to_string()).unwrap();
    assert!(matches!(
        slack::map_events_as(ev, None).as_slice(),
        [ProviderEvent::RemindersChanged, ProviderEvent::SavedChanged]
    ));
}
