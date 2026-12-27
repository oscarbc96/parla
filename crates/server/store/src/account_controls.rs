//! Admin controls over accounts: who may act on whom (roles, owners), sign-in
//! controls (a required second factor, signing a member out, forcing a password
//! reset, the session lifetime) and ending a person's access.

use crate::db::{Connection, OptionalExtension, params};
use parla_server_ext::Actor;
use serde_json::{Value, json};

use super::account_records::{AccountCaller, on_account};
use super::actions::{admin_action, only_ids};
use super::admin;
use super::error::{Result, StoreError};
use super::ops::{self, Tx};
use super::retention_records::count_removed;
use super::sign_in_records::known;
use super::sqlite::SqliteStorage;

/// What the request gate needs to know about the account behind a token.
#[derive(Debug, Clone, Copy, Default)]
pub struct AccessState {
    pub deactivated: bool,
    /// The organisation requires a second factor and the account has none:
    /// only the enrolment steps are open.
    pub must_enrol: bool,
    /// A guest membership of the account has expired: the request gate ends
    /// it (see `end_expired_guest`).
    pub guest_expired: bool,
    /// The account is in no workspace. A sweep that removes someone's last
    /// membership ends their tokens in the same commit, so a request that
    /// validated its token just before that commit re-checks it.
    pub unplaced: bool,
}

/// Whether `mine` may act on `theirs` within one workspace: strictly higher
/// rank. Equals (two owners, two admins) do not act on each other's account.
fn outranks(mine: &str, theirs: &str) -> bool {
    admin::rank(mine) > admin::rank(theirs)
}

/// The rule for an action that affects someone only in workspace `ws` (a
/// removal from it): the actor is an admin of `ws`, the target is a member of
/// it, does not outrank the actor there, and, unless the actor owns the
/// organisation, is not an organisation owner. Ranks elsewhere do not matter,
/// the action does not reach elsewhere. Returns the target's role in `ws`.
pub(crate) fn require_ws_action(
    conn: &Connection,
    ws: &str,
    actor: &str,
    target: &str,
) -> Result<String> {
    let actor_role = admin::require_admin(conn, ws, actor)?;
    let target_role = ops::workspace_role(conn, ws, target)?
        .ok_or_else(|| StoreError::NotFound("member".into()))?;
    if admin::rank(&target_role) > admin::rank(&actor_role) {
        return Err(StoreError::Forbidden(
            "you cannot act on a member of a higher rank".into(),
        ));
    }
    if !admin::is_org_owner(conn, actor)? && admin::is_org_owner(conn, target)? {
        return Err(StoreError::Forbidden(
            "only an organisation owner may act on an organisation owner".into(),
        ));
    }
    Ok(target_role)
}

/// An organisation owner never acts on the account of another organisation
/// owner (acting on one's own account is the usual self-service path).
/// Recovering an organisation owner is done with the command line only.
fn refuse_org_owner_target(conn: &Connection, actor: &str, target: &str) -> Result<()> {
    if actor != target && admin::is_org_owner(conn, target)? {
        return Err(StoreError::Forbidden(
            "an organisation owner's account is recovered with the command line".into(),
        ));
    }
    Ok(())
}

/// The one rule for an action that changes the ACCOUNT of someone (an
/// address change, a forced password reset, a sign-out everywhere, a
/// deactivation or reactivation, an edit of the account profile). No single
/// workspace decides it: the actor is an admin of `ws` and the target a
/// member of it who does not outrank them there (`require_ws_action`), and
/// then either the actor owns the organisation, or in EVERY workspace the
/// target is in the actor is a member who strictly outranks them (equals do
/// not act on each other). A workspace the actor is not in blocks the action.
/// The primary owner of any workspace is out of reach of everyone but an
/// organisation owner, and not even they act on another organisation owner.
/// Returns the target's role in `ws`.
pub(crate) fn require_account_action(
    conn: &Connection,
    ws: &str,
    actor: &str,
    target: &str,
) -> Result<String> {
    let target_role = require_ws_action(conn, ws, actor, target)?;
    if admin::is_org_owner(conn, actor)? {
        refuse_org_owner_target(conn, actor, target)?;
        return Ok(target_role);
    }
    let theirs: Vec<(String, String)> = {
        let mut st = conn.prepare("SELECT workspace, role FROM memberships WHERE user = ?1")?;
        st.query_map([target], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?
    };
    for (w, role) in theirs {
        if admin::primary_owner(conn, &w)?.as_deref() == Some(target) {
            return Err(StoreError::Forbidden(
                "only an organisation owner may act on the primary owner of a workspace".into(),
            ));
        }
        let ok = match ops::workspace_role(conn, &w, actor)? {
            Some(mine) => outranks(&mine, &role),
            None => false,
        };
        if !ok {
            return Err(StoreError::Forbidden(
                "you do not outrank that person in every workspace they are in".into(),
            ));
        }
    }
    Ok(target_role)
}

impl SqliteStorage {
    /// Whether the account has a confirmed authenticator or a passkey.
    pub fn has_second_factor(&self, user: &str) -> Result<bool> {
        Ok(self.has_totp(user)? || self.passkey_count(user)? > 0)
    }

    /// Whether the account has a confirmed authenticator.
    pub fn has_totp(&self, user: &str) -> Result<bool> {
        Ok(match self.credential(user, "totp")? {
            Some(d) => serde_json::from_str::<Value>(&d)
                .map(|v| v["confirmed"] == true)
                .unwrap_or(false),
            None => false,
        })
    }

    /// Deactivation and the enrolment hold, for the gate every request passes.
    /// The second-factor lookup only happens when the organisation requires one.
    pub fn access_state(&self, user: &str) -> Result<AccessState> {
        let now = self.now_us();
        let (deactivated, required, bot, guest_expired, unplaced) = self.read(|c| {
            Ok((
                // A principal with no row here (a token of another
                // organisation, or a stale one) is `NotFound`.
                super::people::deactivation(c, user)?
                    .ok_or_else(|| StoreError::NotFound("user".into()))?,
                admin::org_flag(c, "require_two_factor"),
                super::automation::is_bot(c, user)?,
                c.query_row(
                    "SELECT EXISTS (SELECT 1 FROM memberships WHERE user = ?1
                       AND role = 'guest' AND expires IS NOT NULL AND expires <= ?2)",
                    params![user, now as i64],
                    |r| r.get::<_, bool>(0),
                )?,
                c.query_row(
                    "SELECT NOT EXISTS (SELECT 1 FROM memberships WHERE user = ?1)",
                    [user],
                    |r| r.get::<_, bool>(0),
                )?,
            ))
        })?;
        let must_enrol = required && !bot && !deactivated && !self.has_second_factor(user)?;
        Ok(AccessState {
            deactivated,
            must_enrol,
            guest_expired,
            unplaced,
        })
    }

    /// Active people (not bots) who have no second factor: the ones a newly
    /// required second factor holds at enrolment.
    pub fn users_without_second_factor(&self) -> Result<Vec<String>> {
        let ids: Vec<(String, bool)> = self.read(|c| {
            let mut st =
                c.prepare("SELECT id, is_bot FROM users WHERE deactivated = 0 ORDER BY id")?;
            Ok(st
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<std::result::Result<_, _>>()?)
        })?;
        let mut out = vec![];
        for (id, bot) in ids {
            if !bot && !self.has_second_factor(&id)? {
                out.push(id);
            }
        }
        Ok(out)
    }

    /// The organisation's session lifetime in seconds, when it set one.
    pub fn session_lifetime_s(&self) -> Result<Option<u64>> {
        self.read(|c| {
            Ok(admin::org_settings_value(c)?["session_lifetime_hours"]
                .as_u64()
                .map(|h| h * 3600))
        })
    }

    /// Whether the account must choose a new password at its next sign-in.
    pub fn must_reset_password(&self, user: &str) -> Result<bool> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT force_reset FROM user_security WHERE user = ?1",
                [user],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some_and(|f| f != 0))
        })
    }
}

impl SqliteStorage {
    /// One batch of the file retention purge: a file carried by messages is
    /// deleted once every carrier is older than its conversation's period
    /// (`retention_days` of the conversation, else the workspace's
    /// `retention_files_days`); a pinned message keeps its files. The
    /// value is the number of files removed (a full batch means more may wait).
    pub fn purge_file_retention(&self) -> Result<super::types::Committed<usize>> {
        self.write(|t| {
            let spans: Vec<(String, i64)> = {
                let mut st = t.conn.prepare(
                    "SELECT id, retention_files_days FROM workspaces
                     WHERE retention_files_days IS NOT NULL AND deleted_at IS NULL",
                )?;
                st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<std::result::Result<_, _>>()?
            };
            let mut left = super::jobs::PURGE_BATCH;
            let mut n = 0;
            for (ws, days) in spans {
                if left == 0 {
                    break;
                }
                // A file goes when every message that carries it is older than
                // the period of its own conversation (the conversation's
                // `retention_days` first, else the workspace's file period),
                // measured from when the message was posted. A pinned message
                // keeps its files.
                let ids: Vec<String> = {
                    let mut st = t.conn.prepare(
                        "SELECT f.id FROM files f
                         WHERE f.workspace = ?1 AND f.deleted = 0
                           AND EXISTS (SELECT 1 FROM message_files m WHERE m.file = f.id)
                           AND NOT EXISTS (
                             SELECT 1 FROM message_files m
                               JOIN conversations c ON c.id = m.conversation
                             WHERE m.file = f.id
                               AND (m.ts >= ?2 - MIN(COALESCE(c.retention_days, ?3), 36500) * 86400000000
                                    OR EXISTS (SELECT 1 FROM pins p
                                               WHERE p.conversation = m.conversation AND p.ts = m.ts)))
                         ORDER BY f.created LIMIT ?4",
                    )?;
                    st.query_map(
                        params![ws, ops::i(t.now), days.clamp(1, 36_500), left as i64],
                        |r| r.get(0),
                    )?
                    .collect::<std::result::Result<_, _>>()?
                };
                for id in &ids {
                    super::files::expire_file(t, &ws, id)?;
                }
                count_removed(t, &ws, &ws, "files", ids.len())?;
                left -= ids.len();
                n += ids.len();
            }
            Ok(n)
        })
    }
}

impl SqliteStorage {
    /// A person deactivates their own account. Refused for the last owner of
    /// a workspace (or of the organisation) and for a workspace's primary
    /// owner. Their bots are retired; the caller ends sessions and sockets.
    pub fn deactivate_self(&self, user: &str) -> Result<super::types::Committed<()>> {
        self.write(|t| {
            if super::people::is_deactivated(t.conn, user)? {
                return Ok(());
            }
            for ws in super::people::user_workspaces(t.conn, user)? {
                if ops::workspace_role(t.conn, &ws, user)?.as_deref() != Some("owner") {
                    continue;
                }
                if admin::primary_owner(t.conn, &ws)?.as_deref() == Some(user) {
                    return Err(StoreError::Conflict(
                        "the primary owner cannot deactivate; transfer ownership first".into(),
                    ));
                }
                let others: i64 = t.conn.query_row(
                    "SELECT COUNT(*) FROM memberships m JOIN users u ON u.id = m.user
                     WHERE m.workspace = ?1 AND m.role = 'owner' AND m.user <> ?2
                       AND u.deactivated = 0",
                    [&ws, user],
                    |r| r.get(0),
                )?;
                if others == 0 {
                    return Err(StoreError::Conflict(
                        "the last owner cannot deactivate; transfer ownership first".into(),
                    ));
                }
            }
            if admin::is_org_owner(t.conn, user)? {
                let others: i64 = t.conn.query_row(
                    "SELECT COUNT(*) FROM users WHERE org_role = 'owner' AND id <> ?1
                       AND deactivated = 0",
                    [user],
                    |r| r.get(0),
                )?;
                if others == 0 {
                    return Err(StoreError::Conflict(
                        "the last organisation owner cannot deactivate".into(),
                    ));
                }
            }
            t.conn
                .execute("UPDATE users SET deactivated = 1 WHERE id = ?1", [user])?;
            super::automation::retire_bots_of(t, None, user)?;
            super::people::member_changed(t, user)?;
            super::people::record_deactivated(t, None, user, user, true)?;
            Ok(())
        })
    }
}

/// Conversations of at most this many other members also say who saw a message.
pub const SEEN_WHO_MAX: i64 = 50;

impl SqliteStorage {
    /// How many members have seen a message of a conversation, and for a
    /// small conversation who. It is derived from the read markers
    /// (`last_read`); reading writes nothing extra. The author, and admins who
    /// can read the conversation, may ask; a workspace setting turns it off.
    /// Members who joined after the message are not part of its audience.
    pub fn message_seen(&self, ws: &str, user: &str, conv: &str, ts: u64) -> Result<Value> {
        self.read(|c| {
            let role = ops::require_ws_member(c, ws, user)?;
            ops::require_read(c, ws, user, conv)?;
            if !admin::settings_flag(c, ws, "message_seen_enabled", true)? {
                return Err(StoreError::PolicyForbidden {
                    policy: "message_seen_enabled",
                    message: "Message activity is turned off in this workspace.".into(),
                });
            }
            let found: Option<(Option<String>, Option<i64>, bool)> = c
                .query_row(
                    "SELECT author, thread_root, broadcast FROM messages
                     WHERE conversation = ?1 AND ts = ?2 AND deleted = 0",
                    params![conv, ops::i(ts)],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let (author, root, broadcast) =
                found.ok_or_else(|| StoreError::NotFound("message".into()))?;
            let Some(author) = author else {
                return Err(StoreError::InvalidRequest(
                    "message activity is for messages people wrote".into(),
                ));
            };
            if root.is_some() && !broadcast {
                return Err(StoreError::InvalidRequest(
                    "message activity is for conversation messages, not thread replies".into(),
                ));
            }
            if author != user && !matches!(role.as_str(), "owner" | "admin") {
                return Err(StoreError::Forbidden(
                    "only the author and admins see who has seen a message".into(),
                ));
            }
            let (total, seen): (i64, i64) = c.query_row(
                "SELECT COUNT(*), COALESCE(SUM(CASE WHEN cm.last_read >= ?2 THEN 1 ELSE 0 END), 0)
                 FROM conversation_members cm JOIN users u ON u.id = cm.user
                 WHERE cm.conversation = ?1 AND cm.user <> ?3 AND cm.joined <= ?2
                   AND u.is_bot = 0 AND u.deactivated = 0",
                params![conv, ops::i(ts), author],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let mut out = json!({ "seen_count": seen, "member_count": total });
            if total <= SEEN_WHO_MAX {
                let mut st = c.prepare(
                    "SELECT cm.user FROM conversation_members cm JOIN users u ON u.id = cm.user
                     WHERE cm.conversation = ?1 AND cm.user <> ?3 AND cm.joined <= ?2
                       AND cm.last_read >= ?2 AND u.is_bot = 0 AND u.deactivated = 0
                     ORDER BY cm.user LIMIT ?4",
                )?;
                let who: Vec<String> = st
                    .query_map(params![conv, ops::i(ts), author, SEEN_WHO_MAX + 1], |r| {
                        r.get(0)
                    })?
                    .collect::<std::result::Result<_, _>>()?;
                out["seen_by"] = json!(who);
            }
            Ok(out)
        })
    }
}

/// A new password ends a forced reset.
pub(crate) fn clear_forced_reset(conn: &Connection, user: &str) -> Result<()> {
    conn.execute(
        "UPDATE user_security SET force_reset = 0 WHERE user = ?1",
        params![user],
    )?;
    Ok(())
}

/// What an account action that names no workspace needs: the actor owns the
/// organisation and the target is a person (not a bot) of it.
fn require_org_account_action(conn: &Connection, actor: &str, target: &str) -> Result<()> {
    if !admin::is_org_owner(conn, actor)? {
        return Err(StoreError::Forbidden(
            "only organisation owners may do that".into(),
        ));
    }
    let person: Option<bool> = conn
        .query_row("SELECT is_bot FROM users WHERE id = ?1", [target], |r| {
            r.get(0)
        })
        .optional()?;
    match person {
        Some(false) => refuse_org_owner_target(conn, actor, target),
        _ => Err(StoreError::NotFound("member".into())),
    }
}

/// The rule for an action on the account of `target`: as an administrator of
/// `ws`, or as an organisation owner when it names no workspace.
pub(crate) fn require_account_rule(
    conn: &Connection,
    ws: Option<&str>,
    actor: &str,
    target: &str,
) -> Result<()> {
    match ws {
        Some(w) => require_account_action(conn, w, actor, target).map(|_| ()),
        None => require_org_account_action(conn, actor, target),
    }
}

/// The actor the integration log names for what the command line does.
pub(crate) const OPERATOR: &str = "operator";

/// People listed per page of the accounts in no workspace.
pub const ACCOUNTS_PAGE_MAX: usize = 200;

/// The ids of the devices, and of the tokens and app grants, that ended.
#[derive(Default)]
pub(crate) struct Ended {
    pub(crate) devices: Vec<String>,
    pub(crate) tokens: Vec<String>,
}

impl Ended {
    /// All of them: the sessions whose sockets close.
    pub(crate) fn into_ids(self) -> Vec<String> {
        let mut ids = self.devices;
        ids.extend(self.tokens);
        ids
    }
}

pub(crate) fn end_browser_sessions(conn: &Connection, user: &str) -> Result<()> {
    conn.execute("DELETE FROM web_sessions WHERE user = ?1", [user])?;
    Ok(())
}

/// Ends every browser session, device (with its push registrations) and token
/// of an account.
pub(crate) fn end_all_access(tx: &mut Tx, user: &str, actor: &str) -> Result<Ended> {
    end_browser_sessions(tx.conn, user)?;
    end_access(tx, user, actor, None)
}

/// Ends every device (with its push registrations), token and app grant of an
/// account but the device or token `keep`.
pub(crate) fn end_access(
    tx: &mut Tx,
    user: &str,
    actor: &str,
    keep: Option<&str>,
) -> Result<Ended> {
    let conn = tx.conn;
    let live = |table: &str| -> Result<Vec<String>> {
        let mut st = conn.prepare(&format!(
            "SELECT id FROM {table} WHERE user = ?1 AND revoked = 0 AND id <> ?2"
        ))?;
        Ok(st
            .query_map([user, keep.unwrap_or("")], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?)
    };
    let (devices, pats) = (live("devices")?, live("pats")?);
    for d in &devices {
        super::identity::revoke_device_tx(conn, d)?;
    }
    for p in &pats {
        conn.execute("UPDATE pats SET revoked = 1 WHERE id = ?1", [p])?;
    }
    super::sign_in_records::record_revoked(tx, user, &pats, actor)?;
    // Push registrations a token made carry its id as their session.
    for p in &pats {
        let pushed: Vec<String> = {
            let mut st = conn.prepare("SELECT id FROM push_devices WHERE session = ?1")?;
            st.query_map([p], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?
        };
        for d in pushed {
            conn.execute("DELETE FROM push_devices WHERE id = ?1", [&d])?;
            super::jobs::disarm_prefix(conn, &format!("push:{d}:"))?;
        }
    }
    let mut tokens = pats;
    // Apps acting for the member (user tokens) end with everything else.
    tokens.extend(super::app_grants::revoke_user_tx(tx, user, actor)?);
    Ok(Ended { devices, tokens })
}

/// Ends the access of a person who is in no workspace any more, in the write
/// that removed them. The sockets are closed by the commit path (see
/// [`Committed::ended_access`](super::types::Committed::ended_access)).
pub(crate) fn end_access_if_unplaced(tx: &mut Tx, user: &str, actor: &str) -> Result<bool> {
    let conn = tx.conn;
    let any: i64 = conn.query_row(
        "SELECT COUNT(*) FROM memberships WHERE user = ?1",
        [user],
        |r| r.get(0),
    )?;
    if any > 0 {
        return Ok(false);
    }
    let ids = end_all_access(tx, user, actor)?.into_ids();
    tx.note_ended_access(user, ids);
    Ok(true)
}

impl SqliteStorage {
    /// The people (not bots) who are in no workspace, for organisation
    /// owners: one page after `cursor`, and the cursor of the next.
    pub fn list_accounts_in_no_workspace(
        &self,
        actor: &str,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<(Vec<Value>, Option<String>)> {
        let limit = limit.clamp(1, ACCOUNTS_PAGE_MAX);
        self.read(|c| {
            if !admin::is_org_owner(c, actor)? {
                return Err(StoreError::Forbidden(
                    "only organisation owners may do that".into(),
                ));
            }
            let mut st = c.prepare(
                "SELECT id, handle, display_name, email, deactivated FROM users
                 WHERE is_bot = 0 AND id > ?1
                   AND NOT EXISTS (SELECT 1 FROM memberships m WHERE m.user = users.id)
                 ORDER BY id LIMIT ?2",
            )?;
            let mut rows: Vec<(String, Value)> = st
                .query_map(params![cursor.unwrap_or(""), (limit + 1) as i64], |r| {
                    let id: String = r.get(0)?;
                    Ok((
                        id.clone(),
                        json!({
                            "id": id, "handle": r.get::<_, String>(1)?,
                            "display_name": r.get::<_, String>(2)?,
                            "email": r.get::<_, Option<String>>(3)?,
                            "deactivated": r.get::<_, bool>(4)?,
                        }),
                    ))
                })?
                .collect::<std::result::Result<_, _>>()?;
            let next = if rows.len() > limit {
                rows.truncate(limit);
                rows.last().map(|(id, _)| id.clone())
            } else {
                None
            };
            Ok((rows.into_iter().map(|(_, v)| v).collect(), next))
        })
    }

    /// An organisation owner deactivates or reactivates an account without
    /// naming a workspace. Not themselves; never the primary owner of a
    /// workspace. Bots of a deactivated person are retired.
    pub fn set_account_deactivated(
        &self,
        actor: &str,
        target: &str,
        deactivated: bool,
    ) -> Result<super::types::Committed<()>> {
        self.write(|t| {
            require_org_account_action(t.conn, actor, target)?;
            if actor == target {
                return Err(StoreError::Forbidden(
                    "you cannot deactivate yourself".into(),
                ));
            }
            if deactivated {
                for w in super::people::user_workspaces(t.conn, target)? {
                    if admin::primary_owner(t.conn, &w)?.as_deref() == Some(target) {
                        return Err(StoreError::Forbidden(
                            "the primary owner cannot be deactivated".into(),
                        ));
                    }
                }
            }
            let n = t.conn.execute(
                "UPDATE users SET deactivated = ?2 WHERE id = ?1 AND deactivated <> ?2",
                params![target, deactivated],
            )?;
            if n > 0 {
                if deactivated {
                    super::automation::retire_bots_of(t, None, target)?;
                }
                super::people::member_changed(t, target)?;
                super::people::record_deactivated(t, None, actor, target, deactivated)?;
            }
            Ok(())
        })
    }

    /// Removes the account's authenticator, recovery codes and passkeys, under
    /// the one account rule (`ws` names the workspace the admin acts from; an
    /// organisation owner may leave it out).
    /// Their sessions, devices and tokens end in the same write; the ids of
    /// the devices and tokens are returned so their sockets can be closed.
    pub fn reset_second_factor(
        &self,
        by: &AccountCaller,
        ws: Option<&str>,
        target: &str,
    ) -> Result<super::types::Committed<Vec<String>>> {
        self.write(|t| {
            require_account_rule(t.conn, ws, &by.user, target)?;
            drop_second_factors(t.conn, target)?;
            let ended = end_all_access(t, target, &by.user)?;
            let mut a = on_account(t.conn, by, "second_factor.reset", target)?;
            a.workspace = ws.map(known);
            t.record(a)?;
            Ok(ended.into_ids())
        })
    }

    // The command line is the recovery path: it needs no borrowed actor and
    // no account rule. It runs with the server stopped, so there are no
    // sockets to close; every operator write ends all access in itself.

    /// Operator: removes the account's second factors and ends all access, in
    /// one write.
    pub fn operator_reset_second_factor(&self, user: &str) -> Result<()> {
        self.write(|t| {
            drop_second_factors(t.conn, user)?;
            end_all_access(t, user, OPERATOR)?;
            let by = AccountCaller::operator();
            t.record(on_account(t.conn, &by, "second_factor.reset", user)?)?;
            Ok(())
        })
        .map(|c| c.value)
    }

    /// Operator: deactivates or reactivates an account, in every workspace.
    /// The primary owner of a workspace and an organisation owner may be
    /// deactivated, except the last active organisation owner. Access ends in
    /// the same write.
    pub fn operator_set_deactivated(&self, target: &str, deactivated: bool) -> Result<()> {
        self.write(|t| {
            if deactivated && admin::is_org_owner(t.conn, target)? {
                let others: i64 = t.conn.query_row(
                    "SELECT COUNT(*) FROM users WHERE org_role = 'owner' AND id <> ?1
                       AND deactivated = 0",
                    [target],
                    |r| r.get(0),
                )?;
                if others == 0 {
                    return Err(StoreError::Conflict(
                        "the last organisation owner cannot be deactivated".into(),
                    ));
                }
            }
            let n = t.conn.execute(
                "UPDATE users SET deactivated = ?2 WHERE id = ?1 AND deactivated <> ?2",
                params![target, deactivated],
            )?;
            if n > 0 {
                if deactivated {
                    super::automation::retire_bots_of(t, None, target)?;
                }
                super::people::member_changed(t, target)?;
                let action = if deactivated {
                    "member.deactivated"
                } else {
                    "member.reactivated"
                };
                let done = admin_action(action, Actor::Operator, None, ("member", target), &[]);
                t.record(only_ids(done))?;
            }
            if deactivated {
                end_all_access(t, target, OPERATOR)?;
            }
            Ok(())
        })
        .map(|c| c.value)
    }
}

/// Removes the account's authenticator, recovery codes and passkeys.
fn drop_second_factors(conn: &Connection, user: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM credentials WHERE user = ?1 AND kind IN ('totp', 'recovery')",
        [user],
    )?;
    conn.execute("DELETE FROM passkeys WHERE user = ?1", [user])?;
    Ok(())
}
