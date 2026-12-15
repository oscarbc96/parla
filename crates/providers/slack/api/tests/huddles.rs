use std::time::Duration;

use slack_api::{Capability, ClientConfig, Priority, SessionCookie, WebClient, XoxcToken};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/huddles/{name}",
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

#[tokio::test]
async fn get_parses_one_room_and_tolerates_none() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/huddles.get"))
        .respond_with(json(fixture("get.json")))
        .mount(&server)
        .await;
    let r = client(&server)
        .huddles_get("R0000030")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r.id, "R0000030");
    assert!(r.is_active());
    assert_eq!(
        r.huddle_link.as_deref(),
        Some("https://app.example.com/huddle/T0000001/C0000005")
    );

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/huddles.get"))
        .respond_with(json(r#"{"ok":true,"huddle":null}"#.into()))
        .mount(&server)
        .await;
    assert!(client(&server).huddles_get("R1").await.unwrap().is_none());
}

#[tokio::test]
async fn history_drops_idless_rows_and_signals_a_full_page() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/huddles.history"))
        .respond_with(json(fixture("history.json")))
        .mount(&server)
        .await;
    let h = client(&server)
        .huddles_history(Priority::Visible)
        .await
        .unwrap();
    assert_eq!(h.rooms.len(), 4);
    assert!(!h.truncated);

    let rows: Vec<String> = (0..30)
        .map(|i| format!(r#"{{"id":"R{i:07}","channels":["C1"]}}"#))
        .collect();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/huddles.history"))
        .respond_with(json(format!(
            r#"{{"ok":true,"huddles":[{}]}}"#,
            rows.join(",")
        )))
        .mount(&server)
        .await;
    let h = client(&server)
        .huddles_history(Priority::Visible)
        .await
        .unwrap();
    assert!(h.truncated, "a full page may hide older rows");
}

fn active_exchange(name: &str) -> serde_json::Value {
    let raw = std::fs::read_to_string(format!(
        "{}/tests/fixtures/huddles-active/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    serde_json::from_str(&raw).unwrap()
}

fn edge_client(server: &MockServer) -> WebClient {
    let mut cfg = ClientConfig::for_workspace(&Url::parse(&server.uri()).unwrap());
    cfg.timeout = Duration::from_secs(5);
    cfg.retry_base_delay = Duration::from_millis(10);
    cfg.edge_base = Url::parse(&format!("{}/cache/", server.uri())).unwrap();
    WebClient::new(
        cfg,
        XoxcToken::parse("xoxc-1-2-3-abcdef").unwrap(),
        SessionCookie::parse("xoxd-secretcookie%2Fvalue").unwrap(),
    )
    .unwrap()
}

/// Replays the 2026-11-18 `huddles/list` call the web client makes on page load: a body with
/// only the token, no channel ids, and every running huddle in the response.
#[tokio::test]
async fn list_replays_the_edge_call_and_parses_every_running_huddle() {
    let ex = active_exchange("0205-post.json");
    assert_eq!(
        ex["request"]["body"]["json"].as_object().unwrap().len(),
        1,
        "the web client sends only the token"
    );
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/cache/T0000002/huddles/list"))
        .and(wiremock::matchers::query_param("_x_app_name", "client"))
        .and(wiremock::matchers::header(
            "content-type",
            "text/plain;charset=UTF-8",
        ))
        .and(wiremock::matchers::body_json(serde_json::json!({
            "token": "xoxc-1-2-3-abcdef",
        })))
        .respond_with(json(ex["response"]["body"]["json"].to_string()))
        .expect(1)
        .mount(&server)
        .await;
    let rooms = edge_client(&server)
        .huddles_list("T0000002", Priority::Visible)
        .await
        .unwrap();
    assert_eq!(rooms.len(), 1);
    let r = &rooms[0];
    assert_eq!(r.id, "R0000014");
    assert_eq!(r.channels, ["C0000010"]);
    assert_eq!(r.created_by.as_deref(), Some("U0000013"));
    assert_eq!(r.date_start, 1_794_995_685);
    assert!(r.is_active() && !r.is_dm_call);
}

/// The per-channel `huddles/info` response has the same shape; a DM huddle parses as one.
#[tokio::test]
async fn info_entry_shape_parses_a_ringing_dm_huddle() {
    let ex = active_exchange("0002-post.json");
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/cache/T0000002/huddles/list"))
        .respond_with(json(ex["response"]["body"]["json"].to_string()))
        .mount(&server)
        .await;
    let rooms = edge_client(&server)
        .huddles_list("T0000002", Priority::Visible)
        .await
        .unwrap();
    let r = &rooms[0];
    assert_eq!(r.id, "R0000011");
    assert_eq!(r.channels, ["D0000012"]);
    assert!(r.is_dm_call && r.is_active());
    assert_eq!(r.pending_invitees, ["U0000013"]);
    assert_eq!(r.invite_status["U0000013"], "pending");
    assert!(r.declined_invitees().is_empty());
}

#[test]
fn invite_status_tolerates_odd_shapes_and_flags_declines() {
    let room = |extra: serde_json::Value| {
        let mut v = serde_json::json!({"id": "R1"});
        v["last_invite_status_by_user"] = extra;
        slack_api::Room::parse(&v).unwrap()
    };
    for odd in [
        serde_json::json!(null),
        serde_json::json!([]),
        serde_json::json!("x"),
        serde_json::json!({}),
    ] {
        assert!(room(odd).invite_status.is_empty());
    }
    let r = room(serde_json::json!({
        "U1": "pending", "U2": "declined", "U3": "REJECTED", "U4": null, "U5": 3, "": "declined"
    }));
    assert_eq!(r.invite_status.len(), 3);
    assert_eq!(r.declined_invitees(), ["U2", "U3"]);
}

/// Every `name=value` form field of the one request the server got, in a map.
async fn form_of(server: &MockServer) -> std::collections::BTreeMap<String, String> {
    let reqs = server.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 1);
    let body = String::from_utf8_lossy(&reqs[0].body).to_string();
    body.split("name=\"")
        .skip(1)
        .filter_map(|p| {
            let (k, rest) = p.split_once("\"\r\n\r\n")?;
            let (v, _) = rest.split_once("\r\n")?;
            Some((k.to_string(), v.to_string()))
        })
        .collect()
}

#[tokio::test]
async fn rooms_notify_member_sends_the_web_client_params() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/rooms.notifyMember"))
        .respond_with(json(r#"{"ok":true}"#.into()))
        .expect(1)
        .mount(&server)
        .await;
    client(&server)
        .rooms_notify_member("C0000005", "U0000002")
        .await
        .unwrap();
    let f = form_of(&server).await;
    for (k, v) in [
        ("channel_id", "C0000005"),
        ("user_id", "U0000002"),
        ("_x_reason", "huddle-notify-member"),
        ("_x_mode", "online"),
        ("_x_app_name", "client"),
        ("_x_sonic", "true"),
    ] {
        assert_eq!(f.get(k).map(String::as_str), Some(v), "param {k}");
    }
}

#[tokio::test]
async fn rooms_notify_member_surfaces_a_slack_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/rooms.notifyMember"))
        .respond_with(json(
            r#"{"ok":false,"error":"user_is_external_guest"}"#.into(),
        ))
        .mount(&server)
        .await;
    let e = client(&server)
        .rooms_notify_member("C0000005", "U0000002")
        .await
        .unwrap_err();
    assert!(format!("{e:?}").contains("user_is_external_guest"), "{e:?}");
}

#[tokio::test]
async fn rooms_invite_response_sends_the_decline_params() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/rooms.inviteResponse"))
        .respond_with(json(r#"{"ok":true}"#.into()))
        .expect(1)
        .mount(&server)
        .await;
    client(&server)
        .rooms_invite_response("D0000012", "R0000011", "decline")
        .await
        .unwrap();
    let f = form_of(&server).await;
    for (k, v) in [
        ("response", "decline"),
        ("channel_id", "D0000012"),
        ("room_id", "R0000011"),
        ("_x_reason", "respond-to-huddle-invite"),
    ] {
        assert_eq!(f.get(k).map(String::as_str), Some(v), "param {k}");
    }
}

#[tokio::test]
async fn edge_call_rejects_a_team_that_would_leave_the_edge_base() {
    let server = MockServer::start().await;
    let c = edge_client(&server);
    for team in ["//evil.example", "../x", "T1/../../x", "t1", "T1?x=1", ""] {
        let r = c.huddles_list(team, Priority::Visible).await;
        assert!(
            matches!(r, Err(slack_api::ApiError::Config(_))),
            "{team:?}: {r:?}"
        );
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

fn join_body() -> serde_json::Value {
    serde_json::from_str(&fixture("rooms-join-native.json")).unwrap()
}

/// The video and content capabilities a `rooms.join` body gives the attendee.
async fn join_capabilities(body: serde_json::Value) -> (Capability, Capability) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/rooms.join"))
        .respond_with(json(body.to_string()))
        .mount(&server)
        .await;
    let j = client(&server).rooms_join("C0000005").await.unwrap();
    (j.video, j.content)
}

fn set_capabilities(
    body: &mut serde_json::Value,
    video: serde_json::Value,
    content: serde_json::Value,
) {
    let caps = body
        .pointer_mut("/call/free_willy/attendee/Capabilities")
        .unwrap()
        .as_object_mut()
        .unwrap();
    caps.insert("Video".into(), video);
    caps.insert("Content".into(), content);
}

#[tokio::test]
async fn rooms_join_reads_video_and_content_capabilities() {
    assert_eq!(
        join_capabilities(join_body()).await,
        (Capability::SendReceive, Capability::SendReceive),
        "the fixture grants both"
    );
}

#[tokio::test]
async fn rooms_join_capability_variants_and_case() {
    let mut body = join_body();
    set_capabilities(&mut body, "Receive".into(), "None".into());
    assert_eq!(
        join_capabilities(body).await,
        (Capability::Receive, Capability::None)
    );

    let mut body = join_body();
    set_capabilities(&mut body, "Send".into(), "sendreceive".into());
    assert_eq!(
        join_capabilities(body).await,
        (Capability::Send, Capability::SendReceive)
    );

    let mut body = join_body();
    set_capabilities(&mut body, "none".into(), "SEND".into());
    assert_eq!(
        join_capabilities(body).await,
        (Capability::None, Capability::Send)
    );
}

#[tokio::test]
async fn rooms_join_capability_defaults_to_send_receive() {
    // Missing object, null object, null value, non-string, unknown string and missing keys all
    // fall back to the media service's default and never fail the join.
    let mut body = join_body();
    body.pointer_mut("/call/free_willy/attendee")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .remove("Capabilities");
    assert_eq!(
        join_capabilities(body).await,
        (Capability::SendReceive, Capability::SendReceive)
    );

    let mut body = join_body();
    *body
        .pointer_mut("/call/free_willy/attendee/Capabilities")
        .unwrap() = serde_json::Value::Null;
    assert_eq!(
        join_capabilities(body).await,
        (Capability::SendReceive, Capability::SendReceive)
    );

    let mut body = join_body();
    set_capabilities(&mut body, serde_json::Value::Null, 7.into());
    assert_eq!(
        join_capabilities(body).await,
        (Capability::SendReceive, Capability::SendReceive)
    );

    let mut body = join_body();
    set_capabilities(&mut body, "Listen".into(), "Some".into());
    assert_eq!(
        join_capabilities(body).await,
        (Capability::SendReceive, Capability::SendReceive)
    );

    let mut body = join_body();
    let caps = body
        .pointer_mut("/call/free_willy/attendee/Capabilities")
        .unwrap()
        .as_object_mut()
        .unwrap();
    caps.remove("Video");
    caps.remove("Content");
    assert_eq!(
        join_capabilities(body).await,
        (Capability::SendReceive, Capability::SendReceive)
    );
}

/// Starting a huddle where none runs is `rooms.join` too: the web client sends
/// the join params with `_x_reason=calls-api/joinRoom` (2026-12-11 capture).
#[tokio::test]
async fn rooms_start_sends_the_web_client_start_params() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/rooms.join"))
        .respond_with(json(fixture("rooms-join-start.json")))
        .mount(&server)
        .await;
    let j = client(&server).rooms_start("C0000005").await.unwrap();
    assert_eq!(j.meeting_id, "00000000-0000-4000-8000-000000000002");
    let reqs = server.received_requests().await.unwrap();
    let body = String::from_utf8_lossy(&reqs[0].body).to_string();
    for (k, v) in [
        ("channel_id", "C0000005"),
        ("regions", "eu-west-3"),
        ("multidevice", "false"),
        ("_x_reason", "calls-api/joinRoom"),
        ("_x_mode", "online"),
        ("_x_app_name", "client"),
        ("_x_sonic", "true"),
    ] {
        let part = format!("name=\"{k}\"\r\n\r\n{v}\r\n");
        assert!(body.contains(&part), "missing param {k}");
    }
}

#[tokio::test]
async fn get_reads_the_threads_root_from_the_room() {
    let ex = active_exchange("0054-huddles.get.json");
    let body = ex["response"]["body"]["json"].clone();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/huddles.get"))
        .respond_with(json(body.to_string()))
        .mount(&server)
        .await;
    let r = client(&server)
        .huddles_get("R0000012")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r.thread_root_ts.as_deref(), Some("1794994794.922689"));

    let r = slack_api::Room::parse(&join_body()["huddle"]).unwrap();
    assert_eq!(r.thread_root_ts.as_deref(), Some("1790000000.000100"));

    let none = serde_json::json!({"id":"R1","thread_root_ts":""});
    assert_eq!(slack_api::Room::parse(&none).unwrap().thread_root_ts, None);
    let missing = serde_json::json!({"id":"R1"});
    assert_eq!(
        slack_api::Room::parse(&missing).unwrap().thread_root_ts,
        None
    );

    // Zeros and a dot are no thread either.
    let zeros = serde_json::json!({"id":"R1","thread_root_ts":"0000000000.000000"});
    assert_eq!(slack_api::Room::parse(&zeros).unwrap().thread_root_ts, None);
}

#[tokio::test]
async fn rooms_join_reads_the_room_id() {
    let server = MockServer::start().await;
    let body = std::fs::read_to_string(format!(
        "{}/tests/fixtures/huddles/rooms-join-native.json",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    Mock::given(method("POST"))
        .and(path("/api/rooms.join"))
        .respond_with(json(body))
        .mount(&server)
        .await;
    let j = client(&server).rooms_join("C0000005").await.unwrap();
    assert_eq!(j.room_id.as_deref(), Some("R0000040"));
}
