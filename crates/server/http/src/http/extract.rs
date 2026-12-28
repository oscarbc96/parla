//! Extractors: organisation and bearer authentication, JSON bodies with a
//! size limit, and query and path parsing that answer with the protocol
//! error body.

use std::net::IpAddr;
use std::sync::{Arc, OnceLock};

use axum::body::Body;
use axum::extract::{FromRequest, FromRequestParts, Path, Query, Request};
use axum::http::{HeaderMap, header, request::Parts};
use parla_server_ext::{AuthError, CheckContext, OrgContext, Principal};
use protocol::ErrorCode;
use serde::de::DeserializeOwned;

use super::error::{ApiError, ApiResult};
use crate::auth::validator::noting_failure;
use crate::state::AppState;
use crate::store::Storage;

pub type Org = OrgContext<dyn Storage>;

/// Resolves the request's organisation.
pub fn resolve_org(state: &AppState, parts: &Parts) -> ApiResult<Org> {
    let host = parts
        .headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok());
    state
        .resolver
        .resolve(host, parts.uri.path())
        .ok_or_else(|| ApiError::not_found("organisation"))
}

/// The organisation of the request, with no authentication (discovery).
pub struct OrgOnly(pub Org);

impl FromRequestParts<Arc<AppState>> for OrgOnly {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, st: &Arc<AppState>) -> ApiResult<Self> {
        resolve_org(st, parts).map(Self)
    }
}

/// A request that may or may not carry an `Authorization` header: without
/// one, `None` (the event socket then takes its token in a first frame). A
/// header that is there is checked as for [`Authed`].
pub struct MaybeAuthed(pub Option<Authed>);

impl FromRequestParts<Arc<AppState>> for MaybeAuthed {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, st: &Arc<AppState>) -> ApiResult<Self> {
        if parts.headers.contains_key(header::AUTHORIZATION) {
            Authed::from_request_parts(parts, st)
                .await
                .map(|a| Self(Some(a)))
        } else {
            Ok(Self(None))
        }
    }
}

/// The address a request came from (through trusted proxies), for records.
pub struct SourceIp(pub Option<std::net::IpAddr>);

impl SourceIp {
    fn of(parts: &Parts, st: &AppState) -> Self {
        let peer = parts
            .extensions
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|c| c.0.ip());
        let forwarded = parts
            .headers
            .get("x-forwarded-for")
            .and_then(|h| h.to_str().ok());
        Self(st.config.client_ip(peer, forwarded))
    }
}

impl FromRequestParts<Arc<AppState>> for SourceIp {
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(
        parts: &mut Parts,
        st: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        Ok(Self::of(parts, st))
    }
}

/// The bearer token of a request.
pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, t)| t.trim())
        .filter(|t| !t.is_empty())
}

/// An authenticated request: organisation and principal.
pub struct Authed {
    pub org: Org,
    pub principal: Principal,
    /// The client's address, for action records and the later checks of a
    /// connection this request opens.
    pub source_ip: Option<IpAddr>,
}

impl Authed {
    /// Where the records of what this request changes say it came from.
    pub fn source(&self) -> crate::store::RecordSource {
        crate::store::RecordSource {
            device: Some(self.principal.device_id.clone()),
            source_ip: self.source_ip,
        }
    }

    pub fn user(&self) -> &str {
        &self.principal.user_id
    }

    /// Whether the token carries `scope` (`admin` covers every other).
    /// A session or developer token that is not a personal access token has
    /// whatever its principal says; personal tokens only what they were given.
    pub fn has_scope(&self, scope: &str) -> bool {
        let has = |s: &str| self.principal.scope.split_whitespace().any(|x| x == s);
        has("admin") || has(scope)
    }

    /// Whether email addresses may appear in what this caller reads: always
    /// for a member's own session, and for a token only with `users_email_read`.
    pub fn may_see_email(&self) -> bool {
        !self
            .principal
            .device_id
            .starts_with(crate::auth::pat::ID_PREFIX)
            || self.has_scope("users_email_read")
    }

    /// How this caller may use email addresses to find members: a session by
    /// the workspace's visibility rule, a token only with `users_email_read`.
    pub fn email_access(&self) -> crate::store::EmailAccess {
        use crate::store::EmailAccess;
        let token = self
            .principal
            .device_id
            .starts_with(crate::auth::pat::ID_PREFIX)
            || self.is_user_token();
        if !token {
            EmailAccess::ByRule
        } else if self.has_scope("users_email_read") {
            EmailAccess::Granted
        } else {
            EmailAccess::Never
        }
    }

    /// A personal or bot token must hold every scope in `scopes` (`admin`
    /// covers them); a session has no named scopes and passes. Used where a
    /// route's table scope does not cover everything the call reads.
    pub fn require_named(&self, scopes: &[&str]) -> ApiResult<()> {
        if !self
            .principal
            .device_id
            .starts_with(crate::auth::pat::ID_PREFIX)
        {
            return Ok(());
        }
        match scopes.iter().find(|s| !self.has_scope(s)) {
            None => Ok(()),
            Some(missing) => Err(ApiError::new(
                ErrorCode::Forbidden,
                format!("This token lacks the `{missing}` scope."),
            )
            .with_detail(serde_json::json!({ "scope": missing }))),
        }
    }

    /// Whether the caller is a person signed in, and not a personal or bot
    /// token or an app's user token (those are checked by their named scopes).
    pub(crate) fn is_session(&self) -> bool {
        !self
            .principal
            .device_id
            .starts_with(crate::auth::pat::ID_PREFIX)
            && !self.is_user_token()
    }

    /// Whether the caller is an app acting for a member (a user token).
    pub fn is_user_token(&self) -> bool {
        self.principal
            .device_id
            .starts_with(crate::store::app_grants::ID_PREFIX)
    }

    /// Refuses read-only scopes.
    pub fn require_write(&self) -> ApiResult<()> {
        if self.principal.can_write() {
            Ok(())
        } else {
            Err(ApiError::new(
                ErrorCode::Forbidden,
                "This token's scope does not allow changes.",
            ))
        }
    }
}

/// The routes a member held at the enrolment step may still use: who they
/// are, the second-factor and passkey steps, their sessions, and the
/// organisation settings (so an owner can lift the requirement).
fn open_while_enrolling(path: &str) -> bool {
    let rest = path.find("/v1/").map_or(path, |i| &path[i..]);
    rest == "/v1/session"
        || rest == "/v1/admin/org"
        || rest == "/v1/me/reauth"
        || rest == "/v1/me/password"
        || rest.starts_with("/v1/me/totp")
        || rest.starts_with("/v1/me/passkeys")
        || rest.starts_with("/v1/me/sessions")
        || rest.starts_with("/v1/devices")
}

/// In the extensions of a request, filled with who made it once their token
/// is valid: before its scope is checked, so a layer that put it there also
/// knows the caller of a request that was refused.
#[derive(Clone, Default)]
pub struct Caller(pub Arc<OnceLock<(Org, Principal)>>);

impl FromRequestParts<Arc<AppState>> for Authed {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, st: &Arc<AppState>) -> ApiResult<Self> {
        let org = resolve_org(st, parts)?;
        let token = bearer(&parts.headers)
            .ok_or_else(|| ApiError::unauthenticated("A bearer token is required."))?;
        let caller = parts.extensions.get::<Caller>();
        let ip = SourceIp::of(parts, st).0;
        Self::from_token(st, org, token, &parts.method, parts.uri.path(), caller, ip).await
    }
}

/// The answer to a request the store could not serve.
fn try_again() -> ApiError {
    ApiError::new(ErrorCode::ServerError, "Try again shortly.")
        .status(axum::http::StatusCode::SERVICE_UNAVAILABLE)
}

/// Asks whose token this is. A store that did not answer is a server error:
/// clients end the session on a `401`.
async fn check(
    st: &AppState,
    org_id: &str,
    token: &str,
    ip: Option<IpAddr>,
) -> ApiResult<Result<Principal, AuthError>> {
    let context = CheckContext::of_use(ip);
    match noting_failure(st.tokens.validate_with(org_id, token, context)).await {
        (Err(_), true) => Err(try_again()),
        (answer, _) => Ok(answer),
    }
}

impl Authed {
    /// Authenticates `token` for a call of `method` on `path`: the checks of
    /// a bearer request, for a caller (the event socket's first frame) that
    /// got the token another way.
    pub async fn from_token(
        st: &Arc<AppState>,
        org: Org,
        token: &str,
        method: &axum::http::Method,
        path: &str,
        caller: Option<&Caller>,
        ip: Option<std::net::IpAddr>,
    ) -> ApiResult<Self> {
        match check(st, &org.org_id, token, ip).await? {
            Ok(principal) => {
                let uid = principal.user_id.clone();
                let state = crate::store::blocking(&org.storage, move |s| {
                    crate::store::sql(s).access_state(&uid)
                })
                .await
                .map_err(|e| match e {
                    // No such user in this organisation: the token is not one of
                    // its own.
                    crate::store::StoreError::NotFound(_) => {
                        ApiError::unauthenticated("The token is not valid.")
                    }
                    _ => try_again(),
                })?;
                if state.guest_expired {
                    // An expired guest is out at once, with no administration
                    // call needed; a commit closes their sockets.
                    let uid = principal.user_id.clone();
                    let gone = st
                        .commit_from(&org, None, move |s| {
                            crate::store::sql(s).end_expired_guest(&uid)
                        })
                        .await
                        .map_err(|_| try_again())?;
                    if gone.value {
                        return Err(ApiError::new(
                            ErrorCode::TokenRevoked,
                            "This guest access has expired.",
                        )
                        .with_code(ErrorCode::TokenRevoked));
                    }
                }
                if state.deactivated {
                    return Err(ApiError::new(
                        ErrorCode::TokenRevoked,
                        "This account was deactivated.",
                    )
                    .with_code(ErrorCode::TokenRevoked));
                }
                // In no workspace: a sweep may have removed the last membership
                // and ended this token in one commit after it was validated
                // above. Checking it again closes that window (a person who is
                // simply in no workspace still passes).
                if state.unplaced
                    && let Err(e) = check(st, &org.org_id, token, ip).await?
                {
                    return Err(match e {
                        AuthError::Expired => {
                            ApiError::new(ErrorCode::TokenExpired, "The token has expired.")
                                .with_code(ErrorCode::TokenExpired)
                        }
                        AuthError::Invalid => ApiError::unauthenticated("The token is not valid."),
                        AuthError::Revoked => {
                            ApiError::new(ErrorCode::TokenRevoked, "The token was revoked.")
                                .with_code(ErrorCode::TokenRevoked)
                        }
                    });
                }
                if state.must_enrol && !open_while_enrolling(path) {
                    return Err(ApiError::new(
                        ErrorCode::Forbidden,
                        "Your organisation requires a second factor. Set one up first.",
                    )
                    .with_policy("require_two_factor"));
                }
                if let Some(c) = caller {
                    let _ = c.0.set((org.clone(), principal.clone()));
                }
                if principal
                    .device_id
                    .starts_with(crate::store::app_grants::ID_PREFIX)
                    && let Err(need) =
                        crate::auth::user_token::check(method, path, &principal.scope)
                {
                    return Err(ApiError::new(
                        ErrorCode::Forbidden,
                        "This app token may not make that call.",
                    )
                    .with_detail(serde_json::json!({ "scope": need })));
                }
                if principal.device_id.starts_with(crate::auth::pat::ID_PREFIX) {
                    let need = crate::auth::pat::required(method, path);
                    if !crate::auth::scopes::allows(&principal.scope, need) {
                        let name = need.name();
                        return Err(ApiError::new(
                            ErrorCode::Forbidden,
                            format!("This token lacks the `{name}` scope."),
                        )
                        .with_detail(serde_json::json!({ "scope": name })));
                    }
                }
                let auth = Self {
                    org,
                    principal,
                    source_ip: ip,
                };
                // A person's own session: administration needs the `admin`
                // scope here, for every route of the table, and the role in
                // the store. A browser's session is `chat` whatever the role.
                if auth.is_session()
                    && !auth.has_scope("admin")
                    && crate::auth::scopes::session_needs_admin(method, path)
                {
                    return Err(ApiError::needs_admin_scope());
                }
                // Personal, bot and app user tokens; not people's sessions.
                if !auth.is_session() {
                    st.reads.token_used(
                        &auth.org.org_id,
                        auth.user(),
                        &auth.principal.device_id,
                        ip,
                    );
                }
                Ok(auth)
            }
            Err(AuthError::Invalid) => Err(ApiError::unauthenticated("The token is not valid.")),
            Err(AuthError::Expired) => Err(ApiError::new(
                ErrorCode::TokenExpired,
                "The token has expired.",
            )
            .with_code(ErrorCode::TokenExpired)),
            Err(AuthError::Revoked) => Err(ApiError::new(
                ErrorCode::TokenRevoked,
                "The token was revoked.",
            )
            .with_code(ErrorCode::TokenRevoked)),
        }
    }
}

async fn read_body(st: &AppState, body: Body) -> ApiResult<axum::body::Bytes> {
    let max = st.config.max_body_bytes();
    axum::body::to_bytes(body, max).await.map_err(|_| {
        ApiError::new(
            ErrorCode::TooLarge,
            format!("The request body is over {max} bytes."),
        )
    })
}

/// A JSON request body.
pub struct Json<T>(pub T);

impl<T: DeserializeOwned> FromRequest<Arc<AppState>> for Json<T> {
    type Rejection = ApiError;
    async fn from_request(req: Request, st: &Arc<AppState>) -> ApiResult<Self> {
        let bytes = read_body(st, req.into_body()).await?;
        serde_json::from_slice(&bytes)
            .map(Self)
            .map_err(|e| ApiError::invalid(format!("Invalid JSON body: {}", e.classify_name())))
    }
}

/// A JSON body of an MLS commit with its Welcome: a webinar's Welcome is up
/// to 1 MiB decoded (P 9.5.5), over the ordinary body limit. The size rules
/// of the commit itself still apply after parsing.
pub struct LargeJson<T>(pub T);

/// The largest commit request body: the commit and the webinar Welcome in
/// base64url, plus room for the JSON around them.
pub const MAX_COMMIT_BODY: usize =
    (crate::e2ee::MAX_COMMIT + crate::e2ee::MAX_WEBINAR_WELCOME).div_ceil(3) * 4 + 64 * 1024;

impl<T: DeserializeOwned> FromRequest<Arc<AppState>> for LargeJson<T> {
    type Rejection = ApiError;
    async fn from_request(req: Request, st: &Arc<AppState>) -> ApiResult<Self> {
        let max = st.config.max_body_bytes().max(MAX_COMMIT_BODY);
        let bytes = axum::body::to_bytes(req.into_body(), max)
            .await
            .map_err(|_| {
                ApiError::new(
                    ErrorCode::TooLarge,
                    format!("The request body is over {max} bytes."),
                )
            })?;
        serde_json::from_slice(&bytes)
            .map(Self)
            .map_err(|e| ApiError::invalid(format!("Invalid JSON body: {}", e.classify_name())))
    }
}

/// A JSON body that may be empty (then `T::default()`).
pub struct OptJson<T>(pub T);

impl<T: DeserializeOwned + Default> FromRequest<Arc<AppState>> for OptJson<T> {
    type Rejection = ApiError;
    async fn from_request(req: Request, st: &Arc<AppState>) -> ApiResult<Self> {
        let bytes = read_body(st, req.into_body()).await?;
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(Self(T::default()));
        }
        serde_json::from_slice(&bytes)
            .map(Self)
            .map_err(|e| ApiError::invalid(format!("Invalid JSON body: {}", e.classify_name())))
    }
}

/// A body as raw JSON, for the `PATCH` null-versus-absent rule.
pub struct RawJson(pub serde_json::Value);

impl FromRequest<Arc<AppState>> for RawJson {
    type Rejection = ApiError;
    async fn from_request(req: Request, st: &Arc<AppState>) -> ApiResult<Self> {
        let bytes = read_body(st, req.into_body()).await?;
        serde_json::from_slice(&bytes)
            .map(Self)
            .map_err(|e| ApiError::invalid(format!("Invalid JSON body: {}", e.classify_name())))
    }
}

trait ClassifyName {
    fn classify_name(&self) -> &'static str;
}

impl ClassifyName for serde_json::Error {
    /// A description that never repeats the offending input.
    fn classify_name(&self) -> &'static str {
        use serde_json::error::Category::*;
        match self.classify() {
            Io => "read error",
            Syntax => "malformed JSON",
            Data => "a field has the wrong type or is missing",
            Eof => "unexpected end of input",
        }
    }
}

/// Query string, parse failures as `400 invalid_request`.
pub struct Q<T>(pub T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequestParts<S> for Q<T> {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, s: &S) -> ApiResult<Self> {
        Query::<T>::from_request_parts(parts, s)
            .await
            .map(|q| Self(q.0))
            .map_err(|_| ApiError::invalid("Invalid query parameter."))
    }
}

/// Path parameters, parse failures as `400 invalid_request`.
pub struct P<T>(pub T);

impl<T: DeserializeOwned + Send, S: Send + Sync> FromRequestParts<S> for P<T> {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, s: &S) -> ApiResult<Self> {
        Path::<T>::from_request_parts(parts, s)
            .await
            .map(|p| Self(p.0))
            .map_err(|_| ApiError::invalid("Invalid path parameter."))
    }
}
