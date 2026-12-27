//! Invite requests (protocol 9.60.4): a member asks, an admin decides.

use crate::db::{Connection, OptionalExtension, params};
use protocol::Event;
use serde_json::{Value, json};

use super::clock::new_id;
use super::error::{Result, StoreError};
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};

/// Requests one member may make in a day.
pub const PER_DAY: i64 = 10;
const DAY_US: u64 = 86_400_000_000;
const ADMIN_NOTIFY_CAP: usize = 50;

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

fn row_json(r: &crate::db::Row) -> rusqlite::Result<Value> {
    let channels: String = r.get(4)?;
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "requester": r.get::<_, String>(1)?,
        "email": r.get::<_, String>(2)?,
        "reason": r.get::<_, String>(3)?,
        "channels": serde_json::from_str::<Value>(&channels).unwrap_or(json!([])),
        "state": r.get::<_, String>(5)?,
        "created": u(r.get(6)?),
        "invite_id": r.get::<_, Option<String>>(7)?,
        "note": r.get::<_, Option<String>>(8)?,
    }))
}

const COLS: &str = "id, requester, email, reason, channels_json, state, created, invite_id, note";

fn get(conn: &Connection, ws: &str, id: &str) -> Result<Value> {
    conn.query_row(
        &format!("SELECT {COLS} FROM invite_requests WHERE id = ?1 AND workspace = ?2"),
        params![id, ws],
        row_json,
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound("invite request".into()))
}

fn admins(conn: &Connection, ws: &str) -> Result<Vec<String>> {
    let mut st = conn.prepare(
        "SELECT user FROM memberships WHERE workspace = ?1 AND role IN ('owner', 'admin') LIMIT ?2",
    )?;
    Ok(st
        .query_map(params![ws, ADMIN_NOTIFY_CAP as i64], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

/// How many requests `user` made since `since`.
pub(crate) fn recent(conn: &Connection, user: &str, since: u64) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM invite_requests WHERE requester = ?1 AND created >= ?2",
        params![user, i(since)],
        |r| r.get(0),
    )?)
}

pub(crate) fn create(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    email: &str,
    reason: &str,
    channels: &[String],
) -> Result<Value> {
    let role = ops::require_ws_member(tx.conn, ws, user)?;
    if role == "guest" {
        return Err(StoreError::Forbidden("guests cannot ask to invite".into()));
    }
    if super::admin::policies_in(tx.conn, ws, &role)?.can("invite_workspace") {
        return Err(StoreError::Conflict(
            "you may invite people directly".into(),
        ));
    }
    if reason.chars().count() > 500 || channels.len() > 20 {
        return Err(bad("reason is at most 500 characters, channels at most 20"));
    }
    if recent(tx.conn, user, tx.now.saturating_sub(DAY_US))? >= PER_DAY {
        return Err(StoreError::TooLarge(
            "too many invite requests today".into(),
        ));
    }
    let dup: bool = tx.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM invite_requests WHERE workspace = ?1 AND requester = ?2
           AND email = ?3 AND state = 'pending')",
        params![ws, user, email],
        |r| r.get(0),
    )?;
    if dup {
        return Err(StoreError::Conflict(
            "you already asked for this address".into(),
        ));
    }
    let id = new_id("ir_");
    tx.conn.execute(
        "INSERT INTO invite_requests (id, workspace, requester, email, reason, channels_json, created)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![id, ws, user, email, reason, json!(channels).to_string(), i(tx.now)],
    )?;
    for a in admins(tx.conn, ws)? {
        tx.emit(
            ws,
            None,
            Audience::User(a.clone()),
            "invite_request_added",
            json!({ "id": id, "user": a }),
        )?;
    }
    get(tx.conn, ws, &id)
}

/// The requests of the workspace for an admin with the `admin` scope, their
/// own for everyone else.
pub(crate) fn list(
    conn: &Connection,
    ws: &str,
    user: &str,
    admin: bool,
    state: &str,
) -> Result<Vec<Value>> {
    let role = ops::require_ws_member(conn, ws, user)?;
    if !matches!(state, "pending" | "approved" | "denied" | "all") {
        return Err(bad("state is pending, approved, denied or all"));
    }
    let admin = super::automation::administers(&role, admin);
    let mut st = conn.prepare(&format!(
        "SELECT {COLS} FROM invite_requests WHERE workspace = ?1 AND (?2 = 1 OR requester = ?3)
           AND (?4 = 'all' OR state = ?4) ORDER BY created DESC LIMIT 200"
    ))?;
    let rows = st
        .query_map(params![ws, admin, user, state], row_json)?
        .collect::<std::result::Result<_, _>>()?;
    Ok(rows)
}

/// The pending request `id`, for an admin about to decide it.
pub(crate) fn pending_for_admin(
    conn: &Connection,
    ws: &str,
    actor: &str,
    id: &str,
) -> Result<Value> {
    let role = ops::require_ws_member(conn, ws, actor)?;
    if !matches!(role.as_str(), "owner" | "admin") {
        return Err(StoreError::Forbidden(
            "only admins decide invite requests".into(),
        ));
    }
    let r = get(conn, ws, id)?;
    if r["state"] != "pending" {
        return Err(StoreError::Conflict(
            "the request is already decided".into(),
        ));
    }
    Ok(r)
}

pub(crate) fn decide(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    id: &str,
    approve: bool,
    note: Option<&str>,
    invite_id: Option<&str>,
) -> Result<Value> {
    let r = pending_for_admin(tx.conn, ws, actor, id)?;
    if note.is_some_and(|n| n.chars().count() > 500) {
        return Err(bad("note is at most 500 characters"));
    }
    tx.conn.execute(
        "UPDATE invite_requests SET state = ?2, decided_by = ?3, decided_at = ?4, note = ?5, invite_id = ?6
         WHERE id = ?1",
        params![id, if approve { "approved" } else { "denied" }, actor, i(tx.now), note, invite_id],
    )?;
    let mut who = admins(tx.conn, ws)?;
    if let Some(req) = r["requester"].as_str() {
        who.push(req.to_owned());
    }
    who.sort();
    who.dedup();
    for v in who {
        tx.emit(
            ws,
            None,
            Audience::User(v.clone()),
            "invite_request_decided",
            json!({ "id": id, "user": v }),
        )?;
    }
    let name = if approve {
        "invite_request.approved"
    } else {
        "invite_request.denied"
    };
    let invite: Vec<_> = invite_id.iter().map(|i| ("invite", *i)).collect();
    tx.record_admin(name, actor, Some(ws), ("invite_request", id), &invite)?;
    get(tx.conn, ws, id)
}

pub(crate) fn build(
    conn: &Connection,
    ws: &str,
    viewer: &str,
    kind: &str,
    payload: &Value,
) -> Result<Option<Event>> {
    if payload["user"].as_str() != Some(viewer) {
        return Ok(None);
    }
    let id = payload["id"].as_str().unwrap_or_default();
    Ok(Some(match kind {
        "invite_request_added" => Event::Unknown(json!({ "type": kind, "id": id })),
        _ => {
            let state = get(conn, ws, id)
                .map(|r| r["state"].clone())
                .unwrap_or(Value::Null);
            Event::Unknown(json!({ "type": kind, "id": id, "state": state }))
        }
    }))
}

impl SqliteStorage {
    pub fn create_invite_request(
        &self,
        ws: &str,
        user: &str,
        email: &str,
        reason: &str,
        channels: &[String],
    ) -> Result<Committed<Value>> {
        self.write(|t| create(t, ws, user, email, reason, channels))
    }

    pub fn list_invite_requests(
        &self,
        ws: &str,
        user: &str,
        admin: bool,
        state: &str,
    ) -> Result<Vec<Value>> {
        self.read(|c| list(c, ws, user, admin, state))
    }

    pub fn pending_invite_request(&self, ws: &str, actor: &str, id: &str) -> Result<Value> {
        self.read(|c| pending_for_admin(c, ws, actor, id))
    }

    pub fn decide_invite_request(
        &self,
        ws: &str,
        actor: &str,
        id: &str,
        approve: bool,
        note: Option<&str>,
        invite_id: Option<&str>,
    ) -> Result<Committed<Value>> {
        self.write(|t| decide(t, ws, actor, id, approve, note, invite_id))
    }
}
