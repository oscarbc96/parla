//! Sign-in records and the integration log (protocol 9.62). Neither holds
//! message content. Sign-ins are recorded for successes only, bounded per
//! member and trimmed after [`KEEP_US`] by the housekeeping job. This is not
//! an audit log and has no export.

use serde_json::{Value, json};

use super::account_controls::require_account_action;
use super::admin;
use super::clock::new_id;
use super::db::{Connection, OptionalExtension, params};
use super::error::{Result, StoreError};
use super::ops::{self, i, u};
use super::sqlite::SqliteStorage;

/// How long records are kept: 90 days.
pub const KEEP_US: u64 = 90 * 24 * 3_600 * 1_000_000;
/// Newest records kept per member and newest entries kept per workspace.
pub const MAX_PER_MEMBER: i64 = 200;
pub const MAX_PER_WORKSPACE: i64 = 1000;
const DEFAULT_PAGE: i64 = 30;
const MAX_PAGE: i64 = 100;

/// The kinds the integration log records.
pub const KINDS: &[&str] = &[
    "bot_created",
    "bot_removed",
    "bot_token_rotated",
    "app_created",
    "app_removed",
    "app_secret_rotated",
    "app_installed",
    "app_uninstalled",
    "user_token_granted",
    "user_token_revoked",
    "app_approved",
    "app_unapproved",
];

fn clip(s: &str, n: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(n).collect()
}

/// One sign-in, inside the caller's transaction; keeps the newest
/// [`MAX_PER_MEMBER`] of the member.
pub(crate) fn record_sign_in(
    conn: &Connection,
    now: u64,
    user: &str,
    address: &str,
    device: &str,
    method: &str,
) -> Result<()> {
    conn.execute(
        "INSERT INTO sign_in_records (id, user, at, address, device, method) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            new_id("si_"),
            user,
            i(now),
            clip(address, 64),
            clip(device, 80),
            clip(method, 40)
        ],
    )?;
    conn.execute(
        "DELETE FROM sign_in_records WHERE user = ?1 AND id IN
           (SELECT id FROM sign_in_records WHERE user = ?1 ORDER BY at DESC, id DESC LIMIT -1 OFFSET ?2)",
        params![user, MAX_PER_MEMBER],
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
/// One entry of the integration log, inside the caller's transaction; keeps
/// the newest [`MAX_PER_WORKSPACE`] of the workspace.
pub(crate) fn log_integration(
    conn: &Connection,
    now: u64,
    ws: &str,
    actor: &str,
    kind: &str,
    target_kind: &str,
    target_id: &str,
    target_name: &str,
) -> Result<()> {
    debug_assert!(KINDS.contains(&kind));
    conn.execute(
        "INSERT INTO integration_log (id, workspace, at, actor, kind, target_kind, target_id, target_name)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            new_id("il_"),
            ws,
            i(now),
            actor,
            kind,
            target_kind,
            target_id,
            clip(target_name, 80)
        ],
    )?;
    conn.execute(
        "DELETE FROM integration_log WHERE workspace = ?1 AND id IN
           (SELECT id FROM integration_log WHERE workspace = ?1 ORDER BY at DESC, id DESC LIMIT -1 OFFSET ?2)",
        params![ws, MAX_PER_WORKSPACE],
    )?;
    Ok(())
}

fn limit_of(limit: Option<u32>) -> Result<i64> {
    match limit {
        None => Ok(DEFAULT_PAGE),
        Some(n) if (1..=MAX_PAGE as u32).contains(&n) => Ok(i64::from(n)),
        Some(_) => Err(StoreError::InvalidRequest(format!(
            "limit is 1 to {MAX_PAGE}"
        ))),
    }
}

/// A cursor is `{at}.{id}` of the last row of the previous page.
fn parse_cursor(c: Option<&str>) -> Result<Option<(i64, String)>> {
    let Some(c) = c else { return Ok(None) };
    c.split_once('.')
        .and_then(|(a, id)| a.parse::<i64>().ok().map(|a| (a, id.to_owned())))
        .map(Some)
        .ok_or_else(|| StoreError::InvalidRequest("cursor is not valid".into()))
}

fn sign_ins(
    conn: &Connection,
    user: &str,
    limit: Option<u32>,
    cursor: Option<&str>,
) -> Result<Value> {
    let n = limit_of(limit)?;
    let (cat, cid) = parse_cursor(cursor)?.unwrap_or((i64::MAX, String::new()));
    let mut st = conn.prepare(
        "SELECT id, at, address, device, method FROM sign_in_records
         WHERE user = ?1 AND (at < ?2 OR (at = ?2 AND id < ?3))
         ORDER BY at DESC, id DESC LIMIT ?4",
    )?;
    let rows: Vec<(String, i64, String, String, String)> = st
        .query_map(params![user, cat, cid, n + 1], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<std::result::Result<_, _>>()?;
    let more = rows.len() as i64 > n;
    let rows = &rows[..rows.len().min(n as usize)];
    let next = more
        .then(|| rows.last().map(|r| format!("{}.{}", r.1, r.0)))
        .flatten();
    Ok(json!({
        "items": rows.iter().map(|(id, at, address, device, method)| json!({
            "id": id, "at": u(*at), "address": address, "device": device,
            "method": method, "outcome": "success",
        })).collect::<Vec<_>>(),
        "next_cursor": next,
    }))
}

impl SqliteStorage {
    /// A member's own sign-ins.
    pub fn own_sign_ins(
        &self,
        user: &str,
        limit: Option<u32>,
        cursor: Option<&str>,
    ) -> Result<Value> {
        self.read(|c| sign_ins(c, user, limit, cursor))
    }

    /// A member's sign-ins as read by `actor`: themselves, an organisation
    /// owner, or an admin of `ws` who outranks them in every workspace they
    /// are in.
    pub fn member_sign_ins(
        &self,
        ws: &str,
        actor: &str,
        target: &str,
        limit: Option<u32>,
        cursor: Option<&str>,
    ) -> Result<Value> {
        self.read(|c| {
            if actor != target {
                if admin::is_org_owner(c, actor)? {
                    ops::require_ws_member(c, ws, actor)?;
                    if ops::workspace_role(c, ws, target)?.is_none() {
                        return Err(StoreError::NotFound("member".into()));
                    }
                } else {
                    require_account_action(c, ws, actor, target)?;
                }
            } else {
                ops::require_ws_member(c, ws, actor)?;
            }
            sign_ins(c, target, limit, cursor)
        })
    }

    /// The integration log of a workspace, for its administrators.
    pub fn integration_log(
        &self,
        ws: &str,
        actor: &str,
        kind: Option<&str>,
        limit: Option<u32>,
        cursor: Option<&str>,
    ) -> Result<Value> {
        self.read(|c| {
            admin::require_admin(c, ws, actor)?;
            if let Some(k) = kind
                && !KINDS.contains(&k)
            {
                return Err(StoreError::InvalidRequest(format!(
                    "kind is one of {}",
                    KINDS.join(", ")
                )));
            }
            let n = limit_of(limit)?;
            let (cat, cid) = parse_cursor(cursor)?.unwrap_or((i64::MAX, String::new()));
            let mut st = c.prepare(
                "SELECT id, at, actor, kind, target_kind, target_id, target_name FROM integration_log
                 WHERE workspace = ?1 AND (?5 IS NULL OR kind = ?5)
                   AND (at < ?2 OR (at = ?2 AND id < ?3))
                 ORDER BY at DESC, id DESC LIMIT ?4",
            )?;
            let rows: Vec<(String, i64, String, String, String, String, String)> = st
                .query_map(params![ws, cat, cid, n + 1, kind], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                })?
                .collect::<std::result::Result<_, _>>()?;
            let more = rows.len() as i64 > n;
            let rows = &rows[..rows.len().min(n as usize)];
            let next = more
                .then(|| rows.last().map(|r| format!("{}.{}", r.1, r.0)))
                .flatten();
            Ok(json!({
                "items": rows.iter().map(|(id, at, actor, kind, tk, ti, tn)| json!({
                    "id": id, "at": u(*at), "actor": actor, "kind": kind,
                    "target": { "kind": tk, "id": ti, "name": tn },
                })).collect::<Vec<_>>(),
                "next_cursor": next,
            }))
        })
    }

    /// Housekeeping: drops records older than [`KEEP_US`].
    pub fn purge_access_logs(&self, now: u64) -> Result<u64> {
        self.write(|t| {
            let old = i(now.saturating_sub(KEEP_US));
            let a = t
                .conn
                .execute("DELETE FROM sign_in_records WHERE at < ?1", [old])?;
            let b = t
                .conn
                .execute("DELETE FROM integration_log WHERE at < ?1", [old])?;
            Ok((a + b) as u64)
        })
        .map(|c| c.value)
    }

    /// The count of a member's records (tests and operations).
    pub fn sign_in_count(&self, user: &str) -> Result<i64> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM sign_in_records WHERE user = ?1",
                [user],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0))
        })
    }
}
