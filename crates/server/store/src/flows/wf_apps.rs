//! Steps supplied by apps and the waits of runs (protocol 9.11a): a run that
//! reaches an app step, or a `send_message` step with buttons, sleeps in the
//! database. It holds one `workflow_waits` row and one job due at the
//! timeout, and no thread or timer.

use super::*;

/// How long a run waits for an app to answer its step.
pub const STEP_TIMEOUT_US: u64 = 15 * 60 * 1_000_000;
/// How long a run waits for a button to be clicked.
pub const BUTTON_TIMEOUT_US: u64 = 7 * 24 * 3_600 * 1_000_000;
/// Steps one bot supplies.
pub const MAX_BOT_STEPS: i64 = 50;
/// Inputs, and outputs, of one step.
pub const MAX_FIELDS: usize = def::MAX_APP_FIELDS;
const FIELD_TYPES: &[&str] = &["text", "user", "channel", "number", "boolean"];

/// How an app answers a waiting step.
pub enum Answer<'a> {
    Complete(&'a Value),
    Fail(Option<&'a str>),
}

/// What a click on a button of a message came to.
pub enum ButtonClick {
    /// The message is not a workflow's: the bot of the message answers it.
    NotWorkflow,
    /// The click continued this run.
    Continued(String),
}

fn fields(v: &Value, what: &str) -> Result<Value> {
    let list = v
        .as_array()
        .ok_or_else(|| bad(&format!("{what} is a list")))?;
    if list.len() > MAX_FIELDS {
        return Err(bad(&format!("at most {MAX_FIELDS} {what}")));
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut out = vec![];
    for f in list {
        let name = f["name"].as_str().unwrap_or_default();
        let ty = f["type"].as_str().unwrap_or_default();
        if !def::valid_name(name) || !seen.insert(name.to_owned()) {
            return Err(bad(&format!(
                "{what} have distinct names of a-z, 0-9 and _"
            )));
        }
        if !FIELD_TYPES.contains(&ty) {
            return Err(bad("a type is text, user, channel, number or boolean"));
        }
        let mut o = json!({ "name": name, "type": ty });
        if let Some(d) = f["description"].as_str() {
            check_text(d, "description", 0, 200)?;
            o["description"] = json!(d);
        }
        if f["required"].as_bool() == Some(true) {
            o["required"] = json!(true);
        }
        out.push(o);
    }
    Ok(Value::Array(out))
}

fn step_json(r: &crate::db::Row) -> rusqlite::Result<Value> {
    let g = |k: usize| r.get::<_, String>(k).unwrap_or_default();
    Ok(json!({
        "bot": g(0), "name": g(1), "description": g(2),
        "inputs": parse(&g(3)), "outputs": parse(&g(4)), "created": u(r.get(5).unwrap_or(0)),
    }))
}

const STEP_COLS: &str = "bot, name, description, inputs_json, outputs_json, created";

/// The registered step `(inputs, outputs)` of `bot` in `ws`.
pub(crate) fn step_def(
    conn: &Connection,
    ws: &str,
    bot: &str,
    name: &str,
) -> Result<Option<(Value, Value)>> {
    Ok(conn
        .query_row(
            "SELECT inputs_json, outputs_json FROM workflow_app_steps WHERE workspace = ?1 AND bot = ?2 AND name = ?3",
            [ws, bot, name],
            |r| Ok((parse(&r.get::<_, String>(0)?), parse(&r.get::<_, String>(1)?))),
        )
        .optional()?)
}

/// Every app step a definition uses is registered here, and its inputs are
/// the ones the step takes (the required ones given, no others).
pub(crate) fn check_steps(conn: &Connection, ws: &str, steps: &Value) -> Result<()> {
    let mut used = vec![];
    def::app_steps(steps.as_array().map_or(&[][..], Vec::as_slice), &mut used);
    for (bot, name, inputs) in used {
        let Some((ins, _)) = step_def(conn, ws, &bot, &name)? else {
            return Err(bad("an app step is not registered in this workspace"));
        };
        let given = inputs.as_object().cloned().unwrap_or_default();
        let known: Vec<&str> = ins
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|f| f["name"].as_str())
            .collect();
        if given.keys().any(|k| !known.contains(&k.as_str())) {
            return Err(bad("an app step is given an input it does not take"));
        }
        let missing = ins.as_array().into_iter().flatten().any(|f| {
            f["required"] == true && !given.contains_key(f["name"].as_str().unwrap_or_default())
        });
        if missing {
            return Err(bad("an app step lacks a required input"));
        }
    }
    Ok(())
}

/// Coerces a value to `ty`: text and number are bare values, `user` a member
/// and `channel` a conversation the person can read.
fn coerce(conn: &Connection, ws: &str, who: &str, ty: &str, v: &Value) -> Option<Value> {
    match ty {
        "text" => {
            let s = match v {
                Value::String(s) => s.clone(),
                _ => return None,
            };
            (s.chars().count() <= def::MAX_VALUE_CHARS).then(|| json!(s))
        }
        "number" => {
            let n = match v {
                Value::Number(n) => n.as_f64()?,
                Value::String(s) => s.trim().parse::<f64>().ok()?,
                _ => return None,
            };
            if !n.is_finite() {
                return None;
            }
            Some(if n.fract() == 0.0 && n.abs() < 9e15 {
                json!(n as i64)
            } else {
                json!(n)
            })
        }
        "boolean" => match v {
            Value::Bool(b) => Some(json!(b)),
            Value::String(s) if s == "true" || s == "false" => Some(json!(s == "true")),
            _ => None,
        },
        "user" => {
            let id = v.as_str()?;
            ops::workspace_role(conn, ws, id).ok()?.map(|_| json!(id))
        }
        "channel" => {
            let id = v.as_str()?;
            ops::require_read(conn, ws, who, id).ok().map(|_| json!(id))
        }
        _ => None,
    }
}

impl SqliteStorage {
    /// Registers (or replaces) a step; the flag says it is new.
    #[allow(clippy::too_many_arguments)]
    pub fn register_app_step(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        bot: Option<&str>,
        name: &str,
        description: &str,
        inputs: &Value,
        outputs: &Value,
    ) -> Result<Committed<(Value, bool)>> {
        self.write(|t| {
            let role = ops::require_ws_member(t.conn, ws, actor)?;
            let bot_id = if is_bot(t.conn, actor)? {
                if bot.is_some_and(|b| b != actor) {
                    return Err(StoreError::Forbidden("a bot registers its own steps".into()));
                }
                bot_row(t.conn, ws, actor)?;
                actor.to_owned()
            } else {
                let b = bot.ok_or_else(|| bad("name the bot the step belongs to"))?;
                let row = bot_row(t.conn, ws, b).map_err(|_| bad("no such bot"))?;
                if row.owner != actor && !administers(&role, admin) {
                    return Err(StoreError::Forbidden("you do not manage that bot".into()));
                }
                b.to_owned()
            };
            if !def::valid_name(name) {
                return Err(bad("name is 1 to 40 characters: a-z, 0-9, _"));
            }
            check_text(description, "description", 0, 200)?;
            let (ins, outs) = (fields(inputs, "inputs")?, fields(outputs, "outputs")?);
            let exists = step_def(t.conn, ws, &bot_id, name)?.is_some();
            if !exists {
                let n: i64 = t.conn.query_row(
                    "SELECT COUNT(*) FROM workflow_app_steps WHERE bot = ?1",
                    [&bot_id],
                    |r| r.get(0),
                )?;
                if n >= MAX_BOT_STEPS {
                    return Err(StoreError::TooLarge(format!("a bot supplies at most {MAX_BOT_STEPS} steps")));
                }
            }
            t.conn.execute(
                "DELETE FROM workflow_app_steps WHERE workspace = ?1 AND bot = ?2 AND name = ?3",
                [ws, &bot_id, name],
            )?;
            t.conn.execute(
                "INSERT INTO workflow_app_steps (workspace, bot, name, description, inputs_json, outputs_json, created)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![ws, bot_id, name, description.trim(), ins.to_string(), outs.to_string(), i(t.now)],
            )?;
            let v = t.conn.query_row(
                &format!("SELECT {STEP_COLS} FROM workflow_app_steps WHERE workspace = ?1 AND bot = ?2 AND name = ?3"),
                [ws, &bot_id, name],
                step_json,
            )?;
            Ok((v, !exists))
        })
    }

    pub fn list_app_steps(&self, ws: &str, actor: &str) -> Result<Vec<Value>> {
        self.read(|c| {
            ops::require_ws_member(c, ws, actor)?;
            let mut st = c.prepare(&format!(
                "SELECT {STEP_COLS} FROM workflow_app_steps WHERE workspace = ?1 ORDER BY bot, name"
            ))?;
            Ok(st
                .query_map([ws], step_json)?
                .collect::<std::result::Result<_, _>>()?)
        })
    }

    /// The bot itself, or whoever manages it. Workflows that use the step
    /// stay as they are; their runs fail at the step.
    pub fn delete_app_step(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        bot: &str,
        name: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            let role = ops::require_ws_member(t.conn, ws, actor)?;
            if actor != bot {
                let row = bot_row(t.conn, ws, bot)?;
                if row.owner != actor && !administers(&role, admin) {
                    return Err(StoreError::Forbidden("you do not manage that bot".into()));
                }
            }
            let n = t.conn.execute(
                "DELETE FROM workflow_app_steps WHERE workspace = ?1 AND bot = ?2 AND name = ?3",
                [ws, bot, name],
            )?;
            if n == 0 {
                return Err(nf("step"));
            }
            Ok(())
        })
    }

    /// The typed inputs of a step for a run: `given` are the rendered values.
    pub fn app_step_inputs(
        &self,
        ws: &str,
        owner: &str,
        bot: &str,
        name: &str,
        given: &Map<String, Value>,
    ) -> Result<Option<Value>> {
        self.read(|c| {
            let Some((ins, _)) = step_def(c, ws, bot, name)? else {
                return Err(nf("step"));
            };
            let mut out = Map::new();
            for f in ins.as_array().into_iter().flatten() {
                let n = f["name"].as_str().unwrap_or_default();
                match given.get(n) {
                    Some(v) if !(v.as_str() == Some("") && f["required"] != true) => {
                        match coerce(c, ws, owner, f["type"].as_str().unwrap_or_default(), v) {
                            Some(x) => {
                                out.insert(n.to_owned(), x);
                            }
                            None => return Ok(None),
                        }
                    }
                    _ if f["required"] == true => return Ok(None),
                    _ => {}
                }
            }
            Ok(Some(Value::Object(out)))
        })
    }

    /// An app answers its waiting step. `Ok` once; any other answer is 409.
    pub fn answer_app_step(
        &self,
        ws: &str,
        actor: &str,
        run: &str,
        index: u64,
        answer: Answer<'_>,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            ops::require_ws_member(t.conn, ws, actor)?;
            if !is_bot(t.conn, actor)? {
                return Err(StoreError::Forbidden("only the app of the step answers it".into()));
            }
            let known: bool = t.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM workflow_runs WHERE id = ?1 AND workspace = ?2)",
                [run, ws],
                |r| r.get(0),
            )?;
            if !known {
                return Err(nf("run"));
            }
            let w: Option<(String, Option<String>, String, String, String)> = t
                .conn
                .query_row(
                    "SELECT id, bot, state, actions_json, ?3 FROM workflow_waits
                     WHERE run = ?1 AND step_index = ?2 AND kind = 'app' ORDER BY created DESC, id DESC LIMIT 1",
                    params![run, i(index), ws],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            let Some((wid, bot, state, spec, _)) = w else {
                return Err(StoreError::Conflict("no step of that run waits for an app".into()));
            };
            if bot.as_deref() != Some(actor) || state != "waiting" {
                return Err(StoreError::Conflict("the step is not waiting for you".into()));
            }
            let spec = parse(&spec);
            // What the app names is checked with the rights of the run's owner.
            let owner: String = t.conn.query_row(
                "SELECT w.owner FROM workflow_runs r JOIN workflows w ON w.id = r.workflow WHERE r.id = ?1",
                [run],
                |r| r.get(0),
            )?;
            let mut vars_add = Map::new();
            let mut detail: Option<String> = None;
            match answer {
                Answer::Complete(outputs) => {
                    let (_, outs) = step_def(t.conn, ws, actor, spec["step"].as_str().unwrap_or_default())?
                        .ok_or_else(|| StoreError::Conflict("the step is no longer registered".into()))?;
                    let given = outputs
                        .as_object()
                        .ok_or_else(|| bad("outputs is an object"))?;
                    let prefix = spec["prefix"].as_str().unwrap_or_default();
                    for (k, v) in given {
                        let f = outs
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find(|f| f["name"] == k.as_str())
                            .ok_or_else(|| bad("an output the step does not declare"))?;
                        let ty = f["type"].as_str().unwrap_or_default();
                        // Strings only for text; the others by their own type.
                        let ok = match ty {
                            "text" | "user" | "channel" => v.is_string(),
                            "number" => v.is_number(),
                            "boolean" => v.is_boolean(),
                            _ => false,
                        };
                        let c = if ok { coerce_output(t.conn, ws, &owner, ty, v) } else { None };
                        let c = c.ok_or_else(|| bad("an output does not fit its type"))?;
                        vars_add.insert(format!("{prefix}.{k}"), c);
                    }
                }
                Answer::Fail(e) => {
                    if let Some(e) = e {
                        check_text(e, "error", 0, 200)?;
                        detail = Some(e.to_owned());
                    }
                }
            }
            t.conn
                .execute("UPDATE workflow_waits SET state = 'done' WHERE id = ?1", [&wid])?;
            jobs::disarm(t.conn, &wait_key(&wid))?;
            match answer {
                Answer::Complete(_) => resume_run(t, run, &vars_add)?,
                Answer::Fail(_) => end_waiting_run(t, run, "failed", Some("app_failed"), detail.as_deref())?,
            }
            Ok(())
        })
    }

    /// The engine ends the wait of an app step itself (the app cannot be
    /// reached).
    pub fn fail_app_wait(
        &self,
        ws: &str,
        run: &str,
        index: u64,
        code: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            let w: Option<String> = t
                .conn
                .query_row(
                    "SELECT id FROM workflow_waits WHERE run = ?1 AND step_index = ?2 AND workspace = ?3
                       AND kind = 'app' AND state = 'waiting'",
                    params![run, i(index), ws],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(wid) = w else { return Ok(()) };
            t.conn
                .execute("UPDATE workflow_waits SET state = 'done' WHERE id = ?1", [&wid])?;
            jobs::disarm(t.conn, &wait_key(&wid))?;
            end_waiting_run(t, run, "failed", Some(code), None)
        })
    }

    /// The job due at the timeout of a wait.
    pub fn wait_expire(&self, wait: &str) -> Result<Committed<()>> {
        self.write(|t| {
            let w: Option<(String, String)> = t
                .conn
                .query_row(
                    "SELECT run, state FROM workflow_waits WHERE id = ?1",
                    [wait],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((run, state)) = w else { return Ok(()) };
            if state != "waiting" {
                return Ok(());
            }
            t.conn.execute(
                "UPDATE workflow_waits SET state = 'timeout' WHERE id = ?1",
                [wait],
            )?;
            end_waiting_run(t, &run, "failed", Some("timeout"), None)
        })
    }

    /// A click on a button of a message a workflow step sent. The first click
    /// continues the run; every other is a conflict.
    pub fn click_workflow_button(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: u64,
        action: &str,
    ) -> Result<Committed<ButtonClick>> {
        self.write(|t| {
            let w: Option<(String, String, String, String)> = t
                .conn
                .query_row(
                    "SELECT id, run, state, actions_json FROM workflow_waits
                     WHERE kind = 'buttons' AND conversation = ?1 AND ts = ?2 AND workspace = ?3",
                    params![conv, i(ts), ws],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((wid, run, state, spec)) = w else {
                return Ok(ButtonClick::NotWorkflow);
            };
            // Whoever can see the message may click.
            ops::require_read(t.conn, ws, user, conv)?;
            let spec = parse(&spec);
            // The value is the button's own (its stored `value`, else its id):
            // whatever the clicker sends is ignored.
            let (label, value) = spec["actions"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|a| a["id"] == action)
                .map(|a| {
                    (
                        a["label"].as_str().unwrap_or_default().to_owned(),
                        a["value"].as_str().unwrap_or(action).to_owned(),
                    )
                })
                .ok_or_else(|| nf("action"))?;
            if state != "waiting" {
                return Err(StoreError::Conflict(
                    "the question was answered or timed out".into(),
                ));
            }
            let n = t.conn.execute(
                "UPDATE workflow_waits SET state = 'done' WHERE id = ?1 AND state = 'waiting'",
                [&wid],
            )?;
            if n == 0 {
                return Err(StoreError::Conflict("the question was answered".into()));
            }
            jobs::disarm(t.conn, &wait_key(&wid))?;
            let mut add = Map::new();
            add.insert("button.action".into(), json!(action));
            add.insert("button.label".into(), json!(label));
            add.insert("button.value".into(), json!(value));
            add.insert("button.user".into(), json!(user));
            resume_run(t, &run, &add)?;
            Ok(ButtonClick::Continued(run))
        })
    }
}

/// An output an app gave, as a value of its type. A channel is one the run's
/// owner can read, a user one the owner can see and who is active.
fn coerce_output(conn: &Connection, ws: &str, owner: &str, ty: &str, v: &Value) -> Option<Value> {
    match ty {
        "channel" => coerce(conn, ws, owner, "channel", v),
        "user" => {
            let id = v.as_str()?;
            ops::pickable_person(conn, ws, owner, id).then(|| json!(id))
        }
        _ => coerce(conn, ws, owner, ty, v),
    }
}

pub(crate) fn wait_key(id: &str) -> String {
    format!("wfwait:{id}")
}

/// A waiting run goes on: the step that held it is done, `add` joins its
/// variables, and it is queued again.
fn resume_run(t: &mut Tx, run: &str, add: &Map<String, Value>) -> Result<()> {
    let r: Option<(String, String)> = t
        .conn
        .query_row(
            "SELECT vars_json, steps_json FROM workflow_runs WHERE id = ?1 AND status = 'waiting'",
            [run],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((vars, steps)) = r else {
        return Err(StoreError::Conflict("the run is not waiting".into()));
    };
    let mut vars = parse(&vars).as_object().cloned().unwrap_or_default();
    vars.extend(add.clone());
    let mut steps = parse(&steps).as_array().cloned().unwrap_or_default();
    if let Some(l) = steps.last_mut() {
        l["status"] = json!("ok");
    }
    t.conn.execute(
        "UPDATE workflow_runs SET status = 'queued', vars_json = ?2, steps_json = ?3 WHERE id = ?1",
        params![
            run,
            Value::Object(vars).to_string(),
            Value::Array(steps).to_string()
        ],
    )?;
    jobs::enqueue(t.conn, KIND_RUN, t.now, &json!({ "run": run }), None)?;
    t.arm_job();
    Ok(())
}

/// Waiting runs one workspace may hold; a new wait beyond it is refused and
/// the run fails. (One workflow holds at most `MAX_ACTIVE_RUNS` waiting runs.)
pub const MAX_WAITS_PER_WORKSPACE: i64 = 1000;

/// `Ok` when the workspace may open one more wait.
pub(crate) fn check_wait_room(conn: &Connection, ws: &str) -> Result<()> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM workflow_waits WHERE workspace = ?1 AND state = 'waiting'",
        [ws],
        |r| r.get(0),
    )?;
    if n >= MAX_WAITS_PER_WORKSPACE {
        return Err(StoreError::TooLarge(format!(
            "at most {MAX_WAITS_PER_WORKSPACE} runs wait at once in a workspace"
        )));
    }
    Ok(())
}

/// Writes a wait of `run` at step `index` and arms its timeout job.
pub(crate) fn insert_wait(t: &mut Tx, ws: &str, run: &str, index: usize, w: &Value) -> Result<()> {
    let id = new_id("wt_");
    let deadline = w["deadline"].as_u64().unwrap_or(t.now);
    t.conn.execute(
        "INSERT INTO workflow_waits (id, workspace, run, step_index, kind, bot, conversation, ts, actions_json, state, deadline, created)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'waiting', ?10, ?11)",
        params![
            id, ws, run, i(index as u64),
            w["kind"].as_str().unwrap_or("app"), w["bot"].as_str(), w["conversation"].as_str(),
            w["ts"].as_u64().map(i), w["spec"].to_string(), i(deadline), i(t.now)
        ],
    )?;
    jobs::arm(
        t.conn,
        KIND_RUN,
        deadline,
        &json!({ "run": run, "wait": id }),
        &wait_key(&id),
    )?;
    t.arm_job();
    Ok(())
}

/// Opens the wait a run saved with (`c.wait`), with its timeout job. A
/// workspace full of waits fails the run instead.
pub(crate) fn open_wait(t: &mut Tx, c: &RunCtx) -> Result<()> {
    let Some(w) = &c.wait else { return Ok(()) };
    if check_wait_room(t.conn, &c.workspace).is_err() {
        return end_waiting_run(t, &c.id, "failed", Some("too_many_waits"), None);
    }
    insert_wait(t, &c.workspace, &c.id, c.cursor.saturating_sub(1), w)
}

/// Ends the open waits of the runs `which` selects (`run = ?1` or the runs of
/// a workflow) and disarms their jobs.
fn close_waits(conn: &Connection, which: &str, arg: &str, delete: bool) -> Result<()> {
    let ids: Vec<String> = {
        let mut st = conn.prepare(&format!(
            "SELECT id FROM workflow_waits WHERE state = 'waiting' AND {which}"
        ))?;
        st.query_map([arg], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for id in ids {
        jobs::disarm(conn, &wait_key(&id))?;
        if delete {
            conn.execute("DELETE FROM workflow_waits WHERE id = ?1", [&id])?;
        } else {
            conn.execute(
                "UPDATE workflow_waits SET state = 'done' WHERE id = ?1",
                [&id],
            )?;
        }
    }
    Ok(())
}

/// A run ended or was stopped: whatever it waited on is closed.
pub(crate) fn close_run_waits(conn: &Connection, run: &str) -> Result<()> {
    close_waits(conn, "run = ?1", run, false)
}

/// The runs of a workflow were stopped (or the workflow deleted, `delete`).
pub(crate) fn close_workflow_waits(conn: &Connection, wf: &str, delete: bool) -> Result<()> {
    close_waits(
        conn,
        "run IN (SELECT id FROM workflow_runs WHERE workflow = ?1)",
        wf,
        delete,
    )
}

impl SqliteStorage {
    /// `Ok` when a run of `ws` may start one more wait.
    pub fn wait_room(&self, ws: &str) -> Result<()> {
        self.read(|c| check_wait_room(c, ws))
    }

    /// Runs of `ws` that wait (tests read it).
    pub fn open_waits(&self, ws: &str) -> Result<i64> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM workflow_waits WHERE workspace = ?1 AND state = 'waiting'",
                [ws],
                |r| r.get(0),
            )?)
        })
    }
}

/// A bot was removed: the steps it supplied go, runs waiting on it fail, and
/// the workflows that use its steps stop.
pub(crate) fn on_bot_removed(t: &mut Tx, ws: &str, bot: &str) -> Result<()> {
    let waits: Vec<(String, String)> = {
        let mut st = t.conn.prepare(
            "SELECT id, run FROM workflow_waits WHERE bot = ?1 AND kind = 'app' AND state = 'waiting'",
        )?;
        st.query_map([bot], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?
    };
    for (wid, run) in waits {
        t.conn.execute(
            "UPDATE workflow_waits SET state = 'done' WHERE id = ?1",
            [&wid],
        )?;
        jobs::disarm(t.conn, &wait_key(&wid))?;
        end_waiting_run(t, &run, "failed", Some("app_removed"), None)?;
    }
    t.conn
        .execute("DELETE FROM workflow_app_steps WHERE bot = ?1", [bot])?;
    let list: Vec<WorkflowRow> = {
        let mut st = t.conn.prepare(&format!(
            "SELECT {WF_COLS} FROM workflows WHERE workspace = ?1 AND state <> 'inactive' AND instr(definition_json, ?2) > 0"
        ))?;
        st.query_map([ws, bot], wf_of)?
            .collect::<std::result::Result<_, _>>()?
    };
    for w in list {
        let mut used = vec![];
        def::app_steps(w.steps.as_array().map_or(&[][..], Vec::as_slice), &mut used);
        if !used.iter().any(|(b, _, _)| b == bot) {
            continue;
        }
        t.conn.execute(
            "UPDATE workflows SET state = 'inactive', reason = 'app_removed', updated = ?2 WHERE id = ?1",
            params![w.id, i(t.now)],
        )?;
        jobs::disarm(t.conn, &schedule_key(&w.id))?;
        close_workflow_waits(t.conn, &w.id, false)?;
        t.conn.execute(
            "UPDATE workflow_runs SET status = 'failed', finished = ?2
             WHERE workflow = ?1 AND status IN ('queued','running','waiting')",
            params![w.id, i(t.now)],
        )?;
        let w2 = wf_row(t.conn, ws, &w.id)?;
        changed(t, ws, &w2)?;
    }
    Ok(())
}
