//! The text of a [`super::TextInput`]: a string, a selection and the IME marked range,
//! with every offset in bytes on char boundaries. The platform speaks UTF-16; the
//! conversions live here so they stay testable without a window.

use std::ops::Range;

use domain::{ComposedSpan, Inline};
use unicode_segmentation::UnicodeSegmentation;

use crate::live_format::{self, Conversion, StyleKind, StyleSet, Styles, Toggled};

/// UTF-16 code units to a UTF-8 byte offset, snapping inside a character to its end.
pub(crate) fn utf16_to_utf8_offset(text: &str, utf16: usize) -> usize {
    let mut consumed = 0;
    for (byte, ch) in text.char_indices() {
        if consumed >= utf16 {
            return byte;
        }
        consumed += ch.len_utf16();
    }
    text.len()
}

/// UTF-8 bytes to a UTF-16 code-unit offset, snapping inside a character to its end.
pub(crate) fn utf8_to_utf16_offset(text: &str, utf8: usize) -> usize {
    text.char_indices()
        .take_while(|(byte, _)| *byte < utf8)
        .map(|(_, ch)| ch.len_utf16())
        .sum()
}

/// A selection in bytes. `anchor` stays put while `head` (the caret) moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn caret(at: usize) -> Self {
        Self {
            anchor: at,
            head: at,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// The selected bytes in text order.
    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
}

/// Which way a position snaps out of an atomic span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
}

/// One change to the text: at byte `at`, `old` bytes became `new` bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Splice {
    pub at: usize,
    pub old: usize,
    pub new: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Buffer {
    text: String,
    sel: Selection,
    /// The IME composition (underlined text the platform may still replace).
    marked: Option<Range<usize>>,
    /// Picked mentions and custom emoji: atomic ranges of `text`, sorted, never overlapping.
    spans: Vec<ComposedSpan>,
    /// Live formatting: style ranges over `text`, kept in step with every edit.
    styles: Styles,
    /// The inline styles the next typed text gets (a caret move recomputes it).
    pending: StyleSet,
    /// Bumped by every change to the text, the spans or the styles (not the selection),
    /// so what is derived from them can be reused while it is unchanged.
    rev: u64,
    /// Bumped by every selection set, even one that snaps to where the caret already was
    /// (a click inside an atomic span), so a host can tell the caret was put down again.
    sel_gen: u64,
    /// The changes to the text not yet handed to the undo history.
    splices: Vec<Splice>,
}

impl Buffer {
    /// Hands over the changes made since the last call.
    pub fn take_splices(&mut self) -> Vec<Splice> {
        std::mem::take(&mut self.splices)
    }

    pub fn selection_generation(&self) -> u64 {
        self.sel_gen
    }

    pub fn revision(&self) -> u64 {
        self.rev
    }

    fn touch(&mut self) {
        self.rev = self.rev.wrapping_add(1);
    }

    pub fn styles(&self) -> &Styles {
        &self.styles
    }

    pub fn pending(&self) -> StyleSet {
        self.pending
    }

    /// Tracks the edit "`range` replaced by `new_len` bytes" in the styles.
    fn track(&mut self, range: &Range<usize>, new_len: usize, with: StyleSet) {
        if !self.styles.is_empty() || !with.is_empty() {
            self.styles.on_replace(range.clone(), new_len, with);
        }
    }

    /// The inline styles that cover all of a non-empty `r`: what text replacing it by a
    /// program edit keeps. An empty range has none (pending styles are for typed text).
    pub fn styles_over(&self, r: &Range<usize>) -> StyleSet {
        if r.is_empty() {
            return StyleSet::EMPTY;
        }
        StyleKind::ALL
            .into_iter()
            .filter(|k| !k.is_block() && self.styles.covers(r, *k))
            .fold(StyleSet::EMPTY, StyleSet::with)
    }

    /// Removes the block style `kind` from the caret's line (and only that line).
    pub fn unstyle_line(&mut self, kind: StyleKind) {
        live_format::unstyle_line(&mut self.styles, &self.text, self.sel.head, kind);
        self.touch();
        self.pending = live_format::pending_at(&self.styles, &self.text, self.sel.head);
    }

    /// Re-establishes the style invariants after an edit and recomputes the pending
    /// styles for the caret (the head of the selection).
    fn settle(&mut self) {
        if self.styles.is_empty() {
            self.pending = StyleSet::EMPTY;
            return;
        }
        self.styles.normalize(&self.text);
        self.pending = live_format::pending_at(&self.styles, &self.text, self.sel.head);
    }

    /// Toggles `kind` on the selection (or the pending set at a caret). Returns the
    /// range that changed, `None` when only the pending set did.
    pub fn toggle_style(&mut self, kind: StyleKind) -> Option<Range<usize>> {
        match live_format::toggle(
            &mut self.styles,
            &self.text,
            &self.spans,
            self.sel.range(),
            self.pending,
            kind,
        ) {
            Toggled::Pending(p) => {
                self.pending = p;
                None
            }
            Toggled::Applied(r) => {
                self.touch();
                self.pending = live_format::pending_at(&self.styles, &self.text, self.sel.head);
                Some(r)
            }
        }
    }

    /// Sets the fence language of the code block starting at `start`.
    pub fn set_code_language(&mut self, start: usize, id: &'static str) {
        self.styles.set_language(start, Some(id));
        self.touch();
    }

    /// Applies a typed-marker conversion; typing goes on unstyled after it.
    pub fn apply_conversion(&mut self, c: &Conversion) {
        let old = self.text.len();
        c.apply(&mut self.text, &mut self.styles, &mut self.spans);
        // Nothing of the converted text counts as typed where it stands now.
        self.splices.push(Splice {
            at: 0,
            old,
            new: self.text.len(),
        });
        self.touch();
        self.sel = Selection::caret(self.snap(c.caret));
        self.marked = None;
        self.pending = StyleSet::EMPTY;
    }

    /// Replaces everything with styled text (a loaded draft): caret at the end.
    pub fn set_styled(&mut self, s: &str, styles: Styles, spans: &[ComposedSpan]) {
        self.touch();
        self.set_text_with_spans(s, spans);
        self.styles = styles;
        self.styles.normalize(&self.text);
        self.pending = StyleSet::EMPTY;
    }

    pub fn spans(&self) -> &[ComposedSpan] {
        &self.spans
    }

    /// Replaces `range` with `label` and makes it one atomic span.
    pub fn insert_span(&mut self, range: Range<usize>, label: &str, inline: Inline) {
        let with = self.styles_over(&range);
        self.replace_with(range, label, with);
        let end = self.sel.head;
        let start = end - label.len();
        let at = self.spans.partition_point(|s| s.range.start < start);
        self.spans.insert(
            at,
            ComposedSpan {
                range: start..end,
                inline,
            },
        );
        self.touch();
    }

    /// Removes the span whose range is exactly `range`; the text stays. False if none.
    pub fn unlink(&mut self, range: Range<usize>) -> bool {
        match self.spans.iter().position(|s| s.range == range) {
            Some(i) => {
                self.spans.remove(i);
                true
            }
            None => false,
        }
    }

    /// Widens `range` over every span it cuts into (removing those), then shifts the spans
    /// after it for a replacement of `new_len` bytes. Returns the range to replace.
    fn absorb(&mut self, range: Range<usize>, new_len: usize) -> Range<usize> {
        let (mut start, mut end) = (range.start, range.end);
        loop {
            let hit = self
                .spans
                .iter()
                .position(|s| s.range.start < end && start < s.range.end);
            let Some(i) = hit else { break };
            let s = self.spans.remove(i);
            start = start.min(s.range.start);
            end = end.max(s.range.end);
        }
        for s in &mut self.spans {
            if s.range.start >= end {
                s.range = (s.range.start + new_len - (end - start))
                    ..(s.range.end + new_len - (end - start));
            }
        }
        start..end
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn selection(&self) -> Selection {
        self.sel
    }

    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    /// Replaces everything and puts the caret at the end.
    pub fn set_text(&mut self, s: &str) {
        self.touch();
        self.splices.clear();
        self.text = s.to_string();
        self.sel = Selection::caret(self.text.len());
        self.marked = None;
        self.spans.clear();
        self.styles = Styles::default();
        self.pending = StyleSet::EMPTY;
    }

    /// Like [`set_text`](Self::set_text), keeping the spans that fit `s` (sorted, no overlap).
    pub fn set_text_with_spans(&mut self, s: &str, spans: &[ComposedSpan]) {
        self.set_text(s);
        let mut end = 0;
        for sp in spans {
            let r = &sp.range;
            if r.start >= end
                && r.start < r.end
                && r.end <= s.len()
                && s.is_char_boundary(r.start)
                && s.is_char_boundary(r.end)
            {
                self.spans.push(sp.clone());
                end = r.end;
            }
        }
    }

    pub fn restore(
        &mut self,
        text: String,
        sel: Selection,
        spans: Vec<ComposedSpan>,
        styles: Styles,
    ) {
        self.touch();
        self.splices.clear();
        self.text = text;
        self.spans = spans;
        self.styles = styles;
        self.set_selection(sel.anchor, sel.head);
        self.marked = None;
    }

    /// Clamps `i` into the text and moves it back onto a char boundary.
    pub fn snap(&self, i: usize) -> usize {
        let mut i = i.min(self.text.len());
        while !self.text.is_char_boundary(i) {
            i -= 1;
        }
        i
    }

    /// Moves `i` out of the atomic span it is strictly inside, to the edge `toward`.
    pub fn snap_out(&self, i: usize, toward: Dir) -> usize {
        match self
            .spans
            .iter()
            .find(|s| s.range.start < i && i < s.range.end)
        {
            Some(s) if toward == Dir::Left => s.range.start,
            Some(s) => s.range.end,
            None => i,
        }
    }

    /// Like [`snap_out`](Self::snap_out), to the nearer edge (the end on a tie).
    fn snap_nearest(&self, i: usize) -> usize {
        match self
            .spans
            .iter()
            .find(|s| s.range.start < i && i < s.range.end)
        {
            Some(s) if i - s.range.start < s.range.end - i => s.range.start,
            Some(s) => s.range.end,
            None => i,
        }
    }

    /// Sets the selection without ever leaving an end strictly inside a mention or emoji:
    /// the head snaps to the edge in the drag direction, the anchor to the edge that
    /// widens the selection, a caret to the nearer edge.
    pub fn set_selection(&mut self, anchor: usize, head: usize) {
        let (a, h) = (self.snap(anchor), self.snap(head));
        self.sel = match a.cmp(&h) {
            std::cmp::Ordering::Less => Selection {
                anchor: self.snap_out(a, Dir::Left),
                head: self.snap_out(h, Dir::Right),
            },
            std::cmp::Ordering::Greater => Selection {
                anchor: self.snap_out(a, Dir::Right),
                head: self.snap_out(h, Dir::Left),
            },
            std::cmp::Ordering::Equal => Selection::caret(self.snap_nearest(a)),
        };
        self.sel_gen = self.sel_gen.wrapping_add(1);
        self.pending = if self.styles.is_empty() {
            StyleSet::EMPTY
        } else {
            live_format::pending_at(&self.styles, &self.text, self.sel.head)
        };
    }

    pub fn utf16_to_byte(&self, u: usize) -> usize {
        utf16_to_utf8_offset(&self.text, u)
    }

    pub fn byte_to_utf16(&self, b: usize) -> usize {
        utf8_to_utf16_offset(&self.text, self.snap(b))
    }

    pub fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        let (a, b) = (self.utf16_to_byte(r.start), self.utf16_to_byte(r.end));
        a.min(b)..a.max(b)
    }

    pub fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.byte_to_utf16(r.start)..self.byte_to_utf16(r.end)
    }

    fn splice(&mut self, range: &Range<usize>, new: &str) {
        self.text.replace_range(range.clone(), new);
        self.splices.push(Splice {
            at: range.start,
            old: range.len(),
            new: new.len(),
        });
    }

    /// Replaces `range` and puts the caret after the new text. Ends any composition.
    pub fn replace(&mut self, range: Range<usize>, new: &str) {
        self.replace_with(range, new, self.pending);
    }

    /// Puts `code` over the selection as a code block on its own lines, with the
    /// caret on the line after it. Inside a code block the code joins that block.
    pub fn insert_code_block(&mut self, code: &str, lang: Option<&'static str>) {
        let r = self.sel.range();
        if self.styles.covers(&r, StyleKind::CodeBlock) {
            self.replace_with(r, code, StyleSet::EMPTY);
            return;
        }
        let code = code.trim_end_matches(['\n', '\r']);
        let before = match self.text[..r.start].chars().next_back() {
            None | Some('\n') => "",
            Some(_) => "\n",
        };
        let after = if self.text[r.end..].starts_with('\n') {
            ""
        } else {
            "\n"
        };
        let new = strip_underline_mark(&format!("{before}{code}{after}")).into_owned();
        self.replace_with(r, &new, StyleSet::EMPTY);
        // The head is after what was inserted, wherever `replace_with` put it.
        let start = self.sel.head - new.len() + before.len();
        let end = self.sel.head - after.len();
        self.styles.add(start..end, StyleKind::CodeBlock);
        self.styles.set_language(start, lang);
        self.sel = Selection::caret(end + 1);
        self.settle();
    }

    /// [`replace`](Self::replace) where the new text gets the styles `with` (typed text and
    /// paste take the pending set; a program edit passes what it means).
    pub fn replace_with(&mut self, range: Range<usize>, new: &str, with: StyleSet) {
        let new = &strip_underline_mark(new);
        let range = self.snap(range.start)..self.snap(range.end);
        self.touch();
        let range = self.absorb(range, new.len());
        self.splice(&range, new);
        self.track(&range, new.len(), with);
        self.sel = Selection::caret(range.start + new.len());
        self.marked = None;
        self.settle();
    }

    /// Replaces `range` with composition text. `select` is relative to the new text.
    pub fn replace_and_mark(
        &mut self,
        range: Range<usize>,
        new: &str,
        select: Option<Range<usize>>,
    ) {
        let new = &strip_underline_mark(new);
        let range = self.snap(range.start)..self.snap(range.end);
        self.touch();
        let range = self.absorb(range, new.len());
        self.splice(&range, new);
        self.track(&range, new.len(), self.pending);
        let start = range.start;
        self.marked = (!new.is_empty()).then(|| start..start + new.len());
        self.sel = match select {
            Some(r) => {
                let end = new.len();
                let (a, b) = (r.start.min(end), r.end.min(end));
                let (a, b) = (start + a, start + b);
                let (a, b) = (self.snap(a), self.snap(b));
                Selection { anchor: a, head: b }
            }
            None => Selection::caret(start + new.len()),
        };
        self.settle();
    }

    pub fn unmark(&mut self) {
        self.marked = None;
    }

    /// The previous caret stop; a whole mention or emoji counts as one stop.
    pub fn prev_boundary(&self, i: usize) -> usize {
        let i = self.snap(i);
        let out = self.snap_out(i, Dir::Left);
        if out != i {
            return out;
        }
        let b = self.text[..i]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(b, _)| b);
        self.snap_out(b, Dir::Left)
    }

    /// The next caret stop; a whole mention or emoji counts as one stop.
    pub fn next_boundary(&self, i: usize) -> usize {
        let i = self.snap(i);
        let out = self.snap_out(i, Dir::Right);
        if out != i {
            return out;
        }
        let n = self.text[i..]
            .graphemes(true)
            .next()
            .map_or(self.text.len(), |g| i + g.len());
        self.snap_out(n, Dir::Right)
    }

    /// Start of the word before `i` (skipping spaces and punctuation).
    pub fn word_left(&self, i: usize) -> usize {
        let i = self.snap_out(self.snap(i), Dir::Left);
        let w = self
            .text
            .split_word_bound_indices()
            .take_while(|(b, _)| *b < i)
            .filter(|(_, w)| is_wordy(w))
            .last()
            .map_or(0, |(b, _)| b);
        self.snap_out(w, Dir::Left)
    }

    /// End of the word after `i` (skipping spaces and punctuation).
    pub fn word_right(&self, i: usize) -> usize {
        let i = self.snap_out(self.snap(i), Dir::Right);
        let w = self
            .text
            .split_word_bound_indices()
            .find(|(b, w)| is_wordy(w) && b + w.len() > i)
            .map_or(self.text.len(), |(b, w)| b + w.len());
        self.snap_out(w, Dir::Right)
    }

    /// Start of the hard line (after the previous `\n`) holding `i`.
    pub fn line_start(&self, i: usize) -> usize {
        let i = self.snap(i);
        self.text[..i].rfind('\n').map_or(0, |n| n + 1)
    }

    /// End of the hard line holding `i`, before its `\n`.
    pub fn line_end(&self, i: usize) -> usize {
        let i = self.snap(i);
        self.text[i..].find('\n').map_or(self.text.len(), |n| i + n)
    }
}

fn is_wordy(s: &str) -> bool {
    s.chars().any(char::is_alphanumeric)
}

/// Typed and pasted text never carries the composer's own underline marker.
fn strip_underline_mark(s: &str) -> std::borrow::Cow<'_, str> {
    if s.contains(domain::UNDERLINE_MARK) {
        s.replace(domain::UNDERLINE_MARK, "").into()
    } else {
        s.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unlink_drops_only_the_exact_span_and_keeps_text() {
        let link = || domain::Inline::Link {
            url: "https://a.test".into(),
            label: Some("docs".into()),
            style: Default::default(),
        };
        let mut b = Buffer::default();
        b.set_text("see ");
        b.insert_span(4..4, "docs", link());
        assert_eq!(b.spans().len(), 1);
        assert!(!b.unlink(4..7), "range must match exactly");
        assert!(b.unlink(4..8));
        assert!(b.spans().is_empty());
        assert_eq!(b.text(), "see docs");
        assert!(!b.unlink(4..8));
    }

    #[test]
    fn words_skip_spaces_and_punctuation() {
        let mut b = Buffer::default();
        b.set_text("hello, big  world");
        assert_eq!(b.word_left(17), 12);
        assert_eq!(b.word_left(12), 7);
        assert_eq!(b.word_left(7), 0);
        assert_eq!(b.word_right(0), 5);
        assert_eq!(b.word_right(5), 10);
        assert_eq!(b.word_right(17), 17);
    }

    #[test]
    fn graphemes_move_over_emoji_and_combining_marks() {
        let mut b = Buffer::default();
        b.set_text("a👍🏽e\u{301}");
        assert_eq!(b.next_boundary(1), 1 + "👍🏽".len());
        assert_eq!(b.prev_boundary(b.text().len()), 1 + "👍🏽".len());
    }

    #[test]
    fn utf16_offsets_match_encode_utf16() {
        for text in ["ASCII only", "café e\u{301}", "a👍🏽b", "日本語"] {
            let mut utf16 = 0;
            for (byte, ch) in text.char_indices() {
                assert_eq!(utf8_to_utf16_offset(text, byte), utf16, "{text:?}");
                assert_eq!(utf16_to_utf8_offset(text, utf16), byte, "{text:?}");
                utf16 += ch.len_utf16();
            }
            assert_eq!(utf16, text.encode_utf16().count(), "{text:?}");
            assert_eq!(utf8_to_utf16_offset(text, text.len()), utf16, "{text:?}");
            assert_eq!(utf16_to_utf8_offset(text, utf16), text.len(), "{text:?}");
            assert_eq!(utf8_to_utf16_offset(text, text.len() + 1), utf16);
            assert_eq!(utf16_to_utf8_offset(text, utf16 + 1), text.len());
        }
    }

    #[test]
    fn utf16_offsets_never_split_a_character() {
        let text = "A😀B";
        assert_eq!(utf16_to_utf8_offset(text, 2), 5);
        assert_eq!(utf8_to_utf16_offset(text, 2), 3);
        assert!(text.is_char_boundary(utf16_to_utf8_offset(text, 2)));
    }

    #[test]
    fn utf16_round_trip_around_emoji() {
        let mut b = Buffer::default();
        b.set_text("a👍日");
        assert_eq!(b.byte_to_utf16(5), 3);
        assert_eq!(b.utf16_to_byte(3), 5);
        assert_eq!(b.range_from_utf16(&(1..3)), 1..5);
        assert_eq!(b.range_to_utf16(&(1..5)), 1..3);
    }

    #[test]
    fn marking_tracks_the_replaced_text() {
        let mut b = Buffer::default();
        b.set_text("ab");
        b.replace_and_mark(2..2, "にほ", None);
        assert_eq!(b.marked(), Some(2..8));
        b.replace_and_mark(2..8, "に", Some(0..3));
        assert_eq!(b.marked(), Some(2..5));
        assert_eq!(b.selection(), Selection { anchor: 2, head: 5 });
        b.replace(2..5, "日");
        assert_eq!(b.text(), "ab日");
        assert_eq!(b.marked(), None);
    }

    fn user(id: &str) -> Inline {
        Inline::User {
            id: domain::UserId(id.into()),
            label: None,
        }
    }

    #[test]
    fn spans_shift_with_edits_before_them() {
        let mut b = Buffer::default();
        b.set_text("hi  x");
        b.insert_span(3..3, "@Ana", user("U1"));
        assert_eq!(b.text(), "hi @Ana x");
        assert_eq!(b.spans()[0].range, 3..7);
        b.replace(0..0, "oh ");
        assert_eq!(b.spans()[0].range, 6..10);
        b.replace(10..10, "!");
        assert_eq!(b.spans()[0].range, 6..10);
    }

    #[test]
    fn a_cut_into_a_span_removes_all_of_it() {
        let mut b = Buffer::default();
        b.set_text("a ");
        b.insert_span(2..2, "@Ana Lopez", user("U1"));
        let end = b.text().len();
        b.replace(end - 1..end, "");
        assert_eq!(b.text(), "a ");
        assert!(b.spans().is_empty());
        assert_eq!(b.selection(), Selection::caret(2));
    }

    #[test]
    fn typing_at_a_span_edge_keeps_it() {
        let mut b = Buffer::default();
        b.set_text("");
        b.insert_span(0..0, "@Ana", user("U1"));
        b.replace(4..4, " x");
        b.replace(0..0, "y ");
        assert_eq!(b.spans().len(), 1);
        assert_eq!(b.spans()[0].range, 2..6);
    }

    fn with_mention() -> Buffer {
        let mut b = Buffer::default();
        b.set_text("hi  ok");
        b.insert_span(3..3, "@Ana Lopez", user("U1"));
        assert_eq!(b.text(), "hi @Ana Lopez ok");
        assert_eq!(b.spans()[0].range, 3..13);
        b
    }

    #[test]
    fn arrows_and_words_jump_over_a_whole_mention() {
        let b = with_mention();
        assert_eq!(b.next_boundary(2), 3);
        assert_eq!(b.next_boundary(3), 13);
        assert_eq!(b.prev_boundary(13), 3);
        assert_eq!(b.prev_boundary(14), 13);
        assert_eq!(b.word_right(3), 13);
        assert_eq!(b.word_left(13), 3);
        assert_eq!(b.word_right(0), 2);
        assert_eq!(b.word_left(16), 14);
        // a position already inside moves out in the direction of travel
        assert_eq!(b.next_boundary(6), 13);
        assert_eq!(b.prev_boundary(6), 3);
    }

    #[test]
    fn selection_never_ends_inside_a_mention() {
        let mut b = with_mention();
        b.set_selection(5, 10);
        assert_eq!(
            b.selection(),
            Selection {
                anchor: 3,
                head: 13
            }
        );
        b.set_selection(10, 5);
        assert_eq!(
            b.selection(),
            Selection {
                anchor: 13,
                head: 3
            }
        );
        b.set_selection(0, 5);
        assert_eq!(
            b.selection(),
            Selection {
                anchor: 0,
                head: 13
            }
        );
        b.set_selection(5, 0);
        assert_eq!(
            b.selection(),
            Selection {
                anchor: 13,
                head: 0
            }
        );
        b.set_selection(16, 8);
        assert_eq!(
            b.selection(),
            Selection {
                anchor: 16,
                head: 3
            }
        );
        b.set_selection(5, 5);
        assert_eq!(
            b.selection(),
            Selection::caret(3),
            "a click snaps to the nearer edge"
        );
        b.set_selection(11, 11);
        assert_eq!(b.selection(), Selection::caret(13));
        b.set_selection(3, 13);
        assert_eq!(
            b.selection(),
            Selection {
                anchor: 3,
                head: 13
            }
        );
    }

    #[test]
    fn restore_snaps_the_selection_out_of_a_mention() {
        let b = with_mention();
        let (t, sp) = (b.text().to_string(), b.spans().to_vec());
        let mut c = Buffer::default();
        c.restore(t, Selection { anchor: 4, head: 9 }, sp, Styles::default());
        assert_eq!(
            c.selection(),
            Selection {
                anchor: 3,
                head: 13
            }
        );
    }

    #[test]
    fn backspace_at_either_edge_removes_the_whole_mention() {
        // from the end: one caret stop back, and a single byte cut
        let mut b = with_mention();
        let at = 13;
        b.replace(b.prev_boundary(at)..at, "");
        assert_eq!(b.text(), "hi  ok");
        assert!(b.spans().is_empty());
        assert_eq!(b.selection(), Selection::caret(3));
        let mut b = with_mention();
        b.replace(12..13, "");
        assert_eq!(b.text(), "hi  ok");
        assert!(b.spans().is_empty());
    }

    #[test]
    fn delete_at_either_edge_removes_the_whole_mention() {
        let mut b = with_mention();
        b.replace(3..b.next_boundary(3), "");
        assert_eq!(b.text(), "hi  ok");
        assert!(b.spans().is_empty());
        assert_eq!(b.selection(), Selection::caret(3));
        let mut b = with_mention();
        b.replace(3..4, "");
        assert_eq!(b.text(), "hi  ok");
        assert!(b.spans().is_empty());
    }
}
