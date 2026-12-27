//! Short-lived sign-in state in the organisation's database (migration
//! 0020): passkey challenges, the first-run setup token and the sign-in
//! throttle counters. Every row has an expiry; the hourly housekeeping job
//! calls [`SqliteStorage::auth_state_purge`]. Tables are bounded: challenges
//! by a cap per kind, throttle rows by the configured cap (and twice that
//! while entries are locked), the counts of refused attempts by the same cap
//! (see [`sign_in_records`](super::sign_in_records)).

use parla_server_ext::NewAction;

use crate::db::{OptionalExtension, params};

use super::error::Result;
use super::ops::{i, u};
use super::sign_in_records;
use super::sqlite::SqliteStorage;
use super::types::Committed;

const SEC: u64 = 1_000_000;
/// A reserved attempt that never reports a failure stops counting after this.
const PROVISIONAL_US: u64 = 120 * SEC;
/// Rows looked at when making room before the cap is allowed to stretch.
const EVICT_SCAN: i64 = 32;

/// The limits a throttle charge needs.
#[derive(Clone, Copy, Debug)]
pub struct ThrottleLimits {
    pub base_s: u64,
    pub max_s: u64,
    pub cap: usize,
}

/// What a reserved attempt charged to one key, for
/// [`SqliteStorage::throttle_settle`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThrottleHold {
    key: String,
    /// The lock-out this attempt started; 0 when it started none.
    until: u64,
}

struct Row {
    fails: u64,
    until: u64,
    last: u64,
    provisional: u64,
    prov_at: u64,
}

fn count(t: &crate::db::Connection, sql: &str, p: impl crate::db::Params) -> Result<i64> {
    Ok(t.query_row(sql, p, |r| r.get(0))?)
}

fn make_room(c: &crate::db::Connection, lim: &ThrottleLimits, now: u64) -> Result<()> {
    let mut st =
        c.prepare("SELECT id, locked_until FROM auth_throttle ORDER BY last_at LIMIT ?1")?;
    let rows: Vec<(String, u64)> = st
        .query_map([EVICT_SCAN], |r| Ok((r.get(0)?, u(r.get(1)?))))?
        .collect::<std::result::Result<_, _>>()?;
    let mut victim = rows.iter().find(|(_, l)| *l <= now).map(|(k, _)| k.clone());
    if victim.is_none() {
        let hard = i64::try_from(lim.cap.saturating_mul(2).max(1)).unwrap_or(i64::MAX);
        if count(c, "SELECT COUNT(*) FROM auth_throttle", [])? >= hard {
            victim = rows.first().map(|(k, _)| k.clone());
        }
    }
    if let Some(k) = victim {
        c.execute("DELETE FROM auth_throttle WHERE id = ?1", [&k])?;
    }
    Ok(())
}

fn row(c: &crate::db::Connection, key: &str) -> Result<Option<Row>> {
    Ok(c.query_row(
        "SELECT fails, locked_until, last_at, provisional, prov_at FROM auth_throttle WHERE id = ?1",
        [key],
        |r| {
            Ok(Row {
                fails: u(r.get(0)?),
                until: u(r.get(1)?),
                last: u(r.get(2)?),
                provisional: u(r.get(3)?),
                prov_at: u(r.get(4)?),
            })
        },
    )
    .optional()?)
}

/// Counts an attempt against `key` and answers the lock-out it started (0:
/// none). Only a failure moves `last_at`, the time old failures are forgotten
/// from: a reserved attempt may still succeed.
fn charge(
    c: &crate::db::Connection,
    lim: &ThrottleLimits,
    key: &str,
    now: u64,
    free: u32,
    provisional: bool,
) -> Result<u64> {
    let forget = lim.max_s * 2 * SEC;
    let existing = row(c, key)?;
    if existing.is_none()
        && count(c, "SELECT COUNT(*) FROM auth_throttle", [])?
            >= i64::try_from(lim.cap).unwrap_or(i64::MAX)
    {
        make_room(c, lim, now)?;
    }
    let mut e = existing.unwrap_or(Row {
        fails: 0,
        until: 0,
        last: now,
        provisional: 0,
        prov_at: now,
    });
    if e.provisional > 0 && now.saturating_sub(e.prov_at) >= PROVISIONAL_US {
        e.fails = e.fails.saturating_sub(e.provisional);
        e.provisional = 0;
    }
    if now.saturating_sub(e.last) >= forget && e.until <= now {
        e.fails = 0;
        e.provisional = 0;
        e.last = now;
    }
    if provisional {
        e.provisional += 1;
        e.prov_at = now;
        e.fails = e.fails.saturating_add(1);
    } else if e.provisional > 0 {
        e.provisional -= 1;
    } else {
        e.fails = e.fails.saturating_add(1);
    }
    if !provisional {
        e.last = now;
    }
    let mut started = 0;
    if e.fails > u64::from(free) {
        let exp = (e.fails - u64::from(free) - 1).min(20);
        let delay = lim.base_s.saturating_mul(1u64 << exp).min(lim.max_s);
        started = now + delay * SEC;
        e.until = started;
    }
    c.execute(
        "INSERT INTO auth_throttle (id, fails, locked_until, last_at, provisional, prov_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (id) DO UPDATE SET fails = excluded.fails,
           locked_until = excluded.locked_until, last_at = excluded.last_at,
           provisional = excluded.provisional, prov_at = excluded.prov_at",
        params![
            key,
            i(e.fails),
            i(e.until),
            i(e.last),
            i(e.provisional),
            i(e.prov_at)
        ],
    )?;
    Ok(started)
}

/// Takes back what a reserved attempt charged: its own count, and the lock-out
/// it started unless a later attempt has moved that. Failures stay.
fn settle(c: &crate::db::Connection, hold: &ThrottleHold, now: u64) -> Result<()> {
    // Dropped to make room, or cleared: nothing is left to take back.
    let Some(mut e) = row(c, &hold.key)? else {
        return Ok(());
    };
    if e.provisional > 0 {
        e.provisional -= 1;
        e.fails = e.fails.saturating_sub(1);
    }
    if hold.until != 0 && e.until == hold.until {
        e.until = 0;
    }
    if e.fails == 0 && e.until <= now {
        c.execute("DELETE FROM auth_throttle WHERE id = ?1", [&hold.key])?;
        return Ok(());
    }
    c.execute(
        "UPDATE auth_throttle SET fails = ?2, locked_until = ?3, provisional = ?4 WHERE id = ?1",
        params![&hold.key, i(e.fails), i(e.until), i(e.provisional)],
    )?;
    Ok(())
}

impl SqliteStorage {
    /// Stores `value` under `(kind, id)`, replacing an earlier one. When the
    /// kind already holds `cap` live rows (and this one is new) it refuses:
    /// `Ok(false)`.
    pub fn auth_state_put(
        &self,
        kind: &str,
        id: &str,
        value: &str,
        expires: u64,
        cap: usize,
    ) -> Result<bool> {
        self.write(|t| {
            let known: i64 = count(
                t.conn,
                "SELECT COUNT(*) FROM auth_state WHERE kind = ?1 AND id = ?2",
                params![kind, id],
            )?;
            if known == 0 {
                let cap = i64::try_from(cap).unwrap_or(i64::MAX);
                let n = count(
                    t.conn,
                    "SELECT COUNT(*) FROM auth_state WHERE kind = ?1",
                    [kind],
                )?;
                if n >= cap {
                    t.conn.execute(
                        "DELETE FROM auth_state WHERE kind = ?1 AND expires <= ?2",
                        params![kind, i(t.now)],
                    )?;
                    let n = count(
                        t.conn,
                        "SELECT COUNT(*) FROM auth_state WHERE kind = ?1",
                        [kind],
                    )?;
                    if n >= cap {
                        return Ok(false);
                    }
                }
            }
            t.conn.execute(
                "INSERT INTO auth_state (kind, id, value, expires) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (kind, id) DO UPDATE SET value = excluded.value,
                   expires = excluded.expires",
                params![kind, id, value, i(expires)],
            )?;
            Ok(true)
        })
        .map(|c| c.value)
    }

    /// Stores `value` only when `(kind, id)` is free (an expired row counts
    /// as free). `Ok(false)`: a live row is there.
    pub fn auth_state_put_new(
        &self,
        kind: &str,
        id: &str,
        value: &str,
        expires: u64,
    ) -> Result<bool> {
        self.write(|t| {
            t.conn.execute(
                "DELETE FROM auth_state WHERE kind = ?1 AND id = ?2 AND expires <= ?3",
                params![kind, id, i(t.now)],
            )?;
            Ok(t.conn.execute(
                "INSERT INTO auth_state (kind, id, value, expires) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (kind, id) DO NOTHING",
                params![kind, id, value, i(expires)],
            )? > 0)
        })
        .map(|c| c.value)
    }

    /// The live value under `(kind, id)`.
    pub fn auth_state_get(&self, kind: &str, id: &str, now: u64) -> Result<Option<String>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT value FROM auth_state WHERE kind = ?1 AND id = ?2 AND expires > ?3",
                params![kind, id, i(now)],
                |r| r.get(0),
            )
            .optional()?)
        })
    }

    /// Takes (deletes and returns) the value under `(kind, id)`: single use,
    /// answered or not. `None` when absent or expired.
    pub fn auth_state_take(&self, kind: &str, id: &str, now: u64) -> Result<Option<String>> {
        self.write(|t| {
            let row: Option<(String, u64)> = t
                .conn
                .query_row(
                    "DELETE FROM auth_state WHERE kind = ?1 AND id = ?2 RETURNING value, expires",
                    params![kind, id],
                    |r| Ok((r.get(0)?, u(r.get(1)?))),
                )
                .optional()?;
            Ok(row.and_then(|(v, exp)| (exp > now).then_some(v)))
        })
        .map(|c| c.value)
    }

    /// Deletes every row of `kind` (the setup token once an owner exists).
    pub fn auth_state_clear(&self, kind: &str) -> Result<()> {
        self.write(|t| {
            t.conn
                .execute("DELETE FROM auth_state WHERE kind = ?1", [kind])?;
            Ok(())
        })
        .map(|c| c.value)
    }

    /// Live rows of `kind`.
    pub fn auth_state_len(&self, kind: &str, now: u64) -> Result<usize> {
        self.read(|c| {
            let n = count(
                c,
                "SELECT COUNT(*) FROM auth_state WHERE kind = ?1 AND expires > ?2",
                params![kind, i(now)],
            )?;
            Ok(usize::try_from(n).unwrap_or(0))
        })
    }

    /// Housekeeping: drops expired state rows and throttle rows that are no
    /// longer locked and last failed more than twice `max_s` ago.
    pub fn auth_state_purge(&self, now: u64, max_s: u64) -> Result<u64> {
        self.write(|t| {
            let a = t
                .conn
                .execute("DELETE FROM auth_state WHERE expires <= ?1", [i(now)])?;
            let b = t.conn.execute(
                "DELETE FROM auth_throttle WHERE locked_until <= ?1 AND last_at <= ?2",
                params![i(now), i(now.saturating_sub(max_s * 2 * SEC))],
            )?;
            Ok((a + b) as u64)
        })
        .map(|c| c.value)
    }

    // ---- throttle ----

    /// `Some(seconds)` while `key` is locked out.
    pub fn throttle_check(&self, key: &str, now: u64) -> Result<Option<u64>> {
        self.read(|c| lock_secs(c, key, now))
    }

    /// Checks every `(key, free)` and, when none is locked, charges a
    /// provisional attempt to each, in one transaction. `Err(seconds)` is
    /// the longest lock-out (nothing is charged then); `Ok` is what
    /// [`throttle_settle`](Self::throttle_settle) takes back on a success.
    ///
    /// A refusal is counted once, against its address (the first `addr:`
    /// key), and an attempt let through records what was refused from there
    /// before it.
    pub fn throttle_reserve(
        &self,
        lim: &ThrottleLimits,
        keys: &[(String, u32)],
        now: u64,
    ) -> Result<Committed<std::result::Result<Vec<ThrottleHold>, u64>>> {
        self.write(|t| {
            let mut worst: Option<u64> = None;
            for (k, _) in keys {
                if let Some(s) = lock_secs(t.conn, k, now)? {
                    worst = Some(worst.map_or(s, |w| w.max(s)));
                }
            }
            let mut addresses = keys.iter().filter(|(k, _)| k.starts_with("addr:"));
            if let Some(secs) = worst {
                if let Some((k, _)) = addresses.next() {
                    sign_in_records::count_refused(t, k, lim.cap)?;
                }
                return Ok(Err(secs));
            }
            for (k, _) in addresses {
                sign_in_records::summarise_refused(t, k)?;
            }
            let mut held = Vec::with_capacity(keys.len());
            for (k, free) in keys {
                held.push(ThrottleHold {
                    key: k.clone(),
                    until: charge(t.conn, lim, k, now, *free, true)?,
                });
            }
            Ok(Ok(held))
        })
    }

    /// Ends a reserved attempt that succeeded, in one transaction: every key
    /// it `held` is as it was before the attempt, with the failures counted
    /// there, and the keys in `clear` (those of the account that proved
    /// itself) are forgotten.
    pub fn throttle_settle(&self, held: &[ThrottleHold], clear: &[String], now: u64) -> Result<()> {
        self.write(|t| {
            for h in held.iter().filter(|h| !clear.contains(&h.key)) {
                settle(t.conn, h, now)?;
            }
            for k in clear {
                t.conn
                    .execute("DELETE FROM auth_throttle WHERE id = ?1", [k])?;
            }
            Ok(())
        })
        .map(|c| c.value)
    }

    /// Records a failure; after `free` of them the delay starts and doubles.
    pub fn throttle_fail(
        &self,
        lim: &ThrottleLimits,
        key: &str,
        now: u64,
        free: u32,
    ) -> Result<()> {
        self.write(|t| charge(t.conn, lim, key, now, free, false).map(|_| ()))
            .map(|c| c.value)
    }

    /// [`throttle_fail`](Self::throttle_fail) for several keys in one
    /// transaction (so a request costs one write however many keys it has),
    /// with the record of the failure.
    pub fn throttle_fail_many(
        &self,
        lim: &ThrottleLimits,
        keys: &[(String, u32)],
        now: u64,
        record: Option<NewAction>,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            for (k, free) in keys {
                charge(t.conn, lim, k, now, *free, false)?;
            }
            if let Some(a) = record {
                t.record(a)?;
            }
            Ok(())
        })
    }

    /// Failures held against `key` right now.
    pub fn throttle_fails(&self, key: &str) -> Result<u32> {
        self.read(|c| {
            let n: Option<i64> = c
                .query_row(
                    "SELECT fails FROM auth_throttle WHERE id = ?1",
                    [key],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(u32::try_from(n.unwrap_or(0)).unwrap_or(u32::MAX))
        })
    }

    /// Forgets a key after a success.
    pub fn throttle_succeed(&self, key: &str) -> Result<()> {
        self.write(|t| {
            t.conn
                .execute("DELETE FROM auth_throttle WHERE id = ?1", [key])?;
            Ok(())
        })
        .map(|c| c.value)
    }

    /// [`throttle_succeed`](Self::throttle_succeed) for several keys in one
    /// transaction.
    pub fn throttle_succeed_many(&self, keys: &[String]) -> Result<()> {
        self.write(|t| {
            for k in keys {
                t.conn
                    .execute("DELETE FROM auth_throttle WHERE id = ?1", [k])?;
            }
            Ok(())
        })
        .map(|c| c.value)
    }

    /// Rows held.
    pub fn throttle_len(&self) -> Result<usize> {
        self.read(|c| {
            let n = count(c, "SELECT COUNT(*) FROM auth_throttle", [])?;
            Ok(usize::try_from(n).unwrap_or(0))
        })
    }
}

fn lock_secs(c: &crate::db::Connection, key: &str, now: u64) -> Result<Option<u64>> {
    let until: Option<i64> = c
        .query_row(
            "SELECT locked_until FROM auth_throttle WHERE id = ?1",
            [key],
            |r| r.get(0),
        )
        .optional()?;
    Ok(until
        .map(u)
        .filter(|&l| l > now)
        .map(|l| (l - now).div_ceil(SEC).max(1)))
}
