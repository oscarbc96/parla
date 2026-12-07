//! The browser client the server serves: `<public_url>/app/` is the page,
//! `<public_url>/app/callback/` the same page (the OAuth redirect lands there
//! and the client finishes the sign-in), and `<public_url>/app/assets/<name>`
//! its content-hashed files (web client design 5.5).
//!
//! The bundle is embedded with the cargo feature `web-client` (from
//! `apps/web/dist`, or `PARLA_WEB_DIST`; a build without a real
//! `index.html` embeds nothing, and the build warns); an embedder or a test
//! may hand its own to [`crate::Config::web_client`]. Without one the server
//! serves no client: no `web_url`, no `web` in discovery, and these addresses
//! answer `404`.
//!
//! A bundle that also carries the call module (`call/index.html`,
//! `call/assets/*`, `call/root/*`, built by `mise run web:build`) serves the
//! guest join page from it: `<public_url>/call/<code>` and its files, through
//! [`crate::guest_page`] (same policy, same routes). The call page never loads
//! the app module. Without those files the guest page of `guest-page` serves.
//!
//! The page loads only its own scripts, styles and WebAssembly and talks only
//! to this server (the API and its event socket): the policy names nothing
//! else, there is no inline script, and nothing may frame it.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use bytes::Bytes;

use crate::guest_page::GuestPage;
use crate::http::extract::{OrgOnly, P};
use crate::state::AppState;
use crate::web_client_names::{content_type, plain_name};

struct Asset {
    body: Bytes,
    content_type: &'static str,
    etag: HeaderValue,
}

/// A built client: `index.html`, `assets/<name>`, optionally `version.txt`
/// (reported in discovery, never served) and the call module under `call/`
/// (`index.html`, `assets/<name>`, `root/<name>`).
pub struct WebClient {
    index: Bytes,
    assets: HashMap<String, Asset>,
    call: Option<Arc<GuestPage>>,
    version: Option<String>,
}

impl std::fmt::Debug for WebClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebClient")
            .field("assets", &self.assets.len())
            .field("call", &self.call.is_some())
            .field("version", &self.version)
            .finish()
    }
}

impl WebClient {
    /// A client from its files, named as in `apps/web/dist`.
    pub fn from_files(
        files: impl IntoIterator<Item = (String, impl Into<Bytes>)>,
    ) -> Result<Self, String> {
        let (mut index, mut version, mut assets) = (None, None, HashMap::new());
        let mut call: Vec<(String, Bytes)> = vec![];
        for (name, body) in files {
            let body = body.into();
            if name == "index.html" {
                index = Some(body);
            } else if name == "version.txt" {
                let v = String::from_utf8_lossy(&body).trim().to_owned();
                version = (!v.is_empty() && v.len() <= 64).then_some(v);
            } else if let Some(n) = name.strip_prefix("call/") {
                call.push((n.to_owned(), body));
            } else if let Some(n) = name.strip_prefix("assets/").filter(|n| plain_name(n)) {
                let content_type =
                    content_type(n).ok_or_else(|| format!("{name}: unknown file type"))?;
                let hash = crate::auth::tokens::hex(&<sha2::Sha256 as sha2::Digest>::digest(&body));
                let etag =
                    HeaderValue::from_str(&format!("\"{}\"", &hash[..32])).expect("hex is ascii");
                assets.insert(
                    n.to_owned(),
                    Asset {
                        body,
                        content_type,
                        etag,
                    },
                );
            } else {
                return Err(format!("{name}: not a file of the web client"));
            }
        }
        let call = if call.is_empty() {
            None
        } else {
            Some(Arc::new(
                GuestPage::from_files(call).map_err(|e| format!("call/{e}"))?,
            ))
        };
        Ok(Self {
            index: index.ok_or("index.html is missing")?,
            assets,
            call,
            version,
        })
    }

    /// The bundle built into this binary (feature `web-client`).
    #[cfg(feature = "web-client")]
    pub fn embedded() -> Option<Arc<Self>> {
        static CLIENT: std::sync::OnceLock<Arc<WebClient>> = std::sync::OnceLock::new();
        mod files {
            include!(concat!(env!("OUT_DIR"), "/web_client_files.rs"));
        }
        if files::FILES.is_empty() {
            return None;
        }
        Some(
            CLIENT
                .get_or_init(|| {
                    let files = files::FILES
                        .iter()
                        .map(|(n, b)| ((*n).to_owned(), Bytes::from_static(b)));
                    Arc::new(WebClient::from_files(files).expect("the embedded client is valid"))
                })
                .clone(),
        )
    }

    /// Without the feature there is no client.
    #[cfg(not(feature = "web-client"))]
    pub fn embedded() -> Option<Arc<Self>> {
        None
    }

    /// The page for the server at `public_url` (no trailing slash, any path
    /// prefix included): `@BASE@` becomes the public address of the app
    /// (`<public_url>/app/`), so the page, its assets and the sign-in redirect
    /// are named the way the browser reaches them, behind a proxy too.
    fn index_for(&self, public_url: &str) -> Bytes {
        let escape = |s: &str| {
            s.replace('&', "&amp;")
                .replace('"', "&quot;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        };
        let base = format!("{public_url}/app/");
        // The assets are the page's own: a path, so the page loads under any
        // host name the browser reaches the server by (the CSP is 'self').
        let path = base
            .split_once("://")
            .and_then(|(_, rest)| rest.find('/').map(|i| &rest[i..]))
            .unwrap_or("/app/");
        let page = String::from_utf8_lossy(&self.index)
            .replace("@BASE@", &escape(&base))
            .replace("@PATH@", &escape(path));
        Bytes::from(page)
    }

    /// The call module of the bundle, when it carries one: what serves the
    /// guest join page.
    pub fn call_page(&self) -> Option<&Arc<GuestPage>> {
        self.call.as_ref()
    }

    /// The bundle's version, when it states one.
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }
}

/// The client, when this server serves one.
pub fn available(st: &AppState) -> Option<&Arc<WebClient>> {
    st.config.web_client.as_ref()
}

/// The policy of the page and of its scripts: scripts and styles from this
/// site only, WebAssembly allowed, connections to this site and its event
/// socket (`'self'` does not cover `ws:` everywhere), the media relay's
/// WebTransport address when it is on another origin (a call, which the lazy
/// call module at `<prefix>/call/assets/` makes from the page), nothing that
/// frames or submits. Streams are attached with `srcObject`, which no source
/// list covers. No inline script,
/// no `eval`, no `blob:` script.
fn csp(st: &AppState, org: &str) -> String {
    let public = st.public_url(org);
    let origin = crate::features::origin_of(&public).unwrap_or_default();
    let ws = origin
        .replacen("https://", "wss://", 1)
        .replacen("http://", "ws://", 1);
    let mut connect = format!("'self' {ws}");
    if let Some(wt) = st
        .features
        .relay()
        .and_then(|r| r.webtransport_base(&public))
        .and_then(|b| https_origin(&b))
    {
        connect.push_str(&format!(" {wt}/v1/media/"));
    }
    format!(
        "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; \
         style-src 'self'; img-src 'self' blob: data:; font-src 'self'; \
         media-src 'self' blob:; manifest-src 'self'; connect-src {connect}; \
         frame-ancestors 'none'; form-action 'none'; base-uri 'none'"
    )
}

/// The origin (scheme, host, port) of an operator-set https address, for a
/// policy source: nothing else of the value reaches the header. `None` when it
/// is not an https URL with a plain host name or IPv4 address.
pub(crate) fn https_origin(addr: &str) -> Option<String> {
    let u = url::Url::parse(addr.trim()).ok()?;
    if u.scheme() != "https" {
        return None;
    }
    let host = match u.host()? {
        url::Host::Domain(d)
            if !d.is_empty()
                && d.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.')) =>
        {
            d.to_owned()
        }
        url::Host::Domain(_) => return None,
        url::Host::Ipv4(a) => a.to_string(),
        // A bracketed address is not a valid CSP host source.
        url::Host::Ipv6(_) => return None,
    };
    Some(match u.port() {
        Some(p) => format!("https://{host}:{p}"),
        None => format!("https://{host}"),
    })
}

fn common(h: &mut HeaderMap, csp: &str) {
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_str(csp)
            .unwrap_or_else(|_| HeaderValue::from_static("default-src 'none'")),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    // Never the account pages' value: what the page opens gets a browsing
    // context group of its own.
    h.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("same-origin"),
    );
}

fn not_found(csp: &str) -> Response {
    let mut r = StatusCode::NOT_FOUND.into_response();
    let h = r.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    common(h, csp);
    r
}

/// `GET /app/` and `GET /app/callback/`: the page. The callback is the same
/// document; the client reads the query and finishes the sign-in.
async fn page(State(st): State<Arc<AppState>>, OrgOnly(org): OrgOnly) -> Response {
    let Some(c) = available(&st) else {
        return not_found(&csp(&st, &org.org_id));
    };
    let mut r = (StatusCode::OK, c.index_for(&st.public_url(&org.org_id))).into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    common(h, &csp(&st, &org.org_id));
    r
}

/// `GET /app`: the page has a trailing slash.
async fn slash(State(st): State<Arc<AppState>>, OrgOnly(org): OrgOnly) -> Response {
    let mut r = Redirect::permanent("app/").into_response();
    common(r.headers_mut(), &csp(&st, &org.org_id));
    r
}

/// `GET /app/assets/{file}`: names carry a content hash, so they never change.
async fn hashed(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    P(file): P<String>,
    req: HeaderMap,
) -> Response {
    let Some(a) = available(&st).and_then(|c| c.assets.get(&file)) else {
        return not_found(&csp(&st, &org.org_id));
    };
    let fresh = req
        .get(header::IF_NONE_MATCH)
        .is_some_and(|v| v.as_bytes() == a.etag.as_bytes());
    let mut r = if fresh {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        (StatusCode::OK, a.body.clone()).into_response()
    };
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(a.content_type),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    h.insert(header::ETAG, a.etag.clone());
    common(h, &csp(&st, &org.org_id));
    r
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/app", get(slash))
        .route("/app/", get(page))
        .route("/app/callback/", get(page))
        .route("/app/assets/{file}", get(hashed))
}

#[cfg(test)]
mod tests {
    use super::https_origin;

    #[test]
    fn a_policy_origin_is_https_with_a_name_or_ipv4_host() {
        assert_eq!(
            https_origin("https://media.example.com:4433/v1/x").as_deref(),
            Some("https://media.example.com:4433")
        );
        assert_eq!(
            https_origin("https://203.0.113.7/").as_deref(),
            Some("https://203.0.113.7")
        );
        assert_eq!(https_origin("http://media.example.com/"), None);
        assert_eq!(https_origin("https://[2001:db8::1]:4433/"), None);
    }
}
