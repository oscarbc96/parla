//! `NativeCall`: one native live call, from the join credentials to the leave.
//!
//! Provider-neutral. It takes a [`NativeCallJoin`] and two device factories
//! and runs two threads: the media thread of [`MediaPipeline`] and one engine
//! thread (a current-thread runtime) that owns the signalling websocket, the
//! sans-IO signalling machine, the `str0m` peer and the UDP socket.
//!
//! The engine never polls: it waits on the socket, the websocket, the frames
//! the pipeline produced and a wake-up from the handle, and sleeps until the
//! earliest of the ICE timer, the signalling machine's own deadline (ping and
//! handshake, absent while idle) and the connect or leave timeout. Nothing
//! queues without a bound: frames and events go through bounded channels and
//! are dropped (and counted by their owners) when a consumer is behind, and
//! mute and leave are two flags.
//!
//! Video is H.264 (constrained baseline, packetization mode 1) on the same
//! peer. The first offer carries only the audio section, as an audio-only
//! client's does; the camera and receive sections are added by a resubscribe
//! when the owner starts a camera or the window shows a stream. What is
//! wanted is the visible tiles ([`VideoFrames`]) plus a started camera; the
//! engine renegotiates only when that differs from what the peer accepted,
//! one subscribe at a time. The camera sender, the video receiver and a screen
//! share's own call are the only extra threads.

use super::events::{self, EventSender};
use super::pipeline::{
    EncodedFrame, EventOut, MediaPipeline, PacketOut, PendingPipeline, PipelineEvent,
    PipelineStats, RtpPacket, SinkFactory, SourceFactory, StatsReader,
};
use crate::frames::{LocalVideoState, TileKey, VideoFrames, VideoKind};
use crate::video::{
    EncodedVideo, SCREEN_FPS, SCREEN_HEIGHT, SCREEN_KBPS, SCREEN_WIDTH, SenderEvent, VideoCodecs,
    VideoInput, VideoReceiver, VideoSender,
};
use chime_signal::{Config, Event as SignalEvent, Input, Machine, Output};
use domain::NativeCallJoin;
use futures::{SinkExt, StreamExt};
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use str0m::change::{SdpAnswer, SdpPendingOffer};
use str0m::media::KeyframeRequestKind;
use str0m::media::{Direction, Frequency, MediaKind, MediaTime, Mid, Pt, Rid};
use str0m::net::{Protocol, Receive};
use str0m::rtp::Ssrc;
use str0m::{
    Candidate, Event as RtcEvent, IceConnectionState, Input as RtcInput, Output as RtcOutput, Rtc,
};
use tokio::net::UdpSocket;
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::{self, Message, client::IntoClientRequest, http::HeaderValue};
use zeroize::Zeroize;

/// Encoded frames queued from the media thread to the engine.
const FRAME_QUEUE: usize = 32;
/// The signalling websocket must be up this soon.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Media must connect this long after the audio devices are up, or the join
/// failed.
const MEDIA_TIMEOUT: Duration = Duration::from_secs(15);
/// The audio devices must be open this long after the SDP answer (a stuck
/// audio stack, or a permission prompt nobody answers, fails the join).
#[cfg(not(test))]
const DEVICE_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(test)]
const DEVICE_TIMEOUT: Duration = Duration::from_millis(500);
/// Resolving the audio host and finding the route to it.
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(5);
/// One signalling frame must be written this soon.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// The best-effort LEAVE after a failure may take this long.
const FAREWELL_WAIT: Duration = Duration::from_millis(300);
/// How long a leave waits for the server's ack before closing anyway.
const LEAVE_WAIT: Duration = Duration::from_secs(1);
/// How long closing the websocket may take.
const CLOSE_WAIT: Duration = Duration::from_millis(300);
/// How long the handle waits for the engine thread after a leave request.
const JOIN_WITHIN: Duration = Duration::from_secs(2);
/// A received sequence number this far from the last one is not the same
/// stream (a new SSRC starts anywhere); jitter and reordering stay well below.
const SEQ_JUMP: u16 = 3_000;
/// Reordering never exceeds this many packets; a larger sequence step must
/// also keep the RTP clock consistent to count as the same stream.
const REORDER: u16 = 100;
/// RTP clock deviation (one second at 48 kHz) from what the sequence step
/// predicts that marks a different stream.
const TS_JUMP: u32 = 48_000;
/// Samples per Opus frame, the RTP clock step of one packet.
const TS_STEP: i32 = 960;
/// Receive sections a call keeps at most; extra wanted streams wait.
const MAX_VIDEO_SECTIONS: usize = 16;
/// A stopped video thread is waited for at most this long.
const VIDEO_STOP_WITHIN: Duration = Duration::from_secs(1);
/// Keyframes the video receiver asks for, queued for the engine.
const KEYFRAME_QUEUE: usize = 8;
/// Camera start/failure events queued for the engine (never dropped).
const SENDER_STATUS_QUEUE: usize = 4;
/// A peer's PLI/FIR forces at most this many keyframes per second.
const PEER_KEYFRAME_INTERVAL: Duration = Duration::from_secs(1);
/// Devices for the pipeline (opened on its media thread).
pub struct Devices {
    pub source: SourceFactory,
    pub sink: SinkFactory,
    /// The video codecs; `None`: the call is audio only (no video is offered,
    /// sent or received).
    pub video: Option<Arc<dyn VideoCodecs>>,
}

/// A remote camera or screen the call offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteVideo {
    /// The tile this stream fills. `key.user` is the attendee id without a
    /// trailing `#content`; `key.kind` is `Screen` for a content source.
    pub key: TileKey,
    /// The person, as the provider knows them.
    pub external_user_id: String,
}

/// One attendee as the call reports it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Participant {
    pub attendee_id: String,
    pub external_user_id: String,
    pub muted: bool,
    pub dropped: bool,
    pub stream_id: u32,
}

/// What a running call tells its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallEvent {
    /// Signalling and media are being set up.
    Connecting,
    /// Media is up: ICE and DTLS completed.
    Live,
    /// The local mute state was applied.
    Muted(bool),
    /// The attendee list changed (people only: a content share attendee is
    /// reported as [`CallEvent::ScreenShare`]).
    Participants(Vec<Participant>),
    /// The attendees speaking now, by attendee id. Sent only when the set
    /// changes, never per audio frame.
    Speaking(Vec<String>),
    /// The remote cameras and screens on now (the whole list, sent only when
    /// it changes).
    VideoStreams(Vec<RemoteVideo>),
    /// This person's camera or screen changed.
    LocalVideo {
        kind: VideoKind,
        state: LocalVideoState,
    },
    /// Someone started (`true`) or stopped sharing their screen. Sent only on
    /// a change.
    ScreenShare(bool),
    /// No microphone could be opened; the call is receive-only.
    CaptureUnavailable(String),
    /// The system refused microphone access; the call is receive-only until
    /// the person allows it.
    CaptureDenied,
    /// The microphone stream failed mid-call; the owner may reopen it.
    CaptureError(String),
    /// The speaker stream failed mid-call; the owner may reopen it.
    PlaybackError(String),
    /// A reopened microphone is capturing again.
    CaptureOpened,
    /// Someone raised (`up`) or lowered their hand. A person's own hand is not
    /// reported. Coalesces per attendee (the latest wins).
    Hand {
        attendee_id: String,
        external_user_id: String,
        up: bool,
    },
    /// Someone sent an emoji reaction, as a shortcode. Never coalesced, but the
    /// queue keeps only the newest few (see `events`).
    Reaction {
        attendee_id: String,
        external_user_id: String,
        emoji: String,
    },
    /// The call ended with an error. `before_media` is true when media never
    /// came up, so the caller may fall back to another way to join.
    Failed { before_media: bool, reason: String },
    /// The connection was lost after media was up (the signalling socket
    /// closed with no close frame, an error, or code 1001, 1006 or 1011 to
    /// 1013, a write timed out, or the media path went silent), and the
    /// server had not said the call was over: no error frame, no AUDIO_STATUS
    /// frame, no other close code. `last_rx` is the wall-clock time the last
    /// frame or media packet arrived, so the owner can tell a fresh drop from
    /// one that outlived a sleep. The owner may rejoin with fresh credentials;
    /// the engine is already stopped. The last event.
    Dropped { reason: String, last_rx: SystemTime },
    /// The call ended after a leave (or the server closed it cleanly).
    Left,
}

pub use super::events::CallEvents;

/// A device reopen the owner asked for: the new microphone, speaker or both.
type Reopen = (Option<SourceFactory>, Option<SinkFactory>);

#[derive(Default)]
struct Shared {
    muted: AtomicBool,
    leave: AtomicBool,
    /// The latest reopen request; a newer one replaces it per side.
    reopen: std::sync::Mutex<Option<Reopen>>,
    /// Video start/stop requests; the latest per kind replaces one not yet
    /// run.
    video: std::sync::Mutex<VideoRequests>,
    /// Whether this person's hand is up; the latest request wins.
    hand: AtomicBool,
    /// Reactions waiting to be sent, at most [`MAX_PENDING_REACTIONS`].
    reactions: std::sync::Mutex<std::collections::VecDeque<String>>,
    /// The audio counters, once the devices opened.
    audio: std::sync::OnceLock<StatsReader>,
    /// What a screen share's own call sends its media through.
    media: Arc<MediaGate>,
    wake: Notify,
}

/// Lets the owner of a screen share cut its media at once, from another
/// thread and without waiting for the network: once [`MediaGate::close`] has
/// returned, no datagram goes out.
#[derive(Default)]
struct MediaGate {
    closed: std::sync::Mutex<bool>,
}

impl MediaGate {
    fn close(&self) {
        *self
            .closed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
    }

    /// Sends one datagram, or drops it when the gate is closed. The lock is
    /// held for the send itself, which never blocks, so closing waits for at
    /// most one.
    async fn send(&self, sock: &UdpSocket, data: &[u8], to: SocketAddr) -> std::io::Result<()> {
        loop {
            let sent = {
                let closed = self
                    .closed
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if *closed {
                    return Ok(());
                }
                sock.try_send_to(data, to)
            };
            match sent {
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => sock.writable().await?,
                sent => return sent.map(drop),
            }
        }
    }
}

/// Reactions queued to send at most; later ones are dropped until some go out.
pub(crate) const MAX_PENDING_REACTIONS: usize = 8;

/// Pending [`NativeCall::set_video`] requests: `Some(None)` stops, `Some(Some)`
/// starts.
#[derive(Default)]
struct VideoRequests {
    camera: Option<Option<VideoInput>>,
    screen: Option<Option<VideoInput>>,
    /// A screen stop was replaced by the start after it before it ran: it
    /// still gets its own answer.
    screen_stopped: bool,
}

impl VideoRequests {
    fn put(&mut self, kind: VideoKind, input: Option<VideoInput>) {
        match kind {
            VideoKind::Camera => self.camera = Some(input),
            VideoKind::Screen => {
                self.screen_stopped =
                    input.is_some() && (self.screen_stopped || matches!(self.screen, Some(None)));
                self.screen = Some(input);
            }
        }
    }

    fn take(&mut self, kind: VideoKind) -> Option<Option<VideoInput>> {
        match kind {
            VideoKind::Camera => self.camera.take(),
            VideoKind::Screen => self.screen.take(),
        }
    }
}

/// How long a failed video subscribe waits before an INDEX may retry it.
const RESUBSCRIBE_RETRY: Duration = Duration::from_secs(3);

/// The attendee id suffix of a content (screen) share in the media service.
const CONTENT_SUFFIX: &str = "#content";

/// The join a screen share uses: the media service seats a share as a second
/// attendee whose id and token are this attendee's with `#content` appended.
/// `None` when this attendee may not send content.
pub(crate) fn content_join(join: &NativeCallJoin) -> Option<NativeCallJoin> {
    if !join.content.can_send() {
        return None;
    }
    // The secret is built from a buffer of exactly the final length and the
    // plain copy is wiped, so the one `SecretText` wipes on drop is the only
    // copy left.
    let mut token = String::with_capacity(join.join_token.expose().len() + CONTENT_SUFFIX.len());
    token.push_str(join.join_token.expose());
    token.push_str(CONTENT_SUFFIX);
    let join_token = domain::SecretText::new(token.as_str());
    token.zeroize();
    Some(NativeCallJoin {
        meeting_id: join.meeting_id.clone(),
        attendee_id: Arc::from(format!("{}{CONTENT_SUFFIX}", join.attendee_id)),
        external_user_id: join.external_user_id.clone(),
        join_token,
        signaling_url: join.signaling_url.clone(),
        audio_host_url: join.audio_host_url.clone(),
        video: domain::MediaCapability::Send,
        content: domain::MediaCapability::Send,
        turn_control_url: join.turn_control_url.clone(),
        // The screen-share attendee never sends a hand or a reaction.
        gestures: None,
    })
}

/// The service's answer as the peer's parser accepts it: the service repeats
/// a payload type on a video `m=` line and its `a=rtpmap` / `a=fmtp` /
/// `a=rtcp-fb` lines, which the parser rejects as malformed. Each is kept
/// once per section; nothing else changes.
fn sanitize_answer(sdp: &str) -> String {
    let mut out = String::with_capacity(sdp.len());
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for line in sdp.split_inclusive('\n') {
        let body = line.trim_end_matches(['\r', '\n']);
        if body.starts_with("m=") {
            seen.clear();
            let ending = &line[body.len()..];
            let mut parts = body.split(' ');
            let head: Vec<&str> = parts.by_ref().take(3).collect();
            let mut formats: Vec<&str> = Vec::new();
            for format in parts {
                if !formats.contains(&format) {
                    formats.push(format);
                }
            }
            out.push_str(&head.join(" "));
            for format in formats {
                out.push(' ');
                out.push_str(format);
            }
            out.push_str(ending);
            continue;
        }
        let repeatable = body.starts_with("a=rtpmap:")
            || body.starts_with("a=fmtp:")
            || body.starts_with("a=rtcp-fb:");
        if repeatable && !seen.insert(body) {
            continue;
        }
        out.push_str(line);
    }
    out
}

/// Splits the attendee list into people and whether a share is running.
fn split_people(list: Vec<chime_signal::Participant>) -> (Vec<Participant>, bool) {
    let mut sharing = false;
    let people = list
        .into_iter()
        .filter(|p| {
            let content = p.attendee_id.ends_with(CONTENT_SUFFIX);
            sharing |= content && !p.dropped;
            !content
        })
        .map(|p| Participant {
            attendee_id: p.attendee_id,
            external_user_id: p.external_user_id,
            muted: p.muted,
            dropped: p.dropped,
            stream_id: p.stream_id,
        })
        .collect();
    (people, sharing)
}

/// Who is in the call, who speaks and whether a share runs; turns signalling
/// events into [`CallEvent`]s, each sent only on a change.
#[derive(Default)]
struct Roster {
    people: Vec<Participant>,
    sharing: bool,
    /// Speaking streams, as last reported.
    streams: Vec<u32>,
    /// Speaking attendees, as last sent.
    names: Vec<String>,
}

impl Roster {
    fn on_people(&mut self, list: Vec<chime_signal::Participant>) -> Vec<CallEvent> {
        let (people, sharing) = split_people(list);
        self.people = people.clone();
        let mut out = vec![CallEvent::Participants(people)];
        if sharing != self.sharing {
            self.sharing = sharing;
            out.push(CallEvent::ScreenShare(sharing));
        }
        // The list may name a speaker it could not before, or drop one.
        out.extend(self.speakers());
        out
    }

    fn on_speaking(&mut self, streams: Vec<u32>) -> Vec<CallEvent> {
        self.streams = streams;
        self.speakers().into_iter().collect()
    }

    fn speakers(&mut self) -> Option<CallEvent> {
        let names = speaking_attendees(&self.streams, &self.people);
        (names != self.names).then(|| {
            self.names = names.clone();
            CallEvent::Speaking(names)
        })
    }
}

/// The attendee ids of the speaking `streams`, as the last list names them.
fn speaking_attendees(streams: &[u32], people: &[Participant]) -> Vec<String> {
    people
        .iter()
        .filter(|p| !p.dropped && streams.contains(&p.stream_id))
        .map(|p| p.attendee_id.clone())
        .collect()
}

/// Handle to a running call. Dropping it leaves the call.
pub struct NativeCall {
    shared: Arc<Shared>,
    frames: Arc<VideoFrames>,
    /// The call can send and receive video (codecs were given).
    video: bool,
    events: EventSender,
    done: std::sync::mpsc::Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

impl NativeCall {
    /// Starts joining. Returns at once; progress arrives as events.
    pub fn join(join: NativeCallJoin, devices: Devices) -> (Self, CallEvents) {
        Self::join_as(join, devices, Role::Normal, None, None)
    }

    /// A camera to start as soon as the call opens (the screen share child's
    /// content stream); `screen_preview` is then the owning call's frames,
    /// where its self preview goes.
    fn join_as(
        join: NativeCallJoin,
        devices: Devices,
        role: Role,
        initial_camera: Option<VideoInput>,
        screen_preview: Option<Arc<VideoFrames>>,
    ) -> (Self, CallEvents) {
        let (events_tx, events_rx) = events::channel();
        let (done_tx, done) = std::sync::mpsc::sync_channel(1);
        let shared = Arc::new(Shared::default());
        let frames = Arc::new(VideoFrames::default());
        let video = devices.video.clone();
        let wake = shared.clone();
        frames.on_visibility(Box::new(move || wake.wake.notify_one()));
        if let Some(input) = initial_camera
            && let Ok(mut slot) = shared.video.lock()
        {
            slot.camera = Some(Some(input));
        }
        let engine = Engine {
            join,
            devices: Some(devices),
            shared: shared.clone(),
            frames: frames.clone(),
            events: events_tx.clone(),
            live: false,
            last_error: None,
            audio_status: None,
            last_rx: SystemTime::now(),
            roster: Roster::default(),
            role,
            pending_screen: None,
            screen_preview,
            diag_sources: None,
        };
        let spawned = std::thread::Builder::new()
            .name("parla-call".into())
            .spawn(move || {
                match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt.block_on(engine.run()),
                    Err(e) => {
                        engine.events.send(CallEvent::Failed {
                            before_media: true,
                            reason: format!("runtime: {e}"),
                        });
                    }
                }
                let _ = done_tx.send(());
            });
        let thread = match spawned {
            Ok(t) => Some(t),
            Err(e) => {
                events_tx.send(CallEvent::Failed {
                    before_media: true,
                    reason: format!("call thread: {e}"),
                });
                None
            }
        };
        (
            Self {
                shared,
                frames,
                video: video.is_some(),
                events: events_tx,
                done,
                thread,
            },
            events_rx,
        )
    }

    /// The call's frame slots (always present; nothing arrives in them
    /// without video).
    pub fn frames(&self) -> Arc<VideoFrames> {
        self.frames.clone()
    }

    /// How the call's audio is doing: cuts, losses and drops so far. All zero
    /// until the audio devices are open.
    pub fn audio_stats(&self) -> PipelineStats {
        self.shared
            .audio
            .get()
            .map(StatsReader::read)
            .unwrap_or_default()
    }

    /// The call can send and receive video (codecs were given).
    pub fn video(&self) -> bool {
        self.video
    }

    /// Starts (`Some`) or stops (`None`) sending the camera or the screen.
    /// Returns at once; [`CallEvent::LocalVideo`] reports the result. A newer
    /// request for the same kind replaces one not yet run.
    pub fn set_video(&self, kind: VideoKind, input: Option<VideoInput>) {
        if !self.video {
            self.events.send(CallEvent::LocalVideo {
                kind,
                state: LocalVideoState::Failed("video is not available".into()),
            });
            return;
        }
        if let Ok(mut slot) = self.shared.video.lock() {
            slot.put(kind, input);
        }
        self.shared.wake.notify_one();
    }

    /// Mutes or unmutes the microphone: the pipeline gate and the server's
    /// audio control. Coalesces: only the latest value matters.
    pub fn mute(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
        self.shared.wake.notify_one();
    }

    /// Raises or lowers this person's hand (when the join has gestures).
    /// Coalesces: only the latest value matters.
    pub fn set_hand(&self, up: bool) {
        self.shared.hand.store(up, Ordering::Relaxed);
        self.shared.wake.notify_one();
    }

    /// Sends an emoji reaction (a shortcode; when the join has gestures).
    /// At most [`MAX_PENDING_REACTIONS`] wait to go out; more are dropped.
    pub fn send_reaction(&self, shortcode: &str) {
        if let Ok(mut q) = self.shared.reactions.lock()
            && q.len() < MAX_PENDING_REACTIONS
        {
            q.push_back(shortcode.to_string());
        }
        self.shared.wake.notify_one();
    }

    /// Reopens the microphone (`source`), the speaker (`sink`) or both: a
    /// device change, a stream error or a new device choice. Coalesces: a
    /// later request replaces an earlier one that has not run yet, per side.
    pub fn replace_devices(&self, source: Option<SourceFactory>, sink: Option<SinkFactory>) {
        if let Ok(mut slot) = self.shared.reopen.lock() {
            let (old_source, old_sink) = slot.take().unwrap_or((None, None));
            *slot = Some((source.or(old_source), sink.or(old_sink)));
        }
        self.shared.wake.notify_one();
    }

    /// Leaves: sends the leave frame, waits briefly for the ack, closes the
    /// connection and stops the media thread. Returns once both threads are
    /// gone, at most about two seconds later.
    pub fn leave(mut self) {
        self.shutdown();
    }

    /// Leaves without waiting: asks the engine to leave and returns at once.
    /// The engine and media threads finish on their own (the owner learns of
    /// the end from [`CallEvent::Left`]). Use it where blocking, even for a
    /// moment, is not acceptable, such as a UI thread; [`NativeCall::leave`]
    /// and dropping the handle wait up to about two seconds for the threads.
    pub fn leave_detached(mut self) {
        self.shared.leave.store(true, Ordering::Relaxed);
        self.shared.wake.notify_one();
        // Detach: dropping a join handle leaves the thread running.
        drop(self.thread.take());
    }

    /// Sends no more media from here on; the signalling goes on, so the call
    /// can still leave. Only a screen share's own call has a gate.
    fn cut_media(&self) {
        self.shared.media.close();
    }

    fn shutdown(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        self.shared.leave.store(true, Ordering::Relaxed);
        self.shared.wake.notify_one();
        // Disconnected means the thread already ended; only a timeout leaves
        // it running, and then it is detached rather than blocking the owner.
        if !matches!(
            self.done.recv_timeout(JOIN_WITHIN),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ) {
            let _ = thread.join();
        } else {
            tracing::warn!("call thread did not stop within {JOIN_WITHIN:?}");
        }
    }
}

impl Drop for NativeCall {
    fn drop(&mut self) {
        self.shutdown();
    }
}

enum End {
    Left,
    Failed(String),
    /// A lost connection (see [`CallEvent::Dropped`]); `Failed` when media
    /// never came up or the server had sent an error.
    Dropped(String),
}

/// What the engine is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    /// A person's live call.
    Normal,
    /// The screen share's second attendee: silent audio, no roster, no
    /// receive sections, and a camera section carrying the screen from the
    /// start.
    Content,
}

struct Engine {
    join: NativeCallJoin,
    devices: Option<Devices>,
    shared: Arc<Shared>,
    frames: Arc<VideoFrames>,
    events: EventSender,
    /// Media came up (the failure is then not "before media").
    live: bool,
    /// Status of the last error frame the server sent. Any error frame makes
    /// a later loss a failure, not a drop: nothing in the repo tells a benign
    /// status from a terminal one, so none is trusted.
    last_error: Option<u32>,
    /// Value of an AUDIO_STATUS frame the server sent. Its values are not
    /// documented either, so any one makes a later loss a failure.
    audio_status: Option<u32>,
    /// Wall-clock time the last signalling frame or media packet arrived
    /// (wall, not monotonic: a sleep counts).
    last_rx: SystemTime,
    roster: Roster,
    role: Role,
    /// A screen share start waiting for the previous share's child to leave.
    pending_screen: Option<VideoInput>,
    /// On the share's own call: the person's call, whose window shows the
    /// shared source.
    screen_preview: Option<Arc<VideoFrames>>,
    /// The source count last written to the log, so it is logged on change.
    diag_sources: Option<usize>,
}

impl Engine {
    fn emit(&mut self, event: CallEvent) {
        // A consumer that is behind gets the latest state per kind; one-shot
        // events are never dropped (see `events`).
        self.events.send(event);
    }

    async fn run(mut self) {
        self.emit(CallEvent::Connecting);
        let end = self.session().await;
        let last = match end {
            End::Left => CallEvent::Left,
            // The owner asked to leave: whatever broke on the way out is not
            // a failure.
            End::Failed(_) | End::Dropped(_) if self.shared.leave.load(Ordering::Relaxed) => {
                CallEvent::Left
            }
            // Only a call that was live, and that the server did not end or
            // speak about (no error or AUDIO_STATUS frame), is worth rejoining.
            End::Dropped(reason)
                if self.live && self.last_error.is_none() && self.audio_status.is_none() =>
            {
                CallEvent::Dropped {
                    reason,
                    last_rx: self.last_rx,
                }
            }
            End::Dropped(reason) | End::Failed(reason) => self.failure(reason),
        };
        self.events.send(last);
    }

    /// The failure event for `reason`, with what the server last said.
    fn failure(&self, reason: String) -> CallEvent {
        let reason = match (self.last_error, self.audio_status) {
            (Some(status), _) => format!("{reason} (last server error {status})"),
            (None, Some(status)) => format!("{reason} (audio status {status})"),
            (None, None) => reason,
        };
        CallEvent::Failed {
            before_media: !self.live,
            reason,
        }
    }

    /// A write failed or the media path went silent: the connection is
    /// probably gone, but the server may have said why in its last moments.
    /// Listens for a short bound and honours a close or error frame, so a
    /// refusal or a clean end is not mistaken for a drop.
    async fn lost<Rx>(&mut self, reason: String, ws_rx: &mut Rx) -> End
    where
        Rx: futures::Stream<Item = Result<Message, tungstenite::Error>> + Unpin,
    {
        // A leave in progress has its own deadline: do not hold it up.
        if self.shared.leave.load(Ordering::Relaxed) {
            return End::Dropped(reason);
        }
        let settled = settle(ws_rx, DRAIN_WAIT).await;
        judge(
            settled,
            reason,
            &mut self.last_error,
            &mut self.audio_status,
        )
    }

    /// Runs a pending device reopen: on the running pipeline, or on the
    /// devices not opened yet; while they are opening it waits for them.
    fn apply_reopen(&mut self, rtp: &Rtp) {
        let ready = rtp.pipeline.is_some() || self.devices.is_some();
        if !ready {
            return;
        }
        let Some((source, sink)) = self.shared.reopen.lock().ok().and_then(|mut s| s.take()) else {
            return;
        };
        if let Some(p) = &rtp.pipeline {
            if let Err((source, sink)) = p.replace_devices(source, sink) {
                // The media queue was full: put the request back for the next
                // wake-up (packets arrive every 20 ms). A newer request that
                // came in meanwhile wins, side by side.
                if let Ok(mut slot) = self.shared.reopen.lock() {
                    let (new_source, new_sink) = slot.take().unwrap_or((None, None));
                    *slot = Some((new_source.or(source), new_sink.or(sink)));
                }
            }
        } else if let Some(d) = self.devices.as_mut() {
            if let Some(s) = source {
                d.source = s;
            }
            if let Some(s) = sink {
                d.sink = s;
            }
        }
    }

    /// Resolves when the owner asks to leave.
    async fn leave_requested(shared: &Shared) {
        while !shared.leave.load(Ordering::Relaxed) {
            shared.wake.notified().await;
        }
    }

    async fn session(&mut self) -> End {
        let url = if self.join.signaling_url.contains('?') {
            format!(
                "{}&X-Chime-Control-Protocol-Version=3&X-Amzn-Chime-Send-Close-On-Error=1",
                self.join.signaling_url
            )
        } else {
            format!(
                "{}?X-Chime-Control-Protocol-Version=3&X-Amzn-Chime-Send-Close-On-Error=1",
                self.join.signaling_url
            )
        };
        let Ok(mut request) = url.into_client_request() else {
            return End::Failed("signalling address is not a websocket request".into());
        };
        let mut protocol = format!("_aws_wt_session, {}", self.join.join_token.expose());
        let header = HeaderValue::from_str(&protocol);
        protocol.zeroize();
        let Ok(mut header) = header else {
            return End::Failed("join token is not usable".into());
        };
        header.set_sensitive(true);
        request
            .headers_mut()
            .insert("Sec-WebSocket-Protocol", header);
        let shared = self.shared.clone();
        let connected = tokio::select! {
            r = tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async(request)) => r,
            () = Self::leave_requested(&shared) => return End::Left,
        };
        let ws = match connected {
            Ok(Ok((ws, _response))) => ws,
            Ok(Err(e)) => return End::Failed(describe_ws_error(&e)),
            Err(_) => return End::Failed("signalling connection timed out".into()),
        };
        let (mut ws_tx, mut ws_rx) = ws.split();
        let end = self.drive(&mut ws_tx, &mut ws_rx).await;
        let _ = tokio::time::timeout(CLOSE_WAIT, ws_tx.close()).await;
        end
    }

    async fn drive<Tx, Rx>(&mut self, ws_tx: &mut Tx, ws_rx: &mut Rx) -> End
    where
        Tx: futures::Sink<Message> + Unpin,
        Rx: futures::Stream<Item = Result<Message, tungstenite::Error>> + Unpin,
    {
        let shared = self.shared.clone();
        // Media socket on the local address the OS routes to the audio host.
        let host = self.join.audio_host_url.to_string();
        let resolved = bounded(
            &shared,
            RESOLVE_TIMEOUT,
            "resolving the audio host",
            async {
                tokio::net::lookup_host(host)
                    .await
                    .ok()
                    .and_then(|mut a| a.find(SocketAddr::is_ipv4))
            },
        )
        .await;
        let audio_addr = match resolved {
            Ok(Some(a)) => a,
            Ok(None) => return End::Failed("audio host did not resolve".into()),
            Err(end) => return end,
        };
        let routed = bounded(
            &shared,
            RESOLVE_TIMEOUT,
            "finding the route to the audio host",
            local_ip_towards(audio_addr),
        )
        .await;
        let local_ip = match routed {
            Ok(Ok(ip)) => ip,
            Ok(Err(e)) => return End::Failed(format!("no route to the audio host: {e}")),
            Err(end) => return end,
        };
        let sock = match UdpSocket::bind((local_ip, 0)).await {
            Ok(s) => s,
            Err(e) => return End::Failed(format!("media socket: {e}")),
        };
        let local = match sock.local_addr() {
            Ok(a) => a,
            Err(e) => return End::Failed(format!("media socket: {e}")),
        };

        let codecs = self.devices.as_ref().and_then(|d| d.video.clone());
        let mut video = codecs.map(|codecs| Video::new(codecs, self.frames.clone(), self.role));
        let mut rtp = match Rtp::new(local, video.is_some()) {
            Ok(r) => r,
            Err(e) => return End::Failed(e),
        };
        if self.role == Role::Content {
            rtp.gate = Some(self.shared.media.clone());
        }
        let offer = rtp.offer.take().unwrap_or_default();

        let now = Instant::now();
        let mut machine = Machine::new(
            Config {
                app_name: "parla".into(),
                app_version: env!("CARGO_PKG_VERSION").into(),
                platform_name: "native".into(),
                os_name: std::env::consts::OS.into(),
                os_version: "0".into(),
                audio_host: self.join.audio_host_url.to_string(),
                audio_session_id: None,
                attendee_id: self.join.attendee_id.to_string(),
            },
            now,
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
        );
        let mut out = machine.handle(now, Input::Opened);
        out.extend(machine.handle(now, Input::LocalOffer { sdp: offer }));

        let end = self
            .run_loop(
                &mut machine,
                &mut rtp,
                &mut video,
                &sock,
                local,
                ws_tx,
                ws_rx,
                out,
            )
            .await;
        // Any failure with the socket still up tells the server we are gone,
        // so the seat does not linger until its own timeout.
        if matches!(end, End::Failed(_) | End::Dropped(_)) {
            farewell(&mut machine, ws_tx).await;
        }
        if let Some(p) = rtp.pipeline.take() {
            let audio = p.stats_reader();
            p.stop();
            if self.role == Role::Normal {
                tracing::info!("audio at the end of the call: {:?}", audio.read());
            }
        }
        end
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_loop<Tx, Rx>(
        &mut self,
        machine: &mut Machine,
        rtp: &mut Rtp,
        video: &mut Option<Video>,
        sock: &UdpSocket,
        local: SocketAddr,
        ws_tx: &mut Tx,
        ws_rx: &mut Rx,
        mut out: Vec<Output>,
    ) -> End
    where
        Tx: futures::Sink<Message> + Unpin,
        Rx: futures::Stream<Item = Result<Message, tungstenite::Error>> + Unpin,
    {
        // Kept alive here so the receiver never reports "closed".
        let (frames_tx, mut frames_rx) = tokio::sync::mpsc::channel::<EncodedFrame>(FRAME_QUEUE);
        // Camera events; `Started` and `Failed` never share the frame queue,
        // so a flood can only drop frames.
        let (status_tx, mut status_rx) =
            tokio::sync::mpsc::channel::<SenderStatus>(SENDER_STATUS_QUEUE);
        let (sender_tx, mut sender_rx) = tokio::sync::mpsc::channel::<SentFrame>(FRAME_QUEUE);
        let (key_tx, mut key_rx) = tokio::sync::mpsc::channel::<TileKey>(KEYFRAME_QUEUE);
        // A running screen share (the child call and its events).
        let mut content: Option<Content> = None;
        let mut muted = false;
        // Whether the hello went out, and the hand state last sent.
        let mut hello_sent = false;
        let mut hand_up = false;
        // The socket closed in a way that is a drop, not the server's word.
        let mut ws_dropped = false;
        let mut leave_deadline: Option<Instant> = None;
        // The devices are opening (never awaited inline) until this resolves.
        let mut pending: Option<PendingPipeline> = None;
        let mut devices_deadline: Option<Instant> = None;
        // When the devices came up; the media timeout counts from here.
        let mut media_from: Option<Instant> = None;
        let mut buf = vec![0u8; 2_048];
        rtp.drain(sock).await;

        'engine: loop {
            let now = Instant::now();
            if self.shared.leave.load(Ordering::Relaxed) && leave_deadline.is_none() {
                leave_deadline = Some(now + LEAVE_WAIT);
                out.extend(machine.handle(now, Input::Leave));
            }
            let want = self.shared.muted.load(Ordering::Relaxed);
            if want != muted {
                muted = want;
                if let Some(p) = &rtp.pipeline {
                    p.set_muted(muted);
                }
                out.extend(machine.handle(now, Input::SetMuted(muted)));
                self.emit(CallEvent::Muted(muted));
            }
            self.send_gestures(machine, &mut hello_sent, &mut hand_up, &mut out);
            self.apply_reopen(rtp);
            if leave_deadline.is_some() {
                self.end_share(video, &mut content);
            } else {
                self.apply_video_requests(video, &mut content, &status_tx, &sender_tx);
            }
            self.check_camera(video, rtp);

            // Run every due output, renegotiating video after each round
            // until nothing more is due.
            loop {
                for o in std::mem::take(&mut out) {
                    match o {
                        Output::Send(bytes) => {
                            if let Err(end) =
                                send_frame(&self.shared, ws_tx, bytes, leave_deadline.is_some())
                                    .await
                            {
                                // A leave request cut the write short. The call
                                // is not over until the server has the LEAVE
                                // (the seat is still taken otherwise), so take
                                // the leave path now rather than ending here
                                // without one.
                                if matches!(end, End::Left) && leave_deadline.is_none() {
                                    let now = Instant::now();
                                    leave_deadline = Some(now + LEAVE_WAIT);
                                    out.extend(machine.handle(now, Input::Leave));
                                    continue 'engine;
                                }
                                if let End::Dropped(reason) = end {
                                    return self.lost(reason, ws_rx).await;
                                }
                                return end;
                            }
                        }
                        Output::Event(SignalEvent::RemoteAnswer { sdp, tracks, .. }) => {
                            let had_pending = rtp.pending.is_some();
                            if !tracks.is_empty() {
                                rtp.tracks = tracks.clone();
                            }
                            tracing::info!(
                                "video: subscribe ack, {} tracks, {} video sections in the answer, role {:?}",
                                tracks.len(),
                                sdp.matches("m=video").count(),
                                self.role
                            );
                            match rtp.accept_answer(&sdp) {
                                Ok(()) => {
                                    rtp.first_answered = true;
                                    self.on_video_answer(video, rtp);
                                    // The audio devices open with the first
                                    // answer only; later acks are resubscribes.
                                    if self.devices.is_some() {
                                        let packets = frames_tx.clone();
                                        let packet_out: PacketOut = Box::new(move |f| {
                                            let _ = packets.try_send(f);
                                        });
                                        let events = self.events.clone();
                                        let event_out: EventOut = Box::new(move |e| {
                                            events.send(match e {
                                                PipelineEvent::CaptureUnavailable(m) => {
                                                    CallEvent::CaptureUnavailable(m)
                                                }
                                                PipelineEvent::CaptureDenied => {
                                                    CallEvent::CaptureDenied
                                                }
                                                PipelineEvent::CaptureError(m) => {
                                                    CallEvent::CaptureError(m)
                                                }
                                                PipelineEvent::PlaybackError(m) => {
                                                    CallEvent::PlaybackError(m)
                                                }
                                                PipelineEvent::CaptureOpened => {
                                                    CallEvent::CaptureOpened
                                                }
                                            });
                                        });
                                        let Some(devices) = self.devices.take() else {
                                            unreachable!("checked above")
                                        };
                                        match MediaPipeline::begin(
                                            devices.source,
                                            devices.sink,
                                            packet_out,
                                            event_out,
                                        ) {
                                            Ok(p) => {
                                                pending = Some(p);
                                                devices_deadline =
                                                    Some(Instant::now() + DEVICE_TIMEOUT);
                                            }
                                            Err(e) => {
                                                return End::Failed(format!("audio: {e}"));
                                            }
                                        }
                                    }
                                }
                                // A resubscribe answer that does not fit the
                                // pending offer (a late ack, or a rejected
                                // re-offer) costs video, not the call.
                                Err(e) if had_pending && rtp.first_answered => {
                                    self.fail_resubscribe(video, rtp, &e);
                                }
                                Err(e) if had_pending => return End::Failed(e),
                                // No pending offer: an ids-only resend of the
                                // committed SDP, so there is nothing to accept.
                                Err(_) => {
                                    rtp.first_answered = true;
                                    self.on_video_answer(video, rtp);
                                }
                            }
                            rtp.drain(sock).await;
                        }
                        Output::Event(SignalEvent::Participants(list)) => {
                            if self.role == Role::Normal {
                                for e in self.roster.on_people(list) {
                                    self.emit(e);
                                }
                            }
                        }
                        Output::Event(SignalEvent::Speaking(streams)) => {
                            if self.role == Role::Normal {
                                for e in self.roster.on_speaking(streams) {
                                    self.emit(e);
                                }
                            }
                        }
                        Output::Event(SignalEvent::Index { sources, .. }) => {
                            if self.role == Role::Normal && video.is_none() && !sources.is_empty() {
                                tracing::info!(
                                    "video: {} sources listed but no video codec here",
                                    sources.len()
                                );
                            }
                            if self.role == Role::Normal
                                && let Some(v) = video.as_mut()
                            {
                                let cameras = sources
                                    .iter()
                                    .filter(|s| !s.attendee_id.ends_with(CONTENT_SUFFIX))
                                    .count();
                                if self.diag_sources != Some(sources.len()) {
                                    self.diag_sources = Some(sources.len());
                                    tracing::info!(
                                        "video: index lists {} sources ({} cameras, {} screens)",
                                        sources.len(),
                                        cameras,
                                        sources.len() - cameras
                                    );
                                }
                                for e in v.on_index(sources, &self.join.attendee_id) {
                                    self.emit(e);
                                }
                            }
                        }
                        Output::Event(SignalEvent::Error { status, .. }) => {
                            tracing::warn!("signalling error frame, status {status}");
                            self.last_error = Some(status);
                        }
                        Output::Event(SignalEvent::AudioStatus(status)) => {
                            tracing::warn!("signalling audio status frame, status {status}");
                            self.audio_status = Some(status);
                        }
                        Output::Event(SignalEvent::Left) => return End::Left,
                        Output::Event(SignalEvent::Failed(reason)) => {
                            return if reason == chime_signal::machine::CONNECTION_CLOSED
                                && ws_dropped
                            {
                                End::Dropped(reason)
                            } else {
                                End::Failed(reason)
                            };
                        }
                        Output::Event(SignalEvent::ResubscribeFailed(reason)) => {
                            self.fail_resubscribe(video, rtp, &reason);
                        }
                        Output::Event(SignalEvent::Data(d)) => {
                            // Our own messages come back with our attendee id.
                            if self.role == Role::Normal
                                && *d.sender_attendee_id != *self.join.attendee_id
                            {
                                self.on_data(machine, d, hand_up, &mut out);
                            }
                        }
                        Output::Event(SignalEvent::TurnCredentials(_)) => {}
                    }
                }
                if leave_deadline.is_some() {
                    break;
                }
                let now = Instant::now();
                match self.negotiate(video, rtp, machine, now, &key_tx, &mut out) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(e) => {
                        tracing::error!("video negotiation is out of sync: {e}");
                        break;
                    }
                }
            }

            if rtp.ask_for_first_pictures() {
                rtp.drain(sock).await;
            }

            if let Some(mid) = rtp.peer_keyframe.take()
                && let Some(v) = video.as_mut()
                && v.camera_mid() == Some(mid)
                && let Some(cam) = v.camera.as_mut()
            {
                cam.peer_wants_keyframe = true;
            }
            // A peer can ask as often as it likes; force at most one keyframe
            // per sender per second. An early request waits its turn: on a
            // still screen no later frame would answer it.
            let mut keyframe_due = None;
            if let Some(cam) = video.as_mut().and_then(|v| v.camera.as_mut())
                && cam.peer_wants_keyframe
            {
                let now = Instant::now();
                match cam.last_peer_keyframe.map(|t| t + PEER_KEYFRAME_INTERVAL) {
                    Some(due) if now < due => keyframe_due = Some(due),
                    _ => {
                        cam.peer_wants_keyframe = false;
                        cam.last_peer_keyframe = Some(now);
                        cam.sender.force_keyframe();
                    }
                }
            }

            if rtp.connected && rtp.pipeline.is_some() && !self.live {
                self.live = true;
                self.emit(CallEvent::Live);
                // Wakes the loop to send the hello.
                self.shared.wake.notify_one();
            }
            if let Some(reason) = rtp.lost.take() {
                return self.lost(reason, ws_rx).await;
            }
            let now = Instant::now();
            if let Some(d) = leave_deadline
                && now >= d
            {
                return End::Left;
            }
            if let Some(d) = devices_deadline
                && pending.is_some()
                && now >= d
            {
                return End::Failed("audio devices did not open in time".into());
            }
            if let Some(a) = media_from
                && !rtp.connected
                && now >= a + MEDIA_TIMEOUT
            {
                return End::Failed("media did not connect".into());
            }

            let mut wake = rtp.deadline;
            wake = wake.min(machine.next_deadline().unwrap_or(wake));
            wake = wake.min(keyframe_due.unwrap_or(wake));
            if let Some(d) = leave_deadline {
                wake = wake.min(d);
            }
            if let (Some(a), false) = (media_from, rtp.connected) {
                wake = wake.min(a + MEDIA_TIMEOUT);
            }
            if let (Some(d), true) = (devices_deadline, pending.is_some()) {
                wake = wake.min(d);
            }
            tokio::select! {
                m = ws_rx.next() => {
                    let now = Instant::now();
                    if matches!(m, Some(Ok(_))) {
                        self.last_rx = SystemTime::now();
                    }
                    match m {
                        Some(Ok(Message::Binary(b))) => {
                            out.extend(machine.handle(now, Input::Frame(b.to_vec())));
                        }
                        Some(Ok(Message::Close(frame))) => {
                            // 1000 is the server ending the call. A close is a
                            // drop the owner may rejoin only for the codes
                            // `close_is_drop` lists; any other code is a
                            // refusal.
                            let code = frame.map(|f| f.code);
                            ws_dropped = close_is_drop(code);
                            let input = if code == Some(CloseCode::Normal) {
                                Input::ClosedNormally
                            } else {
                                Input::Closed
                            };
                            out.extend(machine.handle(now, input));
                        }
                        Some(Err(_)) | None => {
                            ws_dropped = true;
                            out.extend(machine.handle(now, Input::Closed));
                        }
                        Some(Ok(_)) => {}
                    }
                }
                r = sock.recv_from(&mut buf) => {
                    if let Ok((n, source)) = r {
                        self.last_rx = SystemTime::now();
                        rtp.receive(&buf[..n], source, local);
                        rtp.drain(sock).await;
                    }
                }
                ready = async {
                    match pending.as_mut() {
                        Some(p) => p.wait().await,
                        None => std::future::pending().await,
                    }
                }, if pending.is_some() => {
                    match ready {
                        Ok(()) => {
                            if let Some(p) = pending.take().and_then(PendingPipeline::into_pipeline) {
                                p.set_muted(muted);
                                let _ = self.shared.audio.set(p.stats_reader());
                                rtp.pipeline = Some(p);
                                media_from = Some(Instant::now());
                                devices_deadline = None;
                                self.apply_reopen(rtp);
                            }
                        }
                        Err(e) => return End::Failed(format!("audio: {e}")),
                    }
                }
                frame = frames_rx.recv() => {
                    if let Some(frame) = frame {
                        rtp.write(frame);
                        rtp.drain(sock).await;
                    }
                }
                status = status_rx.recv() => {
                    if let Some(status) = status {
                        self.on_sender_status(status, video);
                    }
                }
                frame = sender_rx.recv() => {
                    if let Some((generation, frame)) = frame
                        && let Some(v) = video.as_mut()
                        && let Some(cam) = v.camera.as_mut()
                        && cam.generation == generation
                        && cam.ready
                        && rtp.connected
                    {
                        if cam.await_keyframe && !frame.keyframe {
                            continue;
                        }
                        cam.await_keyframe = false;
                        if let Some(mid) = v.camera_mid() {
                            rtp.write_video(mid, frame);
                            rtp.drain(sock).await;
                        }
                    }
                }
                key = key_rx.recv() => {
                    if let Some(key) = key
                        && let Some((mid, _)) = rtp
                            .video_keys
                            .iter()
                            .find(|(_, (k, _))| k == &key)
                    {
                        let mid = *mid;
                        rtp.request_keyframe(mid);
                        rtp.drain(sock).await;
                    }
                }
                event = async {
                    match content.as_mut() {
                        Some(c) => c.events.next().await,
                        None => std::future::pending().await,
                    }
                }, if content.is_some() => {
                    // A share asked to stop has been reported already: only
                    // its end matters, for the share that waits for it.
                    let stopping = content.as_ref().is_some_and(|c| c.call.is_none());
                    let ended = match event {
                        Some(CallEvent::LocalVideo { kind: VideoKind::Camera, state }) => {
                            if !stopping {
                                // A capture that ended still has to leave.
                                if !matches!(state, LocalVideoState::On)
                                    && let Some(c) = content.as_mut()
                                {
                                    c.stop();
                                }
                                self.emit(CallEvent::LocalVideo {
                                    kind: VideoKind::Screen,
                                    state,
                                });
                            }
                            None
                        }
                        Some(CallEvent::Failed { reason, .. }) => {
                            Some(LocalVideoState::Failed(reason))
                        }
                        Some(CallEvent::Left | CallEvent::Dropped { .. }) | None => {
                            Some(LocalVideoState::Off)
                        }
                        Some(_) => None,
                    };
                    if let Some(state) = ended {
                        content = None;
                        if !self.start_pending_screen(video, &mut content) && !stopping {
                            self.emit(CallEvent::LocalVideo {
                                kind: VideoKind::Screen,
                                state,
                            });
                        }
                    }
                }
                () = self.shared.wake.notified() => {}
                () = tokio::time::sleep_until(tokio::time::Instant::from_std(wake)) => {
                    let now = Instant::now();
                    if machine.next_deadline().is_some_and(|d| now >= d) {
                        out.extend(machine.handle(now, Input::Tick));
                    }
                    let _ = rtp.rtc.handle_input(RtcInput::Timeout(now));
                    rtp.drain(sock).await;
                }
            }
        }
    }

    /// Sends what the owner asked for in gestures: the hello once live, the
    /// hand when it changed and the queued reactions. Nothing without a codec.
    fn send_gestures(
        &self,
        machine: &mut Machine,
        hello_sent: &mut bool,
        hand_up: &mut bool,
        out: &mut Vec<Output>,
    ) {
        let Some(codec) = self.join.gestures.as_ref() else {
            // Nothing can be sent: do not keep the requests.
            if let Ok(mut q) = self.shared.reactions.lock() {
                q.clear();
            }
            return;
        };
        if !self.live {
            return;
        }
        let now = Instant::now();
        let mut send = |data: Vec<domain::CallData>, out: &mut Vec<Output>| {
            for d in data {
                out.extend(machine.handle(
                    now,
                    Input::SendData {
                        topic: d.topic,
                        data: d.data,
                    },
                ));
            }
        };
        if !*hello_sent {
            *hello_sent = true;
            *hand_up = false;
            send(codec.hello(), out);
        }
        let want = self.shared.hand.load(Ordering::Relaxed);
        if want != *hand_up {
            *hand_up = want;
            send(codec.encode(&domain::CallGesture::Hand(want)), out);
        }
        let reactions: Vec<String> = self
            .shared
            .reactions
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default();
        for r in reactions {
            send(codec.encode(&domain::CallGesture::Reaction(r)), out);
        }
    }

    /// Acts on a gesture another attendee sent.
    fn on_data(
        &mut self,
        machine: &mut Machine,
        d: chime_signal::DataMessage,
        hand_up: bool,
        out: &mut Vec<Output>,
    ) {
        let Some(codec) = self.join.gestures.clone() else {
            return;
        };
        let Some(gesture) = codec.decode(&d.topic, &d.data) else {
            return;
        };
        match gesture {
            domain::CallGesture::Hand(up) => self.emit(CallEvent::Hand {
                attendee_id: d.sender_attendee_id,
                external_user_id: d.sender_external_user_id,
                up,
            }),
            domain::CallGesture::Reaction(emoji) => self.emit(CallEvent::Reaction {
                attendee_id: d.sender_attendee_id,
                external_user_id: d.sender_external_user_id,
                emoji,
            }),
            // Someone joined and wants to know who has a hand up.
            domain::CallGesture::StateWanted => {
                if self.live {
                    let now = Instant::now();
                    for m in codec.encode(&domain::CallGesture::Hand(hand_up)) {
                        out.extend(machine.handle(
                            now,
                            Input::SendData {
                                topic: m.topic,
                                data: m.data,
                            },
                        ));
                    }
                }
            }
        }
    }

    /// The call is leaving: its screen share sends nothing more, no other one
    /// starts, and a share's own call stops capturing without waiting for the
    /// leave.
    fn end_share(&mut self, video: &mut Option<Video>, content: &mut Option<Content>) {
        self.pending_screen = None;
        if let Some(c) = content.as_mut() {
            c.stop();
        }
        if self.role == Role::Content
            && let Some(cam) = video.as_mut().and_then(|v| v.camera.take())
        {
            stop_detached(cam);
        }
    }

    /// Starts and stops the camera and screen the owner asked for.
    fn apply_video_requests(
        &mut self,
        video: &mut Option<Video>,
        content: &mut Option<Content>,
        status: &tokio::sync::mpsc::Sender<SenderStatus>,
        frames: &tokio::sync::mpsc::Sender<SentFrame>,
    ) {
        let camera = self
            .shared
            .video
            .lock()
            .ok()
            .and_then(|mut slot| slot.take(VideoKind::Camera));
        let (screen, screen_stopped) = match self.shared.video.lock() {
            Ok(mut slot) if self.role == Role::Normal => (
                slot.take(VideoKind::Screen),
                std::mem::take(&mut slot.screen_stopped),
            ),
            _ => (None, false),
        };
        let Some(v) = video.as_mut() else {
            // Without codecs `set_video` already reported the failure.
            return;
        };
        if let Some(request) = camera {
            v.camera_generation = v.camera_generation.wrapping_add(1);
            let generation = v.camera_generation;
            if let Some(cam) = v.camera.take() {
                stop_detached(cam);
            }
            match request {
                Some(input) => {
                    // On the share's own call the captured frames are the
                    // screen: preview them in the person's call.
                    let preview = match &self.screen_preview {
                        Some(owner) => (owner.clone(), TileKey::own_screen()),
                        None => (v.frames.clone(), TileKey::own()),
                    };
                    let status = status.clone();
                    match start_camera(v, input, preview, generation, status, frames.clone()) {
                        Ok(()) => {}
                        Err(e) => self.emit(CallEvent::LocalVideo {
                            kind: VideoKind::Camera,
                            state: failure_state(&e),
                        }),
                    }
                }
                None => {
                    v.frames.drop_frame(&TileKey::own());
                    self.emit(CallEvent::LocalVideo {
                        kind: VideoKind::Camera,
                        state: LocalVideoState::Off,
                    });
                }
            }
        }
        if let Some(request) = screen {
            if screen_stopped {
                if let Some(c) = content.as_mut() {
                    c.stop();
                }
                self.emit(CallEvent::LocalVideo {
                    kind: VideoKind::Screen,
                    state: LocalVideoState::Off,
                });
            }
            match request {
                Some(input) => {
                    if let Some(c) = content.as_mut() {
                        // A newer request replaces a running share: ask the
                        // old child to leave and start the new one only after
                        // it has, so the content attendee is not doubled.
                        c.stop();
                        self.pending_screen = Some(input);
                    } else {
                        self.pending_screen = None;
                        self.begin_screen(v, input, content);
                    }
                }
                None => {
                    self.pending_screen = None;
                    // The stopped share is kept until it has left: the next
                    // one joins as the same attendee and must wait for that.
                    if let Some(c) = content.as_mut() {
                        c.stop();
                    }
                    self.emit(CallEvent::LocalVideo {
                        kind: VideoKind::Screen,
                        state: LocalVideoState::Off,
                    });
                }
            }
        }
    }

    /// Starts a screen share's own call, or reports why it cannot.
    fn begin_screen(&mut self, v: &Video, input: VideoInput, content: &mut Option<Content>) {
        let Some(join) = content_join(&self.join) else {
            self.emit(CallEvent::LocalVideo {
                kind: VideoKind::Screen,
                state: LocalVideoState::Failed("screen sharing is not available".into()),
            });
            return;
        };
        let codecs = v.codecs.clone();
        let devices = Devices {
            source: Box::new(
                || Ok(Box::new(SilentSource) as Box<dyn super::pipeline::AudioSource>),
            ),
            sink: Box::new(|| Ok(Box::new(NullSink) as Box<dyn super::pipeline::AudioSink>)),
            video: Some(codecs),
        };
        let (child, events) = NativeCall::join_as(
            join,
            devices,
            Role::Content,
            Some(input),
            Some(v.frames.clone()),
        );
        child.mute(true);
        *content = Some(Content {
            call: Some(child),
            events,
        });
    }

    /// Starts the screen share waiting for the previous one to leave. True
    /// when a share was started.
    fn start_pending_screen(
        &mut self,
        video: &mut Option<Video>,
        content: &mut Option<Content>,
    ) -> bool {
        let Some(input) = self.pending_screen.take() else {
            return false;
        };
        if let Some(v) = video.as_ref() {
            self.begin_screen(v, input, content);
            true
        } else {
            false
        }
    }

    /// The camera section is ready once its offer was accepted and media is
    /// connected; the next written frame must then be a keyframe.
    fn check_camera(&self, video: &mut Option<Video>, rtp: &Rtp) {
        let Some(v) = video.as_mut() else { return };
        // A full engine queue dropped encoded frames: the encoder is asked
        // for a keyframe and only that is written until it arrives.
        if let Some(cam) = v.camera.as_mut()
            && cam.loss.take_request()
        {
            cam.await_keyframe = true;
            cam.sender.force_keyframe();
        }
        if v.in_flight || !rtp.connected {
            return;
        }
        if let Some(cam) = v.camera.as_mut()
            && cam.started
            && !cam.ready
            && v.negotiated.camera
        {
            cam.ready = true;
            cam.await_keyframe = true;
            cam.sender.force_keyframe();
        }
    }

    /// Reports a camera start or failure from the current sender only.
    fn on_sender_status(&mut self, status: SenderStatus, video: &mut Option<Video>) {
        let Some(v) = video.as_mut() else { return };
        let generation = match &status {
            SenderStatus::Started { generation, .. } => *generation,
            SenderStatus::Failed { generation, .. } => *generation,
        };
        // A replaced sender winding down must not touch the new one.
        if v.camera
            .as_ref()
            .is_none_or(|cam| cam.generation != generation)
        {
            return;
        }
        match status {
            SenderStatus::Started {
                width,
                height,
                generation: _,
            } => {
                if let Some(cam) = v.camera.as_mut()
                    && !cam.started
                {
                    cam.started = true;
                    cam.width = width;
                    cam.height = height;
                    cam.await_keyframe = true;
                    self.emit(CallEvent::LocalVideo {
                        kind: VideoKind::Camera,
                        state: LocalVideoState::On,
                    });
                }
            }
            SenderStatus::Failed {
                error,
                generation: _,
            } => {
                v.stop_camera();
                self.emit(CallEvent::LocalVideo {
                    kind: VideoKind::Camera,
                    state: failure_state(&error),
                });
            }
        }
    }

    /// Sends a video subscribe when the wanted state differs from what the
    /// peer accepted. True when an output was produced.
    fn negotiate(
        &mut self,
        video: &mut Option<Video>,
        rtp: &mut Rtp,
        machine: &mut Machine,
        now: Instant,
        key_tx: &tokio::sync::mpsc::Sender<TileKey>,
        out: &mut Vec<Output>,
    ) -> Result<bool, String> {
        let Some(v) = video.as_mut() else {
            return Ok(false);
        };
        if !rtp.first_answered || v.in_flight {
            return Ok(false);
        }
        let want = v.wanted();
        if want == v.negotiated || v.failed.as_ref() == Some(&want) {
            return Ok(false);
        }
        let plan = plan_sections(&v.sections, &want.receive);
        let Some(sdp) = rtp.video_offer(v, &plan, want.camera) else {
            // No offer could be made while the wanted plan differs from what
            // str0m has: surface it rather than silently leaving video dead.
            v.failed = Some(want);
            return Err("no pending offer but the plan differs from str0m's".into());
        };
        let ids = receive_ids(&plan);
        tracing::info!(
            "video: subscribing, {} sections, {} streams wanted, camera send {}, role {:?}",
            ids.len(),
            ids.iter().filter(|id| **id != 0).count(),
            want.camera,
            self.role
        );
        v.last_offer = Some(sdp.clone());
        v.sections = plan.clone();
        v.sent = Some(want.clone());
        v.sent_sections = Some(plan.clone());
        v.in_flight = true;
        if plan.iter().any(Option::is_some) {
            v.ensure_receiver(key_tx.clone());
            rtp.video_rx = v.receiver.clone();
        }
        let sub = chime_signal::Subscription {
            sdp,
            video_send: v.camera_send(want.camera),
            receive_stream_ids: ids,
        };
        out.extend(machine.handle(now, Input::Subscribe(sub)));
        Ok(true)
    }

    /// Accepts the answer to the in-flight video subscribe.
    fn on_video_answer(&mut self, video: &mut Option<Video>, rtp: &mut Rtp) {
        if let Some(v) = video.as_mut()
            && v.in_flight
        {
            v.in_flight = false;
            if let Some(sent) = v.sent.take() {
                v.negotiated = sent;
            }
            if let Some(sections) = v.sent_sections.take() {
                v.committed = sections;
                v.committed_mids = v.mids.len();
                v.committed_offer = v.last_offer.clone();
                rtp.commit_video(v);
            }
        }
    }

    /// A resubscribe failed (a timeout, a late or rejected answer): roll the
    /// video back to what the peer accepted and keep the audio running.
    fn fail_resubscribe(&mut self, video: &mut Option<Video>, rtp: &mut Rtp, reason: &str) {
        rtp.pending = None;
        let Some(v) = video.as_mut() else { return };
        if !v.in_flight {
            return;
        }
        v.in_flight = false;
        let sent = v.sent.take().unwrap_or_else(|| v.wanted());
        v.sent_sections = None;
        rtp.rollback_video(v);
        // The peer keeps its previous state; try again only when the wanted
        // state changes.
        v.failed = Some(sent);
        v.failed_at = Some(Instant::now());
        tracing::warn!("resubscribe failed: {reason}");
    }
}

/// The owner-facing state of a failed camera.
fn failure_state(error: &crate::video::VideoError) -> LocalVideoState {
    match error {
        crate::video::VideoError::PermissionDenied(_) => LocalVideoState::Denied,
        crate::video::VideoError::OwnWindows => LocalVideoState::OwnWindows,
        // A dismissed system dialog is the person changing their mind.
        crate::video::VideoError::Cancelled => LocalVideoState::Off,
        other => LocalVideoState::Failed(other.to_string()),
    }
}

/// Stops a camera or screen without blocking the engine on a capture thread
/// winding down.
fn stop_detached(cam: Camera) {
    tokio::task::spawn_blocking(move || {
        let _ = cam.sender.stop_within(VIDEO_STOP_WITHIN);
    });
}

/// Starts one camera sender, delivering its events into the engine queues.
fn start_camera(
    video: &mut Video,
    input: VideoInput,
    preview: (Arc<VideoFrames>, TileKey),
    generation: u64,
    status: tokio::sync::mpsc::Sender<SenderStatus>,
    frames: tokio::sync::mpsc::Sender<SentFrame>,
) -> Result<(), crate::video::VideoError> {
    let (fps, kbps) = (input.fps.max(1), input.kbps.max(1));
    let status_tx = status;
    let frame_tx = frames;
    let loss = Arc::new(FrameLoss::default());
    let thread_loss = loss.clone();
    let out = Box::new(move |event: SenderEvent| match event {
        SenderEvent::Started { width, height } => {
            let _ = status_tx.try_send(SenderStatus::Started {
                generation,
                width,
                height,
            });
        }
        SenderEvent::Frame(frame) => thread_loss.send(&frame_tx, generation, frame),
        SenderEvent::Failed(error) => {
            let _ = status_tx.try_send(SenderStatus::Failed { generation, error });
        }
    });
    let sender = VideoSender::start(input, video.codecs.clone(), Some(preview), out)?;
    video.camera = Some(Camera {
        sender,
        generation,
        loss,
        started: false,
        ready: false,
        await_keyframe: true,
        width: 0,
        height: 0,
        fps,
        kbps,
        last_peer_keyframe: None,
        peer_wants_keyframe: false,
    });
    Ok(())
}

/// Runs `fut` for at most `limit`, giving up early when the owner asks to
/// leave: a stuck step never keeps the engine from answering a leave.
async fn bounded<T>(
    shared: &Shared,
    limit: Duration,
    what: &str,
    fut: impl Future<Output = T>,
) -> Result<T, End> {
    tokio::select! {
        r = tokio::time::timeout(limit, fut) => {
            r.map_err(|_| End::Failed(format!("{what} timed out")))
        }
        () = Engine::leave_requested(shared) => Err(End::Left),
    }
}

/// Writes one signalling frame within a bound. Before a leave was requested
/// a request to leave also cuts a stuck write short; once leaving, only the
/// bound applies, so the LEAVE frame itself is not abandoned.
async fn send_frame<Tx>(
    shared: &Shared,
    ws_tx: &mut Tx,
    bytes: Vec<u8>,
    leaving: bool,
) -> Result<(), End>
where
    Tx: futures::Sink<Message> + Unpin,
{
    let message = Message::Binary(bytes.into());
    let lost = || End::Dropped("signalling connection lost".into());
    if leaving {
        return match tokio::time::timeout(LEAVE_WAIT, ws_tx.send(message)).await {
            Ok(Ok(())) => Ok(()),
            _ => Err(lost()),
        };
    }
    match bounded(
        shared,
        SEND_TIMEOUT,
        "sending to the server",
        ws_tx.send(message),
    )
    .await
    {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err(lost()),
        // The write took longer than SEND_TIMEOUT: the connection is stuck.
        Err(End::Failed(reason)) => Err(End::Dropped(reason)),
        Err(end) => Err(end),
    }
}

/// Best-effort LEAVE after a failure, with the socket possibly broken: the
/// machine only sends it from a state that has something to leave.
async fn farewell<Tx>(machine: &mut Machine, ws_tx: &mut Tx)
where
    Tx: futures::Sink<Message> + Unpin,
{
    for o in machine.handle(Instant::now(), Input::Leave) {
        if let Output::Send(bytes) = o {
            let _ = tokio::time::timeout(FAREWELL_WAIT, ws_tx.send(Message::Binary(bytes.into())))
                .await;
        }
    }
}

/// How long to listen for a close or error frame after a write failed or the
/// media path went silent, before reporting a drop.
const DRAIN_WAIT: Duration = Duration::from_millis(250);

/// A close the server sent is a drop (the call may be rejoined) only when it
/// carries no code (no close frame) or one of 1001 (going away), 1006
/// (abnormal), 1011 (server error), 1012 (restart) and 1013 (try again
/// later). 1000 is the server ending the call; 1008 and every 4xxx code are
/// refusals.
fn close_is_drop(code: Option<CloseCode>) -> bool {
    match code {
        None => true,
        Some(code) => matches!(
            code,
            CloseCode::Away
                | CloseCode::Abnormal
                | CloseCode::Error
                | CloseCode::Restart
                | CloseCode::Again
        ),
    }
}

/// What a lost connection is, given what the socket said in its last moments
/// (`reason` is the loss as first seen). An error or AUDIO_STATUS frame is
/// remembered in `last_error` and `audio_status`.
fn judge(
    settled: Settled,
    reason: String,
    last_error: &mut Option<u32>,
    audio_status: &mut Option<u32>,
) -> End {
    match settled {
        Settled::Quiet => End::Dropped(reason),
        Settled::Closed(Some(CloseCode::Normal)) => End::Left,
        Settled::Closed(Some(code)) if !close_is_drop(Some(code)) => {
            End::Failed(format!("connection closed (code {})", u16::from(code)))
        }
        Settled::Closed(_) => End::Dropped(reason),
        Settled::Error(status) => {
            *last_error = Some(status);
            End::Failed(reason)
        }
        Settled::AudioStatus(status) => {
            *audio_status = Some(status);
            End::Failed(reason)
        }
    }
}

/// What the socket said while [`settle`] listened.
#[derive(Debug, PartialEq, Eq)]
enum Settled {
    /// Nothing that decides anything arrived in time.
    Quiet,
    /// A close frame (with its code), or the socket ended (`None`).
    Closed(Option<CloseCode>),
    /// A frame with an error set.
    Error(u32),
    /// An AUDIO_STATUS frame.
    AudioStatus(u32),
}

/// Reads the websocket for at most `wait` and reports the first close, error
/// or AUDIO_STATUS frame. Other frames are skipped; the bound is a deadline,
/// so a flood of them cannot extend it.
async fn settle<Rx>(ws_rx: &mut Rx, wait: Duration) -> Settled
where
    Rx: futures::Stream<Item = Result<Message, tungstenite::Error>> + Unpin,
{
    use chime_signal::proto::sdk_signal_frame::Type;
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        match tokio::time::timeout_at(deadline, ws_rx.next()).await {
            Err(_) => return Settled::Quiet,
            Ok(None | Some(Err(_))) => return Settled::Closed(None),
            Ok(Some(Ok(Message::Close(frame)))) => {
                return Settled::Closed(frame.map(|f| f.code));
            }
            Ok(Some(Ok(Message::Binary(bytes)))) => {
                let Ok(frame) = chime_signal::decode(&bytes) else {
                    continue;
                };
                if let Some(err) = frame.error {
                    return Settled::Error(err.status.unwrap_or(0));
                }
                if matches!(Type::try_from(frame.r#type), Ok(Type::AudioStatus)) {
                    let status = frame.audio_status.and_then(|a| a.audio_status);
                    return Settled::AudioStatus(status.unwrap_or(0));
                }
            }
            Ok(Some(Ok(_))) => {}
        }
    }
}

/// The local address the OS would use to reach `peer` (no packet is sent).
async fn local_ip_towards(peer: SocketAddr) -> std::io::Result<std::net::IpAddr> {
    let probe = UdpSocket::bind("0.0.0.0:0").await?;
    probe.connect(peer).await?;
    Ok(probe.local_addr()?.ip())
}

/// A websocket error without anything the URL or headers carried.
fn describe_ws_error(e: &tungstenite::Error) -> String {
    match e {
        tungstenite::Error::Http(r) => {
            format!("signalling refused the connection (status {})", r.status())
        }
        tungstenite::Error::Io(_) => "signalling connection failed".into(),
        tungstenite::Error::Tls(_) => "signalling TLS failed".into(),
        _ => "signalling connection failed".into(),
    }
}

/// What to do with a received packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// Part of the current stream.
    Push,
    /// Looks like the start of a different stream; held back (dropped)
    /// until a second packet confirms it.
    Hold,
    /// A new stream is confirmed: reset the jitter state, then push.
    Reset,
}

/// Detects a change of the remote stream (a new SSRC). `str0m` does not
/// expose the SSRC on its media events, so a change is inferred from the
/// sequence number and the RTP clock together, and only acted on once, after
/// two consecutive packets agree with each other but not with the old stream.
/// Interleaved streams never confirm, so they cannot make it thrash. A new
/// SSRC starts at a random sequence number and clock; the rare case where
/// both land within a hundred packets of the old stream goes unnoticed (the
/// jitter buffer then simply adopts the new numbers as ordinary loss).
#[derive(Default)]
struct StreamTracker {
    last: Option<(u16, u32)>,
    candidate: Option<(u16, u32)>,
}

/// True when a packet is consistent with the one before it.
fn continues(prev: (u16, u32), next: (u16, u32)) -> bool {
    let step = i32::from(next.0.wrapping_sub(prev.0) as i16);
    let distance = step.unsigned_abs();
    if distance > u32::from(SEQ_JUMP) {
        return false;
    }
    if distance <= u32::from(REORDER) {
        return true;
    }
    // A bigger step (a burst of loss) must keep the clock on track too.
    let clock = next.1.wrapping_sub(prev.1) as i32;
    clock
        .wrapping_sub(step.wrapping_mul(TS_STEP))
        .unsigned_abs()
        <= TS_JUMP
}

impl StreamTracker {
    fn observe(&mut self, seq: u16, ts: u32) -> Verdict {
        let now = (seq, ts);
        let Some(last) = self.last else {
            self.last = Some(now);
            return Verdict::Push;
        };
        if continues(last, now) {
            self.candidate = None;
            self.last = Some(now);
            return Verdict::Push;
        }
        match self.candidate {
            Some(c) if continues(c, now) => {
                self.candidate = None;
                self.last = Some(now);
                Verdict::Reset
            }
            _ => {
                self.candidate = Some(now);
                Verdict::Hold
            }
        }
    }
}

/// The `str0m` peer and what hangs off it.
struct Rtp {
    rtc: Rtc,
    mid: Mid,
    /// The offer, until the machine takes it.
    offer: Option<String>,
    pending: Option<SdpPendingOffer>,
    /// The first (audio) answer was accepted, so a resubscribe may follow.
    first_answered: bool,
    pipeline: Option<MediaPipeline>,
    connected: bool,
    /// On a screen share's own call: what its datagrams go out through.
    gate: Option<Arc<MediaGate>>,
    /// Set when the media path died.
    lost: Option<String>,
    tracker: StreamTracker,
    deadline: Instant,
    /// The key of each active receive section's mid.
    video_keys: std::collections::HashMap<Mid, (TileKey, u32)>,
    /// Receive sections given a stream whose keyframe is not asked for yet.
    unasked: Vec<Mid>,
    diag_video_data: bool,
    diag_video_unmapped: bool,
    /// The receiver, while any receive section exists (shared with the
    /// engine's [`Video`], which owns the last reference).
    video_rx: Option<Arc<VideoReceiver>>,
    /// The peer asked for a keyframe on this mid (a PLI/FIR for the camera).
    peer_keyframe: Option<Mid>,
    /// The last ack's stream id to SSRC list.
    tracks: Vec<chime_signal::Track>,
    /// The source each receive section is registered for.
    sources: std::collections::HashMap<Mid, Ssrc>,
}

/// The name str0m keeps a section's source under. Its reorder buffer is per
/// section and name, and drops packets numbered below the last one it passed
/// on: a source that takes a section over needs its own, or everything it
/// sends can look late.
fn source_name(ssrc: Ssrc) -> Rid {
    Rid::from(format!("{:08x}", *ssrc).as_str())
}

impl Rtp {
    fn new(local: SocketAddr, video: bool) -> Result<Self, String> {
        let now = Instant::now();
        // Audio leaves str0m as it arrives: the jitter buffer reorders it and
        // rebuilds what is lost. By default str0m holds 15 packets (300 ms)
        // back behind a lost one, which nobody resends.
        let mut config = Rtc::builder()
            .clear_codecs()
            .enable_opus(true, false)
            .set_reordering_size_audio(0);
        if video {
            // Constrained baseline, packetization-mode 1, with RTX; nothing
            // else is offered for video.
            config.codec_config().add_h264(
                Pt::new_with_value(96),
                Some(Pt::new_with_value(97)),
                true,
                0x0042_e01f,
            );
        }
        let mut rtc = config.build(now);
        let candidate = Candidate::host(local, "udp").map_err(|e| format!("candidate: {e}"))?;
        rtc.add_local_candidate(candidate);
        let mut api = rtc.sdp_api();
        let mid = api.add_media(MediaKind::Audio, Direction::SendRecv, None, None, None);
        let (offer, pending) = api.apply().ok_or("no offer to make")?;
        Ok(Self {
            rtc,
            mid,
            offer: Some(offer.to_sdp_string()),
            pending: Some(pending),
            first_answered: false,
            pipeline: None,
            connected: false,
            gate: None,
            lost: None,
            tracker: StreamTracker::default(),
            deadline: now,
            video_keys: std::collections::HashMap::new(),
            unasked: Vec::new(),
            diag_video_data: false,
            diag_video_unmapped: false,
            video_rx: None,
            peer_keyframe: None,
            tracks: Vec::new(),
            sources: std::collections::HashMap::new(),
        })
    }

    /// Tells the peer which SSRC belongs to which receive section. The
    /// service's answer carries neither `a=ssrc` lines nor the mid header
    /// extension for the sections it sends on, so the ack's track list is the
    /// only mapping there is. A section's previous source is forgotten, or a
    /// keyframe request could go to it instead.
    fn expect_tracks(&mut self) {
        let mut changed = Vec::new();
        for track in &self.tracks {
            let mid = self
                .video_keys
                .iter()
                .find(|(_, (_, id))| *id == track.stream_id)
                .map(|(mid, _)| *mid);
            let ssrc = Ssrc::from(track.ssrc);
            if let Some(mid) = mid
                && track.ssrc != 0
                && self.rtc.media(mid).is_some()
                && self.sources.get(&mid) != Some(&ssrc)
            {
                changed.push((mid, ssrc));
            }
        }
        let mut api = self.rtc.direct_api();
        // A source can move to another section, and stays on its first one
        // unless it is removed: all old ones go before any is added.
        self.sources
            .retain(|_, ssrc| !changed.iter().any(|(_, new)| new == ssrc));
        for (mid, ssrc) in &changed {
            api.remove_stream_rx(*ssrc);
            if let Some(old) = self.sources.insert(*mid, *ssrc) {
                api.remove_stream_rx(old);
            }
        }
        for (mid, ssrc) in changed {
            api.expect_stream_rx(ssrc, None, mid, Some(source_name(ssrc)));
        }
    }

    fn accept_answer(&mut self, sdp: &str) -> Result<(), String> {
        let answer = SdpAnswer::from_sdp_string(&sanitize_answer(sdp)).map_err(|e| {
            tracing::warn!("answer parse error: {e}");
            "answer did not parse"
        })?;
        let pending = self.pending.take().ok_or("answer without an offer")?;
        self.rtc
            .sdp_api()
            .accept_answer(pending, answer)
            .map_err(|e| format!("answer rejected: {e}"))
    }

    fn receive(&mut self, data: &[u8], source: SocketAddr, local: SocketAddr) {
        if let Ok(contents) = data.try_into() {
            let _ = self.rtc.handle_input(RtcInput::Receive(
                Instant::now(),
                Receive {
                    proto: Protocol::Udp,
                    source,
                    destination: local,
                    contents,
                },
            ));
        }
    }

    /// Writes one encoded frame to the peer; dropped before media is up.
    fn write(&mut self, frame: EncodedFrame) {
        if !self.connected {
            return;
        }
        let Some(pt) = self
            .rtc
            .writer(self.mid)
            .and_then(|w| w.payload_params().next().map(|p| p.pt()))
        else {
            return;
        };
        if let Some(w) = self.rtc.writer(self.mid) {
            let time = MediaTime::new(u64::from(frame.timestamp), Frequency::FORTY_EIGHT_KHZ);
            let _ = w.write(pt, Instant::now(), time, frame.payload);
        }
    }

    /// Writes one encoded video frame to `mid` at the negotiated H.264 payload
    /// type, on the 90 kHz RTP clock; dropped before media is up.
    fn write_video(&mut self, mid: Mid, frame: EncodedVideo) {
        if !self.connected {
            return;
        }
        let Some(pt) = self.rtc.writer(mid).and_then(|w| {
            w.payload_params()
                .find(|p| p.spec().codec.is_video())
                .map(|p| p.pt())
        }) else {
            return;
        };
        if let Some(w) = self.rtc.writer(mid) {
            let ticks = frame.timestamp_us.saturating_mul(90) / 1_000;
            let time = MediaTime::new(ticks, Frequency::NINETY_KHZ);
            let _ = w.write(pt, Instant::now(), time, frame.data);
        }
    }

    /// Asks the peer for a keyframe on `mid` (a PLI). False when the section
    /// has no known source to ask.
    fn request_keyframe(&mut self, mid: Mid) -> bool {
        let source = self.sources.get(&mid).map(|ssrc| source_name(*ssrc));
        self.rtc
            .writer(mid)
            .is_some_and(|mut w| w.request_keyframe(source, KeyframeRequestKind::Pli).is_ok())
    }

    /// Remembers the sections the peer accepted: which mid carries which
    /// tile and stream. A section given to a new stream, or a tile moved to a
    /// new stream id, resets the old decoder.
    fn commit_video(&mut self, video: &Video) {
        let mut keys = std::collections::HashMap::new();
        for (index, slot) in video.committed.iter().enumerate() {
            if let (Some(&mid), Some((key, id))) = (video.mids.get(index + 1), slot) {
                keys.insert(mid, (key.clone(), *id));
            }
        }
        for (mid, old) in &self.video_keys {
            if keys.get(mid).is_none_or(|new| new != old)
                && let Some(rx) = &self.video_rx
            {
                rx.reset(&old.0);
            }
        }
        self.unasked.retain(|mid| keys.contains_key(mid));
        for (mid, new) in &keys {
            if self.video_keys.get(mid) != Some(new) && !self.unasked.contains(mid) {
                self.unasked.push(*mid);
            }
        }
        self.video_keys = keys;
        self.expect_tracks();
    }

    /// Asks once for a keyframe on every newly received stream. Its first one
    /// can arrive before the section is mapped to its tile (it is dropped
    /// then), and a still shared screen sends no later frame that would show
    /// one is missing. A stream whose source is not known yet is asked later.
    /// True when it asked for any.
    fn ask_for_first_pictures(&mut self) -> bool {
        if self.unasked.is_empty() || !self.connected {
            return false;
        }
        let mut asked = false;
        for mid in std::mem::take(&mut self.unasked) {
            if self.request_keyframe(mid) {
                asked = true;
            } else {
                self.unasked.push(mid);
            }
        }
        asked
    }

    /// Puts str0m and the video state back to what the peer last accepted
    /// after a resubscribe failed. Any mids the failed offer added were never
    /// applied to str0m, and `set_direction` already changed its session, so
    /// both are restored here; the next attempt makes a real offer again.
    fn rollback_video(&mut self, video: &mut Video) {
        video.mids.truncate(video.committed_mids);
        video.sections = video.committed.clone();
        video.last_offer = video.committed_offer.clone();
        let camera_dir = if video.negotiated.camera {
            Direction::SendRecv
        } else {
            Direction::Inactive
        };
        let mids = video.mids.clone();
        let mut api = self.rtc.sdp_api();
        if let Some(&camera) = mids.first() {
            api.set_direction(camera, camera_dir);
            for (index, slot) in video.committed.iter().enumerate() {
                let Some(&mid) = mids.get(index + 1) else {
                    continue;
                };
                let dir = if slot.is_some() {
                    Direction::RecvOnly
                } else {
                    Direction::Inactive
                };
                api.set_direction(mid, dir);
            }
        }
        // Dropped without `apply`: the session directions are back to the
        // committed ones and no pending offer is created.
    }

    /// Applies the video section plan (camera and receive sections) and
    /// returns the offer SDP: a new offer, or the last one resent when only
    /// the signalling stream ids changed.
    fn video_offer(
        &mut self,
        video: &mut Video,
        plan: &[Option<(TileKey, u32)>],
        camera: bool,
    ) -> Option<String> {
        let mut api = self.rtc.sdp_api();
        let camera_dir = if camera {
            Direction::SendRecv
        } else {
            Direction::Inactive
        };
        if video.mids.is_empty() {
            let mid = api.add_media(
                MediaKind::Video,
                camera_dir,
                Some("parla-camera".into()),
                None,
                None,
            );
            video.mids.push(mid);
            for slot in plan {
                let Some((_, id)) = slot else { continue };
                let mid = api.add_media(
                    MediaKind::Video,
                    Direction::RecvOnly,
                    Some(id.to_string()),
                    None,
                    None,
                );
                video.mids.push(mid);
            }
        } else {
            api.set_direction(video.mids[0], camera_dir);
            for (index, slot) in plan.iter().enumerate() {
                let dir = if slot.is_some() {
                    Direction::RecvOnly
                } else {
                    Direction::Inactive
                };
                match video.mids.get(index + 1) {
                    Some(&mid) => api.set_direction(mid, dir),
                    None => {
                        let Some((_, id)) = slot else { continue };
                        let mid = api.add_media(
                            MediaKind::Video,
                            Direction::RecvOnly,
                            Some(id.to_string()),
                            None,
                            None,
                        );
                        video.mids.push(mid);
                    }
                }
            }
            for mid in video.mids.iter().skip(1 + plan.len()) {
                api.set_direction(*mid, Direction::Inactive);
            }
        }
        match api.apply() {
            Some((offer, pending)) => {
                self.pending = Some(pending);
                Some(offer.to_sdp_string())
            }
            // No SDP difference (only the signalling stream ids changed):
            // the same offer is resent with the new ids.
            None => video.last_offer.clone(),
        }
    }

    /// Runs the peer to its next timeout (one mutation, then a full drain),
    /// sending what it transmits and handling what it reports.
    async fn drain(&mut self, sock: &UdpSocket) {
        loop {
            match self.rtc.poll_output() {
                Ok(RtcOutput::Timeout(t)) => {
                    self.deadline = t;
                    return;
                }
                Ok(RtcOutput::Transmit(t)) => {
                    let sent = match &self.gate {
                        Some(gate) => gate.send(sock, &t.contents, t.destination).await,
                        None => sock.send_to(&t.contents, t.destination).await.map(drop),
                    };
                    if let Err(e) = sent {
                        tracing::debug!("media send failed: {e}");
                    }
                }
                Ok(RtcOutput::Event(e)) => self.on_event(e),
                Err(e) => {
                    self.lost.get_or_insert(format!("media error: {e}"));
                    self.deadline = Instant::now() + Duration::from_secs(1);
                    return;
                }
            }
        }
    }

    fn on_event(&mut self, event: RtcEvent) {
        match event {
            RtcEvent::Connected => self.connected = true,
            RtcEvent::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                self.lost.get_or_insert("media connection lost".into());
            }
            RtcEvent::MediaData(d) => {
                if d.mid == self.mid {
                    // Only audio reaches the audio pipeline's stream tracker.
                    let Some(p) = &self.pipeline else { return };
                    let seq = **d.seq_range.end() as u16;
                    match self.tracker.observe(seq, d.time.numer() as u32) {
                        Verdict::Hold => return,
                        Verdict::Reset => p.reset_stream(),
                        Verdict::Push => {}
                    }
                    p.push_packet(RtpPacket {
                        seq,
                        payload: d.data.to_vec(),
                    });
                } else if let Some(key) = self.video_keys.get(&d.mid).map(|(key, _)| key.clone())
                    && let Some(rx) = &self.video_rx
                {
                    if !self.diag_video_data {
                        self.diag_video_data = true;
                        tracing::info!("video: first remote frame, {} bytes", d.data.len());
                    }
                    rx.push(&key, d.data.to_vec(), d.contiguous);
                } else if !self.diag_video_unmapped {
                    self.diag_video_unmapped = true;
                    tracing::info!(
                        "video: media on a section with no tile ({} mapped sections)",
                        self.video_keys.len()
                    );
                }
            }
            RtcEvent::KeyframeRequest(request) => self.peer_keyframe = Some(request.mid),
            _ => {}
        }
    }
}

/// One tile's wanted receive stream.
type ReceiveSlot = Option<(TileKey, u32)>;

/// What the call wants from the peer: the camera and the receive streams in
/// offer order.
#[derive(Clone, Debug, Default)]
struct Want {
    camera: bool,
    /// In offer order (first appearance); compared as a set.
    receive: Vec<(TileKey, u32)>,
}

impl PartialEq for Want {
    fn eq(&self, other: &Self) -> bool {
        if self.camera != other.camera || self.receive.len() != other.receive.len() {
            return false;
        }
        let mut mine = self.receive.clone();
        let mut theirs = other.receive.clone();
        mine.sort();
        theirs.sort();
        mine == theirs
    }
}

impl Eq for Want {}

/// A running camera (or the screen share child's camera).
struct Camera {
    sender: VideoSender,
    /// The engine's id for this sender; a replaced sender's events are stale.
    generation: u64,
    /// Encoded frames the engine queue could not take.
    loss: Arc<FrameLoss>,
    started: bool,
    /// The camera section is negotiated `SendRecv` and media is connected.
    ready: bool,
    /// The next frame written must be a keyframe (the section just opened, or
    /// the queue dropped frames).
    await_keyframe: bool,
    width: u32,
    height: u32,
    fps: u32,
    kbps: u32,
    /// When a peer PLI/FIR last forced a keyframe.
    last_peer_keyframe: Option<Instant>,
    /// A peer asked for a keyframe that is not forced yet.
    peer_wants_keyframe: bool,
}

/// The call's video: what the meeting offers, what the window shows, the
/// media sections and the camera sender.
struct Video {
    codecs: Arc<dyn VideoCodecs>,
    frames: Arc<VideoFrames>,
    role: Role,
    /// The offered streams, in first-appearance order.
    offers: Vec<RemoteVideo>,
    /// The chosen source for each offered tile.
    sources: std::collections::HashMap<TileKey, chime_signal::VideoSource>,
    /// The last list sent to the owner.
    reported: Vec<RemoteVideo>,
    /// Video media sections in SDP order; `mids[0]` is the camera.
    mids: Vec<Mid>,
    /// Receive sections (parallel to `mids[1..]`): the tile and its stream id.
    sections: Vec<ReceiveSlot>,
    /// The sections the peer accepted.
    committed: Vec<ReceiveSlot>,
    /// How many video mids str0m knows (those the peer accepted).
    committed_mids: usize,
    /// The offer SDP the peer accepted; an ids-only change resends it.
    committed_offer: Option<String>,
    /// What the peer has accepted.
    negotiated: Want,
    /// A subscribe carrying a video offer is awaiting its ack.
    in_flight: bool,
    /// What that subscribe carries.
    sent: Option<Want>,
    sent_sections: Option<Vec<ReceiveSlot>>,
    /// The last offer SDP (an ids-only change resends it).
    last_offer: Option<String>,
    /// The wanted state of a failed resubscribe; retried only when it changes.
    failed: Option<Want>,
    /// When that resubscribe failed.
    failed_at: Option<Instant>,
    camera: Option<Camera>,
    /// The engine's id for the current camera sender.
    camera_generation: u64,
    /// Receives every incoming stream; shared with the peer as an `Arc`.
    receiver: Option<Arc<VideoReceiver>>,
}

impl Video {
    fn new(codecs: Arc<dyn VideoCodecs>, frames: Arc<VideoFrames>, role: Role) -> Self {
        Self {
            codecs,
            frames,
            role,
            offers: Vec::new(),
            sources: std::collections::HashMap::new(),
            reported: Vec::new(),
            mids: Vec::new(),
            sections: Vec::new(),
            committed: Vec::new(),
            committed_mids: 0,
            committed_offer: None,
            negotiated: Want::default(),
            in_flight: false,
            sent: None,
            sent_sections: None,
            last_offer: None,
            failed: None,
            failed_at: None,
            camera: None,
            camera_generation: 0,
            receiver: None,
        }
    }

    /// The wanted state: visible offered streams and a started camera.
    fn wanted(&self) -> Want {
        let visible = self.frames.visible();
        let mut receive: Vec<(TileKey, u32)> = self
            .offers
            .iter()
            .filter(|o| visible.contains(&o.key))
            .filter_map(|o| {
                self.sources
                    .get(&o.key)
                    .map(|s| (o.key.clone(), s.stream_id))
            })
            .collect();
        receive.truncate(MAX_VIDEO_SECTIONS);
        Want {
            camera: self.camera.as_ref().is_some_and(|c| c.started),
            receive,
        }
    }

    /// Folds one INDEX into the offered list; `VideoStreams` only on a change.
    fn on_index(
        &mut self,
        sources: Vec<chime_signal::VideoSource>,
        self_id: &str,
    ) -> Vec<CallEvent> {
        // A failed subscribe is tried again on a later INDEX, not on every one.
        if self
            .failed_at
            .is_none_or(|at| at.elapsed() >= RESUBSCRIBE_RETRY)
        {
            self.failed = None;
        }
        // The offered list keeps the order it had; new tiles are appended in
        // frame order, so it is stable across INDEX frames.
        let mut appearance: Vec<TileKey> = Vec::new();
        let mut chosen: std::collections::HashMap<TileKey, chime_signal::VideoSource> =
            std::collections::HashMap::new();
        for source in sources {
            let content = source.attendee_id.ends_with(CONTENT_SUFFIX);
            let user = source
                .attendee_id
                .strip_suffix(CONTENT_SUFFIX)
                .unwrap_or(&source.attendee_id);
            // Our own attendee's sources are never listed, with or without
            // the content suffix.
            if user == self_id {
                continue;
            }
            let kind = if content {
                VideoKind::Screen
            } else {
                VideoKind::Camera
            };
            let key = TileKey::new(user, kind);
            let better = match chosen.get(&key) {
                None => true,
                Some(current) => {
                    source.max_bitrate_kbps > current.max_bitrate_kbps
                        || (source.max_bitrate_kbps == current.max_bitrate_kbps
                            && source.stream_id > current.stream_id)
                }
            };
            if better {
                chosen.insert(key.clone(), source);
                if !appearance.contains(&key) {
                    appearance.push(key);
                }
            }
        }
        let mut offered: Vec<RemoteVideo> = Vec::new();
        for old in &self.offers {
            if chosen.contains_key(&old.key) {
                offered.push(RemoteVideo {
                    key: old.key.clone(),
                    external_user_id: chosen[&old.key].external_user_id.clone(),
                });
            }
        }
        for key in appearance {
            if !offered.iter().any(|o| o.key == key) {
                offered.push(RemoteVideo {
                    external_user_id: chosen[&key].external_user_id.clone(),
                    key,
                });
            }
        }
        for old in &self.offers {
            if !offered.iter().any(|o| o.key == old.key) {
                if let Some(rx) = &self.receiver {
                    rx.reset(&old.key);
                }
                self.frames.remove(&old.key);
            }
        }
        self.offers = offered;
        self.sources = chosen;
        if self.offers == self.reported {
            return Vec::new();
        }
        self.reported = self.offers.clone();
        vec![CallEvent::VideoStreams(self.offers.clone())]
    }

    /// Starts the receiver the first time a receive section is wanted.
    fn ensure_receiver(&mut self, key: tokio::sync::mpsc::Sender<TileKey>) {
        if self.receiver.is_some() {
            return;
        }
        let key_tx = key;
        let need_keyframe = Box::new(move |k: &TileKey| {
            let _ = key_tx.try_send(k.clone());
        });
        match VideoReceiver::start(self.codecs.clone(), self.frames.clone(), need_keyframe) {
            // Both holders live on the engine thread (the peer only pushes);
            // an `Rc` would make `Engine` non-`Send` for the call thread.
            #[allow(clippy::arc_with_non_send_sync)]
            Ok(rx) => self.receiver = Some(Arc::new(rx)),
            Err(e) => tracing::warn!("video receiver: {e}"),
        }
    }

    /// The camera section's mid, once it exists.
    fn camera_mid(&self) -> Option<Mid> {
        self.mids.first().copied()
    }

    /// The video send descriptor for the current camera.
    fn camera_send(&self, camera: bool) -> Option<chime_signal::VideoSend> {
        if !camera {
            return None;
        }
        let cam = self.camera.as_ref()?;
        // The screen share child declares the screen profile to the meeting.
        let (kbps, fps, width, height) = if self.role == Role::Content {
            (SCREEN_KBPS, SCREEN_FPS, SCREEN_WIDTH, SCREEN_HEIGHT)
        } else {
            (cam.kbps, cam.fps, cam.width, cam.height)
        };
        Some(chime_signal::VideoSend {
            max_bitrate_kbps: kbps,
            framerate: fps,
            width,
            height,
        })
    }

    fn stop_camera(&mut self) {
        if let Some(cam) = self.camera.take() {
            let _ = cam.sender.stop_within(VIDEO_STOP_WITHIN);
        }
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        self.stop_camera();
        if let Some(rx) = self.receiver.take() {
            match Arc::try_unwrap(rx) {
                Ok(rx) => {
                    let _ = rx.stop_within(VIDEO_STOP_WITHIN);
                }
                Err(shared) => {
                    // The peer still holds it (it outlives us only on a
                    // path that never ran).
                    tracing::warn!(
                        "video receiver still shared: {}",
                        Arc::strong_count(&shared)
                    );
                }
            }
        }
        self.frames.clear();
    }
}

/// Plans the receive sections: sections whose stream is still wanted keep
/// their place, the first free sections are reused, then new ones are added
/// (up to [`MAX_VIDEO_SECTIONS`]).
fn plan_sections(current: &[ReceiveSlot], wanted: &[(TileKey, u32)]) -> Vec<ReceiveSlot> {
    let mut plan = current.to_vec();
    // A section whose stream is no longer wanted becomes free.
    for slot in &mut plan {
        if slot
            .as_ref()
            .is_some_and(|(key, _)| !wanted.iter().any(|(wanted, _)| wanted == key))
        {
            *slot = None;
        }
    }
    let mut remaining = Vec::new();
    for (key, id) in wanted {
        match plan
            .iter_mut()
            .find(|slot| slot.as_ref().is_some_and(|(k, _)| k == key))
        {
            Some(slot) => *slot = Some((key.clone(), *id)),
            None => remaining.push((key.clone(), *id)),
        }
    }
    for (key, id) in remaining {
        match plan.iter_mut().position(|slot| slot.is_none()) {
            Some(index) => plan[index] = Some((key, id)),
            None if plan.len() < MAX_VIDEO_SECTIONS => plan.push(Some((key, id))),
            None => break,
        }
    }
    plan
}

/// The receive stream ids for a plan: one per video section, `0` for the
/// camera and for inactive sections.
fn receive_ids(plan: &[ReceiveSlot]) -> Vec<u32> {
    let mut ids = Vec::with_capacity(plan.len() + 1);
    ids.push(0);
    ids.extend(
        plan.iter()
            .map(|slot| slot.as_ref().map_or(0, |(_, id)| *id)),
    );
    ids
}

/// Events of a screen share's own call, forwarded to the parent.
struct Content {
    call: Option<NativeCall>,
    events: CallEvents,
}

impl Content {
    /// Ends the share: no frame goes out once this returns, though the child's
    /// leave takes a while longer. Its events are kept: the parent waits for
    /// `Left` (or the end of the stream) before starting another share.
    fn stop(&mut self) {
        if let Some(call) = self.call.take() {
            call.cut_media();
            // Never block the parent's engine on the child's leave.
            call.leave_detached();
        }
    }
}

impl Drop for Content {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A microphone that never produces a frame: the screen share's audio.
struct SilentSource;

impl super::pipeline::AudioSource for SilentSource {
    fn start(
        &mut self,
        _out: super::pipeline::CaptureTx,
    ) -> Result<(), super::pipeline::PipelineError> {
        Ok(())
    }
}

/// A speaker that drops what it is given and never asks for more: no device,
/// no clock. The jitter buffer stays bounded and simply is not drained.
struct NullSink;

impl super::pipeline::AudioSink for NullSink {
    fn start(
        &mut self,
        _demand: super::pipeline::PlayoutTx,
    ) -> Result<(), super::pipeline::PipelineError> {
        Ok(())
    }
    fn write(&mut self, _pcm: &[f32]) {}
    fn queued_samples(&self) -> usize {
        0
    }
    fn delay_ms(&self) -> u32 {
        0
    }
}

/// A camera sender event that must never be dropped.
enum SenderStatus {
    Started {
        generation: u64,
        width: u32,
        height: u32,
    },
    Failed {
        generation: u64,
        error: crate::video::VideoError,
    },
}

/// One encoded frame on its way to the engine, tagged with its sender.
type SentFrame = (u64, EncodedVideo);

/// The sender thread's view of a full engine queue: drop deltas until the
/// next keyframe and ask the encoder for one.
#[derive(Default)]
struct FrameLoss {
    dropping: AtomicBool,
    request: AtomicBool,
}

impl FrameLoss {
    /// Queues an encoded frame, or starts dropping at a keyframe boundary
    /// when the engine is behind.
    fn send(
        &self,
        tx: &tokio::sync::mpsc::Sender<SentFrame>,
        generation: u64,
        frame: EncodedVideo,
    ) {
        if self.dropping.load(Ordering::Acquire) {
            if !frame.keyframe {
                return;
            }
            self.dropping.store(false, Ordering::Release);
        }
        match tx.try_send((generation, frame)) {
            Ok(()) => {}
            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                // Receivers cannot decode past the hole: wait for a keyframe.
                self.dropping.store(true, Ordering::Release);
                self.request.store(true, Ordering::Release);
            }
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {}
        }
    }

    /// Takes a pending "ask the encoder for a keyframe" request.
    fn take_request(&self) -> bool {
        self.request.swap(false, Ordering::AcqRel)
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn a_service_answer_with_repeated_payloads_is_cleaned_and_parses() {
        let section = "m=video 9 UDP/TLS/RTP/SAVPF 96 97 97\r\n\
c=IN IP4 0.0.0.0\r\n\
a=ice-ufrag:abcd\r\n\
a=ice-pwd:abcdefghijklmnopqrstuvwx\r\n\
a=fingerprint:sha-256 00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF\r\n\
a=setup:passive\r\n\
a=mid:v1\r\n\
a=sendonly\r\n\
a=rtcp-mux\r\n\
a=rtpmap:96 H264/90000\r\n\
a=rtcp-fb:96 nack\r\n\
a=rtcp-fb:96 nack pli\r\n\
a=fmtp:96 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f\r\n\
a=rtpmap:97 rtx/90000\r\n\
a=fmtp:97 apt=96\r\n\
a=rtpmap:97 rtx/90000\r\n\
a=fmtp:97 apt=96\r\n";
        let sdp = format!(
            "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\na=group:BUNDLE v1 v2\r\n{section}{}",
            section.replace("a=mid:v1", "a=mid:v2")
        );
        assert!(
            SdpAnswer::from_sdp_string(&sdp).is_err(),
            "the parser rejects the raw answer; if this changes the clean-up can go"
        );
        let clean = sanitize_answer(&sdp);
        assert_eq!(
            clean
                .matches("m=video 9 UDP/TLS/RTP/SAVPF 96 97\r\n")
                .count(),
            2
        );
        assert_eq!(
            clean.matches("a=rtpmap:97 rtx/90000").count(),
            2,
            "once per section"
        );
        assert_eq!(clean.matches("a=fmtp:97 apt=96").count(), 2);
        // Distinct feedback lines of one payload are all kept.
        assert_eq!(clean.matches("a=rtcp-fb:96 nack").count(), 4);
        SdpAnswer::from_sdp_string(&clean).expect("the cleaned answer parses");
        // An answer with nothing repeated is untouched.
        assert_eq!(sanitize_answer(&clean), clean);
    }

    /// A packet `n` frames into a stream that starts at `seq0` and clock `ts0`.
    fn pkt(seq0: u16, ts0: u32, n: u32) -> (u16, u32) {
        (seq0.wrapping_add(n as u16), ts0.wrapping_add(n * 960))
    }

    fn feed(t: &mut StreamTracker, p: (u16, u32)) -> Verdict {
        t.observe(p.0, p.1)
    }

    #[test]
    fn small_steps_and_wraps_continue_the_stream() {
        assert!(continues((100, 0), (101, 960)));
        assert!(continues((100, 960), (90, 0)));
        assert!(continues((65_535, 0), (3, 4 * 960)));
        assert!(continues((3, 4 * 960), (65_530, 0)));
        // A silent gap (DTX) moves the clock a lot at a small step.
        assert!(continues((100, 0), (101, 480_000)));
    }

    #[test]
    fn a_loss_burst_on_the_same_stream_continues() {
        assert!(continues((100, 0), (600, 500 * 960)));
    }

    #[test]
    fn a_big_jump_or_a_clock_break_is_not_the_same_stream() {
        assert!(!continues((100, 0), (40_000, 40_000 * 960)));
        // A mid-size step (inside the old 3000 threshold) with a random clock.
        assert!(!continues((100, 0), (1_500, 3_000_000_000)));
    }

    #[test]
    fn a_new_stream_resets_once_after_two_agreeing_packets() {
        let mut t = StreamTracker::default();
        for n in 0..5 {
            assert_eq!(feed(&mut t, pkt(100, 5_000, n)), Verdict::Push);
        }
        let (s, c) = (30_000, 2_000_000_000);
        assert_eq!(feed(&mut t, pkt(s, c, 0)), Verdict::Hold);
        assert_eq!(feed(&mut t, pkt(s, c, 1)), Verdict::Reset);
        for n in 2..10 {
            assert_eq!(feed(&mut t, pkt(s, c, n)), Verdict::Push);
        }
    }

    #[test]
    fn a_mid_range_sequence_change_is_caught_by_the_clock() {
        let mut t = StreamTracker::default();
        assert_eq!(feed(&mut t, pkt(100, 5_000, 0)), Verdict::Push);
        // 1,500 packets away: the old seq-only rule (3,000) would miss it.
        let (s, c) = (1_600, 3_100_000_000);
        assert_eq!(feed(&mut t, pkt(s, c, 0)), Verdict::Hold);
        assert_eq!(feed(&mut t, pkt(s, c, 1)), Verdict::Reset);
    }

    #[test]
    fn interleaved_streams_never_reset() {
        let mut t = StreamTracker::default();
        let (a, b) = ((100u16, 5_000u32), (30_000u16, 2_000_000_000u32));
        assert_eq!(feed(&mut t, pkt(a.0, a.1, 0)), Verdict::Push);
        for n in 1..200 {
            let v = feed(&mut t, pkt(a.0, a.1, n));
            assert_eq!(v, Verdict::Push);
            let v = feed(&mut t, pkt(b.0, b.1, n));
            assert_eq!(v, Verdict::Hold);
        }
    }

    fn person(attendee: &str, stream: u32, dropped: bool) -> chime_signal::Participant {
        chime_signal::Participant {
            attendee_id: attendee.into(),
            external_user_id: format!("ext-{attendee}"),
            muted: false,
            dropped,
            stream_id: stream,
        }
    }

    #[test]
    fn a_content_share_attendee_is_a_share_not_a_person() {
        let (people, sharing) = split_people(vec![
            person("a1", 1, false),
            person("a2", 2, false),
            person("a2#content", 3, false),
        ]);
        assert!(sharing);
        assert_eq!(
            people
                .iter()
                .map(|p| p.attendee_id.as_str())
                .collect::<Vec<_>>(),
            ["a1", "a2"]
        );
        // A dropped share has ended.
        let (_, sharing) =
            split_people(vec![person("a1", 1, false), person("a1#content", 3, true)]);
        assert!(!sharing);
    }

    #[test]
    fn speaking_streams_map_to_attendees() {
        let (people, _) = split_people(vec![person("a1", 1, false), person("a2", 2, false)]);
        assert_eq!(speaking_attendees(&[2, 9], &people), vec!["a2".to_string()]);
        assert!(speaking_attendees(&[], &people).is_empty());
    }

    #[test]
    fn a_new_attendee_list_names_speakers_it_could_not_before() {
        let mut r = Roster::default();
        // Stream 2 speaks before the list says whose it is.
        assert!(r.on_speaking(vec![2]).is_empty());
        let out = r.on_people(vec![person("a1", 1, false), person("a2", 2, false)]);
        assert!(
            out.contains(&CallEvent::Speaking(vec!["a2".into()])),
            "{out:?}"
        );
        // The same list again changes nothing.
        let out = r.on_people(vec![person("a1", 1, false), person("a2", 2, false)]);
        assert!(
            !out.iter().any(|e| matches!(e, CallEvent::Speaking(_))),
            "{out:?}"
        );
        // The speaker drops out: nobody speaks.
        let out = r.on_people(vec![person("a1", 1, false), person("a2", 2, true)]);
        assert!(out.contains(&CallEvent::Speaking(vec![])), "{out:?}");
    }

    /// Runs `peer` until it only waits: what it sends and what it reports.
    fn poll(peer: &mut Rtc) -> (Vec<Vec<u8>>, Vec<RtcEvent>) {
        let (mut sent, mut events) = (Vec::new(), Vec::new());
        loop {
            match peer.poll_output().expect("poll") {
                RtcOutput::Timeout(_) => return (sent, events),
                RtcOutput::Transmit(t) => sent.push(t.contents.to_vec()),
                RtcOutput::Event(e) => events.push(e),
            }
        }
    }

    /// Hands `peer` one datagram and returns what it did with it.
    fn deliver(
        peer: &mut Rtc,
        now: Instant,
        (source, destination): (SocketAddr, SocketAddr),
        datagram: &[u8],
    ) -> (Vec<Vec<u8>>, Vec<RtcEvent>) {
        let receive = Receive {
            proto: Protocol::Udp,
            source,
            destination,
            contents: datagram.try_into().expect("datagram"),
        };
        peer.handle_input(RtcInput::Receive(now, receive))
            .expect("receive");
        poll(peer)
    }

    /// A lost packet costs its own 20 ms, rebuilt from the next packet. It
    /// must not hold up the audio behind it: that empties the speaker, and
    /// then more arrives at once than the jitter buffer takes. Both peers, the
    /// network and the speaker run on a clock the test moves, so a busy
    /// machine cannot add a cut of its own.
    #[test]
    fn a_lost_packet_does_not_cut_the_audio() {
        use super::super::FRAME_SAMPLES;
        use super::super::jitter::{JitterBuffer, Playout};
        use super::super::pipeline::SINK_TARGET_SAMPLES;

        const PACKETS: u64 = 400;
        const LOSE_ONE_IN: u64 = 40;
        let step = Duration::from_millis(20);
        let ours: SocketAddr = "127.0.0.1:5000".parse().unwrap();
        let theirs: SocketAddr = "127.0.0.1:6000".parse().unwrap();

        let mut rtp = Rtp::new(ours, false).expect("rtp");
        let mut now = Instant::now();
        let mut host = Rtc::builder()
            .clear_codecs()
            .enable_opus(true, false)
            .set_ice_lite(true)
            .build(now);
        host.add_local_candidate(Candidate::host(theirs, "udp").unwrap());
        let offer = rtp.offer.take().expect("offer");
        let offer = str0m::change::SdpOffer::from_sdp_string(&offer).unwrap();
        let answer = host.sdp_api().accept_offer(offer).unwrap();
        rtp.accept_answer(&answer.to_sdp_string()).unwrap();

        let mut jitter = JitterBuffer::new();
        let (mut sent, mut lost, mut arrived) = (0, 0, 0);
        let (mut queued, mut playing, mut cuts) = (0, false, 0);
        for _ in 0..PACKETS + 250 {
            now += step;
            rtp.rtc.handle_input(RtcInput::Timeout(now)).unwrap();
            host.handle_input(RtcInput::Timeout(now)).unwrap();
            let up = rtp.rtc.is_connected() && host.is_connected();
            if up && sent < PACKETS {
                let writer = host.writer(rtp.mid).expect("writer");
                let pt = writer.payload_params().next().expect("opus").pt();
                let time = MediaTime::new(sent * 960, Frequency::FORTY_EIGHT_KHZ);
                writer.write(pt, now, time, vec![0; 40]).unwrap();
                // str0m makes the packet on its next timeout: this step's.
                host.handle_input(RtcInput::Timeout(now)).unwrap();
                sent += 1;
            }

            // The network: no delay, and one audio packet in 40 is lost.
            let mut to_host = poll(&mut rtp.rtc).0;
            let mut to_us = poll(&mut host).0;
            while !(to_host.is_empty() && to_us.is_empty()) {
                for datagram in std::mem::take(&mut to_host) {
                    to_us.extend(deliver(&mut host, now, (ours, theirs), &datagram).0);
                }
                for datagram in std::mem::take(&mut to_us) {
                    let audio = datagram[0] >> 6 == 2 && datagram[1] & 0x7f == 111;
                    if audio && sent % LOSE_ONE_IN == 0 {
                        lost += 1;
                        continue;
                    }
                    let (out, events) = deliver(&mut rtp.rtc, now, (theirs, ours), &datagram);
                    to_host.extend(out);
                    for event in events {
                        if let RtcEvent::MediaData(d) = event {
                            arrived += 1;
                            jitter.push(**d.seq_range.end() as u16, d.data.to_vec());
                        }
                    }
                }
            }

            // The speaker plays 20 ms, then the media thread tops it up.
            playing |= queued >= SINK_TARGET_SAMPLES * 3 / 4;
            if playing && sent < PACKETS {
                if queued < FRAME_SAMPLES {
                    cuts += 1;
                    playing = false;
                }
                queued = queued.saturating_sub(FRAME_SAMPLES);
            }
            while queued < SINK_TARGET_SAMPLES && jitter.pop() != Playout::Empty {
                queued += FRAME_SAMPLES;
            }
        }

        let stats = jitter.stats();
        let seen = format!("{sent} sent, {lost} lost, {arrived} arrived, {cuts} cuts, {stats:?}");
        assert_eq!((sent, lost), (PACKETS, PACKETS / LOSE_ONE_IN), "{seen}");
        assert_eq!(arrived, sent - lost, "{seen}");
        assert_eq!(cuts, 0, "{seen}");
        assert_eq!(stats.late + stats.overflow, 0, "{seen}");
    }

    #[test]
    fn a_new_stream_id_for_the_same_tile_resets_its_decoder() {
        use crate::video::{EncoderSettings, FakeCodecs, test_pattern};

        let frames = Arc::new(VideoFrames::default());
        let key = TileKey::new("u_alice", VideoKind::Camera);
        frames.set_visible(&key, true);
        let mut video = Video::new(Arc::new(FakeCodecs), frames.clone(), Role::Normal);
        let camera_mid = Mid::from("cam");
        let section_mid = Mid::from("sec");
        video.mids = vec![camera_mid, section_mid];
        video.committed = vec![Some((key.clone(), 11))];

        let mut rtp = Rtp::new("127.0.0.1:0".parse().unwrap(), true).expect("rtp");
        #[allow(clippy::arc_with_non_send_sync)]
        let receiver = Arc::new(
            VideoReceiver::start(Arc::new(FakeCodecs), frames.clone(), Box::new(|_| {}))
                .expect("receiver"),
        );
        rtp.video_rx = Some(receiver.clone());
        rtp.commit_video(&video);

        let mut encoder = FakeCodecs
            .encoder(EncoderSettings {
                width: 64,
                height: 36,
                fps: 15,
                bitrate_kbps: 600,
            })
            .unwrap();
        let frame = encoder
            .encode(&test_pattern(64, 36, 0), 0, true)
            .unwrap()
            .unwrap();
        receiver.push(&key, frame.data, true);
        let deadline = Instant::now() + Duration::from_secs(2);
        while receiver.stats().streams != 1 {
            assert!(Instant::now() < deadline, "the decoder never started");
            std::thread::sleep(Duration::from_millis(5));
        }

        // The same tile now receives a different stream on the same mid.
        video.committed = vec![Some((key.clone(), 12))];
        rtp.commit_video(&video);
        let deadline = Instant::now() + Duration::from_secs(2);
        while receiver.stats().streams != 0 {
            assert!(
                Instant::now() < deadline,
                "the decoder was not reset for the new stream id"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_full_frame_queue_drops_until_the_next_keyframe_and_asks_for_one() {
        use crate::video::EncodedVideo;

        fn frame(keyframe: bool, marker: u8) -> EncodedVideo {
            EncodedVideo {
                data: vec![marker],
                keyframe,
                timestamp_us: u64::from(marker),
            }
        }

        let (tx, mut rx) = tokio::sync::mpsc::channel::<(u64, EncodedVideo)>(1);
        let loss = FrameLoss::default();
        // Fill the queue, then overflow it with a delta.
        loss.send(&tx, 7, frame(false, 1));
        loss.send(&tx, 7, frame(false, 2));
        assert!(loss.take_request(), "the encoder was asked for a keyframe");
        assert!(matches!(rx.try_recv(), Ok((7, ref f)) if f.data == [1]));
        // Deltas are dropped until a keyframe...
        loss.send(&tx, 7, frame(false, 3));
        assert!(rx.try_recv().is_err(), "a delta slipped through");
        // ...which is queued and clears the gate.
        loss.send(&tx, 7, frame(true, 4));
        assert!(matches!(rx.try_recv(), Ok((7, ref f)) if f.keyframe));
        loss.send(&tx, 7, frame(false, 5));
        assert!(matches!(rx.try_recv(), Ok((7, ref f)) if !f.keyframe));
    }

    use futures::stream;

    fn close(code: CloseCode) -> Result<Message, tungstenite::Error> {
        Ok(Message::Close(Some(
            tokio_tungstenite::tungstenite::protocol::CloseFrame {
                code,
                reason: "".into(),
            },
        )))
    }

    fn signal(f: &SdkSignalFrame) -> Result<Message, tungstenite::Error> {
        Ok(Message::Binary(chime_signal::encode(f).into()))
    }

    use chime_signal::SdkSignalFrame;

    fn typed(ty: chime_signal::proto::sdk_signal_frame::Type) -> SdkSignalFrame {
        SdkSignalFrame {
            timestamp_ms: 1,
            r#type: ty as i32,
            ..Default::default()
        }
    }

    #[test]
    fn only_the_listed_close_codes_are_drops() {
        for code in [
            CloseCode::Away,
            CloseCode::Abnormal,
            CloseCode::Error,
            CloseCode::Restart,
            CloseCode::Again,
        ] {
            assert!(close_is_drop(Some(code)), "{code:?}");
        }
        assert!(close_is_drop(None), "no close frame");
        for code in [
            CloseCode::Normal,
            CloseCode::Policy,
            CloseCode::Protocol,
            CloseCode::Status,
            CloseCode::Library(4000),
            CloseCode::Library(4001),
            CloseCode::Library(4999),
            CloseCode::Bad(5000),
        ] {
            assert!(!close_is_drop(Some(code)), "{code:?}");
        }
    }

    #[tokio::test]
    async fn settle_reports_a_close_frame_that_was_pending() {
        let mut rx = stream::iter(vec![close(CloseCode::Policy)]);
        assert_eq!(
            settle(&mut rx, DRAIN_WAIT).await,
            Settled::Closed(Some(CloseCode::Policy))
        );
    }

    #[tokio::test]
    async fn settle_reports_an_error_frame_after_other_frames() {
        use chime_signal::proto::{SdkErrorFrame, sdk_signal_frame::Type};
        let mut err = typed(Type::Notification);
        err.error = Some(SdkErrorFrame {
            status: Some(403),
            description: None,
        });
        let mut rx = stream::iter(vec![
            Ok(Message::Ping(Vec::new().into())),
            signal(&typed(Type::PingPong)),
            signal(&err),
            close(CloseCode::Away),
        ]);
        assert_eq!(settle(&mut rx, DRAIN_WAIT).await, Settled::Error(403));
    }

    #[tokio::test]
    async fn settle_reports_an_audio_status_frame() {
        use chime_signal::proto::{SdkAudioStatusFrame, sdk_signal_frame::Type};
        let mut f = typed(Type::AudioStatus);
        f.audio_status = Some(SdkAudioStatusFrame {
            audio_status: Some(9),
        });
        let mut rx = stream::iter(vec![signal(&f)]);
        assert_eq!(settle(&mut rx, DRAIN_WAIT).await, Settled::AudioStatus(9));
    }

    #[tokio::test]
    async fn settle_reports_a_dead_socket_as_closed_without_a_code() {
        let mut rx = stream::iter(Vec::<Result<Message, tungstenite::Error>>::new());
        assert_eq!(settle(&mut rx, DRAIN_WAIT).await, Settled::Closed(None));
    }

    #[tokio::test]
    async fn settle_gives_up_after_its_bound_on_a_quiet_socket() {
        let mut rx = stream::pending::<Result<Message, tungstenite::Error>>();
        let start = tokio::time::Instant::now();
        assert_eq!(settle(&mut rx, DRAIN_WAIT).await, Settled::Quiet);
        assert!(start.elapsed() >= DRAIN_WAIT, "it listened for the bound");
        assert!(start.elapsed() < DRAIN_WAIT * 4);
    }

    #[tokio::test]
    async fn a_flood_of_other_frames_cannot_stretch_the_bound() {
        use chime_signal::proto::sdk_signal_frame::Type;
        let flood = stream::unfold((), |()| async {
            tokio::time::sleep(Duration::from_millis(10)).await;
            Some((signal(&typed(Type::PingPong)), ()))
        });
        let mut rx = std::pin::pin!(flood);
        let start = tokio::time::Instant::now();
        assert_eq!(settle(&mut rx, DRAIN_WAIT).await, Settled::Quiet);
        assert!(start.elapsed() < DRAIN_WAIT * 4);
    }

    #[test]
    fn a_pending_close_or_error_decides_a_write_failure() {
        let (mut err, mut audio) = (None, None);
        let r = || "signalling connection lost".to_string();
        assert!(matches!(
            judge(Settled::Quiet, r(), &mut err, &mut audio),
            End::Dropped(_)
        ));
        assert!(matches!(
            judge(Settled::Closed(None), r(), &mut err, &mut audio),
            End::Dropped(_)
        ));
        assert!(matches!(
            judge(
                Settled::Closed(Some(CloseCode::Restart)),
                r(),
                &mut err,
                &mut audio
            ),
            End::Dropped(_)
        ));
        assert!(matches!(
            judge(
                Settled::Closed(Some(CloseCode::Normal)),
                r(),
                &mut err,
                &mut audio
            ),
            End::Left
        ));
        assert!(matches!(
            judge(
                Settled::Closed(Some(CloseCode::Library(4001))),
                r(),
                &mut err,
                &mut audio
            ),
            End::Failed(_)
        ));
        assert!(matches!(
            judge(Settled::Error(403), r(), &mut err, &mut audio),
            End::Failed(_)
        ));
        assert_eq!(err, Some(403));
        assert!(matches!(
            judge(Settled::AudioStatus(5), r(), &mut err, &mut audio),
            End::Failed(_)
        ));
        assert_eq!(audio, Some(5));
    }
}
