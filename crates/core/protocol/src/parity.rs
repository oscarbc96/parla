//! Activity, notification settings, push devices and invite requests
//! (§9.60). The server answers with these shapes.

use serde::{Deserialize, Serialize};

use crate::{DndSchedule, Id, Message, Micros};

/// One item of `GET /activity` (§9.60.1). `type` is `mention`,
/// `group_mention`, `broadcast`, `thread_reply`, `reaction`, `keyword`,
/// `invite`, `missed_call`, `reminder` (a saved item came due) or
/// `reminder_due` (a personal reminder fired); unknown values are shown
/// generically.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActivityItem {
    pub id: Id,
    #[serde(rename = "type")]
    pub ty: String,
    pub created: Micros,
    #[serde(default)]
    pub read: bool,
    pub conversation: Id,
    #[serde(default)]
    pub ts: Micros,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<Micros>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<Message>,
    /// The list of an item about a list (`list_assigned`, `list_due`,
    /// `list_comment_mention`, `list_row_changed`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<Box<ActivityList>>,
    /// The row of such an item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<Id>,
    /// The comment of a `list_comment_mention` or document item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<Id>,
    /// The reminder of a `reminder_due` item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reminder: Option<ActivityReminder>,
}

/// The reminder an activity item is about: its id and the text it had when it
/// fired (kept even if the reminder is deleted later).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityReminder {
    pub id: Id,
    #[serde(default)]
    pub text: String,
}

/// The list an activity item is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityList {
    pub id: Id,
    #[serde(default)]
    pub title: String,
}

/// `GET /activity`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActivityPage {
    pub items: Vec<ActivityItem>,
    #[serde(default)]
    pub next_cursor: Option<String>,
    #[serde(default)]
    pub unread: u32,
}

/// `POST /activity/read`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MarkActivityRead {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<Id>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all: bool,
    /// Comma separated types, with `all`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub types: Option<String>,
}

fn default_idle_minutes() -> u32 {
    1
}

/// `GET` and `PUT /v1/me/notification-settings` (§9.60.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NotificationSettings {
    /// `all`, `mentions` or `none`.
    pub level: String,
    #[serde(default)]
    pub desktop: Option<String>,
    #[serde(default)]
    pub mobile: Option<String>,
    pub thread_replies: bool,
    pub keywords: bool,
    /// Minutes the desktop must have been idle before a push goes to the
    /// phone: 0, 1 (default), 2, 5, 10 or 30. 0 pushes at once.
    #[serde(default = "default_idle_minutes")]
    pub mobile_after_idle_minutes: u32,
    /// Hours notifications are wanted, in the user's time zone.
    #[serde(default)]
    pub schedule: Option<DndSchedule>,
    #[serde(default)]
    pub sound: Option<serde_json::Value>,
    #[serde(default)]
    pub badge: Option<serde_json::Value>,
}

/// `POST /v1/me/push-devices` body (§9.60.3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RegisterPushDevice {
    pub platform: String,
    pub token: String,
    pub app_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// `mobile` or `desktop`.
    pub device_class: String,
}

/// A registered push device; the token is never returned.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PushDevice {
    pub id: Id,
    pub platform: String,
    pub app_id: String,
    #[serde(default)]
    pub locale: Option<String>,
    pub device_class: String,
    pub created: Micros,
}

/// `POST /invite-requests` body (§9.60.4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NewInviteRequest {
    pub email: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<String>,
}

/// An invite request; `state` is `pending`, `approved` or `denied`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InviteRequest {
    pub id: Id,
    pub requester: Id,
    pub email: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub channels: Vec<String>,
    pub state: String,
    pub created: Micros,
    #[serde(default)]
    pub invite_id: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

/// `DELETE /v1/admin/workspaces/{w}` body (§11, Deleting a workspace): proof
/// of who is asking, as for the other sensitive calls.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DeleteWorkspace {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// The answer to a workspace deletion: when it was marked deleted and when
/// the purge becomes due (the end of the grace period to restore it).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceDeleted {
    pub id: Id,
    pub deleted_at: Micros,
    pub purge_at: Micros,
}

/// A row of `GET /v1/admin/workspaces`; `deleted_at` and `purge_at` are set
/// while the workspace waits for its purge.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OrgWorkspace {
    pub id: Id,
    pub name: String,
    #[serde(default)]
    pub icon_url: Option<String>,
    pub members: u32,
    pub created: Micros,
    #[serde(default)]
    pub deleted_at: Option<Micros>,
    #[serde(default)]
    pub purge_at: Option<Micros>,
}

/// The answer to `POST /v1/admin/invites/{id}/resend` (§9.60.5): the invite
/// with its new single-use link, which is the only time it is shown.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResentInvite {
    pub id: Id,
    pub workspace: Id,
    #[serde(default)]
    pub email: Option<String>,
    pub role: String,
    pub expires: Micros,
    pub url: String,
    /// Whether the new link was mailed (an email invite on a server that sends mail).
    pub emailed: bool,
}

/// The subscription events added by the third parity audit (§9.9.6).
pub const MORE_APP_EVENT_TYPES: [&str; 4] = [
    "user_group_changed",
    "conversation_topic_changed",
    "user_status_changed",
    "conversation_deleted",
];

/// Display blocks and controls of a modal view, the `view_action` interaction
/// and options loaded from the bot (§9.9.4, §9.12).
pub mod views {
    /// Blocks of a modal view.
    pub const MAX_VIEW_BLOCKS: usize = 50;
    /// Options a bot may answer an options query with.
    pub const MAX_QUERY_OPTIONS: usize = 100;
    /// Characters of an option label.
    pub const MAX_OPTION_LABEL: usize = 75;
    /// Seconds a bot has to answer an options query.
    pub const OPTIONS_TIMEOUT_S: u64 = 3;
    /// The most characters of a query.
    pub const MAX_QUERY_CHARS: usize = 200;
    /// The longest `min_length` an element may ask for.
    pub const MAX_MIN_LENGTH: u64 = 10;
}

/// Limits of the blocks `section`, `context` and `image` by address (§9.9.8).
pub mod app_blocks {
    pub const MAX_SECTION_FIELDS: usize = 10;
    pub const MAX_SECTION_TEXT: usize = 3000;
    pub const MAX_FIELD_TEXT: usize = 200;
    pub const MAX_CONTEXT_ELEMENTS: usize = 10;
    pub const MAX_CONTEXT_TEXT: usize = 300;
    pub const MAX_IMAGE_URL: usize = 2000;
    pub const MAX_IMAGE_ALT: usize = 200;
    /// `section`, `context` and image-by-address blocks in one message.
    pub const MAX_BLOCKS: usize = 20;
    /// Images by address (blocks, accessories and context elements) in one message.
    pub const MAX_IMAGES: usize = 10;
}

/// `POST /forms/{handle}/actions/{action}`: a control of a modal view was used.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ViewActionRequest {
    /// The hash of the view the person saw; a changed view is `409`.
    pub hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<String>>,
}

/// `POST /forms/{handle}/options`: the person typed into a select that loads
/// its options from the bot.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OptionsQuery {
    pub action: String,
    pub query: String,
    /// The hash of the view the query comes from (required).
    pub hash: String,
}

/// One option a bot offers for a query.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SelectOption {
    pub value: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// The answer to an options query. A failure is an empty list and an `error`
/// code (`timeout`, `unavailable` or `invalid_response`), never an HTTP error.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OptionsAnswer {
    #[serde(default)]
    pub options: Vec<SelectOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
