//! Reading a Notion page's JSON leniently: a missing field is empty. Shared by
//! the preview card and the panel.

use serde_json::Value;

use crate::api::plain;
use crate::strings;

/// Properties on a card, and in the panel.
pub const CARD_PROPERTIES: usize = 4;
pub const PANEL_PROPERTIES: usize = 30;
const MAX_VALUE_CHARS: usize = 120;

pub(crate) fn s<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

pub(crate) fn or<'a>(text: &'a str, fallback: &'a str) -> &'a str {
    if text.trim().is_empty() {
        fallback
    } else {
        text
    }
}

pub(crate) fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('\u{2026}');
    out
}

fn properties(page: &Value) -> impl Iterator<Item = (&String, &Value)> {
    page.get("properties")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|map| map.iter())
}

/// The text of the title property, empty when the page has none.
pub fn title(page: &Value) -> String {
    properties(page)
        .find(|(_, prop)| s(prop, "type") == "title")
        .map(|(_, prop)| plain(prop.get("title")).trim().to_string())
        .unwrap_or_default()
}

/// The emoji icon, when the page has one; an uploaded or external icon is
/// not drawn.
pub fn icon(page: &Value) -> Option<String> {
    let icon = page.get("icon")?;
    (s(icon, "type") == "emoji")
        .then(|| s(icon, "emoji").to_string())
        .filter(|emoji| !emoji.is_empty())
}

/// Whether the page is a row of a database.
pub fn is_row(page: &Value) -> bool {
    page.pointer("/parent/type").and_then(Value::as_str) == Some("database_id")
}

pub fn edited_by(page: &Value) -> &str {
    page.pointer("/last_edited_by/id")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The icon and the title as one heading line.
pub fn heading(page: &Value) -> String {
    let title = title(page);
    let title = or(&title, &strings::t("no-title")).to_string();
    match icon(page) {
        Some(icon) => format!("{icon} {title}"),
        None => title,
    }
}

fn date(value: &str) -> String {
    if value.len() >= 16 && value.as_bytes().get(10) == Some(&b'T') && value.is_ascii() {
        format!("{} {}", &value[..10], &value[11..16])
    } else {
        value.to_string()
    }
}

fn number(value: &serde_json::Number) -> String {
    match value.as_i64() {
        Some(n) => n.to_string(),
        None => value.as_f64().map(|f| f.to_string()).unwrap_or_default(),
    }
}

fn names(list: Option<&Value>, key: &str) -> Vec<String> {
    list.and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|item| s(item, key).to_string())
        .filter(|name| !name.is_empty())
        .collect()
}

/// The value of a property of a kind a card shows (select, status,
/// multi-select, people, date, checkbox, number), `None` when it is empty.
pub fn chip_value(prop: &Value) -> Option<String> {
    let value = match s(prop, "type") {
        "select" => s(prop.get("select")?, "name").to_string(),
        "status" => s(prop.get("status")?, "name").to_string(),
        "multi_select" => names(prop.get("multi_select"), "name").join(", "),
        "people" => names(prop.get("people"), "name").join(", "),
        "date" => {
            let range = prop.get("date").filter(|d| d.is_object())?;
            let start = date(s(range, "start"));
            match s(range, "end") {
                "" => start,
                end => format!("{start} \u{2192} {}", date(end)),
            }
        }
        "checkbox" => strings::yes_no(prop.get("checkbox")?.as_bool()?),
        "number" => number(prop.get("number")?.as_number()?),
        _ => return None,
    };
    (!value.is_empty()).then(|| clip(&value, MAX_VALUE_CHARS))
}

/// [`chip_value`] and the text-like kinds the panel adds.
pub fn panel_value(prop: &Value) -> Option<String> {
    if let Some(value) = chip_value(prop) {
        return Some(value);
    }
    let value = match s(prop, "type") {
        "rich_text" => plain(prop.get("rich_text")),
        "url" | "email" | "phone_number" | "created_time" | "last_edited_time" => {
            let kind = s(prop, "type");
            prop.get(kind)?.as_str()?.to_string()
        }
        _ => return None,
    };
    let value = value.trim();
    (!value.is_empty()).then(|| clip(value, MAX_VALUE_CHARS))
}

/// How early a property kind comes on a card: the kinds that say most about a
/// row first.
fn rank(kind: &str) -> u8 {
    match kind {
        "status" => 0,
        "select" => 1,
        "people" => 2,
        "date" => 3,
        _ => 4,
    }
}

/// Up to `max` `(name, value)` pairs for the properties `value` reads: status,
/// select, people and date first, then the others, each group in alphabetical
/// order of the property names. The title is left out.
pub fn properties_with(
    page: &Value,
    max: usize,
    value: fn(&Value) -> Option<String>,
) -> Vec<(String, String)> {
    let mut found: Vec<(u8, String, String)> = properties(page)
        .filter(|(_, prop)| s(prop, "type") != "title")
        .filter_map(|(name, prop)| Some((rank(s(prop, "type")), name.clone(), value(prop)?)))
        .collect();
    // Stable: equal names keep Notion's order.
    found.sort_by_cached_key(|(rank, name, _)| (*rank, name.to_lowercase()));
    found
        .into_iter()
        .take(max)
        .map(|(_, name, value)| (name, value))
        .collect()
}
