//! App approval requests: members ask for an integration, admins decide.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Value, json};

use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, P, Q};
use crate::state::AppState;
use crate::store::sql;

#[derive(Deserialize)]
pub struct NewRequest {
    client: String,
    scopes: Option<Vec<String>>,
    #[serde(default)]
    reason: String,
}

pub async fn create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(b): Body<NewRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| {
            sql(s).create_integration_request(
                &w,
                &u,
                &b.client,
                b.scopes.as_deref(),
                b.reason.trim(),
            )
        })
        .await
        .map_err(|e| match e.code() {
            protocol::ErrorCode::TooLarge => ApiError::invalid("Too many app requests today.")
                .status(StatusCode::TOO_MANY_REQUESTS),
            _ => ApiError::from(e),
        })?;
    Ok((StatusCode::CREATED, Json(r.value)))
}

#[derive(Deserialize, Default)]
pub struct ListParams {
    state: Option<String>,
}

pub async fn list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<ListParams>,
) -> ApiResult<Json<Value>> {
    let u = auth.user().to_owned();
    let admin = auth.has_scope("admin");
    let state = q.state.unwrap_or_else(|| "pending".into());
    let items = st
        .read(&auth.org, move |s| {
            sql(s).list_integration_requests(&w, &u, admin, &state)
        })
        .await?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Deserialize, Default)]
pub struct DecideBody {
    scopes: Option<Vec<String>>,
    note: Option<String>,
}

async fn decide(
    st: Arc<AppState>,
    auth: Authed,
    w: String,
    id: String,
    approve: bool,
    b: DecideBody,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let done = st
        .commit(&auth.org, move |s| {
            sql(s).decide_integration_request(
                &w,
                &u,
                &id,
                approve,
                b.scopes.as_deref(),
                b.note.as_deref(),
            )
        })
        .await?;
    // An approval can end as denied: the requester's access ended meanwhile.
    if done.value["state"] == "approved" {
        st.auth
            .log("integration_request_approved", &[("by", auth.user())]);
    }
    Ok(Json(done.value))
}

pub async fn approve(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(b): Body<DecideBody>,
) -> ApiResult<Json<Value>> {
    decide(st, auth, w, id, true, b).await
}

pub async fn deny(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(b): Body<DecideBody>,
) -> ApiResult<Json<Value>> {
    decide(st, auth, w, id, false, DecideBody { scopes: None, ..b }).await
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route(
            "/v1/workspaces/{w}/integrations/requests",
            get(list).post(create),
        )
        .route(
            "/v1/workspaces/{w}/integrations/requests/{id}/approve",
            post(approve),
        )
        .route(
            "/v1/workspaces/{w}/integrations/requests/{id}/deny",
            post(deny),
        )
}
