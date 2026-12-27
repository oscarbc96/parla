//! Scheduled messages and reminders (protocol 9.4).

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use parla_server_ext::MessageChange;
use protocol::{
    CreateReminder, CreateScheduled, ErrorCode, Message, Page, PatchScheduled, Reminder, Scheduled,
    SnoozeReminder,
};

use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, OptJson, P};
use crate::realtime::FanoutLive;
use crate::services::jobs::hook_scheduled;
use crate::services::policy;
use crate::state::AppState;
use crate::store::{LiveRef, StoreError, sql};

/// A bad time names its field.
fn timed(e: StoreError) -> ApiError {
    match e {
        StoreError::InvalidRequest(m) if m.starts_with("post_at ") => ApiError::field("post_at", m),
        StoreError::InvalidRequest(m) if m.starts_with("at ") => ApiError::field("at", m),
        other => other.into(),
    }
}

pub async fn scheduled_list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Page<Scheduled>>> {
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| sql(s).list_scheduled(&w, &u))
            .await?,
    ))
}

pub async fn scheduled_create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<CreateScheduled>,
) -> ApiResult<(StatusCode, Json<Scheduled>)> {
    auth.require_write()?;
    if req.message.content.is_none() && req.message.text.is_none() && req.message.files.is_empty() {
        return Err(ApiError::field(
            "text",
            "A message needs `text` or `content`.",
        ));
    }
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| sql(s).create_scheduled(&w, &u, req))
        .await
        .map_err(timed)?;
    st.jobs.wake_org(&auth.org.org_id);
    Ok((StatusCode::CREATED, Json(r.value)))
}

pub async fn scheduled_patch(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<PatchScheduled>,
) -> ApiResult<Json<Scheduled>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| sql(s).patch_scheduled(&w, &u, &id, req))
        .await
        .map_err(timed)?;
    st.jobs.wake_org(&auth.org.org_id);
    Ok(Json(r.value))
}

pub async fn scheduled_delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).delete_scheduled(&w, &u, &id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Sends the scheduled message now, as a normal post.
pub async fn scheduled_send(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    OptJson(_): OptJson<serde_json::Value>,
) -> ApiResult<(StatusCode, Json<Message>)> {
    auth.require_write()?;
    let role = workspace_role(&st, &auth, &w).await?;
    let mut perms = policy::perms_for(&role);
    perms.live = Some(LiveRef(Arc::new(FanoutLive {
        fanout: st.fanout.clone(),
        org: auth.org.org_id.clone(),
        presence: st.people.presence.clone(),
    })));
    let u = auth.user().to_owned();
    let mut hctx = None;
    if st.has_hooks() {
        let (w2, u2, id2) = (w.clone(), u.clone(), id.clone());
        let own = st
            .read(&auth.org, move |s| {
                sql(s).own_scheduled_post(&w2, &u2, &id2)
            })
            .await?;
        // Not the caller's, or gone: the send below says so.
        if let Some((conv, post)) = own {
            let ctx = st.hook_ctx(&auth.org.org_id, &w, &conv, &u);
            hook_scheduled(&st, &auth.org, &id, &ctx, post).await??;
            hctx = Some(ctx);
        }
    }
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).send_scheduled_now(&w, &u, &id, &perms)
        })
        .await?;
    if let Some(ctx) = hctx {
        st.hooks_after(ctx, MessageChange::Posted(r.value.clone()));
    }
    Ok((StatusCode::CREATED, Json(r.value)))
}

#[derive(serde::Deserialize)]
pub struct ReminderQuery {
    set: Option<String>,
}

pub async fn reminders_list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    axum::extract::Query(q): axum::extract::Query<ReminderQuery>,
) -> ApiResult<Json<Page<Reminder>>> {
    let u = auth.user().to_owned();
    let by_me = match q.set.as_deref() {
        None => false,
        Some("by_me") => true,
        Some(_) => {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "set is by_me or absent",
            ));
        }
    };
    Ok(Json(
        st.read(&auth.org, move |s| sql(s).list_reminders(&w, &u, by_me))
            .await?,
    ))
}

pub async fn reminder_create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<CreateReminder>,
) -> ApiResult<(StatusCode, Json<Reminder>)> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    // Reminders for other people or channels are a way to reach them.
    if req.user.as_deref().is_some_and(|t| t != u) || req.conversation.is_some() {
        super::commands::take(&st, &auth.org.org_id, "remind_other", &u, 30, 0.1)?;
    }
    let r = st
        .commit(&auth.org, move |s| sql(s).create_reminder(&w, &u, req))
        .await
        .map_err(timed)?;
    st.jobs.wake_org(&auth.org.org_id);
    Ok((StatusCode::CREATED, Json(r.value)))
}

pub async fn reminder_complete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    OptJson(_): OptJson<serde_json::Value>,
) -> ApiResult<Json<Reminder>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| sql(s).complete_reminder(&w, &u, &id))
        .await?;
    Ok(Json(r.value))
}

pub async fn reminder_snooze(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<SnoozeReminder>,
) -> ApiResult<Json<Reminder>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).snooze_reminder(&w, &u, &id, req.at)
        })
        .await
        .map_err(timed)?;
    st.jobs.wake_org(&auth.org.org_id);
    Ok(Json(r.value))
}

pub async fn reminder_delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).delete_reminder(&w, &u, &id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    use axum::routing::{delete, get, patch, post};
    axum::Router::new()
        .route(
            "/v1/workspaces/{w}/scheduled",
            get(scheduled_list).post(scheduled_create),
        )
        .route(
            "/v1/workspaces/{w}/scheduled/{id}",
            patch(scheduled_patch).delete(scheduled_delete),
        )
        .route(
            "/v1/workspaces/{w}/scheduled/{id}/send",
            post(scheduled_send),
        )
        .route(
            "/v1/workspaces/{w}/reminders",
            get(reminders_list).post(reminder_create),
        )
        .route("/v1/workspaces/{w}/reminders/{id}", delete(reminder_delete))
        .route(
            "/v1/workspaces/{w}/reminders/{id}/complete",
            post(reminder_complete),
        )
        .route(
            "/v1/workspaces/{w}/reminders/{id}/snooze",
            post(reminder_snooze),
        )
}
