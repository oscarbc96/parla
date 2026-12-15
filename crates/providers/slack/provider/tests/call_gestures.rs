//! The huddle hand and reaction wire shapes (Chime data messages), checked
//! against hand-built protobuf bytes.

use domain::{CallData, CallGesture, CallGestureCodec};
use slack::SlackGestureCodec;

const ROOM: &str = "R0000040";
const USER: &str = "U0000002";
const ATT: &str = "00000000-0000-4000-8000-000000000001";
const AWARENESS: &str = "awareness-sync-channel";
const CHANNEL: &str = "data-channel";

fn varint(mut v: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return out;
        }
        out.push(b | 0x80);
    }
}

fn ld(tag: u64, payload: &[u8]) -> Vec<u8> {
    let mut out = varint(tag << 3 | 2);
    out.extend(varint(payload.len() as u64));
    out.extend_from_slice(payload);
    out
}

fn vi(tag: u64, v: u64) -> Vec<u8> {
    let mut out = varint(tag << 3);
    out.extend(varint(v));
    out
}

fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}

fn who() -> Vec<u8> {
    cat(&[ld(1, ROOM.as_bytes()), ld(2, USER.as_bytes())])
}

fn codec() -> SlackGestureCodec {
    SlackGestureCodec::with_clock(ROOM, USER, ATT, || 1_790_000_000_123)
}

fn one(c: Vec<CallData>) -> CallData {
    assert_eq!(c.len(), 1, "{c:?}");
    c.into_iter().next().unwrap()
}

#[test]
fn hello_is_a_state_request_then_the_hand_down_state() {
    let h = codec().hello();
    assert_eq!(h.len(), 2);
    assert_eq!(h[0].topic, AWARENESS);
    assert_eq!(h[0].data, ld(12, &who()));
    assert_eq!(h[1].topic, AWARENESS);
    assert_eq!(h[1].data, ld(11, &who()));
}

#[test]
fn raising_the_hand_sends_a_sticky_emoji_with_the_time() {
    let d = one(codec().encode(&CallGesture::Hand(true)));
    assert_eq!(d.topic, AWARENESS);
    let sticky = cat(&[
        ld(1, b"stickyEmoji"),
        ld(2, b"raised_hand"),
        vi(3, 1_790_000_000_123),
    ]);
    assert_eq!(d.data, ld(11, &cat(&[who(), ld(3, &sticky)])));
}

#[test]
fn later_state_answers_keep_the_time_the_hand_went_up() {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NOW: AtomicU64 = AtomicU64::new(1_000);
    let c =
        SlackGestureCodec::with_clock(ROOM, USER, ATT, || NOW.fetch_add(500, Ordering::Relaxed));
    let first = one(c.encode(&CallGesture::Hand(true)));
    let again = one(c.encode(&CallGesture::Hand(true)));
    assert_eq!(
        first.data, again.data,
        "a repeat state keeps the raise time"
    );
    one(c.encode(&CallGesture::Hand(false)));
    let raised_again = one(c.encode(&CallGesture::Hand(true)));
    assert_ne!(
        first.data, raised_again.data,
        "a new raise takes a new time"
    );
}

#[test]
fn lowering_the_hand_sends_the_state_without_the_sticky_emoji() {
    let d = one(codec().encode(&CallGesture::Hand(false)));
    assert_eq!(d.topic, AWARENESS);
    assert_eq!(d.data, ld(11, &who()));
}

#[test]
fn a_reaction_goes_on_the_data_channel_with_our_attendee_id() {
    let d = one(codec().encode(&CallGesture::Reaction("heart".into())));
    assert_eq!(d.topic, CHANNEL);
    let reaction = cat(&[ld(1, b"heart"), vi(2, 2)]);
    assert_eq!(d.data, cat(&[ld(1, &reaction), ld(4, ATT.as_bytes())]));
}

#[test]
fn asking_for_state_sends_the_hello_request_only() {
    let d = one(codec().encode(&CallGesture::StateWanted));
    assert_eq!((d.topic.as_str(), d.data), (AWARENESS, ld(12, &who())));
}

#[test]
fn decodes_a_raised_and_a_lowered_hand() {
    let sticky = cat(&[ld(1, b"stickyEmoji"), ld(2, b"raised_hand"), vi(3, 5)]);
    let up = ld(11, &cat(&[who(), ld(3, &sticky)]));
    assert_eq!(
        codec().decode(AWARENESS, &up),
        Some(CallGesture::Hand(true))
    );
    assert_eq!(
        codec().decode(AWARENESS, &ld(11, &who())),
        Some(CallGesture::Hand(false))
    );
}

#[test]
fn another_sticky_emoji_is_not_a_raised_hand() {
    let sticky = cat(&[ld(1, b"stickyEmoji"), ld(2, b"wave"), vi(3, 5)]);
    let d = ld(11, &cat(&[who(), ld(3, &sticky)]));
    assert_eq!(
        codec().decode(AWARENESS, &d),
        Some(CallGesture::Hand(false))
    );
}

#[test]
fn decodes_a_state_request_and_a_reaction() {
    assert_eq!(
        codec().decode(AWARENESS, &ld(12, &who())),
        Some(CallGesture::StateWanted)
    );
    let reaction = cat(&[ld(1, b"+1"), vi(2, 2)]);
    let d = cat(&[ld(1, &reaction), ld(4, b"someone")]);
    assert_eq!(
        codec().decode(CHANNEL, &d),
        Some(CallGesture::Reaction("+1".into()))
    );
}

#[test]
fn unknown_fields_are_ignored() {
    let d = cat(&[ld(11, &who()), vi(99, 7)]);
    assert_eq!(
        codec().decode(AWARENESS, &d),
        Some(CallGesture::Hand(false))
    );
}

#[test]
fn garbage_unknown_topics_and_empty_reactions_decode_to_none() {
    let c = codec();
    assert_eq!(c.decode("other-topic", &ld(11, &who())), None);
    assert_eq!(c.decode(AWARENESS, &[]), None);
    assert_eq!(c.decode(AWARENESS, &ld(5, b"x")), None);
    assert_eq!(c.decode(CHANNEL, &ld(1, &ld(1, b""))), None);
    assert_eq!(c.decode(CHANNEL, &ld(1, &ld(1, &[b'a'; 200]))), None);
    let mut seed = 7_u32;
    for len in 0..300 {
        let mut buf = Vec::new();
        for _ in 0..len {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            buf.push((seed >> 24) as u8);
        }
        let _ = c.decode(AWARENESS, &buf);
        let _ = c.decode(CHANNEL, &buf);
    }
    assert_eq!(c.decode(AWARENESS, &[0xff, 0xff, 0xff]), None);
}
