//! Sidebar sections through the provider: the neutral calls reach the right
//! Slack methods, and live frames map to neutral changes with `before` read
//! across system sections. The list fixture is hand-built (shapes only,
//! unverified), see crates/providers/slack/api/tests/fixtures/sections/README.md.

use std::time::Duration;

use domain::{ChatProvider, ConversationId, ProviderEvent, RemoteSectionId, SectionChange};
use futures::StreamExt;
use settings::{ProviderId, WorkspaceId, WorkspaceKey};
use slack::{SlackProvider, WsOptions};
use slack_api::{ClientConfig, SessionCookie, XoxcToken};
use slack_auth::WorkspaceCredentials;
use slack_realtime::fake_server::{FakeServer, Script, Step};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

fn api_fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/../api/tests/fixtures/sections/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn frame(name: &str) -> String {
    let t = std::fs::read_to_string(format!(
        "{}/../realtime/tests/fixtures/sections/{name}",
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
        String::from_utf8_lossy(&r.body)
            .contains(&format!("name=\"{}\"\r\n\r\n{}\r\n", self.0, self.1))
    }
}

async fn list_mock(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/api/users.channelSections.list"))
        .respond_with(json(api_fixture("hand-built-list.json")))
        .mount(server)
        .await;
}

async fn write_mock(server: &MockServer, m: &str, fields: Vec<Field>) {
    let mut mock = Mock::given(method("POST")).and(path(format!("/api/{m}")));
    for f in fields {
        mock = mock.and(f);
    }
    mock.respond_with(json(r#"{"ok":true}"#.to_string()))
        .expect(1)
        .mount(server)
        .await;
}

fn sid(s: &str) -> RemoteSectionId {
    RemoteSectionId(s.to_string())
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

async fn provider(server: &MockServer, frames: Vec<String>) -> (SlackProvider, FakeServer) {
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
    let ws = FakeServer::start(vec![Script {
        steps: std::iter::once(Step::Send(r#"{"type":"hello"}"#.into()))
            .chain(std::iter::once(Step::Sleep(Duration::from_millis(700))))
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
    (p, ws)
}

#[tokio::test]
async fn slack_syncs_sections() {
    let server = MockServer::start().await;
    let (p, _ws) = provider(&server, vec![]).await;
    assert!(p.capabilities().sidebar_sections);
}

#[tokio::test]
async fn the_list_keeps_only_the_users_own_sections_in_order() {
    let server = MockServer::start().await;
    list_mock(&server).await;
    let (p, _ws) = provider(&server, vec![]).await;
    let s = p.sidebar_sections().await.unwrap();
    let names: Vec<_> = s.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Work", "Later"]);
    assert_eq!(s[0].id, sid("L0000002"));
    let held: Vec<_> = s[0].conversations.iter().map(|c| &*c.0).collect();
    assert_eq!(held, ["C0000001", "D0000001"]);
}

#[tokio::test]
async fn moving_to_last_goes_above_the_section_after_the_last_custom_one() {
    let server = MockServer::start().await;
    list_mock(&server).await;
    // Work to the end: after Later, so above the Slack Connect section.
    write_mock(
        &server,
        "users.channelSections.set",
        vec![
            Field("channel_section_id", "L0000002"),
            Field("next_channel_section_id", "L0000005"),
        ],
    )
    .await;
    let (p, _ws) = provider(&server, vec![]).await;
    p.move_section(&sid("L0000002"), None).await.unwrap();
}

#[tokio::test]
async fn moving_above_a_custom_section_names_it() {
    let server = MockServer::start().await;
    list_mock(&server).await;
    write_mock(
        &server,
        "users.channelSections.set",
        vec![
            Field("channel_section_id", "L0000004"),
            Field("next_channel_section_id", "L0000002"),
        ],
    )
    .await;
    let (p, _ws) = provider(&server, vec![]).await;
    p.move_section(&sid("L0000004"), Some(&sid("L0000002")))
        .await
        .unwrap();
}

#[tokio::test]
async fn renaming_keeps_the_emoji_and_the_place() {
    let server = MockServer::start().await;
    list_mock(&server).await;
    write_mock(
        &server,
        "users.channelSections.set",
        vec![
            Field("channel_section_id", "L0000002"),
            Field("name", "Projects"),
            Field("emoji", "briefcase"),
            Field("next_channel_section_id", "L0000003"),
        ],
    )
    .await;
    let (p, _ws) = provider(&server, vec![]).await;
    p.rename_section(&sid("L0000002"), "Projects")
        .await
        .unwrap();
}

#[tokio::test]
async fn creating_last_sits_above_the_section_after_the_last_custom_one() {
    let server = MockServer::start().await;
    list_mock(&server).await;
    Mock::given(method("POST"))
        .and(path("/api/users.channelSections.create"))
        .and(Field("name", "New"))
        .and(Field("next_channel_section_id", "L0000005"))
        .respond_with(json(
            r#"{"ok":true,"channel_section_id":"L0000009"}"#.into(),
        ))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server, vec![]).await;
    assert_eq!(
        p.create_section("New", None).await.unwrap(),
        sid("L0000009")
    );
}

#[tokio::test]
async fn deleting_and_moving_a_conversation_reach_slack() {
    let server = MockServer::start().await;
    write_mock(
        &server,
        "users.channelSections.delete",
        vec![Field("channel_section_id", "L0000002")],
    )
    .await;
    write_mock(
        &server,
        "users.channelSections.channels.bulkUpdate",
        vec![
            Field(
                "remove",
                r#"[{"channel_ids":["C0000001"],"channel_section_id":"L0000002"}]"#,
            ),
            Field(
                "insert",
                r#"[{"channel_ids":["C0000001"],"channel_section_id":"L0000004"}]"#,
            ),
        ],
    )
    .await;
    let (p, _ws) = provider(&server, vec![]).await;
    p.delete_section(&sid("L0000002")).await.unwrap();
    p.move_section_conversation(
        &ConversationId("C0000001".into()),
        Some(&sid("L0000002")),
        Some(&sid("L0000004")),
    )
    .await
    .unwrap();
}

async fn next_section(
    ev: &mut futures::stream::BoxStream<'static, ProviderEvent>,
) -> SectionChange {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(ProviderEvent::SectionChanged(c)) = ev.next().await {
                return c;
            }
        }
    })
    .await
    .expect("a section change")
}

#[tokio::test]
async fn live_frames_become_changes_with_before_across_system_sections() {
    let server = MockServer::start().await;
    list_mock(&server).await;
    // Work (next: the DMs, a system section) is announced above Later; a frame
    // that names a custom section keeps it.
    let work_above_dms = r#"{"type":"channel_section_upserted","channel_section_id":"L0000002","channel_section_type":"standard","emoji":"","name":"Work","next_channel_section_id":"L0000003"}"#;
    let later_above_work = r#"{"type":"channel_section_upserted","channel_section_id":"L0000004","channel_section_type":"standard","emoji":"","name":"Later","next_channel_section_id":"L0000002"}"#;
    let (p, _ws) = provider(
        &server,
        vec![
            work_above_dms.into(),
            later_above_work.into(),
            frame("ws-0002-channel_sections_channels_upserted.json"),
            frame("ws-0005-channel_sections_channels_removed.json"),
            frame("ws-0006-channel_section_deleted.json"),
        ],
    )
    .await;
    let mut ev = p.events();
    p.sidebar_sections().await.unwrap();
    assert_eq!(
        next_section(&mut ev).await,
        SectionChange::Upserted {
            id: sid("L0000002"),
            name: "Work".into(),
            before: Some(sid("L0000004")),
        }
    );
    assert_eq!(
        next_section(&mut ev).await,
        SectionChange::Upserted {
            id: sid("L0000004"),
            name: "Later".into(),
            before: Some(sid("L0000002")),
        }
    );
    assert!(matches!(
        next_section(&mut ev).await,
        SectionChange::ConversationsAdded { id, conversations }
            if id == sid("L0000002") && conversations.len() == 1
    ));
    assert!(matches!(
        next_section(&mut ev).await,
        SectionChange::ConversationsRemoved { id, .. } if id == sid("L0000002")
    ));
    assert_eq!(
        next_section(&mut ev).await,
        SectionChange::Deleted {
            id: sid("L0000002")
        }
    );
}
