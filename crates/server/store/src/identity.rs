//! Identity storage: credentials, OAuth codes, devices and
//! tokens, browser sessions, one-time tokens, invites and sign-up settings.
//!
//! Every secret (token, code, invite, cookie) arrives here already hashed
//! (SHA-256 hex); nothing in this module sees a plaintext secret except the
//! password hash string and the TOTP credential, which the auth layer builds.
//! Methods are blocking, like the rest of the store.

use std::net::IpAddr;

use crate::db::{Connection, OptionalExtension, params};
use parla_server_ext::{Actor, NewAction};
use protocol::Id;

use super::account_records::{self, AccountCaller};
use super::actions::{admin_action, only_ids};
use super::clock::{new_id, prefix};
use super::error::{Result, StoreError};
use super::ops::{self, Tx, i, u};
use super::sign_in_records;
use super::sqlite::SqliteStorage;
use super::types::{Committed, NewUser, User};

const SEC: u64 = 1_000_000;
/// Used codes are kept this long so a replay still revokes what they issued.
const CODE_KEEP: u64 = 600 * SEC;
/// A device's `last_seen` is written at most this often.
pub const LAST_SEEN_GRAIN: u64 = 300 * SEC;
/// Revoked devices are removed after this long.
const REVOKED_KEEP: u64 = 30 * 24 * 3600 * SEC;
/// Anonymous browser sessions kept at most (oldest go first).
const ANON_SESSION_CAP: i64 = 10_000;
/// One-time tokens of one kind kept at most.
const AUTH_TOKEN_CAP: i64 = 10_000;

#[derive(Clone, Debug)]
pub struct DeviceRow {
    pub id: Id,
    pub user: Id,
    pub name: String,
    pub kind: String,
    pub created: u64,
    pub last_seen: Option<u64>,
    pub revoked: bool,
    /// The device's call identity key (D 7.1), base64url, once registered.
    pub call_identity: Option<String>,
}

/// The outcome of [`SqlStorage::set_call_identity`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetCallIdentity {
    /// The device had no key and now has this one.
    Set,
    /// It already had exactly this key.
    Unchanged,
    /// It has another key: changing it needs a new device.
    Conflict,
    /// No such device of this user (or it is revoked).
    NoDevice,
}

/// What a stored token hash stands for.
#[derive(Clone, Debug)]
pub struct TokenInfo {
    pub kind: String,
    pub device: Id,
    pub user: Id,
    pub scope: String,
    pub expires: Option<u64>,
    pub used: bool,
    pub device_revoked: bool,
    pub user_deactivated: bool,
    pub last_seen: Option<u64>,
}

pub struct NewCode<'a> {
    pub hash: &'a str,
    pub user: &'a str,
    pub challenge: &'a str,
    pub redirect: &'a str,
    pub client: &'a str,
    pub scope: &'a str,
    pub expires: u64,
    /// How the member signed in (`password`, `passkey`, ...).
    pub method: &'a str,
    /// The user scopes an app asked for (empty for a sign-in or a bot install).
    pub user_scopes: &'a str,
    /// Where the member approved, for the action record.
    pub source_ip: Option<IpAddr>,
}

#[derive(Clone, Debug)]
pub struct CodeRow {
    pub user: Id,
    pub challenge: String,
    pub redirect: String,
    pub client: String,
    pub scope: String,
    pub method: String,
    pub user_scopes: String,
}

#[derive(Debug)]
pub enum TakeCode {
    Ok(CodeRow),
    /// Redeemed before: whatever it issued has been revoked.
    Reused {
        device: Option<Id>,
        user: Id,
    },
    Expired,
    Unknown,
    /// An app's code whose approver was deactivated or removed from the
    /// workspace after approving, also when they are back.
    Withdrawn {
        user: Id,
    },
}

/// `oauth_codes.used` of a code that lost its force before it issued anything
/// (0 is a fresh code, 1 a redeemed one).
const CODE_WITHDRAWN: i64 = 2;

/// Ends the codes with which `user` let apps in (of `ws`, or of every
/// workspace) and that have issued nothing yet, redeemed ones included: their
/// exchange may still be under way.
pub(crate) fn withdraw_app_codes(conn: &Connection, ws: Option<&str>, user: &str) -> Result<()> {
    conn.execute(
        "UPDATE oauth_codes SET used = ?3 WHERE user = ?1 AND device IS NULL AND client IN
           (SELECT id FROM integration_clients WHERE ?2 IS NULL OR workspace = ?2)",
        params![user, ws, CODE_WITHDRAWN],
    )?;
    Ok(())
}

/// Why nothing may be let in for `user` now, in words for an administrator:
/// the account is deactivated, or is not in `ws` (when one is given). Asked in
/// the transaction that writes, or a deactivation could commit in between.
pub(crate) fn access_ended(
    conn: &Connection,
    ws: Option<&str>,
    user: &str,
) -> Result<Option<&'static str>> {
    if super::people::is_deactivated(conn, user)? {
        return Ok(Some("the account is deactivated"));
    }
    match ws {
        Some(ws) if ops::workspace_role(conn, ws, user)?.is_none() => {
            Ok(Some("the person is no longer a member of the workspace"))
        }
        _ => Ok(None),
    }
}

/// The check of an app's code exchange, in the transaction that lets the app
/// in: `user` is active, is a member of `ws`, and has been since they approved.
pub(crate) fn require_app_approver(
    conn: &Connection,
    ws: &str,
    user: &str,
    code_hash: &str,
) -> Result<()> {
    let withdrawn: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM oauth_codes WHERE hash = ?1 AND used = ?2)",
        params![code_hash, CODE_WITHDRAWN],
        |r| r.get(0),
    )?;
    if withdrawn || access_ended(conn, Some(ws), user)?.is_some() {
        return Err(StoreError::Gone("the approval".into()));
    }
    Ok(())
}

pub struct NewSession<'a> {
    pub user: &'a str,
    pub device_name: &'a str,
    pub device_kind: &'a str,
    pub scope: &'a str,
    pub access_hash: &'a str,
    pub access_expires: u64,
    pub refresh_hash: &'a str,
    pub refresh_expires: u64,
    /// The authorisation code this sign-in redeemed.
    pub code_hash: Option<&'a str>,
    /// Where the sign-in came from and how, for the member's sign-in records.
    pub address: &'a str,
    pub method: &'a str,
    /// The full address, for the action record.
    pub source_ip: Option<IpAddr>,
}

/// The session behind an open socket (see [`SqliteStorage::sessions_open`]).
pub struct SocketSession {
    /// The hash of the access token it was opened with.
    pub access_hash: String,
    pub device: Id,
    pub user: Id,
    pub workspace: Id,
}

/// What the store says at once about an open socket (see
/// [`SqliteStorage::sessions_open`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// The session, the account and the membership stand.
    Session,
    /// The account and the membership stand, but the store knows no such open
    /// session: a personal, app or development token, or a session that was
    /// refreshed, expired or ended. The token needs a closer look.
    Person,
    /// All of it needs a closer look.
    Unclear,
}

#[derive(Clone, Copy)]
pub struct NewTokens<'a> {
    pub access_hash: &'a str,
    pub access_expires: u64,
    pub refresh_hash: &'a str,
    pub refresh_expires: u64,
}

#[derive(Debug)]
pub enum Rotated {
    Ok {
        device: Id,
        user: Id,
        scope: String,
    },
    /// An already rotated refresh token came back: the device is revoked.
    Reused {
        device: Id,
        user: Id,
    },
    Expired,
    Invalid,
}

#[derive(Clone, Debug)]
pub struct WebSession {
    pub csrf: String,
    pub user: Option<Id>,
    pub stage: String,
    pub authz: Option<String>,
    pub extra: Option<String>,
    pub expires: u64,
}

/// The browser session that takes the place of another one.
pub struct NewWebSession<'a> {
    pub id_hash: &'a str,
    pub csrf: &'a str,
    pub user: Option<&'a str>,
    pub stage: &'a str,
    pub authz: Option<&'a str>,
    pub extra: Option<&'a str>,
    pub expires: u64,
}

#[derive(Clone, Debug)]
pub struct InviteRow {
    pub id: Id,
    pub workspace: Id,
    pub email: Option<String>,
    pub role: String,
    pub expires: u64,
    pub max_uses: u32,
    pub uses: u32,
    pub revoked: bool,
    pub created_by: Option<Id>,
    pub created: u64,
    /// Conversations the invite adds the new member to (at most
    /// [`MAX_INVITE_CONVERSATIONS`]).
    pub conversations: Vec<Id>,
    /// `multi` or `single` (a guest of one conversation).
    pub guest_kind: String,
    /// A personal note of the inviter, shown in the invitation mail.
    pub message: Option<String>,
    /// For a guest invite, when the guest account ends.
    pub guest_expires: Option<u64>,
}

/// The longest personal note of an invite, characters.
pub const MAX_INVITE_NOTE: usize = 500;

/// The most conversations one invite may name.
pub const MAX_INVITE_CONVERSATIONS: usize = 20;

#[derive(Default)]
pub struct NewInvite<'a> {
    pub workspace: &'a str,
    pub email: Option<&'a str>,
    pub role: &'a str,
    pub token_hash: &'a str,
    pub expires: u64,
    pub max_uses: u32,
    pub created_by: &'a str,
    pub conversations: &'a [Id],
    /// `multi` (the default) or `single`.
    pub guest_kind: &'a str,
    /// A personal note for the mail (at most [`MAX_INVITE_NOTE`] characters).
    pub message: Option<&'a str>,
    /// For a guest invite, when the guest account ends (a time ahead).
    pub guest_expires: Option<u64>,
}

fn opt_u(v: Option<i64>) -> Option<u64> {
    v.map(u)
}

/// Drops the oldest anonymous browser sessions past the global cap.
fn cap_anon_sessions(conn: &Connection) -> Result<()> {
    conn.execute(
        "DELETE FROM web_sessions WHERE stage = 'anon' AND id_hash IN
           (SELECT id_hash FROM web_sessions WHERE stage = 'anon'
            ORDER BY created DESC, rowid DESC LIMIT -1 OFFSET ?1)",
        [ANON_SESSION_CAP],
    )?;
    Ok(())
}

pub(crate) fn revoke_device_tx(conn: &Connection, device: &str) -> Result<()> {
    conn.execute("UPDATE devices SET revoked = 1 WHERE id = ?1", [device])?;
    conn.execute("DELETE FROM device_activity WHERE device = ?1", [device])?;
    // Push devices the session registered go with it.
    let pushed: Vec<String> = {
        let mut st = conn.prepare("SELECT id FROM push_devices WHERE session = ?1")?;
        st.query_map([device], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for d in pushed {
        conn.execute("DELETE FROM push_devices WHERE id = ?1", [&d])?;
        super::jobs::disarm_prefix(conn, &format!("push:{d}:"))?;
    }
    Ok(())
}

/// Stores a one-time token; expired ones go, and the oldest over the limit.
pub(crate) fn put_auth_token(
    t: &ops::Tx,
    hash: &str,
    kind: &str,
    user: Option<&str>,
    payload: &str,
    expires: u64,
) -> Result<()> {
    t.conn
        .execute("DELETE FROM auth_tokens WHERE expires < ?1", [i(t.now)])?;
    t.conn.execute(
        "INSERT INTO auth_tokens (hash, kind, user, payload, expires)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![hash, kind, user, payload, i(expires)],
    )?;
    t.conn.execute(
        "DELETE FROM auth_tokens WHERE kind = ?1 AND hash IN
           (SELECT hash FROM auth_tokens WHERE kind = ?1
            ORDER BY expires DESC, rowid DESC LIMIT -1 OFFSET ?2)",
        params![kind, AUTH_TOKEN_CAP],
    )?;
    Ok(())
}

fn device_row(r: &crate::db::Row) -> rusqlite::Result<DeviceRow> {
    Ok(DeviceRow {
        id: r.get(0)?,
        user: r.get(1)?,
        name: r.get(2)?,
        kind: r.get(3)?,
        created: u(r.get(4)?),
        last_seen: opt_u(r.get(5)?),
        revoked: r.get::<_, i64>(6)? != 0,
        call_identity: r.get(7)?,
    })
}

const DEVICE_COLS: &str = "id, user, name, kind, created, last_seen, revoked, call_identity";

/// Seconds a resent invite waits before it may be sent again.
pub const RESEND_COOLDOWN_S: u64 = 60;

/// The outcome of [`SqlStorage::resend_invite`].
#[derive(Debug)]
pub enum Resent {
    Sent(Box<InviteRow>),
    /// Too soon: seconds to wait.
    Wait(u64),
}

pub(super) fn invite_row(r: &crate::db::Row) -> rusqlite::Result<InviteRow> {
    Ok(InviteRow {
        id: r.get(0)?,
        workspace: r.get(1)?,
        email: r.get(2)?,
        role: r.get(3)?,
        expires: u(r.get(4)?),
        max_uses: r.get::<_, i64>(5)?.max(0) as u32,
        uses: r.get::<_, i64>(6)?.max(0) as u32,
        revoked: r.get::<_, i64>(7)? != 0,
        created_by: r.get(8)?,
        created: u(r.get(9)?),
        conversations: serde_json::from_str(&r.get::<_, String>(10)?).unwrap_or_default(),
        guest_kind: r.get(11)?,
        message: r.get(12)?,
        guest_expires: opt_u(r.get(13)?),
    })
}

pub(super) const INVITE_COLS: &str = "id, workspace, email, role, expires, max_uses, uses, revoked, created_by, created, conversations_json, guest_kind, message, guest_expires";

fn insert_tokens(
    conn: &Connection,
    device: &str,
    scope: &str,
    t: &NewTokens<'_>,
    rotated_from: Option<&str>,
    now: u64,
) -> Result<()> {
    conn.execute(
        "INSERT INTO tokens (hash, device, kind, scope, expires, rotated_from, created)
         VALUES (?1, ?2, 'access', ?3, ?4, NULL, ?5)",
        params![t.access_hash, device, scope, i(t.access_expires), i(now)],
    )?;
    conn.execute(
        "INSERT INTO tokens (hash, device, kind, scope, expires, rotated_from, created)
         VALUES (?1, ?2, 'refresh', ?3, ?4, ?5, ?6)",
        params![
            t.refresh_hash,
            device,
            scope,
            i(t.refresh_expires),
            rotated_from,
            i(now)
        ],
    )?;
    Ok(())
}

fn make_account(
    t: &mut ops::Tx<'_>,
    ws: &str,
    new: NewUser,
    ws_role: &str,
    password_hash: Option<&str>,
    defaults: bool,
) -> Result<User> {
    let user = ops::create_user(t, new)?;
    ops::add_workspace_member_with(t, ws, &user.id, ws_role, defaults)?;
    if let Some(p) = password_hash {
        t.conn.execute(
            "INSERT INTO credentials (user, kind, data, created) VALUES (?1, 'password', ?2, ?3)",
            params![user.id, p, i(t.now)],
        )?;
    }
    Ok(user)
}

/// A person made their own account in `ws`.
fn record_sign_up(
    t: &mut ops::Tx<'_>,
    ws: &str,
    user: &str,
    method: &str,
    source_ip: Option<IpAddr>,
) -> Result<()> {
    let mut a = account_records::account_created(user, method, source_ip);
    a.workspace = Some(sign_in_records::known(ws));
    t.record(a)?;
    Ok(())
}

/// Something the command line did to an account.
fn by_operator(action: &str, user: &str) -> NewAction {
    let id = sign_in_records::known(user);
    NewAction::new(action, Actor::Operator, "account", id)
}

fn insert_invite(t: &mut Tx, n: &NewInvite<'_>) -> Result<InviteRow> {
    ops::workspace_info(t.conn, n.workspace)?;
    check_invite_conversations(t, n)?;
    let id = new_id("inv_");
    let email = n
        .email
        .map(|e| e.trim().to_lowercase())
        .filter(|e| !e.is_empty());
    t.conn.execute(
        "INSERT INTO invites (id, workspace, email, role, token_hash, expires, max_uses,
                              uses, revoked, created_by, created, conversations_json,
                              guest_kind, message, guest_expires)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, 0, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            id,
            n.workspace,
            email,
            n.role,
            n.token_hash,
            i(n.expires),
            n.max_uses,
            n.created_by,
            i(t.now),
            serde_json::to_string(n.conversations).unwrap_or_else(|_| "[]".into()),
            if n.guest_kind == "single" {
                "single"
            } else {
                "multi"
            },
            n.message.filter(|m| !m.is_empty()),
            n.guest_expires.map(i)
        ],
    )?;
    Ok(t.conn.query_row(
        &format!("SELECT {INVITE_COLS} FROM invites WHERE id = ?1"),
        [&id],
        invite_row,
    )?)
}

/// The conversations an invite names: each must exist, be a channel or a
/// private channel that is not archived, and the inviter must be allowed to
/// add people to it (a member of it, or an admin for a public channel; the
/// `invite` policy decides for a private one). A conversation the inviter
/// cannot see is `not found`.
fn check_invite_conversations(t: &mut ops::Tx<'_>, n: &NewInvite<'_>) -> Result<()> {
    if n.conversations.len() > MAX_INVITE_CONVERSATIONS {
        return Err(StoreError::InvalidRequest(format!(
            "an invite names at most {MAX_INVITE_CONVERSATIONS} conversations"
        )));
    }
    if n.conversations.is_empty() {
        return Ok(());
    }
    let role = ops::require_ws_member(t.conn, n.workspace, n.created_by)?;
    if role == "guest" {
        return Err(StoreError::Forbidden("guests cannot invite people".into()));
    }
    let admin = matches!(role.as_str(), "owner" | "admin");
    for c in n.conversations {
        let row = ops::conv_row(t.conn, n.workspace, c)?;
        let member = ops::is_conv_member(t.conn, c, n.created_by)?;
        if matches!(row.kind.as_str(), "direct" | "group") {
            return Err(StoreError::InvalidRequest(
                "an invite cannot name a direct conversation".into(),
            ));
        }
        if row.kind == "private" && !member {
            return Err(StoreError::NotFound("conversation".into()));
        }
        if !member && !admin {
            return Err(StoreError::Forbidden(
                "join the conversation before inviting people to it".into(),
            ));
        }
        if row.kind == "private" {
            super::admin::require_policy(t.conn, n.workspace, n.created_by, "invite")?;
        }
        if row.archived {
            return Err(StoreError::Conflict("the conversation is archived".into()));
        }
    }
    Ok(())
}

/// What accepting an invite does besides adding the member: the conversations
/// to join, whether the workspace's default channels come too and whether the
/// guest is limited to one conversation.
pub(crate) struct InviteJoin {
    pub live: Vec<Id>,
    pub single: bool,
    pub defaults: bool,
}

/// Whether the creator of `inv` may still add people to `conv`: the checks of
/// creation, run again at acceptance (the creator may have left a private
/// channel, lost the `invite` policy, or the channel may have changed).
fn creator_may_add(conn: &Connection, inv: &InviteRow, conv: &str) -> Result<bool> {
    let Some(by) = inv.created_by.as_deref() else {
        return Ok(false);
    };
    let Some(role) = ops::workspace_role(conn, &inv.workspace, by)? else {
        return Ok(false);
    };
    if role == "guest" {
        return Ok(false);
    }
    let Ok(row) = ops::conv_row(conn, &inv.workspace, conv) else {
        return Ok(false);
    };
    if row.archived || !matches!(row.kind.as_str(), "channel" | "private") {
        return Ok(false);
    }
    let member = ops::is_conv_member(conn, conv, by)?;
    let admin = matches!(role.as_str(), "owner" | "admin");
    if (row.kind == "private" && !member) || (!member && !admin) {
        return Ok(false);
    }
    if row.kind == "private"
        && super::admin::require_policy(conn, &inv.workspace, by, "invite").is_err()
    {
        return Ok(false);
    }
    Ok(true)
}

/// Conversations an invite names replace the defaults for a guest and come on
/// top of them for anyone else. Ones the creator could no longer add people to
/// (archived, gone, left, policy changed) are skipped.
pub(crate) fn plan_invite_join(conn: &Connection, inv: &InviteRow) -> Result<InviteJoin> {
    let mut live: Vec<Id> = vec![];
    for c in &inv.conversations {
        if creator_may_add(conn, inv, c)? {
            live.push(c.clone());
        }
    }
    let single = inv.role == "guest" && inv.guest_kind == "single";
    if single && live.is_empty() {
        return Err(StoreError::Gone("invite".into()));
    }
    let defaults = !(inv.role == "guest" && !inv.conversations.is_empty());
    Ok(InviteJoin {
        live,
        single,
        defaults,
    })
}

/// Records the guest limits of the new member and adds them to the invite's
/// conversations.
pub(crate) fn finish_invite_join(
    t: &mut ops::Tx<'_>,
    inv: &InviteRow,
    plan: &InviteJoin,
    user: &str,
) -> Result<()> {
    if inv.role == "guest" {
        t.conn.execute(
            "UPDATE memberships SET guest_kind = ?3, guest_conv = ?4
             WHERE workspace = ?1 AND user = ?2",
            params![
                inv.workspace,
                user,
                if plan.single { "single" } else { "multi" },
                if plan.single {
                    plan.live.first().cloned()
                } else {
                    None
                }
            ],
        )?;
    }
    // A guest invite with an end date: the account ends then, by a job.
    if inv.role == "guest"
        && let Some(end) = inv.guest_expires
    {
        if end <= t.now {
            return Err(StoreError::Gone("invite".into()));
        }
        t.conn.execute(
            "UPDATE memberships SET expires = ?3 WHERE workspace = ?1 AND user = ?2",
            params![inv.workspace, user, i(end)],
        )?;
        super::admin::arm_guest_expiry(t, &inv.workspace, user, Some(end))?;
    }
    super::convs::join_listed(t, &inv.workspace, user, &plan.live)
}

impl SqliteStorage {
    // ---- users ----

    pub fn user_count(&self) -> Result<u64> {
        self.read(|c| {
            Ok(c.query_row("SELECT COUNT(*) FROM users", [], |r| r.get::<_, i64>(0))? as u64)
        })
    }

    /// A person who may sign in by handle or email: like
    /// [`find_user_by_login`](Self::find_user_by_login), never a bot.
    pub fn find_signin_user(&self, login: &str) -> Result<Option<User>> {
        Ok(self.find_user_by_login(login)?.filter(|u| !u.is_bot))
    }

    /// A user by handle (any case) or email, or `None`.
    pub fn find_user_by_login(&self, login: &str) -> Result<Option<User>> {
        let l = login.trim().to_lowercase();
        self.read(|c| {
            let id: Option<String> = c
                .query_row(
                    "SELECT id FROM users WHERE lower(handle) = ?1 OR email = ?1
                     ORDER BY created LIMIT 1",
                    [&l],
                    |r| r.get(0),
                )
                .optional()?;
            id.map(|id| ops::get_user(c, &id)).transpose()
        })
    }

    /// Creates the first workspace and its owner, only on an empty database
    /// (`conflict` once any user exists). Returns the owner and the workspace id.
    pub fn setup_owner(
        &self,
        workspace_name: &str,
        new: NewUser,
        password_hash: &str,
        source_ip: Option<IpAddr>,
    ) -> Result<Committed<(User, Id)>> {
        self.first_owner(workspace_name, new, password_hash, |owner| {
            sign_in_records::by_account("setup.completed", owner, source_ip)
        })
    }

    /// Operator: [`setup_owner`](Self::setup_owner) from the command line.
    pub fn operator_setup_owner(
        &self,
        workspace_name: &str,
        new: NewUser,
        password_hash: &str,
    ) -> Result<Committed<(User, Id)>> {
        self.first_owner(workspace_name, new, password_hash, |owner| {
            by_operator("setup.completed", owner)
        })
    }

    fn first_owner(
        &self,
        workspace_name: &str,
        new: NewUser,
        password_hash: &str,
        record: impl FnOnce(&str) -> NewAction + Send,
    ) -> Result<Committed<(User, Id)>> {
        self.write(|t| {
            let n: i64 = t
                .conn
                .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
            if n > 0 {
                return Err(StoreError::Conflict("setup was already completed".into()));
            }
            let ws = ops::create_workspace(t, workspace_name)?;
            let user = make_account(t, &ws.id, new, "owner", Some(password_hash), true)?;
            let mut a = record(&user.id);
            a.workspace = Some(sign_in_records::known(&ws.id));
            t.record(a)?;
            Ok((user, ws.id))
        })
    }

    /// Operator: another owner, who signs in with the password.
    pub fn operator_create_owner(
        &self,
        ws: &str,
        new: NewUser,
        password_hash: &str,
    ) -> Result<Committed<User>> {
        self.write(|t| {
            let user = make_account(t, ws, new, "owner", None, true)?;
            let sealed = self.seal_credential(&user.id, "password", password_hash)?;
            account_records::put_password(t, &user.id, &sealed)?;
            let a = by_operator("account.created", &user.id);
            let mut a = sign_in_records::with_method(a, "password");
            a.workspace = Some(sign_in_records::known(ws));
            t.record(a)?;
            Ok(user)
        })
    }

    /// A new member through open sign-up.
    pub fn create_account(
        &self,
        ws: &str,
        new: NewUser,
        password_hash: &str,
        source_ip: Option<IpAddr>,
    ) -> Result<Committed<User>> {
        self.write(|t| {
            let user = make_account(t, ws, new, "member", Some(password_hash), true)?;
            record_sign_up(t, ws, &user.id, "password", source_ip)?;
            Ok(user)
        })
    }

    /// A new member who signs in with `method` instead of a password. An address
    /// nobody checked is marked, so it never satisfies an invitation that is
    /// bound to an address.
    pub fn create_account_without_password(
        &self,
        ws: &str,
        new: NewUser,
        email_verified: bool,
        method: &str,
    ) -> Result<Committed<User>> {
        self.write(|t| {
            let user = make_account(t, ws, new, "member", None, true)?;
            if user.email.is_some() && !email_verified {
                t.conn.execute(
                    "INSERT INTO credentials (user, kind, data, created)
                     VALUES (?1, 'email_unverified', '1', ?2)",
                    params![user.id, i(t.now)],
                )?;
            }
            record_sign_up(t, ws, &user.id, method, None)?;
            Ok(user)
        })
    }

    // ---- credentials ----

    pub fn credential(&self, user: &str, kind: &str) -> Result<Option<String>> {
        let stored: Option<String> = self.read(|c| {
            Ok(c.query_row(
                "SELECT data FROM credentials WHERE user = ?1 AND kind = ?2 ORDER BY rowid DESC LIMIT 1",
                [user, kind],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        let Some(stored) = stored else {
            return Ok(None);
        };
        let plain = self.open_credential(user, kind, &stored)?;
        if self.credential_needs_seal(kind, &stored) {
            // A secret written before encryption was turned on: seal it now.
            let _ = self.set_credential(user, kind, &plain);
        }
        Ok(Some(plain))
    }

    /// Replaces every row of `kind` of the user with one.
    pub fn set_credential(&self, user: &str, kind: &str, data: &str) -> Result<()> {
        let data = &self.seal_credential(user, kind, data)?;
        self.write(|t| {
            t.conn.execute(
                "DELETE FROM credentials WHERE user = ?1 AND kind = ?2",
                [user, kind],
            )?;
            t.conn.execute(
                "INSERT INTO credentials (user, kind, data, created) VALUES (?1, ?2, ?3, ?4)",
                params![user, kind, data, i(t.now)],
            )?;
            if kind == "password" {
                super::account_controls::clear_forced_reset(t.conn, user)?;
            }
            Ok(())
        })
        .map(|c| c.value)
    }

    pub fn delete_credentials(&self, user: &str, kind: &str) -> Result<()> {
        self.write(|t| {
            t.conn.execute(
                "DELETE FROM credentials WHERE user = ?1 AND kind = ?2",
                [user, kind],
            )?;
            Ok(())
        })
        .map(|c| c.value)
    }

    /// Deletes the row with exactly this data; true when there was one.
    pub fn consume_credential(&self, user: &str, kind: &str, data: &str) -> Result<bool> {
        self.write(|t| {
            Ok(t.conn.execute(
                "DELETE FROM credentials WHERE user = ?1 AND kind = ?2 AND data = ?3",
                [user, kind, data],
            )? > 0)
        })
        .map(|c| c.value)
    }

    pub fn count_credentials(&self, user: &str, kind: &str) -> Result<u64> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM credentials WHERE user = ?1 AND kind = ?2",
                [user, kind],
                |r| r.get::<_, i64>(0),
            )? as u64)
        })
    }

    /// Records `step` as used for the user's TOTP credential: false when the
    /// step is not newer than the last used one (replay), when there is no
    /// credential, or when it is unconfirmed and `confirming` is false. With
    /// `confirming` the credential becomes confirmed.
    pub fn totp_advance(&self, user: &str, step: u64, confirming: bool) -> Result<bool> {
        self.write(|t| self.advance_totp(t, user, step, confirming))
            .map(|c| c.value)
    }

    pub(crate) fn advance_totp(
        &self,
        t: &ops::Tx,
        user: &str,
        step: u64,
        confirming: bool,
    ) -> Result<bool> {
        let data: Option<String> = t
            .conn
            .query_row(
                "SELECT data FROM credentials WHERE user = ?1 AND kind = 'totp'",
                [user],
                |r| r.get(0),
            )
            .optional()?;
        let Some(data) = data else { return Ok(false) };
        let data = self.open_credential(user, "totp", &data)?;
        let mut v: serde_json::Value = serde_json::from_str(&data)?;
        let confirmed = v["confirmed"].as_bool().unwrap_or(false);
        if !confirmed && !confirming {
            return Ok(false);
        }
        if confirmed && confirming {
            return Ok(false);
        }
        let last = v["last_step"].as_u64().unwrap_or(0);
        if step <= last {
            return Ok(false);
        }
        v["last_step"] = step.into();
        if confirming {
            v["confirmed"] = true.into();
        }
        t.conn.execute(
            "UPDATE credentials SET data = ?2 WHERE user = ?1 AND kind = 'totp'",
            params![user, self.seal_credential(user, "totp", &v.to_string())?],
        )?;
        Ok(true)
    }

    // ---- authorisation codes ----

    /// Stores a code, with the record that it was issued. `Gone` when the
    /// account is deactivated or, for an app's code, no longer in the app's
    /// workspace.
    pub fn put_code(&self, c: &NewCode<'_>) -> Result<Committed<()>> {
        self.write(|t| {
            let app_ws: Option<String> = t
                .conn
                .query_row(
                    "SELECT workspace FROM integration_clients WHERE id = ?1",
                    [c.client],
                    |r| r.get(0),
                )
                .optional()?;
            if access_ended(t.conn, app_ws.as_deref(), c.user)?.is_some() {
                return Err(StoreError::Gone("the account's access".into()));
            }
            t.conn.execute(
                "DELETE FROM oauth_codes WHERE expires < ?1",
                [i(t.now.saturating_sub(CODE_KEEP))],
            )?;
            t.conn.execute(
                "INSERT INTO oauth_codes (hash, user, challenge, redirect, expires, client, scope, created, method, user_scopes)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    c.hash,
                    c.user,
                    c.challenge,
                    c.redirect,
                    i(c.expires),
                    c.client,
                    c.scope,
                    i(t.now),
                    c.method,
                    c.user_scopes
                ],
            )?;
            t.record(sign_in_records::code_issued(c.user, c.method, c.source_ip))?;
            Ok(())
        })
    }

    /// Records the token an integration code issued, so a reused code revokes it.
    pub fn link_code_token(&self, hash: &str, token: &str) -> Result<()> {
        self.write(|t| {
            t.conn.execute(
                "UPDATE oauth_codes SET device = ?2 WHERE hash = ?1",
                [hash, token],
            )?;
            Ok(())
        })
        .map(|_| ())
    }

    /// Redeems a code. A second redemption revokes the device the first one
    /// created, and that is recorded with `source_ip`. The code is spent even
    /// when the caller then refuses it.
    pub fn take_code(&self, hash: &str, source_ip: Option<IpAddr>) -> Result<Committed<TakeCode>> {
        self.write(|t| {
            let row = t
                .conn
                .query_row(
                    "SELECT user, challenge, redirect, client, scope, used, device, expires, method, user_scopes
                     FROM oauth_codes WHERE hash = ?1",
                    [hash],
                    |r| {
                        Ok((
                            CodeRow {
                                user: r.get(0)?,
                                challenge: r.get(1)?,
                                redirect: r.get(2)?,
                                client: r.get(3)?,
                                scope: r.get(4)?,
                                method: r.get(8)?,
                                user_scopes: r.get(9)?,
                            },
                            r.get::<_, i64>(5)?,
                            r.get::<_, Option<String>>(6)?,
                            u(r.get(7)?),
                        ))
                    },
                )
                .optional()?;
            let Some((code, used, device, expires)) = row else {
                return Ok(TakeCode::Unknown);
            };
            if used == CODE_WITHDRAWN {
                return Ok(TakeCode::Withdrawn { user: code.user });
            }
            if used != 0 {
                if let Some(d) = &device {
                    revoke_device_tx(t.conn, d)?;
                    // An integration code links to the token it issued.
                    let bot: Option<(String, String)> = t
                        .conn
                        .query_row(
                            "SELECT b.workspace, b.id FROM pats p JOIN bots b ON b.id = p.user
                             WHERE p.id = ?1 AND p.revoked = 0",
                            [d],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    t.conn
                        .execute("UPDATE pats SET revoked = 1 WHERE id = ?1", [d])?;
                    if let Some((ws, bot)) = bot {
                        let name = "token.revoked";
                        super::automation::record_token(t, name, &code.user, &ws, &bot, d)?;
                    }
                    // ... and so does a user token (protocol 9.13a).
                    super::app_grants::revoke_tx(t, d, &code.user)?;
                }
                t.record(sign_in_records::exchange_reused(
                    &code.user,
                    device.as_deref(),
                    "authorization_code",
                    "code_reused",
                    source_ip,
                ))?;
                return Ok(TakeCode::Reused {
                    device,
                    user: code.user,
                });
            }
            t.conn
                .execute("UPDATE oauth_codes SET used = 1 WHERE hash = ?1", [hash])?;
            if expires < t.now {
                return Ok(TakeCode::Expired);
            }
            Ok(TakeCode::Ok(code))
        })
    }

    // ---- devices and tokens ----

    /// Creates a device with its first access and refresh token, and the
    /// record of the exchange. `Gone` when the account is deactivated.
    pub fn issue_session(&self, s: &NewSession<'_>) -> Result<Committed<DeviceRow>> {
        self.write(|t| {
            if access_ended(t.conn, None, s.user)?.is_some() {
                return Err(StoreError::Gone("the account's access".into()));
            }
            let id = new_id(prefix::DEVICE);
            let name: String = s.device_name.chars().take(80).collect();
            let kind: String = s.device_kind.chars().take(32).collect();
            t.conn.execute(
                "INSERT INTO devices (id, user, name, kind, created, last_seen, revoked)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5, 0)",
                params![id, s.user, name, kind, i(t.now)],
            )?;
            insert_tokens(
                t.conn,
                &id,
                s.scope,
                &NewTokens {
                    access_hash: s.access_hash,
                    access_expires: s.access_expires,
                    refresh_hash: s.refresh_hash,
                    refresh_expires: s.refresh_expires,
                },
                None,
                t.now,
            )?;
            if let Some(code) = s.code_hash {
                t.conn.execute(
                    "UPDATE oauth_codes SET device = ?2 WHERE hash = ?1",
                    [code, &id],
                )?;
            }
            super::access_logs::record_sign_in(
                t.conn,
                t.now,
                s.user,
                s.address,
                s.device_name,
                s.method,
            )?;
            t.record(sign_in_records::exchange_completed(
                s.user,
                &id,
                s.method,
                s.source_ip,
            ))?;
            // Housekeeping, bounded by what one sign-in touches.
            let old = i(t.now.saturating_sub(REVOKED_KEEP));
            t.conn.execute(
                "DELETE FROM tokens WHERE device IN
                   (SELECT id FROM devices WHERE revoked = 1 AND created < ?1)",
                [old],
            )?;
            t.conn.execute(
                "DELETE FROM devices WHERE revoked = 1 AND created < ?1
                   AND id NOT IN (SELECT device FROM tokens)",
                [old],
            )?;
            t.conn.execute(
                "DELETE FROM device_activity WHERE device NOT IN (SELECT id FROM devices)",
                [],
            )?;
            t.conn.execute(
                "DELETE FROM tokens WHERE expires IS NOT NULL AND expires < ?1",
                [i(t.now.saturating_sub(7 * 24 * 3600 * SEC))],
            )?;
            Ok(DeviceRow {
                id,
                user: s.user.to_owned(),
                name,
                kind,
                created: t.now,
                last_seen: Some(t.now),
                revoked: false,
                call_identity: None,
            })
        })
    }

    /// Exchanges a refresh token for a new pair, marking the old one used.
    /// Rotates a refresh token. With `lifetime_us` (the organisation's session
    /// lifetime) the session ends that long after the device signed in, however
    /// often it refreshes. `web` is whether the browser client asks: a web
    /// device's tokens are the browser client's and nobody else's. A reused
    /// token is recorded with `source_ip`.
    pub fn rotate_refresh(
        &self,
        old_hash: &str,
        new: &NewTokens<'_>,
        lifetime_us: Option<u64>,
        web: bool,
        source_ip: Option<IpAddr>,
    ) -> Result<Committed<Rotated>> {
        self.write(|t| {
            let row = t
                .conn
                .query_row(
                    "SELECT k.device, k.scope, k.expires, k.used, k.kind, d.user, d.revoked, d.kind
                     FROM tokens k JOIN devices d ON d.id = k.device WHERE k.hash = ?1",
                    [old_hash],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            opt_u(r.get(2)?),
                            r.get::<_, i64>(3)? != 0,
                            r.get::<_, String>(4)?,
                            r.get::<_, String>(5)?,
                            r.get::<_, i64>(6)? != 0,
                            r.get::<_, String>(7)?,
                        ))
                    },
                )
                .optional()?;
            let Some((device, scope, expires, used, kind, user, revoked, device_kind)) = row
            else {
                return Ok(Rotated::Invalid);
            };
            if kind != "refresh" || revoked || (device_kind == "web") != web {
                return Ok(Rotated::Invalid);
            }
            if used {
                revoke_device_tx(t.conn, &device)?;
                t.record(sign_in_records::exchange_reused(
                    &user,
                    Some(&device),
                    "refresh_token",
                    "refresh_reused",
                    source_ip,
                ))?;
                return Ok(Rotated::Reused { device, user });
            }
            if expires.is_some_and(|e| e < t.now) {
                return Ok(Rotated::Expired);
            }
            let mut next = *new;
            if let Some(life) = lifetime_us {
                let signed_in: i64 = t.conn.query_row(
                    "SELECT created FROM devices WHERE id = ?1",
                    [&device],
                    |r| r.get(0),
                )?;
                let end = u(signed_in).saturating_add(life);
                if t.now >= end {
                    return Ok(Rotated::Expired);
                }
                next.refresh_expires = next.refresh_expires.min(end);
            }
            let new = &next;
            t.conn
                .execute("UPDATE tokens SET used = 1 WHERE hash = ?1", [old_hash])?;
            // The previous access tokens of the device are replaced.
            t.conn.execute(
                "DELETE FROM tokens WHERE device = ?1 AND kind = 'access'",
                [&device],
            )?;
            // Keep one generation of rotated refresh tokens for reuse detection.
            t.conn.execute(
                "DELETE FROM tokens WHERE device = ?1 AND kind = 'refresh' AND used = 1
                   AND hash <> ?2 AND rotated_from IS NOT NULL
                   AND hash NOT IN (SELECT rotated_from FROM tokens WHERE rotated_from IS NOT NULL)",
                [&device, old_hash],
            )?;
            insert_tokens(t.conn, &device, &scope, new, Some(old_hash), t.now)?;
            t.conn.execute(
                "UPDATE devices SET last_seen = ?2 WHERE id = ?1",
                params![device, i(t.now)],
            )?;
            Ok(Rotated::Ok {
                device,
                user,
                scope,
            })
        })
    }

    pub fn token_info(&self, hash: &str) -> Result<Option<TokenInfo>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT k.kind, k.device, d.user, k.scope, k.expires, k.used, d.revoked,
                        u.deactivated, d.last_seen
                 FROM tokens k JOIN devices d ON d.id = k.device JOIN users u ON u.id = d.user
                 WHERE k.hash = ?1",
                [hash],
                |r| {
                    Ok(TokenInfo {
                        kind: r.get(0)?,
                        device: r.get(1)?,
                        user: r.get(2)?,
                        scope: r.get(3)?,
                        expires: opt_u(r.get(4)?),
                        used: r.get::<_, i64>(5)? != 0,
                        device_revoked: r.get::<_, i64>(6)? != 0,
                        user_deactivated: r.get::<_, i64>(7)? != 0,
                        last_seen: opt_u(r.get(8)?),
                    })
                },
            )
            .optional()?)
        })
    }

    /// For each socket, what plainly still stands: the person (the account is
    /// active and not held at the enrolment of a second factor, and the
    /// membership stands), and the session (the access token stands, for that
    /// device and person). Anything less than [`Standing::Session`] only means
    /// that it needs a closer look. One read transaction and one statement a
    /// socket, for the regular check of idle sockets.
    pub fn sessions_open(&self, asked: &[SocketSession]) -> Result<Vec<Standing>> {
        let now = i(self.now_us());
        let (found, required) = self.read(|c| {
            let mut found = Vec::with_capacity(asked.len());
            for a in asked {
                found.push(
                    c.query_row(
                        "SELECT u.is_bot, EXISTS (
                           SELECT 1 FROM tokens k JOIN devices d ON d.id = k.device
                           WHERE k.hash = ?1 AND k.kind = 'access'
                             AND (k.expires IS NULL OR k.expires > ?5)
                             AND d.id = ?2 AND d.user = u.id AND d.revoked = 0)
                         FROM users u JOIN memberships m ON m.user = u.id
                         WHERE u.id = ?3 AND u.deactivated = 0
                           AND m.workspace = ?4
                           AND (m.expires IS NULL OR m.expires > ?5)",
                        params![a.access_hash, a.device, a.user, a.workspace, now],
                        |r| Ok((r.get::<_, bool>(0)?, r.get::<_, bool>(1)?)),
                    )
                    .optional()?,
                );
            }
            let settings = super::admin::org_settings_value(c)?;
            Ok((found, settings["require_two_factor"] == true))
        })?;
        found
            .into_iter()
            .zip(asked)
            .map(|(found, a)| {
                let Some((is_bot, session)) = found else {
                    return Ok(Standing::Unclear);
                };
                Ok(
                    if required && !is_bot && !self.has_second_factor(&a.user)? {
                        Standing::Unclear
                    } else if session {
                        Standing::Session
                    } else {
                        Standing::Person
                    },
                )
            })
            .collect()
    }

    /// Whether `hash` is an access token of `user`'s `device` that a refresh
    /// replaced (a refresh deletes the ones before it): the store does not know
    /// it, and the device is signed in with another.
    pub fn access_token_replaced(&self, hash: &str, device: &str, user: &str) -> Result<bool> {
        let now = self.now_us();
        self.read(|c| {
            Ok(c.query_row(
                "SELECT NOT EXISTS (SELECT 1 FROM tokens WHERE hash = ?1)
                    AND EXISTS (SELECT 1 FROM tokens k JOIN devices d ON d.id = k.device
                        WHERE d.id = ?2 AND d.user = ?3 AND d.revoked = 0
                          AND k.kind = 'access' AND k.expires > ?4)",
                params![hash, device, user, i(now)],
                |r| r.get::<_, bool>(0),
            )?)
        })
    }

    /// Whether `user` is still signed in on `device`: nobody revoked it, and it
    /// has an access token that stands or a refresh token to get one with.
    pub fn device_signed_in(&self, device: &str, user: &str) -> Result<bool> {
        let now = self.now_us();
        self.read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM tokens k JOIN devices d ON d.id = k.device
                    WHERE d.id = ?1 AND d.user = ?2 AND d.revoked = 0
                      AND k.used = 0 AND (k.expires IS NULL OR k.expires > ?3))",
                params![device, user, i(now)],
                |r| r.get::<_, bool>(0),
            )?)
        })
    }

    /// Records activity, at most once per [`LAST_SEEN_GRAIN`].
    pub fn touch_device(&self, device: &str) -> Result<()> {
        self.write(|t| {
            t.conn.execute(
                "UPDATE devices SET last_seen = ?2
                 WHERE id = ?1 AND (last_seen IS NULL OR last_seen < ?3)",
                params![device, i(t.now), i(t.now.saturating_sub(LAST_SEEN_GRAIN))],
            )?;
            Ok(())
        })
        .map(|c| c.value)
    }

    pub fn get_device(&self, id: &str) -> Result<Option<DeviceRow>> {
        self.read(|c| {
            Ok(c.query_row(
                &format!("SELECT {DEVICE_COLS} FROM devices WHERE id = ?1"),
                [id],
                device_row,
            )
            .optional()?)
        })
    }

    /// Creates a device row for a credential that has none (a development
    /// token), so its call identity key has a device record to live on.
    pub fn ensure_device(
        &self,
        user: &str,
        device: &str,
        name: &str,
        kind: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            t.conn.execute(
                "INSERT OR IGNORE INTO devices (id, user, name, kind, created, last_seen, revoked)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5, 0)",
                params![device, user, name, kind, i(t.now)],
            )?;
            Ok(())
        })
    }

    /// Sets the device's call identity key, once (D 6.2). A different key on
    /// a device that already has one is a conflict; the device signs out.
    pub fn set_call_identity(
        &self,
        user: &str,
        device: &str,
        key: &str,
    ) -> Result<Committed<SetCallIdentity>> {
        self.write(|t| {
            let current: Option<Option<String>> = t
                .conn
                .query_row(
                    "SELECT call_identity FROM devices
                     WHERE id = ?1 AND user = ?2 AND revoked = 0",
                    params![device, user],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(current) = current else {
                return Ok(SetCallIdentity::NoDevice);
            };
            match current {
                Some(k) if k == key => Ok(SetCallIdentity::Unchanged),
                Some(_) => Ok(SetCallIdentity::Conflict),
                None => {
                    t.conn.execute(
                        "UPDATE devices SET call_identity = ?3 WHERE id = ?1 AND user = ?2",
                        params![device, user, key],
                    )?;
                    Ok(SetCallIdentity::Set)
                }
            }
        })
    }

    /// The user's devices that are not revoked, newest first.
    pub fn list_devices(&self, user: &str) -> Result<Vec<DeviceRow>> {
        self.read(|c| {
            let mut st = c.prepare(&format!(
                "SELECT {DEVICE_COLS} FROM devices WHERE user = ?1 AND revoked = 0
                 ORDER BY created DESC, id DESC"
            ))?;
            let rows = st.query_map([user], device_row)?;
            Ok(rows.collect::<std::result::Result<_, _>>()?)
        })
    }

    /// Revokes one device; its tokens answer `token_revoked` from now on.
    pub fn revoke_device(&self, device: &str) -> Result<()> {
        self.write(|t| revoke_device_tx(t.conn, device))
            .map(|c| c.value)
    }

    /// Revokes all of the user's devices except `keep`; returns their ids.
    pub fn revoke_devices_of(&self, user: &str, keep: Option<&str>) -> Result<Vec<Id>> {
        self.write(|t| {
            let ids: Vec<String> = {
                let mut st = t.conn.prepare(
                    "SELECT id FROM devices WHERE user = ?1 AND revoked = 0 AND id <> ?2",
                )?;
                st.query_map([user, keep.unwrap_or("")], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?
            };
            for d in &ids {
                revoke_device_tx(t.conn, d)?;
            }
            Ok(ids)
        })
        .map(|c| c.value)
    }

    /// RFC 7009: revokes the device a token belongs to; `None` when unknown.
    pub fn revoke_by_token(
        &self,
        hash: &str,
        source_ip: Option<IpAddr>,
    ) -> Result<Committed<Option<(Id, Id)>>> {
        self.write(|t| {
            let row: Option<(String, String, i64)> = t
                .conn
                .query_row(
                    "SELECT k.device, d.user, d.revoked FROM tokens k JOIN devices d ON d.id = k.device
                     WHERE k.hash = ?1",
                    [hash],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            if let Some((device, user, gone)) = row {
                if gone == 0 {
                    revoke_device_tx(t.conn, &device)?;
                    let by = AccountCaller {
                        user: user.clone(),
                        device: Some(device.clone()),
                        source_ip,
                    };
                    t.record(account_records::device_signed_out(t.conn, &by, &device)?)?;
                }
                return Ok(Some((device, user)));
            }
            // An app's user token (protocol 9.13a) revokes its own grant.
            let grant: Option<(String, String)> = t
                .conn
                .query_row(
                    "SELECT id, user FROM app_grants WHERE token_hash = ?1 AND revoked = 0",
                    [hash],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((id, user)) = &grant {
                super::app_grants::revoke_tx(t, id, user)?;
            }
            Ok(grant)
        })
    }

    // ---- browser sessions ----

    pub fn web_session_new(
        &self,
        id_hash: &str,
        csrf: &str,
        authz: Option<&str>,
        expires: u64,
        from: Option<(&str, u32)>,
    ) -> Result<()> {
        let (addr, per_addr) = from.map_or((None, 0), |(a, n)| (Some(a), n));
        self.write(|t| {
            t.conn
                .execute("DELETE FROM web_sessions WHERE expires < ?1", [i(t.now)])?;
            t.conn.execute(
                "INSERT INTO web_sessions (id_hash, csrf, user, stage, authz_json, created, expires, addr)
                 VALUES (?1, ?2, NULL, 'anon', ?3, ?4, ?5, ?6)",
                params![id_hash, csrf, authz, i(t.now), i(expires), addr],
            )?;
            // One address may hold only so many anonymous sessions (its
            // oldest go first), on top of the global cap below.
            if let Some(addr) = addr
                && per_addr > 0
            {
                t.conn.execute(
                    "DELETE FROM web_sessions WHERE stage = 'anon' AND addr = ?1 AND id_hash IN
                       (SELECT id_hash FROM web_sessions WHERE stage = 'anon' AND addr = ?1
                        ORDER BY created DESC, rowid DESC LIMIT -1 OFFSET ?2)",
                    params![addr, i64::from(per_addr)],
                )?;
            }
            cap_anon_sessions(t.conn)
        })
        .map(|c| c.value)
    }

    /// Puts a new session in the place of `old` (which may be gone) and
    /// writes `record` with it: a sign-in and its record commit together.
    pub fn web_session_replace(
        &self,
        old: &str,
        new: &NewWebSession<'_>,
        record: Option<NewAction>,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            t.conn.execute(
                "DELETE FROM web_sessions WHERE id_hash = ?1 OR expires < ?2",
                params![old, i(t.now)],
            )?;
            t.conn.execute(
                "INSERT INTO web_sessions
                   (id_hash, csrf, user, stage, authz_json, extra_json, created, expires)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    new.id_hash,
                    new.csrf,
                    new.user,
                    new.stage,
                    new.authz,
                    new.extra,
                    i(t.now),
                    i(new.expires)
                ],
            )?;
            cap_anon_sessions(t.conn)?;
            if let Some(a) = record {
                t.record(a)?;
            }
            Ok(())
        })
    }

    pub fn web_session(&self, id_hash: &str, now: u64) -> Result<Option<WebSession>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT csrf, user, stage, authz_json, extra_json, expires
                 FROM web_sessions WHERE id_hash = ?1 AND expires >= ?2",
                params![id_hash, i(now)],
                |r| {
                    Ok(WebSession {
                        csrf: r.get(0)?,
                        user: r.get(1)?,
                        stage: r.get(2)?,
                        authz: r.get(3)?,
                        extra: r.get(4)?,
                        expires: u(r.get(5)?),
                    })
                },
            )
            .optional()?)
        })
    }

    pub fn web_session_update(
        &self,
        id_hash: &str,
        user: Option<&str>,
        stage: &str,
        authz: Option<&str>,
        extra: Option<&str>,
        expires: u64,
    ) -> Result<()> {
        self.write(|t| {
            t.conn.execute(
                "UPDATE web_sessions SET user = ?2, stage = ?3, authz_json = ?4, extra_json = ?5,
                   expires = ?6 WHERE id_hash = ?1",
                params![id_hash, user, stage, authz, extra, i(expires)],
            )?;
            Ok(())
        })
        .map(|c| c.value)
    }

    pub fn web_session_delete(&self, id_hash: &str) -> Result<()> {
        self.write(|t| {
            t.conn
                .execute("DELETE FROM web_sessions WHERE id_hash = ?1", [id_hash])?;
            Ok(())
        })
        .map(|c| c.value)
    }

    /// Ends the user's browser sessions except `keep`.
    pub fn web_sessions_delete_user(&self, user: &str, keep: Option<&str>) -> Result<()> {
        self.write(|t| {
            t.conn.execute(
                "DELETE FROM web_sessions WHERE user = ?1 AND id_hash <> ?2",
                [user, keep.unwrap_or("")],
            )?;
            Ok(())
        })
        .map(|c| c.value)
    }

    // ---- one-time tokens ----

    pub fn auth_token_put(
        &self,
        hash: &str,
        kind: &str,
        user: Option<&str>,
        payload: &str,
        expires: u64,
    ) -> Result<()> {
        self.write(|t| put_auth_token(t, hash, kind, user, payload, expires))
            .map(|c| c.value)
    }

    /// Takes (deletes and returns) a live one-time token: `(user, payload)`.
    pub fn auth_token_take(&self, hash: &str, kind: &str) -> Result<Option<(Option<Id>, String)>> {
        self.write(|t| {
            let row: Option<(Option<String>, String, u64)> = t
                .conn
                .query_row(
                    "SELECT user, payload, expires FROM auth_tokens WHERE hash = ?1 AND kind = ?2",
                    [hash, kind],
                    |r| Ok((r.get(0)?, r.get(1)?, u(r.get(2)?))),
                )
                .optional()?;
            let Some((user, payload, expires)) = row else {
                return Ok(None);
            };
            t.conn
                .execute("DELETE FROM auth_tokens WHERE hash = ?1", [hash])?;
            Ok((expires >= t.now).then_some((user, payload)))
        })
        .map(|c| c.value)
    }

    /// Deletes a user's one-time tokens of a kind (a new reset link replaces older ones).
    /// Removes the tokens of `kind` whose payload is `payload` (the codes
    /// sent to one address).
    pub fn auth_tokens_delete_payload(&self, payload: &str, kind: &str) -> Result<()> {
        self.write(|t| {
            t.conn.execute(
                "DELETE FROM auth_tokens WHERE payload = ?1 AND kind = ?2",
                [payload, kind],
            )?;
            Ok(())
        })
        .map(|c| c.value)
    }

    pub fn auth_tokens_delete_user(&self, user: &str, kind: &str) -> Result<()> {
        self.write(|t| {
            t.conn.execute(
                "DELETE FROM auth_tokens WHERE user = ?1 AND kind = ?2",
                [user, kind],
            )?;
            Ok(())
        })
        .map(|c| c.value)
    }

    // ---- settings ----

    pub fn auth_setting(&self, key: &str) -> Result<Option<String>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT value FROM auth_settings WHERE key = ?1",
                [key],
                |r| r.get(0),
            )
            .optional()?)
        })
    }

    pub fn set_auth_setting(&self, key: &str, value: &str) -> Result<()> {
        self.write(|t| {
            t.conn.execute(
                "INSERT INTO auth_settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [key, value],
            )?;
            Ok(())
        })
        .map(|c| c.value)
    }

    // ---- invites ----

    pub fn create_invite(&self, n: &NewInvite<'_>) -> Result<Committed<InviteRow>> {
        self.write(|t| {
            let invite = insert_invite(t, n)?;
            let target = ("invite", &*invite.id);
            let ids = [("role", n.role)];
            t.record_admin(
                "invite.created",
                n.created_by,
                Some(n.workspace),
                target,
                &ids,
            )?;
            Ok(invite)
        })
    }

    /// Operator: [`Self::create_invite`] from the command line, recorded.
    pub fn operator_create_invite(&self, n: &NewInvite<'_>) -> Result<InviteRow> {
        self.write(|t| {
            let invite = insert_invite(t, n)?;
            t.record(only_ids(admin_action(
                "invite.created",
                Actor::Operator,
                Some(n.workspace),
                ("invite", &invite.id),
                &[("role", n.role)],
            )))?;
            Ok(invite)
        })
        .map(|c| c.value)
    }

    pub fn list_invites(&self, ws: &str) -> Result<Vec<InviteRow>> {
        self.read(|c| {
            let mut st = c.prepare(&format!(
                "SELECT {INVITE_COLS} FROM invites WHERE workspace = ?1 AND revoked = 0
                 ORDER BY created DESC, id DESC"
            ))?;
            let rows = st.query_map([ws], invite_row)?;
            Ok(rows.collect::<std::result::Result<_, _>>()?)
        })
    }

    pub fn revoke_invite(&self, ws: &str, actor: &str, id: &str) -> Result<Committed<()>> {
        self.write(|t| {
            let n = t.conn.execute(
                "UPDATE invites SET revoked = 1 WHERE id = ?1 AND workspace = ?2 AND revoked = 0",
                [id, ws],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound("invite".into()));
            }
            t.record_admin("invite.revoked", actor, Some(ws), ("invite", id), &[])
        })
    }

    /// The invite `id` of any workspace, whatever its state.
    pub fn invite_by_id(&self, id: &str) -> Result<InviteRow> {
        self.read(|c| {
            c.query_row(
                &format!("SELECT {INVITE_COLS} FROM invites WHERE id = ?1"),
                [id],
                invite_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound("invite".into()))
        })
    }

    /// Replaces the token of a pending invite and starts its lifetime again:
    /// the lifetime it was made with (measured once and kept in `lifetime`,
    /// so repeated resends never grow it). Refused (`Conflict`) for a revoked,
    /// used-up or expired invite; a second resend within
    /// [`RESEND_COOLDOWN_S`] seconds answers [`Resent::Wait`].
    pub fn resend_invite(
        &self,
        id: &str,
        actor: &str,
        token_hash: &str,
    ) -> Result<Committed<Resent>> {
        self.write(|t| {
            let inv = t
                .conn
                .query_row(
                    &format!("SELECT {INVITE_COLS}, resent FROM invites WHERE id = ?1"),
                    [id],
                    |r| Ok((invite_row(r)?, r.get::<_, i64>(14)?)),
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound("invite".into()))?;
            let (inv, resent) = inv;
            if inv.revoked || inv.uses >= inv.max_uses || inv.expires <= t.now {
                return Err(StoreError::Conflict(
                    "That invite was revoked, already used or has expired.".into(),
                ));
            }
            let ready = u(resent).saturating_add(RESEND_COOLDOWN_S * 1_000_000);
            if resent > 0 && t.now < ready {
                return Ok(Resent::Wait((ready - t.now).div_ceil(1_000_000)));
            }
            // Measured once, from the invite as it was made.
            let lifetime: Option<i64> =
                t.conn
                    .query_row("SELECT lifetime FROM invites WHERE id = ?1", [id], |r| {
                        r.get(0)
                    })?;
            let lifetime = lifetime.map_or_else(|| inv.expires.saturating_sub(inv.created), u);
            t.conn.execute(
                "UPDATE invites SET token_hash = ?2, expires = ?3, resent = ?4, lifetime = ?5
                 WHERE id = ?1",
                params![
                    id,
                    token_hash,
                    i(t.now.saturating_add(lifetime)),
                    i(t.now),
                    i(lifetime)
                ],
            )?;
            let ws = Some(&*inv.workspace);
            t.record_admin("invite.resent", actor, ws, ("invite", id), &[])?;
            Ok(Resent::Sent(Box::new(t.conn.query_row(
                &format!("SELECT {INVITE_COLS} FROM invites WHERE id = ?1"),
                [id],
                invite_row,
            )?)))
        })
    }

    /// The invite behind a token hash: `NotFound` when unknown, `Gone` when
    /// revoked, expired or used up.
    pub fn invite_by_hash(&self, hash: &str) -> Result<InviteRow> {
        self.read(|c| {
            let row = c
                .query_row(
                    &format!("SELECT {INVITE_COLS} FROM invites WHERE token_hash = ?1"),
                    [hash],
                    invite_row,
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound("invite".into()))?;
            Ok(row)
        })
    }

    /// Accepts an invite: creates the account, joins the workspace (and its
    /// default channels) with the invite's role and counts the use, in one
    /// transaction. An invite with an email fixes the account's email.
    pub fn accept_invite(
        &self,
        token_hash: &str,
        mut new: NewUser,
        password_hash: &str,
    ) -> Result<Committed<(User, Id)>> {
        self.write(|t| {
            let inv = t
                .conn
                .query_row(
                    &format!("SELECT {INVITE_COLS} FROM invites WHERE token_hash = ?1"),
                    [token_hash],
                    invite_row,
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound("invite".into()))?;
            if inv.revoked || inv.expires < t.now || inv.uses >= inv.max_uses {
                return Err(StoreError::Gone("invite".into()));
            }
            // An invite of a deleted workspace does not work until a restore.
            if ops::workspace_is_deleted(t.conn, &inv.workspace)? {
                return Err(StoreError::Gone("invite".into()));
            }
            if let Some(e) = &inv.email {
                new.email = Some(e.clone());
            }
            new.org_role = if inv.role == "guest" {
                "guest".into()
            } else {
                String::new()
            };
            let plan = plan_invite_join(t.conn, &inv)?;
            let user = make_account(
                t,
                &inv.workspace,
                new,
                &inv.role,
                Some(password_hash),
                plan.defaults,
            )?;
            finish_invite_join(t, &inv, &plan, &user.id)?;
            t.conn.execute(
                "UPDATE invites SET uses = uses + 1, used_by = ?2 WHERE id = ?1",
                [&inv.id, &user.id],
            )?;
            let ws = Some(&*inv.workspace);
            t.record_admin("invite.accepted", &user.id, ws, ("invite", &inv.id), &[])?;
            Ok((user, inv.workspace))
        })
    }
}
