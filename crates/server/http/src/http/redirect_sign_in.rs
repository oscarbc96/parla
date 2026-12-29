//! Sign-in methods that redirect the browser (`RedirectSignIn`, spec 11): the
//! start of a sign-in from the page's button, and the handle a method's
//! callback finishes it with.
//!
//! What waits for the browser is a one-time token (`auth_tokens`) whose hash
//! covers the method, the browser session and the `state`. A callback with
//! another cookie, another method or a wrong state names no row, so it can
//! neither finish the sign-in nor use it up.

use std::sync::{Arc, Weak};

use axum::extract::State;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use parla_server_ext::{
    AccountError, BoxFuture, ExtRequest, NewAccount, OrgContext, PendingSignIn, RedirectStart,
    SignInServer,
};

use super::auth::{Client, Form, FormMap, fail_sign_in, locked, secret_used, valid_email};
use super::extract::{Org, OrgOnly, P};
use super::pages::{
    self, ClientAddr, FirstFactor, Sess, first_factor, flags, guard, load, load_hash, respond,
    server_error, throttled, valid_handle,
};
use super::pages_ui as ui;
use crate::auth::tokens::{random_token, sha256_hex};
use crate::lang::Lang;
use crate::state::AppState;
use crate::store::{NewUser, Storage, StoreError, sign_in_failed, sql};

const KIND: &str = "redirect_signin";
/// How long the browser may be away. Shorter than its session.
const PENDING_TTL_S: u64 = 600;
const MAX_DATA: usize = 4096;
const MAX_DISPLAY_NAME: usize = 80;

/// The row of a pending sign-in.
fn pending_hash(method: &str, session: &str, state: &str) -> String {
    sha256_hex(&format!("redirect:{method}:{session}:{state}"))
}

/// The `Refresh` header that sends the browser to `url`: `https`, or `http` on
/// a loopback host, and nothing that could end the address early.
fn refresh_to(url: &str) -> Option<HeaderValue> {
    let https = url
        .strip_prefix("https://")
        .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '['));
    let clean = url.bytes().all(|b| b.is_ascii_graphic());
    if !clean || !(https || pages::loopback_http(url)) {
        return None;
    }
    HeaderValue::from_str(&format!("0; url={url}")).ok()
}

/// `POST /signin/with/{method}`: the button. The page answers `200` and sends
/// the browser on itself, because the policy of the pages lets a form lead to
/// this site only.
pub async fn start(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    P(name): P<String>,
    ClientAddr(addr): ClientAddr,
    headers: HeaderMap,
    Form(f): Form<FormMap>,
) -> Response {
    let sess = match guard(&st, &org, &headers, &f).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let offered = st.seams.offered_redirects(&org.org_id);
    let Some(method) = offered.into_iter().find(|m| m.name() == name) else {
        return respond(StatusCode::NOT_FOUND, ui::not_found(), None);
    };
    if sess.s.authz.is_none() {
        return respond(StatusCode::BAD_REQUEST, ui::authorize_error(), None);
    }
    let held = match locked(&st, &org, &[format!("addr:{addr}")]).await {
        Ok(h) => h,
        Err(l) => return throttled(l),
    };
    let state = random_token(32);
    let start = RedirectStart::new(state.clone(), crate::lang::current().code());
    let to = method
        .start(&org, start)
        .await
        .ok()
        .filter(|to| to.data.len() <= MAX_DATA)
        .and_then(|to| refresh_to(&to.url).map(|h| (to, h)));
    let Some((to, refresh)) = to else {
        st.auth.log("redirect_sign_in_unavailable", &[]);
        let fl = flags(&st, &org).await;
        let why = crate::lang::t("p.signin.method_unavailable");
        return respond(
            StatusCode::SERVICE_UNAVAILABLE,
            ui::sign_in(&fl.ctx(), &sess.s.csrf, Some(why), ""),
            None,
        );
    };
    let hash = pending_hash(&name, &sess.hash, &state);
    let expires = st.auth.now_us() + PENDING_TTL_S * 1_000_000;
    let (session, data, id) = (sess.hash, to.data, hash.clone());
    let stored = st
        .read(&org, move |s| {
            // One at a time per browser session: a new start voids the last.
            sql(s).auth_tokens_delete_user(&session, KIND)?;
            sql(s).auth_token_put(&id, KIND, Some(&session), &data, expires)
        })
        .await;
    if stored.is_err() {
        return server_error();
    }
    // Nothing is proven yet: the start counts, and is taken back when the
    // browser returns and is signed in.
    for hold in held {
        let auth = st.auth.in_org(&org);
        auth.throttle_keep_attempt(&hash, hold, expires).await;
    }
    let mut r = respond(StatusCode::OK, ui::leaving(&to.url), None);
    r.headers_mut().insert(header::REFRESH, refresh);
    r
}

/// How the pages of one request read: the layers of the account pages do not
/// cover an extension's routes.
#[derive(Clone, Copy)]
struct Look {
    lang: Lang,
    asked: bool,
}

impl Look {
    async fn of(st: &AppState, org: &Org, headers: &HeaderMap) -> Self {
        let asked = headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|v| v.to_str().ok())
            .and_then(crate::lang::parse_accept_language);
        let lang = match asked {
            Some(l) => l,
            None => crate::lang::for_request(st, org, headers).await,
        };
        Self {
            lang,
            asked: asked.is_some(),
        }
    }

    /// Runs `f` as a request to an account page.
    async fn page<F: Future>(self, st: &AppState, org: &Org, f: F) -> F::Output {
        let f = crate::lang::scope(self.lang, self.asked, f);
        match super::org_name(st, org).await {
            Some(n) => ui::with_org(n, f).await,
            None => f.await,
        }
    }
}

fn expired() -> Response {
    respond(StatusCode::FORBIDDEN, ui::session_expired(), None)
}

/// A callback whose state names no pending sign-in. Any web page can make a
/// visitor's browser send one, so it is charged to a counter of its own, never
/// to the one that sign-in and token refresh check. That counter only bounds
/// these answers and their records; a state that is right is never held up.
async fn no_pending(st: &AppState, org: &Org, method: &str, client: &Client) -> Response {
    let key = format!("addr:callback:{client}");
    if let Err(l) = locked(st, org, std::slice::from_ref(&key)).await {
        return throttled(l);
    }
    let record = sign_in_failed(None, method, "invalid_state", client.ip);
    fail_sign_in(st, org, vec![key], Some(record)).await;
    st.auth.log("sign_in_failed", &[("user", "-")]);
    expired()
}

fn unavailable() -> Response {
    respond(StatusCode::SERVICE_UNAVAILABLE, ui::unavailable(), None)
}

/// The server's half of one method.
pub(crate) struct Handle {
    st: Weak<AppState>,
    method: String,
}

impl Handle {
    pub(crate) fn new(st: Weak<AppState>, method: &str) -> Self {
        Self {
            st,
            method: method.to_owned(),
        }
    }

    async fn take_from(
        &self,
        parts: &Parts,
        state: &str,
    ) -> Result<Box<dyn PendingSignIn>, Response> {
        let st = self.st.upgrade().ok_or_else(unavailable)?;
        // The organisation the extension layer resolved; a request that did
        // not come through it has none.
        let org = parts
            .extensions
            .get::<ExtRequest>()
            .and_then(|r| st.org_by_id(&r.org_id))
            .ok_or_else(expired)?;
        let look = Look::of(&st, &org, &parts.headers).await;
        let taken = match load(&st, &org, &parts.headers).await {
            Some(sess) => {
                let hash = pending_hash(&self.method, &sess.hash, state);
                let id = hash.clone();
                st.read(&org, move |s| sql(s).auth_token_take(&id, KIND))
                    .await
                    .map(|t| t.map(|(_, data)| (sess.hash, hash, data)))
            }
            None => Ok(None),
        };
        match taken {
            Ok(Some((session, hash, data))) => Ok(Box::new(Pending {
                client: Client::of(parts, &st),
                st,
                org,
                method: self.method.clone(),
                session,
                hash,
                data,
                look,
            })),
            Ok(None) => {
                let client = Client::of(parts, &st);
                let page = no_pending(&st, &org, &self.method, &client);
                Err(look.page(&st, &org, page).await)
            }
            Err(_) => Err(look.page(&st, &org, async { server_error() }).await),
        }
    }

    async fn make_account(&self, org_id: &str, a: NewAccount) -> Result<String, AccountError> {
        let st = self.st.upgrade().ok_or(AccountError::Unavailable)?;
        let org = st.org_by_id(org_id).ok_or(AccountError::Unavailable)?;
        let handle = valid_handle(&a.handle).ok_or(AccountError::Invalid("handle"))?;
        let email = a.email.map(|e| e.trim().to_lowercase());
        if email.as_deref().is_some_and(|e| !valid_email(e)) {
            return Err(AccountError::Invalid("email"));
        }
        let name: String = a
            .display_name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_DISPLAY_NAME)
            .collect();
        let new = NewUser {
            display_name: if name.is_empty() {
                handle.clone()
            } else {
                name
            },
            handle: handle.clone(),
            email: email.clone(),
            ..NewUser::default()
        };
        let (wanted, verified) = (a.workspace, a.email_verified);
        let method = self.method.clone();
        let made = st
            .commit(&org, move |s| {
                let ws = s
                    .list_workspaces()?
                    .into_iter()
                    .find(|w| wanted.as_ref().is_none_or(|id| *id == w.id))
                    .ok_or_else(|| StoreError::NotFound("workspace".into()))?;
                // The unique columns compare case; sign-in names do not.
                for login in std::iter::once(&handle).chain(&email) {
                    if sql(s).find_user_by_login(login)?.is_some() {
                        return Err(StoreError::Conflict("taken".into()));
                    }
                }
                sql(s).create_account_without_password(&ws.id, new, verified, &method)
            })
            .await;
        match made {
            Ok(c) => {
                st.auth.log("signed_up", &[("user", &c.value.id)]);
                Ok(c.value.id)
            }
            Err(StoreError::Conflict(_)) => Err(AccountError::Taken),
            Err(StoreError::NotFound(_)) => Err(AccountError::Invalid("workspace")),
            Err(_) => Err(AccountError::Unavailable),
        }
    }
}

impl SignInServer<dyn Storage> for Handle {
    fn org(&self, org_id: &str) -> Option<OrgContext<dyn Storage>> {
        self.st.upgrade()?.org_by_id(org_id)
    }

    fn take<'a>(
        &'a self,
        parts: &'a Parts,
        state: &'a str,
    ) -> BoxFuture<'a, Result<Box<dyn PendingSignIn>, Response>> {
        Box::pin(self.take_from(parts, state))
    }

    fn create_account<'a>(
        &'a self,
        org_id: &'a str,
        account: NewAccount,
    ) -> BoxFuture<'a, Result<String, AccountError>> {
        Box::pin(self.make_account(org_id, account))
    }
}

/// A sign-in taken by its callback.
struct Pending {
    st: Arc<AppState>,
    org: Org,
    method: String,
    /// The hash of the browser session that started it.
    session: String,
    /// The row it waited in ([`pending_hash`]).
    hash: String,
    data: String,
    client: Client,
    look: Look,
}

impl Pending {
    /// The browser session, unless it ended while the method was working.
    async fn session(&self) -> Option<(Sess, String)> {
        let s = load_hash(&self.st, &self.org, self.session.clone()).await?;
        let authz = s.s.authz.clone()?;
        Some((s, authz))
    }

    async fn completed(&self, user_id: &str) -> Response {
        let (st, org) = (&*self.st, &self.org);
        let Some((sess, authz)) = self.session().await else {
            return expired();
        };
        let id = user_id.to_owned();
        let found = st
            .read(org, move |s| {
                let user = match s.get_user(&id) {
                    Ok(u) => u,
                    Err(StoreError::NotFound(_)) => return Ok(None),
                    Err(e) => return Err(e),
                };
                // Fail closed: when the lookup fails the second step is asked.
                let mfa = sql(s).has_second_factor(&user.id).unwrap_or(true);
                Ok(Some((user, mfa)))
            })
            .await;
        let (user, mfa) = match found {
            Ok(Some((u, _))) if u.is_bot => return self.refused(Some(&u.id), "bot").await,
            Ok(Some((u, _))) if u.deactivated => {
                return self.refused(Some(&u.id), "deactivated").await;
            }
            Ok(Some(found)) => found,
            Ok(None) => return self.refused(None, "no_account").await,
            Err(_) => return server_error(),
        };
        secret_used(st, org, &self.hash).await;
        let fl = flags(st, org).await;
        let passed = FirstFactor {
            user: &user.id,
            mfa,
            method: &self.method,
            log: "redirect_ok",
            ip: self.client.ip,
        };
        first_factor(st, org, &fl, &sess.hash, &authz, passed).await
    }

    async fn refused(&self, user: Option<&str>, reason: &str) -> Response {
        let (st, org) = (&*self.st, &self.org);
        let record = sign_in_failed(user, &self.method, reason, self.client.ip);
        let keys = vec![format!("addr:{}", self.client)];
        fail_sign_in(st, org, keys, Some(record)).await;
        st.auth
            .log("sign_in_failed", &[("user", user.unwrap_or("-"))]);
        let Some((sess, _)) = self.session().await else {
            return expired();
        };
        let fl = flags(st, org).await;
        respond(
            StatusCode::UNAUTHORIZED,
            ui::sign_in(
                &fl.ctx(),
                &sess.s.csrf,
                Some(crate::lang::t("p.signin.method_refused")),
                "",
            ),
            None,
        )
    }
}

impl PendingSignIn for Pending {
    fn data(&self) -> &str {
        &self.data
    }

    fn complete<'a>(self: Box<Self>, user_id: &'a str) -> BoxFuture<'a, Response> {
        Box::pin(async move {
            let page = self.completed(user_id);
            self.look.page(&self.st, &self.org, page).await
        })
    }

    fn fail<'a>(self: Box<Self>, reason: &'a str) -> BoxFuture<'a, Response> {
        Box::pin(async move {
            let page = self.refused(None, reason);
            self.look.page(&self.st, &self.org, page).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::refresh_to;

    #[test]
    fn only_a_safe_address_is_followed() {
        for ok in [
            "https://id.example.org/go?a=b&c=d",
            "https://[2001:db8::1]/go",
            "http://127.0.0.1:8080/go",
            "http://localhost/go",
        ] {
            assert_eq!(refresh_to(ok).unwrap(), format!("0; url={ok}"), "{ok}");
        }
        for bad in [
            "",
            "https://",
            "https:///go",
            "http://id.example.org/go",
            "http://localhost.example.org/go",
            "javascript:alert(1)",
            "/go",
            "https://id.example.org/a b",
            "https://id.example.org/\r\nset-cookie: a=b",
        ] {
            assert!(refresh_to(bad).is_none(), "{bad}");
        }
    }
}
