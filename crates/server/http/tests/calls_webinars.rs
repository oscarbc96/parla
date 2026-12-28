//! Webinars (P 9.5.5, design `2026-11-29-call-webinars-design.md`): the
//! stage and the audience, roles, hands, Q&A, summed reactions, guests
//! straight into the audience, the relay's rights per role and the passive
//! E2EE membership of attendees.

use test_support as common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use common::http::{Client, Events, Got, Opts, TestServer};
use futures_util::{SinkExt, StreamExt};
use parla_server_ext::{MediaJoinRequest, MediaRights, OrgContext, OrgResolver};
use protobuf::Message as _;
use protocol::ErrorCode;
use serde_json::{Value, json};
use server_http::http::webinars;
use server_http::media::RelayConfig;
use server_http::orgs::DevTokens;
use server_http::store::{
    ManualClock, OpenOptions, RoleChange, SqliteStorage, Storage, seed_demo, sql,
};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use videocall_types::protos::media_packet::MediaPacket;
use videocall_types::protos::media_packet::media_packet::MediaType;
use videocall_types::protos::meeting_packet::MeetingPacket;
use videocall_types::protos::packet_wrapper::PacketWrapper;
use videocall_types::protos::packet_wrapper::packet_wrapper::PacketType;

pub(crate) type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub(crate) const SUITE: &str = "mls1-0x0001+sframe-0x0004";

pub(crate) fn opts_with(cfg: RelayConfig) -> Opts {
    Opts {
        tweak: Box::new(move |c| {
            c.relay = Some(cfg.clone());
            c.web_client = Some(common::call_client());
        }),
        ..Opts::default()
    }
}

pub(crate) async fn server() -> TestServer {
    TestServer::start_with(opts_with(RelayConfig::default())).await
}

pub(crate) async fn trio(srv: &TestServer) -> (Client, Client, Client) {
    (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    )
}

/// Alice (an owner, so a manager) starts a webinar in #general.
pub(crate) async fn webinar(a: &Client, body: Value) -> Value {
    let g = a.conversation("general").await;
    let r = a.call_start(&g.id, &json!({ "webinar": body })).await;
    r.expect(201);
    r.json()
}

pub(crate) fn id_of(v: &Value) -> String {
    v["call"]["id"].as_str().expect("call id").to_owned()
}

pub(crate) async fn join(c: &Client, call: &str) -> Value {
    let r = c.call_action(call, "join").await;
    r.expect(200);
    r.json()
}

pub(crate) async fn get_call(c: &Client, call: &str) -> Value {
    c.wget(&format!("/calls/{call}")).await.expect(200).json()
}

/// The next ephemeral frame of `ty` within `within`, skipping others.
async fn frame_within(e: &mut Events, ty: &str, within: Duration) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return None;
        }
        match e.next(left).await {
            Got::Frame(f) => {
                let v = serde_json::to_value(&f).ok()?;
                if v["type"] == ty {
                    return Some(v);
                }
            }
            Got::Ping => {}
            _ => return None,
        }
    }
}

async fn frame(e: &mut Events, ty: &str) -> Value {
    frame_within(e, ty, Duration::from_secs(5))
        .await
        .unwrap_or_else(|| panic!("no `{ty}` frame"))
}

/// The next frame of `ty` that `ok` accepts, skipping others.
async fn frame_where(e: &mut Events, ty: &str, ok: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..10 {
        let f = frame(e, ty).await;
        if ok(&f) {
            return f;
        }
    }
    panic!("no matching `{ty}` frame");
}

/// Every frame of `ty` until the socket is quiet for 400 ms.
async fn frames_of(e: &mut Events, ty: &str) -> Vec<Value> {
    let mut out = vec![];
    while let Some(f) = frame_within(e, ty, Duration::from_millis(400)).await {
        out.push(f);
    }
    out
}

/// Every ephemeral frame until the socket is quiet for `quiet`.
async fn all_frames(e: &mut Events, quiet: Duration) -> Vec<Value> {
    let mut out = vec![];
    loop {
        match e.next(quiet).await {
            Got::Frame(f) => out.push(serde_json::to_value(&f).unwrap()),
            Got::Ping => {}
            _ => return out,
        }
    }
}

async fn no_frame(e: &mut Events, ty: &str) -> bool {
    frame_within(e, ty, Duration::from_millis(400))
        .await
        .is_none()
}

/// Durable events of `ty` (as JSON) until the socket is quiet.
async fn durable(e: &mut Events, ty: &str) -> Vec<Value> {
    e.settle()
        .await
        .iter()
        .map(|d| serde_json::to_value(d).unwrap())
        .filter(|v| v["event"]["type"] == ty || v["type"] == ty)
        .collect()
}

// ------------------------------------------------------------------ start

#[tokio::test]
async fn a_webinar_starts_in_a_channel_under_the_policy_and_rings_its_stage() {
    let srv = server().await;
    let (a, b, c) = trio(&srv).await;
    let caps = a.bootstrap().await.capabilities;
    assert!(caps.contains(&"call_webinars".into()), "{caps:?}");
    let g = a.conversation("general").await;

    // Not in a direct conversation.
    let dm = a.dm_with(&b).await;
    let e = a
        .call_start(&dm, &json!({ "webinar": {} }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    assert_eq!(e.error.detail["field"], "webinar");
    // Bob is no manager of #general: the default policy refuses him.
    let e = b
        .call_start(&g.id, &json!({ "webinar": {} }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["policy"], "call_webinars");
    // Too many people named, or someone outside the conversation.
    let many: Vec<String> = (0..50).map(|n| format!("u_{n}")).collect();
    let e = a
        .call_start(&g.id, &json!({ "webinar": { "panelists": many } }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    assert_eq!(e.error.detail["field"], "webinar");

    let mut live_b = b.live().await;
    let v = webinar(&a, json!({ "panelists": [b.user_id] })).await;
    assert_eq!(v["call"]["kind"], "webinar");
    assert_eq!(v["join"]["role"], "host");
    assert_eq!(v["call"]["webinar"]["qa"], true);
    assert_eq!(v["call"]["webinar"]["roles"][&a.user_id], "host");
    assert_eq!(v["call"]["webinar"]["roles"][&b.user_id], "panelist");
    assert_eq!(v["call"]["webinar"]["attendees"], 0);
    assert_eq!(v["call"]["ringing"], json!([b.user_id]));
    let call = id_of(&v);
    let rings = durable(&mut live_b, "call_ring").await;
    assert_eq!(rings.len(), 1, "the panelist is rung, from the starter");

    // One active call: another webinar is a conflict, a plain start joins.
    a.call_start(&g.id, &json!({ "webinar": {} }))
        .await
        .expect_error(409, ErrorCode::Conflict);
    let r = c.call_start(&g.id, &json!({})).await;
    r.expect(200);
    assert_eq!(r.json()["join"]["role"], "attendee");
    assert_eq!(r.json()["call"]["id"], call.as_str());
    // Bob, named, joins on stage.
    let j = join(&b, &call).await;
    assert_eq!(j["join"]["role"], "panelist");
    assert_eq!(
        j["call"]["participants"],
        json!([a.user_id, b.user_id]),
        "the stage only"
    );

    // The setting opens webinars to every member.
    a.patch_settings(&json!({ "call_webinars": "members" }))
        .await
        .expect(200);
    let s = a.wget("/settings").await.expect(200).json();
    assert_eq!(s["call_webinars"], "members");
    a.patch_settings(&json!({ "call_webinars": "sometimes" }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // A meeting's join answer says panelist.
    let r = b.call_start(&b.dm_with(&c).await, &json!({})).await;
    r.expect(201);
    assert_eq!(r.json()["join"]["role"], "panelist");
    assert_eq!(r.json()["call"]["kind"], "meeting");
    assert!(r.json()["call"].get("webinar").is_none());
}

// ---------------------------------------------------------------- audience

#[tokio::test]
async fn attendees_are_counted_not_listed_and_raise_hands_to_the_stage() {
    let srv = server().await;
    let (a, b, c) = trio(&srv).await;
    let call = id_of(&webinar(&a, json!({})).await);
    let mut live_a = a.live().await;
    let mut live_c = c.live().await;
    let j = join(&c, &call).await;
    assert_eq!(j["join"]["role"], "attendee");
    assert!(
        !j["join"]["transports"].as_array().unwrap().is_empty(),
        "an attendee gets tickets"
    );
    assert_eq!(j["call"]["participants"], json!([a.user_id]));
    let f = frame(&mut live_a, "call_audience").await;
    assert_eq!(
        (f["attendees"].clone(), f["hands"].clone()),
        (json!(1), json!(0))
    );
    assert_eq!(f["call"], call.as_str());
    // No call_updated for an attendee's arrival.
    let updated = durable(&mut live_a, "call_updated").await;
    assert!(updated.is_empty(), "{updated:?}");
    let v = get_call(&b, &call).await;
    assert_eq!(v["webinar"]["attendees"], 1);
    assert!(
        v["states"].get(&c.user_id).is_none(),
        "states cover the stage"
    );

    // An attendee sets a hand and nothing else.
    let e = c
        .wput(&format!("/calls/{call}/state"), &json!({ "muted": false }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["role"], "attendee");
    c.wput(&format!("/calls/{call}/state"), &json!({ "hand": true }))
        .await
        .expect(204);
    let h = frame(&mut live_a, "call_hand").await;
    assert_eq!(h["user"], c.user_id.as_str());
    assert_eq!(h["hand"], true);
    let f = frame(&mut live_a, "call_audience").await;
    assert_eq!(
        (f["attendees"].clone(), f["hands"].clone()),
        (json!(1), json!(1))
    );
    assert!(
        no_frame(&mut live_c, "call_state").await,
        "no call_state for a hand"
    );

    // The stage sees the list, raised hands first; the audience does not.
    b.call_action(&call, "join").await.expect(200);
    let list = a
        .wget(&format!("/calls/{call}/attendees?limit=10"))
        .await
        .expect(200)
        .json();
    assert_eq!(list["items"][0]["user"], c.user_id.as_str());
    assert_eq!(list["items"][0]["hand"], true);
    assert!(list["items"][0]["hand_ts"].as_u64().is_some());
    assert_eq!(list["items"][1]["user"], b.user_id.as_str());
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    let page = a
        .wget(&format!("/calls/{call}/attendees?limit=1"))
        .await
        .expect(200)
        .json();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    let cursor = page["next_cursor"].as_str().expect("a cursor").to_owned();
    let rest = a
        .wget(&format!("/calls/{call}/attendees?limit=1&cursor={cursor}"))
        .await
        .expect(200)
        .json();
    assert_eq!(rest["items"][0]["user"], b.user_id.as_str());
    assert!(rest["next_cursor"].is_null());
    a.wget(&format!("/calls/{call}/attendees?limit=0"))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    c.wget(&format!("/calls/{call}/attendees"))
        .await
        .expect_error(403, ErrorCode::Forbidden);

    // Leaving changes the numbers, not the call.
    c.call_action(&call, "leave").await.expect(204);
    frame_where(&mut live_a, "call_audience", |f| {
        f["attendees"] == 1 && f["hands"] == 0
    })
    .await;
}

#[tokio::test]
async fn the_audience_is_held_to_its_limit() {
    let cfg = RelayConfig {
        webinar_attendees: 1,
        ..RelayConfig::default()
    };
    let srv = TestServer::start_with(opts_with(cfg)).await;
    let (a, b, c) = trio(&srv).await;
    let call = id_of(&webinar(&a, json!({})).await);
    join(&b, &call).await;
    let e = c
        .call_action(&call, "join")
        .await
        .expect_error(409, ErrorCode::Conflict);
    assert_eq!(e.error.detail["limit"], "attendees");
}

// ------------------------------------------------------------------ roles

#[tokio::test]
async fn roles_follow_every_rule() {
    let srv = server().await;
    let (a, b, c) = trio(&srv).await;
    let call = id_of(&webinar(&a, json!({ "panelists": [b.user_id] })).await);
    join(&b, &call).await;
    join(&c, &call).await;
    let role = |who: &str| format!("/calls/{call}/roles/{who}");
    let mut live_c = c.live().await;
    let mut live_a = a.live().await;

    // A host promotes an attendee: on stage at once, muted.
    a.wput(&role(&c.user_id), &json!({ "role": "panelist" }))
        .await
        .expect(204);
    let f = frame(&mut live_c, "call_role").await;
    assert_eq!(f["role"], "panelist");
    assert_eq!(f["by"], a.user_id.as_str());
    let v = get_call(&a, &call).await;
    assert!(
        v["participants"]
            .as_array()
            .unwrap()
            .contains(&json!(c.user_id))
    );
    assert_eq!(v["states"][&c.user_id]["muted"], true);
    assert_eq!(v["webinar"]["roles"][&c.user_id], "panelist");
    assert_eq!(v["webinar"]["attendees"], 0);
    assert_eq!(durable(&mut live_a, "call_updated").await.len(), 1);
    // The same role again: nothing happens.
    a.wput(&role(&c.user_id), &json!({ "role": "panelist" }))
        .await
        .expect(204);
    assert!(no_frame(&mut live_c, "call_role").await);

    // A panelist changes nobody else, and steps down only.
    b.wput(&role(&c.user_id), &json!({ "role": "attendee" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    b.wput(&role(&b.user_id), &json!({ "role": "host" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    b.wput(&role(&b.user_id), &json!({ "role": "attendee" }))
        .await
        .expect(204);
    // Bad role, someone not in the call.
    a.wput(&role(&c.user_id), &json!({ "role": "speaker" }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.wput(&role("u_nobody"), &json!({ "role": "panelist" }))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // The last host stays.
    let e = a
        .wput(&role(&a.user_id), &json!({ "role": "attendee" }))
        .await
        .expect_error(409, ErrorCode::Conflict);
    assert_eq!(e.error.detail["reason"], "last_host");
    // Two hosts: one may step down.
    a.wput(&role(&c.user_id), &json!({ "role": "host" }))
        .await
        .expect(204);
    a.wput(&role(&a.user_id), &json!({ "role": "panelist" }))
        .await
        .expect(204);
    // A host removes an attendee.
    c.wdelete(&format!("/calls/{call}/participants/{}", b.user_id))
        .await
        .expect(204);
    let v = get_call(&a, &call).await;
    assert_eq!(v["webinar"]["attendees"], 0);
    // The conversation manager claims the host role back for themselves.
    a.wput(&role(&a.user_id), &json!({ "role": "attendee" }))
        .await
        .expect(204);
    a.wput(&role(&a.user_id), &json!({ "role": "host" }))
        .await
        .expect(204);
    // A meeting has no roles.
    let dm = b.dm_with(&c).await;
    let m = b.call_start(&dm, &json!({})).await.json();
    let mcall = id_of(&m);
    b.wput(
        &format!("/calls/{mcall}/roles/{}", b.user_id),
        &json!({ "role": "host" }),
    )
    .await
    .expect_error(409, ErrorCode::Conflict);
}

#[tokio::test]
async fn a_promotion_past_the_stage_limit_is_refused() {
    let cfg = RelayConfig {
        max_people: 2,
        ..RelayConfig::default()
    };
    let srv = TestServer::start_with(opts_with(cfg)).await;
    let (a, b, c) = trio(&srv).await;
    let call = id_of(&webinar(&a, json!({ "panelists": [b.user_id] })).await);
    join(&b, &call).await;
    join(&c, &call).await;
    let e = a
        .wput(
            &format!("/calls/{call}/roles/{}", c.user_id),
            &json!({ "role": "panelist" }),
        )
        .await
        .expect_error(409, ErrorCode::Conflict);
    assert_eq!(e.error.detail["limit"], "stage");
}

// -------------------------------------------------------------------- Q&A

#[tokio::test]
async fn questions_are_asked_voted_and_moderated() {
    let srv = server().await;
    let (a, b, c) = trio(&srv).await;
    let call = id_of(&webinar(&a, json!({})).await);
    join(&b, &call).await;
    join(&c, &call).await;
    let qs = format!("/calls/{call}/questions");
    let mut live_a = a.live().await;
    let mut live_c = c.live().await;

    // Text rules.
    for bad in ["   ", &"x".repeat(501), "bell\u{7}"] {
        let e = b
            .wpost(&qs, &json!({ "text": bad }))
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
        assert_eq!(e.error.detail["field"], "text");
    }
    let q1 = b
        .wpost(
            &qs,
            &json!({ "text": "  When is the launch?\nAnd where?  " }),
        )
        .await;
    q1.expect(201);
    let q1 = q1.json();
    assert_eq!(q1["text"], "When is the launch?\nAnd where?");
    assert_eq!(q1["author"], b.user_id.as_str());
    assert_eq!(q1["mine"], true);
    assert_eq!(q1["state"], "open");
    let f = frame(&mut live_a, "call_question").await;
    assert_eq!(f["question"]["id"], q1["id"]);
    assert!(
        f["question"].get("mine").is_none(),
        "no reader fields in frames"
    );
    // One every ten seconds.
    let e = b
        .wpost(&qs, &json!({ "text": "again" }))
        .await
        .expect_error(429, ErrorCode::RateLimited);
    assert!(e.error.detail["retry_after_s"].as_u64().is_some());
    // Anonymous: nobody sees the author, hosts included.
    let q2 = c
        .wpost(&qs, &json!({ "text": "Is it free?", "anonymous": true }))
        .await
        .json();
    assert!(q2.get("author").is_none());
    assert_eq!(q2["mine"], true);
    let list = a.wget(&qs).await.expect(200).json();
    let anon = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["id"] == q2["id"])
        .unwrap();
    assert!(anon.get("author").is_none());
    assert!(anon.get("mine").is_none());

    // Votes: idempotent, never one's own, counted once a second.
    let q2id = q2["id"].as_str().unwrap();
    let vote = format!("{qs}/{q2id}/vote");
    a.wput(&vote, &json!({})).await.expect(204);
    a.wput(&vote, &json!({})).await.expect(204);
    b.wput(&vote, &json!({})).await.expect(204);
    let e = c
        .wput(&vote, &json!({}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    assert_eq!(e.error.detail["reason"], "own");
    let mut seen = 0;
    for _ in 0..3 {
        let f = frame(&mut live_c, "call_question_votes").await;
        seen = f["votes"][q2id].as_u64().unwrap();
        if seen == 2 {
            break;
        }
    }
    assert_eq!(seen, 2);
    // Sorted: open by votes, then time.
    let list = b.wget(&qs).await.expect(200).json();
    assert_eq!(list["items"][0]["id"], q2["id"]);
    assert_eq!(list["items"][0]["votes"], 2);
    assert_eq!(list["items"][0]["voted"], true);
    a.delete(&a.wpath(&vote)).await.expect(204);

    // Moderation: the stage only. A dismissed question leaves the
    // audience's list but its author's.
    let q1id = q1["id"].as_str().unwrap();
    c.wpatch(&format!("{qs}/{q1id}"), &json!({ "state": "answered" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let r = a
        .wpatch(&format!("{qs}/{q1id}"), &json!({ "state": "dismissed" }))
        .await;
    r.expect(200);
    assert_eq!(r.json()["state"], "dismissed");
    let seen = frames_of(&mut live_c, "call_question").await;
    assert!(
        seen.iter().all(|f| f["question"]["state"] != "dismissed"),
        "a dismissed question is not sent to other attendees: {seen:?}"
    );
    let theirs = c.wget(&qs).await.expect(200).json();
    assert_eq!(theirs["items"].as_array().unwrap().len(), 1);
    let mine = b.wget(&qs).await.expect(200).json();
    assert_eq!(mine["items"].as_array().unwrap().len(), 2);
    let all = a.wget(&qs).await.expect(200).json();
    assert_eq!(all["items"][1]["state"], "dismissed");
    // Deleting: the author while open, or a host.
    b.wdelete(&format!("{qs}/{q2id}"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    c.wdelete(&format!("{qs}/{q2id}")).await.expect(204);
    let f = frame_where(&mut live_a, "call_question", |f| {
        f["question"]["deleted"] == true
    })
    .await;
    assert_eq!(f["question"]["id"], q2id);
    a.wdelete(&format!("{qs}/{q1id}")).await.expect(204);
    assert!(
        a.wget(&qs).await.json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn questions_need_a_webinar_with_qa_on() {
    let srv = server().await;
    let (a, b, _) = trio(&srv).await;
    let call = id_of(&webinar(&a, json!({ "qa": false })).await);
    join(&b, &call).await;
    let e = b
        .wpost(
            &format!("/calls/{call}/questions"),
            &json!({ "text": "hi" }),
        )
        .await
        .expect_error(409, ErrorCode::Conflict);
    assert_eq!(e.error.detail["reason"], "qa_off");
    a.call_action(&call, "leave").await.expect(204);
    b.call_action(&call, "leave").await.expect(204);
    // A meeting has none either.
    let dm = a.dm_with(&b).await;
    let m = id_of(&a.call_start(&dm, &json!({})).await.json());
    let e = a
        .wpost(&format!("/calls/{m}/questions"), &json!({ "text": "hi" }))
        .await
        .expect_error(409, ErrorCode::Conflict);
    assert_eq!(e.error.detail["reason"], "qa_off");
}

// -------------------------------------------------------------- reactions

#[tokio::test]
async fn the_audiences_reactions_are_summed_and_the_stages_stay_single() {
    let srv = server().await;
    let (a, b, c) = trio(&srv).await;
    let call = id_of(&webinar(&a, json!({})).await);
    join(&b, &call).await;
    join(&c, &call).await;
    let mut live_a = a.live().await;
    let mut live_b = b.live().await;
    let react = format!("/calls/{call}/reactions");
    for who in [&b, &c, &b] {
        who.wpost(&react, &json!({ "emoji": "👏" }))
            .await
            .expect(204);
    }
    let seen = all_frames(&mut live_a, Duration::from_millis(1500)).await;
    assert!(
        seen.iter().all(|f| f["type"] != "call_reaction"),
        "{seen:?}"
    );
    let sums: Vec<&Value> = seen
        .iter()
        .filter(|f| f["type"] == "call_reactions")
        .collect();
    assert!(sums.iter().all(|f| f["ts"].as_u64().is_some()));
    let total: u64 = sums
        .iter()
        .map(|f| f["counts"]["👏"].as_u64().unwrap())
        .sum();
    assert_eq!(total, 3, "{sums:?}");
    // A host's reaction is a reaction as in any call.
    a.wpost(&react, &json!({ "emoji": "🎉" })).await.expect(204);
    let f = frame(&mut live_b, "call_reaction").await;
    assert_eq!(f["user"], a.user_id.as_str());
}

// ----------------------------------------------------------------- guests

pub(crate) async fn guest_frame(ws: &mut WsStream, ty: &str) -> Value {
    for _ in 0..20 {
        match tokio::time::timeout(Duration::from_secs(5), ws.next()).await {
            Ok(Some(Ok(Ws::Text(t)))) => {
                let f: Value = serde_json::from_str(t.as_str()).unwrap();
                if f["type"] == ty {
                    return f;
                }
            }
            Ok(Some(Ok(_))) => {}
            other => panic!("no `{ty}` guest frame: {other:?}"),
        }
    }
    panic!("no `{ty}` guest frame");
}

pub(crate) async fn guest_close(ws: &mut WsStream) -> u16 {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), ws.next()).await {
            Ok(Some(Ok(Ws::Close(Some(c))))) => return u16::from(c.code),
            Ok(Some(Ok(_))) => {}
            _ => return 1006,
        }
    }
}

/// A guest from `code`, with its socket open: `(guest id, socket)`.
pub(crate) async fn guest(srv: &TestServer, code: &str, name: &str) -> (String, WsStream) {
    let anon = Client::raw(&srv.base, "");
    let r = anon
        .post_json(
            &format!("/v1/call-guests/{code}"),
            &json!({ "display_name": name }),
        )
        .await;
    r.expect(201);
    let v = r.json();
    let url = format!(
        "{}/v1/call-guests/socket",
        srv.base.replacen("http", "ws", 1)
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    ws.send(Ws::Text(
        json!({ "guest_secret": v["guest_secret"] })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    (v["guest_id"].as_str().unwrap().to_owned(), ws)
}

pub(crate) fn code_of(link: &Value) -> String {
    link["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn a_webinar_guest_goes_straight_into_the_audience() {
    let srv = server().await;
    let (a, b, _) = trio(&srv).await;
    let call = id_of(&webinar(&a, json!({ "panelists": [b.user_id] })).await);
    join(&b, &call).await;
    let links = format!("/calls/{call}/guest-links");
    // Hosts only, and max_uses within the audience.
    b.wpost(&links, &json!({}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let e = a
        .wpost(&links, &json!({ "max_uses": 501 }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    assert_eq!(e.error.detail["field"], "max_uses");
    let link = a.wpost(&links, &json!({})).await;
    link.expect(201);
    assert_eq!(link.json()["max_uses"], 100);
    let code = code_of(&link.json());

    let mut live_a = a.live().await;
    let (gid, mut gs) = guest(&srv, &code, "Dana").await;
    // No lobby: admitted at once, as an attendee, with questions on.
    let admitted = guest_frame(&mut gs, "admitted").await;
    assert_eq!(admitted["role"], "attendee");
    assert_eq!(admitted["qa"], true);
    assert!(!admitted["transports"].as_array().unwrap().is_empty());
    let p = guest_frame(&mut gs, "participants").await;
    let names: Vec<&str> = p["participants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["user"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![a.user_id.as_str(), b.user_id.as_str()],
        "the stage"
    );
    let seen = all_frames(&mut live_a, Duration::from_millis(600)).await;
    assert!(
        seen.iter().all(|f| f["type"] != "call_guest_waiting"),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|f| f["type"] == "call_audience" && f["attendees"] == 1),
        "{seen:?}"
    );
    let g = guest_frame(&mut gs, "audience").await;
    assert_eq!(g["attendees"], 1);

    // The guest raises a hand, asks, votes and reacts.
    let who = format!("guest:{gid}");
    gs.send(Ws::Text(
        json!({ "type": "hand", "up": true }).to_string().into(),
    ))
    .await
    .unwrap();
    let h = frame(&mut live_a, "call_hand").await;
    assert_eq!(h["user"], who.as_str());
    gs.send(Ws::Text(
        json!({ "type": "question", "text": "From outside?" })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let q = frame(&mut live_a, "call_question").await;
    assert_eq!(q["question"]["author"], who.as_str());
    let gq = guest_frame(&mut gs, "question").await;
    assert_eq!(gq["question"]["text"], "From outside?");
    let bq = b
        .wpost(
            &format!("/calls/{call}/questions"),
            &json!({ "text": "Mine" }),
        )
        .await
        .json();
    gs.send(Ws::Text(
        json!({ "type": "vote", "question": bq["id"], "on": true })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let v = guest_frame(&mut gs, "question_votes").await;
    assert_eq!(v["votes"][bq["id"].as_str().unwrap()], 1);
    gs.send(Ws::Text(
        json!({ "type": "reaction", "emoji": "❤️" })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let r = frame(&mut live_a, "call_reactions").await;
    assert_eq!(r["counts"]["❤️"], 1);
    let gr = guest_frame(&mut gs, "reactions").await;
    assert_eq!(gr["counts"]["❤️"], 1);

    // Brought on stage (never a host).
    let role = format!("/calls/{call}/roles/{who}");
    a.wput(&role, &json!({ "role": "host" }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.wput(&role, &json!({ "role": "panelist" }))
        .await
        .expect(204);
    let f = guest_frame(&mut gs, "role").await;
    assert_eq!(f["role"], "panelist");
    assert_eq!(f["call"], call.as_str());
    let v = get_call(&a, &call).await;
    assert_eq!(v["webinar"]["roles"][&who], "panelist");

    // A malformed audience frame closes the socket.
    gs.send(Ws::Text(
        json!({ "type": "vote", "on": 3 }).to_string().into(),
    ))
    .await
    .unwrap();
    assert_eq!(guest_close(&mut gs).await, 1008);
}

#[tokio::test]
async fn a_webinar_link_with_a_lobby_queues_and_only_hosts_admit() {
    let srv = server().await;
    let (a, b, _) = trio(&srv).await;
    let call = id_of(&webinar(&a, json!({ "panelists": [b.user_id] })).await);
    join(&b, &call).await;
    let link = a
        .wpost(
            &format!("/calls/{call}/guest-links"),
            &json!({ "lobby": true, "max_uses": 3 }),
        )
        .await
        .json();
    assert_eq!(link["max_uses"], 3);
    let (gid, mut gs) = guest(&srv, &code_of(&link), "Eve").await;
    guest_frame(&mut gs, "waiting").await;
    b.wpost(&format!("/calls/{call}/guests/{gid}/admit"), &json!({}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.wpost(&format!("/calls/{call}/guests/{gid}/admit"), &json!({}))
        .await
        .expect(204);
    let f = guest_frame(&mut gs, "admitted").await;
    assert_eq!(f["role"], "attendee");
}

// ------------------------------------------------------------------ relay

fn wrap(m: MediaPacket) -> Vec<u8> {
    PacketWrapper {
        packet_type: PacketType::MEDIA.into(),
        data: m.write_to_bytes().unwrap(),
        ..Default::default()
    }
    .write_to_bytes()
    .unwrap()
}

pub(crate) fn audio(data: &[u8]) -> Vec<u8> {
    wrap(MediaPacket {
        media_type: MediaType::AUDIO.into(),
        data: data.to_vec(),
        ..Default::default()
    })
}

pub(crate) async fn connect(j: &Value) -> WsStream {
    let t = j["join"]["transports"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["kind"] == "websocket")
        .unwrap()
        .clone();
    let (mut ws, _) = tokio_tungstenite::connect_async(t["url"].as_str().unwrap())
        .await
        .unwrap();
    ws.send(Ws::Text(t["ticket"].as_str().unwrap().to_owned().into()))
        .await
        .unwrap();
    // The session id comes first: the session is in the room.
    let first = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("a first packet");
    assert!(matches!(first, Some(Ok(Ws::Binary(_)))), "{first:?}");
    ws
}

/// Packets until one carries `fence`: `(audio data seen, meeting targets)`.
pub(crate) async fn until(ws: &mut WsStream, fence: &[u8]) -> (Vec<Vec<u8>>, Vec<String>) {
    let (mut media, mut meeting) = (vec![], vec![]);
    loop {
        let m = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("the fence arrives")
            .expect("open")
            .expect("a message");
        let Ws::Binary(b) = m else { continue };
        let w = PacketWrapper::parse_from_bytes(&b).unwrap();
        match w.packet_type.enum_value() {
            Ok(PacketType::MEETING) => {
                let p = MeetingPacket::parse_from_bytes(&w.data).unwrap();
                meeting.push(String::from_utf8(p.target_user_id).unwrap());
            }
            Ok(PacketType::MEDIA) => {
                let p = MediaPacket::parse_from_bytes(&w.data).unwrap();
                let done = p.data == fence;
                media.push(p.data);
                if done {
                    return (media, meeting);
                }
            }
            _ => {}
        }
    }
}

#[tokio::test]
async fn the_relay_drops_attendee_media_and_promotes_live() {
    let srv = server().await;
    let (a, b, c) = trio(&srv).await;
    let host = webinar(&a, json!({})).await;
    let call = id_of(&host);
    let jb = join(&b, &call).await;
    let jc = join(&c, &call).await;
    let mut wa = connect(&host).await;
    let mut wb = connect(&jb).await;
    let mut wc = connect(&jc).await;

    // Attendees' audio reaches nobody; the host's reaches them all.
    wb.send(Ws::Binary(audio(b"from bob").into()))
        .await
        .unwrap();
    wa.send(Ws::Binary(audio(b"fence 1").into())).await.unwrap();
    let (seen, meeting) = until(&mut wc, b"fence 1").await;
    assert!(!seen.contains(&b"from bob".to_vec()));
    assert!(
        !meeting.contains(&b.user_id),
        "no meeting packet names an attendee: {meeting:?}"
    );
    let (_, meeting_b) = until(&mut wb, b"fence 1").await;
    assert!(
        meeting_b.contains(&a.user_id),
        "attendees hear of the stage"
    );
    wc.send(Ws::Binary(audio(b"from carol").into()))
        .await
        .unwrap();
    let relay = srv.state.features.relay().unwrap();
    for _ in 0..50 {
        if relay.stats().no_right >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(relay.stats().no_right >= 2, "{:?}", relay.stats());

    // Promotion grants publish on the open session.
    a.wput(
        &format!("/calls/{call}/roles/{}", b.user_id),
        &json!({ "role": "panelist" }),
    )
    .await
    .expect(204);
    wb.send(Ws::Binary(audio(b"bob on stage").into()))
        .await
        .unwrap();
    let (seen, meeting) = until(&mut wa, b"bob on stage").await;
    assert!(!seen.contains(&b"from carol".to_vec()));
    assert!(
        meeting.contains(&b.user_id),
        "the stage hears of the promotion"
    );
    assert!(!meeting.contains(&c.user_id), "never of an attendee");
    // Demotion revokes it at once.
    a.wput(
        &format!("/calls/{call}/roles/{}", b.user_id),
        &json!({ "role": "attendee" }),
    )
    .await
    .expect(204);
    wb.send(Ws::Binary(audio(b"bob again").into()))
        .await
        .unwrap();
    wa.send(Ws::Binary(audio(b"fence 3").into())).await.unwrap();
    let (seen, _) = until(&mut wc, b"fence 3").await;
    assert!(!seen.contains(&b"bob again".to_vec()));
}

/// A packet of each kind only the stage sends.
fn camera_and_screen(data: &[u8]) -> [Vec<u8>; 2] {
    [MediaType::VIDEO, MediaType::SCREEN].map(|t| {
        wrap(MediaPacket {
            media_type: t.into(),
            data: data.to_vec(),
            ..Default::default()
        })
    })
}

/// Sends camera, screen and, last, audio.
pub(crate) async fn send_all(ws: &mut WsStream, data: &[u8], last: &[u8]) {
    for p in camera_and_screen(data) {
        ws.send(Ws::Binary(p.into())).await.unwrap();
    }
    ws.send(Ws::Binary(audio(last).into())).await.unwrap();
}

pub(crate) async fn set_role(a: &Client, call: &str, who: &str, role: &str) {
    a.wput(
        &format!("/calls/{call}/roles/{who}"),
        &json!({ "role": role }),
    )
    .await
    .expect(204);
}

/// Waits (a little) for the relay to have dropped `n` packets for want of
/// the right to send them.
async fn dropped_for_no_right(srv: &TestServer, n: u64) {
    let relay = srv.state.features.relay().unwrap();
    for _ in 0..50 {
        if relay.stats().no_right >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A ticket from before a move to the audience carries no right to publish.
#[tokio::test]
async fn a_move_to_the_audience_reaches_a_ticket_that_waits() {
    let srv = server().await;
    let (a, b, c) = trio(&srv).await;
    let host = webinar(&a, json!({ "panelists": [b.user_id] })).await;
    let call = id_of(&host);
    let jb = join(&b, &call).await;
    assert_eq!(jb["join"]["role"], "panelist");
    let jc = join(&c, &call).await;
    let mut wa = connect(&host).await;
    let mut wc = connect(&jc).await;

    set_role(&a, &call, &b.user_id, "attendee").await;
    let mut wb = connect(&jb).await;
    send_all(&mut wb, b"from bob", b"from bob").await;
    dropped_for_no_right(&srv, 3).await;
    wa.send(Ws::Binary(audio(b"fence").into())).await.unwrap();
    let (seen, meeting) = until(&mut wc, b"fence").await;
    assert_eq!(seen, vec![b"fence".to_vec()], "only the host is heard");
    assert!(
        !meeting.contains(&b.user_id),
        "nobody hears that he joined the stage: {meeting:?}"
    );
}

/// A ticket from before a promotion publishes.
#[tokio::test]
async fn a_promotion_reaches_a_ticket_that_waits() {
    let srv = server().await;
    let (a, b, _) = trio(&srv).await;
    let host = webinar(&a, json!({})).await;
    let call = id_of(&host);
    let jb = join(&b, &call).await;
    assert_eq!(jb["join"]["role"], "attendee");
    let mut wa = connect(&host).await;

    set_role(&a, &call, &b.user_id, "panelist").await;
    let mut wb = connect(&jb).await;
    send_all(&mut wb, b"bob's picture", b"bob's voice").await;
    let (seen, meeting) = until(&mut wa, b"bob's voice").await;
    assert_eq!(
        seen.iter().filter(|d| *d == b"bob's picture").count(),
        2,
        "camera and screen"
    );
    assert!(meeting.contains(&b.user_id), "the stage hears of him");
}

/// The same for guests, whose role a host changes too.
#[tokio::test]
async fn a_guests_role_change_reaches_a_ticket_that_waits() {
    let srv = server().await;
    let (a, _, _) = trio(&srv).await;
    let host = webinar(&a, json!({})).await;
    let call = id_of(&host);
    let link = a
        .wpost(&format!("/calls/{call}/guest-links"), &json!({}))
        .await
        .json();
    let mut wa = connect(&host).await;

    // Promoted before the media connects.
    let (gid, mut gs) = guest(&srv, &code_of(&link), "Dana").await;
    let dana = format!("guest:{gid}");
    let admitted = guest_frame(&mut gs, "admitted").await;
    assert_eq!(admitted["role"], "attendee");
    set_role(&a, &call, &dana, "panelist").await;
    let mut wd = connect(&json!({ "join": admitted })).await;
    send_all(&mut wd, b"dana's picture", b"dana's voice").await;
    let (seen, meeting) = until(&mut wa, b"dana's voice").await;
    assert_eq!(
        seen.iter().filter(|d| *d == b"dana's picture").count(),
        2,
        "camera and screen"
    );
    assert!(meeting.contains(&dana));

    // Back in the audience before the media connects, with a stage ticket.
    let (gid, mut gs) = guest(&srv, &code_of(&link), "Eve").await;
    let eve = format!("guest:{gid}");
    let mut admitted = guest_frame(&mut gs, "admitted").await;
    set_role(&a, &call, &eve, "panelist").await;
    let relay = srv.state.features.relay().unwrap();
    let org = srv.state.resolver.resolve(None, "/").expect("org").org_id;
    let (ticket, _) = relay
        .issue(&MediaJoinRequest {
            org: &org,
            room: &call,
            user: &eve,
            device: &eve,
            base: &srv.base,
            rights: MediaRights {
                publish: true,
                screen: true,
                audience: false,
            },
        })
        .expect("a ticket");
    for t in admitted["transports"].as_array_mut().unwrap() {
        t["ticket"] = json!(ticket);
    }
    set_role(&a, &call, &eve, "attendee").await;
    let mut we = connect(&json!({ "join": admitted })).await;
    send_all(&mut we, b"from eve", b"from eve").await;
    dropped_for_no_right(&srv, 3).await;
    wd.send(Ws::Binary(audio(b"fence").into())).await.unwrap();
    let (seen, meeting) = until(&mut wa, b"fence").await;
    assert_eq!(seen, vec![b"fence".to_vec()]);
    assert!(!meeting.contains(&eve), "{meeting:?}");
}

// ------------------------------------------- role changes close together

/// Commits a role change by `a` without its effects outside the store.
pub(crate) async fn commit_role(
    srv: &TestServer,
    a: &Client,
    call: &str,
    who: &str,
    role: &str,
) -> RoleChange {
    let org = srv.state.resolver.resolve(None, "/").expect("org");
    let lim = webinars::limits(&srv.state);
    let (ws, actor) = (a.ws.clone(), a.user_id.clone());
    let (call, who, role) = (call.to_owned(), who.to_owned(), role.to_owned());
    srv.state
        .commit(&org, move |s| {
            sql(s).set_call_role(&ws, &actor, &call, &who, &role, lim)
        })
        .await
        .expect("committed")
        .value
        .expect("a change")
}

/// The effects of a committed role change, as `put_role` runs them.
pub(crate) async fn announce(srv: &TestServer, change: &RoleChange) {
    let org = srv.state.resolver.resolve(None, "/").expect("org");
    webinars::announce_role(&srv.state, &org, change).await;
}

/// Two changes of `who` are committed, the second back to `role`, and the
/// effects of the first come last. The live session `ws` keeps `role`.
#[allow(clippy::too_many_arguments)]
async fn the_older_change_lands_last(
    srv: &TestServer,
    a: &Client,
    call: &str,
    who: &str,
    role: &str,
    ws: &mut WsStream,
    hears: &mut WsStream,
    host: &mut WsStream,
) {
    let other = if role == "attendee" {
        "panelist"
    } else {
        "attendee"
    };
    let first = commit_role(srv, a, call, who, other).await;
    let second = commit_role(srv, a, call, who, role).await;
    announce(srv, &second).await;
    announce(srv, &first).await;
    let relay = srv.state.features.relay().unwrap();
    let refused = relay.stats().no_right;
    send_all(ws, b"picture", b"voice").await;
    if role == "attendee" {
        dropped_for_no_right(srv, refused + 3).await;
        host.send(Ws::Binary(audio(b"fence").into())).await.unwrap();
        let (seen, _) = until(hears, b"fence").await;
        assert_eq!(seen, vec![b"fence".to_vec()], "{who} is in the audience");
    } else {
        let (seen, _) = until(hears, b"voice").await;
        assert_eq!(
            seen.iter().filter(|d| *d == b"picture").count(),
            2,
            "{who} is on stage: camera and screen"
        );
    }
}

/// A demoted member stays silent when the effects of an earlier promotion
/// come after the demotion's.
#[tokio::test]
async fn a_late_promotion_does_not_undo_a_members_demotion() {
    member_with_the_older_change_last("attendee").await;
}

/// A promoted member is heard when the effects of an earlier demotion come
/// after the promotion's.
#[tokio::test]
async fn a_late_demotion_does_not_undo_a_members_promotion() {
    member_with_the_older_change_last("panelist").await;
}

async fn member_with_the_older_change_last(role: &str) {
    let srv = server().await;
    let (a, b, c) = trio(&srv).await;
    let host = webinar(&a, json!({})).await;
    let call = id_of(&host);
    let jb = join(&b, &call).await;
    let jc = join(&c, &call).await;
    if role == "panelist" {
        set_role(&a, &call, &b.user_id, role).await;
    }
    let mut wa = connect(&host).await;
    let mut wc = connect(&jc).await;
    let mut wb = connect(&jb).await;
    the_older_change_lands_last(&srv, &a, &call, &b.user_id, role, &mut wb, &mut wc, &mut wa).await;
}

/// The same for a guest moved to the audience.
#[tokio::test]
async fn a_late_promotion_does_not_undo_a_guests_demotion() {
    guest_with_the_older_change_last("attendee").await;
}

/// The same for a guest brought on stage.
#[tokio::test]
async fn a_late_demotion_does_not_undo_a_guests_promotion() {
    guest_with_the_older_change_last("panelist").await;
}

async fn guest_with_the_older_change_last(role: &str) {
    let srv = server().await;
    let (a, _, c) = trio(&srv).await;
    let host = webinar(&a, json!({})).await;
    let call = id_of(&host);
    let jc = join(&c, &call).await;
    let link = a
        .wpost(&format!("/calls/{call}/guest-links"), &json!({}))
        .await
        .json();
    let (gid, mut gs) = guest(&srv, &code_of(&link), "Dana").await;
    let dana = format!("guest:{gid}");
    let admitted = guest_frame(&mut gs, "admitted").await;
    if role == "panelist" {
        set_role(&a, &call, &dana, role).await;
    }
    let mut wa = connect(&host).await;
    let mut wc = connect(&jc).await;
    let mut wd = connect(&json!({ "join": admitted })).await;
    the_older_change_lands_last(&srv, &a, &call, &dana, role, &mut wd, &mut wc, &mut wa).await;
}

/// Whatever the order two requests at the same moment run in, the open
/// session ends on the role the store holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn role_changes_at_the_same_moment_end_on_the_stored_role() {
    let srv = server().await;
    let (a, b, c) = trio(&srv).await;
    let host = webinar(&a, json!({})).await;
    let call = id_of(&host);
    let jb = join(&b, &call).await;
    let jc = join(&c, &call).await;
    let _wa = connect(&host).await;
    let mut wc = connect(&jc).await;
    let mut wb = connect(&jb).await;
    let relay = srv.state.features.relay().unwrap();
    for n in 0..15 {
        tokio::join!(
            set_role(&a, &call, &b.user_id, "panelist"),
            set_role(&a, &call, &b.user_id, "attendee"),
            set_role(&a, &call, &b.user_id, "panelist"),
        );
        let stored = sql(&*srv.storage())
            .call_role_of(&call, &b.user_id)
            .unwrap();
        let refused = relay.stats().no_right;
        let voice = format!("voice {n}").into_bytes();
        wb.send(Ws::Binary(audio(&voice).into())).await.unwrap();
        if stored == "attendee" {
            dropped_for_no_right(&srv, refused + 1).await;
            assert_eq!(relay.stats().no_right, refused + 1, "round {n}: {stored}");
        } else {
            until(&mut wc, &voice).await;
            assert_eq!(relay.stats().no_right, refused, "round {n}: {stored}");
        }
    }
}

// ------------------------------------------------- the last role frame

/// The roles a guest's socket is told, by a `role` or an `admitted` frame,
/// until it is quiet for 400 ms.
async fn guest_roles(ws: &mut WsStream) -> Vec<String> {
    let mut out = vec![];
    while let Ok(m) = tokio::time::timeout(Duration::from_millis(400), ws.next()).await {
        let Some(Ok(m)) = m else {
            panic!("the guest's socket closed: {m:?}")
        };
        let Ws::Text(t) = m else { continue };
        let f: Value = serde_json::from_str(t.as_str()).unwrap();
        if f["type"] == "role" || f["type"] == "admitted" {
            out.push(f["role"].as_str().unwrap().to_owned());
        }
    }
    out
}

/// The roles a member's event socket is told until it is quiet.
async fn member_roles(e: &mut Events) -> Vec<String> {
    frames_of(e, "call_role")
        .await
        .iter()
        .map(|f| f["role"].as_str().unwrap().to_owned())
        .collect()
}

fn stored_role(srv: &TestServer, call: &str, who: &str) -> String {
    sql(&*srv.storage()).call_role_of(call, who).unwrap()
}

/// A webinar with Bob and the guest Dana in it, both in the audience.
struct Audience {
    srv: TestServer,
    a: Client,
    b: Client,
    call: String,
    dana: String,
    gs: WsStream,
}

async fn audience() -> Audience {
    let srv = server().await;
    let (a, b, _) = trio(&srv).await;
    let call = id_of(&webinar(&a, json!({})).await);
    join(&b, &call).await;
    let link = a
        .wpost(&format!("/calls/{call}/guest-links"), &json!({}))
        .await
        .json();
    let (gid, mut gs) = guest(&srv, &code_of(&link), "Dana").await;
    guest_frame(&mut gs, "admitted").await;
    Audience {
        srv,
        a,
        b,
        call,
        dana: format!("guest:{gid}"),
        gs,
    }
}

/// Two changes are stored, and the frame of the first is sent last: every
/// socket of a member still ends on the role that is stored.
#[tokio::test]
async fn a_members_last_role_frame_carries_the_stored_role() {
    let Audience {
        srv, a, b, call, ..
    } = audience().await;
    let mut sockets = [b.live().await, b.live().await];
    let on = commit_role(&srv, &a, &call, &b.user_id, "panelist").await;
    let off = commit_role(&srv, &a, &call, &b.user_id, "attendee").await;
    announce(&srv, &off).await;
    announce(&srv, &on).await;
    for e in &mut sockets {
        let told = member_roles(e).await;
        assert_eq!(told.last().unwrap(), "attendee", "{told:?}");
    }
    let host = commit_role(&srv, &a, &call, &b.user_id, "host").await;
    let off = commit_role(&srv, &a, &call, &b.user_id, "attendee").await;
    let on = commit_role(&srv, &a, &call, &b.user_id, "panelist").await;
    announce(&srv, &on).await;
    announce(&srv, &off).await;
    announce(&srv, &host).await;
    for e in &mut sockets {
        let told = member_roles(e).await;
        assert_eq!(told.last().unwrap(), "panelist", "{told:?}");
    }
}

/// The same for a guest's socket.
#[tokio::test]
async fn a_guests_last_role_frame_carries_the_stored_role() {
    let Audience {
        srv,
        a,
        call,
        dana,
        mut gs,
        ..
    } = audience().await;
    let on = commit_role(&srv, &a, &call, &dana, "panelist").await;
    let off = commit_role(&srv, &a, &call, &dana, "attendee").await;
    announce(&srv, &off).await;
    announce(&srv, &on).await;
    let told = guest_roles(&mut gs).await;
    assert_eq!(told.last().unwrap(), "attendee", "{told:?}");

    let on = commit_role(&srv, &a, &call, &dana, "panelist").await;
    let off = commit_role(&srv, &a, &call, &dana, "attendee").await;
    let on_again = commit_role(&srv, &a, &call, &dana, "panelist").await;
    announce(&srv, &on_again).await;
    announce(&srv, &on).await;
    announce(&srv, &off).await;
    let told = guest_roles(&mut gs).await;
    assert_eq!(told.last().unwrap(), "panelist", "{told:?}");
}

/// Requests at the same moment: whatever order they run in, the last frame
/// of a member and of a guest says what is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn role_requests_at_the_same_moment_end_on_a_frame_with_the_stored_role() {
    let Audience {
        srv,
        a,
        b,
        call,
        dana,
        mut gs,
    } = audience().await;
    let mut live = b.live().await;
    let (mut member, mut guest) = ("attendee".to_owned(), "attendee".to_owned());
    for n in 0..8 {
        tokio::join!(
            set_role(&a, &call, &b.user_id, "panelist"),
            set_role(&a, &call, &dana, "panelist"),
            set_role(&a, &call, &b.user_id, "attendee"),
            set_role(&a, &call, &dana, "attendee"),
            set_role(&a, &call, &b.user_id, "panelist"),
            set_role(&a, &call, &dana, "panelist"),
        );
        // A round that changed nothing sends nothing.
        if let Some(r) = member_roles(&mut live).await.pop() {
            member = r;
        }
        if let Some(r) = guest_roles(&mut gs).await.pop() {
            guest = r;
        }
        assert_eq!(member, stored_role(&srv, &call, &b.user_id), "round {n}");
        assert_eq!(guest, stored_role(&srv, &call, &dana), "round {n}");
    }
}

/// The store cannot be read for a moment while the older change is sent: the
/// person stays in the call, and is told the stored role once it can.
#[tokio::test]
async fn a_short_store_error_does_not_leave_an_older_role_frame_last() {
    let Audience {
        srv,
        a,
        call,
        dana,
        mut gs,
        ..
    } = audience().await;
    let on = commit_role(&srv, &a, &call, &dana, "panelist").await;
    let off = commit_role(&srv, &a, &call, &dana, "attendee").await;
    announce(&srv, &off).await;
    run_sql(&srv, "ALTER TABLE call_roles RENAME TO call_roles_away").await;
    tokio::join!(announce(&srv, &on), async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        run_sql(&srv, "ALTER TABLE call_roles_away RENAME TO call_roles").await;
    });
    // `guest_roles` panics when the socket is closed.
    let told = guest_roles(&mut gs).await;
    assert_eq!(told.last().unwrap(), "attendee", "{told:?}");
}

type Work = Box<dyn FnOnce() + Send>;

/// Does a piece of work the next time the server asks for its public URL. An
/// `admitted` frame asks for it after its role was read and before it is sent.
struct Between {
    ctx: OrgContext<dyn Storage>,
    work: Mutex<Option<Work>>,
}

impl OrgResolver<dyn Storage> for Between {
    fn resolve(&self, _: Option<&str>, _: &str) -> Option<OrgContext<dyn Storage>> {
        Some(self.ctx.clone())
    }

    fn public_url(&self, _: &str) -> Option<String> {
        let work = self.work.lock().unwrap().take();
        if let Some(work) = work {
            tokio::task::block_in_place(work);
        }
        None
    }
}

impl Between {
    fn next(&self, work: impl Future<Output = ()> + Send + 'static) {
        *self.work.lock().unwrap() = Some(Box::new(|| {
            tokio::runtime::Handle::current().block_on(work);
        }));
    }
}

/// A server on its own SQLite file in both suites: a resolver brings its
/// storage.
async fn server_with_between(clk: &Arc<ManualClock>) -> (TestServer, Arc<Between>) {
    let dir = Mutex::new(None);
    let made = Mutex::new(None);
    let tweak = opts_with(RelayConfig::default()).tweak;
    let srv = TestServer::start_built(
        |c| {
            tweak(c);
            *dir.lock().unwrap() = Some(c.data_dir.clone());
        },
        |b| {
            let db = dir.lock().unwrap().take().unwrap().join("org.db");
            let opts = OpenOptions {
                clock: clk.clone(),
                ..OpenOptions::default()
            };
            let storage = Arc::new(SqliteStorage::open(db, opts).unwrap());
            let org_id = seed_demo(&*storage).unwrap().org.id;
            let people = ["alice", "bob", "carol"].map(|h| (format!("tok-{h}"), h.to_owned()));
            let tokens = Arc::new(DevTokens::new(&people, "chat admin", &*storage).unwrap());
            let between = Arc::new(Between {
                ctx: OrgContext { org_id, storage },
                work: Mutex::new(None),
            });
            *made.lock().unwrap() = Some(between.clone());
            b.clock(clk.clone())
                .org_resolver(between)
                .token_validator(tokens)
        },
    )
    .await;
    let between = made.lock().unwrap().take().unwrap();
    (srv, between)
}

/// A whole role change of `who` by `a`: stored, sent and checked.
fn whole_change(
    srv: &TestServer,
    a: &Client,
    call: &str,
    who: &str,
    role: &'static str,
) -> impl Future<Output = ()> + Send + use<> {
    let st = srv.state.clone();
    let (ws, actor) = (a.ws.clone(), a.user_id.clone());
    let (call, who) = (call.to_owned(), who.to_owned());
    async move {
        let org = st.resolver.resolve(None, "/").expect("org");
        let lim = webinars::limits(&st);
        let change = st
            .commit(&org, move |s| {
                sql(s).set_call_role(&ws, &actor, &call, &who, role, lim)
            })
            .await
            .expect("committed")
            .value
            .expect("a change");
        webinars::announce_role(&st, &org, &change).await;
    }
}

/// Alice's encrypted webinar with bob on stage: `(call, group id)`.
async fn encrypted_webinar(a: &Client, b: &Client) -> (String, String) {
    identity(a, 1).await;
    let g = a.conversation("general").await;
    let r = a
        .call_start(
            &g.id,
            &json!({
                "webinar": { "panelists": [b.user_id] },
                "e2ee": { "suite": SUITE, "create": true },
            }),
        )
        .await;
    r.expect(201);
    let v = r.json();
    let group = v["join"]["e2ee"]["group_id"].as_str().unwrap().to_owned();
    (id_of(&v), group)
}

/// A guest's role changes while a group reset makes the `admitted` frame with
/// the older role: the last frame still says the stored one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_group_reset_does_not_leave_an_older_role_with_a_guest() {
    let clk = common::convs_people::clock();
    let (srv, between) = server_with_between(&clk).await;
    let (a, b, _) = trio(&srv).await;
    let kb = identity(&b, 2).await;
    let (call, old) = encrypted_webinar(&a, &b).await;
    joined_e2ee(&b, &call).await;

    let link = a
        .wpost(&format!("/calls/{call}/guest-links"), &json!({}))
        .await
        .json();
    let (gid, mut gs) = guest(&srv, &code_of(&link), "Dana").await;
    guest_frame(&mut gs, "admitted").await;
    let dana = format!("guest:{gid}");
    whole_change(&srv, &a, &call, &dana, "panelist").await;
    // The guest is in the group once a member hears of its key package.
    let mut live = a.live().await;
    let kp = b64(&key_package(&dana, &[4u8; 32]));
    let sent = json!({ "type": "key_package", "key_package": kp }).to_string();
    gs.send(Ws::Text(sent.into())).await.unwrap();
    frame_where(&mut live, "call_e2ee_key_package", |f| {
        f["user"] == dana.as_str()
    })
    .await;

    // Alice commits an epoch nobody applies, and bob waits.
    a.wpost(
        &format!("/calls/{call}/e2ee/commits"),
        &json!({ "epoch": 0, "commit": b64(&mls_commit(&unb64(&old), 0)) }),
    )
    .await
    .expect(204);
    let who = format!("{}/{}", b.user_id, device_id(&b).await);
    b.wpost(
        &format!("/calls/{call}/e2ee/key-packages"),
        &json!({ "key_package": b64(&key_package(&who, &unb64(&kb))) }),
    )
    .await
    .expect(202);
    srv.advance(&clk, 11);
    guest_roles(&mut gs).await;

    between.next(whole_change(&srv, &a, &call, &dana, "attendee"));
    b.wpost(
        &format!("/calls/{call}/e2ee/group"),
        &json!({ "group_id": b64(&[9u8; 16]), "replaces": old }),
    )
    .await
    .expect(204);
    // The change, the reset's older role, and the correction.
    assert_eq!(
        guest_roles(&mut gs).await,
        ["attendee", "panelist", "attendee"]
    );
}

/// The same for an admission that ends early: the host's client hangs up, or
/// a step after the `admitted` frame fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_admission_that_ends_early_does_not_leave_an_older_role() {
    for hangs_up in [true, false] {
        let clk = common::convs_people::clock();
        let (srv, between) = server_with_between(&clk).await;
        let (a, b, _) = trio(&srv).await;
        let (call, _) = encrypted_webinar(&a, &b).await;
        let link = a
            .wpost(
                &format!("/calls/{call}/guest-links"),
                &json!({ "lobby": true }),
            )
            .await
            .json();
        let (gid, mut gs) = guest(&srv, &code_of(&link), "Dana").await;
        guest_frame(&mut gs, "waiting").await;

        let change = whole_change(&srv, &a, &call, &format!("guest:{gid}"), "panelist");
        let db = srv.dir.path().join("org.db");
        let (reached, changed) = tokio::sync::oneshot::channel();
        between.next(async move {
            change.await;
            if !hangs_up {
                // What the admission stores last fails from here on.
                rusqlite::Connection::open(db)
                    .unwrap()
                    .execute_batch(
                        "CREATE TRIGGER no_touch BEFORE INSERT ON events
                         BEGIN SELECT RAISE(ABORT, 'no'); END",
                    )
                    .unwrap();
            }
            let _ = reached.send(());
            if hangs_up {
                // The server's side of the connection has closed by then.
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        });
        let url = format!(
            "{}/v1/workspaces/{}/calls/{call}/guests/{gid}/admit",
            srv.base, a.ws
        );
        let asked = tokio::spawn(async move {
            let client = reqwest::Client::new();
            client.post(url).bearer_auth("tok-alice").send().await
        });
        changed.await.unwrap();
        if hangs_up {
            asked.abort();
        } else {
            let status = asked.await.unwrap().unwrap().status();
            assert!(status.is_server_error(), "{status}");
        }
        // The change, the admission's older role, and the correction.
        assert_eq!(
            guest_roles(&mut gs).await,
            ["panelist", "attendee", "panelist"],
            "hangs up: {hangs_up}"
        );
    }
}

/// Runs `q` on the organisation's database, whichever kind it is.
async fn run_sql(srv: &TestServer, q: &'static str) {
    match srv.pg_db() {
        Some(db) => {
            let cfg = db.cfg.clone();
            // The client blocks: it runs away from the test's runtime.
            tokio::task::spawn_blocking(move || {
                cfg.connect().unwrap().batch_execute(q).unwrap();
            })
            .await
            .unwrap();
        }
        None => common::db::sql_exec(srv, q),
    }
}

/// Makes every read of the workspace settings fail, and with them the guest
/// policy's.
pub(crate) async fn break_settings(srv: &TestServer) {
    let q = if srv.pg_db().is_some() {
        "ALTER TABLE workspaces RENAME COLUMN settings_json TO unreadable"
    } else {
        "UPDATE workspaces SET settings_json = x'ff'"
    };
    run_sql(srv, q).await;
}

/// The settings can be read again (the defaults: guests may share a screen).
pub(crate) async fn mend_settings(srv: &TestServer) {
    let q = if srv.pg_db().is_some() {
        "ALTER TABLE workspaces RENAME COLUMN unreadable TO settings_json"
    } else {
        "UPDATE workspaces SET settings_json = '{}'"
    };
    run_sql(srv, q).await;
}

/// A guest brought on stage while the guest screen policy cannot be read is
/// heard and seen, but shares no screen.
#[tokio::test]
async fn a_promoted_guest_shares_no_screen_when_the_policy_read_fails() {
    let srv = server().await;
    let (a, _, _) = trio(&srv).await;
    let host = webinar(&a, json!({})).await;
    let call = id_of(&host);
    let link = a
        .wpost(&format!("/calls/{call}/guest-links"), &json!({}))
        .await
        .json();
    let (gid, mut gs) = guest(&srv, &code_of(&link), "Dana").await;
    let admitted = guest_frame(&mut gs, "admitted").await;
    let mut wa = connect(&host).await;
    let mut wd = connect(&json!({ "join": admitted })).await;

    let change = commit_role(&srv, &a, &call, &format!("guest:{gid}"), "panelist").await;
    break_settings(&srv).await;
    announce(&srv, &change).await;
    send_all(&mut wd, b"dana's picture", b"dana's voice").await;
    let (seen, _) = until(&mut wa, b"dana's voice").await;
    assert_eq!(
        seen.iter().filter(|d| *d == b"dana's picture").count(),
        1,
        "the camera, not the screen"
    );
}

/// A guest of a webinar who lost the screen to a failed policy read gets it
/// back on the open connection once the policy can be read.
#[tokio::test]
async fn a_guest_gets_the_screen_back_when_the_policy_can_be_read_again() {
    let srv = server().await;
    let (a, _, _) = trio(&srv).await;
    let host = webinar(&a, json!({})).await;
    let call = id_of(&host);
    let link = a
        .wpost(&format!("/calls/{call}/guest-links"), &json!({}))
        .await
        .json();
    let (gid, mut gs) = guest(&srv, &code_of(&link), "Dana").await;
    let admitted = guest_frame(&mut gs, "admitted").await;
    let mut wa = connect(&host).await;
    let mut wd = connect(&json!({ "join": admitted })).await;

    let change = commit_role(&srv, &a, &call, &format!("guest:{gid}"), "panelist").await;
    break_settings(&srv).await;
    announce(&srv, &change).await;
    // Longer than the first try: a try that fails too is not the last one.
    let broken = tokio::time::Instant::now() + Duration::from_millis(1500);
    while tokio::time::Instant::now() < broken {
        send_all(&mut wd, b"picture", b"voice").await;
        let (seen, _) = until(&mut wa, b"voice").await;
        let pictures = seen.iter().filter(|d| *d == b"picture").count();
        assert_eq!(pictures, 1, "the camera, not the screen");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    mend_settings(&srv).await;
    for _ in 0..50 {
        send_all(&mut wd, b"picture", b"voice").await;
        let (seen, _) = until(&mut wa, b"voice").await;
        if seen.iter().filter(|d| *d == b"picture").count() == 2 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("the guest never got the screen back");
}

/// A healthy server has no retry timer, a failed read arms one per guest, and
/// it goes with the guest, the call or the server, whatever its wait.
#[tokio::test]
async fn only_a_failed_policy_read_arms_a_retry() {
    for how in ["read again", "removed", "ended", "stopped"] {
        let srv = server().await;
        let (a, _, _) = trio(&srv).await;
        let host = webinar(&a, json!({})).await;
        let call = id_of(&host);
        let link = a
            .wpost(&format!("/calls/{call}/guest-links"), &json!({}))
            .await
            .json();
        let (gid, mut gs) = guest(&srv, &code_of(&link), "Dana").await;
        let admitted = guest_frame(&mut gs, "admitted").await;
        let _wa = connect(&host).await;
        let _wd = connect(&json!({ "join": admitted })).await;
        let retries = &srv.state.screen_retries;
        let who = format!("guest:{gid}");
        for role in ["panelist", "attendee", "panelist"] {
            let change = commit_role(&srv, &a, &call, &who, role).await;
            announce(&srv, &change).await;
            assert_eq!(retries.len(), 0, "{how}: every read worked");
        }

        let mut changes = Vec::new();
        for role in ["attendee", "panelist", "attendee", "panelist"] {
            changes.push(commit_role(&srv, &a, &call, &who, role).await);
        }
        break_settings(&srv).await;
        for change in &changes {
            announce(&srv, change).await;
        }
        assert_eq!(retries.len(), 1, "{how}: one for the guest");
        // Two tries failed and the next is more than three seconds away: an
        // end within two seconds does not come from it.
        tokio::time::sleep(Duration::from_millis(3500)).await;
        assert_eq!(retries.len(), 1, "{how}: still failing");

        mend_settings(&srv).await;
        let limit = match how {
            "read again" => Duration::from_secs(10),
            "removed" => {
                a.wdelete(&format!("/calls/{call}/guests/{gid}"))
                    .await
                    .expect(204);
                Duration::from_secs(2)
            }
            "ended" => {
                let org = srv.state.resolver.resolve(None, "/").expect("org");
                let c = call.clone();
                srv.state
                    .commit(&org, move |s| sql(s).end_call_of(&c))
                    .await
                    .expect("the call ends");
                Duration::from_secs(2)
            }
            _ => {
                srv.state.fanout.close_all(protocol::CLOSE_GOING_AWAY);
                Duration::from_secs(2)
            }
        };
        let end = tokio::time::Instant::now() + limit;
        while !retries.is_empty() {
            assert!(tokio::time::Instant::now() < end, "{how}: a retry is left");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// The tickets a guest of a meeting gets while the policy cannot be read
/// carry no right to share a screen either.
#[tokio::test]
async fn a_guests_ticket_shares_no_screen_when_the_policy_read_fails() {
    let srv = server().await;
    let (a, _, _) = trio(&srv).await;
    let g = a.conversation("general").await;
    let r = a.call_start(&g.id, &json!({})).await;
    r.expect(201);
    let host = r.json();
    let call = id_of(&host);
    let link = a
        .wpost(&format!("/calls/{call}/guest-links"), &json!({}))
        .await
        .json();
    let session = Client::raw(&srv.base, "")
        .post_json(
            &format!("/v1/call-guests/{}", code_of(&link)),
            &json!({ "display_name": "Dana" }),
        )
        .await
        .json();
    let gid = session["guest_id"].as_str().unwrap();
    a.wpost(&format!("/calls/{call}/guests/{gid}/admit"), &json!({}))
        .await
        .expect(204);
    let mut wa = connect(&host).await;

    break_settings(&srv).await;
    let url = format!(
        "{}/v1/call-guests/socket",
        srv.base.replacen("http", "ws", 1)
    );
    let (mut gs, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    gs.send(Ws::Text(
        json!({ "guest_secret": session["guest_secret"] })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let admitted = guest_frame(&mut gs, "admitted").await;
    let mut wd = connect(&json!({ "join": admitted })).await;
    send_all(&mut wd, b"dana's picture", b"dana's voice").await;
    let (seen, _) = until(&mut wa, b"dana's voice").await;
    assert_eq!(
        seen.iter().filter(|d| *d == b"dana's picture").count(),
        1,
        "the camera, not the screen"
    );
}

// ------------------------------------------------------------------- E2EE

pub(crate) fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub(crate) fn unb64(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s)
        .unwrap()
}

fn varint(n: usize) -> Vec<u8> {
    if n < 64 {
        vec![n as u8]
    } else if n < 16_384 {
        vec![0x40 | (n >> 8) as u8, n as u8]
    } else {
        vec![
            0x80 | (n >> 24) as u8,
            (n >> 16) as u8,
            (n >> 8) as u8,
            n as u8,
        ]
    }
}

fn vec8(bytes: &[u8]) -> Vec<u8> {
    let mut v = varint(bytes.len());
    v.extend_from_slice(bytes);
    v
}

pub(crate) fn mls_commit(group: &[u8], epoch: u64) -> Vec<u8> {
    let mut v = vec![];
    v.extend_from_slice(&1u16.to_be_bytes());
    v.extend_from_slice(&2u16.to_be_bytes());
    v.extend(vec8(group));
    v.extend_from_slice(&epoch.to_be_bytes());
    v.push(3);
    v.extend(varint(0));
    v.extend(varint(0));
    v.extend(vec8(&[7u8; 16]));
    v
}

fn key_package(identity: &str, signature_key: &[u8]) -> Vec<u8> {
    let mut v = vec![];
    v.extend_from_slice(&1u16.to_be_bytes());
    v.extend_from_slice(&5u16.to_be_bytes());
    v.extend_from_slice(&1u16.to_be_bytes());
    v.extend_from_slice(&1u16.to_be_bytes());
    v.extend(vec8(&[1u8; 32]));
    v.extend(vec8(&[2u8; 32]));
    v.extend(vec8(signature_key));
    v.extend_from_slice(&1u16.to_be_bytes());
    v.extend(vec8(identity.as_bytes()));
    v.extend(vec8(&1u16.to_be_bytes()));
    v.extend(vec8(&1u16.to_be_bytes()));
    v.extend(varint(0));
    v.extend(varint(0));
    v.extend(vec8(&1u16.to_be_bytes()));
    v.push(1);
    v.extend_from_slice(&0u64.to_be_bytes());
    v.extend_from_slice(&u64::MAX.to_be_bytes());
    v.extend(varint(0));
    v.extend(vec8(&[3u8; 64]));
    v.extend(varint(0));
    v.extend(vec8(&[3u8; 64]));
    v
}

pub(crate) async fn device_id(c: &Client) -> String {
    let s: Value = c.get("/v1/session").await.expect(200).json();
    s["device_id"].as_str().unwrap().to_owned()
}

pub(crate) async fn identity(c: &Client, fill: u8) -> String {
    let key = b64(&[fill; 32]);
    c.put_json(
        "/v1/devices/current/call-identity",
        &json!({ "public_key": key }),
    )
    .await
    .expect(204);
    key
}

pub(crate) async fn joined_e2ee(who: &Client, call: &str) -> Value {
    let r = who
        .wpost(
            &format!("/calls/{call}/join"),
            &json!({ "e2ee": { "suite": SUITE } }),
        )
        .await;
    r.expect(200);
    r.json()
}

#[tokio::test]
async fn attendees_are_passive_members_of_the_group() {
    let srv = server().await;
    let (a, b, c) = trio(&srv).await;
    identity(&a, 1).await;
    identity(&b, 2).await;
    let kc = identity(&c, 3).await;
    let g = a.conversation("general").await;
    let e2ee = json!({ "suite": SUITE, "create": true });
    let r = a
        .call_start(
            &g.id,
            &json!({ "webinar": { "panelists": [b.user_id] }, "e2ee": e2ee }),
        )
        .await;
    r.expect(201);
    let call = id_of(&r.json());
    let group = unb64(r.json()["join"]["e2ee"]["group_id"].as_str().unwrap());
    joined_e2ee(&b, &call).await;
    let mut watch = a.live().await;
    let jc = joined_e2ee(&c, &call).await;
    let updates = durable(&mut watch, "call_updated").await;
    assert!(
        updates.is_empty(),
        "an attendee's device is not announced: {updates:?}"
    );
    assert_eq!(
        jc["join"]["e2ee"]["group_id"],
        b64(&group),
        "the same group"
    );
    // The roster on the Call is the stage's; the group holds Carol too.
    let v = get_call(&a, &call).await;
    let users: Vec<&str> = v["roster"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["user"].as_str().unwrap())
        .collect();
    assert!(!users.contains(&c.user_id.as_str()), "{users:?}");
    assert_eq!(users.len(), 2);

    // Carol's key package reaches the stage, with her identity key.
    let mut live_a = a.live().await;
    let mut live_b = b.live().await;
    let cd = device_id(&c).await;
    let kp = key_package(&format!("{}/{cd}", c.user_id), &unb64(&kc));
    c.wpost(
        &format!("/calls/{call}/e2ee/key-packages"),
        &json!({ "key_package": b64(&kp) }),
    )
    .await
    .expect(202);
    for live in [&mut live_a, &mut live_b] {
        let f = frame(live, "call_e2ee_key_package").await;
        assert_eq!(f["user"], c.user_id.as_str());
        assert_eq!(f["identity_key"], kc.as_str());
    }
    // An attendee never commits.
    let e = c
        .wpost(
            &format!("/calls/{call}/e2ee/commits"),
            &json!({ "epoch": 0, "commit": b64(&mls_commit(&group, 0)) }),
        )
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["role"], "attendee");
    // A webinar's Welcome may be up to 1 MiB.
    a.wpost(
        &format!("/calls/{call}/e2ee/commits"),
        &json!({
            "epoch": 0,
            "commit": b64(&mls_commit(&group, 0)),
            "welcome": b64(&vec![5u8; 1024 * 1024]),
            "welcome_to": [cd],
        }),
    )
    .await
    .expect(204);
    a.wpost(
        &format!("/calls/{call}/e2ee/commits"),
        &json!({
            "epoch": 1,
            "commit": b64(&mls_commit(&group, 1)),
            "welcome": b64(&vec![5u8; 1024 * 1024 + 1]),
            "welcome_to": [cd],
        }),
    )
    .await
    .expect_error(413, ErrorCode::TooLarge);
    // Once on stage, Carol commits.
    a.wput(
        &format!("/calls/{call}/roles/{}", c.user_id),
        &json!({ "role": "panelist" }),
    )
    .await
    .expect(204);
    c.wpost(
        &format!("/calls/{call}/e2ee/commits"),
        &json!({ "epoch": 1, "commit": b64(&mls_commit(&group, 1)) }),
    )
    .await
    .expect(204);
}

#[tokio::test]
async fn a_reset_hands_the_claimant_an_attendees_key_package_with_its_identity_key() {
    let clk = common::convs_people::clock();
    let srv = TestServer::start_with_clock(clk.clone(), opts_with(RelayConfig::default())).await;
    let (a, b, c) = trio(&srv).await;
    identity(&a, 1).await;
    let kb = identity(&b, 2).await;
    let kc = identity(&c, 3).await;
    let g = a.conversation("general").await;
    let e2ee = json!({ "suite": SUITE, "create": true });
    let r = a
        .call_start(
            &g.id,
            &json!({ "webinar": { "panelists": [b.user_id] }, "e2ee": e2ee }),
        )
        .await;
    r.expect(201);
    let call = id_of(&r.json());
    let old = r.json()["join"]["e2ee"]["group_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let group = unb64(&old);
    joined_e2ee(&b, &call).await;
    joined_e2ee(&c, &call).await;
    // Alice commits an epoch nobody applies; bob and carol wait.
    a.wpost(
        &format!("/calls/{call}/e2ee/commits"),
        &json!({ "epoch": 0, "commit": b64(&mls_commit(&group, 0)) }),
    )
    .await
    .expect(204);
    let path = format!("/calls/{call}/e2ee/key-packages");
    let bd = device_id(&b).await;
    let cd = device_id(&c).await;
    let kp_b = key_package(&format!("{}/{bd}", b.user_id), &unb64(&kb));
    let kp_c = key_package(&format!("{}/{cd}", c.user_id), &unb64(&kc));
    b.wpost(&path, &json!({ "key_package": b64(&kp_b) }))
        .await
        .expect(202);
    c.wpost(&path, &json!({ "key_package": b64(&kp_c) }))
        .await
        .expect(202);
    srv.advance(&clk, 11);
    let mut live_b = b.live().await;
    // An attendee cannot claim a reset.
    c.wpost(
        &format!("/calls/{call}/e2ee/group"),
        &json!({ "group_id": b64(&[9u8; 16]), "replaces": old }),
    )
    .await
    .expect(409);
    b.wpost(
        &format!("/calls/{call}/e2ee/group"),
        &json!({ "group_id": b64(&[9u8; 16]), "replaces": old }),
    )
    .await
    .expect(204);
    let f = frame_where(&mut live_b, "call_e2ee_key_package", |f| {
        f["user"] == c.user_id.as_str()
    })
    .await;
    assert_eq!(f["key_package"], b64(&kp_c));
    assert_eq!(
        f["identity_key"],
        kc.as_str(),
        "an attendee's package carries its key, as the live one did"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_webinar_conformance_checks_pass_on_the_relay() {
    use server_conformance::{Outcome, Settings, run};
    let srv = server().await;
    let mut s = Settings::new(
        &srv.base,
        ["alice", "bob", "carol"]
            .iter()
            .map(|h| format!("tok-{h}"))
            .collect(),
    );
    s.select.only = vec!["P9.5.5".into()];
    let report = run(&s).await.expect("suite runs");
    println!("{}", report.table());
    assert_eq!(report.rows.len(), 4, "{}", report.table());
    for r in &report.rows {
        assert!(
            matches!(r.outcome, Outcome::Pass),
            "{}: {:?}",
            r.id,
            r.outcome
        );
    }
}
