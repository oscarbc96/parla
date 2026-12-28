//! App approval requests: when installing integrations is for admins only, a
//! member asks for an app with a reason and an admin decides. Approving
//! installs the integration for the requester with the requested scopes or
//! fewer; the requester then finishes through the app's consent page. When the
//! requester was deactivated or left meanwhile, approving installs nothing: it
//! closes the request as denied, with the reason as its note.

use crate::auth::pat;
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
const REASON_MAX: usize = 500;

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

fn row_json(r: &crate::db::Row) -> rusqlite::Result<Value> {
    let scopes: String = r.get(4)?;
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "requester": r.get::<_, String>(1)?,
        "client": r.get::<_, String>(2)?,
        "reason": r.get::<_, String>(3)?,
        "scopes": scopes.split_whitespace().collect::<Vec<_>>(),
        "state": r.get::<_, String>(5)?,
        "created": u(r.get(6)?),
        "installation": r.get::<_, Option<String>>(7)?,
        "note": r.get::<_, Option<String>>(8)?,
        "client_name": r.get::<_, Option<String>>(9)?,
    }))
}

const SELECT: &str = "SELECT r.id, r.requester, r.client, r.reason, r.scopes, r.state, r.created,
        r.installation, r.note, c.name
    FROM integration_requests r LEFT JOIN integration_clients c ON c.id = r.client";

fn get(conn: &Connection, ws: &str, id: &str) -> Result<Value> {
    conn.query_row(
        &format!("{SELECT} WHERE r.id = ?1 AND r.workspace = ?2"),
        params![id, ws],
        row_json,
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound("integration request".into()))
}

fn admins(conn: &Connection, ws: &str) -> Result<Vec<String>> {
    let mut st = conn.prepare(
        "SELECT user FROM memberships WHERE workspace = ?1 AND role IN ('owner', 'admin') LIMIT ?2",
    )?;
    Ok(st
        .query_map(params![ws, ADMIN_NOTIFY_CAP as i64], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

fn client_scopes(conn: &Connection, ws: &str, client: &str) -> Result<Vec<String>> {
    let s: Option<String> = conn
        .query_row(
            "SELECT scopes FROM integration_clients WHERE id = ?1 AND workspace = ?2",
            [client, ws],
            |r| r.get(0),
        )
        .optional()?;
    let s = s.ok_or_else(|| StoreError::NotFound("client".into()))?;
    Ok(s.split_whitespace().map(str::to_owned).collect())
}

/// `asked` (or `fallback` when absent), normalised, and within `allowed`.
fn scopes_within(
    asked: Option<&[String]>,
    fallback: &[String],
    allowed: &[String],
) -> Result<Vec<String>> {
    let want: Vec<String> = asked.map_or_else(|| fallback.to_vec(), <[String]>::to_vec);
    if want.is_empty() {
        return Err(bad("scopes must not be empty"));
    }
    let norm = pat::normalize(&want).map_err(|m| bad(&m))?;
    if norm.iter().any(|s| !allowed.contains(s)) {
        return Err(bad("scopes are wider than allowed"));
    }
    Ok(norm)
}

pub(crate) fn create(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    client: &str,
    scopes: Option<&[String]>,
    reason: &str,
) -> Result<Value> {
    let role = ops::require_ws_member(tx.conn, ws, user)?;
    if role == "guest" {
        return Err(StoreError::Forbidden("guests cannot ask for apps".into()));
    }
    if super::admin::policies_in(tx.conn, ws, &role)?.can("install_integrations") {
        return Err(StoreError::Conflict("you may install apps directly".into()));
    }
    let allowed = client_scopes(tx.conn, ws, client)?;
    let norm = scopes_within(scopes, &allowed, &allowed)?;
    if reason.chars().count() > REASON_MAX {
        return Err(bad("reason is at most 500 characters"));
    }
    let since = tx.now.saturating_sub(DAY_US);
    let today: i64 = tx.conn.query_row(
        "SELECT COUNT(*) FROM integration_requests WHERE requester = ?1 AND created >= ?2",
        params![user, i(since)],
        |r| r.get(0),
    )?;
    if today >= PER_DAY {
        return Err(StoreError::TooLarge("too many app requests today".into()));
    }
    let dup: bool = tx.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM integration_requests WHERE workspace = ?1
           AND requester = ?2 AND client = ?3 AND state = 'pending')",
        params![ws, user, client],
        |r| r.get(0),
    )?;
    if dup {
        return Err(StoreError::Conflict(
            "you already asked for this app".into(),
        ));
    }
    let id = new_id("ar_");
    tx.conn.execute(
        "INSERT INTO integration_requests (id, workspace, requester, client, scopes, reason, created)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![id, ws, user, client, norm.join(" "), reason, i(tx.now)],
    )?;
    for a in admins(tx.conn, ws)? {
        tx.emit(
            ws,
            None,
            Audience::User(a.clone()),
            "integration_request_added",
            json!({ "id": id, "user": a }),
        )?;
    }
    get(tx.conn, ws, &id)
}

/// Everybody's requests for an administrator whose token carries the `admin`
/// scope (`admin`), the caller's own otherwise.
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
    let admin = admin && matches!(role.as_str(), "owner" | "admin");
    let mut st = conn.prepare(&format!(
        "{SELECT} WHERE r.workspace = ?1 AND (?2 = 1 OR r.requester = ?3)
           AND (?4 = 'all' OR r.state = ?4) ORDER BY r.created DESC, r.id DESC LIMIT 200"
    ))?;
    let rows = st
        .query_map(params![ws, admin, user, state], row_json)?
        .collect::<std::result::Result<_, _>>()?;
    Ok(rows)
}

pub(crate) fn decide(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    id: &str,
    approve: bool,
    scopes: Option<&[String]>,
    note: Option<&str>,
) -> Result<Value> {
    let role = ops::require_ws_member(tx.conn, ws, actor)?;
    if !matches!(role.as_str(), "owner" | "admin") {
        return Err(StoreError::Forbidden(
            "only admins decide app requests".into(),
        ));
    }
    let r = get(tx.conn, ws, id)?;
    if r["state"] != "pending" {
        return Err(StoreError::Conflict(
            "the request is already decided".into(),
        ));
    }
    if note.is_some_and(|n| n.chars().count() > REASON_MAX) {
        return Err(bad("note is at most 500 characters"));
    }
    let requester = r["requester"].as_str().unwrap_or_default().to_owned();
    let client = r["client"].as_str().unwrap_or_default().to_owned();
    let asked: Vec<String> = r["scopes"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    // Nothing is installed for somebody whose access ended since they asked:
    // the request is closed instead, and its note tells the admin why.
    let ended = if approve {
        super::identity::access_ended(tx.conn, Some(ws), &requester)?
    } else {
        None
    };
    let approve = approve && ended.is_none();
    let refused = ended.map(|why| format!("Not installed: {why}."));
    let note = refused.as_deref().or(note);
    let mut installation: Option<String> = None;
    let mut granted = asked.clone();
    if approve {
        granted = scopes_within(scopes, &asked, &asked)?;
        let installed =
            super::integrations::install_tx(tx, actor, &client, &requester, &granted.join(" "))?;
        // The requester finishes through the app's consent page, which issues
        // their token; the one minted here is not handed to anybody.
        tx.conn.execute(
            "UPDATE pats SET revoked = 1 WHERE id = ?1",
            [&installed.token_id],
        )?;
        installation = Some(installed.installation);
    }
    tx.conn.execute(
        "UPDATE integration_requests SET state = ?2, decided_by = ?3, decided_at = ?4, note = ?5,
                installation = ?6, scopes = ?7 WHERE id = ?1",
        params![
            id,
            if approve { "approved" } else { "denied" },
            actor,
            i(tx.now),
            note,
            installation,
            granted.join(" ")
        ],
    )?;
    let mut who = admins(tx.conn, ws)?;
    who.push(requester);
    who.sort();
    who.dedup();
    for v in who {
        tx.emit(
            ws,
            None,
            Audience::User(v.clone()),
            "integration_request_decided",
            json!({ "id": id, "user": v }),
        )?;
    }
    let name = if approve {
        "app_request.approved"
    } else {
        "app_request.denied"
    };
    let ids = [("app", &*client)];
    tx.record_admin(name, actor, Some(ws), ("app_request", id), &ids)?;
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
        "integration_request_added" => Event::Unknown(json!({ "type": kind, "id": id })),
        _ => {
            let state = get(conn, ws, id)
                .map(|r| r["state"].clone())
                .unwrap_or(Value::Null);
            Event::Unknown(json!({ "type": kind, "id": id, "state": state }))
        }
    }))
}

impl SqliteStorage {
    pub fn create_integration_request(
        &self,
        ws: &str,
        user: &str,
        client: &str,
        scopes: Option<&[String]>,
        reason: &str,
    ) -> Result<Committed<Value>> {
        self.write(|t| create(t, ws, user, client, scopes, reason))
    }

    pub fn list_integration_requests(
        &self,
        ws: &str,
        user: &str,
        admin: bool,
        state: &str,
    ) -> Result<Vec<Value>> {
        self.read(|c| list(c, ws, user, admin, state))
    }

    pub fn decide_integration_request(
        &self,
        ws: &str,
        actor: &str,
        id: &str,
        approve: bool,
        scopes: Option<&[String]>,
        note: Option<&str>,
    ) -> Result<Committed<Value>> {
        self.write(|t| decide(t, ws, actor, id, approve, scopes, note))
    }
}
