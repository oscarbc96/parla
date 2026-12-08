//! Calls (P 9.5): lifecycle, ringing, join tokens, flags; reactions during a
//! call, removing a participant, ringing people into a running call, `in_call`
//! on members, the media settings, and the workspace and channel switches that
//! allow calls.

use crate::common;

use common::apps::channel;
use common::convs_people::{
    SEC, clock, clock as b34_clock, collect_events, ephemerals, events_of, has, quiet,
};
use common::feat::{MEDIA_KEY, decode_token, event_names, of_json, with_media};
use common::http::{Client, Opts, TestServer};
use common::{env_of, policy_of, role_path};
use futures_util::{SinkExt, StreamExt};
use parla_protocol::{
    CLOSE_MEDIA_ENDED, CallStateEvent, ErrorCode, Event, ServerFrame, StartCallResponse,
};
use parla_server::cli::settings::{build, resolve_all};
use parla_server::media::RelayConfig;
use parla_server_ext::MediaServer;
use serde_json::{Value, json};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as Ws;

#[tokio::test]
async fn without_a_media_server_calls_are_absent_and_unsupported() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    assert!(!a.bootstrap().await.capabilities.contains(&"calls".into()));
    a.call_start(&g.id, &json!({}))
        .await
        .expect_error(422, ErrorCode::Unsupported);
    a.wget("/calls")
        .await
        .expect_error(422, ErrorCode::Unsupported);
}

#[tokio::test]
async fn start_join_leave_end_with_events_and_a_call_message() {
    let srv = TestServer::start_with(with_media()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    assert!(a.bootstrap().await.capabilities.contains(&"calls".into()));
    let g = a.conversation("general").await;
    let leads = a.conversation("leads").await;
    let (mut wa, mut wb, mut wc) = (a.live().await, b.live().await, c.live().await);

    // A non-member cannot start or see a call in a private conversation.
    c.call_start(&leads.id, &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);

    let r = a.call_start(&g.id, &json!({"name": "standup"})).await;
    r.expect(201);
    let body = r.json();
    let call_id = body["call"]["id"].as_str().unwrap().to_owned();
    assert_eq!(body["call"]["participants"], json!([a.user_id]));
    assert_eq!(body["call"]["name"], "standup");
    assert_eq!(body["call"]["is_direct"], false);
    assert!(body["call"]["ringing"].is_null() || body["call"]["ringing"] == json!([]));
    assert!(body["join"]["token"].as_str().unwrap().len() > 20);
    assert!(!body["join"]["url"].as_str().unwrap().contains("token"));
    for w in [&mut wa, &mut wb, &mut wc] {
        let evs = events_of(&quiet(w).await);
        assert_eq!(
            of_json(&evs, "call_started").len(),
            1,
            "{:?}",
            event_names(&evs)
        );
        assert!(has(&evs, "message_posted"), "the call message");
        assert!(!has(&evs, "call_ring"), "channels never ring");
    }
    let msgs = a.history(&g.id, "limit=1").await.messages;
    assert_eq!(msgs[0].kind.as_str(), "system");
    assert!(msgs[0].text.contains("started a call"), "{}", msgs[0].text);

    // One active call per conversation: bob joins it.
    let r = b.call_start(&g.id, &json!({})).await;
    r.expect(200);
    assert_eq!(r.json()["call"]["id"], call_id.as_str());
    assert_eq!(
        r.json()["call"]["participants"].as_array().unwrap().len(),
        2
    );
    let evs = events_of(&quiet(&mut wa).await);
    assert_eq!(of_json(&evs, "call_updated").len(), 1);
    // Joining twice changes nothing but returns a fresh token.
    let again = b.call_action(&call_id, "join").await;
    again.expect(200);
    assert_eq!(
        again.json()["call"]["participants"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let _ = quiet(&mut wb).await;
    let _ = quiet(&mut wc).await;

    // The list and the single call.
    let list = c.wget("/calls").await.expect(200).json();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    let own_leads = a
        .wget(&format!("/calls/{call_id}"))
        .await
        .expect(200)
        .json();
    assert_eq!(own_leads["id"], call_id.as_str());

    // Leaving: bob first, the call goes on; alice last, it ends.
    b.call_action(&call_id, "leave").await.expect(204);
    b.call_action(&call_id, "leave").await.expect(204);
    let evs = events_of(&quiet(&mut wa).await);
    assert_eq!(of_json(&evs, "call_updated").len(), 1);
    assert!(!has(&evs, "call_ended"));
    a.call_action(&call_id, "leave").await.expect(204);
    for w in [&mut wa, &mut wb, &mut wc] {
        let evs = events_of(&quiet(w).await);
        let ended = of_json(&evs, "call_ended");
        assert_eq!(ended.len(), 1, "{:?}", event_names(&evs));
        assert_eq!(ended[0]["call_id"], call_id.as_str());
        assert!(ended[0]["ended"].as_u64().unwrap() > 0);
        assert!(has(&evs, "message_updated"), "the call message");
    }
    let m = a.history(&g.id, "limit=1").await.messages;
    assert!(m[0].text.contains("Call ended"), "{}", m[0].text);
    assert!(
        m[0].text.contains("Alice") && m[0].text.contains("Bob"),
        "{}",
        m[0].text
    );
    assert_eq!(
        c.wget("/calls").await.expect(200).json()["items"],
        json!([])
    );
    // An ended call cannot be joined; a new one can be started.
    b.call_action(&call_id, "join")
        .await
        .expect_error(410, ErrorCode::Gone);
    b.call_start(&g.id, &json!({})).await.expect(201);
    // Calls of a private conversation are invisible to non-members.
    let r = a.call_start(&leads.id, &json!({})).await;
    r.expect(201);
    let lead_call = r.json()["call"]["id"].as_str().unwrap().to_owned();
    assert!(
        !has(&events_of(&quiet(&mut wc).await), "call_started")
            || of_json(&events_of(&quiet(&mut wc).await), "call_started").is_empty()
    );
    c.call_action(&lead_call, "join")
        .await
        .expect_error(404, ErrorCode::NotFound);
    c.wget(&format!("/calls/{lead_call}"))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn ring_accept_decline_in_direct_conversations() {
    let srv = TestServer::start_with(with_media()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let dm = a.dm_with(&b).await;
    let (mut wa, mut wb, mut wc) = (a.live().await, b.live().await, c.live().await);
    let r = a.call_start(&dm, &json!({})).await;
    r.expect(201);
    let call = r.json()["call"].clone();
    assert_eq!(call["is_direct"], true);
    assert_eq!(call["ringing"], json!([b.user_id]));
    let id = call["id"].as_str().unwrap().to_owned();
    let eb = events_of(&quiet(&mut wb).await);
    let ring = of_json(&eb, "call_ring");
    assert_eq!(ring.len(), 1, "{:?}", event_names(&eb));
    assert_eq!(ring[0]["from"], a.user_id.as_str());
    assert_eq!(ring[0]["call_id"], id.as_str());
    let ea = events_of(&quiet(&mut wa).await);
    assert!(!has(&ea, "call_ring"), "the caller is not rung");
    assert!(
        !events_of(&quiet(&mut wc).await)
            .iter()
            .any(|e| event_names(std::slice::from_ref(e))[0].starts_with("call_")),
        "carol is not in the dm"
    );

    // Accepting is joining.
    b.call_start(&dm, &json!({})).await.expect(200);
    let eb = events_of(&quiet(&mut wb).await);
    assert_eq!(of_json(&eb, "call_ring_cancelled").len(), 1);
    let now = b.wget(&format!("/calls/{id}")).await.expect(200).json();
    assert!(now["ringing"].is_null() || now["ringing"] == json!([]));
    assert_eq!(now["participants"].as_array().unwrap().len(), 2);
    b.call_action(&id, "leave").await.expect(204);
    a.call_action(&id, "leave").await.expect(204);
    let _ = quiet(&mut wa).await;
    let _ = quiet(&mut wb).await;

    // Declining a direct call ends it as declined.
    let id = a.call_start(&dm, &json!({})).await.json()["call"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let _ = quiet(&mut wa).await;
    let _ = quiet(&mut wb).await;
    a.call_action(&id, "decline")
        .await
        .expect_error(409, ErrorCode::Conflict);
    b.call_action(&id, "decline").await.expect(204);
    let eb = events_of(&quiet(&mut wb).await);
    assert_eq!(of_json(&eb, "call_ring_cancelled").len(), 1);
    let ea = events_of(&quiet(&mut wa).await);
    assert_eq!(
        of_json(&ea, "call_ended").len(),
        1,
        "{:?}",
        event_names(&ea)
    );
    let m = a.history(&dm, "limit=1").await.messages;
    assert!(m[0].text.contains("declined"), "{}", m[0].text);
    assert_eq!(
        b.counts()
            .await
            .iter()
            .find(|x| x.conversation == dm)
            .unwrap()
            .mentions,
        0,
        "a decline is not a missed call"
    );
    b.call_action(&id, "decline")
        .await
        .expect_error(409, ErrorCode::Conflict);
}

#[tokio::test]
async fn unanswered_ring_times_out_into_a_missed_call() {
    let clk = clock();
    let srv = TestServer::start_with_clock(clk.clone(), with_media()).await;
    srv.state.start_background();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let dm = a.dm_with(&b).await;
    let mut wb = b.live().await;
    let id = a.call_start(&dm, &json!({})).await.json()["call"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let _ = quiet(&mut wb).await;
    srv.advance(&clk, 29);
    assert!(
        events_of(&quiet(&mut wb).await).is_empty(),
        "29 s: still ringing"
    );
    srv.advance(&clk, 2);
    let eb =
        events_of(&common::convs_people::frames(&mut wb, std::time::Duration::from_secs(2)).await);
    assert_eq!(
        of_json(&eb, "call_ring_cancelled").len(),
        1,
        "{:?}",
        event_names(&eb)
    );
    assert_eq!(of_json(&eb, "mentions_changed").len(), 1);
    let n = b
        .counts()
        .await
        .into_iter()
        .find(|x| x.conversation == dm)
        .unwrap();
    assert_eq!(n.mentions, 1, "one missed call");
    let m = a.history(&dm, "limit=1").await.messages;
    assert!(m[0].text.contains("Missed call"), "{}", m[0].text);
    // The only person rung missed it: the direct call is over.
    assert!(
        a.wget(&format!("/calls/{id}")).await.expect(200).json()["ended"]
            .as_u64()
            .is_some()
    );
    // Reading clears the count.
    b.mark_read(&dm, m[0].ts).await.expect(204);
    assert_eq!(
        b.counts()
            .await
            .into_iter()
            .find(|x| x.conversation == dm)
            .unwrap()
            .mentions,
        0
    );
}

#[tokio::test]
async fn do_not_disturb_suppresses_the_ring_but_the_miss_counts() {
    let clk = clock();
    let srv = TestServer::start_with_clock(clk.clone(), with_media()).await;
    srv.state.start_background();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let dm = a.dm_with(&b).await;
    b.put_json(
        "/v1/me/dnd",
        &json!({"snooze_until": common::convs_people::T0 + 3600 * SEC}),
    )
    .await
    .expect(200);
    let mut wb = b.live().await;
    let r = a.call_start(&dm, &json!({})).await;
    r.expect(201);
    let eb = events_of(&quiet(&mut wb).await);
    assert!(!has(&eb, "call_ring"), "no ring in do-not-disturb");
    srv.advance(&clk, 31);
    let eb =
        events_of(&common::convs_people::frames(&mut wb, std::time::Duration::from_secs(2)).await);
    assert!(has(&eb, "mentions_changed"), "{:?}", event_names(&eb));
    assert_eq!(
        b.counts()
            .await
            .into_iter()
            .find(|x| x.conversation == dm)
            .unwrap()
            .mentions,
        1
    );
}

#[tokio::test]
async fn group_calls_go_on_when_one_person_declines() {
    let srv = TestServer::start_with(with_media()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a
        .direct(&[b.user_id.as_str(), c.user_id.as_str()])
        .await
        .json()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let id = a.call_start(&g, &json!({})).await.json()["call"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    b.call_action(&id, "decline").await.expect(204);
    let call = a.wget(&format!("/calls/{id}")).await.expect(200).json();
    assert!(call["ended"].is_null());
    assert_eq!(call["ringing"], json!([c.user_id]));
    // A channel never rings, whatever the body says.
    let gnl = a.conversation("general").await;
    let r = a
        .call_start(&gnl.id, &json!({"ring": true}))
        .await
        .expect(201)
        .json();
    assert!(r["call"]["ringing"].is_null() || r["call"]["ringing"] == json!([]));
}

#[tokio::test]
async fn a_lone_caller_is_ended_by_the_idle_deadline() {
    let clk = clock();
    let srv = TestServer::start_with_clock(clk.clone(), with_media()).await;
    srv.state.start_background();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let mut wb = b.live().await;
    let id = a.call_start(&g.id, &json!({})).await.json()["call"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let _ = quiet(&mut wb).await;
    srv.advance(&clk, 290);
    assert!(events_of(&quiet(&mut wb).await).is_empty());
    srv.advance(&clk, 20);
    let eb =
        events_of(&common::convs_people::frames(&mut wb, std::time::Duration::from_secs(2)).await);
    assert_eq!(
        of_json(&eb, "call_ended").len(),
        1,
        "{:?}",
        event_names(&eb)
    );
    assert!(a.wget(&format!("/calls/{id}")).await.expect(200).json()["ended"].is_u64());
    // With a second person in, the deadline does not apply.
    let id = a.call_start(&g.id, &json!({})).await.json()["call"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    b.call_start(&g.id, &json!({})).await.expect(200);
    let _ = quiet(&mut wb).await;
    srv.advance(&clk, 400);
    assert!(events_of(&quiet(&mut wb).await).is_empty());
    assert!(a.wget(&format!("/calls/{id}")).await.expect(200).json()["ended"].is_null());
}

#[tokio::test]
async fn flags_are_relayed_ephemerally_rate_limited_and_kept() {
    let clk = clock();
    let srv = TestServer::start_with_clock(clk.clone(), with_media()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let id = a.call_start(&g.id, &json!({})).await.json()["call"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    b.call_start(&g.id, &json!({})).await.expect(200);
    let (mut wa, mut wb, mut wc) = (a.live().await, b.live().await, c.live().await);
    a.wput(
        &format!("/calls/{id}/state"),
        &json!({"muted": true, "hand": true}),
    )
    .await
    .expect(204);
    let fb = quiet(&mut wb).await;
    let es = ephemerals(&fb);
    assert_eq!(es.len(), 1, "{es:?}");
    let st = CallStateEvent::from_ephemeral(&es[0]).expect("a call_state frame");
    assert_eq!(st.user, a.user_id);
    assert!(st.flags.muted && st.flags.hand && !st.flags.camera);
    assert_eq!(
        ephemerals(&quiet(&mut wc).await).len(),
        1,
        "conversation members hear it"
    );
    assert!(
        ephemerals(&quiet(&mut wa).await).is_empty(),
        "not the sender"
    );
    assert!(events_of(&fb).is_empty(), "never durable");
    // Rate limited: dropped without a signal, answered 204.
    a.wput(&format!("/calls/{id}/state"), &json!({"muted": false}))
        .await
        .expect(204);
    assert!(ephemerals(&quiet(&mut wb).await).is_empty());
    let call = b.wget(&format!("/calls/{id}")).await.expect(200).json();
    assert_eq!(call["states"][a.user_id.as_str()]["muted"], true);
    srv.advance(&clk, 1);
    a.wput(&format!("/calls/{id}/state"), &json!({"screen": true}))
        .await
        .expect(204);
    assert_eq!(ephemerals(&quiet(&mut wb).await).len(), 1);
    let call = b.wget(&format!("/calls/{id}")).await.expect(200).json();
    let st = &call["states"][a.user_id.as_str()];
    assert_eq!(
        (
            st["muted"].clone(),
            st["screen"].clone(),
            st["hand"].clone()
        ),
        (json!(true), json!(true), json!(true))
    );
    // Only participants may change flags.
    c.wput(&format!("/calls/{id}/state"), &json!({"muted": true}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.wput(&format!("/calls/{id}/state"), &json!({"muted": "yes"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn join_tokens_are_short_lived_room_scoped_and_signed() {
    let srv = TestServer::start_with(with_media()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let r = a.call_start(&g.id, &json!({})).await.expect(201).json();
    let id = r["call"]["id"].as_str().unwrap().to_owned();
    let join = &r["join"];
    assert_eq!(join["url"], common::feat::MEDIA_URL);
    assert_eq!(join["allowed_origins"], json!([common::feat::MEDIA_URL]));
    let (h, claims, ok) = decode_token(join["token"].as_str().unwrap(), MEDIA_KEY);
    assert_eq!(h["alg"], "HS256");
    assert!(ok, "signature verifies under the configured key");
    assert!(
        !decode_token(
            join["token"].as_str().unwrap(),
            "another key of the same size!!"
        )
        .2
    );
    assert_eq!(claims["sub"], a.user_id.as_str());
    let room = claims["room"].as_str().unwrap().to_owned();
    assert!(
        room.len() >= 32 && room != id,
        "unguessable, not the call id: {room}"
    );
    assert_eq!(claims["grants"]["room"], room.as_str());
    assert_eq!(claims["grants"]["room_join"], true);
    let life = claims["exp"].as_u64().unwrap() - claims["iat"].as_u64().unwrap();
    assert!(life <= 300 && life > 0, "life {life}");
    assert_eq!(
        join["expires"].as_u64().unwrap() / 1_000_000,
        claims["exp"].as_u64().unwrap()
    );
    // Bob gets his own identity in the same room.
    let rb = b.call_start(&g.id, &json!({})).await.expect(200).json();
    let (_, cb, ok) = decode_token(rb["join"]["token"].as_str().unwrap(), MEDIA_KEY);
    assert!(ok);
    assert_eq!(cb["sub"], b.user_id.as_str());
    assert_eq!(cb["room"], room.as_str());
    // Another call is another room.
    a.call_action(&id, "leave").await.expect(204);
    b.call_action(&id, "leave").await.expect(204);
    let r2 = a.call_start(&g.id, &json!({})).await.expect(201).json();
    let (_, c2, _) = decode_token(r2["join"]["token"].as_str().unwrap(), MEDIA_KEY);
    assert_ne!(c2["room"], room.as_str());
    // The room name is never part of the call object.
    assert!(
        !r2["call"]
            .to_string()
            .contains(c2["room"].as_str().unwrap())
    );
}

#[tokio::test]
async fn archived_conversations_do_not_start_calls() {
    let srv = TestServer::start_with(with_media()).await;
    let a = srv.client("alice").await;
    let r = a.create_channel("old", "channel", &[]).await;
    a.patch_conv(&r.id, &json!({"is_archived": true}))
        .await
        .expect(200);
    a.call_start(&r.id, &json!({}))
        .await
        .expect_error(409, ErrorCode::Conflict);
}

/// A server with the built-in relay, so removal reaches real media sessions.
fn relay_opts() -> Opts {
    Opts {
        tweak: Box::new(|cfg| cfg.relay = Some(RelayConfig::default())),
        ..Opts::default()
    }
}

/// The `call_reaction` ephemeral frames among `fs`, as JSON.
fn reactions(fs: &[ServerFrame]) -> Vec<Value> {
    ephemerals(fs)
        .iter()
        .map(|e| serde_json::to_value(e).unwrap())
        .filter(|v| v["type"] == "call_reaction")
        .collect()
}

/// The durable events among `fs`, as JSON.
fn events(fs: &[ServerFrame]) -> Vec<Value> {
    events_of(fs)
        .iter()
        .map(|e| serde_json::to_value(&e.event).unwrap())
        .collect()
}

fn of_type(evs: &[Value], ty: &str) -> Vec<Value> {
    evs.iter().filter(|e| e["type"] == ty).cloned().collect()
}

async fn start_call(a: &Client, conv: &str) -> String {
    let r = a.call_start(conv, &json!({})).await;
    r.expect(201);
    let started: StartCallResponse = r.typed();
    started.call.id
}

async fn participants(c: &Client, call: &str) -> Vec<String> {
    let r = c.wget(&format!("/calls/{call}")).await;
    r.expect(200);
    let call: parla_protocol::Call = r.typed();
    call.participants
}

fn react_path(call: &str) -> String {
    format!("/calls/{call}/reactions")
}

fn remove_path(call: &str, user: &str) -> String {
    format!("/calls/{call}/participants/{user}")
}

#[tokio::test]
async fn a_reaction_reaches_the_other_participants_and_nobody_else() {
    let srv = TestServer::start_with(relay_opts()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let call = start_call(&a, &g.id).await;
    b.call_action(&call, "join").await.expect(200);
    let (mut wa, mut wb, mut wc) = (a.live().await, b.live().await, c.live().await);

    let r = a.wpost(&react_path(&call), &json!({ "emoji": "👍" })).await;
    r.expect(204);
    let got = reactions(&quiet(&mut wb).await);
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0]["call"], call.as_str());
    assert_eq!(got[0]["user"], a.user_id.as_str());
    assert_eq!(got[0]["emoji"], "👍");
    assert!(got[0]["ts"].as_u64().unwrap() > 0, "when it was taken");
    // The sender's own sockets and the conversation members outside the call
    // never see it, and nothing is stored as an event.
    let mine = quiet(&mut wa).await;
    assert!(reactions(&mine).is_empty(), "the sender echoes it locally");
    assert!(events(&mine).is_empty(), "a reaction is never stored");
    let outsiders = quiet(&mut wc).await;
    assert!(
        reactions(&outsiders).is_empty(),
        "carol is in the conversation but not in the call"
    );

    // An empty or an overlong emoji is a bad request naming the field.
    for emoji in [String::new(), "x".repeat(65)] {
        let e = a
            .wpost(&react_path(&call), &json!({ "emoji": emoji }))
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
        assert_eq!(e.error.detail["field"], "emoji");
    }
    // A member of the conversation who is not in the call is forbidden, and a
    // call the caller cannot see or that does not exist is not found.
    c.wpost(&react_path(&call), &json!({ "emoji": "👋" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    c.wpost(&react_path("ca_unknown"), &json!({ "emoji": "👋" }))
        .await
        .expect_error(404, ErrorCode::NotFound);
    let leads = a.conversation("leads").await;
    let private = start_call(&a, &leads.id).await;
    c.wpost(&react_path(&private), &json!({ "emoji": "👋" }))
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.call_action(&private, "leave").await.expect(204);

    // An ended call has no one to react to.
    b.call_action(&call, "leave").await.expect(204);
    a.call_action(&call, "leave").await.expect(204);
    a.wpost(&react_path(&call), &json!({ "emoji": "👋" }))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn reactions_are_rate_limited_per_person_and_per_call() {
    let clk = clock();
    let srv = TestServer::start_with_clock(clk.clone(), relay_opts()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let call = start_call(&a, &g.id).await;
    b.call_action(&call, "join").await.expect(200);

    // Five in a burst, then one too many.
    for n in 0..5 {
        b.wpost(&react_path(&call), &json!({ "emoji": format!("r{n}") }))
            .await
            .expect(204);
    }
    let e = b
        .wpost(&react_path(&call), &json!({ "emoji": "over" }))
        .await
        .expect_error(429, ErrorCode::RateLimited);
    assert!(
        e.error.detail["retry_after_s"].as_u64().unwrap() >= 1,
        "{:?}",
        e.error.detail
    );
    // Another person in the same call has their own bucket.
    a.wpost(&react_path(&call), &json!({ "emoji": "👏" }))
        .await
        .expect(204);
    // So does the same person in another call.
    let leads = a.conversation("leads").await;
    let other = start_call(&a, &leads.id).await;
    b.call_action(&other, "join").await.expect(200);
    b.wpost(&react_path(&other), &json!({ "emoji": "👏" }))
        .await
        .expect(204);
    // Ten seconds refill the bucket of the call it was spent in.
    srv.advance(&clk, 10);
    b.wpost(&react_path(&call), &json!({ "emoji": "later" }))
        .await
        .expect(204);
}

#[tokio::test]
async fn only_the_starter_or_a_manager_removes_a_participant() {
    let srv = TestServer::start_with(relay_opts()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let call = start_call(&a, &g.id).await;
    for who in [&b, &c] {
        who.call_action(&call, "join").await.expect(200);
    }
    let (mut wa, mut wb, mut wc) = (a.live().await, b.live().await, c.live().await);

    // Carol is in the call but neither its starter nor a manager.
    c.wdelete(&remove_path(&call, &b.user_id))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // The starter cannot remove someone who is not in the call.
    a.wdelete(&remove_path(&call, "u_unknown"))
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.wdelete(&remove_path("ca_unknown", &b.user_id))
        .await
        .expect_error(404, ErrorCode::NotFound);

    // Alice started it: she removes Bob, who leaves as if he had left.
    a.wdelete(&remove_path(&call, &b.user_id)).await.expect(204);
    assert_eq!(participants(&a, &call).await.len(), 2);
    let theirs = quiet(&mut wb).await;
    let evs = events(&theirs);
    assert_eq!(of_type(&evs, "call_updated").len(), 1, "{evs:?}");
    let removed = of_type(&evs, "call_participant_removed");
    assert_eq!(removed.len(), 1, "{evs:?}");
    assert_eq!(removed[0]["call_id"], call.as_str());
    assert_eq!(removed[0]["conversation"], g.id.as_str());
    assert_eq!(removed[0]["user"], b.user_id.as_str());
    assert_eq!(removed[0]["by"], a.user_id.as_str());
    // The rest of the call is told too, and it goes on.
    let rest = events(&quiet(&mut wa).await);
    assert_eq!(of_type(&rest, "call_participant_removed").len(), 1);
    assert!(!of_type(&rest, "call_updated").is_empty());
    assert!(of_type(&events(&quiet(&mut wc).await), "call_ended").is_empty());
    // Removing them twice is not finding a participant.
    a.wdelete(&remove_path(&call, &b.user_id))
        .await
        .expect_error(404, ErrorCode::NotFound);

    // They may be rung again, then join again.
    let r = a
        .wpost(
            &format!("/calls/{call}/invite"),
            &json!({ "user_ids": [b.user_id] }),
        )
        .await;
    r.expect(200);
    let rung = quiet(&mut wb).await;
    assert_eq!(of_type(&events(&rung), "call_ring").len(), 1);
    b.call_action(&call, "join").await.expect(200);
    assert!(participants(&a, &call).await.contains(&b.user_id));

    // A manager of the conversation may remove someone without having
    // started the call.
    let ch = a
        .create_channel("ops", "channel", &[b.user_id.as_str(), c.user_id.as_str()])
        .await;
    a.wpatch(
        &role_path(&ch.id, &b.user_id),
        &json!({ "role": "manager" }),
    )
    .await
    .expect(200);
    let ops = start_call(&a, &ch.id).await;
    c.call_action(&ops, "join").await.expect(200);
    // Carol, a plain member, may not.
    c.wdelete(&remove_path(&ops, &a.user_id))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    b.wdelete(&remove_path(&ops, &c.user_id)).await.expect(204);
    assert_eq!(participants(&a, &ops).await, vec![a.user_id.clone()]);
    // And they join again.
    c.call_action(&ops, "join").await.expect(200);
    assert!(participants(&a, &ops).await.contains(&c.user_id));
}

#[tokio::test]
async fn a_removed_person_loses_their_media_at_once_and_joins_again() {
    let srv = TestServer::start_with(relay_opts()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let started: StartCallResponse = a.call_start(&g.id, &json!({})).await.typed();
    let call = started.call.id.clone();
    let joined: StartCallResponse = b.call_action(&call, "join").await.typed();
    let t = joined
        .join
        .transports
        .iter()
        .find(|t| t.kind == "websocket")
        .expect("a websocket transport")
        .clone();
    let (mut ws, _) = tokio_tungstenite::connect_async(&t.url)
        .await
        .expect("connect");
    ws.send(Ws::Text(t.ticket.clone().into()))
        .await
        .expect("send the ticket");
    // The first packet means the relay opened Bob's session.
    let first = ws.next().await.expect("a packet").expect("a packet");
    assert!(matches!(first, Ws::Binary(_)), "{first:?}");
    let org = srv.state.resolver.resolve(None, "/").expect("org").org_id;
    let relay = srv.state.features.relay().expect("the relay");
    assert!(relay.members(&org, &call).contains(&b.user_id));

    // Alice removes Bob: his media closes at once with 4023.
    a.wdelete(&remove_path(&call, &b.user_id)).await.expect(204);
    let mut code = None;
    loop {
        match ws.next().await {
            Some(Ok(Ws::Close(f))) => {
                code = Some(f.map_or(1005, |f| u16::from(f.code)));
                break;
            }
            Some(Ok(_)) => {}
            Some(Err(_)) | None => break,
        }
    }
    assert_eq!(code, Some(CLOSE_MEDIA_ENDED));
    assert!(!relay.members(&org, &call).contains(&b.user_id));

    // Bob joins again and gets a fresh media credential.
    let again: StartCallResponse = b.call_action(&call, "join").await.typed();
    assert_eq!(again.call.participants.len(), 2);
    assert!(!again.join.transports.is_empty());
}

#[test]
fn media_settings_are_registered_and_build_the_media_config() {
    for k in ["media.url", "media.key", "media.token_ttl_seconds"] {
        assert!(parla_server::cli::settings::key(k).is_some(), "{k}");
    }
    let media = "0123456789abcdef".repeat(2);
    let key = media.as_str();
    let r = resolve_all(
        None,
        &env_of(&[
            ("PARLA_SERVER_MEDIA_URL", "wss://media.example.org"),
            ("PARLA_SERVER_MEDIA_KEY", key),
            ("PARLA_SERVER_MEDIA_TOKEN_TTL_SECONDS", "120"),
        ]),
    )
    .unwrap();
    let (_, c) = build(&r).unwrap();
    let m = c.media.expect("media configured");
    assert_eq!(
        (m.url.as_str(), m.key.as_str(), m.token_ttl_s),
        ("wss://media.example.org", key, 120)
    );
    // Without the url there are no calls; a key alone, a short key and a
    // silly lifetime are errors.
    let (_, c) = build(&resolve_all(None, &env_of(&[])).unwrap()).unwrap();
    assert!(c.media.is_none());
    for env in [
        vec![("PARLA_SERVER_MEDIA_KEY", key)],
        vec![("PARLA_SERVER_MEDIA_URL", "wss://m.example.org")],
        vec![
            ("PARLA_SERVER_MEDIA_URL", "wss://m.example.org"),
            ("PARLA_SERVER_MEDIA_KEY", "short"),
        ],
        vec![
            ("PARLA_SERVER_MEDIA_URL", "wss://m.example.org"),
            ("PARLA_SERVER_MEDIA_KEY", key),
            ("PARLA_SERVER_MEDIA_TOKEN_TTL_SECONDS", "900"),
        ],
    ] {
        let r = resolve_all(None, &env_of(&env)).unwrap();
        assert!(build(&r).is_err(), "{env:?}");
    }
}

#[tokio::test]
async fn members_carry_in_call_while_they_are_in_a_call() {
    let srv = TestServer::start_with(with_media()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let mut wb = b.live().await;
    let in_call = |boot: parla_protocol::Bootstrap, who: &str| {
        boot.members.iter().find(|m| m.id == who).unwrap().in_call
    };
    assert!(!in_call(b.bootstrap().await, &a.user_id));
    let r = a.call_start(&g.id, &json!({})).await;
    r.expect(201);
    let call = r.json()["call"]["id"].as_str().unwrap().to_owned();
    let evs = events_of(&quiet(&mut wb).await);
    let flips: Vec<bool> = evs
        .iter()
        .filter_map(|e| match &e.event {
            Event::MemberUpdated { member } if member.id == a.user_id => Some(member.in_call),
            _ => None,
        })
        .collect();
    assert_eq!(flips, vec![true], "member_updated says alice is in a call");
    assert!(in_call(b.bootstrap().await, &a.user_id));
    assert!(!in_call(b.bootstrap().await, &b.user_id));
    // Leaving (the last person ends the call) clears it.
    a.call_action(&call, "leave").await.expect(204);
    let evs = events_of(&quiet(&mut wb).await);
    let flips: Vec<bool> = evs
        .iter()
        .filter_map(|e| match &e.event {
            Event::MemberUpdated { member } if member.id == a.user_id => Some(member.in_call),
            _ => None,
        })
        .collect();
    assert_eq!(flips, vec![false]);
    assert!(!in_call(b.bootstrap().await, &a.user_id));
}

async fn media() -> (TestServer, Client, Client, Client) {
    let srv = TestServer::start_with(with_media()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    (srv, a, b, c)
}

#[tokio::test]
async fn a_participant_rings_members_into_a_call_that_has_started() {
    let (_srv, a, b, c) = media().await;
    let g = a.conversation("general").await;
    let call = a.call_start(&g.id, &json!({})).await.expect(201).json()["call"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (mut wb, mut wc) = (b.live().await, c.live().await);
    // Only someone in the call invites.
    b.wpost(
        &format!("/calls/{call}/invite"),
        &json!({ "user_ids": [c.user_id] }),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    let r = a
        .wpost(
            &format!("/calls/{call}/invite"),
            &json!({ "user_ids": [b.user_id] }),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(r["ringing"], json!([b.user_id]));
    let eb = events_of(&quiet(&mut wb).await);
    let ring = of_json(&eb, "call_ring");
    assert_eq!(ring.len(), 1);
    assert_eq!(ring[0]["from"], a.user_id.as_str());
    assert!(
        !events_of(&quiet(&mut wc).await)
            .iter()
            .any(|e| { common::http::event_type(&e.event) == "call_ring" })
    );
    // Ringing again does not ring twice; the caller and members in the call
    // are skipped.
    a.wpost(
        &format!("/calls/{call}/invite"),
        &json!({ "user_ids": [b.user_id, a.user_id] }),
    )
    .await
    .expect(200);
    assert!(of_json(&events_of(&quiet(&mut wb).await), "call_ring").is_empty());
    // Declining takes the ring away.
    b.call_action(&call, "decline").await.expect(204);
    let now = a.wget(&format!("/calls/{call}")).await.expect(200).json();
    assert!(now["ringing"].is_null() || now["ringing"] == json!([]));
    // Someone who declined is not rung again; they can still join.
    a.wpost(
        &format!("/calls/{call}/invite"),
        &json!({ "user_ids": [b.user_id] }),
    )
    .await
    .expect_error(409, ErrorCode::Conflict);
    // Accepting is joining.
    b.wpost(&format!("/calls/{call}/join"), &json!({}))
        .await
        .expect(200);
    let now = a.wget(&format!("/calls/{call}")).await.expect(200).json();
    assert_eq!(now["participants"].as_array().unwrap().len(), 2);
    // Bad requests.
    a.wpost(&format!("/calls/{call}/invite"), &json!({ "user_ids": [] }))
        .await
        .expect(400);
    a.wpost(
        &format!("/calls/{call}/invite"),
        &json!({ "user_ids": ["u_nobody"] }),
    )
    .await
    .expect(400);
    // Not a call anyone else can see.
    let private = channel(&a, "huddle", "private", &[]).await;
    let pc = a.call_start(&private, &json!({})).await.expect(201).json()["call"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    c.wpost(
        &format!("/calls/{pc}/invite"),
        &json!({ "user_ids": [b.user_id] }),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn an_invite_can_add_a_person_to_a_channel_but_never_to_a_direct_conversation() {
    let (_srv, a, b, c) = media().await;
    let private = channel(&a, "huddle", "private", &[&b.user_id]).await;
    let call = a.call_start(&private, &json!({})).await.expect(201).json()["call"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // Carol is outside the private channel: an admin's invite adds her.
    let mut wc = c.live().await;
    a.wpost(
        &format!("/calls/{call}/invite"),
        &json!({ "user_ids": [c.user_id] }),
    )
    .await
    .expect(200);
    assert_eq!(
        of_json(&events_of(&quiet(&mut wc).await), "call_ring").len(),
        1
    );
    // Bob may not add people to a private channel when the policy says no.
    a.set_perm("invite", "admins").await;
    let d = a.create_channel("huddle2", "private", &[&b.user_id]).await;
    let call2 = a.call_start(&d.id, &json!({})).await.expect(201).json()["call"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    b.wpost(&format!("/calls/{call2}/join"), &json!({}))
        .await
        .expect(200);
    b.wpost(
        &format!("/calls/{call2}/invite"),
        &json!({ "user_ids": [c.user_id] }),
    )
    .await
    .expect(403);
    // A direct conversation never gains a person.
    let dm = a.dm_with(&b).await;
    let dcall = a
        .call_start(&dm, &json!({ "ring": false }))
        .await
        .expect(201)
        .json()["call"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    a.wpost(
        &format!("/calls/{dcall}/invite"),
        &json!({ "user_ids": [c.user_id] }),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    // But a member of it can be rung.
    a.wpost(
        &format!("/calls/{dcall}/invite"),
        &json!({ "user_ids": [b.user_id] }),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn invites_respect_do_not_disturb_time_out_and_are_bounded_per_minute() {
    let clk = clock();
    let srv = TestServer::start_with_clock(clk.clone(), with_media()).await;
    srv.state.start_background();
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let call = a.call_start(&g.id, &json!({})).await.expect(201).json()["call"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    b.put_json(
        "/v1/me/dnd",
        &json!({ "snooze_until": common::convs_people::T0 + 3600 * SEC }),
    )
    .await
    .expect(200);
    let (mut wb, mut wc) = (b.live().await, c.live().await);
    a.wpost(
        &format!("/calls/{call}/invite"),
        &json!({ "user_ids": [b.user_id, c.user_id] }),
    )
    .await
    .expect(200);
    assert!(
        of_json(&events_of(&quiet(&mut wb).await), "call_ring").is_empty(),
        "no ring in do-not-disturb"
    );
    let ec = collect_events(&mut wc, |evs| has(evs, "call_ring")).await;
    assert_eq!(of_json(&ec, "call_ring").len(), 1);
    // The ring job times both out.
    srv.advance(&clk, 31);
    let ec = collect_events(&mut wc, |evs| has(evs, "call_ring_cancelled")).await;
    assert_eq!(of_json(&ec, "call_ring_cancelled").len(), 1);
    let now = a.wget(&format!("/calls/{call}")).await.expect(200).json();
    assert!(now["ringing"].is_null() || now["ringing"] == json!([]));
    // A burst of invitations to one call is cut off; a minute later it works.
    let mut statuses = vec![];
    for _ in 0..12 {
        statuses.push(
            a.wpost(
                &format!("/calls/{call}/invite"),
                &json!({ "user_ids": [c.user_id] }),
            )
            .await
            .status,
        );
    }
    assert!(statuses.contains(&429), "{statuses:?}");
    srv.advance(&clk, 61);
    a.wpost(
        &format!("/calls/{call}/invite"),
        &json!({ "user_ids": [c.user_id] }),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn without_a_media_server_invites_are_unsupported() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    a.wpost("/calls/ca_x/invite", &json!({ "user_ids": ["u_x"] }))
        .await
        .expect_error(422, ErrorCode::Unsupported);
    let _ = Opts::default();
}

#[tokio::test]
async fn a_workspace_without_calls_refuses_them_and_ends_the_running_ones() {
    let srv = TestServer::start_with(with_media()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    assert_eq!(a.settings().await["calls_enabled"], true);
    a.call_start(&g.id, &json!({})).await.expect(201);
    assert_eq!(
        a.wget("/calls").await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // Only an admin turns it off.
    b.patch_settings(&json!({"calls_enabled": false}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.patch_settings(&json!({"calls_enabled": "no"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let s = a
        .patch_settings(&json!({"calls_enabled": false}))
        .await
        .expect(200)
        .json();
    assert_eq!(s["calls_enabled"], false);
    // The call that was running ended with the switch.
    assert_eq!(a.wget("/calls").await.json()["items"], json!([]));
    // Starting answers a clear refusal naming the policy.
    let e = b
        .call_start(&g.id, &json!({}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(policy_of(&e), "calls_enabled");
    assert!(!b.bootstrap().await.policies.can("calls"));
    // Turning it back on lets people call again.
    a.patch_settings(&json!({"calls_enabled": true}))
        .await
        .expect(200);
    assert!(b.bootstrap().await.policies.can("calls"));
    b.call_start(&g.id, &json!({})).await.expect(201);
}

#[tokio::test]
async fn a_channel_can_disallow_calls_and_managers_decide() {
    let srv = TestServer::start_with(with_media()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let ch = a
        .create_channel("quiet", "channel", &[&b.user_id, &c.user_id])
        .await;
    a.wpatch(
        &format!("/conversations/{}/members/{}", ch.id, b.user_id),
        &json!({ "role": "manager" }),
    )
    .await
    .expect(200);
    a.call_start(&ch.id, &json!({})).await.expect(201);
    // A plain member may not switch it; a manager may.
    c.patch_conv(&ch.id, &json!({"calls_allowed": false}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let r = b.patch_conv(&ch.id, &json!({"calls_allowed": false})).await;
    r.expect(200);
    // The call in the channel ended with the switch.
    assert_eq!(a.wget("/calls").await.json()["items"], json!([]));
    let e = c
        .call_start(&ch.id, &json!({}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(policy_of(&e), "calls_allowed");
    // Readers see the restriction in the conversation's policies.
    let conv = c.conversation_by_id(&ch.id).await;
    let p = conv.policies.expect("a restricted channel has policies");
    assert!(!p.can("calls"));
    assert_eq!(p.extra["calls_allowed"], json!(false));
    // Other channels are unaffected.
    let g = a.conversation("general").await;
    c.call_start(&g.id, &json!({})).await.expect(201);
    b.patch_conv(&ch.id, &json!({"calls_allowed": true}))
        .await
        .expect(200);
    c.call_start(&ch.id, &json!({})).await.expect(201);
}

async fn call_in_general(srv: &TestServer) -> (Client, Client, String) {
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let id = a.call_start(&g.id, &json!({})).await.expect(201).json()["call"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    (a, b, id)
}

#[tokio::test]
async fn nobody_is_rung_again_after_declining() {
    let srv = TestServer::start_with(with_media()).await;
    let (a, b, call) = call_in_general(&srv).await;
    let inv = json!({ "user_ids": [b.user_id] });
    a.wpost(&format!("/calls/{call}/invite"), &inv)
        .await
        .expect(200);
    b.call_action(&call, "decline").await.expect(204);
    a.wpost(&format!("/calls/{call}/invite"), &inv)
        .await
        .expect_error(409, ErrorCode::Conflict);
}

#[tokio::test]
async fn a_person_is_rung_at_most_three_times_into_one_call() {
    let clk = b34_clock();
    let srv = TestServer::start_with_clock(clk.clone(), with_media()).await;
    srv.state.start_background();
    let (a, b, call) = call_in_general(&srv).await;
    let inv = json!({ "user_ids": [b.user_id] });
    for n in 1..=3 {
        a.wpost(&format!("/calls/{call}/invite"), &inv)
            .await
            .expect(200);
        srv.advance(&clk, 31);
        // The ring timed out: the next one is a new ring.
        for _ in 0..100 {
            let c = a.wget(&format!("/calls/{call}")).await.expect(200).json();
            if c["ringing"].is_null() || c["ringing"] == json!([]) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        let _ = n;
    }
    a.wpost(&format!("/calls/{call}/invite"), &inv)
        .await
        .expect_error(409, ErrorCode::Conflict);
}
