//! Frame encryption on top of the epoch key store: KID layout (design doc section 4.4),
//! authenticated data (4.3), replay window (4.5), epoch transitions and the hold queue (5.5).

use std::time::Duration;

use parla_call_crypto::{
    ClearFields, EpochKeys, HeartbeatFlags, KeyStore, MediaKind, OpenError, PendingQueue,
    ReplayWindow, SFRAME_SUITE, SealError, Stream, kid,
};

const BASE: [u8; 16] = [7; 16];
const OTHER: [u8; 16] = [8; 16];

fn leaves() -> Vec<(u32, Vec<u8>)> {
    vec![
        (0, b"UA".to_vec()),
        (1, b"UB".to_vec()),
        (2, b"UC".to_vec()),
    ]
}

fn keys(epoch: u64, base: &[u8], own: u32) -> EpochKeys {
    EpochKeys::new(SFRAME_SUITE, epoch, base, own, leaves()).expect("epoch keys")
}

fn audio(user: &[u8]) -> ClearFields<'_> {
    ClearFields {
        media_type: MediaKind::Audio,
        key_frame: false,
        timestamp: 1_700_000_000_000.5,
        duration: 20.0,
        sequence: 42,
        video_codec: 0,
        audio_format: "opus",
        audio_channels: 1,
        audio_frames: 960,
        user_id: user,
        heartbeat: HeartbeatFlags::default(),
    }
}

fn video(user: &[u8], key_frame: bool) -> ClearFields<'_> {
    ClearFields {
        media_type: MediaKind::Video,
        key_frame,
        timestamp: 33.0,
        duration: 33.3,
        sequence: 7,
        video_codec: 2,
        audio_format: "",
        audio_channels: 0,
        audio_frames: 0,
        user_id: user,
        heartbeat: HeartbeatFlags::default(),
    }
}

fn store_with(keys: EpochKeys) -> KeyStore {
    let mut store = KeyStore::new();
    store.install(keys, Duration::ZERO).expect("install");
    store
}

const T0: Duration = Duration::ZERO;

#[test]
fn kid_layout_matches_the_rfc_example() {
    // RFC 9605 section 5.2, figure 9: E = 4, S = 6.
    assert_eq!(kid::encode(Stream::Audio, 3, 14, 6).unwrap(), 0x3e);
    assert_eq!(kid::encode(Stream::Audio, 7, 14, 6).unwrap(), 0x7e);
    assert_eq!(kid::encode(Stream::Audio, 20, 14, 6).unwrap(), 0x14e);
    assert_eq!(kid::encode(Stream::Audio, 5, 15, 6).unwrap(), 0x5f);
    assert_eq!(kid::encode(Stream::Screen, 2, 16, 6).unwrap(), 0x820);
    assert_eq!(kid::encode(Stream::Heartbeat, 2, 16, 6).unwrap(), 0xc20);
    assert_eq!(kid::encode(Stream::Audio, 51, 17, 6).unwrap(), 0x331);
    let parts = kid::decode(0xc20, 6).unwrap();
    assert_eq!(
        (parts.stream, parts.leaf, parts.epoch_lsb),
        (Stream::Heartbeat, 2, 0)
    );
    assert_eq!(kid::epoch_lsb(0x14e), 14);
    assert_eq!(kid::EPOCH_BITS, 4);
}

#[test]
fn the_control_stream_is_context_4_and_media_type_64() {
    assert_eq!(Stream::ALL.len(), 5);
    assert_eq!(Stream::ALL[4], Stream::Control);
    assert_eq!(Stream::from_context(4), Some(Stream::Control));
    assert_eq!(Stream::from_context(5), None);
    assert_eq!(kid::encode(Stream::Control, 2, 16, 6).unwrap(), 0x1020);
    let parts = kid::decode(0x1020, 6).unwrap();
    assert_eq!(
        (parts.stream, parts.leaf, parts.epoch_lsb),
        (Stream::Control, 2, 0)
    );
    assert_eq!(MediaKind::from_proto(64), Some(MediaKind::Control));
    assert_eq!(MediaKind::from_proto(5), None, "RTT stays clear");
    assert_eq!(Stream::for_media(MediaKind::Control), Stream::Control);
    let mut control = audio(b"UA");
    control.media_type = MediaKind::Control;
    assert_eq!(control.encode().unwrap()[8], 64, "the AAD media kind");
}

#[test]
fn control_frames_round_trip_and_stay_in_their_stream() {
    let mut alice = keys(3, &BASE, 0);
    let mut bob = store_with(keys(3, &BASE, 1));
    let mut a_control = alice.take_sender(Stream::Control).unwrap();
    let mut control = audio(b"UA");
    control.media_type = MediaKind::Control;
    let frame = a_control.seal(&control, b"pointer").unwrap();
    assert_eq!(bob.open(&control, &frame, T0).unwrap(), b"pointer");
    // The same frame presented as a heartbeat names the wrong stream.
    let frame = a_control.seal(&control, b"pointer").unwrap();
    let mut beat = control;
    beat.media_type = MediaKind::Heartbeat;
    assert_eq!(bob.open(&beat, &frame, T0), Err(OpenError::StreamMismatch));
    // A control key does not seal another stream's media.
    assert!(a_control.seal(&audio(b"UA"), b"x").is_err());
    assert!(
        alice.take_sender(Stream::Control).is_none(),
        "handed out once"
    );
}

#[test]
fn index_bits_hold_the_leaf_count() {
    let cases = [
        (0, 0),
        (1, 0),
        (2, 1),
        (3, 2),
        (4, 2),
        (5, 3),
        (64, 6),
        (65, 7),
        (100, 7),
    ];
    for (count, bits) in cases {
        assert_eq!(kid::index_bits(count), bits, "leaf count {count}");
    }
    assert!(
        kid::encode(Stream::Audio, 4, 0, 2).is_err(),
        "leaf 4 needs 3 bits"
    );
    // A context value beyond the five streams is not ours.
    assert!(kid::decode(5 << 6, 2).is_err());
}

#[test]
fn every_stream_of_every_sender_has_its_own_kid() {
    let mut seen = std::collections::BTreeSet::new();
    for leaf in 0..3 {
        for stream in Stream::ALL {
            assert!(seen.insert(kid::encode(stream, leaf, 9, kid::index_bits(3)).unwrap()));
        }
    }
}

#[test]
fn metadata_is_bounded_and_versioned() {
    let fields = audio(b"UA");
    let encoded = fields.encode().unwrap();
    assert_eq!(&encoded[..8], b"parla-m1");
    assert_eq!(encoded[8], 2, "AUDIO is protobuf value 2");
    assert_eq!(
        encoded.len(),
        8 + 1 + 1 + 8 + 8 + 8 + 1 + 1 + 4 + 4 + 1 + 2 + 4
    );
    let long_user = vec![b'u'; 129];
    let mut bad = audio(&long_user);
    assert!(bad.encode().is_err());
    let format = "x".repeat(33);
    bad = audio(b"UA");
    bad.audio_format = &format;
    assert!(bad.encode().is_err());
    // Fields that only differ in one bit encode differently.
    let mut other = audio(b"UA");
    other.timestamp += 1.0;
    assert_ne!(other.encode().unwrap(), encoded);
}

#[test]
fn round_trip_for_every_media_type() {
    let mut alice = keys(3, &BASE, 0);
    let mut bob = store_with(keys(3, &BASE, 1));
    let mut a_audio = alice.take_sender(Stream::Audio).unwrap();
    let mut a_video = alice.take_sender(Stream::Video).unwrap();
    let mut a_screen = alice.take_sender(Stream::Screen).unwrap();
    let mut a_beat = alice.take_sender(Stream::Heartbeat).unwrap();

    let frame = a_audio.seal(&audio(b"UA"), b"opus frame").unwrap();
    assert_eq!(
        frame.len(),
        b"opus frame".len() + 16 + 1,
        "1-byte header at KID 0, CTR 0"
    );
    assert_eq!(bob.open(&audio(b"UA"), &frame, T0).unwrap(), b"opus frame");

    let frame = a_video.seal(&video(b"UA", true), b"vp9 key frame").unwrap();
    assert_eq!(
        bob.open(&video(b"UA", true), &frame, T0).unwrap(),
        b"vp9 key frame"
    );

    let mut screen = video(b"UA", false);
    screen.media_type = MediaKind::Screen;
    let frame = a_screen.seal(&screen, b"screen").unwrap();
    assert_eq!(bob.open(&screen, &frame, T0).unwrap(), b"screen");

    let mut beat = audio(b"UA");
    beat.media_type = MediaKind::Heartbeat;
    beat.heartbeat = HeartbeatFlags {
        video: true,
        audio: true,
        screen: false,
        speaking: true,
    };
    let frame = a_beat.seal(&beat, b"").unwrap();
    assert_eq!(bob.open(&beat, &frame, T0).unwrap(), b"");
    // The relay flips the speaking flag of the next heartbeat: authentication fails.
    let frame = a_beat.seal(&beat, b"").unwrap();
    beat.heartbeat.speaking = false;
    assert_eq!(bob.open(&beat, &frame, T0), Err(OpenError::Auth));
}

#[test]
fn sender_keys_are_handed_out_once() {
    let mut alice = keys(3, &BASE, 0);
    assert!(alice.take_sender(Stream::Audio).is_some());
    assert!(
        alice.take_sender(Stream::Audio).is_none(),
        "a second key would reuse counters"
    );
    assert!(alice.take_sender(Stream::Video).is_some());
}

#[test]
fn seal_checks_the_clear_fields() {
    let mut alice = keys(3, &BASE, 0);
    let mut a_audio = alice.take_sender(Stream::Audio).unwrap();
    assert_eq!(
        a_audio.seal(&audio(b"UB"), b"x"),
        Err(SealError::WrongSender)
    );
    assert_eq!(
        a_audio.seal(&video(b"UA", false), b"x"),
        Err(SealError::WrongStream)
    );
}

#[test]
fn wrong_key_metadata_or_sender_fails() {
    let mut alice = keys(3, &BASE, 0);
    let mut sender = alice.take_sender(Stream::Audio).unwrap();
    let frame = sender.seal(&audio(b"UA"), b"secret").unwrap();

    let mut wrong_key = store_with(keys(3, &OTHER, 1));
    assert_eq!(
        wrong_key.open(&audio(b"UA"), &frame, T0),
        Err(OpenError::Auth)
    );

    let mut bob = store_with(keys(3, &BASE, 1));
    let mut changed = audio(b"UA");
    changed.sequence += 1;
    assert_eq!(bob.open(&changed, &frame, T0), Err(OpenError::Auth));
    // The relay attributes Alice's frame to Carol: the KID names Alice's leaf.
    assert_eq!(
        bob.open(&audio(b"UC"), &frame, T0),
        Err(OpenError::SenderMismatch)
    );
    // An audio KID on a packet that says video.
    assert_eq!(
        bob.open(&video(b"UA", false), &frame, T0),
        Err(OpenError::StreamMismatch)
    );
    // A frame cut short.
    assert_eq!(
        bob.open(&audio(b"UA"), &frame[..10], T0),
        Err(OpenError::Malformed)
    );
    // Still opens untouched.
    assert_eq!(bob.open(&audio(b"UA"), &frame, T0).unwrap(), b"secret");
}

#[test]
fn own_keys_are_encrypt_only() {
    let mut alice = keys(3, &BASE, 0);
    let mut sender = alice.take_sender(Stream::Audio).unwrap();
    let frame = sender.seal(&audio(b"UA"), b"me").unwrap();
    let mut own = store_with(alice);
    assert_eq!(own.open(&audio(b"UA"), &frame, T0), Err(OpenError::OwnKey));
}

#[test]
fn unknown_leaf_is_refused() {
    let mut bob = store_with(keys(3, &BASE, 1));
    // Leaf 3 is not in the epoch's roster.
    let kid = kid::encode(Stream::Audio, 3, 3, kid::index_bits(4)).unwrap();
    let frame = parla_call_crypto::sframe::hazmat::encrypt(
        SFRAME_SUITE,
        &BASE,
        kid,
        0,
        &audio(b"UD").encode().unwrap(),
        b"x",
    )
    .unwrap();
    assert!(bob.open(&audio(b"UD"), &frame, T0).is_err());
}

#[test]
fn replays_are_dropped() {
    let mut alice = keys(3, &BASE, 0);
    let mut sender = alice.take_sender(Stream::Audio).unwrap();
    let frames: Vec<Vec<u8>> = (0..300)
        .map(|_| sender.seal(&audio(b"UA"), b"f").unwrap())
        .collect();
    let mut bob = store_with(keys(3, &BASE, 1));
    assert!(bob.open(&audio(b"UA"), &frames[10], T0).is_ok());
    assert_eq!(
        bob.open(&audio(b"UA"), &frames[10], T0),
        Err(OpenError::Replayed)
    );
    // Reordered but inside the window.
    assert!(bob.open(&audio(b"UA"), &frames[3], T0).is_ok());
    assert!(bob.open(&audio(b"UA"), &frames[299], T0).is_ok());
    // 299 - 256 = 43: counters at or below 43 are now older than the window.
    assert_eq!(
        bob.open(&audio(b"UA"), &frames[43], T0),
        Err(OpenError::Replayed)
    );
    assert!(bob.open(&audio(b"UA"), &frames[44], T0).is_ok());
}

#[test]
fn a_forged_frame_does_not_move_the_window() {
    let mut alice = keys(3, &BASE, 0);
    let mut sender = alice.take_sender(Stream::Audio).unwrap();
    let first = sender.seal(&audio(b"UA"), b"f").unwrap();
    // A forgery with a huge counter: a well-formed header, a garbage tag.
    let kid = sender.kid();
    let mut forged = parla_call_crypto::sframe::Header { kid, ctr: 1 << 40 }.to_vec();
    forged.extend_from_slice(&[0u8; 32]);
    let mut bob = store_with(keys(3, &BASE, 1));
    assert_eq!(bob.open(&audio(b"UA"), &forged, T0), Err(OpenError::Auth));
    assert!(bob.open(&audio(b"UA"), &first, T0).is_ok());
}

#[test]
fn replay_window_unit() {
    let mut w = ReplayWindow::default();
    assert!(w.check(5));
    w.accept(5);
    assert!(!w.check(5));
    assert!(w.check(4));
    assert!(w.check(1000));
    w.accept(1000);
    assert!(!w.check(1000 - 256));
    assert!(w.check(1000 - 255));
    assert!(!w.check(5));
    assert_eq!(ReplayWindow::SIZE, 256);
}

#[test]
fn previous_epoch_decrypts_for_five_seconds() {
    let mut a1 = keys(1, &BASE, 0);
    let mut a2 = keys(2, &OTHER, 0);
    let mut s1 = a1.take_sender(Stream::Audio).unwrap();
    let mut s2 = a2.take_sender(Stream::Audio).unwrap();
    let late: Vec<Vec<u8>> = (0..3)
        .map(|_| s1.seal(&audio(b"UA"), b"old").unwrap())
        .collect();
    let new = s2.seal(&audio(b"UA"), b"new").unwrap();

    let mut bob = KeyStore::new();
    bob.install(keys(1, &BASE, 1), Duration::ZERO).unwrap();
    // A frame of epoch 2 before its commit: no key yet, the caller may hold it.
    assert_eq!(
        bob.open(&audio(b"UA"), &new, Duration::from_secs(9)),
        Err(OpenError::NoKey)
    );
    bob.install(keys(2, &OTHER, 1), Duration::from_secs(10))
        .unwrap();
    assert_eq!(bob.current_epoch(), Some(2));
    assert_eq!(bob.next_deadline(), Some(Duration::from_secs(15)));
    assert_eq!(
        bob.open(&audio(b"UA"), &new, Duration::from_secs(10))
            .unwrap(),
        b"new"
    );
    assert_eq!(
        bob.open(&audio(b"UA"), &late[0], Duration::from_millis(14_999))
            .unwrap(),
        b"old"
    );
    assert_eq!(
        bob.open(&audio(b"UA"), &late[1], Duration::from_secs(15)),
        Err(OpenError::NoKey)
    );
    assert_eq!(bob.next_deadline(), None, "expired keys are gone");

    // Going back an epoch is refused.
    assert!(
        bob.install(keys(1, &BASE, 1), Duration::from_secs(16))
            .is_err()
    );
}

#[test]
fn only_one_previous_epoch_is_kept() {
    let mut a1 = keys(1, &BASE, 0);
    let mut s1 = a1.take_sender(Stream::Audio).unwrap();
    let f1 = s1.seal(&audio(b"UA"), b"one").unwrap();
    let mut bob = KeyStore::new();
    bob.install(keys(1, &BASE, 1), Duration::ZERO).unwrap();
    bob.install(keys(2, &OTHER, 1), Duration::from_secs(1))
        .unwrap();
    bob.install(keys(3, &OTHER, 1), Duration::from_secs(2))
        .unwrap();
    assert_eq!(
        bob.open(&audio(b"UA"), &f1, Duration::from_secs(2)),
        Err(OpenError::NoKey)
    );
}

#[test]
fn an_epoch_with_the_same_low_bits_replaces_the_old_one() {
    let mut a1 = keys(1, &BASE, 0);
    let mut s1 = a1.take_sender(Stream::Audio).unwrap();
    let f1 = s1.seal(&audio(b"UA"), b"one").unwrap();
    let mut bob = KeyStore::new();
    bob.install(keys(1, &BASE, 1), Duration::ZERO).unwrap();
    // Epoch 17 has the same 4 low bits as epoch 1: epoch 1 must go at once (RFC 9605 5.2).
    bob.install(keys(17, &OTHER, 1), Duration::from_secs(1))
        .unwrap();
    assert_eq!(
        bob.open(&audio(b"UA"), &f1, Duration::from_secs(1)),
        Err(OpenError::Auth)
    );
}

#[test]
fn hold_queue_limits() {
    let mut q: PendingQueue<u32> = PendingQueue::new();
    assert_eq!(PendingQueue::<u32>::MAX_PER_SENDER, 64);
    assert_eq!(PendingQueue::<u32>::HOLD, Duration::from_secs(1));
    for i in 0..70 {
        q.push(b"UA", i, 1, Duration::from_millis(u64::from(i)));
    }
    q.push(b"UB", 1000, 1, Duration::from_millis(500));
    assert_eq!(
        q.len(),
        65,
        "64 for UA, oldest dropped first, plus one for UB"
    );
    assert_eq!(q.next_deadline(), Some(Duration::from_millis(6 + 1000)));
    // At 1.010 s the packets pushed before 10 ms are older than the hold time.
    let drained = q.drain(Duration::from_millis(1_010));
    let ua: Vec<u32> = drained
        .iter()
        .filter(|(s, _)| s == b"UA")
        .map(|(_, i)| *i)
        .collect();
    assert_eq!(ua, (11..70).collect::<Vec<_>>());
    assert!(drained.iter().any(|(s, i)| s == b"UB" && *i == 1000));
    assert_eq!(q.len(), 0);
    assert_eq!(q.next_deadline(), None);
}

#[test]
fn hold_queue_bounds_the_number_of_senders() {
    let mut q: PendingQueue<u8> = PendingQueue::new();
    for s in 0..(PendingQueue::<u8>::MAX_SENDERS + 10) {
        q.push(
            format!("U{s}").as_bytes(),
            0,
            1,
            Duration::from_millis(s as u64),
        );
    }
    assert_eq!(q.len(), PendingQueue::<u8>::MAX_SENDERS);
}

/// Finding 14 of the security review: 128 senders x 64 frames x 1 MiB is
/// ~8 GiB; the queue must hold at most [`PendingQueue::MAX_BYTES`] and drop
/// the oldest frames across senders first.
#[test]
fn hold_queue_caps_the_total_bytes_oldest_first() {
    const FRAME: usize = 1024 * 1024;
    let mut q: PendingQueue<Vec<u8>> = PendingQueue::new();
    let mut seq = 0u64;
    let mut most = 0;
    for s in 0..PendingQueue::<Vec<u8>>::MAX_SENDERS {
        let sender = format!("U{s}");
        for _ in 0..PendingQueue::<Vec<u8>>::MAX_PER_SENDER {
            let mut frame = vec![0u8; FRAME];
            frame[..8].copy_from_slice(&seq.to_be_bytes());
            q.push(sender.as_bytes(), frame, FRAME, Duration::from_micros(seq));
            most = most.max(q.held_bytes());
            assert!(
                q.held_bytes() <= PendingQueue::<Vec<u8>>::MAX_BYTES,
                "held {} bytes after {seq} pushes",
                q.held_bytes()
            );
            seq += 1;
        }
    }
    assert_eq!(most, PendingQueue::<Vec<u8>>::MAX_BYTES);
    assert_eq!(q.held_bytes(), PendingQueue::<Vec<u8>>::MAX_BYTES);
    let drained = q.drain(Duration::from_millis(10));
    let seqs: Vec<u64> = drained
        .iter()
        .map(|(_, frame)| u64::from_be_bytes(frame[..8].try_into().unwrap()))
        .collect();
    let held = PendingQueue::<Vec<u8>>::MAX_BYTES / FRAME;
    assert_eq!(seqs, (seq - held as u64..seq).collect::<Vec<_>>());
}

#[test]
fn the_hold_queue_takes_only_plausible_kids() {
    use parla_call_crypto::sframe::Header;

    // The receiver has epoch 1 (three leaves, S = 2).
    let mut store = KeyStore::new();
    store.install(keys(1, &BASE, 0), Duration::ZERO).unwrap();

    // A frame of the next epoch sealed by another member: held.
    let mut bob_epoch = keys(2, &BASE, 1);
    let mut bob = bob_epoch.take_sender(Stream::Audio).unwrap();
    let next = bob.seal(&audio(b"UB"), b"next").unwrap();
    assert!(store.accepts_hold(&next));

    // This device's own leaf is never a frame it receives: not held.
    let mut alice = keys(2, &BASE, 0);
    let mut alice_sender = alice.take_sender(Stream::Audio).unwrap();
    let own = alice_sender.seal(&audio(b"UA"), b"own").unwrap();
    assert!(!store.accepts_hold(&own));

    // A valid KID of a far larger roster cannot be the next epoch's.
    let far = Header {
        kid: kid::encode(Stream::Screen, 0, 2, 20).unwrap(),
        ctr: 0,
    }
    .to_vec();
    assert!(!store.accepts_hold(&far));

    // Not an SFrame header at all.
    assert!(!store.accepts_hold(b""));

    // Before the first epoch arrives nothing can be checked: any header is held.
    let empty = KeyStore::new();
    assert!(empty.accepts_hold(&next));
}

/// Found by the interop test (design doc section 11.3): one commit can add or
/// remove many leaves, so the index width of the epoch a held frame belongs to
/// can be more than one step from this device's. A guest added with another
/// guest to a call of one member joins at epoch 1 with three leaves (S = 2) as
/// leaf 1; the member's last camera frames of epoch 0 (one leaf, S = 0) still
/// arrive. Their KID (video, leaf 0, S = 0) reads as leaf 1 under S = 1, 2 and
/// 3, so the old check took them for this device's own and refused them
/// (counted as forged on the page) instead of holding them.
#[test]
fn the_hold_queue_takes_frames_of_rosters_more_than_one_width_away() {
    use parla_call_crypto::sframe::Header;
    let frame = |stream, leaf, epoch, s| {
        let mut f = Header {
            kid: kid::encode(stream, leaf, epoch, s).unwrap(),
            ctr: 1,
        }
        .to_vec();
        f.extend_from_slice(&[0; 16]);
        f
    };

    // The guest: epoch 1, three leaves, its own leaf 1.
    let mut guest = KeyStore::new();
    guest.install(keys(1, &BASE, 1), Duration::ZERO).unwrap();
    for stream in Stream::ALL {
        assert!(
            guest.accepts_hold(&frame(stream, 0, 0, 0)),
            "the lone member's {stream:?} of epoch 0"
        );
    }

    // A batch of adds: from three leaves (S = 2) to nine (S = 4) in one
    // commit, and a frame of the new epoch from a new leaf before the commit.
    let mut member = KeyStore::new();
    member.install(keys(1, &BASE, 0), Duration::ZERO).unwrap();
    assert!(member.accepts_hold(&frame(Stream::Video, 8, 2, 4)));
    assert!(member.accepts_hold(&frame(Stream::Video, 5, 2, 4)));
    // Still not this device's own leaf at any width.
    assert!(!member.accepts_hold(&frame(Stream::Audio, 0, 2, 4)));
}
