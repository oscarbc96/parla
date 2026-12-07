//! `call_crypto/tests/vectors.json`, the contract between the desktop client, the guest page
//! (`native_call_guest` checks it too) and this crate (design doc
//! 2026-11-27-call-e2ee-design.md, section 11.2): a member opens the vectors' frames through
//! a `KeyStore`, the way the engine's `Effect::Keys` is installed, and gets the payloads.

use std::time::Duration;

use parla_call_crypto::{
    ClearFields, EpochKeys, HeartbeatFlags, KeyStore, MediaKind, SFRAME_SUITE, Stream, kid,
    safety_code,
};
use serde_json::Value;

const VECTORS: &str = include_str!("../../../../core/call_crypto/tests/vectors.json");

fn unhex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2));
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn u(v: &Value) -> u64 {
    v.as_u64().unwrap()
}

fn stream(name: &str) -> Stream {
    match name {
        "audio" => Stream::Audio,
        "video" => Stream::Video,
        "screen" => Stream::Screen,
        "heartbeat" => Stream::Heartbeat,
        "control" => Stream::Control,
        other => panic!("stream {other}"),
    }
}

fn clear<'a>(f: &'a Value, user: &'a [u8], format: &'a str) -> ClearFields<'a> {
    let hb = f["heartbeat"].as_array().unwrap();
    ClearFields {
        media_type: MediaKind::from_proto(u(&f["media_type"]) as i32).unwrap(),
        key_frame: f["key_frame"].as_bool().unwrap(),
        timestamp: f["timestamp"].as_f64().unwrap(),
        duration: f["duration"].as_f64().unwrap(),
        sequence: u(&f["sequence"]),
        video_codec: u(&f["video_codec"]) as u8,
        audio_format: format,
        audio_channels: u(&f["audio_channels"]) as u16,
        audio_frames: u(&f["audio_frames"]) as u16,
        user_id: user,
        heartbeat: HeartbeatFlags {
            video: hb[0].as_bool().unwrap(),
            audio: hb[1].as_bool().unwrap(),
            screen: hb[2].as_bool().unwrap(),
            speaking: hb[3].as_bool().unwrap(),
        },
    }
}

#[test]
fn a_member_opens_the_shared_vectors_frames_from_its_key_store() {
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    assert_eq!(file["suite"], parla_call_crypto::SUITE_NAME);
    let packets = file["packets"].as_array().unwrap();
    let mut opened = 0;
    for c in file["frames"].as_array().unwrap() {
        let base = unhex(c["base_key"].as_str().unwrap());
        let epoch = u(&c["epoch"]);
        let leaf_count = u(&c["leaf_count"]) as u32;
        let sender = u(&c["sender_leaf"]) as u32;
        let p = packets.iter().find(|p| p["name"] == c["packet"]).unwrap();
        let f = &p["fields"];
        let user = unhex(f["user_id"].as_str().unwrap());
        let payload = unhex(c["payload"].as_str().unwrap());
        let k = kid::encode(
            stream(c["stream"].as_str().unwrap()),
            sender,
            epoch,
            kid::index_bits(leaf_count),
        )
        .unwrap();
        assert_eq!(
            format!("{k:016x}"),
            c["expected"]["kid"].as_str().unwrap(),
            "kid of {c}"
        );
        let frame = unhex(c["expected"]["sframe"].as_str().unwrap());
        let receiver = if sender == 0 { 1 } else { 0 };
        let leaves = (0..leaf_count).map(|l| {
            let id = if l == sender {
                user.clone()
            } else {
                format!("other{l}").into_bytes()
            };
            (l, id)
        });
        let mut store = KeyStore::new();
        store
            .install(
                EpochKeys::new(SFRAME_SUITE, epoch, &base, receiver, leaves).unwrap(),
                Duration::ZERO,
            )
            .unwrap();
        let clear = clear(f, &user, f["audio_format"].as_str().unwrap());
        assert_eq!(
            store.open(&clear, &frame, Duration::ZERO).unwrap(),
            payload,
            "open {c}"
        );
        opened += 1;
    }
    assert!(opened > 0);
    for c in file["safety_codes"].as_array().unwrap() {
        let code = safety_code(&unhex(c["epoch_authenticator"].as_str().unwrap())).unwrap();
        assert_eq!(code.digits, c["expected"]["digits"].as_str().unwrap());
    }
}
