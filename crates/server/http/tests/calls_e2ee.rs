//! Calls, end-to-end encryption design (D 6 and 9): the
//! server side of key distribution. Group state is memory only; the only
//! stored key is each device's public call identity on its device record.
//!
//! Most tests use raw JSON and hand-built MLS and SFrame headers: the server
//! parses headers only, so blobs with correct framing are enough. The tests
//! under "real MLS" feed it what the clients really send: openmls output made
//! through `call_crypto`, the clients' own crate.

use test_support as common;

use std::time::Duration;

use base64::Engine;
use common::convs_people::clock;
use common::feat::MEDIA_KEY;
use common::http::{Client, Events, Got, Opts, TestServer};
use futures_util::{SinkExt, StreamExt};
use protobuf::Message as _;
use serde_json::{Value, json};
use server_http::media::RelayConfig;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use videocall_types::protos::media_packet::MediaPacket;
use videocall_types::protos::media_packet::media_packet::MediaType;
use videocall_types::protos::packet_wrapper::PacketWrapper;
use videocall_types::protos::packet_wrapper::packet_wrapper::PacketType;

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

const SUITE: &str = "mls1-0x0001+sframe-0x0004";

// ---------------------------------------------------------------- headers

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn unb64(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s)
        .expect("base64url")
}

/// An MLS variable-size integer: 1, 2 or 4 bytes, the shortest encoding.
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

/// An opaque MLS vector: a variable-size length then the bytes.
fn vec8(bytes: &[u8]) -> Vec<u8> {
    let mut v = varint(bytes.len());
    v.extend_from_slice(bytes);
    v
}

/// An MLSMessage carrying a private message (RFC 9420 section 6.3).
fn mls_private(group: &[u8], epoch: u64, content_type: u8) -> Vec<u8> {
    let mut v = vec![];
    v.extend_from_slice(&1u16.to_be_bytes()); // ProtocolVersion mls10
    v.extend_from_slice(&2u16.to_be_bytes()); // WireFormat mls_private_message
    v.extend(vec8(group)); // group_id
    v.extend_from_slice(&epoch.to_be_bytes());
    v.push(content_type); // application 1, proposal 2, commit 3
    v.extend(varint(0)); // authenticated_data
    v.extend(varint(0)); // encrypted_sender_data
    v.extend(vec8(&[7u8; 16])); // ciphertext and tag
    v
}

fn mls_commit(group: &[u8], epoch: u64) -> Vec<u8> {
    mls_private(group, epoch, 3)
}

fn mls_proposal(group: &[u8], epoch: u64) -> Vec<u8> {
    mls_private(group, epoch, 2)
}

/// A KeyPackage (RFC 9420 section 10) with a basic credential, in an
/// MLSMessage (section 6) as the clients send it. Only the framing is real:
/// the keys and the signatures are filler, which the server never checks.
fn key_package(identity: &str, signature_key: &[u8]) -> Vec<u8> {
    let mut v = vec![];
    v.extend_from_slice(&1u16.to_be_bytes()); // MLSMessage.version mls10
    v.extend_from_slice(&5u16.to_be_bytes()); // WireFormat mls_key_package
    v.extend_from_slice(&1u16.to_be_bytes()); // KeyPackage.version mls10
    v.extend_from_slice(&1u16.to_be_bytes()); // cipher suite 0x0001
    v.extend(vec8(&[1u8; 32])); // init_key
    v.extend(vec8(&[2u8; 32])); // leaf_node.encryption_key
    v.extend(vec8(signature_key)); // leaf_node.signature_key
    v.extend_from_slice(&1u16.to_be_bytes()); // CredentialType basic (uint16)
    v.extend(vec8(identity.as_bytes())); // identity
    // capabilities: versions, cipher_suites, extensions, proposals,
    // credentials, each a vector of uint16
    v.extend(vec8(&1u16.to_be_bytes()));
    v.extend(vec8(&1u16.to_be_bytes()));
    v.extend(varint(0));
    v.extend(varint(0));
    v.extend(vec8(&1u16.to_be_bytes()));
    v.push(1); // leaf_node_source key_package
    v.extend_from_slice(&0u64.to_be_bytes()); // lifetime.not_before
    v.extend_from_slice(&u64::MAX.to_be_bytes()); // lifetime.not_after
    v.extend(varint(0)); // leaf_node.extensions
    v.extend(vec8(&[3u8; 64])); // leaf_node.signature
    v.extend(varint(0)); // KeyPackage.extensions
    v.extend(vec8(&[3u8; 64])); // KeyPackage.signature
    v
}

/// An SFrame header (RFC 9605 section 4.3): KID 1, CTR 1, then a tag's worth
/// of ciphertext bytes.
fn sframe_frame(payload: &[u8]) -> Vec<u8> {
    let mut v = vec![0b0000_0001u8]; // X=0, KID=0, Y=0, CTR=1
    v.extend_from_slice(payload);
    v.extend_from_slice(&[0u8; 16]);
    v
}

// ---------------------------------------------------------------- fixtures

fn relay_opts() -> Opts {
    Opts {
        tweak: Box::new(|cfg| {
            cfg.relay = Some(RelayConfig::default());
            // Guest links need a join page (S 8.6.10); a stub call module will do.
            cfg.web_client = Some(common::call_client());
        }),
        ..Opts::default()
    }
}

async fn a_server() -> TestServer {
    TestServer::start_with(relay_opts()).await
}

async fn device_id(c: &Client) -> String {
    let s: Value = c.get("/v1/session").await.expect(200).json();
    s["device_id"].as_str().expect("device_id").to_owned()
}

/// Registers a call identity key (32 bytes) and returns it base64url.
async fn identity(c: &Client, fill: u8) -> String {
    let key = b64(&[fill; 32]);
    let r = c
        .put_json(
            "/v1/devices/current/call-identity",
            &json!({ "public_key": key }),
        )
        .await;
    r.expect(204);
    key
}

fn e2ee_body() -> Value {
    json!({ "suite": SUITE, "create": true })
}

async fn start_call(a: &Client, conv: &str) -> (String, Value) {
    let r = a.call_start(conv, &json!({ "e2ee": e2ee_body() })).await;
    r.expect(201);
    let v = r.json();
    (
        v["call"]["id"].as_str().expect("call id").to_owned(),
        v.clone(),
    )
}

async fn join_call(c: &Client, call: &str) -> Value {
    let r = c
        .wpost(
            &format!("/calls/{call}/join"),
            &json!({ "e2ee": e2ee_body() }),
        )
        .await;
    r.expect(200);
    r.json()
}

fn group_of(v: &Value) -> Vec<u8> {
    unb64(v["join"]["e2ee"]["group_id"].as_str().expect("group_id"))
}

/// The next ephemeral frame of `ty` within the timeout, skipping durable
/// events and pings.
async fn ephemeral(e: &mut Events, ty: &str) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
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

/// Whether any ephemeral frame of `ty` arrives within `within`.
async fn gets(e: &mut Events, ty: &str, within: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return false;
        }
        match e.next(left).await {
            Got::Frame(f) => {
                let v = serde_json::to_value(&f).unwrap_or(Value::Null);
                if v["type"] == ty {
                    return true;
                }
            }
            Got::Ping => {}
            _ => return false,
        }
    }
}

// ------------------------------------------------------------------ tests

#[tokio::test]
async fn an_identity_key_is_set_once_and_shown_on_the_device() {
    let srv = a_server().await;
    let a = srv.client("alice").await;
    let before: Value = a.get("/v1/devices").await.expect(200).json();
    assert!(
        before["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d.get("call_identity").is_none()),
        "no key before it is set: {before}"
    );
    let key = identity(&a, 1).await;
    let after: Value = a.get("/v1/devices").await.expect(200).json();
    let current = after["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["current"] == true)
        .expect("the current device");
    assert_eq!(current["call_identity"], key.as_str());

    // Setting the same key again is harmless; a different one is a conflict.
    let same = a
        .put_json(
            "/v1/devices/current/call-identity",
            &json!({ "public_key": key }),
        )
        .await;
    same.expect(204);
    let other = a
        .put_json(
            "/v1/devices/current/call-identity",
            &json!({ "public_key": b64(&[9u8; 32]) }),
        )
        .await;
    other.expect_error(409, protocol::ErrorCode::Conflict);

    // Exactly 32 bytes in base64url.
    for bad in ["", "AAAA", &b64(&[1u8; 31]), &b64(&[1u8; 33])] {
        let r = a
            .put_json(
                "/v1/devices/current/call-identity",
                &json!({ "public_key": bad }),
            )
            .await;
        let e = r.expect_error(400, protocol::ErrorCode::InvalidRequest);
        assert_eq!(e.error.detail["field"], "public_key", "{bad:?}");
    }
}

#[tokio::test]
async fn a_join_creates_the_group_once_and_the_roster_follows_the_call() {
    let srv = a_server().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let conv = a.create_channel("e2ee", "channel", &[&b.user_id]).await;
    let ka = identity(&a, 1).await;
    let kb = identity(&b, 2).await;

    let (call, started) = start_call(&a, &conv.id).await;
    let e = &started["join"]["e2ee"];
    assert_eq!(e["suite"], SUITE);
    assert_eq!(unb64(e["group_id"].as_str().unwrap()).len(), 16);
    assert_eq!(e["epoch"], 0);
    let roster = started["call"]["roster"].as_array().unwrap();
    assert_eq!(roster.len(), 1, "{roster:?}");
    assert_eq!(roster[0]["user"], a.user_id.as_str());
    assert_eq!(roster[0]["device"], device_id(&a).await.as_str());
    assert_eq!(roster[0]["identity_key"], ka.as_str());

    // The second device joins the same group, and everybody is told the
    // roster grew (the call's participants changed, so a fresh call_updated).
    let mut live = a.live().await;
    let joined = join_call(&b, &call).await;
    assert_eq!(
        joined["join"]["e2ee"]["group_id"],
        started["join"]["e2ee"]["group_id"]
    );
    let roster = joined["call"]["roster"].as_array().unwrap();
    assert_eq!(roster.len(), 2, "{roster:?}");
    let bd = device_id(&b).await;
    assert!(
        roster
            .iter()
            .any(|r| r["device"] == bd.as_str() && r["identity_key"] == kb.as_str()),
        "{roster:?}"
    );
    let updated = loop {
        let f = ephemeral(&mut live, "call_updated")
            .await
            .expect("call_updated");
        let has_bob = f["call"]["roster"]
            .as_array()
            .is_some_and(|r| r.iter().any(|e| e["user"] == b.user_id.as_str()));
        if has_bob {
            break f;
        }
    };
    assert!(
        updated["call"]["roster"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["user"] == b.user_id.as_str()),
        "the roster reached the first device: {updated}"
    );

    // The group exists: its creator confirms it, the other device lost the
    // race and is told the current epoch.
    let group_id = started["join"]["e2ee"]["group_id"].clone();
    let p = format!("/calls/{call}/e2ee/group");
    a.wpost(&p, &json!({ "group_id": group_id }))
        .await
        .expect(204);
    let lost = b.wpost(&p, &json!({ "group_id": group_id })).await;
    let e = lost.expect_error(409, protocol::ErrorCode::Conflict);
    assert_eq!(e.error.detail["epoch"], 0, "{e:?}");

    // An unknown suite is refused, never downgraded.
    let r = b
        .wpost(
            &format!("/calls/{call}/join"),
            &json!({ "e2ee": { "suite": "mls9-0xffff" } }),
        )
        .await;
    let e = r.expect_error(400, protocol::ErrorCode::InvalidRequest);
    assert_eq!(e.error.detail["field"], "suite");
}

#[tokio::test]
async fn key_packages_are_bound_to_the_device_and_replayed() {
    let srv = a_server().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let conv = a.create_channel("e2ee", "channel", &[&b.user_id]).await;
    let kb = identity(&b, 2).await;
    let kc = identity(&c, 3).await;
    let (call, _) = start_call(&a, &conv.id).await;
    join_call(&b, &call).await;

    let path = format!("/calls/{call}/e2ee/key-packages");
    let bd = device_id(&b).await;
    let credential = format!("{}/{bd}", b.user_id);
    let kp = key_package(&credential, &unb64(&kb));

    let mut live = a.live().await;
    let r = b.wpost(&path, &json!({ "key_package": b64(&kp) })).await;
    r.expect(202);
    let f = ephemeral(&mut live, "call_e2ee_key_package")
        .await
        .expect("the key package reached the other device");
    assert_eq!(f["call"], call.as_str());
    assert_eq!(f["user"], b.user_id.as_str());
    assert_eq!(f["device"], bd.as_str());
    assert_eq!(f["key_package"], b64(&kp));

    // The credential must be this device's `<user>/<device>`.
    let wrong = key_package(&format!("{}/{bd}", a.user_id), &unb64(&kb));
    let e = b
        .wpost(&path, &json!({ "key_package": b64(&wrong) }))
        .await
        .expect_error(400, protocol::ErrorCode::InvalidRequest);
    assert_eq!(e.error.detail["field"], "key_package");
    // ... and its signature key the device's call identity.
    let forged = key_package(&credential, &unb64(&kc));
    b.wpost(&path, &json!({ "key_package": b64(&forged) }))
        .await
        .expect_error(400, protocol::ErrorCode::InvalidRequest);
    // Garbage does not parse.
    b.wpost(&path, &json!({ "key_package": "AAAA" }))
        .await
        .expect_error(400, protocol::ErrorCode::InvalidRequest);
    // 4 KiB at most, the whole encoded string.
    let big = b64(&vec![0u8; 4097]);
    b.wpost(&path, &json!({ "key_package": big }))
        .await
        .expect_error(413, protocol::ErrorCode::TooLarge);

    // Five a minute per device and call.
    for _ in 0..4 {
        b.wpost(&path, &json!({ "key_package": b64(&kp) }))
            .await
            .expect(202);
    }
    let e = b
        .wpost(&path, &json!({ "key_package": b64(&kp) }))
        .await
        .expect_error(429, protocol::ErrorCode::RateLimited);
    assert!(e.error.detail["retry_after_s"].as_u64().is_some(), "{e:?}");

    // Someone not in the call cannot publish one.
    c.wpost(&path, &json!({ "key_package": b64(&kp) }))
        .await
        .expect_error(404, protocol::ErrorCode::NotFound);
}

#[tokio::test]
async fn commits_are_ordered_by_epoch_and_delivered_to_the_group() {
    let srv = a_server().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let conv = a.create_channel("e2ee", "channel", &[&b.user_id]).await;
    identity(&a, 1).await;
    identity(&b, 2).await;
    identity(&c, 3).await;
    let (call, _) = start_call(&a, &conv.id).await;
    let joined = join_call(&b, &call).await;
    let group = unb64(joined["join"]["e2ee"]["group_id"].as_str().unwrap());
    let path = format!("/calls/{call}/e2ee/commits");

    let mut live = b.live().await;
    let first = mls_commit(&group, 0);
    a.wpost(&path, &json!({ "epoch": 0, "commit": b64(&first) }))
        .await
        .expect(204);
    let f = ephemeral(&mut live, "call_e2ee_commit")
        .await
        .expect("the commit reached the other device");
    assert_eq!(f["call"], call.as_str());
    assert_eq!(f["epoch"], 0);
    assert_eq!(f["commit"], b64(&first));

    // A second commit for the same epoch loses the compare-and-set.
    let e = a
        .wpost(&path, &json!({ "epoch": 0, "commit": b64(&first) }))
        .await
        .expect_error(409, protocol::ErrorCode::Conflict);
    assert_eq!(e.error.detail["epoch"], 1, "{e:?}");

    // The next epoch is accepted and reaches the author too, except itself.
    let mut live_a = a.live().await;
    let second = mls_commit(&group, 1);
    b.wpost(&path, &json!({ "epoch": 1, "commit": b64(&second) }))
        .await
        .expect(204);
    let f = ephemeral(&mut live_a, "call_e2ee_commit")
        .await
        .expect("the commit reached the first device");
    assert_eq!(f["epoch"], 1);
    assert!(
        !gets(&mut live, "call_e2ee_commit", Duration::from_millis(300)).await,
        "the author is not sent its own commit"
    );

    // The accepted commits come back from memory.
    let p = format!("/calls/{call}/e2ee/commits?after=0");
    let page: Value = a.wget(&p).await.expect(200).json();
    let epochs: Vec<u64> = page["commits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["epoch"].as_u64().unwrap())
        .collect();
    assert_eq!(epochs, vec![0, 1], "{page}");
    let p = format!("/calls/{call}/e2ee/commits?after=1");
    let page: Value = a.wget(&p).await.expect(200).json();
    assert_eq!(page["commits"].as_array().unwrap().len(), 1, "{page}");

    // The header decides: another group, a proposal, a malformed message, a
    // body epoch that disagrees with the header.
    let other = unb64(&b64(&[0u8; 16]));
    for body in [
        json!({ "epoch": 2, "commit": b64(&mls_commit(&other, 2)) }),
        json!({ "epoch": 2, "commit": b64(&mls_proposal(&group, 2)) }),
        json!({ "epoch": 2, "commit": "AAAA" }),
        json!({ "epoch": 3, "commit": b64(&mls_commit(&group, 2)) }),
    ] {
        let e = a
            .wpost(&path, &body)
            .await
            .expect_error(400, protocol::ErrorCode::InvalidRequest);
        assert_eq!(e.error.detail["field"], "commit", "{body}");
    }
    // 64 KiB at most.
    let big = b64(&vec![0u8; 65_537]);
    a.wpost(&path, &json!({ "epoch": 2, "commit": big }))
        .await
        .expect_error(413, protocol::ErrorCode::TooLarge);
    // Only a device in the group commits.
    c.wpost(
        &path,
        &json!({ "epoch": 2, "commit": b64(&mls_commit(&group, 2)) }),
    )
    .await
    .expect_error(404, protocol::ErrorCode::NotFound);
}

#[tokio::test]
async fn welcomes_go_to_the_named_devices_only() {
    let srv = a_server().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let conv = a
        .create_channel("e2ee", "channel", &[&b.user_id, &c.user_id])
        .await;
    identity(&a, 1).await;
    identity(&b, 2).await;
    identity(&c, 3).await;
    let (call, _) = start_call(&a, &conv.id).await;
    let joined = join_call(&b, &call).await;
    join_call(&c, &call).await;
    let group = unb64(joined["join"]["e2ee"]["group_id"].as_str().unwrap());
    let path = format!("/calls/{call}/e2ee/commits");

    let mut live_b = b.live().await;
    let mut live_c = c.live().await;
    let welcome = vec![9u8; 100];
    a.wpost(
        &path,
        &json!({
            "epoch": 0,
            "commit": b64(&mls_commit(&group, 0)),
            "welcome": b64(&welcome),
            "welcome_to": [device_id(&b).await],
        }),
    )
    .await
    .expect(204);
    let f = ephemeral(&mut live_b, "call_e2ee_welcome")
        .await
        .expect("the welcome reached the named device");
    assert_eq!(f["call"], call.as_str());
    assert_eq!(f["epoch"], 0);
    assert_eq!(f["welcome"], b64(&welcome));
    assert!(
        !gets(&mut live_c, "call_e2ee_welcome", Duration::from_millis(300)).await,
        "a device not named gets no welcome"
    );

    // 256 KiB at most.
    a.wpost(
        &path,
        &json!({
            "epoch": 1,
            "commit": b64(&mls_commit(&group, 1)),
            "welcome": b64(&vec![0u8; 262_145]),
            "welcome_to": [device_id(&b).await],
        }),
    )
    .await
    .expect_error(413, protocol::ErrorCode::TooLarge);
}

#[tokio::test]
async fn a_fetch_older_than_the_last_sixteen_commits_is_gone() {
    let clk = clock();
    let srv = TestServer::start_with_clock(clk.clone(), relay_opts()).await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let conv = a.create_channel("e2ee", "channel", &[&b.user_id]).await;
    identity(&a, 1).await;
    identity(&b, 2).await;
    let (call, _) = start_call(&a, &conv.id).await;
    let joined = join_call(&b, &call).await;
    let group = unb64(joined["join"]["e2ee"]["group_id"].as_str().unwrap());
    let path = format!("/calls/{call}/e2ee/commits");
    for epoch in 0..18u64 {
        if epoch > 0 && epoch % 5 == 0 {
            // Ten a second: let the bucket refill rather than answer 429.
            srv.advance(&clk, 1);
        }
        a.wpost(
            &path,
            &json!({ "epoch": epoch, "commit": b64(&mls_commit(&group, epoch)) }),
        )
        .await
        .expect(204);
    }
    let p = format!("/calls/{call}/e2ee/commits?after=0");
    a.wget(&p)
        .await
        .expect_error(410, protocol::ErrorCode::Gone);
    let p = format!("/calls/{call}/e2ee/commits?after=2");
    let page: Value = a.wget(&p).await.expect(200).json();
    let epochs: Vec<u64> = page["commits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["epoch"].as_u64().unwrap())
        .collect();
    assert_eq!(epochs, (2..18).collect::<Vec<_>>(), "{page}");
}

#[tokio::test]
async fn a_participant_who_leaves_is_off_the_roster() {
    let srv = a_server().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let conv = a.create_channel("e2ee", "channel", &[&b.user_id]).await;
    identity(&a, 1).await;
    identity(&b, 2).await;
    let (call, _) = start_call(&a, &conv.id).await;
    join_call(&b, &call).await;
    let mut live = a.live().await;
    b.wpost(&format!("/calls/{call}/leave"), &json!({}))
        .await
        .expect(204);
    let updated = ephemeral(&mut live, "call_updated")
        .await
        .expect("call_updated");
    let roster = updated["call"]["roster"].as_array().unwrap();
    assert_eq!(roster.len(), 1, "{updated}");
    assert_eq!(roster[0]["user"], a.user_id.as_str());
    let call_now: Value = a.wget(&format!("/calls/{call}")).await.expect(200).json();
    assert!(
        call_now["roster"]
            .as_array()
            .is_some_and(|r| r.iter().all(|e| e["user"] != b.user_id.as_str())),
        "{call_now}"
    );
}

// ------------------------------------------------------------------- media

fn wrap(ty: PacketType, user: &str, data: Vec<u8>) -> Vec<u8> {
    PacketWrapper {
        packet_type: ty.into(),
        user_id: user.as_bytes().to_vec(),
        data,
        session_id: 4242,
        ..Default::default()
    }
    .write_to_bytes()
    .unwrap()
}

fn media_of(mt: MediaType, payload: &[u8]) -> Vec<u8> {
    let m = MediaPacket {
        media_type: mt.into(),
        data: payload.to_vec(),
        ..Default::default()
    };
    wrap(PacketType::MEDIA, "", m.write_to_bytes().unwrap())
}

async fn media(t: &Value) -> WsStream {
    let (mut ws, _) = tokio_tungstenite::connect_async(t["url"].as_str().unwrap())
        .await
        .expect("connect the media socket");
    ws.send(Ws::Text(t["ticket"].as_str().unwrap().into()))
        .await
        .expect("send the ticket");
    ws
}

async fn media_send(ws: &mut WsStream, packet: Vec<u8>) {
    ws.send(Ws::Binary(packet.into())).await.expect("send");
}

/// The next media packet the relay forwards, or `None` within `within`.
async fn media_next(ws: &mut WsStream, within: Duration) -> Option<PacketWrapper> {
    loop {
        match tokio::time::timeout(within, ws.next()).await {
            Err(_) | Ok(None) => return None,
            Ok(Some(Err(_))) => return None,
            Ok(Some(Ok(Ws::Binary(b)))) => {
                let w = match PacketWrapper::parse_from_bytes(&b) {
                    Ok(w) => w,
                    Err(_) => return None,
                };
                if w.packet_type.enum_value() == Ok(PacketType::MEDIA) {
                    return Some(w);
                }
            }
            Ok(Some(Ok(Ws::Close(_)))) => return None,
            Ok(Some(Ok(_))) => {}
        }
    }
}

#[tokio::test]
async fn plain_media_is_dropped_and_sframe_media_is_forwarded() {
    let srv = a_server().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let conv = a.create_channel("e2ee", "channel", &[&b.user_id]).await;
    identity(&a, 1).await;
    identity(&b, 2).await;
    let (call, started) = start_call(&a, &conv.id).await;
    let joined = join_call(&b, &call).await;
    let ws_a = started["join"]["transports"]
        .as_array()
        .unwrap()
        .last()
        .cloned()
        .unwrap();
    let ws_b = joined["join"]["transports"]
        .as_array()
        .unwrap()
        .last()
        .cloned()
        .unwrap();
    let mut ma = media(&ws_a).await;
    let mut mb = media(&ws_b).await;
    assert!(media_next(&mut ma, Duration::from_secs(5)).await.is_none());
    assert!(media_next(&mut mb, Duration::from_secs(5)).await.is_none());

    let plain = media_of(MediaType::AUDIO, b"readable opus");
    media_send(&mut ma, plain).await;
    assert!(
        media_next(&mut mb, Duration::from_millis(400))
            .await
            .is_none(),
        "plain media was forwarded"
    );

    // A well-formed SFrame header (KID 0, CTR 1) with a tag passes untouched.
    let sealed = sframe_frame(b"ciphertext");
    media_send(&mut ma, media_of(MediaType::AUDIO, &sealed)).await;
    let w = media_next(&mut mb, Duration::from_secs(2))
        .await
        .expect("the sealed frame is forwarded");
    let m = MediaPacket::parse_from_bytes(&w.data).unwrap();
    assert_eq!(m.data, sealed);

    // Header prefixes of 11 are invalid; too few bytes after the header too.
    for bad in [vec![0xffu8], vec![0x00u8], vec![0x40u8, 0x01]] {
        media_send(&mut ma, media_of(MediaType::AUDIO, &bad)).await;
        assert!(
            media_next(&mut mb, Duration::from_millis(300))
                .await
                .is_none(),
            "malformed header forwarded: {bad:?}"
        );
    }

    // Video and screen follow the same rule; the heartbeat needs its sealed
    // empty payload.
    media_send(&mut ma, media_of(MediaType::VIDEO, b"vp9")).await;
    assert!(
        media_next(&mut mb, Duration::from_millis(300))
            .await
            .is_none()
    );
    media_send(&mut ma, media_of(MediaType::HEARTBEAT, b"")).await;
    assert!(
        media_next(&mut mb, Duration::from_millis(300))
            .await
            .is_none()
    );
    media_send(&mut ma, media_of(MediaType::HEARTBEAT, &sframe_frame(b""))).await;
    assert!(
        media_next(&mut mb, Duration::from_secs(2)).await.is_some(),
        "a sealed heartbeat is forwarded"
    );
}

// ------------------------------------------------------------------ guests

fn guest_link_path(call: &str) -> String {
    format!("/calls/{call}/guest-links")
}

fn guest_action(call: &str, guest: &str, action: &str) -> String {
    format!("/calls/{call}/guests/{guest}/{action}")
}

async fn a_guest(srv: &TestServer, code: &str, name: &str) -> (String, String) {
    let anon = Client::raw(&srv.base, "");
    let r = anon
        .post_json(
            &format!("/v1/call-guests/{code}"),
            &json!({ "display_name": name }),
        )
        .await;
    r.expect(201);
    let v = r.json();
    (
        v["guest_id"].as_str().unwrap().to_owned(),
        v["guest_secret"].as_str().unwrap().to_owned(),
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

async fn guest_of_type(ws: &mut WsStream, ty: &str) -> Value {
    for _ in 0..10 {
        let f = guest_frame(ws, Duration::from_secs(5))
            .await
            .expect("a guest frame");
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

#[tokio::test]
async fn a_guest_key_package_reaches_the_members_after_admission() {
    let srv = a_server().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let conv = a.create_channel("e2ee", "channel", &[&b.user_id]).await;
    identity(&a, 1).await;
    identity(&b, 2).await;
    let (call, started) = start_call(&a, &conv.id).await;
    let joined = join_call(&b, &call).await;
    let group = unb64(joined["join"]["e2ee"]["group_id"].as_str().unwrap());

    let link: Value = a.wpost(&guest_link_path(&call), &json!({})).await.json();
    let code = link["url"].as_str().unwrap().rsplit('/').next().unwrap();
    let (guest, secret) = a_guest(&srv, code, "Kit").await;
    let mut ws = open_guest(&srv, &secret).await;
    let waiting = guest_of_type(&mut ws, "waiting").await;
    assert_eq!(waiting["guest"], guest.as_str());

    // The guest registers its per-call key package before anyone admits it:
    // a real one, as the guest page makes it.
    let identity = format!("guest:{guest}");
    let guest_key = call_crypto::DeviceKey::generate().unwrap();
    let (_, kp) =
        call_crypto::PendingJoin::new(&guest_key, call_crypto::Identity::guest(&guest).unwrap())
            .unwrap();
    ws.send(Ws::Text(
        json!({ "type": "key_package", "key_package": b64(&kp) })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();

    let mut live = a.live().await;
    // A denial never passes the package.
    a.wpost(&guest_action(&call, &guest, "admit"), &json!({}))
        .await
        .expect(204);
    let admitted = guest_of_type(&mut ws, "admitted").await;
    assert_eq!(
        admitted["e2ee"]["group_id"],
        started["join"]["e2ee"]["group_id"]
    );
    let f = ephemeral(&mut live, "call_e2ee_key_package")
        .await
        .expect("the admitted guest's key package reached a member");
    assert_eq!(f["user"], identity);
    assert_eq!(f["device"], identity);
    assert_eq!(f["key_package"], b64(&kp));

    // The roster carries the guest with its per-call key.
    let roster = live_call(&a, &call).await["roster"].clone();
    let g = roster
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["user"] == identity)
        .expect("the guest is on the roster")
        .clone();
    assert_eq!(g["identity_key"], b64(&guest_key.public_key()));

    // Commits and welcomes reach the guest on its own socket.
    let path = format!("/calls/{call}/e2ee/commits");
    a.wpost(
        &path,
        &json!({ "epoch": 0, "commit": b64(&mls_commit(&group, 0)) }),
    )
    .await
    .expect(204);
    let c = guest_of_type(&mut ws, "e2ee_commit").await;
    assert_eq!(c["epoch"], 0);
    a.wpost(
        &path,
        &json!({
            "epoch": 1,
            "commit": b64(&mls_commit(&group, 1)),
            "welcome": b64(&[5u8; 32]),
            "welcome_to": [identity.clone()],
        }),
    )
    .await
    .expect(204);
    let w = guest_of_type(&mut ws, "e2ee_welcome").await;
    assert_eq!(w["epoch"], 1);
    assert_eq!(w["welcome"], b64(&[5u8; 32]));
}

async fn live_call(c: &Client, call: &str) -> Value {
    c.wget(&format!("/calls/{call}")).await.expect(200).json()
}

#[tokio::test]
async fn a_guest_key_package_with_another_identity_closes_the_socket() {
    let srv = a_server().await;
    let a = srv.client("alice").await;
    let conv = a.create_channel("e2ee", "channel", &[&a.user_id]).await;
    identity(&a, 1).await;
    let (call, _) = start_call(&a, &conv.id).await;
    let link: Value = a.wpost(&guest_link_path(&call), &json!({})).await.json();
    let code = link["url"].as_str().unwrap().rsplit('/').next().unwrap();
    let (guest, secret) = a_guest(&srv, code, "Kit").await;
    let mut ws = open_guest(&srv, &secret).await;
    guest_of_type(&mut ws, "waiting").await;
    let kp = key_package("guest:cg_someone_else", &[4u8; 32]);
    ws.send(Ws::Text(
        json!({ "type": "key_package", "key_package": b64(&kp) })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    assert_eq!(guest_close(&mut ws).await, 4003);
    assert!(!guest.is_empty());
}

// Keep the media key import used: with an external media server the call
// carries no e2ee object, and the relay enforces nothing.
#[tokio::test]
async fn an_external_media_server_has_no_group() {
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(|cfg| {
            cfg.media = Some(server_http::features::MediaConfig {
                url: "wss://media.example.org".into(),
                key: MEDIA_KEY.into(),
                token_ttl_s: 300,
            });
        }),
        ..Opts::default()
    })
    .await;
    let a = srv.client("alice").await;
    let conv = a.create_channel("e2ee", "channel", &[]).await;
    let r = a
        .call_start(&conv.id, &json!({ "e2ee": e2ee_body() }))
        .await;
    r.expect(201);
    let v = r.json();
    assert!(v["join"].get("e2ee").is_none(), "{v}");
    assert!(!srv.state.capabilities().contains(&"call_e2ee".to_owned()));
}

#[tokio::test]
async fn a_group_survives_until_the_call_ends() {
    let srv = TestServer::start_with_clock(clock(), relay_opts()).await;
    let a = srv.client("alice").await;
    let conv = a.create_channel("e2ee", "channel", &[]).await;
    identity(&a, 1).await;
    let (call, started) = start_call(&a, &conv.id).await;
    let group = group_of(&started);
    a.wpost(&format!("/calls/{call}/leave"), &json!({}))
        .await
        .expect(204);
    // A new call gets a new group; the old call's group went with it.
    let (call2, started2) = start_call(&a, &conv.id).await;
    assert_ne!(call2, call);
    assert_ne!(group_of(&started2), group);
}

// ---------------------------------------------------------------- real MLS
//
// What the clients really send: openmls output made through the clients' own
// crate, `call_crypto` (a dev-dependency; the server has no MLS library).

mod real {
    use call_crypto::{CallContext, CallGroup, DeviceKey, Identity, PendingJoin};
    use server_http::e2ee::{parse_key_package, parse_message_header};

    use super::*;

    pub fn ctx(call: &str) -> CallContext {
        CallContext {
            org_id: "org".into(),
            call_id: call.into(),
            server_url: "https://chat.example.org".into(),
        }
    }

    pub fn member(user: &str, device: &str) -> Identity {
        Identity::member(user, device).unwrap()
    }

    /// Registers a fresh device key as the device's call identity.
    pub async fn device_key(c: &Client) -> DeviceKey {
        let key = DeviceKey::generate().unwrap();
        c.put_json(
            "/v1/devices/current/call-identity",
            &json!({ "public_key": b64(&key.public_key()) }),
        )
        .await
        .expect(204);
        key
    }

    /// A device's identity on the server, `<user>/<device>`.
    pub async fn who(c: &Client) -> Identity {
        member(&c.user_id, &device_id(c).await)
    }

    #[test]
    fn a_real_key_package_gives_its_identity_and_signature_key() {
        let device = DeviceKey::generate().unwrap();
        let (_, kp) = PendingJoin::new(&device, member("u_alice", "de_1")).unwrap();
        let p = parse_key_package(&kp).expect("openmls key package parses");
        assert_eq!(p.identity, b"u_alice/de_1");
        assert_eq!(p.signature_key, device.public_key());
        // The client crate agrees on both fields.
        let (identity, key) = CallGroup::validate_key_package(&kp).unwrap();
        assert_eq!(identity.to_bytes(), p.identity);
        assert_eq!(key, p.signature_key);

        let guest = DeviceKey::generate().unwrap();
        let (_, kp) = PendingJoin::new(&guest, Identity::guest("cg_kit").unwrap()).unwrap();
        let p = parse_key_package(&kp).expect("a guest's key package parses");
        assert_eq!(p.identity, b"guest:cg_kit");
        assert_eq!(p.signature_key, guest.public_key());

        // Every truncation of a real package is refused, and so are trailing
        // bytes.
        for n in 0..kp.len() {
            assert!(parse_key_package(&kp[..n]).is_none(), "truncated at {n}");
        }
        let mut long = kp.clone();
        long.push(0);
        assert!(parse_key_package(&long).is_none());
    }

    #[test]
    fn real_commits_give_their_group_epoch_and_type() {
        const GROUP: [u8; 16] = *b"0123456789abcdef";
        let ad = DeviceKey::generate().unwrap();
        let mut alice = CallGroup::create(&ad, member("u_a", "de_a"), &GROUP, &ctx("c")).unwrap();
        let bd = DeviceKey::generate().unwrap();
        let (bob_join, bob_kp) = PendingJoin::new(&bd, member("u_b", "de_b")).unwrap();

        // Add, with a Welcome.
        let add = alice.commit_add(&[bob_kp]).unwrap();
        let h = parse_message_header(&add.commit).expect("a real add commit parses");
        // PrivateMessage: call_crypto's PURE_CIPHERTEXT wire format policy.
        assert_eq!(h.wire_format, 2);
        assert_eq!(h.group_id, GROUP);
        assert_eq!(h.epoch, 0);
        assert_eq!(h.content_type, 3);
        let welcome = add.welcome.clone().expect("a welcome");
        // A Welcome is an MLSMessage too (version mls10, wire format
        // mls_welcome); it is not a commit.
        assert_eq!(welcome[..4], [0, 1, 0, 3]);
        assert!(parse_message_header(&welcome).is_none());
        alice.confirm_commit().unwrap();
        let mut bob = bob_join.join(&welcome, &GROUP, &ctx("c")).unwrap();

        // An update by the second member and a remove.
        let update = bob.commit_update().unwrap();
        let h = parse_message_header(&update.commit).unwrap();
        assert_eq!((h.wire_format, h.epoch, h.content_type), (2, 1, 3));
        alice.process_commit(&update.commit).unwrap();
        bob.confirm_commit().unwrap();
        let remove = alice.commit_remove(&[bob.own_leaf()]).unwrap();
        let h = parse_message_header(&remove.commit).unwrap();
        assert_eq!(h.group_id, GROUP);
        assert_eq!((h.wire_format, h.epoch, h.content_type), (2, 2, 3));

        // A key package is not a commit, nor a commit a key package.
        let (_, kp) = PendingJoin::new(&bd, member("u_b", "de_b")).unwrap();
        assert!(parse_message_header(&kp).is_none());
        assert!(parse_key_package(&remove.commit).is_none());
        for n in 0..remove.commit.len() {
            assert!(parse_message_header(&remove.commit[..n]).is_none());
        }
    }

    /// The next `ty` frame's base64url `field`, decoded.
    async fn frame_bytes(e: &mut Events, ty: &str, field: &str) -> (Value, Vec<u8>) {
        let f = ephemeral(e, ty).await.unwrap_or_else(|| panic!("no {ty}"));
        let bytes = unb64(f[field].as_str().expect(field));
        (f, bytes)
    }

    #[tokio::test]
    async fn three_real_devices_run_the_whole_group_over_the_routes() {
        let srv = a_server().await;
        let a = srv.client("alice").await;
        let b = srv.client("bob").await;
        let c = srv.client("carol").await;
        let conv = a
            .create_channel("e2ee", "channel", &[&b.user_id, &c.user_id])
            .await;
        let (ak, bk, ck) = (
            device_key(&a).await,
            device_key(&b).await,
            device_key(&c).await,
        );
        let (bd, cd) = (device_id(&b).await, device_id(&c).await);

        // Alice creates the group with the id the server gave.
        let (call, started) = start_call(&a, &conv.id).await;
        let group = group_of(&started);
        let cx = ctx(&call);
        let mut alice = CallGroup::create(&ak, who(&a).await, &group, &cx).unwrap();
        a.wpost(
            &format!("/calls/{call}/e2ee/group"),
            &json!({ "group_id": b64(&group) }),
        )
        .await
        .expect(204);

        // Bob and Carol join and publish real key packages.
        join_call(&b, &call).await;
        join_call(&c, &call).await;
        let mut live_a = a.live().await;
        let mut live_b = b.live().await;
        let mut live_c = c.live().await;
        let kp_path = format!("/calls/{call}/e2ee/key-packages");
        let (bob_join, bob_kp) = PendingJoin::new(&bk, who(&b).await).unwrap();
        let (carol_join, carol_kp) = PendingJoin::new(&ck, who(&c).await).unwrap();
        b.wpost(&kp_path, &json!({ "key_package": b64(&bob_kp) }))
            .await
            .expect(202);
        c.wpost(&kp_path, &json!({ "key_package": b64(&carol_kp) }))
            .await
            .expect(202);
        // A real key package signed by another device's key is refused.
        let (_, stolen) = PendingJoin::new(&ck, who(&b).await).unwrap();
        let e = b
            .wpost(&kp_path, &json!({ "key_package": b64(&stolen) }))
            .await
            .expect_error(400, protocol::ErrorCode::InvalidRequest);
        assert_eq!(e.error.detail["field"], "key_package");

        // Alice gets both, byte for byte, and adds them in one commit.
        let mut kps = vec![];
        for _ in 0..2 {
            let (f, kp) = frame_bytes(&mut live_a, "call_e2ee_key_package", "key_package").await;
            assert!(kp == bob_kp || kp == carol_kp, "{f}");
            kps.push(kp);
        }
        let add = alice.commit_add(&kps).unwrap();
        assert_eq!(add.epoch, 0);
        let commits = format!("/calls/{call}/e2ee/commits");
        a.wpost(
            &commits,
            &json!({
                "epoch": add.epoch,
                "commit": b64(&add.commit),
                "welcome": b64(add.welcome.as_ref().unwrap()),
                "welcome_to": [bd, cd],
            }),
        )
        .await
        .expect(204);
        alice.confirm_commit().unwrap();
        let (_, wb) = frame_bytes(&mut live_b, "call_e2ee_welcome", "welcome").await;
        let (_, wc) = frame_bytes(&mut live_c, "call_e2ee_welcome", "welcome").await;
        let mut bob = bob_join.join(&wb, &group, &cx).unwrap();
        let mut carol = carol_join.join(&wc, &group, &cx).unwrap();
        for g in [&bob, &carol] {
            assert_eq!(g.epoch(), 1);
            assert_eq!(*g.base_key().unwrap(), *alice.base_key().unwrap());
        }

        // A commit race at epoch 1: Bob wins, Carol gets 409 with the new
        // epoch, drops hers and applies Bob's from the catch-up fetch.
        let bob_update = bob.commit_update().unwrap();
        let carol_update = carol.commit_update().unwrap();
        assert_eq!((bob_update.epoch, carol_update.epoch), (1, 1));
        b.wpost(
            &commits,
            &json!({ "epoch": 1, "commit": b64(&bob_update.commit) }),
        )
        .await
        .expect(204);
        let e = c
            .wpost(
                &commits,
                &json!({ "epoch": 1, "commit": b64(&carol_update.commit) }),
            )
            .await
            .expect_error(409, protocol::ErrorCode::Conflict);
        assert_eq!(e.error.detail["epoch"], 2, "{e:?}");
        bob.confirm_commit().unwrap();
        carol.discard_commit().unwrap();
        let page: Value = c
            .wget(&format!("{commits}?after=1"))
            .await
            .expect(200)
            .json();
        let list = page["commits"].as_array().unwrap();
        assert_eq!(list.len(), 1, "{page}");
        assert_eq!(list[0]["epoch"], 1);
        carol
            .process_commit(&unb64(list[0]["commit"].as_str().unwrap()))
            .unwrap();
        let (_, from_bob) = frame_bytes(&mut live_a, "call_e2ee_commit", "commit").await;
        assert_eq!(from_bob, bob_update.commit);
        alice.process_commit(&from_bob).unwrap();
        for g in [&alice, &bob, &carol] {
            assert_eq!(g.epoch(), 2);
            assert_eq!(*g.base_key().unwrap(), *alice.base_key().unwrap());
        }

        // Alice removes Carol; Bob catches up by fetch, Carol by her frame.
        let carol_leaf = carol.own_leaf();
        let remove = alice.commit_remove(&[carol_leaf]).unwrap();
        assert_eq!(remove.epoch, 2);
        a.wpost(
            &commits,
            &json!({ "epoch": 2, "commit": b64(&remove.commit) }),
        )
        .await
        .expect(204);
        alice.confirm_commit().unwrap();
        let (_, to_carol) = loop {
            let (f, bytes) = frame_bytes(&mut live_c, "call_e2ee_commit", "commit").await;
            if f["epoch"] == 2 {
                break (f, bytes);
            }
        };
        assert!(carol.process_commit(&to_carol).unwrap().removed_self);
        assert!(!carol.is_active());
        let page: Value = b
            .wget(&format!("{commits}?after=2"))
            .await
            .expect(200)
            .json();
        let list = page["commits"].as_array().unwrap();
        assert_eq!(list.len(), 1, "{page}");
        let outcome = bob
            .process_commit(&unb64(list[0]["commit"].as_str().unwrap()))
            .unwrap();
        assert_eq!(outcome.epoch, 3);
        assert!(!outcome.removed_self);
        assert_eq!(*bob.base_key().unwrap(), *alice.base_key().unwrap());
        assert_eq!(bob.member_count(), 2);

        // The whole history is there from epoch 0, and nothing after 3.
        let page: Value = a
            .wget(&format!("{commits}?after=0"))
            .await
            .expect(200)
            .json();
        let epochs: Vec<u64> = page["commits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["epoch"].as_u64().unwrap())
            .collect();
        assert_eq!(epochs, vec![0, 1, 2], "{page}");
        let page: Value = a
            .wget(&format!("{commits}?after=3"))
            .await
            .expect(200)
            .json();
        assert!(page["commits"].as_array().unwrap().is_empty(), "{page}");
    }
}

/// Posts a member's key package (its credential and registered key).
async fn post_key_package(c: &Client, call: &str, key: &str) -> Vec<u8> {
    let d = device_id(c).await;
    let kp = key_package(&format!("{}/{d}", c.user_id), &unb64(key));
    c.wpost(
        &format!("/calls/{call}/e2ee/key-packages"),
        &json!({ "key_package": b64(&kp) }),
    )
    .await
    .expect(202);
    kp
}

#[tokio::test]
async fn an_orphaned_group_is_reset_and_every_device_is_told() {
    let clk = clock();
    let srv = TestServer::start_with_clock(clk.clone(), relay_opts()).await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let conv = a
        .create_channel("e2ee", "channel", &[&b.user_id, &c.user_id])
        .await;
    identity(&a, 1).await;
    let kb = identity(&b, 2).await;
    let kc = identity(&c, 3).await;
    let (call, started) = start_call(&a, &conv.id).await;
    join_call(&b, &call).await;
    join_call(&c, &call).await;
    let old = started["join"]["e2ee"]["group_id"].as_str().unwrap();
    let group = unb64(old);

    let link: Value = a.wpost(&guest_link_path(&call), &json!({})).await.json();
    let code = link["url"].as_str().unwrap().rsplit('/').next().unwrap();
    let (guest, secret) = a_guest(&srv, code, "Kit").await;
    let mut ws = open_guest(&srv, &secret).await;
    guest_of_type(&mut ws, "waiting").await;
    a.wpost(&guest_action(&call, &guest, "admit"), &json!({}))
        .await
        .expect(204);
    guest_of_type(&mut ws, "admitted").await;

    // Alice commits an epoch the others never apply.
    a.wpost(
        &format!("/calls/{call}/e2ee/commits"),
        &json!({ "epoch": 0, "commit": b64(&mls_commit(&group, 0)) }),
    )
    .await
    .expect(204);

    let path = format!("/calls/{call}/e2ee/group");
    let fresh = b64(&[9u8; 16]);
    // Bob waits, but carol has no package yet: not orphaned.
    post_key_package(&b, &call, &kb).await;
    let e = b
        .wpost(&path, &json!({ "group_id": fresh, "replaces": old }))
        .await
        .expect_error(409, protocol::ErrorCode::Conflict);
    assert_eq!(e.error.detail["epoch"], 1, "{e:?}");
    let kp_c = post_key_package(&c, &call, &kc).await;
    // The server holds the claim back until the group sat quiet for ten
    // seconds and the claimant's package waited as long.
    b.wpost(&path, &json!({ "group_id": fresh, "replaces": old }))
        .await
        .expect_error(409, protocol::ErrorCode::Conflict);
    srv.advance(&clk, 11);

    let mut live_a = a.live().await;
    let mut live_b = b.live().await;
    let mut live_c = c.live().await;
    // A claim naming another group does not reset.
    b.wpost(
        &path,
        &json!({ "group_id": fresh, "replaces": b64(&[1u8; 16]) }),
    )
    .await
    .expect_error(409, protocol::ErrorCode::Conflict);
    b.wpost(&path, &json!({ "group_id": fresh, "replaces": old }))
        .await
        .expect(204);

    for live in [&mut live_a, &mut live_c] {
        let f = ephemeral(live, "call_e2ee_group")
            .await
            .expect("the other devices learn the new group");
        assert_eq!(f["call"], call.as_str());
        assert_eq!(f["group_id"], fresh.as_str());
    }
    let f = ephemeral(&mut live_b, "call_e2ee_key_package")
        .await
        .expect("the claimant gets the pending key package back");
    assert_eq!(f["user"], c.user_id.as_str());
    assert_eq!(f["key_package"], b64(&kp_c));
    assert!(
        !gets(&mut live_b, "call_e2ee_group", Duration::from_millis(300)).await,
        "the claimant is not told"
    );
    let admitted = guest_of_type(&mut ws, "admitted").await;
    assert_eq!(admitted["e2ee"]["group_id"], fresh.as_str());
    assert_eq!(admitted["e2ee"]["epoch"], 0);

    // The commits page names the group, so a device that missed the event
    // learns the reset from it.
    let page: Value = c
        .wget(&format!("/calls/{call}/e2ee/commits?after=0"))
        .await
        .expect(200)
        .json();
    assert_eq!(page["group_id"], fresh.as_str(), "{page}");
    // The group is new: epoch 0, its creator is bob.
    let joined = join_call(&c, &call).await;
    assert_eq!(joined["join"]["e2ee"]["group_id"], fresh.as_str());
    assert_eq!(joined["join"]["e2ee"]["epoch"], 0);
    // Repeating the claim is idempotent; a second claimant gets 409.
    b.wpost(&path, &json!({ "group_id": fresh, "replaces": old }))
        .await
        .expect(204);
    c.wpost(
        &path,
        &json!({ "group_id": b64(&[8u8; 16]), "replaces": fresh }),
    )
    .await
    .expect_error(409, protocol::ErrorCode::Conflict);
}
