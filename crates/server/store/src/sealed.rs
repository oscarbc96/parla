//! Secrets sealed at rest: credentials of kind `totp` hold a
//! shared secret that must be readable by the server, so they cannot be
//! hashed. With encryption on they are sealed with an AEAD under the
//! purpose-bound key, with the user and kind as associated data.
//!
//! Rows written before encryption was turned on stay readable and are sealed
//! on their next read or by `admin rotate-key`.

use std::sync::Arc;

use crate::db::params;

use super::error::{Result, StoreError};
use super::sqlite::SqliteStorage;

/// The credential kinds that are sealed.
fn sealed_kind(kind: &str) -> bool {
    kind == "totp"
}

fn aad(user: &str, kind: &str) -> String {
    format!("{user}:{kind}")
}

fn internal(e: String) -> StoreError {
    StoreError::Internal(e)
}

impl SqliteStorage {
    /// Turns on sealing of secrets for this database.
    pub fn configure_sealer(&self, s: Arc<crate::crypt::Sealer>) {
        let _ = self.sealer.set(s);
    }

    pub(crate) fn active_sealer(&self) -> Option<&Arc<crate::crypt::Sealer>> {
        self.sealer.get().filter(|s| s.enabled())
    }

    /// What to store for `plain`: sealed when encryption is on.
    pub(crate) fn seal_credential(&self, user: &str, kind: &str, plain: &str) -> Result<String> {
        match self.active_sealer() {
            Some(s) if sealed_kind(kind) => s
                .seal(&format!("credential.{kind}"), &aad(user, kind), plain)
                .map_err(internal),
            _ => Ok(plain.to_owned()),
        }
    }

    /// The plaintext of a stored credential value.
    pub(crate) fn open_credential(&self, user: &str, kind: &str, stored: &str) -> Result<String> {
        if !sealed_kind(kind) || !crate::crypt::Sealer::is_sealed(stored) {
            return Ok(stored.to_owned());
        }
        let s = self.sealer.get().ok_or_else(|| {
            internal("a sealed secret needs the key (is encryption.master_key set?)".into())
        })?;
        s.open(&format!("credential.{kind}"), &aad(user, kind), stored)
            .map_err(internal)
    }

    pub(crate) fn credential_needs_seal(&self, kind: &str, stored: &str) -> bool {
        sealed_kind(kind)
            && self.active_sealer().is_some()
            && !crate::crypt::Sealer::is_sealed(stored)
    }

    /// Seals every plaintext secret now. Returns how many rows changed.
    pub fn seal_existing(&self) -> Result<u64> {
        if self.active_sealer().is_none() {
            return Ok(0);
        }
        let rows: Vec<(i64, String, String, String)> = self.read(|c| {
            let mut st = c.prepare("SELECT rowid, user, kind, data FROM credentials")?;
            let rows = st
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<std::result::Result<_, _>>()?;
            Ok(rows)
        })?;
        let mut n = 0;
        for (rowid, user, kind, data) in rows {
            if !self.credential_needs_seal(&kind, &data) {
                continue;
            }
            let sealed = self.seal_credential(&user, &kind, &data)?;
            self.write(|t| {
                t.conn.execute(
                    "UPDATE credentials SET data = ?2 WHERE rowid = ?1 AND data = ?3",
                    params![rowid, sealed, data],
                )?;
                Ok(())
            })?;
            n += 1;
        }
        Ok(n)
    }

    /// Rewrites the database file without free pages and empties the write
    /// ahead log, so old plaintext of values that were just sealed is gone
    /// from the files; an error when the log could not be emptied. Needs the
    /// server stopped (VACUUM takes the database).
    pub fn scrub(&self) -> Result<()> {
        self.exec_writer("VACUUM")?;
        self.empty_log()
    }

    /// `(sealed, plaintext)` counts of the secrets that should be sealed.
    pub fn sealed_census(&self) -> Result<(u64, u64)> {
        self.read(|c| {
            let mut st = c.prepare("SELECT kind, data FROM credentials")?;
            let rows =
                st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            let (mut sealed, mut plain) = (0, 0);
            for r in rows {
                let (kind, data) = r?;
                if !sealed_kind(&kind) {
                    continue;
                }
                if crate::crypt::Sealer::is_sealed(&data) {
                    sealed += 1;
                } else {
                    plain += 1;
                }
            }
            Ok((sealed, plain))
        })
    }
}
