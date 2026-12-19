//! Profiles, status, presence, DND and notification prefs against synthetic fixtures.
//! The notification-prefs writes replay the captured `users.prefs.setNotifications` exchanges
//! (fixtures `notify-web/`); the other endpoints are unverified against a capture.

use std::time::Duration;

use slack_api::dnd::DND_TEAM_BATCH;
use slack_api::{ApiError, ClientConfig, PresenceMode, SessionCookie, WebClient, XoxcToken};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/{name}",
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

fn field(req: &Request, name: &str) -> Option<String> {
    let b = String::from_utf8_lossy(&req.body).to_string();
    let key = format!("name=\"{name}\"\r\n\r\n");
    let start = b.find(&key)? + key.len();
    let end = b[start..].find("\r\n")? + start;
    Some(b[start..end].to_string())
}

async fn mount(server: &MockServer, m: &str, body: String) {
    Mock::given(method("POST"))
        .and(path(format!("/api/{m}")))
        .respond_with(json(body))
        .mount(server)
        .await;
}

async fn mount_profile(server: &MockServer, profile: &str, info: &str) {
    mount(server, "users.profile.get", fixture(profile)).await;
    mount(server, "users.info", fixture(info)).await;
}

#[tokio::test]
async fn profile_maps_fields_and_tz() {
    let server = MockServer::start().await;
    mount_profile(&server, "people/profile_get.json", "people/user_info.json").await;
    let p = client(&server).profile_get("U0000002").await.unwrap();
    assert_eq!(p.id, "U0000002");
    assert_eq!(p.display_name, "Alex");
    assert_eq!(p.real_name, "Alex Example");
    assert_eq!(p.title, "Engineer");
    assert_eq!(p.pronouns, "they/them");
    assert_eq!(p.tz.as_deref(), Some("Europe/Madrid"));
    assert_eq!(p.status_text, "In a meeting");
    assert_eq!(p.status_emoji, ":spiral_calendar_pad:");
    assert_eq!(p.status_expiration, 1_800_000_000);
    assert_eq!(
        p.image.as_deref(),
        Some("https://files.example.test/image/192")
    );
    // Empty values dropped, sorted by label.
    assert_eq!(
        p.fields,
        vec![
            (
                "Xf0000001".to_string(),
                "Location".to_string(),
                "Remote".to_string()
            ),
            (
                "Xf0000003".to_string(),
                "Team".to_string(),
                "Zed".to_string()
            )
        ]
    );
}

#[tokio::test]
async fn profile_tolerates_nulls_and_empty_fields_array() {
    let server = MockServer::start().await;
    mount_profile(
        &server,
        "people/profile_nulls.json",
        "people/user_info_nulls.json",
    )
    .await;
    let p = client(&server).profile_get("U0000003").await.unwrap();
    assert_eq!(p.real_name, "Pat Example");
    assert_eq!(p.display_name, "");
    assert_eq!(p.tz, None);
    assert!(p.fields.is_empty());
    assert_eq!(p.status_expiration, 0);
    assert!(!p.deleted && !p.is_bot);
}

#[tokio::test]
async fn profile_error_code_stays_structured() {
    let server = MockServer::start().await;
    mount(
        &server,
        "users.profile.get",
        fixture("people/user_not_found.json"),
    )
    .await;
    mount(&server, "users.info", fixture("people/user_not_found.json")).await;
    let e = client(&server).profile_get("U0000009").await.unwrap_err();
    assert!(
        matches!(e, ApiError::Slack { ref error, .. } if error == "user_not_found"),
        "{e:?}"
    );
}

#[tokio::test]
async fn set_status_params_match_documented_form() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/users.profile.set"))
        .and(|r: &Request| {
            let Some(p) = field(r, "profile") else {
                return false;
            };
            let v: serde_json::Value = serde_json::from_str(&p).unwrap();
            v["status_text"] == "Lunch"
                && v["status_emoji"] == ":taco:"
                && v["status_expiration"] == 1_800_000_000i64
        })
        .respond_with(json(fixture("people/ok.json")))
        .expect(1)
        .mount(&server)
        .await;
    client(&server)
        .profile_set_status("Lunch", ":taco:", 1_800_000_000)
        .await
        .unwrap();
}

#[tokio::test]
async fn clear_status_sends_empty_fields_and_zero_expiry() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/users.profile.set"))
        .and(|r: &Request| {
            let v: serde_json::Value =
                serde_json::from_str(&field(r, "profile").unwrap_or_default()).unwrap_or_default();
            v["status_text"] == "" && v["status_emoji"] == "" && v["status_expiration"] == 0
        })
        .respond_with(json(fixture("people/ok.json")))
        .expect(1)
        .mount(&server)
        .await;
    client(&server).profile_set_status("", "", 0).await.unwrap();
}

#[tokio::test]
async fn bad_emoji_stays_a_slack_error() {
    let server = MockServer::start().await;
    mount(
        &server,
        "users.profile.set",
        fixture("people/status_bad_emoji.json"),
    )
    .await;
    let e = client(&server)
        .profile_set_status("x", ":nope:", 0)
        .await
        .unwrap_err();
    assert!(
        matches!(e, ApiError::Slack { ref error, .. } if error == "profile_status_set_failed_not_valid_emoji"),
        "{e:?}"
    );
}

#[tokio::test]
async fn presence_params() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/users.setPresence"))
        .and(|r: &Request| has(r, "presence", "away"))
        .respond_with(json(fixture("people/ok.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/users.setPresence"))
        .and(|r: &Request| has(r, "presence", "auto"))
        .respond_with(json(fixture("people/ok.json")))
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server);
    c.set_presence(PresenceMode::Away).await.unwrap();
    c.set_presence(PresenceMode::Auto).await.unwrap();
}

#[tokio::test]
async fn dnd_info_maps_fields_and_tolerates_nulls() {
    let server = MockServer::start().await;
    mount(&server, "dnd.info", fixture("dnd/info.json")).await;
    let d = client(&server).dnd_info().await.unwrap();
    assert!(d.dnd_enabled && d.snooze_enabled);
    assert_eq!(d.next_dnd_start_ts, 1_700_000_000);
    assert_eq!(d.next_dnd_end_ts, 1_700_030_000);
    assert_eq!(d.snooze_endtime, 1_700_001_800);

    let server = MockServer::start().await;
    mount(&server, "dnd.info", fixture("dnd/info_nulls.json")).await;
    let d = client(&server).dnd_info().await.unwrap();
    assert!(!d.dnd_enabled && !d.snooze_enabled);
    assert_eq!(d.next_dnd_start_ts, 0);
}

#[tokio::test]
async fn team_info_batches_drops_empty_ids_and_null_entries() {
    let server = MockServer::start().await;
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<usize>::new()));
    let s2 = seen.clone();
    Mock::given(method("POST"))
        .and(path("/api/dnd.teamInfo"))
        .and(move |r: &Request| {
            let n = field(r, "users").map_or(0, |u| u.split(',').count());
            s2.lock().unwrap().push(n);
            true
        })
        .respond_with(json(fixture("dnd/team_info.json")))
        .mount(&server)
        .await;
    let mut users: Vec<String> = (0..DND_TEAM_BATCH + 5)
        .map(|i| format!("U{i:07}"))
        .collect();
    users.push(String::new());
    users.push("U0000000".into()); // duplicate
    let got = client(&server).dnd_team_info(&users).await.unwrap();
    let sizes = seen.lock().unwrap().clone();
    assert_eq!(
        sizes,
        vec![DND_TEAM_BATCH, 5],
        "bounded batches, no empties or dupes"
    );
    // The fixture answers each batch the same way: two real entries, the empty id
    // and the null entry dropped.
    let ids: Vec<&str> = got.iter().map(|(u, _)| u.as_str()).collect();
    assert_eq!(ids, vec!["U0000002", "U0000003"]);
    assert!(got[0].1.dnd_enabled);
}

#[tokio::test]
async fn team_info_without_users_sends_nothing() {
    let server = MockServer::start().await;
    let got = client(&server).dnd_team_info(&[]).await.unwrap();
    assert!(got.is_empty());
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn snooze_and_end_params() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/dnd.setSnooze"))
        .and(|r: &Request| has(r, "num_minutes", "30"))
        .respond_with(json(fixture("dnd/snooze_ok.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/dnd.endSnooze"))
        .respond_with(json(fixture("dnd/end_ok.json")))
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server);
    let d = c.dnd_set_snooze(30).await.unwrap();
    assert!(d.snooze_enabled);
    assert_eq!(d.snooze_endtime, 1_700_001_800);
    let d = c.dnd_end_snooze().await.unwrap();
    assert!(!d.snooze_enabled);
}

#[tokio::test]
async fn end_snooze_not_active_stays_a_slack_error() {
    let server = MockServer::start().await;
    mount(&server, "dnd.endSnooze", fixture("dnd/end_not_active.json")).await;
    let e = client(&server).dnd_end_snooze().await.unwrap_err();
    assert!(
        matches!(e, ApiError::Slack { ref error, .. } if error == "snooze_not_active"),
        "{e:?}"
    );
}

#[tokio::test]
async fn prefs_json_maps_levels_and_mutes() {
    let server = MockServer::start().await;
    mount(&server, "users.prefs.get", fixture("prefs/get.json")).await;
    let p = client(&server).prefs_get().await.unwrap();
    let by = |id: &str| p.channels.iter().find(|c| c.id == id).cloned();
    let c1 = by("C0000001").unwrap();
    assert_eq!(c1.desktop.as_deref(), Some("mentions"));
    assert!(!c1.muted);
    let c2 = by("C0000002").unwrap();
    assert_eq!(c2.desktop.as_deref(), Some("nothing"));
    assert!(c2.muted);
    // Muted only through the muted_channels list.
    let c3 = by("C0000003").unwrap();
    assert_eq!(c3.desktop, None);
    assert!(c3.muted);
    // Empty ids and null entries are dropped.
    assert!(p.channels.iter().all(|c| !c.id.is_empty()));
    assert!(by("C0000009").is_none());
    assert_eq!(p.channels.len(), 3);
}

#[tokio::test]
async fn prefs_entry_mute_flag_wins_over_the_muted_channels_list() {
    let server = MockServer::start().await;
    mount(
        &server,
        "users.prefs.get",
        r#"{"ok":true,"prefs":{"all_notifications_prefs":"{\"channels\":{\"C0000001\":{\"desktop\":\"everything\",\"muted\":false},\"C0000002\":{\"desktop\":\"everything\"}}}","muted_channels":"C0000001,C0000002"}}"#.to_string(),
    )
    .await;
    let p = client(&server).prefs_get().await.unwrap();
    let by = |id: &str| p.channels.iter().find(|c| c.id == id).cloned().unwrap();
    // Unmuted in its entry: the stale list does not mute it again.
    assert!(!by("C0000001").muted);
    // No flag in its entry: the list still mutes it.
    assert!(by("C0000002").muted);
}

#[tokio::test]
async fn set_notifications_reply_without_prefs_is_still_a_success() {
    let server = MockServer::start().await;
    mount_set_notifications(&server, r#"{"ok":true}"#.to_string()).await;
    let p = client(&server)
        .prefs_set_notifications("C0000001", "everything", false)
        .await
        .unwrap();
    assert!(p.channels.is_empty());
}

#[tokio::test]
async fn prefs_flat_shape_and_nulls_and_garbage() {
    let server = MockServer::start().await;
    mount(&server, "users.prefs.get", fixture("prefs/get_flat.json")).await;
    let p = client(&server).prefs_get().await.unwrap();
    assert_eq!(p.channels.len(), 1);
    assert_eq!(p.channels[0].desktop.as_deref(), Some("everything"));

    let server = MockServer::start().await;
    mount(&server, "users.prefs.get", fixture("prefs/get_nulls.json")).await;
    assert!(
        client(&server)
            .prefs_get()
            .await
            .unwrap()
            .channels
            .is_empty()
    );

    let server = MockServer::start().await;
    mount(
        &server,
        "users.prefs.get",
        fixture("prefs/get_garbage.json"),
    )
    .await;
    let p = client(&server).prefs_get().await.unwrap();
    assert_eq!(p.channels.len(), 1, "the muted list still counts");
    assert!(p.channels[0].muted);
}

fn notify_web(name: &str) -> serde_json::Value {
    serde_json::from_str(&fixture(&format!("notify-web/{name}"))).unwrap()
}

/// The captured response body of a `users.prefs.setNotifications` exchange.
fn captured_response(name: &str) -> String {
    notify_web(name)["response"]["body"]["json"].to_string()
}

/// The form fields of a captured request, as (name, value).
fn captured_form(name: &str) -> Vec<(String, String)> {
    notify_web(name)["request"]["body"]["form"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p[0].as_str().unwrap().to_string(),
                p[1].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

/// The `prefs` array of a captured request with the redacted names resolved.
fn captured_prefs(name: &str) -> serde_json::Value {
    let raw = captured_form(name)
        .into_iter()
        .find(|(k, _)| k == "prefs")
        .unwrap()
        .1;
    let mut v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    for p in v.as_array_mut().unwrap() {
        let resolved = match p["name"].as_str().unwrap() {
            "Name 43" => "desktop",
            "Name 44" => "follow_all_threads",
            "Name 45" => "suppress_at_channel",
            "Name 46" => "muted",
            "Name 47" => "badge_all_unreads",
            other => other,
        };
        p["name"] = resolved.into();
    }
    v
}

async fn mount_set_notifications(server: &MockServer, body: String) {
    mount(server, "users.prefs.setNotifications", body).await;
}

async fn sent_set_notifications(server: &MockServer) -> Request {
    let reqs = server.received_requests().await.unwrap();
    let mut it = reqs
        .into_iter()
        .filter(|r| r.url.path() == "/api/users.prefs.setNotifications");
    let r = it.next().expect("one call");
    assert!(it.next().is_none(), "exactly one call");
    r
}

#[tokio::test]
async fn set_notifications_sends_what_the_web_client_sends() {
    // Mentions-only capture: desktop level with sync, top-level sync true.
    let server = MockServer::start().await;
    mount_set_notifications(
        &server,
        captured_response("0001-users.prefs.setNotifications.json"),
    )
    .await;
    client(&server)
        .prefs_set_notifications("C0000002", "mentions_dms", false)
        .await
        .unwrap();
    let r = sent_set_notifications(&server).await;
    for (k, v) in [
        ("global", "false"),
        ("channel_ids", "C0000002"),
        ("sync", "true"),
        (
            "_x_reason",
            "prefs-store/setMultiChannelNotificationOverride",
        ),
    ] {
        assert!(has(&r, k, v), "{k}={v}");
    }
    let prefs: serde_json::Value = serde_json::from_str(&field(&r, "prefs").unwrap()).unwrap();
    assert_eq!(
        prefs,
        serde_json::json!([
            {"name": "desktop", "value": "mentions_dms", "sync": true},
            {"name": "muted", "value": "false", "sync": false},
        ])
    );
    // The captured request carried the same desktop entry.
    let captured = captured_prefs("0001-users.prefs.setNotifications.json");
    assert_eq!(captured[0], prefs[0]);
    let captured = captured_prefs("0004-users.prefs.setNotifications.json");
    assert_eq!(captured[0]["value"], "everything");
    assert_eq!(captured[0]["sync"], true);
}

#[tokio::test]
async fn set_notifications_sends_the_mute_flag_as_a_string() {
    let server = MockServer::start().await;
    mount_set_notifications(
        &server,
        captured_response("0002-users.prefs.setNotifications.json"),
    )
    .await;
    client(&server)
        .prefs_set_notifications("C0000002", "default", true)
        .await
        .unwrap();
    let r = sent_set_notifications(&server).await;
    let prefs: serde_json::Value = serde_json::from_str(&field(&r, "prefs").unwrap()).unwrap();
    assert_eq!(
        prefs[1],
        serde_json::json!({"name": "muted", "value": "true", "sync": false})
    );
    assert_eq!(prefs[0]["value"], "default");
}

#[tokio::test]
async fn set_notifications_parses_the_object_response() {
    let server = MockServer::start().await;
    mount_set_notifications(
        &server,
        captured_response("0004-users.prefs.setNotifications.json"),
    )
    .await;
    let p = client(&server)
        .prefs_set_notifications("C0000002", "everything", false)
        .await
        .unwrap();
    assert_eq!(p.channels.len(), 1);
    assert_eq!(p.channels[0].id, "C0000002");
    assert_eq!(p.channels[0].desktop.as_deref(), Some("everything"));
    assert!(!p.channels[0].muted);
    assert!(p.keywords.is_empty());
}

#[tokio::test]
async fn set_notifications_response_keywords_and_mentions_dms_level() {
    let server = MockServer::start().await;
    mount_set_notifications(
        &server,
        r#"{"ok":true,"all_notifications_prefs":{"channels":{"C0000002":{"desktop":"mentions_dms","muted":true}},"global":{"global_keywords":" deploy, ,Oncall,deploy "}}}"#
            .to_string(),
    )
    .await;
    let p = client(&server)
        .prefs_set_notifications("C0000002", "mentions_dms", true)
        .await
        .unwrap();
    assert_eq!(p.channels[0].desktop.as_deref(), Some("mentions_dms"));
    assert!(p.channels[0].muted);
    assert_eq!(p.keywords, vec!["deploy".to_string(), "Oncall".to_string()]);
}

#[tokio::test]
async fn set_notifications_error_is_surfaced() {
    let server = MockServer::start().await;
    mount_set_notifications(
        &server,
        r#"{"ok":false,"error":"channel_not_found"}"#.to_string(),
    )
    .await;
    let r = client(&server)
        .prefs_set_notifications("C0000002", "everything", false)
        .await;
    assert!(r.is_err());
}

#[tokio::test]
async fn prefs_get_reads_global_keywords_and_highlight_words() {
    let server = MockServer::start().await;
    mount(
        &server,
        "users.prefs.get",
        r#"{"ok":true,"prefs":{"all_notifications_prefs":"{\"channels\":{},\"global\":{\"global_keywords\":\"alpha, beta\"}}","muted_channels":"","highlight_words":"beta,gamma, "}}"#.to_string(),
    )
    .await;
    let p = client(&server).prefs_get().await.unwrap();
    assert_eq!(
        p.keywords,
        vec!["alpha".to_string(), "beta".to_string(), "gamma".to_string()]
    );
}

#[tokio::test]
async fn pref_change_value_parses_like_the_response() {
    // The realtime frame carries the same object as a JSON string.
    let frame: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(format!(
            "{}/../realtime/tests/fixtures/notify-web/ws-0008-pref_change.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap(),
    )
    .unwrap();
    let value = frame["data"]["json"]["value"].as_str().unwrap();
    let all: serde_json::Value = serde_json::from_str(value).unwrap();
    assert_eq!(all["channels"]["C0000002"]["desktop"], "everything");
    let server = MockServer::start().await;
    mount_set_notifications(
        &server,
        serde_json::json!({"ok": true, "all_notifications_prefs": all}).to_string(),
    )
    .await;
    let p = client(&server)
        .prefs_set_notifications("C0000002", "everything", false)
        .await
        .unwrap();
    assert_eq!(p.channels[0].desktop.as_deref(), Some("everything"));
}

// Edit own profile and photo: fixtures `profile/0003`, `0007`..`0010` (captured 2026-12-14).

fn profile_fixture(name: &str) -> serde_json::Value {
    serde_json::from_str(&fixture(&format!("profile/{name}"))).unwrap()
}

fn response_of(name: &str) -> String {
    profile_fixture(name)["response"]["body"]["json"].to_string()
}

fn req_of(server_requests: Vec<Request>, m: &str) -> Request {
    server_requests
        .into_iter()
        .find(|r| r.url.path() == format!("/api/{m}"))
        .unwrap()
}

#[tokio::test]
async fn profile_set_sends_only_the_present_keys() {
    let server = MockServer::start().await;
    mount(
        &server,
        "users.profile.set",
        response_of("0007-users.profile.set.json"),
    )
    .await;
    let edit = slack_api::ProfileEditRaw {
        display_name: Some("Name 6".into()),
        title: Some("lorem ipsum".into()),
        fields: vec![("Xf0CJX2MS9SQ".into(), "Recon tester".into())],
        ..Default::default()
    };
    client(&server).profile_set(&edit).await.unwrap();
    let req = req_of(
        server.received_requests().await.unwrap(),
        "users.profile.set",
    );
    let sent: serde_json::Value = serde_json::from_str(&field(&req, "profile").unwrap()).unwrap();
    assert_eq!(
        sent,
        serde_json::json!({
            "display_name": "Name 6",
            "title": "lorem ipsum",
            "fields": {"Xf0CJX2MS9SQ": {"value": "Recon tester", "alt": ""}}
        })
    );
}

#[tokio::test]
async fn profile_set_leaves_out_empty_fields_and_unset_keys() {
    let server = MockServer::start().await;
    mount(
        &server,
        "users.profile.set",
        response_of("0007-users.profile.set.json"),
    )
    .await;
    let edit = slack_api::ProfileEditRaw {
        pronouns: Some(String::new()),
        ..Default::default()
    };
    client(&server).profile_set(&edit).await.unwrap();
    let req = req_of(
        server.received_requests().await.unwrap(),
        "users.profile.set",
    );
    let sent: serde_json::Value = serde_json::from_str(&field(&req, "profile").unwrap()).unwrap();
    assert_eq!(sent, serde_json::json!({"pronouns": ""}));
}

#[tokio::test]
async fn team_profile_fields_keeps_editable_text_fields_in_order() {
    let server = MockServer::start().await;
    mount(
        &server,
        "team.profile.get",
        response_of("0003-team.profile.get.json"),
    )
    .await;
    let defs = client(&server).team_profile_fields().await.unwrap();
    // date, hidden, protected, scim-managed and file fields are dropped.
    let ids: Vec<_> = defs.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids, ["Xf0CJRMDKADC"]);
}

#[tokio::test]
async fn team_profile_fields_sorts_by_ordering_and_caps() {
    let server = MockServer::start().await;
    let mut fields = vec![];
    for i in (0..70).rev() {
        fields.push(serde_json::json!({
            "id": format!("X{i}"), "label": format!("L{i}"), "hint": "h", "type": "text",
            "is_hidden": false, "ordering": i,
            "options": {"is_protected": false, "is_scim": false},
            "permissions": {"ui": true}
        }));
    }
    mount(
        &server,
        "team.profile.get",
        serde_json::json!({"ok": true, "profile": {"fields": fields}}).to_string(),
    )
    .await;
    let defs = client(&server).team_profile_fields().await.unwrap();
    assert_eq!(defs.len(), 50);
    assert_eq!(defs[0].id, "X0");
    assert_eq!(defs[49].id, "X49");
    assert_eq!(defs[0].hint, "h");
}

#[tokio::test]
async fn prepare_photo_uploads_the_image_part() {
    let server = MockServer::start().await;
    mount(
        &server,
        "users.preparePhoto",
        response_of("0008-users.preparePhoto.json"),
    )
    .await;
    let id = client(&server)
        .prepare_photo(b"\x89PNGdata".to_vec(), "me.png", "image/png")
        .await
        .unwrap();
    assert_eq!(id, "12886945389943");
    let req = req_of(
        server.received_requests().await.unwrap(),
        "users.preparePhoto",
    );
    let body = String::from_utf8_lossy(&req.body).to_string();
    assert!(
        body.contains("name=\"image\"; filename=\"me.png\""),
        "{body}"
    );
    assert!(body.contains("content-type: image/png") || body.contains("Content-Type: image/png"));
    assert!(has(&req, "token", "xoxc-1-2-3-abcdef"));
}

#[tokio::test]
async fn set_photo_sends_the_id_and_square_crop() {
    let server = MockServer::start().await;
    mount(
        &server,
        "users.setPhoto",
        response_of("0009-users.setPhoto.json"),
    )
    .await;
    client(&server)
        .set_photo("12886945389943", 0, 0, 512)
        .await
        .unwrap();
    let req = req_of(server.received_requests().await.unwrap(), "users.setPhoto");
    assert!(has(&req, "id", "12886945389943"));
    assert!(has(&req, "crop_x", "0"));
    assert!(has(&req, "crop_y", "0"));
    assert!(has(&req, "crop_w", "512"));
}

#[tokio::test]
async fn delete_photo_sends_no_params_and_maps_errors() {
    let server = MockServer::start().await;
    mount(
        &server,
        "users.deletePhoto",
        response_of("0010-users.deletePhoto.json"),
    )
    .await;
    client(&server).delete_photo().await.unwrap();
    let server = MockServer::start().await;
    mount(
        &server,
        "users.deletePhoto",
        r#"{"ok":false,"error":"not_allowed"}"#.to_string(),
    )
    .await;
    let e = client(&server).delete_photo().await.unwrap_err();
    assert!(
        matches!(e, ApiError::Slack { ref error, .. } if error == "not_allowed"),
        "{e:?}"
    );
}
