//! A huddle's hand and reactions as Chime data messages. They ride the media
//! service's signalling connection (no Slack HTTP call): the topic
//! `awareness-sync-channel` carries hand state, `data-channel` reactions. The
//! payloads are protobuf with the field numbers the web client uses (see
//! `docs/providers/slack/web-client/huddles.md`), hand-declared here and
//! decoded tolerantly: unknown fields are ignored, malformed data is `None`.

use domain::{CallData, CallGesture, CallGestureCodec};
use prost::Message;
use std::sync::atomic::{AtomicU64, Ordering};

const AWARENESS: &str = "awareness-sync-channel";
const CHANNEL: &str = "data-channel";
const STICKY_KIND: &str = "stickyEmoji";
const HAND_EMOJI: &str = "raised_hand";
/// The reaction's second field; the web client always sends 2.
const REACTION_KIND: u32 = 2;
/// Longest reaction shortcode accepted.
const MAX_SHORTCODE: usize = 64;

/// Who a room-scoped awareness message is about.
#[derive(Clone, PartialEq, Message)]
struct Who {
    #[prost(string, optional, tag = "1")]
    room: Option<String>,
    #[prost(string, optional, tag = "2")]
    user: Option<String>,
}

#[derive(Clone, PartialEq, Message)]
struct Sticky {
    #[prost(string, optional, tag = "1")]
    kind: Option<String>,
    #[prost(string, optional, tag = "2")]
    emoji: Option<String>,
    #[prost(uint64, optional, tag = "3")]
    at_ms: Option<u64>,
}

/// A person's state: their hand is up when the sticky emoji is present.
#[derive(Clone, PartialEq, Message)]
struct State {
    #[prost(string, optional, tag = "1")]
    room: Option<String>,
    #[prost(string, optional, tag = "2")]
    user: Option<String>,
    #[prost(message, optional, tag = "3")]
    sticky: Option<Sticky>,
}

#[derive(Clone, PartialEq, Message)]
struct Awareness {
    #[prost(message, optional, tag = "11")]
    state: Option<State>,
    #[prost(message, optional, tag = "12")]
    hello: Option<Who>,
}

#[derive(Clone, PartialEq, Message)]
struct Reaction {
    #[prost(string, optional, tag = "1")]
    emoji: Option<String>,
    #[prost(uint32, optional, tag = "2")]
    kind: Option<u32>,
}

#[derive(Clone, PartialEq, Message)]
struct Channel {
    #[prost(message, optional, tag = "1")]
    reaction: Option<Reaction>,
    #[prost(string, optional, tag = "4")]
    attendee: Option<String>,
}

/// The Slack huddle gesture codec for one joined huddle.
#[derive(Debug)]
pub struct SlackGestureCodec {
    room: String,
    user: String,
    attendee: String,
    clock: fn() -> u64,
    /// When our hand went up (unix ms), 0 while it is down. Every state we
    /// send while it stays up repeats this time, so peers that ask late see
    /// the original raise order.
    raised_at: AtomicU64,
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

impl SlackGestureCodec {
    /// `room` is the huddle id, `user` the signed-in user id, `attendee` our
    /// media attendee id.
    pub fn new(room: &str, user: &str, attendee: &str) -> Self {
        Self::with_clock(room, user, attendee, unix_ms)
    }

    /// Like [`SlackGestureCodec::new`] with a clock (unix milliseconds) for
    /// tests.
    pub fn with_clock(room: &str, user: &str, attendee: &str, clock: fn() -> u64) -> Self {
        Self {
            room: room.into(),
            user: user.into(),
            attendee: attendee.into(),
            clock,
            raised_at: AtomicU64::new(0),
        }
    }

    fn awareness(a: Awareness) -> CallData {
        CallData {
            topic: AWARENESS.into(),
            data: a.encode_to_vec(),
        }
    }

    fn raise_time(&self, up: bool) -> Option<u64> {
        if !up {
            self.raised_at.store(0, Ordering::Relaxed);
            return None;
        }
        let now = (self.clock)().max(1);
        match self
            .raised_at
            .compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed)
        {
            Ok(_) => Some(now),
            Err(at) => Some(at),
        }
    }

    fn state(&self, up: bool) -> CallData {
        let at_ms = self.raise_time(up);
        Self::awareness(Awareness {
            state: Some(State {
                room: Some(self.room.clone()),
                user: Some(self.user.clone()),
                sticky: at_ms.map(|at| Sticky {
                    kind: Some(STICKY_KIND.into()),
                    emoji: Some(HAND_EMOJI.into()),
                    at_ms: Some(at),
                }),
            }),
            hello: None,
        })
    }

    fn hello_request(&self) -> CallData {
        Self::awareness(Awareness {
            state: None,
            hello: Some(Who {
                room: Some(self.room.clone()),
                user: Some(self.user.clone()),
            }),
        })
    }
}

impl CallGestureCodec for SlackGestureCodec {
    fn hello(&self) -> Vec<CallData> {
        vec![self.hello_request(), self.state(false)]
    }

    fn encode(&self, gesture: &CallGesture) -> Vec<CallData> {
        match gesture {
            CallGesture::Hand(up) => vec![self.state(*up)],
            CallGesture::StateWanted => vec![self.hello_request()],
            CallGesture::Reaction(shortcode) => vec![CallData {
                topic: CHANNEL.into(),
                data: Channel {
                    reaction: Some(Reaction {
                        emoji: Some(shortcode.clone()),
                        kind: Some(REACTION_KIND),
                    }),
                    attendee: Some(self.attendee.clone()),
                }
                .encode_to_vec(),
            }],
        }
    }

    fn decode(&self, topic: &str, data: &[u8]) -> Option<CallGesture> {
        match topic {
            AWARENESS => {
                let a = Awareness::decode(data).ok()?;
                if let Some(s) = a.state {
                    let up = s
                        .sticky
                        .is_some_and(|k| k.emoji.as_deref() == Some(HAND_EMOJI));
                    Some(CallGesture::Hand(up))
                } else {
                    a.hello.map(|_| CallGesture::StateWanted)
                }
            }
            CHANNEL => {
                let emoji = Channel::decode(data).ok()?.reaction?.emoji?;
                (!emoji.is_empty()
                    && emoji.len() <= MAX_SHORTCODE
                    && !emoji.chars().any(char::is_control))
                .then_some(CallGesture::Reaction(emoji))
            }
            _ => None,
        }
    }
}
