//! Message activity: how many members have seen a message, and who.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use serde_json::Value;

use super::error::ApiResult;
use super::extract::{Authed, P};
use crate::state::AppState;
use crate::store::sql;

pub async fn seen(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, conv, ts)): P<(String, String, u64)>,
) -> ApiResult<Json<Value>> {
    let u = auth.user().to_owned();
    let v = st
        .read(&auth.org, move |s| sql(s).message_seen(&w, &u, &conv, ts))
        .await?;
    Ok(Json(v))
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    axum::Router::new().route(
        "/v1/workspaces/{w}/conversations/{c}/messages/{ts}/seen",
        axum::routing::get(seen),
    )
}
