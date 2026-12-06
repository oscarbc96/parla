//! Workspace objects (§7), conversation management bodies (§8.6).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Id, Micros, default_true};

string_enum!(ConversationKind {
    Channel = "channel", Private = "private", Direct = "direct", Group = "group",
});
string_enum!(NotifyLevel { Default = "default", All = "all", Mentions = "mentions", None = "none" });

impl NotifyLevel {
    /// Whether this is `default` (serde skips it).
    pub fn is_default(&self) -> bool {
        matches!(self, Self::Default)
    }
}

#[allow(clippy::derivable_impls)]
impl Default for NotifyLevel {
    fn default() -> Self {
        Self::Default
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceInfo {
    pub id: Id,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Conversation {
    pub id: Id,
    pub kind: ConversationKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub topic: String,
    #[serde(default)]
    pub purpose: String,
    #[serde(default)]
    pub is_member: bool,
    #[serde(default)]
    pub is_archived: bool,
    #[serde(default = "default_true")]
    pub is_open: bool,
    #[serde(default)]
    pub is_muted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer: Option<Id>,
    #[serde(default)]
    pub member_ids: Vec<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_count: Option<u32>,
    #[serde(default)]
    pub notify_level: NotifyLevel,
    /// Level for push notifications on phones; `default` follows `notify_level`.
    #[serde(default, skip_serializing_if = "NotifyLevel::is_default")]
    pub push_level: NotifyLevel,
    /// The viewer wants no notice for `@channel`, `@here` and `@everyone` here.
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub ignore_channel_mentions: bool,
    /// Overrides of the workspace policies for this conversation only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policies: Option<Policies>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<Id>,
    #[serde(default)]
    pub created: Micros,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_read: Option<Micros>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<Micros>,
    #[serde(default)]
    pub unread: bool,
    #[serde(default)]
    pub mentions: u32,
    /// The workspace-wide default channel, the only place `@everyone` works.
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub is_general: bool,
    /// The conversation's managers (channels and private channels).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub manager_ids: Vec<Id>,
    /// The posting rule, when it is not `everyone` (or replies are open).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posting: Option<PostingRule>,
}

/// Who may post in a conversation (§8.6): `mode` is `everyone`, `admins`,
/// `managers` or `list`; `users` and `groups` are the explicit allow list of
/// `list`; `thread_replies` keeps replies in threads open to every member.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PostingRule {
    pub mode: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub users: Vec<Id>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<Id>,
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub thread_replies: bool,
}

/// `PATCH /conversations/{c}/members/{u}`: a member's role in the conversation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetMemberRole {
    /// `member` or `manager`.
    pub role: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Status {
    #[serde(default)]
    pub emoji: String,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<Micros>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Member {
    pub id: Id,
    pub handle: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub real_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub is_bot: bool,
    #[serde(default)]
    pub deleted: bool,
    /// `owner`, `admin`, `member`, `guest` or a custom name.
    #[serde(default = "member_role")]
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tz: Option<String>,
    #[serde(default)]
    pub in_call: bool,
}

fn member_role() -> String {
    "member".into()
}

/// A conversation group (folder or team), §8.6.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub id: Id,
    pub name: String,
    #[serde(default)]
    pub position: i64,
}

/// Policies (§7.2). `can` holds booleans resolved for the user; the named
/// fields are values (`None` means no limit); unknown keys are preserved in
/// `extra`. In a conversation override, only the overridden keys are present.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Policies {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub can: BTreeMap<String, bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit_window_s: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_own: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention_days: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_days: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_links: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Policies {
    /// A `can` flag; unknown flags are false.
    pub fn can(&self, key: &str) -> bool {
        self.can.get(key).copied().unwrap_or(false)
    }
}

/// Do-not-disturb state (§9.1). `schedule` appears in bootstrap `prefs`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Dnd {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_start: Option<Micros>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_end: Option<Micros>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snooze_until: Option<Micros>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<Value>,
    /// Whether a sender may break through once per direct message
    /// (`POST .../messages/{ts}/notify-anyway`); absent means yes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_notify_anyway: Option<bool>,
    /// The person's own VIP list (never sent to others): their direct
    /// messages and mentions are not held back by do-not-disturb.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vips: Vec<Id>,
}

/// One row of `GET /admin/conversations`: a channel as the workspace admin
/// sees it, whether or not they are in it. Never message content.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdminChannel {
    pub id: Id,
    #[serde(default)]
    pub name: String,
    /// `channel` (public) or `private`.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub topic: String,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub is_general: bool,
    #[serde(default)]
    pub member_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator: Option<Id>,
    #[serde(default)]
    pub created: Micros,
    /// Time of the newest message, absent for a channel without any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity: Option<Micros>,
    /// The admin is a member of it.
    #[serde(default)]
    pub is_member: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Prefs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dnd: Option<Dnd>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// `PUT /conversations/{c}/prefs` body and the `prefs_changed` payload.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ConversationPrefs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_muted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_open: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify_level: Option<NotifyLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push_level: Option<NotifyLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignore_channel_mentions: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bootstrap {
    #[serde(rename = "self")]
    pub self_id: Id,
    pub workspace: WorkspaceInfo,
    #[serde(default)]
    pub conversations: Vec<Conversation>,
    #[serde(default)]
    pub members: Vec<Member>,
    #[serde(default)]
    pub groups: Vec<Group>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub policies: Policies,
    #[serde(default)]
    pub prefs: Prefs,
    pub epoch: String,
    pub seq: u64,
}

/// One entry of `GET /counts` (§8.5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CountsEntry {
    pub conversation: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<Micros>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_read: Option<Micros>,
    #[serde(default)]
    pub unread: bool,
    #[serde(default)]
    pub mentions: u32,
}

/// `POST /conversations` (§8.6).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreateConversation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ConversationKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub member_ids: Vec<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    /// A channel template to apply (§9.40.6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_id: Option<String>,
}

/// `POST /conversations/direct`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OpenDirect {
    pub user_ids: Vec<Id>,
}

/// `PATCH /conversations/{c}`: absent leaves a field, `group_id: null` moves
/// the conversation to the top level.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PatchConversation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_archived: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::nullable"
    )]
    pub group_id: Option<Option<Id>>,
    /// Who may post: `everyone` (default), `admins` (announcement channel),
    /// `managers` or `list` (the people and groups below).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posting: Option<String>,
    /// The people allowed to post under `list` (at most 100 with the groups).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posting_users: Option<Vec<Id>>,
    /// The user groups allowed to post under `list`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posting_groups: Option<Vec<Id>>,
    /// Whether every member may still reply in threads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_replies: Option<bool>,
    /// `private` converts a public channel and `channel` makes a private
    /// channel public (an admin only); a direct conversation never converts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ConversationKind>,
    /// Whether new workspace members join the channel automatically.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_default: Option<bool>,
    /// Days messages of this conversation are kept; `null` uses the
    /// workspace default.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::nullable"
    )]
    pub retention_days: Option<Option<u32>>,
    /// Whether calls may be started in the channel (managers and admins).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calls_allowed: Option<bool>,
    /// Who may use `@channel` and `@here` in the channel: `everyone`
    /// (default), `managers` (and admins) or `admins`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broadcast: Option<String>,
}

/// `POST /conversations/{c}/members` (the document names no body).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InviteMembers {
    pub user_ids: Vec<Id>,
}

/// `POST /groups`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreateGroup {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

/// `PATCH /groups/{g}`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PatchGroup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<i64>,
}

/// Query of `GET /conversations` (§8.6).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListConversationsQuery {
    pub filter: Option<String>,
    pub query: Option<String>,
    pub cursor: Option<String>,
}
