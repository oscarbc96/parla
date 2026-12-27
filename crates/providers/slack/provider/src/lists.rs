//! Slack lists into a neutral `ListDoc` (docs/providers/slack/web-client/lists.md).

use std::collections::HashMap;
use std::sync::Arc;

use domain::{
    ChoiceTone, ColumnKind, ColumnRole, ConversationId, FileId, ListCell, ListColumn, ListDoc,
    ListRow, UserId,
};
use serde_json::Value;
use slack_api::{ListColumnDef, ListField, ListInfo, ListRecord, ListView};

/// The neutral column kind of a Slack column type.
fn column_kind(kind: &str) -> ColumnKind {
    match kind {
        "text" | "name" | "email" | "phone" => ColumnKind::Text,
        "todo_completed" | "checkbox" => ColumnKind::Checkbox,
        "user" | "todo_assignee" | "created_by" | "last_edited_by" => ColumnKind::People,
        "date" | "todo_due_date" | "created_time" | "last_edited_time" => ColumnKind::Date,
        "select" => ColumnKind::Choice,
        "number" | "rating" => ColumnKind::Number,
        "link" => ColumnKind::Link,
        _ => ColumnKind::Other,
    }
}

/// What a Slack column means beyond its type.
fn column_role(kind: &str) -> ColumnRole {
    match kind {
        "todo_due_date" => ColumnRole::Due,
        "todo_completed" => ColumnRole::Done,
        _ => ColumnRole::Plain,
    }
}

/// The tone of a Slack choice colour; colours the theme has no token for
/// stay neutral.
fn tone(color: &str) -> ChoiceTone {
    match color {
        "green" => ChoiceTone::Success,
        "yellow" | "orange" => ChoiceTone::Warning,
        "red" => ChoiceTone::Danger,
        "blue" => ChoiceTone::Info,
        _ => ChoiceTone::Neutral,
    }
}

fn tones(def: &ListColumnDef) -> Vec<(Arc<str>, ChoiceTone)> {
    def.options
        .choices
        .iter()
        .map(|c| (c.label.as_str().into(), tone(&c.color)))
        .filter(|(_, t)| *t != ChoiceTone::Neutral)
        .collect()
}

/// The columns to show, in order: those the all-items view shows, else the
/// default view's, else the whole schema.
fn visible_columns(info: &ListInfo) -> Vec<&ListColumnDef> {
    let view: Option<&ListView> = info
        .views
        .iter()
        .find(|v| v.is_all_items_view)
        .or_else(|| {
            (!info.default_view.is_empty())
                .then(|| info.views.iter().find(|v| v.id == info.default_view))
                .flatten()
        })
        .filter(|v| !v.columns.is_empty());
    let Some(view) = view else {
        return info.schema.iter().collect();
    };
    let mut cols: Vec<_> = view.columns.iter().filter(|c| c.visible).collect();
    // Positions are digit strings; a missing or odd one keeps the view's order.
    cols.sort_by_key(|c| c.position.parse::<u128>().unwrap_or(u128::MAX));
    cols.into_iter()
        .filter_map(|c| {
            info.schema.iter().find(|d| d.id == c.id).or_else(|| {
                info.schema
                    .iter()
                    .find(|d| !c.key.is_empty() && d.key == c.key)
            })
        })
        .collect()
}

/// Days since 1970-01-01 to a proleptic Gregorian (year, month, day).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// "YYYY-MM-DD" (UTC) for epoch seconds; `None` for a negative or absurd value.
fn utc_date(secs: f64) -> Option<Arc<str>> {
    if !(0.0..=1e12).contains(&secs) {
        return None;
    }
    let (y, m, d) = civil_from_days((secs as i64).div_euclid(86_400));
    Some(format!("{y:04}-{m:02}-{d:02}").into())
}

/// The plain text of rich text blocks: every `text` leaf (and link text) in order.
fn flatten_rich_text(blocks: &[Value]) -> String {
    fn walk(v: &Value, out: &mut String) {
        match v {
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            Value::Object(o) => match o.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(t) = o.get("text").and_then(Value::as_str) {
                        out.push_str(t);
                    }
                }
                Some("link") => {
                    let t = o
                        .get("text")
                        .and_then(Value::as_str)
                        .or_else(|| o.get("url").and_then(Value::as_str));
                    out.push_str(t.unwrap_or_default());
                }
                Some(
                    "rich_text_section"
                    | "rich_text_list"
                    | "rich_text_quote"
                    | "rich_text_preformatted",
                ) => {
                    // Sections are joined with a newline; the cell shows one line.
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    if let Some(e) = o.get("elements") {
                        walk(e, out);
                    }
                }
                _ => {
                    if let Some(e) = o.get("elements") {
                        walk(e, out);
                    }
                }
            },
            _ => {}
        }
    }
    let mut out = String::new();
    walk(&Value::Array(blocks.to_vec()), &mut out);
    out
}

fn text_of(f: &ListField) -> Option<Arc<str>> {
    let t = match f.text.as_deref() {
        Some(t) => t.to_string(),
        None => flatten_rich_text(&f.rich_text),
    };
    (!t.is_empty()).then(|| t.into())
}

fn joined(v: &[String]) -> ListCell {
    let v: Vec<&str> = v
        .iter()
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .collect();
    if v.is_empty() {
        ListCell::Empty
    } else {
        ListCell::Text(v.join(", ").into())
    }
}

fn cell(def: &ListColumnDef, f: &ListField) -> ListCell {
    match def.kind.as_str() {
        "text" | "name" => text_of(f).map_or(ListCell::Empty, ListCell::Text),
        "todo_completed" | "checkbox" => ListCell::Check(f.checkbox.unwrap_or(false)),
        "user" | "todo_assignee" | "created_by" | "last_edited_by" => {
            if f.user.is_empty() {
                ListCell::Empty
            } else {
                ListCell::People(f.user.iter().map(|u| UserId(u.as_str().into())).collect())
            }
        }
        "date" | "todo_due_date" => f
            .date
            .first()
            .filter(|d| !d.is_empty())
            .map_or(ListCell::Empty, |d| ListCell::Date(d.as_str().into())),
        "created_time" | "last_edited_time" => f
            .timestamp
            .first()
            .and_then(|t| utc_date(*t))
            .map_or(ListCell::Empty, ListCell::Date),
        "select" => {
            if f.select.is_empty() {
                return ListCell::Empty;
            }
            ListCell::Choices(
                f.select
                    .iter()
                    .map(|v| {
                        def.options
                            .choices
                            .iter()
                            .find(|c| &c.value == v)
                            .map_or(v.as_str(), |c| c.label.as_str())
                            .into()
                    })
                    .collect(),
            )
        }
        "number" => f
            .number
            .first()
            .map_or(ListCell::Empty, |n| ListCell::Number(*n)),
        "rating" => f
            .rating
            .first()
            .map_or(ListCell::Empty, |n| ListCell::Number(*n)),
        "link" => {
            let urls: Vec<Arc<str>> = f
                .link
                .iter()
                .filter(|l| !l.original_url.is_empty())
                .map(|l| l.original_url.as_str().into())
                .collect();
            if urls.is_empty() {
                ListCell::Empty
            } else {
                ListCell::Links(urls)
            }
        }
        "email" => joined(&f.email),
        "phone" => joined(&f.phone),
        // Channel columns (`channel`) stay `ColumnKind::Other` and show nothing
        // (the field carries channel ids only; there is no neutral cell for a
        // channel reference yet). Unknown types show their text, if any.
        _ => text_of(f).map_or(ListCell::Empty, ListCell::Text),
    }
}

/// What a column shows when the record has no field for it: an unchecked box
/// for checkbox columns (Slack omits the field), nothing otherwise.
fn missing_cell(def: &ListColumnDef) -> ListCell {
    match column_kind(&def.kind) {
        ColumnKind::Checkbox => ListCell::Check(false),
        _ => ListCell::Empty,
    }
}

fn row(cols: &[&ListColumnDef], r: &ListRecord) -> ListRow {
    let by_col: HashMap<&str, &ListField> = r
        .fields
        .iter()
        .filter(|f| !f.column_id.is_empty())
        .map(|f| (f.column_id.as_str(), f))
        .collect();
    let by_key: HashMap<&str, &ListField> = r
        .fields
        .iter()
        .filter(|f| !f.key.is_empty())
        .map(|f| (f.key.as_str(), f))
        .collect();
    let cells = cols
        .iter()
        .map(|d| {
            by_col
                .get(d.id.as_str())
                .or_else(|| by_key.get(d.key.as_str()))
                .map_or_else(|| missing_cell(d), |f| cell(d, f))
        })
        .collect();
    ListRow {
        id: r.id.as_str().into(),
        cells,
    }
}

/// Builds the neutral document from `files.info` and the records.
pub(crate) fn map_list(
    id: &FileId,
    info: &ListInfo,
    records: &[ListRecord],
    truncated: bool,
) -> ListDoc {
    let cols = visible_columns(info);
    ListDoc {
        id: id.clone(),
        title: info
            .title
            .as_deref()
            .filter(|t| !t.is_empty())
            .map_or_else(|| Arc::from(""), Arc::from),
        columns: cols
            .iter()
            .map(|d| ListColumn {
                id: d.id.as_str().into(),
                name: d.name.as_str().into(),
                kind: column_kind(&d.kind),
                role: column_role(&d.kind),
                tones: tones(d),
            })
            .collect(),
        rows: records.iter().map(|r| row(&cols, r)).collect(),
        channels: info
            .channels
            .iter()
            .map(|c| ConversationId(c.as_str().into()))
            .collect(),
        web_url: info.permalink.as_deref().map(Arc::from),
        truncated,
    }
}
