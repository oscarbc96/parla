//! Admin analytics (protocol 9.40.9): daily counters kept in the write path.
//! Nothing here scans messages; a request reads at most a few hundred small
//! rows. Rollups older than 13 months are removed when a new day starts.

use crate::store::db::{Connection, params};
use serde_json::{Value, json};

use super::error::{Result, StoreError};
use super::ops::{self, Tx, i};
use super::sqlite::SqliteStorage;

const DAY_US: u64 = 86_400_000_000;
/// Days of rollups kept (13 months).
const RETAIN_DAYS: u64 = 395;
/// Most days a report covers.
const MAX_SPAN: i64 = 400;

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

fn member_level(conn: &Connection, ws: &str) -> Result<bool> {
    Ok(super::admin::settings_value(conn, ws)?["member_analytics"]
        .as_bool()
        .unwrap_or(true))
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn date_of(day: i64) -> String {
    let (y, m, d) = civil_from_days(day);
    format!("{y:04}-{m:02}-{d:02}")
}

fn parse_date(s: &str) -> Result<i64> {
    let parts: Vec<&str> = s.split('-').collect();
    let [y, m, d] = parts.as_slice() else {
        return Err(bad("dates are YYYY-MM-DD"));
    };
    let (y, m, d): (i64, i64, i64) = (
        y.parse().map_err(|_| bad("dates are YYYY-MM-DD"))?,
        m.parse().map_err(|_| bad("dates are YYYY-MM-DD"))?,
        d.parse().map_err(|_| bad("dates are YYYY-MM-DD"))?,
    );
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || !(1970..=9999).contains(&y) {
        return Err(bad("dates are YYYY-MM-DD"));
    }
    Ok(days_from_civil(y, m, d))
}

fn today_row(tx: &Tx, ws: &str) -> Result<i64> {
    let day = (tx.now / DAY_US) as i64;
    let fresh = tx.conn.execute(
        "INSERT OR IGNORE INTO analytics_daily (workspace, day) VALUES (?1, ?2)",
        params![ws, day],
    )?;
    if fresh == 1 {
        let cutoff = day - RETAIN_DAYS as i64;
        for t in ["analytics_daily", "analytics_conv", "analytics_members"] {
            tx.conn.execute(
                &format!("DELETE FROM {t} WHERE workspace = ?1 AND day < ?2"),
                params![ws, cutoff],
            )?;
        }
    }
    Ok(day)
}

/// A user message was posted in `conv` (of `kind`).
pub(crate) fn on_post(tx: &mut Tx, ws: &str, user: &str, conv: &str, kind: &str) -> Result<()> {
    let day = today_row(tx, ws)?;
    let col = match kind {
        "channel" => "public_msgs",
        "private" => "private_msgs",
        _ => "direct_msgs",
    };
    tx.conn.execute(
        &format!("UPDATE analytics_daily SET {col} = {col} + 1 WHERE workspace = ?1 AND day = ?2"),
        params![ws, day],
    )?;
    tx.conn.execute(
        "INSERT INTO analytics_conv (workspace, day, conversation, msgs) VALUES (?1, ?2, ?3, 1)
         ON CONFLICT (workspace, day, conversation) DO UPDATE SET msgs = msgs + 1",
        params![ws, day, conv],
    )?;
    if member_level(tx.conn, ws)? {
        tx.conn.execute(
            "INSERT INTO analytics_members (workspace, day, user, msgs) VALUES (?1, ?2, ?3, 1)
             ON CONFLICT (workspace, day, user) DO UPDATE SET msgs = msgs + 1",
            params![ws, day, user],
        )?;
    }
    Ok(())
}

/// A file of `bytes` became available in `ws`.
pub(crate) fn on_file(tx: &mut Tx, ws: &str, bytes: u64) -> Result<()> {
    let day = today_row(tx, ws)?;
    tx.conn.execute(
        "UPDATE analytics_daily SET files = files + 1, bytes = bytes + ?3 WHERE workspace = ?1 AND day = ?2",
        params![ws, day, i(bytes)],
    )?;
    Ok(())
}

fn distinct_users(conn: &Connection, ws: &str, from: i64, to: i64) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(DISTINCT user) FROM analytics_members WHERE workspace = ?1 AND day BETWEEN ?2 AND ?3",
        params![ws, from, to],
        |r| r.get(0),
    )?)
}

impl SqliteStorage {
    /// The report of `GET /admin/analytics` (admins and owners).
    pub fn analytics(
        &self,
        ws: &str,
        actor: &str,
        from: &str,
        to: &str,
        granularity: &str,
    ) -> Result<Value> {
        self.read(|c| {
            match ops::workspace_role(c, ws, actor)?.as_deref() {
                Some("owner" | "admin") => {}
                _ => return Err(StoreError::Forbidden("only admins see analytics".into())),
            }
            let (f, t) = (parse_date(from)?, parse_date(to)?);
            if t < f || t - f + 1 > MAX_SPAN {
                return Err(bad("the range is 1 to 400 days"));
            }
            if !matches!(granularity, "day" | "week" | "month") {
                return Err(bad("granularity is day, week or month"));
            }
            let members_on = member_level(c, ws)?;
            // Buckets of the range: (label day, first day, last day).
            let mut buckets: Vec<(i64, i64, i64)> = vec![];
            let mut d = f;
            while d <= t {
                let end = match granularity {
                    "day" => d,
                    "week" => (d + 6).min(t),
                    _ => {
                        let (y, m, _) = civil_from_days(d);
                        let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
                        (days_from_civil(ny, nm, 1) - 1).min(t)
                    }
                };
                buckets.push((d, d, end));
                d = end + 1;
            }
            let mut series = vec![];
            for (label, a, b) in buckets {
                let (p, q, di, files, bytes): (i64, i64, i64, i64, i64) = c.query_row(
                    "SELECT COALESCE(SUM(public_msgs),0), COALESCE(SUM(private_msgs),0),
                            COALESCE(SUM(direct_msgs),0), COALESCE(SUM(files),0), COALESCE(SUM(bytes),0)
                     FROM analytics_daily WHERE workspace = ?1 AND day BETWEEN ?2 AND ?3",
                    params![ws, a, b],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )?;
                let mut e = json!({
                    "day": date_of(label),
                    "messages": { "public": p, "private": q, "direct": di },
                    "files": files, "storage_bytes": bytes,
                    "active_members": null, "active_7d": null, "active_28d": null,
                });
                if members_on {
                    e["active_members"] = json!(distinct_users(c, ws, a, b)?);
                    e["active_7d"] = json!(distinct_users(c, ws, b - 6, b)?);
                    e["active_28d"] = json!(distinct_users(c, ws, b - 27, b)?);
                }
                series.push(e);
            }
            let mut st = c.prepare(
                "SELECT CASE WHEN v.kind = 'channel' THEN a.conversation
                             WHEN v.kind = 'private' THEN 'private' ELSE 'direct' END AS k,
                        SUM(a.msgs) AS n,
                        MAX(CASE WHEN v.kind = 'channel' THEN 'channel'
                             WHEN v.kind = 'private' THEN 'private' ELSE 'direct' END),
                        MAX(CASE WHEN v.kind = 'channel' THEN v.name END)
                 FROM analytics_conv a
                 LEFT JOIN conversations v ON v.id = a.conversation
                 WHERE a.workspace = ?1 AND a.day BETWEEN ?2 AND ?3
                 GROUP BY k ORDER BY n DESC, k LIMIT 10",
            )?;
            let top: Vec<Value> = st
                .query_map(params![ws, f, t], |r| {
                    let kind: Option<String> = r.get(2)?;
                    let name: Option<String> = r.get(3)?;
                    // Private and direct conversations are listed as two
                    // totals, never by id.
                    let public = kind.as_deref() == Some("channel");
                    Ok(json!({
                        "conversation": if public { Some(r.get::<_, String>(0)?) } else { None },
                        "messages": r.get::<_, i64>(1)?,
                        "kind": kind,
                        "name": if public { name } else { None },
                    }))
                })?
                .collect::<std::result::Result<_, _>>()?;
            let mut out = json!({
                "from": from, "to": to, "granularity": granularity,
                "series": series, "top_conversations": top,
            });
            if members_on {
                let mut st = c.prepare(
                    "SELECT user, MAX(day), SUM(msgs) FROM analytics_members
                     WHERE workspace = ?1 AND day BETWEEN ?2 AND ?3
                     GROUP BY user ORDER BY SUM(msgs) DESC, user LIMIT 200",
                )?;
                let members: Vec<Value> = st
                    .query_map(params![ws, f, t], |r| {
                        Ok(json!({
                            "user": r.get::<_, String>(0)?,
                            "last_active": date_of(r.get(1)?),
                            "messages": r.get::<_, i64>(2)?,
                        }))
                    })?
                    .collect::<std::result::Result<_, _>>()?;
                out["members"] = json!(members);
            }
            Ok(out)
        })
    }

    /// Test and operator aid: the day of the store's clock.
    pub fn analytics_today(&self) -> String {
        date_of((self.now_us() / DAY_US) as i64)
    }
}
