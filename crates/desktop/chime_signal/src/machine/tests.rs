use super::*;
use crate::codec::{decode, encode};
use crate::proto::sdk_signal_frame::Type;

fn config() -> Config {
    Config {
        app_name: "app".into(),
        app_version: "1.0".into(),
        platform_name: "desktop".into(),
        os_name: "os".into(),
        os_version: "1".into(),
        audio_host: "audio.example.test:3478".into(),
        audio_session_id: Some(777),
        attendee_id: "att-self".into(),
    }
}

fn frame(ty: Type) -> SdkSignalFrame {
    SdkSignalFrame {
        timestamp_ms: 1,
        r#type: ty as i32,
        ..Default::default()
    }
}

fn joinack() -> Vec<u8> {
    let mut f = frame(Type::JoinAck);
    f.joinack = Some(SdkJoinAckFrame {
        turn_credentials: Some(SdkTurnCredentials {
            username: Some("turn-user".into()),
            password: Some("turn-pass".into()),
            ttl: Some(300),
            uris: vec!["turn:relay.example.test:443".into()],
        }),
        ..Default::default()
    });
    encode(&f)
}

fn index(n: u32) -> Vec<u8> {
    let mut f = frame(Type::Index);
    f.index = Some(SdkIndexFrame {
        num_participants: Some(n),
        ..Default::default()
    });
    encode(&f)
}

fn suback(sdp: Option<&str>) -> Vec<u8> {
    suback_with(sdp, &[], &[])
}

fn suback_with(
    sdp: Option<&str>,
    allocations: &[(u32, u32)],
    tracks: &[(u32, u32, &str)],
) -> Vec<u8> {
    let mut f = frame(Type::SubscribeAck);
    f.suback = Some(SdkSubscribeAckFrame {
        sdp_answer: sdp.map(Into::into),
        allocations: allocations
            .iter()
            .map(|&(stream_id, group_id)| SdkStreamAllocation {
                track_label: Some("allocation".into()),
                stream_id: Some(stream_id),
                group_id: Some(group_id),
            })
            .collect(),
        tracks: tracks
            .iter()
            .map(|&(stream_id, ssrc, label)| SdkTrackMapping {
                stream_id: Some(stream_id),
                ssrc: Some(ssrc),
                track_label: Some(label.into()),
            })
            .collect(),
        ..Default::default()
    });
    encode(&f)
}

fn source(
    stream_id: u32,
    group_id: u32,
    attendee: &str,
    media_type: Option<SdkStreamMediaType>,
) -> SdkStreamDescriptor {
    SdkStreamDescriptor {
        stream_id: Some(stream_id),
        group_id: Some(group_id),
        attendee_id: Some(attendee.into()),
        external_user_id: Some(format!("ext-{attendee}")),
        max_bitrate_kbps: Some(700),
        avg_bitrate_bps: Some(350_000),
        width: Some(640),
        height: Some(360),
        framerate: Some(15),
        media_type: media_type.map(|t| t as i32),
        ..Default::default()
    }
}

fn index_with(
    num_participants: u32,
    sources: Vec<SdkStreamDescriptor>,
    paused_at_source_ids: Vec<u32>,
    at_capacity: bool,
) -> Vec<u8> {
    let mut f = frame(Type::Index);
    f.index = Some(SdkIndexFrame {
        num_participants: Some(num_participants),
        sources,
        paused_at_source_ids,
        at_capacity: Some(at_capacity),
        ..Default::default()
    });
    encode(&f)
}

fn video_source(stream_id: u32, group_id: u32, attendee: &str) -> VideoSource {
    VideoSource {
        stream_id,
        group_id,
        attendee_id: attendee.into(),
        external_user_id: format!("ext-{attendee}"),
        max_bitrate_kbps: 700,
        avg_bitrate_bps: 350_000,
        width: 640,
        height: 360,
        framerate: 15,
    }
}

fn subscription(sdp: &str) -> Subscription {
    Subscription {
        sdp: sdp.into(),
        ..Default::default()
    }
}

fn ping(id: u32, ty: SdkPingPongType) -> Vec<u8> {
    let mut f = frame(Type::PingPong);
    f.ping_pong = Some(SdkPingPongFrame {
        r#type: ty as i32,
        ping_id: id,
    });
    encode(&f)
}

fn error_frame(status: u32, description: &str) -> Vec<u8> {
    let mut f = frame(Type::Notification);
    f.error = Some(SdkErrorFrame {
        status: Some(status),
        description: Some(description.into()),
    });
    encode(&f)
}

struct Rig {
    m: Machine,
    t0: Instant,
}

impl Rig {
    fn new() -> Self {
        let t0 = Instant::now();
        Self {
            m: Machine::new(config(), t0, 1_700_000_000_000),
            t0,
        }
    }

    fn at(&self, secs_ms: u64) -> Instant {
        self.t0 + Duration::from_millis(secs_ms)
    }

    fn feed(&mut self, ms: u64, input: Input) -> Vec<Output> {
        let now = self.at(ms);
        self.m.handle(now, input)
    }

    fn frame(&mut self, ms: u64, bytes: Vec<u8>) -> Vec<Output> {
        self.feed(ms, Input::Frame(bytes))
    }

    /// Drives Opened, joinack, index, offer, suback; returns at Joined.
    fn join(&mut self) {
        self.feed(0, Input::Opened);
        self.frame(10, joinack());
        self.frame(20, index(2));
        self.feed(
            30,
            Input::LocalOffer {
                sdp: "offer".into(),
            },
        );
        self.frame(40, suback(Some("answer")));
        assert_eq!(self.m.state(), State::Joined);
    }
}

fn sent(out: &[Output]) -> Vec<SdkSignalFrame> {
    out.iter()
        .filter_map(|o| match o {
            Output::Send(b) => Some(decode(b).expect("machine sends valid frames")),
            _ => None,
        })
        .collect()
}

fn events(out: &[Output]) -> Vec<&Event> {
    out.iter()
        .filter_map(|o| match o {
            Output::Event(e) => Some(e),
            _ => None,
        })
        .collect()
}

fn failed(out: &[Output]) -> bool {
    events(out).iter().any(|e| matches!(e, Event::Failed(_)))
}

#[test]
fn opened_sends_the_join_frame() {
    let mut r = Rig::new();
    let out = r.feed(0, Input::Opened);
    let frames = sent(&out);
    assert_eq!(frames.len(), 1);
    let f = &frames[0];
    assert_eq!(f.r#type, Type::Join as i32);
    assert_eq!(f.timestamp_ms, 1_700_000_000_000);
    let j = f.join.as_ref().unwrap();
    assert_eq!(j.protocol_version, Some(2));
    assert_eq!(j.flags, Some(SdkJoinFlags::HasStreamUpdate as u32));
    assert_eq!(j.audio_session_id, Some(777));
    assert_eq!(j.wants_compressed_sdp, Some(false));
    let d = j.client_details.as_ref().unwrap();
    assert_eq!(d.app_name.as_deref(), Some("app"));
    assert_eq!(d.platform_name.as_deref(), Some("desktop"));
    assert_eq!(r.m.state(), State::AwaitJoinAck);
}

#[test]
fn join_uses_a_random_nonzero_session_id_by_default() {
    let t0 = Instant::now();
    let mut ids = Vec::new();
    for _ in 0..4 {
        let mut m = Machine::new(Config::default(), t0, 0);
        let out = m.handle(t0, Input::Opened);
        let id = sent(&out)[0]
            .join
            .as_ref()
            .unwrap()
            .audio_session_id
            .unwrap();
        assert_ne!(id, 0);
        ids.push(id);
    }
    ids.sort_unstable();
    ids.dedup();
    assert!(ids.len() > 1, "ids should differ between sessions");
}

#[test]
fn full_sequence_offer_after_index() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);

    let out = r.frame(10, joinack());
    match events(&out).as_slice() {
        [Event::TurnCredentials(c)] => {
            assert_eq!(c.username.expose(), "turn-user");
            assert_eq!(c.password.expose(), "turn-pass");
            assert_eq!(c.ttl_seconds, 300);
            assert_eq!(c.uris, vec!["turn:relay.example.test:443".to_string()]);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(r.m.state(), State::AwaitIndex);

    let out = r.frame(20, index(2));
    assert_eq!(
        events(&out),
        vec![&Event::Index {
            num_participants: 2,
            sources: vec![],
            paused_at_source: vec![],
            at_capacity: false,
        }]
    );
    assert!(sent(&out).is_empty(), "no subscribe before the offer");
    assert_eq!(r.m.state(), State::AwaitOffer);

    let out = r.feed(
        30,
        Input::LocalOffer {
            sdp: "offer-sdp".into(),
        },
    );
    let frames = sent(&out);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].r#type, Type::Subscribe as i32);
    let s = frames[0].sub.as_ref().unwrap();
    assert_eq!(s.duplex, Some(SdkStreamServiceType::Rx as i32));
    assert_eq!(s.sdp_offer.as_deref(), Some("offer-sdp"));
    assert_eq!(s.audio_host.as_deref(), Some("audio.example.test:3478"));
    assert_eq!(s.audio_checkin, Some(false));
    assert_eq!(s.send_streams.len(), 1);
    let d = &s.send_streams[0];
    assert_eq!(d.media_type, Some(SdkStreamMediaType::Audio as i32));
    assert_eq!(d.track_label.as_deref(), Some("AmazonChimeExpressAudio"));
    assert_eq!(d.attendee_id.as_deref(), Some("att-self"));
    assert_eq!(d.stream_id, Some(1));
    assert_eq!(d.group_id, Some(1));
    assert_eq!(d.framerate, Some(15));
    assert_eq!(d.max_bitrate_kbps, Some(600));
    assert_eq!(d.avg_bitrate_bps, Some(400_000));
    assert_eq!(s.audio_muted, Some(false));
    assert!(s.compressed_sdp_offer.is_none());
    assert_eq!(r.m.state(), State::AwaitSubscribeAck);

    let out = r.frame(40, suback(Some("answer-sdp")));
    assert_eq!(
        events(&out),
        vec![&Event::RemoteAnswer {
            sdp: "answer-sdp".into(),
            send_stream_id: None,
            tracks: vec![],
        }]
    );
    assert_eq!(r.m.state(), State::Joined);
}

#[test]
fn offer_before_index_is_held_until_index() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    r.frame(10, joinack());
    let out = r.feed(
        15,
        Input::LocalOffer {
            sdp: "early".into(),
        },
    );
    assert!(out.is_empty());
    let out = r.frame(20, index(1));
    let frames = sent(&out);
    assert_eq!(frames.len(), 1);
    assert_eq!(
        frames[0].sub.as_ref().unwrap().sdp_offer.as_deref(),
        Some("early")
    );
    assert_eq!(r.m.state(), State::AwaitSubscribeAck);
}

#[test]
fn server_ping_is_answered_with_the_same_id_in_every_open_state() {
    let mut r = Rig::new();
    assert!(
        r.frame(0, ping(1, SdkPingPongType::Ping)).is_empty(),
        "not opened yet"
    );
    r.feed(0, Input::Opened);
    for (ms, id) in [(1, 41), (2, 42)] {
        let out = r.frame(ms, ping(id, SdkPingPongType::Ping));
        let frames = sent(&out);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].r#type, Type::PingPong as i32);
        let p = frames[0].ping_pong.as_ref().unwrap();
        assert_eq!(p.r#type, SdkPingPongType::Pong as i32);
        assert_eq!(p.ping_id, id);
    }
    r.frame(10, joinack());
    r.frame(20, index(1));
    r.feed(30, Input::LocalOffer { sdp: "o".into() });
    r.frame(40, suback(Some("a")));
    let out = r.frame(50, ping(4_000_000_000, SdkPingPongType::Ping));
    assert_eq!(
        sent(&out)[0].ping_pong.as_ref().unwrap().ping_id,
        4_000_000_000
    );
    // A pong from the server needs no answer.
    assert!(r.frame(60, ping(1, SdkPingPongType::Pong)).is_empty());
}

#[test]
fn client_pings_every_ten_seconds_from_tick() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    assert_eq!(
        r.m.next_deadline(),
        Some(r.at(10_000)),
        "join ack and ping both at 10 s"
    );
    r.frame(10, joinack());
    r.frame(20, index(1));
    r.feed(30, Input::LocalOffer { sdp: "o".into() });
    r.frame(40, suback(Some("a")));
    assert_eq!(r.m.next_deadline(), Some(r.at(10_000)));
    assert!(r.feed(9_999, Input::Tick).is_empty());
    let out = r.feed(10_000, Input::Tick);
    let p = sent(&out)[0].ping_pong.unwrap();
    assert_eq!((p.r#type, p.ping_id), (SdkPingPongType::Ping as i32, 1));
    assert_eq!(r.m.next_deadline(), Some(r.at(20_000)));
    let out = r.feed(20_500, Input::Tick);
    assert_eq!(sent(&out)[0].ping_pong.as_ref().unwrap().ping_id, 2);
    assert_eq!(r.m.next_deadline(), Some(r.at(30_500)));
}

#[test]
fn join_ack_must_arrive_within_ten_seconds() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    assert!(!failed(&r.feed(9_999, Input::Tick)));
    let out = r.feed(10_000, Input::Tick);
    assert!(failed(&out));
    assert_eq!(r.m.state(), State::Failed);
    assert_eq!(r.m.next_deadline(), None);
}

#[test]
fn index_must_arrive_within_ten_seconds_of_the_join_ack() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    r.frame(5_000, joinack());
    assert!(!failed(&r.feed(14_999, Input::Tick)));
    assert!(failed(&r.feed(15_000, Input::Tick)));
}

#[test]
fn suback_must_arrive_within_ten_seconds_of_subscribe() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    r.frame(10, joinack());
    r.frame(20, index(1));
    r.feed(3_000, Input::LocalOffer { sdp: "o".into() });
    assert!(!failed(&r.feed(12_999, Input::Tick)));
    assert!(failed(&r.feed(13_000, Input::Tick)));
    assert_eq!(r.m.state(), State::Failed);
}

#[test]
fn no_deadline_before_the_socket_opens_or_while_waiting_for_the_offer() {
    let mut r = Rig::new();
    assert_eq!(r.m.next_deadline(), None);
    r.feed(0, Input::Opened);
    r.frame(10, joinack());
    r.frame(20, index(1));
    // Waiting for the caller's offer: only the ping deadline remains.
    assert_eq!(r.m.next_deadline(), Some(r.at(10_000)));
}

#[test]
fn handshake_error_frame_reports_error_then_fails() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    let out = r.frame(5, error_frame(403, "forbidden"));
    let ev = events(&out);
    assert_eq!(
        ev[0],
        &Event::Error {
            status: 403,
            description: "forbidden".into()
        }
    );
    assert!(matches!(ev[1], Event::Failed(_)));
    assert_eq!(r.m.state(), State::Failed);
}

#[test]
fn error_frame_after_join_is_reported_without_failing() {
    let mut r = Rig::new();
    r.join();
    let out = r.frame(100, error_frame(500, "hiccup"));
    assert_eq!(
        events(&out),
        vec![&Event::Error {
            status: 500,
            description: "hiccup".into()
        }]
    );
    assert_eq!(r.m.state(), State::Joined);
}

#[test]
fn an_audio_status_frame_is_reported_with_its_raw_value() {
    let mut r = Rig::new();
    r.join();
    let mut f = frame(Type::AudioStatus);
    f.audio_status = Some(crate::proto::SdkAudioStatusFrame {
        audio_status: Some(7),
    });
    let out = r.frame(100, encode(&f));
    assert_eq!(events(&out), vec![&Event::AudioStatus(7)]);
    assert_eq!(r.m.state(), State::Joined);
}

#[test]
fn suback_without_an_sdp_answer_fails() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    r.frame(10, joinack());
    r.frame(20, index(1));
    r.feed(30, Input::LocalOffer { sdp: "o".into() });
    assert!(failed(&r.frame(40, suback(None))));
}

fn stream_info(
    stream: u32,
    attendee: Option<&str>,
    external: Option<&str>,
    muted: Option<bool>,
    dropped: Option<bool>,
) -> SdkAudioStreamIdInfo {
    SdkAudioStreamIdInfo {
        audio_stream_id: Some(stream),
        attendee_id: attendee.map(Into::into),
        muted,
        external_user_id: external.map(Into::into),
        dropped,
    }
}

fn stream_frame(streams: Vec<SdkAudioStreamIdInfo>) -> Vec<u8> {
    let mut f = frame(Type::AudioStreamIdInfo);
    f.audio_stream_id_info = Some(SdkAudioStreamIdInfoFrame { streams });
    encode(&f)
}

fn person(stream: u32, attendee: &str, external: &str, muted: bool) -> Participant {
    Participant {
        attendee_id: attendee.into(),
        external_user_id: external.into(),
        muted,
        dropped: false,
        stream_id: stream,
    }
}

#[test]
fn audio_stream_id_info_reports_participants() {
    let mut r = Rig::new();
    r.join();
    let out = r.frame(
        100,
        stream_frame(vec![
            stream_info(7, Some("att-1"), Some("ext-1"), Some(true), None),
            stream_info(8, Some("att-2"), None, Some(false), Some(true)),
        ]),
    );
    // The dropped stream was never present, so it is not listed.
    assert_eq!(
        events(&out),
        vec![&Event::Participants(vec![person(
            7, "att-1", "ext-1", true
        )])]
    );
}

#[test]
fn mute_only_delta_keeps_attendee_and_external_id() {
    let mut r = Rig::new();
    r.join();
    r.frame(
        100,
        stream_frame(vec![stream_info(
            7,
            Some("att-1"),
            Some("ext-1"),
            Some(false),
            None,
        )]),
    );
    let out = r.frame(
        110,
        stream_frame(vec![stream_info(7, None, None, Some(true), None)]),
    );
    assert_eq!(
        events(&out),
        vec![&Event::Participants(vec![person(
            7, "att-1", "ext-1", true
        )])]
    );
}

#[test]
fn dropped_stream_is_removed() {
    let mut r = Rig::new();
    r.join();
    r.frame(
        100,
        stream_frame(vec![
            stream_info(7, Some("att-1"), Some("ext-1"), None, None),
            stream_info(8, Some("att-2"), Some("ext-2"), None, None),
        ]),
    );
    let out = r.frame(
        110,
        stream_frame(vec![stream_info(7, None, None, None, Some(true))]),
    );
    assert_eq!(
        events(&out),
        vec![&Event::Participants(vec![person(
            8, "att-2", "ext-2", false
        )])]
    );
}

#[test]
fn nameless_new_stream_is_not_listed() {
    let mut r = Rig::new();
    r.join();
    let out = r.frame(
        100,
        stream_frame(vec![stream_info(7, None, None, Some(true), None)]),
    );
    assert!(events(&out).is_empty());
}

#[test]
fn same_attendee_on_a_new_stream_replaces_the_old_one() {
    let mut r = Rig::new();
    r.join();
    r.frame(
        100,
        stream_frame(vec![stream_info(
            7,
            Some("att-1"),
            Some("ext-1"),
            None,
            None,
        )]),
    );
    let out = r.frame(
        110,
        stream_frame(vec![stream_info(
            9,
            Some("att-1"),
            Some("ext-1"),
            None,
            None,
        )]),
    );
    assert_eq!(
        events(&out),
        vec![&Event::Participants(vec![person(
            9, "att-1", "ext-1", false
        )])]
    );
}

#[test]
fn unchanged_roster_sends_no_event() {
    let mut r = Rig::new();
    r.join();
    let f = stream_frame(vec![stream_info(
        7,
        Some("att-1"),
        Some("ext-1"),
        Some(true),
        None,
    )]);
    r.frame(100, f.clone());
    let out = r.frame(110, f);
    assert!(events(&out).is_empty());
}

#[test]
fn stream_info_before_the_subscribe_ack_is_listed_once_joined() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    r.frame(10, joinack());
    let early = r.frame(
        15,
        stream_frame(vec![stream_info(
            7,
            Some("att-1"),
            Some("ext-1"),
            None,
            None,
        )]),
    );
    assert_eq!(
        events(&early),
        vec![&Event::Participants(vec![person(
            7, "att-1", "ext-1", false
        )])]
    );
    r.frame(20, index(1));
    r.feed(30, Input::LocalOffer { sdp: "o".into() });
    r.frame(40, suback(Some("answer")));
    assert_eq!(r.m.state(), State::Joined);
    // A later mute-only delta still finds the attendee.
    let out = r.frame(
        50,
        stream_frame(vec![stream_info(7, None, None, Some(true), None)]),
    );
    assert_eq!(
        events(&out),
        vec![&Event::Participants(vec![person(
            7, "att-1", "ext-1", true
        )])]
    );
}

#[test]
fn a_rejoin_on_a_full_roster_replaces_the_old_stream() {
    let mut r = Rig::new();
    r.join();
    let many = (0..MAX_TRACKED_STREAMS as u32)
        .map(|i| stream_info(i + 1, Some(&format!("att-{i}")), Some("e"), None, None))
        .collect();
    r.frame(100, stream_frame(many));
    let out = r.frame(
        110,
        stream_frame(vec![stream_info(
            9_000,
            Some("att-0"),
            Some("e"),
            None,
            None,
        )]),
    );
    let Event::Participants(list) = events(&out)[0] else {
        panic!("participants expected");
    };
    assert_eq!(list.len(), MAX_TRACKED_STREAMS);
    assert!(list.iter().any(|p| p.stream_id == 9_000));
    assert!(!list.iter().any(|p| p.stream_id == 1));
}

#[test]
fn index_frames_after_join_are_reported() {
    let mut r = Rig::new();
    r.join();
    let out = r.frame(100, index(5));
    assert_eq!(
        events(&out),
        vec![&Event::Index {
            num_participants: 5,
            sources: vec![],
            paused_at_source: vec![],
            at_capacity: false,
        }]
    );
    assert!(sent(&out).is_empty());
}

#[test]
fn mute_when_joined_sends_an_audio_control_frame() {
    let mut r = Rig::new();
    r.join();
    for muted in [true, false] {
        let out = r.feed(100, Input::SetMuted(muted));
        let frames = sent(&out);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].r#type, Type::AudioControl as i32);
        assert_eq!(frames[0].audio_control.as_ref().unwrap().muted, Some(muted));
    }
}

#[test]
fn mute_before_subscribe_rides_in_audio_muted() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    assert!(r.feed(1, Input::SetMuted(true)).is_empty());
    r.frame(10, joinack());
    r.frame(20, index(1));
    let out = r.feed(30, Input::LocalOffer { sdp: "o".into() });
    assert_eq!(sent(&out)[0].sub.as_ref().unwrap().audio_muted, Some(true));
    let out = r.frame(40, suback(Some("a")));
    assert!(sent(&out).is_empty(), "already muted in the subscribe");
}

#[test]
fn mute_change_while_waiting_for_suback_is_sent_after_it() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    r.frame(10, joinack());
    r.frame(20, index(1));
    r.feed(30, Input::LocalOffer { sdp: "o".into() });
    assert!(r.feed(35, Input::SetMuted(true)).is_empty());
    let out = r.frame(40, suback(Some("a")));
    let frames = sent(&out);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].audio_control.as_ref().unwrap().muted, Some(true));
}

#[test]
fn leave_sends_leave_and_ends_on_leave_ack() {
    let mut r = Rig::new();
    r.join();
    let out = r.feed(100, Input::Leave);
    let frames = sent(&out);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].r#type, Type::Leave as i32);
    assert!(frames[0].leave.is_some());
    assert_eq!(r.m.state(), State::Leaving);
    assert_eq!(r.m.next_deadline(), Some(r.at(2_100)));

    let out = r.frame(150, encode(&frame(Type::LeaveAck)));
    assert_eq!(events(&out), vec![&Event::Left]);
    assert_eq!(r.m.state(), State::Left);
    assert_eq!(r.m.next_deadline(), None);
}

#[test]
fn leave_ends_on_socket_close() {
    let mut r = Rig::new();
    r.join();
    r.feed(100, Input::Leave);
    let out = r.feed(120, Input::Closed);
    assert_eq!(events(&out), vec![&Event::Left]);
    assert_eq!(r.m.state(), State::Left);
}

#[test]
fn leave_ends_after_two_seconds_without_an_ack() {
    let mut r = Rig::new();
    r.join();
    r.feed(100, Input::Leave);
    assert!(events(&r.feed(2_099, Input::Tick)).is_empty());
    assert_eq!(events(&r.feed(2_100, Input::Tick)), vec![&Event::Left]);
}

#[test]
fn leave_during_the_handshake_also_sends_leave() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    let out = r.feed(5, Input::Leave);
    assert_eq!(sent(&out)[0].r#type, Type::Leave as i32);
    assert_eq!(r.m.state(), State::Leaving);
}

#[test]
fn leave_before_the_socket_opened_just_ends() {
    let mut r = Rig::new();
    let out = r.feed(0, Input::Leave);
    assert_eq!(out, vec![Output::Event(Event::Left)]);
    assert_eq!(r.m.state(), State::Left);
}

#[test]
fn unexpected_close_fails_unless_already_ended() {
    let mut r = Rig::new();
    r.join();
    let out = r.feed(100, Input::Closed);
    assert!(failed(&out));
    assert_eq!(r.m.state(), State::Failed);
    assert!(r.feed(200, Input::Closed).is_empty());
}

#[test]
fn a_normal_close_while_joined_is_a_clean_end() {
    let mut r = Rig::new();
    r.join();
    let out = r.feed(100, Input::ClosedNormally);
    assert_eq!(events(&out), vec![&Event::Left]);
    assert_eq!(r.m.state(), State::Left);
}

#[test]
fn a_normal_close_during_the_handshake_still_fails() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    let out = r.feed(10, Input::ClosedNormally);
    assert!(failed(&out));
}

#[test]
fn malformed_frames_are_ignored() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    assert!(r.frame(1, vec![]).is_empty());
    assert!(r.frame(2, vec![0x05, 0xff, 0xff]).is_empty());
    assert_eq!(r.m.state(), State::AwaitJoinAck);
    assert!(!r.frame(10, joinack()).is_empty());
}

#[test]
fn out_of_order_frames_are_ignored() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    assert!(r.frame(1, suback(Some("a"))).is_empty());
    assert!(r.frame(2, index(1)).is_empty());
    assert_eq!(r.m.state(), State::AwaitJoinAck);
}

#[test]
fn nothing_happens_after_failed_or_left() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    r.feed(10_000, Input::Tick);
    assert_eq!(r.m.state(), State::Failed);
    assert!(r.frame(10_001, joinack()).is_empty());
    assert!(r.feed(10_002, Input::SetMuted(true)).is_empty());
    assert!(r.feed(10_003, Input::Leave).is_empty());
    assert!(r.feed(10_004, Input::Opened).is_empty());
}

#[test]
fn second_opened_is_ignored() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    assert!(r.feed(1, Input::Opened).is_empty());
}

#[test]
fn secrets_never_show_in_debug() {
    let c = TurnCredentials {
        username: Secret::new("turn-user"),
        password: Secret::new("turn-pass"),
        ttl_seconds: 1,
        uris: vec![],
    };
    for text in [
        format!("{c:?}"),
        format!("{:#?}", Event::TurnCredentials(c.clone())),
        format!("{:?}", c.password),
    ] {
        assert!(!text.contains("turn-user"), "{text}");
        assert!(!text.contains("turn-pass"), "{text}");
    }
}

fn metadata(states: &[(u32, u32, bool)]) -> Vec<u8> {
    let mut f = frame(Type::AudioMetadata);
    f.audio_metadata = Some(SdkAudioMetadataFrame {
        attendee_states: states
            .iter()
            .map(|&(stream, volume, muted)| SdkAudioAttendeeState {
                audio_stream_id: Some(stream),
                volume: Some(volume),
                muted: Some(muted),
                signal_strength: Some(2),
            })
            .collect(),
    });
    encode(&f)
}

fn speaking(out: &[Output]) -> Vec<Vec<u32>> {
    events(out)
        .into_iter()
        .filter_map(|e| match e {
            Event::Speaking(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn audio_metadata_reports_who_speaks_only_when_it_changes() {
    let mut r = Rig::new();
    r.join();
    // Stream 7 is loud (low attenuation), 8 is silent.
    let out = r.frame(100, metadata(&[(7, 10, false), (8, 127, false)]));
    assert_eq!(speaking(&out), vec![vec![7]]);
    // The same state again (the server repeats it often): nothing new.
    assert!(speaking(&r.frame(200, metadata(&[(7, 12, false), (8, 120, false)]))).is_empty());
    // A state that omits stream 7 keeps it speaking; 8 starts.
    let out = r.frame(300, metadata(&[(8, 5, false)]));
    assert_eq!(speaking(&out), vec![vec![7, 8]]);
    // A muted attendee stops at once, whatever its volume.
    let out = r.frame(400, metadata(&[(7, 5, true)]));
    assert_eq!(speaking(&out), vec![vec![8]]);
    // Before joining, metadata is ignored.
    let mut early = Rig::new();
    early.feed(0, Input::Opened);
    assert!(speaking(&early.frame(10, metadata(&[(7, 5, false)]))).is_empty());
}

#[test]
fn speaking_holds_through_short_pauses_and_ignores_the_middle_band() {
    let mut r = Rig::new();
    r.join();
    assert_eq!(
        speaking(&r.frame(1_000, metadata(&[(7, 10, false)]))),
        vec![vec![7]]
    );
    // A breath between words: quiet frames within the hold keep it on.
    assert!(speaking(&r.frame(1_200, metadata(&[(7, 127, false)]))).is_empty());
    assert!(speaking(&r.frame(1_600, metadata(&[(7, 127, false)]))).is_empty());
    // Past the hold (measured on frame arrival, no timer) it ends.
    let out = r.frame(
        1_000 + SPEAKING_HOLD.as_millis() as u64 + 1,
        metadata(&[(7, 127, false)]),
    );
    assert_eq!(speaking(&out), vec![Vec::<u32>::new()]);
    // Hysteresis: a level between the start and stop thresholds neither
    // starts a silent stream nor stops a speaking one.
    let mid = SPEAKING_MAX_ATTENUATION + 3;
    assert!(mid < QUIET_MIN_ATTENUATION);
    assert!(speaking(&r.frame(3_000, metadata(&[(8, mid, false)]))).is_empty());
    assert_eq!(
        speaking(&r.frame(3_100, metadata(&[(8, 10, false)]))),
        vec![vec![8]]
    );
    for t in [3_200, 4_000, 5_000] {
        assert!(speaking(&r.frame(t, metadata(&[(8, mid, false)]))).is_empty());
    }
}

#[test]
fn local_offer_still_sends_the_audio_only_subscribe() {
    let mut r = Rig::new();
    // Before the socket opens a subscribe is ignored.
    assert!(
        r.feed(0, Input::Subscribe(subscription("too-early")))
            .is_empty()
    );
    assert_eq!(r.m.state(), State::Created);

    r.feed(1, Input::Opened);
    r.frame(10, joinack());
    r.frame(20, index(1));
    let out = r.feed(
        30,
        Input::LocalOffer {
            sdp: "offer".into(),
        },
    );
    let frames = sent(&out);
    assert_eq!(frames.len(), 1);
    let s = frames[0].sub.as_ref().unwrap();
    assert_eq!(s.duplex, Some(SdkStreamServiceType::Rx as i32));
    assert_eq!(s.sdp_offer.as_deref(), Some("offer"));
    assert_eq!(s.send_streams.len(), 1);
    assert_eq!(
        s.send_streams[0].media_type,
        Some(SdkStreamMediaType::Audio as i32)
    );
    assert!(s.receive_stream_ids.is_empty());
    assert_eq!(r.m.state(), State::AwaitSubscribeAck);
}

#[test]
fn subscribe_with_video_sends_duplex_video_and_receive_ids() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    r.frame(10, joinack());
    r.frame(20, index(1));

    let out = r.feed(
        30,
        Input::Subscribe(Subscription {
            sdp: "video-offer".into(),
            video_send: Some(VideoSend {
                max_bitrate_kbps: 1_200,
                framerate: 30,
                width: 1_280,
                height: 720,
            }),
            receive_stream_ids: vec![0, 7, 9],
        }),
    );
    let frames = sent(&out);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].r#type, Type::Subscribe as i32);
    let s = frames[0].sub.as_ref().unwrap();
    assert_eq!(s.duplex, Some(SdkStreamServiceType::Duplex as i32));
    assert_eq!(s.sdp_offer.as_deref(), Some("video-offer"));
    assert_eq!(s.audio_host.as_deref(), Some("audio.example.test:3478"));
    assert_eq!(s.receive_stream_ids, vec![0, 7, 9]);
    assert_eq!(s.audio_muted, Some(false));
    assert_eq!(s.send_streams.len(), 2);

    let a = &s.send_streams[0];
    assert_eq!(a.media_type, Some(SdkStreamMediaType::Audio as i32));
    assert_eq!(a.track_label.as_deref(), Some("AmazonChimeExpressAudio"));

    let v = &s.send_streams[1];
    assert_eq!(v.media_type, Some(SdkStreamMediaType::Video as i32));
    assert_eq!(v.track_label.as_deref(), Some("AmazonChimeExpressVideo"));
    assert_eq!(v.stream_id, Some(2));
    assert_eq!(v.group_id, Some(2));
    assert_eq!(v.attendee_id.as_deref(), Some("att-self"));
    assert_eq!(v.max_bitrate_kbps, Some(1_200));
    assert_eq!(v.framerate, Some(30));
    assert_eq!(v.width, Some(1_280));
    assert_eq!(v.height, Some(720));
    assert_eq!(r.m.state(), State::AwaitSubscribeAck);

    // A zero width or height is left out of the descriptor.
    r.frame(40, suback(Some("answer")));
    let out = r.feed(
        50,
        Input::Subscribe(Subscription {
            sdp: "again".into(),
            video_send: Some(VideoSend {
                max_bitrate_kbps: 500,
                framerate: 15,
                width: 0,
                height: 0,
            }),
            receive_stream_ids: vec![],
        }),
    );
    let s = sent(&out)[0].sub.clone().unwrap();
    let v = &s.send_streams[1];
    assert_eq!(v.width, None);
    assert_eq!(v.height, None);
    assert!(s.receive_stream_ids.is_empty());
}

#[test]
fn resubscribe_while_joined_keeps_the_state_and_maps_the_ack() {
    let mut r = Rig::new();
    r.join();
    let out = r.feed(
        100,
        Input::Subscribe(Subscription {
            sdp: "re-offer".into(),
            video_send: None,
            receive_stream_ids: vec![3, 4],
        }),
    );
    let frames = sent(&out);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].r#type, Type::Subscribe as i32);
    let s = frames[0].sub.as_ref().unwrap();
    assert_eq!(s.sdp_offer.as_deref(), Some("re-offer"));
    assert_eq!(s.duplex, Some(SdkStreamServiceType::Rx as i32));
    assert_eq!(s.receive_stream_ids, vec![3, 4]);
    assert_eq!(r.m.state(), State::Joined);
    // The ping at 10 s is earlier than the resubscribe deadline at 10.1 s.
    assert_eq!(r.m.next_deadline(), Some(r.at(10_000)));

    let out = r.frame(
        200,
        suback_with(
            Some("re-answer"),
            &[(5, 1)],
            &[(5, 1_234, "video"), (0, 9, "no-stream"), (6, 0, "")],
        ),
    );
    assert_eq!(
        events(&out),
        vec![&Event::RemoteAnswer {
            sdp: "re-answer".into(),
            send_stream_id: Some(5),
            tracks: vec![Track {
                stream_id: 5,
                ssrc: 1_234,
                track_label: "video".into(),
            }],
        }]
    );
    assert_eq!(r.m.state(), State::Joined);
    // No deadline besides the ping once the ack is in.
    assert_eq!(r.m.next_deadline(), Some(r.at(10_000)));
    let out = r.feed(10_000, Input::Tick);
    let frames = sent(&out);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].r#type, Type::PingPong as i32);
}

#[test]
fn only_the_latest_subscribe_is_sent_after_the_ack() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    r.frame(10, joinack());
    r.frame(20, index(1));
    r.feed(
        30,
        Input::LocalOffer {
            sdp: "first".into(),
        },
    );
    assert!(
        r.feed(31, Input::Subscribe(subscription("held-1")))
            .is_empty()
    );
    let held = Subscription {
        sdp: "held-2".into(),
        video_send: Some(VideoSend {
            max_bitrate_kbps: 900,
            framerate: 24,
            width: 640,
            height: 480,
        }),
        receive_stream_ids: vec![4],
    };
    assert!(r.feed(32, Input::Subscribe(held)).is_empty());
    assert!(r.feed(33, Input::SetMuted(true)).is_empty());

    let out = r.frame(40, suback(Some("answer")));
    assert_eq!(out.len(), 3);
    assert!(matches!(out[0], Output::Event(Event::RemoteAnswer { .. })));
    let frames = sent(&out);
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].r#type, Type::AudioControl as i32);
    assert_eq!(frames[0].audio_control.as_ref().unwrap().muted, Some(true));
    assert_eq!(frames[1].r#type, Type::Subscribe as i32);
    let s = frames[1].sub.as_ref().unwrap();
    assert_eq!(s.sdp_offer.as_deref(), Some("held-2"));
    assert_eq!(s.duplex, Some(SdkStreamServiceType::Duplex as i32));
    assert_eq!(s.receive_stream_ids, vec![4]);
    assert_eq!(r.m.state(), State::Joined);
}

#[test]
fn a_resubscribe_that_times_out_fails_softly_and_sends_the_held_subscribe() {
    let mut r = Rig::new();
    r.join();
    r.feed(100, Input::Subscribe(subscription("re-1")));
    r.feed(101, Input::Subscribe(subscription("held")));
    assert!(r.feed(9_999, Input::Tick).is_empty());

    let out = r.feed(10_100, Input::Tick);
    let ev = events(&out);
    assert!(
        matches!(ev[0], Event::ResubscribeFailed(_)),
        "unexpected {ev:?}"
    );
    let frames = sent(&out);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].r#type, Type::Subscribe as i32);
    assert_eq!(
        frames[0].sub.as_ref().unwrap().sdp_offer.as_deref(),
        Some("held")
    );
    assert_eq!(r.m.state(), State::Joined);
}

#[test]
fn a_late_ack_after_a_timeout_is_ignored_not_applied_to_the_next_subscribe() {
    let mut r = Rig::new();
    r.join();
    r.feed(100, Input::Subscribe(subscription("re-1")));
    r.feed(101, Input::Subscribe(subscription("held")));

    // The first resubscribe times out; the held one is sent in its place.
    let out = r.feed(10_100, Input::Tick);
    assert!(
        matches!(events(&out)[0], Event::ResubscribeFailed(_)),
        "{:?}",
        events(&out)
    );
    assert_eq!(
        sent(&out)[0].sub.as_ref().unwrap().sdp_offer.as_deref(),
        Some("held")
    );

    // The late ack for the timed-out subscribe must not be taken as the
    // answer to the one in flight.
    let out = r.frame(10_150, suback(Some("late-answer")));
    assert!(
        events(&out).is_empty(),
        "the stale answer was applied: {:?}",
        events(&out)
    );
    assert_eq!(r.m.state(), State::Joined);
    assert_eq!(
        r.m.next_deadline(),
        Some(r.at(10_000)),
        "the in-flight subscribe's ack deadline is still armed (a ping is due first)"
    );

    // The real ack for the in-flight subscribe is applied.
    let out = r.frame(10_200, suback(Some("held-answer")));
    assert_eq!(
        events(&out),
        vec![&Event::RemoteAnswer {
            sdp: "held-answer".into(),
            send_stream_id: None,
            tracks: vec![],
        }]
    );
    assert_eq!(r.m.state(), State::Joined);
}

#[test]
fn a_resubscribe_ack_without_an_answer_fails_softly_and_sends_the_held_subscribe() {
    let mut r = Rig::new();
    r.join();
    r.feed(100, Input::Subscribe(subscription("re-1")));
    r.feed(101, Input::Subscribe(subscription("held")));

    let out = r.frame(150, suback(None));
    let ev = events(&out);
    assert!(
        matches!(ev[0], Event::ResubscribeFailed(_)),
        "unexpected {ev:?}"
    );
    let frames = sent(&out);
    assert_eq!(frames.len(), 1);
    assert_eq!(
        frames[0].sub.as_ref().unwrap().sdp_offer.as_deref(),
        Some("held")
    );
    assert_eq!(r.m.state(), State::Joined);
    assert_eq!(r.m.next_deadline(), Some(r.at(10_000)));
}

#[test]
fn index_reports_video_sources_and_keeps_the_highest_group() {
    let mut r = Rig::new();
    r.join();
    let out = r.frame(
        100,
        index_with(
            4,
            vec![
                source(10, 1, "a", Some(SdkStreamMediaType::Audio)),
                source(11, 1, "a", Some(SdkStreamMediaType::Video)),
                source(12, 3, "b", Some(SdkStreamMediaType::Video)),
                source(13, 4, "c", None),
                source(14, 2, "a", Some(SdkStreamMediaType::Video)),
                source(15, 2, "a", Some(SdkStreamMediaType::Video)),
            ],
            vec![12, 14],
            true,
        ),
    );
    assert_eq!(
        events(&out),
        vec![&Event::Index {
            num_participants: 4,
            sources: vec![
                video_source(12, 3, "b"),
                video_source(14, 2, "a"),
                video_source(15, 2, "a"),
            ],
            paused_at_source: vec![12, 14],
            at_capacity: true,
        }]
    );
}

#[test]
fn set_video_paused_sends_pause_and_resume_only_when_joined() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    assert!(
        r.feed(
            5,
            Input::SetVideoPaused {
                stream_ids: vec![7],
                paused: true,
            },
        )
        .is_empty()
    );
    r.frame(10, joinack());
    r.frame(20, index(1));
    r.feed(30, Input::LocalOffer { sdp: "o".into() });
    r.frame(40, suback(Some("a")));
    assert!(
        r.feed(
            50,
            Input::SetVideoPaused {
                stream_ids: vec![],
                paused: true,
            },
        )
        .is_empty()
    );

    for (paused, ty) in [(true, Type::Pause), (false, Type::Resume)] {
        let out = r.feed(
            60,
            Input::SetVideoPaused {
                stream_ids: vec![7, 9],
                paused,
            },
        );
        let frames = sent(&out);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].r#type, ty as i32);
        assert_eq!(frames[0].pause.as_ref().unwrap().stream_ids, vec![7, 9]);
    }
}

#[test]
fn a_leave_during_a_pending_resubscribe_still_ends_in_left() {
    let mut r = Rig::new();
    r.join();
    r.feed(100, Input::Subscribe(subscription("re-1")));
    let out = r.feed(101, Input::Leave);
    let frames = sent(&out);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].r#type, Type::Leave as i32);
    assert_eq!(r.m.state(), State::Leaving);

    let out = r.feed(2_101, Input::Tick);
    assert_eq!(events(&out), vec![&Event::Left]);
    assert!(
        !events(&out)
            .iter()
            .any(|e| matches!(e, Event::ResubscribeFailed(_)))
    );
    assert_eq!(r.m.state(), State::Left);
}

fn data_frame(payloads: Vec<SdkDataMessagePayload>) -> Vec<u8> {
    let mut f = frame(Type::DataMessage);
    f.data_message = Some(SdkDataMessageFrame { messages: payloads });
    encode(&f)
}

fn payload(topic: &str, data: &[u8]) -> SdkDataMessagePayload {
    SdkDataMessagePayload {
        topic: Some(topic.into()),
        data: Some(data.to_vec()),
        sender_attendee_id: Some("att-other".into()),
        sender_external_user_id: Some("ext-other".into()),
        ..Default::default()
    }
}

#[test]
fn send_data_while_joined_sends_a_data_message_frame_with_topic_and_data_only() {
    let mut r = Rig::new();
    r.join();
    let out = r.feed(
        100,
        Input::SendData {
            topic: "t".into(),
            data: vec![1, 2, 3],
        },
    );
    let sent: Vec<&Vec<u8>> = out
        .iter()
        .filter_map(|o| match o {
            Output::Send(b) => Some(b),
            _ => None,
        })
        .collect();
    assert_eq!(sent.len(), 1);
    let f = decode(sent[0]).unwrap();
    assert_eq!(f.r#type, Type::DataMessage as i32);
    let msgs = f.data_message.unwrap().messages;
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].topic.as_deref(), Some("t"));
    assert_eq!(msgs[0].data.as_deref(), Some(&[1u8, 2, 3][..]));
    assert_eq!(msgs[0].lifetime_ms, None);
}

#[test]
fn send_data_before_joined_or_oversized_is_ignored() {
    let mut r = Rig::new();
    let out = r.feed(
        0,
        Input::SendData {
            topic: "t".into(),
            data: vec![1],
        },
    );
    assert!(out.is_empty());
    r.join();
    let out = r.feed(
        100,
        Input::SendData {
            topic: "t".into(),
            data: vec![0; MAX_DATA_LEN + 1],
        },
    );
    assert!(out.is_empty());
}

#[test]
fn incoming_data_messages_become_data_events() {
    let mut r = Rig::new();
    r.join();
    let out = r.frame(100, data_frame(vec![payload("topic-a", &[9, 8])]));
    assert_eq!(
        events(&out),
        vec![&Event::Data(DataMessage {
            topic: "topic-a".into(),
            data: vec![9, 8],
            sender_attendee_id: "att-other".into(),
            sender_external_user_id: "ext-other".into(),
        })]
    );
}

#[test]
fn data_messages_are_capped_in_size_and_count_per_frame() {
    let mut r = Rig::new();
    r.join();
    let mut ps = vec![payload("big", &vec![0; MAX_DATA_LEN + 1])];
    for _ in 0..(MAX_DATA_PER_FRAME + 5) {
        ps.push(payload("ok", &[1]));
    }
    let out = r.frame(100, data_frame(ps));
    let evs = events(&out);
    assert_eq!(evs.len(), MAX_DATA_PER_FRAME);
    assert!(
        evs.iter()
            .all(|e| matches!(e, Event::Data(d) if d.topic == "ok"))
    );
}

#[test]
fn data_messages_before_joined_are_not_reported() {
    let mut r = Rig::new();
    r.feed(0, Input::Opened);
    r.frame(10, joinack());
    let out = r.frame(20, data_frame(vec![payload("t", &[1])]));
    assert!(events(&out).is_empty());
}
