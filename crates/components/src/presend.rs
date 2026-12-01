//! Pre-send checks: what a plugin found in a draft before it was sent
//! (board PluginPanel's strip above the composer). The composer holds the
//! message while findings show; Fix applies a finding's replacement.

use std::ops::Range;

use gpui::SharedString;

/// One issue a pre-send check found in the draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresendFinding {
    /// The name of the plugin that found it.
    pub plugin: SharedString,
    /// Byte range in the draft as it was checked, on character boundaries.
    pub range: Range<usize>,
    /// What is wrong, as the plugin wrote it (plain text).
    pub message: SharedString,
    /// The text Fix puts in place of `range`.
    pub fix: Option<SharedString>,
}

/// `text` with finding `ix` fixed, and the other findings moved with the
/// text: the ones after it shift by the change in length; the ones that
/// overlap it are dropped. `None` when the finding has no fix or its range
/// no longer fits `text`.
pub fn apply_fix(
    text: &str,
    findings: &[PresendFinding],
    ix: usize,
) -> Option<(String, Vec<PresendFinding>)> {
    let f = findings.get(ix)?;
    let fix = f.fix.as_ref()?;
    let r = f.range.clone();
    if r.start > r.end || !text.is_char_boundary(r.start) || !text.is_char_boundary(r.end) {
        return None;
    }
    let mut out = String::with_capacity(text.len() + fix.len());
    out.push_str(&text[..r.start]);
    out.push_str(fix);
    out.push_str(&text[r.end..]);
    let grow = fix.len() as isize - r.len() as isize;
    let rest = findings
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != ix)
        .filter_map(|(_, o)| {
            if o.range.end <= r.start {
                Some(o.clone())
            } else if o.range.start >= r.end {
                let shift = |p: usize| p.checked_add_signed(grow);
                let mut o = o.clone();
                o.range = shift(o.range.start)?..shift(o.range.end)?;
                Some(o)
            } else {
                None
            }
        })
        .collect();
    Some((out, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(range: Range<usize>, fix: Option<&str>) -> PresendFinding {
        PresendFinding {
            plugin: "P".into(),
            range,
            message: "m".into(),
            fix: fix.map(Into::into),
        }
    }

    #[test]
    fn fix_replaces_the_range_and_moves_later_findings() {
        let text = "ab cd ef";
        let all = [f(0..2, Some("xyz")), f(3..5, None), f(6..8, Some("q"))];
        let (out, rest) = apply_fix(text, &all, 0).unwrap();
        assert_eq!(out, "xyz cd ef");
        assert_eq!(rest, [f(4..6, None), f(7..9, Some("q"))]);
    }

    #[test]
    fn an_overlapping_finding_is_dropped_and_an_earlier_one_kept() {
        let text = "abcdef";
        let all = [f(0..1, None), f(2..5, Some("")), f(3..4, None)];
        let (out, rest) = apply_fix(text, &all, 1).unwrap();
        assert_eq!(out, "abf");
        assert_eq!(rest, [f(0..1, None)]);
    }

    #[test]
    fn no_fix_or_a_stale_range_does_nothing() {
        assert_eq!(apply_fix("abc", &[f(0..1, None)], 0), None);
        assert_eq!(apply_fix("abc", &[f(0..9, Some("x"))], 0), None);
        assert_eq!(apply_fix("née", &[f(0..2, Some("x"))], 0), None);
    }
}
