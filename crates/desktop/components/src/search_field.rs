//! Editing keys, typed text and caret layout for the hand-made search fields
//! (the emoji picker, the quick switcher and the code language list): their
//! search is a string of their own, not a `TextInput`, so they follow the same
//! platform rules here.

use gpui::{Div, Entity, Hsla, Keystroke, Pixels, div, prelude::*};
use themes::metrics;
use unicode_segmentation::UnicodeSegmentation;

use crate::caret_bar::CaretBar;

/// The query or placeholder and its caret, with no text-field gap between them.
/// The clipping box shrinks to the field: when the text fits it is the text's
/// width, so the text starts at the left edge; when it overflows the text is
/// laid out from the box's end, so its last letter and the caret stay in view
/// and the start is clipped.
pub(crate) fn query_and_caret(
    query: String,
    placeholder: impl FnOnce() -> String,
    placeholder_color: Hsla,
    caret: Entity<CaretBar>,
    caret_height: Pixels,
) -> Div {
    let empty = query.is_empty();
    let text = div()
        .debug_selector(|| "picker-text".into())
        .flex_none()
        .whitespace_nowrap()
        .when(empty, |d| d.text_color(placeholder_color))
        .child(if empty { placeholder() } else { query });
    let clipped = div()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .items_center()
        .when(!empty, |d| d.justify_end())
        .child(text);
    let caret = div()
        .debug_selector(|| "picker-caret".into())
        .flex_none()
        .w(metrics::LAYOUT_CARET)
        .h(caret_height)
        .child(caret);
    let row = div().flex_1().min_w_0().flex().items_center();
    if empty {
        row.child(caret).child(clipped)
    } else {
        row.child(clipped).child(caret)
    }
}

/// A change to a search query, always at its end (these fields have no caret
/// to move).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Edit {
    /// Appends the typed text.
    Insert(String),
    /// Deletes the last visible character (a whole grapheme cluster).
    Backspace,
    /// Deletes the last word, as the platform's text field does.
    DeleteWord,
    /// Clears the query: the platform's delete-to-line-start on a single-line
    /// field.
    Clear,
}

/// What `k` does to the query: the platform's editing key, or the character it
/// types when the field only takes plain typing (no command, control or alt).
pub(crate) fn edit(k: &Keystroke, mac: bool) -> Option<Edit> {
    if let Some(edit) = editing(k, mac) {
        return Some(edit);
    }
    if k.modifiers.platform || k.modifiers.control || k.modifiers.alt {
        return None;
    }
    typed(k).map(|s| Edit::Insert(s.to_string()))
}

/// The editing key `k` is on the platform whose keymap is in use, if any:
/// Backspace removes a character, `alt-backspace` (macOS) or `ctrl-backspace`
/// (Linux, Windows) a word, and `cmd-backspace` (macOS) or
/// `ctrl-shift-backspace` (Linux, Windows) the whole query.
pub(crate) fn editing(k: &Keystroke, mac: bool) -> Option<Edit> {
    if k.key != "backspace" {
        return None;
    }
    let m = &k.modifiers;
    if mac {
        if m.platform && !m.control && !m.alt && !m.shift {
            return Some(Edit::Clear);
        }
        if m.alt && !m.platform && !m.control && !m.shift {
            return Some(Edit::DeleteWord);
        }
    } else {
        if m.control && m.shift && !m.platform && !m.alt {
            return Some(Edit::Clear);
        }
        if m.control && !m.shift && !m.platform && !m.alt {
            return Some(Edit::DeleteWord);
        }
    }
    if !m.platform && !m.control && !m.alt {
        return Some(Edit::Backspace);
    }
    None
}

/// The text `k` types: its character, or its single-character key name.
pub(crate) fn typed(k: &Keystroke) -> Option<&str> {
    match k.key_char.as_deref() {
        Some(c) => Some(c),
        None if k.key.chars().count() == 1 => Some(k.key.as_str()),
        None => None,
    }
}

/// Applies `edit` to `query`.
pub(crate) fn apply(query: &mut String, edit: Edit) {
    match edit {
        Edit::Insert(text) => query.push_str(&text),
        Edit::Backspace => {
            let start = query
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(at, _)| at);
            query.truncate(start);
        }
        Edit::DeleteWord => {
            let start = word_left(query);
            query.truncate(start);
        }
        Edit::Clear => query.clear(),
    }
}

/// Start of the word before the end of `s` (skipping spaces and punctuation),
/// the same boundary [`super::text_input::Buffer::word_left`] uses.
fn word_left(s: &str) -> usize {
    s.split_word_bound_indices()
        .rfind(|(_, w)| w.chars().any(char::is_alphanumeric))
        .map_or(0, |(at, _)| at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(source: &'static str) -> Keystroke {
        Keystroke::parse(source).expect("keystroke")
    }

    #[test]
    fn backspace_removes_a_whole_grapheme() {
        let mut q = "cafe\u{301}".to_string();
        apply(&mut q, Edit::Backspace);
        assert_eq!(q, "caf");
        let mut q = "a👍🏽".to_string();
        apply(&mut q, Edit::Backspace);
        assert_eq!(q, "a");
        apply(&mut q, Edit::Backspace);
        assert_eq!(q, "");
        apply(&mut q, Edit::Backspace);
        assert_eq!(q, "");
    }

    #[test]
    fn delete_word_matches_the_text_input_word_boundary() {
        let mut q = "two words".to_string();
        apply(&mut q, Edit::DeleteWord);
        assert_eq!(q, "two ");
        let mut q = "hello, big  world".to_string();
        apply(&mut q, Edit::DeleteWord);
        assert_eq!(q, "hello, big  ");
        let mut q = "last".to_string();
        apply(&mut q, Edit::Clear);
        assert_eq!(q, "");
    }

    #[test]
    fn editing_keys_follow_the_platform() {
        assert_eq!(editing(&key("cmd-backspace"), true), Some(Edit::Clear));
        assert_eq!(editing(&key("alt-backspace"), true), Some(Edit::DeleteWord));
        assert_eq!(editing(&key("backspace"), true), Some(Edit::Backspace));
        assert_eq!(editing(&key("ctrl-backspace"), true), None);
        assert_eq!(
            editing(&key("ctrl-shift-backspace"), false),
            Some(Edit::Clear)
        );
        assert_eq!(
            editing(&key("ctrl-backspace"), false),
            Some(Edit::DeleteWord)
        );
        assert_eq!(editing(&key("backspace"), false), Some(Edit::Backspace));
        assert_eq!(editing(&key("cmd-backspace"), false), None);
    }

    #[test]
    fn insert_appends_typed_text() {
        let mut q = "ey".to_string();
        apply(&mut q, Edit::Insert("es".to_string()));
        assert_eq!(q, "eyes");
        assert_eq!(edit(&key("e"), true), Some(Edit::Insert("e".into())));
        assert_eq!(edit(&key("cmd-e"), true), None);
    }
}
