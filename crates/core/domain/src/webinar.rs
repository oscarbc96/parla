//! Webinars: calls with a stage and an audience (design doc
//! `docs/specs/2026-11-29-call-webinars-design.md`). Neutral: what a
//! provider hands the call engine and the app about roles, the audience,
//! raised hands, questions and summed reactions. A meeting is a call whose
//! people are all [`CallRole::Panelist`].

use std::collections::HashMap;
use std::sync::Arc;

use futures::stream::BoxStream;

/// A person's place in a call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CallRole {
    /// Runs the webinar: on stage, promotes and demotes, moderates.
    Host,
    /// On stage: speaks, shows video, shares a screen. Everyone in a
    /// meeting.
    #[default]
    Panelist,
    /// Watches and listens: sends no audio, video or screen.
    Attendee,
}

impl CallRole {
    /// On stage (host or panelist).
    pub fn on_stage(self) -> bool {
        !matches!(self, CallRole::Attendee)
    }
}

/// Where a question is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CallQuestionState {
    #[default]
    Open,
    Answered,
    Dismissed,
}

/// One question of a webinar's Q&A.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallQuestion {
    pub id: String,
    pub text: String,
    /// Absent when `anonymous` (for everyone).
    pub author: Option<String>,
    pub anonymous: bool,
    /// When it was asked, microseconds since the epoch.
    pub ts: u64,
    pub votes: u32,
    /// This person voted for it (from a list or a post; a frame never says).
    pub voted: bool,
    /// This person asked it (idem).
    pub mine: bool,
    pub state: CallQuestionState,
    /// It was deleted (a frame says so once; lists never carry it).
    pub deleted: bool,
}

/// One attendee as the attendee list names them (hosts and panelists).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallAttendee {
    /// A user id, or `guest:<id>` for a guest.
    pub user: String,
    pub display_name: String,
    pub guest: bool,
    pub hand: bool,
    /// When the hand went up, microseconds since the epoch.
    pub hand_ts: Option<u64>,
    /// When they joined, microseconds since the epoch.
    pub joined: u64,
}

/// One page of the attendee list: raised hands first, then by join time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallAttendeePage {
    pub items: Vec<CallAttendee>,
    pub next_cursor: Option<String>,
}

/// What starting a webinar asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebinarStart {
    pub name: Option<String>,
    /// Joined on stage as panelists (at most 49).
    pub panelists: Vec<crate::UserId>,
    /// Co-hosts (at most 9).
    pub hosts: Vec<crate::UserId>,
    /// Questions are allowed.
    pub qa: bool,
}

impl Default for WebinarStart {
    fn default() -> Self {
        Self {
            name: None,
            panelists: Vec::new(),
            hosts: Vec::new(),
            qa: true,
        }
    }
}

/// What the provider pushes about one running call beside its keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallSignal {
    /// `user`'s role changed (sent only to that person), by `by`.
    Role {
        user: Arc<str>,
        role: CallRole,
        by: Option<Arc<str>>,
    },
    /// The audience now: attendees in the call and their raised hands.
    Audience { attendees: u32, hands: u32 },
    /// An attendee raised (or lowered) a hand (to stage people only).
    Hand { user: Arc<str>, up: bool },
    /// A question was asked, changed or deleted.
    Question(CallQuestion),
    /// Vote counts that changed, by question id.
    QuestionVotes(HashMap<String, u32>),
    /// The audience's reactions of the last second, summed per emoji.
    Reactions(HashMap<String, u32>),
}

/// The provider's stream of [`CallSignal`]s for one call, handed to the
/// engine with the join.
pub struct CallSignals(pub BoxStream<'static, CallSignal>);

impl std::fmt::Debug for CallSignals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CallSignals")
    }
}
