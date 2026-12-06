//! `call_crypto/tests/vectors.json`, the contract between the desktop client and
//! this page (design doc 2026-11-27-call-e2ee-design.md, section 11.2), checked
//! from this crate's build: natively with `cargo test`, and in the browser with
//! `wasm-bindgen-test` (`cargo test --target wasm32-unknown-unknown` with the
//! wasm-bindgen test runner and a WebDriver). Each frame case also goes through
//! the page's own glue: its sample packet rebuilt as a `MediaPacket`, opened by
//! a receiving device of the same epoch.

use parla_call_crypto::{
    ClearFields, EpochKeys, HeartbeatFlags, MediaKind, SFRAME_SUITE, Stream, kid, safety_code,
    sframe,
};
use parla_guest_page::e2ee::FrameKeys;
use serde_json::Value;
use videocall_types::protos::media_packet::{
    AudioMetadata, HeartbeatMetadata, MediaPacket, VideoMetadata,
};
use videocall_types::protos::packet_wrapper::PacketWrapper;

#[cfg(target_arch = "wasm32")]
wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

const VECTORS: &str = include_str!("../../../../crates/core/call_crypto/tests/vectors.json");

fn unhex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2));
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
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

/// A sample packet's fields as `ClearFields` (the crate's own view).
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

/// The same packet as the library would carry it.
fn media_packet(f: &Value, data: Vec<u8>) -> MediaPacket {
    let kind = u(&f["media_type"]) as i32;
    let hb = f["heartbeat"].as_array().unwrap();
    let mut p = MediaPacket {
        media_type: protobuf::EnumOrUnknown::from_i32(kind),
        frame_type: if f["key_frame"].as_bool().unwrap() {
            "key"
        } else {
            "delta"
        }
        .into(),
        data,
        timestamp: f["timestamp"].as_f64().unwrap(),
        duration: f["duration"].as_f64().unwrap(),
        ..Default::default()
    };
    match MediaKind::from_proto(kind).unwrap() {
        MediaKind::Audio => {
            p.audio_metadata = protobuf::MessageField::some(AudioMetadata {
                sequence: u(&f["sequence"]),
                audio_format: f["audio_format"].as_str().unwrap().into(),
                audio_number_of_channels: u(&f["audio_channels"]) as u32,
                audio_number_of_frames: u(&f["audio_frames"]) as u32,
                ..Default::default()
            })
        }
        MediaKind::Video | MediaKind::Screen => {
            p.video_metadata = protobuf::MessageField::some(VideoMetadata {
                sequence: u(&f["sequence"]),
                codec: protobuf::EnumOrUnknown::from_i32(u(&f["video_codec"]) as i32),
                ..Default::default()
            })
        }
        MediaKind::Heartbeat => {
            p.heartbeat_metadata = protobuf::MessageField::some(HeartbeatMetadata {
                video_enabled: hb[0].as_bool().unwrap(),
                audio_enabled: hb[1].as_bool().unwrap(),
                screen_enabled: hb[2].as_bool().unwrap(),
                is_speaking: hb[3].as_bool().unwrap(),
                ..Default::default()
            })
        }
        MediaKind::Control => {}
    }
    p
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn call_crypto_vectors_hold_in_this_build() {
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    assert_eq!(file["suite"], parla_call_crypto::SUITE_NAME);

    for c in file["kids"].as_array().unwrap() {
        let k = kid::encode(
            stream(c["stream"].as_str().unwrap()),
            u(&c["leaf"]) as u32,
            u(&c["epoch"]),
            kid::index_bits(u(&c["leaf_count"]) as u32),
        )
        .unwrap();
        assert_eq!(format!("{k:016x}"), c["kid"].as_str().unwrap(), "kid {c}");
    }

    let packets = file["packets"].as_array().unwrap();
    for p in packets {
        let f = &p["fields"];
        let user = unhex(f["user_id"].as_str().unwrap());
        let format = f["audio_format"].as_str().unwrap();
        let ours = clear(f, &user, format).encode().unwrap();
        assert_eq!(hex(&ours), p["metadata"].as_str().unwrap(), "{}", p["name"]);
        // The page's mapping from a `MediaPacket` gives the same bytes.
        let packet = media_packet(f, Vec::new());
        let mapped = parla_guest_page::e2ee::clear_fields(&user, &packet).unwrap();
        assert_eq!(
            mapped.encode().unwrap(),
            ours,
            "page mapping of {}",
            p["name"]
        );
    }

    for c in file["frames"].as_array().unwrap() {
        let base = unhex(c["base_key"].as_str().unwrap());
        let epoch = u(&c["epoch"]);
        let leaf_count = u(&c["leaf_count"]) as u32;
        let sender = u(&c["sender_leaf"]) as u32;
        let ctr = u(&c["ctr"]);
        let want = &c["expected"];
        let p = packets
            .iter()
            .find(|p| p["name"] == c["packet"])
            .expect("packet");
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
        assert_eq!(format!("{k:016x}"), want["kid"].as_str().unwrap());
        let derived = sframe::derive_key_salt(SFRAME_SUITE, k, &base).unwrap();
        assert_eq!(hex(derived.key()), want["sframe_key"].as_str().unwrap());
        assert_eq!(hex(derived.salt()), want["sframe_salt"].as_str().unwrap());
        let metadata = clear(f, &user, f["audio_format"].as_str().unwrap())
            .encode()
            .unwrap();
        let frame =
            sframe::hazmat::encrypt(SFRAME_SUITE, &base, k, ctr, &metadata, &payload).unwrap();
        assert_eq!(hex(&frame), want["sframe"].as_str().unwrap(), "frame {c}");

        // A receiver of the same epoch opens it through the page's glue.
        let receiver = if sender == 0 { 1 } else { 0 };
        let leaves = (0..leaf_count).map(|l| {
            let id = if l == sender {
                user.clone()
            } else {
                format!("other{l}").into_bytes()
            };
            (l, id)
        });
        let keys = FrameKeys::new(Box::new(|| std::time::Duration::ZERO));
        keys.install(EpochKeys::new(SFRAME_SUITE, epoch, &base, receiver, leaves).unwrap())
            .unwrap();
        let media = media_packet(f, frame);
        let wrapper = PacketWrapper {
            user_id: user.clone(),
            ..Default::default()
        };
        assert_eq!(keys.open(&wrapper, &media).unwrap(), payload, "open {c}");
    }

    for c in file["safety_codes"].as_array().unwrap() {
        let code = safety_code(&unhex(c["epoch_authenticator"].as_str().unwrap())).unwrap();
        let want = &c["expected"];
        assert_eq!(
            code.emoji.iter().map(|e| e.symbol).collect::<String>(),
            want["emoji"].as_str().unwrap()
        );
        assert_eq!(code.digits, want["digits"].as_str().unwrap());
    }
}
