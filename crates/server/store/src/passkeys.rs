//! WebAuthn credentials: one row per passkey. The public key is
//! public by nature; nothing here is a secret.

use crate::db::{OptionalExtension, params};

use super::account_records::{AccountCaller, on_account};
use super::error::Result;
use super::ops::{i, u};
use super::sqlite::SqliteStorage;
use super::types::Committed;

/// Passkeys one user may hold.
pub const MAX_PASSKEYS: i64 = 20;

#[derive(Clone, Debug)]
pub struct PasskeyRow {
    /// The credential id, base64url.
    pub id: String,
    pub user: String,
    pub name: String,
    pub alg: i64,
    pub public_key: Vec<u8>,
    pub sign_count: u32,
    pub user_verified: bool,
    pub created: u64,
    pub last_used: Option<u64>,
}

fn row(r: &crate::db::Row) -> rusqlite::Result<PasskeyRow> {
    Ok(PasskeyRow {
        id: r.get(0)?,
        user: r.get(1)?,
        name: r.get(2)?,
        alg: r.get(3)?,
        public_key: r.get(4)?,
        sign_count: u32::try_from(r.get::<_, i64>(5)?).unwrap_or(u32::MAX),
        user_verified: r.get::<_, i64>(6)? != 0,
        created: u(r.get(7)?),
        last_used: r.get::<_, Option<i64>>(8)?.map(u),
    })
}

const COLS: &str = "id, user, name, alg, public_key, sign_count, user_verified, created, last_used";

impl SqliteStorage {
    /// Whether the device signed in within `window_us` (or is not one of ours:
    /// a development or external token, which cannot be asked), or its user
    /// confirmed their password since (a live `reauth` token under `hash`).
    pub fn recently_authenticated(
        &self,
        device: &str,
        hash: &str,
        now: u64,
        window_us: u64,
    ) -> Result<bool> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM devices WHERE id = ?1)
                     OR EXISTS(SELECT 1 FROM devices WHERE id = ?1 AND created >= ?3)
                     OR EXISTS(SELECT 1 FROM auth_tokens WHERE hash = ?2 AND kind = 'reauth' AND expires >= ?4)",
                params![device, hash, i(now.saturating_sub(window_us)), i(now)],
                |r| r.get(0),
            )?)
        })
    }

    /// Stores a passkey. `Ok(false)`: the credential id is already registered
    /// (to anyone). `limit`: the user holds [`MAX_PASSKEYS`] already.
    pub fn passkey_add(
        &self,
        by: &AccountCaller,
        p: &PasskeyRow,
    ) -> Result<Committed<std::result::Result<bool, &'static str>>> {
        self.write(|t| {
            let n: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM passkeys WHERE user = ?1",
                [&p.user],
                |r| r.get(0),
            )?;
            if n >= MAX_PASSKEYS {
                return Ok(Err("limit"));
            }
            let added = t.conn.execute(
                "INSERT OR IGNORE INTO passkeys
                   (id, user, name, alg, public_key, sign_count, user_verified, created)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    p.id,
                    p.user,
                    p.name,
                    p.alg,
                    p.public_key,
                    i64::from(p.sign_count),
                    i64::from(p.user_verified),
                    i(t.now)
                ],
            )?;
            if added > 0 {
                t.record(on_account(t.conn, by, "passkey.added", &p.user)?)?;
            }
            Ok(Ok(added > 0))
        })
    }

    pub fn passkey(&self, id: &str) -> Result<Option<PasskeyRow>> {
        self.read(|c| {
            Ok(c.query_row(
                &format!("SELECT {COLS} FROM passkeys WHERE id = ?1"),
                [id],
                row,
            )
            .optional()?)
        })
    }

    pub fn passkeys_of(&self, user: &str) -> Result<Vec<PasskeyRow>> {
        self.read(|c| {
            let mut st = c.prepare(&format!(
                "SELECT {COLS} FROM passkeys WHERE user = ?1 ORDER BY created, id LIMIT {MAX_PASSKEYS}"
            ))?;
            let rows = st.query_map([user], row)?;
            Ok(rows.collect::<std::result::Result<_, _>>()?)
        })
    }

    /// Records a use: the new counter (never lowered) and the time.
    pub fn passkey_used(&self, id: &str, sign_count: u32) -> Result<()> {
        self.write(|t| {
            t.conn.execute(
                "UPDATE passkeys SET sign_count = MAX(sign_count, ?2), last_used = ?3 WHERE id = ?1",
                params![id, i64::from(sign_count), i(t.now)],
            )?;
            Ok(())
        })
        .map(|c| c.value)
    }

    pub fn passkey_rename(&self, user: &str, id: &str, name: &str) -> Result<bool> {
        self.write(|t| {
            Ok(t.conn.execute(
                "UPDATE passkeys SET name = ?3 WHERE id = ?1 AND user = ?2",
                params![id, user, name],
            )? > 0)
        })
        .map(|c| c.value)
    }

    /// Deletes the caller's passkey unless it is their last way to sign in
    /// (no password and no other passkey): `Ok(None)` then. `Ok(Some(false))`:
    /// no such passkey.
    pub fn passkey_delete(&self, by: &AccountCaller, id: &str) -> Result<Committed<Option<bool>>> {
        let user = by.user.as_str();
        self.write(|t| {
            let exists: bool = t
                .conn
                .query_row(
                    "SELECT 1 FROM passkeys WHERE id = ?1 AND user = ?2",
                    params![id, user],
                    |_| Ok(true),
                )
                .optional()?
                .unwrap_or(false);
            if !exists {
                return Ok(Some(false));
            }
            let others: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM passkeys WHERE user = ?1 AND id <> ?2",
                params![user, id],
                |r| r.get(0),
            )?;
            let password: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM credentials WHERE user = ?1 AND kind = 'password'",
                [user],
                |r| r.get(0),
            )?;
            if others == 0 && password == 0 {
                return Ok(None);
            }
            t.conn.execute(
                "DELETE FROM passkeys WHERE id = ?1 AND user = ?2",
                params![id, user],
            )?;
            t.record(on_account(t.conn, by, "passkey.removed", user)?)?;
            Ok(Some(true))
        })
    }

    pub fn passkey_count(&self, user: &str) -> Result<u64> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM passkeys WHERE user = ?1",
                [user],
                |r| r.get::<_, i64>(0),
            )? as u64)
        })
    }
}
