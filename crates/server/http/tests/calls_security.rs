//! Hardening of calls. The media relay: soft packets have a floor, a person
//! and a client address share one bitrate, audio and heartbeats are small,
//! tickets have a quota per organisation, joins have a rate, WebTransport holds
//! little before a ticket, a removal racing a connection still removes it, and
//! keyframe requests and diagnostics are not a free channel. The guest
//! socket: frame size, frame rate and key packages are bounded, a call has at
//! most a few live guest links and guests, a revoked device leaves the group,
//! and lost commits do not spend the call's commit rate.
//!
//! The relay tests drive the relay directly with a controllable clock; the
//! others run the whole server (both storage back ends through
//! `PARLA_TEST_BACKEND`).

use test_support as common;

use base64::Engine;
use common::convs_people::{SEC, clock};
use common::http::{Client, Opts, TestServer};
use futures_util::{SinkExt, StreamExt};
use parla_server_ext::{BoxFuture, MediaError, MediaJoinRequest, MediaRights, MediaSink};
use protobuf::Message as _;
use protocol::{CLOSE_MEDIA_ENDED, CLOSE_MEDIA_TICKET, ErrorCode, StartCallResponse};
use serde_json::{Value, json};
use server_http::media::{
    Attached, Inbound, Relay, RelayConfig, TICKETS_PER_ORG, Wire, WtConfig, serve,
};
use server_http::store::ManualClock;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use videocall_types::protos::media_packet::media_packet::MediaType;
use videocall_types::protos::media_packet::{HeartbeatMetadata, MediaPacket, VideoMetadata};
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
        ..Default::default()
    }
    .write_to_bytes()
    .unwrap()
}

fn media(mt: MediaType, payload: &[u8]) -> Vec<u8> {
    let m = MediaPacket {
        media_type: mt.into(),
        data: payload.to_vec(),
        ..Default::default()
    };
    wrap(PacketType::MEDIA, "", m.write_to_bytes().unwrap())
}

fn keyframe_request(target: &str, data: &[u8]) -> Vec<u8> {
    let m = MediaPacket {
        media_type: MediaType::KEYFRAME_REQUEST.into(),
        user_id: target.as_bytes().to_vec(),
        data: data.to_vec(),
        frame_type: "smuggled".into(),
        timestamp: 42.0,
        video_metadata: Some(VideoMetadata {
            sequence: 7,
            ..Default::default()
        })
        .into(),
        ..Default::default()
    };
    wrap(PacketType::MEDIA, "", m.write_to_bytes().unwrap())
}

fn parse(b: &[u8]) -> PacketWrapper {
    PacketWrapper::parse_from_bytes(b).expect("a packet of the wire format")
}

fn is_media(w: &PacketWrapper) -> bool {
    w.packet_type.enum_value() == Ok(PacketType::MEDIA)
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

fn open_from(r: &Relay, user: &str, device: &str, addr: Option<&str>) -> Attached {
    let t = r.issue(&request(ORG, ROOM, user, device)).unwrap().0;
    let t = r.redeem(&t).unwrap();
    r.open_session_from(&t, addr).expect("a session")
}

fn open_ok(r: &Relay, user: &str) -> Attached {
    open_from(r, user, &format!("dev_{user}"), None)
}

fn queued(a: &mut Attached) -> Vec<PacketWrapper> {
    let mut out = vec![];
    while let Ok(b) = a.packets.try_recv() {
        out.push(parse(&b));
    }
    out
}

fn media_count(a: &mut Attached) -> usize {
    queued(a).into_iter().filter(is_media).count()
}

/// Audio, heartbeats and keyframe requests may overdraw the
/// bucket by one second's worth and no further.
#[test]
fn soft_packets_overdraw_only_down_to_the_floor() {
    // 100 kbit/s: 12,500 bytes a second, a second of burst, a second of debt.
    let (r, clock) = relay_with(|c| c.max_bitrate_kbps = 100);
    let a = open_ok(&r, "u_alice");
    let mut b = open_ok(&r, "u_bob");
    let _ = queued(&mut b);
    let chunk = media(MediaType::AUDIO, &[1u8; 3000]);
    for _ in 0..40 {
        assert_eq!(r.ingest(ORG, ROOM, a.session, &chunk), None);
    }
    let got = media_count(&mut b);
    // 25,000 bytes of burst and debt, about 3,010 bytes a packet.
    assert!(
        (8..=9).contains(&got),
        "audio past the floor is dropped: {got} of 40 passed"
    );
    // The debt is paid back by the clock, then audio flows again.
    clock.advance(2 * SEC);
    r.ingest(ORG, ROOM, a.session, &chunk);
    assert_eq!(media_count(&mut b), 1);
}

/// The sessions of one person share the person's bitrate.
#[test]
fn the_sessions_of_one_person_share_one_bitrate() {
    let (r, _) = relay_with(|c| c.max_bitrate_kbps = 100);
    let devices: Vec<Attached> = (0..3)
        .map(|i| open_from(&r, "u_alice", &format!("dev_{i}"), None))
        .collect();
    let mut b = open_ok(&r, "u_bob");
    let _ = queued(&mut b);
    let v = media(MediaType::VIDEO, &[7u8; 4000]);
    for d in &devices {
        for _ in 0..3 {
            r.ingest(ORG, ROOM, d.session, &v);
        }
    }
    assert_eq!(
        media_count(&mut b),
        3,
        "12,500 bytes a second for the person, not for each of three devices"
    );
}

/// The sessions from one client address share a bitrate (ten
/// senders' worth), whoever they are.
#[test]
fn the_sessions_of_one_address_share_a_bitrate() {
    let (r, _) = relay_with(|c| {
        c.max_bitrate_kbps = 100;
        c.max_people = 20;
        c.max_video = 16;
    });
    let senders: Vec<Attached> = (0..11)
        .map(|i| {
            open_from(
                &r,
                &format!("u_{i}"),
                &format!("d_{i}"),
                Some("203.0.113.7"),
            )
        })
        .collect();
    let other = open_from(&r, "u_far", "d_far", Some("198.51.100.1"));
    let mut b = open_ok(&r, "u_bob");
    let _ = queued(&mut b);
    let v = media(MediaType::VIDEO, &[7u8; 4000]);
    for s in &senders {
        for _ in 0..3 {
            r.ingest(ORG, ROOM, s.session, &v);
        }
    }
    let got = media_count(&mut b);
    // 125,000 bytes a second for the address: 31 packets of about 4,010.
    assert_eq!(got, 31, "the address is over its share");
    // Another address is not affected.
    r.ingest(ORG, ROOM, other.session, &v);
    assert_eq!(media_count(&mut b), 1);
}

/// Audio and heartbeat packets are a few KiB at most.
#[test]
fn audio_and_heartbeats_are_small_or_dropped() {
    let (r, _) = relay_with(|_| {});
    let a = open_ok(&r, "u_alice");
    let mut b = open_ok(&r, "u_bob");
    let _ = queued(&mut b);
    r.ingest(ORG, ROOM, a.session, &media(MediaType::AUDIO, &[1u8; 9000]));
    let hb = MediaPacket {
        media_type: MediaType::HEARTBEAT.into(),
        data: vec![0u8; 5000],
        heartbeat_metadata: Some(HeartbeatMetadata::default()).into(),
        ..Default::default()
    };
    r.ingest(
        ORG,
        ROOM,
        a.session,
        &wrap(PacketType::MEDIA, "", hb.write_to_bytes().unwrap()),
    );
    assert_eq!(
        media_count(&mut b),
        0,
        "oversized audio and heartbeat dropped"
    );
    // An ordinary Opus frame still passes, and so does video of that size.
    r.ingest(ORG, ROOM, a.session, &media(MediaType::AUDIO, &[1u8; 1500]));
    r.ingest(ORG, ROOM, a.session, &media(MediaType::VIDEO, &[1u8; 9000]));
    assert_eq!(media_count(&mut b), 2);
}

/// One organisation cannot fill the ticket table.
#[test]
fn tickets_have_a_quota_per_organisation() {
    let (r, clock) = relay_with(|_| {});
    for i in 0..TICKETS_PER_ORG {
        r.issue(&request(ORG, ROOM, &format!("u_{i}"), "d"))
            .unwrap_or_else(|e| panic!("ticket {i}: {e:?}"));
    }
    assert!(
        r.issue(&request(ORG, ROOM, "u_more", "d")).is_err(),
        "the organisation is at its quota"
    );
    assert!(
        r.issue(&request("org_b", ROOM, "u_b", "d")).is_ok(),
        "another organisation still gets tickets"
    );
    // Spent and expired tickets give the quota back.
    clock.advance(61 * SEC);
    assert!(r.issue(&request(ORG, ROOM, "u_more", "d")).is_ok());
}

/// A keyframe request needs a target in the call and carries
/// nothing but the target and the stream it asks for; diagnostics are not
/// relayed.
#[test]
fn keyframe_requests_are_aimed_and_bare_and_diagnostics_stay() {
    let (r, clock) = relay_with(|_| {});
    let a = open_ok(&r, "u_alice");
    let mut b = open_ok(&r, "u_bob");
    let mut c = open_ok(&r, "u_carol");
    let _ = (queued(&mut b), queued(&mut c));
    // No target, or one not in the call: dropped, not sent to everyone.
    r.ingest(ORG, ROOM, a.session, &keyframe_request("", b"VIDEO"));
    clock.advance(SEC);
    r.ingest(
        ORG,
        ROOM,
        a.session,
        &keyframe_request("u_nobody", b"VIDEO"),
    );
    clock.advance(SEC);
    assert_eq!((media_count(&mut b), media_count(&mut c)), (0, 0));
    // Aimed at Bob: the stream name survives, nothing else does.
    r.ingest(ORG, ROOM, a.session, &keyframe_request("u_bob", b"SCREEN"));
    let got: Vec<PacketWrapper> = queued(&mut b).into_iter().filter(is_media).collect();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].user_id, b"u_alice");
    let m = MediaPacket::parse_from_bytes(&got[0].data).unwrap();
    assert_eq!(m.user_id, b"u_bob");
    assert_eq!(m.data, b"SCREEN");
    assert!(m.frame_type.is_empty() && m.timestamp == 0.0);
    assert!(m.video_metadata.is_none());
    assert!(m.special_fields.unknown_fields().iter().next().is_none());
    // Arbitrary data is cleared.
    clock.advance(SEC);
    r.ingest(
        ORG,
        ROOM,
        a.session,
        &keyframe_request("u_bob", &[9u8; 2000]),
    );
    let got: Vec<PacketWrapper> = queued(&mut b).into_iter().filter(is_media).collect();
    let m = MediaPacket::parse_from_bytes(&got[0].data).unwrap();
    assert!(m.data.is_empty(), "{} bytes carried", m.data.len());
    // Diagnostics reach nobody.
    r.ingest(
        ORG,
        ROOM,
        a.session,
        &wrap(PacketType::DIAGNOSTICS, "", vec![1u8; 500]),
    );
    assert!(queued(&mut b).is_empty() && queued(&mut c).is_empty());
}

// ------------------------------------------- a removal racing a connection

/// The signalling side says yes once, then no: the person was removed
/// between the check before the session opened and the session itself.
#[derive(Default)]
struct RemovedAfterFirstCheck {
    asked: AtomicUsize,
}

impl MediaSink for RemovedAfterFirstCheck {
    fn media_left(&self, _: &str, _: &str, _: &str) {}
    fn media_empty(&self, _: &str, _: &str) {}
    fn is_participant<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> BoxFuture<'a, bool> {
        let first = self.asked.fetch_add(1, Ordering::SeqCst) == 0;
        Box::pin(async move { first })
    }
}

/// A connection that stays open and says nothing; it records its close.
struct QuietWire {
    closed: mpsc::UnboundedSender<u16>,
}

impl Wire for QuietWire {
    async fn recv(&mut self) -> Option<Inbound> {
        std::future::pending().await
    }
    async fn send(&mut self, _: bytes::Bytes) -> bool {
        true
    }
    async fn close(&mut self, code: u16) {
        let _ = self.closed.send(code);
    }
}

/// A participant removed between the check and the session start is still
/// removed.
#[tokio::test]
async fn a_removal_between_the_check_and_the_session_still_removes() {
    use parla_server_ext::MediaServer as _;
    let (r, _) = relay_with(|_| {});
    let sink = Arc::new(RemovedAfterFirstCheck::default());
    r.attach(sink.clone());
    let _b = open_ok(&r, "u_bob");
    let t = r.issue(&request(ORG, ROOM, "u_alice", "dev_a")).unwrap().0;
    let (tx, mut closed) = mpsc::unbounded_channel();
    let served = tokio::time::timeout(
        Duration::from_secs(5),
        serve(
            &r,
            None,
            ROOM,
            QuietWire { closed: tx },
            Some(t),
            Some("127.0.0.1".into()),
        ),
    )
    .await;
    assert!(served.is_ok(), "the session is cut, not kept");
    assert_eq!(closed.try_recv().ok(), Some(CLOSE_MEDIA_ENDED));
    assert_eq!(r.room_members(ORG, ROOM), vec!["u_bob".to_owned()]);
}

/// The signalling side's answers, in turn; the last one stays.
struct RoleAnswers {
    answers: Vec<MediaRights>,
    asked: AtomicUsize,
}

impl MediaSink for RoleAnswers {
    fn media_left(&self, _: &str, _: &str, _: &str) {}
    fn media_empty(&self, _: &str, _: &str) {}
    fn is_participant<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> BoxFuture<'a, bool> {
        Box::pin(async { true })
    }
    fn rights<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
        _: &'a str,
        _: MediaRights,
    ) -> BoxFuture<'a, Option<MediaRights>> {
        let n = self.asked.fetch_add(1, Ordering::SeqCst);
        let now = self.answers[n.min(self.answers.len() - 1)];
        Box::pin(async move { Some(now) })
    }
}

/// A connection that sends one packet and goes away.
struct OnePacketWire(Option<Vec<u8>>);

impl Wire for OnePacketWire {
    async fn recv(&mut self) -> Option<Inbound> {
        self.0.take().map(|p| Inbound::Packet(p.into()))
    }
    async fn send(&mut self, _: bytes::Bytes) -> bool {
        true
    }
    async fn close(&mut self, _: u16) {}
}

/// A role changed between the check and the session start, when the change
/// finds no session to reach, still decides what the session may send.
#[tokio::test]
async fn a_role_change_between_the_check_and_the_session_still_counts() {
    use parla_server_ext::MediaServer as _;
    let stage = request(ORG, ROOM, "u_alice", "dev_a").rights;
    let audience = MediaRights {
        publish: false,
        screen: false,
        audience: true,
    };
    for (before, after) in [(stage, audience), (audience, stage)] {
        let (r, _) = relay_with(|_| {});
        let sink = Arc::new(RoleAnswers {
            answers: vec![before, after],
            asked: AtomicUsize::new(0),
        });
        r.attach(sink.clone());
        let mut b = open_ok(&r, "u_bob");
        queued(&mut b);
        let mut req = request(ORG, ROOM, "u_alice", "dev_a");
        req.rights = before;
        let t = r.issue(&req).unwrap().0;
        let wire = OnePacketWire(Some(media(MediaType::AUDIO, b"hello")));
        let served = tokio::time::timeout(
            Duration::from_secs(5),
            serve(&r, None, ROOM, wire, Some(t), None),
        )
        .await;
        assert!(served.is_ok(), "the role settles");
        let got = queued(&mut b);
        let heard = got.iter().filter(|w| is_media(w)).count();
        assert_eq!(heard, usize::from(!after.audience), "{after:?}");
        assert_eq!(
            stage_events(&got).last(),
            Some(&("u_alice".to_owned(), !after.audience))
        );
        // Asked when the ticket is spent, after the session opened, and once
        // more because the role had changed; never for a packet.
        assert_eq!(sink.asked.load(Ordering::SeqCst), 3);
    }
}

/// The stored role, and a newer change that runs in full while the first
/// question is still on its way back with the older role.
struct ChangedWhileAsked {
    relay: std::sync::Weak<Relay>,
    stored: std::sync::Mutex<MediaRights>,
    newer: MediaRights,
    asked: AtomicUsize,
}

impl MediaSink for ChangedWhileAsked {
    fn media_left(&self, _: &str, _: &str, _: &str) {}
    fn media_empty(&self, _: &str, _: &str) {}
    fn is_participant<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> BoxFuture<'a, bool> {
        Box::pin(async { true })
    }
    fn rights<'a>(
        &'a self,
        org: &'a str,
        room: &'a str,
        user: &'a str,
        _: MediaRights,
    ) -> BoxFuture<'a, Option<MediaRights>> {
        Box::pin(async move {
            let answer = *self.stored.lock().unwrap();
            if self.asked.fetch_add(1, Ordering::SeqCst) == 0 {
                *self.stored.lock().unwrap() = self.newer;
                let relay = self.relay.upgrade().unwrap();
                relay.settle_rights(org, room, user).await;
            }
            Some(answer)
        })
    }
}

/// An answer that was read before a newer role change and arrives after it
/// does not stay: the live session ends on the newer role.
#[tokio::test]
async fn an_older_answer_that_arrives_last_is_corrected() {
    use parla_server_ext::MediaServer as _;
    let stage = request(ORG, ROOM, "u_alice", "dev_a").rights;
    let audience = MediaRights {
        publish: false,
        screen: false,
        audience: true,
    };
    for (older, newer) in [(stage, audience), (audience, stage)] {
        let (r, _) = relay_with(|_| {});
        let mut b = open_ok(&r, "u_bob");
        // The session starts on the newer role, so the older answer is the
        // one that changes it.
        let a = open_ok(&r, "u_alice");
        r.set_rights(ORG, ROOM, "u_alice", newer);
        queued(&mut b);
        let sink = Arc::new(ChangedWhileAsked {
            relay: Arc::downgrade(&r),
            stored: std::sync::Mutex::new(older),
            newer,
            asked: AtomicUsize::new(0),
        });
        r.attach(sink.clone());
        r.settle_rights(ORG, ROOM, "u_alice").await;
        r.ingest(ORG, ROOM, a.session, &media(MediaType::AUDIO, b"hello"));
        let heard = queued(&mut b).iter().filter(|w| is_media(w)).count();
        assert_eq!(heard, usize::from(!newer.audience), "{newer:?}");
        // The first question, the newer change's, and one after each write.
        assert_eq!(sink.asked.load(Ordering::SeqCst), 4);
    }
}

/// The signalling side's answers, in turn, a refusal or a failed read among
/// them; the last one stays.
struct Answers {
    answers: Vec<Option<MediaRights>>,
    /// Whether `None` is a read that failed, not a refusal.
    fails: bool,
    asked: AtomicUsize,
}

impl MediaSink for Answers {
    fn media_left(&self, _: &str, _: &str, _: &str) {}
    fn media_empty(&self, _: &str, _: &str) {}
    fn is_participant<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> BoxFuture<'a, bool> {
        Box::pin(async { true })
    }
    fn rights<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
        _: &'a str,
        _: MediaRights,
    ) -> BoxFuture<'a, Option<MediaRights>> {
        let n = self.asked.fetch_add(1, Ordering::SeqCst);
        let answer = self.answers[n.min(self.answers.len() - 1)];
        Box::pin(async move { answer })
    }
    fn try_rights<'a>(
        &'a self,
        org: &'a str,
        room: &'a str,
        user: &'a str,
        held: MediaRights,
    ) -> BoxFuture<'a, Result<Option<MediaRights>, MediaError>> {
        Box::pin(async move {
            match self.rights(org, room, user, held).await {
                None if self.fails => Err(MediaError::Failed("no answer".into())),
                answer => Ok(answer),
            }
        })
    }
}

/// Giving the screen back gives only the screen: an answer that failed cuts
/// nobody, and an answer with another role changes nothing. Once given, it
/// stays only if the next answer says so too.
#[tokio::test]
async fn giving_the_screen_back_neither_cuts_nor_changes_the_role() {
    use parla_server_ext::MediaServer as _;
    let whole = request(ORG, ROOM, "u_alice", "dev_a").rights;
    let held = MediaRights {
        screen: false,
        ..whole
    };
    let audience = MediaRights {
        publish: false,
        screen: false,
        audience: true,
    };
    for (answers, fails, screens) in [
        (vec![None], false, 0),
        (vec![None], true, 0),
        (vec![Some(held)], false, 0),
        (vec![Some(audience)], false, 0),
        (vec![Some(whole)], false, 1),
        (vec![Some(whole), None], false, 0),
        (vec![Some(whole), None], true, 0),
        (vec![Some(whole), Some(held)], false, 0),
        (vec![Some(whole), Some(audience)], false, 0),
    ] {
        let (r, _) = relay_with(|_| {});
        let mut b = open_ok(&r, "u_bob");
        let a = open_ok(&r, "u_alice");
        r.set_rights(ORG, ROOM, "u_alice", held);
        r.attach(Arc::new(Answers {
            answers: answers.clone(),
            fails,
            asked: AtomicUsize::new(0),
        }));
        r.restore_screen(ORG, ROOM, "u_alice").await;
        queued(&mut b);
        r.ingest(ORG, ROOM, a.session, &media(MediaType::AUDIO, b"hello"));
        let heard = queued(&mut b).iter().filter(|w| is_media(w)).count();
        assert_eq!(heard, 1, "still on stage after {answers:?}");
        r.ingest(ORG, ROOM, a.session, &media(MediaType::SCREEN, b"slides"));
        let seen = queued(&mut b).iter().filter(|w| is_media(w)).count();
        assert_eq!(seen, screens, "{answers:?}");
    }
}

/// A person moved to the audience while the screen policy is being read
/// stays there.
#[tokio::test]
async fn giving_the_screen_back_does_not_undo_a_newer_role() {
    use parla_server_ext::MediaServer as _;
    let whole = request(ORG, ROOM, "u_alice", "dev_a").rights;
    let (r, _) = relay_with(|_| {});
    let mut b = open_ok(&r, "u_bob");
    let a = open_ok(&r, "u_alice");
    let held = MediaRights {
        screen: false,
        ..whole
    };
    r.set_rights(ORG, ROOM, "u_alice", held);
    r.attach(Arc::new(ChangedWhileAsked {
        relay: Arc::downgrade(&r),
        stored: std::sync::Mutex::new(whole),
        newer: MediaRights {
            publish: false,
            screen: false,
            audience: true,
        },
        asked: AtomicUsize::new(0),
    }));
    r.restore_screen(ORG, ROOM, "u_alice").await;
    queued(&mut b);
    r.ingest(ORG, ROOM, a.session, &media(MediaType::AUDIO, b"hello"));
    r.ingest(ORG, ROOM, a.session, &media(MediaType::SCREEN, b"slides"));
    assert_eq!(queued(&mut b).iter().filter(|w| is_media(w)).count(), 0);
}

/// The policy is turned off, and the person moved off the stage and back on
/// it, while the older policy is on its way: the rights look unchanged, and
/// still there is no screen.
#[tokio::test]
async fn giving_the_screen_back_does_not_undo_a_newer_policy() {
    use parla_server_ext::MediaServer as _;
    let whole = request(ORG, ROOM, "u_alice", "dev_a").rights;
    let held = MediaRights {
        screen: false,
        ..whole
    };
    let (r, _) = relay_with(|_| {});
    let mut b = open_ok(&r, "u_bob");
    let a = open_ok(&r, "u_alice");
    r.set_rights(ORG, ROOM, "u_alice", held);
    r.attach(Arc::new(ChangedWhileAsked {
        relay: Arc::downgrade(&r),
        stored: std::sync::Mutex::new(whole),
        newer: held,
        asked: AtomicUsize::new(0),
    }));
    r.restore_screen(ORG, ROOM, "u_alice").await;
    queued(&mut b);
    r.ingest(ORG, ROOM, a.session, &media(MediaType::AUDIO, b"hello"));
    r.ingest(ORG, ROOM, a.session, &media(MediaType::SCREEN, b"slides"));
    let heard = queued(&mut b).iter().filter(|w| is_media(w)).count();
    assert_eq!(heard, 1, "the voice, not the screen");
}

// ------------------------------------------------------ the whole server

struct Certs {
    _dir: tempfile::TempDir,
    der: rustls::pki_types::CertificateDer<'static>,
    cert_file: std::path::PathBuf,
    key_file: std::path::PathBuf,
}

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

fn opts(certs: Option<&Certs>) -> Opts {
    let wt = certs.map(|c| WtConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        cert_file: c.cert_file.clone(),
        key_file: c.key_file.clone(),
        url: String::new(),
    });
    Opts {
        tweak: Box::new(move |cfg| {
            cfg.relay = Some(RelayConfig {
                webtransport: wt,
                ..RelayConfig::default()
            });
        }),
        ..Opts::default()
    }
}

/// Joins (each mints tickets) have a rate per person.
#[tokio::test]
async fn joining_has_a_rate_per_person() {
    let srv = TestServer::start_with(opts(None)).await;
    let (alice, bob) = (srv.client("alice").await, srv.client("bob").await);
    let g = alice.conversation("general").await;
    let r = alice.call_start(&g.id, &json!({})).await;
    r.expect(201);
    let call = r.typed::<StartCallResponse>().call.id;
    let mut ok = 0;
    let mut limited = 0;
    for _ in 0..12 {
        let r = bob.call_action(&call, "join").await;
        match r.status {
            200 => ok += 1,
            429 => limited += 1,
            s => panic!("unexpected {s}"),
        }
    }
    assert_eq!((ok, limited), (10, 2), "ten joins a minute per person");
    // Someone else still joins the same call.
    let carol = srv.client("carol").await;
    carol.call_action(&call, "join").await.expect(200);
}

async fn wt_connect(
    url: &str,
    der: &rustls::pki_types::CertificateDer<'static>,
) -> Option<web_transport_quinn::Session> {
    let client = web_transport_quinn::ClientBuilder::new()
        .with_server_certificates(vec![der.clone()])
        .expect("client");
    tokio::time::timeout(
        Duration::from_secs(5),
        client.connect(url::Url::parse(url).unwrap()),
    )
    .await
    .ok()?
    .ok()
}

/// Before its ticket a WebTransport connection holds little,
/// and one address holds few of them.
#[tokio::test]
async fn webtransport_before_the_ticket_is_bounded() {
    let c = certs();
    let srv = TestServer::start_with(opts(Some(&c))).await;
    let alice = srv.client("alice").await;
    let g = alice.conversation("general").await;
    let r = alice.call_start(&g.id, &json!({})).await;
    r.expect(201);
    let j: StartCallResponse = r.typed();
    let wt = j
        .join
        .transports
        .iter()
        .find(|t| t.kind == "webtransport")
        .expect("webtransport")
        .clone();
    let base = wt.url.clone();

    // A first stream longer than any ticket is refused at once.
    let s = wt_connect(&base, &c.der).await.expect("connects");
    let mut st = s.open_uni().await.unwrap();
    let _ = st.write_all(&[b'a'; 4096]).await;
    let _ = st.finish();
    let err = tokio::time::timeout(Duration::from_secs(5), s.closed())
        .await
        .expect("closed, not held");
    assert_eq!(wt_code(&err), Some(CLOSE_MEDIA_TICKET));

    // Eight connections from one address wait for their ticket; the ninth
    // is refused.
    let mut held = vec![];
    for i in 0..8 {
        held.push(
            wt_connect(&base, &c.der)
                .await
                .unwrap_or_else(|| panic!("connection {i}")),
        );
    }
    assert!(
        wt_connect(&base, &c.der).await.is_none(),
        "a ninth waiting connection from the address is refused"
    );
    for s in &held {
        s.close(0, b"");
    }
    drop(held);
    // The places come back; a real ticket is served.
    let mut ok = None;
    for _ in 0..50 {
        if let Some(s) = wt_connect(&wt.url, &c.der).await {
            ok = Some(s);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let s = ok.expect("a place again once the others went");
    let mut st = s.open_uni().await.unwrap();
    st.write_all(wt.ticket.as_bytes()).await.unwrap();
    st.finish().unwrap();
    let mut first = s.accept_uni().await.expect("the relay speaks");
    let b = first.read_to_end(1 << 16).await.unwrap();
    assert_eq!(
        parse(&b).packet_type.enum_value(),
        Ok(PacketType::SESSION_ASSIGNED)
    );
}

/// Over WebTransport too, a ticket waits with the role of its person: a
/// change before the connection is the one that counts.
#[tokio::test]
async fn a_role_change_reaches_a_waiting_ticket_over_webtransport() {
    let c = certs();
    let srv = TestServer::start_with(opts(Some(&c))).await;
    let alice = srv.client("alice").await;
    let (bob, carol) = (srv.client("bob").await, srv.client("carol").await);
    let g = alice.conversation("general").await;
    let r = alice
        .call_start(&g.id, &json!({ "webinar": { "panelists": [bob.user_id] } }))
        .await;
    r.expect(201);
    let host: StartCallResponse = r.typed();
    let call = host.call.id.clone();
    let mut tickets = vec![];
    for (who, role) in [(&bob, "attendee"), (&carol, "panelist")] {
        let r = who.call_action(&call, "join").await;
        r.expect(200);
        tickets.push(r.typed::<StartCallResponse>());
        alice
            .wput(
                &format!("/calls/{call}/roles/{}", who.user_id),
                &json!({ "role": role }),
            )
            .await
            .expect(204);
    }
    let relay = srv.state.features.relay().unwrap();
    let t = relay.redeem(&host.join.transports[0].ticket).unwrap();
    let mut a = relay.open_session(&t).expect("the host's session");

    let mut open = vec![];
    for (j, data) in tickets.iter().zip([&b"from bob"[..], b"from carol"]) {
        let t = j
            .join
            .transports
            .iter()
            .find(|t| t.kind == "webtransport")
            .expect("webtransport");
        let s = wt_connect(&t.url, &c.der).await.expect("connects");
        let mut st = s.open_uni().await.unwrap();
        st.write_all(t.ticket.as_bytes()).await.unwrap();
        st.finish().unwrap();
        // The relay speaks first: the session is in the room.
        let mut first = s.accept_uni().await.expect("the relay speaks");
        first.read_to_end(1 << 16).await.unwrap();
        let mut st = s.open_uni().await.unwrap();
        st.write_all(&media(MediaType::AUDIO, data)).await.unwrap();
        st.finish().unwrap();
        open.push(s);
    }
    let mut got = vec![];
    for _ in 0..50 {
        got.extend(queued(&mut a));
        if got.iter().any(is_media) && relay.stats().no_right >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let heard: Vec<Vec<u8>> = got
        .iter()
        .filter(|w| is_media(w))
        .map(|w| MediaPacket::parse_from_bytes(&w.data).unwrap().data)
        .collect();
    assert_eq!(heard, vec![b"from carol".to_vec()]);
    assert_eq!(relay.stats().no_right, 1);
    assert_eq!(stage_events(&got), vec![(carol.user_id.clone(), true)]);
}

/// Who the `MEETING` packets say came on the stage (true) or left it.
fn stage_events(got: &[PacketWrapper]) -> Vec<(String, bool)> {
    got.iter()
        .filter(|w| w.packet_type.enum_value() == Ok(PacketType::MEETING))
        .map(|w| MeetingPacket::parse_from_bytes(&w.data).unwrap())
        .filter_map(|p| {
            let joined = match p.event_type.enum_value() {
                Ok(MeetingEventType::PARTICIPANT_JOINED) => true,
                Ok(MeetingEventType::PARTICIPANT_LEFT) => false,
                _ => return None,
            };
            Some((String::from_utf8(p.target_user_id).unwrap(), joined))
        })
        .collect()
}

fn wt_code(e: &web_transport_quinn::SessionError) -> Option<u16> {
    match e {
        web_transport_quinn::SessionError::WebTransportError(
            web_transport_quinn::WebTransportError::Closed(code, _),
        ) => u16::try_from(*code).ok(),
        _ => None,
    }
}

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

const SUITE: &str = "mls1-0x0001+sframe-0x0004";

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn unb64(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s)
        .expect("base64url")
}

fn varint(n: usize) -> Vec<u8> {
    if n < 64 {
        vec![n as u8]
    } else {
        vec![0x40 | (n >> 8) as u8, n as u8]
    }
}

fn vec8(bytes: &[u8]) -> Vec<u8> {
    let mut v = varint(bytes.len());
    v.extend_from_slice(bytes);
    v
}

/// An MLSMessage carrying a private commit (RFC 9420 section 6.3).
fn mls_commit(group: &[u8], epoch: u64) -> Vec<u8> {
    let mut v = vec![];
    v.extend_from_slice(&1u16.to_be_bytes());
    v.extend_from_slice(&2u16.to_be_bytes());
    v.extend(vec8(group));
    v.extend_from_slice(&epoch.to_be_bytes());
    v.push(3);
    v.extend(varint(0));
    v.extend(varint(0));
    v.extend(vec8(&[7u8; 16]));
    v
}

/// A KeyPackage in an MLSMessage with a basic credential; filler keys.
fn key_package(identity: &str, signature_key: &[u8]) -> Vec<u8> {
    let mut v = vec![];
    v.extend_from_slice(&1u16.to_be_bytes());
    v.extend_from_slice(&5u16.to_be_bytes());
    v.extend_from_slice(&1u16.to_be_bytes());
    v.extend_from_slice(&1u16.to_be_bytes());
    v.extend(vec8(&[1u8; 32]));
    v.extend(vec8(&[2u8; 32]));
    v.extend(vec8(signature_key));
    v.extend_from_slice(&1u16.to_be_bytes());
    v.extend(vec8(identity.as_bytes()));
    v.extend(vec8(&1u16.to_be_bytes()));
    v.extend(vec8(&1u16.to_be_bytes()));
    v.extend(varint(0));
    v.extend(varint(0));
    v.extend(vec8(&1u16.to_be_bytes()));
    v.push(1);
    v.extend_from_slice(&0u64.to_be_bytes());
    v.extend_from_slice(&u64::MAX.to_be_bytes());
    v.extend(varint(0));
    v.extend(vec8(&[3u8; 64]));
    v.extend(varint(0));
    v.extend(vec8(&[3u8; 64]));
    v
}

fn relay_opts() -> Opts {
    Opts {
        tweak: Box::new(|cfg| {
            cfg.relay = Some(RelayConfig::default());
            cfg.auth.argon = common::auth::cheap();
            cfg.web_client = Some(common::call_client());
        }),
        ..Opts::default()
    }
}

async fn a_server() -> TestServer {
    TestServer::start_with(relay_opts()).await
}

/// A server whose clock stands still, so no rate limit refills mid-test.
async fn a_still_server() -> TestServer {
    TestServer::start_with_clock(common::convs_people::clock(), relay_opts()).await
}

async fn device_id(c: &Client) -> String {
    let s: Value = c.get("/v1/session").await.expect(200).json();
    s["device_id"].as_str().expect("device_id").to_owned()
}

async fn identity(c: &Client, fill: u8) {
    c.put_json(
        "/v1/devices/current/call-identity",
        &json!({ "public_key": b64(&[fill; 32]) }),
    )
    .await
    .expect(204);
}

fn e2ee_body() -> Value {
    json!({ "suite": SUITE, "create": true })
}

async fn start_e2ee_call(a: &Client, conv: &str) -> (String, Vec<u8>) {
    let r = a.call_start(conv, &json!({ "e2ee": e2ee_body() })).await;
    r.expect(201);
    let v = r.json();
    (
        v["call"]["id"].as_str().expect("call id").to_owned(),
        unb64(v["join"]["e2ee"]["group_id"].as_str().expect("group id")),
    )
}

async fn join_e2ee(c: &Client, call: &str) -> Value {
    let r = c
        .wpost(
            &format!("/calls/{call}/join"),
            &json!({ "e2ee": e2ee_body() }),
        )
        .await;
    r.expect(200);
    r.json()
}

async fn roster_devices(c: &Client, call: &str) -> Vec<String> {
    let v: Value = c.wget(&format!("/calls/{call}")).await.expect(200).json();
    v["roster"]
        .as_array()
        .expect("a roster")
        .iter()
        .map(|r| r["device"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn link_path(call: &str) -> String {
    format!("/calls/{call}/guest-links")
}

async fn code(c: &Client, call: &str) -> String {
    let r = c.wpost(&link_path(call), &json!({})).await;
    r.expect(201);
    let v = r.json();
    v["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned()
}

async fn enter(srv: &TestServer, code: &str, name: &str) -> common::http::Resp {
    Client::raw(&srv.base, "")
        .post_json(
            &format!("/v1/call-guests/{code}"),
            &json!({ "display_name": name }),
        )
        .await
}

async fn a_guest(srv: &TestServer, code: &str) -> (String, String) {
    let r = enter(srv, code, "Kit").await;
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

async fn frame_of(ws: &mut WsStream, ty: &str) -> Value {
    for _ in 0..10 {
        match tokio::time::timeout(Duration::from_secs(5), ws.next()).await {
            Ok(Some(Ok(Ws::Text(t)))) => {
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                if v["type"] == ty {
                    return v;
                }
            }
            Ok(Some(Ok(_))) => {}
            other => panic!("no `{ty}` frame: {other:?}"),
        }
    }
    panic!("no `{ty}` frame arrived");
}

/// `Some(code)` when the socket closes within two seconds (`1006` for a
/// dropped connection), `None` when it stays open.
async fn closed_within(ws: &mut WsStream) -> Option<u16> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(left, ws.next()).await {
            Err(_) => return None,
            Ok(None) | Ok(Some(Err(_))) => return Some(1006),
            Ok(Some(Ok(Ws::Close(f)))) => return Some(f.map_or(1005, |f| u16::from(f.code))),
            Ok(Some(Ok(_))) => {}
        }
    }
}

/// A call with a waiting guest whose socket is open and past `waiting`.
async fn waiting_guest(srv: &TestServer, a: &Client) -> (String, String, WsStream) {
    let conv = a.create_channel("sec", "channel", &[&a.user_id]).await;
    identity(a, 1).await;
    let (call, _) = start_e2ee_call(a, &conv.id).await;
    let code = code(a, &call).await;
    let (guest, secret) = a_guest(srv, &code).await;
    let mut ws = open_guest(srv, &secret).await;
    frame_of(&mut ws, "waiting").await;
    (call, guest, ws)
}

#[tokio::test]
async fn an_oversized_guest_frame_closes_the_socket() {
    let srv = a_server().await;
    let a = srv.client("alice").await;
    let (_, _, mut ws) = waiting_guest(&srv, &a).await;
    // A guest sends key packages of at most 4 KiB; 16 KiB is never one.
    let pad = "x".repeat(16 * 1024);
    let _ = ws
        .send(Ws::Text(
            json!({ "type": "noise", "pad": pad }).to_string().into(),
        ))
        .await;
    assert!(
        closed_within(&mut ws).await.is_some(),
        "a 16 KiB frame must close the guest socket"
    );
}

#[tokio::test]
async fn a_flood_of_guest_frames_closes_the_socket() {
    let srv = a_server().await;
    let a = srv.client("alice").await;
    let (_, _, mut ws) = waiting_guest(&srv, &a).await;
    for _ in 0..200 {
        if ws
            .send(Ws::Text(json!({ "type": "noise" }).to_string().into()))
            .await
            .is_err()
        {
            break;
        }
    }
    assert_eq!(closed_within(&mut ws).await, Some(1008));
}

#[tokio::test]
async fn a_sixth_guest_key_package_in_a_minute_closes_the_socket() {
    let srv = a_still_server().await;
    let a = srv.client("alice").await;
    let (_, guest, mut ws) = waiting_guest(&srv, &a).await;
    let kp = b64(&key_package(&format!("guest:{guest}"), &[4u8; 32]));
    let frame = json!({ "type": "key_package", "key_package": kp }).to_string();
    for _ in 0..5 {
        ws.send(Ws::Text(frame.clone().into())).await.unwrap();
    }
    assert_eq!(
        closed_within(&mut ws).await,
        None,
        "five are within the limit"
    );
    ws.send(Ws::Text(frame.into())).await.unwrap();
    assert_eq!(closed_within(&mut ws).await, Some(1008));
}

#[tokio::test]
async fn a_call_has_at_most_twenty_live_guest_links() {
    let srv = a_server().await;
    let a = srv.client("alice").await;
    let conv = a.create_channel("links", "channel", &[&a.user_id]).await;
    let r = a.call_start(&conv.id, &json!({})).await;
    r.expect(201);
    let call = r.json()["call"]["id"].as_str().unwrap().to_owned();
    let mut ids = vec![];
    for _ in 0..20 {
        let r = a.wpost(&link_path(&call), &json!({})).await;
        r.expect(201);
        ids.push(r.json()["id"].as_str().unwrap().to_owned());
    }
    let e = a
        .wpost(&link_path(&call), &json!({}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    assert_eq!(e.error.detail["limit"], "guest_links", "{e:?}");
    // A revoked link frees its place.
    a.wdelete(&format!("{}/{}", link_path(&call), ids[0]))
        .await
        .expect(204);
    a.wpost(&link_path(&call), &json!({})).await.expect(201);
}

#[tokio::test]
async fn a_call_has_at_most_twenty_five_live_guests() {
    let srv = a_server().await;
    let a = srv.client("alice").await;
    let conv = a.create_channel("guests", "channel", &[&a.user_id]).await;
    let r = a.call_start(&conv.id, &json!({})).await;
    r.expect(201);
    let call = r.json()["call"]["id"].as_str().unwrap().to_owned();
    let mut codes = vec![];
    for _ in 0..3 {
        codes.push(code(&a, &call).await);
    }
    let mut first = None;
    for n in 0..25 {
        let (g, _) = a_guest(&srv, &codes[n / 10]).await;
        first.get_or_insert(g);
    }
    let e = enter(&srv, &codes[2], "Kit")
        .await
        .expect_error(409, ErrorCode::Conflict);
    assert_eq!(e.error.detail["limit"], "guests", "{e:?}");
    // A denied guest is no longer live.
    let g = first.unwrap();
    a.wpost(&format!("/calls/{call}/guests/{g}/deny"), &json!({}))
        .await
        .expect(204);
    enter(&srv, &codes[2], "Kit").await.expect(201);
}

#[tokio::test]
async fn a_revoked_device_leaves_the_group_of_a_person_who_stays() {
    let srv = a_server().await;
    let a = srv.client("alice").await;
    common::auth::give_password(&srv, "alice", "pw-alice-123");
    let second = common::auth::sign_in(&srv, "alice", "pw-alice-123").await;
    let a2 = second.client(&srv).await;
    let conv = a.create_channel("devices", "channel", &[&a.user_id]).await;
    identity(&a, 1).await;
    identity(&a2, 2).await;
    let (call, _) = start_e2ee_call(&a, &conv.id).await;
    join_e2ee(&a2, &call).await;
    let first = device_id(&a).await;
    assert!(
        roster_devices(&a, &call).await.contains(&second.device_id),
        "both devices are in the group"
    );
    a.delete(&format!("/v1/devices/{}", second.device_id))
        .await
        .expect(204);
    let roster = roster_devices(&a, &call).await;
    assert_eq!(roster, vec![first], "the revoked device is off the roster");
}

#[tokio::test]
async fn one_devices_lost_commits_do_not_spend_the_calls_commit_rate() {
    let srv = a_still_server().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let conv = a.create_channel("rate", "channel", &[&b.user_id]).await;
    identity(&a, 1).await;
    identity(&b, 2).await;
    let (call, group) = start_e2ee_call(&a, &conv.id).await;
    join_e2ee(&b, &call).await;
    let path = format!("/calls/{call}/e2ee/commits");
    // Bob keeps posting commits for an epoch that is not current: each loses
    // the compare-and-set, then he is rate limited himself.
    let stale = json!({ "epoch": 5, "commit": b64(&mls_commit(&group, 5)) });
    let mut statuses = vec![];
    for _ in 0..12 {
        statuses.push(b.wpost(&path, &stale).await.status);
    }
    assert!(statuses[..10].iter().all(|s| *s == 409), "{statuses:?}");
    assert_eq!(statuses[11], 429, "{statuses:?}");
    // Alice's commit for the current epoch still goes through.
    a.wpost(
        &path,
        &json!({ "epoch": 0, "commit": b64(&mls_commit(&group, 0)) }),
    )
    .await
    .expect(204);
}
