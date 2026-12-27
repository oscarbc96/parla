//! Action records: written in the transaction of the change they describe,
//! read back in commit order after a cursor.

use super::sign_in_records::known;
use parla_server_ext::{
    ActionCursor, ActionError, ActionPage, ActionRecord, Actor, NewAction, Outcome, Target,
};

use crate::db::{Connection, Row, params};

use super::clock::new_id;
use super::error::{Result, StoreError};
use super::ops::{self, Tx, i, u};

/// Most records in one page.
const PAGE_MAX: u32 = 1000;

const COLUMNS: &str = "seq, id, time, workspace, action, actor_kind, actor_id, target_kind, \
                       target_id, source_ip, device_id, outcome, ids_json, \
                       counts_json";

impl Tx<'_> {
    /// Writes a record with this transaction: it commits or rolls back with
    /// the change it describes. The commit returns it in
    /// [`Committed::actions`](super::types::Committed::actions).
    ///
    /// No name prefix is checked here: the code that holds a `Tx` is trusted.
    /// The source address is kept or dropped by this store's own
    /// [`StoreLimits::record_source_address`](super::types::StoreLimits), which
    /// is `actions.source_address` only in storage the server opened itself.
    pub fn record(&mut self, mut action: NewAction) -> Result<ActionRecord> {
        action
            .validate()
            .map_err(|e| StoreError::InvalidRequest(e.to_string()))?;
        if !self.limits.record_source_address {
            action.source_ip = None;
        }
        let org = ops::org(self.conn)?;
        let seq: i64 = self.conn.query_row(
            "UPDATE action_state SET head = head + 1 WHERE id = 1 RETURNING head",
            [],
            |r| r.get(0),
        )?;
        let (actor_kind, actor_id) = match &action.actor {
            Actor::User(id) => ("user", Some(id.as_str())),
            Actor::App(id) => ("app", Some(id.as_str())),
            Actor::System => ("system", None),
            Actor::Operator => ("operator", None),
        };
        let outcome = match action.outcome {
            Outcome::Ok => "ok",
            Outcome::Denied => "denied",
            Outcome::Failed => "failed",
        };
        let id = new_id("act_");
        let ids = serde_json::to_string(&action.ids)?;
        let counts = serde_json::to_string(&action.counts)?;
        self.conn
            .prepare_cached(
                "INSERT INTO actions (seq, id, time, workspace, action, actor_kind, actor_id,
                 target_kind, target_id, source_ip, device_id, outcome, ids_json, counts_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            )?
            .execute(params![
                seq,
                id,
                i(self.now),
                action.workspace,
                action.action,
                actor_kind,
                actor_id,
                action.target.kind,
                action.target.id,
                action.source_ip.map(|a| a.to_string()),
                action.device,
                outcome,
                ids,
                counts
            ])?;
        let cursor = ActionCursor {
            epoch: org.epoch,
            seq: u(seq),
            id: Some(id.clone()),
        };
        let record = ActionRecord {
            id,
            cursor,
            org: org.id,
            time: self.now,
            action,
        };
        self.actions.push(record.clone());
        Ok(record)
    }
}

/// Turns an actor or workspace id no record may hold (an import keeps the
/// source's) into `unknown`.
pub fn known_origin(a: &mut NewAction) {
    if let Actor::User(id) | Actor::App(id) = &mut a.actor {
        *id = known(id);
    }
    if let Some(ws) = &mut a.workspace {
        *ws = known(ws);
    }
}

/// A record about the export `id`. `scope` is the job's: `admin`, `member`
/// or `workspace:{id}`.
pub fn export_action(
    name: &str,
    actor: Actor,
    id: &str,
    scope: &str,
    schedule: Option<&str>,
) -> NewAction {
    let mut a = NewAction::new(name, actor, "export", id);
    let (kind, workspace) = match scope.split_once(':') {
        Some((kind, ws)) => (kind, Some(ws.to_owned())),
        None => (scope, None),
    };
    a.workspace = workspace;
    a.target.id = known(&a.target.id);
    known_origin(&mut a);
    a.ids.insert("scope".into(), kind.to_owned());
    if let Some(s) = schedule {
        a.ids.insert("schedule".into(), s.to_owned());
    }
    a
}

impl Tx<'_> {
    /// [`record`](Self::record) for an export, unless export records are off
    /// ([`StoreLimits::record_exports`](super::types::StoreLimits)).
    pub fn record_export(&mut self, action: NewAction) -> Result<()> {
        if self.limits.record_exports {
            self.record(action)?;
        }
        Ok(())
    }

    /// Runs `f` under a savepoint. When it fails, its writes and the events
    /// and records it added are undone and its error is the inner result; the
    /// rest of the transaction goes on.
    pub fn savepoint<T>(
        &mut self,
        name: &'static str,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<Result<T>> {
        self.conn.execute_batch(&format!("SAVEPOINT {name}"))?;
        let (events, actions) = (self.events.len(), self.actions.len());
        let r = f(self);
        if r.is_err() {
            self.conn
                .execute_batch(&format!("ROLLBACK TO {name}; RELEASE {name}"))?;
            self.events.truncate(events);
            self.actions.truncate(actions);
        } else {
            self.conn.execute_batch(&format!("RELEASE {name}"))?;
        }
        Ok(r)
    }
}

/// The stored columns of one record, in [`COLUMNS`] order.
fn row(r: &Row, epoch: &str, org: &str) -> rusqlite::Result<ActionRecord> {
    let actor_id: Option<String> = r.get(6)?;
    let actor = match r.get::<_, String>(5)?.as_str() {
        "user" => Actor::User(actor_id.unwrap_or_default()),
        "app" => Actor::App(actor_id.unwrap_or_default()),
        "operator" => Actor::Operator,
        _ => Actor::System,
    };
    let outcome = match r.get::<_, String>(11)?.as_str() {
        "ok" => Outcome::Ok,
        "denied" => Outcome::Denied,
        _ => Outcome::Failed,
    };
    let source_ip: Option<String> = r.get(9)?;
    let id: String = r.get(1)?;
    Ok(ActionRecord {
        cursor: ActionCursor {
            epoch: epoch.to_owned(),
            seq: u(r.get(0)?),
            id: Some(id.clone()),
        },
        id,
        org: org.to_owned(),
        time: u(r.get(2)?),
        action: NewAction {
            workspace: r.get(3)?,
            action: r.get(4)?,
            actor,
            target: Target {
                kind: r.get(7)?,
                id: r.get(8)?,
            },
            source_ip: source_ip.and_then(|s| s.parse().ok()),
            device: r.get(10)?,
            outcome,
            ids: serde_json::from_str(&r.get::<_, String>(12)?).unwrap_or_default(),
            counts: serde_json::from_str(&r.get::<_, String>(13)?).unwrap_or_default(),
        },
    })
}

pub(crate) fn read(
    conn: &Connection,
    after: Option<&ActionCursor>,
    limit: u32,
) -> Result<ActionPage> {
    let org = ops::org(conn)?;
    let (head, floor, floor_id): (i64, i64, Option<String>) = conn.query_row(
        "SELECT head, floor, floor_id FROM action_state WHERE id = 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let (start, start_id) = match after {
        Some(c) if c.epoch != org.epoch || c.seq > u(head) => {
            return Err(StoreError::CursorUnknown);
        }
        Some(c) if c.seq < u(floor) => {
            return Err(StoreError::CursorTrimmed {
                oldest: u(floor) + 1,
            });
        }
        Some(c) => {
            // The record at the cursor must be the one it was taken at: after
            // a restore the same position can hold another.
            let held: Option<String> = if c.seq == u(floor) {
                floor_id
            } else {
                conn.query_row("SELECT id FROM actions WHERE seq = ?1", [i(c.seq)], |r| {
                    r.get(0)
                })?
            };
            if held != c.id {
                return Err(StoreError::CursorUnknown);
            }
            (c.seq, held)
        }
        None => (u(floor), floor_id),
    };
    let limit = limit.clamp(1, PAGE_MAX) as usize;
    let mut st = conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM actions WHERE seq > ?1 ORDER BY seq LIMIT ?2"
    ))?;
    let mut records = st
        .query_map(params![i(start), limit as i64 + 1], |r| {
            row(r, &org.epoch, &org.id)
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let has_more = records.len() > limit;
    records.truncate(limit);
    let cursor = records.last().map_or_else(
        || ActionCursor {
            epoch: org.epoch.clone(),
            seq: start,
            id: start_id,
        },
        |r| r.cursor.clone(),
    );
    Ok(ActionPage {
        records,
        cursor,
        has_more,
    })
}

/// Removes records older than `older_than`, oldest first, and remembers how
/// far that reached.
pub(crate) fn trim(tx: &mut Tx, older_than: u64) -> Result<u64> {
    let cutoff: Option<i64> = tx.conn.query_row(
        "SELECT MAX(seq) FROM actions WHERE time < ?1",
        [i(older_than)],
        |r| r.get(0),
    )?;
    let Some(cutoff) = cutoff else { return Ok(0) };
    // Before the delete: the floor keeps the id of the last record removed.
    tx.conn.execute(
        "UPDATE action_state SET floor = ?1,
         floor_id = (SELECT id FROM actions WHERE seq = ?1) WHERE id = 1",
        [cutoff],
    )?;
    let removed = tx
        .conn
        .execute("DELETE FROM actions WHERE seq <= ?1", [cutoff])?;
    Ok(removed as u64)
}

/// The record log's error for a storage error.
pub fn action_error(e: StoreError) -> ActionError {
    match e {
        StoreError::CursorTrimmed { oldest } => ActionError::Trimmed { oldest },
        StoreError::CursorUnknown => ActionError::UnknownCursor,
        StoreError::InvalidRequest(m) => ActionError::Invalid(m),
        e => ActionError::Unavailable(e.body().error.message),
    }
}
