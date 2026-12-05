//! Hooks and frames of calls, drafts, sidebar and
//! the notification preferences. The core write paths call the two cleanup
//! hooks; the frame builder hands unknown event kinds here.

use crate::store::db::Connection;
use parla_protocol::Event;

use super::error::Result;
use super::ops::Tx;
use super::types::EventRow;
use super::{calls, documents, drafts, sidebar};

/// The frame of an event kind owned by this module, or `None`.
pub(crate) fn build(
    conn: &Connection,
    ws: &str,
    viewer: &str,
    row: &EventRow,
) -> Result<Option<Event>> {
    match row.kind.as_str() {
        "call_started"
        | "call_updated"
        | "call_ended"
        | "call_ring"
        | "call_ring_cancelled"
        | "call_participant_removed"
        | "call_guest_waiting"
        | "call_guest_admitted"
        | "call_guest_left" => calls::build(conn, &row.kind, &row.payload),
        "draft_changed" => drafts::build(
            conn,
            viewer,
            row.payload["conversation"].as_str().unwrap_or_default(),
            row.payload["thread_root"].as_u64(),
        ),
        "document_updated" | "document_removed" | "document_comment" | "document_ops" => {
            documents::build(conn, ws, viewer, row)
        }
        "integration_request_added" | "integration_request_decided" => {
            super::integration_requests::build(conn, ws, viewer, &row.kind, &row.payload)
        }
        "invite_request_added" | "invite_request_decided" => {
            super::invite_requests::build(conn, ws, viewer, &row.kind, &row.payload)
        }
        "activity_added" | "activity_read" | "saved_due" => {
            super::activity::build(conn, ws, viewer, &row.kind, &row.payload)
        }
        "notification_settings_changed" => Ok(if row.payload["user"].as_str() == Some(viewer) {
            Some(Event::Unknown(
                serde_json::json!({ "type": "notification_settings_changed", "settings": super::notify_settings::load(conn, ws, viewer)? }),
            ))
        } else {
            None
        }),
        // The member's own event: an app that acted for them lost its access.
        "app_grant_revoked" => Ok(if row.payload["user"].as_str() == Some(viewer) {
            Some(Event::Unknown(serde_json::json!({
                "type": "app_grant_revoked",
                "id": row.payload["id"], "client": row.payload["client"],
                "user": row.payload["user"], "by": row.payload["by"],
            })))
        } else {
            None
        }),
        "preferences_changed" => Ok(if row.payload["user"].as_str() == Some(viewer) {
            Some(Event::Unknown(
                serde_json::json!({ "type": "preferences_changed", "preferences": super::user_prefs::load(conn, viewer)? }),
            ))
        } else {
            None
        }),
        "shortcuts_changed" => Ok(Some(Event::Unknown(
            serde_json::json!({ "type": "shortcuts_changed" }),
        ))),
        "workflow_changed" => Ok(Some(Event::Unknown(
            serde_json::json!({ "type": "workflow_changed", "workflow": row.payload["workflow"] }),
        ))),
        "member_joined" => Ok(None),
        "list_updated" | "list_removed" | "list_row_comment" => {
            super::lists::build(conn, ws, viewer, row)
        }
        "templates_changed" => Ok(Some(Event::Unknown(
            serde_json::json!({ "type": "templates_changed" }),
        ))),
        "commands_changed" => Ok(Some(Event::Unknown(
            serde_json::json!({ "type": "commands_changed" }),
        ))),
        "subscription_disabled" => Ok(Some(Event::Unknown(serde_json::json!({
            "type": "subscription_disabled",
            "subscription": row.payload["subscription"],
            "bot": row.payload["bot"],
            "reason": row.payload["reason"],
        })))),
        "stars_changed"
        | "sections_changed"
        | "sidebar_prefs_changed"
        | "keywords_changed"
        | "email_prefs_changed" => sidebar::build(conn, ws, viewer, &row.kind),
        _ => Ok(None),
    }
}

/// `user` left or was removed from `conv`.
pub(crate) fn on_member_dropped(tx: &mut Tx, ws: &str, conv: &str, user: &str) -> Result<()> {
    calls::on_member_dropped(tx, conv, user)?;
    drafts::on_member_dropped(tx, ws, conv, user)?;
    documents::on_member_dropped(tx, ws, conv, user)?;
    super::lists::on_member_dropped(tx, ws, conv, user)?;
    sidebar::on_member_dropped(tx, ws, conv, user)
}

/// `conv` is about to be deleted.
pub(crate) fn on_conversation_deleting(tx: &mut Tx, ws: &str, conv: &str) -> Result<()> {
    calls::on_conversation_deleting(tx, conv)?;
    drafts::on_conversation_deleting(tx, ws, conv)?;
    documents::on_conversation_deleting(tx, ws, conv)?;
    super::lists::on_conversation_deleting(tx, ws, conv)?;
    sidebar::on_conversation_deleting(tx, ws, conv)
}
