//! Drafts, sidebar, sharing and notification preferences (§9.6 to §9.8).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Content, Id, Message, Micros, is_false};

/// An unsent message kept on the server (§9.6).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    pub id: Id,
    pub conversation: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<Micros>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Content>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub files: Vec<Id>,
    pub revision: u64,
    pub updated: Micros,
}

/// `PUT /conversations/{c}/draft`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PutDraft {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<Micros>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Content>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
}

/// A custom sidebar section (§9.7).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Section {
    pub id: Id,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    #[serde(default)]
    pub conversations: Vec<Id>,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default)]
    pub position: i64,
}

/// `POST /sections`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreateSection {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conversations: Vec<Id>,
}

/// `PATCH /sections/{id}`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PatchSection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::nullable"
    )]
    pub emoji: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collapsed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversations: Option<Vec<Id>>,
}

/// `PUT /sections/order`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SectionOrder {
    pub ids: Vec<Id>,
}

/// Per-user sidebar preferences (§9.7).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SidebarPrefs {
    /// `alphabetical`, `recent` or `priority`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub only_unreads: bool,
}

/// `PUT /prefs/keywords` and its result.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Keywords {
    #[serde(default)]
    pub keywords: Vec<String>,
}

/// Email notification preferences (§9.8).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EmailPrefs {
    /// `off`, `mentions` or `all_direct`.
    pub mode: String,
    #[serde(default)]
    pub delay_s: u64,
}

/// What a message forwards, resolved for the viewer (§9.8).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Forwarded {
    pub conversation: Id,
    pub ts: Micros,
    /// `ok`, `no_access` or `deleted`.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<Box<Message>>,
}

/// `forwarded` of a post body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ForwardRef {
    pub conversation: Id,
    pub ts: Micros,
}

/// The optional fields of a post body that are not part of [`crate::PostMessage`]
/// (§8.3): `forwarded`, `draft_id` and the app overrides `display_name` and
/// `icon_emoji` (§9.9.8).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PostExtras {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forwarded: Option<ForwardRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_id: Option<String>,
    /// A bot's name for this message only (§9.9.8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// A bot's icon for this message only (§9.9.8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_emoji: Option<String>,
    /// Structured metadata of an app's message (§9.9.8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<crate::MessageMetadata>,
}

/// `GET /v1/permalinks/{uuid}` is [`crate::PermalinkTarget`].
pub type StarList = Vec<Id>;

/// Flags a participant relays (§9.5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallFlags {
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub camera: bool,
    #[serde(default)]
    pub screen: bool,
    #[serde(default)]
    pub hand: bool,
}

/// `PUT /calls/{id}/state`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PutCallState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hand: Option<bool>,
}

/// `POST /conversations/{c}/calls`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StartCall {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ring: Option<bool>,
    /// The group this device joins or creates (P§9.5.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e2ee: Option<crate::CallE2eeJoin>,
    /// A webinar instead of a meeting (capability `call_webinars`, P§9.5.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webinar: Option<crate::StartWebinar>,
}

pub(crate) type StatesMap = BTreeMap<Id, CallFlags>;

/// The ephemeral `call_state` frame (§9.5): the flags a participant relays.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallStateEvent {
    pub call: Id,
    pub conversation: Id,
    pub user: Id,
    #[serde(flatten)]
    pub flags: CallFlags,
}

/// `POST /calls/{id}/reactions`: one short-lived reaction for the call.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PostCallReaction {
    pub emoji: String,
}

/// The ephemeral `call_reaction` frame (§9.5): shown to the call's
/// participants, never stored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallReaction {
    pub call: Id,
    pub user: Id,
    pub emoji: String,
    /// When the server took it, microseconds since the Unix epoch.
    pub ts: Micros,
}

impl CallReaction {
    /// The frame as an [`crate::Ephemeral`]. Older clients keep it as an
    /// unknown type (R5).
    pub fn into_ephemeral(self) -> crate::Ephemeral {
        crate::Ephemeral::CallReaction {
            call: self.call,
            user: self.user,
            emoji: self.emoji,
            ts: self.ts,
        }
    }

    /// Reads the frame back from an ephemeral event, if it is one.
    pub fn from_ephemeral(e: &crate::Ephemeral) -> Option<Self> {
        match e {
            crate::Ephemeral::CallReaction {
                call,
                user,
                emoji,
                ts,
            } => Some(Self {
                call: call.clone(),
                user: user.clone(),
                emoji: emoji.clone(),
                ts: *ts,
            }),
            _ => None,
        }
    }
}

impl CallStateEvent {
    /// The frame as an [`crate::Ephemeral`]. Older clients keep it as an
    /// unknown type (R5).
    pub fn into_ephemeral(self) -> crate::Ephemeral {
        crate::Ephemeral::CallState {
            call: self.call,
            conversation: self.conversation,
            user: self.user,
            muted: self.flags.muted,
            camera: self.flags.camera,
            screen: self.flags.screen,
            hand: self.flags.hand,
        }
    }

    /// Reads the frame back from an ephemeral event, if it is one.
    pub fn from_ephemeral(e: &crate::Ephemeral) -> Option<Self> {
        match e {
            crate::Ephemeral::CallState {
                call,
                conversation,
                user,
                muted,
                camera,
                screen,
                hand,
            } => Some(Self {
                call: call.clone(),
                conversation: conversation.clone(),
                user: user.clone(),
                flags: CallFlags {
                    muted: *muted,
                    camera: *camera,
                    screen: *screen,
                    hand: *hand,
                },
            }),
            _ => None,
        }
    }
}
