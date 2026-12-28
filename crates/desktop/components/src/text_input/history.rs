//! Undo and redo for the text input: whole-text snapshots (composer text is small),
//! typing runs coalesced into one step, at most [`CAP`] steps and [`MAX_BYTES`].

use std::collections::VecDeque;
use std::ops::Range;

use domain::ComposedSpan;

use super::buffer::{Selection, Splice};
use crate::live_format::Styles;

/// The most undo steps kept.
pub const CAP: usize = 100;

/// The most memory the undo steps hold, except that the newest one always stays:
/// 1 MiB, some two hundred snapshots of a long (5 KB) message.
pub const MAX_BYTES: usize = 1 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub text: String,
    pub sel: Selection,
    pub spans: Vec<ComposedSpan>,
    pub styles: Styles,
}

/// A recorded state and the changes that led from it to the next one.
#[derive(Debug)]
struct Step {
    before: Snapshot,
    after: Vec<Splice>,
}

impl Step {
    /// The memory the step holds.
    fn bytes(&self) -> usize {
        self.before.text.len()
            + std::mem::size_of_val(self.before.spans.as_slice())
            + self.before.styles.bytes()
            + std::mem::size_of_val(self.after.as_slice())
    }

    /// Takes `range` out of the recorded state; `false` when it held none of it.
    fn cut(&mut self, range: &Range<usize>) -> bool {
        let s = &mut self.before;
        if range.is_empty() || s.text.get(range.clone()).is_none() {
            return false;
        }
        s.text.replace_range(range.clone(), "");
        let moved = |p: usize| {
            if p <= range.start {
                p
            } else {
                range.start.max(p.saturating_sub(range.len()))
            }
        };
        s.sel = Selection {
            anchor: moved(s.sel.anchor),
            head: moved(s.sel.head),
        };
        true
    }

    fn changes_nothing(&self) -> bool {
        self.after.iter().all(|s| s.old == 0 && s.new == 0)
    }
}

/// How many bytes `a` and `b` share.
fn overlap(a: &Range<usize>, b: Range<usize>) -> usize {
    a.end.min(b.end).saturating_sub(a.start.max(b.start))
}

/// Where the bytes of `range` were before `s`: what `s` inserted leaves it,
/// and what `s` replaced joins it only when `s` is strictly inside it.
fn before_splice(range: &Range<usize>, s: Splice) -> Range<usize> {
    let (inserted_end, removed_end) = (s.at + s.new, s.at + s.old);
    let start = if range.start < s.at {
        range.start
    } else if range.start >= inserted_end {
        range.start - s.new + s.old
    } else {
        removed_end
    };
    let end = if range.end <= s.at {
        range.end
    } else if range.end > inserted_end {
        range.end - s.new + s.old
    } else {
        s.at
    };
    start.min(end)..end
}

#[derive(Debug, Default)]
pub struct History {
    undo: VecDeque<Step>,
    /// Each with the changes that led to it.
    redo: Vec<Step>,
    /// The last recorded edit was typing and nothing has interrupted the run.
    run: bool,
}

impl History {
    /// Records the state before an edit. A typing edit right after another one joins its step.
    pub fn record(&mut self, before: Snapshot, typing: bool) {
        if typing && self.run {
            return;
        }
        self.undo.push_back(Step {
            before,
            after: Vec::new(),
        });
        let mut bytes: usize = self.undo.iter().map(Step::bytes).sum();
        while self.undo.len() > 1 && (self.undo.len() > CAP || bytes > MAX_BYTES) {
            bytes -= self.undo.pop_front().map_or(0, |s| s.bytes());
        }
        self.redo.clear();
        self.run = typing;
    }

    /// A caret move or another non-edit interrupts the typing run.
    pub fn break_run(&mut self) {
        self.run = false;
    }

    pub fn undo(&mut self, current: Snapshot) -> Option<Snapshot> {
        let step = self.undo.pop_back()?;
        self.redo.push(Step {
            before: current,
            after: step.after,
        });
        self.run = false;
        Some(step.before)
    }

    pub fn redo(&mut self, current: Snapshot) -> Option<Snapshot> {
        let step = self.redo.pop()?;
        self.undo.push_back(Step {
            before: current,
            after: step.after,
        });
        self.run = false;
        Some(step.before)
    }

    /// Notes changes made to the text since the last step was recorded.
    pub fn edited(&mut self, splices: Vec<Splice>) {
        let Some(step) = self.undo.back_mut() else {
            return;
        };
        for s in splices {
            // Insertions that follow on are one, so a long typing run stays small.
            match step.after.last_mut() {
                Some(l) if l.old == 0 && s.old == 0 && s.at == l.at + l.new => l.new += s.new,
                _ => step.after.push(s),
            }
        }
    }

    /// Drops the newest steps that would restore what `current` already shows,
    /// so the next undo makes a visible change.
    pub fn drop_unchanged(&mut self, current: &Snapshot) {
        let shown = |s: &Step| {
            let b = &s.before;
            b.text == current.text && b.spans == current.spans && b.styles == current.styles
        };
        while self.undo.back().is_some_and(shown) {
            let Some(step) = self.undo.pop_back() else {
                break;
            };
            // Its changes still lead to the current text, for a later `strip`.
            self.edited(step.after);
        }
    }

    /// Takes the text at `removed` (bytes of the current text) out of every
    /// step: the host turned it into something else, so undo must not bring it
    /// back. Each step loses only the bytes that the changes since it show to
    /// be part of that text. Steps left equal to their neighbour are dropped,
    /// so are the newest ones recorded partway through that text that now
    /// change nothing, and so is redo.
    pub fn strip(&mut self, removed: Range<usize>) {
        let mut range = removed;
        let (mut partway, mut newest) = (0, true);
        for step in self.undo.iter_mut().rev() {
            for splice in step.after.iter_mut().rev() {
                let before = before_splice(&range, *splice);
                *splice = Splice {
                    at: splice.at - overlap(&range, 0..splice.at),
                    old: splice.old - overlap(&before, splice.at..splice.at + splice.old),
                    new: splice.new - overlap(&range, splice.at..splice.at + splice.new),
                };
                range = before;
            }
            newest = step.cut(&range) && newest && step.changes_nothing();
            partway += usize::from(newest);
        }
        // The oldest step stays: it is all there is to undo to.
        let len = self.undo.len();
        self.undo.truncate(len - partway.min(len.saturating_sub(1)));
        let mut kept: VecDeque<Step> = VecDeque::with_capacity(self.undo.len());
        for step in self.undo.drain(..) {
            match kept.back_mut() {
                Some(k) if k.before.text == step.before.text => k.after.extend(step.after),
                _ => kept.push_back(step),
            }
        }
        self.undo = kept;
        self.redo.clear();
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
    fn the_oldest_steps_go_past_the_byte_bound_and_the_newest_stays() {
        let mut h = History::default();
        let big = "x".repeat(100 * 1024);
        for _ in 0..50 {
            h.record(snap(&big), false);
        }
        assert!(h.len() <= 10, "{} steps of 100 KiB kept", h.len());
        h.record(snap(&"y".repeat(2 << 20)), false);
        h.record(snap("z"), false);
        assert_eq!(h.undo(snap("")).map(|s| s.text), Some("z".into()));
        let mut h = History::default();
        h.record(snap(&"y".repeat(2 << 20)), false);
        assert_eq!(h.len(), 1);
    }

    #[test]
    fn a_long_typing_run_keeps_one_change() {
        let mut h = History::default();
        h.record(snap(""), true);
        for at in 0..10_000 {
            h.edited(vec![Splice { at, old: 0, new: 1 }]);
        }
        assert_eq!(h.undo.back().map(|s| s.after.len()), Some(1));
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

    #[test]
    fn strip_takes_only_what_the_changes_show() {
        // "find me", then "in: " typed at the start.
        let mut h = History::default();
        h.record(snap("find me"), true);
        h.edited(
            (0..4)
                .map(|at| Splice { at, old: 0, new: 1 })
                .collect::<Vec<_>>(),
        );
        h.strip(0..4);
        assert_eq!(
            h.undo(snap("find me")).map(|s| s.text),
            Some("find me".into())
        );
    }

    #[test]
    fn strip_drops_a_step_recorded_partway_through_the_filter() {
        // "in" typed over "important": the first key is its own step.
        let mut h = History::default();
        h.record(snap("important"), false);
        h.edited(vec![Splice {
            at: 0,
            old: 9,
            new: 1,
        }]);
        h.record(snap("i"), true);
        h.edited(vec![Splice {
            at: 1,
            old: 0,
            new: 1,
        }]);
        h.strip(0..2);
        assert_eq!(h.undo(snap("")).map(|s| s.text), Some("important".into()));
    }

    #[test]
    fn strip_takes_a_half_typed_filter_out_of_a_step() {
        let mut h = History::default();
        h.record(snap("in:find me"), false);
        h.edited(vec![Splice {
            at: 3,
            old: 0,
            new: 1,
        }]);
        h.strip(0..4);
        assert_eq!(
            h.undo(snap("find me")).map(|s| s.text),
            Some("find me".into())
        );
    }
}
