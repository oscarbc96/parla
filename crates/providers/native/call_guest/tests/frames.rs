//! The guest page's frame encryption glue on the host (design doc
//! docs/specs/2026-11-27-call-e2ee-design.md, sections 4 and 8.2): packets as
//! the patched `videocall-client` hands them to its `FrameCrypto` hook, sealed by
//! one device, carried as protobuf like the relay does, and opened by another.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use call_crypto::{EpochKeys, PendingQueue, SFRAME_SUITE};
use native_call_guest::e2ee::{FrameKeys, KeySource, NoKeys, Refusal, SenderState, clear_fields};
use protobuf::{Message, MessageField};
use videocall_types::protos::media_packet::media_packet::MediaType;
use videocall_types::protos::media_packet::{
    AudioMetadata, HeartbeatMetadata, MediaPacket, VideoCodec, VideoMetadata,
};
use videocall_types::protos::packet_wrapper::PacketWrapper;
use videocall_types::protos::packet_wrapper::packet_wrapper::PacketType;

const GUEST: &[u8] = b"guest:7f3a";
const MEMBER: &[u8] = b"U0123ABCD";
const OTHER: &[u8] = b"U0999ZZZZ";
const BASE: [u8; 16] = [7; 16];

/// The three devices of a test epoch: the guest (leaf 0), a member (leaf 1)
/// and another member (leaf 2).
fn roster() -> Vec<(u32, Vec<u8>)> {
    vec![
        (0, GUEST.to_vec()),
        (1, MEMBER.to_vec()),
        (2, OTHER.to_vec()),
    ]
}

fn epoch_keys(epoch: u64, own: u32, base: &[u8]) -> EpochKeys {
    EpochKeys::new(SFRAME_SUITE, epoch, base, own, roster()).unwrap()
}

/// A device with a settable clock.
struct Device {
    keys: FrameKeys,
    now: Rc<Cell<Duration>>,
}

impl Device {
    fn new() -> Self {
        let now = Rc::new(Cell::new(Duration::from_secs(100)));
        let clock = now.clone();
        Device {
            keys: FrameKeys::new(Box::new(move || clock.get())),
            now,
        }
    }

    fn with_epoch(own: u32) -> Self {
        let d = Device::new();
        assert!(
            d.keys
                .install(epoch_keys(1, own, &BASE))
                .unwrap()
                .is_empty()
        );
        d
    }

    fn advance(&self, by: Duration) {
        self.now.set(self.now.get() + by);
    }
}

fn audio(seq: u64, payload: &[u8]) -> MediaPacket {
    MediaPacket {
        media_type: MediaType::AUDIO.into(),
        frame_type: "key".into(),
        data: payload.to_vec(),
        timestamp: 1_764_240_000_123.25,
        audio_metadata: MessageField::some(AudioMetadata {
            sequence: seq,
            audio_format: "red/opus".into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn video(seq: u64, key: bool, payload: &[u8]) -> MediaPacket {
    MediaPacket {
        media_type: MediaType::VIDEO.into(),
        frame_type: if key { "key" } else { "delta" }.into(),
        data: payload.to_vec(),
        timestamp: 1_764_240_000_456.0,
        duration: 33.0,
        video_metadata: MessageField::some(VideoMetadata {
            sequence: seq,
            codec: VideoCodec::VP9_PROFILE0_LEVEL10_8BIT.into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn heartbeat(video_on: bool) -> MediaPacket {
    MediaPacket {
        media_type: MediaType::HEARTBEAT.into(),
        user_id: GUEST.to_vec(),
        timestamp: 1_764_240_001_000.0,
        heartbeat_metadata: MessageField::some(HeartbeatMetadata {
            video_enabled: video_on,
            audio_enabled: true,
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// What the library sends: the sealed `data` in the clear `MediaPacket`, in a
/// wrapper with the sender's id.
fn seal(dev: &Device, sender: &[u8], mut packet: MediaPacket) -> PacketWrapper {
    packet.data = dev.keys.seal(sender, &packet).expect("sealed");
    PacketWrapper {
        packet_type: PacketType::MEDIA.into(),
        user_id: sender.to_vec(),
        data: packet.write_to_bytes().unwrap(),
        session_id: 7,
        ..Default::default()
    }
}

/// What the receiving library does: the wrapper and its `MediaPacket` go
/// through the wire (protobuf re-encoding, as the relay does), then `open`.
fn open(dev: &Device, wire: &PacketWrapper) -> Result<(MediaPacket, Vec<u8>), Refusal> {
    let wrapper = PacketWrapper::parse_from_bytes(&wire.write_to_bytes().unwrap()).unwrap();
    let media = MediaPacket::parse_from_bytes(&wrapper.data).unwrap();
    dev.keys.open(&wrapper, &media).map(|p| (media, p))
}

/// Rewrites the `MediaPacket` inside a wrapper, as a relay could.
fn tamper(wire: &PacketWrapper, f: impl FnOnce(&mut MediaPacket)) -> PacketWrapper {
    let mut media = MediaPacket::parse_from_bytes(&wire.data).unwrap();
    f(&mut media);
    PacketWrapper {
        data: media.write_to_bytes().unwrap(),
        ..wire.clone()
    }
}

#[test]
fn a_packet_sealed_by_one_device_opens_identical_on_another() {
    let guest = Device::with_epoch(0);
    let member = Device::with_epoch(1);
    for (packet, payload) in [
        (audio(4242, b"an opus frame"), b"an opus frame".to_vec()),
        (
            video(90, true, b"a vp9 key frame"),
            b"a vp9 key frame".to_vec(),
        ),
        (video(91, false, b"a delta"), b"a delta".to_vec()),
        (heartbeat(true), Vec::new()),
    ] {
        let wire = seal(&guest, GUEST, packet.clone());
        let sealed = MediaPacket::parse_from_bytes(&wire.data).unwrap();
        assert_ne!(sealed.data, payload, "the payload is not sent clear");
        assert!(sealed.data.len() > payload.len() + 16, "header and tag");
        let (media, opened) = open(&member, &wire).expect("opens");
        assert_eq!(opened, payload);
        // Everything but `data` arrives as sent, in clear.
        assert_eq!(
            MediaPacket {
                data: payload.clone(),
                ..media
            },
            packet
        );
    }
    // The other direction, with screen sharing off on this side too.
    let wire = seal(&member, MEMBER, audio(1, b"reply"));
    assert_eq!(open(&guest, &wire).unwrap().1, b"reply");
}

/// One change a relay could make to a packet.
type Tamper = Box<dyn Fn(&mut MediaPacket)>;

#[test]
fn a_tampered_clear_field_fails() {
    let guest = Device::with_epoch(0);
    let member = Device::with_epoch(1);
    let wire = seal(&guest, GUEST, video(90, true, b"frame"));
    let tampers: Vec<Tamper> = vec![
        Box::new(|m| m.frame_type = "delta".into()),
        Box::new(|m| m.timestamp += 1.0),
        Box::new(|m| m.duration = 34.0),
        Box::new(|m| m.video_metadata.as_mut().unwrap().sequence = 91),
        Box::new(|m| m.video_metadata.as_mut().unwrap().codec = VideoCodec::VP8.into()),
        Box::new(|m| m.media_type = MediaType::SCREEN.into()),
        Box::new(|m| {
            let last = m.data.len() - 1;
            m.data[last] ^= 1;
        }),
        Box::new(|m| {
            // Metadata of another media type is not covered, so it is refused.
            m.audio_metadata = MessageField::some(AudioMetadata::default());
        }),
    ];
    for (i, t) in tampers.iter().enumerate() {
        assert_eq!(
            open(&member, &tamper(&wire, t)).unwrap_err(),
            Refusal::Refused,
            "tamper {i}"
        );
    }
    // The untouched packet still opens: failures do not move the replay window.
    assert!(open(&member, &wire).is_ok());

    let hb = seal(&guest, GUEST, heartbeat(false));
    let lie = tamper(&hb, |m| {
        m.heartbeat_metadata.as_mut().unwrap().video_enabled = true;
    });
    assert_eq!(open(&member, &lie).unwrap_err(), Refusal::Refused);
    assert!(open(&member, &hb).is_ok());

    let red = seal(&guest, GUEST, audio(5, b"red"));
    let lie = tamper(&red, |m| {
        m.audio_metadata.as_mut().unwrap().audio_format = "opus".into();
    });
    assert_eq!(open(&member, &lie).unwrap_err(), Refusal::Refused);
}

#[test]
fn the_wrong_sender_fails() {
    let guest = Device::with_epoch(0);
    let member = Device::with_epoch(1);
    let wire = seal(&guest, GUEST, audio(1, b"hello"));
    // The relay stamps the frame as another member's: the KID names the guest.
    let restamped = PacketWrapper {
        user_id: OTHER.to_vec(),
        ..wire.clone()
    };
    assert_eq!(open(&member, &restamped).unwrap_err(), Refusal::Refused);
    // A device cannot seal as someone else, nor open its own frames.
    assert_eq!(
        guest.keys.seal(MEMBER, &audio(2, b"x")).unwrap_err(),
        Refusal::Refused
    );
    assert_eq!(open(&guest, &wire).unwrap_err(), Refusal::Refused);
    // A device outside the epoch (another base key) cannot open it.
    let outsider = Device::new();
    outsider.keys.install(epoch_keys(1, 2, &[9; 16])).unwrap();
    assert_eq!(open(&outsider, &wire).unwrap_err(), Refusal::Refused);
}

#[test]
fn a_replayed_frame_fails() {
    let guest = Device::with_epoch(0);
    let member = Device::with_epoch(1);
    let first = seal(&guest, GUEST, audio(1, b"one"));
    let second = seal(&guest, GUEST, audio(2, b"two"));
    assert!(open(&member, &second).is_ok());
    assert!(open(&member, &first).is_ok(), "reordered within the window");
    assert_eq!(open(&member, &first).unwrap_err(), Refusal::Refused);
    assert_eq!(open(&member, &second).unwrap_err(), Refusal::Refused);
}

#[test]
fn without_keys_nothing_is_sent_and_frames_are_held_then_dropped() {
    let guest = Device::with_epoch(0);
    let member = Device::new();
    assert!(member.keys.refresh(&mut NoKeys).is_empty());
    assert_eq!(
        member.keys.seal(MEMBER, &audio(1, b"x")).unwrap_err(),
        Refusal::Refused
    );
    let wire = seal(&guest, GUEST, audio(1, b"early"));
    assert_eq!(open(&member, &wire).unwrap_err(), Refusal::Held);
    assert_eq!(member.keys.held(), 1);
    member.advance(PendingQueue::<()>::HOLD);
    member.keys.expire();
    assert_eq!(member.keys.held(), 0);
    assert_eq!(member.keys.next_deadline(), None);
}

/// Keys handed over by a test source, one epoch per call.
struct Epochs(Vec<EpochKeys>);

impl KeySource for Epochs {
    fn next_epoch(&mut self) -> Option<EpochKeys> {
        if self.0.is_empty() {
            None
        } else {
            Some(self.0.remove(0))
        }
    }
}

#[test]
fn held_frames_come_back_when_their_epoch_arrives() {
    let guest = Device::with_epoch(0);
    let member = Device::new();
    let a = seal(&guest, GUEST, audio(1, b"a"));
    let b = seal(&guest, GUEST, audio(2, b"b"));
    assert_eq!(open(&member, &a).unwrap_err(), Refusal::Held);
    assert_eq!(open(&member, &b).unwrap_err(), Refusal::Held);
    let released = member
        .keys
        .refresh(&mut Epochs(vec![epoch_keys(1, 1, &BASE)]));
    assert_eq!(released, vec![a, b], "in arrival order");
    for (p, want) in released.iter().zip([b"a", b"b"]) {
        assert_eq!(open(&member, p).unwrap().1, want);
    }
    // The sender may now send too.
    assert!(member.keys.seal(MEMBER, &audio(1, b"x")).is_ok());
}

#[test]
fn a_new_epoch_replaces_the_send_keys_and_keeps_the_old_receive_keys_a_while() {
    let guest = Device::with_epoch(0);
    let member = Device::with_epoch(1);
    let old = seal(&guest, GUEST, audio(1, b"old"));
    let base2 = [8u8; 16];
    guest.keys.install(epoch_keys(2, 0, &base2)).unwrap();
    member.keys.install(epoch_keys(2, 1, &base2)).unwrap();
    assert_eq!(
        guest.keys.install(epoch_keys(2, 0, &base2)).unwrap_err(),
        call_crypto::KeyError::StaleEpoch
    );
    let new = seal(&guest, GUEST, audio(2, b"new"));
    assert_eq!(open(&member, &new).unwrap().1, b"new");
    assert_eq!(
        open(&member, &old).unwrap().1,
        b"old",
        "late frame of epoch 1"
    );
    let late = seal_with(epoch_keys(1, 0, &BASE), audio(3, b"later"));
    member.advance(Duration::from_secs(5));
    assert_eq!(open(&member, &late).unwrap_err(), Refusal::Held);
    member.keys.clear();
    assert_eq!(member.keys.epoch(), None);
    assert_eq!(member.keys.held(), 0);
    // Cleared keys stay gone: installing an epoch again would restart its
    // send counters at 0 and reuse nonces.
    assert!(member.keys.install(epoch_keys(3, 1, &[5; 16])).is_err());
    assert_eq!(
        member.keys.seal(MEMBER, &audio(9, b"x")).unwrap_err(),
        Refusal::Refused
    );
}

/// A frame from a fresh device of the guest's leaf in a given epoch.
fn seal_with(keys: EpochKeys, packet: MediaPacket) -> PacketWrapper {
    let dev = Device::new();
    dev.keys.install(keys).unwrap();
    seal(&dev, GUEST, packet)
}

#[test]
fn clear_fields_follow_the_metadata_mapping() {
    let p = audio(9, b"x");
    let c = clear_fields(GUEST, &p).unwrap();
    assert!(c.key_frame);
    assert_eq!(c.sequence, 9);
    assert_eq!(c.audio_format, "red/opus");
    assert_eq!(c.user_id, GUEST);
    let v = video(3, false, b"x");
    let c = clear_fields(MEMBER, &v).unwrap();
    assert_eq!((c.sequence, c.video_codec, c.key_frame), (3, 2, false));
    // Types that are never encrypted, and fields that do not fit, are refused.
    let rtt = MediaPacket {
        media_type: MediaType::RTT.into(),
        ..Default::default()
    };
    assert_eq!(clear_fields(GUEST, &rtt).unwrap_err(), Refusal::Refused);
    let mut wide = audio(1, b"x");
    wide.audio_metadata.as_mut().unwrap().audio_number_of_frames = 70_000;
    assert_eq!(clear_fields(GUEST, &wide).unwrap_err(), Refusal::Refused);
    let mut long = audio(1, b"x");
    long.audio_metadata.as_mut().unwrap().audio_format = "x".repeat(33);
    let guest = Device::with_epoch(0);
    assert_eq!(guest.keys.seal(GUEST, &long).unwrap_err(), Refusal::Refused);
}

#[test]
fn each_sender_shows_waiting_then_cant_decrypt_while_its_frames_keep_failing() {
    let rx = Device::new();
    let tx = Device::with_epoch(1);
    assert_eq!(rx.keys.sender_state(MEMBER), SenderState::Ok);
    // Frames with no key yet: nothing for the first second (D 11.5).
    let mut seq = 0;
    let mut send = |d: &Duration| {
        seq += 1;
        let w = seal(&tx, MEMBER, audio(seq, b"opus"));
        rx.advance(*d);
        open(&rx, &w)
    };
    assert_eq!(send(&Duration::ZERO), Err(Refusal::Held));
    assert_eq!(rx.keys.sender_state(MEMBER), SenderState::Ok);
    for _ in 0..12 {
        send(&Duration::from_millis(100)).unwrap_err();
    }
    assert_eq!(rx.keys.sender_state(MEMBER), SenderState::WaitingForKeys);
    for _ in 0..100 {
        send(&Duration::from_millis(100)).unwrap_err();
    }
    assert_eq!(rx.keys.sender_state(MEMBER), SenderState::CantDecrypt);
    assert_eq!(rx.keys.sender_state(OTHER), SenderState::Ok);
    // A sender that went quiet is not shown as failing.
    rx.advance(Duration::from_secs(3));
    assert_eq!(rx.keys.sender_state(MEMBER), SenderState::Ok);
    // One that opens is fine again at once.
    rx.keys.install(epoch_keys(1, 0, &BASE)).unwrap();
    send(&Duration::ZERO).unwrap();
    assert_eq!(rx.keys.sender_state(MEMBER), SenderState::Ok);
    let (opened, refused) = rx.keys.totals();
    assert!(opened >= 1);
    assert_eq!(refused, 0, "held frames are not refusals");
    // A forged frame counts as refused.
    let w = tamper(&seal(&tx, MEMBER, audio(999, b"opus")), |m| {
        m.timestamp += 1.0
    });
    assert_eq!(open(&rx, &w), Err(Refusal::Refused));
    assert_eq!(rx.keys.totals().1, 1);
}

#[test]
fn the_page_is_told_when_the_first_frame_is_held_so_it_arms_one_deadline() {
    let rx = Device::new();
    let tx = Device::with_epoch(1);
    let told = Rc::new(Cell::new(0));
    let t = told.clone();
    rx.keys.set_on_hold(Box::new(move || t.set(t.get() + 1)));
    for seq in 1..=5 {
        let w = seal(&tx, MEMBER, audio(seq, b"opus"));
        assert_eq!(open(&rx, &w), Err(Refusal::Held));
    }
    assert_eq!(told.get(), 1, "once, when the queue stops being empty");
    assert_eq!(
        rx.keys.next_deadline(),
        Some(rx.now.get() + PendingQueue::<()>::HOLD)
    );
    rx.advance(Duration::from_secs(2));
    rx.keys.expire();
    assert_eq!(rx.keys.held(), 0);
    assert_eq!(rx.keys.next_deadline(), None);
    let w = seal(&tx, MEMBER, audio(6, b"opus"));
    assert_eq!(open(&rx, &w), Err(Refusal::Held));
    assert_eq!(told.get(), 2);
}

#[test]
fn reset_drops_the_keys_but_a_newer_epoch_installs_again() {
    let member = Device::new();
    member.keys.install(epoch_keys(2, 1, &[5; 16])).unwrap();
    member.keys.reset();
    assert_eq!(member.keys.epoch(), None);
    assert_eq!(
        member.keys.seal(MEMBER, &audio(9, b"x")).unwrap_err(),
        Refusal::Refused
    );
    // The epoch it held is never installed again (its counters would restart), a newer
    // one is.
    assert!(member.keys.install(epoch_keys(2, 1, &[5; 16])).is_err());
    member.keys.install(epoch_keys(3, 1, &[6; 16])).unwrap();
    assert_eq!(member.keys.epoch(), Some(3));
}

#[test]
fn restart_drops_the_keys_and_the_floor_so_a_new_groups_epoch_one_installs() {
    let member = Device::new();
    member.keys.install(epoch_keys(2, 1, &[5; 16])).unwrap();
    // A reset keeps the floor: epoch 1 of another group would be refused.
    member.keys.reset();
    assert!(member.keys.install(epoch_keys(1, 1, &[6; 16])).is_err());
    // A restart is for a new group whose epochs begin again at 0 with new keys.
    member.keys.restart();
    assert_eq!(member.keys.epoch(), None);
    member.keys.install(epoch_keys(1, 1, &[6; 16])).unwrap();
    assert_eq!(member.keys.epoch(), Some(1));
}

#[test]
fn restart_is_not_a_clear_a_hung_up_call_stays_closed() {
    let member = Device::new();
    member.keys.install(epoch_keys(2, 1, &[5; 16])).unwrap();
    member.keys.clear();
    member.keys.restart();
    assert!(member.keys.install(epoch_keys(1, 1, &[6; 16])).is_err());
}
