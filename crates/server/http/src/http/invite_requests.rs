//! Invite requests (protocol 9.60.4).

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Value, json};

use super::auth::valid_email;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, P, Q};
use crate::auth::tokens::{random_token, sha256_hex};
use crate::state::AppState;
use crate::store::{NewInvite, sql};

#[derive(Deserialize)]
pub struct NewRequest {
    email: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    channels: Vec<String>,
}

pub async fn create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(b): Body<NewRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    let email = b.email.trim().to_lowercase();
    if !valid_email(&email) {
        return Err(ApiError::field("email", "That email address is not valid."));
    }
    let u = auth.user().to_owned();
    let r = st
        .commit_by(&auth, move |s| {
            sql(s).create_invite_request(&w, &u, &email, b.reason.trim(), &b.channels)
        })
        .await
        .map_err(|e| match e.code() {
            protocol::ErrorCode::TooLarge => ApiError::invalid("Too many invite requests today.")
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
    let admin = auth.has_scope("admin");
    let u = auth.user().to_owned();
    let state = q.state.unwrap_or_else(|| "pending".into());
    let mut items = st
        .read(&auth.org, move |s| {
            sql(s).list_invite_requests(&w, &u, admin, &state)
        })
        .await?;
    // Requesters' addresses show only to a token that may see addresses.
    if !auth.may_see_email() {
        for i in &mut items {
            if let Some(o) = i.as_object_mut() {
                o.remove("email");
            }
        }
    }
    Ok(Json(json!({ "items": items })))
}

pub async fn approve(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    // The body is optional: `{ "message": "..." }` adds a personal note.
    let b: Value = if body.iter().all(u8::is_ascii_whitespace) {
        Value::Null
    } else {
        serde_json::from_slice(&body)
            .map_err(|_| ApiError::invalid("Invalid JSON body: malformed JSON"))?
    };
    let message = super::auth::clean_invite_note(b["message"].as_str())?;
    let u = auth.user().to_owned();
    let (w2, u2, id2) = (w.clone(), u.clone(), id.clone());
    let req = st
        .read(&auth.org, move |s| {
            sql(s).pending_invite_request(&w2, &u2, &id2)
        })
        .await?;
    let email = req["email"].as_str().unwrap_or_default().to_owned();
    let token = random_token(32);
    let hash = sha256_hex(&token);
    let expires = st.auth.now_us() + st.auth.cfg.invite_ttl_s * 1_000_000;
    let (w3, u3, e3, n3) = (w.clone(), u.clone(), email.clone(), message.clone());
    let invite = st
        .commit_by(&auth, move |s| {
            sql(s).create_invite(&NewInvite {
                message: n3.as_deref(),
                workspace: &w3,
                email: Some(&e3),
                role: "member",
                token_hash: &hash,
                expires,
                max_uses: 1,
                created_by: &u3,
                ..Default::default()
            })
        })
        .await?
        .value;
    let iid = invite.id.clone();
    let done = st
        .commit_by(&auth, move |s| {
            sql(s).decide_invite_request(&w, &u, &id, true, None, Some(&iid))
        })
        .await;
    let done = done?;
    let mailer = st.auth.mailer();
    if mailer.enabled() {
        let url = format!("{}/invite/{token}", st.public_url(&auth.org.org_id));
        let l = crate::lang::for_mail(&st, &auth.org, None, Some(&email)).await;
        let _ = mailer.send_in(
            &auth.org.org_id,
            match message.as_deref() {
                Some(n) => crate::auth::templates::invite_with_note(l, &url, n),
                None => crate::auth::templates::invite(l, &url),
            }
            .to(email),
        );
    }
    Ok(Json(done.value))
}

#[derive(Deserialize, Default)]
pub struct DenyBody {
    note: Option<String>,
}

pub async fn deny(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(b): Body<DenyBody>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let done = st
        .commit_by(&auth, move |s| {
            sql(s).decide_invite_request(&w, &u, &id, false, b.note.as_deref(), None)
        })
        .await?;
    Ok(Json(done.value))
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/v1/workspaces/{w}/invite-requests", get(list).post(create))
        .route(
            "/v1/workspaces/{w}/invite-requests/{id}/approve",
            post(approve),
        )
        .route("/v1/workspaces/{w}/invite-requests/{id}/deny", post(deny))
}
