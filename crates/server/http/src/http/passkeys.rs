//! Passkeys: WebAuthn registration, listing, renaming and
//! deleting for the signed-in user (bearer token), and passkey sign-in in
//! the browser pages (cookie session, CSRF header, the one script of
//! `/static/passkey.js`). The ceremony itself is `auth::passkey`.

use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use protocol::ErrorCode;
use serde::Deserialize;
use serde_json::{Value, json};

use super::auth::{Addr, ClientIp, account_caller, fail_sign_in, locked, passed};
use super::error::{ApiError, ApiResult};
use super::extract::{Authed, Json as JsonBody, OrgOnly, P};
use super::pages::{self, Sess};
use crate::auth::passkey::{self, Assertion, Kind, Rp};
use crate::auth::tokens::{b64url, ct_eq_str};
use crate::state::AppState;
use crate::store::{AccountCaller, PasskeyRow, sign_in_failed, sql};

const SCRIPT: &str = include_str!("passkey.js");

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/static/passkey.js", get(script))
        .route("/v1/me/passkeys", get(list).post(register))
        .route("/v1/me/passkeys/options", post(register_options))
        .route("/v1/me/passkeys/{id}", patch(rename).delete(remove))
        .route("/v1/me/passkeys/link", post(link))
        .route("/v1/me/reauth", post(reauth))
}

/// The calls the account pages' script makes with the page session.
pub fn web_routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/webauthn/register/options", post(web_register_options))
        .route("/webauthn/register", post(web_register))
        .route("/webauthn/options", post(signin_options))
        .route("/webauthn/assert", post(signin_assert))
}

/// The HTML pages of passkey management (rendered in the request's language).
pub fn page_routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/security/passkeys", get(page_get))
        .route("/security/passkeys/rename", post(page_rename))
        .route("/security/passkeys/delete", post(page_delete))
}

async fn script() -> Response {
    let mut r = (StatusCode::OK, SCRIPT).into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/javascript; charset=utf-8"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=3600"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    r
}

fn rp_of(st: &AppState, org: &super::extract::Org) -> ApiResult<Rp> {
    let url = st.public_url(&org.org_id);
    if !passkey::allowed_for_url(&url) {
        return Err(ApiError::unsupported());
    }
    passkey::rp_from_url(&url).ok_or_else(ApiError::unsupported)
}

fn item(p: &PasskeyRow) -> Value {
    json!({
        "id": p.id,
        "name": p.name,
        "created": p.created,
        "last_used": p.last_used,
        "user_verified": p.user_verified,
    })
}

fn clean_name(n: &str) -> String {
    let n: String = n.chars().filter(|c| !c.is_control()).take(64).collect();
    let n = n.trim();
    if n.is_empty() {
        "Passkey".into()
    } else {
        n.to_owned()
    }
}

fn no_pat(auth: &Authed) -> ApiResult<()> {
    if auth
        .principal
        .device_id
        .starts_with(crate::auth::pat::ID_PREFIX)
    {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "A personal access token cannot manage passkeys.",
        ));
    }
    auth.require_write()
}

fn busy() -> ApiError {
    ApiError::new(
        ErrorCode::Unavailable,
        "Too many sign-ins are in progress. Try again shortly.",
    )
}

fn reauth_hash(auth: &Authed) -> String {
    crate::auth::tokens::sha256_hex(&format!(
        "reauth:{}:{}",
        auth.user(),
        auth.principal.device_id
    ))
}

/// Registering a passkey or minting the management link needs a recent
/// sign-in or password confirmation: a stolen token alone is not enough to
/// plant a way back in.
async fn recent(st: &AppState, auth: &Authed) -> ApiResult<()> {
    if is_recent(st, auth).await? {
        Ok(())
    } else {
        Err(ApiError::new(
            ErrorCode::Forbidden,
            "Confirm your password first: POST /v1/me/reauth.",
        ))
    }
}

/// Whether the caller signed in (by any method: password, authenticator,
/// emailed code, passkey) within [`REAUTH_WINDOW_S`], or confirmed their
/// password since.
pub(super) async fn is_recent(st: &AppState, auth: &Authed) -> ApiResult<bool> {
    let (d, h, now) = (
        auth.principal.device_id.clone(),
        reauth_hash(auth),
        st.auth.now_us(),
    );
    Ok(st
        .read(&auth.org, move |s| {
            sql(s).recently_authenticated(&d, &h, now, REAUTH_WINDOW_S * 1_000_000)
        })
        .await?)
}

#[derive(Deserialize)]
pub struct ReauthBody {
    password: String,
}

/// Confirms the password for ten minutes (needed to add a passkey).
pub async fn reauth(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    JsonBody(b): JsonBody<ReauthBody>,
) -> Result<StatusCode, Response> {
    no_pat(&auth).map_err(IntoResponse::into_response)?;
    super::auth::require_password(&st, &auth, &b.password).await?;
    let (h, u) = (reauth_hash(&auth), auth.user().to_owned());
    let expires = st.auth.now_us() + REAUTH_WINDOW_S * 1_000_000;
    st.read(&auth.org, move |s| {
        sql(s).auth_token_put(&h, REAUTH_KIND, Some(&u), "", expires)
    })
    .await
    .map_err(|e| ApiError::from(e).into_response())?;
    Ok(StatusCode::NO_CONTENT)
}

fn bad(e: passkey::PasskeyError) -> ApiError {
    match e {
        passkey::PasskeyError::Malformed(m) => ApiError::invalid(m),
        passkey::PasskeyError::Rejected(m) => ApiError::new(ErrorCode::Unauthenticated, m),
    }
}

fn b64_field(name: &str, v: &str) -> ApiResult<Vec<u8>> {
    passkey::b64_decode(v).ok_or_else(|| ApiError::field(name, "Not valid base64url."))
}

// ------------------------------------------------------------ registration

fn binding(auth: &Authed) -> String {
    format!("u:{}:{}", auth.user(), auth.principal.device_id)
}

pub async fn register_options(
    State(st): State<Arc<AppState>>,
    auth: Authed,
) -> ApiResult<Json<Value>> {
    no_pat(&auth)?;
    recent(&st, &auth).await?;
    reg_options(&st, &auth.org, auth.user(), &binding(&auth)).await
}

async fn reg_options(
    st: &AppState,
    org: &super::extract::Org,
    user: &str,
    bind: &str,
) -> ApiResult<Json<Value>> {
    let rp = rp_of(st, org)?;
    let u = user.to_owned();
    let (user, existing) = st
        .read(org, move |s| Ok((s.get_user(&u)?, sql(s).passkeys_of(&u)?)))
        .await?;
    let challenge = st
        .auth
        .in_org(org)
        .passkeys()
        .issue_async(Kind::Register, bind, st.auth.now_us())
        .await
        .map_err(|_| busy())?;
    let name = if user.display_name.is_empty() {
        user.handle.clone()
    } else {
        user.display_name.clone()
    };
    Ok(Json(json!({
        "challenge": b64url(&challenge),
        "public_key": {
            "rp": { "id": rp.id, "name": st.config.org_name },
            "user": { "id": b64url(user.id.as_bytes()), "name": user.handle, "displayName": name },
            "challenge": b64url(&challenge),
            "pubKeyCredParams": [{ "type": "public-key", "alg": passkey::ALG_ES256 }],
            "timeout": passkey::CHALLENGE_TTL_US / 1000,
            "attestation": "none",
            "authenticatorSelection": { "residentKey": "preferred", "userVerification": "required" },
            "excludeCredentials": existing.iter()
                .map(|p| json!({ "type": "public-key", "id": p.id }))
                .collect::<Vec<_>>(),
        }
    })))
}

#[derive(Deserialize)]
pub struct RegisterBody {
    id: String,
    client_data_json: String,
    attestation_object: String,
    #[serde(default)]
    name: String,
}

pub async fn register(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    ClientIp(ip): ClientIp,
    JsonBody(b): JsonBody<RegisterBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    no_pat(&auth)?;
    recent(&st, &auth).await?;
    reg_finish(
        &st,
        &auth.org,
        account_caller(&auth, ip),
        &binding(&auth),
        b,
    )
    .await
}

async fn reg_finish(
    st: &AppState,
    org: &super::extract::Org,
    by: AccountCaller,
    bind: &str,
    b: RegisterBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let owner = by.user.clone();
    let user = owner.as_str();
    let rp = rp_of(st, org)?;
    let Some(challenge) = st
        .auth
        .in_org(org)
        .passkeys()
        .take_async(Kind::Register, bind, st.auth.now_us())
        .await
    else {
        return Err(ApiError::new(
            ErrorCode::Unauthenticated,
            "No registration is pending or it expired. Start again.",
        ));
    };
    let cdj = b64_field("client_data_json", &b.client_data_json)?;
    let att = b64_field("attestation_object", &b.attestation_object)?;
    let reg = passkey::verify_registration(&rp, &challenge, &cdj, &att, true).map_err(bad)?;
    if passkey::b64_decode(&b.id).as_deref() != Some(reg.credential_id.as_slice()) {
        return Err(ApiError::field(
            "id",
            "The id does not match the credential.",
        ));
    }
    let row = PasskeyRow {
        id: b64url(&reg.credential_id),
        user: user.to_owned(),
        name: clean_name(&b.name),
        alg: reg.alg,
        public_key: reg.public_key,
        sign_count: reg.sign_count,
        user_verified: reg.user_verified,
        created: 0,
        last_used: None,
    };
    let r2 = row.clone();
    match st
        .commit(org, move |s| sql(s).passkey_add(&by, &r2))
        .await?
        .value
    {
        Ok(true) => {}
        Ok(false) => {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "That passkey is already registered.",
            ));
        }
        Err(_) => {
            return Err(ApiError::new(
                ErrorCode::TooLarge,
                "The limit of passkeys per account is reached.",
            ));
        }
    }
    st.auth.log("passkey_added", &[("user", user)]);
    // Whoever added it, the owner is told (when mail is configured).
    if st.auth.mailer().enabled() {
        let u = user.to_owned();
        if let Ok(Some(to)) = st.read(org, move |s| s.get_user(&u)).await.map(|u| u.email) {
            let l = crate::lang::for_mail(st, org, Some(user), None).await;
            let _ = st.auth.mailer().send_in(
                &org.org_id,
                crate::auth::templates::passkey_added(l, &row.name).to(to),
            );
        }
    }
    let (u, id) = (user.to_owned(), row.id);
    let stored = st
        .read(org, move |s| sql(s).passkeys_of(&u))
        .await?
        .into_iter()
        .find(|p| p.id == id)
        .map(|p| item(&p))
        .unwrap_or(Value::Null);
    Ok((StatusCode::CREATED, Json(stored)))
}

pub async fn list(State(st): State<Arc<AppState>>, auth: Authed) -> ApiResult<Json<Value>> {
    let u = auth.user().to_owned();
    let rows = st.read(&auth.org, move |s| sql(s).passkeys_of(&u)).await?;
    Ok(Json(
        json!({ "items": rows.iter().map(item).collect::<Vec<_>>() }),
    ))
}

#[derive(Deserialize)]
pub struct RenameBody {
    name: String,
}

pub async fn rename(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    P(id): P<String>,
    JsonBody(b): JsonBody<RenameBody>,
) -> ApiResult<Json<Value>> {
    no_pat(&auth)?;
    let (u, i2, name) = (auth.user().to_owned(), id.clone(), clean_name(&b.name));
    let done = st
        .read(&auth.org, move |s| sql(s).passkey_rename(&u, &i2, &name))
        .await?;
    if !done {
        return Err(ApiError::not_found("passkey"));
    }
    let u = auth.user().to_owned();
    let rows = st.read(&auth.org, move |s| sql(s).passkeys_of(&u)).await?;
    rows.iter()
        .find(|p| p.id == id)
        .map(|p| Json(item(p)))
        .ok_or_else(|| ApiError::not_found("passkey"))
}

pub async fn remove(
    State(st): State<Arc<AppState>>,
    auth: Authed,
    ClientIp(ip): ClientIp,
    P(id): P<String>,
) -> ApiResult<StatusCode> {
    no_pat(&auth)?;
    let by = account_caller(&auth, ip);
    match st
        .commit(&auth.org, move |s| sql(s).passkey_delete(&by, &id))
        .await?
        .value
    {
        Some(true) => {
            st.auth.log("passkey_removed", &[("user", auth.user())]);
            Ok(StatusCode::NO_CONTENT)
        }
        Some(false) => Err(ApiError::not_found("passkey")),
        None => Err(ApiError::new(
            ErrorCode::Conflict,
            "That is your only way to sign in. Add another method first.",
        )),
    }
}

// ------------------------------------------------------------ sign-in

fn csrf_ok(h: &axum::http::HeaderMap, s: &Sess) -> bool {
    h.get("x-csrf-token")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|c| ct_eq_str(c, &s.s.csrf))
}

fn expired() -> ApiError {
    ApiError::new(
        ErrorCode::Unauthenticated,
        "This page has expired. Reload it and try again.",
    )
}

/// A session that is at the sign-in page (anonymous) or half signed in.
async fn sign_in_session(
    st: &AppState,
    org: &super::extract::Org,
    h: &axum::http::HeaderMap,
) -> ApiResult<Sess> {
    let s = pages::load(st, org, h).await.ok_or_else(expired)?;
    if !csrf_ok(h, &s) || !matches!(s.s.stage.as_str(), "anon" | "mfa") || s.s.authz.is_none() {
        return Err(expired());
    }
    Ok(s)
}

pub async fn signin_options(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    headers: axum::http::HeaderMap,
) -> ApiResult<Json<Value>> {
    let rp = rp_of(&st, &org)?;
    let s = sign_in_session(&st, &org, &headers).await?;
    let allow: Vec<String> = match (&s.s.user, s.s.stage.as_str()) {
        (Some(u), "mfa") => {
            let u = u.clone();
            st.read(&org, move |st2| sql(st2).passkeys_of(&u))
                .await?
                .into_iter()
                .map(|p| p.id)
                .collect()
        }
        _ => vec![],
    };
    let challenge = st
        .auth
        .in_org(&org)
        .passkeys()
        .issue_async(Kind::Assert, &format!("s:{}", s.hash), st.auth.now_us())
        .await
        .map_err(|_| busy())?;
    Ok(Json(json!({
        "challenge": b64url(&challenge),
        "rp_id": rp.id,
        "user_verification": "required",
        "timeout": passkey::CHALLENGE_TTL_US / 1000,
        "allow": allow,
    })))
}

#[derive(Deserialize)]
pub struct AssertBody {
    id: String,
    client_data_json: String,
    authenticator_data: String,
    signature: String,
    #[serde(default)]
    user_handle: Option<String>,
}

pub async fn signin_assert(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    Addr(addr, _slot): Addr,
    headers: axum::http::HeaderMap,
    JsonBody(b): JsonBody<AssertBody>,
) -> ApiResult<Response> {
    let rp = rp_of(&st, &org)?;
    let s = sign_in_session(&st, &org, &headers).await?;
    let held = match locked(&st, &org, &[format!("addr:{addr}")]).await {
        Ok(h) => h,
        Err(super::auth::Lock::Wait(secs)) => {
            return Err(ApiError::new(
                ErrorCode::RateLimited,
                format!("Too many attempts. Try again in {secs} seconds."),
            ));
        }
        Err(super::auth::Lock::Unavailable) => return Err(busy()),
    };
    // The account of a sign-in that waits for its second factor.
    let half = s.s.user.as_deref().filter(|_| s.s.stage == "mfa");
    let fail = async |why: &str, user: Option<&str>| {
        let mut keys = vec![format!("addr:{addr}")];
        if why == "other_user"
            && let Some(u) = user
        {
            keys.push(format!("mfa:{u}"));
        }
        let record = sign_in_failed(user, "passkey", why, addr.ip);
        fail_sign_in(&st, &org, keys, Some(record)).await;
        st.auth.log("passkey_failed", &[("why", why)]);
        ApiError::new(ErrorCode::Unauthenticated, "The passkey was not accepted.")
    };
    // The challenge is spent whatever the outcome.
    let Some(challenge) = st
        .auth
        .in_org(&org)
        .passkeys()
        .take_async(Kind::Assert, &format!("s:{}", s.hash), st.auth.now_us())
        .await
    else {
        return Err(fail("no_challenge", half).await);
    };
    let cdj = b64_field("client_data_json", &b.client_data_json)?;
    let ad = b64_field("authenticator_data", &b.authenticator_data)?;
    let sig = b64_field("signature", &b.signature)?;
    let cred_id = b64url(&b64_field("id", &b.id)?);
    let cid = cred_id.clone();
    let Some(row) = st.read(&org, move |s2| sql(s2).passkey(&cid)).await? else {
        return Err(fail("unknown_credential", half).await);
    };
    if half.is_some_and(|u| u != row.user) {
        return Err(fail("other_user", half).await);
    }
    if let Some(h) = b.user_handle.as_deref().filter(|h| !h.is_empty())
        && passkey::b64_decode(h).as_deref() != Some(row.user.as_bytes())
    {
        return Err(fail("handle_mismatch", Some(&row.user)).await);
    }
    let uid = row.user.clone();
    if st
        .read(&org, move |s2| sql(s2).is_deactivated(&uid))
        .await?
    {
        return Err(fail("deactivated", Some(&row.user)).await);
    }
    let a = Assertion {
        client_data_json: &cdj,
        authenticator_data: &ad,
        signature: &sig,
    };
    let verdict = passkey::verify_assertion(
        &rp,
        &challenge,
        &a,
        row.alg,
        &row.public_key,
        row.sign_count,
        true,
    );
    let ok = match verdict {
        Ok(v) => v,
        Err(e) => {
            let why = match e {
                passkey::PasskeyError::Malformed(_) => "malformed",
                passkey::PasskeyError::Rejected(_) => "rejected",
            };
            return Err(fail(why, Some(&row.user)).await);
        }
    };
    let (id, count) = (row.id.clone(), ok.sign_count);
    st.read(&org, move |s2| sql(s2).passkey_used(&id, count))
        .await?;
    passed(&st, &org, held, &[]).await;
    // A forced password reset comes first, whatever the first factor was.
    let accepted = (&*row.user, "passkey");
    match pages::forced_reset_path(&st, &org, &st.config.prefix(), accepted, addr.ip).await {
        Some(Ok(path)) => {
            let mut r = Json(json!({ "redirect": path })).into_response();
            r.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return Ok(r);
        }
        Some(Err(())) => {
            return Err(ApiError::new(ErrorCode::ServerError, "Try again shortly."));
        }
        None => {}
    }
    // User verification was performed, so a passkey is both a first factor
    // and a second one: the session is fully signed in either way.
    let authz = s.s.authz.clone();
    let (cookie, _csrf) = pages::rotate(
        &st,
        &org,
        &s.hash,
        Some(&row.user),
        "full",
        authz.as_deref(),
        pages::Entry::SignIn("passkey", addr.ip),
    )
    .await
    .map_err(|_| ApiError::new(ErrorCode::ServerError, "Try again shortly."))?;
    st.auth
        .log("web_sign_in", &[("user", &row.user), ("factor", "passkey")]);
    let mut r = Json(json!({ "redirect": format!("{}/oauth/continue", st.config.prefix()) }))
        .into_response();
    r.headers_mut().append(header::SET_COOKIE, cookie);
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(r)
}

// ------------------------------------------------------ the management page

const LINK_TTL_S: u64 = 120;
const REAUTH_KIND: &str = "reauth";
/// How long a sign-in or a password confirmation counts as recent.
const REAUTH_WINDOW_S: u64 = 600;
const LINK_KIND: &str = "passkey_link";

/// A one-use link that opens the passkey management page in a browser.
pub async fn link(State(st): State<Arc<AppState>>, auth: Authed) -> ApiResult<Json<Value>> {
    no_pat(&auth)?;
    rp_of(&st, &auth.org)?;
    recent(&st, &auth).await?;
    let token = crate::auth::tokens::random_token(32);
    let (h, u) = (
        crate::auth::tokens::sha256_hex(&token),
        auth.user().to_owned(),
    );
    let expires = st.auth.now_us() + LINK_TTL_S * 1_000_000;
    st.read(&auth.org, move |s| {
        sql(s).auth_token_put(&h, LINK_KIND, Some(&u), "", expires)
    })
    .await?;
    Ok(Json(json!({
        "url": format!("{}/security/passkeys?t={token}", st.public_url(&auth.org.org_id)),
        "expires_in_s": LINK_TTL_S,
    })))
}

#[derive(Deserialize)]
pub struct LinkQuery {
    t: Option<String>,
}

fn flags_ctx(st: &AppState, org: &super::extract::Org) -> (String, bool) {
    (
        st.config.prefix(),
        passkey::allowed_for_url(&st.public_url(&org.org_id)),
    )
}

/// Without `t`: the page, for a signed-in browser session. With `t`: the
/// link is spent, a session begins and the browser goes to the bare page.
pub async fn page_get(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    headers: axum::http::HeaderMap,
    super::extract::Q(q): super::extract::Q<LinkQuery>,
) -> Response {
    let (prefix, enabled) = flags_ctx(&st, &org);
    let ctx = pages_ui::Ctx {
        prefix: &prefix,
        reset: false,
        signup: false,
        password: false,
        passkey: enabled,
        email_code: false,
        methods: &[],
    };
    if let Some(t) = q.t.filter(|t| !t.is_empty()) {
        let h = crate::auth::tokens::sha256_hex(&t);
        let taken = st
            .read(&org, move |s| sql(s).auth_token_take(&h, LINK_KIND))
            .await;
        let Ok(Some((Some(user), _))) = taken else {
            return pages::respond(StatusCode::FORBIDDEN, pages_ui::session_expired(), None);
        };
        let entry = pages::Entry::Link;
        return match pages::rotate(&st, &org, "", Some(&user), "full", None, entry).await {
            Ok((cookie, _)) => pages::redirect(
                StatusCode::SEE_OTHER,
                &format!("{prefix}/security/passkeys"),
                Some(cookie),
            ),
            Err(r) => r,
        };
    }
    match user_session(&st, &org, &headers).await {
        Ok((s, user)) => render(&st, &org, &ctx, &s, &user, None).await,
        Err(r) => r,
    }
}

async fn user_session(
    st: &AppState,
    org: &super::extract::Org,
    h: &axum::http::HeaderMap,
) -> Result<(Sess, String), Response> {
    let s = pages::load(st, org, h)
        .await
        .ok_or_else(|| pages::respond(StatusCode::FORBIDDEN, pages_ui::session_expired(), None))?;
    match (&s.s.user, s.s.stage.as_str()) {
        (Some(u), "full") => {
            let u = u.clone();
            Ok((s, u))
        }
        _ => Err(pages::respond(
            StatusCode::FORBIDDEN,
            pages_ui::session_expired(),
            None,
        )),
    }
}

async fn render(
    st: &AppState,
    org: &super::extract::Org,
    ctx: &pages_ui::Ctx<'_>,
    s: &Sess,
    user: &str,
    err: Option<&str>,
) -> Response {
    let u = user.to_owned();
    let Ok(rows) = st.read(org, move |s2| sql(s2).passkeys_of(&u)).await else {
        return pages::server_error();
    };
    let rows: Vec<(String, String, String)> = rows
        .into_iter()
        .map(|p| {
            let day = i64::try_from(p.created)
                .ok()
                .and_then(|us| jiff::Timestamp::from_microsecond(us).ok())
                .map_or_else(String::new, |t| t.to_string().chars().take(10).collect());
            (p.id, p.name, day)
        })
        .collect();
    pages::respond(
        StatusCode::OK,
        pages_ui::passkeys(ctx, &s.s.csrf, &rows, err),
        None,
    )
}

use super::pages_ui;

pub async fn page_rename(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    headers: axum::http::HeaderMap,
    super::auth::Form(f): super::auth::Form<super::auth::FormMap>,
) -> Response {
    let s = match pages::guard(&st, &org, &headers, &f).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let Some(user) = s.s.user.clone().filter(|_| s.s.stage == "full") else {
        return pages::respond(StatusCode::FORBIDDEN, pages_ui::session_expired(), None);
    };
    let (u, id, name) = (
        user,
        f.get("id").cloned().unwrap_or_default(),
        clean_name(f.get("name").map_or("", String::as_str)),
    );
    let r = st
        .read(&org, move |s2| sql(s2).passkey_rename(&u, &id, &name))
        .await;
    back(&st, r.map(|_| ()))
}

pub async fn page_delete(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    ClientIp(ip): ClientIp,
    headers: axum::http::HeaderMap,
    super::auth::Form(f): super::auth::Form<super::auth::FormMap>,
) -> Response {
    let s = match pages::guard(&st, &org, &headers, &f).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let Some(user) = s.s.user.clone().filter(|_| s.s.stage == "full") else {
        return pages::respond(StatusCode::FORBIDDEN, pages_ui::session_expired(), None);
    };
    let (by, id) = (
        in_browser(&user, ip),
        f.get("id").cloned().unwrap_or_default(),
    );
    match st
        .commit(&org, move |s2| sql(s2).passkey_delete(&by, &id))
        .await
        .map(|c| c.value)
    {
        Ok(None) => {
            let (prefix, enabled) = flags_ctx(&st, &org);
            let ctx = pages_ui::Ctx {
                prefix: &prefix,
                reset: false,
                signup: false,
                password: false,
                passkey: enabled,
                email_code: false,
                methods: &[],
            };
            let mut r = render(
                &st,
                &org,
                &ctx,
                &s,
                &user,
                Some("That is your only way to sign in. Add another method first."),
            )
            .await;
            *r.status_mut() = StatusCode::CONFLICT;
            r
        }
        Ok(Some(removed)) => {
            if removed {
                st.auth.log("passkey_removed", &[("user", &user)]);
            }
            back(&st, Ok(()))
        }
        Err(e) => back(&st, Err(e)),
    }
}

/// The person signed in to a browser page: it has no device.
fn in_browser(user: &str, ip: Option<std::net::IpAddr>) -> AccountCaller {
    AccountCaller {
        user: user.to_owned(),
        device: None,
        source_ip: ip,
    }
}

fn back(st: &AppState, r: crate::store::Result<()>) -> Response {
    match r {
        Ok(()) => pages::redirect(
            StatusCode::SEE_OTHER,
            &format!("{}/security/passkeys", st.config.prefix()),
            None,
        ),
        Err(_) => pages::server_error(),
    }
}

/// Registration from the management page: the session is the binding.
pub async fn web_register_options(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    headers: axum::http::HeaderMap,
) -> ApiResult<Json<Value>> {
    let (s, user) = user_session(&st, &org, &headers)
        .await
        .map_err(|_| expired())?;
    if !csrf_ok(&headers, &s) {
        return Err(expired());
    }
    reg_options(&st, &org, &user, &format!("s:{}", s.hash)).await
}

pub async fn web_register(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    ClientIp(ip): ClientIp,
    headers: axum::http::HeaderMap,
    JsonBody(b): JsonBody<RegisterBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let (s, user) = user_session(&st, &org, &headers)
        .await
        .map_err(|_| expired())?;
    if !csrf_ok(&headers, &s) {
        return Err(expired());
    }
    reg_finish(
        &st,
        &org,
        in_browser(&user, ip),
        &format!("s:{}", s.hash),
        b,
    )
    .await
}
