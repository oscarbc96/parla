//! Jobs (spec 5.6): the `jobs` table with due times and leases,
//! scheduled messages, reminders with recurrence, and the housekeeping the
//! scheduler runs (event-log and idempotency trimming, orphan uploads,
//! retention purge).
//!
//! Handlers are idempotent: a job may run twice (a crash after commit, before
//! the job row is finished) and the second run changes nothing.

use crate::db::{Connection, OptionalExtension, params};
use protocol::{
    Content, CreateReminder, CreateScheduled, Message, MessageRef, Micros, Page, PatchScheduled,
    PostMessage, Recurrence, Reminder, Scheduled,
};
use serde_json::{Value, json};

use super::clock::new_id;
use super::content::normalize;
use super::error::{Result, StoreError};
use super::files;
use super::kept;
use super::mentions;
use super::ops::{self, Tx, i, u};
use super::retention_records::count_removed;
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed, Perms};

/// A claim on a job lapses after this long unless the worker finishes.
pub const LEASE_US: u64 = 60_000_000;
/// Claims after which a failing job is dropped.
pub const MAX_ATTEMPTS: u32 = 5;
/// First retry delay; it doubles each time, up to an hour.
pub const BACKOFF_BASE_US: u64 = 5_000_000;
/// A scheduled message is sent at least this long from now ...
pub const SCHEDULE_MIN_US: u64 = 5_000_000;
/// ... and at most this far ahead.
pub const SCHEDULE_MAX_US: u64 = 120 * 86_400 * 1_000_000;
/// Scheduled messages per user.
pub const MAX_SCHEDULED: i64 = 100;
/// Open reminders per user.
pub const MAX_REMINDERS: i64 = 500;
/// Open reminders one user keeps set for other people or channels.
pub const MAX_REMINDERS_FOR_OTHERS: i64 = 100;
/// Messages the retention purge removes in one transaction.
pub const PURGE_BATCH: usize = 1000;

pub const KIND_SCHEDULED: &str = "scheduled_send";
pub const KIND_REMINDER: &str = "reminder";

/// Which job kinds a lookup or claim considers. The kinds are code
/// constants (never request data), so they are written into the statement.
#[derive(Clone, Copy, Debug)]
pub enum KindFilter<'a> {
    Any,
    In(&'a [&'a str]),
    NotIn(&'a [&'a str]),
}

impl KindFilter<'_> {
    /// An `AND ...` clause (empty for `Any`).
    fn clause(&self) -> String {
        let list = |k: &[&str]| {
            k.iter()
                .map(|x| format!("'{}'", x.replace('\'', "")))
                .collect::<Vec<_>>()
                .join(",")
        };
        match self {
            Self::Any => String::new(),
            Self::In([]) => " AND 1 = 0".into(),
            Self::In(k) => format!(" AND kind IN ({})", list(k)),
            Self::NotIn([]) => String::new(),
            Self::NotIn(k) => format!(" AND kind NOT IN ({})", list(k)),
        }
    }
}

/// A claimed job.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub id: String,
    pub kind: String,
    pub due: Micros,
    pub payload: Value,
    /// Claims so far, this one included.
    pub attempts: u32,
    /// Names this claim alone: every lease issues a new one, and
    /// [`extend_lease`](SqliteStorage::extend_lease),
    /// [`finish_job`](SqliteStorage::finish_job),
    /// [`fail_job`](SqliteStorage::fail_job),
    /// [`reschedule_job`](SqliteStorage::reschedule_job) and
    /// [`hold_push`](SqliteStorage::hold_push) act only while it still holds.
    pub claim: String,
}

/// What [`fail_job`](SqliteStorage::fail_job) did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobFailure {
    /// Retried later, after a delay.
    Retry,
    /// Dropped after its last attempt.
    Dropped,
    /// The claim is no longer the caller's (it lapsed and another run took
    /// the job): nothing was changed.
    Lost,
}

/// What a scheduled-message delivery came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// Posted, and removed from the list.
    Sent,
    /// Could not be sent; the item stays listed as failed.
    Failed(String),
    /// Nothing to do (already sent, edited away or deleted).
    Nothing,
}

fn bad(msg: &str) -> StoreError {
    StoreError::InvalidRequest(msg.to_owned())
}

// ---------------------------------------------------------------- the queue

fn backoff(attempts: u32) -> u64 {
    BACKOFF_BASE_US
        .saturating_mul(1u64 << attempts.saturating_sub(1).min(20))
        .min(3_600_000_000)
}

/// Queues a job; with a `dedupe` key an existing job of that key is kept and
/// its id returned.
pub fn enqueue(
    conn: &Connection,
    kind: &str,
    due: u64,
    payload: &Value,
    dedupe: Option<&str>,
) -> Result<String> {
    if let Some(k) = dedupe
        && let Some(id) = conn
            .query_row("SELECT id FROM jobs WHERE dedupe_key = ?1", [k], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
    {
        return Ok(id);
    }
    let id = new_id("j_");
    conn.execute(
        "INSERT INTO jobs (id, kind, due, payload_json, dedupe_key) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, kind, i(due), payload.to_string(), dedupe],
    )?;
    Ok(id)
}

/// Queues the job of `dedupe` at `due`, or moves the one there.
pub(crate) fn arm(
    conn: &Connection,
    kind: &str,
    due: u64,
    payload: &Value,
    dedupe: &str,
) -> Result<()> {
    let n = conn.execute(
        "UPDATE jobs SET due = ?2, attempts = 0, lease_owner = NULL, lease_until = NULL, last_error = NULL
         WHERE dedupe_key = ?1",
        params![dedupe, i(due)],
    )?;
    if n == 0 {
        enqueue(conn, kind, due, payload, Some(dedupe))?;
    }
    Ok(())
}

pub(crate) fn disarm(conn: &Connection, dedupe: &str) -> Result<()> {
    conn.execute("DELETE FROM jobs WHERE dedupe_key = ?1", [dedupe])?;
    Ok(())
}

/// Cancels every job whose dedupe key starts with `prefix`.
pub(crate) fn disarm_prefix(conn: &Connection, prefix: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM jobs WHERE substr(dedupe_key, 1, length(?1)) = ?1",
        [prefix],
    )?;
    Ok(())
}

// ---------------------------------------------------------------- scheduled messages

struct SchedRow {
    id: String,
    workspace: String,
    user: String,
    conversation: String,
    thread_root: Option<u64>,
    content: Option<Content>,
    text: String,
    broadcast: bool,
    files: Vec<String>,
    post_at: u64,
    failure: Option<String>,
}

const SCHED_COLS: &str = "id, workspace, user, conversation, thread_root, content_json, text, broadcast, files_json, post_at, failure";

fn sched_row(r: &crate::db::Row) -> rusqlite::Result<SchedRow> {
    let content: Option<String> = r.get(5)?;
    let files: String = r.get(8)?;
    Ok(SchedRow {
        id: r.get(0)?,
        workspace: r.get(1)?,
        user: r.get(2)?,
        conversation: r.get(3)?,
        thread_root: r.get::<_, Option<i64>>(4)?.map(u),
        content: content.and_then(|j| serde_json::from_str(&j).ok()),
        text: r.get(6)?,
        broadcast: r.get(7)?,
        files: serde_json::from_str(&files).unwrap_or_default(),
        post_at: u(r.get(9)?),
        failure: r.get(10)?,
    })
}

fn sched_wire(r: &SchedRow) -> Scheduled {
    Scheduled {
        id: r.id.clone(),
        conversation: r.conversation.clone(),
        thread_root: r.thread_root,
        content: r.content.clone(),
        text: r.text.clone(),
        post_at: r.post_at,
        failed: r.failure.is_some(),
        failure: r.failure.clone(),
    }
}

fn sched_get(conn: &Connection, ws: &str, user: &str, id: &str) -> Result<SchedRow> {
    conn.query_row(
        &format!(
            "SELECT {SCHED_COLS} FROM scheduled WHERE id = ?1 AND workspace = ?2 AND user = ?3"
        ),
        [id, ws, user],
        sched_row,
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound("scheduled message".into()))
}

fn scheduled_changed(tx: &mut Tx, ws: &str, user: &str) -> Result<()> {
    tx.emit(
        ws,
        None,
        Audience::User(user.to_owned()),
        "scheduled_changed",
        json!({ "user": user }),
    )
}

fn check_post_at(now: u64, at: u64) -> Result<()> {
    if at < now + SCHEDULE_MIN_US {
        return Err(bad("post_at must be at least 5 seconds from now"));
    }
    if at > now + SCHEDULE_MAX_US {
        return Err(bad("post_at must be within 120 days"));
    }
    Ok(())
}

fn sched_arm(conn: &Connection, id: &str, at: u64) -> Result<()> {
    arm(
        conn,
        KIND_SCHEDULED,
        at,
        &json!({ "id": id }),
        &format!("scheduled:{id}"),
    )
}

fn check_root(conn: &Connection, conv: &str, root: u64) -> Result<()> {
    let found: Option<(bool, u32)> = conn
        .query_row(
            "SELECT deleted, reply_count FROM messages WHERE conversation = ?1 AND ts = ?2",
            params![conv, i(root)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match found {
        Some((false, _)) => Ok(()),
        Some((true, n)) if n > 0 => Ok(()),
        _ => Err(StoreError::NotFound("thread root".into())),
    }
}

pub(crate) fn create_scheduled(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    req: CreateScheduled,
) -> Result<Scheduled> {
    let conv = req.conversation.clone();
    let row = ops::require_member(tx.conn, ws, user, &conv)?;
    let idem = match &req.idempotency_key {
        Some(k) => {
            let key = format!("sched:{k}");
            let h = ops::hash_of(&serde_json::to_value(&req)?);
            if let Some(v) = ops::idem_lookup(tx.conn, user, &key, &h)?
                && let Some(id) = v["id"].as_str()
            {
                tx.replayed = true;
                return Ok(sched_wire(&sched_get(tx.conn, ws, user, id)?));
            }
            Some((key, h))
        }
        None => None,
    };
    if row.archived {
        return Err(StoreError::Conflict("the conversation is archived".into()));
    }
    check_post_at(tx.now, req.post_at)?;
    let post = &req.message;
    if post.broadcast && post.thread_root.is_none() {
        return Err(bad("broadcast needs thread_root"));
    }
    if let Some(root) = post.thread_root {
        check_root(tx.conn, &conv, root)?;
    }
    let file_ids = files::validate_attach(tx, ws, user, &post.files)?;
    let (in_content, in_text) = match (&post.content, &post.text) {
        (None, t) if !file_ids.is_empty() && t.as_deref().is_none_or(|t| t.trim().is_empty()) => (
            Some(Content {
                blocks: vec![protocol::Block::Paragraph { inlines: vec![] }],
            }),
            None,
        ),
        _ => (post.content.clone(), post.text.clone()),
    };
    let (content, plain) = normalize(in_content, in_text, tx.limits)?;
    super::automation::require_actions_right(tx.conn, user, &content)?;
    let pending: i64 = tx.conn.query_row(
        "SELECT COUNT(*) FROM scheduled WHERE user = ?1",
        [user],
        |r| r.get(0),
    )?;
    if pending >= MAX_SCHEDULED {
        return Err(StoreError::TooLarge(format!(
            "at most {MAX_SCHEDULED} scheduled messages"
        )));
    }
    let id = new_id("sm_");
    tx.conn.execute(
        "INSERT INTO scheduled (id, workspace, user, conversation, thread_root, content_json, text,
                                broadcast, files_json, post_at, created)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            id,
            ws,
            user,
            conv,
            post.thread_root.map(i),
            serde_json::to_string(&content)?,
            plain,
            post.broadcast,
            serde_json::to_string(&file_ids)?,
            i(req.post_at),
            i(tx.now)
        ],
    )?;
    sched_arm(tx.conn, &id, req.post_at)?;
    if let Some((key, h)) = idem {
        ops::idem_store(tx, user, &key, &h, &json!({ "id": id }))?;
    }
    scheduled_changed(tx, ws, user)?;
    Ok(sched_wire(&sched_get(tx.conn, ws, user, &id)?))
}

pub(crate) fn list_scheduled(conn: &Connection, ws: &str, user: &str) -> Result<Page<Scheduled>> {
    ops::require_ws_member(conn, ws, user)?;
    let mut st = conn.prepare_cached(&format!(
        "SELECT {SCHED_COLS} FROM scheduled WHERE workspace = ?1 AND user = ?2 ORDER BY post_at, id"
    ))?;
    let items = st
        .query_map([ws, user], sched_row)?
        .map(|r| r.map(|r| sched_wire(&r)))
        .collect::<std::result::Result<_, _>>()?;
    Ok(Page {
        items,
        next_cursor: None,
    })
}

pub(crate) fn patch_scheduled(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    id: &str,
    p: PatchScheduled,
) -> Result<Scheduled> {
    ops::require_ws_member(tx.conn, ws, user)?;
    let cur = sched_get(tx.conn, ws, user, id)?;
    let at = p.post_at.unwrap_or(cur.post_at);
    if p.post_at.is_some() {
        check_post_at(tx.now, at)?;
    }
    let (content_json, text) = if p.content.is_some() || p.text.is_some() {
        let (c, plain) = normalize(p.content, p.text, tx.limits)?;
        super::automation::require_actions_right(tx.conn, user, &c)?;
        (serde_json::to_string(&c)?, plain)
    } else {
        (
            cur.content
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?
                .unwrap_or_default(),
            cur.text.clone(),
        )
    };
    tx.conn.execute(
        "UPDATE scheduled SET content_json = ?2, text = ?3, post_at = ?4, failure = NULL WHERE id = ?1",
        params![id, content_json, text, i(at)],
    )?;
    sched_arm(tx.conn, id, at)?;
    scheduled_changed(tx, ws, user)?;
    Ok(sched_wire(&sched_get(tx.conn, ws, user, id)?))
}

pub(crate) fn delete_scheduled(tx: &mut Tx, ws: &str, user: &str, id: &str) -> Result<()> {
    ops::require_ws_member(tx.conn, ws, user)?;
    sched_get(tx.conn, ws, user, id)?;
    tx.conn
        .execute("DELETE FROM scheduled WHERE id = ?1", [id])?;
    disarm(tx.conn, &format!("scheduled:{id}"))?;
    scheduled_changed(tx, ws, user)
}

/// Posts the scheduled message through the normal write path, as its author.
fn post_scheduled(tx: &mut Tx, row: &SchedRow, perms: &Perms) -> Result<Message> {
    let post = PostMessage {
        content: row.content.clone(),
        text: None,
        thread_root: row.thread_root,
        broadcast: row.broadcast,
        files: row.files.clone(),
        client_msg_id: None,
    };
    ops::post_message(
        tx,
        &row.workspace,
        &row.user,
        &row.conversation,
        post,
        perms,
    )
}

/// Sends one of the user's scheduled messages now; errors leave it listed.
pub(crate) fn send_scheduled_now(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    id: &str,
    perms: &Perms,
) -> Result<Message> {
    ops::require_ws_member(tx.conn, ws, user)?;
    let row = sched_get(tx.conn, ws, user, id)?;
    let m = post_scheduled(tx, &row, perms)?;
    tx.conn
        .execute("DELETE FROM scheduled WHERE id = ?1", [id])?;
    disarm(tx.conn, &format!("scheduled:{id}"))?;
    scheduled_changed(tx, ws, user)?;
    Ok(m)
}

fn permanent(e: &StoreError) -> bool {
    !matches!(
        e,
        StoreError::Internal(_)
            | StoreError::SchemaTooNew { .. }
            | StoreError::NeedsMigration { .. }
    )
}

/// The job handler: delivers the scheduled message `id` when it is due.
pub(crate) fn deliver_scheduled(
    tx: &mut Tx,
    id: &str,
    perms_for: &(dyn Fn(&str) -> Perms + Sync),
) -> Result<Delivery> {
    let row: Option<SchedRow> = tx
        .conn
        .query_row(
            &format!("SELECT {SCHED_COLS} FROM scheduled WHERE id = ?1"),
            [id],
            sched_row,
        )
        .optional()?;
    let Some(row) = row else {
        return Ok(Delivery::Nothing);
    };
    if row.failure.is_some() {
        return Ok(Delivery::Nothing);
    }
    if row.post_at > tx.now {
        // Edited to a later time since the job was queued: wait for it.
        sched_arm(tx.conn, id, row.post_at)?;
        return Ok(Delivery::Nothing);
    }
    let (ws, user) = (row.workspace.clone(), row.user.clone());
    let role = ops::workspace_role(tx.conn, &ws, &user)?;
    let off = super::people::is_deactivated(tx.conn, &user)?;
    let outcome: std::result::Result<Message, String> = match role {
        None => Err("the author is no longer in the workspace".into()),
        Some(_) if off => Err("the author's account is deactivated".into()),
        Some(role) => {
            let perms = perms_for(&role);
            match tx.savepoint("scheduled_send", |tx| post_scheduled(tx, &row, &perms))? {
                Ok(m) => Ok(m),
                Err(e) if permanent(&e) => Err(e.to_string()),
                Err(e) => return Err(e),
            }
        }
    };
    match outcome {
        Ok(_) => {
            tx.conn
                .execute("DELETE FROM scheduled WHERE id = ?1", [id])?;
            scheduled_changed(tx, &ws, &user)?;
            Ok(Delivery::Sent)
        }
        Err(why) => {
            tx.conn.execute(
                "UPDATE scheduled SET failure = ?2 WHERE id = ?1",
                params![id, why],
            )?;
            scheduled_changed(tx, &ws, &user)?;
            Ok(Delivery::Failed(why))
        }
    }
}

/// Marks a scheduled message failed (its job ran out of attempts).
pub(crate) fn fail_scheduled(tx: &mut Tx, id: &str, why: &str) -> Result<()> {
    let row: Option<(String, String)> = tx
        .conn
        .query_row(
            "SELECT workspace, user FROM scheduled WHERE id = ?1 AND failure IS NULL",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((ws, user)) = row {
        tx.conn.execute(
            "UPDATE scheduled SET failure = ?2 WHERE id = ?1",
            params![id, why],
        )?;
        scheduled_changed(tx, &ws, &user)?;
    }
    Ok(())
}

// ---------------------------------------------------------------- reminders

struct RemRow {
    id: String,
    workspace: String,
    creator: String,
    user: String,
    text: String,
    at: u64,
    recurrence: Option<String>,
    complete: bool,
    conversation: Option<String>,
    ts: Option<u64>,
    fired_at: Option<u64>,
    /// The channel a channel reminder is posted to.
    target: Option<String>,
}

const REM_COLS: &str = "id, workspace, creator, user, text, at, recurrence, complete, conversation, ts, fired_at, target_conversation";

fn rem_row(r: &crate::db::Row) -> rusqlite::Result<RemRow> {
    Ok(RemRow {
        id: r.get(0)?,
        workspace: r.get(1)?,
        creator: r.get(2)?,
        user: r.get(3)?,
        text: r.get(4)?,
        at: u(r.get(5)?),
        recurrence: r.get(6)?,
        complete: r.get(7)?,
        conversation: r.get(8)?,
        ts: r.get::<_, Option<i64>>(9)?.map(u),
        fired_at: r.get::<_, Option<i64>>(10)?.map(u),
        target: r.get(11)?,
    })
}

fn rem_wire(r: &RemRow) -> Reminder {
    Reminder {
        id: r.id.clone(),
        text: r.text.clone(),
        at: r.at,
        recurrence: r.recurrence.as_deref().map(Recurrence::from),
        creator: r.creator.clone(),
        user: r.user.clone(),
        complete: r.complete,
        message: match (&r.conversation, r.ts) {
            (Some(c), Some(ts)) => Some(MessageRef {
                conversation: c.clone(),
                ts,
            }),
            _ => None,
        },
        conversation: r.target.clone(),
    }
}

/// The reminder as its target sees it (complete and snooze).
fn rem_get_either(conn: &Connection, ws: &str, user: &str, id: &str) -> Result<RemRow> {
    conn.query_row(
        &format!(
            "SELECT {REM_COLS} FROM reminders WHERE id = ?1 AND workspace = ?2
             AND (user = ?3 OR creator = ?3)"
        ),
        [id, ws, user],
        rem_row,
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound("reminder".into()))
}

fn rem_get(conn: &Connection, ws: &str, user: &str, id: &str) -> Result<RemRow> {
    conn.query_row(
        &format!("SELECT {REM_COLS} FROM reminders WHERE id = ?1 AND workspace = ?2 AND user = ?3"),
        [id, ws, user],
        rem_row,
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound("reminder".into()))
}

/// The reminder as it is now, for building its `reminder_due` event.
pub(crate) fn reminder_by_id(conn: &Connection, id: &str) -> Result<Option<Reminder>> {
    Ok(conn
        .query_row(
            &format!("SELECT {REM_COLS} FROM reminders WHERE id = ?1"),
            [id],
            rem_row,
        )
        .optional()?
        .map(|r| rem_wire(&r)))
}

fn reminders_changed(tx: &mut Tx, ws: &str, user: &str) -> Result<()> {
    tx.emit(
        ws,
        None,
        Audience::User(user.to_owned()),
        "reminders_changed",
        json!({ "user": user }),
    )
}

fn rem_arm(conn: &Connection, id: &str, at: u64) -> Result<()> {
    arm(
        conn,
        KIND_REMINDER,
        at,
        &json!({ "id": id }),
        &format!("reminder:{id}"),
    )
}

fn recurrence_name(r: &Recurrence) -> Result<&'static str> {
    match r {
        Recurrence::Daily => Ok("daily"),
        Recurrence::Weekdays => Ok("weekdays"),
        Recurrence::Weekly => Ok("weekly"),
        Recurrence::Monthly => Ok("monthly"),
        Recurrence::Yearly => Ok("yearly"),
        Recurrence::Other(_) => Err(bad(
            "recurrence is daily, weekdays, weekly, monthly or yearly",
        )),
    }
}

/// The next time after `after` that a reminder set for `at` recurs, on the
/// same wall-clock time in `tz` (UTC when unset or unknown).
pub fn next_occurrence(at: u64, recurrence: &str, tz: Option<&str>, after: u64) -> u64 {
    use jiff::{Span, Timestamp, tz::TimeZone};
    let zone = tz
        .and_then(|n| TimeZone::get(n).ok())
        .unwrap_or(TimeZone::UTC);
    let Ok(ts) = Timestamp::from_microsecond(at as i64) else {
        return after + 86_400_000_000;
    };
    let mut z = ts.to_zoned_datetime(zone);
    // Steps from the original wall-clock time, so the day of the month and
    // the hour are not worn away by shorter months or time changes.
    let anchor = z.clone();
    let mut n: i64 = 0;
    for _ in 0..100_000 {
        n += 1;
        let next = match recurrence {
            "daily" => anchor.checked_add(Span::new().days(n)),
            "weekly" => anchor.checked_add(Span::new().weeks(n)),
            "monthly" => anchor.checked_add(Span::new().months(n)),
            "yearly" => anchor.checked_add(Span::new().years(n)),
            "weekdays" => {
                // The nth weekday after the anchor.
                let mut d = anchor.clone();
                let mut left = n;
                while left > 0 {
                    let Ok(x) = d.checked_add(Span::new().days(1)) else {
                        break;
                    };
                    d = x;
                    if !matches!(
                        d.weekday(),
                        jiff::civil::Weekday::Saturday | jiff::civil::Weekday::Sunday
                    ) {
                        left -= 1;
                    }
                }
                Ok(d)
            }
            _ => return after + 86_400_000_000,
        };
        match next {
            Ok(x) => {
                let us = x.timestamp().as_microsecond().max(0) as u64;
                if us > after {
                    return us;
                }
                z = x;
            }
            Err(_) => break,
        }
    }
    let _ = z;
    after + 86_400_000_000
}

fn user_tz(conn: &Connection, user: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT tz FROM users WHERE id = ?1", [user], |r| r.get(0))
        .optional()?
        .flatten())
}

pub(crate) fn create_reminder(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    req: CreateReminder,
) -> Result<Reminder> {
    ops::require_ws_member(tx.conn, ws, user)?;
    let role = ops::require_ws_member(tx.conn, ws, user)?;
    if req.user.is_some() && req.conversation.is_some() {
        return Err(bad("give a user or a conversation, not both"));
    }
    let other = req.user.as_deref().filter(|u| *u != user);
    if (other.is_some() || req.conversation.is_some()) && role == "guest" {
        return Err(StoreError::Forbidden(
            "guests may only remind themselves".into(),
        ));
    }
    if let Some(t) = other
        && ops::workspace_role(tx.conn, ws, t)?.is_none()
    {
        return Err(StoreError::NotFound("user".into()));
    }
    if let Some(c) = &req.conversation {
        let row = ops::require_member(tx.conn, ws, user, c)?;
        if row.kind != "channel" && row.kind != "private" {
            return Err(bad("a channel reminder needs a public or private channel"));
        }
        if row.archived {
            return Err(StoreError::Conflict("the conversation is archived".into()));
        }
        if row.posting != "everyone" {
            super::convs::require_can_post(tx.conn, &role, user, c, &row.posting, false)?;
        }
    }
    let target = other.unwrap_or(user).to_owned();
    let idem = match &req.idempotency_key {
        Some(k) => {
            let key = format!("reminder:{k}");
            let h = ops::hash_of(&serde_json::to_value(&req)?);
            if let Some(v) = ops::idem_lookup(tx.conn, user, &key, &h)?
                && let Some(id) = v["id"].as_str()
            {
                tx.replayed = true;
                return Ok(rem_wire(&rem_get_either(tx.conn, ws, user, id)?));
            }
            Some((key, h))
        }
        None => None,
    };
    let text = req.text.trim().to_owned();
    if text.is_empty() || text.chars().count() > 1000 {
        return Err(bad("text is 1 to 1000 characters"));
    }
    if req.at <= tx.now {
        return Err(bad("at must be in the future"));
    }
    let recurrence = req.recurrence.as_ref().map(recurrence_name).transpose()?;
    if let Some(m) = &req.message {
        ops::require_read(tx.conn, ws, user, &m.conversation)?;
        // Whoever the reminder reaches must be able to read the message too:
        // the person it is for, or the channel it is posted into.
        if let Some(t) = other {
            ops::require_read(tx.conn, ws, t, &m.conversation)
                .map_err(|_| StoreError::NotFound("message".into()))?;
        }
        if let Some(c) = &req.conversation
            && *c != m.conversation
        {
            return Err(StoreError::NotFound("message".into()));
        }
        let live: Option<bool> = tx
            .conn
            .query_row(
                "SELECT deleted FROM messages WHERE conversation = ?1 AND ts = ?2",
                params![m.conversation, i(m.ts)],
                |r| r.get(0),
            )
            .optional()?;
        if live != Some(false) {
            return Err(StoreError::NotFound("message".into()));
        }
    }
    let open: i64 = tx.conn.query_row(
        "SELECT COUNT(*) FROM reminders WHERE user = ?1 AND complete = 0",
        [&target],
        |r| r.get(0),
    )?;
    if open >= MAX_REMINDERS {
        return Err(StoreError::TooLarge(format!(
            "at most {MAX_REMINDERS} open reminders"
        )));
    }
    if other.is_some() || req.conversation.is_some() {
        let set: i64 = tx.conn.query_row(
            "SELECT COUNT(*) FROM reminders WHERE creator = ?1 AND complete = 0
             AND (user <> creator OR target_conversation IS NOT NULL)",
            [user],
            |r| r.get(0),
        )?;
        if set >= MAX_REMINDERS_FOR_OTHERS {
            return Err(StoreError::TooLarge(format!(
                "at most {MAX_REMINDERS_FOR_OTHERS} open reminders for others"
            )));
        }
    }
    let id = new_id("rm_");
    tx.conn.execute(
        "INSERT INTO reminders (id, workspace, creator, user, text, at, recurrence, conversation, ts, target_conversation)
         VALUES (?1, ?2, ?3, ?9, ?4, ?5, ?6, ?7, ?8, ?10)",
        params![
            id,
            ws,
            user,
            text,
            i(req.at),
            recurrence,
            req.message.as_ref().map(|m| m.conversation.clone()),
            req.message.as_ref().map(|m| i(m.ts)),
            target,
            req.conversation
        ],
    )?;
    rem_arm(tx.conn, &id, req.at)?;
    if let Some((key, h)) = idem {
        ops::idem_store(tx, user, &key, &h, &json!({ "id": id }))?;
    }
    reminders_changed(tx, ws, &target)?;
    if target != user {
        reminders_changed(tx, ws, user)?;
    }
    Ok(rem_wire(&rem_get_either(tx.conn, ws, user, &id)?))
}

/// The caller's reminders; with `set_by_me`, those they set for other people
/// or for a channel instead.
pub(crate) fn list_reminders(
    conn: &Connection,
    ws: &str,
    user: &str,
    set_by_me: bool,
) -> Result<Page<Reminder>> {
    ops::require_ws_member(conn, ws, user)?;
    let filter = if set_by_me {
        "creator = ?2 AND (user <> creator OR target_conversation IS NOT NULL)"
    } else {
        "user = ?2"
    };
    let mut st = conn.prepare_cached(&format!(
        "SELECT {REM_COLS} FROM reminders WHERE workspace = ?1 AND {filter}
         ORDER BY complete, at, id LIMIT 1000"
    ))?;
    let items = st
        .query_map([ws, user], rem_row)?
        .map(|r| r.map(|r| rem_wire(&r)))
        .collect::<std::result::Result<_, _>>()?;
    Ok(Page {
        items,
        next_cursor: None,
    })
}

pub(crate) fn complete_reminder(tx: &mut Tx, ws: &str, user: &str, id: &str) -> Result<Reminder> {
    ops::require_ws_member(tx.conn, ws, user)?;
    let row = rem_get(tx.conn, ws, user, id)?;
    if !row.complete {
        tx.conn
            .execute("UPDATE reminders SET complete = 1 WHERE id = ?1", [id])?;
        disarm(tx.conn, &format!("reminder:{id}"))?;
        reminders_changed(tx, ws, user)?;
    }
    Ok(rem_wire(&rem_get(tx.conn, ws, user, id)?))
}

pub(crate) fn snooze_reminder(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    id: &str,
    at: u64,
) -> Result<Reminder> {
    ops::require_ws_member(tx.conn, ws, user)?;
    rem_get(tx.conn, ws, user, id)?;
    if at <= tx.now {
        return Err(bad("at must be in the future"));
    }
    tx.conn.execute(
        "UPDATE reminders SET at = ?2, complete = 0, fired_at = NULL WHERE id = ?1",
        params![id, i(at)],
    )?;
    rem_arm(tx.conn, id, at)?;
    reminders_changed(tx, ws, user)?;
    Ok(rem_wire(&rem_get(tx.conn, ws, user, id)?))
}

/// The target dismisses a reminder, and so may the person who set it.
pub(crate) fn delete_reminder(tx: &mut Tx, ws: &str, user: &str, id: &str) -> Result<()> {
    ops::require_ws_member(tx.conn, ws, user)?;
    let row = rem_get_either(tx.conn, ws, user, id)?;
    tx.conn
        .execute("DELETE FROM reminders WHERE id = ?1", [id])?;
    disarm(tx.conn, &format!("reminder:{id}"))?;
    reminders_changed(tx, ws, &row.user)?;
    if row.creator != row.user {
        reminders_changed(tx, ws, &row.creator)?;
    }
    Ok(())
}

/// The job handler: a reminder is due. Fires once per `at`: a repeated run,
/// or one for a reminder since completed, deleted or moved, does nothing.
pub(crate) fn fire_reminder(tx: &mut Tx, id: &str) -> Result<bool> {
    let row: Option<RemRow> = tx
        .conn
        .query_row(
            &format!("SELECT {REM_COLS} FROM reminders WHERE id = ?1"),
            [id],
            rem_row,
        )
        .optional()?;
    let Some(row) = row else { return Ok(false) };
    if row.complete || row.fired_at == Some(row.at) {
        return Ok(false);
    }
    if row.at > tx.now {
        rem_arm(tx.conn, id, row.at)?;
        return Ok(false);
    }
    let (ws, user) = (row.workspace.clone(), row.user.clone());
    // Out of the workspace since: the reminder cannot reach anyone.
    if ops::workspace_role(tx.conn, &ws, &user)?.is_none() {
        tx.conn
            .execute("DELETE FROM reminders WHERE id = ?1", [id])?;
        return Ok(false);
    }
    // A reminder set for someone else, or for a channel, lives only while its
    // setter is an active member of the workspace.
    if row.creator != user || row.target.is_some() {
        let creator_active = ops::workspace_role(tx.conn, &ws, &row.creator)?.is_some()
            && ops::get_user(tx.conn, &row.creator).is_ok_and(|u| !u.deactivated);
        if !creator_active {
            tx.conn
                .execute("DELETE FROM reminders WHERE id = ?1", [id])?;
            reminders_changed(tx, &ws, &user)?;
            return Ok(false);
        }
    }
    // A channel reminder of a channel that is gone is complete.
    if let Some(conv) = &row.target
        && ops::conv_row(tx.conn, &ws, conv).is_err()
    {
        tx.conn
            .execute("DELETE FROM reminders WHERE id = ?1", [id])?;
        reminders_changed(tx, &ws, &user)?;
        return Ok(false);
    }
    match row.recurrence.as_deref() {
        Some(rec) => {
            let tz = user_tz(tx.conn, &user)?;
            let next = next_occurrence(row.at, rec, tz.as_deref(), tx.now);
            tx.conn.execute(
                "UPDATE reminders SET at = ?2, fired_at = NULL WHERE id = ?1",
                params![id, i(next)],
            )?;
            rem_arm(tx.conn, id, next)?;
        }
        None => {
            // A channel reminder is done once it is posted.
            tx.conn.execute(
                "UPDATE reminders SET fired_at = ?2, complete = ?3 WHERE id = ?1",
                params![id, i(row.at), row.target.is_some()],
            )?;
        }
    }
    if let Some(conv) = &row.target {
        // Posted into the channel on behalf of the setter, if they may still.
        let live = ops::conv_row(tx.conn, &ws, conv)
            .ok()
            .filter(|c| !c.archived);
        if let Some(c) = live
            && ops::is_conv_member(tx.conn, conv, &user)?
        {
            let role = ops::workspace_role(tx.conn, &ws, &user)?.unwrap_or_default();
            if super::convs::can_post(tx.conn, &role, &user, conv, &c.posting, false)? {
                let tail = format!(": {}", row.text);
                super::convs::system_message(
                    tx,
                    &ws,
                    conv,
                    &user,
                    &[
                        super::convs::Part::Text("Reminder from "),
                        super::convs::Part::User(&user),
                        super::convs::Part::Text(&tail),
                    ],
                )?;
            }
        }
    } else {
        tx.emit(
            &ws,
            None,
            Audience::User(user.clone()),
            "reminder_due",
            json!({ "reminder": id }),
        )?;
        // It is also an item of the activity view, unread until seen, so a
        // person who was away finds it later (and a phone hears of it).
        let actor = (row.creator != user).then_some(row.creator.as_str());
        super::activity::add_reminder(tx, &ws, &user, id, &row.text, actor)?;
    }
    reminders_changed(tx, &ws, &user)?;
    if row.creator != user {
        reminders_changed(tx, &ws, &row.creator)?;
    }
    Ok(true)
}

// ---------------------------------------------------------------- retention

/// Removes messages older than the retention that applies to their
/// conversation (its own `retention_days`, else the workspace's), at most
/// `budget` of them. Their files, pins, saved items, reactions and mentions go
/// with them. Clients hear one `conversation_updated` per conversation, not an
/// event per message (they apply the retention to their own caches).
/// Returns the number removed.
pub(crate) fn purge_retention(tx: &mut Tx, budget: usize) -> Result<usize> {
    let mut left = budget;
    let mut st = tx.conn.prepare(
        // The conversation's own value, else the default of its type, else
        // the workspace's.
        "SELECT c.id, c.workspace, c.kind, COALESCE(c.retention_days,
                  CASE c.kind WHEN 'channel' THEN w.retention_public_days
                              WHEN 'private' THEN w.retention_private_days
                              ELSE w.retention_direct_days END,
                  w.retention_days)
         FROM conversations c JOIN workspaces w ON w.id = c.workspace
         WHERE w.deleted_at IS NULL AND COALESCE(c.retention_days,
                  CASE c.kind WHEN 'channel' THEN w.retention_public_days
                              WHEN 'private' THEN w.retention_private_days
                              ELSE w.retention_direct_days END,
                  w.retention_days) IS NOT NULL",
    )?;
    let convs: Vec<(String, String, String, i64)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<std::result::Result<_, _>>()?;
    drop(st);
    for (conv, ws, kind, days) in convs {
        if left == 0 {
            break;
        }
        // A stored period is bounded to the API's range, whatever was written.
        let cutoff = tx
            .now
            .saturating_sub((days.clamp(1, 36_500) as u64) * 86_400_000_000);
        let mut st = tx.conn.prepare_cached(
            "SELECT m.ts, m.thread_root, m.deleted, m.reply_count FROM messages m
             WHERE m.conversation = ?1 AND m.ts < ?2
               AND NOT (m.deleted = 1 AND EXISTS (SELECT 1 FROM messages r
                          WHERE r.conversation = m.conversation AND r.thread_root = m.ts AND r.ts >= ?2))
             ORDER BY m.ts LIMIT ?3",
        )?;
        let old: Vec<(i64, Option<i64>, bool, u32)> = st
            .query_map(params![conv, i(cutoff), left as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<std::result::Result<_, _>>()?;
        drop(st);
        if old.is_empty() {
            continue;
        }
        left = left.saturating_sub(old.len());
        let mut roots = std::collections::BTreeSet::new();
        let mut files = 0;
        for (ts, root, _, replies) in &old {
            let ts = u(*ts);
            files += files::drop_message_files(tx.conn, &conv, ts)?;
            kept::on_message_deleting(tx, &ws, &conv, ts, false)?;
            ops::purge_side_rows(tx.conn, &conv, ts)?;
            let newer_replies: bool = *replies > 0
                && tx.conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM messages WHERE conversation = ?1 AND thread_root = ?2 AND ts >= ?3)",
                    params![conv, i(ts), i(cutoff)],
                    |r| r.get(0),
                )?;
            if newer_replies {
                tx.conn.execute(
                    "UPDATE messages SET deleted = 1, content_json = NULL, text = '' WHERE conversation = ?1 AND ts = ?2",
                    params![conv, i(ts)],
                )?;
            } else {
                tx.conn.execute(
                    "DELETE FROM messages WHERE conversation = ?1 AND ts = ?2",
                    params![conv, i(ts)],
                )?;
                if root.is_none() {
                    tx.conn.execute(
                        "DELETE FROM thread_followers WHERE conversation = ?1 AND root_ts = ?2",
                        params![conv, i(ts)],
                    )?;
                }
            }
            if let Some(r) = root {
                roots.insert(*r);
            }
        }
        for root in roots {
            tx.conn.execute(
                "UPDATE messages SET
                   reply_count = (SELECT COUNT(*) FROM messages r WHERE r.conversation = ?1 AND r.thread_root = ?2 AND r.deleted = 0),
                   latest_reply = (SELECT MAX(ts) FROM messages r WHERE r.conversation = ?1 AND r.thread_root = ?2 AND r.deleted = 0)
                 WHERE conversation = ?1 AND ts = ?2",
                params![conv, root],
            )?;
            tx.conn.execute(
                "DELETE FROM messages WHERE conversation = ?1 AND ts = ?2 AND deleted = 1 AND reply_count = 0",
                params![conv, root],
            )?;
        }
        // A message its author deleted had nothing left to remove.
        let messages = old.iter().filter(|(_, _, deleted, _)| !deleted).count();
        count_removed(tx, &ws, &conv, "messages", messages)?;
        count_removed(tx, &ws, &ws, "files", files)?;
        let members = ops::conversation_audience(tx.conn, &conv)?;
        mentions::recount_all(tx, &ws, &conv, 0, &members)?;
        let audience = if kind == "channel" {
            Audience::Workspace
        } else {
            Audience::Conversation
        };
        tx.emit(
            &ws,
            Some(&conv),
            audience,
            "conversation_updated",
            json!({ "conversation": conv }),
        )?;
    }
    Ok(budget - left)
}

// ---------------------------------------------------------------- the storage

impl SqliteStorage {
    /// Queues a job; a `dedupe` key keeps one job per thing.
    pub fn enqueue_job(
        &self,
        kind: &str,
        due: Micros,
        payload: &Value,
        dedupe: Option<&str>,
    ) -> Result<String> {
        Ok(self
            .write(|t| enqueue(t.conn, kind, due, payload, dedupe))?
            .value)
    }

    /// When the scheduler next has something to do: the earliest due time of
    /// a job nobody holds, or the moment a held job's lease lapses.
    pub fn next_job_due(&self) -> Result<Option<Micros>> {
        self.next_job_due_in(&KindFilter::Any)
    }

    /// [`next_job_due`](Self::next_job_due) over the kinds of `kinds`.
    pub fn next_job_due_in(&self, kinds: &KindFilter) -> Result<Option<Micros>> {
        let q = format!(
            "SELECT MIN(MAX(due, COALESCE(lease_until, 0))) FROM jobs WHERE 1 = 1{}",
            kinds.clause()
        );
        self.read(|c| {
            let v: Option<i64> = c.query_row(&q, [], |r| r.get(0))?;
            Ok(v.map(u))
        })
    }

    /// The due time of the job with `dedupe` (tests read it).
    pub fn job_due_of(&self, dedupe: &str) -> Result<Option<u64>> {
        self.read(|c| {
            let d: Option<i64> = c
                .query_row(
                    "SELECT due FROM jobs WHERE dedupe_key = ?1",
                    [dedupe],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(d.and_then(|d| u64::try_from(d).ok()))
        })
    }

    /// Jobs of `kind` still queued or running.
    pub fn jobs_of_kind(&self, kind: &str) -> Result<usize> {
        self.read(|c| {
            let n: i64 = c.query_row("SELECT COUNT(*) FROM jobs WHERE kind = ?1", [kind], |r| {
                r.get(0)
            })?;
            Ok(usize::try_from(n).unwrap_or(0))
        })
    }

    /// Jobs of `kind` that ran `attempts` times and wait for their retry (not
    /// leased). Tests use it to know a failed run has been rescheduled.
    pub fn jobs_waiting_retry(&self, kind: &str, attempts: u32) -> Result<usize> {
        self.read(|c| {
            let n: i64 = c.query_row(
                "SELECT COUNT(*) FROM jobs WHERE kind = ?1 AND attempts >= ?2
                   AND lease_owner IS NULL AND last_error IS NOT NULL",
                params![kind, attempts],
                |r| r.get(0),
            )?;
            Ok(usize::try_from(n).unwrap_or(0))
        })
    }

    /// A running job's worker is alive: `claim` on `id` lasts `lease_us` more
    /// from now. False only when the claim was taken over (the lease lapsed
    /// and another run holds the job); a job its own handler re-armed or
    /// removed is not a loss.
    pub fn extend_lease(&self, id: &str, claim: &str, lease_us: u64) -> Result<bool> {
        Ok(self
            .write(|t| {
                let n = t.conn.execute(
                    "UPDATE jobs SET lease_until = ?3 WHERE id = ?1 AND lease_owner = ?2 AND lease_until IS NOT NULL",
                    params![id, claim, i(t.now + lease_us)],
                )?;
                if n > 0 {
                    return Ok(true);
                }
                let owner: Option<Option<String>> = t
                    .conn
                    .query_row("SELECT lease_owner FROM jobs WHERE id = ?1", [id], |r| {
                        r.get(0)
                    })
                    .optional()?;
                Ok(!matches!(owner, Some(Some(o)) if o != claim))
            })?
            .value)
    }

    /// Claims the earliest due job for `owner` for `lease_us`. A job whose
    /// lease lapsed (its worker died) is claimed again; one claimed
    /// `MAX_ATTEMPTS` times already is dropped.
    pub fn lease_job(&self, owner: &str, lease_us: u64) -> Result<Option<Job>> {
        self.lease_job_in(owner, lease_us, &KindFilter::Any)
    }

    /// [`lease_job`](Self::lease_job) over the kinds of `kinds`.
    pub fn lease_job_in(
        &self,
        owner: &str,
        lease_us: u64,
        kinds: &KindFilter,
    ) -> Result<Option<Job>> {
        let select = format!(
            "SELECT id, kind, due, payload_json, attempts FROM jobs
             WHERE due <= ?1 AND (lease_until IS NULL OR lease_until <= ?1){}
             ORDER BY due, id LIMIT 1",
            kinds.clause()
        );
        Ok(self
            .write(|t| {
                loop {
                    let found: Option<(String, String, i64, String, u32)> = t
                        .conn
                        .query_row(
                            &select,
                            [i(t.now)],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                        )
                        .optional()?;
                    let Some((id, kind, due, payload, attempts)) = found else {
                        return Ok(None);
                    };
                    if attempts >= MAX_ATTEMPTS {
                        t.conn.execute("DELETE FROM jobs WHERE id = ?1", [&id])?;
                        continue;
                    }
                    // One token per claim: a run whose lease lapsed cannot
                    // finish or fail the run that took the job over.
                    let claim = format!("{owner}/{}", new_id("c_"));
                    t.conn.execute(
                        "UPDATE jobs SET lease_owner = ?2, lease_until = ?3, attempts = attempts + 1 WHERE id = ?1",
                        params![id, claim, i(t.now + lease_us)],
                    )?;
                    return Ok(Some(Job {
                        claim,
                        id,
                        kind,
                        due: u(due),
                        payload: serde_json::from_str(&payload).unwrap_or(Value::Null),
                        attempts: attempts + 1,
                    }));
                }
            })?
            .value)
    }

    /// The job is done: it leaves the queue, unless its handler armed it
    /// again (a recurring job, a message moved to a later time), which also
    /// ends the claim. Only the holder of `claim` can finish it; false when
    /// nothing was removed.
    pub fn finish_job(&self, id: &str, claim: &str) -> Result<bool> {
        Ok(self
            .write(|t| {
                Ok(t.conn.execute(
                    "DELETE FROM jobs WHERE id = ?1 AND lease_owner = ?2 AND lease_until IS NOT NULL",
                    params![id, claim],
                )? > 0)
            })?
            .value)
    }

    /// A run failed: retry after a growing delay, or drop the job after
    /// `MAX_ATTEMPTS`. Only the holder of `claim` can fail it.
    pub fn fail_job(&self, id: &str, claim: &str, reason: &str) -> Result<JobFailure> {
        Ok(self
            .write(|t| {
                let attempts: Option<u32> = t
                    .conn
                    .query_row(
                        "SELECT attempts FROM jobs WHERE id = ?1 AND lease_owner = ?2",
                        params![id, claim],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(attempts) = attempts else {
                    return Ok(JobFailure::Lost);
                };
                if attempts >= MAX_ATTEMPTS {
                    t.conn.execute("DELETE FROM jobs WHERE id = ?1", [id])?;
                    return Ok(JobFailure::Dropped);
                }
                t.conn.execute(
                    "UPDATE jobs SET due = ?2, lease_owner = NULL, lease_until = NULL, last_error = ?3 WHERE id = ?1",
                    params![id, i(t.now + backoff(attempts)), reason],
                )?;
                Ok(JobFailure::Retry)
            })?
            .value)
    }

    /// Whether any workspace or conversation sets a retention period.
    pub fn retention_configured(&self) -> Result<bool> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM workspaces WHERE deleted_at IS NULL AND (retention_days IS NOT NULL
                        OR retention_public_days IS NOT NULL OR retention_private_days IS NOT NULL
                        OR retention_direct_days IS NOT NULL OR retention_files_days IS NOT NULL))
                     OR EXISTS(SELECT 1 FROM conversations WHERE retention_days IS NOT NULL)",
                [],
                |r| r.get(0),
            )?)
        })
    }

    /// A recurring job ran: run it again at `due`. Only the holder of
    /// `claim` can move it; false when nothing was changed (the job was armed
    /// again while it ran, or another run took it over).
    pub fn reschedule_job(&self, id: &str, claim: &str, due: Micros) -> Result<bool> {
        Ok(self
            .write(|t| {
                Ok(t.conn.execute(
                    "UPDATE jobs SET due = ?3, attempts = 0, lease_owner = NULL, lease_until = NULL, last_error = NULL
                     WHERE id = ?1 AND lease_owner = ?2 AND lease_until IS NOT NULL",
                    params![id, claim, i(due)],
                )? > 0)
            })?
            .value)
    }

    // ---- scheduled messages ----
    pub fn create_scheduled(
        &self,
        ws: &str,
        user: &str,
        req: CreateScheduled,
    ) -> Result<Committed<Scheduled>> {
        self.write(|t| create_scheduled(t, ws, user, req))
    }
    pub fn list_scheduled(&self, ws: &str, user: &str) -> Result<Page<Scheduled>> {
        self.read(|c| list_scheduled(c, ws, user))
    }
    pub fn patch_scheduled(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        p: PatchScheduled,
    ) -> Result<Committed<Scheduled>> {
        self.write(|t| patch_scheduled(t, ws, user, id, p))
    }
    pub fn delete_scheduled(&self, ws: &str, user: &str, id: &str) -> Result<Committed<()>> {
        self.write(|t| delete_scheduled(t, ws, user, id))
    }
    pub fn send_scheduled_now(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        perms: &Perms,
    ) -> Result<Committed<Message>> {
        self.write(|t| send_scheduled_now(t, ws, user, id, perms))
    }
    /// The job handler for `scheduled_send`; idempotent.
    pub fn deliver_scheduled(
        &self,
        id: &str,
        perms_for: &(dyn Fn(&str) -> Perms + Sync),
    ) -> Result<Committed<Delivery>> {
        self.write(|t| deliver_scheduled(t, id, perms_for))
    }
    pub fn fail_scheduled(&self, id: &str, why: &str) -> Result<Committed<()>> {
        self.write(|t| fail_scheduled(t, id, why))
    }

    /// A due, unfailed scheduled message as the post the message hooks
    /// look at: `(workspace, user, conversation, post)`. `None` when it is
    /// gone, failed or not yet due.
    pub fn scheduled_post(
        &self,
        id: &str,
    ) -> Result<Option<(String, String, String, protocol::PostMessage)>> {
        self.read(|c| {
            let row: Option<SchedRow> = c
                .query_row(
                    &format!("SELECT {SCHED_COLS} FROM scheduled WHERE id = ?1"),
                    [id],
                    sched_row,
                )
                .optional()?;
            let now: u64 = c.query_row("SELECT parla_now()", [], |r| r.get::<_, i64>(0))? as u64;
            Ok(row
                .filter(|r| r.failure.is_none() && r.post_at <= now)
                .map(|r| {
                    let post = protocol::PostMessage {
                        content: r.content,
                        text: Some(r.text),
                        thread_root: r.thread_root,
                        broadcast: r.broadcast,
                        files: r.files,
                        client_msg_id: None,
                    };
                    (r.workspace, r.user, r.conversation, post)
                }))
        })
    }

    /// The caller's own scheduled message as (conversation, post), due or
    /// not, for the message hooks of a send now.
    pub fn own_scheduled_post(
        &self,
        ws: &str,
        user: &str,
        id: &str,
    ) -> Result<Option<(String, protocol::PostMessage)>> {
        self.read(|c| {
            let row: Option<SchedRow> = c
                .query_row(
                    &format!(
                        "SELECT {SCHED_COLS} FROM scheduled WHERE id = ?1 AND workspace = ?2 AND user = ?3"
                    ),
                    [id, ws, user],
                    sched_row,
                )
                .optional()?;
            Ok(row.map(|r| {
                let post = protocol::PostMessage {
                    content: r.content,
                    text: Some(r.text),
                    thread_root: r.thread_root,
                    broadcast: r.broadcast,
                    files: r.files,
                    client_msg_id: None,
                };
                (r.conversation, post)
            }))
        })
    }

    /// Replaces the content of a scheduled message with what the message
    /// hooks made of it.
    pub fn set_scheduled_post(
        &self,
        id: &str,
        content: Option<Content>,
        text: Option<String>,
    ) -> Result<()> {
        self.write(|t| {
            let (c, plain) = normalize(content, text, t.limits)?;
            t.conn.execute(
                "UPDATE scheduled SET content_json = ?2, text = ?3 WHERE id = ?1",
                params![id, serde_json::to_string(&c)?, plain],
            )?;
            Ok(())
        })
        .map(|c| c.value)
    }

    // ---- reminders ----
    pub fn create_reminder(
        &self,
        ws: &str,
        user: &str,
        req: CreateReminder,
    ) -> Result<Committed<Reminder>> {
        self.write(|t| create_reminder(t, ws, user, req))
    }
    pub fn list_reminders(&self, ws: &str, user: &str, set_by_me: bool) -> Result<Page<Reminder>> {
        self.read(|c| list_reminders(c, ws, user, set_by_me))
    }
    pub fn complete_reminder(&self, ws: &str, user: &str, id: &str) -> Result<Committed<Reminder>> {
        self.write(|t| complete_reminder(t, ws, user, id))
    }
    pub fn snooze_reminder(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        at: Micros,
    ) -> Result<Committed<Reminder>> {
        self.write(|t| snooze_reminder(t, ws, user, id, at))
    }
    pub fn delete_reminder(&self, ws: &str, user: &str, id: &str) -> Result<Committed<()>> {
        self.write(|t| delete_reminder(t, ws, user, id))
    }
    /// The job handler for `reminder`; idempotent. True when it fired.
    pub fn fire_reminder(&self, id: &str) -> Result<Committed<bool>> {
        self.write(|t| fire_reminder(t, id))
    }

    // ---- retention ----
    pub fn set_workspace_retention(&self, ws: &str, days: Option<u32>) -> Result<Committed<()>> {
        self.write(|t| {
            ops::workspace_info(t.conn, ws)?;
            t.conn.execute(
                "UPDATE workspaces SET retention_days = ?2 WHERE id = ?1",
                params![ws, days],
            )?;
            Ok(())
        })
    }
    /// Sets (or with `None` clears) the conversation's own retention.
    pub fn set_conversation_retention(
        &self,
        conv: &str,
        days: Option<u32>,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            let (ws, kind): (String, String) = t
                .conn
                .query_row(
                    "SELECT workspace, kind FROM conversations WHERE id = ?1",
                    [conv],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound("conversation".into()))?;
            t.conn.execute(
                "UPDATE conversations SET retention_days = ?2 WHERE id = ?1",
                params![conv, days],
            )?;
            let audience = if kind == "channel" {
                Audience::Workspace
            } else {
                Audience::Conversation
            };
            t.emit(
                &ws,
                Some(conv),
                audience,
                "conversation_updated",
                json!({ "conversation": conv }),
            )
        })
    }
    /// One batch of the retention purge; the value is the number of messages
    /// removed (a full batch means more may be left).
    pub fn purge_retention(&self) -> Result<Committed<usize>> {
        self.write(|t| purge_retention(t, PURGE_BATCH))
    }
}
