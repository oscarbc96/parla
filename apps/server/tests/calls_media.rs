//! The media relay of calls (spec 8.6): tickets, the
//! relay over WebSocket and WebTransport, the per-packet filter, limits,
//! bitrate caps, the departure rule and the end of access.
//!
//! The first half drives the relay directly (no sockets, a controllable
//! clock), so every limit is exact. The second half runs the whole server
//! with in-process clients over both transports.

use crate::common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use common::convs_people::{SEC, clock};
use common::feat::MEDIA_KEY;
use common::http::{Client, Opts, TestServer};
use futures_util::{SinkExt, StreamExt};
use parla_protocol::{
    CLOSE_MEDIA_ENDED, CLOSE_MEDIA_LIMIT, CLOSE_MEDIA_PACKET, CLOSE_MEDIA_TICKET,
    CLOSE_TOKEN_REVOKED, MediaTransport, StartCallResponse,
};
use parla_server::media::{
    Attached, DEPARTURE_US, OrgCaps, Relay, RelayConfig, TICKET_TTL_US, TicketData, WtConfig,
};
use parla_server::store::ManualClock;
use parla_server_ext::{BoxFuture, MediaJoinRequest, MediaRights, MediaServer, MediaSink};
use protobuf::Message as _;
use serde_json::json;
use tokio_tungstenite::tungstenite::Message as Ws;
use videocall_types::protos::media_packet::media_packet::MediaType;
use videocall_types::protos::media_packet::{HeartbeatMetadata, MediaPacket};
use videocall_types::protos::meeting_packet::MeetingPacket;
use videocall_types::protos::meeting_packet::meeting_packet::MeetingEventType;
use videocall_types::protos::packet_wrapper::PacketWrapper;
use videocall_types::protos::packet_wrapper::packet_wrapper::PacketType;

// ------------------------------------------------------------------ packets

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

fn media_of(mt: MediaType, claim: &str, payload: &[u8], hb_video: Option<bool>) -> Vec<u8> {
    let m = MediaPacket {
        media_type: mt.into(),
        user_id: claim.as_bytes().to_vec(),
        data: payload.to_vec(),
        heartbeat_metadata: hb_video
            .map(|v| HeartbeatMetadata {
                video_enabled: v,
                ..Default::default()
            })
            .into(),
        ..Default::default()
    };
    wrap(PacketType::MEDIA, claim, m.write_to_bytes().unwrap())
}

fn audio(p: &[u8]) -> Vec<u8> {
    media_of(MediaType::AUDIO, "", p, None)
}
fn video(p: &[u8]) -> Vec<u8> {
    media_of(MediaType::VIDEO, "", p, None)
}
fn screen(p: &[u8]) -> Vec<u8> {
    media_of(MediaType::SCREEN, "", p, None)
}
fn heartbeat(video_on: bool) -> Vec<u8> {
    media_of(MediaType::HEARTBEAT, "", b"", Some(video_on))
}

fn parse(b: &[u8]) -> PacketWrapper {
    PacketWrapper::parse_from_bytes(b).expect("a packet of the wire format")
}

fn inner(w: &PacketWrapper) -> MediaPacket {
    MediaPacket::parse_from_bytes(&w.data).expect("a media packet")
}

fn is(w: &PacketWrapper, ty: PacketType) -> bool {
    w.packet_type.enum_value() == Ok(ty)
}

fn meeting_event(w: &PacketWrapper) -> Option<(MeetingEventType, String)> {
    if !is(w, PacketType::MEETING) {
        return None;
    }
    let m = MeetingPacket::parse_from_bytes(&w.data).ok()?;
    Some((
        m.event_type.enum_value().ok()?,
        String::from_utf8_lossy(&m.target_user_id).into_owned(),
    ))
}

// ----------------------------------------------------- the relay, no sockets

const ORG: &str = "org_a";
const ROOM: &str = "call_1";

fn relay_with(f: impl FnOnce(&mut RelayConfig)) -> (Arc<Relay>, Arc<ManualClock>) {
    let clock = clock();
    let mut cfg = RelayConfig::default();
    f(&mut cfg);
    (Relay::new(cfg, clock.clone()), clock)
}

fn request<'a>(
    org: &'a str,
    room: &'a str,
    user: &'a str,
    device: &'a str,
) -> MediaJoinRequest<'a> {
    MediaJoinRequest {
        org,
        room,
        user,
        device,
        base: "http://127.0.0.1:1",
        rights: MediaRights {
            publish: true,
            screen: true,
            audience: false,
        },
    }
}

fn ticket(r: &Relay, org: &str, room: &str, user: &str, device: &str) -> String {
    r.issue(&request(org, room, user, device)).unwrap().0
}

/// A session of `user` on `device`, opened through a real ticket.
fn open(r: &Relay, org: &str, room: &str, user: &str, device: &str) -> Result<Attached, u16> {
    let t = r.redeem(&ticket(r, org, room, user, device)).unwrap();
    r.open_session(&t)
}

fn open_ok(r: &Relay, user: &str) -> Attached {
    open(r, ORG, ROOM, user, &format!("dev_{user}")).expect("a session")
}

/// What is queued for a session now.
fn queued(a: &mut Attached) -> Vec<PacketWrapper> {
    let mut out = vec![];
    while let Ok(b) = a.packets.try_recv() {
        out.push(parse(&b));
    }
    out
}

fn media_only(v: Vec<PacketWrapper>) -> Vec<PacketWrapper> {
    v.into_iter().filter(|w| is(w, PacketType::MEDIA)).collect()
}

#[derive(Default)]
struct Rec {
    left: Mutex<Vec<(String, String, String)>>,
    empty: Mutex<Vec<(String, String)>>,
    participant: AtomicBool,
}

impl MediaSink for Rec {
    fn media_left(&self, org: &str, room: &str, user: &str) {
        self.left
            .lock()
            .unwrap()
            .push((org.into(), room.into(), user.into()));
    }
    fn media_empty(&self, org: &str, room: &str) {
        self.empty.lock().unwrap().push((org.into(), room.into()));
    }
    fn is_participant<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> BoxFuture<'a, bool> {
        let yes = self.participant.load(Ordering::SeqCst);
        Box::pin(async move { yes })
    }
}

#[test]
fn a_ticket_is_single_use_bound_and_lives_sixty_seconds() {
    let (r, clock) = relay_with(|_| {});
    let t = ticket(&r, ORG, ROOM, "u_alice", "dev_1");
    assert!(t.len() >= 40, "opaque and random: {t}");
    assert_ne!(
        t,
        ticket(&r, ORG, ROOM, "u_alice", "dev_1"),
        "never the same twice"
    );
    let data = r.redeem(&t).expect("spent once");
    assert_eq!(
        data,
        TicketData {
            org: ORG.into(),
            room: ROOM.into(),
            user: "u_alice".into(),
            device: "dev_1".into(),
            rights: MediaRights {
                publish: true,
                screen: true,
                audience: false,
            },
            expires_us: data.expires_us,
        }
    );
    assert_eq!(data.expires_us, clock.now_us_for_test() + TICKET_TTL_US);
    assert!(r.redeem(&t).is_none(), "a second use is refused");
    assert!(r.redeem("not-a-ticket").is_none());

    // Sixty seconds, by the controllable clock.
    let t = ticket(&r, ORG, ROOM, "u_bob", "dev_2");
    clock.advance(TICKET_TTL_US - SEC);
    let t2 = ticket(&r, ORG, ROOM, "u_bob", "dev_2");
    assert!(
        r.redeem(&t2).is_some(),
        "still alive after 59 seconds of another"
    );
    clock.advance(SEC);
    assert!(r.redeem(&t).is_none(), "expired at sixty seconds");
    let s = r.stats();
    assert_eq!((s.tickets_issued, s.tickets_spent), (4, 2));
}

trait Now {
    fn now_us_for_test(&self) -> u64;
}
impl Now for ManualClock {
    fn now_us_for_test(&self) -> u64 {
        parla_server::store::Clock::now_us(self)
    }
}

#[test]
fn packets_reach_only_the_other_sessions_of_the_same_call() {
    let (r, _) = relay_with(|_| {});
    let mut a = open_ok(&r, "u_alice");
    let mut b = open_ok(&r, "u_bob");
    // Another call of the same organisation, and the same call name in
    // another organisation.
    let mut other_call = open(&r, ORG, "call_2", "u_carol", "dev_c").unwrap();
    let mut other_org = open(&r, "org_b", ROOM, "u_dave", "dev_d").unwrap();
    let _ = (
        queued(&mut a),
        queued(&mut b),
        queued(&mut other_call),
        queued(&mut other_org),
    );

    assert_eq!(r.ingest(ORG, ROOM, a.session, &audio(b"hello")), None);
    let got = media_only(queued(&mut b));
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].user_id, b"u_alice", "stamped by the server");
    assert_eq!(got[0].session_id, a.session);
    assert_eq!(inner(&got[0]).data, b"hello");
    assert!(
        media_only(queued(&mut a)).is_empty(),
        "never echoed to the sender"
    );
    assert!(
        media_only(queued(&mut other_call)).is_empty(),
        "another call hears nothing"
    );
    assert!(
        media_only(queued(&mut other_org)).is_empty(),
        "another organisation hears nothing"
    );

    // A session cannot speak into a room it is not in.
    assert_eq!(r.ingest(ORG, "call_2", a.session, &audio(b"x")), None);
    assert!(media_only(queued(&mut other_call)).is_empty());
    assert_eq!(r.room_members(ORG, ROOM), vec!["u_alice", "u_bob"]);
    assert_eq!(r.room_members(ORG, "call_2"), vec!["u_carol"]);
}

#[test]
fn a_new_session_learns_its_id_and_who_is_in_the_call() {
    let (r, _) = relay_with(|_| {});
    let mut a = open_ok(&r, "u_alice");
    let first = queued(&mut a);
    assert!(is(&first[0], PacketType::SESSION_ASSIGNED));
    assert_eq!(first[0].session_id, a.session);
    let mut b = open_ok(&r, "u_bob");
    let for_b: Vec<_> = queued(&mut b).iter().filter_map(meeting_event).collect();
    assert!(for_b.contains(&(MeetingEventType::PARTICIPANT_JOINED, "u_alice".into())));
    let for_a: Vec<_> = queued(&mut a).iter().filter_map(meeting_event).collect();
    assert_eq!(
        for_a,
        vec![(MeetingEventType::PARTICIPANT_JOINED, "u_bob".into())]
    );
}

#[test]
fn the_filter_drops_what_a_client_may_not_send() {
    let (r, _) = relay_with(|_| {});
    let mut a = open_ok(&r, "u_alice");
    let mut b = open_ok(&r, "u_bob");
    let _ = (queued(&mut a), queued(&mut b));
    let forged = [
        // Another person's name on the wrapper, and inside the media packet.
        media_of(MediaType::AUDIO, "u_bob", b"spoof", None),
        wrap(
            PacketType::MEDIA,
            "u_alice",
            MediaPacket {
                media_type: MediaType::VIDEO.into(),
                user_id: b"u_bob".to_vec(),
                ..Default::default()
            }
            .write_to_bytes()
            .unwrap(),
        ),
        // Only the server sends these; key exchange is never relayed.
        wrap(PacketType::CONGESTION, "", vec![1]),
        wrap(PacketType::SESSION_ASSIGNED, "", vec![]),
        wrap(PacketType::MEETING, "", vec![1]),
        wrap(PacketType::RSA_PUB_KEY, "", vec![1]),
        wrap(PacketType::AES_KEY, "", vec![1]),
        // Not the wire format at all.
        vec![0xff; 10],
        wrap(PacketType::MEDIA, "", vec![0xff, 0xff]),
    ];
    for p in &forged {
        assert_eq!(
            r.ingest(ORG, ROOM, a.session, p),
            None,
            "dropped, not fatal"
        );
    }
    // Ordered per sender: had any been forwarded, it would come first.
    assert_eq!(r.ingest(ORG, ROOM, a.session, &audio(b"ok")), None);
    let got = media_only(queued(&mut b));
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(inner(&got[0]).data, b"ok");
    let s = r.stats();
    assert_eq!(s.spoofed, 2);
    assert!(s.dropped >= forged.len() as u64);
}

#[test]
fn an_oversized_packet_ends_the_session_and_unknown_types_do_not() {
    let (r, _) = relay_with(|c| c.max_packet_bytes = 2048);
    let a = open_ok(&r, "u_alice");
    assert_eq!(
        r.ingest(ORG, ROOM, a.session, &vec![0u8; 2049]),
        Some(CLOSE_MEDIA_PACKET)
    );
    assert_eq!(
        r.ingest(ORG, ROOM, a.session, &audio(&vec![1u8; 1500])),
        None
    );
}

#[test]
fn round_trip_probes_are_answered_by_the_server_and_not_forwarded() {
    let (r, _) = relay_with(|_| {});
    let mut a = open_ok(&r, "u_alice");
    let mut b = open_ok(&r, "u_bob");
    let _ = (queued(&mut a), queued(&mut b));
    r.ingest(
        ORG,
        ROOM,
        a.session,
        &media_of(MediaType::RTT, "", b"t0", None),
    );
    let echo = media_only(queued(&mut a));
    assert_eq!(echo.len(), 1);
    assert_eq!(inner(&echo[0]).data, b"t0");
    assert!(queued(&mut b).is_empty());
}

#[test]
fn keyframe_requests_are_aimed_and_limited_to_two_a_second() {
    let (r, clock) = relay_with(|_| {});
    let mut a = open_ok(&r, "u_alice");
    let mut b = open_ok(&r, "u_bob");
    let mut c = open_ok(&r, "u_carol");
    let _ = (queued(&mut a), queued(&mut b), queued(&mut c));
    // The wrapper is the requester's; the packet names who is asked.
    let ask = wrap(
        PacketType::MEDIA,
        "",
        MediaPacket {
            media_type: MediaType::KEYFRAME_REQUEST.into(),
            user_id: b"u_bob".to_vec(),
            ..Default::default()
        }
        .write_to_bytes()
        .unwrap(),
    );
    for _ in 0..5 {
        r.ingest(ORG, ROOM, a.session, &ask);
    }
    assert_eq!(
        media_only(queued(&mut b)).len(),
        2,
        "two in the first second"
    );
    assert!(
        media_only(queued(&mut c)).is_empty(),
        "only the sender asked for hears it"
    );
    clock.advance(SEC + 1);
    r.ingest(ORG, ROOM, a.session, &ask);
    assert_eq!(media_only(queued(&mut b)).len(), 1);
    assert!(r.stats().over_rate >= 3);
}

#[test]
fn rights_decide_who_may_publish_or_share_a_screen() {
    let (r, _) = relay_with(|_| {});
    let viewer = {
        let mut req = request(ORG, ROOM, "u_view", "dev_v");
        req.rights = MediaRights {
            publish: false,
            screen: false,
            audience: false,
        };
        r.redeem(&r.issue(&req).unwrap().0).unwrap()
    };
    let mut v = r.open_session(&viewer).unwrap();
    let mut a = open_ok(&r, "u_alice");
    let _ = (queued(&mut v), queued(&mut a));
    for p in [audio(b"x"), video(b"x"), screen(b"x")] {
        r.ingest(ORG, ROOM, v.session, &p);
    }
    assert!(
        media_only(queued(&mut a)).is_empty(),
        "a viewer sends nothing"
    );
    // A viewer still receives.
    r.ingest(ORG, ROOM, a.session, &audio(b"hi"));
    assert_eq!(media_only(queued(&mut v)).len(), 1);
    // Publishing without the screen right.
    let no_screen = {
        let mut req = request(ORG, ROOM, "u_ns", "dev_n");
        req.rights = MediaRights {
            publish: true,
            screen: false,
            audience: false,
        };
        r.redeem(&r.issue(&req).unwrap().0).unwrap()
    };
    let n = r.open_session(&no_screen).unwrap();
    let _ = queued(&mut a);
    r.ingest(ORG, ROOM, n.session, &screen(b"x"));
    r.ingest(ORG, ROOM, n.session, &video(b"y"));
    let got = media_only(queued(&mut a));
    assert_eq!(got.len(), 1);
    assert_eq!(inner(&got[0]).data, b"y");
}

#[test]
fn the_call_takes_at_most_the_configured_people_and_sessions() {
    let (r, _) = relay_with(|c| c.max_people = 2);
    let _a = open_ok(&r, "u_alice");
    let _b = open_ok(&r, "u_bob");
    assert_eq!(
        open(&r, ORG, ROOM, "u_carol", "dev_c").err(),
        Some(CLOSE_MEDIA_LIMIT)
    );
    // A person already in the call is not a new person.
    assert!(open(&r, ORG, ROOM, "u_alice", "dev_a2").is_ok());
    // Another call is not affected.
    assert!(open(&r, ORG, "call_2", "u_carol", "dev_c").is_ok());

    // Three devices of one person, never a fourth.
    let (r, _) = relay_with(|_| {});
    for d in ["d1", "d2", "d3"] {
        open(&r, ORG, ROOM, "u_alice", d).unwrap();
    }
    assert_eq!(
        open(&r, ORG, ROOM, "u_alice", "d4").err(),
        Some(CLOSE_MEDIA_LIMIT)
    );
    // The same device again replaces its earlier session.
    let mut old = open(&r, ORG, ROOM, "u_bob", "phone").unwrap();
    let new = open(&r, ORG, ROOM, "u_bob", "phone").unwrap();
    assert_ne!(old.session, new.session);
    assert_eq!(*old.close.borrow(), Some(CLOSE_MEDIA_ENDED));
    let _ = queued(&mut old);
    assert_eq!(r.stats().sessions, 4);
}

#[test]
fn the_limits_are_clamped_to_the_hard_caps() {
    let (r, _) = relay_with(|c| {
        c.max_people = 5000;
        c.max_video = 99;
        c.max_screen = 99;
        c.max_bitrate_kbps = 99_999;
        c.max_packet_bytes = usize::MAX;
        c.max_sessions_per_person = 9;
    });
    let c = r.config();
    assert_eq!(
        (
            c.max_people,
            c.max_video,
            c.max_screen,
            c.max_bitrate_kbps,
            c.max_packet_bytes,
            c.max_sessions_per_person
        ),
        (100, 16, 4, 8_000, 4 * 1024 * 1024, 3)
    );
    let d = RelayConfig::default();
    assert_eq!(
        (
            d.max_people,
            d.max_video,
            d.max_screen,
            d.max_bitrate_kbps,
            d.max_packet_bytes,
            d.queue
        ),
        (50, 9, 2, 2_500, 1024 * 1024, 64)
    );
}

#[test]
fn video_senders_and_screens_are_limited_per_call() {
    let (r, _) = relay_with(|c| {
        c.max_video = 2;
        c.max_screen = 1;
    });
    let mut s: Vec<Attached> = ["u_a", "u_b", "u_c"]
        .iter()
        .map(|u| open_ok(&r, u))
        .collect();
    let mut listener = open_ok(&r, "u_l");
    let _ = queued(&mut listener);
    for a in &s {
        r.ingest(ORG, ROOM, a.session, &video(b"v"));
    }
    let heard = media_only(queued(&mut listener));
    assert_eq!(heard.len(), 2, "the third camera is not forwarded");
    assert_eq!(
        heard.iter().map(|w| w.user_id.clone()).collect::<Vec<_>>(),
        vec![b"u_a".to_vec(), b"u_b".to_vec()]
    );
    // Those who send keep sending; audio is not limited by cameras.
    r.ingest(ORG, ROOM, s[0].session, &video(b"v2"));
    r.ingest(ORG, ROOM, s[2].session, &audio(b"a"));
    assert_eq!(media_only(queued(&mut listener)).len(), 2);
    // A camera that turns off (the heartbeat says so) frees its place.
    r.ingest(ORG, ROOM, s[1].session, &heartbeat(false));
    let _ = queued(&mut listener);
    r.ingest(ORG, ROOM, s[2].session, &video(b"v3"));
    assert_eq!(media_only(queued(&mut listener)).len(), 1);
    // Screens: one at a time.
    r.ingest(ORG, ROOM, s[0].session, &screen(b"s"));
    r.ingest(ORG, ROOM, s[1].session, &screen(b"s"));
    let heard = media_only(queued(&mut listener));
    assert_eq!(heard.len(), 1);
    assert_eq!(heard[0].user_id, b"u_a");
    assert!(r.stats().over_cap >= 2);
    for a in &mut s {
        let _ = queued(a);
    }
}

#[test]
fn a_sender_over_its_bitrate_has_the_excess_dropped() {
    // 100 kbit/s is 12,500 bytes a second, with a second's burst.
    let (r, clock) = relay_with(|c| c.max_bitrate_kbps = 100);
    let a = open_ok(&r, "u_alice");
    let mut b = open_ok(&r, "u_bob");
    let _ = queued(&mut b);
    let chunk = video(&vec![7u8; 4000]);
    for _ in 0..10 {
        r.ingest(ORG, ROOM, a.session, &chunk);
    }
    let got = media_only(queued(&mut b)).len();
    assert_eq!(got, 3, "12,500 bytes pass, the rest is dropped");
    assert_eq!(r.stats().over_rate, 7);
    // The bucket refills with time.
    clock.advance(SEC);
    r.ingest(ORG, ROOM, a.session, &chunk);
    assert_eq!(media_only(queued(&mut b)).len(), 1);
}

#[test]
fn caps_per_call_and_per_organisation_drop_video_before_audio() {
    let (r, clock) = relay_with(|c| {
        c.call_bitrate_kbps = Some(100);
        c.org_bitrate_kbps = Some(10_000);
    });
    let a = open_ok(&r, "u_alice");
    let mut a2 = open_ok(&r, "u_ann");
    let mut b = open_ok(&r, "u_bob");
    let _ = (queued(&mut b), queued(&mut a2));
    let v = video(&vec![7u8; 4000]);
    let mut sent_ok = 0;
    for i in 0..10 {
        // Two senders share the call's cap.
        let from = if i % 2 == 0 { a.session } else { a2.session };
        r.ingest(ORG, ROOM, from, &v);
        sent_ok += 1;
    }
    let video_got = media_only(queued(&mut b)).len();
    assert!(
        video_got < sent_ok,
        "the call's cap dropped video: {video_got}"
    );
    assert!(video_got >= 2);
    // The call is at its cap: audio still gets through.
    r.ingest(ORG, ROOM, a.session, &audio(&[1u8; 200]));
    let got = media_only(queued(&mut b));
    assert_eq!(got.len(), 1);
    assert!(is(&got[0], PacketType::MEDIA));
    assert!(r.stats().over_cap >= 1);
    clock.advance(SEC);

    // The organisation's cap spans its calls; other organisations are free.
    let (r, _) = relay_with(|_| {});
    r.set_org_caps(
        ORG,
        OrgCaps {
            call_kbps: None,
            org_kbps: Some(100),
        },
    );
    let s1 = open(&r, ORG, "call_1", "u_a", "d_a").unwrap();
    let s2 = open(&r, ORG, "call_2", "u_c", "d_c").unwrap();
    let mut l1 = open(&r, ORG, "call_1", "u_b", "d_b").unwrap();
    let mut l2 = open(&r, ORG, "call_2", "u_d", "d_d").unwrap();
    let free = open(&r, "org_b", "call_1", "u_e", "d_e").unwrap();
    let mut lf = open(&r, "org_b", "call_1", "u_f", "d_f").unwrap();
    let _ = (queued(&mut l1), queued(&mut l2), queued(&mut lf));
    for _ in 0..4 {
        r.ingest(ORG, "call_1", s1.session, &v);
        r.ingest(ORG, "call_2", s2.session, &v);
        r.ingest("org_b", "call_1", free.session, &v);
    }
    let total = media_only(queued(&mut l1)).len() + media_only(queued(&mut l2)).len();
    assert!(
        (1..=3).contains(&total),
        "12,500 bytes shared by two calls: {total}"
    );
    assert_eq!(
        media_only(queued(&mut lf)).len(),
        4,
        "another organisation is not capped"
    );
}

#[test]
fn a_slow_receiver_loses_packets_and_its_queue_never_grows() {
    let (r, clock) = relay_with(|c| {
        c.queue = 8;
        c.max_bitrate_kbps = 8_000;
    });
    let mut a = open_ok(&r, "u_alice");
    let mut slow = open_ok(&r, "u_slow");
    let mut fast = open_ok(&r, "u_fast");
    let _ = (queued(&mut a), queued(&mut fast));
    for i in 0..200u32 {
        r.ingest(ORG, ROOM, a.session, &audio(&i.to_be_bytes()));
        // The fast receiver keeps up.
        let _ = queued(&mut fast);
    }
    let held = slow.packets.len();
    assert!(held <= 8, "the queue holds {held}, the cap is 8");
    let s = r.stats();
    assert!(s.queue_drops >= 190, "the rest was dropped: {s:?}");
    // Nothing of the slow receiver slowed the others: they got everything.
    r.ingest(ORG, ROOM, a.session, &audio(b"last"));
    assert_eq!(media_only(queued(&mut fast)).len(), 1);
    // After five drops in a second the sender is told: its rate control
    // steps down. At most once a second.
    let told: Vec<_> = queued(&mut a)
        .into_iter()
        .filter(|w| is(w, PacketType::CONGESTION))
        .collect();
    assert_eq!(told.len(), 1, "once for the whole second");
    assert_eq!(told[0].user_id, b"u_slow");
    assert_eq!(told[0].session_id, a.session);
    clock.advance(SEC + 1);
    for i in 0..10u32 {
        r.ingest(ORG, ROOM, a.session, &audio(&i.to_be_bytes()));
    }
    let again = queued(&mut a)
        .into_iter()
        .filter(|w| is(w, PacketType::CONGESTION))
        .count();
    assert_eq!(again, 1);
    // What the slow receiver gets are whole, ordered packets from the start.
    let first = media_only(queued(&mut slow));
    assert!(first.len() <= 8);
    let seq: Vec<u32> = first
        .iter()
        .map(|w| u32::from_be_bytes(inner(w).data[..4].try_into().unwrap()))
        .collect();
    assert!(seq.windows(2).all(|w| w[0] < w[1]), "{seq:?}");
}

#[tokio::test]
async fn a_person_whose_sessions_end_leaves_the_call_after_twenty_seconds() {
    let (r, clock) = relay_with(|_| {});
    let sink = Arc::new(Rec::default());
    r.attach(sink.clone());
    r.start();
    let mut a = open_ok(&r, "u_alice");
    let mut b = open_ok(&r, "u_bob");
    let _ = (queued(&mut a), queued(&mut b));
    assert_eq!(
        r.pending_departures(),
        0,
        "nothing is armed while everyone is connected"
    );

    r.detach(ORG, ROOM, a.session);
    assert_eq!(r.pending_departures(), 1);
    assert_eq!(
        r.room_members(ORG, ROOM),
        vec!["u_alice", "u_bob"],
        "still in the call"
    );
    clock.advance(DEPARTURE_US - SEC);
    r.wake();
    tokio::task::yield_now().await;
    assert!(
        sink.left.lock().unwrap().is_empty(),
        "not yet at nineteen seconds"
    );

    // Coming back in time cancels the departure.
    let mut back = open(&r, ORG, ROOM, "u_alice", "dev_u_alice").unwrap();
    assert_eq!(r.pending_departures(), 0);
    let _ = (queued(&mut back), queued(&mut b));
    clock.advance(60 * SEC);
    r.wake();
    tokio::task::yield_now().await;
    assert!(sink.left.lock().unwrap().is_empty());

    // Gone for twenty seconds: reported, once, to the signalling side.
    r.detach(ORG, ROOM, back.session);
    clock.advance(DEPARTURE_US);
    r.wake();
    eventually(|| !sink.left.lock().unwrap().is_empty()).await;
    assert_eq!(
        *sink.left.lock().unwrap(),
        vec![(ORG.to_owned(), ROOM.to_owned(), "u_alice".to_owned())]
    );
    assert!(sink.empty.lock().unwrap().is_empty(), "bob is still here");
    assert_eq!(r.pending_departures(), 0);
    let told: Vec<_> = queued(&mut b).iter().filter_map(meeting_event).collect();
    assert!(
        told.contains(&(MeetingEventType::PARTICIPANT_LEFT, "u_alice".into())),
        "{told:?}"
    );

    // The last one gone: the room is empty.
    r.detach(ORG, ROOM, b.session);
    clock.advance(DEPARTURE_US);
    r.wake();
    eventually(|| !sink.empty.lock().unwrap().is_empty()).await;
    assert_eq!(
        *sink.empty.lock().unwrap(),
        vec![(ORG.to_owned(), ROOM.to_owned())]
    );
    assert_eq!(r.stats().rooms, 0, "an empty room is forgotten");
}

#[tokio::test]
async fn nothing_fires_until_the_clock_reaches_the_deadline() {
    let (r, clock) = relay_with(|_| {});
    let sink = Arc::new(Rec::default());
    r.attach(sink.clone());
    r.start();
    let a = open_ok(&r, "u_alice");
    r.detach(ORG, ROOM, a.session);
    // Waking with a clock that stands still does not fire, and does not spin.
    for _ in 0..5 {
        r.wake();
        tokio::task::yield_now().await;
    }
    assert!(sink.left.lock().unwrap().is_empty());
    assert_eq!(r.pending_departures(), 1);
    clock.advance(DEPARTURE_US);
    r.wake();
    eventually(|| !sink.left.lock().unwrap().is_empty()).await;
}

async fn eventually(mut f: impl FnMut() -> bool) {
    for _ in 0..500 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the condition never held");
}

#[test]
fn removing_a_person_or_ending_a_room_cuts_the_sessions_at_once() {
    let (r, _) = relay_with(|_| {});
    let sink = Arc::new(Rec::default());
    r.attach(sink.clone());
    let mut a = open_ok(&r, "u_alice");
    let mut a_phone = open(&r, ORG, ROOM, "u_alice", "phone").unwrap();
    let mut b = open_ok(&r, "u_bob");
    let _ = (queued(&mut a), queued(&mut b), queued(&mut a_phone));
    r.remove(ORG, ROOM, "u_alice");
    assert_eq!(*a.close.borrow(), Some(CLOSE_MEDIA_ENDED));
    assert_eq!(*a_phone.close.borrow(), Some(CLOSE_MEDIA_ENDED));
    assert_eq!(r.room_members(ORG, ROOM), vec!["u_bob"]);
    assert_eq!(r.pending_departures(), 0, "removed is not a departure");
    let told: Vec<_> = queued(&mut b).iter().filter_map(meeting_event).collect();
    assert_eq!(
        told,
        vec![(MeetingEventType::PARTICIPANT_LEFT, "u_alice".into())]
    );
    assert!(
        sink.left.lock().unwrap().is_empty(),
        "the server did it, it knows"
    );
    // Packets of a cut session go nowhere.
    assert_eq!(r.ingest(ORG, ROOM, a.session, &audio(b"x")), None);
    assert!(media_only(queued(&mut b)).is_empty());

    // A person whose access ended entirely leaves every call they were in.
    let mut c1 = open(&r, ORG, "call_x", "u_carol", "d1").unwrap();
    let mut c2 = open(&r, ORG, "call_y", "u_carol", "d2").unwrap();
    r.remove_user(ORG, "u_carol");
    assert_eq!(*c1.close.borrow(), Some(CLOSE_TOKEN_REVOKED));
    assert_eq!(*c2.close.borrow(), Some(CLOSE_TOKEN_REVOKED));
    let mut left = sink.left.lock().unwrap().clone();
    left.sort();
    assert_eq!(
        left,
        vec![
            (ORG.to_owned(), "call_x".to_owned(), "u_carol".to_owned()),
            (ORG.to_owned(), "call_y".to_owned(), "u_carol".to_owned()),
        ]
    );
    let _ = (queued(&mut c1), queued(&mut c2));

    // A device whose session ended loses its media; the person has the
    // twenty seconds if they have no other.
    let d1 = open(&r, ORG, "call_z", "u_dan", "tok_1").unwrap();
    let d2 = open(&r, ORG, "call_z", "u_dan", "tok_2").unwrap();
    r.remove_device(ORG, "tok_1");
    assert_eq!(*d1.close.borrow(), Some(CLOSE_TOKEN_REVOKED));
    assert_eq!(*d2.close.borrow(), None);
    assert_eq!(r.pending_departures(), 0);
    r.remove_device(ORG, "tok_2");
    assert_eq!(r.pending_departures(), 1);

    // Ending the room tells everyone and closes everything.
    let mut e1 = open(&r, ORG, "call_e", "u_eve", "d1").unwrap();
    let e2 = open(&r, ORG, "call_e", "u_fay", "d2").unwrap();
    let _ = queued(&mut e1);
    r.end(ORG, "call_e");
    assert_eq!(*e1.close.borrow(), Some(CLOSE_MEDIA_ENDED));
    assert_eq!(*e2.close.borrow(), Some(CLOSE_MEDIA_ENDED));
    let told: Vec<_> = queued(&mut e1).iter().filter_map(meeting_event).collect();
    assert!(
        told.iter()
            .any(|(e, _)| *e == MeetingEventType::MEETING_ENDED),
        "{told:?}"
    );
    assert!(r.room_members(ORG, "call_e").is_empty());
}

#[test]
fn the_relay_has_no_polling_and_one_armed_deadline() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dirs = [
        root.join("src/media"),
        root.join("../../crates/server/media/src"),
    ];
    let mut sleeps = 0;
    for dir in dirs {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let text = std::fs::read_to_string(&p).unwrap();
            for banned in ["interval(", "Interval", "spin_loop", "yield_now"] {
                assert!(!text.contains(banned), "{} uses {banned}", p.display());
            }
            sleeps += text.matches("sleep(").count();
        }
    }
    assert_eq!(sleeps, 1, "the departure deadline is the only sleep");
}

// ------------------------------------------------------ the whole server

struct Certs {
    _dir: tempfile::TempDir,
    der: rustls::pki_types::CertificateDer<'static>,
    cert_file: std::path::PathBuf,
    key_file: std::path::PathBuf,
}

/// A self-signed certificate made now; the key never leaves the temporary
/// directory.
fn certs() -> Certs {
    let rcgen::CertifiedKey { cert, signing_key } =
        rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (cert_file, key_file) = (dir.path().join("cert.pem"), dir.path().join("key.pem"));
    std::fs::write(&cert_file, cert.pem()).unwrap();
    std::fs::write(&key_file, signing_key.serialize_pem()).unwrap();
    Certs {
        der: cert.der().clone(),
        cert_file,
        key_file,
        _dir: dir,
    }
}

fn opts(certs: Option<&Certs>, f: impl FnOnce(&mut RelayConfig) + Send + 'static) -> Opts {
    let wt = certs.map(|c| WtConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        cert_file: c.cert_file.clone(),
        key_file: c.key_file.clone(),
        url: String::new(),
    });
    Opts {
        tweak: Box::new(move |cfg| {
            let mut rc = RelayConfig {
                webtransport: wt,
                ..RelayConfig::default()
            };
            f(&mut rc);
            cfg.relay = Some(rc);
        }),
        ..Opts::default()
    }
}

enum Conn {
    Ws(
        Box<
            tokio_tungstenite::WebSocketStream<
                tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
            >,
        >,
    ),
    Wt(Box<web_transport_quinn::Session>),
}

/// An in-process client of the relay over either transport.
struct Link {
    conn: Conn,
    code: Option<u16>,
}

fn pick<'a>(j: &'a StartCallResponse, kind: &str) -> &'a MediaTransport {
    j.join
        .transports
        .iter()
        .find(|t| t.kind == kind)
        .unwrap_or_else(|| panic!("no {kind} transport in {:?}", j.join.transports))
}

impl Link {
    async fn open(t: &MediaTransport, certs: Option<&Certs>) -> Link {
        Self::open_with(t, certs, &t.ticket).await
    }

    async fn open_with(t: &MediaTransport, certs: Option<&Certs>, ticket: &str) -> Link {
        let conn = if t.kind == "websocket" {
            let (mut ws, _) = tokio_tungstenite::connect_async(&t.url)
                .await
                .expect("connect");
            ws.send(Ws::Text(ticket.to_owned().into())).await.unwrap();
            Conn::Ws(Box::new(ws))
        } else {
            let client = web_transport_quinn::ClientBuilder::new()
                .with_server_certificates(vec![certs.expect("certs").der.clone()])
                .expect("client");
            let session = client
                .connect(url::Url::parse(&t.url).unwrap())
                .await
                .expect("connect");
            let mut s = session.open_uni().await.unwrap();
            s.write_all(ticket.as_bytes()).await.unwrap();
            s.finish().unwrap();
            Conn::Wt(Box::new(session))
        };
        Link { conn, code: None }
    }

    async fn send(&mut self, p: &[u8]) {
        match &mut self.conn {
            Conn::Ws(ws) => {
                let _ = ws.send(Ws::Binary(Bytes::copy_from_slice(p))).await;
            }
            Conn::Wt(s) => {
                if let Ok(mut st) = s.open_uni().await {
                    let _ = st.write_all(p).await;
                    let _ = st.finish();
                }
            }
        }
    }

    /// The next packet; `None` once the connection is closed (see `code`).
    async fn recv(&mut self) -> Option<Vec<u8>> {
        let r = tokio::time::timeout(Duration::from_secs(5), async {
            match &mut self.conn {
                Conn::Ws(ws) => loop {
                    match ws.next().await {
                        Some(Ok(Ws::Binary(b))) => return Some(b.to_vec()),
                        Some(Ok(Ws::Close(f))) => {
                            self.code = f.map(|f| u16::from(f.code));
                            return None;
                        }
                        Some(Ok(_)) => {}
                        Some(Err(_)) | None => return None,
                    }
                },
                Conn::Wt(s) => match s.accept_uni().await {
                    Ok(mut st) => st.read_to_end(usize::MAX).await.ok(),
                    Err(e) => {
                        self.code = wt_code(&e);
                        None
                    }
                },
            }
        })
        .await;
        r.expect("a packet or a close within five seconds")
    }

    /// The next media packet, skipping what the relay itself says.
    async fn media(&mut self) -> (PacketWrapper, MediaPacket) {
        loop {
            let b = self.recv().await.expect("the connection stays open");
            let w = parse(&b);
            if is(&w, PacketType::MEDIA) {
                let m = inner(&w);
                return (w, m);
            }
        }
    }

    /// Reads until the connection closes; the close code.
    async fn closed(&mut self) -> Option<u16> {
        while self.recv().await.is_some() {}
        self.code
    }

    /// Everything the relay says until `pred` holds for a packet.
    async fn until(&mut self, mut pred: impl FnMut(&PacketWrapper) -> bool) -> PacketWrapper {
        loop {
            let w = parse(&self.recv().await.expect("the connection stays open"));
            if pred(&w) {
                return w;
            }
        }
    }
}

fn wt_code(e: &web_transport_quinn::SessionError) -> Option<u16> {
    match e {
        web_transport_quinn::SessionError::WebTransportError(
            web_transport_quinn::WebTransportError::Closed(code, _),
        ) => u16::try_from(*code).ok(),
        _ => None,
    }
}

struct Fixture {
    srv: TestServer,
    alice: Client,
    bob: Client,
    carol: Client,
    call: String,
    joins: Vec<StartCallResponse>,
}

/// Alice starts a call in a conversation of the three; bob and carol join.
async fn fixture_in(srv: TestServer, people: usize) -> Fixture {
    let (alice, bob, carol) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = alice.conversation("general").await;
    let r = alice.call_start(&g.id, &json!({})).await;
    r.expect(201);
    let first: StartCallResponse = r.typed();
    let call = first.call.id.clone();
    let mut joins = vec![first];
    for c in [&bob, &carol].into_iter().take(people - 1) {
        let r = c.call_action(&call, "join").await;
        r.expect(200);
        joins.push(r.typed());
    }
    Fixture {
        srv,
        alice,
        bob,
        carol,
        call,
        joins,
    }
}

async fn fixture(people: usize) -> Fixture {
    fixture_in(TestServer::start_with(opts(None, |_| {})).await, people).await
}

impl Fixture {
    async fn participants(&self) -> Vec<String> {
        let r = self.alice.wget(&format!("/calls/{}", self.call)).await;
        r.expect(200);
        let c: parla_protocol::Call = r.typed();
        if c.ended.is_some() {
            vec![]
        } else {
            c.participants
        }
    }
}

#[tokio::test]
async fn the_join_answer_carries_tickets_and_limits_and_no_token() {
    let f = fixture(2).await;
    let caps = f.alice.bootstrap().await.capabilities;
    assert!(
        caps.contains(&"calls".into()) && caps.contains(&"calls_relay".into()),
        "{caps:?}"
    );
    let j = &f.joins[0];
    assert!(j.join.url.is_empty() && j.join.token.is_empty());
    assert_eq!(
        j.join.transports.len(),
        1,
        "no certificate, no WebTransport"
    );
    let t = pick(j, "websocket");
    assert_eq!(
        t.url,
        format!(
            "ws://{}/v1/media/{}",
            f.srv.base.trim_start_matches("http://"),
            f.call
        )
    );
    assert!(t.ticket.len() >= 40);
    assert_ne!(t.ticket, f.joins[1].join.transports[0].ticket);
    let l = j.join.limits.as_ref().unwrap();
    assert_eq!((l.max_bitrate_kbps, l.video, l.screen), (2500, 9, 2));
    assert!(j.join.expires > f.srv.state.clock.now_us());
    // Joining again gives a fresh ticket.
    let again: StartCallResponse = f.bob.call_action(&f.call, "join").await.typed();
    assert_ne!(
        again.join.transports[0].ticket,
        f.joins[1].join.transports[0].ticket
    );
}

#[tokio::test]
async fn two_people_exchange_media_over_websocket() {
    let f = fixture(2).await;
    let mut a = Link::open(pick(&f.joins[0], "websocket"), None).await;
    let mut b = Link::open(pick(&f.joins[1], "websocket"), None).await;
    a.until(|w| {
        meeting_event(w)
            .is_some_and(|e| e.0 == MeetingEventType::PARTICIPANT_JOINED && e.1 == f.bob.user_id)
    })
    .await;
    a.send(&audio(b"from alice")).await;
    let (w, m) = b.media().await;
    assert_eq!(w.user_id, f.alice.user_id.as_bytes());
    assert_eq!(m.user_id, f.alice.user_id.as_bytes());
    assert_eq!(m.data, b"from alice");
    b.send(&video(b"from bob")).await;
    let (w, m) = a.media().await;
    assert_eq!(
        (w.user_id, m.data),
        (f.bob.user_id.clone().into_bytes(), b"from bob".to_vec())
    );
    // A round-trip probe is answered to the sender alone.
    a.send(&media_of(MediaType::RTT, "", b"ping", None)).await;
    assert_eq!(a.media().await.1.data, b"ping");
    a.send(&audio(b"after")).await;
    assert_eq!(
        b.media().await.1.data,
        b"after",
        "the probe was not forwarded"
    );
}

/// A video packet of 200 KB crosses the relay whole. The WebSocket read
/// buffer is a few kilobytes (S 12, per idle socket) and frames are assembled
/// past it; `max_message_size` and `max_frame_size` bound a message (1 MiB by
/// default, S 8.6.9), so a packet this size is still one message.
#[tokio::test]
async fn a_large_video_packet_crosses_the_small_read_buffer() {
    let f = fixture(2).await;
    let mut a = Link::open(pick(&f.joins[0], "websocket"), None).await;
    let mut b = Link::open(pick(&f.joins[1], "websocket"), None).await;
    a.until(|w| {
        meeting_event(w)
            .is_some_and(|e| e.0 == MeetingEventType::PARTICIPANT_JOINED && e.1 == f.bob.user_id)
    })
    .await;
    let frame = vec![0x5a; 200 * 1024];
    a.send(&video(&frame)).await;
    let (w, m) = b.media().await;
    assert_eq!(w.user_id, f.alice.user_id.as_bytes());
    assert_eq!(m.data.len(), frame.len(), "the whole frame arrived");
    assert_eq!(m.data, frame);
}

#[tokio::test]
async fn three_people_hear_each_other_and_a_forged_sender_is_dropped() {
    let f = fixture(3).await;
    let mut a = Link::open(pick(&f.joins[0], "websocket"), None).await;
    let mut b = Link::open(pick(&f.joins[1], "websocket"), None).await;
    let mut c = Link::open(pick(&f.joins[2], "websocket"), None).await;
    c.until(|w| meeting_event(w).is_some_and(|e| e.1 == f.bob.user_id))
        .await;
    // Alice claims to be bob, then speaks as herself.
    a.send(&media_of(MediaType::AUDIO, &f.bob.user_id, b"forged", None))
        .await;
    a.send(&audio(b"real")).await;
    for l in [&mut b, &mut c] {
        let (w, m) = l.media().await;
        assert_eq!(m.data, b"real", "the forgery never arrived");
        assert_eq!(w.user_id, f.alice.user_id.as_bytes());
    }
    c.send(&audio(b"c speaks")).await;
    assert_eq!(a.media().await.1.data, b"c speaks");
    assert_eq!(b.media().await.1.data, b"c speaks");
    assert_eq!(f.srv.state.features.relay().unwrap().stats().spoofed, 1);
}

#[tokio::test]
async fn a_ticket_works_once_and_only_for_its_call() {
    let f = fixture(2).await;
    let t = pick(&f.joins[0], "websocket");
    let mut first = Link::open(t, None).await;
    first.send(&audio(b"x")).await;
    // The same ticket again: refused, and the first session is untouched.
    let mut reuse = Link::open(t, None).await;
    assert_eq!(reuse.closed().await, Some(CLOSE_MEDIA_TICKET));
    // An invented ticket and a ticket of this call on another call's address.
    let mut fake = Link::open_with(t, None, &"z".repeat(43)).await;
    assert_eq!(fake.closed().await, Some(CLOSE_MEDIA_TICKET));
    let t2 = pick(&f.joins[1], "websocket");
    let wrong = MediaTransport {
        url: t2.url.replace(&f.call, "call_other"),
        ..t2.clone()
    };
    let mut elsewhere = Link::open(&wrong, None).await;
    assert_eq!(elsewhere.closed().await, Some(CLOSE_MEDIA_TICKET));
    // That ticket was spent by the failed attempt too: single use.
    let mut again = Link::open(t2, None).await;
    assert_eq!(again.closed().await, Some(CLOSE_MEDIA_TICKET));
    let s = f.srv.state.features.relay().unwrap().stats();
    assert!(s.tickets_refused >= 2, "{s:?}");
}

#[tokio::test]
async fn a_ticket_expires_after_sixty_seconds() {
    let clock = clock();
    let srv = TestServer::start_with_clock(clock.clone(), opts(None, |_| {})).await;
    let f = fixture_in(srv, 2).await;
    f.srv.advance(&clock, 59);
    let mut ok = Link::open(pick(&f.joins[0], "websocket"), None).await;
    ok.send(&audio(b"x")).await;
    f.srv.advance(&clock, 2);
    let mut late = Link::open(pick(&f.joins[1], "websocket"), None).await;
    assert_eq!(late.closed().await, Some(CLOSE_MEDIA_TICKET));
}

#[tokio::test]
async fn a_ticket_is_refused_once_its_holder_left_the_call() {
    let f = fixture(3).await;
    let t = pick(&f.joins[1], "websocket").clone();
    f.bob.call_action(&f.call, "leave").await.expect(204);
    let mut l = Link::open(&t, None).await;
    assert_eq!(
        l.closed().await,
        Some(CLOSE_MEDIA_TICKET),
        "no longer a participant"
    );
    // And a person who is not a member of the conversation cannot get one:
    // the join route answers members only.
    let room = f
        .alice
        .create_channel("closed", "private", &[f.bob.user_id.as_str()])
        .await;
    let started: StartCallResponse = f.alice.call_start(&room.id, &json!({})).await.typed();
    f.carol
        .call_action(&started.call.id, "join")
        .await
        .expect_error(404, parla_protocol::ErrorCode::NotFound);
}

#[tokio::test]
async fn a_camera_or_screen_over_the_cap_is_a_conflict() {
    let clock = clock();
    let srv = TestServer::start_with_clock(
        clock.clone(),
        opts(None, |c| {
            c.max_video = 1;
            c.max_screen = 1;
        }),
    )
    .await;
    let f = fixture_in(srv, 2).await;
    let set = |c: &Client, body: serde_json::Value| {
        let c = c.clone();
        let call = f.call.clone();
        async move { c.wput(&format!("/calls/{call}/state"), &body).await }
    };
    set(&f.alice, json!({"camera": true})).await.expect(204);
    set(&f.bob, json!({"camera": true}))
        .await
        .expect_error(409, parla_protocol::ErrorCode::Conflict);
    // Audio state and the hand are not limited.
    set(&f.bob, json!({"muted": true, "hand": true}))
        .await
        .expect(204);
    // (A change inside the half second after the last one is dropped.)
    f.srv.advance(&clock, 1);
    set(&f.alice, json!({"screen": true})).await.expect(204);
    set(&f.bob, json!({"screen": true}))
        .await
        .expect_error(409, parla_protocol::ErrorCode::Conflict);
    // A place is free again once its holder turns it off.
    f.srv.advance(&clock, 1);
    set(&f.alice, json!({"camera": false})).await.expect(204);
    f.srv.advance(&clock, 1);
    set(&f.bob, json!({"camera": true})).await.expect(204);
    // The holder may repeat their own request.
    set(&f.bob, json!({"camera": true})).await.expect(204);
}

#[tokio::test]
async fn people_over_the_limit_are_refused_and_other_calls_are_not_affected() {
    let srv = TestServer::start_with(opts(None, |c| c.max_people = 2)).await;
    let f = fixture_in(srv, 3).await;
    let mut a = Link::open(pick(&f.joins[0], "websocket"), None).await;
    let mut b = Link::open(pick(&f.joins[1], "websocket"), None).await;
    // The relay attaches sessions concurrently: wait until both are in, so
    // the third person (and not the second) is the one over the limit.
    for l in [&mut a, &mut b] {
        l.until(|w| is(w, PacketType::SESSION_ASSIGNED)).await;
    }
    let mut c = Link::open(pick(&f.joins[2], "websocket"), None).await;
    assert_eq!(c.closed().await, Some(CLOSE_MEDIA_LIMIT));
    a.send(&audio(b"still works")).await;
    assert_eq!(b.media().await.1.data, b"still works");
}

#[tokio::test]
async fn an_oversized_packet_closes_the_connection_over_websocket() {
    let srv = TestServer::start_with(opts(None, |c| c.max_packet_bytes = 4096)).await;
    let f = fixture_in(srv, 2).await;
    let mut a = Link::open(pick(&f.joins[0], "websocket"), None).await;
    let mut b = Link::open(pick(&f.joins[1], "websocket"), None).await;
    a.send(&audio(&vec![1u8; 8000])).await;
    let code = a.closed().await;
    assert!(
        code == Some(CLOSE_MEDIA_PACKET) || code == Some(1009) || code.is_none(),
        "{code:?}"
    );
    b.send(&audio(b"ok")).await;
    // The other side lives on.
    assert_eq!(f.participants().await.len(), 2);
}

#[tokio::test]
async fn people_leaving_or_removed_lose_their_media_at_once() {
    let f = fixture(3).await;
    let mut a = Link::open(pick(&f.joins[0], "websocket"), None).await;
    let mut b = Link::open(pick(&f.joins[1], "websocket"), None).await;
    let mut c = Link::open(pick(&f.joins[2], "websocket"), None).await;
    c.until(|w| meeting_event(w).is_some_and(|e| e.1 == f.bob.user_id))
        .await;

    // POST /leave.
    f.bob.call_action(&f.call, "leave").await.expect(204);
    assert_eq!(b.closed().await, Some(CLOSE_MEDIA_ENDED));
    c.until(|w| {
        meeting_event(w)
            .is_some_and(|e| e.0 == MeetingEventType::PARTICIPANT_LEFT && e.1 == f.bob.user_id)
    })
    .await;
    // Everyone else is untouched.
    a.send(&audio(b"still on")).await;
    assert_eq!(c.media().await.1.data, b"still on");

    // Deactivating an account closes its media with its sockets.
    f.alice
        .patch_member(&f.carol.user_id, &json!({"deactivated": true}))
        .await
        .expect(200);
    assert_eq!(c.closed().await, Some(CLOSE_TOKEN_REVOKED));
    eventually_async(|| async { f.participants().await == vec![f.alice.user_id.clone()] }).await;

    // The last one leaving ends the call and the media with it.
    f.alice.call_action(&f.call, "leave").await.expect(204);
    assert_eq!(a.closed().await, Some(CLOSE_MEDIA_ENDED));
    assert_eq!(f.srv.state.features.relay().unwrap().stats().rooms, 0);
}

async fn eventually_async<F: std::future::Future<Output = bool>>(mut f: impl FnMut() -> F) {
    for _ in 0..500 {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the condition never held");
}

#[tokio::test]
async fn removal_from_the_conversation_cuts_the_media() {
    let srv = TestServer::start_with(opts(None, |_| {})).await;
    let (alice, bob, carol) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let room = alice
        .create_channel(
            "huddle",
            "private",
            &[bob.user_id.as_str(), carol.user_id.as_str()],
        )
        .await;
    let r = alice.call_start(&room.id, &json!({})).await;
    r.expect(201);
    let first: StartCallResponse = r.typed();
    let call = first.call.id.clone();
    let jb: StartCallResponse = bob.call_action(&call, "join").await.typed();
    let mut a = Link::open(pick(&first, "websocket"), None).await;
    let mut b = Link::open(pick(&jb, "websocket"), None).await;
    a.until(|w| meeting_event(w).is_some_and(|e| e.1 == bob.user_id))
        .await;
    alice
        .wdelete(&format!(
            "/conversations/{}/members/{}",
            room.id, bob.user_id
        ))
        .await
        .expect(204);
    assert_eq!(b.closed().await, Some(CLOSE_MEDIA_ENDED));
    a.until(|w| meeting_event(w).is_some_and(|e| e.0 == MeetingEventType::PARTICIPANT_LEFT))
        .await;
    // Bob cannot get back in.
    bob.call_action(&call, "join")
        .await
        .expect_error(404, parla_protocol::ErrorCode::NotFound);
}

#[tokio::test]
async fn ending_a_session_cuts_the_media_opened_with_it() {
    let f = fixture(2).await;
    let (pat, made) = common::adm::pat_client(
        &f.srv,
        &f.bob,
        &["chat_write", "channels_read", "history_read"],
    )
    .await;
    let id = made["id"].as_str().unwrap().to_owned();
    let jp: StartCallResponse = pat.call_action(&f.call, "join").await.typed();
    let mut a = Link::open(pick(&f.joins[0], "websocket"), None).await;
    let mut p = Link::open(pick(&jp, "websocket"), None).await;
    a.until(|w| meeting_event(w).is_some()).await;
    f.bob
        .delete(&format!("/v1/me/tokens/{id}"))
        .await
        .expect(204);
    assert_eq!(p.closed().await, Some(CLOSE_TOKEN_REVOKED));
    a.send(&audio(b"alone")).await;
}

#[tokio::test]
async fn the_departure_rule_removes_a_ghost_after_twenty_seconds() {
    let clock = clock();
    let srv = TestServer::start_with_clock(clock.clone(), opts(None, |_| {})).await;
    let f = fixture_in(srv, 2).await;
    let relay = f.srv.state.features.relay().unwrap();
    let mut a = Link::open(pick(&f.joins[0], "websocket"), None).await;
    let b = Link::open(pick(&f.joins[1], "websocket"), None).await;
    a.until(|w| meeting_event(w).is_some_and(|e| e.1 == f.bob.user_id))
        .await;

    // A closed lid: the socket just goes.
    drop(b);
    eventually(|| relay.pending_departures() == 1).await;
    f.srv.advance(&clock, 19);
    assert_eq!(f.participants().await.len(), 2, "not yet");
    // He comes back with a new ticket: nothing happens.
    let again: StartCallResponse = f.bob.call_action(&f.call, "join").await.typed();
    let b = Link::open(pick(&again, "websocket"), None).await;
    eventually(|| relay.pending_departures() == 0).await;
    f.srv.advance(&clock, 60);
    assert_eq!(f.participants().await.len(), 2);

    // Gone again, and this time for good.
    drop(b);
    eventually(|| relay.pending_departures() == 1).await;
    f.srv.advance(&clock, 21);
    eventually_async(|| async { f.participants().await == vec![f.alice.user_id.clone()] }).await;
    a.until(|w| {
        meeting_event(w)
            .is_some_and(|e| e.0 == MeetingEventType::PARTICIPANT_LEFT && e.1 == f.bob.user_id)
    })
    .await;
    // The last person's socket goes: the call ends, as `media_empty` says.
    drop(a);
    eventually(|| relay.pending_departures() == 1).await;
    f.srv.advance(&clock, 21);
    eventually_async(|| async { f.participants().await.is_empty() }).await;
    let call: parla_protocol::Call = f.alice.wget(&format!("/calls/{}", f.call)).await.typed();
    assert!(call.ended.is_some());
    assert_eq!(relay.stats().rooms, 0);
}

#[tokio::test]
async fn calls_are_isolated_from_each_other_over_the_server() {
    let f = fixture(2).await;
    // A second call in another conversation, with the same people.
    let other = f
        .alice
        .create_channel("second", "private", &[f.bob.user_id.as_str()])
        .await;
    let r2: StartCallResponse = f.alice.call_start(&other.id, &json!({})).await.typed();
    let rb: StartCallResponse = f.bob.call_action(&r2.call.id, "join").await.typed();
    // Bob is in both calls with one device: that is two rooms.
    let mut a1 = Link::open(pick(&f.joins[0], "websocket"), None).await;
    let mut b1 = Link::open(pick(&f.joins[1], "websocket"), None).await;
    let mut a2 = Link::open(pick(&r2, "websocket"), None).await;
    let mut b2 = Link::open(pick(&rb, "websocket"), None).await;
    // Every session is attached before anyone sends: a packet sent before
    // the receiver's session exists is not delivered to it.
    for l in [&mut a1, &mut b1, &mut a2, &mut b2] {
        l.until(|w| is(w, PacketType::SESSION_ASSIGNED)).await;
    }
    a1.send(&audio(b"in one")).await;
    assert_eq!(b1.media().await.1.data, b"in one");
    a2.send(&audio(b"in two")).await;
    assert_eq!(b2.media().await.1.data, b"in two");
    // Nothing of call one reached call two.
    b1.send(&audio(b"back in one")).await;
    assert_eq!(a1.media().await.1.data, b"back in one");
    b2.send(&audio(b"back in two")).await;
    assert_eq!(a2.media().await.1.data, b"back in two");
}

#[tokio::test]
async fn the_media_route_checks_the_origin_of_a_browser() {
    let f = fixture(2).await;
    let t = pick(&f.joins[0], "websocket");
    let http = t.url.replacen("ws://", "http://", 1);
    let get = |origin: Option<&str>| {
        let mut r = reqwest::Client::new()
            .get(&http)
            .header("connection", "upgrade")
            .header("upgrade", "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==");
        if let Some(o) = origin {
            r = r.header("origin", o);
        }
        r.send()
    };
    assert_eq!(
        get(Some("https://evil.example")).await.unwrap().status(),
        403
    );
    assert_eq!(get(Some(&f.srv.base)).await.unwrap().status(), 101);
}

// ------------------------------------------------------------- WebTransport

#[tokio::test]
async fn two_and_three_people_exchange_media_over_webtransport_and_websocket() {
    let certs = certs();
    let srv = TestServer::start_with(opts(Some(&certs), |_| {})).await;
    let f = fixture_in(srv, 3).await;
    assert_eq!(
        f.joins[0].join.transports[0].kind, "webtransport",
        "the preferred one first"
    );
    assert_eq!(f.joins[0].join.transports[1].kind, "websocket");
    assert!(
        f.joins[0].join.transports[0]
            .url
            .starts_with("https://127.0.0.1:")
    );
    assert_ne!(
        f.joins[0].join.transports[0].ticket, f.joins[0].join.transports[1].ticket,
        "one ticket per transport"
    );
    let mut a = Link::open(pick(&f.joins[0], "webtransport"), Some(&certs)).await;
    let mut b = Link::open(pick(&f.joins[1], "webtransport"), Some(&certs)).await;
    // One of the three is on the fallback transport: they still hear each other.
    let mut c = Link::open(pick(&f.joins[2], "websocket"), None).await;
    c.until(|w| meeting_event(w).is_some_and(|e| e.1 == f.bob.user_id))
        .await;

    a.send(&audio(b"over quic")).await;
    for l in [&mut b, &mut c] {
        let (w, m) = l.media().await;
        assert_eq!(
            (m.data, w.user_id),
            (b"over quic".to_vec(), f.alice.user_id.clone().into_bytes())
        );
    }
    c.send(&video(b"from the fallback")).await;
    assert_eq!(a.media().await.1.data, b"from the fallback");
    assert_eq!(b.media().await.1.data, b"from the fallback");

    // A forged sender over QUIC.
    b.send(&media_of(
        MediaType::AUDIO,
        &f.alice.user_id,
        b"forged",
        None,
    ))
    .await;
    b.send(&audio(b"honest")).await;
    assert_eq!(a.media().await.1.data, b"honest");

    // A small packet may travel as a datagram.
    if let Conn::Wt(s) = &a.conn {
        s.send_datagram(Bytes::from(audio(b"datagram"))).unwrap();
    }
    assert_eq!(b.media().await.1.data, b"datagram");

    // A ticket is single use here too, and the call ending ends it.
    let mut reuse = Link::open(pick(&f.joins[0], "webtransport"), Some(&certs)).await;
    assert_eq!(reuse.closed().await, Some(CLOSE_MEDIA_TICKET));
    f.bob.call_action(&f.call, "leave").await.expect(204);
    assert_eq!(b.closed().await, Some(CLOSE_MEDIA_ENDED));
}

/// The ticket is the first one-way stream, never a datagram: a client that
/// sends media as datagrams before its ticket stream (and right after it)
/// is still admitted.
#[tokio::test]
async fn a_webtransport_datagram_before_the_ticket_does_not_become_it() {
    let certs = certs();
    let srv = TestServer::start_with(opts(Some(&certs), |_| {})).await;
    let f = fixture_in(srv, 2).await;
    let t = pick(&f.joins[0], "webtransport");
    let client = web_transport_quinn::ClientBuilder::new()
        .with_server_certificates(vec![certs.der.clone()])
        .expect("client");
    let session = client
        .connect(url::Url::parse(&t.url).unwrap())
        .await
        .expect("connect");
    // More than the relay holds for one session, all before the ticket's
    // stream, so a relay that merges both queues reads one of these first.
    for _ in 0..40 {
        session
            .send_datagram(Bytes::from(audio(b"before the ticket")))
            .expect("a datagram");
    }
    let mut stream = session.open_uni().await.unwrap();
    stream.write_all(t.ticket.as_bytes()).await.unwrap();
    stream.finish().unwrap();
    session
        .send_datagram(Bytes::from(audio(b"right after the ticket")))
        .expect("a datagram");
    let mut a = Link {
        conn: Conn::Wt(Box::new(session)),
        code: None,
    };
    let mut b = Link::open(pick(&f.joins[1], "webtransport"), Some(&certs)).await;

    // Admitted: the other side hears that alice's session joined.
    b.until(|w| meeting_event(w).is_some_and(|e| e.1 == f.alice.user_id))
        .await;
    a.send(&audio(b"after the ticket")).await;
    loop {
        if b.media().await.1.data == b"after the ticket" {
            break;
        }
    }
}

fn load_toml(text: &str) -> Result<parla_server::cli::settings::Loaded, String> {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("parla-server.toml");
    std::fs::write(&file, text).unwrap();
    parla_server::cli::settings::load(Some(&file), &|_| None)
}

#[test]
fn the_relay_is_configured_by_keys_and_refuses_half_settings() {
    let base = "[server]\npublic_url = \"https://chat.example.org\"\n";
    let ok = load_toml(&format!(
        "{base}[media]\nrelay = true\nmax_people = 20\nmax_video_senders = 4\nmax_screen_shares = 1\n\
         max_bitrate_kbps = 1500\ncall_bitrate_kbps = 9000\norg_bitrate_kbps = 40000\n\
         webtransport_listen = \"0.0.0.0:4433\"\ntls_cert_file = \"c.pem\"\ntls_key_file = \"k.pem\"\n"
    ))
    .unwrap();
    let r = ok.config.relay.unwrap();
    assert_eq!(
        (r.max_people, r.max_video, r.max_screen, r.max_bitrate_kbps),
        (20, 4, 1, 1500)
    );
    assert_eq!(
        (r.call_bitrate_kbps, r.org_bitrate_kbps),
        (Some(9000), Some(40000))
    );
    assert_eq!(r.webtransport.unwrap().listen.port(), 4433);
    // Off unless asked for, with the spec's defaults when on.
    assert!(load_toml(base).unwrap().config.relay.is_none());
    let d = load_toml(&format!("{base}[media]\nrelay = true\n"))
        .unwrap()
        .config
        .relay
        .unwrap();
    assert_eq!(
        (d.max_people, d.max_video, d.max_screen, d.max_bitrate_kbps),
        (50, 9, 2, 2500)
    );
    assert!(d.webtransport.is_none() && d.call_bitrate_kbps.is_none());

    for (bad, why) in [
        (
            "[media]\nrelay = true\nwebtransport_listen = \"0.0.0.0:4433\"\n",
            "media.tls_cert_file",
        ),
        (
            "[media]\nwebtransport_listen = \"0.0.0.0:4433\"\n",
            "without media.relay",
        ),
        (
            "[media]\nrelay = true\nmax_people = 101\n",
            "media.max_people",
        ),
        (
            "[media]\nrelay = true\nmax_video_senders = 17\n",
            "media.max_video_senders",
        ),
        (
            "[media]\nrelay = true\nmax_bitrate_kbps = 9000\n",
            "media.max_bitrate_kbps",
        ),
        (
            "[media]\nrelay = true\nurl = \"wss://m.example.org\"\nkey = \"0123456789abcdef0123456789abcdef\"\n",
            "cannot be combined",
        ),
    ] {
        let e = load_toml(&format!("{base}{bad}")).err().unwrap_or_default();
        assert!(e.contains(why), "{bad}: {e}");
    }
    let _ = MEDIA_KEY;
}
