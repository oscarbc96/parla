//! Workflows, forms and modals, bot home views and shortcuts (protocol 9.11
//! and 9.12). Integrations are in `integrations.rs`.
//!
//! Secrets (the inbound webhook secret, form handles) are stored hashed.
//! Definitions are validated by `workflows::def` when stored and published.

use crate::db::{Connection, OptionalExtension, params};
use protocol::{Content, Message, PostMessage};
use serde_json::{Map, Value, json};

use super::admin;
use super::automation::{
    Invocation, administers, bot_row, check_text, contains_phrase, is_admin_role, is_bot,
    load_handle, manage, new_handle,
};
use super::clock::new_id;
use super::content::{normalize, valid_action_id};
use super::error::{Result, StoreError};
use super::jobs;
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed, EventRow, NewUser, Perms};
use crate::auth::tokens::{random_token, sha256_hex};
use crate::workflows::def;

mod wf_apps;
pub use wf_apps::{Answer, BUTTON_TIMEOUT_US, ButtonClick, STEP_TIMEOUT_US};

pub const KIND_RUN: &str = "wf_run";
pub const KIND_SCHEDULE: &str = "wf_schedule";

pub const MAX_WORKFLOWS: i64 = 100;
pub const MAX_VERSIONS: i64 = 20;
pub const MAX_RUNS: i64 = 100;
pub const MAX_RUNS_PER_HOUR: i64 = 60;
pub const MAX_MANUAL_PER_HOUR: i64 = 20;
/// Runs of all workflows of a workspace in an hour.
pub const MAX_WORKSPACE_RUNS_PER_HOUR: i64 = 600;
/// Manual runs of one workflow in an hour, over all people (separate from the
/// trigger budget).
pub const MAX_MANUAL_RUNS_PER_HOUR: i64 = 300;
pub const MAX_ACTIVE_RUNS: i64 = 20;
pub const MAX_DEPTH: u64 = 3;
pub const FORM_TTL_US: u64 = 24 * 3_600_000_000;
pub const MODAL_TTL_US: u64 = 10 * 60_000_000;
pub const MAX_SHORTCUTS: i64 = 20;
const HOUR_US: u64 = 3_600_000_000;

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

fn wf_err(m: String) -> StoreError {
    StoreError::InvalidRequest(m)
}

fn nf(what: &str) -> StoreError {
    StoreError::NotFound(what.into())
}

fn parse(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or(Value::Null)
}

// ---------------------------------------------------------------- rows

#[derive(Clone, Debug)]
pub struct WorkflowRow {
    pub id: String,
    pub workspace: String,
    pub name: String,
    pub description: String,
    pub owner: String,
    pub state: String,
    pub reason: Option<String>,
    pub version: u64,
    pub allow_automated: bool,
    pub trigger: Value,
    pub steps: Value,
    pub created: u64,
    pub updated: u64,
}

impl WorkflowRow {
    pub fn json(&self) -> Value {
        let mut v = json!({
            "id": self.id, "name": self.name, "description": self.description,
            "owner": self.owner, "state": self.state, "reason": self.reason,
            "schema_version": def::SCHEMA_VERSION, "version": self.version,
            "trigger": self.trigger, "steps": self.steps,
            "allow_automated": self.allow_automated,
            "created": self.created, "updated": self.updated,
        });
        if self.trigger["kind"] == "webhook" {
            v["webhook"] = json!({ "configured": true });
        }
        v
    }
}

const WF_COLS: &str = "id, workspace, name, description, owner, state, reason, version, allow_automated, definition_json, created, updated";

fn wf_of(r: &crate::db::Row) -> rusqlite::Result<WorkflowRow> {
    let d: String = r.get(9)?;
    let d = parse(&d);
    Ok(WorkflowRow {
        id: r.get(0)?,
        workspace: r.get(1)?,
        name: r.get(2)?,
        description: r.get(3)?,
        owner: r.get(4)?,
        state: r.get(5)?,
        reason: r.get(6)?,
        version: u(r.get(7)?),
        allow_automated: r.get(8)?,
        trigger: d["trigger"].clone(),
        steps: d["steps"].clone(),
        created: u(r.get(10)?),
        updated: u(r.get(11)?),
    })
}

fn wf_row(conn: &Connection, ws: &str, id: &str) -> Result<WorkflowRow> {
    conn.query_row(
        &format!("SELECT {WF_COLS} FROM workflows WHERE id = ?1 AND workspace = ?2"),
        [id, ws],
        wf_of,
    )
    .optional()?
    .ok_or_else(|| nf("workflow"))
}

/// The workflow for its owner and whoever [`administers`] the workspace;
/// `not_found` for everyone else.
fn manage_wf(
    conn: &Connection,
    ws: &str,
    actor: &str,
    admin: bool,
    id: &str,
) -> Result<WorkflowRow> {
    let role = ops::require_ws_member(conn, ws, actor)?;
    let w = wf_row(conn, ws, id)?;
    if w.owner == actor || administers(&role, admin) {
        Ok(w)
    } else {
        Err(nf("workflow"))
    }
}

fn trigger_parts(trigger: &Value) -> (String, String) {
    let kind = trigger["kind"].as_str().unwrap_or_default().to_owned();
    // A list trigger is keyed by its list, the others by their conversation.
    let key = if kind == "list_row_changed" {
        "list"
    } else {
        "conversation"
    };
    let conv = trigger[key].as_str().unwrap_or_default().to_owned();
    (kind, conv)
}

fn save_version(t: &Tx, w: &str, version: u64, by: &str, def_json: &str) -> Result<()> {
    t.conn.execute(
        "INSERT OR REPLACE INTO workflow_versions (workflow, version, author, created, definition_json)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![w, i(version), by, i(t.now), def_json],
    )?;
    t.conn.execute(
        "DELETE FROM workflow_versions WHERE workflow = ?1 AND version <= ?2 - ?3",
        params![w, i(version), MAX_VERSIONS],
    )?;
    Ok(())
}

fn schedule_key(id: &str) -> String {
    format!("wfs:{id}")
}

fn changed(t: &mut Tx, ws: &str, w: &WorkflowRow) -> Result<()> {
    t.emit(
        ws,
        None,
        Audience::User(w.owner.clone()),
        "workflow_changed",
        json!({ "workflow": w.id }),
    )
}

/// Arms the scheduler for a published schedule trigger.
fn arm_schedule(t: &Tx, w: &WorkflowRow) -> Result<()> {
    if w.trigger["kind"] != "schedule" {
        return Ok(());
    }
    let due = if let Some(at) = w.trigger["at"].as_u64() {
        at.max(t.now)
    } else {
        let tz: Option<String> = t
            .conn
            .query_row("SELECT tz FROM users WHERE id = ?1", [&w.owner], |r| {
                r.get(0)
            })
            .optional()?
            .flatten();
        jobs::next_occurrence(
            t.now,
            w.trigger["recurrence"].as_str().unwrap_or("daily"),
            tz.as_deref(),
            t.now,
        )
    };
    jobs::arm(
        t.conn,
        KIND_SCHEDULE,
        due,
        &json!({ "workflow": w.id, "anchor": due }),
        &schedule_key(&w.id),
    )?;
    t.arm_job();
    Ok(())
}

/// Only the owner changes the definition or publishes (the steps run with the
/// owner's rights); admins unpublish, delete and take over.
fn owner_only(w: &WorkflowRow, actor: &str) -> Result<()> {
    if w.owner == actor {
        Ok(())
    } else {
        Err(StoreError::Forbidden(
            "only the owner changes or publishes a workflow".into(),
        ))
    }
}

/// A trigger on a conversation needs the owner's read access to it.
fn check_trigger_read(conn: &Connection, ws: &str, owner: &str, trigger: &Value) -> Result<()> {
    if matches!(
        trigger["kind"].as_str(),
        Some("message_posted" | "reaction_added" | "member_joined")
    ) && let Some(c) = trigger["conversation"].as_str()
    {
        ops::require_read(conn, ws, owner, c)?;
    }
    if trigger["kind"] == "list_row_changed"
        && let Some(l) = trigger["list"].as_str()
    {
        super::lists::require_read(conn, ws, owner, l)?;
    }
    Ok(())
}

fn owner_active(conn: &Connection, ws: &str, owner: &str) -> Result<bool> {
    if ops::workspace_role(conn, ws, owner)?.is_none() {
        return Ok(false);
    }
    Ok(!ops::get_user(conn, owner)?.deactivated)
}

// ---------------------------------------------------------------- runs (tx level)

/// Starts a run of a published workflow. `None` when a limit drops it.
fn start_run(
    t: &mut Tx,
    w: &WorkflowRow,
    actor: &str,
    mut vars: Map<String, Value>,
    depth: u64,
) -> Result<Option<String>> {
    if depth > MAX_DEPTH {
        return Ok(None);
    }
    let recent: i64 = t.conn.query_row(
        "SELECT COUNT(*) FROM workflow_runs WHERE workflow = ?1 AND started > ?2",
        params![w.id, i(t.now.saturating_sub(HOUR_US))],
        |r| r.get(0),
    )?;
    let active: i64 = t.conn.query_row(
        "SELECT COUNT(*) FROM workflow_runs WHERE workflow = ?1 AND status IN ('queued','running','waiting')",
        [&w.id],
        |r| r.get(0),
    )?;
    // Manual runs have their own budget (each person is capped in `manual_run`).
    let cap = if w.trigger["kind"] == "manual" {
        MAX_MANUAL_RUNS_PER_HOUR
    } else {
        MAX_RUNS_PER_HOUR
    };
    if recent >= cap || active >= MAX_ACTIVE_RUNS {
        return Ok(None);
    }
    let in_ws: i64 = t.conn.query_row(
        "SELECT COUNT(*) FROM workflow_runs WHERE workspace = ?1 AND started > ?2",
        params![w.workspace, i(t.now.saturating_sub(HOUR_US))],
        |r| r.get(0),
    )?;
    if in_ws >= MAX_WORKSPACE_RUNS_PER_HOUR {
        return Ok(None);
    }
    vars.insert("owner".into(), json!(w.owner));
    let id = new_id("wr_");
    let trigger = json!({
        "kind": w.trigger["kind"], "user": vars.get("trigger.user"),
        "conversation": vars.get("trigger.conversation"),
    });
    t.conn.execute(
        "INSERT INTO workflow_runs (id, workflow, workspace, version, actor, status, trigger_json, vars_json, depth, started)
         VALUES (?1, ?2, ?3, ?4, ?5, 'queued', ?6, ?7, ?8, ?9)",
        params![
            id, w.id, w.workspace, i(w.version), actor, trigger.to_string(),
            Value::Object(vars).to_string(), i(depth), i(t.now)
        ],
    )?;
    prune_runs(t.conn, &w.id, t.now)?;
    jobs::enqueue(t.conn, KIND_RUN, t.now, &json!({ "run": id }), None)?;
    t.arm_job();
    Ok(Some(id))
}

/// Trims a workflow's finished runs to the newest `MAX_RUNS`, but never one
/// started in the last hour: the hourly budgets count those rows.
fn prune_runs(conn: &Connection, wf: &str, now: u64) -> Result<()> {
    conn.execute(
        "DELETE FROM workflow_runs WHERE workflow = ?1 AND status IN ('completed','failed','stopped')
           AND started <= ?3
           AND id NOT IN (SELECT id FROM workflow_runs WHERE workflow = ?1 ORDER BY started DESC, id DESC LIMIT ?2)",
        params![wf, MAX_RUNS, i(now.saturating_sub(HOUR_US))],
    )?;
    Ok(())
}

fn base_vars(
    conn: &Connection,
    kind: &str,
    user: Option<&str>,
    conv: Option<&str>,
) -> Result<Map<String, Value>> {
    let mut v = Map::new();
    v.insert("trigger.kind".into(), json!(kind));
    if let Some(u) = user {
        v.insert("trigger.user".into(), json!(u));
        if let Ok(x) = ops::get_user(conn, u) {
            v.insert("trigger.user_handle".into(), json!(x.handle));
        }
    }
    if let Some(c) = conv {
        v.insert("trigger.conversation".into(), json!(c));
    }
    Ok(v)
}

/// What a run needs to execute, loaded when it is claimed.
#[derive(Clone, Debug)]
pub struct RunCtx {
    pub id: String,
    pub workflow: String,
    pub workspace: String,
    pub name: String,
    pub owner: String,
    pub steps: Vec<Value>,
    pub results: Vec<Value>,
    pub cursor: usize,
    pub vars: Map<String, Value>,
    pub depth: u64,
    pub actor: String,
    /// What the run waits for when it is saved as `waiting`: `kind` (`app` or
    /// `buttons`), `deadline`, and the rest of the wait.
    pub wait: Option<Value>,
}

/// What claiming a run came to.
#[derive(Debug)]
pub enum Claim {
    Run(Box<RunCtx>),
    /// Not claimable (done, deleted, or claimed by another worker).
    Skip,
}

fn finish_run(t: &Tx, run: &str, wf: &str, status: &str, results: &Value) -> Result<()> {
    wf_apps::close_run_waits(t.conn, run)?;
    t.conn.execute(
        "UPDATE workflow_runs SET status = ?2, steps_json = ?3, finished = ?4 WHERE id = ?1",
        params![run, status, results.to_string(), i(t.now)],
    )?;
    prune_runs(t.conn, wf, t.now)
}

// ---------------------------------------------------------------- workflow bot

fn ensure_wf_bot(tx: &mut Tx, ws: &str) -> Result<String> {
    if let Some(id) = tx
        .conn
        .query_row(
            "SELECT user FROM workflow_bots WHERE workspace = ?1",
            [ws],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        return Ok(id);
    }
    let mut last = StoreError::Conflict("handle".into());
    for handle in ["workflows", "parla-workflows", "parla-workflows-bot"] {
        if tx
            .conn
            .query_row(
                "SELECT 1 FROM users WHERE handle = ?1",
                [handle],
                |_| Ok(()),
            )
            .is_ok()
        {
            continue;
        }
        match ops::create_user(
            tx,
            NewUser {
                handle: handle.into(),
                email: None,
                display_name: "Workflows".into(),
                real_name: None,
                is_bot: true,
                org_role: "member".into(),
            },
        ) {
            Ok(user) => {
                ops::add_workspace_member(tx, ws, &user.id, "member")?;
                tx.conn.execute(
                    "INSERT INTO workflow_bots (workspace, user) VALUES (?1, ?2)",
                    [ws, &user.id],
                )?;
                return Ok(user.id);
            }
            Err(e @ StoreError::Conflict(_)) => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

fn is_wf_bot(conn: &Connection, user: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM workflow_bots WHERE user = ?1)",
        [user],
        |r| r.get(0),
    )?)
}

/// The owner may post in `conv`: a member of the workspace who can read it,
/// where posting is open to them. Rights are the owner's, never the bot's.
fn check_owner_post(conn: &Connection, ws: &str, owner: &str, conv: &str) -> Result<()> {
    let role = ops::require_ws_member(conn, ws, owner)?;
    if ops::get_user(conn, owner)?.deactivated {
        return Err(StoreError::Forbidden("the owner is deactivated".into()));
    }
    let row = ops::require_read(conn, ws, owner, conv)?;
    if row.kind == "channel" && !ops::is_conv_member(conn, conv, owner)? {
        // The workflow identity posts only where its owner belongs.
        return Err(StoreError::NotMember("conversation".into()));
    }
    if row.archived {
        return Err(StoreError::Conflict("the conversation is archived".into()));
    }
    if row.posting != "everyone"
        && !super::convs::can_post(conn, &role, owner, conv, &row.posting, false)?
    {
        return Err(StoreError::Forbidden("you may not post here".into()));
    }
    Ok(())
}

/// The wait a message with buttons opens in the write that posts it: the run,
/// the index of its step and the buttons.
pub struct WaitOnPost<'a> {
    pub run: &'a str,
    pub index: usize,
    pub spec: &'a Value,
}

/// Where a step sends something.
#[derive(Clone, Debug)]
pub enum Target {
    Conversation(String),
    User(String),
    /// A variable value: a user id or a conversation id.
    Either(String),
}

/// A form handle with the data the client needs.
#[derive(Clone, Debug)]
pub struct OpenedForm {
    pub handle: String,
    pub expires: u64,
    pub user: String,
    /// The view (modals only; empty for workflow forms), its hash and depth.
    pub view: String,
    pub hash: String,
    pub depth: u64,
}

/// What a view operation did: who is told what, and the answer to the bot.
#[derive(Clone, Debug)]
pub struct ViewResult {
    pub user: String,
    pub event: Value,
    pub view: String,
    pub hash: String,
}

/// Views of one dialog: a stack of at most this many.
pub const MAX_VIEWS: u64 = 3;

/// One view of a stack, as stored beside the form.
#[derive(Clone, Debug, Default)]
struct ViewMeta {
    id: String,
    stack: String,
    depth: u64,
    hash: String,
}

fn view_hash() -> String {
    random_token(8)
}

fn root_view() -> ViewMeta {
    let id = new_id("vw_");
    ViewMeta {
        stack: id.clone(),
        id,
        depth: 1,
        hash: view_hash(),
    }
}

/// What submitting or cancelling a form did.
#[derive(Debug)]
pub enum FormOutcome {
    /// Values rejected: a message per field.
    Invalid(std::collections::BTreeMap<String, String>),
    /// A workflow run goes on (or stops).
    Run,
    /// Deliver this to the bot.
    Bot(Invocation),
    /// A modal was closed: deliver this to the bot and the events to the person.
    BotClosed(Invocation, Vec<Value>),
}

// ---------------------------------------------------------------- the storage API

impl SqliteStorage {
    // ---- workflows ----

    #[allow(clippy::too_many_arguments)]
    pub fn create_workflow(
        &self,
        ws: &str,
        actor: &str,
        name: &str,
        description: &str,
        trigger: &Value,
        steps: &Value,
        allow_automated: bool,
    ) -> Result<Committed<WorkflowRow>> {
        self.write(|t| {
            if is_bot(t.conn, actor)? {
                return Err(StoreError::Forbidden("a bot cannot create workflows".into()));
            }
            admin::require_policy(t.conn, ws, actor, "create_workflows")?;
            check_text(name, "name", 1, 80)?;
            check_text(description, "description", 0, 300)?;
            def::validate_definition(trigger, steps).map_err(wf_err)?;
            check_trigger_read(t.conn, ws, actor, trigger)?;
            wf_apps::check_steps(t.conn, ws, steps)?;
            let n: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM workflows WHERE workspace = ?1",
                [ws],
                |r| r.get(0),
            )?;
            if n >= MAX_WORKFLOWS {
                return Err(StoreError::TooLarge(format!("at most {MAX_WORKFLOWS} workflows")));
            }
            let id = new_id("wf_");
            let d = json!({ "trigger": trigger, "steps": steps }).to_string();
            let (kind, conv) = trigger_parts(trigger);
            t.conn.execute(
                "INSERT INTO workflows (id, workspace, name, description, owner, definition_json, trigger_kind, trigger_conv, allow_automated, created, updated)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                params![id, ws, name.trim(), description.trim(), actor, d, kind, conv, allow_automated, i(t.now)],
            )?;
            save_version(t, &id, 1, actor, &d)?;
            wf_row(t.conn, ws, &id)
        })
    }

    pub fn list_workflows(&self, ws: &str, actor: &str, admin: bool) -> Result<Vec<WorkflowRow>> {
        self.read(|c| {
            let role = ops::require_ws_member(c, ws, actor)?;
            let mut st = c.prepare(&format!(
                "SELECT {WF_COLS} FROM workflows WHERE workspace = ?1 AND (?3 OR owner = ?2) ORDER BY created, id"
            ))?;
            Ok(st
                .query_map(params![ws, actor, administers(&role, admin)], wf_of)?
                .collect::<std::result::Result<_, _>>()?)
        })
    }

    pub fn get_workflow(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        id: &str,
    ) -> Result<WorkflowRow> {
        self.read(|c| manage_wf(c, ws, actor, admin, id))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn patch_workflow(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        id: &str,
        name: Option<&str>,
        description: Option<&str>,
        trigger: Option<&Value>,
        steps: Option<&Value>,
        allow_automated: Option<bool>,
    ) -> Result<Committed<WorkflowRow>> {
        self.write(|t| {
            let w = manage_wf(t.conn, ws, actor, admin, id)?;
            if trigger.is_some() || steps.is_some() || allow_automated.is_some() {
                owner_only(&w, actor)?;
            }
            if let Some(n) = name {
                check_text(n, "name", 1, 80)?;
                t.conn.execute("UPDATE workflows SET name = ?2 WHERE id = ?1", [id, n.trim()])?;
            }
            if let Some(d) = description {
                check_text(d, "description", 0, 300)?;
                t.conn
                    .execute("UPDATE workflows SET description = ?2 WHERE id = ?1", [id, d.trim()])?;
            }
            if let Some(a) = allow_automated {
                t.conn
                    .execute("UPDATE workflows SET allow_automated = ?2 WHERE id = ?1", params![id, a])?;
            }
            if trigger.is_some() || steps.is_some() {
                let nt = trigger.unwrap_or(&w.trigger);
                let ns = steps.unwrap_or(&w.steps);
                def::validate_definition(nt, ns).map_err(wf_err)?;
                check_trigger_read(t.conn, ws, actor, nt)?;
                wf_apps::check_steps(t.conn, ws, ns)?;
                let d = json!({ "trigger": nt, "steps": ns }).to_string();
                let (kind, conv) = trigger_parts(nt);
                let version = w.version + 1;
                let state = if w.state == "published" { "draft" } else { w.state.as_str() };
                t.conn.execute(
                    "UPDATE workflows SET definition_json = ?2, trigger_kind = ?3, trigger_conv = ?4,
                        version = ?5, state = ?6, updated = ?7,
                        webhook_hash = CASE WHEN ?3 = 'webhook' THEN webhook_hash ELSE NULL END
                     WHERE id = ?1",
                    params![id, d, kind, conv, i(version), state, i(t.now)],
                )?;
                save_version(t, id, version, actor, &d)?;
                jobs::disarm(t.conn, &schedule_key(id))?;
            }
            wf_row(t.conn, ws, id)
        })
    }

    pub fn delete_workflow(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        id: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            manage_wf(t.conn, ws, actor, admin, id)?;
            t.conn.execute(
                "DELETE FROM forms WHERE kind = 'workflow' AND target IN (SELECT id FROM workflow_runs WHERE workflow = ?1)",
                [id],
            )?;
            wf_apps::close_workflow_waits(t.conn, id, true)?;
            t.conn.execute("DELETE FROM workflow_runs WHERE workflow = ?1", [id])?;
            t.conn.execute("DELETE FROM workflow_versions WHERE workflow = ?1", [id])?;
            t.conn.execute("DELETE FROM workflows WHERE id = ?1", [id])?;
            jobs::disarm(t.conn, &schedule_key(id))?;
            Ok(())
        })
    }

    /// Publishes; the second value is a new inbound webhook secret, shown once.
    pub fn publish_workflow(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        id: &str,
    ) -> Result<Committed<(WorkflowRow, Option<String>)>> {
        self.write(|t| {
            let w = manage_wf(t.conn, ws, actor, admin, id)?;
            owner_only(&w, actor)?;
            if w.state == "inactive" {
                return Err(StoreError::Conflict(
                    "the workflow is inactive; an admin takes it over first".into(),
                ));
            }
            if !owner_active(t.conn, ws, &w.owner)? {
                return Err(StoreError::Conflict("the owner is not active".into()));
            }
            def::validate_definition(&w.trigger, &w.steps).map_err(wf_err)?;
            check_trigger_read(t.conn, ws, &w.owner, &w.trigger)?;
            wf_apps::check_steps(t.conn, ws, &w.steps)?;
            let mut secret = None;
            if w.trigger["kind"] == "webhook" {
                let has: Option<String> = t
                    .conn
                    .query_row("SELECT webhook_hash FROM workflows WHERE id = ?1", [id], |r| r.get(0))?;
                if has.is_none() {
                    let s = format!("wfh_{}", random_token(32));
                    t.conn.execute(
                        "UPDATE workflows SET webhook_hash = ?2 WHERE id = ?1",
                        [id, &sha256_hex(&s)],
                    )?;
                    secret = Some(s);
                }
            }
            t.conn.execute(
                "UPDATE workflows SET state = 'published', reason = NULL, updated = ?2 WHERE id = ?1",
                params![id, i(t.now)],
            )?;
            let w = wf_row(t.conn, ws, id)?;
            arm_schedule(t, &w)?;
            Ok((w, secret))
        })
    }

    pub fn unpublish_workflow(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        id: &str,
    ) -> Result<Committed<WorkflowRow>> {
        self.write(|t| {
            let w = manage_wf(t.conn, ws, actor, admin, id)?;
            if w.state == "published" {
                t.conn.execute(
                    "UPDATE workflows SET state = 'draft', updated = ?2 WHERE id = ?1",
                    params![id, i(t.now)],
                )?;
            }
            jobs::disarm(t.conn, &schedule_key(id))?;
            wf_row(t.conn, ws, id)
        })
    }

    pub fn rotate_workflow_webhook(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        id: &str,
    ) -> Result<Committed<(WorkflowRow, String)>> {
        self.write(|t| {
            let w = manage_wf(t.conn, ws, actor, admin, id)?;
            owner_only(&w, actor)?;
            if w.trigger["kind"] != "webhook" {
                return Err(StoreError::Conflict("the trigger is not a webhook".into()));
            }
            let s = format!("wfh_{}", random_token(32));
            t.conn.execute(
                "UPDATE workflows SET webhook_hash = ?2 WHERE id = ?1",
                [id, &sha256_hex(&s)],
            )?;
            Ok((w, s))
        })
    }

    pub fn takeover_workflow(
        &self,
        ws: &str,
        actor: &str,
        id: &str,
    ) -> Result<Committed<WorkflowRow>> {
        self.write(|t| {
            let role = ops::require_ws_member(t.conn, ws, actor)?;
            if !is_admin_role(&role) {
                return Err(StoreError::Forbidden("only an admin takes a workflow over".into()));
            }
            wf_row(t.conn, ws, id)?;
            // Queued runs and open forms of the old owner must not go on with
            // the new owner's rights, and the old inbound secret dies.
            t.conn.execute(
                "UPDATE forms SET state = 'cancelled' WHERE kind = 'workflow' AND state = 'open'
                   AND target IN (SELECT id FROM workflow_runs WHERE workflow = ?1)",
                [id],
            )?;
            wf_apps::close_workflow_waits(t.conn, id, false)?;
            t.conn.execute(
                "UPDATE workflow_runs SET status = 'stopped', finished = ?2
                 WHERE workflow = ?1 AND status IN ('queued','running','waiting')",
                params![id, i(t.now)],
            )?;
            t.conn.execute(
                "UPDATE workflows SET owner = ?2, state = 'draft', reason = NULL, updated = ?3, webhook_hash = NULL WHERE id = ?1",
                params![id, actor, i(t.now)],
            )?;
            jobs::disarm(t.conn, &schedule_key(id))?;
            wf_row(t.conn, ws, id)
        })
    }

    pub fn workflow_versions(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        id: &str,
    ) -> Result<Vec<Value>> {
        self.read(|c| {
            manage_wf(c, ws, actor, admin, id)?;
            let mut st = c.prepare(
                "SELECT version, created, author, definition_json FROM workflow_versions
                 WHERE workflow = ?1 ORDER BY version DESC",
            )?;
            let rows = st.query_map([id], |r| {
                let d: String = r.get(3)?;
                let d = parse(&d);
                Ok(json!({
                    "version": u(r.get(0)?), "created": u(r.get(1)?), "by": r.get::<_, String>(2)?,
                    "trigger": d["trigger"], "steps": d["steps"],
                }))
            })?;
            Ok(rows.collect::<std::result::Result<_, _>>()?)
        })
    }

    /// Published manual workflows the caller may start in `conv`.
    pub fn workflow_shortcuts(&self, ws: &str, user: &str, conv: &str) -> Result<Vec<Value>> {
        self.read(|c| {
            ops::require_read(c, ws, user, conv)?;
            let mut st = c.prepare(&format!(
                "SELECT {WF_COLS} FROM workflows WHERE workspace = ?1 AND state = 'published' AND trigger_kind = 'manual' ORDER BY name, id"
            ))?;
            let rows: Vec<WorkflowRow> = st
                .query_map([ws], wf_of)?
                .collect::<std::result::Result<_, _>>()?;
            Ok(rows
                .into_iter()
                .filter(|w| manual_allows(&w.trigger, conv))
                .map(|w| json!({ "id": w.id, "name": w.name, "description": w.description }))
                .collect())
        })
    }

    // ---- starting runs ----

    pub fn manual_run(
        &self,
        ws: &str,
        actor: &str,
        id: &str,
        conv: Option<&str>,
        variables: &Map<String, Value>,
    ) -> Result<Committed<Option<String>>> {
        self.write(|t| {
            ops::require_ws_member(t.conn, ws, actor)?;
            let w = wf_row(t.conn, ws, id).map_err(|_| nf("workflow"))?;
            if w.state != "published" || w.trigger["kind"] != "manual" {
                return Err(StoreError::Conflict("the workflow cannot be run now".into()));
            }
            // A run belongs to a conversation the runner is a member of, and
            // to one the workflow lists (when it lists any).
            let Some(c) = conv else {
                return Err(bad("a conversation is required"));
            };
            ops::require_member(t.conn, ws, actor, c)?;
            if !manual_allows(&w.trigger, c) {
                return Err(bad("this workflow is not offered in that conversation"));
            }
            let mine: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM workflow_runs WHERE actor = ?1 AND workflow = ?2 AND started > ?3
                   AND json_extract(trigger_json, '$.kind') = 'manual'",
                params![actor, id, i(t.now.saturating_sub(HOUR_US))],
                |r| r.get(0),
            )?;
            if mine >= MAX_MANUAL_PER_HOUR {
                return Ok(None);
            }
            let mut vars = base_vars(t.conn, "manual", Some(actor), conv)?;
            for (k, v) in variables.iter().take(10) {
                if def::valid_name(k) {
                    vars.insert(format!("input.{k}"), json!(def::value_text(v)));
                }
            }
            start_run(t, &w, actor, vars, 0)
        })
    }

    /// An inbound webhook call. `Ok(None)`: a limit dropped it.
    pub fn webhook_run(
        &self,
        secret: &str,
        body: &Map<String, Value>,
    ) -> Result<Committed<Option<String>>> {
        let hash = sha256_hex(secret);
        self.write(|t| {
            let w: Option<WorkflowRow> = t
                .conn
                .query_row(
                    &format!("SELECT {WF_COLS} FROM workflows WHERE webhook_hash = ?1 AND state = 'published'"),
                    [&hash],
                    wf_of,
                )
                .optional()?;
            let w = w.ok_or_else(|| nf("workflow"))?;
            if !owner_active(t.conn, &w.workspace, &w.owner)? {
                return Err(nf("workflow"));
            }
            let mut vars = base_vars(t.conn, "webhook", None, None)?;
            for name in w.trigger["variables"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                if let Some(v) = body.get(name).and_then(Value::as_str) {
                    vars.insert(format!("hook.{name}"), json!(v.chars().take(1000).collect::<String>()));
                }
            }
            start_run(t, &w, "", vars, 0)
        })
    }

    /// The scheduler fires a schedule trigger.
    pub fn fire_schedule(&self, id: &str) -> Result<Committed<()>> {
        self.write(|t| {
            let w: Option<WorkflowRow> = t
                .conn
                .query_row(&format!("SELECT {WF_COLS} FROM workflows WHERE id = ?1"), [id], wf_of)
                .optional()?;
            let Some(w) = w else { return Ok(()) };
            if w.state != "published" || w.trigger["kind"] != "schedule" {
                return Ok(());
            }
            if !owner_active(t.conn, &w.workspace, &w.owner)? {
                return Ok(());
            }
            let vars = base_vars(t.conn, "schedule", None, None)?;
            start_run(t, &w, "", vars, 0)?;
            if let Some(rec) = w.trigger["recurrence"].as_str() {
                let tz: Option<String> = t
                    .conn
                    .query_row("SELECT tz FROM users WHERE id = ?1", [&w.owner], |r| r.get(0))
                    .optional()?
                    .flatten();
                // Steps on from the previous slot, so the wall-clock time holds.
                let anchor: Option<i64> = t
                    .conn
                    .query_row("SELECT json_extract(payload_json, '$.anchor') FROM jobs WHERE dedupe_key = ?1", [schedule_key(id)], |r| r.get(0))
                    .optional()?
                    .flatten();
                let anchor = anchor.map_or(t.now, u);
                let next = jobs::next_occurrence(anchor, rec, tz.as_deref(), t.now);
                jobs::arm(t.conn, KIND_SCHEDULE, next, &json!({ "workflow": id, "anchor": next }), &schedule_key(id))?;
                t.arm_job();
            }
            Ok(())
        })
    }

    /// Runs triggered by the committed events `rows`. Never fails the caller.
    /// Starts the runs the rows trigger; true when a job was queued.
    pub fn workflow_triggers(&self, rows: &[EventRow]) -> bool {
        if !rows.iter().any(|r| {
            matches!(
                r.kind.as_str(),
                "message_posted" | "reaction_changed" | "member_joined" | "list_row_changed"
            ) || (r.kind == "conversation_updated" && r.payload["created"] == true)
        }) {
            return false;
        }
        let any = self
            .read(|c| {
                Ok(c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM workflows WHERE state = 'published' AND trigger_kind IN ('message_posted','reaction_added','member_joined','channel_created','list_row_changed'))",
                    [],
                    |r| r.get::<_, bool>(0),
                )?)
            })
            .unwrap_or(false);
        if !any {
            return false;
        }
        self.write(|t| {
            for r in rows {
                let _ = trigger_row(t, r);
            }
            Ok(())
        })
        .is_ok_and(|c| c.job_armed)
    }

    // ---- steps with effects on conversations ----

    /// The thread root a reply to the message `ts` goes under, after the
    /// owner's right to read the conversation is checked: `None` when there
    /// is no such message.
    pub fn wf_thread_root(
        &self,
        ws: &str,
        owner: &str,
        conv: &str,
        ts: u64,
    ) -> Result<Option<u64>> {
        self.read(|c| {
            ops::require_read(c, ws, owner, conv)?;
            let row: Option<(Option<i64>, bool)> = c
                .query_row(
                    "SELECT thread_root, deleted FROM messages WHERE conversation = ?1 AND ts = ?2",
                    params![conv, i(ts)],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            Ok(match row {
                Some((root, false)) => Some(root.map_or(ts, u)),
                _ => None,
            })
        })
    }

    /// The `create_channel` step: the owner creates a channel as they would
    /// by hand (same permissions); the event carries the run's chain `depth`.
    /// Returns `(id, name)`.
    pub fn wf_create_channel(
        &self,
        ws: &str,
        owner: &str,
        name: &str,
        private: bool,
        topic: &str,
        depth: u64,
    ) -> Result<Committed<(String, String)>> {
        self.write(|t| {
            // A person's workflows create only so many channels an hour.
            let hour = i(t.now.saturating_sub(3_600_000_000));
            t.conn
                .execute("DELETE FROM wf_channels WHERE at < ?1", [hour])?;
            let recent: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM wf_channels WHERE owner = ?1",
                [owner],
                |r| r.get(0),
            )?;
            if recent >= crate::workflows::def::MAX_CHANNELS_PER_HOUR {
                return Err(StoreError::TooLarge(format!(
                    "workflows create at most {} channels an hour",
                    crate::workflows::def::MAX_CHANNELS_PER_HOUR
                )));
            }
            let req = protocol::CreateConversation {
                kind: Some(if private {
                    protocol::ConversationKind::Private
                } else {
                    protocol::ConversationKind::Channel
                }),
                name: Some(name.to_owned()),
                topic: (!topic.is_empty()).then(|| topic.to_owned()),
                ..Default::default()
            };
            let c = ops::create_conversation_chain(t, ws, owner, req, Some(depth))?;
            t.conn.execute(
                "INSERT INTO wf_channels (owner, at) VALUES (?1, ?2)",
                params![owner, i(t.now)],
            )?;
            Ok((c.id, c.name.unwrap_or_default()))
        })
    }

    /// The `set_topic` step, with the owner's rights over the conversation.
    pub fn wf_set_topic(
        &self,
        ws: &str,
        owner: &str,
        conv: &str,
        topic: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            let patch = protocol::PatchConversation {
                topic: Some(topic.to_owned()),
                ..Default::default()
            };
            super::convs::patch_conversation(t, ws, owner, conv, patch, false)?;
            Ok(())
        })
    }

    /// The `add_reaction` step: the workflow bot reacts, for an owner who
    /// could react by hand (a member of the conversation).
    pub fn wf_react(
        &self,
        ws: &str,
        owner: &str,
        conv: &str,
        ts: u64,
        emoji: &str,
        depth: u64,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            let bot = ensure_wf_bot(t, ws)?;
            let row = ops::require_member(t.conn, ws, owner, conv)?;
            if row.archived {
                return Err(StoreError::Conflict("the conversation is archived".into()));
            }
            let joined = t.conn.execute(
                "INSERT OR IGNORE INTO conversation_members (conversation, user, joined) VALUES (?1, ?2, ?3)",
                params![conv, bot, i(t.now)],
            )? > 0;
            super::reactions::add_chain(t, ws, &bot, conv, ts, emoji, Some(depth))?;
            if joined {
                t.conn.execute(
                    "DELETE FROM conversation_members WHERE conversation = ?1 AND user = ?2",
                    params![conv, bot],
                )?;
            }
            Ok(())
        })
    }

    // ---- runs: reading ----

    pub fn get_run(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        wf: &str,
        run: &str,
    ) -> Result<Value> {
        self.read(|c| {
            manage_wf(c, ws, actor, admin, wf)?;
            c.query_row(
                &format!("SELECT {RUN_COLS} FROM workflow_runs WHERE id = ?1 AND workflow = ?2"),
                [run, wf],
                |r| Ok(run_json(r)),
            )
            .optional()?
            .ok_or_else(|| nf("run"))
        })
    }

    pub fn list_runs(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        wf: &str,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<(Vec<Value>, Option<String>)> {
        self.read(|c| {
            manage_wf(c, ws, actor, admin, wf)?;
            let (cs, cid) = match cursor.and_then(|x| x.split_once('_')) {
                Some((s, id)) => (s.parse::<i64>().unwrap_or(i64::MAX), id.to_owned()),
                None => (i64::MAX, "\u{10ffff}".to_owned()),
            };
            let mut st = c.prepare(&format!(
                "SELECT {RUN_COLS} FROM workflow_runs WHERE workflow = ?1
                   AND (started < ?2 OR (started = ?2 AND id < ?3))
                 ORDER BY started DESC, id DESC LIMIT ?4"
            ))?;
            let mut items: Vec<Value> = st
                .query_map(params![wf, cs, cid, (limit + 1) as i64], |r| {
                    Ok(run_json(r))
                })?
                .collect::<std::result::Result<_, _>>()?;
            let next = if items.len() > limit {
                items.truncate(limit);
                items
                    .last()
                    .map(|l| format!("{}_{}", l["started"], l["id"].as_str().unwrap_or_default()))
            } else {
                None
            };
            Ok((items, next))
        })
    }

    // ---- the engine's calls ----

    /// Claims a run for execution. A queued run, or (`resume`) a waiting one.
    pub fn claim_run(&self, id: &str, resume: bool) -> Result<Committed<Claim>> {
        self.write(|t| {
            let from = if resume { "('waiting')" } else { "('queued','running')" };
            let n = t.conn.execute(
                &format!("UPDATE workflow_runs SET status = 'running' WHERE id = ?1 AND status IN {from}"),
                [id],
            )?;
            if n == 0 {
                return Ok(Claim::Skip);
            }
            let (wf, ws, version, steps_json, cursor, vars_json, depth, actor): (
                String, String, i64, String, i64, String, i64, String,
            ) = t.conn.query_row(
                "SELECT workflow, workspace, version, steps_json, step_index, vars_json, depth, actor FROM workflow_runs WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
            )?;
            let w: Option<WorkflowRow> = t
                .conn
                .query_row(&format!("SELECT {WF_COLS} FROM workflows WHERE id = ?1"), [&wf], wf_of)
                .optional()?;
            let Some(w) = w else {
                t.conn.execute("UPDATE workflow_runs SET status = 'failed', finished = ?2 WHERE id = ?1", params![id, i(t.now)])?;
                return Ok(Claim::Skip);
            };
            let mut results: Vec<Value> = parse(&steps_json).as_array().cloned().unwrap_or_default();
            if resume {
                // The wait step that put the run to sleep is over.
                if let Some(l) = results.last_mut()
                    && l["status"] == "waiting"
                {
                    l["status"] = json!("ok");
                }
            }
            if !owner_active(t.conn, &ws, &w.owner)? {
                results.push(json!({ "index": results.len(), "type": "run", "status": "failed", "error": "forbidden", "at": t.now }));
                finish_run(t, id, &wf, "failed", &Value::Array(results))?;
                if w.state != "inactive" {
                    t.conn.execute(
                        "UPDATE workflows SET state = 'inactive', reason = 'owner_lost_access' WHERE id = ?1",
                        [&wf],
                    )?;
                    let w2 = wf_row(t.conn, &ws, &wf)?;
                    changed(t, &ws, &w2)?;
                }
                return Ok(Claim::Skip);
            }
            // The definition the run started with, as long as it is kept.
            let d: Option<String> = t
                .conn
                .query_row(
                    "SELECT definition_json FROM workflow_versions WHERE workflow = ?1 AND version = ?2",
                    params![wf, version],
                    |r| r.get(0),
                )
                .optional()?;
            let steps = d
                .map(|d| parse(&d)["steps"].clone())
                .unwrap_or_else(|| w.steps.clone());
            // `if` arms are flattened into one program; the cursor indexes it.
            let steps = Value::Array(def::compile(steps.as_array().map_or(&[][..], Vec::as_slice)));
            Ok(Claim::Run(Box::new(RunCtx {
                id: id.to_owned(),
                workflow: wf,
                workspace: ws,
                name: w.name,
                owner: w.owner,
                steps: steps.as_array().cloned().unwrap_or_default(),
                results,
                cursor: cursor as usize,
                vars: parse(&vars_json).as_object().cloned().unwrap_or_default(),
                depth: u(depth),
                actor,
                wait: None,
            })))
        })
    }

    /// Stores the progress of a run: `running` goes on, `waiting` sleeps,
    /// the others end it. `wake` is when a waiting run is resumed.
    pub fn save_run(&self, c: &RunCtx, status: &str, wake: Option<u64>) -> Result<Committed<()>> {
        self.write(|t| {
            let results = Value::Array(c.results.clone());
            if matches!(status, "completed" | "failed" | "stopped") {
                t.conn.execute(
                    "UPDATE workflow_runs SET step_index = ?2, vars_json = ?3 WHERE id = ?1",
                    params![c.id, i(c.cursor as u64), Value::Object(c.vars.clone()).to_string()],
                )?;
                finish_run(t, &c.id, &c.workflow, status, &results)?;
            } else {
                t.conn.execute(
                    "UPDATE workflow_runs SET status = ?2, steps_json = ?3, step_index = ?4, vars_json = ?5 WHERE id = ?1",
                    params![c.id, status, results.to_string(), i(c.cursor as u64), Value::Object(c.vars.clone()).to_string()],
                )?;
                if let Some(at) = wake {
                    jobs::enqueue(t.conn, KIND_RUN, at, &json!({ "run": c.id, "resume": true }), None)?;
                    t.arm_job();
                }
                if status == "waiting" {
                    wf_apps::open_wait(t, c)?;
                }
            }
            Ok(())
        })
    }

    /// Makes sure the workflow bot exists, resolves where a message goes and
    /// checks the owner may post there. Returns `(bot, conversation)`.
    pub fn wf_prepare(
        &self,
        ws: &str,
        owner: &str,
        target: &Target,
    ) -> Result<Committed<(String, String)>> {
        self.write(|t| {
            let bot = ensure_wf_bot(t, ws)?;
            let (kind, id) = match target {
                Target::Conversation(c) => ("c", c.clone()),
                Target::User(x) => ("u", x.clone()),
                Target::Either(x) => {
                    let is_user: bool = t.conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM users WHERE id = ?1)",
                        [x],
                        |r| r.get(0),
                    )?;
                    (if is_user { "u" } else { "c" }, x.clone())
                }
            };
            let conv = if kind == "u" {
                ops::require_ws_member(t.conn, ws, owner)?;
                if ops::workspace_role(t.conn, ws, &id)?.is_none() {
                    return Err(StoreError::Forbidden(
                        "not a member of the workspace".into(),
                    ));
                }
                let c = ops::open_direct(t, ws, &bot, std::slice::from_ref(&id))?;
                c.id
            } else {
                id
            };
            check_owner_post(t.conn, ws, owner, &conv)?;
            Ok((bot, conv))
        })
    }

    /// Posts as the workflow bot (the owner's rights were checked first).
    #[allow(clippy::too_many_arguments)]
    pub fn wf_post(
        &self,
        ws: &str,
        owner: &str,
        bot: &str,
        conv: &str,
        post: PostMessage,
        depth: u64,
        perms: &Perms,
        wait: Option<WaitOnPost<'_>>,
    ) -> Result<Committed<Message>> {
        self.write(|t| {
            check_owner_post(t.conn, ws, owner, conv)?;
            if wait.is_some() {
                wf_apps::check_wait_room(t.conn, ws)?;
            }
            let joined = t.conn.execute(
                "INSERT OR IGNORE INTO conversation_members (conversation, user, joined) VALUES (?1, ?2, ?3)",
                params![conv, bot, i(t.now)],
            )? > 0;
            let m = ops::post_message(t, ws, bot, conv, post, perms)?;
            if joined {
                t.conn.execute(
                    "DELETE FROM conversation_members WHERE conversation = ?1 AND user = ?2",
                    params![conv, bot],
                )?;
            }
            t.conn.execute(
                "INSERT OR REPLACE INTO workflow_posts (conversation, ts, depth, created) VALUES (?1, ?2, ?3, ?4)",
                params![conv, i(m.ts), i(depth), i(t.now)],
            )?;
            t.conn.execute(
                "DELETE FROM workflow_posts WHERE created < ?1",
                [i(t.now.saturating_sub(HOUR_US))],
            )?;
            // The question and its wait are one write: a click can never
            // find the message without the wait.
            if let Some(w) = wait {
                wf_apps::insert_wait(
                    t,
                    ws,
                    w.run,
                    w.index,
                    &json!({
                        "kind": "buttons", "conversation": conv, "ts": m.ts, "spec": w.spec,
                        "deadline": t.now + BUTTON_TIMEOUT_US,
                    }),
                )?;
            }
            Ok(m)
        })
    }

    /// The `add_to_conversation` step: adds `user` as the owner would, and
    /// marks the join with the run's chain `depth`.
    pub fn wf_add_member(
        &self,
        ws: &str,
        owner: &str,
        conv: &str,
        user: &str,
        depth: u64,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            ops::add_members_chain(t, ws, owner, conv, &[user.to_owned()], Some(depth))?;
            Ok(())
        })
    }

    /// A target taken from run-time variables must be allowed for the person
    /// the run acts for: a workspace member, or a member of the conversation.
    pub fn wf_actor_allows(&self, ws: &str, actor: &str, id: &str) -> Result<()> {
        self.read(|c| {
            if actor.is_empty() {
                return Err(StoreError::Forbidden("no person acts for this run".into()));
            }
            ops::require_ws_member(c, ws, actor)?;
            let is_user: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM users WHERE id = ?1)",
                [id],
                |r| r.get(0),
            )?;
            if !is_user {
                ops::require_member(c, ws, actor, id)?;
            }
            Ok(())
        })
    }

    /// The owner's rights over a workspace member to add to a conversation.
    pub fn wf_owner_role(&self, ws: &str, owner: &str) -> Result<String> {
        self.read(|c| {
            if !owner_active(c, ws, owner)? {
                return Err(StoreError::Forbidden("the owner is not active".into()));
            }
            ops::require_ws_member(c, ws, owner)
        })
    }

    pub fn wf_workspace_has(&self, tables: &[&str]) -> Result<bool> {
        self.read(|c| {
            for tname in tables {
                let n: i64 = c.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [tname],
                    |r| r.get(0),
                )?;
                if n > 0 {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }

    // ---- forms and modals ----

    /// Opens a form for a workflow run.
    #[allow(clippy::too_many_arguments)]
    pub fn open_workflow_form(
        &self,
        c: &RunCtx,
        user: &str,
        title: &str,
        fields: &Value,
        submit_label: &str,
    ) -> Result<Committed<OpenedForm>> {
        self.write(|t| {
            let f = new_form(
                t,
                &c.workspace,
                user,
                "workflow",
                &c.id,
                "",
                title,
                fields,
                submit_label,
                &json!({}),
                FORM_TTL_US,
                None,
            )?;
            jobs::enqueue(
                t.conn,
                KIND_RUN,
                f.expires,
                &json!({ "run": c.id, "expire": sha256_hex(&f.handle) }),
                None,
            )?;
            t.arm_job();
            Ok(f)
        })
    }

    /// The form's fields for the event the client renders.
    pub fn form_expire(&self, run: &str, hash: &str) -> Result<Committed<()>> {
        self.write(|t| {
            let open: bool = t.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM forms WHERE hash = ?1 AND state = 'open')",
                [hash],
                |r| r.get(0),
            )?;
            if !open {
                return Ok(());
            }
            t.conn
                .execute("UPDATE forms SET state = 'expired' WHERE hash = ?1", [hash])?;
            end_waiting_run(t, run, "failed", Some("expired"), None)
        })
    }

    /// The bot a modal's form belongs to (so the caller can check it listens
    /// before the form is used up); `None` for workflow forms and other people's.
    pub fn form_bot(&self, ws: &str, user: &str, handle: &str) -> Result<Option<String>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT target FROM forms WHERE hash = ?1 AND workspace = ?2 AND user = ?3 AND kind = 'modal'",
                [&sha256_hex(handle), ws, user],
                |r| r.get(0),
            )
            .optional()?)
        })
    }

    pub fn submit_form(
        &self,
        ws: &str,
        user: &str,
        handle: &str,
        values: &Value,
    ) -> Result<Committed<FormOutcome>> {
        self.write(|t| {
            let f = load_form(t.conn, ws, user, handle, t.now)?;
            if f.kind == "modal" && f.view.depth < stack_top(t.conn, &f.view.stack, t.now)? {
                return Err(StoreError::Conflict(
                    "a view above this one is open; only the top view submits".into(),
                ));
            }
            let conn = t.conn;
            let wsid = ws.to_owned();
            let wsid2 = ws.to_owned();
            let is_member = move |id: &str| ops::pickable_person(conn, &wsid, user, id);
            let conv_kind = move |id: &str| ops::require_read(conn, &wsid2, user, id).ok().map(|r| r.kind);
            let wsid3 = ws.to_owned();
            let file_ok = move |id: &str| super::files::visible(conn, &wsid3, user, id).is_ok();
            let clean = match def::validate_values(&f.fields, values, &is_member, &conv_kind, &file_ok) {
                Ok(c) => c,
                Err(e) => return Ok(FormOutcome::Invalid(e)),
            };
            let hash = sha256_hex(handle);
            if f.kind == "workflow" {
                t.conn.execute("UPDATE forms SET state = 'done' WHERE hash = ?1", [&hash])?;
                let (vars_json, steps_json): (String, String) = t.conn.query_row(
                    "SELECT vars_json, steps_json FROM workflow_runs WHERE id = ?1 AND status = 'waiting'",
                    [&f.target],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                ).optional()?.ok_or_else(|| StoreError::Gone("form".into()))?;
                let mut vars = parse(&vars_json).as_object().cloned().unwrap_or_default();
                for (k, v) in clean {
                    vars.insert(format!("form.{k}"), v);
                }
                let mut steps = parse(&steps_json).as_array().cloned().unwrap_or_default();
                if let Some(l) = steps.last_mut() {
                    l["status"] = json!("ok");
                }
                t.conn.execute(
                    "UPDATE workflow_runs SET status = 'queued', vars_json = ?2, steps_json = ?3 WHERE id = ?1",
                    params![f.target, Value::Object(vars).to_string(), Value::Array(steps).to_string()],
                )?;
                jobs::enqueue(t.conn, KIND_RUN, t.now, &json!({ "run": f.target }), None)?;
                t.arm_job();
                Ok(FormOutcome::Run)
            } else {
                t.conn.execute("UPDATE forms SET state = 'submitted' WHERE hash = ?1", [&hash])?;
                let bot = f.target.clone();
                let (resp, deadline) = new_handle(t, ws, &bot, "interaction", user, &f.conversation, 0, 0)?;
                t.conn.execute(
                    "UPDATE forms SET meta_json = json_set(meta_json, '$.response_hash', ?2) WHERE hash = ?1",
                    [&hash, &sha256_hex(&resp)],
                )?;
                let id = new_id("int_");
                let data = json!({
                    "type": "interaction", "interaction": id, "kind": "modal_submit", "user": user,
                    "conversation": (!f.conversation.is_empty()).then_some(&f.conversation),
                    "form": { "callback": f.meta["callback"], "private_metadata": f.meta["private_metadata"],
                              "view": f.view.id, "hash": f.view.hash, "depth": f.view.depth },
                    "values": clean, "response": resp, "deadline": deadline,
                });
                Ok(FormOutcome::Bot(Invocation { bot, data, deadline, id }))
            }
        })
    }

    pub fn cancel_form(
        &self,
        ws: &str,
        user: &str,
        handle: &str,
    ) -> Result<Committed<FormOutcome>> {
        self.write(|t| {
            let f = load_form(t.conn, ws, user, handle, t.now)?;
            t.conn
                .execute("UPDATE forms SET state = 'cancelled' WHERE hash = ?1", [sha256_hex(handle)])?;
            if f.kind == "workflow" {
                end_waiting_run(t, &f.target, "stopped", None, None)?;
                Ok(FormOutcome::Run)
            } else {
                let bot = f.target.clone();
                // Closing a view closes every view above it.
                let mut cleared: Vec<(String, u64)> = vec![];
                if !f.view.stack.is_empty() {
                    let mut st = t.conn.prepare(
                        "SELECT view_id, depth FROM forms WHERE stack_id = ?1 AND depth > ?2
                           AND state IN ('open','submitted') ORDER BY depth DESC",
                    )?;
                    cleared = st
                        .query_map(params![f.view.stack, i(f.view.depth)], |r| {
                            Ok((r.get::<_, String>(0)?, u(r.get(1)?)))
                        })?
                        .collect::<std::result::Result<_, _>>()?;
                    drop(st);
                    t.conn.execute(
                        "UPDATE forms SET state = 'cancelled' WHERE stack_id = ?1 AND depth > ?2
                           AND state IN ('open','submitted')",
                        params![f.view.stack, i(f.view.depth)],
                    )?;
                }
                let (resp, deadline) = new_handle(t, ws, &bot, "interaction", user, &f.conversation, 0, 0)?;
                let id = new_id("int_");
                let data = json!({
                    "type": "interaction", "interaction": id, "kind": "modal_cancel", "user": user,
                    "conversation": (!f.conversation.is_empty()).then_some(&f.conversation),
                    "form": { "callback": f.meta["callback"], "private_metadata": f.meta["private_metadata"],
                              "view": f.view.id, "hash": f.view.hash, "depth": f.view.depth,
                              "cleared": cleared.iter().map(|c| c.0.clone()).collect::<Vec<_>>() },
                    "response": resp, "deadline": deadline,
                });
                let mut events: Vec<Value> = cleared
                    .iter()
                    .map(|(v, d)| json!({ "type": "form_closed", "view": v, "reason": "cancelled", "depth": d }))
                    .collect();
                events.push(json!({ "type": "form_closed", "view": f.view.id, "reason": "cancelled", "depth": f.view.depth }));
                Ok(FormOutcome::BotClosed(Invocation { bot, data, deadline, id }, events))
            }
        })
    }

    /// A bot answers a handle with a modal. Returns what to push to the user.
    pub fn open_modal(
        &self,
        ws: &str,
        bot: &str,
        handle: &str,
        modal: &Value,
    ) -> Result<Committed<(OpenedForm, Value)>> {
        self.write(|t| {
            let h = load_handle(t.conn, ws, bot, handle)?;
            let (title, fields, label, meta) = validate_modal(modal)?;
            if h.expires <= t.now || h.uses_left <= 0 {
                return Err(StoreError::Gone("response handle".into()));
            }
            t.conn.execute(
                "UPDATE response_handles SET uses_left = uses_left - 1 WHERE hash = ?1",
                [&h.hash],
            )?;
            let v = root_view();
            let f = new_form(
                t,
                ws,
                &h.user,
                "modal",
                bot,
                &h.conversation,
                &title,
                &fields,
                &label,
                &meta,
                MODAL_TTL_US,
                Some(&v),
            )?;
            let mut event = json!({
                "type": "form_opened", "form": f.handle, "title": title, "fields": fields,
                "submit_label": label, "expires": f.expires,
                "source": { "kind": "bot", "bot": bot },
                "view": v.id, "hash": v.hash, "depth": v.depth,
            });
            with_blocks(&mut event, &meta);
            Ok((f, event))
        })
    }

    /// A bot reopens the form of a submission with errors per field.
    pub fn modal_errors(
        &self,
        ws: &str,
        bot: &str,
        handle: &str,
        errors: &Value,
    ) -> Result<Committed<(String, Value)>> {
        self.write(|t| {
            let h = load_handle(t.conn, ws, bot, handle)?;
            if h.expires <= t.now || h.uses_left <= 0 {
                return Err(StoreError::Gone("response handle".into()));
            }
            let errs = errors
                .as_object()
                .filter(|m| !m.is_empty() && m.len() <= 10)
                .ok_or_else(|| bad("errors is an object with a message per field"))?;
            type Old = (String, String, String, String, String, String, String, String, i64);
            let old: Option<Old> = t
                .conn
                .query_row(
                    "SELECT user, conversation, title, fields_json, submit_label, meta_json, view_id, stack_id, depth FROM forms
                     WHERE kind = 'modal' AND target = ?1 AND state = 'submitted'
                       AND json_extract(meta_json, '$.response_hash') = ?2",
                    params![bot, h.hash],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
                )
                .optional()?;
            let (user, conv, title, fields, label, meta, vid, stack, depth) = old.ok_or_else(|| bad("this handle is not for a submitted modal"))?;
            let fields = parse(&fields);
            for (k, v) in errs {
                if !fields.as_array().into_iter().flatten().any(|f| f["name"] == k.as_str())
                    || !v.as_str().is_some_and(|m| (1..=200).contains(&m.chars().count()))
                {
                    return Err(bad("errors name fields of the form, with a short message"));
                }
            }
            t.conn.execute(
                "UPDATE response_handles SET uses_left = uses_left - 1 WHERE hash = ?1",
                [&h.hash],
            )?;
            let mut meta = parse(&meta);
            if let Some(m) = meta.as_object_mut() {
                m.remove("response_hash");
            }
            // The submitted row is replaced by the reopened one: same view.
            t.conn.execute(
                "UPDATE forms SET state = 'replaced' WHERE kind = 'modal' AND target = ?1
                   AND state = 'submitted' AND json_extract(meta_json, '$.response_hash') = ?2",
                params![bot, h.hash],
            )?;
            let v = ViewMeta { id: vid, stack, depth: u(depth), hash: view_hash() };
            let f = new_form(t, ws, &user, "modal", bot, &conv, &title, &fields, &label, &meta, MODAL_TTL_US, Some(&v))?;
            let mut event = json!({
                "type": "form_errors", "form": f.handle, "errors": errors,
                "title": title, "fields": fields, "submit_label": label, "expires": f.expires,
                "view": v.id, "hash": v.hash, "depth": v.depth,
            });
            with_blocks(&mut event, &meta);
            Ok((user, event))
        })
    }

    // ---- modal views ----

    /// Replaces the contents of a view by its id (`view`), or of the view a
    /// submission handle belongs to (`view` empty, `handle` given). A `hash`
    /// that is not the view's current one is a conflict.
    pub fn update_view(
        &self,
        ws: &str,
        bot: &str,
        view: Option<&str>,
        hash: Option<&str>,
        modal: &Value,
        handle: Option<&str>,
    ) -> Result<Committed<ViewResult>> {
        self.write(|t| {
            let row = resolve_view(t, ws, bot, view, handle)?;
            if let Some(h) = hash
                && h != row.view.hash
            {
                return Err(StoreError::Conflict(
                    "the view changed since the hash you sent".into(),
                ));
            }
            let (title, fields, label, meta_in) = validate_modal(modal)?;
            let mut meta = row.meta.clone();
            meta["callback"] = meta_in["callback"].clone();
            meta["private_metadata"] = meta_in["private_metadata"].clone();
            match meta_in.get("blocks") {
                Some(b) => meta["blocks"] = b.clone(),
                None => {
                    if let Some(m) = meta.as_object_mut() {
                        m.remove("blocks");
                    }
                }
            }
            let v = ViewMeta {
                hash: view_hash(),
                ..row.view.clone()
            };
            let (form, expires) = if row.state == "open" {
                let expires = t.now + MODAL_TTL_US;
                t.conn.execute(
                    "UPDATE forms SET title = ?2, fields_json = ?3, submit_label = ?4, meta_json = ?5,
                       view_hash = ?6, expires = ?7 WHERE hash = ?1",
                    params![row.form_hash, title, fields.to_string(), label, meta.to_string(), v.hash, i(expires)],
                )?;
                (None, expires)
            } else {
                // Submitted and answered: the view reopens under a new handle.
                if let Some(m) = meta.as_object_mut() {
                    m.remove("response_hash");
                }
                t.conn.execute(
                    "UPDATE forms SET state = 'replaced' WHERE hash = ?1",
                    [&row.form_hash],
                )?;
                let f = new_form(
                    t, ws, &row.user, "modal", bot, &row.conversation, &title, &fields, &label,
                    &meta, MODAL_TTL_US, Some(&v),
                )?;
                (Some(f.handle), f.expires)
            };
            let mut event = json!({
                "type": "form_updated", "view": v.id, "hash": v.hash, "depth": v.depth,
                "title": title, "fields": fields, "submit_label": label, "expires": expires,
            });
            with_blocks(&mut event, &meta);
            if let Some(f) = form {
                event["form"] = json!(f);
            }
            Ok(ViewResult { user: row.user, event, view: v.id, hash: v.hash })
        })
    }

    /// Pushes a new view on top of the stack `view` is in (it must be the top
    /// view); a stack holds at most [`MAX_VIEWS`].
    pub fn push_view(
        &self,
        ws: &str,
        bot: &str,
        view: Option<&str>,
        modal: &Value,
        handle: Option<&str>,
    ) -> Result<Committed<ViewResult>> {
        self.write(|t| {
            let row = resolve_view(t, ws, bot, view, handle)?;
            let (title, fields, label, meta) = validate_modal(modal)?;
            let top = stack_top(t.conn, &row.view.stack, t.now)?;
            if row.view.depth != top {
                return Err(StoreError::Conflict(
                    "push on the view that is on top of the stack".into(),
                ));
            }
            if top >= MAX_VIEWS {
                return Err(StoreError::Conflict(format!(
                    "a stack holds at most {MAX_VIEWS} views"
                )));
            }
            let v = ViewMeta {
                id: new_id("vw_"),
                stack: row.view.stack.clone(),
                depth: top + 1,
                hash: view_hash(),
            };
            let f = new_form(
                t,
                ws,
                &row.user,
                "modal",
                bot,
                &row.conversation,
                &title,
                &fields,
                &label,
                &meta,
                MODAL_TTL_US,
                Some(&v),
            )?;
            let mut event = json!({
                "type": "form_opened", "form": f.handle, "title": title, "fields": fields,
                "submit_label": label, "expires": f.expires,
                "source": { "kind": "bot", "bot": bot },
                "view": v.id, "hash": v.hash, "depth": v.depth,
            });
            with_blocks(&mut event, &meta);
            Ok(ViewResult {
                user: row.user,
                event,
                view: v.id,
                hash: v.hash,
            })
        })
    }

    /// A control of a modal view was used: the interaction for its bot. The
    /// view must still be the one the person saw (`hash`).
    #[allow(clippy::too_many_arguments)]
    pub fn view_action(
        &self,
        ws: &str,
        user: &str,
        handle: &str,
        hash: &str,
        action_id: &str,
        value: Option<&str>,
        values: Option<&[String]>,
    ) -> Result<Committed<Invocation>> {
        self.write(|t| {
            if !valid_action_id(action_id) {
                return Err(nf("action"));
            }
            let f = load_form(t.conn, ws, user, handle, t.now)?;
            if f.kind != "modal" {
                return Err(nf("form"));
            }
            if f.view.hash != hash {
                return Err(StoreError::Conflict(
                    "the view changed since the hash you sent".into(),
                ));
            }
            if f.view.depth < stack_top(t.conn, &f.view.stack, t.now)? {
                return Err(StoreError::Conflict(
                    "a view above this one is open; only the top view takes actions".into(),
                ));
            }
            let element = view_element(&f.meta, action_id).ok_or_else(|| nf("action"))?;
            let (akind, avalue, avalues) =
                super::automation::element_click(t.conn, ws, user, &element, value, values)?;
            let bot = f.target.clone();
            let (resp, deadline) =
                new_handle(t, ws, &bot, "interaction", user, &f.conversation, 0, 0)?;
            let id = new_id("int_");
            let mut action = json!({ "id": action_id, "kind": akind, "value": avalue });
            if let Some(v) = avalues {
                action["values"] = json!(v);
            }
            let data = json!({
                "type": "interaction", "interaction": id, "kind": "view_action", "user": user,
                "conversation": (!f.conversation.is_empty()).then_some(&f.conversation),
                "form": { "callback": f.meta["callback"], "private_metadata": f.meta["private_metadata"],
                          "view": f.view.id, "hash": f.view.hash, "depth": f.view.depth },
                "action": action, "response": resp, "deadline": deadline,
            });
            Ok(Invocation { bot, data, deadline, id })
        })
    }

    /// The blocks of the open view of `handle`, for the person it was opened for.
    pub fn view_blocks(&self, ws: &str, user: &str, handle: &str) -> Result<Vec<Value>> {
        let now = self.clock.now_us();
        self.read(|c| {
            let f = load_form(c, ws, user, handle, now)?;
            if f.kind != "modal" {
                return Err(nf("form"));
            }
            Ok(f.meta["blocks"].as_array().cloned().unwrap_or_default())
        })
    }

    /// Checks an options query against the view it comes from and names the
    /// bot to ask: the person it was opened for, a current hash (required),
    /// a select that loads its options, a query of the length it asks for.
    pub fn options_target(
        &self,
        ws: &str,
        user: &str,
        handle: &str,
        hash: &str,
        action_id: &str,
        query: &str,
    ) -> Result<OptionsTarget> {
        let now = self.clock.now_us();
        self.read(|c| {
            if !valid_action_id(action_id) {
                return Err(nf("action"));
            }
            let f = load_form(c, ws, user, handle, now)?;
            if f.kind != "modal" {
                return Err(nf("form"));
            }
            if hash != f.view.hash {
                return Err(StoreError::Conflict(
                    "the view changed since the hash you sent".into(),
                ));
            }
            let element = view_element(&f.meta, action_id).ok_or_else(|| nf("action"))?;
            let q = element
                .get("options_query")
                .filter(|q| q.is_object())
                .ok_or_else(|| bad("this control does not load its options from the bot"))?;
            let min = q["min_length"].as_u64().unwrap_or(1) as usize;
            let n = query.chars().count();
            if n < min {
                return Err(bad(&format!("query is at least {min} characters")));
            }
            if n > protocol::views::MAX_QUERY_CHARS {
                return Err(bad(&format!(
                    "query is at most {} characters",
                    protocol::views::MAX_QUERY_CHARS
                )));
            }
            Ok(OptionsTarget {
                bot: f.target,
                user: user.to_owned(),
                conversation: f.conversation,
                callback: f.meta["callback"].clone(),
                private_metadata: f.meta["private_metadata"].clone(),
                view: f.view.id,
                hash: f.view.hash,
                depth: f.view.depth,
                action: action_id.to_owned(),
                kind: element["type"].as_str().unwrap_or("select").to_owned(),
                message: None,
            })
        })
    }

    /// The options query of a select in a message: the person may read the
    /// conversation, `hash` names the message as it is now (its `edited`
    /// time, `0` when never edited), the control loads its options and the
    /// query has the length it asks for. The bot to ask is the author.
    #[allow(clippy::too_many_arguments)]
    pub fn message_options_target(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: u64,
        hash: &str,
        action_id: &str,
        query: &str,
    ) -> Result<OptionsTarget> {
        self.read(|c| {
            if !valid_action_id(action_id) {
                return Err(nf("action"));
            }
            ops::require_read(c, ws, user, conv)?;
            type MsgRow = (Option<String>, String, Option<String>, Option<i64>, bool);
            let row: Option<MsgRow> = c
                .query_row(
                    "SELECT author, kind, content_json, edited, deleted FROM messages WHERE conversation = ?1 AND ts = ?2",
                    params![conv, i(ts)],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            let Some((Some(author), kind, Some(content_json), edited, false)) = row else {
                return Err(nf("message"));
            };
            let now = edited.map_or(0, u).to_string();
            if hash != now {
                return Err(StoreError::Conflict(
                    "the message changed since the hash you sent".into(),
                ));
            }
            let content: Value = serde_json::from_str(&content_json).unwrap_or(Value::Null);
            let element = content["blocks"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|b| match b["type"].as_str() {
                    Some("actions") => b["elements"].as_array().cloned().unwrap_or_default(),
                    Some("section") if b["accessory"]["id"].is_string() => {
                        vec![b["accessory"].clone()]
                    }
                    _ => vec![],
                })
                .find(|e| e["id"] == action_id)
                .ok_or_else(|| nf("action"))?;
            if kind != "user" || !is_bot(c, &author)? {
                return Err(bad("this message has no app to ask"));
            }
            let q = element
                .get("options_query")
                .filter(|q| q.is_object())
                .ok_or_else(|| bad("this control does not load its options from the app"))?;
            let min = q["min_length"].as_u64().unwrap_or(1) as usize;
            let n = query.chars().count();
            if n < min {
                return Err(bad(&format!("query is at least {min} characters")));
            }
            if n > protocol::views::MAX_QUERY_CHARS {
                return Err(bad(&format!(
                    "query is at most {} characters",
                    protocol::views::MAX_QUERY_CHARS
                )));
            }
            Ok(OptionsTarget {
                bot: author,
                user: user.to_owned(),
                conversation: conv.to_owned(),
                callback: Value::Null,
                private_metadata: Value::Null,
                view: String::new(),
                hash: now,
                depth: 0,
                action: action_id.to_owned(),
                kind: element["type"].as_str().unwrap_or("select").to_owned(),
                message: Some(ts),
            })
        })
    }

    // ---- home views ----

    pub fn put_home(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        bot: &str,
        user: Option<&str>,
        content: Content,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            if actor != bot {
                manage(t.conn, ws, actor, admin, bot)?;
            } else {
                bot_row(t.conn, ws, bot)?;
            }
            if let Some(x) = user
                && ops::workspace_role(t.conn, ws, x)?.is_none()
            {
                return Err(nf("user"));
            }
            let (content, _) = normalize(Some(content), None, t.limits)?;
            let json = serde_json::to_string(&content)?;
            if json.len() > 64 * 1024 {
                return Err(StoreError::TooLarge("a home view is at most 64 KiB".into()));
            }
            t.conn.execute(
                "INSERT INTO bot_homes (bot, user, content_json, updated) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(bot, user) DO UPDATE SET content_json = ?3, updated = ?4",
                params![bot, user.unwrap_or(""), json, i(t.now)],
            )?;
            Ok(())
        })
    }

    pub fn get_home(&self, ws: &str, viewer: &str, bot: &str) -> Result<(Value, u64)> {
        self.read(|c| {
            ops::require_ws_member(c, ws, viewer)?;
            bot_row(c, ws, bot)?;
            let r: Option<(String, i64)> = c
                .query_row(
                    "SELECT content_json, updated FROM bot_homes WHERE bot = ?1 AND user IN (?2, '')
                     ORDER BY user DESC LIMIT 1",
                    [bot, viewer],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (j, up) = r.ok_or_else(|| nf("home view"))?;
            Ok((parse(&j), u(up)))
        })
    }

    pub fn home_action(
        &self,
        ws: &str,
        user: &str,
        bot: &str,
        action_id: &str,
        value: Option<&str>,
    ) -> Result<Committed<Invocation>> {
        self.write(|t| {
            if !valid_action_id(action_id) {
                return Err(nf("action"));
            }
            ops::require_ws_member(t.conn, ws, user)?;
            bot_row(t.conn, ws, bot)?;
            let j: Option<String> = t
                .conn
                .query_row(
                    "SELECT content_json FROM bot_homes WHERE bot = ?1 AND user IN (?2, '') ORDER BY user DESC LIMIT 1",
                    [bot, user],
                    |r| r.get(0),
                )
                .optional()?;
            let content = parse(&j.ok_or_else(|| nf("home view"))?);
            let element = content["blocks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|b| b["type"] == "actions")
                .flat_map(|b| b["elements"].as_array().cloned().unwrap_or_default())
                .find(|e| e["id"] == action_id)
                .ok_or_else(|| nf("action"))?;
            let (akind, avalue) = match element["type"].as_str() {
                Some("select") => {
                    let v = value.ok_or_else(|| bad("a select needs a value"))?;
                    if !element["options"].as_array().into_iter().flatten().any(|o| o["value"] == v) {
                        return Err(bad("value is not one of the options"));
                    }
                    ("select", v.to_owned())
                }
                _ => ("button", element["value"].as_str().unwrap_or_default().to_owned()),
            };
            let (resp, deadline) = new_handle(t, ws, bot, "interaction", user, "", 0, 0)?;
            let id = new_id("int_");
            let data = json!({
                "type": "interaction", "interaction": id, "kind": "home_action", "user": user,
                "action": { "id": action_id, "kind": akind, "value": avalue },
                "response": resp, "deadline": deadline,
            });
            Ok(Invocation { bot: bot.to_owned(), data, deadline, id })
        })
    }

    // ---- shortcuts ----

    #[allow(clippy::too_many_arguments)]
    pub fn register_shortcut(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        bot: Option<&str>,
        id: &str,
        kind: &str,
        name: &str,
        description: &str,
    ) -> Result<Committed<Value>> {
        self.write(|t| {
            let actor_bot = is_bot(t.conn, actor)?;
            let bot = match (actor_bot, bot) {
                (true, None) => actor,
                (true, Some(b)) if b == actor => actor,
                (true, Some(_)) => return Err(StoreError::Forbidden("a bot registers for itself".into())),
                (false, Some(b)) => {
                    manage(t.conn, ws, actor, admin, b)?;
                    b
                }
                (false, None) => return Err(bad("bot is required")),
            };
            bot_row(t.conn, ws, bot)?;
            if !valid_shortcut_id(id) {
                return Err(bad("id is 1 to 64 characters: a-z, 0-9, _ - ."));
            }
            if !matches!(kind, "global" | "message") {
                return Err(bad("kind is global or message"));
            }
            check_text(name, "name", 1, 40)?;
            check_text(description, "description", 0, 100)?;
            let n: i64 = t.conn.query_row("SELECT COUNT(*) FROM bot_shortcuts WHERE bot = ?1", [bot], |r| r.get(0))?;
            if n >= MAX_SHORTCUTS {
                return Err(StoreError::TooLarge(format!("at most {MAX_SHORTCUTS} shortcuts per bot")));
            }
            let dup: bool = t.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM bot_shortcuts WHERE bot = ?1 AND id = ?2)",
                [bot, id],
                |r| r.get(0),
            )?;
            if dup {
                return Err(StoreError::Conflict("a shortcut with that id exists".into()));
            }
            t.conn.execute(
                "INSERT INTO bot_shortcuts (workspace, bot, id, kind, name, description, created) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![ws, bot, id, kind, name.trim(), description.trim(), i(t.now)],
            )?;
            t.emit(ws, None, Audience::Workspace, "shortcuts_changed", json!({}))?;
            Ok(json!({ "bot": bot, "id": id, "kind": kind, "name": name.trim(), "description": description.trim() }))
        })
    }

    pub fn delete_shortcut(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        bot: &str,
        id: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            if actor != bot {
                manage(t.conn, ws, actor, admin, bot)?;
            }
            let n = t.conn.execute(
                "DELETE FROM bot_shortcuts WHERE workspace = ?1 AND bot = ?2 AND id = ?3",
                [ws, bot, id],
            )?;
            if n == 0 {
                return Err(nf("shortcut"));
            }
            t.emit(
                ws,
                None,
                Audience::Workspace,
                "shortcuts_changed",
                json!({}),
            )?;
            Ok(())
        })
    }

    pub fn list_shortcuts(&self, ws: &str, viewer: &str) -> Result<Vec<Value>> {
        self.read(|c| {
            ops::require_ws_member(c, ws, viewer)?;
            let mut st = c.prepare(
                "SELECT s.bot, s.id, s.kind, s.name, s.description FROM bot_shortcuts s
                 JOIN bots b ON b.id = s.bot AND b.deleted = 0
                 WHERE s.workspace = ?1 ORDER BY s.created, s.id",
            )?;
            let rows = st.query_map([ws], |r| {
                Ok(json!({
                    "bot": r.get::<_, String>(0)?, "id": r.get::<_, String>(1)?,
                    "kind": r.get::<_, String>(2)?, "name": r.get::<_, String>(3)?,
                    "description": r.get::<_, String>(4)?,
                }))
            })?;
            Ok(rows.collect::<std::result::Result<_, _>>()?)
        })
    }

    pub fn invoke_shortcut(
        &self,
        ws: &str,
        user: &str,
        bot: &str,
        id: &str,
        conv: Option<&str>,
        ts: Option<u64>,
    ) -> Result<Committed<Invocation>> {
        self.write(|t| {
            ops::require_ws_member(t.conn, ws, user)?;
            let kind: String = t
                .conn
                .query_row(
                    "SELECT s.kind FROM bot_shortcuts s JOIN bots b ON b.id = s.bot AND b.deleted = 0
                     WHERE s.workspace = ?1 AND s.bot = ?2 AND s.id = ?3",
                    [ws, bot, id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| nf("shortcut"))?;
            if let Some(c) = conv {
                ops::require_read(t.conn, ws, user, c)?;
            }
            let mut message = Value::Null;
            if kind == "message" {
                let (Some(c), Some(ts)) = (conv, ts) else {
                    return Err(bad("a message shortcut needs conversation and message_ts"));
                };
                let m = ops::get_message(t.conn, ws, user, c, ts)?;
                message = if ops::is_conv_member(t.conn, c, bot)? {
                    json!({ "ts": m.ts, "text": m.text, "author": m.author, "thread_root": m.thread_root })
                } else {
                    json!({ "ts": m.ts })
                };
            }
            let (resp, deadline) = new_handle(t, ws, bot, "interaction", user, conv.unwrap_or(""), 0, 0)?;
            let iid = new_id("int_");
            let data = json!({
                "type": "interaction", "interaction": iid, "kind": "shortcut", "shortcut": id,
                "user": user, "conversation": conv, "message": message,
                "response": resp, "deadline": deadline,
            });
            Ok(Invocation { bot: bot.to_owned(), data, deadline, id: iid })
        })
    }
}

// ---------------------------------------------------------------- helpers

const RUN_COLS: &str =
    "id, workflow, version, status, trigger_json, depth, steps_json, started, finished";

fn run_json(r: &crate::db::Row) -> Value {
    let g = |k: usize| r.get::<_, String>(k).unwrap_or_default();
    json!({
        "id": g(0), "workflow": g(1), "version": u(r.get(2).unwrap_or(0)), "status": g(3),
        "trigger": parse(&g(4)), "depth": u(r.get(5).unwrap_or(0)), "steps": parse(&g(6)),
        "started": u(r.get(7).unwrap_or(0)), "finished": r.get::<_, Option<i64>>(8).ok().flatten().map(u),
    })
}

fn manual_allows(trigger: &Value, conv: &str) -> bool {
    match trigger["conversations"].as_array() {
        Some(list) if !list.is_empty() => list.iter().any(|c| c == conv),
        _ => true,
    }
}

fn valid_shortcut_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.')
        })
}

/// Ends a run that sleeps on a form.
fn end_waiting_run(
    t: &mut Tx,
    run: &str,
    status: &str,
    error: Option<&str>,
    detail: Option<&str>,
) -> Result<()> {
    let r: Option<(String, String)> = t
        .conn
        .query_row(
            "SELECT workflow, steps_json FROM workflow_runs WHERE id = ?1 AND status = 'waiting'",
            [run],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((wf, steps)) = r else { return Ok(()) };
    let mut steps = parse(&steps).as_array().cloned().unwrap_or_default();
    if let Some(l) = steps.last_mut() {
        l["status"] = json!(if error.is_some() { "failed" } else { "skipped" });
        if let Some(e) = error {
            l["error"] = json!(e);
        }
        if let Some(d) = detail {
            l["detail"] = json!(d);
        }
    }
    finish_run(t, run, &wf, status, &Value::Array(steps))
}

/// A view found for a bot.
struct ViewRow {
    form_hash: String,
    user: String,
    conversation: String,
    state: String,
    meta: Value,
    view: ViewMeta,
}

/// The live view `view` of `bot`, or the one `handle` answers a submission
/// of; with a handle, the answer is used up and the handle's person must be
/// the view's person.
fn resolve_view(
    t: &mut Tx,
    ws: &str,
    bot: &str,
    view: Option<&str>,
    handle: Option<&str>,
) -> Result<ViewRow> {
    let h = match handle {
        Some(x) => {
            let h = load_handle(t.conn, ws, bot, x)?;
            if h.expires <= t.now || h.uses_left <= 0 {
                return Err(StoreError::Gone("response handle".into()));
            }
            Some(h)
        }
        None => None,
    };
    type Raw = (
        String,
        String,
        String,
        String,
        i64,
        String,
        String,
        i64,
        String,
        String,
    );
    const COLS: &str =
        "hash, user, conversation, state, expires, meta_json, view_id, depth, view_hash, stack_id";
    let raw: Option<Raw> = match (view, &h) {
        (Some(v), _) if !v.is_empty() => t.conn.query_row(
            &format!("SELECT {COLS} FROM forms WHERE view_id = ?1 AND workspace = ?2 AND target = ?3
                      AND kind = 'modal' AND state IN ('open','submitted')"),
            params![v, ws, bot],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?)),
        ).optional()?,
        (_, Some(h)) => t.conn.query_row(
            &format!("SELECT {COLS} FROM forms WHERE workspace = ?1 AND target = ?2 AND kind = 'modal'
                      AND json_extract(meta_json, '$.response_hash') = ?3 AND state = 'submitted'"),
            params![ws, bot, h.hash],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?)),
        ).optional()?,
        _ => return Err(bad("name the view")),
    };
    let (form_hash, user, conversation, state, expires, meta, vid, depth, vhash, stack) =
        raw.ok_or_else(|| nf("view"))?;
    if h.as_ref().is_some_and(|h| h.user != user) {
        return Err(nf("view"));
    }
    if u(expires) <= t.now {
        return Err(StoreError::Gone("view".into()));
    }
    if let Some(h) = &h {
        t.conn.execute(
            "UPDATE response_handles SET uses_left = uses_left - 1 WHERE hash = ?1",
            [&h.hash],
        )?;
    }
    Ok(ViewRow {
        form_hash,
        user,
        conversation,
        state,
        meta: parse(&meta),
        view: ViewMeta {
            id: vid,
            stack,
            depth: u(depth),
            hash: vhash,
        },
    })
}

struct FormRow {
    kind: String,
    target: String,
    conversation: String,
    fields: Value,
    meta: Value,
    view: ViewMeta,
}

/// The highest depth among the views of a stack that are still in play.
fn stack_top(conn: &Connection, stack: &str, now: u64) -> Result<u64> {
    if stack.is_empty() {
        return Ok(0);
    }
    let n: i64 = conn.query_row(
        "SELECT COALESCE(MAX(depth), 0) FROM forms
         WHERE stack_id = ?1 AND state IN ('open','submitted') AND expires > ?2",
        params![stack, i(now)],
        |r| r.get(0),
    )?;
    Ok(u(n))
}

/// The open form of `handle` for `user`: `not_found` for anyone else,
/// `gone` once used or expired.
fn load_form(conn: &Connection, ws: &str, user: &str, handle: &str, now: u64) -> Result<FormRow> {
    let r: Option<(String, String, String, String, String, String, i64)> = conn
        .query_row(
            "SELECT user, kind, target, conversation, fields_json, state, expires FROM forms
             WHERE hash = ?1 AND workspace = ?2",
            [&sha256_hex(handle), ws],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .optional()?;
    let Some((owner, kind, target, conversation, fields, state, expires)) = r else {
        return Err(nf("form"));
    };
    if owner != user {
        return Err(nf("form"));
    }
    if state != "open" || u(expires) <= now {
        return Err(StoreError::Gone("form".into()));
    }
    let (meta, vid, stack, depth, vhash): (String, String, String, i64, String) = conn.query_row(
        "SELECT meta_json, view_id, stack_id, depth, view_hash FROM forms WHERE hash = ?1",
        [&sha256_hex(handle)],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    Ok(FormRow {
        kind,
        target,
        conversation,
        fields: parse(&fields),
        meta: parse(&meta),
        view: ViewMeta {
            id: vid,
            stack,
            depth: u(depth),
            hash: vhash,
        },
    })
}

#[allow(clippy::too_many_arguments)]
fn new_form(
    t: &mut Tx,
    ws: &str,
    user: &str,
    kind: &str,
    target: &str,
    conv: &str,
    title: &str,
    fields: &Value,
    label: &str,
    meta: &Value,
    ttl: u64,
    view: Option<&ViewMeta>,
) -> Result<OpenedForm> {
    // Forms that ended long ago are forgotten.
    t.conn.execute(
        "DELETE FROM forms WHERE expires < ?1",
        [i(t.now.saturating_sub(HOUR_US * 24))],
    )?;
    let handle = format!(
        "{}{}",
        if kind == "workflow" { "wfm_" } else { "mdl_" },
        random_token(24)
    );
    let expires = t.now + ttl;
    t.conn.execute(
        "INSERT INTO forms (hash, workspace, user, kind, target, conversation, title, fields_json, submit_label, meta_json, expires, created, view_id, stack_id, depth, view_hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            sha256_hex(&handle), ws, user, kind, target, conv, title, fields.to_string(), label,
            meta.to_string(), i(expires), i(t.now),
            view.map_or("", |v| v.id.as_str()), view.map_or("", |v| v.stack.as_str()),
            view.map_or(1, |v| i(v.depth)), view.map_or("", |v| v.hash.as_str())
        ],
    )?;
    Ok(OpenedForm {
        handle,
        expires,
        user: user.to_owned(),
        view: view.map(|v| v.id.clone()).unwrap_or_default(),
        hash: view.map(|v| v.hash.clone()).unwrap_or_default(),
        depth: view.map_or(0, |v| v.depth),
    })
}

/// Puts the blocks of a view (kept in its metadata) into its event.
fn with_blocks(event: &mut Value, meta: &Value) {
    if let Some(b) = meta.get("blocks").filter(|b| !b.is_null()) {
        event["blocks"] = b.clone();
    }
}

/// The control `id` of a view: in an `actions` block or as the accessory of
/// a section.
fn view_element(meta: &Value, id: &str) -> Option<Value> {
    meta["blocks"]
        .as_array()?
        .iter()
        .flat_map(|b| match b["type"].as_str() {
            Some("actions") => b["elements"].as_array().cloned().unwrap_or_default(),
            Some("section") if b["accessory"]["id"].is_string() => vec![b["accessory"].clone()],
            _ => vec![],
        })
        .find(|e| e["id"] == id)
}

/// Where an options query goes and what it carries.
#[derive(Clone, Debug)]
pub struct OptionsTarget {
    pub bot: String,
    pub user: String,
    pub conversation: String,
    pub callback: Value,
    pub private_metadata: Value,
    pub view: String,
    pub hash: String,
    pub depth: u64,
    pub action: String,
    pub kind: String,
    /// The message whose control asks (instead of a view).
    pub message: Option<u64>,
}

/// Title, fields, submit label and the metadata of a modal description.
fn validate_modal(m: &Value) -> Result<(String, Value, String, Value)> {
    let o = m
        .as_object()
        .ok_or_else(|| bad("modal must be an object"))?;
    if let Some(k) = o.keys().find(|k| {
        !matches!(
            k.as_str(),
            "title" | "fields" | "submit_label" | "callback" | "private_metadata" | "blocks"
        )
    }) {
        return Err(bad(&format!("modal: unknown field `{k}`")));
    }
    let text = |k: &str, min: usize, max: usize| -> Result<String> {
        match o.get(k) {
            None | Some(Value::Null) if min == 0 => Ok(String::new()),
            Some(Value::String(s)) if (min..=max).contains(&s.chars().count()) => Ok(s.clone()),
            _ => Err(bad(&format!("modal.{k} is {min} to {max} characters"))),
        }
    };
    let title = text("title", 1, 80)?;
    let label = text("submit_label", 0, 25)?;
    let callback = text("callback", 0, 100)?;
    let pm = text("private_metadata", 0, 2000)?;
    let mut fields = o.get("fields").cloned().unwrap_or(Value::Null);
    let blocks = o.get("blocks").filter(|b| !b.is_null()).cloned();
    if let Some(b) = &blocks {
        super::app_blocks::validate_view_blocks(b)?;
    }
    // A view of blocks alone needs no fields.
    let blocks = blocks.filter(|b| b.as_array().is_some_and(|a| !a.is_empty()));
    if blocks.is_some() && (fields.is_null() || fields.as_array().is_some_and(Vec::is_empty)) {
        fields = json!([]);
    } else {
        def::validate_fields(&fields, "modal.fields").map_err(wf_err)?;
    }
    let mut meta = json!({ "callback": callback, "private_metadata": pm });
    if let Some(b) = blocks {
        meta["blocks"] = b;
    }
    Ok((title, fields, label, meta))
}

/// A trigger event row: the workflows it starts.
/// A row of a list was created, changed or deleted: starts the workflows that
/// watch the list, except the one whose own run made the change.
fn list_row_trigger(t: &mut Tx, r: &EventRow) -> Result<()> {
    let ws = r.workspace.as_str();
    let list = r.payload["list"].as_str().unwrap_or_default();
    let by = r.payload["by"].as_str().unwrap_or_default().to_owned();
    let own = r.payload["wf"].as_str();
    let automated = own.is_some() || is_bot(t.conn, &by)?;
    let depth = r.payload["wf_depth"]
        .as_u64()
        .map_or(u64::from(automated), |d| d + 1);
    let list_rows: Vec<WorkflowRow> = {
        let mut st = t.conn.prepare(&format!(
            "SELECT {WF_COLS} FROM workflows WHERE workspace = ?1 AND state = 'published'
               AND trigger_kind = 'list_row_changed' AND trigger_conv = ?2"
        ))?;
        st.query_map([ws, list], wf_of)?
            .collect::<std::result::Result<_, _>>()?
    };
    for w in list_rows {
        if Some(w.id.as_str()) == own || (automated && !w.allow_automated) {
            continue;
        }
        if !owner_active(t.conn, ws, &w.owner)?
            || super::lists::require_read(t.conn, ws, &w.owner, list).is_err()
        {
            continue;
        }
        let mut vars = base_vars(t.conn, "list_row_changed", Some(&by), None)?;
        vars.insert("trigger.list".into(), json!(list));
        vars.insert("trigger.row".into(), r.payload["row"].clone());
        vars.insert("trigger.change".into(), r.payload["change"].clone());
        start_run(t, &w, &by, vars, depth)?;
    }
    Ok(())
}

fn trigger_row(t: &mut Tx, r: &EventRow) -> Result<()> {
    if r.kind == "list_row_changed" {
        return list_row_trigger(t, r);
    }
    let ws = r.workspace.as_str();
    let Some(conv) = r.conversation.as_deref() else {
        return Ok(());
    };
    let (kind, user, text, emoji, depth): (&str, String, String, String, u64) = match r
        .kind
        .as_str()
    {
        "message_posted" => {
            let m: Option<(Option<String>, String, String)> = t
                .conn
                .query_row(
                    "SELECT author, kind, text FROM messages WHERE conversation = ?1 AND ts = ?2 AND deleted = 0",
                    params![conv, i(r.payload["ts"].as_u64().unwrap_or(0))],
                    |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?)),
                )
                .optional()?;
            let Some((author, mkind, text)) = m else {
                return Ok(());
            };
            if mkind == "system" {
                return Ok(());
            }
            let automated = mkind != "user"
                || author
                    .as_deref()
                    .map(|a| is_bot(t.conn, a))
                    .transpose()?
                    .unwrap_or(false);
            let depth = match author.as_deref() {
                Some(a) if is_wf_bot(t.conn, a)? => {
                    let d: Option<i64> = t
                        .conn
                        .query_row(
                            "SELECT depth FROM workflow_posts WHERE conversation = ?1 AND ts = ?2",
                            params![conv, i(r.payload["ts"].as_u64().unwrap_or(0))],
                            |x| x.get(0),
                        )
                        .optional()?;
                    d.map_or(1, |d| u(d) + 1)
                }
                _ if automated => 1,
                _ => 0,
            };
            return fire_matching(
                t,
                ws,
                conv,
                "message_posted",
                author.as_deref(),
                &text,
                "",
                depth,
                automated,
                r.payload["ts"].as_u64().unwrap_or(0),
            );
        }
        "reaction_changed" if r.payload["added"] == true => {
            let who = r.payload["user"].as_str().unwrap_or_default().to_owned();
            let automated = is_bot(t.conn, &who)?;
            return fire_matching(
                t,
                ws,
                conv,
                "reaction_added",
                Some(&who),
                "",
                r.payload["emoji"].as_str().unwrap_or_default(),
                // A reaction a workflow step added continues that chain.
                r.payload["wf_depth"]
                    .as_u64()
                    .map_or(u64::from(automated), |d| d + 1),
                automated,
                r.payload["ts"].as_u64().unwrap_or(0),
            );
        }
        "conversation_updated" if r.payload["created"] == true => {
            // Only public channels are announced to workflows.
            let row: Option<(String, Option<String>)> = t
                .conn
                .query_row(
                    "SELECT kind, name FROM conversations WHERE id = ?1 AND workspace = ?2",
                    params![conv, ws],
                    |x| Ok((x.get(0)?, x.get(1)?)),
                )
                .optional()?;
            let Some((kind, name)) = row else {
                return Ok(());
            };
            if kind != "channel" {
                return Ok(());
            }
            let who = r.payload["creator"].as_str().unwrap_or_default().to_owned();
            let automated = is_bot(t.conn, &who)?;
            let depth = r.payload["wf_depth"]
                .as_u64()
                .map_or(u64::from(automated), |d| d + 1);
            // The channel name travels in `text` for this trigger.
            return fire_matching(
                t,
                ws,
                conv,
                "channel_created",
                Some(&who),
                &name.unwrap_or_default(),
                "",
                depth,
                automated,
                0,
            );
        }
        "member_joined" => {
            let who = r.payload["user"].as_str().unwrap_or_default().to_owned();
            if is_bot(t.conn, &who)? {
                return Ok(());
            }
            // Added by a workflow step: the chain goes on one level deeper.
            let depth = r.payload["wf_depth"].as_u64().map_or(0, |d| d + 1);
            ("member_joined", who, String::new(), String::new(), depth)
        }
        _ => return Ok(()),
    };
    fire_matching(
        t,
        ws,
        conv,
        kind,
        Some(&user),
        &text,
        &emoji,
        depth,
        false,
        0,
    )
}

#[allow(clippy::too_many_arguments)]
fn fire_matching(
    t: &mut Tx,
    ws: &str,
    conv: &str,
    kind: &str,
    user: Option<&str>,
    text: &str,
    emoji: &str,
    depth: u64,
    automated: bool,
    msg_ts: u64,
) -> Result<()> {
    // A workspace-wide trigger has no conversation of its own.
    let key = if kind == "channel_created" { "" } else { conv };
    let list: Vec<WorkflowRow> = {
        let mut st = t.conn.prepare(&format!(
            "SELECT {WF_COLS} FROM workflows WHERE workspace = ?1 AND state = 'published'
               AND trigger_kind = ?2 AND trigger_conv = ?3"
        ))?;
        st.query_map([ws, kind, key], wf_of)?
            .collect::<std::result::Result<_, _>>()?
    };
    let lc = text.to_lowercase();
    for w in list {
        if automated && !w.allow_automated {
            continue;
        }
        match kind {
            "message_posted" => {
                let phrase = w.trigger["phrase"]
                    .as_str()
                    .unwrap_or_default()
                    .to_lowercase();
                if !contains_phrase(&lc, &phrase) {
                    continue;
                }
            }
            "reaction_added" => {
                if let Some(e) = w.trigger["emoji"].as_str()
                    && e != emoji
                {
                    continue;
                }
            }
            _ => {}
        }
        if !owner_active(t.conn, ws, &w.owner)? {
            continue;
        }
        if kind == "channel_created" {
            // Not every owner sees every channel; this one is simply skipped.
            if ops::require_read(t.conn, ws, &w.owner, conv).is_err() {
                continue;
            }
        } else if ops::require_read(t.conn, ws, &w.owner, conv).is_err() {
            // The owner lost the conversation: no run, and the workflow stops.
            t.conn.execute(
                "UPDATE workflows SET state = 'draft', reason = 'owner_lost_access', updated = ?2 WHERE id = ?1",
                params![w.id, i(t.now)],
            )?;
            let w2 = wf_row(t.conn, ws, &w.id)?;
            changed(t, ws, &w2)?;
            continue;
        }
        let mut vars = base_vars(t.conn, kind, user, Some(conv))?;
        if kind == "message_posted" {
            vars.insert("trigger.message".into(), json!(def::cap(text)));
        }
        if kind == "reaction_added" {
            vars.insert("trigger.emoji".into(), json!(emoji));
        }
        if kind == "channel_created" {
            vars.insert("trigger.channel_name".into(), json!(def::cap(text)));
        }
        if msg_ts > 0 {
            vars.insert("trigger.message_ts".into(), json!(msg_ts.to_string()));
        }
        start_run(t, &w, user.unwrap_or(""), vars, depth)?;
    }
    Ok(())
}

/// Called when a bot is removed: its shortcuts, home views and open modals go.
pub(crate) fn on_bot_removed(t: &mut Tx, ws: &str, bot: &str) -> Result<()> {
    wf_apps::on_bot_removed(t, ws, bot)?;
    let n = t
        .conn
        .execute("DELETE FROM bot_shortcuts WHERE bot = ?1", [bot])?;
    t.conn
        .execute("DELETE FROM bot_homes WHERE bot = ?1", [bot])?;
    t.conn.execute(
        "DELETE FROM forms WHERE kind = 'modal' AND target = ?1",
        [bot],
    )?;
    if n > 0 {
        t.emit(
            ws,
            None,
            Audience::Workspace,
            "shortcuts_changed",
            json!({}),
        )?;
    }
    Ok(())
}

/// Called when `owner` is deactivated or removed (from `ws`, or everywhere):
/// their workflows become inactive and their waiting runs fail.
pub(crate) fn retire_workflows_of(t: &mut Tx, ws: Option<&str>, owner: &str) -> Result<()> {
    let list: Vec<WorkflowRow> = {
        let mut st = t.conn.prepare(&format!(
            "SELECT {WF_COLS} FROM workflows WHERE owner = ?1 AND state <> 'inactive' AND (?2 IS NULL OR workspace = ?2)"
        ))?;
        st.query_map(params![owner, ws], wf_of)?
            .collect::<std::result::Result<_, _>>()?
    };
    for w in list {
        t.conn.execute(
            "UPDATE workflows SET state = 'inactive', reason = 'owner_deactivated', updated = ?2 WHERE id = ?1",
            params![w.id, i(t.now)],
        )?;
        jobs::disarm(t.conn, &schedule_key(&w.id))?;
        wf_apps::close_workflow_waits(t.conn, &w.id, false)?;
        t.conn.execute(
            "UPDATE forms SET state = 'cancelled' WHERE kind = 'workflow' AND state = 'open'
               AND target IN (SELECT id FROM workflow_runs WHERE workflow = ?1)",
            [&w.id],
        )?;
        t.conn.execute(
            "UPDATE workflow_runs SET status = 'failed', finished = ?2
             WHERE workflow = ?1 AND status IN ('queued','running','waiting')",
            params![w.id, i(t.now)],
        )?;
        let w2 = wf_row(t.conn, &w.workspace, &w.id)?;
        changed(t, &w.workspace, &w2)?;
    }
    Ok(())
}
