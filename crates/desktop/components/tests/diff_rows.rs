//! The diff row model: unified and split rows, numbers from the hunk header,
//! unequal runs and notes.

use client_plugin_view::{DiffHunk, DiffLine, DiffLineKind, DiffNote};
use components::diff_rows::{DiffRow, split_rows, unified_rows};

fn line(kind: DiffLineKind, text: &str) -> DiffLine {
    DiffLine {
        kind,
        text: text.into(),
    }
}

fn hunk(header: &str, lines: Vec<DiffLine>) -> DiffHunk {
    DiffHunk {
        header: header.into(),
        lines,
        notes: Vec::new(),
        hidden_before: 0,
    }
}

fn note(line: u32) -> DiffNote {
    DiffNote {
        line,
        author: "Ana".into(),
        body: "why?".into(),
        when: "now".into(),
    }
}

#[test]
fn split_pairs_unequal_runs() {
    use DiffLineKind::{Added, Removed};
    let h = hunk(
        "@@ -1,3 +1,1 @@",
        vec![
            line(Removed, "a"),
            line(Removed, "b"),
            line(Removed, "c"),
            line(Added, "x"),
        ],
    );
    let rows = split_rows(&h);
    let lines: Vec<_> = rows
        .iter()
        .filter_map(|r| match r {
            DiffRow::Line { old, new } => Some((old.as_ref(), new.as_ref())),
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 3);
    let (o, n) = lines[0];
    assert_eq!((o.unwrap().text, o.unwrap().number), ("a", Some(1)));
    assert_eq!((n.unwrap().text, n.unwrap().number), ("x", Some(1)));
    for (i, (o, n)) in lines.iter().enumerate().skip(1) {
        assert!(o.is_some());
        assert!(n.is_none());
        assert_eq!(o.unwrap().number, Some(i as u32 + 1));
    }
}

#[test]
fn numbers_follow_header() {
    use DiffLineKind::{Added, Context};
    let h = hunk(
        "@@ -10,2 +20,3 @@ fn x",
        vec![line(Context, "k"), line(Added, "n"), line(Context, "m")],
    );
    for rows in [unified_rows(&h), split_rows(&h)] {
        let DiffRow::Line { old, new } = &rows[1] else {
            panic!("a line row after the header")
        };
        assert_eq!(old.as_ref().unwrap().number, Some(10));
        assert_eq!(new.as_ref().unwrap().number, Some(20));
        let DiffRow::Line { new, .. } = &rows[2] else {
            panic!("the added row")
        };
        assert_eq!(new.as_ref().unwrap().number, Some(21));
        let DiffRow::Line { old, new } = &rows[3] else {
            panic!("the second context row")
        };
        assert_eq!(old.as_ref().unwrap().number, Some(11));
        assert_eq!(new.as_ref().unwrap().number, Some(22));
    }
}

#[test]
fn malformed_header_has_no_numbers() {
    let h = hunk("not a header", vec![line(DiffLineKind::Context, "k")]);
    for rows in [unified_rows(&h), split_rows(&h)] {
        let DiffRow::Line { old, new } = &rows[1] else {
            panic!("a line row")
        };
        assert_eq!(old.as_ref().unwrap().number, None);
        assert_eq!(new.as_ref().unwrap().number, None);
    }
}

#[test]
fn note_after_its_line() {
    use DiffLineKind::{Added, Context};
    let mut h = hunk(
        "@@ -1,1 +1,2 @@",
        vec![line(Context, "k"), line(Added, "n"), line(Context, "m")],
    );
    h.notes = vec![note(1)];
    for rows in [unified_rows(&h), split_rows(&h)] {
        // header, k, n, note, m
        assert!(matches!(rows[3], DiffRow::Note(_)), "{rows:?}");
        assert_eq!(rows.len(), 5);
    }
}

#[test]
fn note_on_a_removed_line_follows_the_paired_row() {
    use DiffLineKind::{Added, Removed};
    let mut h = hunk(
        "@@ -1,1 +1,1 @@",
        vec![line(Removed, "a"), line(Added, "b")],
    );
    h.notes = vec![note(0)];
    let rows = split_rows(&h);
    // header, the paired row, then the note
    assert!(matches!(rows[1], DiffRow::Line { .. }));
    assert!(matches!(rows[2], DiffRow::Note(_)));
    // Unified: the note follows the removed line, before the added one.
    let rows = unified_rows(&h);
    assert!(matches!(rows[2], DiffRow::Note(_)));
}

#[test]
fn hidden_before_row() {
    let mut h = hunk("@@ -1,1 +1,1 @@", vec![line(DiffLineKind::Context, "k")]);
    h.hidden_before = 14;
    assert!(matches!(unified_rows(&h)[0], DiffRow::Hidden(14)));
    assert!(matches!(split_rows(&h)[0], DiffRow::Hidden(14)));
    h.hidden_before = 0;
    assert!(matches!(unified_rows(&h)[0], DiffRow::Hunk(_)));
}

#[test]
fn hunk_headers_give_the_first_line_numbers() {
    use components::diff_rows::header_start;
    assert_eq!(header_start("@@ -3,8 +3,8 @@ \"themes\": ["), Some((3, 3)));
    assert_eq!(header_start("@@ -76 +80,2 @@"), Some((76, 80)));
    assert_eq!(header_start("not a header"), None);
    assert_eq!(header_start("@@ +3 -3 @@"), None);
}

#[test]
fn split_keeps_notes_on_lines_paired_out_of_order() {
    use DiffLineKind::{Added, Removed};
    let mut h = hunk(
        "@@ -1,2 +1,1 @@",
        vec![line(Removed, "a"), line(Removed, "b"), line(Added, "x")],
    );
    h.notes = vec![note(1), note(2)];
    let rows = split_rows(&h);
    let notes = rows
        .iter()
        .filter(|r| matches!(r, DiffRow::Note(_)))
        .count();
    assert_eq!(notes, 2, "{rows:?}");
}

#[test]
fn header_at_the_top_of_the_range_does_not_overflow() {
    use DiffLineKind::{Added, Context};
    let h = hunk(
        "@@ -4294967295 +1 @@",
        vec![line(Context, "a"), line(Context, "b"), line(Added, "c")],
    );
    let rows = unified_rows(&h);
    assert!(!rows.is_empty());
}
