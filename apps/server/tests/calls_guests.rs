//! Calls (S 8.6.7, P 9.5.2): guest links, admission and the
//! guest socket.

mod common;

use std::time::Duration;

use common::convs_people::{clock, events_of, quiet};
use common::http::{Client, Opts, Resp, TestServer};
use futures_util::{SinkExt, StreamExt};
use parla_protocol::{CLOSE_MEDIA_ENDED, ErrorCode, ServerFrame, StartCallResponse};
use parla_server::media::RelayConfig;
use parla_server_ext::MediaServer;
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A server with the built-in relay, so guests get real tickets, and a join
/// page (guest links are off without one; `calls_guest_page.rs`).
fn relay_opts() -> Opts {
    Opts {
        tweak: Box::new(|cfg| {
            cfg.relay = Some(RelayConfig::default());
            let page = parla_server::guest_page::GuestPage::from_files([(
                "index.html".to_owned(),
                b"<!doctype html>".to_vec(),
            )])
            .expect("a page");
            cfg.guest_page = Some(std::sync::Arc::new(page));
        }),
        ..Opts::default()
    }
}

fn guest_link_path(call: &str) -> String {
    format!("/calls/{call}/guest-links")
}

fn guest_path(call: &str, guest: &str) -> String {
    format!("/calls/{call}/guests/{guest}")
}

fn guest_action(call: &str, guest: &str, action: &str) -> String {
    format!("/calls/{call}/guests/{guest}/{action}")
}

fn code_of(url: &str) -> String {
    url.rsplit('/').next().unwrap_or_default().to_owned()
}

async fn start_call(a: &Client, conv: &str) -> String {
    let r = a.call_start(conv, &json!({})).await;
    r.expect(201);
    let started: StartCallResponse = r.typed();
    started.call.id
}

async fn create_link(c: &Client, call: &str) -> Value {
    let r = c.wpost(&guest_link_path(call), &json!({})).await;
    r.expect(201);
    r.json()
}

/// `POST /v1/call-guests/{code}` with no account.
async fn join_as_guest(srv: &TestServer, code: &str, name: &str) -> Resp {
    let anon = Client::raw(&srv.base, "");
    anon.post_json(
        &format!("/v1/call-guests/{code}"),
        &json!({ "display_name": name }),
    )
    .await
}

/// Creates a guest and returns `(guest_id, guest_secret)`.
async fn a_guest(srv: &TestServer, code: &str, name: &str) -> (String, String) {
    let r = join_as_guest(srv, code, name).await;
    r.expect(201);
    let v = r.json();
    (
        v["guest_id"].as_str().expect("guest_id").to_owned(),
        v["guest_secret"].as_str().expect("guest_secret").to_owned(),
    )
}

async fn open_guest(srv: &TestServer, secret: &str) -> WsStream {
    let url = format!(
        "{}/v1/call-guests/socket",
        srv.base.replacen("http", "ws", 1)
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("connect the guest socket");
    ws.send(Ws::Text(
        json!({ "guest_secret": secret }).to_string().into(),
    ))
    .await
    .expect("send the guest secret");
    ws
}

/// The next text frame of the guest socket, or `None` within `within`.
async fn guest_frame(ws: &mut WsStream, within: Duration) -> Option<Value> {
    loop {
        match tokio::time::timeout(within, ws.next()).await {
            Err(_) | Ok(None) => return None,
            Ok(Some(Err(_))) => return None,
            Ok(Some(Ok(Ws::Text(t)))) => {
                return serde_json::from_str::<Value>(t.as_str()).ok();
            }
            Ok(Some(Ok(Ws::Close(_)))) => return None,
            Ok(Some(Ok(_))) => {}
        }
    }
}

async fn next_frame(ws: &mut WsStream) -> Value {
    guest_frame(ws, Duration::from_secs(5))
        .await
        .expect("a guest frame")
}

/// Waits for a frame of type `ty`.
async fn frame_of(ws: &mut WsStream, ty: &str) -> Value {
    for _ in 0..10 {
        let f = next_frame(ws).await;
        if f["type"] == ty {
            return f;
        }
    }
    panic!("no `{ty}` frame arrived");
}

async fn guest_close(ws: &mut WsStream) -> u16 {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), ws.next()).await {
            Err(_) | Ok(None) => return 1006,
            Ok(Some(Err(_))) => return 1006,
            Ok(Some(Ok(Ws::Close(f)))) => return f.map_or(1005, |f| u16::from(f.code)),
            Ok(Some(Ok(_))) => {}
        }
    }
}

/// Connects the relay's media socket for a transport and sends its ticket.
async fn media(t: &Value) -> WsStream {
    let (mut ws, _) = tokio_tungstenite::connect_async(t["url"].as_str().unwrap())
        .await
        .expect("connect the media socket");
    ws.send(Ws::Text(t["ticket"].as_str().unwrap().into()))
        .await
        .expect("send the ticket");
    ws
}

async fn media_first(ws: &mut WsStream) -> Option<Ws> {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), ws.next()).await {
            Err(_) | Ok(None) => return None,
            Ok(Some(Err(_))) => return None,
            Ok(Some(Ok(m))) => match m {
                Ws::Binary(_) => return Some(m),
                Ws::Close(f) => return Some(Ws::Close(f)),
                _ => {}
            },
        }
    }
}

async fn media_close(ws: &mut WsStream) -> u16 {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), ws.next()).await {
            Err(_) | Ok(None) => return 1006,
            Ok(Some(Err(_))) => return 1006,
            Ok(Some(Ok(Ws::Close(f)))) => return f.map_or(1005, |f| u16::from(f.code)),
            Ok(Some(Ok(_))) => {}
        }
    }
}

fn events(fs: &[ServerFrame]) -> Vec<Value> {
    events_of(fs)
        .iter()
        .map(|e| serde_json::to_value(&e.event).unwrap())
        .collect()
}

fn of_type(evs: &[Value], ty: &str) -> Vec<Value> {
    evs.iter().filter(|e| e["type"] == ty).cloned().collect()
}

fn websocket_of(frame: &Value) -> Value {
    frame["transports"]
        .as_array()
        .and_then(|ts| ts.iter().find(|t| t["kind"] == "websocket"))
        .cloned()
        .unwrap_or_else(|| panic!("no websocket transport: {frame}"))
}

// --------------------------------------------------------------- the setting

#[tokio::test]
async fn guest_links_follow_the_workspace_setting() {
    let srv = TestServer::start_with(relay_opts()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let call = start_call(&a, &g.id).await;
    b.call_action(&call, "join").await.expect(200);

    // Off: nobody, not even an admin.
    a.patch_settings(&json!({ "call_guest_links": "off" }))
        .await
        .expect(200);
    for who in [&a, &b] {
        let e = who
            .wpost(&guest_link_path(&call), &json!({}))
            .await
            .expect_error(403, ErrorCode::Forbidden);
        assert_eq!(e.error.detail["policy"], "call_guest_links");
    }
    // Admins: the owner may, a member may not.
    a.patch_settings(&json!({ "call_guest_links": "admins" }))
        .await
        .expect(200);
    b.wpost(&guest_link_path(&call), &json!({}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let made = create_link(&a, &call).await;
    assert!(
        made["url"]
            .as_str()
            .unwrap()
            .starts_with(&format!("{}/call/", srv.base)),
        "{made}"
    );
    assert!(made["expires"].as_u64().unwrap() > 0);
    assert_eq!(made["max_uses"], 10);
    // Members (the default): any participant.
    a.patch_settings(&json!({ "call_guest_links": "members" }))
        .await
        .expect(200);
    create_link(&b, &call).await;
    // A conversation member outside the call is refused.
    c.wpost(&guest_link_path(&call), &json!({}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // An unknown call, or one this member cannot see, is not found.
    c.wpost(&guest_link_path("ca_unknown"), &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    let leads = a.conversation("leads").await;
    let private = start_call(&a, &leads.id).await;
    c.wpost(&guest_link_path(&private), &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.call_action(&private, "leave").await.expect(204);

    // A bad value is a bad request naming the field.
    let e = a
        .patch_settings(&json!({ "call_guest_links": "everyone" }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    assert_eq!(e.error.detail["field"], "call_guest_links");

    // An ended call has no links.
    b.call_action(&call, "leave").await.expect(204);
    a.call_action(&call, "leave").await.expect(204);
    a.wpost(&guest_link_path(&call), &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

// ------------------------------------------------------------------ a link

#[tokio::test]
async fn a_code_creates_one_guest_per_use_up_to_the_maximum() {
    let srv = TestServer::start_with(relay_opts()).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let call = start_call(&a, &g.id).await;
    let made = create_link(&a, &call).await;
    let code = code_of(made["url"].as_str().unwrap());

    // Display names are 1 to 80 characters after trimming, before any use.
    for name in [String::new(), "   ".to_owned(), "x".repeat(81)] {
        let e = join_as_guest(&srv, &code, &name)
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
        assert_eq!(e.error.detail["field"], "display_name");
    }

    let mut seen = vec![];
    for n in 0..10 {
        let (id, secret) = a_guest(&srv, &code, &format!("guest {n}")).await;
        assert!(!seen.contains(&id), "a fresh guest each time");
        assert!(!secret.is_empty());
        seen.push(id);
    }
    // The eleventh person finds nothing.
    join_as_guest(&srv, &code, "one too many")
        .await
        .expect_error(404, ErrorCode::NotFound);

    // Listing shows the use count and never the code or the address.
    let r = a.wget(&guest_link_path(&call)).await;
    r.expect(200);
    let list = r.json();
    let items = list["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "{list}");
    assert_eq!(items[0]["id"], made["id"]);
    assert_eq!(items[0]["uses"], 10);
    assert_eq!(items[0]["max_uses"], 10);
    assert_eq!(items[0]["revoked"], false);
    assert!(items[0]["url"].is_null(), "no code in the listing");
}

#[tokio::test]
async fn a_link_expires_after_a_day_or_when_the_call_ends() {
    let clk = clock();
    let srv = TestServer::start_with_clock(clk.clone(), relay_opts()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let call = start_call(&a, &g.id).await;
    // A second person keeps the call (and its link) alive across the day; a
    // lone participant would be ended by the idle deadline first.
    b.call_action(&call, "join").await.expect(200);
    let code = code_of(create_link(&a, &call).await["url"].as_str().unwrap());

    // Just inside the day it works, after it it is not found.
    srv.advance(&clk, 86_399);
    let (guest, _) = a_guest(&srv, &code, "late").await;
    a.wpost(&guest_action(&call, &guest, "deny"), &json!({}))
        .await
        .expect(204);
    srv.advance(&clk, 2);
    join_as_guest(&srv, &code, "too late")
        .await
        .expect_error(404, ErrorCode::NotFound);

    // The end of the call ends every link, however young.
    let ops = a.create_channel("guest-expiry", "channel", &[]).await;
    let other = start_call(&a, &ops.id).await;
    let code = code_of(create_link(&a, &other).await["url"].as_str().unwrap());
    a.call_action(&other, "leave").await.expect(204);
    join_as_guest(&srv, &code, "after the call")
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn revoking_a_link_stops_it() {
    let srv = TestServer::start_with(relay_opts()).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let call = start_call(&a, &g.id).await;
    let made = create_link(&a, &call).await;
    let link = made["id"].as_str().unwrap();
    let code = code_of(made["url"].as_str().unwrap());
    a_guest(&srv, &code, "early bird").await;

    a.wdelete(&format!("{}/{}", guest_link_path(&call), link))
        .await
        .expect(204);
    let list = a.wget(&guest_link_path(&call)).await.json();
    assert_eq!(list["items"][0]["revoked"], true, "{list}");
    join_as_guest(&srv, &code, "revoked")
        .await
        .expect_error(404, ErrorCode::NotFound);
    // Revoking twice, or a link that does not exist, is not found.
    a.wdelete(&format!("{}/{}", guest_link_path(&call), link))
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.wdelete(&format!("{}/cgl_unknown", guest_link_path(&call)))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

// ------------------------------------------------------- waiting and admission

#[tokio::test]
async fn waiting_then_admitted_delivers_tickets_the_relay_accepts() {
    let srv = TestServer::start_with(relay_opts()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let call = start_call(&a, &g.id).await;
    b.call_action(&call, "join").await.expect(200);
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    let code = code_of(create_link(&a, &call).await["url"].as_str().unwrap());
    let (guest, secret) = a_guest(&srv, &code, "Dana").await;
    let mut ws = open_guest(&srv, &secret).await;

    // The guest waits, and every participant hears it.
    let waiting = frame_of(&mut ws, "waiting").await;
    assert_eq!(waiting["call"], call.as_str());
    assert_eq!(waiting["guest"], guest.as_str());
    assert_eq!(waiting["display_name"], "Dana");
    let names = frame_of(&mut ws, "participants").await;
    let people: Vec<&str> = names["participants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["display_name"].as_str().unwrap())
        .collect();
    assert_eq!(people, vec!["Alice", "Bob"], "{names}");
    for w in [&mut wa, &mut wb] {
        let evs = events(&quiet(w).await);
        let waits = of_type(&evs, "call_guest_waiting");
        assert_eq!(waits.len(), 1, "{evs:?}");
        assert_eq!(waits[0]["call"], call.as_str());
        assert_eq!(waits[0]["guest"], guest.as_str());
        assert_eq!(waits[0]["display_name"], "Dana");
    }

    // Any person in the call admits; the guest gets tickets for the relay.
    b.wpost(&guest_action(&call, &guest, "admit"), &json!({}))
        .await
        .expect(204);
    let admitted = frame_of(&mut ws, "admitted").await;
    assert_eq!(admitted["guest"], guest.as_str());
    let limits = &admitted["limits"];
    assert!(limits["max_bitrate_kbps"].is_u64() && limits["video"].is_u64());
    let t = websocket_of(&admitted);
    let mut media_ws = media(&t).await;
    assert!(
        matches!(media_first(&mut media_ws).await, Some(Ws::Binary(_))),
        "the guest's ticket opens the media socket"
    );
    let org = srv.state.resolver.resolve(None, "/").expect("org").org_id;
    let relay = srv.state.features.relay().expect("the relay");
    assert!(
        relay
            .members(&org, &call)
            .contains(&format!("guest:{guest}")),
        "the guest is in the room"
    );
    let evs = events(&quiet(&mut wa).await);
    assert_eq!(of_type(&evs, "call_guest_admitted").len(), 1, "{evs:?}");
    // The participant list now includes the guest.
    let names = frame_of(&mut ws, "participants").await;
    let guest_entry = names["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["display_name"] == "Dana")
        .cloned()
        .expect("the guest is listed");
    assert_eq!(guest_entry["guest"], true);

    // A guest secret opens no other route.
    let as_guest = Client::raw(&srv.base, &secret);
    as_guest
        .get(&format!("/v1/workspaces/{}/calls", a.ws))
        .await
        .expect_error(401, ErrorCode::Unauthenticated);
    as_guest
        .get(&format!("/v1/workspaces/{}/bootstrap", a.ws))
        .await
        .expect_error(401, ErrorCode::Unauthenticated);
    // Neither is the secret a media ticket.
    let invented = json!({ "kind": "websocket", "url": t["url"], "ticket": secret });
    let mut not_media = media(&invented).await;
    assert_eq!(media_close(&mut not_media).await, 4020);

    // Removing the guest closes their media at once.
    a.wdelete(&guest_path(&call, &guest)).await.expect(204);
    assert_eq!(media_close(&mut media_ws).await, CLOSE_MEDIA_ENDED);
    assert!(
        !relay
            .members(&org, &call)
            .contains(&format!("guest:{guest}"))
    );
    let removed = frame_of(&mut ws, "removed").await;
    assert_eq!(removed["guest"], guest.as_str());
    assert_eq!(guest_close(&mut ws).await, CLOSE_MEDIA_ENDED);
    let evs = events(&quiet(&mut wa).await);
    assert_eq!(of_type(&evs, "call_guest_left").len(), 1, "{evs:?}");
}

#[tokio::test]
async fn a_guest_that_is_denied_gets_nothing_and_is_told_so() {
    let srv = TestServer::start_with(relay_opts()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let call = start_call(&a, &g.id).await;
    b.call_action(&call, "join").await.expect(200);
    let mut wa = a.live().await;
    let code = code_of(create_link(&a, &call).await["url"].as_str().unwrap());
    let (guest, secret) = a_guest(&srv, &code, "Eve").await;
    let mut ws = open_guest(&srv, &secret).await;
    let _ = frame_of(&mut ws, "waiting").await;

    b.wpost(&guest_action(&call, &guest, "deny"), &json!({}))
        .await
        .expect(204);
    let denied = frame_of(&mut ws, "denied").await;
    assert_eq!(denied["guest"], guest.as_str());
    assert_eq!(guest_close(&mut ws).await, 4003);
    let evs = events(&quiet(&mut wa).await);
    assert_eq!(of_type(&evs, "call_guest_admitted").len(), 0);
    assert_eq!(of_type(&evs, "call_guest_left").len(), 1, "{evs:?}");
    // A guest who connects only now is told the decision too.
    let mut late = open_guest(&srv, &secret).await;
    let denied = frame_of(&mut late, "denied").await;
    assert_eq!(denied["guest"], guest.as_str());
    assert_eq!(guest_close(&mut late).await, 4003);

    // A decision is made once, and an unknown guest does not exist.
    a.wpost(&guest_action(&call, &guest, "deny"), &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.wpost(&guest_action(&call, &guest, "admit"), &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.wpost(&guest_action(&call, "cg_unknown", "admit"), &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn an_unanswered_guest_is_denied_after_two_minutes() {
    let clk = clock();
    let srv = TestServer::start_with_clock(clk.clone(), relay_opts()).await;
    srv.state.start_background();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let call = start_call(&a, &g.id).await;
    b.call_action(&call, "join").await.expect(200);
    let mut wa = a.live().await;
    let code = code_of(create_link(&a, &call).await["url"].as_str().unwrap());
    let (guest, secret) = a_guest(&srv, &code, "Finn").await;
    let mut ws = open_guest(&srv, &secret).await;
    let _ = frame_of(&mut ws, "waiting").await;
    let _ = frame_of(&mut ws, "participants").await;
    let _ = quiet(&mut wa).await;

    srv.advance(&clk, 119);
    assert!(
        guest_frame(&mut ws, Duration::from_millis(300))
            .await
            .is_none(),
        "119 s: still waiting"
    );
    srv.advance(&clk, 2);
    let denied = frame_of(&mut ws, "denied").await;
    assert_eq!(denied["guest"], guest.as_str());
    assert_eq!(guest_close(&mut ws).await, 4003);
    let evs = events(&quiet(&mut wa).await);
    assert_eq!(of_type(&evs, "call_guest_left").len(), 1, "{evs:?}");
    // The guest is not admitted afterwards.
    a.wpost(&guest_action(&call, &guest, "admit"), &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // The link still has its uses.
    let list = a.wget(&guest_link_path(&call)).await.json();
    assert_eq!(list["items"][0]["uses"], 1);
}

#[tokio::test]
async fn the_last_member_leaving_ends_the_call_for_guests() {
    let srv = TestServer::start_with(relay_opts()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let call = start_call(&a, &g.id).await;
    b.call_action(&call, "join").await.expect(200);
    let code = code_of(create_link(&a, &call).await["url"].as_str().unwrap());
    let (admitted_guest, admitted_secret) = a_guest(&srv, &code, "Gus").await;
    let mut media_ws = {
        a.wpost(&guest_action(&call, &admitted_guest, "admit"), &json!({}))
            .await
            .expect(204);
        let mut ws = open_guest(&srv, &admitted_secret).await;
        let admitted = frame_of(&mut ws, "admitted").await;
        let t = websocket_of(&admitted);
        let media_ws = media(&t).await;
        (ws, media_ws)
    };
    let (_waiting_guest, waiting_secret) = a_guest(&srv, &code, "Hana").await;
    let mut waiting_ws = open_guest(&srv, &waiting_secret).await;
    let _ = frame_of(&mut waiting_ws, "waiting").await;

    // One member leaving is not the end.
    b.call_action(&call, "leave").await.expect(204);
    assert!(
        guest_frame(&mut media_ws.0, Duration::from_millis(300))
            .await
            .is_none_or(|f| f["type"] != "ended"),
        "the call goes on while a member is in it"
    );
    // The last one ends it: both guest sockets are told and closed, and the
    // admitted guest's media goes too.
    a.call_action(&call, "leave").await.expect(204);
    for ws in [&mut media_ws.0, &mut waiting_ws] {
        let ended = frame_of(ws, "ended").await;
        assert_eq!(ended["call"], call.as_str());
        assert_eq!(guest_close(ws).await, CLOSE_MEDIA_ENDED);
    }
    assert_eq!(media_close(&mut media_ws.1).await, CLOSE_MEDIA_ENDED);
    join_as_guest(&srv, &code, "after the end")
        .await
        .expect_error(404, ErrorCode::NotFound);
}

// ----------------------------------------------------------------- lockout

#[tokio::test]
async fn guessing_codes_locks_the_address_out() {
    let srv = TestServer::start_with(relay_opts()).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let call = start_call(&a, &g.id).await;
    let good = code_of(create_link(&a, &call).await["url"].as_str().unwrap());

    for n in 0..20 {
        join_as_guest(&srv, &format!("not-a-code-{n}"), "guess")
            .await
            .expect_error(404, ErrorCode::NotFound);
    }
    // The twenty-first failed guess locks the address for the link's life.
    join_as_guest(&srv, "not-a-code-21", "guess")
        .await
        .expect_error(429, ErrorCode::RateLimited);
    let e = join_as_guest(&srv, &good, "too late")
        .await
        .expect_error(429, ErrorCode::RateLimited);
    assert!(e.error.detail["retry_after_s"].as_u64().unwrap() >= 1);
    // The lockout outlives the guesses.
    join_as_guest(&srv, &good, "still locked")
        .await
        .expect_error(429, ErrorCode::RateLimited);
}

// ------------------------------------------------------------ screen sharing

#[tokio::test]
async fn the_guest_screen_setting_is_listed_and_editable() {
    let srv = TestServer::start_with(relay_opts()).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let call = start_call(&a, &g.id).await;
    let code = code_of(create_link(&a, &call).await["url"].as_str().unwrap());
    // With screen sharing off a guest is still admitted for audio and video.
    a.patch_settings(&json!({ "call_guest_screen": false }))
        .await
        .expect(200);
    let (guest, secret) = a_guest(&srv, &code, "Iris").await;
    a.wpost(&guest_action(&call, &guest, "admit"), &json!({}))
        .await
        .expect(204);
    let mut ws = open_guest(&srv, &secret).await;
    let admitted = frame_of(&mut ws, "admitted").await;
    assert!(
        admitted["transports"]
            .as_array()
            .is_some_and(|t| !t.is_empty())
    );
    let s = a.settings().await;
    assert_eq!(s["call_guest_screen"], false);
    assert_eq!(
        s["call_guest_links"], "members",
        "the defaults are documented"
    );
    let e = a
        .patch_settings(&json!({ "call_guest_screen": "yes" }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    assert_eq!(e.error.detail["field"], "call_guest_screen");
}
