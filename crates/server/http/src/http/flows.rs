//! Workflows, forms and modals, bot home views and shortcuts, and
//! integrations (protocol 9.11 to 9.13).

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{delete, get, post, put};
use protocol::{Content, ErrorCode};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::commands::{deliver, push, take};
use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, OptJson, OrgOnly, P, Q};
use crate::realtime::WsKey;
use crate::state::AppState;
use crate::store::{FormOutcome, WorkflowRow, sql};

fn hook_url(st: &AppState, org: &str, secret: &str) -> String {
    format!("{}/v1/workflow-hooks/{secret}", st.public_url(org))
}

fn limited() -> ApiError {
    ApiError::new(ErrorCode::RateLimited, "Too many runs; wait and try again.")
}

// ---------------------------------------------------------------- workflows

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewWorkflow {
    schema_version: u64,
    name: String,
    #[serde(default)]
    description: Option<String>,
    trigger: Value,
    steps: Value,
    #[serde(default)]
    allow_automated: Option<bool>,
}

pub async fn create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<NewWorkflow>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    if req.schema_version != crate::workflows::def::SCHEMA_VERSION {
        return Err(ApiError::field("schema_version", "schema_version is 1"));
    }
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).create_workflow(
                &w,
                &u,
                &req.name,
                req.description.as_deref().unwrap_or(""),
                &req.trigger,
                &req.steps,
                req.allow_automated.unwrap_or(false),
            )
        })
        .await?;
    Ok((StatusCode::CREATED, Json(r.value.json())))
}

fn items(rows: &[WorkflowRow]) -> Value {
    json!({ "items": rows.iter().map(WorkflowRow::json).collect::<Vec<_>>() })
}

pub async fn list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    let admin = auth.has_scope("admin");
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let rows = st
        .read(&auth.org, move |s| sql(s).list_workflows(&w, &u, admin))
        .await?;
    Ok(Json(items(&rows)))
}

pub async fn get_one(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    let admin = auth.has_scope("admin");
    let u = auth.user().to_owned();
    let r = st
        .read(&auth.org, move |s| sql(s).get_workflow(&w, &u, admin, &id))
        .await?;
    Ok(Json(r.json()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchWorkflow {
    #[serde(default)]
    schema_version: Option<u64>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    trigger: Option<Value>,
    #[serde(default)]
    steps: Option<Value>,
    #[serde(default)]
    allow_automated: Option<bool>,
}

pub async fn patch(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<PatchWorkflow>,
) -> ApiResult<Json<Value>> {
    let admin = auth.has_scope("admin");
    auth.require_write()?;
    if req
        .schema_version
        .is_some_and(|v| v != crate::workflows::def::SCHEMA_VERSION)
    {
        return Err(ApiError::field("schema_version", "schema_version is 1"));
    }
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).patch_workflow(
                &w,
                &u,
                admin,
                &id,
                req.name.as_deref(),
                req.description.as_deref(),
                req.trigger.as_ref(),
                req.steps.as_ref(),
                req.allow_automated,
            )
        })
        .await?;
    Ok(Json(r.value.json()))
}

pub async fn remove(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    let admin = auth.has_scope("admin");
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).delete_workflow(&w, &u, admin, &id)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn publish(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    let admin = auth.has_scope("admin");
    auth.require_write()?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).publish_workflow(&w, &u, admin, &id)
        })
        .await?;
    st.jobs.wake_org(&auth.org.org_id);
    let (row, secret) = r.value;
    let mut body = row.json();
    if let Some(sec) = secret {
        body["webhook"] = json!({ "url": hook_url(&st, &auth.org.org_id, &sec) });
    }
    Ok(Json(body))
}

pub async fn unpublish(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    let admin = auth.has_scope("admin");
    auth.require_write()?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).unpublish_workflow(&w, &u, admin, &id)
        })
        .await?;
    Ok(Json(r.value.json()))
}

pub async fn takeover(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| sql(s).takeover_workflow(&w, &u, &id))
        .await?;
    Ok(Json(r.value.json()))
}

pub async fn rotate_hook(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    let admin = auth.has_scope("admin");
    auth.require_write()?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).rotate_workflow_webhook(&w, &u, admin, &id)
        })
        .await?;
    let (row, secret) = r.value;
    let mut body = row.json();
    body["webhook"] = json!({ "url": hook_url(&st, &auth.org.org_id, &secret) });
    Ok(Json(body))
}

pub async fn versions(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    let admin = auth.has_scope("admin");
    let u = auth.user().to_owned();
    let v = st
        .read(&auth.org, move |s| {
            sql(s).workflow_versions(&w, &u, admin, &id)
        })
        .await?;
    Ok(Json(json!({ "items": v })))
}

#[derive(Deserialize, Default)]
pub struct RunReq {
    #[serde(default)]
    conversation: Option<String>,
    #[serde(default)]
    variables: Map<String, Value>,
}

pub async fn run(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    OptJson(req): OptJson<RunReq>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).manual_run(&w, &u, &id, req.conversation.as_deref(), &req.variables)
        })
        .await?;
    st.jobs.wake_org(&auth.org.org_id);
    let run = r.value.ok_or_else(limited)?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "run": run }))))
}

#[derive(Deserialize, Default)]
pub struct RunsQuery {
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    cursor: Option<String>,
}

pub async fn runs(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Q(q): Q<RunsQuery>,
) -> ApiResult<Json<Value>> {
    let admin = auth.has_scope("admin");
    let u = auth.user().to_owned();
    let limit = q.limit.unwrap_or(50).clamp(1, 100);
    let (items, next) = st
        .read(&auth.org, move |s| {
            sql(s).list_runs(&w, &u, admin, &id, limit, q.cursor.as_deref())
        })
        .await?;
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

pub async fn run_one(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, run)): P<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    let admin = auth.has_scope("admin");
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| sql(s).get_run(&w, &u, admin, &id, &run))
            .await?,
    ))
}

#[derive(Deserialize, Default)]
pub struct ShortcutQuery {
    #[serde(default)]
    conversation: String,
}

pub async fn wf_shortcuts(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<ShortcutQuery>,
) -> ApiResult<Json<Value>> {
    let u = auth.user().to_owned();
    let v = st
        .read(&auth.org, move |s| {
            sql(s).workflow_shortcuts(&w, &u, &q.conversation)
        })
        .await?;
    Ok(Json(json!({ "items": v })))
}

/// `POST /v1/workflow-hooks/{secret}`: the secret is the credential.
pub async fn hook(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    P(secret): P<String>,
    OptJson(body): OptJson<Map<String, Value>>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let r = st
        .commit(&org, move |s| sql(s).webhook_run(&secret, &body))
        .await
        .map_err(|_| ApiError::not_found("workflow"))?;
    st.jobs.wake_org(&org.org_id);
    let run = r.value.ok_or_else(limited)?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "run": run }))))
}

/// The same call with the secret in the `X-Parla-Workflow-Secret` header
/// (preferred: URLs end up in logs).
pub async fn hook_header(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    headers: axum::http::HeaderMap,
    OptJson(body): OptJson<Map<String, Value>>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let secret = headers
        .get("x-parla-workflow-secret")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .trim()
        .to_owned();
    if secret.is_empty() {
        return Err(ApiError::not_found("workflow"));
    }
    let r = st
        .commit(&org, move |s| sql(s).webhook_run(&secret, &body))
        .await
        .map_err(|_| ApiError::not_found("workflow"))?;
    st.jobs.wake_org(&org.org_id);
    let run = r.value.ok_or_else(limited)?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "run": run }))))
}

// ---------------------------------------------------------------- forms

#[derive(Deserialize)]
pub struct Submit {
    values: Value,
}

pub async fn form_submit(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, handle)): P<(String, String)>,
    Body(req): Body<Submit>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    // A modal needs its bot to be listening before the form is used up.
    let (w2, u2, h2) = (w.clone(), u.clone(), handle.clone());
    if let Some(bot) = st
        .read(&auth.org, move |s| sql(s).form_bot(&w2, &u2, &h2))
        .await?
    {
        let key = WsKey {
            org: auth.org.org_id.clone(),
            ws: w.clone(),
        };
        let b2 = bot.clone();
        let subscribed = st
            .read(&auth.org, move |s| sql(s).has_listener(&b2, "interaction"))
            .await?;
        if !st.fanout.is_live(&key, &bot) && !subscribed {
            return Err(ApiError::new(
                ErrorCode::Unavailable,
                "The bot is not listening right now.",
            ));
        }
    }
    let w2 = w.clone();
    let out = st
        .commit(&auth.org, move |s| {
            sql(s).submit_form(&w2, &u, &handle, &req.values)
        })
        .await?
        .value;
    match out {
        FormOutcome::Invalid(fields) => {
            Err(ApiError::invalid("The form has errors.").with_detail(json!({ "fields": fields })))
        }
        FormOutcome::Run => Ok((StatusCode::OK, Json(json!({ "ok": true })))),
        FormOutcome::Bot(inv) | FormOutcome::BotClosed(inv, _) => {
            deliver(&st, &auth, &w, &inv, "interaction").await?;
            Ok((StatusCode::ACCEPTED, Json(json!({ "interaction": inv.id }))))
        }
    }
}

#[derive(Deserialize)]
pub struct ViewAction {
    hash: String,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    values: Option<Vec<String>>,
}

/// `POST /forms/{handle}/actions/{action}`: the person used a control of a
/// modal view; the bot gets a `view_action` interaction.
pub async fn form_action(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, handle, action)): P<(String, String, String)>,
    Body(req): Body<ViewAction>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    super::commands::take(&st, &auth.org.org_id, "view_action", auth.user(), 10, 1.0)?;
    let (w2, u) = (w.clone(), auth.user().to_owned());
    let inv = st
        .commit(&auth.org, move |s| {
            sql(s).view_action(
                &w2,
                &u,
                &handle,
                &req.hash,
                &action,
                req.value.as_deref(),
                req.values.as_deref(),
            )
        })
        .await?
        .value;
    deliver(&st, &auth, &w, &inv, "interaction").await?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "interaction": inv.id }))))
}

#[derive(Deserialize)]
pub struct OptionsReq {
    action: String,
    query: String,
    hash: String,
}

/// What a bot's answer holds as options, or why it does not count.
fn parse_options(body: &[u8]) -> Result<Vec<Value>, &'static str> {
    use protocol::views::{MAX_OPTION_LABEL, MAX_QUERY_OPTIONS};
    let v: Value = serde_json::from_slice(body).map_err(|_| "invalid_response")?;
    let list = v["options"].as_array().ok_or("invalid_response")?;
    let mut out: Vec<Value> = Vec::with_capacity(list.len().min(MAX_QUERY_OPTIONS));
    for o in list.iter().take(MAX_QUERY_OPTIONS) {
        let obj = o.as_object().ok_or("invalid_response")?;
        let text = |k: &str, max: usize, min: usize| {
            obj.get(k)
                .and_then(Value::as_str)
                .filter(|s| (min..=max).contains(&s.chars().count()))
                .map(str::to_owned)
        };
        let value = text("value", 200, 1).ok_or("invalid_response")?;
        let label = text("label", MAX_OPTION_LABEL, 1).ok_or("invalid_response")?;
        let mut opt = json!({ "value": value, "label": label });
        match obj.get("description") {
            None | Some(Value::Null) => {}
            Some(_) => {
                opt["description"] = json!(text("description", 75, 0).ok_or("invalid_response")?);
            }
        }
        if out.iter().any(|x| x["value"] == opt["value"]) {
            return Err("invalid_response");
        }
        out.push(opt);
    }
    Ok(out)
}

/// `POST /forms/{handle}/options`: the person typed into a select that loads
/// its options from the bot. The server asks the bot's endpoint for
/// `interaction` and answers within 3 seconds; a failure is an empty list
/// with an `error` code.
pub async fn form_options(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, handle)): P<(String, String)>,
    Body(req): Body<OptionsReq>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    super::commands::take(&st, &auth.org.org_id, "options_query", auth.user(), 10, 5.0)?;
    let (w2, u, query) = (w.clone(), auth.user().to_owned(), req.query.clone());
    let target = st
        .read(&auth.org, move |s| {
            sql(s).options_target(&w2, &u, &handle, &req.hash, &req.action, &query)
        })
        .await?;
    ask_options(&st, &auth, &w, target, &req.query).await
}

/// `POST /conversations/{c}/messages/{ts}/options`: the same round trip for
/// a select of a message, asked of the app that wrote the message.
pub async fn message_options(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts)): P<(String, String, u64)>,
    Body(req): Body<OptionsReq>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    super::commands::take(&st, &auth.org.org_id, "options_query", auth.user(), 10, 5.0)?;
    let (w2, u, query) = (w.clone(), auth.user().to_owned(), req.query.clone());
    let target = st
        .read(&auth.org, move |s| {
            sql(s).message_options_target(&w2, &u, &c, ts, &req.hash, &req.action, &query)
        })
        .await?;
    ask_options(&st, &auth, &w, target, &req.query).await
}

/// Asks the app of `target` for options and answers within the time limit;
/// a failure is an empty list with an `error` code.
async fn ask_options(
    st: &Arc<AppState>,
    auth: &Authed,
    w: &str,
    target: crate::store::OptionsTarget,
    query: &str,
) -> ApiResult<Json<Value>> {
    let w = w.to_owned();
    let fail = |code: &str| Json(json!({ "options": [], "error": code }));
    let (w3, bot) = (w.clone(), target.bot.clone());
    let Some(sub) = st
        .read(&auth.org, move |s| sql(s).interaction_endpoint(&w3, &bot))
        .await?
    else {
        return Ok(fail("unavailable"));
    };
    let id = crate::auth::tokens::random_token(12);
    let body = json!({
        "id": id, "type": "interaction", "workspace": w,
        "time": st.clock.now_us() / 1_000_000,
        "data": {
            "type": "interaction", "interaction": id, "kind": "options_query",
            "user": target.user, "query": query,
            "conversation": (!target.conversation.is_empty()).then_some(&target.conversation),
            "form": target.message.is_none().then(|| json!({
                "callback": target.callback, "private_metadata": target.private_metadata,
                "view": target.view, "hash": target.hash, "depth": target.depth })),
            "message": target.message.map(|ts| json!({
                "conversation": target.conversation, "ts": ts, "hash": target.hash })),
            "action": { "id": target.action, "kind": target.kind },
        },
    });
    let limit = std::time::Duration::from_secs(protocol::views::OPTIONS_TIMEOUT_S);
    let answer = crate::automation::deliver::send_within(
        st,
        &sub.url,
        &sub.secret,
        &id,
        "interaction",
        &body,
        limit,
    )
    .await;
    Ok(match answer {
        Err(reason) if reason == "timeout" => fail("timeout"),
        Err(_) => fail("unavailable"),
        Ok(bytes) => match parse_options(&bytes) {
            Ok(options) => Json(json!({ "options": options })),
            Err(code) => fail(code),
        },
    })
}

pub async fn form_cancel(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, handle)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let w2 = w.clone();
    let out = st
        .commit(&auth.org, move |s| sql(s).cancel_form(&w2, &u, &handle))
        .await?
        .value;
    match out {
        FormOutcome::BotClosed(inv, events) => {
            for e in events {
                push(&st, &auth.org.org_id, &w, auth.user(), e);
            }
            // The person is done either way; a bot that is gone just misses it.
            let _ = deliver(&st, &auth, &w, &inv, "interaction").await;
        }
        FormOutcome::Bot(inv) => {
            let _ = deliver(&st, &auth, &w, &inv, "interaction").await;
        }
        _ => {}
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /responses/{handle}` with mode `modal`, `modal_errors`,
/// `modal_update` or `modal_push`.
#[allow(clippy::too_many_arguments)]
pub async fn respond_surface(
    st: &Arc<AppState>,
    auth: &Authed,
    w: &str,
    handle: String,
    mode: &str,
    modal: Option<Value>,
    errors: Option<Value>,
    view: Option<String>,
    hash: Option<String>,
) -> ApiResult<Json<Value>> {
    let (ws, bot) = (w.to_owned(), auth.user().to_owned());
    match mode {
        "modal" => {
            let m = modal.ok_or_else(|| ApiError::field("modal", "modal is required"))?;
            let (form, event) = st
                .commit(&auth.org, move |s| {
                    sql(s).open_modal(&ws, &bot, &handle, &m)
                })
                .await
                .map_err(modal_err)?
                .value;
            push(st, &auth.org.org_id, w, &form.user, event);
            Ok(Json(
                json!({ "ok": true, "view": form.view, "hash": form.hash }),
            ))
        }
        "modal_update" | "modal_push" => {
            let m = modal.ok_or_else(|| ApiError::field("modal", "modal is required"))?;
            let update = mode == "modal_update";
            let r = st
                .commit(&auth.org, move |s| {
                    if update {
                        sql(s).update_view(
                            &ws,
                            &bot,
                            view.as_deref(),
                            hash.as_deref(),
                            &m,
                            Some(&handle),
                        )
                    } else {
                        sql(s).push_view(&ws, &bot, view.as_deref(), &m, Some(&handle))
                    }
                })
                .await
                .map_err(modal_err)?
                .value;
            push(st, &auth.org.org_id, w, &r.user, r.event);
            Ok(Json(json!({ "ok": true, "view": r.view, "hash": r.hash })))
        }
        _ => {
            let e = errors.ok_or_else(|| ApiError::field("errors", "errors is required"))?;
            let (user, event) = st
                .commit(&auth.org, move |s| {
                    sql(s).modal_errors(&ws, &bot, &handle, &e)
                })
                .await?
                .value;
            push(st, &auth.org.org_id, w, &user, event);
            Ok(Json(json!({ "ok": true })))
        }
    }
}

#[derive(Deserialize)]
pub struct UpdateView {
    modal: Value,
    #[serde(default)]
    hash: Option<String>,
}

#[derive(Deserialize)]
pub struct PushView {
    modal: Value,
}

/// `PUT /views/{view}`: the bot replaces a view of its own.
pub async fn view_update(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, view)): P<(String, String)>,
    Body(req): Body<UpdateView>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let (bot, w2) = (auth.user().to_owned(), w.clone());
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).update_view(
                &w2,
                &bot,
                Some(&view),
                req.hash.as_deref(),
                &req.modal,
                None,
            )
        })
        .await
        .map_err(modal_err)?
        .value;
    push(&st, &auth.org.org_id, &w, &r.user, r.event);
    Ok(Json(json!({ "view": r.view, "hash": r.hash })))
}

/// `POST /views/{view}/push`: the bot opens a view on top of one of its own.
pub async fn view_push(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, view)): P<(String, String)>,
    Body(req): Body<PushView>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let (bot, w2) = (auth.user().to_owned(), w.clone());
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).push_view(&w2, &bot, Some(&view), &req.modal, None)
        })
        .await
        .map_err(modal_err)?
        .value;
    push(&st, &auth.org.org_id, &w, &r.user, r.event);
    Ok(Json(json!({ "view": r.view, "hash": r.hash })))
}

fn modal_err(e: crate::store::StoreError) -> ApiError {
    match e {
        crate::store::StoreError::InvalidRequest(m) => ApiError::field("modal", m),
        other => other.into(),
    }
}

// ---------------------------------------------------------------- home views

#[derive(Deserialize)]
pub struct PutHome {
    content: Content,
}

pub async fn home_put(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, bot)): P<(String, String)>,
    Body(req): Body<PutHome>,
) -> ApiResult<StatusCode> {
    put_home(st, auth, w, bot, None, req).await
}

pub async fn home_put_user(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, bot, user)): P<(String, String, String)>,
    Body(req): Body<PutHome>,
) -> ApiResult<StatusCode> {
    put_home(st, auth, w, bot, Some(user), req).await
}

async fn put_home(
    st: Arc<AppState>,
    auth: Authed,
    w: String,
    bot: String,
    user: Option<String>,
    req: PutHome,
) -> ApiResult<StatusCode> {
    let admin = auth.has_scope("admin");
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).put_home(&w, &u, admin, &bot, user.as_deref(), req.content)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn home_get(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, bot)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    let u = auth.user().to_owned();
    let (w2, b2) = (w.clone(), bot.clone());
    let (content, updated) = st
        .read(&auth.org, move |s| sql(s).get_home(&w2, &u, &b2))
        .await?;
    // Opening the view tells the bot, at most once per person every 10 s.
    if auth.user() != bot
        && take(
            &st,
            &auth.org.org_id,
            "home",
            &format!("{bot}:{}", auth.user()),
            1,
            0.1,
        )
        .is_ok()
    {
        let data = json!({ "type": "home_opened", "user": auth.user() });
        push(&st, &auth.org.org_id, &w, &bot, data.clone());
        // The bot's subscriptions hear it too.
        let (w3, b3) = (w.clone(), bot.clone());
        let queued = st
            .read(&auth.org, move |s| {
                let q = sql(s);
                if !q.has_listener(&b3, "home_opened")? {
                    return Ok(false);
                }
                q.enqueue_for_bot(&w3, &b3, "home_opened", &data)?;
                Ok(true)
            })
            .await;
        if queued.unwrap_or(false) {
            st.jobs.wake_org(&auth.org.org_id);
        }
    }
    Ok(Json(
        json!({ "bot": bot, "content": content, "updated": updated }),
    ))
}

#[derive(Deserialize, Default)]
pub struct Click {
    #[serde(default)]
    value: Option<String>,
}

pub async fn home_action(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, bot, action)): P<(String, String, String)>,
    OptJson(req): OptJson<Click>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    take(&st, &auth.org.org_id, "click", auth.user(), 10, 1.0)?;
    let u = auth.user().to_owned();
    let w2 = w.clone();
    let inv = st
        .commit(&auth.org, move |s| {
            sql(s).home_action(&w2, &u, &bot, &action, req.value.as_deref())
        })
        .await?
        .value;
    deliver(&st, &auth, &w, &inv, "interaction").await?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "interaction": inv.id }))))
}

// ---------------------------------------------------------------- shortcuts

#[derive(Deserialize)]
pub struct NewShortcut {
    id: String,
    kind: String,
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    bot: Option<String>,
}

pub async fn shortcut_register(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<NewShortcut>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let admin = auth.has_scope("admin");
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).register_shortcut(
                &w,
                &u,
                admin,
                req.bot.as_deref(),
                &req.id,
                &req.kind,
                &req.name,
                req.description.as_deref().unwrap_or(""),
            )
        })
        .await?;
    Ok((StatusCode::CREATED, Json(r.value)))
}

pub async fn shortcut_list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    let u = auth.user().to_owned();
    let v = st
        .read(&auth.org, move |s| sql(s).list_shortcuts(&w, &u))
        .await?;
    Ok(Json(json!({ "items": v })))
}

pub async fn shortcut_delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, bot, id)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    let admin = auth.has_scope("admin");
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).delete_shortcut(&w, &u, admin, &bot, &id)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
pub struct InvokeShortcut {
    #[serde(default)]
    conversation: Option<String>,
    #[serde(default)]
    message_ts: Option<u64>,
}

pub async fn shortcut_invoke(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, bot, id)): P<(String, String, String)>,
    OptJson(req): OptJson<InvokeShortcut>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    take(&st, &auth.org.org_id, "click", auth.user(), 10, 1.0)?;
    let u = auth.user().to_owned();
    let w2 = w.clone();
    let inv = st
        .commit(&auth.org, move |s| {
            sql(s).invoke_shortcut(
                &w2,
                &u,
                &bot,
                &id,
                req.conversation.as_deref(),
                req.message_ts,
            )
        })
        .await
        .map_err(|e| match e {
            crate::store::StoreError::InvalidRequest(m) => ApiError::invalid(m),
            other => other.into(),
        })?
        .value;
    deliver(&st, &auth, &w, &inv, "interaction").await?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "interaction": inv.id }))))
}

// ---------------------------------------------------------------- integrations

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewClient {
    name: String,
    #[serde(default)]
    description: Option<String>,
    redirect_uris: Vec<String>,
    scopes: Vec<String>,
    /// What the app may ask a member for (`status_write`, `search_read`,
    /// `post_as_user`, `conversations_read`).
    #[serde(default)]
    user_scopes: Vec<String>,
}

pub async fn client_create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<NewClient>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let loopback = st.config.deliveries.allow_http;
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).create_client(
                &w,
                &u,
                &req.name,
                req.description.as_deref().unwrap_or(""),
                &req.redirect_uris,
                &req.scopes,
                &req.user_scopes,
                loopback,
            )
        })
        .await?;
    let (row, secret) = r.value;
    let mut body = row.json();
    body["client_secret"] = json!(secret);
    Ok((StatusCode::CREATED, Json(body)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    approved: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchClient {
    scopes: Vec<String>,
}

/// `PATCH .../integrations/clients/{id}`: remove scopes from a client, its
/// installations and their tokens at once (adding needs a new approval).
pub async fn client_patch(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<PatchClient>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    let keep =
        crate::auth::pat::normalize(&req.scopes).map_err(|m| ApiError::field("scopes", m))?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).narrow_client_scopes(&w, &u, &id, &keep)
        })
        .await?;
    let (row, n) = r.value;
    for (t, code) in n.each() {
        st.fanout.close_device(&auth.org.org_id, t, code);
    }
    Ok(Json(row.json()))
}

/// `PUT .../integrations/clients/{id}/approval`: approve an app for members'
/// user tokens (9.13a).
pub async fn client_approval(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<Approval>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let id2 = id.clone();
    st.commit(&auth.org, move |s| {
        sql(s).set_client_approval(&w, &u, &id2, req.approved)
    })
    .await?;
    Ok(Json(json!({ "id": id, "approved": req.approved })))
}

pub async fn client_list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    let u = auth.user().to_owned();
    let rows = st
        .read(&auth.org, move |s| sql(s).list_clients(&w, &u))
        .await?;
    Ok(Json(
        json!({ "items": rows.iter().map(|c| c.json()).collect::<Vec<_>>() }),
    ))
}

pub async fn client_rotate(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let s2 = st
        .commit(&auth.org, move |s| sql(s).rotate_client_secret(&w, &u, &id))
        .await?
        .value;
    Ok(Json(json!({ "client_secret": s2 })))
}

fn close_tokens(st: &AppState, org: &str, toks: Vec<String>) {
    for t in toks {
        st.fanout
            .close_device(org, &t, protocol::CLOSE_TOKEN_REVOKED);
    }
}

pub async fn client_delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let toks = st
        .commit(&auth.org, move |s| sql(s).delete_client(&w, &u, &id))
        .await?
        .value;
    close_tokens(&st, &auth.org.org_id, toks);
    Ok(StatusCode::NO_CONTENT)
}

pub async fn integration_list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    let u = auth.user().to_owned();
    let admin = auth.has_scope("admin");
    let v = st
        .read(&auth.org, move |s| sql(s).list_integrations(&w, &u, admin))
        .await?;
    Ok(Json(json!({ "items": v })))
}

pub async fn integration_delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let admin = auth.has_scope("admin");
    let toks = st
        .commit(&auth.org, move |s| {
            sql(s).uninstall_integration(&w, &u, admin, &id)
        })
        .await?
        .value;
    close_tokens(&st, &auth.org.org_id, toks);
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- app steps

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewAppStep {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    inputs: Option<Value>,
    #[serde(default)]
    outputs: Option<Value>,
    #[serde(default)]
    bot: Option<String>,
}

pub async fn step_register(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<NewAppStep>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let admin = auth.has_scope("admin");
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    take(&st, &auth.org.org_id, "wfstep", auth.user(), 30, 1.0)?;
    let u = auth.user().to_owned();
    let (v, new) = st
        .commit(&auth.org, move |s| {
            sql(s).register_app_step(
                &w,
                &u,
                admin,
                req.bot.as_deref(),
                &req.name,
                req.description.as_deref().unwrap_or(""),
                &req.inputs.unwrap_or_else(|| json!([])),
                &req.outputs.unwrap_or_else(|| json!([])),
            )
        })
        .await?
        .value;
    Ok((
        if new {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(v),
    ))
}

pub async fn step_list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let items = st
        .read(&auth.org, move |s| sql(s).list_app_steps(&w, &u))
        .await?;
    Ok(Json(json!({ "items": items })))
}

pub async fn step_delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, bot, name)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    let admin = auth.has_scope("admin");
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).delete_app_step(&w, &u, admin, &bot, &name)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
pub struct StepAnswer {
    #[serde(default)]
    outputs: Option<Value>,
    #[serde(default)]
    error: Option<String>,
}

async fn step_answer(
    st: Arc<AppState>,
    auth: Authed,
    w: String,
    run: String,
    index: u64,
    fail: bool,
    req: StepAnswer,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    take(&st, &auth.org.org_id, "wfstep", auth.user(), 30, 1.0)?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        let outputs = req.outputs.unwrap_or_else(|| json!({}));
        let answer = if fail {
            crate::store::Answer::Fail(req.error.as_deref())
        } else {
            crate::store::Answer::Complete(&outputs)
        };
        sql(s).answer_app_step(&w, &u, &run, index, answer)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn step_complete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, run, index)): P<(String, String, u64)>,
    OptJson(req): OptJson<StepAnswer>,
) -> ApiResult<StatusCode> {
    step_answer(st, auth, w, run, index, false, req).await
}

pub async fn step_fail(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, run, index)): P<(String, String, u64)>,
    OptJson(req): OptJson<StepAnswer>,
) -> ApiResult<StatusCode> {
    step_answer(st, auth, w, run, index, true, req).await
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route(
            "/v1/workspaces/{w}/workflow-steps",
            get(step_list).post(step_register),
        )
        .route(
            "/v1/workspaces/{w}/workflow-steps/{bot}/{name}",
            delete(step_delete),
        )
        .route(
            "/v1/workspaces/{w}/workflow-runs/{run}/steps/{index}/complete",
            post(step_complete),
        )
        .route(
            "/v1/workspaces/{w}/workflow-runs/{run}/steps/{index}/fail",
            post(step_fail),
        )
        .route("/v1/workspaces/{w}/workflows", get(list).post(create))
        .route(
            "/v1/workspaces/{w}/workflows/{id}",
            get(get_one).patch(patch).delete(remove),
        )
        .route("/v1/workspaces/{w}/workflows/{id}/publish", post(publish))
        .route(
            "/v1/workspaces/{w}/workflows/{id}/unpublish",
            post(unpublish),
        )
        .route("/v1/workspaces/{w}/workflows/{id}/takeover", post(takeover))
        .route("/v1/workspaces/{w}/workflows/{id}/run", post(run))
        .route(
            "/v1/workspaces/{w}/workflows/{id}/webhook/rotate",
            post(rotate_hook),
        )
        .route("/v1/workspaces/{w}/workflows/{id}/versions", get(versions))
        .route("/v1/workspaces/{w}/workflows/{id}/runs", get(runs))
        .route("/v1/workspaces/{w}/workflows/{id}/runs/{run}", get(run_one))
        .route("/v1/workspaces/{w}/workflow-shortcuts", get(wf_shortcuts))
        .route("/v1/workflow-hooks/{secret}", post(hook))
        .route("/v1/workflow-hooks", post(hook_header))
        .route(
            "/v1/workspaces/{w}/forms/{handle}",
            post(form_submit).delete(form_cancel),
        )
        .route(
            "/v1/workspaces/{w}/forms/{handle}/actions/{action}",
            post(form_action),
        )
        .route(
            "/v1/workspaces/{w}/forms/{handle}/options",
            post(form_options),
        )
        .route(
            "/v1/workspaces/{w}/conversations/{c}/messages/{ts}/options",
            post(message_options),
        )
        .route("/v1/workspaces/{w}/views/{view}", put(view_update))
        .route("/v1/workspaces/{w}/views/{view}/push", post(view_push))
        .route(
            "/v1/workspaces/{w}/bots/{id}/home",
            get(home_get).put(home_put),
        )
        .route(
            "/v1/workspaces/{w}/bots/{id}/home/{user}",
            put(home_put_user),
        )
        .route(
            "/v1/workspaces/{w}/bots/{id}/home/actions/{action}",
            post(home_action),
        )
        .route(
            "/v1/workspaces/{w}/shortcuts",
            get(shortcut_list).post(shortcut_register),
        )
        .route(
            "/v1/workspaces/{w}/shortcuts/{bot}/{id}",
            delete(shortcut_delete),
        )
        .route(
            "/v1/workspaces/{w}/shortcuts/{bot}/{id}/invoke",
            post(shortcut_invoke),
        )
        .route(
            "/v1/workspaces/{w}/integrations/clients",
            get(client_list).post(client_create),
        )
        .route(
            "/v1/workspaces/{w}/integrations/clients/{id}/rotate",
            post(client_rotate),
        )
        .route(
            "/v1/workspaces/{w}/integrations/clients/{id}",
            delete(client_delete).patch(client_patch),
        )
        .route(
            "/v1/workspaces/{w}/integrations/clients/{id}/approval",
            put(client_approval),
        )
        .route("/v1/workspaces/{w}/integrations", get(integration_list))
        .route(
            "/v1/workspaces/{w}/integrations/{id}",
            delete(integration_delete),
        )
}
