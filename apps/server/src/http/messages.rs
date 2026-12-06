//! Message, read-state, typing and thread endpoints (protocol 8.1 to 8.5).

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use parla_protocol::{
    AroundPage, EditMessage, Ephemeral, ErrorCode, HistoryPage, HistoryQuery, MarkRead, Message,
    PostMessage, ThreadQuery, TypingRequest,
};
use serde::Deserialize;
use serde_json::Value;

use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, OptJson, P, Q, RawJson};
use crate::realtime::{BusMessage, FanoutLive, WsKey};
use crate::services::policy;
use crate::state::AppState;
use crate::store::{LiveRef, Perms};
use parla_server_ext::MessageChange;

/// The role's permissions plus the presence `@here` is resolved against.
fn perms_with_presence(st: &AppState, auth: &Authed, role: &str) -> Perms {
    let mut perms = policy::perms_for(role);
    perms.live = Some(LiveRef(Arc::new(FanoutLive {
        fanout: st.fanout.clone(),
        org: auth.org.org_id.clone(),
        presence: st.people.presence.clone(),
    })));
    perms
}

#[derive(Deserialize, Default)]
pub struct HistoryParams {
    before: Option<u64>,
    after: Option<u64>,
    around: Option<u64>,
    limit: Option<u32>,
}

pub async fn history(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
    Q(q): Q<HistoryParams>,
) -> ApiResult<Json<serde_json::Value>> {
    let u = auth.user().to_owned();
    let storage = st.storage_for(&auth.org, &c);
    let v = if let Some(around) = q.around {
        let page: AroundPage = st
            .read_on(&storage, move |s| {
                s.history_around(&w, &u, &c, around, q.limit)
            })
            .await?;
        serde_json::to_value(page)
    } else {
        let hq = HistoryQuery {
            before: q.before,
            after: q.after,
            around: None,
            limit: q.limit,
        };
        let page: HistoryPage = st
            .read_on(&storage, move |s| s.history(&w, &u, &c, &hq))
            .await?;
        serde_json::to_value(page)
    };
    Ok(Json(v.map_err(|_| {
        ApiError::new(ErrorCode::ServerError, "Internal server error.")
    })?))
}

pub async fn get(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts)): P<(String, String, u64)>,
) -> ApiResult<Json<Message>> {
    let u = auth.user().to_owned();
    let storage = st.storage_for(&auth.org, &c);
    Ok(Json(
        st.read_on(&storage, move |s| s.get_message(&w, &u, &c, ts))
            .await?,
    ))
}

pub async fn post(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
    RawJson(body): RawJson,
) -> ApiResult<(StatusCode, Json<Message>)> {
    auth.require_write()?;
    let bad = |e: serde_json::Error| ApiError::invalid(format!("Invalid JSON body: {e}"));
    let extras: parla_protocol::PostExtras = serde_json::from_value(body.clone()).map_err(bad)?;
    let req: PostMessage = serde_json::from_value(body).map_err(bad)?;
    if req.content.is_none()
        && req.text.is_none()
        && req.files.is_empty()
        && extras.forwarded.is_none()
    {
        return Err(ApiError::field(
            "text",
            "A message needs `text` or `content`.",
        ));
    }
    // An app posting for a member may write text, never read through the
    // member's access: no forwarding, no files of theirs, no drafts.
    if auth.is_user_token()
        && (extras.forwarded.is_some() || !req.files.is_empty() || extras.draft_id.is_some())
    {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "An app token may post text only: not forwarded messages, files or drafts.",
        )
        .with_detail(serde_json::json!({ "scope": "" })));
    }
    let role = workspace_role(&st, &auth, &w).await?;
    st.policy_check(&auth.org.org_id, &w, auth.user(), &role, "post")?;
    let hctx = st.hook_ctx(&auth.org.org_id, &w, &c, auth.user());
    let req = st.hook_post(&hctx, req).await?;
    let perms = perms_with_presence(&st, &auth, &role);
    let u = auth.user().to_owned();
    let storage = st.storage_for(&auth.org, &c);
    let m = st
        .commit_on(&auth.org, storage, move |s| {
            if extras == parla_protocol::PostExtras::default() {
                s.post_message_as(&w, &u, &c, req, &perms)
            } else {
                crate::store::sql(s).post_message_ext(&w, &u, &c, req, &perms, &extras)
            }
        })
        .await?;
    st.hooks_after(hctx, MessageChange::Posted(m.value.clone()));
    Ok((StatusCode::CREATED, Json(m.value)))
}

pub async fn edit(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts)): P<(String, String, u64)>,
    RawJson(body): RawJson,
) -> ApiResult<Json<Message>> {
    auth.require_write()?;
    // Absent leaves a field alone and `null` clears it (protocol 6.1); a
    // message cannot lose its content, so `null` is refused.
    let obj = body
        .as_object()
        .ok_or_else(|| ApiError::invalid("The body must be a JSON object."))?;
    for f in ["content", "text"] {
        if obj.get(f).is_some_and(Value::is_null) {
            return Err(ApiError::field(f, "A message's content cannot be cleared."));
        }
    }
    let edit: EditMessage = serde_json::from_value(body)
        .map_err(|_| ApiError::invalid("A field has the wrong type."))?;
    if edit.content.is_none() && edit.text.is_none() {
        return Err(ApiError::field("text", "Nothing to change."));
    }
    let role = workspace_role(&st, &auth, &w).await?;
    st.policy_check(&auth.org.org_id, &w, auth.user(), &role, "edit")?;
    let hctx = st.hook_ctx(&auth.org.org_id, &w, &c, auth.user());
    let storage = st.storage_for(&auth.org, &c);
    let edit = if st.has_hooks() {
        let (w2, u2, c2) = (w.clone(), auth.user().to_owned(), c.clone());
        let current = st
            .read_on(&storage, move |s| s.get_message(&w2, &u2, &c2, ts))
            .await?;
        st.hook_edit(&hctx, &current, edit).await?
    } else {
        edit
    };
    let perms = perms_with_presence(&st, &auth, &role);
    let u = auth.user().to_owned();
    let m = st
        .commit_on(&auth.org, storage, move |s| {
            s.edit_message(&w, &u, &c, ts, edit, &perms)
        })
        .await?;
    st.hooks_after(hctx, MessageChange::Edited(m.value.clone()));
    Ok(Json(m.value))
}

pub async fn delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts)): P<(String, String, u64)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let role = workspace_role(&st, &auth, &w).await?;
    st.policy_check(&auth.org.org_id, &w, auth.user(), &role, "delete")?;
    let hctx = st.hook_ctx(&auth.org.org_id, &w, &c, auth.user());
    let storage = st.storage_for(&auth.org, &c);
    if st.has_hooks() {
        let (w2, u2, c2) = (w.clone(), auth.user().to_owned(), c.clone());
        let current = st
            .read_on(&storage, move |s| s.get_message(&w2, &u2, &c2, ts))
            .await?;
        st.hook_delete(&hctx, &current).await?;
    }
    let perms = policy::perms_for(&role);
    let u = auth.user().to_owned();
    st.commit_on(&auth.org, storage, move |s| {
        s.delete_message(&w, &u, &c, ts, &perms)
    })
    .await?;
    st.hooks_after(hctx, MessageChange::Deleted { ts });
    Ok(StatusCode::NO_CONTENT)
}

pub async fn mark_read(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
    Body(req): Body<MarkRead>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| s.set_read_marker(&w, &u, &c, req.ts))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
pub struct ThreadParams {
    after: Option<u64>,
    limit: Option<u32>,
}

pub async fn thread(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, root)): P<(String, String, u64)>,
    Q(q): Q<ThreadParams>,
) -> ApiResult<Json<HistoryPage>> {
    let u = auth.user().to_owned();
    let tq = ThreadQuery {
        after: q.after,
        limit: q.limit,
    };
    let storage = st.storage_for(&auth.org, &c);
    Ok(Json(
        st.read_on(&storage, move |s| s.thread_replies(&w, &u, &c, root, &tq))
            .await?,
    ))
}

pub async fn typing(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
    OptJson(req): OptJson<TypingRequest>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let user = auth.user().to_owned();
    let (w2, u2, c2) = (w.clone(), user.clone(), c.clone());
    let members = st
        .read(&auth.org, move |s| s.conversation_members(&w2, &u2, &c2))
        .await?;
    if !members.contains(&user) {
        return Err(ApiError::new(
            ErrorCode::NotMember,
            "You are not in this conversation.",
        ));
    }
    if !st.people.typing_allowed(st.clock.now_us(), &w, &c, &user) {
        // At most one signal per user and conversation every 3 s: drop silently.
        return Ok(StatusCode::NO_CONTENT);
    }
    st.bus.publish(BusMessage::Ephemeral {
        key: WsKey {
            org: auth.org.org_id.clone(),
            ws: w,
        },
        audience: members,
        exclude: Some(user.clone()),
        event: Ephemeral::Typing {
            conversation: c,
            user,
            thread_root: req.thread_root,
        },
    });
    Ok(StatusCode::NO_CONTENT)
}
