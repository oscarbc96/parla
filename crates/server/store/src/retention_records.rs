//! The action records of the retention purge: how much a run removed and
//! where, never what.
//!
//! A run removes in many transactions. Each one adds what it removed to a row
//! of `auth_state`, and the end of the run turns every row into one
//! `retention.applied` record. What a run that was cut short removed is in the
//! record of the next one.

use std::collections::BTreeMap;

use parla_server_ext::{Actor, NewAction};
use serde::{Deserialize, Serialize};

use crate::db::{OptionalExtension, params};

use super::actions::{admin_action, only_ids};
use super::error::Result;
use super::ops::{Tx, i};
use super::sign_in_records::{BATCH, NEVER_US};
use super::sqlite::SqliteStorage;
use super::types::Committed;

/// `auth_state` rows: what was removed, per conversation or workspace id.
const REMOVED: &str = "retention";

#[derive(Default, Serialize, Deserialize)]
struct Removed {
    workspace: String,
    counts: BTreeMap<String, u64>,
}

/// Adds `n` things (`messages`, `revisions`, `files`) removed from `target`, a
/// conversation of the workspace `ws` or `ws` itself.
pub(crate) fn count_removed(t: &Tx, ws: &str, target: &str, what: &str, n: usize) -> Result<()> {
    if n == 0 {
        return Ok(());
    }
    let seen: Option<String> = t
        .conn
        .query_row(
            "SELECT value FROM auth_state WHERE kind = ?1 AND id = ?2",
            params![REMOVED, target],
            |r| r.get(0),
        )
        .optional()?;
    let mut removed: Removed = seen
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default();
    removed.workspace = ws.to_owned();
    *removed.counts.entry(what.to_owned()).or_default() += n as u64;
    t.conn.execute(
        "INSERT INTO auth_state (kind, id, value, expires) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (kind, id) DO UPDATE SET value = excluded.value",
        params![
            REMOVED,
            target,
            serde_json::to_string(&removed)?,
            i(NEVER_US)
        ],
    )?;
    Ok(())
}

fn applied(target: &str, removed: Removed) -> NewAction {
    let ws = removed.workspace;
    let kind = if target == ws {
        "workspace"
    } else {
        "conversation"
    };
    let mut a = admin_action(
        "retention.applied",
        Actor::System,
        Some(&ws),
        (kind, target),
        &[],
    );
    a.counts = removed.counts;
    only_ids(a)
}

impl SqliteStorage {
    /// The end of a retention run: one record for each conversation it removed
    /// messages or revisions from and for each workspace it removed files
    /// from, a batch per call. `true`: call again.
    pub fn record_retention_run(&self) -> Result<Committed<bool>> {
        self.write(|t| {
            let rows: Vec<(String, String)> = {
                let mut st = t.conn.prepare(
                    "SELECT id, value FROM auth_state WHERE kind = ?1 ORDER BY id LIMIT ?2",
                )?;
                st.query_map(params![REMOVED, BATCH], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<std::result::Result<_, _>>()?
            };
            let full = rows.len() as i64 >= BATCH;
            for (target, removed) in rows {
                t.record(applied(&target, serde_json::from_str(&removed)?))?;
                t.conn.execute(
                    "DELETE FROM auth_state WHERE kind = ?1 AND id = ?2",
                    params![REMOVED, target],
                )?;
            }
            Ok(full)
        })
    }
}
