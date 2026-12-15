//! Drafts through the provider: the neutral calls reach the right Slack
//! methods with the ids the provider remembers, and draft frames map to
//! neutral changes (2026-12-15 capture, fixtures under the api and realtime
//! crates).

use std::sync::Arc;
use std::time::Duration;

use domain::{ChatProvider, ConversationId, DraftKey, MessageTs, ProviderEvent};
use futures::StreamExt;
use settings::{ProviderId, WorkspaceId, WorkspaceKey};
use slack::{SlackProvider, WsOptions};
use slack_api::{ClientConfig, SessionCookie, XoxcToken};
use slack_auth::WorkspaceCredentials;
use slack_realtime::fake_server::{FakeServer, Script, Step};
use tokio::sync::Notify;
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

fn api_fixture(name: &str) -> serde_json::Value {
    let t = std::fs::read_to_string(format!(
        "{}/../api/tests/fixtures/drafts/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&t).unwrap();
    v["response"]["body"]["json"].clone()
}

fn frame(name: &str) -> String {
    let t = std::fs::read_to_string(format!(
        "{}/../realtime/tests/fixtures/drafts/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&t).unwrap();
    v["data"]["json"].to_string()
}

fn json(body: String) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body, "application/json")
}

struct Field(&'static str, &'static str);

impl Match for Field {
    fn matches(&self, r: &Request) -> bool {
        // JSON values compare as JSON: key order depends on serde_json features.
        let body = String::from_utf8_lossy(&r.body);
        let head = format!("name=\"{}\"\r\n\r\n", self.0);
        let Some(start) = body.find(&head).map(|i| i + head.len()) else {
            return false;
        };
        let Some(len) = body[start..].find("\r\n") else {
            return false;
        };
        let got = &body[start..start + len];
        match (
            serde_json::from_str::<serde_json::Value>(got),
            serde_json::from_str::<serde_json::Value>(self.1),
        ) {
            (Ok(a), Ok(b)) => a == b,
            _ => got == self.1,
        }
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

/// The provider, its fake socket and the gate that releases `frames`: they
/// are sent once the test calls `notify_one`, so no sleep guesses the timing.
async fn provider(
    server: &MockServer,
    frames: Vec<String>,
) -> (SlackProvider, FakeServer, Arc<Notify>) {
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
    let gate = Arc::new(Notify::new());
    let ws = FakeServer::start(vec![Script {
        steps: std::iter::once(Step::Send(r#"{"type":"hello"}"#.into()))
            .chain(std::iter::once(Step::Wait(gate.clone())))
            .chain(frames.into_iter().map(Step::Send))
            .chain(std::iter::once(Step::Sleep(Duration::from_millis(500))))
            .collect(),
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
    (p, ws, gate)
}

fn key(c: &str, thread: Option<&str>) -> DraftKey {
    DraftKey {
        conversation: ConversationId(Arc::from(c)),
        thread: thread.map(|t| MessageTs(Arc::from(t))),
    }
}

async fn mount(server: &MockServer, m: &str, fields: Vec<Field>, body: String, times: u64) {
    let mut mock = Mock::given(method("POST")).and(path(format!("/api/{m}")));
    for f in fields {
        mock = mock.and(f);
    }
    mock.respond_with(json(body))
        .expect(times)
        .mount(server)
        .await;
}

/// The (empty) list a first write reads before it creates or deletes.
async fn mount_empty_list(server: &MockServer) {
    mount(
        server,
        "drafts.list",
        vec![],
        r#"{"ok":true,"drafts":[]}"#.into(),
        1,
    )
    .await;
}

#[tokio::test]
async fn slack_syncs_drafts() {
    let server = MockServer::start().await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    assert!(p.capabilities().drafts_sync);
}

#[tokio::test]
async fn the_list_gives_each_draft_as_wire_text_with_its_key() {
    let server = MockServer::start().await;
    mount(
        &server,
        "drafts.list",
        vec![],
        api_fixture("0011-drafts.list.json").to_string(),
        1,
    )
    .await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    let mut got = p.drafts().await.unwrap();
    // Both were saved in the same second: order by the thread, not the time.
    got.sort_by_key(|d| d.key.thread.is_some());
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].key, key("C0000002", None));
    assert_eq!(&*got[0].text, "lorem ipsum");
    assert_eq!(got[0].updated, 1797302950);
    assert_eq!(got[1].key, key("C0000002", Some("1797175347.642239")));
    assert_eq!(&*got[1].text, "lorem ipsum dolor");
}

#[tokio::test]
async fn drafts_that_are_scheduled_sent_or_multi_destination_are_left_out() {
    let server = MockServer::start().await;
    let mut list = api_fixture("0011-drafts.list.json");
    let base = list["drafts"][1].clone();
    let with = |f: &dyn Fn(&mut serde_json::Value)| {
        let mut d = base.clone();
        f(&mut d);
        d
    };
    list["drafts"] = serde_json::json!([
        with(&|d| d["date_scheduled"] = 1797400000.into()),
        with(&|d| d["is_sent"] = true.into()),
        with(&|d| d["is_deleted"] = true.into()),
        with(&|d| {
            let dest = d["destinations"][0].clone();
            d["destinations"] = serde_json::json!([dest.clone(), dest]);
        }),
        with(&|d| d["destinations"] = serde_json::json!([])),
        with(&|d| d["id"] = "Dr0000009".into()),
    ]);
    mount(&server, "drafts.list", vec![], list.to_string(), 1).await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    let got = p.drafts().await.unwrap();
    assert_eq!(got.len(), 1);
}

#[tokio::test]
async fn a_first_save_creates_then_updates_then_deletes_with_the_remembered_id() {
    let server = MockServer::start().await;
    mount_empty_list(&server).await;
    let k = key("C0000002", None);
    mount(
        &server,
        "drafts.create",
        vec![
            Field("destinations", r#"[{"channel_id":"C0000002"}]"#),
            Field("is_from_composer", "false"),
        ],
        api_fixture("0001-drafts.create.json").to_string(),
        1,
    )
    .await;
    mount(
        &server,
        "drafts.update",
        vec![
            Field("draft_id", "Dr0000001"),
            Field("client_last_updated_ts", "1797302652000"),
        ],
        api_fixture("0002-drafts.update.json").to_string(),
        1,
    )
    .await;
    mount(
        &server,
        "drafts.delete",
        vec![
            Field("draft_id", "Dr0000001"),
            Field("client_last_updated_ts", "1797302700000"),
            Field("skip_file_deletion", "true"),
        ],
        r#"{"ok":true}"#.into(),
        1,
    )
    .await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    p.put_draft(&k, Some("lorem ipsum dolor"), 1797302633)
        .await
        .unwrap();
    p.put_draft(&k, Some("lorem ipsum dolor sit"), 1797302652)
        .await
        .unwrap();
    p.put_draft(&k, None, 1797302700).await.unwrap();
    // Nothing is left to delete: no further call (the delete mock expects one).
    p.put_draft(&k, None, 1797302800).await.unwrap();
}

#[tokio::test]
async fn a_thread_draft_names_its_parent_and_no_broadcast() {
    let server = MockServer::start().await;
    mount_empty_list(&server).await;
    mount(
        &server,
        "drafts.create",
        vec![Field(
            "destinations",
            r#"[{"broadcast":false,"channel_id":"C0000002","thread_ts":"1797175347.642239"}]"#,
        )],
        api_fixture("0004-drafts.create.json").to_string(),
        1,
    )
    .await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    p.put_draft(
        &key("C0000002", Some("1797175347.642239")),
        Some("lorem ipsum"),
        1,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn text_with_a_date_token_is_sent_as_one_plain_block() {
    let server = MockServer::start().await;
    mount_empty_list(&server).await;
    mount(
        &server,
        "drafts.create",
        vec![Field(
            "blocks",
            r#"[{"elements":[{"elements":[{"text":"at <!date^1^{date}|x>","type":"text"}],"type":"rich_text_section"}],"type":"rich_text"}]"#,
        )],
        api_fixture("0001-drafts.create.json").to_string(),
        1,
    )
    .await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    p.put_draft(&key("C0000002", None), Some("at <!date^1^{date}|x>"), 1)
        .await
        .unwrap();
}

#[tokio::test]
async fn an_update_of_a_draft_gone_from_the_server_creates_a_new_one() {
    let server = MockServer::start().await;
    mount(
        &server,
        "drafts.list",
        vec![],
        api_fixture("0011-drafts.list.json").to_string(),
        1,
    )
    .await;
    mount(
        &server,
        "drafts.update",
        vec![Field("draft_id", "Dr0000004")],
        r#"{"ok":false,"error":"draft_not_found"}"#.into(),
        1,
    )
    .await;
    mount(
        &server,
        "drafts.create",
        vec![],
        api_fixture("0001-drafts.create.json").to_string(),
        1,
    )
    .await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    p.drafts().await.unwrap();
    p.put_draft(&key("C0000002", None), Some("again"), 5)
        .await
        .unwrap();
}

#[tokio::test]
async fn deleting_a_draft_already_gone_is_success() {
    let server = MockServer::start().await;
    mount(
        &server,
        "drafts.list",
        vec![],
        api_fixture("0011-drafts.list.json").to_string(),
        1,
    )
    .await;
    mount(
        &server,
        "drafts.delete",
        vec![],
        r#"{"ok":false,"error":"draft_not_found"}"#.into(),
        1,
    )
    .await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    p.drafts().await.unwrap();
    p.put_draft(&key("C0000002", None), None, 5).await.unwrap();
}

#[tokio::test]
async fn a_failed_write_is_an_error() {
    let server = MockServer::start().await;
    mount_empty_list(&server).await;
    mount(
        &server,
        "drafts.create",
        vec![],
        r#"{"ok":false,"error":"invalid_draft"}"#.into(),
        1,
    )
    .await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    assert!(
        p.put_draft(&key("C0000002", None), Some("x"), 5)
            .await
            .is_err()
    );
}

async fn next_draft(
    ev: &mut futures::stream::BoxStream<'static, ProviderEvent>,
) -> (DraftKey, Option<String>, i64) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(ProviderEvent::DraftChanged { key, text, updated }) = ev.next().await {
                return (key, text.map(|t| t.to_string()), updated);
            }
        }
    })
    .await
    .expect("a draft change")
}

#[tokio::test]
async fn frames_become_draft_changes_and_delete_and_send_resolve_through_the_id_map() {
    let server = MockServer::start().await;
    let (p, _ws, gate) = provider(
        &server,
        vec![
            frame("ws-0001-draft_create.json"),
            frame("ws-0004-draft_create.json"),
            frame("ws-0002-draft_update.json"),
            frame("ws-0003-draft_delete.json"),
            frame("ws-0005-draft_send.json"),
        ],
    )
    .await;
    let mut ev = p.events();
    gate.notify_one();
    let (k, t, u) = next_draft(&mut ev).await;
    assert_eq!(k, key("C0000002", None));
    assert_eq!(t.as_deref(), Some("lorem ipsum dolor"));
    assert_eq!(u, 1797302633);
    let (k, t, _) = next_draft(&mut ev).await;
    assert_eq!(k, key("C0000002", Some("1797175347.642239")));
    assert_eq!(t.as_deref(), Some("lorem ipsum"));
    let (k, t, u) = next_draft(&mut ev).await;
    assert_eq!(k, key("C0000002", None));
    assert_eq!(t.as_deref(), Some("lorem ipsum dolor sit"));
    assert_eq!(u, 1797302662);
    // Dr0000001 deleted.
    let (k, t, u) = next_draft(&mut ev).await;
    assert_eq!((k, t, u), (key("C0000002", None), None, 1797302685));
    // Dr0000002 (the thread draft) sent.
    let (k, t, u) = next_draft(&mut ev).await;
    assert_eq!(
        (k, t, u),
        (key("C0000002", Some("1797175347.642239")), None, 1797302747)
    );
}

#[tokio::test]
async fn a_delete_or_send_for_an_unknown_id_and_unsynced_drafts_are_dropped() {
    let server = MockServer::start().await;
    let mut scheduled: serde_json::Value =
        serde_json::from_str(&frame("ws-0001-draft_create.json")).unwrap();
    scheduled["draft"]["date_scheduled"] = 1797400000.into();
    let (p, _ws, gate) = provider(
        &server,
        vec![
            // Never seen: dropped.
            frame("ws-0007-draft_send.json"),
            frame("ws-0003-draft_delete.json"),
            scheduled.to_string(),
            // The first change that comes through.
            frame("ws-0004-draft_create.json"),
        ],
    )
    .await;
    let mut ev = p.events();
    gate.notify_one();
    let (k, t, _) = next_draft(&mut ev).await;
    assert_eq!(k, key("C0000002", Some("1797175347.642239")));
    assert!(t.is_some());
}

#[tokio::test]
async fn an_upsert_that_marks_the_draft_sent_removes_it() {
    let server = MockServer::start().await;
    let mut sent: serde_json::Value =
        serde_json::from_str(&frame("ws-0002-draft_update.json")).unwrap();
    sent["draft"]["is_sent"] = true.into();
    let (p, _ws, gate) = provider(
        &server,
        vec![frame("ws-0001-draft_create.json"), sent.to_string()],
    )
    .await;
    let mut ev = p.events();
    gate.notify_one();
    assert!(next_draft(&mut ev).await.1.is_some());
    let (k, t, _) = next_draft(&mut ev).await;
    assert_eq!((k, t), (key("C0000002", None), None));
}

#[tokio::test]
async fn a_delete_before_any_list_reads_the_server_first_and_deletes_its_draft() {
    let server = MockServer::start().await;
    mount(
        &server,
        "drafts.list",
        vec![],
        api_fixture("0011-drafts.list.json").to_string(),
        1,
    )
    .await;
    mount(
        &server,
        "drafts.delete",
        vec![Field("draft_id", "Dr0000004")],
        r#"{"ok":true}"#.into(),
        1,
    )
    .await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    p.put_draft(&key("C0000002", None), None, 5).await.unwrap();
}

#[tokio::test]
async fn an_edit_before_any_list_updates_the_servers_draft_not_a_duplicate() {
    let server = MockServer::start().await;
    mount(
        &server,
        "drafts.list",
        vec![],
        api_fixture("0011-drafts.list.json").to_string(),
        1,
    )
    .await;
    mount(
        &server,
        "drafts.update",
        vec![Field("draft_id", "Dr0000004")],
        api_fixture("0002-drafts.update.json").to_string(),
        1,
    )
    .await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    p.put_draft(&key("C0000002", None), Some("edited"), 5)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_failed_first_list_fails_the_write_so_it_is_retried() {
    let server = MockServer::start().await;
    mount(
        &server,
        "drafts.list",
        vec![],
        r#"{"ok":false,"error":"internal_error"}"#.into(),
        1,
    )
    .await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    assert!(p.put_draft(&key("C0000002", None), None, 5).await.is_err());
}

#[tokio::test]
async fn an_upsert_that_is_now_scheduled_or_multi_destination_removes_the_known_draft() {
    for edit in ["scheduled", "multi"] {
        let server = MockServer::start().await;
        let mut changed: serde_json::Value =
            serde_json::from_str(&frame("ws-0002-draft_update.json")).unwrap();
        if edit == "scheduled" {
            changed["draft"]["date_scheduled"] = 1797400000.into();
        } else {
            let dest = changed["draft"]["destinations"][0].clone();
            changed["draft"]["destinations"] = serde_json::json!([dest.clone(), dest]);
        }
        let (p, _ws, gate) = provider(
            &server,
            vec![frame("ws-0001-draft_create.json"), changed.to_string()],
        )
        .await;
        let mut ev = p.events();
        gate.notify_one();
        assert!(next_draft(&mut ev).await.1.is_some());
        let (k, t, _) = next_draft(&mut ev).await;
        assert_eq!((k, t), (key("C0000002", None), None), "{edit}");
    }
}
