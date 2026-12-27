//! Outgoing event subscriptions (protocol 9.9.3).

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Value, json};

use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, P};
use crate::auth::tokens::random_token;
use crate::state::AppState;
use crate::store::{SUB_EVENTS, sql};

fn new_secret() -> String {
    format!("whsec_{}", random_token(32))
}

fn check_events(auth: &Authed, events: &[String]) -> ApiResult<()> {
    if events.is_empty() {
        return Err(ApiError::field("events", "Name at least one event type."));
    }
    if events.iter().any(|e| !SUB_EVENTS.contains(&e.as_str())) {
        return Err(ApiError::field("events", "An event type is not known."));
    }
    // A token asks for the read scope that covers what it listens to (§9.9.6).
    if auth
        .principal
        .device_id
        .starts_with(crate::auth::pat::ID_PREFIX)
        && let Some(need) = events
            .iter()
            .map(|e| crate::store::event_scope(e))
            .find(|s| !auth.has_scope(s))
    {
        return Err(ApiError::new(
            protocol::ErrorCode::Forbidden,
            format!("This token lacks the `{need}` scope its events need."),
        )
        .with_detail(json!({ "scope": need })));
    }
    Ok(())
}

/// Posts a signed challenge to `url` and expects it back.
async fn verify_url(st: &AppState, url: &str, secret: &str) -> ApiResult<()> {
    let challenge = random_token(16);
    let body = json!({ "type": "url_verification", "challenge": challenge });
    let answer =
        crate::automation::deliver::send(st, url, secret, "verify", "url_verification", &body)
            .await
            .map_err(|_| ApiError::field("url", "The address could not be verified."))?;
    let echoed = serde_json::from_slice::<Value>(&answer)
        .ok()
        .and_then(|v| v["challenge"].as_str().map(str::to_owned));
    if echoed.as_deref() != Some(challenge.as_str()) {
        return Err(ApiError::field(
            "url",
            "The address did not answer the challenge.",
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct NewSub {
    url: String,
    #[serde(default)]
    events: Vec<String>,
    #[serde(default)]
    bot: Option<String>,
    #[serde(default)]
    include_bots: bool,
}

pub async fn create(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(req): Body<NewSub>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    check_events(&auth, &req.events)?;
    let u = auth.user().to_owned();
    let admin = auth.has_scope("admin");
    let (w2, bot) = (w.clone(), req.bot.clone());
    let bot = st
        .read(&auth.org, move |s| {
            sql(s).subscription_bot(&w2, &u, admin, bot.as_deref())
        })
        .await?;
    let secret = new_secret();
    verify_url(&st, &req.url, &secret).await?;
    let (secret2, url, events) = (secret.clone(), req.url.clone(), req.events.clone());
    let by = auth.user().to_owned();
    let include_bots = req.include_bots;
    let row = st
        .commit_by(&auth, move |s| {
            sql(s).create_subscription(&w, &by, &bot, &url, &events, &secret2, include_bots)
        })
        .await?
        .value;
    let mut body = row.json();
    body["secret"] = json!(secret);
    Ok((StatusCode::CREATED, Json(body)))
}

pub async fn list(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let admin = auth.has_scope("admin");
    let rows = st
        .read(&auth.org, move |s| sql(s).list_subscriptions(&w, &u, admin))
        .await?;
    Ok(Json(
        json!({ "items": rows.iter().map(|r| r.json()).collect::<Vec<_>>() }),
    ))
}

#[derive(Deserialize)]
pub struct PatchSub {
    #[serde(default)]
    events: Option<Vec<String>>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    enabled: Option<bool>,
}

pub async fn patch(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<PatchSub>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    if let Some(e) = &req.events {
        check_events(&auth, e)?;
    }
    let u = auth.user().to_owned();
    let admin = auth.has_scope("admin");
    let (w2, u2, i2) = (w.clone(), u.clone(), id.clone());
    let current = st
        .read(&auth.org, move |s| {
            sql(s).get_subscription(&w2, &u2, admin, &i2)
        })
        .await?;
    if let Some(url) = &req.url {
        verify_url(&st, url, &current.secret).await?;
    }
    let row = st
        .commit_by(&auth, move |s| {
            sql(s).patch_subscription(
                &w,
                &u,
                admin,
                &id,
                req.events.as_deref(),
                req.url.as_deref(),
                req.enabled,
            )
        })
        .await?
        .value;
    Ok(Json(row.json()))
}

pub async fn delete(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let admin = auth.has_scope("admin");
    st.commit_by(&auth, move |s| {
        sql(s).delete_subscription(&w, &u, admin, &id)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn rotate(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    workspace_role(&st, &auth, &w).await?;
    let u = auth.user().to_owned();
    let admin = auth.has_scope("admin");
    let secret = new_secret();
    let s2 = secret.clone();
    let row = st
        .commit_by(&auth, move |s| {
            sql(s).rotate_subscription(&w, &u, admin, &id, &s2)
        })
        .await?
        .value;
    let mut body = row.json();
    body["secret"] = json!(secret);
    Ok(Json(body))
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/v1/workspaces/{w}/subscriptions", get(list).post(create))
        .route(
            "/v1/workspaces/{w}/subscriptions/{id}",
            axum::routing::patch(patch).delete(delete),
        )
        .route("/v1/workspaces/{w}/subscriptions/{id}/rotate", post(rotate))
}
