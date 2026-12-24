//! Federated agent identities (research spike): the workspace's `agent-access`
//! setting, the pending requests and the `jwt-bearer` grant.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use protocol::ErrorCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::auth::oauth_error;
use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as Body, Org, P};
use crate::auth::oidc::{self, Verified};
use crate::auth::pat;
use crate::auth::tokens::{random_token, sha256_hex};
use crate::state::AppState;
use crate::store::sql;

const SEC: u64 = 1_000_000;
const MAX_RULES: usize = 100;
const MAX_REQUESTS: usize = 100;
const DEFAULT_TTL_S: u64 = 900;

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Mode {
    #[default]
    Off,
    Registered,
    Open,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Rule {
    id: String,
    issuer: String,
    claims: BTreeMap<String, String>,
    handle: String,
    display_name: String,
    sponsor: String,
    scopes: Vec<String>,
    ttl_s: u64,
    /// Set by the server at the first exchange.
    #[serde(default)]
    bot: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Pending {
    id: String,
    issuer: String,
    sub: String,
    created: u64,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Access {
    mode: Mode,
    issuers: Vec<String>,
    rules: Vec<Rule>,
    requests: Vec<Pending>,
}

impl Access {
    fn public(&self) -> Value {
        json!({ "mode": self.mode, "issuers": self.issuers, "rules": self.rules })
    }

    fn allows(&self, issuer: &str) -> bool {
        self.mode != Mode::Off && self.issuers.iter().any(|i| i == issuer)
    }
}

fn key(ws: &str) -> String {
    format!("agent_access:{ws}")
}

async fn load(st: &AppState, org: &Org, ws: &str) -> crate::store::Result<Access> {
    let k = key(ws);
    let text = st.read(org, move |s| sql(s).auth_setting(&k)).await?;
    Ok(text
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default())
}

async fn save(st: &AppState, org: &Org, ws: &str, a: &Access) -> crate::store::Result<()> {
    let (k, v) = (key(ws), json!(a).to_string());
    st.read(org, move |s| sql(s).set_auth_setting(&k, &v)).await
}

// ---------------------------------------------------------------- admin

async fn require_admin(st: &AppState, auth: &Authed, w: &str) -> ApiResult<()> {
    let role = workspace_role(st, auth, w).await?;
    if !matches!(role.as_str(), "owner" | "admin") || !auth.has_scope("admin") {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "Only workspace admins can manage agent access.",
        ));
    }
    Ok(())
}

/// An active member who is neither a guest nor a bot.
async fn may_sponsor(st: &AppState, org: &Org, ws: &str, user: &str) -> bool {
    let (w, u) = (ws.to_owned(), user.to_owned());
    st.read(org, move |s| {
        let person = s.get_user(&u)?;
        let role = s.workspace_role(&w, &u)?;
        Ok(!person.is_bot && !person.deactivated && role.is_some_and(|r| r != "guest"))
    })
    .await
    .unwrap_or(false)
}

async fn validate(st: &AppState, org: &Org, ws: &str, a: &mut Access) -> ApiResult<()> {
    let bad = |field: &str, why: &str| Err(ApiError::field(field, why));
    for i in &a.issuers {
        let ok = url::Url::parse(i).is_ok_and(|u| {
            u.host_str().is_some()
                && (u.scheme() == "https"
                    || (u.scheme() == "http" && st.config.deliveries.allow_http))
        });
        if !ok {
            return bad("issuers", "An issuer is an https URL.");
        }
    }
    if a.rules.len() > MAX_RULES {
        return bad("rules", "At most 100 rules.");
    }
    let mut ids = HashSet::new();
    for r in &mut a.rules {
        if r.id.is_empty() || !ids.insert(r.id.clone()) {
            return bad("rules", "Every rule needs its own id.");
        }
        if !a.issuers.contains(&r.issuer) {
            return bad("issuer", "The rule's issuer is not in the list.");
        }
        if !r.claims.contains_key("sub") && !r.claims.contains_key("repository_id") {
            return bad("claims", "A rule needs a sub or repository_id claim.");
        }
        r.scopes = pat::normalize(&r.scopes).map_err(|m| ApiError::field("scopes", m))?;
        if r.scopes.iter().any(|s| s == "admin") {
            return bad("scopes", "An agent cannot be an admin.");
        }
        if !(60..=3600).contains(&r.ttl_s) {
            return bad("ttl_s", "The lifetime is 60 to 3600 seconds.");
        }
        if !may_sponsor(st, org, ws, &r.sponsor).await {
            return bad(
                "sponsor",
                "The sponsor is an active member, not a guest or bot.",
            );
        }
    }
    Ok(())
}

async fn get_access(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    require_admin(&st, &auth, &w).await?;
    Ok(Json(load(&st, &auth.org, &w).await?.public()))
}

async fn put_access(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    Body(mut req): Body<Access>,
) -> ApiResult<Json<Value>> {
    require_admin(&st, &auth, &w).await?;
    validate(&st, &auth.org, &w, &mut req).await?;
    let _held = st.agents.settings.lock().await;
    let old = load(&st, &auth.org, &w).await?;
    for r in &mut req.rules {
        r.bot = old
            .rules
            .iter()
            .find(|o| o.id == r.id)
            .and_then(|o| o.bot.clone());
    }
    req.requests = old.requests;
    save(&st, &auth.org, &w, &req).await?;
    Ok(Json(req.public()))
}

async fn requests(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    require_admin(&st, &auth, &w).await?;
    let a = load(&st, &auth.org, &w).await?;
    Ok(Json(json!({ "items": a.requests })))
}

#[derive(Deserialize)]
struct Approval {
    handle: String,
    display_name: String,
    scopes: Vec<String>,
}

async fn approve(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
    Body(req): Body<Approval>,
) -> ApiResult<Json<Value>> {
    require_admin(&st, &auth, &w).await?;
    let _held = st.agents.settings.lock().await;
    let mut a = load(&st, &auth.org, &w).await?;
    let at = a
        .requests
        .iter()
        .position(|p| p.id == id)
        .ok_or_else(|| ApiError::not_found("request"))?;
    let p = a.requests.remove(at);
    a.rules.push(Rule {
        id: random_token(12),
        issuer: p.issuer,
        claims: BTreeMap::from([("sub".to_owned(), p.sub)]),
        handle: req.handle,
        display_name: req.display_name,
        sponsor: auth.user().to_owned(),
        scopes: req.scopes,
        ttl_s: DEFAULT_TTL_S,
        bot: None,
    });
    validate(&st, &auth.org, &w, &mut a).await?;
    save(&st, &auth.org, &w, &a).await?;
    Ok(Json(a.public()))
}

pub fn routes() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route(
            "/v1/workspaces/{w}/agent-access",
            get(get_access).put(put_access),
        )
        .route("/v1/workspaces/{w}/agent-requests", get(requests))
        .route(
            "/v1/workspaces/{w}/agent-requests/{id}/approve",
            post(approve),
        )
}

// ---------------------------------------------------------------- the grant

fn refused(st: &AppState, why: &str) -> Response {
    st.auth.log("agent_refused", &[("reason", why)]);
    oauth_error(400, "invalid_grant", "The assertion was not accepted.")
}

/// Checks the token: the issuer must be allowed before anything is fetched.
async fn verify(
    st: &AppState,
    org: &Org,
    ws: &str,
    assertion: &str,
) -> Result<Verified, oidc::Refusal> {
    let token = oidc::parse(assertion)?;
    let issuer = token.issuer().ok_or("iss")?.to_owned();
    let access = load(st, org, ws).await.map_err(|_| "storage")?;
    if !access.allows(&issuer) {
        return Err("issuer not allowed");
    }
    let jwk = st.agents.key(st, &issuer, &token.kid).await?;
    oidc::verify(&token, &jwk)?;
    let now = st.clock.now_us() / SEC;
    let ok = oidc::check_claims(token, &st.public_url(&org.org_id), now)?;
    st.agents
        .replay
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take(&org.org_id, &ok.replay_key, ok.expires_s, now)?;
    Ok(ok)
}

pub(super) async fn grant(
    st: &Arc<AppState>,
    org: &Org,
    assertion: Option<String>,
    workspace: Option<String>,
) -> Response {
    let (Some(assertion), Some(ws)) = (assertion, workspace) else {
        return oauth_error(
            400,
            "invalid_request",
            "assertion and workspace are required.",
        );
    };
    let token = match verify(st, org, &ws, &assertion).await {
        Ok(t) => t,
        Err(why) => return refused(st, why),
    };
    let _held = st.agents.settings.lock().await;
    let Ok(mut a) = load(st, org, &ws).await else {
        return refused(st, "storage");
    };
    if !a.allows(&token.issuer) {
        return refused(st, "issuer not allowed");
    }
    let rule = a.rules.iter().position(|r| {
        r.issuer == token.issuer
            && r.claims
                .iter()
                .all(|(k, v)| token.claims.get(k).and_then(Value::as_str) == Some(v))
    });
    let Some(at) = rule else {
        if a.mode != Mode::Open {
            return refused(st, "no rule");
        }
        return pending(st, org, &ws, a, token).await;
    };
    let mut r = a.rules[at].clone();
    if !may_sponsor(st, org, &ws, &r.sponsor).await {
        return refused(st, "sponsor");
    }
    let bot = match &r.bot {
        Some(id) => id.clone(),
        None => {
            let (w, sponsor, handle, name) = (
                ws.clone(),
                r.sponsor.clone(),
                r.handle.clone(),
                r.display_name.clone(),
            );
            let created = st
                .commit(org, move |s| {
                    sql(s).create_bot(&w, &sponsor, &handle, &name, "Outside agent", None)
                })
                .await;
            let Ok(created) = created else {
                return refused(st, "the bot cannot be created");
            };
            r.bot = Some(created.value.id.clone());
            a.rules[at].bot.clone_from(&r.bot);
            if save(st, org, &ws, &a).await.is_err() {
                return refused(st, "storage");
            }
            created.value.id
        }
    };
    issue(st, org, &ws, r, bot).await
}

async fn issue(st: &AppState, org: &Org, ws: &str, r: Rule, bot: String) -> Response {
    let token = format!("{}{}", pat::TOKEN_PREFIX, random_token(32));
    let (shown, hash) = (token[..pat::SHOWN_PREFIX].to_owned(), sha256_hex(&token));
    let expires = st.clock.now_us() + r.ttl_s * SEC;
    let (w, b, scopes) = (ws.to_owned(), bot.clone(), r.scopes.clone());
    let made = st
        .read(org, move |s| {
            let q = sql(s);
            let row = q.get_bot(&w, &r.sponsor, &b)?;
            if row.deactivated || row.owner != r.sponsor {
                return Ok(false);
            }
            q.create_bot_token(
                &w,
                &r.sponsor,
                &b,
                "agent",
                &shown,
                &hash,
                &scopes,
                Some(expires),
            )?;
            Ok(true)
        })
        .await;
    if !matches!(made, Ok(true)) {
        return refused(st, "the bot is not available");
    }
    st.auth.log("agent_token", &[("user", &bot)]);
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "access_token": token,
            "token_type": "Bearer",
            "expires_in": r.ttl_s,
            "scope": r.scopes.join(" "),
            "user_id": bot,
        })),
    )
        .into_response()
}

/// Open mode without a rule: note who asked, give nothing.
async fn pending(st: &AppState, org: &Org, ws: &str, mut a: Access, token: Verified) -> Response {
    let known = a
        .requests
        .iter()
        .any(|p| p.issuer == token.issuer && p.sub == token.sub);
    if !known {
        if a.requests.len() >= MAX_REQUESTS {
            return refused(st, "too many pending requests");
        }
        a.requests.push(Pending {
            id: random_token(12),
            issuer: token.issuer,
            sub: token.sub,
            created: st.clock.now_us() / SEC,
        });
        if save(st, org, ws, &a).await.is_err() {
            return refused(st, "storage");
        }
    }
    oauth_error(
        StatusCode::BAD_REQUEST.as_u16(),
        "authorization_pending",
        "A workspace admin has to approve this agent.",
    )
}
