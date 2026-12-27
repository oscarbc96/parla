//! Apps acting for a user (protocol 9.13a): a member lets an app they approve
//! on a consent page act for them with a user-scoped token. The token is
//! stored as a hash, never administers, never does more than the member can,
//! and stops working when the member is deactivated, removed from the
//! workspace or revokes it.

use serde_json::{Value, json};

use super::access_logs::log_integration;
use super::admin;
use super::automation::administers;
use super::clock::new_id;
use super::db::{Connection, OptionalExtension, params};
use super::error::{Result, StoreError};
use super::integrations::ClientRow;
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};
use crate::auth::tokens::{random_token, sha256_hex};

/// What an app may ask a member for.
pub const USER_SCOPES: &[&str] = &[
    "status_write",
    "search_read",
    "post_as_user",
    "conversations_read",
];
/// Every user token starts with this.
pub const TOKEN_PREFIX: &str = "parla_ut_";
/// Id prefix of a grant and of its principal's device id.
pub const ID_PREFIX: &str = "ug_";
/// Active grants a member may hold.
pub const MAX_PER_MEMBER: i64 = 50;
const DEFAULT_PAGE: i64 = 30;
const MAX_PAGE: i64 = 100;

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

/// The user scopes, validated, deduplicated, in the documented order.
pub fn normalize(requested: &[String]) -> Result<Vec<String>> {
    if let Some(x) = requested
        .iter()
        .find(|s| !USER_SCOPES.contains(&s.as_str()))
    {
        return Err(bad(&format!(
            "unknown user scope `{x}`; use {}",
            USER_SCOPES.join(", ")
        )));
    }
    Ok(USER_SCOPES
        .iter()
        .filter(|s| requested.iter().any(|r| r == *s))
        .map(|s| (*s).to_owned())
        .collect())
}

/// What a token validation needs.
#[derive(Clone, Debug)]
pub struct GrantInfo {
    pub id: String,
    pub user: String,
    pub workspace: String,
    pub scopes: Vec<String>,
    pub revoked: bool,
    pub user_deactivated: bool,
    /// The member is still in the workspace (and was when the grant was made).
    pub member: bool,
    pub last_used: Option<u64>,
    /// The workspace policy (`off`, or `approved` with the app withdrawn)
    /// still lets the grant work. A restored setting revives the token.
    pub allowed: bool,
}

/// What a grant produced.
#[derive(Clone, Debug)]
pub struct Granted {
    pub id: String,
    pub token: String,
    pub workspace: String,
    pub scope: String,
}

/// The workspace setting `app_user_tokens`: `members` (default), `approved`
/// (only apps an administrator approved) or `off`.
pub(crate) fn policy(conn: &Connection, ws: &str) -> Result<String> {
    Ok(admin::settings_value(conn, ws)?["app_user_tokens"]
        .as_str()
        .unwrap_or("members")
        .to_owned())
}

/// May `user` give `client` a user token: a human member of the app's
/// workspace, and the workspace setting allows this app.
pub(crate) fn may_grant(conn: &Connection, c: &ClientRow, user: &str) -> Result<()> {
    if ops::workspace_role(conn, &c.workspace, user)?.is_none() {
        return Err(StoreError::Forbidden(
            "you are not a member of that app's workspace".into(),
        ));
    }
    if ops::get_user(conn, user)?.is_bot {
        return Err(StoreError::Forbidden(
            "a bot cannot grant a user token".into(),
        ));
    }
    match policy(conn, &c.workspace)?.as_str() {
        "off" => Err(StoreError::Forbidden(
            "this workspace does not let apps act for members".into(),
        )),
        "approved" if !c.approved => Err(StoreError::Forbidden(
            "an administrator has to approve this app first".into(),
        )),
        _ => Ok(()),
    }
}

fn grant_json(r: &crate::db::Row) -> rusqlite::Result<Value> {
    let scopes: String = r.get(4)?;
    Ok(json!({
        "id": r.get::<_, String>(0)?, "workspace": r.get::<_, String>(1)?,
        "client": r.get::<_, String>(2)?, "user": r.get::<_, String>(3)?,
        "scopes": scopes.split_whitespace().collect::<Vec<_>>(),
        "created": u(r.get(5)?), "last_used": r.get::<_, Option<i64>>(6)?.map(u),
        "app": r.get::<_, Option<String>>(7)?.unwrap_or_default(),
    }))
}

const SELECT: &str =
    "SELECT g.id, g.workspace, g.client, g.user, g.scopes, g.created, g.last_used, c.name
                      FROM app_grants g LEFT JOIN integration_clients c ON c.id = g.client";

fn client_name(conn: &Connection, id: &str) -> String {
    conn.query_row(
        "SELECT name FROM integration_clients WHERE id = ?1",
        [id],
        |r| r.get(0),
    )
    .unwrap_or_default()
}

/// Revokes one grant inside a transaction; `actor` is who did it.
pub(crate) fn revoke_tx(t: &mut Tx, id: &str, actor: &str) -> Result<()> {
    let row: Option<(String, String, String)> = t
        .conn
        .query_row(
            "SELECT workspace, client, user FROM app_grants WHERE id = ?1 AND revoked = 0",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((ws, client, user)) = row else {
        return Ok(());
    };
    t.conn
        .execute("UPDATE app_grants SET revoked = 1 WHERE id = ?1", [id])?;
    let name = client_name(t.conn, &client);
    log_integration(
        t.conn,
        t.now,
        &ws,
        actor,
        "user_token_revoked",
        "user_token",
        id,
        &name,
    )?;
    t.emit(
        &ws,
        None,
        Audience::User(user.clone()),
        "app_grant_revoked",
        json!({ "id": id, "client": client, "user": user, "by": actor }),
    )?;
    record_grant(t, "app.access_revoked", actor, &ws, &client, &user, id)
}

/// The record of an app that may act for the member `user`, or no longer may.
fn record_grant(
    t: &mut Tx,
    name: &str,
    actor: &str,
    ws: &str,
    client: &str,
    user: &str,
    id: &str,
) -> Result<()> {
    let ids = [("account", user), ("grant", id)];
    t.record_admin(name, actor, Some(ws), ("app", client), &ids)
}

/// Ends every active grant of a member (their access ended); returns the
/// grant ids, which are also their principals' device ids.
pub(crate) fn revoke_user_tx(t: &mut Tx, user: &str, actor: &str) -> Result<Vec<String>> {
    let ids: Vec<String> = {
        let mut st = t
            .conn
            .prepare("SELECT id FROM app_grants WHERE user = ?1 AND revoked = 0")?;
        st.query_map([user], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for id in &ids {
        revoke_tx(t, id, actor)?;
    }
    Ok(ids)
}

/// Ends every grant of an app (it was removed).
pub(crate) fn revoke_client_tx(t: &mut Tx, _ws: &str, actor: &str, client: &str) -> Result<()> {
    let ids: Vec<String> = {
        let mut st = t
            .conn
            .prepare("SELECT id FROM app_grants WHERE client = ?1 AND revoked = 0")?;
        st.query_map([client], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for id in ids {
        revoke_tx(t, &id, actor)?;
    }
    Ok(())
}

impl SqliteStorage {
    /// May `user` be asked to grant `client`'s user scopes (the consent page's
    /// own check and the code exchange's).
    pub fn check_user_grant(&self, client: &str, user: &str) -> Result<()> {
        self.read(|c| {
            let cl = super::integrations::client_row(c, client)?
                .ok_or_else(|| StoreError::NotFound("client".into()))?;
            may_grant(c, &cl, user)
        })
    }

    /// Creates the grant (replacing the member's earlier one for the app) and
    /// returns the token, shown once. `Gone` when the member's access ended
    /// since they approved.
    pub fn create_app_grant(
        &self,
        client: &str,
        user: &str,
        scopes: &[String],
        code_hash: &str,
    ) -> Result<Committed<Granted>> {
        self.write(|t| {
            let cl = super::integrations::client_row(t.conn, client)?
                .ok_or_else(|| StoreError::NotFound("client".into()))?;
            super::identity::require_app_approver(t.conn, &cl.workspace, user, code_hash)?;
            may_grant(t.conn, &cl, user)?;
            let scopes = normalize(scopes)?;
            if scopes.is_empty() || scopes.iter().any(|s| !cl.user_scopes.contains(s)) {
                return Err(bad("the scopes are wider than the app's"));
            }
            let old: Vec<String> = {
                let mut st = t.conn.prepare(
                    "SELECT id FROM app_grants WHERE client = ?1 AND user = ?2 AND revoked = 0",
                )?;
                st.query_map([client, user], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?
            };
            for id in old {
                revoke_tx(t, &id, user)?;
            }
            let n: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM app_grants WHERE user = ?1 AND revoked = 0",
                [user],
                |r| r.get(0),
            )?;
            if n >= MAX_PER_MEMBER {
                return Err(StoreError::TooLarge(format!(
                    "at most {MAX_PER_MEMBER} apps may act for one member"
                )));
            }
            let id = new_id(ID_PREFIX);
            let token = format!("{TOKEN_PREFIX}{}", random_token(32));
            t.conn.execute(
                "INSERT INTO app_grants (id, workspace, client, user, scopes, token_hash, created)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    id,
                    cl.workspace,
                    client,
                    user,
                    scopes.join(" "),
                    sha256_hex(&token),
                    i(t.now)
                ],
            )?;
            // The code that produced the grant records it in the same write,
            // so a second redemption of the code always revokes it.
            t.conn.execute(
                "UPDATE oauth_codes SET device = ?2 WHERE hash = ?1",
                params![code_hash, id],
            )?;
            let ws = &cl.workspace;
            record_grant(t, "app.access_granted", user, ws, client, user, &id)?;
            log_integration(
                t.conn,
                t.now,
                &cl.workspace,
                user,
                "user_token_granted",
                "user_token",
                &id,
                &cl.name,
            )?;
            Ok(Granted {
                id,
                token,
                workspace: cl.workspace,
                scope: scopes.join(" "),
            })
        })
    }

    /// The grant a user token belongs to, for its validation: besides the
    /// grant's own state, `allowed` says whether the workspace setting
    /// `app_user_tokens` and the app's approval still let it work.
    pub fn grant_token_lookup(&self, hash: &str) -> Result<Option<GrantInfo>> {
        self.read(|c| {
            let row = c.query_row(
                "SELECT g.id, g.user, g.workspace, g.scopes, g.revoked, u.deactivated, g.last_used,
                        EXISTS(SELECT 1 FROM memberships m WHERE m.user = g.user AND m.workspace = g.workspace
                               AND m.joined <= g.created),
                        COALESCE((SELECT k.approved FROM integration_clients k WHERE k.id = g.client), 0)
                 FROM app_grants g JOIN users u ON u.id = g.user WHERE g.token_hash = ?1",
                [hash],
                |r| {
                    let scopes: String = r.get(3)?;
                    Ok((GrantInfo {
                        id: r.get(0)?,
                        user: r.get(1)?,
                        workspace: r.get(2)?,
                        scopes: scopes.split_whitespace().map(str::to_owned).collect(),
                        revoked: r.get::<_, i64>(4)? != 0,
                        user_deactivated: r.get::<_, i64>(5)? != 0,
                        last_used: r.get::<_, Option<i64>>(6)?.map(u),
                        member: r.get::<_, i64>(7)? != 0,
                        allowed: true,
                    }, r.get::<_, i64>(8)? != 0))
                },
            )
            .optional()?;
            let Some((mut info, approved)) = row else {
                return Ok(None);
            };
            if !info.revoked {
                info.allowed = match policy(c, &info.workspace)?.as_str() {
                    "off" => false,
                    "approved" => approved,
                    _ => true,
                };
            }
            Ok(Some(info))
        })
    }

    pub fn touch_grant(&self, id: &str) -> Result<()> {
        self.write(|t| {
            t.conn.execute(
                "UPDATE app_grants SET last_used = ?2 WHERE id = ?1",
                params![id, i(t.now)],
            )?;
            Ok(())
        })
        .map(|_| ())
    }

    /// The member's own active grants.
    pub fn own_app_grants(&self, user: &str) -> Result<Vec<Value>> {
        self.read(|c| {
            let mut st = c.prepare(&format!(
                "{SELECT} WHERE g.user = ?1 AND g.revoked = 0 ORDER BY g.created, g.id"
            ))?;
            Ok(st
                .query_map([user], grant_json)?
                .collect::<std::result::Result<_, _>>()?)
        })
    }

    /// A workspace's active grants, for its administrators.
    pub fn workspace_app_grants(
        &self,
        ws: &str,
        actor: &str,
        client: Option<&str>,
        user: Option<&str>,
        limit: Option<u32>,
        cursor: Option<&str>,
    ) -> Result<Value> {
        self.read(|c| {
            admin::require_admin(c, ws, actor)?;
            let n = match limit {
                None => DEFAULT_PAGE,
                Some(n) if (1..=MAX_PAGE as u32).contains(&n) => i64::from(n),
                Some(_) => return Err(bad("limit is 1 to 100")),
            };
            let (cat, cid) = match cursor {
                None => (i64::MAX, String::new()),
                Some(cur) => cur
                    .split_once('.')
                    .and_then(|(a, id)| a.parse::<i64>().ok().map(|a| (a, id.to_owned())))
                    .ok_or_else(|| bad("cursor is not valid"))?,
            };
            let mut st = c.prepare(&format!(
                "{SELECT} WHERE g.workspace = ?1 AND g.revoked = 0
                   AND (?5 IS NULL OR g.client = ?5) AND (?6 IS NULL OR g.user = ?6)
                   AND (g.created < ?2 OR (g.created = ?2 AND g.id < ?3))
                 ORDER BY g.created DESC, g.id DESC LIMIT ?4"
            ))?;
            let mut rows: Vec<Value> = st
                .query_map(params![ws, cat, cid, n + 1, client, user], grant_json)?
                .collect::<std::result::Result<_, _>>()?;
            let more = rows.len() as i64 > n;
            rows.truncate(n as usize);
            let next = more
                .then(|| {
                    rows.last().map(|r| {
                        format!(
                            "{}.{}",
                            r["created"].as_u64().unwrap_or(0),
                            r["id"].as_str().unwrap_or("")
                        )
                    })
                })
                .flatten();
            Ok(json!({ "items": rows, "next_cursor": next }))
        })
    }

    /// Revokes a grant: its member, or an administrator of its workspace whose
    /// token carries the `admin` scope (`admin`).
    /// Returns the member whose token it was.
    pub fn revoke_app_grant(
        &self,
        actor: &str,
        admin: bool,
        id: &str,
        ws_only: Option<&str>,
    ) -> Result<Committed<String>> {
        self.write(|t| {
            let row: Option<(String, String)> = t
                .conn
                .query_row(
                    "SELECT workspace, user FROM app_grants WHERE id = ?1 AND revoked = 0",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (ws, owner) = row.ok_or_else(|| StoreError::NotFound("grant".into()))?;
            if ws_only.is_some_and(|w| w != ws) {
                return Err(StoreError::NotFound("grant".into()));
            }
            if owner != actor {
                // Not found rather than forbidden for people with no say, so
                // a grant of another workspace is not even confirmed.
                match ops::workspace_role(t.conn, &ws, actor)? {
                    Some(role) if administers(&role, admin) => {}
                    _ => return Err(StoreError::NotFound("grant".into())),
                }
            }
            revoke_tx(t, id, actor)?;
            Ok(owner)
        })
    }

    /// An administrator approves or withdraws approval of an app.
    pub fn set_client_approval(
        &self,
        ws: &str,
        actor: &str,
        id: &str,
        approved: bool,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            admin::require_admin(t.conn, ws, actor)?;
            let old = super::integrations::client_row(t.conn, id)?
                .filter(|c| c.workspace == ws)
                .ok_or_else(|| StoreError::NotFound("client".into()))?;
            t.conn.execute(
                "UPDATE integration_clients SET approved = ?3 WHERE id = ?1 AND workspace = ?2",
                params![id, ws, i64::from(approved)],
            )?;
            if old.approved != approved {
                let name = if approved {
                    "app.approved"
                } else {
                    "app.unapproved"
                };
                t.record_admin(name, actor, Some(ws), ("app", id), &[])?;
            }
            let name = client_name(t.conn, id);
            log_integration(
                t.conn,
                t.now,
                ws,
                actor,
                if approved {
                    "app_approved"
                } else {
                    "app_unapproved"
                },
                "app",
                id,
                &name,
            )?;
            Ok(())
        })
    }
}
