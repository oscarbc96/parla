//! Push device registration (protocol 9.60.3).

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{delete, get};
use serde::Deserialize;
use serde_json::{Value, json};

use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, P};
use crate::state::AppState;
use crate::store::{StoreError, sql};

fn require_push(st: &AppState) -> ApiResult<()> {
    if st.features.push().enabled() {
        Ok(())
    } else {
        Err(ApiError::new(
            parla_protocol::ErrorCode::Unsupported,
            "This server does not send push notifications.",
        )
        .status(StatusCode::UNPROCESSABLE_ENTITY))
    }
}

#[derive(Deserialize)]
pub struct Register {
    platform: String,
    token: String,
    app_id: String,
    locale: Option<String>,
    device_class: String,
}

async fn first_ws(st: &AppState, auth: &Authed) -> ApiResult<String> {
    let u = auth.user().to_owned();
    Ok(st
        .read(&auth.org, move |s| {
            for w in s.list_workspaces()? {
                if s.workspace_role(&w.id, &u)?.is_some() {
                    return Ok(w.id);
                }
            }
            Err(StoreError::NotFound("workspace".into()))
        })
        .await?)
}

pub async fn register(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    Body(b): Body<Register>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    require_push(&st)?;
    auth.require_write()?;
    let ws = first_ws(&st, &auth).await?;
    let u = auth.user().to_owned();
    let dev = auth.principal.device_id.clone();
    let (v, created) = st
        .read(&auth.org, move |s| {
            sql(s).register_push_device(
                &ws,
                &u,
                &b.platform,
                &b.token,
                &b.app_id,
                b.locale.as_deref(),
                &b.device_class,
                &dev,
            )
        })
        .await?;
    Ok((
        if created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(v),
    ))
}

pub async fn list(State(st): State<Arc<AppState>>, auth: Authed) -> ApiResult<Json<Value>> {
    require_push(&st)?;
    let u = auth.user().to_owned();
    let items = st
        .read(&auth.org, move |s| sql(s).list_push_devices(&u))
        .await?;
    Ok(Json(json!({ "items": items })))
}

pub async fn remove(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(id): P<String>,
) -> ApiResult<StatusCode> {
    require_push(&st)?;
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| sql(s).delete_push_device(&u, &id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/v1/me/push-devices", get(list).post(register))
        .route("/v1/me/push-devices/{id}", delete(remove))
}
