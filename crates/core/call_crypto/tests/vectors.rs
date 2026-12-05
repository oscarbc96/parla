//! Our own test vectors (design doc section 11.2): `tests/vectors.json` is the contract
//! between the desktop client and the browser guest page. Each case is recomputed from its
//! inputs in the file. `PARLA_WRITE_CALL_VECTORS=1` regenerates the file from the inputs
//! below (do that only for a deliberate format change, with a new `parla-mN` version).

use parla_call_crypto::{
    ClearFields, EpochKeys, HeartbeatFlags, MediaKind, SFRAME_SUITE, Stream, kid, safety_code,
    sframe,
};
use serde_json::{Value, json};

const PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors.json");

fn media_kind(v: u64) -> MediaKind {
    match v {
        1 => MediaKind::Video,
        2 => MediaKind::Audio,
        3 => MediaKind::Screen,
        4 => MediaKind::Heartbeat,
        other => panic!("media type {other}"),
    }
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

/// The clear fields of one sample packet, as JSON (owned strings).
struct Fields {
    media_type: u64,
    key_frame: bool,
    timestamp: f64,
    duration: f64,
    sequence: u64,
    video_codec: u8,
    audio_format: String,
    audio_channels: u16,
    audio_frames: u16,
    user_id: Vec<u8>,
    heartbeat: [bool; 4],
}

impl Fields {
    fn from_json(v: &Value) -> Self {
        let hb = v["heartbeat"].as_array().unwrap();
        Fields {
            media_type: v["media_type"].as_u64().unwrap(),
            key_frame: v["key_frame"].as_bool().unwrap(),
            timestamp: v["timestamp"].as_f64().unwrap(),
            duration: v["duration"].as_f64().unwrap(),
            sequence: v["sequence"].as_u64().unwrap(),
            video_codec: v["video_codec"].as_u64().unwrap() as u8,
            audio_format: v["audio_format"].as_str().unwrap().to_owned(),
            audio_channels: v["audio_channels"].as_u64().unwrap() as u16,
            audio_frames: v["audio_frames"].as_u64().unwrap() as u16,
            user_id: hex::decode(v["user_id"].as_str().unwrap()).unwrap(),
            heartbeat: [0, 1, 2, 3].map(|i| hb[i].as_bool().unwrap()),
        }
    }

    fn clear(&self) -> ClearFields<'_> {
        ClearFields {
            media_type: media_kind(self.media_type),
            key_frame: self.key_frame,
            timestamp: self.timestamp,
            duration: self.duration,
            sequence: self.sequence,
            video_codec: self.video_codec,
            audio_format: &self.audio_format,
            audio_channels: self.audio_channels,
            audio_frames: self.audio_frames,
            user_id: &self.user_id,
            heartbeat: HeartbeatFlags {
                video: self.heartbeat[0],
                audio: self.heartbeat[1],
                screen: self.heartbeat[2],
                speaking: self.heartbeat[3],
            },
        }
    }
}

fn sample_packets() -> Value {
    json!([
        {"name": "audio opus", "fields": {"media_type": 2, "key_frame": false, "timestamp": 1764240000123.25,
            "duration": 20.0, "sequence": 4242, "video_codec": 0, "audio_format": "opus",
            "audio_channels": 1, "audio_frames": 960, "user_id": hex::encode("U0123ABCD"),
            "heartbeat": [false, false, false, false]}},
        {"name": "audio red", "fields": {"media_type": 2, "key_frame": false, "timestamp": 20.0,
            "duration": 20.0, "sequence": 1, "video_codec": 0, "audio_format": "red/opus",
            "audio_channels": 2, "audio_frames": 960, "user_id": hex::encode("U0123ABCD"),
            "heartbeat": [false, false, false, false]}},
        {"name": "video key frame", "fields": {"media_type": 1, "key_frame": true, "timestamp": 1764240000456.0,
            "duration": 33.333333333333336, "sequence": 90, "video_codec": 2, "audio_format": "",
            "audio_channels": 0, "audio_frames": 0, "user_id": hex::encode("U0123ABCD"),
            "heartbeat": [false, false, false, false]}},
        {"name": "video delta frame", "fields": {"media_type": 1, "key_frame": false, "timestamp": 1764240000489.5,
            "duration": 33.0, "sequence": 91, "video_codec": 2, "audio_format": "",
            "audio_channels": 0, "audio_frames": 0, "user_id": hex::encode("U0123ABCD"),
            "heartbeat": [false, false, false, false]}},
        {"name": "screen", "fields": {"media_type": 3, "key_frame": true, "timestamp": 5.0,
            "duration": 100.0, "sequence": 3, "video_codec": 2, "audio_format": "",
            "audio_channels": 0, "audio_frames": 0, "user_id": hex::encode("guest:7f3a"),
            "heartbeat": [false, false, false, false]}},
        {"name": "heartbeat", "fields": {"media_type": 4, "key_frame": false, "timestamp": 1764240001000.0,
            "duration": 0.0, "sequence": 0, "video_codec": 0, "audio_format": "",
            "audio_channels": 0, "audio_frames": 0, "user_id": hex::encode("U0123ABCD"),
            "heartbeat": [true, true, false, true]}}
    ])
}

fn kid_inputs() -> Value {
    let mut out = Vec::new();
    for (stream, leaf, epoch, leaf_count) in [
        ("audio", 0u32, 0u64, 1u32),
        ("audio", 1, 1, 2),
        ("video", 1, 1, 2),
        ("screen", 2, 17, 3),
        ("heartbeat", 2, 17, 3),
        ("audio", 99, 123_456, 100),
        ("video", 99, 123_456, 100),
        ("heartbeat", 127, u64::MAX, 128),
    ] {
        out.push(json!({"stream": stream, "leaf": leaf, "epoch": epoch, "leaf_count": leaf_count}));
    }
    Value::Array(out)
}

fn frame_inputs() -> Value {
    json!([
        {"base_key": "00112233445566778899aabbccddeeff", "epoch": 5, "leaf_count": 3,
         "sender_leaf": 1, "stream": "audio", "ctr": 0, "packet": "audio opus",
         "payload": hex::encode("an opus frame")},
        {"base_key": "00112233445566778899aabbccddeeff", "epoch": 5, "leaf_count": 3,
         "sender_leaf": 2, "stream": "video", "ctr": 300, "packet": "video key frame",
         "payload": hex::encode("a vp9 key frame")},
        {"base_key": "ffeeddccbbaa99887766554433221100", "epoch": 6, "leaf_count": 3,
         "sender_leaf": 1, "stream": "heartbeat", "ctr": 7, "packet": "heartbeat",
         "payload": ""}
    ])
}

fn safety_inputs() -> Value {
    json!([
        {"epoch_authenticator": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"},
        {"epoch_authenticator": "ffffffffff00000000000000000000000000000000000000000000000000000000"},
        {"epoch_authenticator": "a5a5a5a5a5"}
    ])
}

fn compute_kid(c: &Value) -> Value {
    let k = kid::encode(
        stream(c["stream"].as_str().unwrap()),
        c["leaf"].as_u64().unwrap() as u32,
        c["epoch"].as_u64().unwrap(),
        kid::index_bits(c["leaf_count"].as_u64().unwrap() as u32),
    )
    .unwrap();
    json!(format!("{k:016x}"))
}

fn packet<'a>(packets: &'a Value, name: &str) -> &'a Value {
    packets
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .expect("packet")
}

fn compute_frame(c: &Value, packets: &Value) -> Value {
    let base_key = hex::decode(c["base_key"].as_str().unwrap()).unwrap();
    let epoch = c["epoch"].as_u64().unwrap();
    let leaf_count = c["leaf_count"].as_u64().unwrap() as u32;
    let leaf = c["sender_leaf"].as_u64().unwrap() as u32;
    let stream = stream(c["stream"].as_str().unwrap());
    let ctr = c["ctr"].as_u64().unwrap();
    let fields = Fields::from_json(&packet(packets, c["packet"].as_str().unwrap())["fields"]);
    let payload = hex::decode(c["payload"].as_str().unwrap()).unwrap();
    let k = kid::encode(stream, leaf, epoch, kid::index_bits(leaf_count)).unwrap();
    let derived = sframe::derive_key_salt(SFRAME_SUITE, k, &base_key).unwrap();
    let metadata = fields.clear().encode().unwrap();
    let frame =
        sframe::hazmat::encrypt(SFRAME_SUITE, &base_key, k, ctr, &metadata, &payload).unwrap();

    // The sender API gives the same bytes at that counter.
    let leaves = (0..leaf_count).map(|l| {
        (
            l,
            if l == leaf {
                fields.user_id.clone()
            } else {
                format!("other{l}").into_bytes()
            },
        )
    });
    let mut keys = EpochKeys::new(SFRAME_SUITE, epoch, &base_key, leaf, leaves).unwrap();
    let mut sender = keys.take_sender(stream).unwrap();
    let mut last = Vec::new();
    for _ in 0..=ctr {
        last = sender.seal(&fields.clear(), &payload).unwrap();
    }
    assert_eq!(last, frame, "sender API agrees with the RFC operation");

    json!({
        "kid": format!("{k:016x}"),
        "sframe_key": hex::encode(derived.key()),
        "sframe_salt": hex::encode(derived.salt()),
        "sframe": hex::encode(frame),
    })
}

fn compute_safety(c: &Value) -> Value {
    let auth = hex::decode(c["epoch_authenticator"].as_str().unwrap()).unwrap();
    let code = safety_code(&auth).unwrap();
    json!({
        "emoji_indices": code.emoji.iter().map(|e| e.index).collect::<Vec<_>>(),
        "emoji": code.emoji.iter().map(|e| e.symbol).collect::<String>(),
        "emoji_names": code.emoji.iter().map(|e| e.name).collect::<Vec<_>>(),
        "digits": code.digits,
    })
}

fn compute_metadata(p: &Value) -> Value {
    json!(hex::encode(
        Fields::from_json(&p["fields"]).clear().encode().unwrap()
    ))
}

/// Builds the whole file from the inputs above.
fn generate() -> Value {
    let packets = sample_packets();
    let aad: Vec<Value> = packets
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let mut p = p.clone();
            p["metadata"] = compute_metadata(&p);
            p
        })
        .collect();
    let packets_with = Value::Array(aad.clone());
    let kids: Vec<Value> = kid_inputs()
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let mut c = c.clone();
            c["kid"] = compute_kid(&c);
            c
        })
        .collect();
    let frames: Vec<Value> = frame_inputs()
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let mut c = c.clone();
            c["expected"] = compute_frame(&c, &packets_with);
            c
        })
        .collect();
    let safety: Vec<Value> = safety_inputs()
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let mut c = c.clone();
            c["expected"] = compute_safety(&c);
            c
        })
        .collect();
    json!({
        "description": "Parla call media E2EE vectors (docs/specs/2026-11-27-call-e2ee-design.md, section 11.2). Suite mls1-0x0001+sframe-0x0004, KID epoch bits E=4, metadata format parla-m1. Hex strings are bytes; kid is a 16-digit hex number; media_type is the protobuf MediaType value.",
        "suite": parla_call_crypto::SUITE_NAME,
        "kids": kids,
        "packets": aad,
        "frames": frames,
        "safety_codes": safety,
    })
}

#[test]
fn vectors_file_is_the_contract() {
    if std::env::var_os("PARLA_WRITE_CALL_VECTORS").is_some() {
        let text = serde_json::to_string_pretty(&generate()).unwrap() + "\n";
        std::fs::write(PATH, text).unwrap();
    }
    let file: Value =
        serde_json::from_str(&std::fs::read_to_string(PATH).expect("tests/vectors.json")).unwrap();
    assert_eq!(file["suite"], parla_call_crypto::SUITE_NAME);
    for c in file["kids"].as_array().unwrap() {
        assert_eq!(compute_kid(c), c["kid"], "kid case {c}");
    }
    for p in file["packets"].as_array().unwrap() {
        assert_eq!(
            compute_metadata(p),
            p["metadata"],
            "metadata of {}",
            p["name"]
        );
    }
    for c in file["frames"].as_array().unwrap() {
        assert_eq!(
            compute_frame(c, &file["packets"]),
            c["expected"],
            "frame case {c}"
        );
    }
    for c in file["safety_codes"].as_array().unwrap() {
        assert_eq!(compute_safety(c), c["expected"], "safety case {c}");
    }
    // Every media type has a sample packet, and the file is what the inputs give.
    for t in [1, 2, 3, 4] {
        assert!(
            file["packets"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["fields"]["media_type"] == t)
        );
    }
    assert_eq!(
        file,
        generate(),
        "inputs above and tests/vectors.json have drifted"
    );
}
