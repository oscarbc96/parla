//! Slash commands, response handles and interactive clicks (protocol 9.9.2,
//! 9.9.4). A bot's command is delivered to the bot (its socket and its
//! subscriptions); a built-in is carried out here with the caller's rights.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use protocol::{
    Content, ConversationPrefs, CreateReminder, Ephemeral, ErrorCode, Inline, PatchConversation,
    PostMessage, PutDnd, Status, TextStyle,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, OptJson, P};
use crate::ratelimit::{Class, Tier};
use crate::realtime::{BusMessage, WsKey};
use crate::services::policy;
use crate::state::AppState;
use crate::store::{BUILTINS, Invocation, Perms, Responded, StoreError, sql};
use parla_server_ext::MessageChange;

const SEC: u64 = 1_000_000;

/// Charges one use of a small private bucket; `429` when it is empty.
pub(super) fn take(
    st: &AppState,
    org: &str,
    kind: &str,
    subject: &str,
    burst: u32,
    per_s: f64,
) -> ApiResult<()> {
    let key = st
        .limiter
        .key(kind, Class::Write, &format!("{org}\u{0}{subject}"));
    st.limiter
        .take(
            key,
            Class::Write,
            Tier::new(burst, per_s),
            st.clock.now_us(),
        )
        .map_err(|l| {
            ApiError::new(
                ErrorCode::RateLimited,
                "Too many requests; wait and try again.",
            )
            .with_detail(json!({ "retry_after_s": l.retry_after_s }))
        })
}

/// Sends `data` as an ephemeral frame to one user's sockets.
pub(super) fn push(st: &AppState, org: &str, ws: &str, to: &str, data: Value) {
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

/// Delivers an invocation to its bot: the bot's own socket and its active
/// subscriptions. `503` when neither is listening.
pub(super) async fn deliver(
    st: &Arc<AppState>,
    auth: &Authed,
    ws: &str,
    inv: &Invocation,
    event: &'static str,
) -> ApiResult<()> {
    deliver_org(st, &auth.org, ws, inv, event).await
}

/// [`deliver`] for the engine, which has no caller.
pub(crate) async fn deliver_org(
    st: &Arc<AppState>,
    org: &parla_server_ext::OrgContext<dyn crate::store::Storage>,
    ws: &str,
    inv: &Invocation,
    event: &'static str,
) -> ApiResult<()> {
    let key = WsKey {
        org: org.org_id.clone(),
        ws: ws.to_owned(),
    };
    let live = st.fanout.is_live(&key, &inv.bot);
    let (w, b, data) = (ws.to_owned(), inv.bot.clone(), inv.data.clone());
    let queued = st
        .read(org, move |s| {
            let q = sql(s);
            if !q.has_listener(&b, event)? {
                return Ok(false);
            }
            q.enqueue_for_bot(&w, &b, event, &data)?;
            Ok(true)
        })
        .await?;
    if queued {
        st.jobs.wake_org(&org.org_id);
    }
    if live {
        push(st, &org.org_id, ws, &inv.bot, inv.data.clone());
    }
    if !live && !queued {
        return Err(ApiError::new(
            ErrorCode::Unavailable,
            "The bot is not listening right now.",
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------- registry

#[derive(Deserialize)]
pub struct NewCommand {
    name: String,
    description: String,
    #[serde(default)]
    usage: Option<String>,
    #[serde(default)]
    bot: Option<String>,
}

pub async fn register(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<NewCommand>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let admin = auth.has_scope("admin");
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).register_command(
                &w,
                &u,
                admin,
                req.bot.as_deref(),
                &req.name,
                &req.description,
                req.usage.as_deref().unwrap_or(""),
            )
        })
        .await?;
    Ok((StatusCode::CREATED, Json(r.value.json())))
}

pub async fn unregister(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, name)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    let admin = auth.has_scope("admin");
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).delete_command(&w, &u, admin, &name)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let rows = st
        .read(&auth.org, move |s| sql(s).list_commands(&w, &u))
        .await?;
    Ok(Json(
        json!({ "items": rows.iter().map(|r| r.json()).collect::<Vec<_>>() }),
    ))
}

// ---------------------------------------------------------------- invoking

#[derive(Deserialize)]
pub struct Invoke {
    conversation: String,
    #[serde(default)]
    thread_ts: Option<u64>,
    #[serde(default)]
    text: String,
}

pub async fn invoke(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, name)): P<(String, String)>,
    Body(req): Body<Invoke>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    let role = workspace_role(&st, &auth, &w).await?;
    let name = name.to_lowercase();
    take(&st, &auth.org.org_id, "invoke", auth.user(), 20, 2.0)?;
    if BUILTINS.iter().any(|(n, _, _)| *n == name) {
        let reply = builtin(&st, &auth, &w, &role, &name, &req).await?;
        let mut body = json!({ "ok": true });
        if let Some(r) = reply {
            body["reply"] = json!(r);
        }
        return Ok((StatusCode::OK, Json(body)));
    }
    let (w2, n2) = (w.clone(), name.clone());
    let bot = st
        .read(&auth.org, move |s| sql(s).command_bot(&w2, &n2))
        .await?;
    if bot.is_none() {
        return Err(ApiError::new(
            ErrorCode::NotFound,
            format!("There is no command named {name}."),
        )
        .with_detail(json!({ "command": name })));
    }
    let u = auth.user().to_owned();
    let max_text = st.config.limits.message_bytes as usize;
    let (w2, n2) = (w.clone(), name.clone());
    let inv = st
        .commit(&auth.org, move |s| {
            sql(s).invoke_bot_command(
                &w2,
                &u,
                &n2,
                &req.conversation,
                req.thread_ts,
                &req.text,
                max_text,
            )
        })
        .await?
        .value;
    deliver(&st, &auth, &w, &inv, "command_invoked").await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "invocation": inv.id, "deadline": inv.deadline })),
    ))
}

fn bad(m: &str) -> ApiError {
    ApiError::field("text", m)
}

fn perms_of(role: &str) -> Perms {
    policy::perms_for(role)
}

/// Carries out a built-in command with the caller's own rights.
async fn builtin(
    st: &Arc<AppState>,
    auth: &Authed,
    w: &str,
    role: &str,
    name: &str,
    req: &Invoke,
) -> ApiResult<Option<String>> {
    let (w, c, u) = (
        w.to_owned(),
        req.conversation.clone(),
        auth.user().to_owned(),
    );
    let text = req.text.trim().to_owned();
    let admin_ok = auth.has_scope("admin");
    let now = st.clock.now_us();
    match name {
        "me" | "shrug" => {
            let post = if name == "me" {
                if text.is_empty() {
                    return Err(bad("Say what you are doing."));
                }
                PostMessage {
                    content: Some(Content {
                        blocks: vec![protocol::Block::Paragraph {
                            inlines: vec![Inline::Text {
                                text: text.clone(),
                                style: TextStyle {
                                    italic: true,
                                    ..TextStyle::default()
                                },
                            }],
                        }],
                    }),
                    thread_root: req.thread_ts,
                    ..PostMessage::default()
                }
            } else {
                let body = if text.is_empty() {
                    "¯\\_(ツ)_/¯".to_owned()
                } else {
                    format!("{text} ¯\\_(ツ)_/¯")
                };
                PostMessage {
                    thread_root: req.thread_ts,
                    ..PostMessage::text(&body)
                }
            };
            st.policy_check(&auth.org.org_id, &w, &u, role, "post")?;
            let hctx = st.hook_ctx(&auth.org.org_id, &w, &c, &u);
            let post = st.hook_post(&hctx, post).await?;
            let perms = perms_of(role);
            let m = st
                .commit(&auth.org, move |s| {
                    s.post_message_as(&w, &u, &c, post, &perms)
                })
                .await?;
            st.hooks_after(hctx, MessageChange::Posted(m.value));
            Ok(None)
        }
        "topic" | "rename" | "archive" => {
            let mut patch = PatchConversation::default();
            match name {
                "topic" => patch.topic = Some(text),
                "rename" => {
                    if text.is_empty() {
                        return Err(bad("Give the new name."));
                    }
                    patch.name = Some(text.trim_start_matches('#').to_owned());
                }
                _ => patch.is_archived = Some(true),
            }
            st.commit(&auth.org, move |s| {
                sql(s).patch_conversation_scoped(&w, &u, &c, patch, admin_ok)
            })
            .await?;
            Ok(None)
        }
        "invite" => {
            let handle = text.trim_start_matches('@').to_owned();
            if handle.is_empty() {
                return Err(bad("Name the person: /invite @handle."));
            }
            let (w2, h2) = (w.clone(), handle);
            let target = st
                .read(&auth.org, move |s| sql(s).user_by_handle(&w2, &h2))
                .await?
                .ok_or_else(|| bad("Nobody has that handle."))?;
            let (w2, u2, c2) = (w.clone(), u.clone(), c.clone());
            let conv = st
                .read(&auth.org, move |s| s.get_conversation(&w2, &u2, &c2))
                .await?;
            if conv.kind.as_str() == "private" && !policy::policies_for(role).can("invite") {
                return Err(ApiError::new(
                    ErrorCode::Forbidden,
                    "Your role may not invite people to private channels.",
                )
                .with_policy("invite"));
            }
            st.commit(&auth.org, move |s| s.add_members(&w, &u, &c, &[target]))
                .await?;
            Ok(None)
        }
        "join" => {
            let name = text.trim_start_matches('#').trim().to_owned();
            if name.is_empty() {
                return Err(bad("Name the channel: /join #channel."));
            }
            let (w2, n2) = (w.clone(), name);
            let target = st
                .read(&auth.org, move |s| sql(s).channel_by_name(&w2, &n2))
                .await?
                .ok_or_else(|| bad("There is no public channel with that name."))?;
            st.commit(&auth.org, move |s| s.join_conversation(&w, &u, &target))
                .await?;
            Ok(None)
        }
        "remove" => {
            let handle = text.trim_start_matches('@').to_owned();
            if handle.is_empty() {
                return Err(bad("Name the person: /remove @handle."));
            }
            let (w2, h2) = (w.clone(), handle);
            let target = st
                .read(&auth.org, move |s| sql(s).user_by_handle(&w2, &h2))
                .await?
                .ok_or_else(|| bad("Nobody has that handle."))?;
            st.commit(&auth.org, move |s| s.remove_member(&w, &u, &c, &target))
                .await?;
            Ok(None)
        }
        "msg" => {
            let (who, body) = text.split_once(char::is_whitespace).unwrap_or((&text, ""));
            let (handle, body) = (
                who.trim_start_matches('@').to_owned(),
                body.trim().to_owned(),
            );
            if handle.is_empty() || body.is_empty() {
                return Err(bad("Use: /msg @handle <text>."));
            }
            let (w2, h2) = (w.clone(), handle);
            let target = st
                .read(&auth.org, move |s| sql(s).user_by_handle(&w2, &h2))
                .await?
                .ok_or_else(|| bad("Nobody has that handle."))?;
            let (w2, u2) = (w.clone(), u.clone());
            let dm = st
                .commit(&auth.org, move |s| s.open_direct(&w2, &u2, &[target]))
                .await?
                .value
                .id;
            st.policy_check(&auth.org.org_id, &w, &u, role, "post")?;
            let hctx = st.hook_ctx(&auth.org.org_id, &w, &dm, &u);
            let post = st.hook_post(&hctx, PostMessage::text(&body)).await?;
            let perms = perms_of(role);
            let m = st
                .commit(&auth.org, move |s| {
                    s.post_message_as(&w, &u, &dm, post, &perms)
                })
                .await?;
            st.hooks_after(hctx, MessageChange::Posted(m.value));
            Ok(None)
        }
        "leave" => {
            st.commit(&auth.org, move |s| s.leave_conversation(&w, &u, &c))
                .await?;
            Ok(None)
        }
        "mute" => {
            let on = !matches!(text.as_str(), "off" | "unmute");
            let prefs = ConversationPrefs {
                is_muted: Some(on),
                ..ConversationPrefs::default()
            };
            st.commit(&auth.org, move |s| s.set_prefs(&w, &u, &c, prefs))
                .await?;
            Ok(None)
        }
        "who" => {
            let (w2, u2, c2) = (w.clone(), u.clone(), c.clone());
            let ids = st
                .read(&auth.org, move |s| s.conversation_members(&w2, &u2, &c2))
                .await?;
            let handles = st
                .read(&auth.org, move |s| {
                    let mut out = vec![];
                    for id in ids {
                        out.push(format!("@{}", s.get_user(&id)?.handle));
                    }
                    Ok(out)
                })
                .await?;
            Ok(Some(handles.join(", ")))
        }
        "remind" => {
            let (secs, what) = parse_reminder(&text)?;
            let req = CreateReminder {
                text: what,
                at: now + secs * SEC,
                recurrence: None,
                user: None,
                message: None,
                conversation: None,
                idempotency_key: None,
            };
            st.commit(&auth.org, move |s| sql(s).create_reminder(&w, &u, req))
                .await?;
            st.jobs.wake_org(&auth.org.org_id);
            Ok(None)
        }
        "dnd" => {
            let until = match text.as_str() {
                "off" | "" => None,
                n => {
                    let m: u64 = n
                        .parse()
                        .ok()
                        .filter(|m| (1..=7 * 24 * 60).contains(m))
                        .ok_or_else(|| bad("Give minutes, or off."))?;
                    Some(now + m * 60 * SEC)
                }
            };
            let put = PutDnd {
                snooze_until: Some(until),
                schedule: None,
                ..PutDnd::default()
            };
            st.commit(&auth.org, move |s| sql(s).put_dnd(&u, put))
                .await?;
            Ok(None)
        }
        "status" => {
            let status = if matches!(text.as_str(), "" | "clear") {
                None
            } else {
                if text.chars().count() > 100 {
                    return Err(bad("A status is at most 100 characters."));
                }
                Some(Status {
                    emoji: String::new(),
                    text,
                    expires: None,
                })
            };
            st.commit(&auth.org, move |s| sql(s).set_status(&u, status))
                .await?;
            st.people.expiry.notify_one();
            Ok(None)
        }
        "away" => {
            let away = !matches!(text.as_str(), "off" | "auto" | "back");
            let u2 = u.clone();
            st.read(&auth.org, move |s| {
                sql(s).set_presence_setting(&u2, if away { "away" } else { "auto" })
            })
            .await?;
            st.people.presence.away_changed(&auth.org.org_id, &u, away);
            Ok(None)
        }
        _ => Err(ApiError::new(
            ErrorCode::NotFound,
            "There is no such command.",
        )),
    }
}

/// `in <n> <minutes|hours|days> <what>`: seconds and the text.
fn parse_reminder(text: &str) -> ApiResult<(u64, String)> {
    let usage = "Use: /remind in 10 minutes <what>.";
    let mut it = text.splitn(4, char::is_whitespace);
    let (Some("in"), Some(n), Some(unit), Some(what)) =
        (it.next(), it.next(), it.next(), it.next())
    else {
        return Err(bad(usage));
    };
    let n: u64 = n.parse().map_err(|_| bad(usage))?;
    let unit = match unit {
        "minute" | "minutes" | "min" | "mins" => 60,
        "hour" | "hours" => 3600,
        "day" | "days" => 86_400,
        _ => return Err(bad(usage)),
    };
    let what = what.trim();
    if n == 0 || n > 366 || what.is_empty() {
        return Err(bad(usage));
    }
    Ok((n * unit, what.to_owned()))
}

// ---------------------------------------------------------------- answering

#[derive(Deserialize)]
pub struct Respond {
    mode: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    content: Option<Content>,
    #[serde(default)]
    modal: Option<Value>,
    #[serde(default)]
    errors: Option<Value>,
    #[serde(default)]
    view: Option<String>,
    #[serde(default)]
    hash: Option<String>,
}

pub async fn respond(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, handle)): P<(String, String)>,
    Body(req): Body<Respond>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    let role = workspace_role(&st, &auth, &w).await?;
    if matches!(
        req.mode.as_str(),
        "modal" | "modal_errors" | "modal_update" | "modal_push"
    ) {
        let mode = req.mode.clone();
        return super::flows::respond_surface(
            &st, &auth, &w, handle, &mode, req.modal, req.errors, req.view, req.hash,
        )
        .await;
    }
    let perms = perms_of(&role);
    let bot = auth.user().to_owned();
    let w2 = w.clone();
    let mut req = req;
    // In-channel answers and updates are posts and edits like any other:
    // policy, before hooks, then the commit and the after hooks.
    let mut hctx = None;
    if matches!(req.mode.as_str(), "in_channel" | "update") {
        let (w3, b3, h3) = (w.clone(), bot.clone(), handle.clone());
        let target = st
            .read(&auth.org, move |s| sql(s).response_target(&w3, &b3, &h3))
            .await?;
        let ctx = st.hook_ctx(&auth.org.org_id, &w, &target.conversation, &bot);
        if req.mode == "in_channel" {
            st.policy_check(&auth.org.org_id, &w, &bot, &role, "post")?;
            let post = PostMessage {
                content: req.content.take(),
                text: req.text.take(),
                thread_root: target.thread_root,
                ..PostMessage::default()
            };
            let post = st.hook_post(&ctx, post).await?;
            req.content = post.content;
            req.text = post.text;
        } else if target.kind == "interaction" {
            st.policy_check(&auth.org.org_id, &w, &bot, &role, "edit")?;
            let (w3, b3, c3, ts) = (
                w.clone(),
                bot.clone(),
                target.conversation.clone(),
                target.message_ts,
            );
            let current = st
                .read(&auth.org, move |s| s.get_message(&w3, &b3, &c3, ts))
                .await?;
            let edit = protocol::EditMessage {
                content: req.content.take(),
                text: req.text.take(),
            };
            let edit = st.hook_edit(&ctx, &current, edit).await?;
            req.content = edit.content;
            req.text = edit.text;
        }
        hctx = Some(ctx);
    }
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).respond(&w2, &bot, &handle, &req.mode, req.text, req.content, &perms)
        })
        .await?
        .value;
    if let Some(ctx) = hctx {
        match &r {
            Responded::Posted(m) => st.hooks_after(ctx, MessageChange::Posted(m.clone())),
            Responded::Edited(m) => st.hooks_after(ctx, MessageChange::Edited(m.clone())),
            Responded::Ephemeral { .. } => {}
        }
    }
    if let Responded::Ephemeral {
        conversation,
        thread_root,
        user,
        bot,
        text,
        content,
    } = r
    {
        push(
            &st,
            &auth.org.org_id,
            &w,
            &user.clone(),
            json!({
                "type": "ephemeral_message", "conversation": conversation,
                "thread_root": thread_root, "bot": bot, "text": text, "content": content,
            }),
        );
    }
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------- clicks

#[derive(Deserialize, Default)]
pub struct Click {
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    values: Option<Vec<String>>,
}

pub async fn click(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts, action)): P<(String, String, u64, String)>,
    OptJson(req): OptJson<Click>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    take(&st, &auth.org.org_id, "click", auth.user(), 10, 1.0)?;
    let u = auth.user().to_owned();
    // A message a workflow asked with: the first click continues its run.
    let (w1, u1, c1, a1) = (w.clone(), u.clone(), c.clone(), action.clone());
    let wf = st
        .commit(&auth.org, move |s| {
            sql(s).click_workflow_button(&w1, &u1, &c1, ts, &a1)
        })
        .await?
        .value;
    if let crate::store::ButtonClick::Continued(run) = wf {
        return Ok((StatusCode::ACCEPTED, Json(json!({ "run": run }))));
    }
    let w2 = w.clone();
    let inv = st
        .commit(&auth.org, move |s| {
            sql(s).click_action(
                &w2,
                &u,
                &c,
                ts,
                &action,
                req.value.as_deref(),
                req.values.as_deref(),
            )
        })
        .await
        .map_err(|e| match e {
            StoreError::InvalidRequest(m) if m.starts_with("unsupported:") => {
                ApiError::new(ErrorCode::Unsupported, "That message cannot answer clicks.")
            }
            other => other.into(),
        })?
        .value;
    deliver(&st, &auth, &w, &inv, "interaction").await?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "interaction": inv.id }))))
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/v1/workspaces/{w}/commands", get(list).post(register))
        .route("/v1/workspaces/{w}/commands/{name}", delete(unregister))
        .route("/v1/workspaces/{w}/commands/{name}/invoke", post(invoke))
        .route("/v1/workspaces/{w}/responses/{handle}", post(respond))
        .route(
            "/v1/workspaces/{w}/conversations/{c}/messages/{ts}/actions/{action}",
            post(click),
        )
}
