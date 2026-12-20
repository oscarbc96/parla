//! Composer rules shared by the clients: what can be sent, how a draft is
//! saved and the name a draft's placeholder shows. Pure; the shells own the
//! clock, the store and the text.

use crate::compose::ComposedText;
use crate::model::ConversationKind;

/// Whether `text` can be sent: it holds something besides whitespace.
pub fn can_send(text: &str) -> bool {
    !text.trim().is_empty()
}

/// What saving a draft writes.
#[derive(Clone, Debug, PartialEq)]
pub struct DraftWrite {
    /// The body to keep; `None` deletes the draft.
    pub body: Option<ComposedText>,
    /// When the user last changed it (Unix seconds).
    pub edited: i64,
    /// The saved draft differs from `body` (a delete of a saved draft counts).
    pub changed: bool,
}

/// The rule for saving a draft: a blank body deletes it, and an unchanged
/// body keeps the edit time it had. `existing` is the saved body and its edit
/// time; `now` is the current time in Unix seconds.
pub fn draft_write(
    existing: Option<(&ComposedText, i64)>,
    body: ComposedText,
    now: i64,
) -> DraftWrite {
    let body = can_send(&body.text).then_some(body);
    let edited = match (&body, existing) {
        (Some(b), Some((old, at))) if old == b => at,
        _ => now,
    };
    let changed = existing.map(|(old, _)| old) != body.as_ref();
    DraftWrite {
        body,
        edited,
        changed,
    }
}

/// The name a draft placeholder shows for a conversation: `#name` for a
/// channel (public or private), the plain name otherwise, `None` without a
/// name.
pub fn placeholder_conversation(kind: ConversationKind, name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    Some(match kind {
        ConversationKind::Channel | ConversationKind::PrivateChannel => format!("#{name}"),
        _ => name.to_string(),
    })
}
