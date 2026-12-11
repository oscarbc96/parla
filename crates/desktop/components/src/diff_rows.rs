//! The rows of a plugin diff, unified or split. Pure: it pairs lines, counts
//! line numbers from the hunk header and places notes; the renderer only
//! draws what it is given.

use client_plugin_view::{DiffHunk, DiffLineKind, DiffNote};

/// One side of a line row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffCell<'a> {
    /// `None` when the hunk header is malformed.
    pub number: Option<u32>,
    pub kind: DiffLineKind,
    pub text: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffRow<'a> {
    Hunk(String),
    /// "N hidden lines" before the hunk.
    Hidden(u32),
    /// Unified rows fill one side; split rows pair a removed and an added
    /// line, and the shorter side of an unequal run stays `None`.
    Line {
        old: Option<DiffCell<'a>>,
        new: Option<DiffCell<'a>>,
    },
    Note(&'a DiffNote),
}

/// The first old and new line numbers of a hunk header
/// (`@@ -3,8 +3,8 @@ ...`), when it has the usual shape.
pub fn header_start(header: &str) -> Option<(u32, u32)> {
    let rest = header.strip_prefix("@@")?.trim_start();
    let mut parts = rest.split_whitespace();
    let first = |part: &str, sign: char| -> Option<u32> {
        part.strip_prefix(sign)?.split(',').next()?.parse().ok()
    };
    let old = first(parts.next()?, '-')?;
    let new = first(parts.next()?, '+')?;
    Some((old, new))
}

struct Counter {
    old: Option<u32>,
    new: Option<u32>,
}

impl Counter {
    fn of(hunk: &DiffHunk) -> Self {
        let start = header_start(&hunk.header);
        Counter {
            old: start.map(|s| s.0),
            new: start.map(|s| s.1),
        }
    }

    /// The cell for a line, advancing the side or sides it counts on.
    fn cell<'a>(
        &mut self,
        kind: DiffLineKind,
        text: &'a str,
    ) -> (Option<DiffCell<'a>>, Option<DiffCell<'a>>) {
        let bump = |n: &mut Option<u32>| {
            let shown = *n;
            *n = n.map(|v| v.saturating_add(1));
            shown
        };
        match kind {
            DiffLineKind::Context => {
                let old = bump(&mut self.old);
                let new = bump(&mut self.new);
                (
                    Some(DiffCell {
                        number: old,
                        kind,
                        text,
                    }),
                    Some(DiffCell {
                        number: new,
                        kind,
                        text,
                    }),
                )
            }
            DiffLineKind::Removed => (
                Some(DiffCell {
                    number: bump(&mut self.old),
                    kind,
                    text,
                }),
                None,
            ),
            DiffLineKind::Added => (
                None,
                Some(DiffCell {
                    number: bump(&mut self.new),
                    kind,
                    text,
                }),
            ),
        }
    }
}

fn leading(hunk: &DiffHunk) -> Vec<DiffRow<'_>> {
    let mut rows = Vec::new();
    if hunk.hidden_before > 0 {
        rows.push(DiffRow::Hidden(hunk.hidden_before));
    }
    rows.push(DiffRow::Hunk(hunk.header.clone()));
    rows
}

/// Put each note after the row that holds its line; `row_of` maps a line
/// index to its row index in `rows`. A note past the last line is dropped.
fn with_notes<'a>(
    hunk: &'a DiffHunk,
    rows: Vec<DiffRow<'a>>,
    row_of: &[usize],
) -> Vec<DiffRow<'a>> {
    if hunk.notes.is_empty() {
        return rows;
    }
    let mut notes: Vec<&DiffNote> = hunk
        .notes
        .iter()
        .filter(|n| (n.line as usize) < row_of.len())
        .collect();
    notes.sort_by_key(|n| (row_of[n.line as usize], n.line));
    let mut out = Vec::with_capacity(rows.len() + notes.len());
    let mut next = 0;
    for (ix, row) in rows.into_iter().enumerate() {
        out.push(row);
        while next < notes.len() && row_of[notes[next].line as usize] == ix {
            out.push(DiffRow::Note(notes[next]));
            next += 1;
        }
    }
    out
}

/// One row per line, old and new numbers on their own sides.
pub fn unified_rows(hunk: &DiffHunk) -> Vec<DiffRow<'_>> {
    let mut rows = leading(hunk);
    let mut counter = Counter::of(hunk);
    let mut row_of = Vec::with_capacity(hunk.lines.len());
    for line in &hunk.lines {
        let (old, new) = counter.cell(line.kind, &line.text);
        row_of.push(rows.len());
        rows.push(DiffRow::Line { old, new });
    }
    with_notes(hunk, rows, &row_of)
}

/// Removed and added runs paired by index; context fills both sides.
pub fn split_rows(hunk: &DiffHunk) -> Vec<DiffRow<'_>> {
    let mut rows = leading(hunk);
    let mut counter = Counter::of(hunk);
    let mut row_of = vec![0usize; hunk.lines.len()];
    // A run: removed lines, then the added lines that follow them.
    let mut removed: Vec<usize> = Vec::new();
    let mut added: Vec<usize> = Vec::new();

    fn flush<'a>(
        hunk: &'a DiffHunk,
        counter: &mut Counter,
        rows: &mut Vec<DiffRow<'a>>,
        row_of: &mut [usize],
        removed: &mut Vec<usize>,
        added: &mut Vec<usize>,
    ) {
        for i in 0..removed.len().max(added.len()) {
            let old = removed.get(i).map(|&l| {
                row_of[l] = rows.len();
                counter.cell(DiffLineKind::Removed, &hunk.lines[l].text).0
            });
            let new = added.get(i).map(|&l| {
                row_of[l] = rows.len();
                counter.cell(DiffLineKind::Added, &hunk.lines[l].text).1
            });
            rows.push(DiffRow::Line {
                old: old.flatten(),
                new: new.flatten(),
            });
        }
        removed.clear();
        added.clear();
    }

    for (ix, line) in hunk.lines.iter().enumerate() {
        match line.kind {
            DiffLineKind::Context => {
                flush(
                    hunk,
                    &mut counter,
                    &mut rows,
                    &mut row_of,
                    &mut removed,
                    &mut added,
                );
                let (old, new) = counter.cell(line.kind, &line.text);
                row_of[ix] = rows.len();
                rows.push(DiffRow::Line { old, new });
            }
            DiffLineKind::Removed => {
                if !added.is_empty() {
                    flush(
                        hunk,
                        &mut counter,
                        &mut rows,
                        &mut row_of,
                        &mut removed,
                        &mut added,
                    );
                }
                removed.push(ix);
            }
            DiffLineKind::Added => added.push(ix),
        }
    }
    flush(
        hunk,
        &mut counter,
        &mut rows,
        &mut row_of,
        &mut removed,
        &mut added,
    );
    with_notes(hunk, rows, &row_of)
}
