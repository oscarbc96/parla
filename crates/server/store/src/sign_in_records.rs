//! The action records of sign-ins, token exchanges and personal access
//! tokens. Identifiers only: what was typed never gets here, and a value the
//! record rules refuse is written as `unknown`, so a record never makes a
//! sign-in fail.
//!
//! Attempts the throttle refuses are not recorded one by one. They are
//! counted per address in `auth_state` and become one `sign_in.throttled`
//! record with the count, at the next attempt that is let through or in the
//! hourly housekeeping.

use std::net::IpAddr;

use parla_server_ext::{Actor, NewAction, Outcome};

use crate::db::{OptionalExtension, params};

use super::account_controls::OPERATOR;
use super::clock::prefix;
use super::error::Result;
use super::ops::{Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::Committed;

/// The word for what is not known, or may not be said.
pub(crate) const UNKNOWN: &str = "unknown";
/// Added to the method of a sign-in that passed a second factor.
const SECOND_FACTOR: &str = "+second_factor";
/// `auth_state` rows: refused attempts per address key.
const THROTTLED: &str = "throttled";
/// The row shared by the addresses past the row limit. Not an address key.
const SHARED: &str = "*";
/// `auth_state` row: until when expired tokens have been recorded.
const PAT_EXPIRY: &str = "pat_expiry";
const CHECKED: &str = "checked";
/// Expiry of rows that housekeeping must not drop.
pub(crate) const NEVER_US: u64 = 1 << 62;
/// Records written per housekeeping transaction.
pub(crate) const BATCH: i64 = 500;
/// Personal tokens, not revoked, that ran out in a period.
const DUE: &str = "FROM pats WHERE revoked = 0 AND expires > ?1 AND expires <= ?2
                   AND user NOT IN (SELECT id FROM bots)";

/// `v` when a record may hold it as an identifier, else `unknown`.
pub fn known(v: &str) -> String {
    let probe = NewAction::new("probe", Actor::System, "id", v);
    match probe.validate() {
        Ok(()) => v.to_owned(),
        Err(_) => UNKNOWN.to_owned(),
    }
}

/// `method`, and `second_factor` when the sign-in used one.
pub(crate) fn with_method(mut a: NewAction, method: &str) -> NewAction {
    let first = method.strip_suffix(SECOND_FACTOR);
    a.ids
        .insert("method".into(), known(first.unwrap_or(method)));
    if first.is_some() {
        a.ids.insert("second_factor".into(), "code".into());
    }
    a
}

/// Something the account itself did.
pub(crate) fn by_account(action: &str, user: &str, ip: Option<IpAddr>) -> NewAction {
    let id = known(user);
    let actor = if id == UNKNOWN {
        Actor::System
    } else {
        Actor::User(id.clone())
    };
    let mut a = NewAction::new(action, actor, "account", id);
    a.source_ip = ip;
    a
}

/// A refusal: nobody has proved who they are, so the actor is the server.
fn refused(action: &str, user: Option<&str>, ip: Option<IpAddr>) -> NewAction {
    let id = user.map_or_else(|| UNKNOWN.to_owned(), known);
    let mut a = NewAction::new(action, Actor::System, "account", id);
    a.source_ip = ip;
    a.outcome = Outcome::Denied;
    a
}

/// The browser is signed in. `method` is the browser session's
/// (`password`, `password+second_factor`, ...).
pub fn sign_in_completed(user: &str, method: &str, ip: Option<IpAddr>) -> NewAction {
    with_method(by_account("sign_in.completed", user, ip), method)
}

/// The first factor passed and a second one is asked.
pub fn first_factor_passed(user: &str, method: &str, ip: Option<IpAddr>) -> NewAction {
    with_method(by_account("sign_in.first_factor_passed", user, ip), method)
}

/// A sign-in that was checked and refused. `user` is the account it named, if
/// there is one; `reason` is a fixed word, never text from the request.
pub fn sign_in_failed(
    user: Option<&str>,
    method: &str,
    reason: &str,
    ip: Option<IpAddr>,
) -> NewAction {
    let mut a = with_method(refused("sign_in.failed", user, ip), method);
    a.ids.insert("reason".into(), known(reason));
    a
}

pub(crate) fn code_issued(user: &str, method: &str, ip: Option<IpAddr>) -> NewAction {
    with_method(by_account("authorization_code.issued", user, ip), method)
}

pub(crate) fn exchange_completed(
    user: &str,
    device: &str,
    method: &str,
    ip: Option<IpAddr>,
) -> NewAction {
    let mut a = with_method(by_account("token_exchange.completed", user, ip), method);
    a.target.kind = "device".into();
    a.target.id = known(device);
    a.device = Some(known(device));
    a
}

/// The token endpoint refused. `grant` is the grant type and `reason` a fixed
/// word; `user` is known only when the code or token named one.
pub fn exchange_failed(
    user: Option<&str>,
    grant: &str,
    reason: &str,
    ip: Option<IpAddr>,
) -> NewAction {
    let mut a = with_method(refused("token_exchange.failed", user, ip), grant);
    a.ids.insert("reason".into(), known(reason));
    a
}

/// A code or refresh token that came back: `session` is the device, or for an
/// app the token, that was revoked for it.
pub(crate) fn exchange_reused(
    user: &str,
    session: Option<&str>,
    grant: &str,
    reason: &str,
    ip: Option<IpAddr>,
) -> NewAction {
    let mut a = exchange_failed(Some(user), grant, reason, ip);
    match session {
        Some(d) if d.starts_with(prefix::DEVICE) => a.device = Some(known(d)),
        Some(t) => {
            a.ids.insert("token".into(), known(t));
        }
        None => {}
    }
    a
}

pub(crate) fn token_created(user: &str, token: &str, ip: Option<IpAddr>) -> NewAction {
    of_token(by_account("token.created", user, ip), token)
}

/// `actor` is a user id, `operator` (the command line) or `system`.
pub(crate) fn token_revoked(user: &str, token: &str, actor: &str, ip: Option<IpAddr>) -> NewAction {
    let mut a = by_account("token.revoked", actor, ip);
    match actor {
        OPERATOR => a.actor = Actor::Operator,
        "system" => a.actor = Actor::System,
        _ => {}
    }
    a.ids.insert("account".into(), known(user));
    of_token(a, token)
}

fn token_expired(user: &str, token: &str) -> NewAction {
    let mut a = NewAction::new("token.expired", Actor::System, "token", known(token));
    a.ids.insert("account".into(), known(user));
    a
}

fn of_token(mut a: NewAction, token: &str) -> NewAction {
    a.target.kind = "token".into();
    a.target.id = known(token);
    a
}

/// The summary for one address key of the throttle: the address, or the /64
/// network an IPv6 address is throttled by. `addr:callback:` and
/// `addr:invite:` keys count the callbacks of redirect sign-ins and invite
/// links apart from everything else. A key of clients whose address is not
/// known (`addr:via:`, then their proxy) gives none.
fn throttled(key: &str, attempts: u64) -> NewAction {
    let ip = key
        .strip_prefix("addr:")
        .map(|a| {
            a.strip_prefix("callback:")
                .or_else(|| a.strip_prefix("invite:"))
                .unwrap_or(a)
        })
        .map(|a| a.strip_suffix("/64").unwrap_or(a))
        .and_then(|a| a.parse().ok());
    let mut a = refused("sign_in.throttled", None, ip);
    a.counts.insert("attempts".into(), attempts);
    a
}

fn refused_from(t: &Tx, key: &str) -> Result<Option<String>> {
    Ok(t.conn
        .query_row(
            "SELECT value FROM auth_state WHERE kind = ?1 AND id = ?2",
            params![THROTTLED, key],
            |r| r.get(0),
        )
        .optional()?)
}

/// Counts one refused attempt from the address `key`. Past `cap` addresses a
/// new one goes to a shared row, so refusals never grow the table for ever.
pub(crate) fn count_refused(t: &mut Tx, key: &str, cap: usize) -> Result<()> {
    let mut id = key;
    let mut seen = refused_from(t, id)?;
    if seen.is_none() {
        let rows: i64 = t.conn.query_row(
            "SELECT COUNT(*) FROM auth_state WHERE kind = ?1",
            [THROTTLED],
            |r| r.get(0),
        )?;
        if rows >= i64::try_from(cap).unwrap_or(i64::MAX) {
            id = SHARED;
            seen = refused_from(t, id)?;
        }
    }
    let n = seen
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0)
        .saturating_add(1);
    t.conn.execute(
        "INSERT INTO auth_state (kind, id, value, expires) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (kind, id) DO UPDATE SET value = excluded.value",
        params![THROTTLED, id, n.to_string(), i(NEVER_US)],
    )?;
    Ok(())
}

/// Records what was refused from the address `key` since the last summary.
pub(crate) fn summarise_refused(t: &mut Tx, key: &str) -> Result<()> {
    let n: Option<String> = t
        .conn
        .query_row(
            "DELETE FROM auth_state WHERE kind = ?1 AND id = ?2 RETURNING value",
            params![THROTTLED, key],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(n) = n.and_then(|n| n.parse().ok()) {
        t.record(throttled(key, n))?;
    }
    Ok(())
}

/// Starts the expiry check at this moment unless it has started: tokens that
/// expired before are not reported.
pub(crate) fn start_expiry_check(t: &Tx) -> Result<()> {
    t.conn.execute(
        "INSERT INTO auth_state (kind, id, value, expires) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (kind, id) DO NOTHING",
        params![PAT_EXPIRY, CHECKED, t.now.to_string(), i(NEVER_US)],
    )?;
    Ok(())
}

/// Records the revoked `tokens` of a person. A bot's tokens are not personal.
pub(crate) fn record_revoked(t: &mut Tx, user: &str, tokens: &[String], actor: &str) -> Result<()> {
    if tokens.is_empty() {
        return Ok(());
    }
    let bot: i64 = t
        .conn
        .query_row("SELECT COUNT(*) FROM bots WHERE id = ?1", [user], |r| {
            r.get(0)
        })?;
    if bot == 0 {
        for id in tokens {
            t.record(token_revoked(user, id, actor, None))?;
        }
    }
    Ok(())
}

impl SqliteStorage {
    /// Housekeeping: summarises the refused attempts of addresses that did
    /// not come back, a batch per call. `true`: call again.
    pub fn record_throttled(&self) -> Result<Committed<bool>> {
        self.write(|t| {
            let keys: Vec<String> = {
                let mut st = t
                    .conn
                    .prepare("SELECT id FROM auth_state WHERE kind = ?1 ORDER BY id LIMIT ?2")?;
                st.query_map(params![THROTTLED, BATCH], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?
            };
            for k in &keys {
                summarise_refused(t, k)?;
            }
            Ok(keys.len() as i64 >= BATCH)
        })
    }

    /// Housekeeping: one `token.expired` for each personal token that ran out
    /// since the last call, a batch per call. `true`: call again. How far it
    /// got moves in the transaction of the records, so neither a crash nor
    /// another node loses or repeats one.
    pub fn record_expired_pats(&self) -> Result<Committed<bool>> {
        self.write(|t| {
            start_expiry_check(t)?;
            let from: String = t.conn.query_row(
                "SELECT value FROM auth_state WHERE kind = ?1 AND id = ?2",
                params![PAT_EXPIRY, CHECKED],
                |r| r.get(0),
            )?;
            let from: u64 = from.parse().unwrap_or(t.now);
            // Another node's clock may be ahead: never go back.
            if from >= t.now {
                return Ok(false);
            }
            // The batch ends at an expiry time, so tokens of the same moment
            // are never split between two.
            let last: Option<i64> = t
                .conn
                .query_row(
                    &format!("SELECT expires {DUE} ORDER BY expires LIMIT 1 OFFSET ?3"),
                    params![i(from), i(t.now), BATCH - 1],
                    |r| r.get(0),
                )
                .optional()?;
            let to = last.map_or(t.now, u);
            let due: Vec<(String, String)> = {
                let mut st = t
                    .conn
                    .prepare(&format!("SELECT id, user {DUE} ORDER BY expires, id"))?;
                st.query_map(params![i(from), i(to)], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<std::result::Result<_, _>>()?
            };
            for (id, user) in &due {
                t.record(token_expired(user, id))?;
            }
            t.conn.execute(
                "UPDATE auth_state SET value = ?3 WHERE kind = ?1 AND id = ?2",
                params![PAT_EXPIRY, CHECKED, to.to_string()],
            )?;
            Ok(to < t.now)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_method_becomes_one_or_two_ids() {
        let a = sign_in_completed("u_0123456789abcdef0123456789abcdef", "password", None);
        assert_eq!(a.ids["method"], "password");
        assert!(!a.ids.contains_key("second_factor"));
        let a = sign_in_completed("x", "email_code+second_factor", None);
        assert_eq!(a.ids["method"], "email_code");
        assert_eq!(a.ids["second_factor"], "code");
    }

    #[test]
    fn what_a_record_may_not_hold_is_unknown() {
        for user in ["someone@example.org", "", "10.0.0.1", "Mixed Case"] {
            let a = sign_in_completed(user, "https://idp.example", None);
            assert_eq!(a.actor, Actor::System);
            assert_eq!(a.target.id, UNKNOWN);
            assert_eq!(a.ids["method"], UNKNOWN);
            a.validate().unwrap();
            sign_in_failed(Some(user), "password", user, None)
                .validate()
                .unwrap();
        }
    }

    #[test]
    fn a_summary_holds_the_address_or_its_network() {
        let ip = |key| throttled(key, 3).source_ip.map(|a| a.to_string());
        assert_eq!(ip("addr:203.0.113.7").as_deref(), Some("203.0.113.7"));
        assert_eq!(
            ip("addr:2001:db8:1:2::/64").as_deref(),
            Some("2001:db8:1:2::")
        );
        assert_eq!(
            ip("addr:callback:203.0.113.7").as_deref(),
            Some("203.0.113.7")
        );
        assert_eq!(
            ip("addr:callback:2001:db8:1:2::/64").as_deref(),
            Some("2001:db8:1:2::")
        );
        assert_eq!(
            ip("addr:invite:203.0.113.7").as_deref(),
            Some("203.0.113.7")
        );
        assert_eq!(ip("addr:unknown"), None);
        assert_eq!(ip("addr:via:203.0.113.7"), None);
        assert_eq!(ip("addr:invite:via:2001:db8:1:2::/64"), None);
        assert_eq!(ip(SHARED), None);
        assert_eq!(throttled(SHARED, 3).counts["attempts"], 3);
    }
}
