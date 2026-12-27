//! Deleting a workspace: the workspace is marked deleted at once, its members
//! are set aside (so every check that reads `memberships` refuses it), the
//! members whose last workspace it was lose their access, and a purge job
//! removes every row and blob after a grace period. Restoring within the
//! grace period brings the memberships back.

use parla_server_ext::Actor;
use serde_json::{Value, json};

use crate::db::{Connection, OptionalExtension, params};

use super::account_controls::{OPERATOR, end_access_if_unplaced};
use super::actions::{admin_action, only_ids};
use super::error::{Result, StoreError};
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::Committed;
use super::{files, jobs};

/// How long a deleted workspace can be restored.
pub const GRACE_US: u64 = 7 * 86_400 * 1_000_000;
/// The job that purges a deleted workspace once the grace period is over.
pub const KIND_PURGE: &str = "ws_purge";
/// Rows one run of the purge removes. The job queues itself again until the
/// workspace is gone, so a huge workspace is purged in short transactions.
pub const PURGE_WORKSPACE_BATCH: usize = 5_000;

/// What one run of the purge did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PurgeProgress {
    /// Rows this run removed.
    pub removed: usize,
    /// Whether the workspace row is gone (the purge finished, or it had
    /// already finished).
    pub done: bool,
}

/// Every table with a `workspace` column that the purge empties (the table of
/// workspaces itself is deleted last). A test compares this list with the
/// schema, so a table added later cannot be forgotten. The order is the one
/// the deletes run in: a child table before its parent, so a foreign key is
/// never left dangling (`conversations.group_id` is the one between these
/// tables, and `groups` goes after `conversations`).
pub const WORKSPACE_TABLES: &[&str] = &[
    "memberships",
    "deleted_memberships",
    "scheduled",
    "reminders",
    "emoji",
    "user_groups",
    "invites",
    "export_schedules",
    "events",
    "preview_settings",
    "user_settings",
    "drafts",
    "stars",
    "sections",
    "calls",
    "email_pending",
    "bots",
    "commands",
    "subscriptions",
    "response_handles",
    "auto_replies",
    "auto_assistants",
    "documents",
    "activity",
    "push_devices",
    "invite_requests",
    "public_links",
    "polls",
    "lists",
    "list_imports",
    "templates",
    "analytics_daily",
    "analytics_conv",
    "analytics_members",
    "workflows",
    "workflow_runs",
    "workflow_bots",
    "workflow_app_steps",
    "workflow_waits",
    "list_row_follows",
    "forms",
    "bot_shortcuts",
    "integration_clients",
    "integrations",
    "email_addresses",
    "integration_requests",
    "link_domains",
    "integration_log",
    "app_grants",
    "user_field_values",
    "files",
    "conversations",
    "groups",
];

/// Tables keyed by a conversation of the workspace, emptied before the
/// conversations go.
const CONVERSATION_TABLES: &[&str] = &[
    "message_mentions",
    "reactions",
    "thread_followers",
    "message_files",
    "pins",
    "bookmarks",
    "bookmark_folders",
    "saved",
    "webhooks",
    "link_cards",
    "section_items",
    "document_shares",
    "list_shares",
    "workflow_posts",
    "notified_anyway",
    "conversation_posters",
    "user_group_channels",
    "messages",
    "conversation_members",
];

/// `(child table, key column, parent table)`: rows whose parent carries the
/// workspace, emptied before the parent's rows.
const CHILDREN: &[(&str, &str, &str)] = &[
    ("user_group_members", "\"group\"", "user_groups"),
    ("sub_deliveries", "subscription", "subscriptions"),
    ("call_participants", "call", "calls"),
    ("call_rings", "call", "calls"),
    ("call_notes", "call", "calls"),
    ("call_guests", "call", "calls"),
    ("call_guest_links", "call", "calls"),
    ("call_roles", "call", "calls"),
    ("call_question_votes", "call", "calls"),
    ("call_questions", "call", "calls"),
    ("poll_options", "poll", "polls"),
    ("poll_votes", "poll", "polls"),
    ("workflow_versions", "workflow", "workflows"),
    ("bot_homes", "bot", "bots"),
    ("email_post_seen", "address", "email_addresses"),
    ("file_previews", "file", "files"),
    ("file_clips", "file", "files"),
    ("file_snippets", "file", "files"),
    ("file_text", "file", "files"),
    ("upload_tokens", "file", "files"),
    ("document_mentions", "document", "documents"),
    ("document_editors", "document", "documents"),
    ("list_card_order", "list", "lists"),
    ("call_notes", "document", "documents"),
];

/// What a deletion did.
#[derive(Clone, Debug)]
pub struct Deleted {
    pub deleted_at: u64,
    pub purge_at: u64,
    /// The people who were members, for closing their sockets.
    pub members: Vec<String>,
    /// The calls that were running, for closing their media rooms.
    pub calls: Vec<String>,
}

fn forbidden() -> StoreError {
    StoreError::Forbidden("only an organisation owner or the primary owner may do that".into())
}

fn purge_key(ws: &str) -> String {
    format!("{KIND_PURGE}:{ws}")
}

/// Records what the command line did to the workspace.
fn record_operator(tx: &mut Tx, action: &str, ws: &str) -> Result<()> {
    let target = ("workspace", ws);
    let done = admin_action(action, Actor::Operator, Some(ws), target, &[]);
    tx.record(only_ids(done))?;
    Ok(())
}

/// The organisation owner, or the primary owner of the workspace; `None`
/// (the command line) is the operator.
fn may_manage(conn: &Connection, ws: &str, actor: Option<&str>) -> Result<bool> {
    let Some(actor) = actor else {
        return Ok(true);
    };
    if super::admin::is_org_owner(conn, actor)? {
        return Ok(true);
    }
    Ok(super::admin::primary_owner(conn, ws)?.as_deref() == Some(actor))
}

fn deleted_at(conn: &Connection, ws: &str) -> Result<Option<Option<u64>>> {
    Ok(conn
        .query_row(
            "SELECT deleted_at FROM workspaces WHERE id = ?1",
            [ws],
            |r| r.get::<_, Option<i64>>(0),
        )
        .optional()?
        .map(|d| d.map(u)))
}

pub(crate) fn delete_workspace(tx: &mut Tx, ws: &str, actor: Option<&str>) -> Result<Deleted> {
    let Some(state) = deleted_at(tx.conn, ws)? else {
        return Err(StoreError::NotFound("workspace".into()));
    };
    if state.is_some() {
        return Err(StoreError::NotFound("workspace".into()));
    }
    if !may_manage(tx.conn, ws, actor)? {
        let member =
            actor.is_some_and(|a| ops::workspace_role(tx.conn, ws, a).ok().flatten().is_some());
        return Err(if member {
            forbidden()
        } else {
            StoreError::NotFound("workspace".into())
        });
    }
    let live: i64 = tx.conn.query_row(
        "SELECT COUNT(*) FROM workspaces WHERE deleted_at IS NULL",
        [],
        |r| r.get(0),
    )?;
    if live <= 1 {
        return Err(StoreError::Conflict(
            "the last workspace of the organisation cannot be deleted".into(),
        ));
    }
    let members: Vec<String> = {
        let mut st = tx
            .conn
            .prepare("SELECT user FROM memberships WHERE workspace = ?1 ORDER BY user")?;
        st.query_map([ws], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    // The calls of the workspace end with it: the usual `call_ended` event and
    // the call message, and their media rooms close (the caller closes the
    // relay's and the media seam's; `sync_calls` follows the event for the
    // built-in relay).
    let calls: Vec<String> = {
        let mut st = tx
            .conn
            .prepare("SELECT id FROM calls WHERE workspace = ?1 AND ended IS NULL ORDER BY id")?;
        st.query_map([ws], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    super::calls::end_active(tx, ws, None)?;
    tx.conn.execute(
        "INSERT INTO deleted_memberships (workspace, user, role, joined, expires, guest_kind, guest_conv)
         SELECT workspace, user, role, joined, expires, guest_kind, guest_conv
         FROM memberships WHERE workspace = ?1",
        [ws],
    )?;
    tx.conn
        .execute("DELETE FROM memberships WHERE workspace = ?1", [ws])?;
    tx.conn.execute(
        "UPDATE workspaces SET deleted_at = ?2, deleted_by = ?3 WHERE id = ?1",
        params![ws, i(tx.now), actor],
    )?;
    let purge_at = tx.now + GRACE_US;
    jobs::arm(
        tx.conn,
        KIND_PURGE,
        purge_at,
        &json!({ "workspace": ws }),
        &purge_key(ws),
    )?;
    tx.job_armed.set(true);
    if actor.is_none() {
        record_operator(tx, "workspace.deleted", ws)?;
    }
    // People left in no workspace lose their sessions and tokens, as after a
    // removal (bots keep their tokens: the workspace refuses them, and a
    // restore revives them).
    for m in &members {
        let is_bot: bool = tx
            .conn
            .query_row("SELECT is_bot FROM users WHERE id = ?1", [m], |r| r.get(0))
            .optional()?
            .unwrap_or(false);
        if !is_bot {
            end_access_if_unplaced(tx, m, actor.unwrap_or(OPERATOR))?;
        }
    }
    Ok(Deleted {
        deleted_at: tx.now,
        purge_at,
        members,
        calls,
    })
}

pub(crate) fn restore_workspace(tx: &mut Tx, ws: &str, actor: Option<&str>) -> Result<()> {
    let Some(state) = deleted_at(tx.conn, ws)? else {
        return Err(StoreError::NotFound("workspace".into()));
    };
    if !may_manage(tx.conn, ws, actor)? {
        return Err(forbidden());
    }
    let Some(at) = state else {
        return Err(StoreError::NotFound("workspace".into()));
    };
    if tx.now >= at + GRACE_US {
        return Err(StoreError::Gone("workspace".into()));
    }
    tx.conn.execute(
        "INSERT INTO memberships (workspace, user, role, joined, expires, guest_kind, guest_conv)
         SELECT workspace, user, role, joined, expires, guest_kind, guest_conv
         FROM deleted_memberships WHERE workspace = ?1
         ON CONFLICT (workspace, user) DO NOTHING",
        [ws],
    )?;
    tx.conn
        .execute("DELETE FROM deleted_memberships WHERE workspace = ?1", [ws])?;
    tx.conn.execute(
        "UPDATE workspaces SET deleted_at = NULL, deleted_by = NULL WHERE id = ?1",
        [ws],
    )?;
    jobs::disarm(tx.conn, &purge_key(ws))?;
    if actor.is_none() {
        record_operator(tx, "workspace.restored", ws)?;
    }
    Ok(())
}

/// The purge job: removes the workspace when its grace period is over, one
/// bounded batch at a time.
pub(crate) fn purge_due(tx: &mut Tx, ws: &str) -> Result<PurgeProgress> {
    match deleted_at(tx.conn, ws)? {
        // Already gone (a run committed the last batch and its worker died
        // before finishing the job row): there is nothing left to do.
        None => Ok(PurgeProgress {
            removed: 0,
            done: true,
        }),
        Some(Some(at)) if tx.now >= at + GRACE_US => purge_step(tx, ws),
        _ => Ok(PurgeProgress {
            removed: 0,
            done: false,
        }),
    }
}

/// The row locator of one back end: SQLite's hidden `rowid`, PostgreSQL's
/// `ctid`. One statement can name its rows with it, so a batch never has to
/// hold a list of ids in memory.
fn locator(conn: &Connection) -> &'static str {
    if conn.is_postgres() { "ctid" } else { "rowid" }
}

/// What one run may still remove.
struct Batch {
    left: usize,
    removed: usize,
}

impl Batch {
    fn new(limit: usize) -> Self {
        Self {
            left: limit,
            removed: 0,
        }
    }

    fn take(&mut self, n: usize) {
        self.removed += n;
        self.left = self.left.saturating_sub(n);
    }
}

/// Deletes at most `limit` rows of `table` whose `condition` holds (`?1` is
/// the workspace), and returns how many went.
fn delete_up_to(
    conn: &Connection,
    table: &str,
    condition: &str,
    ws: &str,
    limit: usize,
) -> Result<usize> {
    if limit == 0 {
        return Ok(0);
    }
    let loc = locator(conn);
    Ok(conn.execute(
        &format!(
            "DELETE FROM {table} WHERE {loc} IN
               (SELECT {loc} FROM {table} WHERE {condition} ORDER BY {loc} LIMIT ?2)"
        ),
        params![ws, limit as i64],
    )?)
}

/// [`delete_up_to`] over what is left of the batch's budget.
fn sweep(conn: &Connection, table: &str, condition: &str, ws: &str, b: &mut Batch) -> Result<()> {
    let n = delete_up_to(conn, table, condition, ws, b.left)?;
    b.take(n);
    Ok(())
}

/// Queues the job again, to run as soon as the scheduler looks: the run used
/// its whole budget and rows are left. It also ends this claim, so the
/// runner's finishing footstep leaves the job in place.
fn requeue(tx: &mut Tx, ws: &str, b: &Batch) -> Result<PurgeProgress> {
    jobs::arm(
        tx.conn,
        KIND_PURGE,
        tx.now,
        &json!({ "workspace": ws }),
        &purge_key(ws),
    )?;
    tx.job_armed.set(true);
    Ok(PurgeProgress {
        removed: b.removed,
        done: false,
    })
}

/// Lists: their full-text rows and children, then the lists.
const LIST_TABLES: &[(&str, &str)] = &[
    (
        "list_rows_fts",
        "rowid IN (SELECT rowid FROM list_rows WHERE list IN
           (SELECT id FROM lists WHERE workspace = ?1))",
    ),
    (
        "lists_fts",
        "rowid IN (SELECT rowid FROM lists WHERE workspace = ?1)",
    ),
    (
        "list_row_comments",
        "list IN (SELECT id FROM lists WHERE workspace = ?1)",
    ),
    (
        "list_card_order",
        "list IN (SELECT id FROM lists WHERE workspace = ?1)",
    ),
    (
        "list_rows",
        "list IN (SELECT id FROM lists WHERE workspace = ?1)",
    ),
    (
        "list_shares",
        "list IN (SELECT id FROM lists WHERE workspace = ?1)",
    ),
    ("lists", "workspace = ?1"),
];

/// Documents: their full-text rows and children, then the documents.
const DOCUMENT_TABLES: &[&str] = &[
    "documents_fts",
    "document_revisions",
    "document_comments",
    "document_shares",
    "document_editors",
    "documents",
];

/// Jobs go first, while the rows they point at still exist: each job is asked
/// which workspace it belongs to (a substring of its payload says nothing
/// about jobs that name a row by id).
fn purge_jobs(tx: &mut Tx, ws: &str, b: &mut Batch) -> Result<()> {
    if b.left == 0 {
        return Ok(());
    }
    let queued: Vec<(String, String, String)> = {
        let mut st = tx.conn.prepare("SELECT id, kind, payload_json FROM jobs")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<std::result::Result<_, _>>()?
    };
    for (id, kind, payload) in queued {
        if b.left == 0 {
            break;
        }
        let v: Value = serde_json::from_str(&payload).unwrap_or(Value::Null);
        if job_workspace(tx.conn, &kind, &v)?.as_deref() == Some(ws) {
            tx.conn.execute("DELETE FROM jobs WHERE id = ?1", [&id])?;
            b.take(1);
        }
    }
    Ok(())
}

/// File previews: their blob keys are queued before the rows go (the sweep
/// after the commit deletes a key no other row still refers to).
fn purge_previews(tx: &mut Tx, ws: &str, b: &mut Batch) -> Result<()> {
    if b.left == 0 {
        return Ok(());
    }
    let loc = locator(tx.conn);
    // The keys come from exactly the rows the delete below removes (same
    // condition, order and limit), so no deleted row's blob is left behind.
    let condition = "file IN (SELECT id FROM files WHERE workspace = ?1)";
    let keys: Vec<String> = {
        let mut st = tx.conn.prepare(&format!(
            "SELECT blob_key FROM file_previews WHERE {condition} ORDER BY {loc} LIMIT ?2"
        ))?;
        st.query_map(params![ws, b.left as i64], |r| {
            r.get::<_, Option<String>>(0)
        })?
        .filter_map(|k| k.transpose())
        .collect::<std::result::Result<_, _>>()?
    };
    let n = delete_up_to(tx.conn, "file_previews", condition, ws, b.left)?;
    for k in &keys {
        files::mark_gc(tx.conn, k)?;
    }
    b.take(n);
    Ok(())
}

/// Files: their blob keys are queued before their rows go. A key another
/// workspace's file still holds is left to the sweep, which keeps the blob.
fn purge_files(tx: &mut Tx, ws: &str, b: &mut Batch) -> Result<()> {
    if b.left == 0 {
        return Ok(());
    }
    let loc = locator(tx.conn);
    // The keys of exactly the rows the delete below removes (same condition,
    // order and limit); a row without content has no key.
    let keys: Vec<String> = {
        let mut st = tx.conn.prepare(&format!(
            "SELECT sha256 FROM files WHERE workspace = ?1 ORDER BY {loc} LIMIT ?2"
        ))?;
        st.query_map(params![ws, b.left as i64], |r| {
            r.get::<_, Option<String>>(0)
        })?
        .filter_map(|k| k.transpose())
        .collect::<std::result::Result<_, _>>()?
    };
    let n = delete_up_to(tx.conn, "files", "workspace = ?1", ws, b.left)?;
    for k in &keys {
        files::mark_gc(tx.conn, k)?;
    }
    b.take(n);
    Ok(())
}

/// One bounded transaction of the purge: rows in foreign-key order, children
/// before parents, committing after at most `PURGE_WORKSPACE_BATCH` of them.
/// The next run starts from the top again, which is safe: every delete only
/// matches rows that are still there.
fn purge_step(tx: &mut Tx, ws: &str) -> Result<PurgeProgress> {
    let mut b = Batch::new(PURGE_WORKSPACE_BATCH);
    purge_jobs(tx, ws, &mut b)?;
    if b.left == 0 {
        return requeue(tx, ws, &b);
    }
    // The search index follows the messages and files it lists.
    sweep(
        tx.conn,
        "search_fts",
        "rowid IN (SELECT id FROM search_docs WHERE conversation IN
           (SELECT id FROM conversations WHERE workspace = ?1))",
        ws,
        &mut b,
    )?;
    if b.left == 0 {
        return requeue(tx, ws, &b);
    }
    sweep(
        tx.conn,
        "search_docs",
        "conversation IN (SELECT id FROM conversations WHERE workspace = ?1)",
        ws,
        &mut b,
    )?;
    if b.left == 0 {
        return requeue(tx, ws, &b);
    }
    for t in CONVERSATION_TABLES {
        sweep(
            tx.conn,
            t,
            "conversation IN (SELECT id FROM conversations WHERE workspace = ?1)",
            ws,
            &mut b,
        )?;
        if b.left == 0 {
            return requeue(tx, ws, &b);
        }
    }
    for (table, condition) in LIST_TABLES {
        sweep(tx.conn, table, condition, ws, &mut b)?;
        if b.left == 0 {
            return requeue(tx, ws, &b);
        }
    }
    // Rows keyed by a row of the workspace, children before parents.
    for (child, col, parent) in CHILDREN {
        if *child == "file_previews" {
            purge_previews(tx, ws, &mut b)?;
        } else {
            let condition = format!("{col} IN (SELECT id FROM {parent} WHERE workspace = ?1)");
            sweep(tx.conn, child, &condition, ws, &mut b)?;
        }
        if b.left == 0 {
            return requeue(tx, ws, &b);
        }
    }
    for table in DOCUMENT_TABLES {
        let condition = match *table {
            "documents_fts" => "rowid IN (SELECT rowid FROM documents WHERE workspace = ?1)",
            "documents" => "workspace = ?1",
            _ => "document IN (SELECT id FROM documents WHERE workspace = ?1)",
        };
        sweep(tx.conn, table, condition, ws, &mut b)?;
        if b.left == 0 {
            return requeue(tx, ws, &b);
        }
    }
    // Bots lose their tokens; their user rows stay (deactivated).
    tx.conn.execute(
        "UPDATE pats SET revoked = 1 WHERE user IN (SELECT id FROM bots WHERE workspace = ?1)",
        [ws],
    )?;
    tx.conn.execute(
        "UPDATE users SET deactivated = 1 WHERE id IN (SELECT id FROM bots WHERE workspace = ?1)",
        [ws],
    )?;
    for t in WORKSPACE_TABLES {
        if *t == "files" {
            purge_files(tx, ws, &mut b)?;
        } else {
            sweep(tx.conn, t, "workspace = ?1", ws, &mut b)?;
        }
        if b.left == 0 {
            return requeue(tx, ws, &b);
        }
    }
    // Everything is gone: the job and workspace rows go, within the batch's
    // remaining budget. The blobs were queued by the batches that removed the
    // rows referring to them.
    if b.left < 2 {
        return requeue(tx, ws, &b);
    }
    let job = tx
        .conn
        .execute("DELETE FROM jobs WHERE dedupe_key = ?1", [purge_key(ws)])?;
    let workspace = tx
        .conn
        .execute("DELETE FROM workspaces WHERE id = ?1", [ws])?;
    b.take(job + workspace);
    Ok(PurgeProgress {
        removed: b.removed,
        done: true,
    })
}

/// The workspace a job belongs to, when its payload names one (directly or
/// through the row it points at).
fn job_workspace(conn: &Connection, kind: &str, payload: &Value) -> Result<Option<String>> {
    let text = |k: &str| payload[k].as_str().unwrap_or_default();
    let by_row = |sql: &str, id: &str| -> Result<Option<String>> {
        Ok(conn.query_row(sql, [id], |r| r.get(0)).optional()?)
    };
    Ok(match kind {
        "push" | "saved_due" | "list_due" | "email_notify" => {
            payload["ws"].as_str().map(str::to_owned)
        }
        "file_text" => by_row("SELECT workspace FROM files WHERE id = ?1", text("id"))?,
        "scheduled_send" => by_row("SELECT workspace FROM scheduled WHERE id = ?1", text("id"))?,
        "reminder" => by_row("SELECT workspace FROM reminders WHERE id = ?1", text("id"))?,
        "poll_close" => by_row("SELECT workspace FROM polls WHERE id = ?1", text("id"))?,
        "sub_delivery" => by_row(
            "SELECT s.workspace FROM sub_deliveries d JOIN subscriptions s ON s.id = d.subscription WHERE d.id = ?1",
            text("id"),
        )?,
        "call_ring" | "call_idle" => {
            by_row("SELECT workspace FROM calls WHERE id = ?1", text("call"))?
        }
        "call_guest" => by_row("SELECT workspace FROM calls WHERE id = ?1", text("call"))?,
        "wf_run" => by_row(
            "SELECT workspace FROM workflow_runs WHERE id = ?1",
            text("run"),
        )?,
        "guest_expire" => payload["workspace"].as_str().map(str::to_owned),
        "export_schedule" => by_row(
            "SELECT workspace FROM export_schedules WHERE id = ?1",
            text("schedule"),
        )?,
        "list_import" => by_row(
            "SELECT workspace FROM list_imports WHERE id = ?1",
            text("import"),
        )?,
        "wf_schedule" => by_row(
            "SELECT workspace FROM workflows WHERE id = ?1",
            text("workflow"),
        )?,
        _ => None,
    })
}

impl SqliteStorage {
    /// Deletes a workspace (`actor` is `None` for the operator's command).
    pub fn delete_workspace(&self, ws: &str, actor: Option<&str>) -> Result<Committed<Deleted>> {
        self.write(|t| delete_workspace(t, ws, actor))
    }

    /// Restores a deleted workspace within its grace period.
    pub fn restore_workspace(&self, ws: &str, actor: Option<&str>) -> Result<Committed<()>> {
        self.write(|t| restore_workspace(t, ws, actor))
    }

    /// The purge job's work.
    pub fn purge_workspace_due(&self, ws: &str) -> Result<Committed<PurgeProgress>> {
        self.write(|t| purge_due(t, ws))
    }

    /// Whether a job belongs to a deleted workspace: it waits (the runner
    /// moves it later) until the workspace is restored or purged.
    pub fn job_in_deleted_workspace(&self, kind: &str, payload: &Value) -> Result<bool> {
        self.read(|c| {
            let Some(ws) = job_workspace(c, kind, payload)? else {
                return Ok(false);
            };
            Ok(matches!(deleted_at(c, &ws)?, Some(Some(_))))
        })
    }
}
