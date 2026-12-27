//! Sign-in records and the integration log (protocol 9.62).

use std::sync::Arc;

use axum::extract::State;
use axum::routing::get;
use serde::Deserialize;
use serde_json::Value;

use super::error::ApiResult;
use super::extract::{Authed, P, Q};
use crate::state::AppState;
use crate::store::sql;

#[derive(Deserialize, Default)]
pub struct PageQuery {
    limit: Option<u32>,
    cursor: Option<String>,
    kind: Option<String>,
}

/// `GET /v1/me/sign-ins`: the caller's own sign-ins, newest first.
pub async fn mine(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    Q(q): Q<PageQuery>,
) -> ApiResult<axum::Json<Value>> {
    let u = auth.user().to_owned();
    let v = st
        .read(&auth.org, move |s| {
            sql(s).own_sign_ins(&u, q.limit, q.cursor.as_deref())
        })
        .await?;
    Ok(axum::Json(v))
}

/// `GET /v1/workspaces/{w}/members/{u}/sign-ins`.
pub async fn of_member(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, target)): P<(String, String)>,
    Q(q): Q<PageQuery>,
) -> ApiResult<axum::Json<Value>> {
    // Another member's sign-ins (addresses and devices) are administration.
    if target != auth.user() {
        super::admin::admin_scope(&auth)?;
    }
    let actor = auth.user().to_owned();
    let v = st
        .read(&auth.org, move |s| {
            sql(s).member_sign_ins(&w, &actor, &target, q.limit, q.cursor.as_deref())
        })
        .await?;
    Ok(axum::Json(v))
}

/// `GET /v1/workspaces/{w}/integration-log`.
pub async fn integration_log(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<PageQuery>,
) -> ApiResult<axum::Json<Value>> {
    let actor = auth.user().to_owned();
    let v = st
        .read(&auth.org, move |s| {
            sql(s).integration_log(&w, &actor, q.kind.as_deref(), q.limit, q.cursor.as_deref())
        })
        .await?;
    Ok(axum::Json(v))
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/v1/me/sign-ins", get(mine))
        .route("/v1/workspaces/{w}/members/{u}/sign-ins", get(of_member))
        .route("/v1/workspaces/{w}/integration-log", get(integration_log))
}
