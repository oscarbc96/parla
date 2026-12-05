//! Messages, reactions, history and writing (§8.1 to §8.5).

use serde::{Deserialize, Serialize};

use crate::{Content, File, Id, Micros, encode_component, is_false};

string_enum!(MessageKind {
    User = "user", System = "system", Webhook = "webhook", Deleted = "deleted",
});

#[allow(clippy::derivable_impls)]
impl Default for MessageKind {
    fn default() -> Self {
        Self::User
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reaction {
    pub emoji: String,
    #[serde(default)]
    pub users: Vec<Id>,
    #[serde(default)]
    pub count: u32,
    #[serde(default)]
    pub me: bool,
}

/// One person who reacted with an emoji (`GET .../reactions/{emoji}`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reactor {
    pub user: Id,
    /// When they reacted.
    #[serde(default)]
    pub at: Micros,
}

/// Who a `webhook` message came from (§5.5): the webhook's own name and icon,
/// never a user.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WebhookAuthor {
    pub id: Id,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub conversation: Id,
    pub ts: Micros,
    #[serde(default)]
    pub uuid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<Id>,
    /// Absent on a tombstone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Content>,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<Micros>,
    #[serde(default)]
    pub broadcast: bool,
    #[serde(default)]
    pub reply_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_reply: Option<Micros>,
    #[serde(default)]
    pub reply_users: Vec<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited: Option<Micros>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_msg_id: Option<String>,
    #[serde(default)]
    pub reactions: Vec<Reaction>,
    #[serde(default)]
    pub files: Vec<File>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub saved: bool,
    #[serde(default)]
    pub kind: MessageKind,
    /// Set on `kind: "webhook"` messages (no `author` then).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook: Option<WebhookAuthor>,
    /// The message this one forwards, resolved for the viewer (§9.8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forwarded: Option<crate::Forwarded>,
    /// The name and icon an app gave this message (§9.9.8). The author stays
    /// the real bot or webhook; `app` is always `true` here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_override: Option<AppOverride>,
    /// Structured metadata an app attached (§9.9.8). Only apps read it: a
    /// person's session never gets this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Box<MessageMetadata>>,
}

/// Structured metadata of a message an app posted (§9.9.8): an event type of
/// 1 to 64 characters of `a-z`, `0-9`, `_`, `.` and `-`, and a JSON object of
/// at most 8 KiB.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageMetadata {
    pub event_type: String,
    pub payload: serde_json::Value,
}

/// Bytes of the JSON of a message's metadata payload.
pub const MAX_METADATA_PAYLOAD: usize = 8 * 1024;

/// A per-message name and icon of a bot or webhook post (§9.9.8).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppOverride {
    /// Always `true`: a client shows such a message as coming from an app.
    #[serde(default)]
    pub app: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// A Unicode emoji, or `:name:` of a custom emoji.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_emoji: Option<String>,
}

/// `GET .../messages?before&after` and thread replies: `has_more`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoryPage {
    #[serde(default)]
    pub messages: Vec<Message>,
    #[serde(default)]
    pub has_more: bool,
}

/// `GET .../messages?around=`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AroundPage {
    #[serde(default)]
    pub messages: Vec<Message>,
    #[serde(default)]
    pub has_more_before: bool,
    #[serde(default)]
    pub has_more_after: bool,
}

/// Query of the history endpoint (§8.1).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HistoryQuery {
    pub before: Option<Micros>,
    pub after: Option<Micros>,
    pub around: Option<Micros>,
    pub limit: Option<u32>,
}

impl HistoryQuery {
    /// Query string without the leading `?`.
    pub fn to_query(&self) -> String {
        let mut parts = Vec::new();
        if let Some(v) = self.before {
            parts.push(format!("before={v}"));
        }
        if let Some(v) = self.after {
            parts.push(format!("after={v}"));
        }
        if let Some(v) = self.around {
            parts.push(format!("around={v}"));
        }
        if let Some(v) = self.limit {
            parts.push(format!("limit={v}"));
        }
        parts.join("&")
    }
}

/// `POST /conversations/{c}/messages` (§8.3). Also the base of a scheduled
/// message.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PostMessage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Content>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<Micros>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub broadcast: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_msg_id: Option<String>,
}

impl PostMessage {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: Some(text.into()),
            ..Self::default()
        }
    }
}

/// `PATCH /conversations/{c}/messages/{ts}`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EditMessage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Content>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// `POST /conversations/{c}/typing`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TypingRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<Micros>,
}

/// `POST .../read` and `POST .../threads/{root}/read` (§8.5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MarkRead {
    pub ts: Micros,
}

/// Query of `GET .../threads/{root_ts}` (§8.4).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThreadQuery {
    pub after: Option<Micros>,
    pub limit: Option<u32>,
}

/// One followed thread in `GET /threads` (the document gives no shape).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreadInboxItem {
    pub conversation: Id,
    pub root: Message,
    #[serde(default)]
    pub unread_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_read: Option<Micros>,
}

/// Percent-encode a reaction name for a path segment.
pub fn encode_emoji(emoji: &str) -> String {
    encode_component(emoji)
}
