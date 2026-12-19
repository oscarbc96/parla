//! Sidebar sections through the provider: the neutral calls reach the right
//! Slack methods, and live frames map to neutral changes with `before` read
//! across system sections. The list fixture is hand-built (shapes only,
//! unverified), see crates/providers/slack/api/tests/fixtures/sections/README.md.

use std::sync::Arc;
use std::time::Duration;

use domain::{ChatProvider, ConversationId, ProviderEvent, RemoteSectionId, SectionChange};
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

#[tokio::test]
async fn slack_syncs_sections() {
    let server = MockServer::start().await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    assert!(p.capabilities().sidebar_sections);
}

#[tokio::test]
async fn the_list_keeps_only_the_users_own_sections_in_order() {
    let server = MockServer::start().await;
    list_mock(&server).await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    let s = p.sidebar_sections().await.unwrap();
    let names: Vec<_> = s.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Work", "Later"]);
    assert_eq!(s[0].id, sid("L0000002"));
    let held: Vec<_> = s[0].conversations.iter().map(|c| &*c.0).collect();
    assert_eq!(held, ["C0000001", "D0000001"]);
}

#[tokio::test]
async fn starred_conversations_are_the_stars_section_channels() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/users.channelSections.list"))
        .respond_with(json(api_fixture("hand-built-list-starred.json")))
        .mount(&server)
        .await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    let ids: Vec<_> = p.starred_conversations().await.unwrap();
    let ids: Vec<_> = ids.iter().map(|c| &*c.0).collect();
    assert_eq!(ids, ["C0000002", "D0000001"]);
}

#[tokio::test]
async fn no_stars_section_means_no_stars() {
    let server = MockServer::start().await;
    list_mock(&server).await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    assert!(p.starred_conversations().await.unwrap().is_empty());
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
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    p.move_section(&sid("L0000002"), None).await.unwrap();
}

/// A list shaped like the 2026-12-12 capture: a custom section below Direct
/// messages, and a hidden system section after it, so "last" is never empty.
fn capture_shaped_list() -> String {
    let section = |id: &str, kind: &str, name: &str, next: &str| {
        format!(
            r#"{{"channel_section_id":"{id}","channel_section_type":"{kind}","name":"{name}","emoji":"","next_channel_section_id":"{next}","channel_ids_page":{{"channel_ids":[],"count":0}}}}"#
        )
    };
    format!(
        r#"{{"ok":true,"channel_sections":[{},{},{},{}]}}"#,
        section("L0000001", "standard", "Name 3", "L0000003"),
        section("L0000003", "direct_messages", "", "L0000002"),
        section("L0000002", "standard", "Name 2", "L0000004"),
        section("L0000004", "recent_apps", "", ""),
    )
}

fn captured_next() -> String {
    let t = api_fixture("0007-users.channelSections.set.json");
    let v: serde_json::Value = serde_json::from_str(&t).unwrap();
    v["request"]["body"]["form"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p[0] == "next_channel_section_id")
        .map(|p| p[1].as_str().unwrap().to_string())
        .unwrap()
}

#[tokio::test]
async fn moving_to_last_names_the_hidden_section_that_follows_the_dms_like_the_capture() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/users.channelSections.list"))
        .respond_with(json(capture_shaped_list()))
        .mount(&server)
        .await;
    let next = captured_next();
    assert_eq!(next, "L0000004");
    write_mock(
        &server,
        "users.channelSections.set",
        vec![
            Field("channel_section_id", "L0000001"),
            // Not a literal here: it is what the web client sent.
            Field("next_channel_section_id", Box::leak(next.into_boxed_str())),
        ],
    )
    .await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    p.move_section(&sid("L0000001"), None).await.unwrap();
}

#[tokio::test]
async fn the_capture_frame_with_a_hidden_next_is_announced_last() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/users.channelSections.list"))
        .respond_with(json(capture_shaped_list()))
        .mount(&server)
        .await;
    let (p, _ws, gate) = provider(
        &server,
        vec![frame("ws-0007-channel_section_upserted.json")],
    )
    .await;
    let mut ev = p.events();
    p.sidebar_sections().await.unwrap();
    gate.notify_one();
    assert_eq!(
        next_section(&mut ev).await,
        SectionChange::Upserted {
            id: sid("L0000001"),
            name: "Name 3".into(),
            before: None,
        }
    );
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
    let (p, _ws, _gate) = provider(&server, vec![]).await;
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
    let (p, _ws, _gate) = provider(&server, vec![]).await;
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
    let (p, _ws, _gate) = provider(&server, vec![]).await;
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
    let (p, _ws, _gate) = provider(&server, vec![]).await;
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
    let (p, _ws, gate) = provider(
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
    gate.notify_one();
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

async fn count(server: &MockServer, m: &str) -> usize {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == format!("/api/{m}"))
        .count()
}

#[tokio::test]
async fn an_auth_error_on_the_list_does_not_expire_the_session() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/users.channelSections.list"))
        .respond_with(json(r#"{"ok":false,"error":"invalid_auth"}"#.into()))
        .mount(&server)
        .await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    let mut ev = p.events();
    let err = p.sidebar_sections().await.unwrap_err();
    assert_ne!(err, domain::ProviderError::SessionExpired);
    let expired = tokio::time::timeout(Duration::from_millis(300), async {
        while let Some(e) = ev.next().await {
            if matches!(e, ProviderEvent::SessionExpired) {
                return;
            }
        }
    })
    .await;
    assert!(expired.is_err(), "the session stays");
}

#[tokio::test]
async fn renaming_on_a_warm_cache_sends_one_set_and_reads_no_list() {
    let server = MockServer::start().await;
    list_mock(&server).await;
    write_mock(
        &server,
        "users.channelSections.set",
        vec![Field("name", "Projects"), Field("emoji", "briefcase")],
    )
    .await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    p.sidebar_sections().await.unwrap();
    p.rename_section(&sid("L0000002"), "Projects")
        .await
        .unwrap();
    assert_eq!(count(&server, "users.channelSections.list").await, 1);
    assert_eq!(count(&server, "users.channelSections.set").await, 1);
}

#[tokio::test]
async fn a_frame_with_an_unknown_next_makes_the_next_write_read_the_list() {
    let server = MockServer::start().await;
    list_mock(&server).await;
    Mock::given(method("POST"))
        .and(path("/api/users.channelSections.set"))
        .respond_with(json(r#"{"ok":true}"#.into()))
        .mount(&server)
        .await;
    // Work renamed, its next is a section the cache never saw.
    let renamed = r#"{"type":"channel_section_upserted","channel_section_id":"L0000002","channel_section_type":"standard","emoji":"briefcase","name":"Projects","next_channel_section_id":"L9999999"}"#;
    let (p, _ws, gate) = provider(&server, vec![renamed.into()]).await;
    let mut ev = p.events();
    p.sidebar_sections().await.unwrap();
    gate.notify_one();
    // Work keeps its place: still above Later, not moved to last.
    assert_eq!(
        next_section(&mut ev).await,
        SectionChange::Upserted {
            id: sid("L0000002"),
            name: "Projects".into(),
            before: Some(sid("L0000004")),
        }
    );
    p.rename_section(&sid("L0000002"), "Again").await.unwrap();
    assert_eq!(count(&server, "users.channelSections.list").await, 2);
}

#[tokio::test]
async fn a_fill_after_a_create_is_tagged_like_any_drop() {
    // The creation tag was a guess at one call's state; it is not sent.
    let server = MockServer::start().await;
    list_mock(&server).await;
    Mock::given(method("POST"))
        .and(path("/api/users.channelSections.create"))
        .respond_with(json(
            r#"{"ok":true,"channel_section_id":"L0000009"}"#.into(),
        ))
        .mount(&server)
        .await;
    write_mock(
        &server,
        "users.channelSections.channels.bulkUpdate",
        vec![Field("_x_reason", "channel-sidebar-channel-drop")],
    )
    .await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    let id = p.create_section("New", None).await.unwrap();
    p.move_section_conversation(&ConversationId("C0000001".into()), None, Some(&id))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_rename_right_after_a_move_sends_the_place_the_move_made() {
    let server = MockServer::start().await;
    list_mock(&server).await;
    // Later goes above Work; no echo frame arrives before the rename.
    write_mock(
        &server,
        "users.channelSections.set",
        vec![
            Field("channel_section_id", "L0000004"),
            Field("_x_reason", "channel-sidebar-section-drop"),
            Field("next_channel_section_id", "L0000002"),
        ],
    )
    .await;
    write_mock(
        &server,
        "users.channelSections.set",
        vec![
            Field("channel_section_id", "L0000004"),
            Field("name", "Soon"),
            Field("next_channel_section_id", "L0000002"),
        ],
    )
    .await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    p.sidebar_sections().await.unwrap();
    p.move_section(&sid("L0000004"), Some(&sid("L0000002")))
        .await
        .unwrap();
    p.rename_section(&sid("L0000004"), "Soon").await.unwrap();
    assert_eq!(count(&server, "users.channelSections.list").await, 1);
}

#[tokio::test]
async fn a_create_then_a_delete_keep_the_cached_places_right() {
    let server = MockServer::start().await;
    list_mock(&server).await;
    Mock::given(method("POST"))
        .and(path("/api/users.channelSections.create"))
        .respond_with(json(
            r#"{"ok":true,"channel_section_id":"L0000009"}"#.into(),
        ))
        .mount(&server)
        .await;
    write_mock(
        &server,
        "users.channelSections.delete",
        vec![Field("channel_section_id", "L0000004")],
    )
    .await;
    // New is created last (above L5), so Later's next is the new section; once
    // Later is deleted, last means above the section after New (the connect one).
    write_mock(
        &server,
        "users.channelSections.set",
        vec![
            Field("channel_section_id", "L0000004"),
            Field("name", "Soon"),
            Field("next_channel_section_id", "L0000009"),
        ],
    )
    .await;
    write_mock(
        &server,
        "users.channelSections.set",
        vec![
            Field("channel_section_id", "L0000002"),
            Field("_x_reason", "channel-sidebar-section-drop"),
            Field("next_channel_section_id", "L0000005"),
        ],
    )
    .await;
    let (p, _ws, _gate) = provider(&server, vec![]).await;
    p.sidebar_sections().await.unwrap();
    p.create_section("New", None).await.unwrap();
    p.rename_section(&sid("L0000004"), "Soon").await.unwrap();
    p.delete_section(&sid("L0000004")).await.unwrap();
    p.move_section(&sid("L0000002"), None).await.unwrap();
    assert_eq!(count(&server, "users.channelSections.list").await, 1);
}
