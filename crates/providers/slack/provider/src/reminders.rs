//! Reminders as Slack keeps them: Later items with a due date (reminder items and saved
//! messages), see docs/providers/slack/web-client/saved.md.

use std::sync::Arc;

use domain::{
    ConversationId, MessageId, MessageTs, ProviderError, Reminder, ReminderId, ReminderLink, UserId,
};
use slack_api::{LaterItem, LaterTarget};

/// Pages of `saved.list` one read follows (50 items each): a bound, not a limit anyone meets.
pub(crate) const LIST_MAX_PAGES: usize = 20;

/// Whether a `saved.add` error says the item is saved already (so its date
/// is set with an update instead).
pub(crate) fn already_saved(error: &str) -> bool {
    ["already", "exists", "duplicate"]
        .iter()
        .any(|w| error.contains(w))
}

/// A reminder's identity decoded from its [`ReminderId`].
pub(crate) enum Key {
    Reminder(String),
    Message { channel: String, ts: String },
}

impl Key {
    /// `reminder:<item_id>` and `message:<channel>:<ts>`; anything else is not ours and the
    /// domain settles it by reloading.
    pub(crate) fn decode(id: &ReminderId) -> Result<Self, ProviderError> {
        let bad = || ProviderError::NotAllowed("unknown_reminder".into());
        let s = id.0.as_ref();
        if let Some(item) = s.strip_prefix("reminder:") {
            return if item.is_empty() {
                Err(bad())
            } else {
                Ok(Self::Reminder(item.into()))
            };
        }
        let rest = s.strip_prefix("message:").ok_or_else(bad)?;
        match rest.split_once(':') {
            Some((c, ts)) if !c.is_empty() && !ts.is_empty() => Ok(Self::Message {
                channel: c.into(),
                ts: ts.into(),
            }),
            _ => Err(bad()),
        }
    }

    pub(crate) fn target(&self) -> LaterTarget<'_> {
        match self {
            Self::Reminder(id) => LaterTarget::Reminder { id },
            Self::Message { channel, ts } => LaterTarget::Message { channel, ts },
        }
    }

    pub(crate) fn message(&self) -> bool {
        matches!(self, Self::Message { .. })
    }
}

pub(crate) fn message_key(id: &MessageId) -> ReminderId {
    ReminderId(format!("message:{}:{}", id.conversation.0, id.ts.0).into())
}

/// The reminders view's rows: reminder items and messages with a due date. Archived items,
/// tombstones (no id) and saved messages without a date are not reminders. Completing a
/// message reminder clears its date, so a completed one drops out of the next read.
pub(crate) fn map_item(it: &LaterItem, me: &str) -> Option<Reminder> {
    if it.is_archived || it.item_id.is_empty() {
        return None;
    }
    let completed = it.state == "completed" || it.todo_state == "completed";
    let due = (it.date_due > 0).then_some(it.date_due);
    let (id, text, link) = match it.item_type.as_str() {
        "reminder" => (
            ReminderId(format!("reminder:{}", it.item_id).into()),
            Arc::from(it.description.as_str()),
            None,
        ),
        "message" if !it.ts.is_empty() && due.is_some() => {
            let message = MessageId {
                conversation: ConversationId(it.item_id.as_str().into()),
                ts: MessageTs(it.ts.as_str().into()),
            };
            (
                message_key(&message),
                Arc::from(""),
                Some(ReminderLink {
                    message,
                    author: None,
                    excerpt: Arc::from(""),
                }),
            )
        }
        _ => return None,
    };
    Some(Reminder {
        id,
        text,
        due,
        recurring: false,
        interval_secs: 0,
        completed,
        fired: false,
        for_user: UserId(me.into()),
        link,
        snoozed_until: None,
    })
}
