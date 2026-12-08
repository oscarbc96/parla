//! HTTP side: address normalisation, discovery, the authorised request
//! helper and the mapping of protocol errors to [`ProviderError`].

use std::sync::Arc;
use std::time::Duration;

use crate::http::Method;
use domain::ProviderError;
use parla_protocol as p;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::auth::Credentials;
use crate::runtime::Runtime;
use url::Url;

/// Longest `Retry-After` the provider sleeps through by itself; a longer one
/// is returned to the caller as `RateLimited`.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(30);

// ---- errors

/// Maps an error response (section 6.4) to a provider error, plus the
/// server's `Retry-After` for a `429`.
pub fn map_error(
    status: u16,
    retry_after: Option<&str>,
    body: &[u8],
) -> (ProviderError, Option<Duration>) {
    let parsed: Option<p::ErrorBody> = serde_json::from_slice(body).ok();
    let (code, message) = match &parsed {
        Some(b) => (Some(b.error.code.clone()), b.error.message.clone()),
        None => (None, String::new()),
    };
    let message = if message.is_empty() {
        format!("HTTP {status}")
    } else {
        message
    };
    use p::ErrorCode as C;
    let retry = retry_after
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(Duration::from_secs);
    // A member held at the second-factor enrolment step is refused with this
    // policy everywhere but the enrolment pages, which are in the browser.
    let policy = parsed
        .as_ref()
        .and_then(|b| b.error.detail.get("policy"))
        .and_then(|v| v.as_str());
    if status == 403 && policy == Some("require_two_factor") {
        return (
            ProviderError::Localized(i18n::LocalizedText::new(
                "native",
                "error-two-factor-required",
            )),
            retry,
        );
    }
    let error = match (status, &code) {
        (_, Some(C::TokenExpired | C::TokenRevoked | C::Unauthenticated)) => {
            ProviderError::SessionExpired
        }
        // A 401 without the server's token error (a proxy, say) is not the end
        // of the session: it is retried.
        (401, _) => ProviderError::Network(message),
        (403, _) | (_, Some(C::Forbidden | C::NotMember)) => ProviderError::NotAllowed(message),
        (429, _) | (_, Some(C::RateLimited)) => ProviderError::RateLimited,
        (422, _) | (_, Some(C::Unsupported)) => ProviderError::Unsupported,
        (500..=599, _) => ProviderError::Network(message),
        _ => ProviderError::Other(message),
    };
    (error, retry)
}

/// Whether an error body says the access token expired (not revoked).
fn is_expired(body: &[u8]) -> bool {
    serde_json::from_slice::<p::ErrorBody>(body)
        .is_ok_and(|b| b.error.code == p::ErrorCode::TokenExpired)
}

fn net(e: impl std::fmt::Display) -> ProviderError {
    ProviderError::Network(e.to_string())
}

// ---- addresses

fn is_loopback(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']');
    h == "localhost"
        || h.parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// The address a user typed, as an origin plus optional path prefix without a
/// trailing slash (section 3). `http` is accepted for loopback only.
pub fn normalise_address(address: &str) -> Result<String, ProviderError> {
    let a = address.trim().trim_end_matches('/');
    if a.is_empty() {
        return Err(ProviderError::Other("empty server address".into()));
    }
    let with_scheme = if a.contains("://") {
        a.to_owned()
    } else {
        let probe = Url::parse(&format!("http://{a}"))
            .map_err(|e| ProviderError::Other(format!("bad server address: {e}")))?;
        let scheme = if is_loopback(probe.host_str().unwrap_or("")) {
            "http"
        } else {
            "https"
        };
        format!("{scheme}://{a}")
    };
    let url = Url::parse(&with_scheme)
        .map_err(|e| ProviderError::Other(format!("bad server address: {e}")))?;
    let host = url.host_str().unwrap_or("");
    match url.scheme() {
        "https" => {}
        "http" if is_loopback(host) => {}
        "http" => {
            return Err(ProviderError::Other(
                "http is only accepted for loopback addresses".into(),
            ));
        }
        other => return Err(ProviderError::Other(format!("unsupported scheme {other}"))),
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

/// `GET {address}/.well-known/parla`, checked for a protocol version this
/// client speaks.
pub async fn discover(
    http: &crate::http::Client,
    address: &str,
) -> Result<p::Discovery, ProviderError> {
    let base = normalise_address(address)?;
    let resp = http
        .get(format!("{base}{}", p::paths::DISCOVERY))
        .header("accept", "application/json")
        .send()
        .await
        .map_err(net)?;
    if !resp.status().is_success() {
        return Err(ProviderError::Other(
            "this address does not serve a Parla server".into(),
        ));
    }
    let d: p::Discovery = resp
        .json()
        .await
        .map_err(|e| ProviderError::Other(format!("unreadable discovery document: {e}")))?;
    check_version(&d)?;
    Ok(d)
}

pub fn check_version(d: &p::Discovery) -> Result<(), ProviderError> {
    d.best_version(&[p::PROTOCOL_VERSION])
        .map(|_| ())
        .ok_or_else(|| {
            ProviderError::Other("this server needs a different version of Parla".into())
        })
}

/// The socket base (`ws` or `wss`) for a discovery `events_url`.
pub fn events_base(events_url: &str) -> String {
    let u = events_url.trim_end_matches('/');
    if let Some(r) = u.strip_prefix("http://") {
        format!("ws://{r}")
    } else if let Some(r) = u.strip_prefix("https://") {
        format!("wss://{r}")
    } else {
        u.to_owned()
    }
}

/// The host (lower case) and port (the scheme's default when none is written)
/// of a URL, as `host:port`.
fn host_of(url: &str) -> Option<String> {
    let u = Url::parse(url).ok()?;
    let h = u.host_str()?;
    let h = h
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    // `ws` and `wss` share the ports of `http` and `https`.
    let port = u.port_or_known_default()?;
    Some(format!("{h}:{port}"))
}

/// The scheme rule for a socket address: `wss`, or `ws` on a loopback host.
fn secure_socket(base: &str) -> bool {
    Url::parse(base).is_ok_and(|u| match u.scheme() {
        "wss" => true,
        "ws" => is_loopback(u.host_str().unwrap_or("")),
        _ => false,
    })
}

/// The socket base of the first discovery: it must be secure (loopback
/// excepted). Its host is then the one later discoveries may name too.
pub fn checked_first_events_base(events_url: &str) -> Result<String, ProviderError> {
    let base = events_base(events_url);
    if secure_socket(&base) {
        Ok(base)
    } else {
        Err(ProviderError::Other(
            "the server names an insecure address for live updates".into(),
        ))
    }
}

/// The socket base of a later discovery: secure, and on the host of the
/// server address (host and port) or on `known_host` (the `host:port` the
/// first discovery named),
/// so a changed document cannot send the bearer token elsewhere.
pub fn checked_events_base(
    events_url: &str,
    address: &str,
    known_host: Option<&str>,
) -> Result<String, ProviderError> {
    let base = checked_first_events_base(events_url)?;
    let host = host_of(&base).unwrap_or_default();
    let own = host_of(address).unwrap_or_default();
    if (!host.is_empty() && host == own)
        || known_host.is_some_and(|k| k.eq_ignore_ascii_case(&host))
    {
        Ok(base)
    } else {
        Err(ProviderError::Other(
            "the server moved live updates to another host or port".into(),
        ))
    }
}

/// The `host:port` of a socket base, for [`checked_events_base`].
pub fn socket_host(base: &str) -> Option<String> {
    host_of(base)
}

// ---- requests

/// An authorised client for one workspace.
#[derive(Clone)]
pub struct Api {
    http: crate::http::Client,
    api_url: String,
    creds: Arc<Credentials>,
    pub workspace: String,
    /// Where a rate-limit wait sleeps.
    rt: Arc<dyn Runtime>,
}

impl Api {
    /// An API client that waits on tokio's timer (the desktop runtime).
    #[cfg(feature = "desktop")]
    pub fn new(
        http: crate::http::Client,
        api_url: &str,
        creds: Arc<Credentials>,
        workspace: String,
    ) -> Api {
        Api::with_runtime(
            http,
            api_url,
            creds,
            workspace,
            Arc::new(crate::desktop::CurrentRuntime),
        )
    }

    pub fn with_runtime(
        http: crate::http::Client,
        api_url: &str,
        creds: Arc<Credentials>,
        workspace: String,
        rt: Arc<dyn Runtime>,
    ) -> Api {
        Api {
            http,
            api_url: api_url.trim_end_matches('/').to_owned(),
            creds,
            workspace,
            rt,
        }
    }

    /// Sends `path` (starting `/v1`, query included) with the bearer token.
    /// A `429` with a short `Retry-After` is waited out once.
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<crate::http::Response, ProviderError> {
        self.send_status(method, path, body)
            .await
            .map_err(|(e, _)| e)
    }

    /// As [`send`](Api::send), with the HTTP status of a refusal (none for a
    /// network failure), for the routes whose refusals mean different things.
    async fn send_status(
        &self,
        method: Method,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<crate::http::Response, (ProviderError, Option<u16>)> {
        self.send_full(method, path, body)
            .await
            .map_err(|(e, status, _)| (e, status))
    }

    /// As [`send_status`](Api::send_status), with the refusal's body too (empty for a
    /// network failure), for the routes whose error `detail` carries state (a `409`'s epoch).
    async fn send_full(
        &self,
        method: Method,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<crate::http::Response, (ProviderError, Option<u16>, Vec<u8>)> {
        self.send_limited(method, path, body, None).await
    }

    /// As [`send_full`](Api::send_full), telling the transport the most of the
    /// answer's body the caller will read (see `RequestBuilder::max_body`).
    async fn send_limited(
        &self,
        method: Method,
        path: &str,
        body: Option<&serde_json::Value>,
        max_body: Option<u64>,
    ) -> Result<crate::http::Response, (ProviderError, Option<u16>, Vec<u8>)> {
        let net = |e| (net(e), None, Vec::new());
        let mut retried = false;
        let mut renewed = false;
        if self.creds.access().is_empty() {
            // No access token yet (a reloaded browser tab keeps only the
            // refresh token, and the server answers an empty bearer with
            // `unauthenticated`): renew before the first call.
            renewed = true;
            self.creds
                .renew("")
                .await
                .map_err(|e| (e, None, Vec::new()))?;
        }
        loop {
            let used = self.creds.access();
            let mut r = self
                .http
                .request(method.clone(), format!("{}{path}", self.api_url))
                .bearer_auth(&used);
            if let Some(b) = body {
                r = r.json(b);
            }
            if let Some(max) = max_body {
                r = r.max_body(max);
            }
            let resp = r.send().await.map_err(net)?;
            let status = resp.status();
            if status.is_success() {
                return Ok(resp);
            }
            let retry_after = resp.header("retry-after");
            let bytes = resp.bytes().await.map_err(net)?;
            let (err, retry) = map_error(status.as_u16(), retry_after.as_deref(), &bytes);
            if status.as_u16() == 401 && !renewed && is_expired(&bytes) {
                // The access token ran out: renew it once and send again.
                renewed = true;
                if self
                    .creds
                    .renew(&used)
                    .await
                    .map_err(|e| (e, None, Vec::new()))?
                {
                    continue;
                }
            }
            match (&err, retry) {
                (ProviderError::RateLimited, Some(wait)) if !retried && wait <= MAX_RETRY_AFTER => {
                    retried = true;
                    self.rt.sleep(wait).await;
                }
                _ => return Err((err, Some(status.as_u16()), bytes)),
            }
        }
    }

    /// Sends `path` with an optional JSON body; a refusal keeps its HTTP
    /// status (none for a network failure), for routes where `409` or
    /// `410` mean something.
    pub async fn send_json(
        &self,
        method: Method,
        path: &str,
        b: Option<&impl Serialize>,
    ) -> Result<crate::http::Response, (ProviderError, Option<u16>)> {
        let body = match b {
            Some(b) => Some(Self::body(b).map_err(|e| (e, None))?),
            None => None,
        };
        self.send_status(method, path, body.as_ref()).await
    }

    /// Sends `path` and tells the HTTP status and body of the answer, success or refusal
    /// (status 0 and an empty body for a network failure or a request that could not be
    /// made): for the routes whose answers the caller maps itself. A `401` for an expired
    /// token is renewed and sent again first, as everywhere.
    pub async fn send_raw(
        &self,
        method: Method,
        path: &str,
        b: Option<&impl Serialize>,
    ) -> (u16, Vec<u8>) {
        let body = match b {
            Some(b) => match Self::body(b) {
                Ok(v) => Some(v),
                Err(_) => return (0, Vec::new()),
            },
            None => None,
        };
        match self.send_full(method, path, body.as_ref()).await {
            Ok(resp) => {
                let status = resp.status().as_u16();
                (status, resp.bytes().await.unwrap_or_default())
            }
            Err((_, status, body)) => (status.unwrap_or(0), body),
        }
    }

    fn body<T: Serialize>(b: &T) -> Result<serde_json::Value, ProviderError> {
        serde_json::to_value(b).map_err(|e| ProviderError::Other(e.to_string()))
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, ProviderError> {
        decode(self.send(Method::GET, path, None).await?).await
    }

    pub async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        b: &impl Serialize,
    ) -> Result<T, ProviderError> {
        let b = Self::body(b)?;
        decode(self.send(Method::POST, path, Some(&b)).await?).await
    }

    pub async fn post_empty(&self, path: &str, b: &impl Serialize) -> Result<(), ProviderError> {
        let b = Self::body(b)?;
        self.send(Method::POST, path, Some(&b)).await.map(|_| ())
    }

    pub async fn patch<T: DeserializeOwned>(
        &self,
        path: &str,
        b: &impl Serialize,
    ) -> Result<T, ProviderError> {
        let b = Self::body(b)?;
        decode(self.send(Method::PATCH, path, Some(&b)).await?).await
    }

    pub async fn delete(&self, path: &str) -> Result<(), ProviderError> {
        self.send(Method::DELETE, path, None).await.map(|_| ())
    }

    /// `PUT` without a body (reactions, pins).
    pub async fn put_empty(&self, path: &str) -> Result<(), ProviderError> {
        self.send(Method::PUT, path, None).await.map(|_| ())
    }

    /// `PUT` with a JSON body and an answer body.
    pub async fn put<T: DeserializeOwned>(
        &self,
        path: &str,
        b: &impl Serialize,
    ) -> Result<T, ProviderError> {
        let b = Self::body(b)?;
        decode(self.send(Method::PUT, path, Some(&b)).await?).await
    }

    /// `PUT` with a JSON body and no answer body.
    pub async fn put_json(&self, path: &str, b: &impl Serialize) -> Result<(), ProviderError> {
        let b = Self::body(b)?;
        self.send(Method::PUT, path, Some(&b)).await.map(|_| ())
    }

    /// `PUT` with a JSON body and no answer body; `Ok(true)` when the server
    /// refused it as a conflict (`409`), which the caller shows as its own
    /// reason.
    pub async fn put_json_or_conflict(
        &self,
        path: &str,
        b: &impl Serialize,
    ) -> Result<bool, ProviderError> {
        let b = Self::body(b)?;
        match self.send_status(Method::PUT, path, Some(&b)).await {
            Ok(_) => Ok(false),
            Err((_, Some(409))) => Ok(true),
            Err((e, _)) => Err(e),
        }
    }

    /// The path of `url` when it belongs to this server (the token is only
    /// ever sent there).
    fn own_path(&self, url: &str) -> Option<String> {
        let rest = url.strip_prefix(self.api_url.as_str())?;
        (rest.starts_with('/') && !rest.starts_with("//")).then(|| rest.to_owned())
    }

    /// `GET` of a file URL of this server. Any other host is refused: the
    /// bearer token never leaves the server it belongs to.
    /// `max_body` is what the caller will read of the body, for a transport
    /// that buffers it.
    pub async fn get_own(
        &self,
        url: &str,
        max_body: Option<u64>,
    ) -> Result<crate::http::Response, ProviderError> {
        let path = self
            .own_path(url)
            .ok_or_else(|| ProviderError::NotAllowed("the address is not on this server".into()))?;
        self.send_limited(Method::GET, &path, None, max_body)
            .await
            .map_err(|(e, _, _)| e)
    }

    /// Sends the bytes of an upload to the target of a ticket. The token is
    /// added only when the target is this server.
    pub async fn put_target(
        &self,
        t: &p::UploadTarget,
        body: impl Into<crate::http::Body>,
    ) -> Result<(), ProviderError> {
        let method = Method::from_bytes(t.method.as_bytes())
            .map_err(|_| ProviderError::Other("bad upload method".into()))?;
        let mut r = self.http.request(method, &t.url);
        if self.own_path(&t.url).is_some() {
            r = r.bearer_auth(self.creds.access());
        }
        for (k, v) in &t.headers {
            r = r.header(k, v);
        }
        let resp = r.body(body).send().await.map_err(net)?;
        let status = resp.status();
        if status.is_success() {
            return Ok(());
        }
        let bytes = resp.bytes().await.map_err(net)?;
        Err(map_error(status.as_u16(), None, &bytes).0)
    }
}

pub(crate) async fn decode<T: DeserializeOwned>(
    r: crate::http::Response,
) -> Result<T, ProviderError> {
    r.json()
        .await
        .map_err(|e| ProviderError::Other(format!("unreadable response: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn err(
        status: u16,
        ra: Option<&str>,
        body: serde_json::Value,
    ) -> (ProviderError, Option<Duration>) {
        map_error(status, ra, body.to_string().as_bytes())
    }
    fn body(code: &str, msg: &str) -> serde_json::Value {
        json!({"error": {"code": code, "message": msg}})
    }

    #[test]
    fn error_codes_map() {
        assert_eq!(
            err(401, None, body("token_expired", "x")).0,
            ProviderError::SessionExpired
        );
        assert_eq!(
            err(401, None, body("token_revoked", "x")).0,
            ProviderError::SessionExpired
        );
        // A 401 that is not the server's own token error (a proxy, say) is not
        // the end of the session.
        assert!(matches!(
            err(401, None, json!(null)).0,
            ProviderError::Network(_)
        ));
        assert!(matches!(
            err(401, None, body("not_a_code", "x")).0,
            ProviderError::Network(_)
        ));
        assert_eq!(
            err(
                403,
                None,
                body("not_member", "You are not in this conversation.")
            )
            .0,
            ProviderError::NotAllowed("You are not in this conversation.".into())
        );
        assert!(
            matches!(err(403, None, body("forbidden", "no")).0, ProviderError::NotAllowed(m) if m == "no")
        );
        assert_eq!(
            err(422, None, body("unsupported", "x")).0,
            ProviderError::Unsupported
        );
        assert!(
            matches!(err(404, None, body("not_found", "gone")).0, ProviderError::Other(m) if m == "gone")
        );
        assert!(matches!(
            err(409, None, body("conflict", "c")).0,
            ProviderError::Other(_)
        ));
        assert!(matches!(
            err(503, None, body("unavailable", "later")).0,
            ProviderError::Network(_)
        ));
        assert!(
            matches!(err(500, None, json!("not json")).0, ProviderError::Network(m) if m == "HTTP 500")
        );
    }

    #[test]
    fn a_member_held_at_enrolment_gets_a_localized_error() {
        let held = json!({"error": {"code": "forbidden", "message": "Set up two-factor",
            "detail": {"policy": "require_two_factor"}}});
        assert!(matches!(
            err(403, None, held).0,
            ProviderError::Localized(t) if &*t.id == "error-two-factor-required"
        ));
        // Any other policy refusal stays a plain refusal.
        let other = json!({"error": {"code": "forbidden", "message": "no",
            "detail": {"policy": "post"}}});
        assert!(matches!(
            err(403, None, other).0,
            ProviderError::NotAllowed(_)
        ));
    }

    #[test]
    fn only_an_expired_token_is_worth_a_refresh() {
        assert!(is_expired(
            body("token_expired", "x").to_string().as_bytes()
        ));
        assert!(!is_expired(
            body("token_revoked", "x").to_string().as_bytes()
        ));
        assert!(!is_expired(b"not json"));
    }

    #[test]
    fn rate_limit_honours_retry_after() {
        let (e, wait) = err(429, Some("7"), body("rate_limited", "slow"));
        assert_eq!(e, ProviderError::RateLimited);
        assert_eq!(wait, Some(Duration::from_secs(7)));
        assert_eq!(err(429, Some("soon"), body("rate_limited", "")).1, None);
        assert_eq!(err(429, None, json!(null)).1, None);
    }

    #[test]
    fn addresses_normalise() {
        assert_eq!(
            normalise_address("chat.example.org").unwrap(),
            "https://chat.example.org"
        );
        assert_eq!(
            normalise_address(" https://x.org/parla/ ").unwrap(),
            "https://x.org/parla"
        );
        assert_eq!(
            normalise_address("127.0.0.1:8085").unwrap(),
            "http://127.0.0.1:8085"
        );
        assert_eq!(
            normalise_address("localhost:3000/p").unwrap(),
            "http://localhost:3000/p"
        );
        assert_eq!(
            normalise_address("http://[::1]:9").unwrap(),
            "http://[::1]:9"
        );
        assert!(normalise_address("http://chat.example.org").is_err());
        assert!(normalise_address("ftp://x").is_err());
        assert!(normalise_address("").is_err());
    }

    #[test]
    fn version_is_validated() {
        let mut d: p::Discovery = serde_json::from_value(json!({
            "protocol": {"versions": [1], "preferred": 1},
            "server": {"name": "s", "version": "0"},
            "organisation": {"id": "o", "name": "O"},
            "api_url": "http://h", "events_url": "ws://h",
            "auth": {"issuer": "http://h", "client_id": "c"}
        }))
        .unwrap();
        assert!(check_version(&d).is_ok());
        d.protocol.versions = vec![2, 3];
        assert!(check_version(&d).is_err());
    }

    #[test]
    fn socket_base() {
        assert_eq!(events_base("ws://h/api/"), "ws://h/api");
        assert_eq!(events_base("https://h"), "wss://h");
        assert_eq!(events_base("http://h:1/p"), "ws://h:1/p");
    }

    #[test]
    fn a_socket_address_must_be_secure_and_on_a_known_host() {
        let ok = |url: &str, addr: &str, known: Option<&str>| {
            checked_events_base(url, addr, known).is_ok()
        };
        // Same host as the server, secure scheme.
        assert!(ok(
            "wss://chat.example.test/ev",
            "https://chat.example.test",
            None
        ));
        assert!(ok(
            "https://chat.example.test/ev",
            "https://chat.example.test",
            None
        ));
        // A plain socket to a remote host carries the bearer in clear.
        assert!(!ok(
            "ws://chat.example.test/ev",
            "https://chat.example.test",
            None
        ));
        assert!(!ok(
            "http://chat.example.test/ev",
            "https://chat.example.test",
            None
        ));
        // Loopback may stay plain.
        assert!(ok("ws://127.0.0.1:9/ev", "http://127.0.0.1:9", None));
        // Another host is refused unless the first discovery named it.
        assert!(!ok(
            "wss://other.example.test/ev",
            "https://chat.example.test",
            None
        ));
        assert!(ok(
            "wss://other.example.test/ev",
            "https://chat.example.test",
            Some("other.example.test:443")
        ));
        assert!(!ok(
            "wss://evil.example.test/ev",
            "https://chat.example.test",
            Some("other.example.test:443")
        ));
        assert!(!ok(
            "ftp://chat.example.test/ev",
            "https://chat.example.test",
            None
        ));
    }

    #[test]
    fn only_real_loopback_addresses_may_stay_plain() {
        assert!(normalise_address("http://127.0.0.1:8080").is_ok());
        assert!(normalise_address("http://127.1.2.3").is_ok());
        assert!(normalise_address("http://localhost:8080").is_ok());
        assert!(normalise_address("http://[::1]:8080").is_ok());
        // A name that merely starts like an address is not loopback.
        assert!(normalise_address("http://127.evil.example").is_err());
        assert!(normalise_address("http://localhost.evil.example").is_err());
        assert!(normalise_address("http://127.0.0.1.evil.example").is_err());
        // Without a scheme such a name gets https, never http.
        assert_eq!(
            normalise_address("127.evil.example").unwrap(),
            "https://127.evil.example"
        );
        assert!(!ok_events(
            "ws://127.evil.example/ev",
            "http://127.evil.example"
        ));
        assert!(ok_events("ws://127.0.0.1:9/ev", "http://127.0.0.1:9"));
    }

    fn ok_events(url: &str, addr: &str) -> bool {
        checked_events_base(url, addr, None).is_ok()
    }

    #[test]
    fn a_later_socket_address_keeps_host_and_port() {
        let known = socket_host("wss://chat.example.test:8443/ev");
        let ok = |url: &str, known: Option<&str>| {
            checked_events_base(url, "https://chat.example.test:8443", known).is_ok()
        };
        assert!(ok("wss://chat.example.test:8443/ev", None));
        // The same host on another port is another service.
        assert!(!ok("wss://chat.example.test:9443/ev", None));
        assert!(!ok("wss://chat.example.test/ev", None));
        assert!(!ok("wss://chat.example.test:9443/ev", known.as_deref()));
        assert!(ok("wss://chat.example.test:8443/ev", known.as_deref()));
        // Default ports compare by their value.
        assert!(
            checked_events_base(
                "wss://chat.example.test:443/ev",
                "https://chat.example.test",
                None
            )
            .is_ok()
        );
    }

    #[test]
    fn the_first_discovery_needs_a_secure_socket_too() {
        assert!(checked_first_events_base("wss://h.example.test/e").is_ok());
        assert!(checked_first_events_base("ws://h.example.test/e").is_err());
        assert!(checked_first_events_base("ws://localhost:3/e").is_ok());
    }
}
