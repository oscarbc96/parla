//! Undo and redo for the text input: whole-text snapshots (composer text is small),
//! typing runs coalesced into one step, at most [`CAP`] steps.

use std::collections::VecDeque;

use domain::ComposedSpan;

use super::buffer::Selection;
use crate::live_format::Styles;

/// The most undo steps kept.
pub const CAP: usize = 100;

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub text: String,
    pub sel: Selection,
    pub spans: Vec<ComposedSpan>,
    pub styles: Styles,
}

#[derive(Debug, Default)]
pub struct History {
    undo: VecDeque<Snapshot>,
    redo: Vec<Snapshot>,
    /// The last recorded edit was typing and nothing has interrupted the run.
    run: bool,
}

impl History {
    /// Records the state before an edit. A typing edit right after another one joins its step.
    pub fn record(&mut self, before: Snapshot, typing: bool) {
        if typing && self.run {
            return;
        }
        self.undo.push_back(before);
        if self.undo.len() > CAP {
            self.undo.pop_front();
        }
        self.redo.clear();
        self.run = typing;
    }

    /// A caret move or another non-edit interrupts the typing run.
    pub fn break_run(&mut self) {
        self.run = false;
    }

    pub fn undo(&mut self, current: Snapshot) -> Option<Snapshot> {
        let s = self.undo.pop_back()?;
        self.redo.push(current);
        self.run = false;
        Some(s)
    }

    pub fn redo(&mut self, current: Snapshot) -> Option<Snapshot> {
        let s = self.redo.pop()?;
        self.undo.push_back(current);
        self.run = false;
        Some(s)
    }

    /// Takes `removed`, which followed `prefix`, out of every step: the host
    /// turned it into something else, so undo must not bring it back. Steps
    /// left equal to their neighbour, or to `now`, are dropped.
    pub fn strip(&mut self, prefix: &str, removed: &str, now: &str) {
        let cut = |s: &mut Snapshot| {
            if !s.text.starts_with(prefix) {
                return;
            }
            let at = prefix.len();
            let n = s.text[at..]
                .char_indices()
                .zip(removed.chars())
                .take_while(|((_, a), b)| a == b)
                .last()
                .map_or(0, |((i, c), _)| i + c.len_utf8());
            s.text.replace_range(at..at + n, "");
            let moved = |p: usize| {
                if p <= at {
                    p
                } else {
                    at.max(p.saturating_sub(n))
                }
            };
            s.sel = Selection {
                anchor: moved(s.sel.anchor),
                head: moved(s.sel.head),
            };
        };
        self.undo.iter_mut().for_each(cut);
        self.redo.iter_mut().for_each(cut);
        let mut kept: VecDeque<Snapshot> = VecDeque::with_capacity(self.undo.len());
        for s in self.undo.drain(..) {
            if kept.back().is_none_or(|k| k.text != s.text) {
                kept.push_back(s);
            }
        }
        while kept.back().is_some_and(|s| s.text == now) {
            kept.pop_back();
        }
        self.undo = kept;
        self.run = false;
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.run = false;
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.undo.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(t: &str) -> Snapshot {
        Snapshot {
            text: t.into(),
            sel: Selection::caret(t.len()),
            spans: Vec::new(),
            styles: Styles::default(),
        }
    }

    #[test]
    fn typing_runs_join_and_other_edits_do_not() {
        let mut h = History::default();
        h.record(snap(""), true);
        h.record(snap("a"), true);
        h.record(snap("ab"), true);
        assert_eq!(h.len(), 1);
        h.record(snap("abc"), false);
        h.record(snap("abc!"), true);
        assert_eq!(h.len(), 3);
        h.break_run();
        h.record(snap("abc!d"), true);
        assert_eq!(h.len(), 4);
    }

    #[test]
    fn capped_at_one_hundred() {
        let mut h = History::default();
        for i in 0..250 {
            h.record(snap(&i.to_string()), false);
        }
        assert_eq!(h.len(), CAP);
    }

    #[test]
    fn undo_then_redo_and_new_edit_clears_redo() {
        let mut h = History::default();
        h.record(snap(""), false);
        assert_eq!(h.undo(snap("a")), Some(snap("")));
        assert_eq!(h.redo(snap("")), Some(snap("a")));
        h.undo(snap("a"));
        h.record(snap(""), false);
        assert_eq!(h.redo(snap("b")), None);
    }
}
