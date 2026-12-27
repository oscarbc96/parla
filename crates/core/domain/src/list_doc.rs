//! A list document: a table of typed columns and rows, read-only. The
//! provider resolves option labels; the view sorts and filters with
//! [`ListDoc::visible_rows`].

use std::cmp::Ordering;
use std::sync::Arc;

use crate::{ConversationId, FileId, UserId};

/// The most rows a list read returns; more set [`ListDoc::truncated`].
pub const MAX_LIST_ROWS: usize = 5000;

/// A list document (a table of typed columns and rows), read-only.
#[derive(Clone, Debug, PartialEq)]
pub struct ListDoc {
    pub id: FileId,
    pub title: Arc<str>,
    pub columns: Vec<ListColumn>,
    pub rows: Vec<ListRow>,
    /// The channels the list is shared in, when the provider says.
    pub channels: Vec<ConversationId>,
    /// Link to it in the provider's own client.
    pub web_url: Option<Arc<str>>,
    /// More rows existed than `MAX_LIST_ROWS`; only the first are here.
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListColumn {
    pub id: Arc<str>,
    pub name: Arc<str>,
    pub kind: ColumnKind,
    pub role: ColumnRole,
    /// The colours the provider gives choice options, by option label;
    /// options without one are not listed.
    pub tones: Vec<(Arc<str>, ChoiceTone)>,
}

/// What a column means beyond its type.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColumnRole {
    #[default]
    Plain,
    /// A due date: one in the past is overdue while the row is not done.
    Due,
    /// A check box that says the row is done.
    Done,
}

/// The colour of a choice option, in theme terms.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChoiceTone {
    #[default]
    Neutral,
    Success,
    Warning,
    Danger,
    Info,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnKind {
    Text,
    Number,
    Checkbox,
    Date,
    People,
    Choice,
    Link,
    Other,
}

/// One row; `cells[i]` belongs to `columns[i]`, a shorter vec means `Empty`.
#[derive(Clone, Debug, PartialEq)]
pub struct ListRow {
    pub id: Arc<str>,
    pub cells: Vec<ListCell>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ListCell {
    Empty,
    Text(Arc<str>),
    Number(f64),
    Check(bool),
    /// ISO "YYYY-MM-DD".
    Date(Arc<str>),
    People(Vec<UserId>),
    /// Option labels, already resolved by the provider.
    Choices(Vec<Arc<str>>),
    Links(Vec<Arc<str>>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortDir {
    Asc,
    Desc,
}

fn number_text(n: f64) -> String {
    if n.is_finite() && n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

impl ListCell {
    /// The cell as plain text: integers without ".0", lists joined with ", ",
    /// a checkbox as "" (the view draws it).
    pub fn display(&self, name: &dyn Fn(&UserId) -> Option<Arc<str>>) -> String {
        match self {
            ListCell::Empty | ListCell::Check(_) => String::new(),
            ListCell::Text(s) | ListCell::Date(s) => s.to_string(),
            ListCell::Number(n) => number_text(*n),
            ListCell::People(p) => p
                .iter()
                .map(|u| name(u).unwrap_or_else(|| u.0.clone()).to_string())
                .collect::<Vec<_>>()
                .join(", "),
            ListCell::Choices(v) | ListCell::Links(v) => {
                v.iter().map(|s| s.as_ref()).collect::<Vec<_>>().join(", ")
            }
        }
    }
}

/// A cell with its lowercase display text, computed once per sort.
struct SortKey<'a> {
    cell: &'a ListCell,
    text: String,
}

impl SortKey<'_> {
    fn compare(&self, other: &SortKey<'_>) -> Ordering {
        match (self.cell, other.cell) {
            (ListCell::Number(a), ListCell::Number(b)) => a.total_cmp(b),
            (ListCell::Check(a), ListCell::Check(b)) => a.cmp(b),
            (ListCell::Date(a), ListCell::Date(b)) => a.cmp(b),
            _ => self.text.cmp(&other.text),
        }
    }
}

impl ListDoc {
    /// Row indices to show: filtered by `query` (case-insensitive substring of
    /// any cell's text, stored or as `drawn(row, column)` shows it) and stably sorted by `sort` (column index, direction).
    /// Empty cells sort last in both directions; no sort keeps provider order.
    pub fn visible_rows(
        &self,
        sort: Option<(usize, SortDir)>,
        query: &str,
        name: &dyn Fn(&UserId) -> Option<Arc<str>>,
        drawn: &dyn Fn(usize, usize) -> Option<Arc<str>>,
    ) -> Vec<usize> {
        let q = query.trim().to_lowercase();
        let mut out: Vec<usize> = (0..self.rows.len())
            .filter(|&i| {
                q.is_empty()
                    || self.rows[i].cells.iter().enumerate().any(|(col, c)| {
                        !matches!(c, ListCell::Check(_) | ListCell::Empty)
                            && (c.display(name).to_lowercase().contains(&q)
                                || drawn(i, col).is_some_and(|t| t.to_lowercase().contains(&q)))
                    })
            })
            .collect();
        if let Some((col, dir)) = sort
            && col < self.columns.len()
        {
            let empty = ListCell::Empty;
            let mut keyed: Vec<(usize, SortKey<'_>)> = out
                .iter()
                .map(|&i| {
                    let cell = self.rows[i].cells.get(col).unwrap_or(&empty);
                    let text = match cell {
                        ListCell::Empty => String::new(),
                        c => c.display(name).to_lowercase(),
                    };
                    (i, SortKey { cell, text })
                })
                .collect();
            keyed.sort_by(|(_, ka), (_, kb)| {
                match (
                    matches!(ka.cell, ListCell::Empty),
                    matches!(kb.cell, ListCell::Empty),
                ) {
                    (true, true) => Ordering::Equal,
                    (true, false) => Ordering::Greater,
                    (false, true) => Ordering::Less,
                    (false, false) => {
                        let o = ka.compare(kb);
                        if dir == SortDir::Desc { o.reverse() } else { o }
                    }
                }
            });
            out = keyed.into_iter().map(|(i, _)| i).collect();
        }
        out
    }
}
