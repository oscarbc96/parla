//! Other credentials: personal access tokens and incoming
//! webhooks (protocol 5.5).

use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use protocol::{Content, ErrorCode};
use serde::Deserialize;
use serde_json::{Value, json};

use super::auth::ClientIp;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body_, OrgOnly, P};
use crate::auth::pat;
use crate::auth::tokens::{ct_eq_str, random_token, sha256_hex};
use crate::state::AppState;
use crate::store::{NewPat, PatRow, Perms, WebhookRow, sql};

const SEC: u64 = 1_000_000;

// ---------------------------------------------------------------- personal access tokens

fn pat_json(p: &PatRow) -> Value {
    json!({
        "id": p.id, "name": p.name, "prefix": p.prefix, "scopes": p.scopes,
        "created": p.created, "expires": p.expires, "last_used": p.last_used,
    })
}

pub async fn list_tokens(State(st): State<Arc<AppState>>, auth: Authed) -> ApiResult<Json<Value>> {
    let u = auth.user().to_owned();
    let rows = st.read(&auth.org, move |s| sql(s).list_pats(&u)).await?;
    Ok(Json(
        json!({ "items": rows.iter().map(pat_json).collect::<Vec<_>>() }),
    ))
}

#[derive(Deserialize)]
pub struct NewToken {
    name: String,
    #[serde(default)]
    scopes: Vec<String>,
    expires_in_s: Option<u64>,
    /// Asked again while the organisation limits the session lifetime.
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    code: Option<String>,
}

pub async fn create_token(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    ClientIp(ip): ClientIp,
    Body_(req): Body_<NewToken>,
) -> Result<(StatusCode, Json<Value>), Response> {
    if auth.principal.device_id.starts_with(pat::ID_PREFIX) {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "A personal access token cannot create tokens.",
        )
        .into_response());
    }
    auth.require_write().map_err(IntoResponse::into_response)?;
    // An organisation that caps sessions caps what a session can mint: a
    // token then needs an expiry inside the session lifetime and a fresh
    // proof of who is asking (password, else a second-factor code), so a
    // session near its end cannot leave a token that outlives it. Bot and
    // integration tokens are made by admins on other routes and are not
    // touched.
    let lifetime = st
        .read(&auth.org, |s| sql(s).session_lifetime_s())
        .await
        .map_err(|e| ApiError::from(e).into_response())?;
    if let Some(life) = lifetime {
        match req.expires_in_s {
            None => {
                return Err(ApiError::field(
                    "expires_in_s",
                    "This organisation limits sessions: a token needs a lifetime.",
                )
                .into_response());
            }
            Some(s) if s > life => {
                return Err(ApiError::field(
                    "expires_in_s",
                    format!("This organisation limits sessions: at most {life} seconds."),
                )
                .into_response());
            }
            Some(_) => {}
        }
        super::auth::require_reauth(&st, &auth, req.password.as_deref(), req.code.as_deref())
            .await?;
    }
    mint_token(&st, &auth, req, ip)
        .await
        .map_err(IntoResponse::into_response)
}

async fn mint_token(
    st: &Arc<AppState>,
    auth: &Authed,
    req: NewToken,
    source_ip: Option<std::net::IpAddr>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = req.name.trim().to_owned();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(ApiError::field("name", "The name is 1 to 100 characters."));
    }
    let scopes = pat::normalize(&req.scopes).map_err(|m| ApiError::field("scopes", m))?;
    let u = auth.user().to_owned();
    if scopes.iter().any(|s| s == "admin") {
        // A session hands out no more than it holds.
        if !auth.has_scope("admin") {
            return Err(ApiError::new(
                ErrorCode::Forbidden,
                "Only a session with the admin scope can create admin tokens.",
            )
            .with_detail(json!({ "scope": "admin" })));
        }
        let u2 = u.clone();
        let (is_admin, allowed) = st
            .read(&auth.org, move |s| sql(s).admin_token_allowed(&u2))
            .await?;
        if !is_admin {
            return Err(ApiError::new(
                ErrorCode::Forbidden,
                "Only admins can create admin tokens.",
            )
            .with_detail(json!({ "scope": "admin" })));
        }
        if !allowed {
            return Err(ApiError::new(
                ErrorCode::Forbidden,
                "This organisation does not allow admin tokens.",
            )
            .with_policy("allow_admin_tokens"));
        }
    }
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
    let row = st
        .commit(&auth.org, move |s| {
            sql(s).create_pat(&NewPat {
                user: &u,
                name: &name,
                prefix: &shown,
                hash: &hash,
                scopes: &scopes,
                expires,
                source_ip,
            })
        })
        .await?
        .value;
    let mut body = pat_json(&row);
    body["token"] = json!(token);
    Ok((StatusCode::CREATED, Json(body)))
}

pub async fn revoke_token(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    ClientIp(ip): ClientIp,
    P(id): P<String>,
) -> ApiResult<StatusCode> {
    if auth.principal.device_id.starts_with(pat::ID_PREFIX) {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "A personal access token cannot manage tokens.",
        ));
    }
    auth.require_write()?;
    let u = auth.user().to_owned();
    let id2 = id.clone();
    st.commit(&auth.org, move |s| sql(s).revoke_pat(&u, &id2, ip))
        .await?;
    st.fanout
        .close_device(&auth.org.org_id, &id, protocol::CLOSE_TOKEN_REVOKED);
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- webhooks

fn hook_json(h: &WebhookRow) -> Value {
    json!({
        "id": h.id, "conversation": h.conversation, "name": h.name,
        "avatar_url": h.avatar_url, "can_broadcast": h.can_broadcast,
        "created_by": h.created_by, "created": h.created, "last_used": h.last_used,
    })
}

fn hook_url(st: &AppState, org: &str, id: &str, secret: &str) -> String {
    format!("{}/v1/hooks/{id}/{secret}", st.public_url(org))
}

#[derive(Deserialize)]
pub struct NewHook {
    conversation: String,
    name: String,
    avatar_file: Option<String>,
    #[serde(default)]
    can_broadcast: bool,
}

pub async fn create_hook(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body_(req): Body_<NewHook>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let admin = auth.has_scope("admin");
    let secret = random_token(32);
    let hash = sha256_hex(&secret);
    let c = st
        .commit(&auth.org, move |s| {
            sql(s).create_webhook(
                &w,
                &u,
                admin,
                &req.conversation,
                &req.name,
                req.avatar_file.as_deref(),
                req.can_broadcast,
                &hash,
            )
        })
        .await?;
    let mut body = hook_json(&c.value);
    body["url"] = json!(hook_url(&st, &auth.org.org_id, &c.value.id, &secret));
    Ok((StatusCode::CREATED, Json(body)))
}

pub async fn list_hooks(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    let admin = auth.has_scope("admin");
    let u = auth.user().to_owned();
    let rows = st
        .read(&auth.org, move |s| sql(s).list_webhooks(&w, &u, admin))
        .await?;
    Ok(Json(
        json!({ "items": rows.iter().map(hook_json).collect::<Vec<_>>() }),
    ))
}

#[derive(Deserialize, Default)]
pub struct PatchHook {
    name: Option<String>,
}

pub async fn patch_hook(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body_(req): Body_<PatchHook>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let admin = auth.has_scope("admin");
    let c = st
        .commit(&auth.org, move |s| {
            sql(s).patch_webhook(&w, &u, admin, &id, req.name.as_deref())
        })
        .await?;
    Ok(Json(hook_json(&c.value)))
}

pub async fn delete_hook(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let admin = auth.has_scope("admin");
    st.commit(&auth.org, move |s| {
        sql(s).revoke_webhook(&w, &u, admin, &id)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A new secret; the old URL stops working at once.
pub async fn rotate_hook(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<Json<Value>> {
    auth.require_write()?;
    let u = auth.user().to_owned();
    let admin = auth.has_scope("admin");
    let secret = random_token(32);
    let hash = sha256_hex(&secret);
    let c = st
        .commit(&auth.org, move |s| {
            sql(s).rotate_webhook(&w, &u, admin, &id, &hash)
        })
        .await?;
    let mut body = hook_json(&c.value);
    body["url"] = json!(hook_url(&st, &auth.org.org_id, &c.value.id, &secret));
    Ok(Json(body))
}

#[derive(Deserialize, Default)]
struct HookPost {
    text: Option<String>,
    content: Option<Content>,
    #[serde(default)]
    thread_root: Option<u64>,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    icon_emoji: Option<String>,
    #[serde(default)]
    metadata: Option<protocol::MessageMetadata>,
}

/// The secret of a post: the path's, or `Authorization: Bearer` or
/// `X-Parla-Webhook-Secret`, which keep it out of proxy logs.
fn header_secret(h: &HeaderMap) -> Option<String> {
    if let Some(v) = h
        .get("x-parla-webhook-secret")
        .and_then(|v| v.to_str().ok())
    {
        return Some(v.trim().to_owned());
    }
    h.get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .filter(|(s, _)| s.eq_ignore_ascii_case("bearer"))
        .map(|(_, t)| t.trim().to_owned())
}

async fn post_hook_inner(
    st: Arc<AppState>,
    OrgOnly(org): OrgOnly,
    id: String,
    path_secret: Option<String>,
    req: Request<Body>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let missing = || ApiError::not_found("webhook");
    let secret = path_secret
        .or_else(|| header_secret(req.headers()))
        .ok_or_else(missing)?;
    let cap = st.config.webhook_body_bytes;
    let hash = sha256_hex(&secret);
    let id2 = id.clone();
    let target = st
        .read(&org, move |s| sql(s).webhook_target(&id2))
        .await?
        .filter(|t| !t.revoked && ct_eq_str(&t.secret_hash, &hash))
        .ok_or_else(missing)?;
    let bytes = axum::body::to_bytes(req.into_body(), cap)
        .await
        .map_err(|_| {
            ApiError::new(
                ErrorCode::TooLarge,
                format!("The request body is over {cap} bytes."),
            )
        })?;
    let body: HookPost = serde_json::from_slice(&bytes)
        .map_err(|_| ApiError::invalid("The body must be JSON with text or content."))?;
    if body.text.is_none() && body.content.is_none() {
        return Err(ApiError::field("text", "text or content is required."));
    }
    let tid = target.id.clone();
    let opts = crate::store::WebhookOpts {
        thread_root: body.thread_root,
        display_name: body.display_name.clone(),
        icon_emoji: body.icon_emoji.clone(),
        metadata: body.metadata.clone(),
    };
    // Message hooks see a webhook post like any other (same veto and
    // rewrite). The hook's user is `webhook:<id>`.
    let hctx = st.hook_ctx(
        &org.org_id,
        &target.workspace,
        &target.conversation,
        &format!("webhook:{}", target.id),
    );
    let (content, text) = if st.has_hooks() {
        let post = st
            .hook_post(
                &hctx,
                protocol::PostMessage {
                    content: body.content,
                    text: body.text,
                    ..Default::default()
                },
            )
            .await?;
        (post.content, post.text)
    } else {
        (body.content, body.text)
    };
    let c = st
        .commit(&org, move |s| {
            sql(s).post_webhook(&tid, content, text, &Perms::default(), &opts)
        })
        .await?;
    let (_, m) = c.value;
    st.hooks_after(hctx, parla_server_ext::MessageChange::Posted(m.clone()));
    Ok((
        StatusCode::CREATED,
        Json(json!({ "conversation": m.conversation, "ts": m.ts, "uuid": m.uuid })),
    ))
}

pub async fn post_hook(
    State(st): State<Arc<AppState>>,
    org: OrgOnly,
    P(id): P<String>,
    req: Request<Body>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    post_hook_inner(st, org, id, None, req).await
}

pub async fn post_hook_secret(
    State(st): State<Arc<AppState>>,
    org: OrgOnly,
    P((id, secret)): P<(String, String)>,
    req: Request<Body>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    post_hook_inner(st, org, id, Some(secret), req).await
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    use axum::routing::{delete, get, post};
    axum::Router::new()
        .route("/v1/me/tokens", get(list_tokens).post(create_token))
        .route("/v1/me/tokens/{id}", delete(revoke_token))
        .route(
            "/v1/workspaces/{w}/webhooks",
            get(list_hooks).post(create_hook),
        )
        .route(
            "/v1/workspaces/{w}/webhooks/{id}",
            axum::routing::patch(patch_hook).delete(delete_hook),
        )
        .route("/v1/workspaces/{w}/webhooks/{id}/rotate", post(rotate_hook))
        .route("/v1/hooks/{id}", post(post_hook))
        .route("/v1/hooks/{id}/{secret}", post(post_hook_secret))
}
