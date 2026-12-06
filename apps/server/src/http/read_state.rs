//! Counts and per-conversation notification preferences (protocol 8.5, 8.6).

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use parla_protocol::{Conversation, ConversationPrefs, CountsEntry};

use super::error::ApiResult;
use super::extract::{Authed, Json as Body, P};
use crate::state::AppState;

pub async fn counts(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Vec<CountsEntry>>> {
    let u = auth.user().to_owned();
    Ok(Json(st.read(&auth.org, move |s| s.counts(&w, &u)).await?))
}

pub async fn set_prefs(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, c)): P<(String, String)>,
    Body(req): Body<ConversationPrefs>,
) -> ApiResult<Json<Conversation>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let r = st
        .commit(&auth.org, move |s| s.set_prefs(&w, &u, &c, req))
        .await?;
    Ok(Json(r.value))
}
