//! Apps acting for a user: the member's list of grants, revoking them, and
//! the administrators' view of a workspace's grants (protocol 9.13a).

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{delete, get};
use serde::Deserialize;
use serde_json::{Value, json};

use super::error::ApiResult;
use super::extract::{Authed, P, Q};
use crate::state::AppState;
use crate::store::sql;

#[derive(Deserialize, Default)]
pub struct ListQuery {
    client: Option<String>,
    user: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
}

/// `GET /v1/me/app-grants`.
pub async fn mine(State(st): State<Arc<AppState>>, auth: Authed) -> ApiResult<Json<Value>> {
    let u = auth.user().to_owned();
    let items = st
        .read(&auth.org, move |s| sql(s).own_app_grants(&u))
        .await?;
    Ok(Json(json!({ "items": items })))
}

/// `DELETE /v1/me/app-grants/{id}`.
pub async fn revoke_mine(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(id): P<String>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let admin = auth.has_scope("admin");
    st.commit(&auth.org, move |s| {
        sql(s).revoke_app_grant(&u, admin, &id, None)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/workspaces/{w}/app-grants`.
pub async fn list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<ListQuery>,
) -> ApiResult<Json<Value>> {
    let u = auth.user().to_owned();
    let v = st
        .read(&auth.org, move |s| {
            sql(s).workspace_app_grants(
                &w,
                &u,
                q.client.as_deref(),
                q.user.as_deref(),
                q.limit,
                q.cursor.as_deref(),
            )
        })
        .await?;
    Ok(Json(v))
}

/// `DELETE /v1/workspaces/{w}/app-grants/{id}`.
pub async fn revoke(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let admin = auth.has_scope("admin");
    st.commit(&auth.org, move |s| {
        sql(s).revoke_app_grant(&u, admin, &id, Some(&w))
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/v1/me/app-grants", get(mine))
        .route("/v1/me/app-grants/{id}", delete(revoke_mine))
        .route("/v1/workspaces/{w}/app-grants", get(list))
        .route("/v1/workspaces/{w}/app-grants/{id}", delete(revoke))
}
