//! The guest flow as a pure state machine (no DOM, no network): the browser
//! part feeds it [`Event`]s and carries out the [`Effect`]s it returns. Also
//! the small pure helpers the page needs: name check, addresses, transport
//! choice, answers of the entry route.

use std::collections::VecDeque;

use protocol::{CallGuestFrame, CallGuestParticipant, MediaTransport};

use crate::e2ee::SenderState;
use crate::group::{Security, security};
use crate::strings::Text;
use crate::webinar::{
    ASK_INTERVAL_MS, Notice, Outgoing, QuestionError, QuestionState, Role, Webinar, WebinarFrame,
    check_question, valid_emoji,
};

/// The longest display name, in characters after trimming (P 9.5.2).
pub const MAX_NAME_CHARS: usize = 80;
/// Times the page asks for fresh tickets after the media dropped, and reopens
/// a guest socket that dropped, before it gives up.
pub const RETRIES: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    Empty,
    TooLong,
    Control,
}

impl NameError {
    pub fn text(self) -> Text {
        match self {
            NameError::Empty => Text::NameEmpty,
            NameError::TooLong => Text::NameTooLong,
            NameError::Control => Text::NameControl,
        }
    }
}

/// The name as the server will store it, or why it would refuse it.
pub fn check_name(raw: &str) -> Result<String, NameError> {
    let name = raw.trim();
    if name.is_empty() {
        Err(NameError::Empty)
    } else if name.chars().count() > MAX_NAME_CHARS {
        Err(NameError::TooLong)
    } else if name.chars().any(char::is_control) {
        Err(NameError::Control)
    } else {
        Ok(name.to_owned())
    }
}

/// Where the page was opened: `<base>/call/<code>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The server's path prefix (`""` or `/parla`).
    pub base: String,
    pub code: String,
}

/// Reads the page's own path. The code is base64url.
pub fn parse_place(pathname: &str) -> Option<Place> {
    let i = pathname.rfind("/call/")?;
    let code = &pathname[i + "/call/".len()..];
    let ok = !code.is_empty()
        && code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    ok.then(|| Place {
        base: pathname[..i].to_owned(),
        code: code.to_owned(),
    })
}

/// `POST` here to become a guest.
pub fn entry_url(origin: &str, p: &Place) -> String {
    format!("{origin}{}/v1/call-guests/{}", p.base, p.code)
}

/// The guest socket, on the page's own origin.
pub fn socket_url(origin: &str, p: &Place) -> Option<String> {
    let rest = origin
        .strip_prefix("https://")
        .map(|r| ("wss://", r))
        .or_else(|| origin.strip_prefix("http://").map(|r| ("ws://", r)))?;
    Some(format!(
        "{}{}{}/v1/call-guests/socket",
        rest.0, rest.1, p.base
    ))
}

/// The browser library cannot send a first message, so the relay takes the
/// ticket in the address (S 8.6.4); tickets are base64url.
pub fn with_ticket(url: &str, ticket: &str) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}ticket={ticket}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    WebTransport,
    WebSocket,
}

/// One way to reach the relay, ticket included.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attempt {
    pub kind: Transport,
    pub url: String,
}

/// The order to try the transports in. One at a time: the relay keeps one
/// session per device, so a second connection would replace the first.
/// WebTransport first when the browser has it, then WebSocket.
pub fn plan(transports: &[MediaTransport], webtransport_ok: bool) -> Vec<Attempt> {
    let mut v: Vec<Attempt> = vec![];
    let mut add = |kind: &str, t: Transport| {
        for x in transports.iter().filter(|x| x.kind == kind) {
            v.push(Attempt {
                kind: t,
                url: with_ticket(&x.url, &x.ticket),
            });
        }
    };
    if webtransport_ok {
        add("webtransport", Transport::WebTransport);
    }
    add("websocket", Transport::WebSocket);
    v
}

/// Why the entry route said no.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Unknown, expired, revoked or used-up code.
    NotFound,
    BadName,
    /// Seconds to wait.
    RateLimited(u64),
    /// Guest links are off on this server.
    Unavailable,
    Network,
}

impl Refusal {
    pub fn text(self) -> Text {
        match self {
            Refusal::NotFound => Text::LinkInvalid,
            Refusal::BadName => Text::NameControl,
            Refusal::RateLimited(_) => Text::RateLimited,
            Refusal::Unavailable => Text::Unavailable,
            Refusal::Network => Text::Network,
        }
    }
}

/// The meaning of an answer other than `201` from the entry route.
pub fn refusal(status: u16, body: &str) -> Refusal {
    match status {
        404 => Refusal::NotFound,
        400 => Refusal::BadName,
        429 => Refusal::RateLimited(
            serde_json::from_str::<serde_json::Value>(body)
                .ok()
                .and_then(|v| v["detail"]["retry_after_s"].as_u64())
                .unwrap_or(0),
        ),
        422 => Refusal::Unavailable,
        _ => Refusal::Network,
    }
}

/// A text frame of the guest socket.
pub fn parse_frame(text: &str) -> Option<CallGuestFrame> {
    serde_json::from_str(text).ok()
}

/// A text frame of the guest socket as the model's events: a webinar frame
/// first (section 3.6 of the webinar design), then the frames of before. A
/// `role` in `admitted` comes as its own event just before the admission,
/// so an attendee never starts a capture.
pub fn parse_events(text: &str) -> Vec<Event> {
    if let Ok(w) = serde_json::from_str::<WebinarFrame>(text) {
        return vec![Event::Webinar(w)];
    }
    let Some(f) = parse_frame(text) else {
        return vec![];
    };
    let mut out = vec![];
    if matches!(f, CallGuestFrame::Admitted { .. }) {
        let role = serde_json::from_str::<serde_json::Value>(text)
            .ok()
            .and_then(|v| serde_json::from_value::<Role>(v["role"].clone()).ok());
        if let Some(role) = role {
            out.push(Event::Webinar(WebinarFrame::Role { role }));
        }
    }
    out.push(Event::Frame(f));
    out
}

/// How a person is shown: guests always carry "(guest)".
pub fn label(p: &CallGuestParticipant) -> String {
    if p.guest {
        format!("{} {}", p.display_name, Text::GuestSuffix.get())
    } else {
        p.display_name.clone()
    }
}

/// What an end state offers to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndAction {
    /// Load the link again, after leaving or losing the call.
    Rejoin,
    /// Load the link again, after being refused.
    TryAgain,
    /// Copy the page's address, to open or pass on elsewhere.
    CopyLink,
}

impl EndAction {
    pub fn text(self) -> Text {
        match self {
            EndAction::Rejoin => Text::Rejoin,
            EndAction::TryAgain => Text::TryAgain,
            EndAction::CopyLink => Text::CopyLink,
        }
    }
}

/// Up to two letters that stand for a person when there is no picture.
pub fn initials(display_name: &str) -> String {
    let letters: Vec<char> = display_name
        .split_whitespace()
        .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
        .collect();
    let picked: String = match letters.as_slice() {
        [] => "?".into(),
        [only] => only.to_string(),
        [first, .., last] => [first, last].into_iter().collect(),
    };
    picked.to_uppercase()
}

/// What the page knows of one person's microphone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mic {
    On,
    Off,
    /// Nothing says either way, so the page says nothing.
    Unknown,
}

/// The media states the library has published for one peer (its
/// `peer_status` event). Its "microphone off" is also the default before it
/// has heard anything, so "off" needs proof of a heartbeat: the library also
/// publishes on a first video or screen frame, but such a report has a
/// picture on and never comes twice with the same flags.
#[derive(Clone, Copy, Debug, Default)]
pub struct PeerReports {
    /// One bit per combination of the three flags.
    seen: u8,
    heartbeat: bool,
}

impl PeerReports {
    pub fn note(&mut self, audio: bool, video: bool, screen: bool) {
        let bit = 1u8 << (u8::from(audio) | u8::from(video) << 1 | u8::from(screen) << 2);
        if self.seen & bit != 0 || !(audio || video || screen) {
            self.heartbeat = true;
        }
        self.seen |= bit;
    }

    /// `audio_on` is what the library says now.
    pub fn mic(&self, audio_on: bool, protection: Protection, sender: SenderState) -> Mic {
        if protection == Protection::Securing || sender != SenderState::Ok {
            Mic::Unknown
        } else if audio_on {
            Mic::On
        } else if self.heartbeat {
            Mic::Off
        } else {
            Mic::Unknown
        }
    }
}

/// What a tile shows about its person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TileState {
    /// The microphone is known to be off.
    pub muted: bool,
    /// Shown in place of a picture: neither camera nor screen is on.
    pub initials: Option<String>,
}

pub fn tile_state(name: &str, mic: Mic, video_on: bool, screen_on: bool) -> TileState {
    TileState {
        muted: mic == Mic::Off,
        initials: (!video_on && !screen_on).then(|| initials(name)),
    }
}

/// How the page ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Denied,
    Removed,
    Ended,
    Left,
    LinkInvalid,
    Unavailable,
    Failed,
    /// The call is encrypted and its keys did not arrive in time (or it
    /// stopped being encrypted): nothing was sent.
    NotSecured,
    /// The call is encrypted in a way this page does not speak.
    EncryptionUnsupported,
}

impl Outcome {
    /// The heading over [`Outcome::text`].
    pub fn title(self) -> Text {
        match self {
            Outcome::Denied => Text::TitleDenied,
            Outcome::Removed => Text::TitleRemoved,
            Outcome::Ended => Text::TitleEnded,
            Outcome::Left => Text::TitleLeft,
            Outcome::LinkInvalid => Text::TitleLinkInvalid,
            Outcome::Unavailable => Text::TitleUnavailable,
            Outcome::Failed => Text::TitleFailed,
            Outcome::NotSecured => Text::TitleNotSecured,
            Outcome::EncryptionUnsupported => Text::TitleEncryptionUnsupported,
        }
    }

    /// The button of the end state; `None` when the page cannot help.
    pub fn action(self) -> Option<EndAction> {
        match self {
            Outcome::Left | Outcome::Failed => Some(EndAction::Rejoin),
            Outcome::Denied | Outcome::NotSecured => Some(EndAction::TryAgain),
            Outcome::Removed | Outcome::Unavailable | Outcome::EncryptionUnsupported => {
                Some(EndAction::CopyLink)
            }
            Outcome::Ended | Outcome::LinkInvalid => None,
        }
    }

    /// What to do outside the page, when there is no button.
    pub fn hint(self) -> Option<Text> {
        matches!(self, Outcome::Ended | Outcome::LinkInvalid).then_some(Text::AskForNewLink)
    }

    pub fn text(self) -> Text {
        match self {
            Outcome::Denied => Text::Denied,
            Outcome::Removed => Text::Removed,
            Outcome::Ended => Text::Ended,
            Outcome::Left => Text::Left,
            Outcome::LinkInvalid => Text::LinkInvalid,
            Outcome::Unavailable => Text::Unavailable,
            Outcome::Failed => Text::Failed,
            Outcome::NotSecured => Text::NotSecured,
            Outcome::EncryptionUnsupported => Text::EncryptionUnsupported,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The name form and the device check.
    Setup,
    /// The entry request is out.
    Joining,
    /// In the queue for a member's decision.
    Waiting,
    /// Admitted; the media is connecting.
    Connecting,
    InCall,
    Done(Outcome),
}

/// Whether the call's media is end-to-end encrypted (D 11.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protection {
    /// Not admitted yet.
    Unknown,
    /// The call has no encrypted group: media goes unencrypted.
    Plain,
    /// Encrypted; this page's keys have not arrived yet, so it sends nothing.
    Securing,
    /// Encrypted, with keys.
    Secured,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Join {
        name: String,
    },
    JoinAccepted {
        guest_id: String,
        guest_secret: String,
    },
    JoinRefused(Refusal),
    Frame(CallGuestFrame),
    SocketClosed {
        code: u16,
    },
    MediaConnected,
    MediaLost,
    ToggleMic,
    ToggleCamera,
    Leave,
    /// The first keys of the call arrived.
    Secured,
    /// [`crate::group::KEYS_WAIT`] passed since the keys were first awaited.
    KeysTimeout,
    /// The guest pressed Retry on a sender that cannot be decrypted.
    RetryKeys,
    /// A commit removed this guest from the group.
    GroupRemoved,
    /// A webinar frame of the guest socket.
    Webinar(WebinarFrame),
    ToggleHand,
    /// Send a reaction.
    React {
        emoji: String,
    },
    /// Post a question; `now_ms` is the page's clock, for the 10 s rule.
    Ask {
        text: String,
        anonymous: bool,
        now_ms: f64,
    },
    /// Upvote a question, or take the upvote back.
    Vote {
        question: String,
    },
    /// The guest closed the role notice.
    DismissNotice,
    /// The browser allowed, or refused, the microphone or camera.
    Devices {
        ok: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    PostEntry {
        name: String,
    },
    /// Open the guest socket and send the secret as its first frame.
    OpenSocket {
        secret: String,
    },
    CloseSocket,
    ConnectMedia {
        user_id: String,
        meeting_id: String,
        attempt: Attempt,
    },
    DisconnectMedia,
    SetMic(bool),
    SetCamera(bool),
    /// Start the guest's MLS session for this group (a fresh identity) and
    /// send its key package; frame encryption is on from now.
    StartE2ee {
        call: String,
        group_id: Vec<u8>,
    },
    /// Arm the one timer for [`Event::KeysTimeout`].
    WaitForKeys,
    /// An MLS frame of the guest socket, for the session.
    E2ee(CallGuestFrame),
    /// The guest socket was reopened: the session rejoins the group.
    E2eeReconnected,
    /// Retry: the session joins the group again.
    RejoinGroup,
    /// A webinar frame for the guest socket.
    Send(Outgoing),
    /// Brought on stage: ask for the microphone now (it stays muted).
    AskMicrophone,
    /// New summed reactions to show for a moment.
    ShowReactions,
    /// The question went out: clear the form.
    QuestionSent,
}

/// The page's state.
#[derive(Clone, Debug)]
pub struct Model {
    pub phase: Phase,
    pub name_error: Option<NameError>,
    pub join_error: Option<Refusal>,
    pub guest_id: Option<String>,
    pub call: Option<String>,
    pub participants: Vec<CallGuestParticipant>,
    /// What the guest wants on; applied once the media is up.
    pub mic: bool,
    pub camera: bool,
    pub protection: Protection,
    /// The role in a webinar; `None` in a meeting (or until a webinar names
    /// it), which is a meeting's behaviour.
    pub role: Option<Role>,
    pub webinar: Webinar,
    /// The call's group, once admitted to an encrypted call.
    group: Option<Vec<u8>>,
    secret: Option<String>,
    /// The browser refused the devices: the guest can only listen.
    devices_blocked: bool,
    webtransport_ok: bool,
    attempts: VecDeque<Attempt>,
    media_active: bool,
    media_retries: u8,
    socket_retries: u8,
}

impl Model {
    pub fn new(webtransport_ok: bool) -> Self {
        Self {
            phase: Phase::Setup,
            name_error: None,
            join_error: None,
            guest_id: None,
            call: None,
            participants: vec![],
            mic: false,
            camera: false,
            protection: Protection::Unknown,
            role: None,
            webinar: Webinar::default(),
            group: None,
            secret: None,
            devices_blocked: false,
            webtransport_ok,
            attempts: VecDeque::new(),
            media_active: false,
            media_retries: 0,
            socket_retries: 0,
        }
    }

    /// The label of a relay identity, from the last participant list.
    pub fn name_of(&self, user: &str) -> Option<String> {
        self.participants.iter().find(|p| p.user == user).map(label)
    }

    /// The join button's label.
    pub fn join_text(&self) -> Text {
        match self.phase {
            Phase::Joining => Text::Joining,
            _ if self.devices_blocked => Text::JoinAndListen,
            _ => Text::Join,
        }
    }

    /// What the call view says while this page has no keys yet: it sends
    /// nothing until then (`FrameKeys::seal` refuses, the hook drops).
    pub fn securing_notice(&self) -> Option<Text> {
        (self.live() && self.protection == Protection::Securing).then_some(Text::NothingSentYet)
    }

    /// Whether the call is a webinar (a role was named).
    pub fn is_webinar(&self) -> bool {
        self.role.is_some()
    }

    /// In a webinar's audience: no capture at all.
    pub fn attendee(&self) -> bool {
        self.role == Some(Role::Attendee)
    }

    /// The guest's relay identity.
    fn me(&self) -> String {
        format!("guest:{}", self.guest_id.as_deref().unwrap_or_default())
    }

    fn live(&self) -> bool {
        matches!(
            self.phase,
            Phase::Waiting | Phase::Connecting | Phase::InCall
        )
    }

    fn finish(&mut self, o: Outcome) -> Vec<Effect> {
        self.phase = Phase::Done(o);
        self.media_active = false;
        self.attempts.clear();
        vec![Effect::DisconnectMedia, Effect::CloseSocket]
    }

    fn next_attempt(&mut self) -> Option<Effect> {
        let attempt = self.attempts.pop_front()?;
        self.media_active = true;
        Some(Effect::ConnectMedia {
            user_id: self.me(),
            meeting_id: self.call.clone().unwrap_or_default(),
            attempt,
        })
    }

    fn reopen(&self) -> Effect {
        Effect::OpenSocket {
            secret: self.secret.clone().unwrap_or_default(),
        }
    }

    pub fn update(&mut self, ev: Event) -> Vec<Effect> {
        match ev {
            Event::Join { name } => {
                if self.phase != Phase::Setup {
                    return vec![];
                }
                match check_name(&name) {
                    Ok(name) => {
                        self.name_error = None;
                        self.join_error = None;
                        self.phase = Phase::Joining;
                        vec![Effect::PostEntry { name }]
                    }
                    Err(e) => {
                        self.name_error = Some(e);
                        vec![]
                    }
                }
            }
            Event::JoinAccepted {
                guest_id,
                guest_secret,
            } => {
                if self.phase != Phase::Joining {
                    return vec![];
                }
                self.guest_id = Some(guest_id);
                self.secret = Some(guest_secret.clone());
                self.phase = Phase::Waiting;
                vec![Effect::OpenSocket {
                    secret: guest_secret,
                }]
            }
            Event::JoinRefused(r) => {
                if self.phase != Phase::Joining {
                    return vec![];
                }
                match r {
                    Refusal::NotFound => self.phase = Phase::Done(Outcome::LinkInvalid),
                    Refusal::Unavailable => self.phase = Phase::Done(Outcome::Unavailable),
                    other => {
                        self.phase = Phase::Setup;
                        self.join_error = Some(other);
                    }
                }
                vec![]
            }
            Event::Frame(f) => self.frame(f),
            Event::SocketClosed { code } => {
                if !self.live() {
                    return vec![];
                }
                match code {
                    4003 if self.phase == Phase::Waiting => self.finish(Outcome::Denied),
                    4003 | 4023 => self.finish(Outcome::Removed),
                    4021 => self.finish(Outcome::Failed),
                    _ if self.socket_retries < RETRIES => {
                        self.socket_retries += 1;
                        vec![self.reopen()]
                    }
                    _ => self.finish(Outcome::Failed),
                }
            }
            Event::MediaConnected => {
                if self.phase != Phase::Connecting || !self.media_active {
                    return vec![];
                }
                self.phase = Phase::InCall;
                self.media_retries = 0;
                vec![Effect::SetMic(self.mic), Effect::SetCamera(self.camera)]
            }
            Event::MediaLost => {
                if !matches!(self.phase, Phase::Connecting | Phase::InCall) {
                    return vec![];
                }
                self.media_active = false;
                self.phase = Phase::Connecting;
                if let Some(next) = self.next_attempt() {
                    return vec![Effect::DisconnectMedia, next];
                }
                if self.media_retries < RETRIES {
                    // Tickets are single use: the guest socket hands out
                    // fresh ones when it is opened again.
                    self.media_retries += 1;
                    vec![Effect::DisconnectMedia, Effect::CloseSocket, self.reopen()]
                } else {
                    self.finish(Outcome::Failed)
                }
            }
            Event::ToggleMic => {
                if matches!(self.phase, Phase::Done(_)) || self.attendee() {
                    return vec![];
                }
                self.mic = !self.mic;
                if self.phase == Phase::InCall {
                    vec![Effect::SetMic(self.mic)]
                } else {
                    vec![]
                }
            }
            Event::ToggleCamera => {
                if matches!(self.phase, Phase::Done(_)) || self.attendee() {
                    return vec![];
                }
                self.camera = !self.camera;
                if self.phase == Phase::InCall {
                    vec![Effect::SetCamera(self.camera)]
                } else {
                    vec![]
                }
            }
            Event::Leave => {
                if matches!(self.phase, Phase::Done(_)) {
                    return vec![];
                }
                self.finish(Outcome::Left)
            }
            Event::Secured => {
                if self.live() && self.protection == Protection::Securing {
                    self.protection = Protection::Secured;
                }
                vec![]
            }
            Event::KeysTimeout => {
                if self.live() && self.protection == Protection::Securing {
                    self.finish(Outcome::NotSecured)
                } else {
                    vec![]
                }
            }
            Event::RetryKeys => {
                if self.live() && self.group.is_some() {
                    vec![Effect::RejoinGroup]
                } else {
                    vec![]
                }
            }
            Event::GroupRemoved => {
                if self.live() {
                    self.finish(Outcome::Removed)
                } else {
                    vec![]
                }
            }
            Event::Webinar(w) => self.webinar_frame(w),
            Event::ToggleHand => {
                if !self.live() || !self.is_webinar() {
                    return vec![];
                }
                self.webinar.hand = !self.webinar.hand;
                vec![Effect::Send(Outgoing::Hand {
                    up: self.webinar.hand,
                })]
            }
            Event::React { emoji } => {
                if !self.live() || !self.is_webinar() || !valid_emoji(&emoji) {
                    return vec![];
                }
                vec![Effect::Send(Outgoing::Reaction { emoji })]
            }
            Event::Ask {
                text,
                anonymous,
                now_ms,
            } => {
                if !self.live() || !self.is_webinar() {
                    return vec![];
                }
                let text = match check_question(&text) {
                    Ok(t) => t,
                    Err(e) => {
                        self.webinar.qa_error = Some(e);
                        return vec![];
                    }
                };
                if self
                    .webinar
                    .last_ask_ms
                    .is_some_and(|t| now_ms - t < ASK_INTERVAL_MS)
                {
                    self.webinar.qa_error = Some(QuestionError::TooSoon);
                    return vec![];
                }
                self.webinar.qa_error = None;
                self.webinar.last_ask_ms = Some(now_ms);
                self.webinar.pending_asks.push(text.clone());
                vec![
                    Effect::Send(Outgoing::Question { text, anonymous }),
                    Effect::QuestionSent,
                ]
            }
            Event::Vote { question } => {
                if !self.live() || !self.is_webinar() {
                    return vec![];
                }
                let Some(q) = self.webinar.questions.iter_mut().find(|q| q.id == question) else {
                    return vec![];
                };
                // Nobody votes for their own; only open questions take votes.
                if q.mine || q.state != QuestionState::Open {
                    return vec![];
                }
                q.voted = !q.voted;
                q.votes = if q.voted {
                    q.votes.saturating_add(1)
                } else {
                    q.votes.saturating_sub(1)
                };
                vec![Effect::Send(Outgoing::Vote {
                    question,
                    on: q.voted,
                })]
            }
            Event::Devices { ok } => {
                self.devices_blocked = !ok;
                vec![]
            }
            Event::DismissNotice => {
                self.webinar.notice = None;
                vec![]
            }
        }
    }

    fn webinar_frame(&mut self, w: WebinarFrame) -> Vec<Effect> {
        if !self.live() {
            return vec![];
        }
        match w {
            WebinarFrame::Role { role } => self.set_role(role),
            WebinarFrame::Audience { attendees } => {
                self.webinar.attendees = Some(attendees);
                vec![]
            }
            WebinarFrame::Question { question } => {
                let me = self.me();
                self.webinar.question(question, &me);
                vec![]
            }
            WebinarFrame::QuestionVotes { votes } => {
                for q in &mut self.webinar.questions {
                    if let Some(n) = votes.get(&q.id) {
                        q.votes = *n;
                    }
                }
                vec![]
            }
            WebinarFrame::Reactions { counts } => {
                if counts.values().all(|n| *n == 0) {
                    return vec![];
                }
                self.webinar.reactions = counts;
                self.webinar.reactions_seq = self.webinar.reactions_seq.wrapping_add(1);
                vec![Effect::ShowReactions]
            }
        }
    }

    /// A role change (design 3.2, 8): into the audience stops any capture;
    /// onto the stage from the audience asks for the microphone and starts
    /// muted with the camera off. Any change lowers the hand.
    fn set_role(&mut self, role: Role) -> Vec<Effect> {
        let before = self.role;
        if before == Some(role) {
            return vec![];
        }
        self.role = Some(role);
        self.webinar.hand = false;
        let media_up = self.phase == Phase::InCall;
        let mut out = vec![];
        if !role.on_stage() {
            let capturing = self.mic || self.camera;
            self.mic = false;
            self.camera = false;
            if media_up && (capturing || before.is_some_and(Role::on_stage)) {
                out.extend([Effect::SetMic(false), Effect::SetCamera(false)]);
            }
            if before.is_some_and(Role::on_stage) {
                self.webinar.notice = Some(Notice::BackInAudience);
            }
        } else if before == Some(Role::Attendee) {
            self.mic = false;
            self.camera = false;
            self.webinar.notice = Some(Notice::OnStage);
            out.push(Effect::AskMicrophone);
        }
        out
    }

    fn frame(&mut self, f: CallGuestFrame) -> Vec<Effect> {
        if !self.live() {
            return vec![];
        }
        // A frame proves the socket works.
        self.socket_retries = 0;
        match f {
            CallGuestFrame::Waiting { call, .. } => {
                self.call = Some(call);
                vec![]
            }
            CallGuestFrame::Participants { participants, .. } => {
                self.participants = participants;
                vec![]
            }
            CallGuestFrame::Admitted {
                call,
                transports,
                e2ee,
                ..
            } => {
                let mut out = vec![];
                // Media that went out without the hook (a plain call that
                // became encrypted) restarts with it on these fresh tickets.
                let mut restart = false;
                match security(e2ee.as_ref()) {
                    Security::Unsupported => return self.finish(Outcome::EncryptionUnsupported),
                    // A call that was encrypted never goes on in the clear.
                    Security::Plain if self.group.is_some() => {
                        return self.finish(Outcome::NotSecured);
                    }
                    Security::Plain => self.protection = Protection::Plain,
                    Security::Encrypted { group_id } => {
                        if self.group.as_ref() == Some(&group_id) {
                            // The same group on a reopened socket: frames may
                            // have been missed meanwhile.
                            out.push(Effect::E2eeReconnected);
                        } else {
                            // The first admission, or a new group (the server
                            // restarted): a new session with a fresh identity.
                            restart = self.protection == Protection::Plain;
                            self.group = Some(group_id.clone());
                            self.protection = Protection::Securing;
                            out.push(Effect::StartE2ee {
                                call: call.clone(),
                                group_id,
                            });
                            out.push(Effect::WaitForKeys);
                        }
                    }
                }
                // Fresh tickets while the media works (a reopened socket)
                // change nothing else.
                let media_up = self.phase == Phase::InCall || self.media_active;
                if media_up && !restart {
                    return out;
                }
                if media_up {
                    self.media_active = false;
                    out.push(Effect::DisconnectMedia);
                }
                self.call = Some(call);
                self.attempts = plan(&transports, self.webtransport_ok).into();
                self.phase = Phase::Connecting;
                match self.next_attempt() {
                    Some(e) => {
                        out.push(e);
                        out
                    }
                    None => self.finish(Outcome::Failed),
                }
            }
            CallGuestFrame::E2eeCommit { .. } | CallGuestFrame::E2eeWelcome { .. } => {
                if self.group.is_some() {
                    vec![Effect::E2ee(f)]
                } else {
                    vec![]
                }
            }
            // The server never sends this one; the guest does.
            CallGuestFrame::KeyPackage { .. } => vec![],
            CallGuestFrame::Denied { .. } => self.finish(Outcome::Denied),
            CallGuestFrame::Removed { .. } => self.finish(Outcome::Removed),
            CallGuestFrame::Ended { .. } => self.finish(Outcome::Ended),
            // Frames the protocol crate may gain (the webinar ones are read
            // before, by `parse_events`).
            #[allow(unreachable_patterns)]
            _ => vec![],
        }
    }
}
