//! Lists the user keeps (§9.4).

use serde::{Deserialize, Serialize};

use crate::{Content, Id, Message, Micros, PostMessage};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pin {
    pub message: Message,
    pub pinned_by: Id,
    pub pinned_at: Micros,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bookmark {
    pub id: Id,
    #[serde(default)]
    pub title: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    #[serde(default)]
    pub position: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreateBookmark {
    pub title: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PatchBookmark {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::nullable"
    )]
    pub emoji: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<i64>,
}

string_enum!(SavedState { Open = "open", Done = "done", Archived = "archived" });

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedItem {
    pub message: Message,
    #[serde(default)]
    pub saved_at: Micros,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<Micros>,
    pub state: SavedState,
}

/// `PUT /saved/{c}/{ts}` body.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PutSaved {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::nullable"
    )]
    pub due: Option<Option<Micros>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<SavedState>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scheduled {
    pub id: Id,
    pub conversation: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<Micros>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Content>,
    #[serde(default)]
    pub text: String,
    pub post_at: Micros,
    /// True when sending failed (the conversation was archived, the author
    /// was removed, ...). The item stays listed until edited or deleted.
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub failed: bool,
    /// Why it failed, in words for people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
}

/// `POST /scheduled`: the body of a post plus `conversation` and `post_at`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreateScheduled {
    #[serde(flatten)]
    pub message: PostMessage,
    pub conversation: Id,
    pub post_at: Micros,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

/// `PATCH /scheduled/{id}` (the document names no body).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PatchScheduled {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Content>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_at: Option<Micros>,
}

string_enum!(Recurrence {
    Daily = "daily", Weekdays = "weekdays", Weekly = "weekly", Monthly = "monthly", Yearly = "yearly",
});

/// A `(conversation, ts)` message address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageRef {
    pub conversation: Id,
    pub ts: Micros,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reminder {
    pub id: Id,
    #[serde(default)]
    pub text: String,
    pub at: Micros,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recurrence: Option<Recurrence>,
    #[serde(default)]
    pub creator: Id,
    #[serde(default)]
    pub user: Id,
    #[serde(default)]
    pub complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<MessageRef>,
    /// The channel the reminder is posted to, for a channel reminder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<Id>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreateReminder {
    pub text: String,
    pub at: Micros,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recurrence: Option<Recurrence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<MessageRef>,
    /// Post the reminder into this channel instead (exclusive with `user`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Emoji {
    pub name: String,
    #[serde(default)]
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias_for: Option<String>,
    #[serde(default)]
    pub creator: Id,
}

/// `POST /emoji`: `{ name, file }` or `{ name, alias_for }`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreateEmoji {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias_for: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

/// `POST /reminders/{id}/snooze`: the new time of the reminder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnoozeReminder {
    pub at: Micros,
}
