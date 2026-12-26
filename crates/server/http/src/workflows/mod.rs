//! The workflow engine (protocol 9.11): runs steps one at a time on the
//! scheduler, as the built-in workflow bot, with the owner's rights checked
//! at each step. State lives in the database (a run sleeps there while it
//! waits for a duration or a form), never in memory.

pub use server_store::workflows::{def, elements};

use std::sync::Arc;
use std::time::Duration;

use parla_server_ext::OrgContext;
use protocol::{Ephemeral, PostMessage};
use serde_json::{Map, Value, json};

use crate::previews::fetch::FetchError;
use crate::realtime::{BusMessage, WsKey};
use crate::services::policy;
use crate::state::AppState;
use crate::store::{self, Claim, RunCtx, Storage, StoreError, WfTarget, sql};
use def::{cap, render, render_json, render_url, value_text};
use parla_server_ext::MessageChange;

type Org = OrgContext<dyn Storage>;

const SEC: u64 = 1_000_000;
const CALL_LIMIT: Duration = Duration::from_secs(10);

/// What a step came to.
enum Next {
    Ok,
    /// The step failed and ends the run.
    Fail(String),
    /// The step failed but the run goes on (an absent optional feature).
    Soft(String),
    /// The run ends `stopped`.
    Stop,
    /// The run sleeps until this time (microseconds).
    Sleep(u64),
    /// The run sleeps until a person submits a form.
    Form,
    /// The run sleeps until an app answers its step or a button is clicked
    /// (`c.wait` says which, and when it times out).
    Wait,
    /// An `if` chose an arm: the false arm jumps to `to` in the program.
    Branch {
        to: Option<usize>,
        arm: &'static str,
    },
}

/// A short code for a failed storage call (never a message or a name).
fn code_of(e: &StoreError) -> String {
    match e {
        StoreError::NotFound(_)
        | StoreError::NotMember(_)
        | StoreError::Forbidden(_)
        | StoreError::PolicyForbidden { .. } => "forbidden",
        StoreError::InvalidRequest(_) | StoreError::Conflict(_) | StoreError::TooLarge(_) => {
            "invalid"
        }
        _ => "failed",
    }
    .to_owned()
}

/// Whether a variable name carries a value a person or a caller supplied at
/// run time.
fn runtime_var(name: &str) -> bool {
    let n = name.trim();
    n.starts_with("input.") || n.starts_with("form.") || n.starts_with("hook.")
}

/// Whether a template reads a run-time supplied variable.
fn template_runtime(t: &str) -> bool {
    let mut rest = t;
    while let Some(i) = rest.find("{{") {
        let after = &rest[i + 2..];
        let Some(j) = after.find("}}") else {
            return false;
        };
        if runtime_var(&after[..j]) {
            return true;
        }
        rest = &after[j + 2..];
    }
    false
}

/// A target that comes from run-time variables must also be allowed for the
/// person the run acts for; a run with no person (a hook, a schedule) may not
/// use one.
async fn check_runtime_target(
    st: &Arc<AppState>,
    org: &Org,
    c: &RunCtx,
    id: &str,
) -> Result<(), String> {
    if c.actor.is_empty() {
        return Err("forbidden".into());
    }
    let (w, a, id) = (c.workspace.clone(), c.actor.clone(), id.to_owned());
    st.read(org, move |s| sql(s).wf_actor_allows(&w, &a, &id))
        .await
        .map_err(|e| code_of(&e))
}

/// Sends `data` as an ephemeral frame to one user.
pub fn push_user(st: &AppState, org: &str, ws: &str, to: &str, data: Value) {
    st.bus.publish(BusMessage::Ephemeral {
        key: WsKey {
            org: org.to_owned(),
            ws: ws.to_owned(),
        },
        audience: vec![to.to_owned()],
        exclude: None,
        event: Ephemeral::Unknown(data),
    });
}

/// The scheduler fires a schedule trigger.
pub async fn schedule_job(st: &Arc<AppState>, org: &Org, payload: &Value) -> store::Result<()> {
    let id = payload["workflow"].as_str().unwrap_or_default().to_owned();
    st.commit(org, move |s| sql(s).fire_schedule(&id)).await?;
    Ok(())
}

/// Runs, or resumes, one run.
pub async fn run_job(st: &Arc<AppState>, org: &Org, payload: &Value) -> store::Result<()> {
    let run = payload["run"].as_str().unwrap_or_default().to_owned();
    if let Some(hash) = payload["expire"].as_str() {
        let hash = hash.to_owned();
        st.commit(org, move |s| sql(s).form_expire(&run, &hash))
            .await?;
        return Ok(());
    }
    if let Some(wait) = payload["wait"].as_str() {
        let wait = wait.to_owned();
        st.commit(org, move |s| sql(s).wait_expire(&wait)).await?;
        return Ok(());
    }
    let resume = payload["resume"].as_bool().unwrap_or(false);
    let claim = st
        .commit(org, move |s| sql(s).claim_run(&run, resume))
        .await?
        .value;
    let Claim::Run(mut c) = claim else {
        return Ok(());
    };
    loop {
        if c.cursor >= c.steps.len() {
            let c2 = c.clone();
            st.commit(org, move |s| sql(s).save_run(&c2, "completed", None))
                .await?;
            return Ok(());
        }
        let step = c.steps[c.cursor].clone();
        let ty = step["type"].as_str().unwrap_or_default().to_owned();
        if ty == "jump" {
            // The end of a `then` arm: over the `else` arm. Not a step.
            c.cursor = step["to"].as_u64().map_or(usize::MAX, |n| n as usize);
            continue;
        }
        let index = c.cursor;
        let at = st.clock.now_us();
        let next = exec(st, org, &mut c, &step, &ty).await;
        let mut res = json!({ "index": index, "type": ty, "status": "ok", "at": at });
        if let Some(p) = step["_path"].as_str() {
            res["path"] = json!(p);
        }
        c.cursor += 1;
        let (status, wake): (&str, Option<u64>) = match next {
            Next::Ok => ("running", None),
            Next::Soft(e) => {
                res["status"] = json!("failed");
                res["error"] = json!(e);
                ("running", None)
            }
            Next::Fail(e) => {
                res["status"] = json!("failed");
                res["error"] = json!(e);
                c.results.push(res);
                let c2 = c.clone();
                st.commit(org, move |s| sql(s).save_run(&c2, "failed", None))
                    .await?;
                return Ok(());
            }
            Next::Stop => {
                res["status"] = json!("skipped");
                c.results.push(res);
                let c2 = c.clone();
                st.commit(org, move |s| sql(s).save_run(&c2, "stopped", None))
                    .await?;
                return Ok(());
            }
            Next::Sleep(until) => {
                res["status"] = json!("waiting");
                ("waiting", Some(until))
            }
            Next::Form | Next::Wait => {
                res["status"] = json!("waiting");
                ("waiting", None)
            }
            Next::Branch { to, arm } => {
                res["branch"] = json!(arm);
                if let Some(to) = to {
                    c.cursor = to;
                }
                ("running", None)
            }
        };
        c.results.push(res);
        if status == "waiting" {
            let c2 = c.clone();
            st.commit(org, move |s| sql(s).save_run(&c2, "waiting", wake))
                .await?;
            if wake.is_none() {
                // The run sleeps now; only then may the form exist, or the
                // app be asked.
                if ty == "app" {
                    ask_app(st, org, &c, &step).await;
                } else if ty == "form" {
                    open_form(st, org, &c, &step).await;
                }
            }
            return Ok(());
        }
    }
}

async fn open_form(st: &Arc<AppState>, org: &Org, c: &RunCtx, step: &Value) {
    let user = match step["to"].as_str() {
        Some("owner") => c.owner.clone(),
        _ => c
            .vars
            .get("trigger.user")
            .and_then(Value::as_str)
            .map_or_else(|| c.owner.clone(), str::to_owned),
    };
    let title = step["title"].as_str().unwrap_or_default().to_owned();
    let fields = step["fields"].clone();
    let label = step["submit_label"].as_str().unwrap_or_default().to_owned();
    let (c2, u2, t2, f2, l2) = (
        c.clone(),
        user.clone(),
        title.clone(),
        fields.clone(),
        label.clone(),
    );
    let opened = st
        .commit(org, move |s| {
            sql(s).open_workflow_form(&c2, &u2, &t2, &f2, &l2)
        })
        .await;
    match opened {
        Ok(f) => {
            let f = f.value;
            push_user(
                st,
                &org.org_id,
                &c.workspace,
                &user,
                json!({
                    "type": "form_opened", "form": f.handle, "title": title, "fields": fields,
                    "submit_label": label, "expires": f.expires,
                    "source": { "kind": "workflow", "workflow": c.workflow, "name": c.name },
                }),
            );
        }
        Err(e) => {
            // The person cannot be shown the form: the run fails.
            let mut c3 = c.clone();
            if let Some(l) = c3.results.last_mut() {
                l["status"] = json!("failed");
                l["error"] = json!(code_of(&e));
            }
            let _ = st
                .commit(org, move |s| sql(s).save_run(&c3, "failed", None))
                .await;
        }
    }
}

async fn exec(st: &Arc<AppState>, org: &Org, c: &mut RunCtx, step: &Value, ty: &str) -> Next {
    match ty {
        "send_message" => {
            let to = &step["to"];
            let runtime = to["conversation"].as_str().is_some_and(template_runtime)
                || to["user"].as_str().is_some_and(template_runtime)
                || to["variable"].as_str().is_some_and(runtime_var);
            let target = if let Some(x) = to["conversation"].as_str() {
                WfTarget::Conversation(render(x, &c.vars))
            } else if let Some(x) = to["user"].as_str() {
                WfTarget::User(render(x, &c.vars))
            } else {
                let name = to["variable"].as_str().unwrap_or_default();
                WfTarget::Either(c.vars.get(name).map(value_text).unwrap_or_default())
            };
            let (text, content) = match message_body(step, &c.vars) {
                Ok(x) => x,
                Err(e) => return Next::Fail(e),
            };
            if runtime {
                let id = match &target {
                    WfTarget::Conversation(x) | WfTarget::User(x) | WfTarget::Either(x) => x,
                };
                if let Err(e) = check_runtime_target(st, org, c, id).await {
                    return Next::Fail(e);
                }
            }
            let buttons = step["buttons"]
                .as_array()
                .filter(|b| !b.is_empty())
                .cloned();
            match send(
                st,
                org,
                c,
                target,
                &text,
                content.as_ref(),
                None,
                step.get("blocks"),
                buttons.as_deref(),
            )
            .await
            {
                Ok(false) => Next::Ok,
                // The message asks: the run waits for a click (the wait was
                // opened with the message).
                Ok(true) => Next::Wait,
                Err(e) => Next::Fail(e),
            }
        }
        "add_to_conversation" => {
            let conv = render(step["conversation"].as_str().unwrap_or_default(), &c.vars);
            if step["conversation"].as_str().is_some_and(template_runtime)
                && let Err(e) = check_runtime_target(st, org, c, &conv).await
            {
                return Next::Fail(e);
            }
            let user = match step["user"].as_str() {
                Some(u) => render(u, &c.vars),
                None => c
                    .vars
                    .get(step["variable"].as_str().unwrap_or_default())
                    .map(value_text)
                    .unwrap_or_default(),
            };
            let (w, o, depth) = (c.workspace.clone(), c.owner.clone(), c.depth);
            let r = st
                .commit(org, move |s| {
                    sql(s).wf_add_member(&w, &o, &conv, &user, depth)
                })
                .await;
            match r {
                Ok(_) => Next::Ok,
                Err(e) => Next::Fail(code_of(&e)),
            }
        }
        "create_document" => {
            let (w, o) = (c.workspace.clone(), c.owner.clone());
            let tpl = render(step["template"].as_str().unwrap_or_default(), &c.vars);
            let title = render(step["title"].as_str().unwrap_or_default(), &c.vars);
            let r = st
                .commit(org, move |s| {
                    let (_, content) = sql(s).document_template(&w, &o, &tpl)?;
                    let d = sql(s).create_document(&w, &o, &title, Some(content), None)?;
                    Ok(store::Committed {
                        value: (),
                        events: d.events,
                        replayed: d.replayed,
                        job_armed: d.job_armed,
                        ended_access: d.ended_access,
                        audience: d.audience,
                        actions: vec![],
                    })
                })
                .await;
            match r {
                Ok(_) => Next::Ok,
                Err(StoreError::NotFound(_)) => Next::Fail("not_found".into()),
                Err(e) => Next::Fail(code_of(&e)),
            }
        }
        "add_list_row" => {
            // Checked when the step runs: a server without lists skips it.
            let has = st
                .read(org, |s| sql(s).wf_workspace_has(&["lists"]))
                .await
                .unwrap_or(false);
            if !has {
                return Next::Soft("feature_unavailable".into());
            }
            let (w, o) = (c.workspace.clone(), c.owner.clone());
            let (wfid, depth) = (c.workflow.clone(), c.depth);
            let list = render(step["list"].as_str().unwrap_or_default(), &c.vars);
            let mut cells = Map::new();
            for (k, v) in step["values"].as_object().into_iter().flatten() {
                let v = match v {
                    Value::String(s) => json!(render(s, &c.vars)),
                    other => other.clone(),
                };
                cells.insert(k.clone(), v);
            }
            let cells = Value::Object(cells);
            let r = st
                .commit(org, move |s| {
                    let r =
                        sql(s).create_list_row_by(&w, &o, &list, &cells, Some((&wfid, depth)))?;
                    Ok(store::Committed {
                        value: (),
                        events: r.events,
                        replayed: r.replayed,
                        job_armed: r.job_armed,
                        ended_access: r.ended_access,
                        audience: r.audience,
                        actions: vec![],
                    })
                })
                .await;
            match r {
                Ok(_) => Next::Ok,
                Err(StoreError::NotFound(_)) => Next::Fail("not_found".into()),
                Err(e) => Next::Fail(code_of(&e)),
            }
        }
        "webhook" => match webhook(st, c, step).await {
            Ok(vars) => {
                c.vars.extend(vars);
                Next::Ok
            }
            Err(e) => Next::Fail(e),
        },
        "wait" => {
            let secs = step["seconds"].as_u64().unwrap_or(1);
            Next::Sleep(st.clock.now_us() + secs * SEC)
        }
        "condition" => {
            if holds(c, step) {
                Next::Ok
            } else {
                Next::Stop
            }
        }
        "if" => {
            if holds(c, step) {
                Next::Branch {
                    to: None,
                    arm: "then",
                }
            } else {
                Next::Branch {
                    to: step["_else"].as_u64().map(|n| n as usize),
                    arm: "else",
                }
            }
        }
        "reply_in_thread" => reply_in_thread(st, org, c, step).await,
        "create_channel" => {
            let name = render(step["name"].as_str().unwrap_or_default(), &c.vars);
            let topic = render(step["topic"].as_str().unwrap_or_default(), &c.vars);
            if topic.chars().count() > def::MAX_TOPIC {
                return Next::Fail("invalid".into());
            }
            let private = step["private"].as_bool().unwrap_or(false);
            let (w, o, depth) = (c.workspace.clone(), c.owner.clone(), c.depth);
            let r = st
                .commit(org, move |s| {
                    sql(s).wf_create_channel(&w, &o, &name, private, &topic, depth)
                })
                .await;
            match r {
                Ok(done) => {
                    let (id, name) = done.value;
                    c.vars.insert("channel.id".into(), json!(id));
                    c.vars.insert("channel.name".into(), json!(name));
                    Next::Ok
                }
                Err(e) => Next::Fail(code_of(&e)),
            }
        }
        "set_topic" => {
            let conv = match target_conv(st, org, c, step).await {
                Ok(x) => x,
                Err(e) => return Next::Fail(e),
            };
            let topic = render(step["topic"].as_str().unwrap_or_default(), &c.vars);
            if topic.chars().count() > def::MAX_TOPIC {
                return Next::Fail("invalid".into());
            }
            let (w, o) = (c.workspace.clone(), c.owner.clone());
            match st
                .commit(org, move |s| sql(s).wf_set_topic(&w, &o, &conv, &topic))
                .await
            {
                Ok(_) => Next::Ok,
                Err(e) => Next::Fail(code_of(&e)),
            }
        }
        "add_reaction" => {
            let conv = match target_conv(st, org, c, step).await {
                Ok(x) => x,
                Err(e) => return Next::Fail(e),
            };
            let ts = match message_ts(c, step) {
                Ok(x) => x,
                Err(e) => return Next::Fail(e),
            };
            let emoji = render(step["emoji"].as_str().unwrap_or_default(), &c.vars);
            let (w, o, depth) = (c.workspace.clone(), c.owner.clone(), c.depth);
            match st
                .commit(org, move |s| {
                    sql(s).wf_react(&w, &o, &conv, ts, &emoji, depth)
                })
                .await
            {
                Ok(_) => Next::Ok,
                Err(StoreError::NotFound(w)) if w == "message" => Next::Fail("not_found".into()),
                Err(e) => Next::Fail(code_of(&e)),
            }
        }
        "update_list_row" => {
            let has = st
                .read(org, |s| sql(s).wf_workspace_has(&["lists"]))
                .await
                .unwrap_or(false);
            if !has {
                return Next::Soft("feature_unavailable".into());
            }
            let (w, o) = (c.workspace.clone(), c.owner.clone());
            let (wfid, depth) = (c.workflow.clone(), c.depth);
            let list = render(step["list"].as_str().unwrap_or_default(), &c.vars);
            let row = render(step["row"].as_str().unwrap_or_default(), &c.vars);
            let mut cells = Map::new();
            for (k, v) in step["values"].as_object().into_iter().flatten() {
                let v = match v {
                    Value::String(s) => json!(render(s, &c.vars)),
                    other => other.clone(),
                };
                cells.insert(k.clone(), v);
            }
            let cells = Value::Object(cells);
            match st
                .commit(org, move |s| {
                    sql(s).wf_patch_list_row(&w, &o, &list, &row, &cells, Some((&wfid, depth)))
                })
                .await
            {
                Ok(_) => Next::Ok,
                Err(StoreError::NotFound(_)) => Next::Fail("not_found".into()),
                Err(e) => Next::Fail(code_of(&e)),
            }
        }
        "form" => Next::Form,
        "app" => app_step(st, org, c, step).await,
        _ => Next::Fail("invalid".into()),
    }
}

/// Whether the `equals` or `contains` test of a `condition` or `if` holds.
fn holds(c: &RunCtx, step: &Value) -> bool {
    let have = c
        .vars
        .get(step["variable"].as_str().unwrap_or_default())
        .map(value_text)
        .unwrap_or_default();
    match (step["equals"].as_str(), step["contains"].as_str()) {
        (Some(e), _) => have == render(e, &c.vars),
        (_, Some(x)) => have.contains(&render(x, &c.vars)),
        _ => false,
    }
}

/// The conversation a step acts in: its `conversation` template, else the
/// one that started the run. A target that comes from run-time variables must
/// also be allowed for the person the run acts for.
async fn target_conv(
    st: &Arc<AppState>,
    org: &Org,
    c: &RunCtx,
    step: &Value,
) -> Result<String, String> {
    let tpl = step["conversation"]
        .as_str()
        .unwrap_or("{{trigger.conversation}}");
    let conv = render(tpl, &c.vars);
    if conv.trim().is_empty() {
        return Err("invalid".into());
    }
    if template_runtime(tpl) {
        check_runtime_target(st, org, c, &conv).await?;
    }
    Ok(conv)
}

/// The message a step acts on: its `message_ts` template, else the message
/// that started the run.
fn message_ts(c: &RunCtx, step: &Value) -> Result<u64, String> {
    let tpl = step["message_ts"]
        .as_str()
        .unwrap_or("{{trigger.message_ts}}");
    render(tpl, &c.vars)
        .trim()
        .parse::<u64>()
        .map_err(|_| "invalid".to_owned())
}

/// The `reply_in_thread` step: posts as the workflow bot under the thread of
/// a message, with the owner's rights.
async fn reply_in_thread(st: &Arc<AppState>, org: &Org, c: &RunCtx, step: &Value) -> Next {
    let conv = match target_conv(st, org, c, step).await {
        Ok(x) => x,
        Err(e) => return Next::Fail(e),
    };
    let ts = match message_ts(c, step) {
        Ok(x) => x,
        Err(e) => return Next::Fail(e),
    };
    let (text, content) = match message_body(step, &c.vars) {
        Ok(x) => x,
        Err(e) => return Next::Fail(e),
    };
    let (w, o, cv) = (c.workspace.clone(), c.owner.clone(), conv.clone());
    let root = match st
        .read(org, move |s| sql(s).wf_thread_root(&w, &o, &cv, ts))
        .await
    {
        Ok(Some(r)) => r,
        Ok(None) => return Next::Fail("not_found".into()),
        Err(e) => return Next::Fail(code_of(&e)),
    };
    match send(
        st,
        org,
        c,
        WfTarget::Conversation(conv),
        &text,
        content.as_ref(),
        Some(root),
        None,
        None,
    )
    .await
    {
        Ok(_) => Next::Ok,
        Err(e) => Next::Fail(e),
    }
}

/// The text, or the rendered `content`, of a message step. A blank message
/// is `invalid`.
fn message_body(
    step: &Value,
    vars: &Map<String, Value>,
) -> Result<(String, Option<Value>), String> {
    match step.get("content").filter(|c| !c.is_null()) {
        Some(c) => {
            let c = def::render_content(c, vars);
            if !def::content_has_text(&c) {
                return Err("invalid".into());
            }
            Ok((String::new(), Some(c)))
        }
        None => {
            let text = render(step["text"].as_str().unwrap_or_default(), vars);
            if text.trim().is_empty() {
                return Err("invalid".into());
            }
            Ok((text, None))
        }
    }
}

/// Posts a message as the workflow bot with the owner's rights, through the
/// same policy check and message hooks as any other post.
#[allow(clippy::too_many_arguments)]
async fn send(
    st: &Arc<AppState>,
    org: &Org,
    c: &RunCtx,
    target: WfTarget,
    text: &str,
    content: Option<&Value>,
    thread_root: Option<u64>,
    blocks: Option<&Value>,
    buttons: Option<&[Value]>,
) -> Result<bool, String> {
    let (w, o) = (c.workspace.clone(), c.owner.clone());
    let (bot, conv) = st
        .commit(org, move |s| sql(s).wf_prepare(&w, &o, &target))
        .await
        .map_err(|e| code_of(&e))?
        .value;
    let (w, o) = (c.workspace.clone(), c.owner.clone());
    let role = st
        .read(org, move |s| sql(s).wf_owner_role(&w, &o))
        .await
        .map_err(|e| code_of(&e))?;
    st.policy_check(&org.org_id, &c.workspace, &c.owner, &role, "post")
        .map_err(|_| "forbidden".to_owned())?;
    let ctx = st.hook_ctx(&org.org_id, &c.workspace, &conv, &bot);
    let mut draft = PostMessage::text(text);
    draft.thread_root = thread_root;
    let has_blocks = blocks
        .and_then(Value::as_array)
        .is_some_and(|b| !b.is_empty());
    if has_blocks || buttons.is_some() || content.is_some() {
        let mut all = match content {
            Some(c) => c["blocks"].as_array().cloned().unwrap_or_default(),
            None => vec![serde_json::json!({
                "type": "paragraph", "inlines": [{ "type": "text", "text": text }]
            })],
        };
        if let Some(b) = blocks.and_then(Value::as_array) {
            all.extend(b.iter().cloned());
        }
        if let Some(bs) = buttons {
            let elements: Vec<Value> = bs
                .iter()
                .map(|b| json!({ "type": "button", "id": b["id"], "label": b["label"], "value": b["id"] }))
                .collect();
            all.push(json!({ "type": "actions", "elements": elements }));
        }
        draft.content = serde_json::from_value(serde_json::json!({ "blocks": all })).ok();
        draft.text = None;
    }
    let post = st
        .hook_post(&ctx, draft)
        .await
        .map_err(|_| "forbidden".to_owned())?;
    let (w, o, b, cv, depth) = (c.workspace.clone(), c.owner.clone(), bot, conv, c.depth);
    let perms = policy::perms_for("member");
    let (run, index) = (c.id.clone(), c.cursor);
    let spec = json!({ "actions": buttons });
    let asks = buttons.is_some();
    let m = st
        .commit(org, move |s| {
            let wait = asks.then_some(store::WaitOnPost {
                run: &run,
                index,
                spec: &spec,
            });
            sql(s).wf_post(&w, &o, &b, &cv, post, depth, &perms, wait)
        })
        .await
        .map_err(|e| code_of(&e))?
        .value;
    st.hooks_after(ctx, MessageChange::Posted(m));
    Ok(asks)
}

/// The outbound webhook step, through the guarded fetcher. The mapped
/// response fields (capped) become variables; the rest is dropped.
async fn webhook(
    st: &Arc<AppState>,
    c: &RunCtx,
    step: &Value,
) -> Result<Map<String, Value>, String> {
    if !st.seams.parts.contains(crate::seams::Part::Delivery) {
        return Err("delivery_off".into());
    }
    let url = render_url(step["url"].as_str().unwrap_or_default(), &c.vars);
    let body = match step["body"].as_str() {
        None => "{}".to_owned(),
        Some(b) => render_json(b, &c.vars).ok_or_else(|| "invalid".to_owned())?,
    };
    let f = crate::automation::deliver::fetcher(st);
    let (status, bytes) = f
        .post_json(&url, &[], body.into_bytes(), CALL_LIMIT)
        .await
        .map_err(|e| crate::automation::deliver::reason_of(&e))?;
    if !(200..300).contains(&status) {
        return Err(crate::automation::deliver::reason_of(&FetchError::Status(
            status,
        )));
    }
    let mut out = Map::new();
    if let Some(map) = step["map"].as_object() {
        let doc: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        for (name, ptr) in map {
            let v = doc
                .pointer(ptr.as_str().unwrap_or(""))
                .map(value_text)
                .unwrap_or_default();
            out.insert(name.clone(), json!(cap(&v)));
        }
    }
    Ok(out)
}

/// The `app` step: the inputs are rendered and typed, and the run waits for
/// the app of the step (the timeout is a job, not a timer).
async fn app_step(st: &Arc<AppState>, org: &Org, c: &mut RunCtx, step: &Value) -> Next {
    let (bot, name) = (
        step["bot"].as_str().unwrap_or_default().to_owned(),
        step["step"].as_str().unwrap_or_default().to_owned(),
    );
    let mut given = Map::new();
    for (k, v) in step["inputs"].as_object().into_iter().flatten() {
        given.insert(
            k.clone(),
            json!(render(v.as_str().unwrap_or_default(), &c.vars)),
        );
    }
    let (w, o, b, n) = (
        c.workspace.clone(),
        c.owner.clone(),
        bot.clone(),
        name.clone(),
    );
    let typed = match st
        .read(org, move |s| sql(s).app_step_inputs(&w, &o, &b, &n, &given))
        .await
    {
        Ok(Some(t)) => t,
        Ok(None) => return Next::Fail("invalid".into()),
        // The step is gone: the workflow is broken.
        Err(StoreError::NotFound(_)) => return Next::Fail("broken".into()),
        Err(e) => return Next::Fail(code_of(&e)),
    };
    // A workspace that holds too many waits fails the run before the app is asked.
    let w = c.workspace.clone();
    if let Err(e) = st.read(org, move |s| sql(s).wait_room(&w)).await {
        let _ = e;
        return Next::Fail("too_many_waits".into());
    }
    let prefix = step["as"].as_str().unwrap_or(&name).to_owned();
    c.wait = Some(json!({
        "kind": "app", "bot": bot, "deadline": st.clock.now_us() + store::STEP_TIMEOUT_US,
        "spec": { "step": name, "prefix": prefix, "inputs": typed },
    }));
    Next::Wait
}

/// The run sleeps on its app step: the app is told. An app that cannot be
/// reached fails the step at once.
async fn ask_app(st: &Arc<AppState>, org: &Org, c: &RunCtx, step: &Value) {
    let Some(w) = &c.wait else { return };
    let bot = w["bot"].as_str().unwrap_or_default().to_owned();
    let index = c.cursor.saturating_sub(1);
    let data = json!({
        "type": "interaction", "interaction": crate::store::new_id("int_"),
        "kind": "step_executed", "run": c.id, "step": index,
        "name": step["step"], "inputs": w["spec"]["inputs"],
        "workflow": c.workflow, "user": c.owner,
        "deadline": w["deadline"],
    });
    let inv = store::Invocation {
        bot: bot.clone(),
        data,
        deadline: w["deadline"].as_u64().unwrap_or_default(),
        id: String::new(),
    };
    if crate::http::deliver_to_bot(st, org, &c.workspace, &inv, "interaction")
        .await
        .is_err()
    {
        let (w, run) = (c.workspace.clone(), c.id.clone());
        let _ = st
            .commit(org, move |s| {
                sql(s).fail_app_wait(&w, &run, index as u64, "unavailable")
            })
            .await;
    }
}
