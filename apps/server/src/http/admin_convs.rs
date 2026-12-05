//! Conversation management beyond create and join (protocol 8.6):
//! `PATCH` and `DELETE` of a conversation and conversation groups.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use parla_protocol::{
    Conversation, CreateGroup, Group, Page, PatchConversation, PatchGroup, SetMemberRole,
};

use super::error::ApiResult;
use super::extract::{Authed, Json as Body, P};
use crate::state::AppState;
use crate::store::sql;

pub async fn patch(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
    Body(req): Body<PatchConversation>,
) -> ApiResult<Json<Conversation>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let admin_ok = auth.has_scope("admin");
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).patch_conversation_scoped(&w, &u, &c, req, admin_ok)
        })
        .await?;
    Ok(Json(r.value))
}

pub async fn patch_member_role(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, target)): P<(String, String, String)>,
    Body(req): Body<SetMemberRole>,
) -> ApiResult<Json<Conversation>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let admin_ok = auth.has_scope("admin");
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).set_member_role(&w, &u, &c, &target, &req.role, admin_ok)
        })
        .await?;
    Ok(Json(r.value))
}

pub async fn read_all(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<serde_json::Value>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| sql(s).mark_all_read(&w, &u))
        .await?;
    let (conversations, threads) = r.value;
    Ok(Json(
        serde_json::json!({ "conversations": conversations, "threads": threads }),
    ))
}

pub async fn notify_anyway(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts)): P<(String, String, u64)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).notify_anyway(&w, &u, &c, ts))
        .await?;
    st.jobs.wake_org(&auth.org.org_id);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(serde::Deserialize, Default)]
pub struct AdminChannelParams {
    query: Option<String>,
    kind: Option<String>,
    archived: Option<String>,
    sort: Option<String>,
    order: Option<String>,
    cursor: Option<String>,
    limit: Option<u32>,
}

/// `GET /admin/conversations`: every channel of the workspace, for admins.
pub async fn admin_list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    super::extract::Q(q): super::extract::Q<AdminChannelParams>,
) -> ApiResult<Json<Page<parla_protocol::AdminChannel>>> {
    super::admin::admin_scope(&auth)?;
    let u = auth.user().to_owned();
    let (items, next_cursor) = st
        .read(&auth.org, move |s| {
            sql(s).admin_channels(
                &w,
                &u,
                crate::store::AdminChannelQuery {
                    query: q.query.as_deref(),
                    kind: q.kind.as_deref(),
                    archived: q.archived.as_deref(),
                    sort: q.sort.as_deref(),
                    order: q.order.as_deref(),
                    cursor: q.cursor.as_deref(),
                    limit: q.limit,
                },
            )
        })
        .await?;
    Ok(Json(Page { items, next_cursor }))
}

pub async fn get_one(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
) -> ApiResult<Json<Conversation>> {
    let u = auth.user().to_owned();
    let storage = st.storage_for(&auth.org, &c);
    Ok(Json(
        st.read_on(&storage, move |s| s.get_conversation(&w, &u, &c))
            .await?,
    ))
}

pub async fn delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).delete_conversation(&w, &u, &c))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_groups(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Page<Group>>> {
    let u = auth.user().to_owned();
    let items = st
        .read(&auth.org, move |s| sql(s).conversation_groups(&w, &u))
        .await?;
    Ok(Json(Page {
        items,
        next_cursor: None,
    }))
}

pub async fn create_group(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<CreateGroup>,
) -> ApiResult<(StatusCode, Json<Group>)> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).create_conversation_group(&w, &u, &req.name, req.position)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(r.value)))
}

pub async fn patch_group(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, g)): P<(String, String)>,
    Body(req): Body<PatchGroup>,
) -> ApiResult<Json<Group>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).patch_conversation_group(&w, &u, &g, req)
        })
        .await?;
    Ok(Json(r.value))
}

pub async fn delete_group(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, g)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        sql(s).delete_conversation_group(&w, &u, &g)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    use axum::routing::get;
    axum::Router::new()
        .route(
            "/v1/workspaces/{w}/conversations/{c}",
            axum::routing::get(get_one).patch(patch).delete(delete),
        )
        .route("/v1/workspaces/{w}/admin/conversations", get(admin_list))
        .route("/v1/workspaces/{w}/read-all", axum::routing::post(read_all))
        .route(
            "/v1/workspaces/{w}/conversations/{c}/messages/{ts}/notify-anyway",
            axum::routing::post(notify_anyway),
        )
        .route(
            "/v1/workspaces/{w}/groups",
            get(list_groups).post(create_group),
        )
        .route(
            "/v1/workspaces/{w}/groups/{g}",
            axum::routing::patch(patch_group).delete(delete_group),
        )
}
