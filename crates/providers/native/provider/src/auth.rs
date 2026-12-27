//! Sign-in and tokens (protocol section 5).
//!
//! The user signs in on the server's own pages in the system browser, whatever
//! those ask for: a password, an emailed code, a passkey, an authenticator
//! code, a forced new password, the enrolment of a second factor. None of it
//! reaches the client. What does:
//!
//! - [`begin`] builds the authorisation URL (PKCE `S256`, `state`) and
//!   [`parse_callback`] reads the loopback request that ends the flow: it
//!   ignores requests that are not the answer, and turns a refusal the page
//!   redirects with (`access_denied`) into a provider error;
//! - [`exchange`] and [`Credentials::renew`] speak to the token endpoint. A
//!   refused refresh (`invalid_grant`: the refresh token was used, revoked,
//!   or the session lifetime the organisation set has run out) is the end of
//!   the session: [`ProviderError::SessionExpired`], and the credentials never
//!   try again, so nothing loops;
//! - a member held at the second-factor enrolment step signs in fine but is
//!   refused everywhere else; [`crate::api::map_error`] turns that into a
//!   localized error asking the person to finish in the browser.

use std::fmt;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use domain::ProviderError;
use protocol as p;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

/// The scopes the desktop client asks for (section 5.3).
pub const SCOPE: &str = "chat admin";
/// The scope the browser client asks for (it is a smaller client).
pub const WEB_SCOPE: &str = "chat";

/// What a sign-in or a refresh hands back.
#[derive(Clone, PartialEq, Eq)]
pub struct Tokens {
    pub access: String,
    pub refresh: Option<String>,
    /// Seconds the access token lives.
    pub expires_in: Option<u64>,
    pub device_id: Option<String>,
    pub user_id: Option<String>,
}

impl fmt::Debug for Tokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tokens")
            .field("access", &"<redacted>")
            .field("refresh", &self.refresh.as_ref().map(|_| "<redacted>"))
            .field("expires_in", &self.expires_in)
            .field("device_id", &self.device_id)
            .finish_non_exhaustive()
    }
}

/// Called with every new set of tokens after a refresh, so the caller can
/// keep the rotated refresh token.
/// Called with renewed tokens so the caller can keep them; an `Err` says they
/// could not be kept (the session goes on with the tokens in memory).
pub type TokenSink = Arc<dyn Fn(&Tokens) -> Result<(), String> + Send + Sync>;

/// [`TokenSink`] for a store that is asynchronous (a keychain behind another
/// thread): awaited inside the renewal, so it never blocks a worker.
pub type AsyncTokenSink =
    Arc<dyn Fn(Tokens) -> futures::future::BoxFuture<'static, Result<(), String>> + Send + Sync>;

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    device_id: Option<String>,
    #[serde(default)]
    user_id: Option<String>,
}

#[derive(Deserialize)]
struct OAuthErrorBody {
    #[serde(default)]
    error: String,
    #[serde(default)]
    error_description: String,
}

/// Maps an answer of the token endpoint (RFC 6749 formats, not section 6.4) to
/// a provider error.
pub fn oauth_error(status: u16, body: &[u8]) -> ProviderError {
    let parsed: Option<OAuthErrorBody> = serde_json::from_slice(body).ok();
    let (code, text) = parsed.map_or((String::new(), String::new()), |b| {
        (b.error, b.error_description)
    });
    let text = if text.is_empty() {
        if code.is_empty() {
            format!("HTTP {status}")
        } else {
            code.clone()
        }
    } else {
        text
    };
    match (status, code.as_str()) {
        (429, _) => ProviderError::RateLimited,
        (_, "invalid_grant") => ProviderError::SessionExpired,
        (_, "access_denied") => ProviderError::NotAllowed(text),
        (500..=599, _) => ProviderError::Network(text),
        _ => ProviderError::Other(text),
    }
}

// ---- issuer metadata

/// The issuer's endpoints (RFC 8414), taken from its own metadata and never
/// from the discovery document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issuer {
    pub issuer: String,
    pub client_id: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub revocation_endpoint: Option<String>,
}

#[derive(Deserialize)]
struct Metadata {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    #[serde(default)]
    revocation_endpoint: Option<String>,
    #[serde(default)]
    code_challenge_methods_supported: Vec<String>,
}

/// Where the metadata of `issuer` lives: the well-known segment goes between
/// host and path (RFC 8414 section 3).
pub fn metadata_url(issuer: &str) -> Option<String> {
    let u = Url::parse(issuer).ok()?;
    let path = u.path().trim_end_matches('/');
    Some(format!(
        "{}/.well-known/oauth-authorization-server{path}",
        u.origin().ascii_serialization()
    ))
}

fn secure_endpoint(url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| match u.scheme() {
        "https" => true,
        "http" => matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")),
        _ => false,
    })
}

/// Reads the issuer's metadata and checks it names itself and speaks `S256`.
pub async fn issuer(http: &crate::http::Client, d: &p::Discovery) -> Result<Issuer, ProviderError> {
    let net = |e: crate::http::Error| ProviderError::Network(e.to_string());
    let primary = metadata_url(&d.auth.issuer)
        .ok_or_else(|| ProviderError::Other("the sign-in address is not valid".into()))?;
    let mut resp = http.get(&primary).send().await.map_err(net)?;
    if !resp.status().is_success() {
        // A server MAY also answer under the issuer itself.
        let alt = format!(
            "{}/.well-known/oauth-authorization-server",
            d.auth.issuer.trim_end_matches('/')
        );
        resp = http.get(alt).send().await.map_err(net)?;
    }
    if !resp.status().is_success() {
        return Err(ProviderError::Other("this server offers no sign-in".into()));
    }
    let m: Metadata = resp
        .json()
        .await
        .map_err(|e| ProviderError::Other(format!("unreadable sign-in metadata: {e}")))?;
    if m.issuer != d.auth.issuer {
        return Err(ProviderError::Other(
            "the sign-in metadata names another issuer".into(),
        ));
    }
    if !m
        .code_challenge_methods_supported
        .iter()
        .any(|c| c == "S256")
    {
        return Err(ProviderError::Other(
            "the server does not support S256 sign-in".into(),
        ));
    }
    if !secure_endpoint(&m.authorization_endpoint)
        || !secure_endpoint(&m.token_endpoint)
        || m.revocation_endpoint
            .as_deref()
            .is_some_and(|r| !secure_endpoint(r))
    {
        return Err(ProviderError::Other(
            "the sign-in endpoints are not secure".into(),
        ));
    }
    Ok(Issuer {
        issuer: m.issuer,
        client_id: d.auth.client_id.clone(),
        authorization_endpoint: m.authorization_endpoint,
        token_endpoint: m.token_endpoint,
        revocation_endpoint: m.revocation_endpoint,
    })
}

// ---- authorisation request

/// One sign-in in progress: open [`Begin::url`] in the browser, listen on the
/// loopback redirect, hand each request to [`parse_callback`].
///
/// A sign-in that leaves the page (the browser client) keeps the whole `Begin`
/// across the redirect, in session storage: it is `Serialize` for that, and
/// holds the PKCE verifier, so it goes nowhere else.
#[derive(Clone, Serialize, Deserialize)]
pub struct Begin {
    pub url: String,
    pub state: String,
    pub redirect_uri: String,
    verifier: String,
    issuer: Issuer,
}

impl Begin {
    /// The OAuth client this sign-in runs as.
    pub fn client_id(&self) -> &str {
        &self.issuer.client_id
    }

    /// The issuer's revocation endpoint, when it offers one.
    pub fn revocation_endpoint(&self) -> Option<&str> {
        self.issuer.revocation_endpoint.as_deref()
    }
}

impl fmt::Debug for Begin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Begin")
            .field("url", &self.url)
            .field("redirect_uri", &self.redirect_uri)
            .finish_non_exhaustive()
    }
}

fn random_b64(bytes: usize) -> Result<String, ProviderError> {
    let mut b = vec![0u8; bytes];
    getrandom::fill(&mut b).map_err(|e| ProviderError::Other(format!("no randomness: {e}")))?;
    Ok(B64.encode(b))
}

pub fn challenge(verifier: &str) -> String {
    B64.encode(Sha256::digest(verifier.as_bytes()))
}

/// Starts a sign-in whose browser returns to `http://127.0.0.1:{port}/callback`.
pub fn begin(issuer: &Issuer, port: u16) -> Result<Begin, ProviderError> {
    begin_with(issuer, &format!("http://127.0.0.1:{port}/callback"), SCOPE)
}

/// Starts a sign-in whose browser returns to `redirect_uri`, asking for `scope`.
pub fn begin_with(
    issuer: &Issuer,
    redirect_uri: &str,
    scope: &str,
) -> Result<Begin, ProviderError> {
    let verifier = random_b64(32)?;
    let state = random_b64(16)?;
    let redirect_uri = redirect_uri.to_owned();
    let mut url = Url::parse(&issuer.authorization_endpoint)
        .map_err(|_| ProviderError::Other("bad authorization endpoint".into()))?;
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &issuer.client_id)
        .append_pair("redirect_uri", &redirect_uri)
        .append_pair("code_challenge", &challenge(&verifier))
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", &state)
        .append_pair("scope", scope);
    Ok(Begin {
        url: url.into(),
        state,
        redirect_uri,
        verifier,
        issuer: issuer.clone(),
    })
}

/// What a request on the loopback listener means.
#[derive(Debug, PartialEq, Eq)]
pub enum Callback {
    /// Not the answer (another path, another `state`): the listener answers
    /// it and keeps waiting.
    Ignored,
    /// The authorisation code.
    Code(String),
}

/// Reads a request target of the loopback listener (`/callback?code=...`, or
/// the whole URL).
pub fn parse_callback(b: &Begin, target: &str) -> Result<Callback, ProviderError> {
    let base =
        Url::parse(&b.redirect_uri).map_err(|_| ProviderError::Other("bad redirect".into()))?;
    let Ok(u) = base.join(target) else {
        return Ok(Callback::Ignored);
    };
    if u.origin() != base.origin() || u.path() != base.path() {
        return Ok(Callback::Ignored);
    }
    let q = |k: &str| {
        u.query_pairs()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.into_owned())
    };
    if q("state").as_deref() != Some(b.state.as_str()) {
        return Ok(Callback::Ignored);
    }
    // RFC 9207: the answer must come from the issuer that was asked.
    if q("iss").as_deref() != Some(b.issuer.issuer.as_str()) {
        return Err(ProviderError::Other(
            "the sign-in answer did not come from this server".into(),
        ));
    }
    if let Some(error) = q("error") {
        let text = q("error_description")
            .filter(|t| !t.is_empty())
            .unwrap_or(error);
        return Err(ProviderError::NotAllowed(text));
    }
    q("code")
        .filter(|c| !c.is_empty())
        .map(Callback::Code)
        .ok_or_else(|| ProviderError::Other("the sign-in answer has no code".into()))
}

/// Starts a sign-in at `address` (what the user typed): reads discovery and
/// the issuer's metadata, and builds the authorisation request whose browser
/// returns to `http://127.0.0.1:{port}/callback`. A sign-in screen asks first
/// when that page is on another host than the address typed: it calls
/// [`find_issuer`], [`Issuer::other_host`] and then [`begin`].
pub async fn start_sign_in(address: &str, port: u16) -> Result<Begin, ProviderError> {
    begin(&find_issuer(address).await?, port)
}

/// The issuer of the server at `address` (what the user typed): its discovery,
/// then the issuer's metadata.
pub async fn find_issuer(address: &str) -> Result<Issuer, ProviderError> {
    let http = crate::factory::http_client()?;
    let d = crate::api::discover(&http, address).await?;
    issuer(&http, &d).await
}

/// Starts a sign-in whose browser returns to `redirect_uri` as `client_id`
/// (the browser client's own, not discovery's): the same discovery and
/// metadata checks as [`start_sign_in`].
pub async fn start_redirect_sign_in(
    address: &str,
    redirect_uri: &str,
    client_id: &str,
    scope: &str,
) -> Result<Begin, ProviderError> {
    let http = crate::factory::http_client()?;
    let d = crate::api::discover(&http, address).await?;
    let mut issuer = issuer(&http, &d).await?;
    // The browser client the server names (`auth.web_client_id`); `client_id`
    // is the fallback for a server that does not advertise it yet.
    issuer.client_id = d
        .auth
        .web_client_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .unwrap_or(client_id)
        .to_owned();
    begin_with(&issuer, redirect_uri, scope)
}

/// Like [`complete`], for a client that is not the desktop one: the device is
/// listed as `device_kind` (`web`).
pub async fn complete_as(
    b: &Begin,
    code: &str,
    device_name: &str,
    device_kind: &str,
) -> Result<Tokens, ProviderError> {
    let http = crate::factory::http_client()?;
    exchange_as(&http, b, code, device_name, device_kind).await
}

/// Finishes a sign-in: redeems the code [`parse_callback`] returned and gives
/// the tokens to put in a `NativeAccount`.
pub async fn complete(b: &Begin, code: &str, device_name: &str) -> Result<Tokens, ProviderError> {
    let http = crate::factory::http_client()?;
    exchange(&http, b, code, device_name).await
}

/// Two hosts a sign-in involves, in ASCII (punycode) form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OtherHost {
    pub typed: String,
    /// The host of the sign-in page, the one the browser opens.
    pub page: String,
}

/// The hosts of the typed `address` and of the sign-in `page` when they are
/// not the same one. The URL parser lowercases them and turns international names into
/// punycode; scheme, port and path do not count.
pub fn other_host(address: &str, page: &str) -> Result<Option<OtherHost>, ProviderError> {
    let host = |url: &str| {
        Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .ok_or_else(|| ProviderError::Other("an address without a host".into()))
    };
    let typed = host(&crate::api::normalise_address(address)?)?;
    let page = host(page)?;
    Ok((typed != page).then_some(OtherHost { typed, page }))
}

impl Issuer {
    /// The host of the sign-in page when it is not the one of the typed
    /// `address`: the sign-in screen names it before the browser opens
    /// (section 5.1). [`begin_with`] builds [`Begin::url`] from the same
    /// endpoint and adds only query parameters. The issuer's own host does not
    /// count: a server may keep its sign-in page elsewhere.
    pub fn other_host(&self, address: &str) -> Result<Option<OtherHost>, ProviderError> {
        other_host(address, &self.authorization_endpoint)
    }
}

impl Begin {
    /// The host of [`Begin::url`] when it is not the one of the typed
    /// `address` (see [`Issuer::other_host`]).
    pub fn other_host(&self, address: &str) -> Result<Option<OtherHost>, ProviderError> {
        other_host(address, &self.url)
    }
}

async fn token_call(
    http: &crate::http::Client,
    endpoint: &str,
    form: &[(&str, &str)],
) -> Result<Tokens, ProviderError> {
    let resp = http
        .post(endpoint)
        .form(form)
        .send()
        .await
        .map_err(|e| ProviderError::Network(e.to_string()))?;
    let status = resp.status();
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| ProviderError::Network(e.to_string()))?;
    if !status.is_success() {
        return Err(oauth_error(status.as_u16(), &bytes));
    }
    let t: TokenResponse = serde_json::from_slice(&bytes)
        .map_err(|e| ProviderError::Other(format!("unreadable token answer: {e}")))?;
    Ok(Tokens {
        access: t.access_token,
        refresh: t.refresh_token,
        expires_in: t.expires_in,
        device_id: t.device_id,
        user_id: t.user_id,
    })
}

/// Revokes a refresh token at the issuer (RFC 7009), so a signed-out device
/// stops being able to renew. The server answers 200 whether or not the token
/// was known.
pub async fn revoke(
    http: &crate::http::Client,
    revocation_endpoint: &str,
    client_id: &str,
    refresh_token: &str,
) -> Result<(), ProviderError> {
    if !secure_endpoint(revocation_endpoint) {
        return Err(ProviderError::Other(
            "the revocation endpoint is not secure".into(),
        ));
    }
    let resp = http
        .post(revocation_endpoint)
        .form(&[
            ("token", refresh_token),
            ("token_type_hint", "refresh_token"),
            ("client_id", client_id),
        ])
        .send()
        .await
        .map_err(|e| ProviderError::Network(e.to_string()))?;
    let status = resp.status();
    if status.is_success() {
        return Ok(());
    }
    let body = resp.bytes().await.unwrap_or_default();
    Err(oauth_error(status.as_u16(), &body))
}

/// Redeems the code the browser brought back.
pub async fn exchange(
    http: &crate::http::Client,
    b: &Begin,
    code: &str,
    device_name: &str,
) -> Result<Tokens, ProviderError> {
    exchange_as(http, b, code, device_name, "desktop").await
}

/// [`exchange`] for a device of another kind (`web`).
pub async fn exchange_as(
    http: &crate::http::Client,
    b: &Begin,
    code: &str,
    device_name: &str,
    device_kind: &str,
) -> Result<Tokens, ProviderError> {
    token_call(
        http,
        &b.issuer.token_endpoint,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", &b.issuer.client_id),
            ("code", code),
            ("code_verifier", &b.verifier),
            ("redirect_uri", &b.redirect_uri),
            ("device_name", device_name),
            ("device_kind", device_kind),
        ],
    )
    .await
}

// ---- tokens in use

/// How to renew an access token.
#[derive(Clone)]
pub struct Refresher {
    pub http: crate::http::Client,
    pub token_endpoint: String,
    pub client_id: String,
}

/// The tokens one account runs on, shared by the HTTP side and the event
/// socket. Renewing is single flight, and a refresh the server refused ends
/// the session for good.
pub struct Credentials {
    tokens: Mutex<Tokens>,
    refresher: Option<Refresher>,
    sink: Option<TokenSink>,
    async_sink: Option<AsyncTokenSink>,
    gate: tokio::sync::Mutex<()>,
    over: std::sync::atomic::AtomicBool,
    persist_failed: std::sync::atomic::AtomicBool,
}

impl Credentials {
    pub fn new(
        tokens: Tokens,
        refresher: Option<Refresher>,
        sink: Option<TokenSink>,
    ) -> Credentials {
        Credentials {
            tokens: Mutex::new(tokens),
            refresher,
            sink,
            async_sink: None,
            gate: tokio::sync::Mutex::new(()),
            over: false.into(),
            persist_failed: false.into(),
        }
    }

    /// Also tells `sink` (awaited) the tokens after each renewal.
    pub fn with_async_sink(mut self, sink: Option<AsyncTokenSink>) -> Credentials {
        self.async_sink = sink;
        self
    }

    /// A bare access token that cannot be renewed (development and personal
    /// access tokens).
    pub fn fixed(access: String) -> Credentials {
        Credentials::new(
            Tokens {
                access,
                refresh: None,
                expires_in: None,
                device_id: None,
                user_id: None,
            },
            None,
            None,
        )
    }

    pub fn access(&self) -> String {
        self.tokens
            .lock()
            .map(|t| t.access.clone())
            .unwrap_or_default()
    }

    pub fn tokens(&self) -> Tokens {
        self.tokens
            .lock()
            .map(|t| t.clone())
            .unwrap_or_else(|_| Tokens {
                access: String::new(),
                refresh: None,
                expires_in: None,
                device_id: None,
                user_id: None,
            })
    }

    /// Whether the last renewal's tokens could not be saved by the sink: the
    /// session works until the app restarts, then needs a sign-in.
    pub fn persist_failed(&self) -> bool {
        self.persist_failed
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The session cannot be renewed any more.
    pub fn is_over(&self) -> bool {
        self.over.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Called when the server turned `failed` (an access token) down as
    /// expired. `Ok(true)`: a newer token is in place, try again. `Ok(false)`:
    /// nothing to renew with. `Err(SessionExpired)`: the refresh was refused.
    pub async fn renew(&self, failed: &str) -> Result<bool, ProviderError> {
        let _gate = self.gate.lock().await;
        if self.access() != failed {
            return Ok(true); // another caller already renewed it
        }
        let refresh = self.tokens().refresh;
        let (Some(r), Some(refresh)) = (&self.refresher, refresh) else {
            return Ok(false);
        };
        if self.is_over() {
            return Err(ProviderError::SessionExpired);
        }
        match token_call(
            &r.http,
            &r.token_endpoint,
            &[
                ("grant_type", "refresh_token"),
                ("client_id", &r.client_id),
                ("refresh_token", &refresh),
            ],
        )
        .await
        {
            Ok(mut t) => {
                if t.refresh.is_none() {
                    t.refresh = Some(refresh);
                }
                if let Ok(mut cur) = self.tokens.lock() {
                    *cur = t.clone();
                }
                if self.sink.is_some() || self.async_sink.is_some() {
                    // The tokens in memory stay in use whatever the sinks say.
                    let mut kept = Ok(());
                    if let Some(sink) = &self.sink {
                        kept = sink(&t);
                    }
                    if let Some(sink) = &self.async_sink {
                        let saved = sink(t.clone()).await;
                        if kept.is_ok() {
                            kept = saved;
                        }
                    }
                    if let Err(e) = &kept {
                        log::error!("native: renewed tokens could not be saved: {e}");
                    }
                    self.persist_failed
                        .store(kept.is_err(), std::sync::atomic::Ordering::Relaxed);
                }
                Ok(true)
            }
            Err(ProviderError::SessionExpired) => {
                self.over.store(true, std::sync::atomic::Ordering::Relaxed);
                Err(ProviderError::SessionExpired)
            }
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issuer_fixture() -> Issuer {
        Issuer {
            issuer: "http://127.0.0.1:9/parla".into(),
            client_id: "parla-desktop".into(),
            authorization_endpoint: "http://127.0.0.1:9/parla/oauth/authorize".into(),
            token_endpoint: "http://127.0.0.1:9/parla/oauth/token".into(),
            revocation_endpoint: None,
        }
    }

    #[test]
    fn metadata_lives_between_host_and_path() {
        assert_eq!(
            metadata_url("https://h/parla").as_deref(),
            Some("https://h/.well-known/oauth-authorization-server/parla")
        );
        assert_eq!(
            metadata_url("https://h").as_deref(),
            Some("https://h/.well-known/oauth-authorization-server")
        );
        assert_eq!(metadata_url("not a url"), None);
    }

    #[test]
    fn pkce_challenge_is_s256_of_the_verifier() {
        // RFC 7636 appendix B.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn a_redirect_sign_in_returns_to_the_given_https_page_and_survives_the_redirect() {
        let issuer = Issuer {
            issuer: "https://chat.example.org".into(),
            client_id: "parla-web".into(),
            authorization_endpoint: "https://chat.example.org/oauth/authorize".into(),
            token_endpoint: "https://chat.example.org/oauth/token".into(),
            revocation_endpoint: None,
        };
        let redirect = "https://chat.example.org/app/callback/";
        let b = begin_with(&issuer, redirect, WEB_SCOPE).unwrap();
        let q: std::collections::HashMap<_, _> = Url::parse(&b.url)
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect();
        assert_eq!(q["redirect_uri"], redirect);
        assert_eq!(q["client_id"], "parla-web");
        assert_eq!(q["scope"], "chat");
        assert_eq!(q["code_challenge"], challenge(&b.verifier));

        // Kept in session storage over the full-page redirect, then read back.
        let kept: Begin = serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap();
        let back = format!(
            "{redirect}?code=abc&state={}&iss=https://chat.example.org",
            b.state
        );
        assert_eq!(
            parse_callback(&kept, &back).unwrap(),
            Callback::Code("abc".into())
        );
        let other = format!("{redirect}?code=abc&state=nope&iss=https://chat.example.org");
        assert_eq!(parse_callback(&kept, &other).unwrap(), Callback::Ignored);
    }

    #[test]
    fn the_desktop_sign_in_is_unchanged() {
        let b = begin(&issuer_fixture(), 4455).unwrap();
        let q: std::collections::HashMap<_, _> = Url::parse(&b.url)
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect();
        assert_eq!(q["redirect_uri"], "http://127.0.0.1:4455/callback");
        assert_eq!(q["scope"], "chat admin");
    }

    #[test]
    fn the_authorization_url_carries_pkce_state_and_scope() {
        let b = begin(&issuer_fixture(), 4455).unwrap();
        let u = Url::parse(&b.url).unwrap();
        let q: std::collections::HashMap<_, _> = u.query_pairs().into_owned().collect();
        assert_eq!(q["response_type"], "code");
        assert_eq!(q["code_challenge_method"], "S256");
        assert_eq!(q["code_challenge"], challenge(&b.verifier));
        assert_eq!(q["state"], b.state);
        assert_eq!(q["redirect_uri"], "http://127.0.0.1:4455/callback");
        assert_eq!(q["scope"], SCOPE);
        assert_eq!(b.verifier.len(), 43);
        assert_ne!(begin(&issuer_fixture(), 1).unwrap().state, b.state);
    }

    #[test]
    fn the_callback_ignores_what_is_not_the_answer_and_checks_the_issuer() {
        let b = begin(&issuer_fixture(), 4455).unwrap();
        let st = &b.state;
        let iss = "http%3A%2F%2F127.0.0.1%3A9%2Fparla";
        assert_eq!(
            parse_callback(&b, "/favicon.ico").unwrap(),
            Callback::Ignored
        );
        assert_eq!(
            parse_callback(&b, &format!("/callback?code=c&state=other&iss={iss}")).unwrap(),
            Callback::Ignored
        );
        assert_eq!(
            parse_callback(&b, &format!("/callback?code=abc&state={st}&iss={iss}")).unwrap(),
            Callback::Code("abc".into())
        );
        assert!(parse_callback(&b, &format!("/callback?code=abc&state={st}")).is_err());
        assert!(
            parse_callback(
                &b,
                &format!("/callback?code=abc&state={st}&iss=http%3A%2F%2Fevil")
            )
            .is_err()
        );
        assert!(parse_callback(&b, &format!("/callback?state={st}&iss={iss}")).is_err());
    }

    #[test]
    fn a_refusal_the_page_redirects_with_is_a_clear_error() {
        let b = begin(&issuer_fixture(), 4455).unwrap();
        let q = format!(
            "/callback?error=access_denied&error_description=Use%20your%20company%20sign-in&state={}&iss=http%3A%2F%2F127.0.0.1%3A9%2Fparla",
            b.state
        );
        assert_eq!(
            parse_callback(&b, &q).unwrap_err(),
            ProviderError::NotAllowed("Use your company sign-in".into())
        );
    }

    #[test]
    fn token_endpoint_errors_map() {
        let e = |status, body: &str| oauth_error(status, body.as_bytes());
        assert_eq!(
            e(400, r#"{"error":"invalid_grant"}"#),
            ProviderError::SessionExpired
        );
        assert_eq!(
            e(
                400,
                r#"{"error":"access_denied","error_description":"No."}"#
            ),
            ProviderError::NotAllowed("No.".into())
        );
        assert_eq!(e(429, "{}"), ProviderError::RateLimited);
        assert!(matches!(e(503, "x"), ProviderError::Network(m) if m == "HTTP 503"));
        assert!(matches!(
            e(400, r#"{"error":"invalid_client"}"#),
            ProviderError::Other(m) if m == "invalid_client"
        ));
    }

    #[test]
    fn tokens_never_print() {
        let t = Credentials::fixed("secret-access".into()).tokens();
        assert!(!format!("{t:?}").contains("secret-access"));
    }

    #[tokio::test]
    async fn the_browser_client_redeems_its_code_as_a_web_device() {
        use wiremock::matchers::{body_string_contains, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let s = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains("device_kind=web"))
            .and(body_string_contains("client_id=parla-web"))
            .and(body_string_contains("code_verifier="))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({"access_token": "a".repeat(32), "refresh_token": "r".repeat(32)}),
            ))
            .expect(1)
            .mount(&s)
            .await;
        let issuer = Issuer {
            issuer: s.uri(),
            client_id: "parla-web".into(),
            authorization_endpoint: format!("{}/authorize", s.uri()),
            token_endpoint: format!("{}/token", s.uri()),
            revocation_endpoint: None,
        };
        let b = begin_with(&issuer, "http://127.0.0.1:9/app/callback/", WEB_SCOPE).unwrap();
        let t = exchange_as(&crate::http::Client::new(), &b, "code", "Parla Web", "web")
            .await
            .unwrap();
        assert_eq!(t.access.len(), 32);
    }

    #[tokio::test]
    async fn a_refresh_token_is_revoked_with_its_hint_and_only_over_a_secure_endpoint() {
        use wiremock::matchers::{body_string_contains, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let s = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/revoke"))
            .and(body_string_contains("token=refresh-1"))
            .and(body_string_contains("token_type_hint=refresh_token"))
            .and(body_string_contains("client_id=parla-web"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&s)
            .await;
        let http = crate::http::Client::new();
        revoke(
            &http,
            &format!("{}/revoke", s.uri()),
            "parla-web",
            "refresh-1",
        )
        .await
        .unwrap();
        assert!(
            revoke(
                &http,
                "http://chat.example.org/revoke",
                "parla-web",
                "refresh-1"
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn a_fixed_token_cannot_be_renewed() {
        let c = Credentials::fixed("a".into());
        assert_eq!(c.renew("a").await, Ok(false));
        // Someone else already replaced the token that failed.
        assert_eq!(c.renew("older").await, Ok(true));
    }

    #[tokio::test]
    async fn a_renewal_reaches_the_async_sink_and_a_failure_is_flagged() {
        use wiremock::matchers::{body_string_contains, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let s = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains("grant_type=refresh_token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "n".repeat(32), "refresh_token": "m".repeat(32)
            })))
            .mount(&s)
            .await;
        let make = |ok: bool, seen: Arc<Mutex<Vec<Tokens>>>| {
            let sink: AsyncTokenSink = Arc::new(move |t| {
                let seen = seen.clone();
                Box::pin(async move {
                    seen.lock().unwrap().push(t);
                    if ok {
                        Ok(())
                    } else {
                        Err("locked".to_string())
                    }
                })
            });
            Credentials::new(
                Tokens {
                    access: "o".repeat(32),
                    refresh: Some("p".repeat(32)),
                    expires_in: None,
                    device_id: None,
                    user_id: None,
                },
                Some(Refresher {
                    http: crate::http::Client::new(),
                    token_endpoint: format!("{}/token", s.uri()),
                    client_id: "c".into(),
                }),
                None,
            )
            .with_async_sink(Some(sink))
        };
        let seen = Arc::new(Mutex::new(Vec::new()));
        let kept = make(true, seen.clone());
        assert!(kept.renew(&"o".repeat(32)).await.unwrap());
        assert!(!kept.persist_failed());
        let got = seen.lock().unwrap().clone();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].refresh.as_deref(), Some("m".repeat(32).as_str()));

        let lost = make(false, Arc::default());
        assert!(lost.renew(&"o".repeat(32)).await.unwrap());
        assert!(
            lost.persist_failed(),
            "the session goes on, the app is told"
        );
        assert_eq!(lost.access(), "n".repeat(32));
    }
}
