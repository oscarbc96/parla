//! The call guest join page (S 8.6.7, 8.6.10): `<public_url>/call/<code>`
//! serves the browser bundle built by `mise run server:guest-page`
//! (`apps/server/guest-page`), its hashed assets under `/call/assets/`, and the
//! two files the upstream library fetches from fixed root paths.
//!
//! The page of the browser bundle's call module (`web_client`, `call/`) is
//! served when there is one; this standalone build is the fallback.
//!
//! The bundle is embedded with the cargo feature `guest-page`; an embedder
//! (or a test) may hand its own to [`crate::Config::guest_page`]. Without a
//! page, guest links are off: no `call_guests` capability, `422 unsupported`
//! on the guest routes, and this address says the page is unavailable.
//!
//! The page talks to nothing but the guest routes, the media relay and its
//! own assets: its Content-Security-Policy names those paths and not the
//! origin, it carries no inline script, sets no cookie and sends none (its
//! requests omit credentials), so the account cookie of the sign-in pages,
//! which is `HttpOnly` and on the same path, is out of its reach.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use bytes::Bytes;

use crate::http::extract::{OrgOnly, P};
use crate::state::AppState;

/// The files the upstream library fetches from the root of the site
/// (`videocall-client` 6.0.0, `encode/microphone_encoder.rs`).
pub const ROOT_FILES: [&str; 2] = ["mic_encoder_worklet.js", "mic_encoder_bg.wasm"];
/// Length of a guest link code: 128 bits in base64url without padding.
const CODE_LEN: usize = 22;
const UNAVAILABLE: &str = "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>Guest links</title><p>Guest links are not available on this server.</p></html>";

struct Asset {
    body: Bytes,
    content_type: &'static str,
    etag: HeaderValue,
}

/// A built join page: `index.html`, `assets/<name>` and `root/<name>`.
pub struct GuestPage {
    index: Bytes,
    assets: HashMap<String, Asset>,
    root: HashMap<String, Asset>,
}

impl std::fmt::Debug for GuestPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GuestPage")
            .field("assets", &self.assets.len())
            .field("root", &self.root.len())
            .finish()
    }
}

fn content_type(name: &str) -> Option<&'static str> {
    Some(match name.rsplit_once('.')?.1 {
        "js" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "css" => "text/css; charset=utf-8",
        _ => return None,
    })
}

fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn asset(name: &str, body: Bytes) -> Result<Asset, String> {
    let content_type = content_type(name).ok_or_else(|| format!("{name}: unknown file type"))?;
    let hash = crate::auth::tokens::hex(&<sha2::Sha256 as sha2::Digest>::digest(&body));
    Ok(Asset {
        etag: HeaderValue::from_str(&format!("\"{}\"", &hash[..32])).expect("hex is ascii"),
        body,
        content_type,
    })
}

impl GuestPage {
    /// A page from its files, named as in `apps/server/guest-page/dist`.
    pub fn from_files(
        files: impl IntoIterator<Item = (String, impl Into<Bytes>)>,
    ) -> Result<Self, String> {
        let mut index = None;
        let (mut assets, mut root) = (HashMap::new(), HashMap::new());
        for (name, body) in files {
            let body = body.into();
            if name == "index.html" {
                index = Some(body);
            } else if let Some(n) = name.strip_prefix("assets/").filter(|n| plain_name(n)) {
                assets.insert(n.to_owned(), asset(n, body)?);
            } else if let Some(n) = name
                .strip_prefix("root/")
                .filter(|n| ROOT_FILES.contains(n))
            {
                root.insert(n.to_owned(), asset(n, body)?);
            } else {
                return Err(format!("{name}: not a file of the guest page"));
            }
        }
        Ok(Self {
            index: index.ok_or("index.html is missing")?,
            assets,
            root,
        })
    }

    /// The bundle built into this binary (feature `guest-page`).
    #[cfg(feature = "guest-page")]
    pub fn embedded() -> Option<Arc<Self>> {
        static PAGE: std::sync::OnceLock<Arc<GuestPage>> = std::sync::OnceLock::new();
        mod files {
            include!(concat!(env!("OUT_DIR"), "/guest_page_files.rs"));
        }
        Some(
            PAGE.get_or_init(|| {
                let files = files::FILES
                    .iter()
                    .map(|(n, b)| ((*n).to_owned(), Bytes::from_static(b)));
                Arc::new(GuestPage::from_files(files).expect("the embedded guest page is valid"))
            })
            .clone(),
        )
    }

    /// Without the feature there is no page.
    #[cfg(not(feature = "guest-page"))]
    pub fn embedded() -> Option<Arc<Self>> {
        None
    }
}

/// The page, when guest links can work on this server: the built-in relay
/// carries the media and a page is there to join with. The call module of the
/// served browser bundle comes first; the standalone page is the fallback for
/// a bundle without one.
pub fn available(st: &AppState) -> Option<&Arc<GuestPage>> {
    st.features.relay()?;
    st.config
        .web_client
        .as_ref()
        .and_then(|c| c.call_page())
        .or(st.config.guest_page.as_ref())
}

fn code_shape(code: &str) -> bool {
    code.len() == CODE_LEN
        && code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The policy of the page and of its scripts (workers take theirs from
/// their own response): scripts and styles from this site only, WebAssembly
/// allowed, `blob:` scripts for the audio worklets (upstream's PCM worklet,
/// `audio/shared_audio_context.rs`, and the Safari capture polyfill build
/// theirs from a Blob, and worklets fall under `script-src`), workers from
/// this site only, connections only to the guest routes, the media relay and the
/// page's assets, and nothing that frames or submits.
fn csp(st: &AppState, org: &str) -> String {
    let public = st.public_url(org);
    let origin = crate::features::origin_of(&public).unwrap_or_default();
    let path = public
        .get(origin.len()..)
        .unwrap_or_default()
        .trim_end_matches('/');
    let ws = origin
        .replacen("https://", "wss://", 1)
        .replacen("http://", "ws://", 1);
    let mut connect = vec![
        format!("{origin}{path}/v1/call-guests/"),
        format!("{ws}{path}/v1/call-guests/socket"),
        format!("{ws}{path}/v1/media/"),
        format!("{origin}{path}/call/assets/"),
        format!("{origin}/mic_encoder_bg.wasm"),
    ];
    if let Some(wt) = st
        .features
        .relay()
        .and_then(|r| r.webtransport_base(&public))
    {
        connect.push(format!("{wt}/v1/media/"));
    }
    format!(
        "default-src 'none'; script-src 'self' 'wasm-unsafe-eval' blob:; worker-src 'self'; \
         style-src 'self'; img-src 'self' blob: data:; media-src 'self' blob: mediastream:; \
         connect-src {}; frame-ancestors 'none'; form-action 'none'; base-uri 'none'",
        connect.join(" ")
    )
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
    // Cross-origin isolated: everything the page loads is same-origin, and
    // its workers need the same policy on their own responses to start.
    h.insert(
        "cross-origin-embedder-policy",
        HeaderValue::from_static("require-corp"),
    );
}

fn unavailable() -> Response {
    let mut r = (StatusCode::NOT_FOUND, UNAVAILABLE).into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    common(
        h,
        "default-src 'none'; frame-ancestors 'none'; form-action 'none'; base-uri 'none'",
    );
    r
}

fn not_found() -> Response {
    let mut r = StatusCode::NOT_FOUND.into_response();
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// `GET /call/{code}`: the join page. The code is not looked up here (the
/// page's entry request does that, rate limited); only its shape is checked.
async fn page(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    P(code): P<String>,
) -> Response {
    let Some(p) = available(&st) else {
        return unavailable();
    };
    if !code_shape(&code) {
        return not_found();
    }
    let mut r = (StatusCode::OK, p.index.clone()).into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        "permissions-policy",
        HeaderValue::from_static(
            "camera=(self), microphone=(self), display-capture=(self), geolocation=(), payment=(), usb=()",
        ),
    );
    // Never the account pages' value (`http/opener.rs`): what this page
    // opens there gets a browsing context group of its own.
    h.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("same-origin"),
    );
    common(h, &csp(&st, &org.org_id));
    r
}

fn serve(st: &AppState, org: &str, a: &Asset, cache: &'static str, req: &HeaderMap) -> Response {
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
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    h.insert(header::ETAG, a.etag.clone());
    common(h, &csp(st, org));
    r
}

/// `GET /call/assets/{file}`: names carry a content hash, so they never change.
async fn hashed(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    P(file): P<String>,
    req: HeaderMap,
) -> Response {
    match available(&st).and_then(|p| p.assets.get(&file)) {
        Some(a) => serve(
            &st,
            &org.org_id,
            a,
            "public, max-age=31536000, immutable",
            &req,
        ),
        None => not_found(),
    }
}

/// The root files keep their names, so they are revalidated.
fn root_file(st: &AppState, org: &str, name: &str, req: &HeaderMap) -> Response {
    match available(st).and_then(|p| p.root.get(name)) {
        Some(a) => serve(st, org, a, "no-cache", req),
        None => not_found(),
    }
}

/// The microphone worklet upstream's library loads from the site root.
async fn mic_worklet(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    req: HeaderMap,
) -> Response {
    root_file(&st, &org.org_id, ROOT_FILES[0], &req)
}

/// The worklet's WebAssembly, also at the site root.
async fn mic_wasm(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    req: HeaderMap,
) -> Response {
    root_file(&st, &org.org_id, ROOT_FILES[1], &req)
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/call/assets/{file}", get(hashed))
        .route("/call/{code}", get(page))
        .route("/mic_encoder_worklet.js", get(mic_worklet))
        .route("/mic_encoder_bg.wasm", get(mic_wasm))
}
