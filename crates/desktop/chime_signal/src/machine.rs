//! Sans-IO signalling state machine for a native live_call join.
//!
//! Nothing here opens a socket, spawns a thread or arms a timer. The caller
//! feeds [`Input`]s with the current `Instant`, writes every [`Output::Send`]
//! to the websocket and sleeps until [`Machine::next_deadline`] when it has
//! nothing else to wait for.

use crate::codec::{decode, encode};
use crate::proto::sdk_signal_frame::Type;
use crate::proto::*;
use crate::secret::Secret;
use std::time::{Duration, Instant};

/// How long the join ack, the index and the subscribe ack may each take.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long to wait for a leave ack or the socket close before giving up.
pub const LEAVE_TIMEOUT: Duration = Duration::from_secs(2);
/// Client keepalive ping interval once the socket is open.
pub const PING_INTERVAL: Duration = Duration::from_secs(10);
/// Audio metadata reports each stream's level as an attenuation in dB
/// (0 loudest, 127 silent). Like the Chime JS SDK's volume indicator, a level
/// above -42 dB counts as sound; this cut-off leaves a little headroom over
/// that floor so line noise does not read as speech. A silent stream starts
/// speaking at or below this attenuation.
pub const SPEAKING_MAX_ATTENUATION: u32 = 39;
/// A speaking stream counts as quiet only at or above this attenuation; the
/// band in between keeps whatever state the stream had (hysteresis).
pub const QUIET_MIN_ATTENUATION: u32 = 46;
/// A speaking stream that went quiet stays speaking this long after its last
/// loud level, so pauses between words do not flicker. Measured on frame
/// arrival times: no timer runs for it.
pub const SPEAKING_HOLD: Duration = Duration::from_millis(800);
/// Streams whose speaking state is kept; more are ignored (a live_call has far
/// fewer attendees).
pub const MAX_TRACKED_STREAMS: usize = 256;
/// Largest data message payload sent or accepted, bytes. Gestures (a hand, a
/// reaction) are a few dozen bytes; anything bigger is dropped.
pub const MAX_DATA_LEN: usize = 2048;
/// Data messages reported from one frame; the rest are dropped.
pub const MAX_DATA_PER_FRAME: usize = 8;

/// Who the client says it is in the join frame.
#[derive(Debug, Clone, Default)]
pub struct Config {
    pub app_name: String,
    pub app_version: String,
    pub platform_name: String,
    pub os_name: String,
    pub os_version: String,
    /// Audio host the media will check in with (from the join credentials).
    pub audio_host: String,
    /// Audio session id for the join frame; `None` picks a random one.
    pub audio_session_id: Option<u32>,
    /// Our own attendee id (from the join input); labels the declared send stream.
    pub attendee_id: String,
}

/// TURN credentials from the join ack.
#[derive(Clone, PartialEq, Eq)]
pub struct TurnCredentials {
    pub username: Secret,
    pub password: Secret,
    pub ttl_seconds: u32,
    pub uris: Vec<String>,
}

impl std::fmt::Debug for TurnCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TurnCredentials")
            .field("username", &"[redacted]")
            .field("password", &"[redacted]")
            .field("ttl_seconds", &self.ttl_seconds)
            .field("uris", &self.uris)
            .finish()
    }
}

/// One attendee as the audio stream id info frame reports it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Participant {
    pub attendee_id: String,
    pub external_user_id: String,
    pub muted: bool,
    pub dropped: bool,
    pub stream_id: u32,
}

/// The camera (or content) stream this client sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoSend {
    pub max_bitrate_kbps: u32,
    pub framerate: u32,
    pub width: u32,
    pub height: u32,
}

/// One subscribe: the offer and what it sends and receives.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Subscription {
    pub sdp: String,
    /// `Some` while this client sends video.
    pub video_send: Option<VideoSend>,
    /// One entry per video media section of the offer, in SDP order: the
    /// stream id a `recvonly` section receives, 0 for a send or inactive one.
    pub receive_stream_ids: Vec<u32>,
}

/// A video stream the meeting offers (an INDEX source of media type VIDEO).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VideoSource {
    pub stream_id: u32,
    pub group_id: u32,
    pub attendee_id: String,
    pub external_user_id: String,
    pub max_bitrate_kbps: u32,
    pub avg_bitrate_bps: u32,
    pub width: u32,
    pub height: u32,
    pub framerate: u32,
}

/// One SUBSCRIBE_ACK track mapping.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Track {
    pub stream_id: u32,
    pub ssrc: u32,
    pub track_label: String,
}

/// The `Event::Failed` reason when the socket closed abnormally (or without a
/// close frame, or with 1001) before the call was left: a lost connection, not
/// something the server said.
pub const CONNECTION_CLOSED: &str = "connection closed";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Opened,
    Frame(Vec<u8>),
    Tick,
    LocalOffer {
        sdp: String,
    },
    /// The offer and the streams it sends and receives. While a subscribe ack
    /// is pending a later one replaces it; joined, it is a resubscribe.
    Subscribe(Subscription),
    /// Pause or resume the given remote video streams while joined.
    SetVideoPaused {
        stream_ids: Vec<u32>,
        paused: bool,
    },
    SetMuted(bool),
    /// Sends one data message (a topic and its payload) while joined; ignored
    /// in any other state or when the payload exceeds [`MAX_DATA_LEN`].
    SendData {
        topic: String,
        data: Vec<u8>,
    },
    Leave,
    /// The socket closed abnormally or without a close frame.
    Closed,
    /// The server closed the socket with close code 1000: a clean end once
    /// joined. Code 1001 and every other code is [`Input::Closed`].
    ClosedNormally,
}

/// One data message another attendee sent (or the server relayed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataMessage {
    pub topic: String,
    pub data: Vec<u8>,
    pub sender_attendee_id: String,
    pub sender_external_user_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    TurnCredentials(TurnCredentials),
    RemoteAnswer {
        sdp: String,
        /// The stream id the server allocated for our send stream, if any.
        send_stream_id: Option<u32>,
        /// The tracks the server mapped in the ack.
        tracks: Vec<Track>,
    },
    /// The attendees present now, in stream id order, with no dropped entry.
    /// The wire frames are deltas (a later entry for a stream may carry only
    /// `muted`); the machine merges them and sends the list only when it
    /// changed.
    Participants(Vec<Participant>),
    Index {
        num_participants: u32,
        /// The video sources in frame order, one group per attendee.
        sources: Vec<VideoSource>,
        /// The video stream ids paused at their source.
        paused_at_source: Vec<u32>,
        at_capacity: bool,
    },
    /// A resubscribe ack carried no answer or did not arrive in time. The
    /// call stays joined.
    ResubscribeFailed(String),
    /// The audio stream ids speaking now, ascending. Sent only when the set
    /// changes, never per metadata frame.
    Speaking(Vec<u32>),
    Error {
        status: u32,
        description: String,
    },
    /// An AUDIO_STATUS frame. The proto and the repo's captures give no
    /// meaning for its values, so the machine only reports it (0 when the
    /// frame carries none) and the owner treats every one as the server
    /// speaking about the audio session, not as a lost connection.
    AudioStatus(u32),
    /// A data message, at most [`MAX_DATA_PER_FRAME`] per frame, each at most
    /// [`MAX_DATA_LEN`] bytes. Reported only while joined.
    Data(DataMessage),
    Left,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    Send(Vec<u8>),
    Event(Event),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Created,
    AwaitJoinAck,
    AwaitIndex,
    AwaitOffer,
    AwaitSubscribeAck,
    Joined,
    Leaving,
    Left,
    Failed,
}

pub struct Machine {
    config: Config,
    state: State,
    audio_session_id: u32,
    epoch_ms: u64,
    started: Instant,
    /// Deadline of the current handshake, resubscribe or leave step.
    deadline: Option<Instant>,
    next_ping: Option<Instant>,
    ping_id: u32,
    muted: bool,
    /// The mute value the subscribe frame carried.
    subscribed_muted: bool,
    /// The first subscribe, held until the first index arrives.
    offer: Option<Subscription>,
    /// A subscribe that arrived while one was already awaiting its ack.
    held_subscribe: Option<Subscription>,
    /// Resubscribes that timed out: their ack is still owed and must not be
    /// mistaken for the answer to a later subscribe.
    stale_subacks: usize,
    /// Level state per stream, from audio metadata; bounded by
    /// [`MAX_TRACKED_STREAMS`].
    levels: std::collections::BTreeMap<u32, Level>,
    /// Streams speaking as last reported.
    speaking: Vec<u32>,
    /// The attendees present, per audio stream id, merged from the audio
    /// stream id deltas; bounded by [`MAX_TRACKED_STREAMS`].
    roster: std::collections::BTreeMap<u32, Participant>,
}

/// One stream's level state.
#[derive(Debug, Clone, Copy)]
struct Level {
    attenuation: u32,
    muted: bool,
    speaking: bool,
    /// When it was last loud.
    loud_at: Instant,
}

fn random_session_id() -> u32 {
    use std::hash::{BuildHasher, Hasher};
    // `RandomState` is seeded by the OS per instance: no extra dependency.
    let id = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish() as u32;
    id.max(1)
}

impl Machine {
    /// `now` anchors the monotonic clock and `epoch_ms` is the wall clock at
    /// that instant, so frame timestamps are deterministic for a given input.
    pub fn new(config: Config, now: Instant, epoch_ms: u64) -> Self {
        let audio_session_id = config.audio_session_id.unwrap_or_else(random_session_id);
        Self {
            config,
            state: State::Created,
            audio_session_id,
            epoch_ms,
            started: now,
            deadline: None,
            next_ping: None,
            ping_id: 0,
            muted: false,
            subscribed_muted: false,
            offer: None,
            held_subscribe: None,
            stale_subacks: 0,
            levels: std::collections::BTreeMap::new(),
            speaking: Vec::new(),
            roster: std::collections::BTreeMap::new(),
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// The earliest instant at which a `Tick` does something, or `None`. The
    /// caller sleeps until then (or until I/O); there is nothing to poll.
    pub fn next_deadline(&self) -> Option<Instant> {
        match (self.deadline, self.next_ping) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    pub fn handle(&mut self, now: Instant, input: Input) -> Vec<Output> {
        let mut out = Vec::new();
        if matches!(self.state, State::Left | State::Failed) {
            return out;
        }
        match input {
            Input::Opened => self.on_opened(now, &mut out),
            Input::Frame(bytes) => self.on_frame(now, &bytes, &mut out),
            Input::Tick => self.on_tick(now, &mut out),
            Input::LocalOffer { sdp } => self.on_subscribe(
                now,
                Subscription {
                    sdp,
                    ..Default::default()
                },
                &mut out,
            ),
            Input::Subscribe(sub) => self.on_subscribe(now, sub, &mut out),
            Input::SetVideoPaused { stream_ids, paused } => {
                self.on_video_paused(now, stream_ids, paused, &mut out)
            }
            Input::SetMuted(muted) => self.on_mute(muted, now, &mut out),
            Input::SendData { topic, data } => self.on_send_data(now, topic, data, &mut out),
            Input::Leave => self.on_leave(now, &mut out),
            Input::Closed => self.on_closed(&mut out),
            Input::ClosedNormally => self.on_closed_normally(&mut out),
        }
        out
    }

    fn send(
        &self,
        now: Instant,
        ty: Type,
        fill: impl FnOnce(&mut SdkSignalFrame),
        out: &mut Vec<Output>,
    ) {
        let elapsed = now.saturating_duration_since(self.started).as_millis() as u64;
        let mut frame = SdkSignalFrame {
            timestamp_ms: self.epoch_ms.saturating_add(elapsed),
            r#type: ty as i32,
            ..Default::default()
        };
        fill(&mut frame);
        out.push(Output::Send(encode(&frame)));
    }

    fn fail(&mut self, reason: &str, out: &mut Vec<Output>) {
        self.state = State::Failed;
        self.deadline = None;
        self.next_ping = None;
        out.push(Output::Event(Event::Failed(reason.to_string())));
    }

    fn on_opened(&mut self, now: Instant, out: &mut Vec<Output>) {
        if self.state != State::Created {
            return;
        }
        let c = &self.config;
        let details = SdkClientDetails {
            app_name: non_empty(&c.app_name),
            app_version: non_empty(&c.app_version),
            platform_name: non_empty(&c.platform_name),
            os_name: non_empty(&c.os_name),
            os_version: non_empty(&c.os_version),
            client_source: Some("chime_signal".into()),
            ..Default::default()
        };
        let session = u64::from(self.audio_session_id);
        self.send(
            now,
            Type::Join,
            |f| {
                f.join = Some(SdkJoinFrame {
                    protocol_version: Some(2),
                    max_num_of_videos: Some(25),
                    flags: Some(SdkJoinFlags::HasStreamUpdate as u32),
                    client_details: Some(details),
                    audio_session_id: Some(session),
                    wants_compressed_sdp: Some(false),
                    ..Default::default()
                });
            },
            out,
        );
        self.state = State::AwaitJoinAck;
        self.deadline = Some(now + HANDSHAKE_TIMEOUT);
        self.next_ping = Some(now + PING_INTERVAL);
    }

    fn on_tick(&mut self, now: Instant, out: &mut Vec<Output>) {
        if let Some(deadline) = self.deadline
            && now >= deadline
        {
            match self.state {
                State::AwaitJoinAck => self.fail("join ack timed out", out),
                State::AwaitIndex => self.fail("index timed out", out),
                State::AwaitSubscribeAck => self.fail("subscribe ack timed out", out),
                State::Joined => {
                    // A joined call survives a failed resubscribe.
                    self.deadline = None;
                    out.push(Output::Event(Event::ResubscribeFailed(
                        "resubscribe ack timed out".into(),
                    )));
                    if let Some(sub) = self.held_subscribe.take() {
                        // Its answer may still arrive; ignore that one when
                        // the one now in flight is answered.
                        self.stale_subacks = self.stale_subacks.saturating_add(1);
                        self.resubscribe(now, sub, out);
                    }
                }
                State::Leaving => {
                    self.state = State::Left;
                    self.deadline = None;
                    self.next_ping = None;
                    out.push(Output::Event(Event::Left));
                }
                _ => self.deadline = None,
            }
            return;
        }
        if let Some(due) = self.next_ping
            && now >= due
            && self.state != State::Leaving
        {
            self.ping_id = self.ping_id.wrapping_add(1);
            let id = self.ping_id;
            self.send(
                now,
                Type::PingPong,
                |f| {
                    f.ping_pong = Some(SdkPingPongFrame {
                        r#type: SdkPingPongType::Ping as i32,
                        ping_id: id,
                    });
                },
                out,
            );
            self.next_ping = Some(now + PING_INTERVAL);
        }
    }

    fn on_frame(&mut self, now: Instant, bytes: &[u8], out: &mut Vec<Output>) {
        if self.state == State::Created {
            return;
        }
        // A frame we cannot parse is dropped: a newer server may send types
        // this proto does not know, and that must not end the call.
        let Ok(frame) = decode(bytes) else { return };
        if let Some(err) = &frame.error {
            out.push(Output::Event(Event::Error {
                status: err.status.unwrap_or(0),
                description: err.description.clone().unwrap_or_default(),
            }));
            if !matches!(self.state, State::Joined | State::Leaving) {
                self.fail("server error during join", out);
            }
            return;
        }
        let Ok(ty) = Type::try_from(frame.r#type) else {
            return;
        };
        match ty {
            Type::PingPong => {
                if let Some(p) = &frame.ping_pong
                    && p.r#type == SdkPingPongType::Ping as i32
                {
                    let id = p.ping_id;
                    self.send(
                        now,
                        Type::PingPong,
                        |f| {
                            f.ping_pong = Some(SdkPingPongFrame {
                                r#type: SdkPingPongType::Pong as i32,
                                ping_id: id,
                            });
                        },
                        out,
                    );
                }
            }
            Type::JoinAck if self.state == State::AwaitJoinAck => {
                let creds = frame.joinack.and_then(|j| j.turn_credentials);
                if let Some(t) = creds {
                    out.push(Output::Event(Event::TurnCredentials(TurnCredentials {
                        username: Secret::new(t.username.unwrap_or_default()),
                        password: Secret::new(t.password.unwrap_or_default()),
                        ttl_seconds: t.ttl.unwrap_or(0),
                        uris: t.uris,
                    })));
                }
                self.state = State::AwaitIndex;
                self.deadline = Some(now + HANDSHAKE_TIMEOUT);
            }
            Type::Index
                if matches!(
                    self.state,
                    State::AwaitIndex
                        | State::AwaitOffer
                        | State::AwaitSubscribeAck
                        | State::Joined
                ) =>
            {
                let index = frame.index.unwrap_or_default();
                let n = index.num_participants.unwrap_or(0);
                out.push(Output::Event(Event::Index {
                    num_participants: n,
                    sources: video_sources(index.sources),
                    paused_at_source: index.paused_at_source_ids,
                    at_capacity: index.at_capacity.unwrap_or(false),
                }));
                if self.state == State::AwaitIndex {
                    self.state = State::AwaitOffer;
                    self.deadline = None;
                    if let Some(sub) = self.offer.take() {
                        self.subscribe(now, sub, out);
                    }
                }
            }
            Type::SubscribeAck => self.on_suback(now, frame.suback, out),
            // Frames are deltas, so one that arrives between the join ack and
            // the subscribe ack is merged too, or its people would be lost.
            Type::AudioStreamIdInfo
                if matches!(
                    self.state,
                    State::AwaitIndex
                        | State::AwaitOffer
                        | State::AwaitSubscribeAck
                        | State::Joined
                ) =>
            {
                let streams = frame
                    .audio_stream_id_info
                    .map(|i| i.streams)
                    .unwrap_or_default();
                let mut changed = false;
                for st in streams {
                    let stream = st.audio_stream_id.unwrap_or(0);
                    // A dropped stream stops speaking and is forgotten.
                    if st.dropped.unwrap_or(false) {
                        self.levels.remove(&stream);
                        changed |= self.roster.remove(&stream).is_some();
                        continue;
                    }
                    let attendee = st.attendee_id.filter(|a| !a.is_empty());
                    let external = st.external_user_id.filter(|e| !e.is_empty());
                    if let Some(p) = self.roster.get_mut(&stream) {
                        if let Some(m) = st.muted
                            && p.muted != m
                        {
                            p.muted = m;
                            changed = true;
                        }
                        if let Some(a) = attendee
                            && p.attendee_id != a
                        {
                            p.attendee_id = a;
                            changed = true;
                        }
                        if let Some(e) = external
                            && p.external_user_id != e
                        {
                            p.external_user_id = e;
                            changed = true;
                        }
                        continue;
                    }
                    // A new stream without an attendee is not a person yet.
                    let Some(attendee) = attendee else { continue };
                    // The same attendee on a new stream is a rejoin: the old
                    // streams go first, so a full roster still takes it.
                    let old: Vec<u32> = self
                        .roster
                        .iter()
                        .filter(|(_, p)| p.attendee_id == attendee)
                        .map(|(k, _)| *k)
                        .collect();
                    for k in old {
                        self.roster.remove(&k);
                        self.levels.remove(&k);
                        changed = true;
                    }
                    if self.roster.len() >= MAX_TRACKED_STREAMS {
                        continue;
                    }
                    self.roster.insert(
                        stream,
                        Participant {
                            attendee_id: attendee,
                            external_user_id: external.unwrap_or_default(),
                            muted: st.muted.unwrap_or(false),
                            dropped: false,
                            stream_id: stream,
                        },
                    );
                    changed = true;
                }
                if changed {
                    out.push(Output::Event(Event::Participants(
                        self.roster.values().cloned().collect(),
                    )));
                }
                if self.state == State::Joined {
                    self.update_speaking(now, out);
                }
            }
            Type::AudioMetadata if self.state == State::Joined => {
                let states = frame
                    .audio_metadata
                    .map(|m| m.attendee_states)
                    .unwrap_or_default();
                for st in states {
                    let Some(stream) = st.audio_stream_id else {
                        continue;
                    };
                    if !self.levels.contains_key(&stream)
                        && self.levels.len() >= MAX_TRACKED_STREAMS
                    {
                        continue;
                    }
                    let l = self.levels.entry(stream).or_insert(Level {
                        attenuation: u32::MAX,
                        muted: false,
                        speaking: false,
                        loud_at: now,
                    });
                    // A state without a volume keeps the last one.
                    if let Some(v) = st.volume {
                        l.attenuation = v;
                    }
                    if let Some(m) = st.muted {
                        l.muted = m;
                    }
                }
                self.update_speaking(now, out);
            }
            Type::AudioStatus => {
                let status = frame.audio_status.and_then(|a| a.audio_status).unwrap_or(0);
                out.push(Output::Event(Event::AudioStatus(status)));
            }
            Type::DataMessage if self.state == State::Joined => {
                let Some(dm) = frame.data_message else { return };
                for m in dm
                    .messages
                    .into_iter()
                    .filter(|m| m.data.as_deref().map_or(0, <[u8]>::len) <= MAX_DATA_LEN)
                    .take(MAX_DATA_PER_FRAME)
                {
                    out.push(Output::Event(Event::Data(DataMessage {
                        topic: m.topic.unwrap_or_default(),
                        data: m.data.unwrap_or_default(),
                        sender_attendee_id: m.sender_attendee_id.unwrap_or_default(),
                        sender_external_user_id: m.sender_external_user_id.unwrap_or_default(),
                    })));
                }
            }
            Type::LeaveAck if self.state == State::Leaving => {
                self.state = State::Left;
                self.deadline = None;
                self.next_ping = None;
                out.push(Output::Event(Event::Left));
            }
            _ => {}
        }
    }

    /// Re-judges every tracked stream at `now` and reports the speaking set
    /// when it changed. Muted stops at once; a quiet level stops only after
    /// [`SPEAKING_HOLD`]; the middle band keeps the state.
    fn update_speaking(&mut self, now: Instant, out: &mut Vec<Output>) {
        for l in self.levels.values_mut() {
            if l.muted {
                l.speaking = false;
            } else if l.attenuation <= SPEAKING_MAX_ATTENUATION {
                l.speaking = true;
                l.loud_at = now;
            } else if l.speaking
                && l.attenuation >= QUIET_MIN_ATTENUATION
                && now.saturating_duration_since(l.loud_at) >= SPEAKING_HOLD
            {
                l.speaking = false;
            }
        }
        let now_speaking: Vec<u32> = self
            .levels
            .iter()
            .filter(|(_, l)| l.speaking)
            .map(|(s, _)| *s)
            .collect();
        if now_speaking != self.speaking {
            self.speaking = now_speaking.clone();
            out.push(Output::Event(Event::Speaking(now_speaking)));
        }
    }

    fn on_subscribe(&mut self, now: Instant, sub: Subscription, out: &mut Vec<Output>) {
        match self.state {
            State::AwaitOffer => self.subscribe(now, sub, out),
            State::AwaitJoinAck | State::AwaitIndex => self.offer = Some(sub),
            State::AwaitSubscribeAck => self.held_subscribe = Some(sub),
            State::Joined => {
                if self.deadline.is_some() {
                    // A resubscribe is in flight: only the latest is sent.
                    self.held_subscribe = Some(sub);
                } else {
                    self.resubscribe(now, sub, out);
                }
            }
            _ => {}
        }
    }

    /// The first subscribe; the call is joined once its ack arrives.
    fn subscribe(&mut self, now: Instant, sub: Subscription, out: &mut Vec<Output>) {
        self.send_subscribe(now, sub, out);
        self.state = State::AwaitSubscribeAck;
        self.deadline = Some(now + HANDSHAKE_TIMEOUT);
    }

    /// A subscribe while already joined; the call stays joined.
    fn resubscribe(&mut self, now: Instant, sub: Subscription, out: &mut Vec<Output>) {
        self.send_subscribe(now, sub, out);
        self.deadline = Some(now + HANDSHAKE_TIMEOUT);
    }

    fn send_subscribe(&mut self, now: Instant, sub: Subscription, out: &mut Vec<Output>) {
        let muted = self.muted;
        let host = non_empty(&self.config.audio_host);
        let attendee = self.config.attendee_id.clone();
        // Like the Chime JS SDK: a normal join (`audio_checkin = false`) with an
        // audio host declares the one audio send stream, and video joins add
        // the camera send stream after it.
        let mut send_streams = Vec::new();
        if host.is_some() {
            send_streams.push(SdkStreamDescriptor {
                stream_id: Some(1),
                framerate: Some(15),
                max_bitrate_kbps: Some(600),
                track_label: Some("AmazonChimeExpressAudio".into()),
                group_id: Some(1),
                avg_bitrate_bps: Some(400_000),
                attendee_id: Some(attendee.clone()),
                media_type: Some(SdkStreamMediaType::Audio as i32),
                ..Default::default()
            });
        }
        let duplex = match &sub.video_send {
            Some(v) => {
                send_streams.push(SdkStreamDescriptor {
                    stream_id: Some(2),
                    framerate: Some(v.framerate),
                    max_bitrate_kbps: Some(v.max_bitrate_kbps),
                    track_label: Some("AmazonChimeExpressVideo".into()),
                    group_id: Some(2),
                    attendee_id: Some(attendee),
                    media_type: Some(SdkStreamMediaType::Video as i32),
                    width: (v.width != 0).then_some(v.width),
                    height: (v.height != 0).then_some(v.height),
                    ..Default::default()
                });
                SdkStreamServiceType::Duplex
            }
            None => SdkStreamServiceType::Rx,
        };
        self.send(
            now,
            Type::Subscribe,
            |f| {
                f.sub = Some(SdkSubscribeFrame {
                    duplex: Some(duplex as i32),
                    sdp_offer: Some(sub.sdp),
                    audio_host: host,
                    audio_checkin: Some(false),
                    send_streams,
                    receive_stream_ids: sub.receive_stream_ids,
                    audio_muted: Some(muted),
                    ..Default::default()
                });
            },
            out,
        );
        self.subscribed_muted = muted;
    }

    fn on_suback(
        &mut self,
        now: Instant,
        suback: Option<SdkSubscribeAckFrame>,
        out: &mut Vec<Output>,
    ) {
        let pending = self.state == State::AwaitSubscribeAck
            || (self.state == State::Joined && self.deadline.is_some());
        if self.stale_subacks > 0 {
            // The answer to a timed-out subscribe finally arrived: it is
            // not the answer to the one now in flight.
            self.stale_subacks -= 1;
            return;
        }
        if !pending {
            return;
        }
        let answer = suback.and_then(|s| {
            let sdp = s.sdp_answer?;
            let send_stream_id = s
                .allocations
                .first()
                .and_then(|a| a.stream_id)
                .filter(|id| *id != 0);
            let tracks = s
                .tracks
                .into_iter()
                .filter_map(|t| {
                    let stream_id = t.stream_id.unwrap_or(0);
                    let track_label = t.track_label.unwrap_or_default();
                    (stream_id != 0 && !track_label.is_empty()).then(|| Track {
                        stream_id,
                        ssrc: t.ssrc.unwrap_or(0),
                        track_label,
                    })
                })
                .collect();
            Some((sdp, send_stream_id, tracks))
        });
        match answer {
            Some((sdp, send_stream_id, tracks)) => {
                out.push(Output::Event(Event::RemoteAnswer {
                    sdp,
                    send_stream_id,
                    tracks,
                }));
                self.state = State::Joined;
                self.deadline = None;
                if self.muted != self.subscribed_muted {
                    self.send_mute(now, out);
                }
                if let Some(sub) = self.held_subscribe.take() {
                    self.resubscribe(now, sub, out);
                }
            }
            None if self.state == State::AwaitSubscribeAck => {
                self.fail("subscribe ack carried no SDP answer", out);
            }
            None => {
                // A failed resubscribe keeps the call joined.
                self.deadline = None;
                out.push(Output::Event(Event::ResubscribeFailed(
                    "resubscribe ack carried no SDP answer".into(),
                )));
                if let Some(sub) = self.held_subscribe.take() {
                    self.resubscribe(now, sub, out);
                }
            }
        }
    }

    fn on_video_paused(
        &mut self,
        now: Instant,
        stream_ids: Vec<u32>,
        paused: bool,
        out: &mut Vec<Output>,
    ) {
        if self.state != State::Joined || stream_ids.is_empty() {
            return;
        }
        let ty = if paused { Type::Pause } else { Type::Resume };
        self.send(
            now,
            ty,
            |f| {
                f.pause = Some(SdkPauseResumeFrame {
                    stream_ids,
                    ..Default::default()
                });
            },
            out,
        );
    }

    fn on_mute(&mut self, muted: bool, now: Instant, out: &mut Vec<Output>) {
        self.muted = muted;
        // Before the subscribe the value rides in `audio_muted`; while its ack
        // is pending it is sent once the ack arrives; afterwards it is a frame.
        if self.state == State::Joined {
            self.send_mute(now, out);
        }
    }

    fn on_send_data(&mut self, now: Instant, topic: String, data: Vec<u8>, out: &mut Vec<Output>) {
        if self.state != State::Joined || data.len() > MAX_DATA_LEN {
            return;
        }
        self.send(
            now,
            Type::DataMessage,
            |f| {
                f.data_message = Some(SdkDataMessageFrame {
                    messages: vec![SdkDataMessagePayload {
                        topic: Some(topic),
                        data: Some(data),
                        ..Default::default()
                    }],
                });
            },
            out,
        );
    }

    fn send_mute(&mut self, now: Instant, out: &mut Vec<Output>) {
        let muted = self.muted;
        self.send(
            now,
            Type::AudioControl,
            |f| {
                f.audio_control = Some(SdkAudioControlFrame { muted: Some(muted) });
            },
            out,
        );
        self.subscribed_muted = muted;
    }

    fn on_leave(&mut self, now: Instant, out: &mut Vec<Output>) {
        match self.state {
            State::Created => {
                self.state = State::Left;
                out.push(Output::Event(Event::Left));
            }
            State::Leaving => {}
            _ => {
                self.send(now, Type::Leave, |f| f.leave = Some(SdkLeaveFrame {}), out);
                self.state = State::Leaving;
                self.deadline = Some(now + LEAVE_TIMEOUT);
                self.next_ping = None;
            }
        }
    }

    fn on_closed_normally(&mut self, out: &mut Vec<Output>) {
        match self.state {
            State::Leaving | State::Joined => {
                self.state = State::Left;
                self.deadline = None;
                self.next_ping = None;
                out.push(Output::Event(Event::Left));
            }
            _ => self.fail(CONNECTION_CLOSED, out),
        }
    }

    fn on_closed(&mut self, out: &mut Vec<Output>) {
        match self.state {
            State::Leaving => {
                self.state = State::Left;
                self.deadline = None;
                out.push(Output::Event(Event::Left));
            }
            _ => self.fail(CONNECTION_CLOSED, out),
        }
    }
}

fn non_empty(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_string())
}

/// The INDEX frame's video sources, one group per attendee: like the SDK's
/// index integration, an attendee with several groups keeps its highest one.
fn video_sources(sources: Vec<SdkStreamDescriptor>) -> Vec<VideoSource> {
    let video: Vec<SdkStreamDescriptor> = sources
        .into_iter()
        .filter(|s| s.media_type == Some(SdkStreamMediaType::Video as i32))
        .collect();
    let mut highest: std::collections::HashMap<&str, u32> = std::collections::HashMap::new();
    for s in &video {
        let attendee = s.attendee_id.as_deref().unwrap_or_default();
        let group = s.group_id.unwrap_or(0);
        highest
            .entry(attendee)
            .and_modify(|g| *g = (*g).max(group))
            .or_insert(group);
    }
    let kept: Vec<bool> = video
        .iter()
        .map(|s| {
            let attendee = s.attendee_id.as_deref().unwrap_or_default();
            highest.get(attendee).copied().unwrap_or(0) == s.group_id.unwrap_or(0)
        })
        .collect();
    video
        .into_iter()
        .zip(kept)
        .filter(|(_, keep)| *keep)
        .map(|(s, _)| VideoSource {
            stream_id: s.stream_id.unwrap_or(0),
            group_id: s.group_id.unwrap_or(0),
            attendee_id: s.attendee_id.unwrap_or_default(),
            external_user_id: s.external_user_id.unwrap_or_default(),
            max_bitrate_kbps: s.max_bitrate_kbps.unwrap_or(0),
            avg_bitrate_bps: s.avg_bitrate_bps.unwrap_or(0),
            width: s.width.unwrap_or(0),
            height: s.height.unwrap_or(0),
            framerate: s.framerate.unwrap_or(0),
        })
        .collect()
}

#[cfg(test)]
mod tests;
