//! User groups for `@` completion (synthetic `usergroups.list` fixture; the web
//! client's call is unverified, see docs/providers/slack/web-client/people.md).

use std::time::Duration;

use domain::{ChatProvider, UserGroup};
use settings::{ProviderId, WorkspaceId, WorkspaceKey};
use slack::{SlackProvider, WsOptions};
use slack_api::{ClientConfig, SessionCookie, XoxcToken};
use slack_auth::WorkspaceCredentials;
use slack_realtime::fake_server::FakeServer;
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/../api/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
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
async fn user_groups_map_handle_name_count_and_my_membership() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/usergroups.list"))
        .and(Field("include_users", "true"))
        .respond_with(json(fixture("usergroups/list.json")))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    assert!(p.capabilities().user_groups);
    let got = p.user_groups().await.unwrap();
    assert_eq!(
        got,
        vec![
            UserGroup {
                id: "S0000001".into(),
                handle: "eng".into(),
                name: "Engineering".into(),
                member_count: 3,
                is_member: true,
                description: "Builds the product".into(),
            },
            UserGroup {
                id: "S0000002".into(),
                handle: "design".into(),
                name: "Design crew".into(),
                member_count: 2,
                is_member: false,
                description: "".into(),
            },
        ]
    );
}

fn rt(name: &str) -> slack_realtime::event::SlackEvent {
    let text = std::fs::read_to_string(format!(
        "{}/../realtime/tests/fixtures/usergroups/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    slack_realtime::event::parse_frame(text.trim()).unwrap()
}

fn map(name: &str) -> Vec<domain::ProviderEvent> {
    slack::map_events_as(rt(name), Some("U0000001"))
}

#[tokio::test]
async fn user_group_members_lists_the_group_and_maps_user_ids() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/usergroups.users.list"))
        .and(Field("usergroup", "S0000001"))
        .respond_with(json(fixture("usergroups/users_list.json")))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    let got = p.user_group_members("S0000001").await.unwrap();
    let ids: Vec<&str> = got.iter().map(|u| &*u.0).collect();
    assert_eq!(ids, ["U0000001", "U0000002", "U0000003"]);
}

#[test]
fn created_group_maps_with_my_membership_and_description() {
    let got = map("subteam_created");
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(matches!(
        &got[0],
        domain::ProviderEvent::UserGroupChanged(g)
            if &*g.id == "S0000009" && &*g.handle == "ops" && g.member_count == 2
                && g.is_member && &*g.description == "On call and infra"
    ));
}

#[test]
fn updated_group_without_me_in_users_is_not_a_member() {
    let got = map("subteam_updated");
    assert!(matches!(
        &got[..],
        [domain::ProviderEvent::UserGroupChanged(g)] if &*g.id == "S0000001" && !g.is_member
            && g.member_count == 3
    ));
}

#[test]
fn updated_group_without_users_keeps_the_held_membership() {
    let got = map("subteam_updated_nulls");
    assert!(
        matches!(
            &got[..],
            [domain::ProviderEvent::UserGroupDetailsChanged(_)]
        ),
        "{got:?}"
    );
}

#[test]
fn deleted_group_maps_to_removed() {
    assert!(matches!(
        &map("subteam_deleted")[..],
        [domain::ProviderEvent::UserGroupRemoved(id)] if &**id == "S0000003"
    ));
}

#[test]
fn members_changed_maps_added_and_removed_ids() {
    assert!(matches!(
        &map("subteam_members_changed")[..],
        [domain::ProviderEvent::UserGroupMembersChanged { id, added, removed }]
            if &**id == "S0000001" && added.len() == 1 && &*added[0].0 == "U0000005"
                && removed.len() == 1 && &*removed[0].0 == "U0000002"
    ));
}

#[test]
fn self_frames_put_the_signed_in_user_in_added_or_removed() {
    assert!(matches!(
        &map("subteam_self_added")[..],
        [domain::ProviderEvent::UserGroupMembersChanged { id, added, removed }]
            if &**id == "S0000002" && added.len() == 1 && &*added[0].0 == "U0000001"
                && removed.is_empty()
    ));
    assert!(matches!(
        &map("subteam_self_removed")[..],
        [domain::ProviderEvent::UserGroupMembersChanged { added, removed, .. }]
            if added.is_empty() && removed.len() == 1 && &*removed[0].0 == "U0000001"
    ));
    assert!(slack::map_events_as(rt("subteam_self_added"), None).is_empty());
}

#[test]
fn frames_without_a_group_id_are_ignored() {
    for f in [
        r#"{"type":"subteam_members_changed","added_users":["U1"]}"#,
        r#"{"type":"subteam_self_added"}"#,
        r#"{"type":"subteam_created","subteam":{"handle":"x"}}"#,
    ] {
        let e = slack_realtime::event::parse_frame(f).unwrap();
        assert!(slack::map_events_as(e, Some("U0000001")).is_empty(), "{f}");
    }
}

#[test]
fn live_group_without_a_handle_is_ignored() {
    let frame = r#"{"type":"subteam_updated","subteam":{"id":"S0000001","handle":"","name":"x","date_delete":0}}"#;
    let ev = slack_realtime::event::parse_frame(frame).unwrap();
    assert!(slack::map_events_as(ev, Some("U0000001")).is_empty());
}
