//! Later items with a due date: the reminders Slack's web client keeps. The web client sends no
//! `reminders.*` call; a reminder is a saved item (`saved.*`) with `item_type=reminder`, and a
//! message with a due date is a saved message. Params follow the captures in
//! `tests/fixtures/reminders-web` and `later-web` (see `docs/providers/slack/web-client/saved.md`).
//! `saved.update` with a snooze date and `saved.delete` were not captured.

use serde::Deserialize;
use serde_json::Value;

use crate::{ApiError, Priority, WebClient, method};

/// The `_x_*` params every call of the web client carries after its own.
const TAIL: [(&str, &str); 3] = [
    ("_x_mode", "online"),
    ("_x_app_name", "client"),
    ("_x_sonic", "true"),
];

/// One item of the Later list. Dates are Unix seconds, `0` when unset.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaterItem {
    /// `message` or `reminder`.
    pub item_type: String,
    /// The channel id (messages) or the `Sa...` item id (reminders).
    pub item_id: String,
    /// The message timestamp; empty for a reminder.
    pub ts: String,
    /// The reminder text, flattened from its rich text; empty for a message.
    pub description: String,
    pub state: String,
    pub todo_state: String,
    pub date_created: i64,
    pub date_due: i64,
    pub date_completed: i64,
    pub date_snoozed_until: i64,
    pub is_archived: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaterPage {
    pub items: Vec<LaterItem>,
    pub next: Option<String>,
}

/// What an update or delete addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaterTarget<'a> {
    Reminder { id: &'a str },
    Message { channel: &'a str, ts: &'a str },
}

impl<'a> LaterTarget<'a> {
    fn params(self) -> Vec<(&'static str, &'a str)> {
        match self {
            Self::Reminder { id } => vec![("item_type", "reminder"), ("item_id", id)],
            Self::Message { channel, ts } => {
                vec![("item_type", "message"), ("item_id", channel), ("ts", ts)]
            }
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Wire {
    item_type: String,
    item_id: String,
    ts: String,
    description: Value,
    state: String,
    todo_state: String,
    date_created: i64,
    date_due: i64,
    date_completed: i64,
    date_snoozed_until: i64,
    is_archived: bool,
}

impl From<Wire> for LaterItem {
    fn from(w: Wire) -> Self {
        let mut description = String::new();
        flatten(&w.description, &mut description);
        Self {
            item_type: w.item_type,
            item_id: w.item_id,
            ts: w.ts,
            description,
            state: w.state,
            todo_state: w.todo_state,
            date_created: w.date_created,
            date_due: w.date_due,
            date_completed: w.date_completed,
            date_snoozed_until: w.date_snoozed_until,
            is_archived: w.is_archived,
        }
    }
}

/// Appends the text of rich text blocks: `text` and `link` elements, a newline between
/// top-level sections.
fn flatten(v: &Value, out: &mut String) {
    match v {
        Value::Array(a) => {
            for (i, e) in a.iter().enumerate() {
                if i > 0 && e.get("type").and_then(Value::as_str) == Some("rich_text_section") {
                    out.push('\n');
                }
                flatten(e, out);
            }
        }
        Value::Object(o) => match o.get("type").and_then(Value::as_str) {
            Some("text") => out.push_str(o.get("text").and_then(Value::as_str).unwrap_or("")),
            Some("link") => out.push_str(
                o.get("text")
                    .or_else(|| o.get("url"))
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            ),
            _ => {
                if let Some(e) = o.get("elements") {
                    flatten(e, out);
                }
            }
        },
        _ => {}
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Listed {
    saved_items: Vec<Wire>,
    response_metadata: Option<crate::ResponseMetadata>,
}

#[derive(Deserialize, Default)]
struct Single {
    item: Option<Wire>,
}

fn one(method: crate::Method, r: Single) -> Result<LaterItem, ApiError> {
    r.item.map(LaterItem::from).ok_or_else(|| ApiError::Slack {
        method: method.name,
        error: "no_item_in_response".into(),
        needed: None,
    })
}

impl WebClient {
    /// One page of `saved.list` with the completed items, as the Later view asks it; `next`
    /// is `None` on the last page. Tombstones are requested and left to the caller to skip.
    pub async fn later_list(&self, cursor: Option<&str>) -> Result<LaterPage, ApiError> {
        let mut params = vec![
            ("limit", "50"),
            ("filter", "todo_with_completed"),
            ("include_tombstones", "true"),
        ];
        if let Some(c) = cursor {
            params.push(("cursor", c));
        }
        params.push(("_x_reason", "saved-api/savedList"));
        params.extend(TAIL);
        let r: Listed = self
            .call(method::SAVED_LIST, &params, Priority::Visible)
            .await?;
        Ok(LaterPage {
            items: r.saved_items.into_iter().map(LaterItem::from).collect(),
            next: r
                .response_metadata
                .and_then(|m| m.next_cursor)
                .filter(|c| !c.is_empty()),
        })
    }

    /// `saved.add` of a reminder. `client_id` is a fresh uuid. Never resent after a timeout
    /// or 5xx (it may have been stored); only a 429 is retried.
    pub async fn later_add_reminder(
        &self,
        text: &str,
        due: i64,
        client_id: &str,
    ) -> Result<LaterItem, ApiError> {
        let due = due.to_string();
        let mut params = vec![
            ("item_type", "reminder"),
            ("description", text),
            ("client_id", client_id),
            ("date_due", due.as_str()),
            ("_x_reason", "saved-api/saveReminder"),
        ];
        params.extend(TAIL);
        let r: Single = self
            .call_write(method::SAVED_ADD, &params, Priority::User)
            .await?;
        one(method::SAVED_ADD, r)
    }

    /// `saved.add` of a message with a due date. A message that is saved already answers a
    /// Slack error; the caller then sets the date with [`Self::later_set_due`].
    pub async fn later_add_message(
        &self,
        channel: &str,
        ts: &str,
        due: i64,
    ) -> Result<LaterItem, ApiError> {
        let due = due.to_string();
        let mut params = vec![
            ("item_type", "message"),
            ("item_id", channel),
            ("ts", ts),
            ("date_due", due.as_str()),
            ("todo_state", "to_do"),
            ("_x_reason", "saved-api/saveMessage"),
        ];
        params.extend(TAIL);
        let r: Single = self
            .call_write(method::SAVED_ADD, &params, Priority::User)
            .await?;
        one(method::SAVED_ADD, r)
    }

    /// `saved.update` to the open state with `due` (`0` drops the date, keeping the item).
    /// Used to set, snooze and clear a due date.
    pub async fn later_set_due(
        &self,
        target: LaterTarget<'_>,
        due: i64,
    ) -> Result<LaterItem, ApiError> {
        let due = due.to_string();
        let mut params = target.params();
        params.extend([
            ("date_due", due.as_str()),
            ("mark", "uncompleted"),
            ("todo_state", "to_do"),
            ("_x_reason", "manually_mark_uncompleted"),
        ]);
        params.extend(TAIL);
        self.later_update(&params).await
    }

    /// `saved.update` marking the item completed (its due date goes to `0`).
    pub async fn later_complete(&self, target: LaterTarget<'_>) -> Result<LaterItem, ApiError> {
        let mut params = target.params();
        // The web client sends a reminder's date last, a message's before the marks.
        match target {
            LaterTarget::Reminder { .. } => params.extend([
                ("mark", "completed"),
                ("todo_state", "completed"),
                ("date_due", "0"),
            ]),
            LaterTarget::Message { .. } => params.extend([
                ("date_due", "0"),
                ("mark", "completed"),
                ("todo_state", "completed"),
            ]),
        }
        params.push(("_x_reason", "manually_mark_completed"));
        params.extend(TAIL);
        self.later_update(&params).await
    }

    /// `saved.delete` (not captured: item type, id and, for a message, the timestamp).
    pub async fn later_delete(&self, target: LaterTarget<'_>) -> Result<(), ApiError> {
        let mut params = target.params();
        params.extend(TAIL);
        self.call_ok(
            method::SAVED_DELETE,
            &params,
            Priority::User,
            crate::client::Retry::Write,
        )
        .await
    }

    async fn later_update(&self, params: &[(&str, &str)]) -> Result<LaterItem, ApiError> {
        let r: Single = self
            .call_write(method::SAVED_UPDATE, params, Priority::User)
            .await?;
        one(method::SAVED_UPDATE, r)
    }
}
