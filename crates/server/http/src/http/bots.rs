//! Bot users, their tokens and automatic replies (protocol 9.9.1, 9.9.5).

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use protocol::ErrorCode;
use serde::Deserialize;
use serde_json::{Value, json};

use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, P};
use crate::auth::pat;
use crate::auth::tokens::{random_token, sha256_hex};
use crate::state::AppState;
use crate::store::{PatRow, sql};

const SEC: u64 = 1_000_000;

fn pat_json(p: &PatRow) -> Value {
    json!({
        "id": p.id, "name": p.name, "prefix": p.prefix, "scopes": p.scopes,
        "created": p.created, "expires": p.expires, "last_used": p.last_used,
    })
}

/// Bots and their tokens are managed by people, never by a bot's own token.
fn human(auth: &Authed) -> ApiResult<()> {
    auth.require_write()?;
    if auth.principal.device_id.starts_with(pat::ID_PREFIX)
        && !auth.has_scope("admin")
        && !auth.has_scope("chat_write")
    {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "This token's scope does not allow changes.",
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct NewBot {
    handle: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    avatar_file: Option<String>,
}

pub async fn create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<NewBot>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    human(&auth)?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let name = req.display_name.unwrap_or_else(|| req.handle.clone());
    let r = st
        .commit_by(&auth, move |s| {
            sql(s).create_bot(
                &w,
                &u,
                &req.handle,
                &name,
                req.description.as_deref().unwrap_or(""),
                req.avatar_file.as_deref(),
            )
        })
        .await?;
    Ok((StatusCode::CREATED, Json(r.value.json())))
}

pub async fn list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    let admin = auth.has_scope("admin");
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let rows = st
        .read(&auth.org, move |s| sql(s).list_bots(&w, &u, admin))
        .await?;
    Ok(Json(
        json!({ "items": rows.iter().map(|b| b.json()).collect::<Vec<_>>() }),
    ))
}

pub async fn get_one(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    let admin = auth.has_scope("admin");
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let b = st
        .read(&auth.org, move |s| sql(s).get_bot(&w, &u, admin, &id))
        .await?;
    Ok(Json(b.json()))
}

#[derive(Deserialize)]
pub struct PatchBot {
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default, with = "protocol::nullable")]
    avatar_file: Option<Option<String>>,
    /// Scopes to keep: every token of the bot loses the others at once.
    #[serde(default)]
    scopes: Option<Vec<String>>,
}

pub async fn patch(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<PatchBot>,
) -> ApiResult<Json<Value>> {
    let admin = auth.has_scope("admin");
    human(&auth)?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    if let Some(keep) = &req.scopes {
        let keep = pat::normalize(keep).map_err(|m| ApiError::field("scopes", m))?;
        let (w2, u2, i2) = (w.clone(), u.clone(), id.clone());
        let r = st
            .commit_by(&auth, move |s| {
                sql(s).narrow_bot_scopes(&w2, &u2, admin, &i2, &keep)
            })
            .await?;
        // A token that lives on with fewer scopes loses its sockets too: they
        // were opened under scopes it no longer has.
        for (t, code) in r.value.each() {
            st.fanout.close_device(&auth.org.org_id, t, code);
        }
    }
    let r = st
        .commit_by(&auth, move |s| {
            sql(s).patch_bot(
                &w,
                &u,
                admin,
                &id,
                req.display_name.as_deref(),
                req.description.as_deref(),
                req.avatar_file.as_ref().map(Option::as_deref),
            )
        })
        .await?;
    Ok(Json(r.value.json()))
}

pub async fn delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    let admin = auth.has_scope("admin");
    human(&auth)?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let id2 = id.clone();
    let tokens = {
        let (w2, u2, i2) = (w.clone(), u.clone(), id.clone());
        st.read(&auth.org, move |s| {
            sql(s).list_bot_tokens(&w2, &u2, admin, &i2)
        })
        .await?
    };
    st.commit_by(&auth, move |s| sql(s).delete_bot(&w, &u, admin, &id2))
        .await?;
    for t in tokens {
        st.fanout
            .close_device(&auth.org.org_id, &t.id, protocol::CLOSE_TOKEN_REVOKED);
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- tokens

/// The scopes of a bot token made without `scopes`: every read but email,
/// and the writes that change no files and no user groups.
pub const DEFAULT_SCOPES: [&str; 21] = [
    "history_read",
    "channels_read",
    "channels_manage",
    "chat_write",
    "reactions_read",
    "reactions_write",
    "pins_read",
    "pins_write",
    "users_read",
    "usergroups_read",
    "files_read",
    "reminders_write",
    "emoji_read",
    "dnd_read",
    "views_write",
    "workflow_steps",
    "lists_read",
    "lists_write",
    "documents_write",
    "emoji_write",
    "profile_write",
];

#[derive(Deserialize)]
pub struct NewToken {
    name: String,
    /// Omitted: [`DEFAULT_SCOPES`] (P 9.9.1).
    #[serde(default)]
    scopes: Option<Vec<String>>,
    #[serde(default)]
    expires_in_s: Option<u64>,
}

pub async fn token_create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<NewToken>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let admin = auth.has_scope("admin");
    human(&auth)?;
    workspace_role(&st, &auth, &w).await?;
    {
        let (w2, u2, i2) = (w.clone(), auth.user().to_owned(), id.clone());
        st.read(&auth.org, move |s| sql(s).get_bot(&w2, &u2, admin, &i2))
            .await?;
    }
    let requested = req
        .scopes
        .unwrap_or_else(|| DEFAULT_SCOPES.iter().map(|s| (*s).to_owned()).collect());
    let scopes = pat::normalize(&requested).map_err(|m| ApiError::field("scopes", m))?;
    if scopes.iter().any(|s| s == "admin") {
        return Err(ApiError::field(
            "scopes",
            "A bot token cannot be an admin token.",
        ));
    }
    // A token hands out only what it holds (a session or an admin token hands
    // out anything but `admin`).
    let names: Vec<&str> = scopes.iter().map(String::as_str).collect();
    auth.require_named(&names)?;
    let expires = match req.expires_in_s {
        None => None,
        Some(s) if (60..=366 * 24 * 3600).contains(&s) => Some(st.clock.now_us() + s * SEC),
        Some(_) => {
            return Err(ApiError::field(
                "expires_in_s",
                "The lifetime is 60 seconds to 366 days.",
            ));
        }
    };
    let token = format!("{}{}", pat::TOKEN_PREFIX, random_token(32));
    let shown = token[..pat::SHOWN_PREFIX].to_owned();
    let hash = sha256_hex(&token);
    let u = auth.user().to_owned();
    let row = st
        .commit_by(&auth, move |s| {
            sql(s).create_bot_token(
                &w, &u, admin, &id, &req.name, &shown, &hash, &scopes, expires,
            )
        })
        .await?
        .value;
    let mut body = pat_json(&row);
    body["token"] = json!(token);
    Ok((StatusCode::CREATED, Json(body)))
}

pub async fn token_list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    let admin = auth.has_scope("admin");
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let rows = st
        .read(&auth.org, move |s| {
            sql(s).list_bot_tokens(&w, &u, admin, &id)
        })
        .await?;
    Ok(Json(
        json!({ "items": rows.iter().map(pat_json).collect::<Vec<_>>() }),
    ))
}

pub async fn token_revoke(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, tid)): P<(String, String, String)>,
) -> ApiResult<StatusCode> {
    let admin = auth.has_scope("admin");
    human(&auth)?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let t2 = tid.clone();
    st.commit_by(&auth, move |s| {
        sql(s).revoke_bot_token(&w, &u, admin, &id, &t2)
    })
    .await?;
    // `tokens_revoked` may be queued for the app's subscriptions.
    st.jobs.wake_org(&auth.org.org_id);
    st.fanout
        .close_device(&auth.org.org_id, &tid, protocol::CLOSE_TOKEN_REVOKED);
    Ok(StatusCode::NO_CONTENT)
}

pub async fn token_rotate(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id, tid)): P<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    let admin = auth.has_scope("admin");
    human(&auth)?;
    workspace_role(&st, &auth, &w).await?;
    let token = format!("{}{}", pat::TOKEN_PREFIX, random_token(32));
    let shown = token[..pat::SHOWN_PREFIX].to_owned();
    let hash = sha256_hex(&token);
    let u = auth.user().to_owned();
    let t2 = tid.clone();
    let row = st
        .commit_by(&auth, move |s| {
            sql(s).rotate_bot_token(&w, &u, admin, &id, &t2, &shown, &hash)
        })
        .await?
        .value;
    st.fanout
        .close_device(&auth.org.org_id, &tid, protocol::CLOSE_TOKEN_REVOKED);
    let mut body = pat_json(&row);
    body["token"] = json!(token);
    Ok(Json(body))
}

// ---------------------------------------------------------------- automatic replies

#[derive(Deserialize)]
pub struct NewRule {
    phrase: String,
    reply: String,
}

#[derive(Deserialize)]
pub struct PatchRule {
    #[serde(default)]
    phrase: Option<String>,
    #[serde(default)]
    reply: Option<String>,
}

pub async fn rules_list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let items = st
        .read(&auth.org, move |s| sql(s).list_auto_replies(&w, &u))
        .await?;
    Ok(Json(json!({ "items": items })))
}

pub async fn rule_create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<NewRule>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let v = st
        .read(&auth.org, move |s| {
            sql(s).create_auto_reply(&w, &u, &req.phrase, &req.reply)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(v)))
}

pub async fn rule_patch(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<PatchRule>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let v = st
        .read(&auth.org, move |s| {
            sql(s).patch_auto_reply(&w, &u, &id, req.phrase.as_deref(), req.reply.as_deref())
        })
        .await?;
    Ok(Json(v))
}

pub async fn rule_delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    st.read(&auth.org, move |s| sql(s).delete_auto_reply(&w, &u, &id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn takeover(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    human(&auth)?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let r = st
        .commit_by(&auth, move |s| sql(s).takeover_bot(&w, &u, &id))
        .await?;
    Ok(Json(r.value.json()))
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/v1/workspaces/{w}/bots", get(list).post(create))
        .route(
            "/v1/workspaces/{w}/bots/{id}",
            get(get_one).patch(patch).delete(delete),
        )
        .route("/v1/workspaces/{w}/bots/{id}/takeover", post(takeover))
        .route(
            "/v1/workspaces/{w}/bots/{id}/tokens",
            get(token_list).post(token_create),
        )
        .route(
            "/v1/workspaces/{w}/bots/{id}/tokens/{tid}",
            axum::routing::delete(token_revoke),
        )
        .route(
            "/v1/workspaces/{w}/bots/{id}/tokens/{tid}/rotate",
            post(token_rotate),
        )
        .route(
            "/v1/workspaces/{w}/auto-replies",
            get(rules_list).post(rule_create),
        )
        .route(
            "/v1/workspaces/{w}/auto-replies/{id}",
            axum::routing::patch(rule_patch).delete(rule_delete),
        )
}
