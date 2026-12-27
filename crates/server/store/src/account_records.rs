//! The changes to the security of an account that a person, an administrator
//! or the command line makes, each in one write with its action record: the
//! password, the second factor, sign-outs and new accounts.
//!
//! The records follow the rules of [`sign_in_records`](super::sign_in_records):
//! identifiers only, and an id in another form becomes `unknown`, so a record
//! never stops a change.

use std::net::IpAddr;

use parla_server_ext::{Actor, NewAction};
use protocol::Id;

use crate::db::{Connection, OptionalExtension, params};

use super::account_controls::{
    self as controls, Ended, OPERATOR, clear_forced_reset, end_access, end_browser_sessions,
};
use super::error::Result;
use super::identity::{put_auth_token, revoke_device_tx};
use super::ops::{Tx, i};
use super::sign_in_records::{by_account, known, sign_in_failed, with_method};
use super::sqlite::SqliteStorage;
use super::types::Committed;

/// Who changes the security of an account, and from where.
#[derive(Clone, Debug)]
pub struct AccountCaller {
    pub user: Id,
    /// The signed-in device or token; none in a browser page.
    pub device: Option<Id>,
    pub source_ip: Option<IpAddr>,
}

impl AccountCaller {
    /// The command line.
    pub(crate) fn operator() -> Self {
        Self {
            user: OPERATOR.to_owned(),
            device: None,
            source_ip: None,
        }
    }
}

/// `action` on the account `target`.
pub(crate) fn on_account(
    conn: &Connection,
    by: &AccountCaller,
    action: &str,
    target: &str,
) -> Result<NewAction> {
    let mut a = by_account(action, &by.user, by.source_ip);
    if by.user == OPERATOR {
        a.actor = Actor::Operator;
    } else if super::automation::is_bot(conn, &by.user)? {
        a.actor = Actor::App(known(&by.user));
    }
    a.target.id = known(target);
    a.device = by.device.as_deref().map(known);
    Ok(a)
}

/// One device of the caller is signed out.
pub(crate) fn device_signed_out(
    conn: &Connection,
    by: &AccountCaller,
    device: &str,
) -> Result<NewAction> {
    let mut a = on_account(conn, by, "device.signed_out", device)?;
    a.target.kind = "device".into();
    Ok(a)
}

/// A person made their own account. `method` is how they sign in to it.
pub(crate) fn account_created(user: &str, method: &str, ip: Option<IpAddr>) -> NewAction {
    with_method(by_account("account.created", user, ip), method)
}

/// Everything but the device or token `keep` is signed out. The count is of
/// devices: each token has a record of its own.
fn record_signed_out(
    t: &mut Tx,
    by: &AccountCaller,
    ws: Option<&str>,
    target: &str,
    ended: &Ended,
) -> Result<()> {
    let mut a = on_account(t.conn, by, "account.signed_out", target)?;
    a.workspace = ws.map(known);
    a.counts
        .insert("devices".into(), ended.devices.len() as u64);
    t.record(a)?;
    Ok(())
}

/// Writes the sealed password; a forced reset ends with it.
pub(crate) fn put_password(t: &Tx, user: &str, sealed: &str) -> Result<()> {
    t.conn.execute(
        "DELETE FROM credentials WHERE user = ?1 AND kind = 'password'",
        [user],
    )?;
    t.conn.execute(
        "INSERT INTO credentials (user, kind, data, created) VALUES (?1, 'password', ?2, ?3)",
        params![user, sealed, i(t.now)],
    )?;
    clear_forced_reset(t.conn, user)
}

impl SqliteStorage {
    /// The person changed their password: everything but the device they did
    /// it on is signed out. Returns the devices and tokens that ended.
    pub fn change_password(&self, by: &AccountCaller, phc: &str) -> Result<Committed<Vec<Id>>> {
        self.new_password(by, "password.changed", phc)
    }

    /// The person chose a password through a reset link: everything is signed
    /// out. Returns the devices and tokens that ended.
    pub fn reset_password(
        &self,
        user: &str,
        phc: &str,
        source_ip: Option<IpAddr>,
    ) -> Result<Committed<Vec<Id>>> {
        let by = AccountCaller {
            user: user.to_owned(),
            device: None,
            source_ip,
        };
        self.new_password(&by, "password.reset", phc)
    }

    fn new_password(
        &self,
        by: &AccountCaller,
        action: &str,
        phc: &str,
    ) -> Result<Committed<Vec<Id>>> {
        let sealed = self.seal_credential(&by.user, "password", phc)?;
        self.write(|t| {
            put_password(t, &by.user, &sealed)?;
            end_browser_sessions(t.conn, &by.user)?;
            let ended = end_access(t, &by.user, &by.user, by.device.as_deref())?;
            t.record(on_account(t.conn, by, action, &by.user)?)?;
            Ok(ended.into_ids())
        })
    }

    /// Operator: sets the password (a forced reset ends with it) and ends all
    /// access, in one write. Returns how many devices, tokens and sessions
    /// ended.
    pub fn operator_set_password(&self, user: &str, phc: &str) -> Result<usize> {
        let sealed = self.seal_credential(user, "password", phc)?;
        self.write(|t| {
            put_password(t, user, &sealed)?;
            let ended = controls::end_all_access(t, user, OPERATOR)?;
            let by = AccountCaller::operator();
            t.record(on_account(t.conn, &by, "password.reset", user)?)?;
            Ok(ended.into_ids().len())
        })
        .map(|c| c.value)
    }

    /// An administrator of `ws` marks the account: a new password is asked at
    /// the next sign-in, and all access ends. Returns the devices and tokens
    /// that ended.
    pub fn force_password_reset(
        &self,
        by: &AccountCaller,
        ws: &str,
        target: &str,
    ) -> Result<Committed<Vec<Id>>> {
        self.write(|t| {
            controls::require_account_action(t.conn, ws, &by.user, target)?;
            t.conn.execute(
                "INSERT INTO user_security (user, force_reset) VALUES (?1, 1)
                 ON CONFLICT (user) DO UPDATE SET force_reset = 1",
                [target],
            )?;
            let ended = controls::end_all_access(t, target, &by.user)?;
            let mut a = on_account(t.conn, by, "password.reset_required", target)?;
            a.workspace = Some(known(ws));
            t.record(a)?;
            Ok(ended.into_ids())
        })
    }

    /// The first factor of a marked account was right: it gets a reset link
    /// (`token_hash`, instead of any older one) and no session.
    pub fn demand_password_reset(
        &self,
        user: &str,
        token_hash: &str,
        expires: u64,
        method: &str,
        source_ip: Option<IpAddr>,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            t.conn.execute(
                "DELETE FROM auth_tokens WHERE user = ?1 AND kind = 'reset'",
                [user],
            )?;
            put_auth_token(t, token_hash, "reset", Some(user), "", expires)?;
            t.record(sign_in_failed(
                Some(user),
                method,
                "password_reset_required",
                source_ip,
            ))?;
            Ok(())
        })
    }

    /// Signs the person out everywhere but on `keep`. Returns the devices and
    /// tokens that ended.
    pub fn sign_out_everywhere(
        &self,
        by: &AccountCaller,
        keep: Option<&str>,
    ) -> Result<Committed<Vec<Id>>> {
        self.write(|t| {
            end_browser_sessions(t.conn, &by.user)?;
            let ended = end_access(t, &by.user, &by.user, keep)?;
            record_signed_out(t, by, None, &by.user, &ended)?;
            Ok(ended.into_ids())
        })
    }

    /// A new address ends what the old one could still do: outstanding reset
    /// links and sign-in codes, and every device and token but the caller's.
    pub fn sign_out_after_email_change(&self, by: &AccountCaller) -> Result<Committed<Vec<Id>>> {
        self.write(|t| {
            t.conn.execute(
                "DELETE FROM auth_tokens WHERE user = ?1 AND kind IN ('reset', 'signin_code')",
                [&by.user],
            )?;
            let ended = end_access(t, &by.user, &by.user, by.device.as_deref())?;
            record_signed_out(t, by, None, &by.user, &ended)?;
            Ok(ended.into_ids())
        })
    }

    /// Signs one device of the person out, and their browsers. `false`: they
    /// have no such device that is signed in.
    pub fn sign_out_device(&self, by: &AccountCaller, device: &str) -> Result<Committed<bool>> {
        self.write(|t| {
            let live: Option<i64> = t
                .conn
                .query_row(
                    "SELECT 1 FROM devices WHERE id = ?1 AND user = ?2 AND revoked = 0",
                    [device, &by.user],
                    |r| r.get(0),
                )
                .optional()?;
            if live.is_none() {
                return Ok(false);
            }
            revoke_device_tx(t.conn, device)?;
            end_browser_sessions(t.conn, &by.user)?;
            t.record(device_signed_out(t.conn, by, device)?)?;
            Ok(true)
        })
    }

    /// An administrator ends all access of an account, under the one account
    /// rule (`ws` names the workspace they act from; an organisation owner may
    /// leave it out). Returns the devices and tokens that ended.
    pub fn sign_out_account(
        &self,
        by: &AccountCaller,
        ws: Option<&str>,
        target: &str,
    ) -> Result<Committed<Vec<Id>>> {
        self.write(|t| {
            controls::require_account_rule(t.conn, ws, &by.user, target)?;
            let ended = controls::end_all_access(t, target, &by.user)?;
            record_signed_out(t, by, ws, target, &ended)?;
            Ok(ended.into_ids())
        })
    }

    /// The code of the time `step` proved the authenticator: turns it on, with
    /// `recovery` as the only recovery codes (hashed). `false`: as
    /// [`totp_advance`](Self::totp_advance).
    pub fn enable_totp(
        &self,
        by: &AccountCaller,
        step: u64,
        recovery: &[String],
    ) -> Result<Committed<bool>> {
        let recovery = recovery
            .iter()
            .map(|c| self.seal_credential(&by.user, "recovery", c))
            .collect::<Result<Vec<_>>>()?;
        self.write(|t| {
            if !self.advance_totp(t, &by.user, step, true)? {
                return Ok(false);
            }
            t.conn.execute(
                "DELETE FROM credentials WHERE user = ?1 AND kind = 'recovery'",
                [&by.user],
            )?;
            for c in &recovery {
                t.conn.execute(
                    "INSERT INTO credentials (user, kind, data, created)
                     VALUES (?1, 'recovery', ?2, ?3)",
                    params![by.user, c, i(t.now)],
                )?;
            }
            t.record(on_account(t.conn, by, "second_factor.enabled", &by.user)?)?;
            Ok(true)
        })
    }

    /// Removes the authenticator and the recovery codes.
    pub fn disable_totp(&self, by: &AccountCaller) -> Result<Committed<()>> {
        self.write(|t| {
            let n = t.conn.execute(
                "DELETE FROM credentials WHERE user = ?1 AND kind IN ('totp', 'recovery')",
                [&by.user],
            )?;
            if n > 0 {
                t.record(on_account(t.conn, by, "second_factor.disabled", &by.user)?)?;
            }
            Ok(())
        })
    }
}
