use std::sync::Arc;

use domain::test_support::{sample_list, uid};
use domain::{ListCell, ListDoc, SortDir, UserId};

fn names(u: &UserId) -> Option<Arc<str>> {
    match u.0.as_ref() {
        "U1" => Some(Arc::from("Ada Lovelace")),
        "U2" => Some(Arc::from("Grace Hopper")),
        _ => None,
    }
}

fn text(s: &str) -> ListCell {
    ListCell::Text(Arc::from(s))
}

fn doc(cells: Vec<ListCell>) -> ListDoc {
    let mut d = sample_list("F1");
    d.columns.truncate(1);
    d.rows = cells
        .into_iter()
        .enumerate()
        .map(|(i, c)| domain::ListRow {
            id: Arc::from(format!("R{i}")),
            cells: vec![c],
        })
        .collect();
    d
}

fn vis(d: &ListDoc, sort: Option<(usize, SortDir)>, q: &str) -> Vec<usize> {
    d.visible_rows(sort, q, &names, &|_, _| None)
}

#[test]
fn empty_query_keeps_all_and_trims() {
    let d = sample_list("F1");
    assert_eq!(vis(&d, None, "").len(), d.rows.len());
    assert_eq!(vis(&d, None, "   ").len(), d.rows.len());
}

#[test]
fn filter_text_is_case_insensitive_unicode() {
    let d = doc(vec![text("Ünïcode"), text("plain")]);
    assert_eq!(vis(&d, None, " ÜNÏ "), vec![0]);
}

#[test]
fn filter_number_date_choice_link_people_check() {
    let d = doc(vec![
        ListCell::Number(12.0),
        ListCell::Number(2.5),
        ListCell::Date(Arc::from("2026-03-04")),
        ListCell::Choices(vec![Arc::from("Blocked"), Arc::from("Late")]),
        ListCell::Links(vec![Arc::from("https://example.test/x")]),
        ListCell::People(vec![uid("U1"), uid("U9")]),
        ListCell::Check(true),
        ListCell::Empty,
    ]);
    assert_eq!(vis(&d, None, "12"), vec![0]);
    assert_eq!(vis(&d, None, "2.5"), vec![1]);
    assert_eq!(vis(&d, None, "12.0"), Vec::<usize>::new());
    assert_eq!(vis(&d, None, "2026-03"), vec![2]);
    assert_eq!(vis(&d, None, "block"), vec![3]);
    assert_eq!(vis(&d, None, "example.test"), vec![4]);
    assert_eq!(vis(&d, None, "lovelace"), vec![5]);
    assert_eq!(
        vis(&d, None, "u9"),
        vec![5],
        "unknown person falls back to the id"
    );
    assert_eq!(vis(&d, None, "true"), Vec::<usize>::new());
}

#[test]
fn empties_sort_last_both_ways() {
    let d = doc(vec![
        ListCell::Empty,
        text("b"),
        text("A"),
        ListCell::Empty,
        text("c"),
    ]);
    assert_eq!(vis(&d, Some((0, SortDir::Asc)), ""), vec![2, 1, 4, 0, 3]);
    assert_eq!(vis(&d, Some((0, SortDir::Desc)), ""), vec![4, 1, 2, 0, 3]);
}

#[test]
fn a_short_row_counts_as_empty() {
    let mut d = doc(vec![text("b"), text("a")]);
    d.rows[0].cells.clear();
    assert_eq!(vis(&d, Some((0, SortDir::Asc)), ""), vec![1, 0]);
}

#[test]
fn ties_keep_provider_order_both_ways() {
    let d = doc(vec![text("x"), text("X"), text("a"), text("x")]);
    assert_eq!(vis(&d, Some((0, SortDir::Asc)), ""), vec![2, 0, 1, 3]);
    assert_eq!(vis(&d, Some((0, SortDir::Desc)), ""), vec![0, 1, 3, 2]);
}

#[test]
fn numbers_checks_and_dates_sort_by_value() {
    let d = doc(vec![
        ListCell::Number(10.0),
        ListCell::Number(9.0),
        ListCell::Number(-1.0),
    ]);
    assert_eq!(vis(&d, Some((0, SortDir::Asc)), ""), vec![2, 1, 0]);
    let d = doc(vec![ListCell::Check(true), ListCell::Check(false)]);
    assert_eq!(vis(&d, Some((0, SortDir::Asc)), ""), vec![1, 0]);
    let d = doc(vec![
        ListCell::Date(Arc::from("2026-02-01")),
        ListCell::Date(Arc::from("2025-12-31")),
    ]);
    assert_eq!(vis(&d, Some((0, SortDir::Asc)), ""), vec![1, 0]);
}

#[test]
fn people_sort_by_name() {
    let d = doc(vec![
        ListCell::People(vec![uid("U2")]),
        ListCell::People(vec![uid("U1")]),
    ]);
    assert_eq!(vis(&d, Some((0, SortDir::Asc)), ""), vec![1, 0]);
}

#[test]
fn out_of_range_column_keeps_order() {
    let d = doc(vec![text("b"), text("a")]);
    assert_eq!(vis(&d, Some((5, SortDir::Asc)), ""), vec![0, 1]);
}

#[test]
fn filter_then_sort() {
    let d = doc(vec![text("b1"), text("a2"), text("b0")]);
    assert_eq!(vis(&d, Some((0, SortDir::Asc)), "b"), vec![2, 0]);
}

#[test]
fn display_rules() {
    assert_eq!(ListCell::Number(3.0).display(&names), "3");
    assert_eq!(ListCell::Number(3.25).display(&names), "3.25");
    assert_eq!(ListCell::Check(true).display(&names), "");
    assert_eq!(
        ListCell::People(vec![uid("U1"), uid("U7")]).display(&names),
        "Ada Lovelace, U7"
    );
    assert_eq!(
        ListCell::Choices(vec![Arc::from("a"), Arc::from("b")]).display(&names),
        "a, b"
    );
}

#[test]
fn filter_matches_the_drawn_text_and_the_stored_one() {
    let d = doc(vec![ListCell::Date(Arc::from("2026-11-10")), text("x")]);
    let drawn = |row: usize, _: usize| (row == 0).then(|| Arc::from("Nov 10"));
    let vis = |q: &str| d.visible_rows(None, q, &names, &drawn);
    assert_eq!(vis("nov 1"), vec![0]);
    assert_eq!(vis("2026-11"), vec![0]);
    assert!(vis("tomorrow").is_empty());
}
