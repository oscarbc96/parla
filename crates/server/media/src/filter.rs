//! The per-packet filter of the relay (spec 8.6.3) and the packets the relay
//! itself writes. Pure functions over bytes: no clock, no state.

use bytes::Bytes;
use protobuf::Message;
use videocall_types::SYSTEM_USER_ID;
use videocall_types::protos::media_packet::MediaPacket;
use videocall_types::protos::media_packet::media_packet::MediaType;
use videocall_types::protos::meeting_packet::MeetingPacket;
use videocall_types::protos::meeting_packet::meeting_packet::MeetingEventType;
use videocall_types::protos::packet_wrapper::PacketWrapper;
use videocall_types::protos::packet_wrapper::packet_wrapper::PacketType;

/// Why a packet was not forwarded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dropped {
    /// Not a packet of the wire format, or of a type the relay does not know.
    Unknown,
    /// The packet claims a sender other than the ticket's person.
    Spoofed,
    /// A packet only the server may send.
    ServerOnly,
    /// A key-exchange packet (spec 8.6.8).
    Key,
    /// The person has no right to publish (or to share a screen).
    NoRight,
    /// Media without an SFrame header while the call is end-to-end encrypted
    /// (design D 9).
    Plain,
    /// Meant for the server, not for other participants.
    NotForwarded,
    /// An audio or heartbeat packet larger than such a packet ever is.
    Oversized,
    /// A keyframe request that names nobody.
    NoTarget,
}

/// The raw `media_type` of a control packet (pointers and remote control,
/// P 9.5.4): an extension value outside the enum of `videocall-types`, whose
/// clients drop it as unknown.
pub const CONTROL_MEDIA_TYPE: i32 = 64;
/// The largest control packet relayed, bytes of the media packet.
pub const MAX_CONTROL_BYTES: usize = 1024;

/// The relay's identity of a guest from a link is `guest:<id>` (spec 8.6.7).
pub fn is_guest(user: &str) -> bool {
    user.starts_with("guest:")
}

/// The largest audio packet relayed, bytes of the media packet: an Opus
/// frame of 120 ms at its highest bitrate is under 8 KiB.
pub const MAX_AUDIO_BYTES: usize = 8 * 1024;
/// The largest heartbeat relayed, bytes of the media packet.
pub const MAX_HEARTBEAT_BYTES: usize = 4 * 1024;

/// What a media packet carries, for the limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Audio,
    Video,
    Screen,
    /// The heartbeat says what the sender is sending now.
    Heartbeat {
        video: bool,
        screen: bool,
    },
    /// A keyframe request; `screen` when it asks for the screen stream.
    KeyframeRequest {
        screen: bool,
    },
    /// Pointers and remote control (P 9.5.4): sealed, between members only.
    Control,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Send to the other sessions of the room (or the target's, when set).
    Forward {
        bytes: Bytes,
        kind: Kind,
        target: Option<String>,
    },
    /// Answer to the sender only; not forwarded.
    Reply(Bytes),
    Drop(Dropped),
    /// End the session with this close code.
    Close(u16),
}

/// Who sent the packet, as the server knows it.
#[derive(Clone, Copy, Debug)]
pub struct Sender<'a> {
    pub user: &'a str,
    pub session: u64,
    pub publish: bool,
    pub screen: bool,
    pub max_packet: usize,
    /// The call is end-to-end encrypted: audio, video, screen and heartbeat
    /// payloads must start with an SFrame header.
    pub sframe: bool,
    /// A guest from a link: no control packets either way.
    pub guest: bool,
    /// A webinar attendee (P 9.5.5): no media, heartbeat or control packet
    /// of theirs is relayed; they still measure RTT and ask for keyframes.
    pub audience: bool,
}

fn encode(w: &PacketWrapper) -> Option<Bytes> {
    w.write_to_bytes().ok().map(Bytes::from)
}

/// Checks one packet from a client and stamps it with who really sent it.
pub fn inspect(from: Sender<'_>, raw: &[u8]) -> Verdict {
    if raw.len() > from.max_packet {
        return Verdict::Close(parla_protocol::CLOSE_MEDIA_PACKET);
    }
    let Ok(mut w) = PacketWrapper::parse_from_bytes(raw) else {
        return Verdict::Drop(Dropped::Unknown);
    };
    let me = from.user.as_bytes();
    if !w.user_id.is_empty() && w.user_id != me {
        return Verdict::Drop(Dropped::Spoofed);
    }
    w.user_id = me.to_vec();
    w.session_id = from.session;
    let Ok(ty) = w.packet_type.enum_value() else {
        return Verdict::Drop(Dropped::Unknown);
    };
    match ty {
        PacketType::MEDIA => media(from, w),
        // Neither client reads them (the desktop ignores them, the guest
        // page turns them off); relayed, they were a channel to everyone.
        PacketType::DIAGNOSTICS => Verdict::Drop(Dropped::NotForwarded),
        PacketType::RSA_PUB_KEY | PacketType::AES_KEY => Verdict::Drop(Dropped::Key),
        PacketType::CONGESTION | PacketType::SESSION_ASSIGNED | PacketType::MEETING => {
            Verdict::Drop(Dropped::ServerOnly)
        }
        PacketType::CONNECTION | PacketType::HEALTH => Verdict::Drop(Dropped::NotForwarded),
        PacketType::PACKET_TYPE_UNKNOWN => Verdict::Drop(Dropped::Unknown),
    }
}

fn forward(w: &PacketWrapper, kind: Kind, target: Option<String>) -> Verdict {
    match encode(w) {
        Some(bytes) => Verdict::Forward {
            bytes,
            kind,
            target,
        },
        None => Verdict::Drop(Dropped::Unknown),
    }
}

fn media(from: Sender<'_>, mut w: PacketWrapper) -> Verdict {
    let Ok(mut m) = MediaPacket::parse_from_bytes(&w.data) else {
        return Verdict::Drop(Dropped::Unknown);
    };
    if m.media_type.value() == CONTROL_MEDIA_TYPE {
        return control(from, &w, &m);
    }
    let Ok(mt) = m.media_type.enum_value() else {
        return Verdict::Drop(Dropped::Unknown);
    };
    let me = from.user.as_bytes();
    if mt == MediaType::KEYFRAME_REQUEST {
        return keyframe_request(from, &m);
    }
    // Every other media packet is from the person who sent it.
    if !m.user_id.is_empty() && m.user_id != me {
        return Verdict::Drop(Dropped::Spoofed);
    }
    m.user_id = me.to_vec();
    let cap = match mt {
        MediaType::AUDIO => MAX_AUDIO_BYTES,
        MediaType::HEARTBEAT => MAX_HEARTBEAT_BYTES,
        _ => usize::MAX,
    };
    if w.data.len() > cap {
        return Verdict::Drop(Dropped::Oversized);
    }
    let kind = match mt {
        MediaType::AUDIO => Kind::Audio,
        MediaType::VIDEO => Kind::Video,
        MediaType::SCREEN => Kind::Screen,
        MediaType::HEARTBEAT => {
            let h = m.heartbeat_metadata.as_ref();
            Kind::Heartbeat {
                video: h.is_some_and(|h| h.video_enabled),
                screen: h.is_some_and(|h| h.screen_enabled),
            }
        }
        MediaType::RTT => {
            // Answered by the server, never forwarded.
            return match encode(&w) {
                Some(b) => Verdict::Reply(b),
                None => Verdict::Drop(Dropped::Unknown),
            };
        }
        MediaType::KEYFRAME_REQUEST | MediaType::MEDIA_TYPE_UNKNOWN => {
            return Verdict::Drop(Dropped::Unknown);
        }
    };
    if from.sframe
        && matches!(
            kind,
            Kind::Audio | Kind::Video | Kind::Screen | Kind::Heartbeat { .. }
        )
        && !super::sframe::well_formed(&m.data)
    {
        return Verdict::Drop(Dropped::Plain);
    }
    let needs = match kind {
        Kind::Audio | Kind::Video => from.publish && !from.audience,
        Kind::Screen => from.publish && from.screen && !from.audience,
        Kind::Heartbeat { .. } => !from.audience,
        _ => true,
    };
    if !needs {
        return Verdict::Drop(Dropped::NoRight);
    }
    match m.write_to_bytes() {
        Ok(b) => w.data = b,
        Err(_) => return Verdict::Drop(Dropped::Unknown),
    }
    forward(&w, kind, None)
}

/// A keyframe request names the sender it asks (in `user_id`) and, from the
/// browser library, the stream (`VIDEO` or `SCREEN` in `data`). It is
/// written again from those alone: nothing else the requester put in it
/// reaches the target. The relay checks the target is in the call.
fn keyframe_request(from: Sender<'_>, m: &MediaPacket) -> Verdict {
    if m.user_id.is_empty() {
        return Verdict::Drop(Dropped::NoTarget);
    }
    let Ok(target) = String::from_utf8(m.user_id.clone()) else {
        return Verdict::Drop(Dropped::NoTarget);
    };
    let stream = match m.data.as_slice() {
        b"VIDEO" | b"SCREEN" => m.data.clone(),
        _ => vec![],
    };
    let screen = stream == b"SCREEN";
    let bare = MediaPacket {
        media_type: MediaType::KEYFRAME_REQUEST.into(),
        user_id: m.user_id.clone(),
        data: stream,
        ..Default::default()
    };
    let Ok(data) = bare.write_to_bytes() else {
        return Verdict::Drop(Dropped::Unknown);
    };
    let w = PacketWrapper {
        packet_type: PacketType::MEDIA.into(),
        user_id: from.user.as_bytes().to_vec(),
        session_id: from.session,
        data,
        ..Default::default()
    };
    forward(&w, Kind::KeyframeRequest { screen }, Some(target))
}

/// A control packet (P 9.5.4) names its target in `user_id`, or nobody for
/// every member. Its `data` is always an SFrame frame, encrypted call or not;
/// the relay reads nothing else of it. It is written again with the sender
/// in `user_id` (the target travels beside it, in the verdict) and the sealed
/// `data`, so nothing else the sender put in it reaches anyone.
fn control(from: Sender<'_>, w: &PacketWrapper, m: &MediaPacket) -> Verdict {
    if from.guest || from.audience {
        return Verdict::Drop(Dropped::NoRight);
    }
    if w.data.len() > MAX_CONTROL_BYTES {
        return Verdict::Drop(Dropped::Oversized);
    }
    if !super::sframe::well_formed(&m.data) {
        return Verdict::Drop(Dropped::Plain);
    }
    let target = if m.user_id.is_empty() {
        None
    } else {
        match String::from_utf8(m.user_id.clone()) {
            Ok(t) => Some(t),
            Err(_) => return Verdict::Drop(Dropped::NoTarget),
        }
    };
    let bare = MediaPacket {
        media_type: protobuf::EnumOrUnknown::from_i32(CONTROL_MEDIA_TYPE),
        user_id: from.user.as_bytes().to_vec(),
        data: m.data.clone(),
        ..Default::default()
    };
    let Ok(data) = bare.write_to_bytes() else {
        return Verdict::Drop(Dropped::Unknown);
    };
    let w = PacketWrapper {
        packet_type: PacketType::MEDIA.into(),
        user_id: from.user.as_bytes().to_vec(),
        session_id: from.session,
        data,
        ..Default::default()
    };
    forward(&w, Kind::Control, target)
}

// ------------------------------------------------------- packets of the relay

/// Tells a new session its id.
pub fn session_assigned(session: u64) -> Bytes {
    let w = PacketWrapper {
        packet_type: PacketType::SESSION_ASSIGNED.into(),
        user_id: SYSTEM_USER_ID.as_bytes().to_vec(),
        session_id: session,
        ..Default::default()
    };
    encode(&w).unwrap_or_default()
}

/// Tells a sender that `receiver` is dropping its packets (so its rate
/// control steps down). Addressed to the sender's session.
pub fn congestion(receiver: &str, sender_session: u64) -> Bytes {
    let w = PacketWrapper {
        packet_type: PacketType::CONGESTION.into(),
        user_id: receiver.as_bytes().to_vec(),
        session_id: sender_session,
        ..Default::default()
    };
    encode(&w).unwrap_or_default()
}

/// A meeting event the browser library understands.
pub fn meeting(event: MeetingEventType, room: &str, user: &str, count: i64) -> Bytes {
    let m = MeetingPacket {
        event_type: event.into(),
        room_id: room.to_owned(),
        target_user_id: user.as_bytes().to_vec(),
        participant_count: count,
        ..Default::default()
    };
    let w = PacketWrapper {
        packet_type: PacketType::MEETING.into(),
        user_id: SYSTEM_USER_ID.as_bytes().to_vec(),
        data: m.write_to_bytes().unwrap_or_default(),
        ..Default::default()
    };
    encode(&w).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use videocall_types::protos::media_packet::HeartbeatMetadata;

    const SENDER: Sender<'static> = Sender {
        user: "u_alice",
        session: 7,
        publish: true,
        screen: true,
        max_packet: 1024,
        sframe: false,
        guest: false,
        audience: false,
    };

    fn media_packet(mt: MediaType, user: &str, data: &[u8]) -> Vec<u8> {
        let m = MediaPacket {
            media_type: mt.into(),
            user_id: user.as_bytes().to_vec(),
            data: data.to_vec(),
            ..Default::default()
        };
        wrapper(PacketType::MEDIA, user, m.write_to_bytes().unwrap())
    }

    fn wrapper(ty: PacketType, user: &str, data: Vec<u8>) -> Vec<u8> {
        PacketWrapper {
            packet_type: ty.into(),
            user_id: user.as_bytes().to_vec(),
            session_id: 99,
            data,
            ..Default::default()
        }
        .write_to_bytes()
        .unwrap()
    }

    fn forwarded(v: Verdict) -> (PacketWrapper, Kind) {
        match v {
            Verdict::Forward { bytes, kind, .. } => {
                (PacketWrapper::parse_from_bytes(&bytes).unwrap(), kind)
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn identity_is_stamped_by_the_server() {
        for claim in ["", "u_alice"] {
            let (w, kind) = forwarded(inspect(
                SENDER,
                &media_packet(MediaType::AUDIO, claim, b"x"),
            ));
            assert_eq!(kind, Kind::Audio);
            assert_eq!(w.user_id, b"u_alice");
            assert_eq!(w.session_id, 7, "the client's session id is replaced");
            let m = MediaPacket::parse_from_bytes(&w.data).unwrap();
            assert_eq!(m.user_id, b"u_alice");
        }
    }

    #[test]
    fn a_claimed_sender_that_is_someone_else_is_dropped() {
        let v = inspect(SENDER, &media_packet(MediaType::AUDIO, "u_bob", b"x"));
        assert_eq!(v, Verdict::Drop(Dropped::Spoofed));
        // The inner packet too: the wrapper says Alice, the media says Bob.
        let inner = MediaPacket {
            media_type: MediaType::VIDEO.into(),
            user_id: b"u_bob".to_vec(),
            ..Default::default()
        };
        let raw = wrapper(
            PacketType::MEDIA,
            "u_alice",
            inner.write_to_bytes().unwrap(),
        );
        assert_eq!(inspect(SENDER, &raw), Verdict::Drop(Dropped::Spoofed));
    }

    #[test]
    fn packets_only_the_server_sends_or_keys_are_dropped() {
        for (ty, why) in [
            (PacketType::CONGESTION, Dropped::ServerOnly),
            (PacketType::SESSION_ASSIGNED, Dropped::ServerOnly),
            (PacketType::MEETING, Dropped::ServerOnly),
            (PacketType::RSA_PUB_KEY, Dropped::Key),
            (PacketType::AES_KEY, Dropped::Key),
            (PacketType::PACKET_TYPE_UNKNOWN, Dropped::Unknown),
            (PacketType::HEALTH, Dropped::NotForwarded),
        ] {
            assert_eq!(
                inspect(SENDER, &wrapper(ty, "", vec![1])),
                Verdict::Drop(why),
                "{ty:?}"
            );
        }
    }

    #[test]
    fn garbage_and_unknown_media_types_are_dropped_and_oversize_closes() {
        assert_eq!(
            inspect(SENDER, &[0xff, 0xff, 0xff]),
            Verdict::Drop(Dropped::Unknown)
        );
        assert_eq!(
            inspect(SENDER, &wrapper(PacketType::MEDIA, "", vec![0xff, 0xff])),
            Verdict::Drop(Dropped::Unknown)
        );
        assert_eq!(
            inspect(
                SENDER,
                &media_packet(MediaType::MEDIA_TYPE_UNKNOWN, "", b"")
            ),
            Verdict::Drop(Dropped::Unknown)
        );
        assert_eq!(
            inspect(SENDER, &vec![0u8; 1025]),
            Verdict::Close(parla_protocol::CLOSE_MEDIA_PACKET)
        );
    }

    #[test]
    fn publishing_needs_the_right() {
        let viewer = Sender {
            publish: false,
            ..SENDER
        };
        for mt in [MediaType::AUDIO, MediaType::VIDEO, MediaType::SCREEN] {
            assert_eq!(
                inspect(viewer, &media_packet(mt, "", b"x")),
                Verdict::Drop(Dropped::NoRight)
            );
        }
        // A viewer still heartbeats and asks for keyframes.
        assert!(matches!(
            inspect(viewer, &media_packet(MediaType::HEARTBEAT, "", b"")),
            Verdict::Forward { .. }
        ));
        let no_screen = Sender {
            screen: false,
            ..SENDER
        };
        assert_eq!(
            inspect(no_screen, &media_packet(MediaType::SCREEN, "", b"x")),
            Verdict::Drop(Dropped::NoRight)
        );
        assert!(matches!(
            inspect(no_screen, &media_packet(MediaType::VIDEO, "", b"x")),
            Verdict::Forward { .. }
        ));
    }

    #[test]
    fn an_attendee_sends_nothing_but_rtt_and_keyframe_requests() {
        let attendee = Sender {
            publish: false,
            screen: false,
            audience: true,
            ..SENDER
        };
        for mt in [
            MediaType::AUDIO,
            MediaType::VIDEO,
            MediaType::SCREEN,
            MediaType::HEARTBEAT,
        ] {
            assert_eq!(
                inspect(attendee, &media_packet(mt, "", b"x")),
                Verdict::Drop(Dropped::NoRight),
                "{mt:?}"
            );
        }
        assert_eq!(
            inspect(attendee, &control_packet("", &sealed(40))),
            Verdict::Drop(Dropped::NoRight)
        );
        assert!(matches!(
            inspect(attendee, &media_packet(MediaType::RTT, "", b"")),
            Verdict::Reply(_)
        ));
        let ask = MediaPacket {
            media_type: MediaType::KEYFRAME_REQUEST.into(),
            user_id: b"u_bob".to_vec(),
            data: b"SCREEN".to_vec(),
            ..Default::default()
        };
        assert!(matches!(
            inspect(
                attendee,
                &wrapper(PacketType::MEDIA, "", ask.write_to_bytes().unwrap())
            ),
            Verdict::Forward {
                kind: Kind::KeyframeRequest { screen: true },
                ..
            }
        ));
    }

    #[test]
    fn an_encrypted_call_drops_media_without_an_sframe_header() {
        let e2ee = Sender {
            sframe: true,
            ..SENDER
        };
        let sealed = {
            let mut v = vec![0b0000_0001u8];
            v.extend_from_slice(&[0u8; 16]);
            v
        };
        for mt in [
            MediaType::AUDIO,
            MediaType::VIDEO,
            MediaType::SCREEN,
            MediaType::HEARTBEAT,
        ] {
            assert_eq!(
                inspect(e2ee, &media_packet(mt, "", b"readable")),
                Verdict::Drop(Dropped::Plain),
                "{mt:?}"
            );
            assert!(
                matches!(
                    inspect(e2ee, &media_packet(mt, "", &sealed)),
                    Verdict::Forward { .. }
                ),
                "{mt:?}"
            );
        }
        // Requests and probes are not media payloads.
        let ask = MediaPacket {
            media_type: MediaType::KEYFRAME_REQUEST.into(),
            user_id: b"u_bob".to_vec(),
            ..Default::default()
        };
        assert!(matches!(
            inspect(
                e2ee,
                &wrapper(PacketType::MEDIA, "", ask.write_to_bytes().unwrap())
            ),
            Verdict::Forward { .. }
        ));
        assert!(matches!(
            inspect(e2ee, &media_packet(MediaType::RTT, "", b"")),
            Verdict::Reply(_)
        ));
        assert_eq!(
            inspect(e2ee, &wrapper(PacketType::DIAGNOSTICS, "", b"x".to_vec())),
            Verdict::Drop(Dropped::NotForwarded)
        );
        // Without E2EE the same plain frame is forwarded, as before.
        assert!(matches!(
            inspect(SENDER, &media_packet(MediaType::AUDIO, "", b"readable")),
            Verdict::Forward { .. }
        ));
    }

    #[test]
    fn round_trip_probes_are_answered_and_keyframe_requests_are_aimed() {
        let v = inspect(SENDER, &media_packet(MediaType::RTT, "", b"t"));
        assert!(matches!(v, Verdict::Reply(_)), "{v:?}");
        let inner = MediaPacket {
            media_type: MediaType::KEYFRAME_REQUEST.into(),
            user_id: b"u_bob".to_vec(),
            ..Default::default()
        };
        let v = inspect(
            SENDER,
            &wrapper(PacketType::MEDIA, "", inner.write_to_bytes().unwrap()),
        );
        let Verdict::Forward {
            target,
            kind,
            bytes,
        } = v
        else {
            panic!("{v:?}")
        };
        assert_eq!(
            (kind, target.as_deref()),
            (Kind::KeyframeRequest { screen: false }, Some("u_bob"))
        );
        // The requester is the wrapper's sender; the target stays in the packet.
        let w = PacketWrapper::parse_from_bytes(&bytes).unwrap();
        assert_eq!(w.user_id, b"u_alice");
        let m = MediaPacket::parse_from_bytes(&w.data).unwrap();
        assert_eq!(m.user_id, b"u_bob");
    }

    #[test]
    fn heartbeats_say_what_the_sender_sends() {
        let m = MediaPacket {
            media_type: MediaType::HEARTBEAT.into(),
            heartbeat_metadata: Some(HeartbeatMetadata {
                video_enabled: true,
                screen_enabled: false,
                ..Default::default()
            })
            .into(),
            ..Default::default()
        };
        let raw = wrapper(PacketType::MEDIA, "", m.write_to_bytes().unwrap());
        let (_, kind) = forwarded(inspect(SENDER, &raw));
        assert_eq!(
            kind,
            Kind::Heartbeat {
                video: true,
                screen: false
            }
        );
    }

    #[test]
    fn the_packets_of_the_relay_parse() {
        let w = PacketWrapper::parse_from_bytes(&session_assigned(5)).unwrap();
        assert_eq!(
            (w.packet_type.enum_value(), w.session_id),
            (Ok(PacketType::SESSION_ASSIGNED), 5)
        );
        let w = PacketWrapper::parse_from_bytes(&congestion("u_bob", 9)).unwrap();
        assert_eq!(
            (w.packet_type.enum_value(), w.session_id, w.user_id),
            (Ok(PacketType::CONGESTION), 9, b"u_bob".to_vec())
        );
        let w = PacketWrapper::parse_from_bytes(&meeting(
            MeetingEventType::PARTICIPANT_LEFT,
            "c1",
            "u_bob",
            2,
        ))
        .unwrap();
        let m = MeetingPacket::parse_from_bytes(&w.data).unwrap();
        assert_eq!(
            m.event_type.enum_value(),
            Ok(MeetingEventType::PARTICIPANT_LEFT)
        );
        assert_eq!(m.target_user_id, b"u_bob");
    }

    /// A control packet (P 9.5.4): raw media type 64, a sealed `data`.
    fn control_packet(target: &str, data: &[u8]) -> Vec<u8> {
        let m = MediaPacket {
            media_type: protobuf::EnumOrUnknown::from_i32(CONTROL_MEDIA_TYPE),
            user_id: target.as_bytes().to_vec(),
            data: data.to_vec(),
            frame_type: "junk".into(),
            ..Default::default()
        };
        wrapper(PacketType::MEDIA, "", m.write_to_bytes().unwrap())
    }

    fn sealed(n: usize) -> Vec<u8> {
        let mut v = vec![0b0000_0001u8];
        v.extend(std::iter::repeat_n(
            0xa5,
            n.max(super::super::sframe::TAG_BYTES),
        ));
        v
    }

    #[test]
    fn media_type_64_is_a_control_packet() {
        let (w, kind) = forwarded(inspect(SENDER, &control_packet("", &sealed(40))));
        assert_eq!(kind, Kind::Control);
        let m = MediaPacket::parse_from_bytes(&w.data).unwrap();
        assert_eq!(m.media_type.value(), CONTROL_MEDIA_TYPE);
        assert_eq!(m.user_id, b"u_alice");
        assert_eq!(m.data, sealed(40), "the sealed frame is byte for byte");
        assert!(m.frame_type.is_empty(), "nothing else is passed on");
        assert_eq!((w.user_id.as_slice(), w.session_id), (&b"u_alice"[..], 7));
        // Other values outside the enum stay unknown.
        let mut other = MediaPacket::parse_from_bytes(
            &PacketWrapper::parse_from_bytes(&control_packet("", &sealed(40)))
                .unwrap()
                .data,
        )
        .unwrap();
        other.media_type = protobuf::EnumOrUnknown::from_i32(65);
        let raw = wrapper(PacketType::MEDIA, "", other.write_to_bytes().unwrap());
        assert_eq!(inspect(SENDER, &raw), Verdict::Drop(Dropped::Unknown));
    }

    #[test]
    fn a_control_packet_from_a_guest_is_dropped() {
        let guest = Sender {
            user: "guest:cg_1",
            guest: true,
            ..SENDER
        };
        assert_eq!(
            inspect(guest, &control_packet("", &sealed(40))),
            Verdict::Drop(Dropped::NoRight)
        );
        assert_eq!(
            inspect(guest, &control_packet("u_bob", &sealed(40))),
            Verdict::Drop(Dropped::NoRight)
        );
        assert!(is_guest("guest:cg_1") && !is_guest("u_bob"));
    }

    #[test]
    fn a_plain_control_packet_is_dropped_even_without_e2ee() {
        for sender in [
            SENDER,
            Sender {
                sframe: true,
                ..SENDER
            },
        ] {
            for data in [&b""[..], b"pointer at 10,10", &[0u8; 16]] {
                assert_eq!(
                    inspect(sender, &control_packet("", data)),
                    Verdict::Drop(Dropped::Plain),
                    "{data:?}"
                );
            }
        }
    }

    #[test]
    fn a_control_packet_over_one_kib_is_dropped() {
        let big = Sender {
            max_packet: 64 * 1024,
            ..SENDER
        };
        assert!(matches!(
            inspect(big, &control_packet("u_bob", &sealed(900))),
            Verdict::Forward { .. }
        ));
        assert_eq!(
            inspect(big, &control_packet("u_bob", &sealed(MAX_CONTROL_BYTES))),
            Verdict::Drop(Dropped::Oversized)
        );
    }

    #[test]
    fn a_control_packet_with_a_target_is_aimed_and_says_who_sent_it() {
        let v = inspect(SENDER, &control_packet("u_bob", &sealed(40)));
        let Verdict::Forward {
            bytes,
            kind,
            target,
        } = v
        else {
            panic!("{v:?}")
        };
        assert_eq!((kind, target.as_deref()), (Kind::Control, Some("u_bob")));
        let w = PacketWrapper::parse_from_bytes(&bytes).unwrap();
        assert_eq!(w.user_id, b"u_alice");
        let m = MediaPacket::parse_from_bytes(&w.data).unwrap();
        assert_eq!(
            m.user_id, b"u_alice",
            "the target is replaced by the sender"
        );
        // Without a target, for every member.
        let Verdict::Forward { target, .. } = inspect(SENDER, &control_packet("", &sealed(40)))
        else {
            panic!()
        };
        assert_eq!(target, None);
        // A wrapper claiming someone else is still a forgery.
        let m = MediaPacket {
            media_type: protobuf::EnumOrUnknown::from_i32(CONTROL_MEDIA_TYPE),
            data: sealed(40),
            ..Default::default()
        };
        let raw = wrapper(PacketType::MEDIA, "u_bob", m.write_to_bytes().unwrap());
        assert_eq!(inspect(SENDER, &raw), Verdict::Drop(Dropped::Spoofed));
    }
}
