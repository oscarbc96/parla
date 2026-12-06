//! Reactions (protocol 8.3).

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;

use super::error::ApiResult;
use super::extract::{Authed, P, Q};
use crate::state::AppState;
use crate::store::sql;
use axum::Json;
use parla_protocol::{Page, Reactor};

#[derive(serde::Deserialize, Default)]
pub struct ReactorParams {
    limit: Option<u32>,
    cursor: Option<String>,
}

/// Everyone who reacted with the emoji, oldest first.
pub async fn list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts, emoji)): P<(String, String, u64, String)>,
    Q(q): Q<ReactorParams>,
) -> ApiResult<Json<Page<Reactor>>> {
    let u = auth.user().to_owned();
    let storage = st.storage_for(&auth.org, &c);
    Ok(Json(
        st.read_on(&storage, move |s| {
            sql(s).list_reactors(&w, &u, &c, ts, &emoji, q.cursor.as_deref(), q.limit)
        })
        .await
        .map_err(emoji_field)?,
    ))
}

pub async fn add(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts, emoji)): P<(String, String, u64, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let storage = st.storage_for(&auth.org, &c);
    st.commit_on(&auth.org, storage, move |s| {
        s.add_reaction(&w, &u, &c, ts, &emoji)
    })
    .await
    .map_err(emoji_field)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, ts, emoji)): P<(String, String, u64, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let storage = st.storage_for(&auth.org, &c);
    st.commit_on(&auth.org, storage, move |s| {
        s.remove_reaction(&w, &u, &c, ts, &emoji)
    })
    .await
    .map_err(emoji_field)?;
    Ok(StatusCode::NO_CONTENT)
}

/// A bad emoji names its field in `detail.field`.
fn emoji_field(e: crate::store::StoreError) -> super::error::ApiError {
    match e {
        crate::store::StoreError::InvalidRequest(m) if m.starts_with("emoji ") => {
            super::error::ApiError::field("emoji", m)
        }
        other => other.into(),
    }
}
