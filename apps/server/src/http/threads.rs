//! Thread inbox, follow and thread read state (protocol 8.4, 8.5).

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use parla_protocol::{MarkRead, Page, ThreadInboxItem};
use serde::Deserialize;

use super::error::ApiResult;
use super::extract::{Authed, Json as Body, P, Q};
use crate::state::AppState;

#[derive(Deserialize, Default)]
pub struct InboxParams {
    cursor: Option<String>,
    limit: Option<u32>,
}

pub async fn inbox(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Q(q): Q<InboxParams>,
) -> ApiResult<Json<Page<ThreadInboxItem>>> {
    let u = auth.user().to_owned();
    Ok(Json(
        st.read(&auth.org, move |s| {
            s.thread_inbox(&w, &u, q.cursor.as_deref(), q.limit)
        })
        .await?,
    ))
}

pub async fn follow(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, root)): P<(String, String, u64)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| s.follow_thread(&w, &u, &c, root))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn unfollow(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, root)): P<(String, String, u64)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| s.unfollow_thread(&w, &u, &c, root))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn mark_read(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c, root)): P<(String, String, u64)>,
    Body(req): Body<MarkRead>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    st.commit(&auth.org, move |s| {
        s.set_thread_read(&w, &u, &c, root, req.ts)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
