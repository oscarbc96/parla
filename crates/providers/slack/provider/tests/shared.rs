//! Shared channels and people from another organisation (synthetic fixtures;
//! docs/providers/slack/web-client/people.md and conversations.md).

use std::sync::Arc;
use std::time::Duration;

use domain::{ChatProvider, ProviderEvent, UserId};
use futures::StreamExt;
use settings::{ProviderId, WorkspaceId, WorkspaceKey};
use slack::{Home, SlackProvider, WsOptions, map_conversation, map_user_in};
use slack_api::{ClientConfig, SessionCookie, XoxcToken};
use slack_auth::WorkspaceCredentials;
use slack_realtime::fake_server::FakeServer;
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

fn user(team: &str, enterprise: Option<&str>) -> slack_api::User {
    let mut u = slack_api::User {
        id: "U0000003".into(),
        name: "sam".into(),
        team_id: team.into(),
        ..Default::default()
    };
    u.enterprise_user = enterprise.map(|e| slack_api::EnterpriseUser {
        enterprise_id: e.into(),
    });
    u
}

fn channel(f: impl FnOnce(&mut slack_api::Conversation)) -> slack_api::Conversation {
    let mut c = slack_api::Conversation {
        id: "C0000001".into(),
        name: Some("general".into()),
        is_member: true,
        ..Default::default()
    };
    f(&mut c);
    c
}

#[test]
fn only_slack_connect_channels_are_external() {
    let names = |_: &str| None;
    let ext = map_conversation(&channel(|c| c.is_ext_shared = Some(true)), None, &names);
    assert!(ext.external);
    let org = map_conversation(&channel(|c| c.is_org_shared = Some(true)), None, &names);
    assert!(!org.external, "a Grid channel is the same organisation");
    let shared = map_conversation(&channel(|c| c.is_shared = Some(true)), None, &names);
    assert!(!shared.external);
    let plain = map_conversation(&channel(|_| {}), None, &names);
    assert!(!plain.external);
}

#[test]
fn people_from_another_team_are_external() {
    let home = Home::new("T0000001", None);
    let own = map_user_in(user("T0000001", None), &home);
    assert!(!own.external && own.org.is_none());
    let other = map_user_in(user("T0000002", None), &home);
    assert!(other.external);
    assert!(other.org.is_none(), "the name arrives later");
    // No team id in the payload: nothing to compare, so not external.
    assert!(!map_user_in(user("", None), &home).external);
}

#[test]
fn a_grid_sibling_workspace_is_not_external() {
    let home = Home::new("T0000001", Some("E0000001".into()));
    let sibling = map_user_in(user("T0000009", Some("E0000001")), &home);
    assert!(!sibling.external);
    let other_org = map_user_in(user("T0000002", Some("E0000002")), &home);
    assert!(other_org.external);
    // Search results and `user_change` frames may omit `enterprise_user`.
    assert!(!map_user_in(user("T0000002", None), &home).external);
    // Home is not on Grid: a user with an organisation of their own is outside.
    let flat = Home::new("T0000001", None);
    assert!(map_user_in(user("T0000002", Some("E0000002")), &flat).external);
}

#[test]
fn an_unknown_home_organisation_does_not_guess() {
    let home = Home::unknown_enterprise("T0000001");
    assert!(!map_user_in(user("T0000009", Some("E0000001")), &home).external);
    assert!(map_user_in(user("T0000002", None), &home).external);
}

fn json(body: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body.to_string(), "application/json")
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/../api/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

struct Field(&'static str, &'static str);

impl Match for Field {
    fn matches(&self, r: &Request) -> bool {
        String::from_utf8_lossy(&r.body)
            .contains(&format!("name=\"{}\"\r\n\r\n{}\r\n", self.0, self.1))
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
            r#"{"ok":true,"self":{"id":"U0000001","name":"alice"},"team":{"id":"T0000001","name":"Example","domain":"example","url":"https://app.slack.com/"},"channels":[{"id":"C1","name":"general","is_channel":true,"is_member":true}],"ims":[]}"#,
        ),
        (
            "client.counts",
            r#"{"ok":true,"channels":[],"mpims":[],"ims":[]}"#,
        ),
        (
            "users.list",
            r#"{"ok":true,"members":[],"response_metadata":{"next_cursor":""}}"#,
        ),
    ] {
        Mock::given(method("POST"))
            .and(path(format!("/api/{p}")))
            .respond_with(json(body))
            .mount(server)
            .await;
    }
    let ws = FakeServer::start(vec![]).await;
    let mut cfg = ClientConfig::for_workspace(&Url::parse(&server.uri()).unwrap());
    cfg.timeout = Duration::from_secs(5);
    cfg.retry_base_delay = Duration::from_millis(10);
    let creds = WorkspaceCredentials {
        workspace: WorkspaceKey {
            provider: ProviderId("slack".into()),
            id: WorkspaceId("T0000001".into()),
        },
        user_id: "U0000001".into(),
        url: Url::parse(&server.uri()).unwrap(),
        token: XoxcToken::parse("xoxc-1-2-3-abcdef").unwrap(),
        cookie: SessionCookie::parse("xoxd-secretcookie%2Fvalue").unwrap(),
    };
    let p = SlackProvider::start_with(
        creds,
        cfg,
        WsOptions {
            base: Some(ws.url()),
            conn: None,
        },
        &tokio::runtime::Handle::current(),
    );
    (p, ws)
}

async fn team_info_requests(server: &MockServer) -> usize {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == "/api/team.info")
        .count()
}

#[tokio::test]
async fn an_external_member_is_re_emitted_with_its_organisation_name() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/users.info"))
        .respond_with(json(&fixture("shared-channels/user_external.json")))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/team.info"))
        .and(Field("team", "T0000002"))
        .respond_with(json(&fixture("shared-channels/team_info_other.json")))
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    let mut events = p.events();
    p.bootstrap().await.unwrap();

    let got = p.members(&[UserId(Arc::from("U0000003"))]).await.unwrap();
    assert!(got[0].external);
    assert!(got[0].org.is_none(), "the name is not known yet");

    let named = loop {
        match tokio::time::timeout(Duration::from_secs(3), events.next())
            .await
            .expect("a MemberUpdated with the organisation")
        {
            Some(ProviderEvent::MemberUpdated(m)) if m.org.is_some() => break m,
            Some(_) => {}
            None => panic!("event stream ended"),
        }
    };
    assert_eq!(&*named.id.0, "U0000003");
    assert!(named.external);
    assert_eq!(named.org.as_deref(), Some("Acme Partners"));

    // The name is kept: the same person mapped again has it at once, and the
    // team is not asked about twice.
    let again = p.members(&[UserId(Arc::from("U0000003"))]).await.unwrap();
    assert_eq!(again[0].org.as_deref(), Some("Acme Partners"));
    assert_eq!(team_info_requests(&server).await, 1);
}

#[tokio::test]
async fn a_failed_team_lookup_is_not_retried_in_the_session() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/users.info"))
        .respond_with(json(&fixture("shared-channels/user_external.json")))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/team.info"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    p.bootstrap().await.unwrap();
    for _ in 0..3 {
        let got = p.members(&[UserId(Arc::from("U0000003"))]).await.unwrap();
        assert!(got[0].external && got[0].org.is_none());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(team_info_requests(&server).await, 1);
}

/// A people search answer lacks the title, time zone, bot and deactivated
/// flags, so it must never be sent on as an update of that person.
#[tokio::test]
async fn a_people_search_does_not_overwrite_what_is_known_of_a_person() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/users.info"))
        .respond_with(json(&fixture("shared-channels/user_external.json")))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/search.modules.people"))
        .respond_with(json(&fixture("search/people.json")))
        .mount(&server)
        .await;
    // Slow enough that the search is answered while the person waits for the
    // name of their organisation.
    Mock::given(method("POST"))
        .and(path("/api/team.info"))
        .respond_with(
            json(&fixture("shared-channels/team_info_other.json"))
                .set_delay(Duration::from_millis(700)),
        )
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    let mut events = p.events();
    p.bootstrap().await.unwrap();

    let full = p.members(&[UserId(Arc::from("U0000003"))]).await.unwrap();
    assert_eq!(full[0].tz.as_deref(), Some("Europe/London"));
    p.search_people("sam", 10).await.unwrap();
    let named = loop {
        match tokio::time::timeout(Duration::from_secs(3), events.next())
            .await
            .expect("a MemberUpdated with the organisation")
        {
            Some(ProviderEvent::MemberUpdated(m)) => break m,
            Some(_) => {}
            None => panic!("event stream ended"),
        }
    };
    assert_eq!(named.org.as_deref(), Some("Acme Partners"));
    assert_eq!(&*named.display_name, "Sam");
    assert_eq!(named.tz.as_deref(), Some("Europe/London"));
}

/// Nor is somebody only the search knows announced as a member: the
/// organisation of a person it finds is not asked for.
#[tokio::test]
async fn a_people_search_announces_nobody() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/search.modules.people"))
        .respond_with(json(&fixture("search/people.json")))
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    p.bootstrap().await.unwrap();
    let found = p.search_people("sam", 10).await.unwrap();
    assert!(found[1].external);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(team_info_requests(&server).await, 0);
}
