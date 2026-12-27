//! The browser half of sign-in: the authorisation endpoint, the sign-in and
//! second-factor forms, first-owner setup, invitations, password reset and
//! open sign-up. Server-rendered, no script, a cookie session separate from
//! API tokens, and a CSRF token on every form post.

use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use protocol::{ConversationKind, CreateConversation};
use serde::{Deserialize, Serialize};

use super::auth::{
    Addr, ClientIp, Form, FormMap, check_second_factor, close_devices, fail_account, fail_address,
    fail_sign_in, locked, may_admin, passed, secret_sent, secret_used, valid_email,
};
use super::extract::{Org, OrgOnly, P, Q};
use super::pages_ui::{self as ui, AccountValues, Ctx, SetupValues};
use crate::auth::oauth::{challenge_wellformed, grant_scope, redirect_allowed, with_query};
use crate::auth::password;
use crate::auth::tokens::{ct_eq_str, random_digits, random_token, sha256_hex};
use crate::state::AppState;
use crate::store::{
    NewCode, NewUser, NewWebSession, StoreError, WebSession, first_factor_passed,
    sign_in_completed, sign_in_failed, sql,
};

const COOKIE: &str = "parla_sid";
const SEC: u64 = 1_000_000;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/oauth/authorize", get(authorize))
        .route("/oauth/continue", get(continue_get).post(continue_post))
        .route("/signin", post(signin))
        .route("/signin/code", post(signin_code))
        .route("/signin/email", post(signin_email))
        .route("/signin/with/{m}", post(super::redirect_sign_in::start))
        .route("/setup", get(setup_get).post(setup_post))
        .route("/invite/{token}", get(invite_get).post(invite_post))
        .route("/reset", get(reset_get).post(reset_post))
        .route("/reset/{token}", get(reset_form_get).post(reset_form_post))
        .route("/signup", get(signup_get).post(signup_post))
}

// ---------------------------------------------------------------- plumbing

/// The client's address (as for throttling), without taking a password slot.
pub struct ClientAddr(pub String);

impl axum::extract::FromRequestParts<Arc<AppState>> for ClientAddr {
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        st: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        let peer = parts
            .extensions
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|c| c.0.ip());
        let fwd = parts
            .headers
            .get("x-forwarded-for")
            .and_then(|h| h.to_str().ok());
        Ok(Self(st.config.client_addr(peer, fwd)))
    }
}

pub(super) struct Sess {
    pub(super) hash: String,
    pub(super) s: WebSession,
}

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Authz {
    pub(super) redirect_uri: String,
    pub(super) state: String,
    pub(super) challenge: String,
    pub(super) scope: String,
    /// The id of the integration client the request is for, if any.
    #[serde(default)]
    pub(super) client: Option<String>,
    /// The user scopes asked for (a user-token grant; `scope` is empty then).
    #[serde(default)]
    pub(super) user_scopes: String,
    /// The request is the browser client's (`parla-web`): chat scope only.
    #[serde(default)]
    pub(super) web: bool,
}

fn cookie_of(h: &HeaderMap) -> Option<String> {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|p| {
            p.trim()
                .strip_prefix(&format!("{COOKIE}="))
                .map(str::to_owned)
        })
        .find(|v| !v.is_empty())
}

pub(super) fn loopback_http(url: &str) -> bool {
    ["http://127.0.0.1", "http://localhost", "http://[::1]"]
        .iter()
        .any(|p| {
            url.strip_prefix(p)
                .is_some_and(|r| r.is_empty() || r.starts_with([':', '/']))
        })
}

/// The path of a URL without query or fragment, `/` when it has none; never
/// ends with `/` otherwise.
#[doc(hidden)]
pub fn url_path(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let path = rest.find('/').map_or("", |i| &rest[i..]);
    let path = path
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/');
    if path.is_empty() {
        "/".into()
    } else {
        path.to_owned()
    }
}

fn cookie_header(st: &AppState, org: &Org, value: &str, max_age_s: u64) -> HeaderValue {
    // The path of the organisation's own public URL: organisations told
    // apart by path get cookies that do not meet (the built-in server's is
    // its configured prefix, as before).
    let public = st.public_url(&org.org_id);
    let path = url_path(&public);
    let secure = if loopback_http(&public) {
        ""
    } else {
        "; Secure"
    };
    HeaderValue::from_str(&format!(
        "{COOKIE}={value}; Path={path}; Max-Age={max_age_s}; HttpOnly; SameSite=Lax{secure}"
    ))
    .expect("cookie is ascii")
}

pub(super) fn respond(status: StatusCode, body: String, cookie: Option<HeaderValue>) -> Response {
    let csp = ui::csp_for(&body);
    let has_body = !body.is_empty();
    let mut r = (status, body).into_response();
    let h = r.headers_mut();
    if has_body {
        h.insert(
            header::CONTENT_LANGUAGE,
            HeaderValue::from_static(crate::lang::current().code()),
        );
    }
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_str(&csp).expect("ascii"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    // Never `same-origin`, the guest page's value (S 8.6.11): a page of
    // this origin that opens this one loses its handle on it.
    h.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("noopener-allow-popups"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Some(c) = cookie {
        h.append(header::SET_COOKIE, c);
    }
    r
}

fn ok_page(body: String) -> Response {
    respond(StatusCode::OK, body, None)
}

pub(super) fn redirect(status: StatusCode, to: &str, cookie: Option<HeaderValue>) -> Response {
    let mut r = respond(status, String::new(), cookie);
    r.headers_mut().insert(
        header::LOCATION,
        HeaderValue::from_str(to).unwrap_or_else(|_| HeaderValue::from_static("/")),
    );
    r
}

pub(super) fn throttled(lock: super::auth::Lock) -> Response {
    let (status, page, secs) = match lock {
        super::auth::Lock::Wait(secs) => (StatusCode::TOO_MANY_REQUESTS, ui::too_many(secs), secs),
        // The counters cannot be written: no attempt is let through.
        super::auth::Lock::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, ui::unavailable(), 5),
    };
    let mut r = respond(status, page, None);
    r.headers_mut().insert(
        header::RETRY_AFTER,
        HeaderValue::from_str(&secs.to_string()).expect("digits"),
    );
    r
}

pub(super) fn server_error() -> Response {
    respond(
        StatusCode::INTERNAL_SERVER_ERROR,
        ui::server_error_page(),
        None,
    )
}

pub(super) async fn load(st: &AppState, org: &Org, h: &HeaderMap) -> Option<Sess> {
    load_hash(st, org, sha256_hex(&cookie_of(h)?)).await
}

/// The live session whose cookie hashes to `hash`.
pub(super) async fn load_hash(st: &AppState, org: &Org, hash: String) -> Option<Sess> {
    let (hh, now) = (hash.clone(), st.auth.now_us());
    let s = st
        .read(org, move |s| sql(s).web_session(&hh, now))
        .await
        .ok()??;
    Some(Sess { hash, s })
}

/// A new anonymous session: its cookie header and the session.
async fn create(
    st: &AppState,
    org: &Org,
    authz: Option<&Authz>,
    addr: &str,
) -> Result<(HeaderValue, Sess), Response> {
    let (value, csrf) = (random_token(32), random_token(24));
    let hash = sha256_hex(&value);
    let ttl = st.auth.cfg.anon_session_ttl_s;
    let expires = st.auth.now_us() + ttl * SEC;
    let authz_json = authz.map(|a| serde_json::to_string(a).expect("serialisable"));
    let (h, c, a) = (hash.clone(), csrf.clone(), authz_json.clone());
    let (addr_hash, per_addr) = (sha256_hex(addr), st.auth.cfg.anon_sessions_per_addr);
    st.read(org, move |s| {
        sql(s).web_session_new(&h, &c, a.as_deref(), expires, Some((&addr_hash, per_addr)))
    })
    .await
    .map_err(|_| server_error())?;
    Ok((
        cookie_header(st, org, &value, ttl),
        Sess {
            hash,
            s: WebSession {
                csrf,
                user: None,
                stage: "anon".into(),
                authz: authz_json,
                extra: None,
                expires,
            },
        },
    ))
}

/// The caller's session, or a fresh one (with its `Set-Cookie`).
async fn session_for_get(
    st: &AppState,
    org: &Org,
    h: &HeaderMap,
    addr: &str,
) -> Result<(Sess, Option<HeaderValue>), Response> {
    match load(st, org, h).await {
        Some(s) => Ok((s, None)),
        None => create(st, org, None, addr).await.map(|(c, s)| (s, Some(c))),
    }
}

/// A form post needs a live session and a matching CSRF token.
pub(super) async fn guard(
    st: &AppState,
    org: &Org,
    h: &HeaderMap,
    f: &FormMap,
) -> Result<Sess, Response> {
    let bad = || respond(StatusCode::FORBIDDEN, ui::session_expired(), None);
    let s = load(st, org, h).await.ok_or_else(bad)?;
    match f.get("csrf") {
        Some(c) if ct_eq_str(c, &s.s.csrf) => Ok(s),
        _ => Err(bad()),
    }
}

/// How a browser session came to be.
pub(super) enum Entry<'a> {
    /// A sign-in with this method from this address: it is recorded.
    SignIn(&'a str, Option<std::net::IpAddr>),
    /// A one-use link of a signed-in session.
    Link,
    /// Nobody is signed in.
    Anonymous,
}

/// Replaces the session by a new one (a new cookie value) after a change of
/// who is signed in, so an old cookie never gains rights.
pub(super) async fn rotate(
    st: &AppState,
    org: &Org,
    old: &str,
    user: Option<&str>,
    stage: &str,
    authz: Option<&str>,
    entry: Entry<'_>,
) -> Result<(HeaderValue, String), Response> {
    let (value, csrf) = (random_token(32), random_token(24));
    let hash = sha256_hex(&value);
    if stage == "full"
        && let (Some(u), Some(l)) = (user, crate::lang::asked())
    {
        // A member with no language yet keeps the one their browser asked for.
        let u = u.to_owned();
        let _ = st.read(org, move |s| sql(s).adopt_language(&u, l)).await;
    }
    let ttl = if stage == "full" {
        st.read(org, |s| sql(s).session_lifetime_s())
            .await
            .ok()
            .flatten()
            .unwrap_or(st.auth.cfg.web_session_ttl_s)
    } else {
        st.auth.cfg.anon_session_ttl_s
    };
    let expires = st.auth.now_us() + ttl * SEC;
    let (o, h, c) = (old.to_owned(), hash, csrf.clone());
    let (m, record) = match (entry, user) {
        (Entry::SignIn(m, ip), Some(u)) => {
            let record = if stage == "mfa" {
                first_factor_passed(u, m, ip)
            } else {
                sign_in_completed(u, m, ip)
            };
            (Some(m.to_owned()), Some(record))
        }
        (Entry::SignIn(m, _), None) => (Some(m.to_owned()), None),
        (Entry::Link, _) => (Some("link".to_owned()), None),
        (Entry::Anonymous, _) => (None, None),
    };
    let (u, stg, a) = (
        user.map(str::to_owned),
        stage.to_owned(),
        authz.map(str::to_owned),
    );
    st.commit(org, move |s| {
        let new = NewWebSession {
            id_hash: &h,
            csrf: &c,
            user: u.as_deref(),
            stage: &stg,
            authz: a.as_deref(),
            extra: m.as_deref(),
            expires,
        };
        sql(s).web_session_replace(&o, &new, record)
    })
    .await
    .map_err(|_| server_error())?;
    Ok((cookie_header(st, org, &value, ttl), csrf))
}

pub(super) struct Flags {
    prefix: String,
    reset: bool,
    signup: bool,
    password: bool,
    passkey: bool,
    email_code: bool,
    /// Offered redirect methods: name and button text.
    methods: Vec<(String, String)>,
}

impl Flags {
    pub(super) fn ctx(&self) -> Ctx<'_> {
        Ctx {
            prefix: &self.prefix,
            reset: self.reset,
            signup: self.signup,
            password: self.password,
            passkey: self.passkey,
            email_code: self.email_code,
            methods: &self.methods,
        }
    }
}

pub(super) async fn flags(st: &AppState, org: &Org) -> Flags {
    let open = signup_policy(st, org).await.0;
    Flags {
        prefix: st.config.prefix(),
        reset: st.auth.mailer().enabled(),
        signup: open,
        password: st.auth.cfg.password_login,
        passkey: crate::auth::passkey::allowed_for_url(&st.public_url(&org.org_id)),
        email_code: email_code_offered(st, org).await,
        methods: st
            .seams
            .offered_redirects(&org.org_id)
            .iter()
            .map(|m| {
                let label = m.label(&org.org_id, crate::lang::current().code());
                (m.name().to_owned(), label)
            })
            .collect(),
    }
}

/// Whether the redirect methods let this account use the built-in sign-in (a
/// password or an emailed code). `None` is a name with no account: the methods
/// are asked all the same, so the time does not say which accounts exist.
pub(super) async fn password_allowed(st: &AppState, org: &Org, user: Option<&str>) -> bool {
    let mut allowed = true;
    for m in st.seams.offered_redirects(&org.org_id) {
        allowed &= m.password_allowed(org, user).await;
    }
    allowed || user.is_none()
}

/// Whether emailed sign-in codes are offered and accepted: mail is set up,
/// the organisation turned them on, and the built-in sign-in is the way in
/// (a replaced authenticator, or password sign-in switched off, means no
/// built-in sign-in at all).
pub(super) async fn email_code_offered(st: &AppState, org: &Org) -> bool {
    st.auth.mailer().enabled()
        && st.auth.cfg.password_login
        && st
            .seams
            .authenticator
            .methods()
            .iter()
            .any(|m| m == "password")
        && st
            .read(org, |s| sql(s).org_flag("email_code_sign_in"))
            .await
            .unwrap_or(false)
}

/// `(open, allowed email domains)`.
async fn signup_policy(st: &AppState, org: &Org) -> (bool, Vec<String>) {
    st.read(org, |s| {
        Ok((
            sql(s).auth_setting("signup")?,
            sql(s).auth_setting("signup_domains")?,
        ))
    })
    .await
    .map_or((false, vec![]), |(mode, domains)| {
        let domains: Vec<String> = domains
            .unwrap_or_default()
            .split(',')
            .map(|d| d.trim().to_lowercase())
            .filter(|d| !d.is_empty())
            .collect();
        // A domain allow list without email to check the address proves
        // nothing: sign-up stays closed.
        let open =
            mode.as_deref() == Some("open") && (domains.is_empty() || st.auth.mailer().enabled());
        (open, domains)
    })
}

pub(super) fn valid_handle(h: &str) -> Option<String> {
    let h = h.trim().to_lowercase();
    let ok = (1..=32).contains(&h.len())
        && h.starts_with(|c: char| c.is_ascii_alphanumeric())
        && h.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    ok.then_some(h)
}

fn field<'a>(f: &'a FormMap, k: &str) -> &'a str {
    f.get(k).map_or("", |s| s.trim())
}

// ---------------------------------------------------------------- authorise

#[derive(Deserialize, Default)]
pub struct AuthorizeQuery {
    response_type: Option<String>,
    client_id: Option<String>,
    redirect_uri: Option<String>,
    state: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    scope: Option<String>,
    /// What an app asks a member for, to act for them (protocol 9.13a).
    user_scope: Option<String>,
}

fn error_redirect(
    st: &AppState,
    org: &Org,
    uri: &str,
    state: Option<&str>,
    err: &str,
    desc: &str,
) -> Response {
    let mut p = vec![("error", err), ("error_description", desc)];
    if let Some(s) = state {
        p.push(("state", s));
    }
    let iss = st.public_url(&org.org_id);
    p.push(("iss", &iss));
    redirect(StatusCode::FOUND, &with_query(uri, &p), None)
}

/// RFC 6749 section 4.1.1 with PKCE (RFC 7636), `iss` (RFC 9207).
pub async fn authorize(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    ClientAddr(caddr): ClientAddr,
    headers: HeaderMap,
    Q(q): Q<AuthorizeQuery>,
) -> Response {
    let cfg = &st.auth.cfg;
    // An integration client is looked up; its redirect URIs match exactly.
    let integration = match q.client_id.as_deref() {
        Some(id) if id.starts_with("ic_") => {
            let id = id.to_owned();
            st.read(&org, move |s| sql(s).client_by_id(&id))
                .await
                .ok()
                .flatten()
        }
        _ => None,
    };
    // The browser client: its own redirect rules, chat scope only.
    let web = integration.is_none() && q.client_id.as_deref() == Some(cfg.web_client_id.as_str());
    // Without a trusted client and redirect there is nobody to send the user back to.
    let (Some(uri), true) = (
        q.redirect_uri.as_deref(),
        integration.is_some() || web || q.client_id.as_deref() == Some(cfg.client_id.as_str()),
    ) else {
        return respond(StatusCode::BAD_REQUEST, ui::authorize_error(), None);
    };
    let uri_ok = match &integration {
        Some(c) => c.redirect_uris.iter().any(|r| r == uri),
        None if web => crate::auth::oauth::web_redirect_allowed(
            cfg,
            &st.public_url(&org.org_id),
            crate::web_client::available(&st).is_some(),
            !st.config.dev_tokens.is_empty(),
            uri,
        ),
        None => redirect_allowed(cfg, uri),
    };
    if !uri_ok {
        return respond(StatusCode::BAD_REQUEST, ui::authorize_error(), None);
    }
    let state = q
        .state
        .as_deref()
        .filter(|s| !s.is_empty() && s.len() <= 512);
    let fail = |e: &str, d: &str| error_redirect(&st, &org, uri, state, e, d);
    if q.response_type.as_deref() != Some("code") {
        return fail(
            "unsupported_response_type",
            "Only response_type=code is supported.",
        );
    }
    let Some(state_v) = state else {
        return fail("invalid_request", "state is required.");
    };
    let challenge = q.code_challenge.as_deref().unwrap_or("");
    if q.code_challenge_method.as_deref() != Some("S256") || !challenge_wellformed(challenge) {
        return fail(
            "invalid_request",
            "PKCE with code_challenge_method=S256 is required.",
        );
    }
    let mut scope = q.scope.clone().unwrap_or_default();
    // An app asking for a user token: its own scopes, none for a bot.
    let mut user_scopes = String::new();
    if let Some(us) = q.user_scope.as_deref().filter(|s| !s.trim().is_empty()) {
        let Some(c) = &integration else {
            return fail("invalid_scope", "Only an app may ask for user scopes.");
        };
        let want: Vec<String> = us.split_whitespace().map(str::to_owned).collect();
        let ok = want.len() <= 8
            && crate::store::app_grants::normalize(&want).is_ok()
            && want.iter().all(|s| c.user_scopes.contains(s));
        if !ok || !scope.trim().is_empty() {
            return fail("invalid_scope", "The app may not ask for that scope.");
        }
        user_scopes = crate::store::app_grants::normalize(&want)
            .unwrap_or_default()
            .join(" ");
        scope = String::new();
    }
    if user_scopes.is_empty()
        && let Some(c) = &integration
    {
        // A subset of the client's scopes; nothing asked means all of them.
        let want: Vec<String> = if scope.trim().is_empty() {
            vec![]
        } else {
            match crate::auth::scopes::expand_str(&scope) {
                Ok(w) => w,
                Err(_) => return fail("invalid_scope", "Unknown scope."),
            }
        };
        if want.iter().any(|s| !c.scopes.iter().any(|x| x == s)) {
            return fail("invalid_scope", "The client may not ask for that scope.");
        }
        scope = if want.is_empty() {
            c.scopes.join(" ")
        } else {
            c.scopes
                .iter()
                .filter(|s| want.contains(s))
                .cloned()
                .collect::<Vec<_>>()
                .join(" ")
        };
    } else if user_scopes.is_empty() && grant_scope(&scope, true).is_err() {
        return fail("invalid_scope", "Unknown scope.");
    }
    let authz = Authz {
        redirect_uri: uri.to_owned(),
        state: state_v.to_owned(),
        challenge: challenge.to_owned(),
        scope,
        client: integration.as_ref().map(|c| c.id.clone()),
        user_scopes,
        web,
    };
    let authz_json = serde_json::to_string(&authz).expect("serialisable");
    let fl = flags(&st, &org).await;
    if let Some(s) = load(&st, &org, &headers).await
        && s.s.stage == "full"
        && let Some(uid) = s.s.user.clone()
    {
        let (h, u, a, exp, m) = (
            s.hash.clone(),
            uid.clone(),
            authz_json,
            s.s.expires,
            s.s.extra.clone(),
        );
        let r = st
            .read(&org, move |st2| {
                sql(st2).web_session_update(&h, Some(&u), "full", Some(&a), m.as_deref(), exp)
            })
            .await;
        if r.is_err() {
            return server_error();
        }
        return continue_page(&st, &org, &s.s.csrf, &uid, &fl, &authz).await;
    }
    match create(&st, &org, Some(&authz), &caddr).await {
        Ok((cookie, s)) => respond(
            StatusCode::OK,
            ui::sign_in(&fl.ctx(), &s.s.csrf, None, ""),
            Some(cookie),
        ),
        Err(r) => r,
    }
}

async fn continue_page(
    st: &AppState,
    org: &Org,
    csrf: &str,
    user: &str,
    fl: &Flags,
    authz: &Authz,
) -> Response {
    let u = user.to_owned();
    let who = match st.read(org, move |s| s.get_user(&u)).await {
        Ok(u) => u.display_name_or_handle(),
        Err(_) => return server_error(),
    };
    if let Some(cid) = authz.client.clone() {
        let cid2 = cid.clone();
        let Ok(Some(c)) = st.read(org, move |s| sql(s).client_by_id(&cid2)).await else {
            return respond(StatusCode::BAD_REQUEST, ui::authorize_error(), None);
        };
        let ws = c.workspace.clone();
        let wsname = st
            .read(org, move |s| sql(s).workspace_name(&ws))
            .await
            .unwrap_or_default();
        if !authz.user_scopes.is_empty() {
            let scopes: Vec<&str> = authz.user_scopes.split_whitespace().collect();
            return ok_page(ui::user_consent_page(
                &fl.ctx(),
                csrf,
                &who,
                &c.name,
                &wsname,
                &scopes,
                &authz_digest(authz),
            ));
        }
        // An install hands over the bot's token, and the page has no `admin`
        // scope to ask for: only the member who holds the install replaces it.
        let (ws, u, cid2) = (c.workspace.clone(), user.to_owned(), cid.clone());
        let Ok(taken) = st
            .read(org, move |s| sql(s).installed_by_other(&ws, &u, &cid2))
            .await
        else {
            return server_error();
        };
        if taken {
            let html = ui::installed_page(
                &fl.ctx(),
                csrf,
                &who,
                &c.name,
                &wsname,
                &authz_digest(authz),
            );
            return respond(StatusCode::FORBIDDEN, html, None);
        }
        let scopes: Vec<&str> = authz.scope.split_whitespace().collect();
        return ok_page(ui::consent_page(
            &fl.ctx(),
            csrf,
            &who,
            &c.name,
            &wsname,
            &scopes,
            &authz_digest(authz),
        ));
    }
    ok_page(ui::continue_page(
        &fl.ctx(),
        csrf,
        &who,
        &authz_digest(authz),
    ))
}

/// Binds a consent form to the request it shows: a digest of the client,
/// redirect, scopes, state and challenge. A second `authorize` in another tab
/// replaces the stored request, so a stale form no longer matches it.
fn authz_digest(a: &Authz) -> String {
    sha256_hex(&format!(
        "{}\n{}\n{}\n{}\n{}\n{}\n{}",
        a.client.as_deref().unwrap_or(""),
        a.redirect_uri,
        a.scope,
        a.state,
        a.challenge,
        a.user_scopes,
        a.web
    ))
}

trait DisplayName {
    fn display_name_or_handle(&self) -> String;
}

impl DisplayName for crate::store::User {
    fn display_name_or_handle(&self) -> String {
        if self.display_name.is_empty() {
            self.handle.clone()
        } else {
            self.display_name.clone()
        }
    }
}

pub(super) fn stored_authz(s: &Sess) -> Option<Authz> {
    serde_json::from_str(s.s.authz.as_deref()?).ok()
}

// ---------------------------------------------------------------- sign-in

/// The reset form an account an admin marked for a password reset goes to
/// (a one-time link, like the emailed one): `None` when it is not marked,
/// `Some(Err)` when the link could not be made. An account that may not use a
/// password is not asked for a new one: the mark stays until it may.
/// `method` is the one that was accepted, for the record.
pub(super) async fn forced_reset_path(
    st: &AppState,
    org: &Org,
    prefix: &str,
    (user, method): (&str, &str),
    ip: Option<std::net::IpAddr>,
) -> Option<Result<String, ()>> {
    let u = user.to_owned();
    let marked = st
        .read(org, move |s| sql(s).must_reset_password(&u))
        .await
        .unwrap_or(false);
    if !marked || !password_allowed(st, org, Some(user)).await {
        return None;
    }
    let token = random_token(32);
    let h = sha256_hex(&token);
    let expires = st.auth.now_us() + st.auth.cfg.reset_ttl_s * SEC;
    let (u, m) = (user.to_owned(), method.to_owned());
    let put = st
        .commit(org, move |s| {
            sql(s).demand_password_reset(&u, &h, expires, &m, ip)
        })
        .await;
    if put.is_err() {
        return Some(Err(()));
    }
    st.auth.log("password_reset_required", &[("user", user)]);
    Some(Ok(format!("{prefix}/reset/{token}")))
}

/// An account an admin marked for a password reset does not get a session:
/// having proved who they are, they go straight to the reset form.
async fn forced_reset(
    st: &AppState,
    org: &Org,
    fl: &Flags,
    accepted: (&str, &str),
    ip: Option<std::net::IpAddr>,
) -> Option<Response> {
    match forced_reset_path(st, org, &fl.prefix, accepted, ip).await? {
        Ok(path) => Some(redirect(StatusCode::SEE_OTHER, &path, None)),
        Err(()) => Some(server_error()),
    }
}

/// A first factor that was accepted.
pub(super) struct FirstFactor<'a> {
    pub(super) user: &'a str,
    /// The account has a second factor, which is asked next.
    pub(super) mfa: bool,
    /// The sign-in method, for the session and the records.
    pub(super) method: &'a str,
    /// The security log's word for it when a second factor follows.
    pub(super) log: &'a str,
    pub(super) ip: Option<std::net::IpAddr>,
}

/// What follows every accepted first factor: a forced reset, or a new session
/// and then the second factor or the rest of the authorisation.
pub(super) async fn first_factor(
    st: &AppState,
    org: &Org,
    fl: &Flags,
    session: &str,
    authz: &str,
    f: FirstFactor<'_>,
) -> Response {
    if !f.mfa
        && let Some(r) = forced_reset(st, org, fl, (f.user, f.method), f.ip).await
    {
        return r;
    }
    let (stage, label) = if f.mfa {
        ("mfa", f.log)
    } else {
        ("full", "web_sign_in")
    };
    st.auth.log(label, &[("user", f.user)]);
    let entry = Entry::SignIn(f.method, f.ip);
    let rotated = rotate(st, org, session, Some(f.user), stage, Some(authz), entry).await;
    let (cookie, csrf) = match rotated {
        Ok(v) => v,
        Err(r) => return r,
    };
    if f.mfa {
        respond(
            StatusCode::OK,
            ui::second_factor(&fl.ctx(), &csrf, None),
            Some(cookie),
        )
    } else {
        redirect(
            StatusCode::SEE_OTHER,
            &format!("{}/oauth/continue", fl.prefix),
            Some(cookie),
        )
    }
}

pub async fn signin(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    Addr(addr, _slot): Addr,
    headers: HeaderMap,
    Form(f): Form<FormMap>,
) -> Response {
    let sess = match guard(&st, &org, &headers, &f).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let fl = flags(&st, &org).await;
    if !fl.password {
        return respond(
            StatusCode::FORBIDDEN,
            ui::sign_in(&fl.ctx(), &sess.s.csrf, None, ""),
            None,
        );
    }
    let Some(authz) = sess.s.authz.clone() else {
        return respond(StatusCode::BAD_REQUEST, ui::authorize_error(), None);
    };
    let ident: String = field(&f, "identifier").chars().take(200).collect();
    let key = format!("acct:{}", ident.to_lowercase());
    // Handle and email address share one budget once the account is known.
    // An unknown identifier is charged a throwaway key of its own in the
    // same place, so a known and an unknown account cost the same number of
    // write transactions (one to reserve, one to confirm) and the time does
    // not say which exists.
    let named = {
        let id2 = ident.clone();
        st.read(&org, move |s| sql(s).find_signin_user(&id2))
            .await
            .ok()
            .flatten()
            .map(|u| u.id)
    };
    let uid_key = match &named {
        Some(id) => format!("acct:{id}"),
        None => format!("acct:~{}", random_token(12)),
    };
    let keys = [format!("addr:{addr}"), key.clone(), uid_key.clone()];
    let held = match locked(&st, &org, &keys).await {
        Ok(h) => h,
        Err(l) => return throttled(l),
    };
    // Same work, same answer for an unknown account and a wrong password
    // (the sign-in method decides; the built-in one checks a password).
    let form: std::collections::BTreeMap<String, String> =
        f.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    // Whether the account may use a password is asked before the password is
    // checked and told after, with the answer for a wrong one.
    let allowed = password_allowed(&st, &org, named.as_deref()).await;
    let method = st.seams.form_method();
    let (user_id, reason) = match st.seams.authenticator.authenticate(&org, &form).await {
        parla_server_ext::SignIn::Accepted {
            user_id,
            second_factor: mfa,
        } => {
            // An authenticator may know the account by another name.
            let allowed = if named.as_deref() == Some(user_id.as_str()) {
                allowed
            } else {
                password_allowed(&st, &org, Some(&user_id)).await
            };
            if allowed {
                passed(&st, &org, held, &[&key, &uid_key]).await;
                let factor = FirstFactor {
                    user: &user_id,
                    mfa,
                    method: &method,
                    log: "password_ok",
                    ip: addr.ip,
                };
                return first_factor(&st, &org, &fl, &sess.hash, &authz, factor).await;
            }
            (Some(user_id), "password_off")
        }
        parla_server_ext::SignIn::Rejected { user_id } => (user_id, "wrong_credentials"),
    };
    let record = sign_in_failed(user_id.as_deref(), &method, reason, addr.ip);
    fail_sign_in(
        &st,
        &org,
        vec![key, format!("addr:{addr}"), uid_key],
        Some(record),
    )
    .await;
    st.auth.log(
        "sign_in_failed",
        &[("user", user_id.as_deref().unwrap_or("-"))],
    );
    respond(
        StatusCode::UNAUTHORIZED,
        ui::sign_in(
            &fl.ctx(),
            &sess.s.csrf,
            Some(crate::lang::t("p.signin.bad_credentials")),
            &ident,
        ),
        None,
    )
}

pub async fn signin_code(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    Addr(addr, _slot): Addr,
    headers: HeaderMap,
    Form(f): Form<FormMap>,
) -> Response {
    let sess = match guard(&st, &org, &headers, &f).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (Some(user), "mfa", Some(authz)) = (
        sess.s.user.clone(),
        sess.s.stage.as_str(),
        sess.s.authz.clone(),
    ) else {
        return respond(StatusCode::BAD_REQUEST, ui::authorize_error(), None);
    };
    let fl = flags(&st, &org).await;
    let key = format!("mfa:{user}");
    let held = match locked(&st, &org, &[format!("addr:{addr}"), key.clone()]).await {
        Ok(h) => h,
        Err(l) => return throttled(l),
    };
    let (u, code, now) = (user.clone(), field(&f, "code").to_owned(), st.auth.now_s());
    let ok = st
        .read(&org, move |s| check_second_factor(s, &u, &code, now))
        .await
        .unwrap_or(false);
    let method = format!(
        "{}+second_factor",
        sess.s.extra.as_deref().unwrap_or("password")
    );
    if !ok {
        let record = sign_in_failed(Some(&user), &method, "wrong_code", addr.ip);
        let keys = vec![key.clone(), format!("addr:{addr}")];
        fail_sign_in(&st, &org, keys, Some(record)).await;
        st.auth.log("second_factor_failed", &[("user", &user)]);
        if st.auth.in_org(&org).throttle_fails(&key).await >= 5 {
            // Too many guesses: the half-signed-in session is burnt and the
            // password must be entered again.
            let h = sess.hash.clone();
            let _ = st.read(&org, move |s| sql(s).web_session_delete(&h)).await;
        }
        return respond(
            StatusCode::UNAUTHORIZED,
            ui::second_factor(
                &fl.ctx(),
                &sess.s.csrf,
                Some(crate::lang::t("p.second.bad")),
            ),
            None,
        );
    }
    passed(&st, &org, held, &[&key]).await;
    if let Some(r) = forced_reset(&st, &org, &fl, (&user, &method), addr.ip).await {
        return r;
    }
    st.auth
        .log("web_sign_in", &[("user", &user), ("factor", "second")]);
    match rotate(
        &st,
        &org,
        &sess.hash,
        Some(&user),
        "full",
        Some(&authz),
        Entry::SignIn(&method, addr.ip),
    )
    .await
    {
        Ok((cookie, _)) => redirect(
            StatusCode::SEE_OTHER,
            &format!("{}/oauth/continue", fl.prefix),
            Some(cookie),
        ),
        Err(r) => r,
    }
}

// ---------------------------------------------------------------- continue

pub async fn continue_get(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    headers: HeaderMap,
) -> Response {
    let Some(s) = load(&st, &org, &headers).await else {
        return respond(StatusCode::FORBIDDEN, ui::session_expired(), None);
    };
    let (Some(user), "full", Some(_)) = (s.s.user.clone(), s.s.stage.as_str(), stored_authz(&s))
    else {
        return respond(StatusCode::BAD_REQUEST, ui::authorize_error(), None);
    };
    let fl = flags(&st, &org).await;
    let Some(authz) = stored_authz(&s) else {
        return respond(StatusCode::BAD_REQUEST, ui::authorize_error(), None);
    };
    continue_page(&st, &org, &s.s.csrf, &user, &fl, &authz).await
}

pub async fn continue_post(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Form(f): Form<FormMap>,
) -> Response {
    let sess = match guard(&st, &org, &headers, &f).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (Some(user), "full", Some(authz)) = (
        sess.s.user.clone(),
        sess.s.stage.as_str(),
        stored_authz(&sess),
    ) else {
        return respond(StatusCode::BAD_REQUEST, ui::authorize_error(), None);
    };
    let fl = flags(&st, &org).await;
    // Allow and deny apply to the request the form was rendered for.
    if matches!(field(&f, "action"), "allow" | "deny") && field(&f, "req") != authz_digest(&authz) {
        return respond(StatusCode::BAD_REQUEST, ui::authorize_error(), None);
    }
    match field(&f, "action") {
        "allow" => {
            // An integration is installed by an admin, or by members when the
            // workspace allows it; anyone else is refused.
            if let Some(cid) = authz.client.clone() {
                let u2 = user.clone();
                let grant = !authz.user_scopes.is_empty();
                // Installed by someone else since the page was shown: say so.
                if !grant {
                    let (u3, cid3) = (user.clone(), cid.clone());
                    let taken = st
                        .read(&org, move |s| {
                            let s = sql(s);
                            match s.client_by_id(&cid3)? {
                                Some(c) => s.installed_by_other(&c.workspace, &u3, &cid3),
                                None => Ok(false),
                            }
                        })
                        .await;
                    match taken {
                        Ok(true) => {
                            return continue_page(&st, &org, &sess.s.csrf, &user, &fl, &authz)
                                .await;
                        }
                        Ok(false) => {}
                        Err(_) => return server_error(),
                    }
                }
                let allowed = match st.read(&org, move |s| sql(s).client_by_id(&cid)).await {
                    // A user token: the workspace setting and the member's
                    // own membership decide, not the install permission.
                    Ok(Some(c)) if grant => {
                        let cid2 = c.id;
                        st.read(&org, move |s| sql(s).check_user_grant(&cid2, &u2))
                            .await
                            .is_ok()
                    }
                    Ok(Some(c)) => {
                        let (ws, cid2) = (c.workspace, c.id);
                        st.read(&org, move |s| sql(s).may_install_client(&ws, &u2, &cid2))
                            .await
                            .unwrap_or(false)
                    }
                    _ => false,
                };
                if !allowed {
                    end_authz(
                        &st,
                        &org,
                        &sess.hash,
                        &user,
                        sess.s.expires,
                        sess.s.extra.as_deref(),
                    )
                    .await;
                    let to = with_query(
                        &authz.redirect_uri,
                        &[
                            ("error", "access_denied"),
                            ("state", &authz.state),
                            ("iss", &st.public_url(&org.org_id)),
                        ],
                    );
                    return redirect(StatusCode::SEE_OTHER, &to, None);
                }
            }
            let may = may_admin(&st, &org, &user).await;
            let scope = if authz.client.is_some() {
                authz.scope.clone()
            } else {
                // A browser never holds the admin scope.
                grant_scope(&authz.scope, may && !authz.web).unwrap_or_else(|()| "chat".into())
            };
            let code = random_token(32);
            let cfg = &st.auth.cfg;
            let expires = st.auth.now_us() + cfg.code_ttl_s * SEC;
            let (h, u, a2, sc, cid) = (
                sha256_hex(&code),
                user.clone(),
                authz.clone(),
                scope,
                authz.client.clone().unwrap_or_else(|| {
                    if authz.web {
                        cfg.web_client_id.clone()
                    } else {
                        cfg.client_id.clone()
                    }
                }),
            );
            let method = sess.s.extra.clone().unwrap_or_default();
            let put = st
                .commit(&org, move |s| {
                    sql(s).put_code(&NewCode {
                        hash: &h,
                        user: &u,
                        challenge: &a2.challenge,
                        redirect: &a2.redirect_uri,
                        client: &cid,
                        scope: &sc,
                        expires,
                        method: &method,
                        user_scopes: &a2.user_scopes,
                        source_ip: ip,
                    })
                })
                .await;
            if put.is_err() {
                return server_error();
            }
            end_authz(
                &st,
                &org,
                &sess.hash,
                &user,
                sess.s.expires,
                sess.s.extra.as_deref(),
            )
            .await;
            st.auth.log("code_issued", &[("user", &user)]);
            let to = with_query(
                &authz.redirect_uri,
                &[
                    ("code", &code),
                    ("state", &authz.state),
                    ("iss", &st.public_url(&org.org_id)),
                ],
            );
            redirect(StatusCode::SEE_OTHER, &to, None)
        }
        "deny" => {
            end_authz(
                &st,
                &org,
                &sess.hash,
                &user,
                sess.s.expires,
                sess.s.extra.as_deref(),
            )
            .await;
            let to = with_query(
                &authz.redirect_uri,
                &[
                    ("error", "access_denied"),
                    ("state", &authz.state),
                    ("iss", &st.public_url(&org.org_id)),
                ],
            );
            redirect(StatusCode::SEE_OTHER, &to, None)
        }
        "switch" => {
            let a = serde_json::to_string(&authz).expect("serialisable");
            match rotate(
                &st,
                &org,
                &sess.hash,
                None,
                "anon",
                Some(&a),
                Entry::Anonymous,
            )
            .await
            {
                Ok((cookie, csrf)) => respond(
                    StatusCode::OK,
                    ui::sign_in(&fl.ctx(), &csrf, None, ""),
                    Some(cookie),
                ),
                Err(r) => r,
            }
        }
        _ => respond(StatusCode::BAD_REQUEST, ui::authorize_error(), None),
    }
}

/// Spends the stored authorisation request (the code was issued or refused).
async fn end_authz(
    st: &AppState,
    org: &Org,
    hash: &str,
    user: &str,
    exp: u64,
    method: Option<&str>,
) {
    let (h, u, m) = (hash.to_owned(), user.to_owned(), method.map(str::to_owned));
    let _ = st
        .read(org, move |s| {
            sql(s).web_session_update(&h, Some(&u), "full", None, m.as_deref(), exp)
        })
        .await;
}

// ---------------------------------------------------------------- setup

fn setup_values(f: &FormMap) -> (String, String, String, String) {
    (
        field(f, "workspace").to_owned(),
        field(f, "handle").to_owned(),
        field(f, "display_name").to_owned(),
        field(f, "email").to_owned(),
    )
}

pub async fn setup_get(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    ClientAddr(caddr): ClientAddr,
    headers: HeaderMap,
) -> Response {
    st.ensure_setup(&org).await;
    if !st.auth.in_org(&org).setup_open().await {
        return respond(StatusCode::NOT_FOUND, ui::not_found(), None);
    }
    let fl = flags(&st, &org).await;
    match session_for_get(&st, &org, &headers, &caddr).await {
        Ok((s, cookie)) => respond(
            StatusCode::OK,
            ui::setup(
                &fl.ctx(),
                &s.s.csrf,
                None,
                &SetupValues {
                    workspace: "",
                    handle: "",
                    display_name: "",
                    email: "",
                },
            ),
            cookie,
        ),
        Err(r) => r,
    }
}

pub async fn setup_post(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    Addr(addr, _slot): Addr,
    headers: HeaderMap,
    Form(f): Form<FormMap>,
) -> Response {
    let sess = match guard(&st, &org, &headers, &f).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    st.ensure_setup(&org).await;
    if !st.auth.in_org(&org).setup_open().await {
        return respond(StatusCode::CONFLICT, ui::setup_already(), None);
    }
    let held = match locked(&st, &org, &[format!("addr:{addr}")]).await {
        Ok(h) => h,
        Err(l) => return throttled(l),
    };
    let fl = flags(&st, &org).await;
    let (workspace, handle, display, email) = setup_values(&f);
    let show = |status: StatusCode, msg: &str| {
        respond(
            status,
            ui::setup(
                &fl.ctx(),
                &sess.s.csrf,
                Some(msg),
                &SetupValues {
                    workspace: &workspace,
                    handle: &handle,
                    display_name: &display,
                    email: &email,
                },
            ),
            None,
        )
    };
    if !st
        .auth
        .in_org(&org)
        .setup_token_ok(field(&f, "setup_token"))
        .await
    {
        fail_address(&st, &org, &addr).await;
        st.auth.log("setup_token_rejected", &[]);
        return show(StatusCode::FORBIDDEN, crate::lang::t("p.setup.bad_token"));
    }
    let Some(handle_ok) = valid_handle(&handle) else {
        return show(StatusCode::BAD_REQUEST, crate::lang::t("p.handle.bad"));
    };
    let email_l = email.to_lowercase();
    if workspace.is_empty() || workspace.chars().count() > 80 || !valid_email(&email_l) {
        return show(StatusCode::BAD_REQUEST, crate::lang::t("p.setup.missing"));
    }
    let pw = f.get("password").map_or("", String::as_str);
    if let Err(m) = password::check_policy(pw, &[&handle_ok, &email_l]) {
        return show(StatusCode::BAD_REQUEST, m);
    }
    let Ok(phc) = st.auth.hash_password(&org.org_id, pw).await else {
        return server_error();
    };
    let new = NewUser {
        handle: handle_ok,
        email: Some(email_l),
        display_name: if display.is_empty() {
            handle.clone()
        } else {
            display.clone()
        },
        org_role: "owner".into(),
        ..NewUser::default()
    };
    let (name, ip) = (workspace.clone(), addr.ip);
    let made = st
        .commit_as(&org, super::auth::from(addr.ip), move |s| {
            sql(s).setup_owner(&name, new, &phc, ip)
        })
        .await;
    let (owner, ws) = match made {
        Ok(c) => c.value,
        Err(StoreError::Conflict(_)) => {
            st.auth.in_org(&org).close_setup().await;
            return respond(StatusCode::CONFLICT, ui::setup_already(), None);
        }
        Err(_) => return server_error(),
    };
    passed(&st, &org, held, &[]).await;
    st.auth.in_org(&org).close_setup().await;
    // The first channel, so the new workspace has somewhere to talk.
    let (w, o) = (ws.clone(), owner.id.clone());
    let _ = st
        .commit_as(&org, super::auth::from(addr.ip), move |s| {
            let c = s.create_conversation(
                &w,
                &o,
                CreateConversation {
                    kind: Some(ConversationKind::Channel),
                    name: Some("general".into()),
                    ..Default::default()
                },
            )?;
            let conv = c.value.id.clone();
            let g = s.set_general_channel(&w, &conv)?;
            Ok(c.and(g).map(|_| ()))
        })
        .await;
    st.auth.log(
        "setup_completed",
        &[("user", &owner.id), ("workspace", &ws)],
    );
    respond(StatusCode::OK, ui::setup_done(), None)
}

// ---------------------------------------------------------------- invitations

enum InviteView {
    Open(Box<crate::store::InviteRow>),
    Gone,
    Unknown,
}

async fn invite_view(st: &AppState, org: &Org, token: &str) -> InviteView {
    let h = sha256_hex(token);
    match st.read(org, move |s| sql(s).invite_by_hash(&h)).await {
        Ok(i) if i.revoked || i.expires < st.auth.now_us() || i.uses >= i.max_uses => {
            InviteView::Gone
        }
        Ok(i) => InviteView::Open(Box::new(i)),
        Err(StoreError::NotFound(_)) => InviteView::Unknown,
        Err(_) => InviteView::Gone,
    }
}

pub async fn invite_get(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    ClientAddr(caddr): ClientAddr,
    Addr(addr, _slot): Addr,
    headers: HeaderMap,
    P(token): P<String>,
) -> Response {
    // Any page may link here, so unknown links have a counter of their own:
    // they never hold up a sign-in from the address.
    let key = format!("addr:invite:{addr}");
    if let Err(l) = locked(&st, &org, std::slice::from_ref(&key)).await {
        return throttled(l);
    }
    let view = invite_view(&st, &org, &token).await;
    if matches!(view, InviteView::Unknown) {
        fail_sign_in(&st, &org, vec![key], None).await;
    }
    match view {
        InviteView::Unknown => respond(StatusCode::NOT_FOUND, ui::not_found(), None),
        InviteView::Gone => respond(StatusCode::GONE, ui::invite_gone(), None),
        InviteView::Open(inv) => {
            let fl = flags(&st, &org).await;
            match session_for_get(&st, &org, &headers, &caddr).await {
                Ok((s, cookie)) => respond(
                    StatusCode::OK,
                    ui::invite(
                        &fl.ctx(),
                        &s.s.csrf,
                        &token,
                        inv.email.as_deref(),
                        None,
                        &AccountValues {
                            handle: "",
                            display_name: "",
                            email: "",
                        },
                    ),
                    cookie,
                ),
                Err(r) => r,
            }
        }
    }
}

pub async fn invite_post(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    Addr(addr, _slot): Addr,
    headers: HeaderMap,
    P(token): P<String>,
    Form(f): Form<FormMap>,
) -> Response {
    let sess = match guard(&st, &org, &headers, &f).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    // A guess here counts with the links (`invite_get`) and with sign-ins.
    let keys = [format!("addr:{addr}"), format!("addr:invite:{addr}")];
    let held = match locked(&st, &org, &keys).await {
        Ok(h) => h,
        Err(l) => return throttled(l),
    };
    let view = invite_view(&st, &org, &token).await;
    if matches!(view, InviteView::Unknown) {
        fail_sign_in(&st, &org, keys.to_vec(), None).await;
    }
    let inv = match view {
        InviteView::Open(i) => i,
        InviteView::Gone => return respond(StatusCode::GONE, ui::invite_gone(), None),
        InviteView::Unknown => return respond(StatusCode::NOT_FOUND, ui::not_found(), None),
    };
    let fl = flags(&st, &org).await;
    let (handle, display, email) = (
        field(&f, "handle").to_owned(),
        field(&f, "display_name").to_owned(),
        field(&f, "email").to_lowercase(),
    );
    let show = |status: StatusCode, msg: &str| {
        respond(
            status,
            ui::invite(
                &fl.ctx(),
                &sess.s.csrf,
                &token,
                inv.email.as_deref(),
                Some(msg),
                &AccountValues {
                    handle: &handle,
                    display_name: &display,
                    email: &email,
                },
            ),
            None,
        )
    };
    let Some(handle_ok) = valid_handle(&handle) else {
        return show(StatusCode::BAD_REQUEST, crate::lang::t("p.handle.bad"));
    };
    let email_final = inv.email.clone().unwrap_or_else(|| email.clone());
    if !valid_email(&email_final) {
        return show(StatusCode::BAD_REQUEST, crate::lang::t("p.email.bad"));
    }
    let pw = f.get("password").map_or("", String::as_str);
    if let Err(m) = password::check_policy(pw, &[&handle_ok, &email_final]) {
        return show(StatusCode::BAD_REQUEST, m);
    }
    let Ok(phc) = st.auth.hash_password(&org.org_id, pw).await else {
        return server_error();
    };
    let new = NewUser {
        display_name: if display.is_empty() {
            handle_ok.clone()
        } else {
            display.clone()
        },
        handle: handle_ok,
        email: Some(email_final),
        ..NewUser::default()
    };
    let th = sha256_hex(&token);
    match st
        .commit_as(&org, super::auth::from(addr.ip), move |s| {
            sql(s).accept_invite(&th, new, &phc)
        })
        .await
    {
        Ok(c) => {
            // Only now: the answers above say which handles are taken.
            passed(&st, &org, held, &[]).await;
            let (user, ws) = c.value;
            st.auth.log(
                "invite_accepted",
                &[("user", &user.id), ("workspace", &ws), ("invite", &inv.id)],
            );
            respond(StatusCode::OK, ui::invite_done(), None)
        }
        Err(StoreError::Conflict(_)) => show(StatusCode::CONFLICT, crate::lang::t("p.taken")),
        Err(StoreError::Gone(_)) => respond(StatusCode::GONE, ui::invite_gone(), None),
        Err(StoreError::NotFound(_)) => respond(StatusCode::NOT_FOUND, ui::not_found(), None),
        Err(StoreError::InvalidRequest(_)) => {
            show(StatusCode::BAD_REQUEST, crate::lang::t("p.handle.retry"))
        }
        Err(_) => server_error(),
    }
}

// ---------------------------------------------------------------- password reset

pub async fn reset_get(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    ClientAddr(caddr): ClientAddr,
    headers: HeaderMap,
) -> Response {
    if !st.auth.mailer().enabled() {
        return respond(StatusCode::NOT_FOUND, ui::reset_unavailable(), None);
    }
    let fl = flags(&st, &org).await;
    match session_for_get(&st, &org, &headers, &caddr).await {
        Ok((s, cookie)) => respond(
            StatusCode::OK,
            ui::reset_request(&fl.ctx(), &s.s.csrf, None),
            cookie,
        ),
        Err(r) => r,
    }
}

pub async fn reset_post(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    Addr(addr, _slot): Addr,
    headers: HeaderMap,
    Form(f): Form<FormMap>,
) -> Response {
    if let Err(r) = guard(&st, &org, &headers, &f).await {
        return r;
    }
    let mailer = st.auth.mailer();
    if !mailer.enabled() {
        return respond(StatusCode::NOT_FOUND, ui::reset_unavailable(), None);
    }
    let email = field(&f, "email").to_lowercase();
    let key = format!("acct:reset:{email}");
    let held = match locked(&st, &org, &[format!("addr:{addr}"), key.clone()]).await {
        Ok(h) => h,
        Err(l) => return throttled(l),
    };
    // Every request counts, so mail cannot be used to flood an inbox.
    fail_account(&st, &org, &key).await;
    fail_address(&st, &org, &addr).await;
    let e = email.clone();
    let user = st
        .read(&org, move |s| sql(s).find_signin_user(&e))
        .await
        .ok()
        .flatten()
        .filter(|u| u.email.as_deref() == Some(email.as_str()) && !u.deactivated);
    if let Some(u) = user {
        let token = random_token(32);
        let expires = st.auth.now_us() + st.auth.cfg.reset_ttl_s * SEC;
        let hash = sha256_hex(&token);
        let (h, uid) = (hash.clone(), u.id.clone());
        let put = st
            .read(&org, move |s| {
                sql(s).auth_tokens_delete_user(&uid, "reset")?;
                sql(s).auth_token_put(&h, "reset", Some(&uid), "", expires)
            })
            .await;
        if put.is_ok() {
            secret_sent(&st, &org, &hash, held, expires).await;
            let url = format!("{}/reset/{token}", st.public_url(&org.org_id));
            let l = crate::lang::for_mail(&st, &org, Some(&u.id), None).await;
            let _ = mailer.send_in(
                &org.org_id,
                crate::auth::templates::password_reset(l, &url).to(email),
            );
            st.auth.log("reset_requested", &[("user", &u.id)]);
        }
    }
    ok_page(ui::reset_sent())
}

pub async fn reset_form_get(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    ClientAddr(caddr): ClientAddr,
    headers: HeaderMap,
    P(token): P<String>,
) -> Response {
    let fl = flags(&st, &org).await;
    match session_for_get(&st, &org, &headers, &caddr).await {
        Ok((s, cookie)) => respond(
            StatusCode::OK,
            ui::reset_form(&fl.ctx(), &s.s.csrf, &token, None),
            cookie,
        ),
        Err(r) => r,
    }
}

pub async fn reset_form_post(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    Addr(addr, _slot): Addr,
    headers: HeaderMap,
    P(token): P<String>,
    Form(f): Form<FormMap>,
) -> Response {
    let sess = match guard(&st, &org, &headers, &f).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let held = match locked(&st, &org, &[format!("addr:{addr}")]).await {
        Ok(h) => h,
        Err(l) => return throttled(l),
    };
    let fl = flags(&st, &org).await;
    let pw = f.get("password").map_or("", String::as_str);
    if let Err(m) = password::check_policy(pw, &[]) {
        return respond(
            StatusCode::BAD_REQUEST,
            ui::reset_form(&fl.ctx(), &sess.s.csrf, &token, Some(m)),
            None,
        );
    }
    let Ok(phc) = st.auth.hash_password(&org.org_id, pw).await else {
        return server_error();
    };
    let hash = sha256_hex(&token);
    let h = hash.clone();
    let taken = st
        .read(&org, move |s| sql(s).auth_token_take(&h, "reset"))
        .await;
    let Ok(Some((Some(user), _))) = taken else {
        fail_address(&st, &org, &addr).await;
        return respond(StatusCode::GONE, ui::reset_gone(), None);
    };
    passed(&st, &org, held, &[]).await;
    let (u, ip) = (user.clone(), addr.ip);
    let revoked = st
        .commit_as(&org, super::auth::from(ip), move |s| {
            sql(s).reset_password(&u, &phc, ip)
        })
        .await;
    match revoked {
        Ok(c) => {
            secret_used(&st, &org, &hash).await;
            let ids = c.value;
            close_devices(&st, &org.org_id, &ids);
            st.auth.log("password_reset", &[("user", &user)]);
            ok_page(ui::reset_done())
        }
        Err(_) => server_error(),
    }
}

// ---------------------------------------------------------------- open sign-up

pub async fn signup_get(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    ClientAddr(caddr): ClientAddr,
    headers: HeaderMap,
) -> Response {
    if !signup_policy(&st, &org).await.0 {
        return respond(StatusCode::FORBIDDEN, ui::signup_closed(), None);
    }
    let fl = flags(&st, &org).await;
    let verify = st.auth.mailer().enabled();
    match session_for_get(&st, &org, &headers, &caddr).await {
        Ok((s, cookie)) => {
            let body = if verify {
                ui::signup_email(&fl.ctx(), &s.s.csrf, None)
            } else {
                ui::signup_details(
                    &fl.ctx(),
                    &s.s.csrf,
                    false,
                    None,
                    &AccountValues {
                        handle: "",
                        display_name: "",
                        email: "",
                    },
                )
            };
            respond(StatusCode::OK, body, cookie)
        }
        Err(r) => r,
    }
}

pub async fn signup_post(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    Addr(addr, _slot): Addr,
    headers: HeaderMap,
    Form(f): Form<FormMap>,
) -> Response {
    let sess = match guard(&st, &org, &headers, &f).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (open, domains) = signup_policy(&st, &org).await;
    if !open {
        return respond(StatusCode::FORBIDDEN, ui::signup_closed(), None);
    }
    let email = field(&f, "email").to_lowercase();
    let key = format!("acct:signup:{email}");
    let held = match locked(&st, &org, &[format!("addr:{addr}"), key.clone()]).await {
        Ok(h) => h,
        Err(l) => return throttled(l),
    };
    let fl = flags(&st, &org).await;
    let mailer = st.auth.mailer();
    let blank = AccountValues {
        handle: "",
        display_name: "",
        email: &email,
    };
    let allowed = valid_email(&email)
        && (domains.is_empty()
            || email
                .rsplit_once('@')
                .is_some_and(|(_, d)| domains.iter().any(|x| x == d)));
    if !allowed {
        fail_address(&st, &org, &addr).await;
        let page = if mailer.enabled() {
            ui::signup_email(
                &fl.ctx(),
                &sess.s.csrf,
                Some(crate::lang::t("p.signup.refused")),
            )
        } else {
            ui::signup_details(
                &fl.ctx(),
                &sess.s.csrf,
                false,
                Some(crate::lang::t("p.signup.refused")),
                &blank,
            )
        };
        return respond(StatusCode::BAD_REQUEST, page, None);
    }
    let code = field(&f, "code").to_owned();
    if mailer.enabled() && code.is_empty() {
        // Step one: mail a code. The answer is the same whether or not the
        // address already has an account.
        fail_account(&st, &org, &key).await;
        let exists = {
            let e = email.clone();
            st.read(&org, move |s| sql(s).find_signin_user(&e))
                .await
                .ok()
                .flatten()
                .is_some()
        };
        if !exists {
            let code = random_digits(6);
            let expires = st.auth.now_us() + st.auth.cfg.verify_ttl_s * SEC;
            let h = sha256_hex(&format!("signup:{email}:{code}"));
            let e = email.clone();
            if st
                .read(&org, move |s| {
                    // One live code per address: a new one replaces the old.
                    sql(s).auth_tokens_delete_payload(&e, "signup")?;
                    sql(s).auth_token_put(&h, "signup", None, &e, expires)
                })
                .await
                .is_ok()
            {
                let l = crate::lang::for_mail(&st, &org, None, Some(&email)).await;
                let _ = mailer.send_in(
                    &org.org_id,
                    crate::auth::templates::verification_code(l, &code).to(email.clone()),
                );
            }
        }
        return ok_page(ui::signup_details(
            &fl.ctx(),
            &sess.s.csrf,
            true,
            None,
            &blank,
        ));
    }
    let (handle, display) = (
        field(&f, "handle").to_owned(),
        field(&f, "display_name").to_owned(),
    );
    let vals = AccountValues {
        handle: &handle,
        display_name: &display,
        email: &email,
    };
    let with_code = mailer.enabled();
    let show = |status: StatusCode, msg: &str| {
        respond(
            status,
            ui::signup_details(&fl.ctx(), &sess.s.csrf, with_code, Some(msg), &vals),
            None,
        )
    };
    let Some(handle_ok) = valid_handle(&handle) else {
        return show(StatusCode::BAD_REQUEST, crate::lang::t("p.handle.bad"));
    };
    let pw = f.get("password").map_or("", String::as_str);
    if let Err(m) = password::check_policy(pw, &[&handle_ok, &email]) {
        return show(StatusCode::BAD_REQUEST, m);
    }
    if with_code {
        let h = sha256_hex(&format!("signup:{email}:{code}"));
        let taken = st
            .read(&org, move |s| sql(s).auth_token_take(&h, "signup"))
            .await;
        if !matches!(taken, Ok(Some(_))) {
            fail_account(&st, &org, &key).await;
            fail_address(&st, &org, &addr).await;
            if st.auth.in_org(&org).throttle_fails(&key).await >= 5 {
                // Too many guesses: the code is burnt, a new one is needed.
                let e = email.clone();
                let _ = st
                    .read(&org, move |s| {
                        sql(s).auth_tokens_delete_payload(&e, "signup")
                    })
                    .await;
            }
            return show(StatusCode::UNAUTHORIZED, crate::lang::t("p.code.bad"));
        }
    }
    let Ok(phc) = st.auth.hash_password(&org.org_id, pw).await else {
        return server_error();
    };
    let new = NewUser {
        display_name: if display.is_empty() {
            handle_ok.clone()
        } else {
            display.clone()
        },
        handle: handle_ok,
        email: Some(email.clone()),
        ..NewUser::default()
    };
    let ip = addr.ip;
    let made = st
        .commit_as(&org, super::auth::from(ip), move |s| {
            let ws = s
                .list_workspaces()?
                .into_iter()
                .next()
                .ok_or_else(|| StoreError::NotFound("workspace".into()))?;
            sql(s).create_account(&ws.id, new, &phc, ip)
        })
        .await;
    match made {
        Ok(c) => {
            st.auth.in_org(&org).throttle_succeed(&key).await;
            if with_code {
                // Only now: a form that is refused says whether a handle is
                // taken, however right its code is.
                passed(&st, &org, held, &[]).await;
            } else {
                // The address was typed, not proven: it never satisfies an
                // invitation that is bound to an address.
                let uid = c.value.id.clone();
                let _ = st
                    .read(&org, move |s| {
                        sql(s).set_credential(&uid, "email_unverified", "1")
                    })
                    .await;
            }
            st.auth.log("signed_up", &[("user", &c.value.id)]);
            respond(StatusCode::OK, ui::invite_done(), None)
        }
        Err(StoreError::Conflict(_)) => show(StatusCode::CONFLICT, crate::lang::t("p.taken")),
        Err(_) => server_error(),
    }
}

// ---------------------------------------------------------------- email code

/// Life of an emailed sign-in code.
const EMAIL_CODE_TTL_S: u64 = 600;
/// Wrong codes allowed before the code is burnt.
const EMAIL_CODE_GUESSES: u32 = 5;

pub async fn signin_email(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    Addr(addr, _slot): Addr,
    headers: HeaderMap,
    Form(f): Form<FormMap>,
) -> Response {
    let sess = match guard(&st, &org, &headers, &f).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let fl = flags(&st, &org).await;
    if !fl.email_code {
        return respond(
            StatusCode::FORBIDDEN,
            ui::sign_in(&fl.ctx(), &sess.s.csrf, None, ""),
            None,
        );
    }
    let Some(authz) = sess.s.authz.clone() else {
        return respond(StatusCode::BAD_REQUEST, ui::authorize_error(), None);
    };
    let email = field(&f, "email").trim().to_lowercase();
    let code = field(&f, "code").trim().to_owned();
    let key = format!("acct:emailcode:{email}");
    let guess_key = format!("acct:emailcode-guess:{email}");
    let keys = [format!("addr:{addr}"), key.clone(), guess_key.clone()];
    let held = match locked(&st, &org, &keys).await {
        Ok(h) => h,
        Err(l) => return throttled(l),
    };
    if code.is_empty() {
        // Every request counts against the address and the client, so the
        // endpoint cannot be used to flood a mailbox. The answer is the same
        // whether or not the address has an account.
        fail_account(&st, &org, &key).await;
        fail_address(&st, &org, &addr).await;
        if valid_email(&email) {
            let e = email.clone();
            let user = st
                .read(&org, move |s| sql(s).find_signin_user(&e))
                .await
                .ok()
                .flatten()
                .filter(|u| !u.deactivated);
            let allowed = password_allowed(&st, &org, user.as_ref().map(|u| u.id.as_str())).await;
            if let Some(u) = user.filter(|_| allowed) {
                let code = random_digits(6);
                let expires = st.auth.now_us() + EMAIL_CODE_TTL_S * 1_000_000;
                let hash = sha256_hex(&format!("signincode:{email}:{code}"));
                let h = hash.clone();
                let (e, uid) = (email.clone(), u.id.clone());
                let stored = st
                    .read(&org, move |s| {
                        sql(s).auth_tokens_delete_payload(&e, "signin_code")?;
                        sql(s).auth_token_put(&h, "signin_code", Some(&uid), &e, expires)
                    })
                    .await
                    .is_ok();
                if stored {
                    secret_sent(&st, &org, &hash, held, expires).await;
                    let l = crate::lang::for_mail(&st, &org, Some(&u.id), None).await;
                    let _ = st.auth.mailer().send_in(
                        &org.org_id,
                        crate::auth::templates::signin_code(l, &code).to(email.clone()),
                    );
                }
            }
        }
        return ok_page(ui::email_code(&fl.ctx(), &sess.s.csrf, &email, None));
    }
    let hash = sha256_hex(&format!("signincode:{email}:{code}"));
    let h = hash.clone();
    let taken = st
        .read(&org, move |s| sql(s).auth_token_take(&h, "signin_code"))
        .await;
    let user_id = match taken {
        Ok(Some((Some(u), _))) => Some(u),
        _ => None,
    };
    // Turned off for the account since the code was sent: like a wrong code.
    let off = match &user_id {
        Some(u) => !password_allowed(&st, &org, Some(u)).await,
        None => false,
    };
    let Some(user_id) = user_id.filter(|_| !off) else {
        // Looked up for every address typed, so a known and an unknown one
        // cost the same.
        let e = email.clone();
        let user = st
            .read(&org, move |s| sql(s).find_signin_user(&e))
            .await
            .ok()
            .flatten()
            .map(|u| u.id);
        let reason = if off { "password_off" } else { "wrong_code" };
        let record = sign_in_failed(user.as_deref(), "email_code", reason, addr.ip);
        let keys = vec![guess_key.clone(), format!("addr:{addr}")];
        fail_sign_in(&st, &org, keys, Some(record)).await;
        if st.auth.in_org(&org).throttle_fails(&guess_key).await >= EMAIL_CODE_GUESSES {
            let e = email.clone();
            let _ = st
                .read(&org, move |s| {
                    sql(s).auth_tokens_delete_payload(&e, "signin_code")
                })
                .await;
        }
        return respond(
            StatusCode::UNAUTHORIZED,
            ui::email_code(
                &fl.ctx(),
                &sess.s.csrf,
                &email,
                Some(crate::lang::t("p.code.bad")),
            ),
            None,
        );
    };
    passed(&st, &org, held, &[&key, &guess_key]).await;
    secret_used(&st, &org, &hash).await;
    let u = user_id.clone();
    let mfa = st
        .read(&org, move |s| sql(s).has_second_factor(&u))
        .await
        // Fail closed: when the lookup fails the second step is asked.
        .unwrap_or(true);
    let factor = FirstFactor {
        user: &user_id,
        mfa,
        method: "email_code",
        log: "email_code_ok",
        ip: addr.ip,
    };
    first_factor(&st, &org, &fl, &sess.hash, &authz, factor).await
}
