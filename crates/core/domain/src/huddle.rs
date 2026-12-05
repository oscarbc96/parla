//! Huddles: live audio rooms attached to a conversation.

use std::sync::Arc;

use crate::ids::{ConversationId, UserId};

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HuddleId(pub Arc<str>);

#[derive(Clone, Debug, PartialEq)]
pub struct Huddle {
    pub id: HuddleId,
    pub conversation: ConversationId,
    pub participants: Arc<[UserId]>,
    /// Unix seconds.
    pub started: i64,
    pub created_by: Option<UserId>,
    pub is_dm: bool,
    /// The call is a webinar (a stage and an audience); `None` for a
    /// meeting (design doc `2026-11-29-call-webinars-design.md` §3.1).
    pub webinar: Option<HuddleWebinar>,
}

/// What a webinar's call object says beside the stage people.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HuddleWebinar {
    /// Attendees in the call now (members and guests).
    pub attendees: u32,
    /// Raised hands among them.
    pub hands: u32,
    /// Questions are allowed.
    pub qa: bool,
    /// The webinar's hosts (the rest of the stage are panelists).
    pub hosts: Vec<UserId>,
}
