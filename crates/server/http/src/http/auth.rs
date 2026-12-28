//! The OAuth issuer (protocol 5.1, 5.2) and the signed-in user's account
//! calls: sessions, password, second factor, invites. The browser half
//! (authorise, sign-in forms) is in `pages`.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, FromRequest, FromRequestParts, Request, State};
use axum::http::{HeaderValue, StatusCode, header, request::Parts};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use base64::Engine;
use protocol::{CLOSE_TOKEN_REVOKED, ErrorBody, ErrorCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::discovery::workspace_role;
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as JsonBody, Org, P, Q};
use crate::auth::oauth::{pkce_matches, verifier_wellformed};
use crate::auth::tokens::{random_token, sha256_hex};
use crate::auth::{password, totp};
use crate::state::AppState;
use crate::store::{
    AccountCaller, LAST_SEEN_GRAIN, NewInvite, NewSession, NewTokens, Rotated, SetCallIdentity,
    StoreError, TakeCode, ThrottleHold, User, exchange_failed, sql,
};

const SEC: u64 = 1_000_000;

/// The OAuth issuer's routes (the `identity` part).
pub fn identity_routes(state: &Arc<AppState>) -> Router<Arc<AppState>> {
    let prefix = state.config.prefix();
    let mut r = Router::new()
        .route("/oauth/token", post(token))
        .route("/oauth/revoke", post(revoke))
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            super::opener::token_layer,
        ))
        .route("/.well-known/oauth-authorization-server", get(metadata));
    if !prefix.is_empty() {
        // RFC 8414 section 3.1: the well-known segment goes between the host
        // and the issuer's path.
        r = r.route(
            &format!("/.well-known/oauth-authorization-server{prefix}"),
            get(metadata),
        );
    }
    r
}

/// Sessions, password, second factor and invites of the signed-in person
/// (the `api` part).
pub fn account_routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/v1/devices", get(devices))
        .route("/v1/devices/current/call-identity", put(set_call_identity))
        .route("/v1/devices/{id}", delete(delete_session))
        .route("/v1/me/sessions", get(sessions).delete(sign_out_everywhere))
        .route("/v1/me/sessions/{id}", delete(delete_session))
        .route("/v1/me/password", post(change_password))
        .route(
            "/v1/me/totp",
            get(totp_status).post(totp_enrol).delete(totp_disable),
        )
        .route("/v1/me/totp/confirm", post(totp_confirm))
        .route(
            "/v1/workspaces/{w}/admin/invites",
            get(invites).post(create_invite),
        )
        .route(
            "/v1/workspaces/{w}/admin/invites/{id}",
            delete(revoke_invite),
        )
        .route("/v1/admin/invites/{id}/resend", post(resend_invite))
}

// ---------------------------------------------------------------- extractors

/// Where a request comes from (the trusted-proxy rule of
/// [`Config::client_addr`](crate::config::Config::client_addr)).
pub struct Client {
    /// What the throttle counts by: the address, or its IPv6 network.
    key: String,
    /// The full address, for action records.
    pub ip: Option<IpAddr>,
}

impl Client {
    pub(super) fn of(parts: &Parts, st: &AppState) -> Self {
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip());
        let fwd = parts
            .headers
            .get("x-forwarded-for")
            .and_then(|h| h.to_str().ok());
        Self {
            key: st.config.client_addr(peer, fwd),
            ip: st.config.client_ip(peer, fwd),
        }
    }
}

impl std::ops::Deref for Client {
    type Target = str;
    fn deref(&self) -> &str {
        &self.key
    }
}

impl std::fmt::Display for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.key)
    }
}

/// The client's full address, for action records. Takes no password slot.
pub struct ClientIp(pub Option<IpAddr>);

impl FromRequestParts<Arc<AppState>> for ClientIp {
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(
        parts: &mut Parts,
        st: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        Ok(Self(Client::of(parts, st).ip))
    }
}

/// The origin of a change made without a bearer token.
pub(super) fn from(ip: Option<IpAddr>) -> crate::store::RecordSource {
    crate::store::RecordSource {
        device: None,
        source_ip: ip,
    }
}

/// The signed-in caller of a change to an account, for its action record.
pub(super) fn account_caller(auth: &Authed, ip: Option<IpAddr>) -> AccountCaller {
    AccountCaller {
        user: auth.user().to_owned(),
        device: Some(auth.principal.device_id.clone()),
        source_ip: ip,
    }
}

/// The client address, for per-address throttling, with a password slot.
pub struct Addr(pub Client, pub Option<crate::auth::Admission>);

impl FromRequestParts<Arc<AppState>> for Addr {
    type Rejection = Response;
    async fn from_request_parts(
        parts: &mut Parts,
        st: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        // The permit is held until the handler is done.
        let org = super::extract::resolve_org(st, parts)
            .ok()
            .map(|o| o.org_id);
        let Some(slot) = st.auth.admit_password_request(org.as_deref()) else {
            return Err(busy());
        };
        Ok(Self(Client::of(parts, st), Some(slot)))
    }
}

/// A `application/x-www-form-urlencoded` body of at most 32 KiB.
pub struct Form<T>(pub T);

impl<T: DeserializeOwned> FromRequest<Arc<AppState>> for Form<T> {
    type Rejection = Response;
    async fn from_request(req: Request<Body>, _: &Arc<AppState>) -> Result<Self, Response> {
        let bytes = axum::body::to_bytes(req.into_body(), 32 * 1024)
            .await
            .map_err(|_| oauth_error(400, "invalid_request", "The request body is too large."))?;
        serde_urlencoded::from_bytes(&bytes).map(Self).map_err(|_| {
            oauth_error(
                400,
                "invalid_request",
                "The request body is not a valid form.",
            )
        })
    }
}

// ---------------------------------------------------------------- helpers

fn no_store(mut r: Response) -> Response {
    let h = r.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    r
}

/// Why the token endpoint refused, for the action record: a response
/// extension, which is never sent.
#[derive(Clone)]
struct Refused {
    /// A fixed word: the OAuth error code or a narrower one.
    reason: String,
    /// The account the code or token named.
    user: Option<String>,
    /// The store has written the record with the refusal.
    recorded: bool,
}

/// An RFC 6749 section 5.2 error.
pub fn oauth_error(status: u16, error: &str, desc: &str) -> Response {
    let mut r = no_store(
        (
            StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
            Json(json!({ "error": error, "error_description": desc })),
        )
            .into_response(),
    );
    r.extensions_mut().insert(Refused {
        reason: error.to_owned(),
        user: None,
        recorded: false,
    });
    r
}

/// Names the reason, and the account if known, for the action record. The
/// answer to the client does not change.
fn because(mut r: Response, reason: &str, user: Option<&str>) -> Response {
    r.extensions_mut().insert(Refused {
        reason: reason.to_owned(),
        user: user.map(str::to_owned),
        recorded: false,
    });
    r
}

/// The store wrote the record in the transaction that refused.
fn already_recorded(mut r: Response) -> Response {
    if let Some(x) = r.extensions_mut().get_mut::<Refused>() {
        x.recorded = true;
    }
    r
}

/// `503` with `Retry-After`: every password hashing slot is taken.
pub fn busy() -> Response {
    let mut r = (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(ErrorBody::new(
            ErrorCode::ServerError,
            "The server is busy. Try again shortly.",
        )),
    )
        .into_response();
    r.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("2"));
    no_store(r)
}

/// `429 rate_limited` with `Retry-After`.
pub fn rate_limited(retry_after_s: u64) -> Response {
    let mut r = (
        StatusCode::TOO_MANY_REQUESTS,
        Json(ErrorBody::new(
            ErrorCode::RateLimited,
            "Too many attempts. Wait and try again.",
        )),
    )
        .into_response();
    r.headers_mut().insert(
        header::RETRY_AFTER,
        HeaderValue::from_str(&retry_after_s.to_string()).expect("digits"),
    );
    no_store(r)
}

/// Why a request may not go on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lock {
    /// Locked out for this many seconds (`429`).
    Wait(u64),
    /// The throttle's storage failed: no attempt without it (`503`).
    Unavailable,
}

/// `503` with `Retry-After`: the throttle cannot be written, so the attempt
/// is refused rather than counted nowhere.
pub fn throttle_unavailable() -> Response {
    let mut r = (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(ErrorBody::new(
            ErrorCode::ServerError,
            "Sign-in is unavailable for the moment. Try again shortly.",
        )),
    )
        .into_response();
    r.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("5"));
    no_store(r)
}

/// The JSON answer for a [`Lock`].
pub fn lock_response(l: Lock) -> Response {
    match l {
        Lock::Wait(s) => rate_limited(s),
        Lock::Unavailable => throttle_unavailable(),
    }
}

/// `Err` with the longest lock-out among `keys`, if any, or with
/// [`Lock::Unavailable`] when the counters cannot be written.
///
/// Each call also charges an attempt to every key in the same step, so
/// concurrent attempts cannot all pass the check before any of them has
/// failed; [`fail_account`] and [`fail_address`] then confirm it, and
/// [`passed`] takes it back on a success. An attempt that reports neither
/// counts for two minutes.
pub async fn locked(st: &AppState, org: &Org, keys: &[String]) -> Result<Vec<ThrottleHold>, Lock> {
    let keyed: Vec<(&str, u32)> = keys.iter().map(|k| (k.as_str(), free(st, k))).collect();
    let held = st.auth.in_org(org).throttle_reserve(&keyed).await;
    held.map_err(|d| match d {
        crate::auth::Denied::Locked(s) => Lock::Wait(s),
        crate::auth::Denied::Unavailable => Lock::Unavailable,
    })
}

/// An attempt [`locked`] let through has succeeded. The address is as it was
/// before: a success is no failure, and it forgets none, or an account of
/// one's own would buy guesses at others. The account's keys, `clear`, are
/// forgotten.
pub async fn passed(st: &AppState, org: &Org, held: Vec<ThrottleHold>, clear: &[&str]) {
    let clear = clear.iter().map(|k| (*k).to_owned()).collect();
    st.auth.in_org(org).throttle_settle(held, clear).await;
}

/// The attempt `held` was counted as a failure and sent a secret out: the
/// secret's hash, for [`secret_used`]. Only the address's count is kept.
pub async fn secret_sent(
    st: &AppState,
    org: &Org,
    hash: &str,
    held: Vec<ThrottleHold>,
    expires: u64,
) {
    for hold in held.into_iter().filter(ThrottleHold::of_address) {
        let auth = st.auth.in_org(org);
        auth.throttle_keep_failure(hash, hold, expires).await;
    }
}

/// The secret came back, so the request that sent it out was no failure. Its
/// own count is taken back, once; every other one stays.
pub async fn secret_used(st: &AppState, org: &Org, hash: &str) {
    st.auth.in_org(org).throttle_take_back(hash).await;
}

/// Failures a throttle key has before its backoff starts.
fn free(st: &AppState, key: &str) -> u32 {
    let cfg = &st.auth.cfg.throttle;
    if key.starts_with("addr:") {
        cfg.free_address
    } else {
        cfg.free_account
    }
}

/// Charges a refused sign-in to each of `keys` and writes its record, in one
/// transaction: a known and an unknown account cost the same writes.
pub async fn fail_sign_in(
    st: &AppState,
    org: &Org,
    keys: Vec<String>,
    record: Option<parla_server_ext::NewAction>,
) {
    let keyed: Vec<(String, u32)> = keys
        .into_iter()
        .map(|k| {
            let n = free(st, &k);
            (k, n)
        })
        .collect();
    st.auth
        .in_org(org)
        .throttle_fail_recorded(&keyed, record)
        .await;
}

pub async fn fail_address(st: &AppState, org: &Org, addr: &str) {
    st.auth
        .in_org(org)
        .throttle_fail(&format!("addr:{addr}"), st.auth.cfg.throttle.free_address)
        .await;
}

pub async fn fail_account(st: &AppState, org: &Org, key: &str) {
    st.auth
        .in_org(org)
        .throttle_fail(key, st.auth.cfg.throttle.free_account)
        .await;
}

/// Whether the user may be granted the `admin` scope.
pub async fn may_admin(st: &AppState, org: &Org, user: &str) -> bool {
    let u = user.to_owned();
    st.read(org, move |s| {
        if matches!(s.get_user(&u)?.org_role.as_str(), "owner" | "admin") {
            return Ok(true);
        }
        for w in s.list_workspaces()? {
            if matches!(
                s.workspace_role(&w.id, &u)?.as_deref(),
                Some("owner" | "admin")
            ) {
                return Ok(true);
            }
        }
        Ok(false)
    })
    .await
    .unwrap_or(false)
}

/// Revokes the member's tokens (except `keep`) and app grants as `actor`, in
/// one write whose events the commit path publishes; returns `ids` followed by
/// what it revoked.
pub(crate) fn with_revoked(
    s: &dyn crate::store::Storage,
    user: &str,
    keep: Option<&str>,
    actor: &str,
    mut ids: Vec<String>,
) -> crate::store::Result<crate::store::Committed<Vec<String>>> {
    let c = sql(s).revoke_pats_of(user, keep, actor)?;
    ids.extend(c.value.iter().cloned());
    Ok(crate::store::Committed { value: ids, ..c })
}

/// Closes the open sockets of revoked devices (`4003`).
pub fn close_devices(st: &AppState, org: &str, devices: &[String]) {
    for d in devices {
        st.fanout.close_device(org, d, CLOSE_TOKEN_REVOKED);
    }
}

fn clean(s: Option<String>, default: &str, max: usize) -> String {
    let v: String = s
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect();
    let v = v.trim().to_owned();
    if v.is_empty() { default.to_owned() } else { v }
}

// ---------------------------------------------------------------- metadata

/// RFC 8414 authorisation server metadata.
pub async fn metadata(
    State(st): State<Arc<AppState>>,
    super::extract::OrgOnly(org): super::extract::OrgOnly,
) -> Response {
    let url = &st.public_url(&org.org_id);
    let mut r = Json(json!({
        "issuer": url,
        "authorization_endpoint": format!("{url}/oauth/authorize"),
        "token_endpoint": format!("{url}/oauth/token"),
        "revocation_endpoint": format!("{url}/oauth/revoke"),
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "revocation_endpoint_auth_methods_supported": ["none"],
        "scopes_supported": crate::auth::oauth::SCOPES,
        "authorization_response_iss_parameter_supported": true,
    }))
    .into_response();
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("max-age=300"),
    );
    r
}

// ---------------------------------------------------------------- token

#[derive(Deserialize, Default)]
pub struct TokenForm {
    grant_type: Option<String>,
    code: Option<String>,
    code_verifier: Option<String>,
    redirect_uri: Option<String>,
    client_id: Option<String>,
    refresh_token: Option<String>,
    device_name: Option<String>,
    device_kind: Option<String>,
    client_secret: Option<String>,
    scope: Option<String>,
}

fn token_response(
    st: &AppState,
    access: &str,
    refresh: &str,
    scope: &str,
    device: &str,
    user: &str,
) -> Response {
    no_store(
        Json(json!({
            "access_token": access,
            "token_type": "Bearer",
            "expires_in": st.auth.cfg.access_ttl_s,
            "refresh_token": refresh,
            "scope": scope,
            "device_id": device,
            "user_id": user,
        }))
        .into_response(),
    )
}

pub async fn token(
    State(st): State<Arc<AppState>>,
    super::extract::OrgOnly(org): super::extract::OrgOnly,
    Addr(addr, _slot): Addr,
    Form(f): Form<TokenForm>,
) -> Response {
    let held = match locked(&st, &org, &[format!("addr:{addr}")]).await {
        Ok(h) => h,
        Err(l) => return lock_response(l),
    };
    let grant = match f.grant_type.as_deref() {
        Some("authorization_code") => "authorization_code",
        Some("refresh_token") => "refresh_token",
        _ => "unknown",
    };
    let mut resp = match grant {
        "authorization_code" => code_grant(&st, &org, f, &addr).await,
        "refresh_token" => refresh_grant(&st, &org, f, addr.ip).await,
        _ => oauth_error(
            400,
            "unsupported_grant_type",
            "Use authorization_code or refresh_token.",
        ),
    };
    let status = resp.status();
    if status == StatusCode::OK {
        passed(&st, &org, held, &[]).await;
    } else {
        let why = resp.extensions_mut().remove::<Refused>();
        let record = why.filter(|w| !w.recorded).map(|w| {
            let mut a = exchange_failed(w.user.as_deref(), grant, &w.reason, addr.ip);
            if status.is_server_error() {
                a.outcome = parla_server_ext::Outcome::Failed;
            }
            a
        });
        fail_sign_in(&st, &org, vec![format!("addr:{addr}")], record).await;
    }
    resp
}

async fn code_grant(st: &Arc<AppState>, org: &Org, f: TokenForm, addr: &Client) -> Response {
    if f.client_id.as_deref().is_some_and(|c| c.starts_with("ic_")) {
        return integration_grant(st, org, f, addr.ip).await;
    }
    let cfg = &st.auth.cfg;
    let web = f.client_id.as_deref() == Some(cfg.web_client_id.as_str());
    if !web && f.client_id.as_deref() != Some(cfg.client_id.as_str()) {
        return oauth_error(400, "invalid_client", "Unknown client.");
    }
    let (Some(code), Some(verifier)) = (f.code.as_deref(), f.code_verifier.as_deref()) else {
        return oauth_error(
            400,
            "invalid_request",
            "code and code_verifier are required.",
        );
    };
    if !verifier_wellformed(verifier) {
        return oauth_error(400, "invalid_grant", "The code verifier is not valid.");
    }
    let hash = sha256_hex(code);
    let h = hash.clone();
    let ip = addr.ip;
    let taken = match st.commit(org, move |s| sql(s).take_code(&h, ip)).await {
        Ok(t) => t.value,
        Err(_) => return oauth_error(500, "server_error", "Try again."),
    };
    let row = match taken {
        TakeCode::Ok(r) => r,
        TakeCode::Reused { device, user } => {
            if let Some(d) = device {
                close_devices(st, &org.org_id, std::slice::from_ref(&d));
                st.auth
                    .log("code_reuse", &[("user", &user), ("device", &d)]);
            }
            return already_recorded(oauth_error(
                400,
                "invalid_grant",
                "The code was already used.",
            ));
        }
        TakeCode::Expired | TakeCode::Unknown => {
            return because(
                oauth_error(400, "invalid_grant", "The code is invalid or has expired."),
                "invalid_code",
                None,
            );
        }
        // Only an app's code is ever withdrawn, and this client is no app.
        TakeCode::Withdrawn { user } => {
            return because(
                oauth_error(400, "invalid_grant", "The code is invalid or has expired."),
                "account_refused",
                Some(&user),
            );
        }
    };
    let client = if web {
        &cfg.web_client_id
    } else {
        &cfg.client_id
    };
    if row.client != *client
        || f.redirect_uri.as_deref() != Some(row.redirect.as_str())
        || !pkce_matches(verifier, &row.challenge)
    {
        st.auth.log("code_rejected", &[("user", &row.user)]);
        return because(
            oauth_error(
                400,
                "invalid_grant",
                "The redirect URI or code verifier does not match the request.",
            ),
            "code_mismatch",
            Some(&row.user),
        );
    }
    let uid = row.user.clone();
    let user = match st.read(org, move |s| s.get_user(&uid)).await {
        Ok(u) if !u.deactivated => u,
        _ => {
            return account_unavailable(&row.user);
        }
    };
    issue(
        st,
        org,
        &user,
        &row.scope,
        &clean(f.device_name, "Unnamed device", 80),
        // Only the browser client makes web devices, and it makes nothing else.
        &if web {
            "web".to_owned()
        } else {
            Some(clean(f.device_kind, "desktop", 32))
                .filter(|k| k != "web")
                .unwrap_or_else(|| "desktop".to_owned())
        },
        Some(&hash),
        (addr, &row.method),
        web,
    )
    .await
}

/// A valid code of `user`, whose account may not sign in.
fn account_unavailable(user: &str) -> Response {
    because(
        oauth_error(400, "invalid_grant", "The account is not available."),
        "account_unavailable",
        Some(user),
    )
}

#[allow(clippy::too_many_arguments)]
async fn issue(
    st: &Arc<AppState>,
    org: &Org,
    user: &User,
    scope: &str,
    device_name: &str,
    device_kind: &str,
    code_hash: Option<&str>,
    (addr, method): (&Client, &str),
    web: bool,
) -> Response {
    let (access, refresh) = (random_token(32), random_token(32));
    let now = st.auth.now_us();
    let cfg = &st.auth.cfg;
    let (ah, rh) = (sha256_hex(&access), sha256_hex(&refresh));
    let (uid, scope_s) = (user.id.clone(), scope.to_owned());
    let (dn, dk) = (device_name.to_owned(), device_kind.to_owned());
    let ch = code_hash.map(str::to_owned);
    let (addr_s, ip, method_s) = (addr.to_string(), addr.ip, method.to_owned());
    let refresh_ttl = st
        .read(org, |s| sql(s).session_lifetime_s())
        .await
        .ok()
        .flatten()
        .unwrap_or(if web {
            cfg.web_refresh_ttl_s
        } else {
            cfg.refresh_ttl_s
        });
    let (aexp, rexp) = (now + cfg.access_ttl_s * SEC, now + refresh_ttl * SEC);
    let dev = st
        .commit(org, move |s| {
            sql(s).issue_session(&NewSession {
                user: &uid,
                device_name: &dn,
                device_kind: &dk,
                scope: &scope_s,
                access_hash: &ah,
                access_expires: aexp,
                refresh_hash: &rh,
                refresh_expires: rexp,
                code_hash: ch.as_deref(),
                address: &addr_s,
                method: &method_s,
                source_ip: ip,
            })
        })
        .await
        .map(|c| c.value);
    match dev {
        Ok(d) => {
            st.auth
                .log("sign_in", &[("user", &user.id), ("device", &d.id)]);
            token_response(st, &access, &refresh, scope, &d.id, &user.id)
        }
        // Deactivated since the account was read.
        Err(StoreError::Gone(_)) => account_unavailable(&user.id),
        Err(_) => because(
            oauth_error(500, "server_error", "Try again."),
            "server_error",
            Some(&user.id),
        ),
    }
}

async fn refresh_grant(
    st: &Arc<AppState>,
    org: &Org,
    f: TokenForm,
    ip: Option<IpAddr>,
) -> Response {
    let web = f.client_id.as_deref() == Some(st.auth.cfg.web_client_id.as_str());
    if !web && f.client_id.as_deref() != Some(st.auth.cfg.client_id.as_str()) {
        return oauth_error(400, "invalid_client", "Unknown client.");
    }
    let Some(old) = f.refresh_token.as_deref() else {
        return oauth_error(400, "invalid_request", "refresh_token is required.");
    };
    let (access, refresh) = (random_token(32), random_token(32));
    let now = st.auth.now_us();
    let cfg = &st.auth.cfg;
    let (ah, rh, oh) = (sha256_hex(&access), sha256_hex(&refresh), sha256_hex(old));
    let lifetime = st
        .read(org, |s| sql(s).session_lifetime_s())
        .await
        .ok()
        .flatten();
    let refresh_ttl = lifetime.unwrap_or(if web {
        cfg.web_refresh_ttl_s
    } else {
        cfg.refresh_ttl_s
    });
    let (aexp, rexp) = (now + cfg.access_ttl_s * SEC, now + refresh_ttl * SEC);
    let out = st
        .commit(org, move |s| {
            sql(s).rotate_refresh(
                &oh,
                &NewTokens {
                    access_hash: &ah,
                    access_expires: aexp,
                    refresh_hash: &rh,
                    refresh_expires: rexp,
                },
                lifetime.map(|l| l * SEC),
                web,
                ip,
            )
        })
        .await
        .map(|c| c.value);
    match out {
        Ok(Rotated::Ok {
            device,
            user,
            scope,
        }) => token_response(st, &access, &refresh, &scope, &device, &user),
        Ok(Rotated::Reused { device, user }) => {
            close_devices(st, &org.org_id, std::slice::from_ref(&device));
            st.auth
                .log("refresh_reuse", &[("user", &user), ("device", &device)]);
            already_recorded(oauth_error(
                400,
                "invalid_grant",
                "The refresh token was already used. Sign in again.",
            ))
        }
        Ok(Rotated::Expired | Rotated::Invalid) => because(
            oauth_error(
                400,
                "invalid_grant",
                "The refresh token is invalid or has expired.",
            ),
            "invalid_refresh_token",
            None,
        ),
        Err(_) => oauth_error(500, "server_error", "Try again."),
    }
}

// ---------------------------------------------------------------- revoke

#[derive(Deserialize)]
pub struct RevokeForm {
    token: Option<String>,
}

/// RFC 7009: always `200`; a known token's device is signed out.
pub async fn revoke(
    State(st): State<Arc<AppState>>,
    super::extract::OrgOnly(org): super::extract::OrgOnly,
    Addr(addr, _slot): Addr,
    Form(f): Form<RevokeForm>,
) -> Response {
    let held = match locked(&st, &org, &[format!("addr:{addr}")]).await {
        Ok(h) => h,
        Err(l) => return lock_response(l),
    };
    let Some(t) = f.token.filter(|t| !t.is_empty()) else {
        return oauth_error(400, "invalid_request", "token is required.");
    };
    let (h, ip) = (sha256_hex(&t), addr.ip);
    let done = st
        .commit(&org, move |s| sql(s).revoke_by_token(&h, ip))
        .await
        .map(|c| (!c.actions.is_empty() || !c.events.is_empty(), c.value));
    if let Ok((ended, Some((device, user)))) = done {
        close_devices(&st, &org.org_id, std::slice::from_ref(&device));
        st.auth
            .log("revoked", &[("user", &user), ("device", &device)]);
        // A token that was revoked before proves nothing again.
        if ended {
            passed(&st, &org, held, &[]).await;
        }
    } else {
        fail_address(&st, &org, &addr).await;
    }
    no_store(Json(json!({})).into_response())
}

// ---------------------------------------------------------------- sessions

fn coarse(v: Option<u64>) -> Value {
    v.map_or(Value::Null, |t| json!(t - t % LAST_SEEN_GRAIN))
}

/// One entry of `GET /v1/me/sessions`, or of `GET /v1/devices` (`as_device`:
/// `last_seen` and the call identity, §5.4).
fn session_json(d: &crate::store::DeviceRow, current: &str, as_device: bool) -> Value {
    let key = if as_device { "last_seen" } else { "last_used" };
    let mut v = json!({
        "id": d.id, "name": d.name, "kind": d.kind, "created": d.created,
        "current": d.id == current,
    });
    v[key] = coarse(d.last_seen);
    if as_device && let Some(k) = &d.call_identity {
        v["call_identity"] = json!(k);
    }
    v
}

async fn list_for(st: &AppState, auth: &Authed, as_device: bool) -> ApiResult<Json<Value>> {
    let u = auth.user().to_owned();
    let devices = st.read(&auth.org, move |s| sql(s).list_devices(&u)).await?;
    let cur = &auth.principal.device_id;
    let items: Vec<Value> = devices
        .iter()
        .map(|d| session_json(d, cur, as_device))
        .collect();
    Ok(Json(json!({ "items": items })))
}

pub async fn sessions(State(st): State<Arc<AppState>>, auth: Authed) -> ApiResult<Json<Value>> {
    list_for(&st, &auth, false).await
}

pub async fn devices(State(st): State<Arc<AppState>>, auth: Authed) -> ApiResult<Json<Value>> {
    list_for(&st, &auth, true).await
}

/// `PUT /v1/devices/current/call-identity`: the device's Ed25519 call
/// identity key, set once (design D 6.2 and 7.1).
#[derive(Deserialize)]
pub struct CallIdentity {
    pub public_key: String,
}

pub async fn set_call_identity(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    JsonBody(req): JsonBody<CallIdentity>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(req.public_key.trim())
        .map_err(|_| ApiError::field("public_key", "base64url"))?;
    if raw.len() != 32 {
        return Err(ApiError::field(
            "public_key",
            "an Ed25519 public key is 32 bytes",
        ));
    }
    let key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&raw);
    let user = auth.user().to_owned();
    let device = auth.principal.device_id.clone();
    let d = device.clone();
    let known = st
        .read(&auth.org, move |s| sql(s).get_device(&d))
        .await?
        .is_some();
    if !known && !device.starts_with("dev_") {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "The call identity key belongs to a signed-in device.",
        ));
    }
    let (u, d, k) = (user.clone(), device.clone(), key.clone());
    let outcome = st
        .commit(&auth.org, move |s| {
            if !known {
                // A development token has no device row: give its key one,
                // so the public key lives on a device record like everyone's.
                let _ = sql(s).ensure_device(&u, &d, "Development token", "dev")?;
            }
            sql(s).set_call_identity(&u, &d, &k)
        })
        .await?
        .value;
    match outcome {
        SetCallIdentity::Set | SetCallIdentity::Unchanged => {
            st.e2ee.set_identity(&auth.org.org_id, &device, &key);
            Ok(StatusCode::NO_CONTENT)
        }
        SetCallIdentity::Conflict => Err(ApiError::new(
            ErrorCode::Conflict,
            "This device already has a call identity key. Sign out and sign in again as a new device to change it.",
        )),
        SetCallIdentity::NoDevice => Err(ApiError::new(
            ErrorCode::Forbidden,
            "The call identity key belongs to a signed-in device.",
        )),
    }
}

/// Signs one session out: its tokens answer `token_revoked` and its sockets
/// close with `4003` at once.
pub async fn delete_session(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    ClientIp(ip): ClientIp,
    P(id): P<String>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let (by, d) = (account_caller(&auth, ip), id.clone());
    let found = st
        .commit(&auth.org, move |s| sql(s).sign_out_device(&by, &d))
        .await?
        .value;
    if !found {
        return Err(ApiError::not_found("session"));
    }
    close_devices(&st, &auth.org.org_id, std::slice::from_ref(&id));
    st.auth
        .log("session_revoked", &[("user", auth.user()), ("device", &id)]);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
pub struct EverywhereQuery {
    keep_current: Option<bool>,
}

/// Signs the user out everywhere (the current session too unless
/// `keep_current=true`).
pub async fn sign_out_everywhere(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    ClientIp(ip): ClientIp,
    Q(q): Q<EverywhereQuery>,
) -> ApiResult<StatusCode> {
    auth.require_write()?;
    let keep = q
        .keep_current
        .unwrap_or(false)
        .then(|| auth.principal.device_id.clone());
    let by = account_caller(&auth, ip);
    // Browser sessions, personal access tokens and app grants go too.
    let ids = st
        .commit(&auth.org, move |s| {
            sql(s).sign_out_everywhere(&by, keep.as_deref())
        })
        .await?
        .value;
    close_devices(&st, &auth.org.org_id, &ids);
    st.auth
        .log("signed_out_everywhere", &[("user", auth.user())]);
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- password

#[derive(Deserialize)]
pub struct ChangePassword {
    current_password: String,
    new_password: String,
}

fn account_key(user: &str) -> String {
    format!("acct:{user}")
}

pub async fn change_password(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    ClientIp(ip): ClientIp,
    JsonBody(b): JsonBody<ChangePassword>,
) -> Result<StatusCode, Response> {
    auth.require_write().map_err(IntoResponse::into_response)?;
    let key = account_key(auth.user());
    if let Err(s) = locked(&st, &auth.org, std::slice::from_ref(&key)).await {
        return Err(lock_response(s));
    }
    let u = auth.user().to_owned();
    let (user, phc) = st
        .read(&auth.org, move |s| {
            Ok((s.get_user(&u)?, sql(s).credential(&u, "password")?))
        })
        .await
        .map_err(|e| ApiError::from(e).into_response())?;
    let Some(phc) = phc else {
        return Err(
            ApiError::new(ErrorCode::Conflict, "This account has no password.").into_response(),
        );
    };
    if !st
        .auth
        .verify_password(&auth.org.org_id, Some(&phc), &b.current_password)
        .await
    {
        fail_account(&st, &auth.org, &key).await;
        st.auth.log("password_change_failed", &[("user", &user.id)]);
        return Err(
            ApiError::field("current_password", "The current password is wrong.")
                .status(StatusCode::FORBIDDEN)
                .into_response(),
        );
    }
    // The current password was right: this attempt is not a guess.
    st.auth.in_org(&auth.org).throttle_succeed(&key).await;
    let ids = [user.handle.as_str(), user.email.as_deref().unwrap_or("")];
    password::check_policy(&b.new_password, &ids)
        .map_err(|m| ApiError::field("new_password", m).into_response())?;
    let hash = st
        .auth
        .hash_password(&auth.org.org_id, &b.new_password)
        .await
        .map_err(|_| ApiError::new(ErrorCode::ServerError, "Try again.").into_response())?;
    st.auth.in_org(&auth.org).throttle_succeed(&key).await;
    let by = account_caller(&auth, ip);
    let ids = st
        .commit(&auth.org, move |s| sql(s).change_password(&by, &hash))
        .await
        .map(|c| c.value)
        .map_err(|e| ApiError::from(e).into_response())?;
    close_devices(&st, &auth.org.org_id, &ids);
    st.auth.log("password_changed", &[("user", &user.id)]);
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- second factor

#[derive(Deserialize)]
pub struct PasswordBody {
    password: String,
}

#[derive(Deserialize)]
pub struct CodeBody {
    code: String,
}

#[derive(Deserialize)]
pub struct DisableBody {
    password: String,
    code: String,
}

pub(super) async fn require_password(
    st: &Arc<AppState>,
    auth: &Authed,
    password: &str,
) -> Result<(), Response> {
    auth.require_write().map_err(IntoResponse::into_response)?;
    let key = account_key(auth.user());
    if let Err(s) = locked(st, &auth.org, std::slice::from_ref(&key)).await {
        return Err(lock_response(s));
    }
    let u = auth.user().to_owned();
    let phc = st
        .read(&auth.org, move |s| sql(s).credential(&u, "password"))
        .await
        .map_err(|e| ApiError::from(e).into_response())?;
    if !st
        .auth
        .verify_password(&auth.org.org_id, phc.as_deref(), password)
        .await
    {
        fail_account(st, &auth.org, &key).await;
        return Err(ApiError::field("password", "The password is wrong.")
            .status(StatusCode::FORBIDDEN)
            .into_response());
    }
    st.auth.in_org(&auth.org).throttle_succeed(&key).await;
    Ok(())
}

/// Asks the signed-in person to prove it is them again: the password when the
/// account has one, else a code of the authenticator or a recovery code. An
/// account that signs in with a passkey or an emailed code only has neither:
/// a sign-in (or password confirmation) within the last ten minutes is the
/// proof for it. An account with an authenticator always sends a code.
pub(super) async fn require_reauth(
    st: &Arc<AppState>,
    auth: &Authed,
    password: Option<&str>,
    code: Option<&str>,
) -> Result<(), Response> {
    let u = auth.user().to_owned();
    let (has_password, has_totp) = st
        .read(&auth.org, move |s| {
            Ok((
                sql(s).credential(&u, "password")?.is_some(),
                sql(s).has_totp(&u)?,
            ))
        })
        .await
        .map_err(|e| ApiError::from(e).into_response())?;
    if has_password {
        return require_password(st, auth, password.unwrap_or("")).await;
    }
    if !has_totp {
        if super::passkeys::is_recent(st, auth)
            .await
            .map_err(IntoResponse::into_response)?
        {
            auth.require_write().map_err(IntoResponse::into_response)?;
            return Ok(());
        }
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "Sign in again, then try again within ten minutes (or set a password).",
        )
        .into_response());
    }
    auth.require_write().map_err(IntoResponse::into_response)?;
    let key = account_key(auth.user());
    if let Err(s) = locked(st, &auth.org, std::slice::from_ref(&key)).await {
        return Err(lock_response(s));
    }
    let (u, c, now) = (
        auth.user().to_owned(),
        code.unwrap_or("").to_owned(),
        st.auth.now_s(),
    );
    let ok = st
        .read(&auth.org, move |s| check_second_factor(s, &u, &c, now))
        .await
        .map_err(|e| ApiError::from(e).into_response())?;
    if !ok {
        fail_account(st, &auth.org, &key).await;
        return Err(ApiError::field("code", "That code is not right.")
            .status(StatusCode::FORBIDDEN)
            .into_response());
    }
    st.auth.in_org(&auth.org).throttle_succeed(&key).await;
    Ok(())
}

pub async fn totp_status(State(st): State<Arc<AppState>>, auth: Authed) -> ApiResult<Json<Value>> {
    let u = auth.user().to_owned();
    let (enabled, left) = st
        .read(&auth.org, move |s| {
            let enabled = match sql(s).credential(&u, "totp")? {
                Some(d) => serde_json::from_str::<Value>(&d)?["confirmed"] == true,
                None => false,
            };
            Ok((enabled, sql(s).count_credentials(&u, "recovery")?))
        })
        .await?;
    Ok(Json(
        json!({ "enabled": enabled, "recovery_codes_left": left }),
    ))
}

/// Starts enrolment: a new secret, active once `confirm` proves a code.
pub async fn totp_enrol(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    JsonBody(b): JsonBody<PasswordBody>,
) -> Result<Json<Value>, Response> {
    require_password(&st, &auth, &b.password).await?;
    let u = auth.user().to_owned();
    let user = st
        .read(&auth.org, {
            let u = u.clone();
            move |s| s.get_user(&u)
        })
        .await
        .map_err(|e| ApiError::from(e).into_response())?;
    let secret = totp::new_secret();
    let data =
        json!({ "secret": totp::base32_encode(&secret), "confirmed": false, "last_step": 0 })
            .to_string();
    let existing = st
        .read(&auth.org, {
            let u = u.clone();
            move |s| sql(s).credential(&u, "totp")
        })
        .await
        .map_err(|e| ApiError::from(e).into_response())?;
    if let Some(d) = existing
        && serde_json::from_str::<Value>(&d).is_ok_and(|v| v["confirmed"] == true)
    {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "A second factor is already set up. Disable it first.",
        )
        .into_response());
    }
    // `set_credential` seals the secret when encryption at rest is on.
    st.read(&auth.org, move |s| sql(s).set_credential(&u, "totp", &data))
        .await
        .map_err(|e| ApiError::from(e).into_response())?;
    let account = user.email.as_deref().unwrap_or(&user.handle);
    Ok(Json(json!({
        "secret": totp::base32_encode(&secret),
        "otpauth_uri": totp::otpauth_uri(&st.auth.cfg.totp_issuer, account, &secret),
    })))
}

fn totp_secret(data: &str) -> Option<Vec<u8>> {
    let v: Value = serde_json::from_str(data).ok()?;
    totp::base32_decode(v["secret"].as_str()?)
}

/// Proves the authenticator works, turns the factor on and returns ten
/// recovery codes (shown once).
pub async fn totp_confirm(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    ClientIp(ip): ClientIp,
    JsonBody(b): JsonBody<CodeBody>,
) -> Result<Json<Value>, Response> {
    auth.require_write().map_err(IntoResponse::into_response)?;
    let key = account_key(auth.user());
    if let Err(s) = locked(&st, &auth.org, std::slice::from_ref(&key)).await {
        return Err(lock_response(s));
    }
    let u = auth.user().to_owned();
    let data = st
        .read(&auth.org, {
            let u = u.clone();
            move |s| sql(s).credential(&u, "totp")
        })
        .await
        .map_err(|e| ApiError::from(e).into_response())?;
    let step = data
        .as_deref()
        .and_then(totp_secret)
        .and_then(|sec| totp::matching_step(&sec, &b.code, st.auth.now_s()));
    let codes = totp::new_recovery_codes();
    let hashes: Vec<String> = codes.iter().map(|c| totp::recovery_hash(c)).collect();
    let ok = match step {
        Some(step) => {
            let by = account_caller(&auth, ip);
            st.commit(&auth.org, move |s| sql(s).enable_totp(&by, step, &hashes))
                .await
                .map_err(|e| ApiError::from(e).into_response())?
                .value
        }
        None => false,
    };
    if !ok {
        fail_account(&st, &auth.org, &key).await;
        return Err(ApiError::field("code", "That code is not right.")
            .status(StatusCode::FORBIDDEN)
            .into_response());
    }
    st.auth.in_org(&auth.org).throttle_succeed(&key).await;
    st.auth.log("totp_enabled", &[("user", &u)]);
    Ok(Json(json!({ "recovery_codes": codes })))
}

/// Checks a second-factor input: a TOTP code (a step is accepted once) or a
/// recovery code (consumed). Blocking storage work; call on the pool.
pub fn check_second_factor(
    s: &dyn crate::store::Storage,
    user: &str,
    input: &str,
    now_s: u64,
) -> crate::store::Result<bool> {
    let input = input.trim();
    if let Some(data) = sql(s).credential(user, "totp")?
        && let Some(step) =
            totp_secret(&data).and_then(|sec| totp::matching_step(&sec, input, now_s))
    {
        return sql(s).totp_advance(user, step, false);
    }
    sql(s).consume_credential(user, "recovery", &totp::recovery_hash(input))
}

pub async fn totp_disable(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    ClientIp(ip): ClientIp,
    JsonBody(b): JsonBody<DisableBody>,
) -> Result<StatusCode, Response> {
    require_password(&st, &auth, &b.password).await?;
    let required = st
        .read(&auth.org, |s| {
            Ok(crate::store::sql(s).org_settings()?["require_two_factor"]
                .as_bool()
                .unwrap_or(false))
        })
        .await
        .map_err(|e| ApiError::from(e).into_response())?;
    if required {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "Your organisation requires a second factor.",
        )
        .into_response());
    }
    let key = account_key(auth.user());
    let (u, code, now) = (auth.user().to_owned(), b.code.clone(), st.auth.now_s());
    let ok = st
        .read(&auth.org, move |s| check_second_factor(s, &u, &code, now))
        .await
        .map_err(|e| ApiError::from(e).into_response())?;
    if !ok {
        fail_account(&st, &auth.org, &key).await;
        return Err(ApiError::field("code", "That code is not right.")
            .status(StatusCode::FORBIDDEN)
            .into_response());
    }
    let by = account_caller(&auth, ip);
    st.commit(&auth.org, move |s| sql(s).disable_totp(&by))
        .await
        .map_err(|e| ApiError::from(e).into_response())?;
    st.auth.log("totp_disabled", &[("user", auth.user())]);
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- invites

fn invite_json(i: &crate::store::InviteRow) -> Value {
    json!({
        "id": i.id, "workspace": i.workspace, "email": i.email, "role": i.role,
        "expires": i.expires, "max_uses": i.max_uses, "uses": i.uses, "created": i.created,
        "conversations": i.conversations,
        "guest_kind": if i.role == "guest" { Some(i.guest_kind.as_str()) } else { None },
        "message": i.message,
        "guest_expires": i.guest_expires,
    })
}

async fn require_admin(st: &AppState, auth: &Authed, w: &str) -> ApiResult<()> {
    let role = workspace_role(st, auth, w).await?;
    if !matches!(role.as_str(), "owner" | "admin") {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "Only workspace admins can manage invites.",
        ));
    }
    super::admin::admin_scope(auth)
}

/// Admins invite anyone. Other members invite plain members when the
/// workspace's `invite_workspace` policy lets them.
async fn invite_gate(st: &AppState, auth: &Authed, w: &str, role: &str) -> ApiResult<()> {
    let admin = auth.has_scope("admin");
    let wrole = workspace_role(st, auth, w).await?;
    if matches!(wrole.as_str(), "owner" | "admin") {
        if role == "admin" && wrole != "owner" {
            return Err(ApiError::new(
                ErrorCode::Forbidden,
                "Only an owner may invite an admin.",
            ));
        }
        return require_admin(st, auth, w).await;
    }
    let (ws, u) = (w.to_owned(), auth.user().to_owned());
    let p = st
        .read(&auth.org, move |s| sql(s).policies_of(&ws, &u, admin))
        .await?;
    if !p.can("invite_workspace") {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "Only workspace admins can manage invites.",
        )
        .with_policy("invite_workspace"));
    }
    if role != "member" {
        return Err(
            ApiError::new(ErrorCode::Forbidden, "Members can only invite members.")
                .with_policy("invite_workspace"),
        );
    }
    Ok(())
}

pub async fn invites(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
) -> ApiResult<Json<Value>> {
    require_admin(&st, &auth, &w).await?;
    let ws = w.clone();
    let rows = st
        .read(&auth.org, move |s| sql(s).list_invites(&ws))
        .await?;
    Ok(Json(
        json!({ "items": rows.iter().map(invite_json).collect::<Vec<_>>() }),
    ))
}

#[derive(Deserialize, Default)]
pub struct CreateInvite {
    role: Option<String>,
    email: Option<String>,
    expires_in_s: Option<u64>,
    max_uses: Option<u32>,
    #[serde(default)]
    conversations: Vec<String>,
    guest_kind: Option<String>,
    /// A personal note for the invitation mail.
    message: Option<String>,
    /// For a guest invite: when the guest account ends (microseconds).
    guest_expires: Option<u64>,
}

/// The inviter's personal note: plain text of at most 500 characters (line
/// breaks allowed, no other control character); empty means none.
pub fn clean_invite_note(m: Option<&str>) -> ApiResult<Option<String>> {
    let Some(m) = m.map(str::trim).filter(|m| !m.is_empty()) else {
        return Ok(None);
    };
    if m.chars().count() > crate::store::MAX_INVITE_NOTE {
        return Err(ApiError::field(
            "message",
            "The note is at most 500 characters.",
        ));
    }
    if m.chars().any(|c| c.is_control() && c != '\n') {
        return Err(ApiError::field("message", "The note is plain text."));
    }
    Ok(Some(m.replace("\r\n", "\n")))
}

pub async fn create_invite(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(w): P<String>,
    JsonBody(b): JsonBody<CreateInvite>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let role = b.role.unwrap_or_else(|| "member".into());
    invite_gate(&st, &auth, &w, &role).await?;
    if !matches!(role.as_str(), "member" | "admin" | "guest") {
        return Err(ApiError::field(
            "role",
            "The role is member, admin or guest.",
        ));
    }
    let guest_kind = b.guest_kind.unwrap_or_else(|| "multi".into());
    if !matches!(guest_kind.as_str(), "multi" | "single") {
        return Err(ApiError::field(
            "guest_kind",
            "guest_kind is multi or single.",
        ));
    }
    if role != "guest" && guest_kind == "single" {
        return Err(ApiError::field(
            "guest_kind",
            "Only a guest invite has a guest kind.",
        ));
    }
    if guest_kind == "single" && b.conversations.len() != 1 {
        return Err(ApiError::field(
            "conversations",
            "A single-conversation guest invite names exactly one conversation.",
        ));
    }
    let message = clean_invite_note(b.message.as_deref())?;
    if let Some(e) = b.guest_expires {
        if role != "guest" {
            return Err(ApiError::field(
                "guest_expires",
                "Only a guest invite has an end date.",
            ));
        }
        if e <= st.auth.now_us() {
            return Err(ApiError::field(
                "guest_expires",
                "The end date must lie ahead.",
            ));
        }
    }
    let mut conversations: Vec<String> = vec![];
    for c in &b.conversations {
        if !conversations.contains(c) {
            conversations.push(c.clone());
        }
    }
    let email = b
        .email
        .map(|e| e.trim().to_lowercase())
        .filter(|e| !e.is_empty());
    if let Some(e) = &email
        && !valid_email(e)
    {
        return Err(ApiError::field("email", "That email address is not valid."));
    }
    let cfg = &st.auth.cfg;
    let ttl = b
        .expires_in_s
        .unwrap_or(cfg.invite_ttl_s)
        .clamp(60, 90 * 24 * 3600);
    let max_uses = b
        .max_uses
        .unwrap_or(if email.is_some() { 1 } else { 100 })
        .clamp(1, 10_000);
    let token = random_token(32);
    let hash = sha256_hex(&token);
    let expires = st.auth.now_us() + ttl * SEC;
    let (ws, by, em, rl, note, guest_expires) = (
        w.clone(),
        auth.user().to_owned(),
        email.clone(),
        role.clone(),
        message.clone(),
        b.guest_expires,
    );
    let row = st
        .commit_by(&auth, move |s| {
            sql(s).create_invite(&NewInvite {
                message: note.as_deref(),
                guest_expires,
                workspace: &ws,
                email: em.as_deref(),
                role: &rl,
                token_hash: &hash,
                expires,
                max_uses,
                created_by: &by,
                conversations: &conversations,
                guest_kind: &guest_kind,
            })
        })
        .await?
        .value;
    let url = format!("{}/invite/{token}", st.public_url(&auth.org.org_id));
    let emailed = match &email {
        Some(to) => mail_invite(&st, &auth.org, to, &url, message.as_deref()).await,
        None => false,
    };
    st.auth.log(
        "invite_created",
        &[("invite", &row.id), ("user", auth.user())],
    );
    let mut v = invite_json(&row);
    v["url"] = url.into();
    v["emailed"] = emailed.into();
    Ok((StatusCode::CREATED, Json(v)))
}

/// Mails the invite link when the server can send mail.
async fn mail_invite(
    st: &Arc<AppState>,
    org: &Org,
    to: &str,
    url: &str,
    note: Option<&str>,
) -> bool {
    let mailer = st.auth.mailer();
    if !mailer.enabled() {
        return false;
    }
    let l = crate::lang::for_mail(st, org, None, Some(to)).await;
    mailer
        .send_in(
            &org.org_id,
            match note {
                Some(n) => crate::auth::templates::invite_with_note(l, url, n),
                None => crate::auth::templates::invite(l, url),
            }
            .to(to.to_owned()),
        )
        .is_ok()
}

/// `POST /v1/admin/invites/{id}/resend`: a new single-use token replaces the
/// old one (which stops working), the expiry starts again and an email invite
/// is mailed again. Same rights as creating the invite; a resend waits a
/// minute after the previous one.
pub async fn resend_invite(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(id): P<String>,
) -> Response {
    match resend_invite_inner(&st, &auth, id).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(wait)) => rate_limited(wait),
        Err(e) => e.into_response(),
    }
}

async fn resend_invite_inner(
    st: &Arc<AppState>,
    auth: &Authed,
    id: String,
) -> ApiResult<Result<Value, u64>> {
    let id2 = id.clone();
    let inv = st
        .read(&auth.org, move |s| sql(s).invite_by_id(&id2))
        .await?;
    invite_gate(st, auth, &inv.workspace, &inv.role).await?;
    // A member the policy lets invite resends their own invites only.
    let wrole = workspace_role(st, auth, &inv.workspace).await?;
    if !matches!(wrole.as_str(), "owner" | "admin")
        && inv.created_by.as_deref() != Some(auth.user())
    {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "Only the person who made an invite, or an admin, resends it.",
        ));
    }
    let token = random_token(32);
    let hash = sha256_hex(&token);
    // The invite keeps the lifetime it was made with, and an expired one stays
    // gone (the store decides).
    let (id2, by) = (id.clone(), auth.user().to_owned());
    let out = st
        .commit_by(auth, move |s| sql(s).resend_invite(&id2, &by, &hash))
        .await?
        .value;
    let row = match out {
        crate::store::Resent::Sent(r) => *r,
        crate::store::Resent::Wait(s) => return Ok(Err(s)),
    };
    let url = format!("{}/invite/{token}", st.public_url(&auth.org.org_id));
    let emailed = match &row.email {
        Some(to) => mail_invite(st, &auth.org, to, &url, row.message.as_deref()).await,
        None => false,
    };
    st.auth
        .log("invite_resent", &[("invite", &id), ("user", auth.user())]);
    let mut v = invite_json(&row);
    v["url"] = url.into();
    v["emailed"] = emailed.into();
    Ok(Ok(v))
}

pub async fn revoke_invite(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P((w, id)): P<(String, String)>,
) -> ApiResult<StatusCode> {
    require_admin(&st, &auth, &w).await?;
    let (id2, by) = (id.clone(), auth.user().to_owned());
    st.commit_by(&auth, move |s| sql(s).revoke_invite(&w, &by, &id2))
        .await?;
    st.auth
        .log("invite_revoked", &[("invite", &id), ("user", auth.user())]);
    Ok(StatusCode::NO_CONTENT)
}

/// A loose syntax check: one `@`, text either side, a dot in the domain.
pub fn valid_email(e: &str) -> bool {
    let Some((local, domain)) = e.split_once('@') else {
        return false;
    };
    e.len() <= 254
        && !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !e
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == ',' || c == '<' || c == '>')
        && !domain.contains('@')
}

/// Keeps the map type used by the page forms in one place.
pub type FormMap = HashMap<String, String>;

/// The code grant of an integration client: the client authenticates with
/// its secret (compared in constant time, before the code is spent), then
/// the integration is installed as a bot with the granted scopes at most.
async fn integration_grant(
    st: &Arc<AppState>,
    org: &Org,
    f: TokenForm,
    ip: Option<IpAddr>,
) -> Response {
    let cid = f.client_id.clone().unwrap_or_default();
    let secret = f.client_secret.clone().unwrap_or_default();
    let c2 = cid.clone();
    let ok = st
        .read(org, move |s| sql(s).client_secret_ok(&c2, &secret))
        .await
        .unwrap_or(false);
    if !ok {
        return oauth_error(
            401,
            "invalid_client",
            "The client could not be authenticated.",
        );
    }
    let (Some(code), Some(verifier)) = (f.code.as_deref(), f.code_verifier.as_deref()) else {
        return oauth_error(
            400,
            "invalid_request",
            "code and code_verifier are required.",
        );
    };
    if !verifier_wellformed(verifier) {
        return oauth_error(400, "invalid_grant", "The code verifier is not valid.");
    }
    let hash = sha256_hex(code);
    let h2 = hash.clone();
    let taken = st
        .commit(org, move |s| sql(s).take_code(&h2, ip))
        .await
        .map(|c| c.value);
    let row = match taken {
        Ok(TakeCode::Ok(r)) => r,
        Ok(TakeCode::Reused { device, user }) => {
            if let Some(d) = device {
                close_devices(st, &org.org_id, std::slice::from_ref(&d));
                st.auth
                    .log("code_reuse", &[("user", &user), ("device", &d)]);
            }
            return already_recorded(oauth_error(
                400,
                "invalid_grant",
                "The code was already used.",
            ));
        }
        Ok(TakeCode::Withdrawn { user }) => {
            return because(dead_app_code(), "account_refused", Some(&user));
        }
        Ok(TakeCode::Expired | TakeCode::Unknown) => {
            return because(dead_app_code(), "invalid_code", None);
        }
        Err(_) => return oauth_error(500, "server_error", "Try again."),
    };
    if row.client != cid
        || f.redirect_uri.as_deref() != Some(row.redirect.as_str())
        || !pkce_matches(verifier, &row.challenge)
    {
        return because(
            oauth_error(
                400,
                "invalid_grant",
                "The redirect URI or code verifier does not match the request.",
            ),
            "code_mismatch",
            Some(&row.user),
        );
    }
    if !row.user_scopes.is_empty() {
        return user_grant(st, org, &cid, &row, &hash, f.scope.as_deref(), ip).await;
    }
    // Never wider than granted.
    let granted: Vec<&str> = row.scope.split_whitespace().collect();
    let scope = match f.scope.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => row.scope.clone(),
        Some(want) => {
            let Ok(asked) = crate::auth::scopes::expand_str(want) else {
                return wider_scope(&row.user);
            };
            if asked.iter().any(|s| !granted.contains(&s.as_str())) {
                return wider_scope(&row.user);
            }
            asked.join(" ")
        }
    };
    let (user, h2) = (row.user.clone(), hash.clone());
    let installed = st
        .commit_as(org, from(ip), move |s| {
            sql(s).install_integration(&cid, &user, &scope, &h2)
        })
        .await;
    match installed {
        Ok(c) => {
            let i = c.value;
            let (h, tid) = (hash.clone(), i.token_id.clone());
            let _ = st
                .read(org, move |s| sql(s).link_code_token(&h, &tid))
                .await;
            st.auth.log("integration_installed", &[("bot", &i.bot)]);
            no_store(
                Json(json!({
                    "access_token": i.token, "token_type": "Bearer", "scope": i.scope,
                    "workspace": i.workspace, "bot": i.bot, "installation": i.installation,
                }))
                .into_response(),
            )
        }
        // Their access ended since they approved: the code went with it.
        Err(StoreError::Gone(_)) => because(dead_app_code(), "account_refused", Some(&row.user)),
        Err(e) => because(
            oauth_error(
                400,
                "invalid_scope",
                "The integration could not be installed.",
            ),
            refusal(&e),
            Some(&row.user),
        ),
    }
}

/// The answer to an app's code that is unknown, expired or withdrawn: the app
/// does not learn which.
fn dead_app_code() -> Response {
    oauth_error(
        400,
        "invalid_grant",
        "The code is invalid, used or expired.",
    )
}

/// A valid code of `user`, exchanged for more than they granted.
fn wider_scope(user: &str) -> Response {
    because(
        oauth_error(400, "invalid_scope", "The scope is wider than was granted."),
        "invalid_scope",
        Some(user),
    )
}

/// Why the store refused what a valid code asked for, in a record's word.
fn refusal(e: &StoreError) -> &'static str {
    match e {
        StoreError::InvalidRequest(_) => "invalid_scope",
        StoreError::Forbidden(_)
        | StoreError::PolicyForbidden { .. }
        | StoreError::NotFound(_)
        | StoreError::Conflict(_) => "account_refused",
        _ => "server_error",
    }
}

/// The exchange of a code that asked for user scopes (protocol 9.13a): a
/// user token for the member who approved, never wider than they approved.
async fn user_grant(
    st: &Arc<AppState>,
    org: &Org,
    client: &str,
    row: &crate::store::CodeRow,
    code_hash: &str,
    want: Option<&str>,
    ip: Option<IpAddr>,
) -> Response {
    let approved: Vec<String> = row
        .user_scopes
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let scopes: Vec<String> = match want.map(str::trim).filter(|s| !s.is_empty()) {
        None => approved,
        Some(w) => {
            let w: Vec<String> = w.split_whitespace().map(str::to_owned).collect();
            if w.iter().any(|s| !approved.contains(s)) {
                return wider_scope(&row.user);
            }
            w
        }
    };
    let (c2, u2, h2) = (client.to_owned(), row.user.clone(), code_hash.to_owned());
    let made = st
        .commit_as(org, from(ip), move |s| {
            sql(s).create_app_grant(&c2, &u2, &scopes, &h2)
        })
        .await;
    match made {
        Ok(c) => {
            let g = c.value;
            st.auth.log(
                "user_token_granted",
                &[("user", &row.user), ("grant", &g.id)],
            );
            no_store(
                Json(json!({
                    "access_token": g.token, "token_type": "Bearer", "scope": g.scope,
                    "workspace": g.workspace, "user": row.user, "grant": g.id,
                }))
                .into_response(),
            )
        }
        // Their access ended since they approved: the code went with it.
        Err(StoreError::Gone(_)) => because(dead_app_code(), "account_refused", Some(&row.user)),
        Err(e) => because(
            oauth_error(
                400,
                "invalid_grant",
                "The app may not act for this account.",
            ),
            refusal(&e),
            Some(&row.user),
        ),
    }
}
