//! Saved items (`saved.*`, the "Later" list), after the 2026-12-13 web-client capture
//! (docs/providers/slack/web-client/saved.md).

use serde::Deserialize;

use crate::client::Retry;
use crate::{ApiError, Priority, WebClient, method};

/// One saved message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedRaw {
    pub channel: String,
    pub ts: String,
    /// Unix seconds.
    pub saved_at: i64,
    /// Unix seconds; `None` without a reminder (the server sends `0` or `null`).
    pub due: Option<i64>,
    pub done: bool,
    /// Moved to the archive (`is_archived`).
    pub archived: bool,
}

/// An edit to a saved message; `None` leaves a field out of the request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SavedUpdate {
    pub done: Option<bool>,
    /// Unix seconds; `0` clears the due date.
    pub due: Option<i64>,
    pub archived: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavedPage {
    pub items: Vec<SavedRaw>,
    pub next: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Wire {
    item_type: String,
    item_id: String,
    ts: String,
    date_created: i64,
    date_due: Option<i64>,
    state: String,
    todo_state: String,
    is_archived: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Listed {
    saved_items: Vec<Wire>,
    response_metadata: Option<crate::ResponseMetadata>,
}

impl WebClient {
    /// One page of `saved.list` for a `filter` (`todo_with_completed`, the Later view, or
    /// `saved_with_archived`); `next` is `None` on the last page.
    pub async fn saved_list(
        &self,
        filter: &str,
        cursor: Option<&str>,
    ) -> Result<SavedPage, ApiError> {
        // No `include_tombstones`: a tombstoned item would list as an unresolved row.
        let mut params = vec![("filter", filter), ("limit", "50")];
        if let Some(c) = cursor {
            params.push(("cursor", c));
        }
        let r: Listed = self
            .call(method::SAVED_LIST, &params, Priority::Visible)
            .await?;
        Ok(SavedPage {
            items: r
                .saved_items
                .into_iter()
                .filter(|w| w.item_type == "message" && !w.item_id.is_empty() && !w.ts.is_empty())
                .map(|w| SavedRaw {
                    channel: w.item_id,
                    ts: w.ts,
                    saved_at: w.date_created,
                    due: w.date_due.filter(|d| *d > 0),
                    done: w.state == "completed" || w.todo_state == "completed",
                    archived: w.is_archived,
                })
                .collect(),
            next: r
                .response_metadata
                .and_then(|m| m.next_cursor)
                .filter(|c| !c.is_empty()),
        })
    }

    pub async fn saved_add(&self, channel: &str, ts: &str) -> Result<(), ApiError> {
        self.saved_write(method::SAVED_ADD, channel, ts).await
    }

    pub async fn saved_remove(&self, channel: &str, ts: &str) -> Result<(), ApiError> {
        self.saved_write(method::SAVED_DELETE, channel, ts).await
    }

    /// Mark a saved message done or open and set or clear its due date (`saved.update`).
    /// Archiving was not captured, so an archive-only change is refused unsent.
    pub async fn saved_update(
        &self,
        channel: &str,
        ts: &str,
        update: SavedUpdate,
    ) -> Result<(), ApiError> {
        // PAR-076: archive param pending capture; `update.archived` is not sent.
        if update.archived.is_some() && update.done.is_none() && update.due.is_none() {
            return Err(ApiError::Config(
                "archiving a saved item is not captured yet".into(),
            ));
        }
        // The two full transitions the web client sends are the `later_*` calls, so the wire
        // shape lives in one place (later.rs). A due-only edit or a reopen without a date has no
        // captured twin and is built below.
        let target = crate::later::LaterTarget::Message { channel, ts };
        match (update.done, update.due) {
            (Some(true), _) => return self.later_complete(target).await.map(|_| ()),
            (Some(false), Some(d)) => {
                return self.later_set_due(target, d.max(0)).await.map(|_| ());
            }
            _ => {}
        }
        let due = update.due.map(|d| d.max(0).to_string());
        let mut params: Vec<(&str, &str)> =
            vec![("item_type", "message"), ("item_id", channel), ("ts", ts)];
        if let Some(d) = due.as_deref() {
            params.push(("date_due", d));
        }
        match update.done {
            Some(true) => params.extend([("mark", "completed"), ("todo_state", "completed")]),
            Some(false) => params.extend([("mark", "uncompleted"), ("todo_state", "to_do")]),
            None => {}
        }
        self.call_ok(method::SAVED_UPDATE, &params, Priority::User, Retry::Write)
            .await
    }

    async fn saved_write(&self, m: crate::Method, channel: &str, ts: &str) -> Result<(), ApiError> {
        self.call_ok(
            m,
            &[("item_type", "message"), ("item_id", channel), ("ts", ts)],
            Priority::User,
            Retry::Write,
        )
        .await
    }
}
