//! Composer rules shared by the clients: what can be sent, how a draft is
//! saved and the name a draft's placeholder shows. Pure; the shells own the
//! clock, the store and the text.

use crate::compose::{ComposedSpan, ComposedText};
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

/// The command that appends [`SHRUG_TEXT`] to a message.
pub const SHRUG: &str = "shrug";

/// What `/shrug` appends.
pub const SHRUG_TEXT: &str = "\u{af}\\_(\u{30c4})_/\u{af}";

/// The text of `body` after its first `words` whitespace-separated words,
/// trimmed, with the spans inside it moved back by the removed prefix (those
/// in the prefix are dropped). `None` when `body` has fewer words.
pub fn words_after(body: &ComposedText, words: usize) -> Option<ComposedText> {
    let mut rest = body.text.as_ref();
    for _ in 0..words {
        rest = rest.trim_start();
        if rest.is_empty() {
            return None;
        }
        rest = &rest[rest.find(char::is_whitespace).unwrap_or(rest.len())..];
    }
    let arg = rest.trim_start();
    let removed = body.text.len() - arg.len();
    let arg = arg.trim_end();
    let spans = body
        .spans
        .iter()
        .filter(|s| s.range.start >= removed && s.range.end <= removed + arg.len())
        .map(|s| ComposedSpan {
            range: s.range.start - removed..s.range.end - removed,
            inline: s.inline.clone(),
        })
        .collect();
    Some(ComposedText::new(arg, spans))
}

/// `body` of a `/shrug [text]` line with the shrug appended, or `None` when
/// the line is another command. The text after the name keeps its spans.
pub fn expand_shrug(body: &ComposedText) -> Option<ComposedText> {
    let rest = body.text.strip_prefix('/')?;
    let name_len = rest.find(char::is_whitespace).unwrap_or(rest.len());
    if !rest[..name_len].eq_ignore_ascii_case(SHRUG) {
        return None;
    }
    let arg = words_after(body, 1)?;
    let mut text = arg.text.to_string();
    if !text.is_empty() {
        text.push(' ');
    }
    text.push_str(SHRUG_TEXT);
    Some(ComposedText::new(&text, arg.spans))
}
