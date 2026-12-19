//! Huddles through the provider (synthetic fixtures; the decline status value and the active-state
//! source are unverified, see docs/providers/slack/web-client/huddles.md).

use std::sync::Arc;
use std::time::Duration;

use domain::{ChatProvider, ConversationId, LiveCallId, ProviderError, ProviderEvent};
use settings::{ProviderId, WorkspaceId, WorkspaceKey};
use slack::{SlackProvider, WsOptions, map_events_as};
use slack_api::{ClientConfig, SessionCookie, XoxcToken};
use slack_auth::WorkspaceCredentials;
use slack_realtime::event::{SlackEvent, parse_frame};
use slack_realtime::fake_server::FakeServer;
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

fn frame(name: &str) -> SlackEvent {
    let text = std::fs::read_to_string(format!(
        "{}/../realtime/tests/fixtures/huddles/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    parse_frame(&text).unwrap()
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
            r#"{"ok":true,"self":{"id":"U0000001","name":"alice"},"team":{"id":"T0000001","name":"Example","domain":"example","url":"https://app.slack.com/"},"channels":[{"id":"C0000005","name":"general","is_channel":true},{"id":"C0000009","name":"old","is_channel":true,"is_archived":true}],"ims":[{"id":"D0000012","is_im":true,"user":"U0000002"}]}"#,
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
            .respond_with(json(body.to_string()))
            .mount(server)
            .await;
    }
    let ws = FakeServer::start(vec![]).await;
    let mut cfg = ClientConfig::for_workspace(&Url::parse(&server.uri()).unwrap());
    cfg.timeout = Duration::from_secs(5);
    cfg.retry_base_delay = Duration::from_millis(10);
    cfg.edge_base = Url::parse(&format!("{}/cache/", server.uri())).unwrap();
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
async fn running_huddles_load_once_from_the_edge_list() {
    let server = MockServer::start().await;
    let ex: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(format!(
            "{}/../api/tests/fixtures/huddles-active/0205-post.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap(),
    )
    .unwrap();
    Mock::given(method("POST"))
        .and(path("/cache/T0000001/huddles/list"))
        .and(wiremock::matchers::body_json(serde_json::json!({
            "token": "xoxc-1-2-3-abcdef",
        })))
        .respond_with(json(ex["response"]["body"]["json"].to_string()))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    assert!(p.capabilities().live_calls);
    let all = p.live_calls().await.unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(&*all[0].id.0, "R0000014");
    assert_eq!(&*all[0].conversation.0, "C0000010");
    assert!(!all[0].is_dm);
    assert_eq!(all[0].started, 1_794_995_685);
}

#[tokio::test]
async fn decline_answers_the_ring_with_invite_response_and_a_failure_is_structured() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/rooms.inviteResponse"))
        .and(Field("response", "decline"))
        .and(Field("room_id", "R0000031"))
        .and(Field("channel_id", "D0000007"))
        .and(Field("_x_reason", "respond-to-huddle-invite"))
        .respond_with(json(r#"{"ok":true}"#.into()))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    p.decline_live_call(
        &ConversationId(Arc::from("D0000007")),
        &LiveCallId(Arc::from("R0000031")),
    )
    .await
    .unwrap();

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/rooms.inviteResponse"))
        .respond_with(json(r#"{"ok":false,"error":"invalid_auth"}"#.into()))
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    let e = p
        .decline_live_call(
            &ConversationId(Arc::from("D0000007")),
            &LiveCallId(Arc::from("R0000031")),
        )
        .await
        .unwrap_err();
    assert!(matches!(e, ProviderError::SessionExpired), "{e:?}");
}

#[tokio::test]
async fn decline_is_not_resent_after_a_server_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/rooms.inviteResponse"))
        .respond_with(ResponseTemplate::new(500))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    let e = p
        .decline_live_call(
            &ConversationId(Arc::from("D0000007")),
            &LiveCallId(Arc::from("R0000031")),
        )
        .await
        .unwrap_err();
    assert!(matches!(e, ProviderError::Network(_)), "{e:?}");
}

fn uid(s: &str) -> domain::UserId {
    domain::UserId(Arc::from(s))
}

#[tokio::test]
async fn invite_rings_each_person_and_reports_per_person_failures() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/rooms.notifyMember"))
        .and(Field("user_id", "U0000002"))
        .and(Field("channel_id", "C0000005"))
        .and(Field("_x_reason", "huddle-notify-member"))
        .respond_with(json(r#"{"ok":true}"#.into()))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/rooms.notifyMember"))
        .and(Field("user_id", "U0000003"))
        .respond_with(json(
            r#"{"ok":false,"error":"user_is_external_guest"}"#.into(),
        ))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/rooms.notifyMember"))
        .and(Field("user_id", "U0000004"))
        .respond_with(json(r#"{"ok":true}"#.into()))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    assert!(p.capabilities().live_call_invite);
    let r = p
        .invite_to_live_call(
            &ConversationId(Arc::from("C0000005")),
            &LiveCallId(Arc::from("R0000014")),
            &[uid("U0000002"), uid("U0000003"), uid("U0000004")],
        )
        .await
        .unwrap();
    assert_eq!(r.added, [uid("U0000002"), uid("U0000004")]);
    assert_eq!(r.failed.len(), 1);
    assert_eq!(r.failed[0].0, uid("U0000003"));
}

#[tokio::test]
async fn invite_stops_on_a_call_level_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/rooms.notifyMember"))
        .respond_with(json(r#"{"ok":false,"error":"huddle_not_found"}"#.into()))
        .expect(1)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    let e = p
        .invite_to_live_call(
            &ConversationId(Arc::from("C0000005")),
            &LiveCallId(Arc::from("R0000014")),
            &[uid("U0000002"), uid("U0000003")],
        )
        .await;
    assert!(e.is_err(), "the second person is not tried: {e:?}");
}

#[tokio::test]
async fn a_call_error_after_someone_was_rung_reports_the_rest_as_failed() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/rooms.notifyMember"))
        .and(Field("user_id", "U0000002"))
        .respond_with(json(r#"{"ok":true}"#.into()))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/rooms.notifyMember"))
        .and(Field("user_id", "U0000003"))
        .respond_with(json(r#"{"ok":false,"error":"huddle_not_found"}"#.into()))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/rooms.notifyMember"))
        .and(Field("user_id", "U0000004"))
        .respond_with(json(r#"{"ok":true}"#.into()))
        .expect(0)
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    let r = p
        .invite_to_live_call(
            &ConversationId(Arc::from("C0000005")),
            &LiveCallId(Arc::from("R0000014")),
            &[uid("U0000002"), uid("U0000003"), uid("U0000004")],
        )
        .await
        .unwrap();
    assert_eq!(r.added, [uid("U0000002")]);
    let failed: Vec<_> = r.failed.iter().map(|(u, _)| u.clone()).collect();
    assert_eq!(failed, [uid("U0000003"), uid("U0000004")]);
    assert_eq!(r.failed[0].1, r.failed[1].1);
}

/// The edge list of a ringing DM huddle, with the invite status of the one invitee swapped.
async fn ringing_call(status: &str) -> domain::LiveCall {
    let server = MockServer::start().await;
    let mut ex: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(format!(
            "{}/../api/tests/fixtures/huddles-active/0002-post.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap(),
    )
    .unwrap();
    let body = &mut ex["response"]["body"]["json"];
    let room = &mut body["huddles"][0];
    room["last_invite_status_by_user"] = serde_json::json!({ "U0000013": status });
    if status != "pending" {
        room["pending_invitees"] = serde_json::json!({});
    }
    Mock::given(method("POST"))
        .and(path("/cache/T0000001/huddles/list"))
        .respond_with(json(body.to_string()))
        .mount(&server)
        .await;
    let (p, _ws) = provider(&server).await;
    p.live_calls().await.unwrap().remove(0)
}

#[tokio::test]
async fn a_pending_invitee_is_invited_and_a_decliner_is_declined() {
    let c = ringing_call("pending").await;
    assert_eq!(&*c.invited, [uid("U0000013")]);
    assert!(c.declined.is_empty());

    // The declined value is unverified: any status naming a decline counts.
    let c = ringing_call("declined").await;
    assert!(c.invited.is_empty());
    assert_eq!(&*c.declined, [uid("U0000013")]);
}

#[tokio::test]
async fn huddle_url_matches_link_shape() {
    let server = MockServer::start().await;
    let (p, _ws) = provider(&server).await;
    let c = ConversationId(Arc::from("C0000005"));
    assert_eq!(
        p.live_call_url(&c).as_deref(),
        Some("https://app.slack.com/huddle/T0000001/C0000005")
    );
    assert_eq!(
        p.app_url(&c).as_deref(),
        Some("https://app.slack.com/client/T0000001/C0000005")
    );
    assert!(
        p.live_call_url(&ConversationId(Arc::from("bad/id")))
            .is_none(),
        "a malformed id builds no URL"
    );
}

#[test]
fn map_final_update_is_ended() {
    let ev = map_events_as(frame("room_update_final.json"), Some("U0000001"));
    match ev.as_slice() {
        [
            ProviderEvent::LiveCallEnded {
                conversation,
                id,
                ended,
            },
        ] => {
            assert_eq!(&*conversation.0, "C0000005");
            assert_eq!(&*id.0, "R0000021");
            assert_eq!(*ended, 1_790_000_090);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn join_and_leave_update_the_huddle() {
    let ev = map_events_as(frame("room_leave.json"), None);
    match ev.as_slice() {
        [ProviderEvent::LiveCallUpdated(h)] => {
            assert_eq!(&*h.id.0, "R0000021");
            assert_eq!(h.participants.len(), 1);
            assert!(h.created_by.is_none());
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn ring_only_for_self_invitee() {
    let ev = map_events_as(frame("room_join_ring.json"), Some("U0000001"));
    assert!(matches!(ev[0], ProviderEvent::LiveCallUpdated(_)), "{ev:?}");
    match &ev[1] {
        ProviderEvent::LiveCallRing {
            conversation,
            live_call,
            from,
        } => {
            assert_eq!(&*conversation.0, "D0000007");
            assert_eq!(&*live_call.0, "R0000020");
            assert_eq!(&*from.0, "U0000002");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(ev.len(), 2);
    for me in [Some("U0000009"), None] {
        let ev = map_events_as(frame("room_join_ring.json"), me);
        assert!(
            ev.iter()
                .all(|e| !matches!(e, ProviderEvent::LiveCallRing { .. })),
            "{me:?}"
        );
    }
}

#[test]
fn user_state_and_invite_cancel_map() {
    assert!(matches!(
        map_events_as(frame("user_in_huddle.json"), None).as_slice(),
        [ProviderEvent::InLiveCall { active: true, .. }]
    ));
    assert!(matches!(
        map_events_as(frame("user_left_huddle.json"), None).as_slice(),
        [ProviderEvent::InLiveCall { active: false, .. }]
    ));
    match map_events_as(frame("invite_cancel.json"), None).as_slice() {
        [ProviderEvent::LiveCallRingCancelled { conversation }] => {
            assert_eq!(&*conversation.0, "D0000007");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn user_huddle_changed_only_updates_presence() {
    for name in ["user_in_huddle.json", "user_left_huddle.json"] {
        let evs = map_events_as(frame(name), Some("U0000001"));
        assert!(
            matches!(evs.as_slice(), [ProviderEvent::InLiveCall { .. }]),
            "{name}: {evs:?}"
        );
    }
}

/// A later invite to a running huddle arrives as an update that lists the user as pending.
#[test]
fn an_update_that_newly_lists_self_as_pending_rings() {
    let text = std::fs::read_to_string(format!(
        "{}/../realtime/tests/fixtures/huddles/room_join_ring.json",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
    v["type"] = "sh_room_update".into();
    v.as_object_mut().unwrap().remove("user");
    let update = || parse_frame(&v.to_string()).unwrap();
    let ev = map_events_as(update(), Some("U0000001"));
    match ev.as_slice() {
        [
            ProviderEvent::LiveCallUpdated(_),
            ProviderEvent::LiveCallRing {
                live_call, from, ..
            },
        ] => {
            assert_eq!(&*live_call.0, "R0000020");
            assert_eq!(&*from.0, "U0000002");
        }
        other => panic!("{other:?}"),
    }
    for me in [Some("U0000009"), None] {
        let ev = map_events_as(update(), me);
        assert!(
            ev.iter()
                .all(|e| !matches!(e, ProviderEvent::LiveCallRing { .. })),
            "{me:?}"
        );
    }
}

#[test]
fn ended_updates_and_leaves_never_ring() {
    for name in ["room_update_final.json", "room_leave.json"] {
        let evs = map_events_as(frame(name), Some("U0000001"));
        assert!(
            !evs.iter()
                .any(|e| matches!(e, ProviderEvent::LiveCallRing { .. })),
            "{name}: {evs:?}"
        );
    }
}

fn live_frame(name: &str) -> SlackEvent {
    let text = std::fs::read_to_string(format!(
        "{}/../realtime/tests/fixtures/huddles-live/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    parse_frame(&v["data"]["json"].to_string()).unwrap()
}

/// 2026-11-18 capture: a DM huddle appears and rings the invitee, updates, and ends live.
#[test]
fn live_huddle_appears_rings_updates_and_ends() {
    let ev = map_events_as(live_frame("ws-7087-sh_room_join.json"), Some("U0000014"));
    match ev.as_slice() {
        [
            ProviderEvent::LiveCallUpdated(h),
            ProviderEvent::LiveCallRing { from, .. },
        ] => {
            assert_eq!(&*h.id.0, "R0000016");
            assert_eq!(&*h.conversation.0, "D0000012");
            assert!(h.is_dm);
            assert_eq!(&*from.0, "U0000013");
        }
        other => panic!("{other:?}"),
    }
    let ev = map_events_as(live_frame("ws-7080-sh_room_update.json"), None);
    assert!(matches!(ev.as_slice(), [ProviderEvent::LiveCallUpdated(_)]));
    for f in [
        "ws-7069-sh_room_update.json",
        "ws-7072-ended_huddle_update.json",
    ] {
        let ev = map_events_as(live_frame(f), Some("U0000014"));
        match ev.as_slice() {
            [
                ProviderEvent::LiveCallEnded {
                    conversation,
                    id,
                    ended,
                },
            ] => {
                assert_eq!(&*conversation.0, "C0000010");
                assert_eq!(&*id.0, "R0000014");
                assert_eq!(*ended, 1_794_996_137);
            }
            other => panic!("{f}: {other:?}"),
        }
    }
}

/// The room's `thread_root_ts` is the live call's thread.
#[test]
fn live_call_thread_is_the_rooms_thread_root() {
    let ev = map_events_as(live_frame("ws-7087-sh_room_join.json"), Some("U0000014"));
    match ev.first() {
        Some(ProviderEvent::LiveCallUpdated(h)) => {
            assert_eq!(h.thread.as_ref().map(|t| &*t.0), Some("1794996140.642719"));
        }
        other => panic!("{other:?}"),
    }
}
