//! What a provider hands the call window: where to load, which cookies to
//! set from native code, which hosts may load and when we are signed out.

use std::sync::Arc;

use crate::SecretText;

/// What an attendee may do with one kind of media.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MediaCapability {
    /// Neither send nor receive.
    None,
    /// Receive only.
    Receive,
    /// Send only.
    Send,
    /// Send and receive, the media service's default.
    #[default]
    SendReceive,
}

impl MediaCapability {
    pub fn can_send(self) -> bool {
        matches!(self, MediaCapability::Send | MediaCapability::SendReceive)
    }

    pub fn can_receive(self) -> bool {
        matches!(
            self,
            MediaCapability::Receive | MediaCapability::SendReceive
        )
    }
}

/// One cookie set natively before the page loads. The value is secret.
#[derive(Debug)]
pub struct SurfaceCookie {
    pub name: Arc<str>,
    pub value: SecretText,
    pub domain: Arc<str>,
    pub path: Arc<str>,
    pub secure: bool,
    pub http_only: bool,
}

/// What a native (no webview) client needs to join a call's media session.
/// Neutral: a provider maps its own meeting and attendee fields onto it.
#[derive(Debug)]
pub struct NativeCallJoin {
    pub meeting_id: Arc<str>,
    pub attendee_id: Arc<str>,
    pub external_user_id: Arc<str>,
    /// Presented to the signalling server; secret.
    pub join_token: SecretText,
    pub signaling_url: Arc<str>,
    pub audio_host_url: Arc<str>,
    /// What this attendee may do with cameras.
    pub video: MediaCapability,
    /// What this attendee may do with screen shares.
    pub content: MediaCapability,
    /// Absent when the provider does not give a TURN control endpoint.
    pub turn_control_url: Option<Arc<str>>,
    /// How this attendee's hand and reactions travel over the signalling
    /// connection; `None` when the provider has no such gestures (or this
    /// join never sends them, like a screen share's).
    pub gestures: Option<Arc<dyn CallGestureCodec>>,
}

/// A gesture in a call: a raised hand or an emoji reaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallGesture {
    /// The sender raised (`true`) or lowered their hand.
    Hand(bool),
    /// An emoji reaction, as the shortcode message reactions use.
    Reaction(String),
    /// The sender joined (or asks) and wants the others' current hand state:
    /// answer with the own `Hand`.
    StateWanted,
}

/// One data message on the call's signalling connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallData {
    pub topic: String,
    pub data: Vec<u8>,
}

/// Maps gestures to and from a provider's data messages. Neutral: a provider
/// supplies the wire shapes, built with its room and user ids.
pub trait CallGestureCodec: Send + Sync + std::fmt::Debug {
    /// What to send once joined, announcing this attendee with their hand down.
    fn hello(&self) -> Vec<CallData>;
    /// The messages that carry `gesture` (empty when it has no wire form).
    fn encode(&self, gesture: &CallGesture) -> Vec<CallData>;
    /// The gesture a message carries; `None` for anything else, including
    /// malformed data. Never panics.
    fn decode(&self, topic: &str, data: &[u8]) -> Option<CallGesture>;
}

/// The reactions a person can send in a call, as emoji shortcodes, in the
/// order a picker shows them (the same set as a webinar's).
pub const CALL_REACTIONS: [&str; 6] = ["clap", "heart", "joy", "tada", "+1", "open_mouth"];

/// How a client reaches a call's media relay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelayTransportKind {
    /// WebTransport over QUIC: tried first when listed.
    WebTransport,
    /// WebSocket: always available.
    WebSocket,
}

/// One way to reach the relay, with its single-use ticket.
#[derive(Debug)]
pub struct RelayTransport {
    pub kind: RelayTransportKind,
    pub url: Arc<str>,
    /// Sent as the first message of the connection; secret and single use.
    pub ticket: SecretText,
}

/// What a native client needs to join a call's media through a packet relay
/// (the server forwards each participant's packets to the others). Neutral:
/// a provider maps its own join answer onto it. Tickets are single use and
/// short-lived, so a reconnect asks the provider for a new join.
#[derive(Debug)]
pub struct RelayCallJoin {
    pub call_id: Arc<str>,
    /// This user's identity on the relay (how the others see their media).
    pub user_id: Arc<str>,
    /// In order of preference.
    pub transports: Vec<RelayTransport>,
    /// Most this participant may send, kbit/s.
    pub max_bitrate_kbps: u32,
    /// The relay's close codes that mean "come back with a fresh join" (the
    /// server is restarting or draining), not that the call is over. The
    /// provider fills them from its protocol; every other application close
    /// code is final.
    pub reconnect_close_codes: Vec<u16>,
    /// End-to-end encryption of the call's media; `None` when the provider
    /// has none (the engine then sends and plays nothing).
    pub e2ee: Option<crate::CallE2eeJoin>,
    /// This person's role at the join (`Panelist` in a meeting).
    pub role: crate::CallRole,
    /// Roles, the audience, hands, questions and summed reactions of a
    /// webinar, from the provider's event connection; `None` in a meeting
    /// (or on a provider without webinars).
    pub signals: Option<crate::CallSignals>,
}

/// What a person may turn on in a call beside the microphone. A call takes
/// a limited number of each, so the provider is asked first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallMedia {
    Camera,
    Screen,
}

/// The provider's answer to turning a camera or screen on (or off).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallMediaAnswer {
    Allowed,
    /// The call already has as many cameras (or screens) on as it takes.
    Full,
}

/// The provider's call page and the rules the window enforces on it.
#[derive(Debug)]
pub struct CallSurface {
    pub url: Arc<str>,
    /// Window title, built by the provider from names it already holds.
    pub title: Arc<str>,
    pub cookies: Vec<SurfaceCookie>,
    /// A host equal to or ending in `.<suffix>` may load in the window.
    pub allowed_host_suffixes: Arc<[Arc<str>]>,
    /// Paths on an allowed host that mean the session is signed out.
    pub signed_out_paths: Arc<[Arc<str>]>,
    pub user_agent: Option<Arc<str>>,
}
