//! Action records: written in the transaction of the change they describe,
//! read back in commit order after a cursor.

use parla_server_ext::{
    ActionCursor, ActionError, ActionPage, ActionRecord, Actor, NewAction, Outcome, Target,
};

use std::cell::RefCell;
use std::net::IpAddr;

use serde_json::Value;

use crate::db::{Connection, Row, params};

use super::account_controls::OPERATOR;
use super::clock::new_id;
use super::error::{Result, StoreError};
use super::ops::{self, Tx, i, u};
use super::sign_in_records::known;

/// Most records in one page.
const PAGE_MAX: u32 = 1000;

const COLUMNS: &str = "seq, id, time, workspace, action, actor_kind, actor_id, target_kind, \
                       target_id, source_ip, device_id, outcome, ids_json, \
                       counts_json";

/// Where a request came from, for the records of what it changes.
#[derive(Clone, Default)]
pub struct RecordSource {
    pub device: Option<String>,
    pub source_ip: Option<IpAddr>,
}

thread_local! {
    static SOURCE: RefCell<RecordSource> = RefCell::default();
}

/// Runs `f` with `source` as the origin of the administrative records it
/// writes on this thread.
pub fn with_source<T>(source: RecordSource, f: impl FnOnce() -> T) -> T {
    /// Puts the former origin back, also when `f` panics: the thread is reused.
    struct Restore(RecordSource);
    impl Drop for Restore {
        fn drop(&mut self) {
            SOURCE.set(std::mem::take(&mut self.0));
        }
    }
    let _restore = Restore(SOURCE.replace(source));
    f()
}

pub(crate) fn source() -> RecordSource {
    SOURCE.with_borrow(Clone::clone)
}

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
    a.ids.insert("scope".into(), kind.to_owned());
    if let Some(s) = schedule {
        a.ids.insert("schedule".into(), s.to_owned());
    }
    // An import may have kept an id no record holds.
    only_ids(a)
}

impl Tx<'_> {
    /// [`record`](Self::record) for data that left the server, or was
    /// refused: a bot is an app, and a refused download names a file and a
    /// workspace only when they are there, never what was typed.
    pub fn record_read(&mut self, mut action: NewAction) -> Result<()> {
        if let Actor::User(id) = &action.actor {
            action.actor = actor_of(self.conn, id)?;
        }
        if action.action == "file.downloaded" && action.outcome == Outcome::Denied {
            let exists = |sql: &str, id: &str| -> Result<bool> {
                Ok(self.conn.query_row(sql, [id], |r| r.get(0))?)
            };
            if let Some(ws) = &action.workspace
                && !exists("SELECT EXISTS(SELECT 1 FROM workspaces WHERE id = ?1)", ws)?
            {
                action.workspace = None;
            }
            let ws = action.workspace.as_deref().unwrap_or_default();
            let known: bool = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM files WHERE id = ?1 AND workspace = ?2)",
                [action.target.id.as_str(), ws],
                |r| r.get(0),
            )?;
            if !known {
                action.target.id = "unknown".into();
            }
        }
        self.record(action)?;
        Ok(())
    }

    /// [`record_read`](Self::record_read) for an export, unless export records are off
    /// ([`StoreLimits::record_exports`](super::types::StoreLimits)).
    pub fn record_export(&mut self, action: NewAction) -> Result<()> {
        if self.limits.record_exports {
            self.record_read(action)?;
        }
        Ok(())
    }

    /// Writes the record of an administrative change by `actor`: a user id,
    /// `system` or the operator.
    /// `target` is a kind and an id, `ids` further identifiers: names and
    /// ids only, never a value someone typed. An id in another form than the
    /// server's (an import may keep one) never stops the change: it is
    /// written as `unknown`.
    pub(crate) fn record_admin(
        &mut self,
        name: &str,
        actor: &str,
        ws: Option<&str>,
        target: (&str, &str),
        ids: &[(&str, &str)],
    ) -> Result<()> {
        let actor = match actor {
            "system" => Actor::System,
            a if a == OPERATOR => Actor::Operator,
            a => actor_of(self.conn, a)?,
        };
        let mut a = admin_action(name, actor, ws, target, ids);
        // What the server does by itself during a request is not the caller's.
        if a.actor != Actor::System {
            a.source_ip = self.source.source_ip;
            a.device = self.source.device.clone();
        }
        self.record(only_ids(a))?;
        Ok(())
    }

    /// `workspace.setting_changed` or `org.setting_changed` for each setting
    /// whose value differs between two settings views, never the value.
    pub(crate) fn record_settings(
        &mut self,
        actor: &str,
        ws: Option<&str>,
        before: &Value,
        after: &Value,
    ) -> Result<()> {
        let org = ops::org(self.conn)?.id;
        let (name, target) = settings_target(ws, &org);
        for ids in changed_settings(before, after) {
            self.record_admin(name, actor, ws, target, &ids)?;
        }
        Ok(())
    }
}

/// The action name and target of a changed setting of `ws`, or of the
/// organisation.
pub(crate) fn settings_target<'a>(
    ws: Option<&'a str>,
    org: &'a str,
) -> (&'static str, (&'static str, &'a str)) {
    match ws {
        Some(w) => ("workspace.setting_changed", ("workspace", w)),
        None => ("org.setting_changed", ("org", org)),
    }
}

/// The settings of `after` that differ in `before`, as the identifiers of
/// their records: `setting`, and for one of the permissions `permission` too.
/// Settings `before` does not have are left out.
pub(crate) fn changed_settings<'a>(
    before: &Value,
    after: &'a Value,
) -> Vec<Vec<(&'static str, &'a str)>> {
    let differing = |before: &Value, after: &'a Value| -> Vec<&'a String> {
        let (Some(b), Some(a)) = (before.as_object(), after.as_object()) else {
            return vec![];
        };
        a.iter()
            .filter(|(k, v)| b.get(*k).is_some_and(|old| old != *v))
            .map(|(k, _)| k)
            .collect()
    };
    let mut out = vec![];
    for setting in differing(before, after) {
        if setting == "permissions" {
            for p in differing(&before[setting], &after[setting]) {
                out.push(vec![("setting", setting.as_str()), ("permission", p)]);
            }
        } else {
            out.push(vec![("setting", setting.as_str())]);
        }
    }
    out
}

/// `a` with each id a record may not hold written as `unknown`, by [`known`].
pub fn only_ids(mut a: NewAction) -> NewAction {
    a.target.id = known(&a.target.id);
    if let Actor::User(id) | Actor::App(id) = &mut a.actor {
        *id = known(id);
    }
    a.workspace = a.workspace.as_deref().map(known);
    a.device = a.device.as_deref().map(known);
    for id in a.ids.values_mut() {
        *id = known(id);
    }
    a
}

/// Who a user id is in a record: a bot is an app.
pub(crate) fn actor_of(conn: &Connection, user: &str) -> Result<Actor> {
    Ok(if super::automation::is_bot(conn, user)? {
        Actor::App(user.to_owned())
    } else {
        Actor::User(user.to_owned())
    })
}

pub(crate) fn admin_action(
    name: &str,
    actor: Actor,
    ws: Option<&str>,
    (kind, id): (&str, &str),
    ids: &[(&str, &str)],
) -> NewAction {
    let mut a = NewAction::new(name, actor, kind, id);
    a.workspace = ws.map(str::to_owned);
    a.ids = ids
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    a
}

impl Tx<'_> {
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
