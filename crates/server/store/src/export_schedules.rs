//! Recurring workspace exports. An administrator
//! sets a schedule (daily, weekly or monthly) for the export of the
//! workspace's public data; each run is an ordinary export job of the
//! scheduler's heavy class, and only the last `keep` results are kept. The
//! next run is one job armed at its time: nothing ticks.

use crate::db::{OptionalExtension, params};
use parla_server_ext::Actor;
use serde_json::{Value, json};

use super::actions::export_action;
use super::clock::new_id;
use super::error::{Result, StoreError};
use super::jobs;
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::Committed;

/// The job kind of one schedule's next run.
pub const KIND_EXPORT_SCHEDULE: &str = "export_schedule";
/// Results kept when the request names no number, and the most it may ask.
pub const DEFAULT_KEEP: u32 = 7;
pub const MAX_KEEP: u32 = 30;
/// The same daily limit a hand-made workspace export has.
const PER_DAY: i64 = 3;
const DAY_US: u64 = 24 * 3_600_000_000;

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

fn key(id: &str) -> String {
    format!("export_schedule:{id}")
}

struct Row {
    id: String,
    workspace: String,
    creator: String,
    frequency: String,
    no_files: bool,
    keep: u32,
    next_run: u64,
    created: u64,
}

const COLS: &str = "id, workspace, creator, frequency, no_files, keep, next_run, created";

fn row(r: &crate::db::Row) -> rusqlite::Result<Row> {
    Ok(Row {
        id: r.get(0)?,
        workspace: r.get(1)?,
        creator: r.get(2)?,
        frequency: r.get(3)?,
        no_files: r.get::<_, i64>(4)? != 0,
        keep: r.get::<_, i64>(5)?.clamp(1, i64::from(MAX_KEEP)) as u32,
        next_run: u(r.get(6)?),
        created: u(r.get(7)?),
    })
}

fn view(r: &Row) -> Value {
    json!({
        "id": r.id, "workspace": r.workspace, "creator": r.creator,
        "frequency": r.frequency, "no_files": r.no_files, "keep": r.keep,
        "next_run": r.next_run, "created": r.created,
    })
}

/// What a run changed: the export it queued, and the archives of results
/// beyond the retention, which the caller removes after the commit.
#[derive(Debug, Default)]
pub struct Fired {
    pub export: Option<String>,
    pub removed: Vec<String>,
}

/// `Some(body)` is the creating request's frequency, no_files and keep.
pub(crate) fn create(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    frequency: &str,
    no_files: bool,
    keep: Option<u32>,
) -> Result<Value> {
    super::admin::require_admin(tx.conn, ws, actor)?;
    if !matches!(frequency, "daily" | "weekly" | "monthly") {
        return Err(bad("frequency is daily, weekly or monthly"));
    }
    let keep = keep.unwrap_or(DEFAULT_KEEP);
    if !(1..=MAX_KEEP).contains(&keep) {
        return Err(bad("keep is 1 to 30"));
    }
    let have: bool = tx.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM export_schedules WHERE workspace = ?1)",
        [ws],
        |r| r.get(0),
    )?;
    if have {
        return Err(StoreError::Conflict(
            "the workspace already has an export schedule".into(),
        ));
    }
    let id = new_id("xs_");
    let next = jobs::next_occurrence(tx.now, frequency, None, tx.now);
    tx.conn.execute(
        "INSERT INTO export_schedules (id, workspace, creator, frequency, no_files, keep, next_run, created)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![id, ws, actor, frequency, no_files, keep, i(next), i(tx.now)],
    )?;
    jobs::arm(
        tx.conn,
        KIND_EXPORT_SCHEDULE,
        next,
        &json!({ "schedule": id }),
        &key(&id),
    )?;
    tx.arm_job();
    Ok(json!({
        "id": id, "workspace": ws, "creator": actor, "frequency": frequency,
        "no_files": no_files, "keep": keep, "next_run": next, "created": tx.now,
    }))
}

/// Changes the fields a create takes. A new recurrence re-arms the job from
/// now, so the next run is one period of the new one away.
#[allow(clippy::too_many_arguments)]
fn patch(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    id: &str,
    frequency: Option<&str>,
    no_files: Option<bool>,
    keep: Option<u32>,
) -> Result<Value> {
    super::admin::require_admin(tx.conn, ws, actor)?;
    let Some(mut r) = tx
        .conn
        .query_row(
            &format!("SELECT {COLS} FROM export_schedules WHERE id = ?1 AND workspace = ?2"),
            [id, ws],
            row,
        )
        .optional()?
    else {
        return Err(StoreError::NotFound("export schedule".into()));
    };
    if let Some(f) = frequency
        && !matches!(f, "daily" | "weekly" | "monthly")
    {
        return Err(bad("frequency is daily, weekly or monthly"));
    }
    if let Some(k) = keep
        && !(1..=MAX_KEEP).contains(&k)
    {
        return Err(bad("keep is 1 to 30"));
    }
    let rearmed = frequency.is_some_and(|f| f != r.frequency);
    if let Some(f) = frequency {
        r.frequency = f.to_owned();
    }
    if let Some(n) = no_files {
        r.no_files = n;
    }
    if let Some(k) = keep {
        r.keep = k;
    }
    if rearmed {
        r.next_run = jobs::next_occurrence(tx.now, &r.frequency, None, tx.now);
    }
    tx.conn.execute(
        "UPDATE export_schedules SET frequency = ?3, no_files = ?4, keep = ?5, next_run = ?6
         WHERE id = ?1 AND workspace = ?2",
        params![id, ws, r.frequency, r.no_files, r.keep, i(r.next_run)],
    )?;
    if rearmed {
        jobs::arm(
            tx.conn,
            KIND_EXPORT_SCHEDULE,
            r.next_run,
            &json!({ "schedule": id }),
            &key(id),
        )?;
        tx.arm_job();
    }
    Ok(view(&r))
}

fn list(conn: &crate::db::Connection, ws: &str, actor: &str) -> Result<Value> {
    super::admin::require_admin(conn, ws, actor)?;
    let mut st = conn.prepare(&format!(
        "SELECT {COLS} FROM export_schedules WHERE workspace = ?1 ORDER BY created, id"
    ))?;
    let rows: Vec<Row> = st
        .query_map([ws], row)?
        .collect::<std::result::Result<_, _>>()?;
    Ok(json!({ "schedules": rows.iter().map(view).collect::<Vec<_>>() }))
}

fn delete(tx: &mut Tx, ws: &str, actor: &str, id: &str) -> Result<()> {
    super::admin::require_admin(tx.conn, ws, actor)?;
    let n = tx.conn.execute(
        "DELETE FROM export_schedules WHERE id = ?1 AND workspace = ?2",
        [id, ws],
    )?;
    if n == 0 {
        return Err(StoreError::NotFound("export schedule".into()));
    }
    jobs::disarm(tx.conn, &key(id))?;
    // The results stay and age out like any export.
    tx.conn.execute(
        "UPDATE export_jobs SET schedule = NULL WHERE schedule = ?1",
        [id],
    )?;
    Ok(())
}

/// One run: queues the export (unless the creator's last one still runs or the
/// daily limit is used up), arms the next run and drops results beyond `keep`.
/// A schedule whose creator is no longer an administrator, or whose workspace
/// is gone, ends.
fn fire(tx: &mut Tx, id: &str) -> Result<Fired> {
    let mut out = Fired::default();
    let Some(r) = tx
        .conn
        .query_row(
            &format!("SELECT {COLS} FROM export_schedules WHERE id = ?1"),
            [id],
            row,
        )
        .optional()?
    else {
        return Ok(out);
    };
    let admin = !ops::workspace_is_deleted(tx.conn, &r.workspace)?
        && ops::workspace_role(tx.conn, &r.workspace, &r.creator)?
            .is_some_and(|role| super::admin::rank(&role) >= 2);
    if !admin {
        tx.conn
            .execute("DELETE FROM export_schedules WHERE id = ?1", [id])?;
        tx.conn.execute(
            "UPDATE export_jobs SET schedule = NULL WHERE schedule = ?1",
            [id],
        )?;
        return Ok(out);
    }
    let next = jobs::next_occurrence(r.created, &r.frequency, None, tx.now);
    tx.conn.execute(
        "UPDATE export_schedules SET next_run = ?2 WHERE id = ?1",
        params![id, i(next)],
    )?;
    jobs::arm(
        tx.conn,
        KIND_EXPORT_SCHEDULE,
        next,
        &json!({ "schedule": id }),
        &key(id),
    )?;
    tx.arm_job();
    let scope = format!("workspace:{}", r.workspace);
    let active: i64 = tx.conn.query_row(
        "SELECT count(*) FROM export_jobs WHERE requester = ?1 AND state IN ('queued','running')",
        [&r.creator],
        |x| x.get(0),
    )?;
    let recent: i64 = tx.conn.query_row(
        "SELECT count(*) FROM export_jobs WHERE requester = ?1 AND scope = ?2 AND created > ?3",
        params![r.creator, scope, i(tx.now.saturating_sub(DAY_US))],
        |x| x.get(0),
    )?;
    let mut queued = 0usize;
    if active == 0 && recent < PER_DAY {
        let opts = crate::archive::ExportOptions {
            workspace: Some(r.workspace.clone()),
            since: None,
            no_files: r.no_files,
            user: None,
            public_only: true,
        };
        let export = new_id("x_");
        tx.conn.execute(
            "INSERT INTO export_jobs (id, requester, scope, options_json, state, created, schedule)
             VALUES (?1, ?2, ?3, ?4, 'queued', ?5, ?6)",
            params![
                export,
                r.creator,
                scope,
                serde_json::to_string(&opts).unwrap_or_default(),
                i(tx.now),
                id
            ],
        )?;
        tx.record_export(export_action(
            "export.requested",
            Actor::System,
            &export,
            &scope,
            Some(id),
        ))?;
        jobs::arm(
            tx.conn,
            crate::archive::job::KIND,
            tx.now,
            &json!({ "id": export }),
            &format!("export:{export}"),
        )?;
        out.export = Some(export);
        queued = 1;
    }
    // Only the newest results stay (the one just queued counts).
    let finished: Vec<(String, Option<String>)> = {
        let mut st = tx.conn.prepare(
            "SELECT id, path FROM export_jobs WHERE schedule = ?1 AND state IN ('done','failed')
             ORDER BY created DESC, id DESC",
        )?;
        st.query_map([id], |x| Ok((x.get(0)?, x.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?
    };
    let keep_finished = (r.keep as usize).saturating_sub(queued);
    for (old, path) in finished.into_iter().skip(keep_finished) {
        out.removed.extend(path);
        tx.conn
            .execute("DELETE FROM export_jobs WHERE id = ?1", [&old])?;
    }
    Ok(out)
}

impl SqliteStorage {
    pub fn create_export_schedule(
        &self,
        ws: &str,
        actor: &str,
        frequency: &str,
        no_files: bool,
        keep: Option<u32>,
    ) -> Result<Committed<Value>> {
        self.write(|t| create(t, ws, actor, frequency, no_files, keep))
    }

    /// Changes a schedule's frequency, `no_files` and `keep`.
    #[allow(clippy::too_many_arguments)]
    pub fn patch_export_schedule(
        &self,
        ws: &str,
        actor: &str,
        id: &str,
        frequency: Option<&str>,
        no_files: Option<bool>,
        keep: Option<u32>,
    ) -> Result<Committed<Value>> {
        self.write(|t| patch(t, ws, actor, id, frequency, no_files, keep))
    }

    pub fn list_export_schedules(&self, ws: &str, actor: &str) -> Result<Value> {
        self.read(|c| list(c, ws, actor))
    }

    pub fn delete_export_schedule(&self, ws: &str, actor: &str, id: &str) -> Result<Committed<()>> {
        self.write(|t| delete(t, ws, actor, id))
    }

    /// The `export_schedule` job.
    pub fn fire_export_schedule(&self, id: &str) -> Result<Committed<Fired>> {
        self.write(|t| fire(t, id))
    }
}
