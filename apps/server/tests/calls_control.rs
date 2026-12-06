//! Pointers and remote control over the relay (P 9.5.4, design
//! `2026-11-28-call-remote-control-design.md` section 5): sealed control
//! packets (media type 64) between members' sessions over a real WebSocket
//! relay session, never to or from a guest, and the conformance checks.

mod common;

use std::time::Duration;

use common::http::{Client, Opts, TestServer};
use futures_util::{SinkExt, StreamExt};
use parla_conformance::{Outcome, Settings, run};
use parla_protocol::StartCallResponse;
use parla_server::media::RelayConfig;
use parla_server::media::filter::CONTROL_MEDIA_TYPE;
use protobuf::Message as _;
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use videocall_types::protos::media_packet::MediaPacket;
use videocall_types::protos::media_packet::media_packet::MediaType;
use videocall_types::protos::packet_wrapper::PacketWrapper;
use videocall_types::protos::packet_wrapper::packet_wrapper::PacketType;

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// The built-in relay and a join page, so guests get real tickets.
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

fn wrap(m: MediaPacket) -> Vec<u8> {
    PacketWrapper {
        packet_type: PacketType::MEDIA.into(),
        data: m.write_to_bytes().unwrap(),
        ..Default::default()
    }
    .write_to_bytes()
    .unwrap()
}

fn control(target: &str, data: &[u8]) -> Vec<u8> {
    wrap(MediaPacket {
        media_type: protobuf::EnumOrUnknown::from_i32(CONTROL_MEDIA_TYPE),
        user_id: target.as_bytes().to_vec(),
        data: data.to_vec(),
        ..Default::default()
    })
}

fn audio(data: &[u8]) -> Vec<u8> {
    wrap(MediaPacket {
        media_type: MediaType::AUDIO.into(),
        data: data.to_vec(),
        ..Default::default()
    })
}

/// A well-formed SFrame frame whose body is `marker` (at least a tag long).
fn sealed(marker: &[u8]) -> Vec<u8> {
    let mut v = vec![0b0100_0001];
    v.extend_from_slice(marker);
    v.resize(v.len().max(17), 0);
    v
}

async fn connect(url: &str, ticket: &str) -> WsStream {
    let (mut ws, _) = tokio_tungstenite::connect_async(url)
        .await
        .expect("connect the media socket");
    ws.send(Ws::Text(ticket.to_owned().into())).await.unwrap();
    // The session id comes first: the session is in the room.
    assert!(matches!(next(&mut ws).await, Some(Ws::Binary(_))));
    ws
}

async fn next(ws: &mut WsStream) -> Option<Ws> {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), ws.next()).await {
            Ok(Some(Ok(m @ (Ws::Binary(_) | Ws::Close(_))))) => return Some(m),
            Ok(Some(Ok(_))) => {}
            _ => return None,
        }
    }
}

/// Media packets until one carries `fence` as its data.
async fn until(ws: &mut WsStream, fence: &[u8]) -> Vec<(PacketWrapper, MediaPacket)> {
    let mut seen = vec![];
    loop {
        let Some(Ws::Binary(b)) = next(ws).await else {
            panic!("the fence never arrived; saw {} media packets", seen.len());
        };
        let w = PacketWrapper::parse_from_bytes(&b).unwrap();
        if w.packet_type.enum_value() != Ok(PacketType::MEDIA) {
            continue;
        }
        let m = MediaPacket::parse_from_bytes(&w.data).unwrap();
        let done = m.data == fence;
        seen.push((w, m));
        if done {
            return seen;
        }
    }
}

fn controls(v: &[(PacketWrapper, MediaPacket)]) -> Vec<&(PacketWrapper, MediaPacket)> {
    v.iter()
        .filter(|(_, m)| m.media_type.value() == CONTROL_MEDIA_TYPE)
        .collect()
}

fn websocket_of(transports: &Value) -> (String, String) {
    let t = transports
        .as_array()
        .and_then(|ts| ts.iter().find(|t| t["kind"] == "websocket"))
        .cloned()
        .expect("a websocket transport");
    (
        t["url"].as_str().unwrap().to_owned(),
        t["ticket"].as_str().unwrap().to_owned(),
    )
}

async fn join_ws(j: &StartCallResponse) -> WsStream {
    let t = j
        .join
        .transports
        .iter()
        .find(|t| t.kind == "websocket")
        .expect("a websocket transport");
    connect(&t.url, &t.ticket).await
}

/// A guest from a link, admitted by `by`, with its media socket open.
async fn admitted_guest(srv: &TestServer, by: &Client, call: &str) -> (String, WsStream) {
    let r = by
        .wpost(&format!("/calls/{call}/guest-links"), &json!({}))
        .await;
    r.expect(201);
    let code = r.json()["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    let anon = Client::raw(&srv.base, "");
    let r = anon
        .post_json(
            &format!("/v1/call-guests/{code}"),
            &json!({ "display_name": "Dana" }),
        )
        .await;
    r.expect(201);
    let v = r.json();
    let (guest, secret) = (
        v["guest_id"].as_str().unwrap().to_owned(),
        v["guest_secret"].as_str().unwrap().to_owned(),
    );
    let url = format!(
        "{}/v1/call-guests/socket",
        srv.base.replacen("http", "ws", 1)
    );
    let (mut gs, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    gs.send(Ws::Text(
        json!({ "guest_secret": secret }).to_string().into(),
    ))
    .await
    .unwrap();
    by.wpost(&format!("/calls/{call}/guests/{guest}/admit"), &json!({}))
        .await
        .expect(204);
    let admitted = loop {
        match tokio::time::timeout(Duration::from_secs(5), gs.next()).await {
            Ok(Some(Ok(Ws::Text(t)))) => {
                let f: Value = serde_json::from_str(t.as_str()).unwrap();
                if f["type"] == "admitted" {
                    break f;
                }
            }
            Ok(Some(Ok(_))) => {}
            other => panic!("no admitted frame: {other:?}"),
        }
    };
    let (u, t) = websocket_of(&admitted["transports"]);
    let media = connect(&u, &t).await;
    // The guest socket stays open while the media is.
    std::mem::forget(gs);
    (format!("guest:{guest}"), media)
}

#[tokio::test]
async fn control_packets_go_sealed_between_members_and_never_to_or_from_guests() {
    let srv = TestServer::start_with(relay_opts()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let caps = a.bootstrap().await.capabilities;
    assert!(
        caps.contains(&"call_control".into()) && caps.contains(&"call_e2ee".into()),
        "{caps:?}"
    );
    let g = a.conversation("general").await;
    let r = a.call_start(&g.id, &json!({})).await;
    r.expect(201);
    let first: StartCallResponse = r.typed();
    let call = first.call.id.clone();
    let jb: StartCallResponse = b.call_action(&call, "join").await.typed();
    let jc: StartCallResponse = c.call_action(&call, "join").await.typed();
    let mut wa = join_ws(&first).await;
    let mut wb = join_ws(&jb).await;
    let mut wc = join_ws(&jc).await;
    let (guest, mut wg) = admitted_guest(&srv, &a, &call).await;

    // Alice: unsealed and oversized are dropped; one to bob, one to all.
    for p in [
        control(&b.user_id, b"pointer 10,10"),
        control(&b.user_id, &sealed(&[1; 1100])),
        control(&guest, &sealed(b"to the guest")),
        control(&b.user_id, &sealed(b"to bob")),
        control("", &sealed(b"to everyone")),
        audio(b"fence a"),
    ] {
        wa.send(Ws::Binary(p.into())).await.unwrap();
    }
    let seen = until(&mut wb, b"fence a").await;
    let got = controls(&seen);
    assert_eq!(got.len(), 2, "only the sealed ones of the right size");
    assert_eq!(got[0].1.data, sealed(b"to bob"));
    assert_eq!(got[1].1.data, sealed(b"to everyone"));
    for (w, m) in got {
        assert_eq!(w.user_id, a.user_id.as_bytes());
        assert_eq!(
            m.user_id,
            a.user_id.as_bytes(),
            "the sender, not the target"
        );
    }
    let seen = until(&mut wc, b"fence a").await;
    let got = controls(&seen);
    assert_eq!(got.len(), 1, "carol gets the broadcast, not bob's");
    assert_eq!(got[0].1.data, sealed(b"to everyone"));
    let seen = until(&mut wg, b"fence a").await;
    assert!(controls(&seen).is_empty(), "never to a guest");

    // The guest's control packets reach nobody.
    for p in [
        control("", &sealed(b"from the guest")),
        control(&a.user_id, &sealed(b"from the guest")),
        audio(b"fence g"),
    ] {
        wg.send(Ws::Binary(p.into())).await.unwrap();
    }
    for ws in [&mut wa, &mut wb] {
        let seen = until(ws, b"fence g").await;
        assert!(controls(&seen).is_empty(), "nothing of the guest's");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_control_conformance_checks_pass_on_the_relay() {
    let srv = TestServer::start_with(relay_opts()).await;
    let mut s = Settings::new(
        &srv.base,
        ["alice", "bob", "carol"]
            .iter()
            .map(|h| format!("tok-{h}"))
            .collect(),
    );
    s.select.only = vec!["P9.5.4".into()];
    let report = run(&s).await.expect("suite runs");
    println!("{}", report.table());
    assert_eq!(report.rows.len(), 2, "{}", report.table());
    for r in &report.rows {
        assert!(
            matches!(r.outcome, Outcome::Pass),
            "{}: {:?}",
            r.id,
            r.outcome
        );
    }
}
