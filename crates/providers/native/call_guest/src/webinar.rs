//! A webinar as the guest page sees it (design doc
//! docs/specs/2026-11-29-call-webinars-design.md, sections 3.6 and 8): the
//! guest socket's webinar frames both ways, the page's webinar state, the
//! question check and the order questions are shown in.
//!
//! The frames are the page's own types rather than variants of
//! `parla_protocol::CallGuestFrame`: the page reads them before the frames
//! it knew, so it keeps working whether or not the protocol crate carries
//! them too.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::strings::Text;

/// The longest question, in characters after trimming (design 3.4).
pub const MAX_QUESTION_CHARS: usize = 500;
/// One question per person every 10 seconds (design 3.4).
pub const ASK_INTERVAL_MS: f64 = 10_000.0;
/// The reactions the page offers.
pub const REACTIONS: &[&str] = &["👏", "❤️", "😂", "🎉", "👍", "😮"];
/// The longest reaction the server takes, in characters.
const MAX_EMOJI_CHARS: usize = 64;

/// A person's part in a webinar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Host,
    Panelist,
    Attendee,
}

impl Role {
    /// Hosts and panelists are on the stage: they send audio and video.
    pub fn on_stage(self) -> bool {
        self != Role::Attendee
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionState {
    Open,
    Answered,
    Dismissed,
}

/// A question of the webinar's Q&A. Frames to guests carry no `voted` and
/// `mine`; the page keeps its own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    pub text: String,
    /// Absent when anonymous.
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub anonymous: bool,
    #[serde(default)]
    pub ts: i64,
    #[serde(default)]
    pub votes: u32,
    #[serde(default)]
    pub voted: bool,
    #[serde(default)]
    pub mine: bool,
    pub state: QuestionState,
    #[serde(default)]
    pub deleted: bool,
}

/// A webinar frame of the guest socket, server to guest.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WebinarFrame {
    /// The guest's role now.
    Role { role: Role },
    /// How many attendees are in the call.
    Audience { attendees: u32 },
    /// A question was posted, changed state or was deleted.
    Question { question: Question },
    /// Vote counts that changed.
    QuestionVotes { votes: HashMap<String, u32> },
    /// The attendees' reactions of the last moment, summed per emoji.
    Reactions { counts: BTreeMap<String, u32> },
}

/// A webinar frame of the guest socket, guest to server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Outgoing {
    Hand { up: bool },
    Question { text: String, anonymous: bool },
    Vote { question: String, on: bool },
    Reaction { emoji: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuestionError {
    Empty,
    TooLong,
    Control,
    /// Asked less than [`ASK_INTERVAL_MS`] after the last one.
    TooSoon,
}

impl QuestionError {
    pub fn text(self) -> Text {
        match self {
            QuestionError::Empty => Text::QuestionEmpty,
            QuestionError::TooLong => Text::QuestionTooLong,
            QuestionError::Control => Text::QuestionControl,
            QuestionError::TooSoon => Text::QuestionTooSoon,
        }
    }
}

/// The question as the server will store it, or why it would refuse it:
/// 1 to 500 characters after trimming, no control characters but newlines.
pub fn check_question(raw: &str) -> Result<String, QuestionError> {
    let text = raw.trim();
    if text.is_empty() {
        Err(QuestionError::Empty)
    } else if text.chars().count() > MAX_QUESTION_CHARS {
        Err(QuestionError::TooLong)
    } else if text.chars().any(|c| c.is_control() && c != '\n') {
        Err(QuestionError::Control)
    } else {
        Ok(text.to_owned())
    }
}

/// Whether the server would take this reaction.
pub fn valid_emoji(emoji: &str) -> bool {
    let n = emoji.chars().count();
    (1..=MAX_EMOJI_CHARS).contains(&n) && !emoji.chars().any(char::is_control)
}

/// What the page tells the guest after a role change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    OnStage,
    BackInAudience,
}

impl Notice {
    pub fn text(self) -> Text {
        match self {
            Notice::OnStage => Text::YouAreOnStage,
            Notice::BackInAudience => Text::BackInAudience,
        }
    }
}

/// The page's webinar state (empty in a meeting).
#[derive(Clone, Debug, Default)]
pub struct Webinar {
    /// The audience count, once announced.
    pub attendees: Option<u32>,
    pub hand: bool,
    pub questions: Vec<Question>,
    /// The last summed reactions, and a counter of how many arrived.
    pub reactions: BTreeMap<String, u32>,
    pub reactions_seq: u32,
    pub notice: Option<Notice>,
    pub qa_error: Option<QuestionError>,
    /// Texts this page asked that have not come back yet: an anonymous
    /// question names no author, so the page knows its own by its text.
    pub(crate) pending_asks: Vec<String>,
    pub(crate) last_ask_ms: Option<f64>,
}

impl Webinar {
    /// A question frame: added, changed (keeping the reader's own `voted`
    /// and `mine`) or deleted. `me` is the guest's relay identity.
    pub(crate) fn question(&mut self, mut q: Question, me: &str) {
        let at = self.questions.iter().position(|x| x.id == q.id);
        if q.deleted {
            if let Some(i) = at {
                self.questions.remove(i);
            }
            return;
        }
        match at {
            Some(i) => {
                let old = &self.questions[i];
                q.voted |= old.voted;
                q.mine |= old.mine;
                self.questions[i] = q;
            }
            None => {
                if let Some(i) = self.pending_asks.iter().position(|t| *t == q.text) {
                    self.pending_asks.remove(i);
                    q.mine = true;
                }
                q.mine |= q.author.as_deref() == Some(me);
                self.questions.push(q);
            }
        }
    }
}

/// The questions to show: open ones by votes then time, then answered ones,
/// then the reader's own dismissed ones (others' dismissed are not shown).
pub fn sorted(questions: &[Question]) -> Vec<&Question> {
    let rank = |q: &Question| match q.state {
        QuestionState::Open => 0,
        QuestionState::Answered => 1,
        QuestionState::Dismissed => 2,
    };
    let mut v: Vec<&Question> = questions
        .iter()
        .filter(|q| q.state != QuestionState::Dismissed || q.mine)
        .collect();
    v.sort_by(|a, b| {
        rank(a)
            .cmp(&rank(b))
            .then_with(|| {
                if a.state == QuestionState::Open {
                    b.votes.cmp(&a.votes)
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| a.ts.cmp(&b.ts))
    });
    v
}
