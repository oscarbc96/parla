//! The provider's HTTP client: reqwest on desktop, and a [`Fetch`] seam the
//! browser fills (design `docs/specs/2026-12-05-web-client-design.md`, 4.2).
//!
//! reqwest over the browser's `fetch` cannot set a redirect mode, so a redirect
//! would carry the bearer token along. Every `Api`, discovery and token call
//! goes through [`Client`]; in the browser `native_web` installs a [`Fetch`]
//! that sends with `redirect: "error"`.
//!
//! Only the calls the provider makes exist here, with reqwest's names, so the
//! call sites read as before.

use std::fmt;
use std::sync::{Arc, OnceLock};

use futures::future::BoxFuture;
use serde::Serialize;
use serde::de::DeserializeOwned;

pub use reqwest::{Method, StatusCode};

/// One call, as the browser transport takes it.
#[derive(Clone)]
pub struct FetchRequest {
    pub method: String,
    pub url: String,
    /// Lower-case names.
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    /// The most the caller will read of the answer: a transport that buffers
    /// the body may skip it when the server declares more.
    pub max_body: Option<u64>,
}

impl fmt::Debug for FetchRequest {
    // Headers can hold the bearer token: never printed.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FetchRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

/// The answer, whole.
#[derive(Clone, Debug)]
pub struct FetchResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Sends calls. The browser build fills it (`native_web`); a redirect must be
/// an error, never followed.
pub trait Fetch: Send + Sync + 'static {
    fn fetch(&self, req: FetchRequest) -> BoxFuture<'static, Result<FetchResponse, String>>;
}

/// The [`Fetch`] of [`Client::closed`].
struct NoFetch;

impl Fetch for NoFetch {
    fn fetch(&self, _: FetchRequest) -> BoxFuture<'static, Result<FetchResponse, String>> {
        Box::pin(std::future::ready(Err(
            "no transport is installed".to_string()
        )))
    }
}

static GLOBAL_FETCH: OnceLock<Arc<dyn Fetch>> = OnceLock::new();

/// Installs the process-wide [`Fetch`] that [`Client::new`] and the provider's
/// own clients use on wasm32. The first call wins.
pub fn install_fetch(fetch: Arc<dyn Fetch>) {
    let _ = GLOBAL_FETCH.set(fetch);
}

/// Why a call got no answer.
#[derive(Debug)]
pub struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        Error(e.to_string())
    }
}

#[derive(Clone)]
enum Inner {
    Reqwest(reqwest::Client),
    Fetch(Arc<dyn Fetch>),
}

/// The client every provider call goes through.
#[derive(Clone)]
pub struct Client(Inner);

impl Default for Client {
    fn default() -> Self {
        Client::new()
    }
}

impl From<reqwest::Client> for Client {
    fn from(c: reqwest::Client) -> Self {
        Client(Inner::Reqwest(c))
    }
}

impl Client {
    /// The platform's client: reqwest, or on wasm32 the installed [`Fetch`].
    pub fn new() -> Client {
        #[cfg(target_arch = "wasm32")]
        return Client::installed().unwrap_or_else(Client::closed);
        #[cfg(not(target_arch = "wasm32"))]
        Client(Inner::Reqwest(reqwest::Client::new()))
    }

    /// A client that sends nothing: every call fails. What the browser build
    /// uses when no [`Fetch`] was installed (it must never fall back to a
    /// transport that follows redirects with the bearer token).
    pub fn closed() -> Client {
        Client(Inner::Fetch(Arc::new(NoFetch)))
    }

    /// A client over `fetch` (host tests, and the browser).
    pub fn with_fetch(fetch: Arc<dyn Fetch>) -> Client {
        Client(Inner::Fetch(fetch))
    }

    /// The installed [`Fetch`], when there is one.
    pub fn installed() -> Option<Client> {
        GLOBAL_FETCH.get().map(|f| Client(Inner::Fetch(f.clone())))
    }

    pub fn get(&self, url: impl AsRef<str>) -> RequestBuilder {
        self.request(Method::GET, url)
    }

    pub fn post(&self, url: impl AsRef<str>) -> RequestBuilder {
        self.request(Method::POST, url)
    }

    pub fn request(&self, method: Method, url: impl AsRef<str>) -> RequestBuilder {
        let url = url.as_ref();
        match &self.0 {
            Inner::Reqwest(c) => RequestBuilder(Builder::Reqwest(c.request(method, url))),
            Inner::Fetch(f) => RequestBuilder(Builder::Fetch {
                fetch: f.clone(),
                req: FetchRequest {
                    method: method.as_str().to_owned(),
                    url: url.to_owned(),
                    headers: Vec::new(),
                    body: None,
                    max_body: None,
                },
                error: None,
            }),
        }
    }
}

enum Builder {
    Reqwest(reqwest::RequestBuilder),
    Fetch {
        fetch: Arc<dyn Fetch>,
        req: FetchRequest,
        error: Option<String>,
    },
}

/// A request body: owned, or shared with its holder (an upload held in memory).
pub enum Body {
    Owned(Vec<u8>),
    Shared(Arc<[u8]>),
}

impl Body {
    pub fn len(&self) -> usize {
        match self {
            Self::Owned(v) => v.len(),
            Self::Shared(a) => a.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl From<Vec<u8>> for Body {
    fn from(v: Vec<u8>) -> Self {
        Self::Owned(v)
    }
}

impl From<Arc<[u8]>> for Body {
    fn from(a: Arc<[u8]>) -> Self {
        Self::Shared(a)
    }
}

/// A call being put together.
pub struct RequestBuilder(Builder);

impl RequestBuilder {
    pub fn header(self, name: impl AsRef<str>, value: impl AsRef<str>) -> Self {
        match self.0 {
            Builder::Reqwest(r) => {
                RequestBuilder(Builder::Reqwest(r.header(name.as_ref(), value.as_ref())))
            }
            Builder::Fetch {
                fetch,
                mut req,
                error,
            } => {
                req.headers.push((
                    name.as_ref().to_ascii_lowercase(),
                    value.as_ref().to_owned(),
                ));
                RequestBuilder(Builder::Fetch { fetch, req, error })
            }
        }
    }

    /// The most the caller reads of the answer. The browser transport reads
    /// a body whole, so it checks the declared length against this first;
    /// reqwest streams and ignores it.
    pub fn max_body(self, max: u64) -> Self {
        match self.0 {
            Builder::Reqwest(r) => RequestBuilder(Builder::Reqwest(r)),
            Builder::Fetch {
                fetch,
                mut req,
                error,
            } => {
                req.max_body = Some(max);
                RequestBuilder(Builder::Fetch { fetch, req, error })
            }
        }
    }

    pub fn bearer_auth(self, token: impl fmt::Display) -> Self {
        self.header("authorization", format!("Bearer {token}"))
    }

    pub fn json(self, body: &impl Serialize) -> Self {
        match serde_json::to_vec(body) {
            Ok(bytes) => self.header("content-type", "application/json").body(bytes),
            Err(e) => self.fail(e.to_string()),
        }
    }

    /// An `application/x-www-form-urlencoded` body.
    pub fn form(self, fields: &[(&str, &str)]) -> Self {
        let mut s = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in fields {
            s.append_pair(k, v);
        }
        self.header("content-type", "application/x-www-form-urlencoded")
            .body(s.finish().into_bytes())
    }

    pub fn body(self, body: impl Into<Body>) -> Self {
        match (self.0, body.into()) {
            (Builder::Reqwest(r), Body::Owned(v)) => RequestBuilder(Builder::Reqwest(r.body(v))),
            // Shared, not copied: reqwest sends straight from the `Arc`.
            (Builder::Reqwest(r), Body::Shared(a)) => {
                RequestBuilder(Builder::Reqwest(r.body(bytes::Bytes::from_owner(a))))
            }
            (
                Builder::Fetch {
                    fetch,
                    mut req,
                    error,
                },
                body,
            ) => {
                // The browser transport takes an owned buffer.
                req.body = Some(match body {
                    Body::Owned(v) => v,
                    Body::Shared(a) => a.to_vec(),
                });
                RequestBuilder(Builder::Fetch { fetch, req, error })
            }
        }
    }

    fn fail(self, why: String) -> Self {
        match self.0 {
            // reqwest reports it itself on send; keep the first failure.
            Builder::Reqwest(r) => RequestBuilder(Builder::Reqwest(r)),
            Builder::Fetch { fetch, req, error } => RequestBuilder(Builder::Fetch {
                fetch,
                req,
                error: error.or(Some(why)),
            }),
        }
    }

    pub async fn send(self) -> Result<Response, Error> {
        match self.0 {
            Builder::Reqwest(r) => Ok(Response(Resp::Reqwest(r.send().await?))),
            Builder::Fetch { error: Some(e), .. } => Err(Error(e)),
            Builder::Fetch { fetch, req, .. } => {
                let r = fetch.fetch(req).await.map_err(Error)?;
                let status = StatusCode::from_u16(r.status)
                    .map_err(|_| Error("the server sent no valid status".into()))?;
                Ok(Response(Resp::Buffered {
                    status,
                    headers: r.headers,
                    body: Some(r.body),
                }))
            }
        }
    }
}

enum Resp {
    Reqwest(reqwest::Response),
    Buffered {
        status: StatusCode,
        headers: Vec<(String, String)>,
        /// `None` once read by `chunk`.
        body: Option<Vec<u8>>,
    },
}

/// The answer to a call.
pub struct Response(Resp);

impl Response {
    pub fn status(&self) -> StatusCode {
        match &self.0 {
            Resp::Reqwest(r) => r.status(),
            Resp::Buffered { status, .. } => *status,
        }
    }

    /// The header `name`, when it is there and text.
    pub fn header(&self, name: &str) -> Option<String> {
        match &self.0 {
            Resp::Reqwest(r) => r
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned),
            Resp::Buffered { headers, .. } => headers
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.clone()),
        }
    }

    /// The `Content-Length`, when the server sent one.
    pub fn content_length(&self) -> Option<u64> {
        match &self.0 {
            Resp::Reqwest(r) => r.content_length(),
            Resp::Buffered { .. } => self.header("content-length")?.trim().parse().ok(),
        }
    }

    pub async fn bytes(self) -> Result<Vec<u8>, Error> {
        match self.0 {
            Resp::Reqwest(r) => Ok(r.bytes().await?.to_vec()),
            Resp::Buffered { body, .. } => Ok(body.unwrap_or_default()),
        }
    }

    /// The next piece of the body; `None` at its end. A buffered answer is one
    /// piece.
    pub async fn chunk(&mut self) -> Result<Option<Vec<u8>>, Error> {
        match &mut self.0 {
            #[cfg(not(target_arch = "wasm32"))]
            Resp::Reqwest(r) => Ok(r.chunk().await?.map(|b| b.to_vec())),
            // The browser's response has no chunks to read (use `bytes`).
            #[cfg(target_arch = "wasm32")]
            Resp::Reqwest(_) => Err(Error("the body cannot be read in pieces here".into())),
            Resp::Buffered { body, .. } => Ok(body.take().filter(|b| !b.is_empty())),
        }
    }

    pub async fn json<T: DeserializeOwned>(self) -> Result<T, Error> {
        let bytes = self.bytes().await?;
        serde_json::from_slice(&bytes).map_err(|e| Error(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Records what it was asked and answers a fixed response.
    struct Fake {
        seen: Mutex<Vec<FetchRequest>>,
        reply: FetchResponse,
    }

    impl Fetch for Fake {
        fn fetch(&self, req: FetchRequest) -> BoxFuture<'static, Result<FetchResponse, String>> {
            self.seen.lock().unwrap().push(req);
            let r = self.reply.clone();
            Box::pin(std::future::ready(Ok(r)))
        }
    }

    fn fake(status: u16, body: &str) -> (Arc<Fake>, Client) {
        let f = Arc::new(Fake {
            seen: Mutex::default(),
            reply: FetchResponse {
                status,
                headers: vec![("Retry-After".into(), "3".into())],
                body: body.as_bytes().to_vec(),
            },
        });
        (f.clone(), Client::with_fetch(f))
    }

    #[tokio::test]
    async fn a_browser_without_a_fetch_fails_closed() {
        let r = Client::closed().get("https://x/api").send().await;
        assert!(r.is_err(), "no fetch installed: nothing may be sent");
    }

    #[tokio::test]
    async fn a_call_goes_through_the_fetch_seam() {
        let (f, c) = fake(200, r#"{"a":1}"#);
        let r = c
            .request(Method::POST, "https://x/api")
            .bearer_auth("tok")
            .json(&serde_json::json!({"k": 1}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 200);
        assert_eq!(r.header("retry-after").as_deref(), Some("3"));
        let v: serde_json::Value = r.json().await.unwrap();
        assert_eq!(v["a"], 1);
        let seen = f.seen.lock().unwrap();
        assert_eq!(seen[0].method, "POST");
        assert_eq!(seen[0].url, "https://x/api");
        assert!(
            seen[0]
                .headers
                .contains(&("authorization".into(), "Bearer tok".into()))
        );
        assert!(
            seen[0]
                .headers
                .contains(&("content-type".into(), "application/json".into()))
        );
        assert_eq!(seen[0].body.as_deref(), Some(br#"{"k":1}"#.as_slice()));
    }

    #[tokio::test]
    async fn a_form_is_urlencoded() {
        let (f, c) = fake(200, "{}");
        c.post("https://x/token")
            .form(&[("grant_type", "authorization_code"), ("code", "a b&c")])
            .send()
            .await
            .unwrap();
        let seen = f.seen.lock().unwrap();
        assert_eq!(
            seen[0].body.as_deref(),
            Some(b"grant_type=authorization_code&code=a+b%26c".as_slice())
        );
    }

    #[tokio::test]
    async fn a_buffered_body_is_one_chunk() {
        let (_, c) = fake(200, "hello");
        let mut r = c.get("https://x/f").send().await.unwrap();
        assert_eq!(
            r.chunk().await.unwrap().as_deref(),
            Some(b"hello".as_slice())
        );
        assert_eq!(r.chunk().await.unwrap(), None);
    }

    #[tokio::test]
    async fn the_body_limit_reaches_the_transport() {
        let (f, c) = fake(200, "x");
        c.get("https://x/f").max_body(7).send().await.unwrap();
        c.get("https://x/g").send().await.unwrap();
        let seen = f.seen.lock().unwrap();
        assert_eq!(seen[0].max_body, Some(7));
        assert_eq!(seen[1].max_body, None);
    }

    #[test]
    fn the_request_debug_hides_the_token() {
        let r = FetchRequest {
            method: "GET".into(),
            url: "https://x".into(),
            headers: vec![("authorization".into(), "Bearer SECRET".into())],
            body: None,
            max_body: None,
        };
        assert!(!format!("{r:?}").contains("SECRET"));
    }
}
