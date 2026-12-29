//! The guarded fetcher: the one place the server connects to an address a
//! user chose. It resolves names itself, checks every address against the
//! rules of `addr`, connects to the vetted address (no second resolution),
//! checks every redirect again, and caps time and size.

use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use axum::body::Bytes;
use http_body_util::{BodyExt, Empty, Full};
use hyper::{Method, Request, StatusCode, header};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use url::{Host, Url};

use super::addr::blocked_ip;

type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Name resolution, replaceable in tests.
pub trait Resolver: Send + Sync + 'static {
    fn resolve<'a>(&'a self, host: &'a str, port: u16) -> BoxFut<'a, std::io::Result<Vec<IpAddr>>>;
}

/// The system resolver.
pub struct SystemResolver;

impl Resolver for SystemResolver {
    fn resolve<'a>(&'a self, host: &'a str, port: u16) -> BoxFut<'a, std::io::Result<Vec<IpAddr>>> {
        Box::pin(async move {
            Ok(tokio::net::lookup_host((host, port))
                .await?
                .map(|a| a.ip())
                .collect())
        })
    }
}

/// Where the fetcher asks for the hosts that are this server itself, on each
/// fetch: organisations can appear after start.
#[derive(Clone)]
pub struct OwnHosts(Arc<dyn Fn() -> Vec<String> + Send + Sync>);

impl OwnHosts {
    pub fn new(f: impl Fn() -> Vec<String> + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }

    /// The server's own hosts, kept until the resolver's list of
    /// organisation ids changes (one entry: nothing grows with traffic).
    pub fn cached(
        configured_url: String,
        resolver: Arc<dyn parla_server_ext::OrgResolver<dyn crate::store::Storage>>,
    ) -> Self {
        let last: std::sync::Mutex<Option<(Vec<String>, Vec<String>)>> =
            std::sync::Mutex::new(None);
        Self::new(move || {
            let ids = resolver.org_ids();
            let mut g = last.lock().unwrap_or_else(|p| p.into_inner());
            if let Some((seen, hosts)) = g.as_ref()
                && *seen == ids
            {
                return hosts.clone();
            }
            let hosts = own_hosts(&configured_url, &*resolver);
            *g = Some((ids, hosts.clone()));
            hosts
        })
    }

    #[doc(hidden)]
    pub fn get(&self) -> Vec<String> {
        (self.0)()
    }
}

impl std::fmt::Debug for OwnHosts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OwnHosts")
    }
}

/// The one rule for which hosts are the server's own (and so never fetched):
/// the host of the configured public URL and the host of every organisation
/// the resolver serves now.
pub fn own_hosts(
    configured_url: &str,
    resolver: &dyn parla_server_ext::OrgResolver<dyn crate::store::Storage>,
) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    let ids = resolver.org_ids();
    let urls = std::iter::once(configured_url.to_owned()).chain(ids.iter().map(|id| {
        resolver
            .public_url(id)
            .unwrap_or_else(|| configured_url.to_owned())
    }));
    for url in urls {
        if let Some(h) = Url::parse(&url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            && !hosts.contains(&h)
        {
            hosts.push(h);
        }
    }
    hosts
}

#[derive(Clone, Debug)]
pub struct FetchConfig {
    /// Hosts (names or address literals) that skip the address rules: the
    /// operator's allow list for previews of internal sites.
    pub allow_hosts: Vec<String>,
    /// Ports allowed besides 80 and 443.
    pub allow_ports: Vec<u16>,
    /// Host names that are this server itself (the public URL's host).
    pub own_hosts: Vec<String>,
    /// Asked on every fetch besides `own_hosts`.
    pub own_hosts_live: Option<OwnHosts>,
    /// Addresses that are this server itself (the listen address).
    pub own_addrs: Vec<IpAddr>,
    pub connect_timeout: Duration,
    /// Budget for the whole fetch: every redirect, the headers and the body.
    pub total_timeout: Duration,
    pub max_redirects: usize,
    pub max_html_bytes: usize,
    pub max_image_bytes: usize,
    pub user_agent: String,
    /// Refuse `http` in [`Fetcher::post_json`] (deliveries are HTTPS only).
    pub https_only: bool,
}

impl Default for FetchConfig {
    fn default() -> Self {
        Self {
            allow_hosts: vec![],
            allow_ports: vec![],
            own_hosts: vec![],
            own_hosts_live: None,
            own_addrs: vec![],
            connect_timeout: Duration::from_secs(5),
            total_timeout: Duration::from_secs(10),
            max_redirects: 3,
            max_html_bytes: 512 * 1024,
            max_image_bytes: 2 * 1024 * 1024,
            user_agent: format!("ParlaServer/{} (link preview)", env!("CARGO_PKG_VERSION")),
            https_only: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Html,
    Image,
    /// A JSON document of at most [`MAX_JSON_BYTES`], never truncated.
    Json,
}

/// Largest JSON document read.
pub const MAX_JSON_BYTES: usize = 512 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum FetchError {
    BadUrl,
    Scheme,
    Credentials,
    Port,
    /// The address (or one the name resolved to) is not allowed.
    Address,
    Resolve,
    Connect,
    Tls,
    Timeout,
    TooManyRedirects,
    Status(u16),
    ContentType,
    TooLarge,
    Io,
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

/// A fetched page or image.
#[derive(Debug)]
pub struct Fetched {
    /// The URL after redirects.
    pub url: Url,
    /// The media type without parameters, lower case.
    pub content_type: String,
    pub body: Vec<u8>,
    /// The body was cut at the size cap (HTML only).
    pub truncated: bool,
}

pub struct Fetcher {
    cfg: FetchConfig,
    resolver: RwLock<Arc<dyn Resolver>>,
    tls: tokio_rustls::TlsConnector,
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

struct AbortOnDrop(tokio::task::JoinHandle<()>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

enum Hop {
    Redirect(Url),
    Done(Fetched),
}

impl Fetcher {
    // rustls 0.23.48 deprecates the ring provider (no post-quantum groups); the server stays on ring.
    #[allow(deprecated)]
    pub fn new(cfg: FetchConfig) -> Self {
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("ring supports the default protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
        Self {
            cfg,
            resolver: RwLock::new(Arc::new(SystemResolver)),
            tls: tokio_rustls::TlsConnector::from(Arc::new(tls)),
        }
    }

    pub fn config(&self) -> &FetchConfig {
        &self.cfg
    }

    pub fn set_resolver(&self, r: Arc<dyn Resolver>) {
        *self.resolver.write().unwrap_or_else(|p| p.into_inner()) = r;
    }

    fn resolver(&self) -> Arc<dyn Resolver> {
        self.resolver
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Fetches `url` (an absolute string) within the total budget.
    pub async fn fetch(&self, url: &str, kind: Kind) -> Result<Fetched, FetchError> {
        let url = Url::parse(url).map_err(|_| FetchError::BadUrl)?;
        tokio::time::timeout(self.cfg.total_timeout, self.follow(url, kind))
            .await
            .map_err(|_| FetchError::Timeout)?
    }

    async fn follow(&self, mut url: Url, kind: Kind) -> Result<Fetched, FetchError> {
        for _ in 0..=self.cfg.max_redirects {
            match self.hop(&url, kind).await? {
                Hop::Done(f) => return Ok(f),
                Hop::Redirect(next) => url = next,
            }
        }
        Err(FetchError::TooManyRedirects)
    }

    fn host_allowed(&self, host: &str) -> bool {
        self.cfg
            .allow_hosts
            .iter()
            .any(|h| h.eq_ignore_ascii_case(host))
    }

    /// Checks the URL and resolves it to the one address to connect to.
    pub async fn vet(&self, url: &Url) -> Result<SocketAddr, FetchError> {
        match url.scheme() {
            "http" | "https" => {}
            _ => return Err(FetchError::Scheme),
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(FetchError::Credentials);
        }
        let port = url.port_or_known_default().ok_or(FetchError::BadUrl)?;
        if port != 80 && port != 443 && !self.cfg.allow_ports.contains(&port) {
            return Err(FetchError::Port);
        }
        let host = url.host().ok_or(FetchError::BadUrl)?;
        let (name, addrs): (String, Vec<IpAddr>) = match host {
            Host::Ipv4(a) => (a.to_string(), vec![IpAddr::V4(a)]),
            Host::Ipv6(a) => (a.to_string(), vec![IpAddr::V6(a)]),
            Host::Domain(d) => {
                let d = d.trim_end_matches('.').to_ascii_lowercase();
                if d.is_empty() {
                    return Err(FetchError::BadUrl);
                }
                let live = self.cfg.own_hosts_live.as_ref().map(OwnHosts::get);
                if self
                    .cfg
                    .own_hosts
                    .iter()
                    .chain(live.iter().flatten())
                    .any(|h| h.trim_end_matches('.').eq_ignore_ascii_case(&d))
                {
                    return Err(FetchError::Address);
                }
                let r = self.resolver();
                let addrs = r.resolve(&d, port).await.map_err(|_| FetchError::Resolve)?;
                (d, addrs)
            }
        };
        if addrs.is_empty() {
            return Err(FetchError::Resolve);
        }
        let allowed = self.host_allowed(&name);
        for a in &addrs {
            if self.cfg.own_addrs.contains(a) {
                return Err(FetchError::Address);
            }
            if !allowed && blocked_ip(*a) {
                return Err(FetchError::Address);
            }
        }
        Ok(SocketAddr::new(addrs[0], port))
    }

    async fn connect(&self, url: &Url, addr: SocketAddr) -> Result<Box<dyn Io>, FetchError> {
        let tcp = tokio::time::timeout(self.cfg.connect_timeout, TcpStream::connect(addr))
            .await
            .map_err(|_| FetchError::Timeout)?
            .map_err(|_| FetchError::Connect)?;
        let _ = tcp.set_nodelay(true);
        if url.scheme() == "http" {
            return Ok(Box::new(tcp));
        }
        let host = url.host_str().ok_or(FetchError::BadUrl)?;
        let name =
            rustls::pki_types::ServerName::try_from(host.trim_matches(['[', ']']).to_owned())
                .map_err(|_| FetchError::BadUrl)?;
        let tls = tokio::time::timeout(self.cfg.connect_timeout, self.tls.connect(name, tcp))
            .await
            .map_err(|_| FetchError::Timeout)?
            .map_err(|_| FetchError::Tls)?;
        Ok(Box::new(tls))
    }

    async fn hop(&self, url: &Url, kind: Kind) -> Result<Hop, FetchError> {
        let addr = self.vet(url).await?;
        let io = self.connect(url, addr).await?;
        let (mut sender, conn) =
            hyper::client::conn::http1::handshake::<_, Empty<Bytes>>(TokioIo::new(io))
                .await
                .map_err(|_| FetchError::Io)?;
        let _guard = AbortOnDrop(tokio::spawn(async move {
            let _ = conn.await;
        }));
        let mut target = url.path().to_owned();
        if let Some(q) = url.query() {
            target.push('?');
            target.push_str(q);
        }
        let host_header = match url.port() {
            Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
            None => url.host_str().unwrap_or_default().to_owned(),
        };
        let accept = match kind {
            Kind::Html => "text/html,application/xhtml+xml;q=0.9",
            Kind::Image => "image/png,image/jpeg,image/gif,image/webp",
            Kind::Json => "application/json,application/jwk-set+json",
        };
        let req = Request::builder()
            .method(Method::GET)
            .uri(target)
            .header(header::HOST, host_header)
            .header(header::USER_AGENT, &self.cfg.user_agent)
            .header(header::ACCEPT, accept)
            .header(header::ACCEPT_ENCODING, "identity")
            .header(header::CONNECTION, "close")
            .body(Empty::<Bytes>::new())
            .map_err(|_| FetchError::BadUrl)?;
        let resp = sender.send_request(req).await.map_err(|_| FetchError::Io)?;
        let status = resp.status();
        if matches!(
            status,
            StatusCode::MOVED_PERMANENTLY
                | StatusCode::FOUND
                | StatusCode::SEE_OTHER
                | StatusCode::TEMPORARY_REDIRECT
                | StatusCode::PERMANENT_REDIRECT
        ) {
            let loc = resp
                .headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or(FetchError::Status(status.as_u16()))?;
            let next = url.join(loc).map_err(|_| FetchError::BadUrl)?;
            return Ok(Hop::Redirect(next));
        }
        if !status.is_success() {
            return Err(FetchError::Status(status.as_u16()));
        }
        let ctype = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|v| {
                v.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
            })
            .unwrap_or_default();
        let ok_type = match kind {
            Kind::Html => matches!(ctype.as_str(), "text/html" | "application/xhtml+xml"),
            Kind::Image => matches!(
                ctype.as_str(),
                "image/png" | "image/jpeg" | "image/gif" | "image/webp"
            ),
            Kind::Json => matches!(
                ctype.as_str(),
                "application/json" | "application/jwk-set+json"
            ),
        };
        if !ok_type {
            return Err(FetchError::ContentType);
        }
        let cap = match kind {
            Kind::Html => self.cfg.max_html_bytes,
            Kind::Image => self.cfg.max_image_bytes,
            Kind::Json => MAX_JSON_BYTES,
        };
        if kind == Kind::Image
            && resp
                .headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<usize>().ok())
                .is_some_and(|n| n > cap)
        {
            return Err(FetchError::TooLarge);
        }
        let mut body = resp.into_body();
        let mut out: Vec<u8> = vec![];
        let mut truncated = false;
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|_| FetchError::Io)?;
            let Some(data) = frame.data_ref() else {
                continue;
            };
            if out.len() + data.len() > cap {
                if kind != Kind::Html {
                    return Err(FetchError::TooLarge);
                }
                out.extend_from_slice(&data[..cap - out.len()]);
                truncated = true;
                break;
            }
            out.extend_from_slice(data);
        }
        Ok(Hop::Done(Fetched {
            url: url.clone(),
            content_type: ctype,
            body: out,
            truncated,
        }))
    }
}

/// Largest answer body read from a delivery target.
pub const MAX_POST_ANSWER: usize = 64 * 1024;

impl Fetcher {
    /// POSTs `body` to `url` once: the address rules of [`vet`](Self::vet)
    /// apply, redirects are never followed, the answer is read up to 64 KiB
    /// and the whole exchange is bounded by `limit`. Returns the status and
    /// the body of the answer, whatever the status.
    pub async fn post_json(
        &self,
        url: &str,
        headers: &[(String, String)],
        body: Vec<u8>,
        limit: Duration,
    ) -> Result<(u16, Vec<u8>), FetchError> {
        let url = Url::parse(url).map_err(|_| FetchError::BadUrl)?;
        if self.cfg.https_only && url.scheme() != "https" {
            return Err(FetchError::Scheme);
        }
        tokio::time::timeout(limit, self.post_once(&url, headers, body))
            .await
            .map_err(|_| FetchError::Timeout)?
    }

    async fn post_once(
        &self,
        url: &Url,
        headers: &[(String, String)],
        body: Vec<u8>,
    ) -> Result<(u16, Vec<u8>), FetchError> {
        let addr = self.vet(url).await?;
        let io = self.connect(url, addr).await?;
        let (mut sender, conn) =
            hyper::client::conn::http1::handshake::<_, Full<Bytes>>(TokioIo::new(io))
                .await
                .map_err(|_| FetchError::Io)?;
        let _guard = AbortOnDrop(tokio::spawn(async move {
            let _ = conn.await;
        }));
        let mut target = url.path().to_owned();
        if let Some(q) = url.query() {
            target.push('?');
            target.push_str(q);
        }
        let host_header = match url.port() {
            Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
            None => url.host_str().unwrap_or_default().to_owned(),
        };
        let mut req = Request::builder()
            .method(Method::POST)
            .uri(target)
            .header(header::HOST, host_header)
            .header(header::USER_AGENT, &self.cfg.user_agent)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json")
            .header(header::CONNECTION, "close");
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let req = req
            .body(Full::new(Bytes::from(body)))
            .map_err(|_| FetchError::BadUrl)?;
        let resp = sender.send_request(req).await.map_err(|_| FetchError::Io)?;
        let status = resp.status().as_u16();
        let mut body = resp.into_body();
        let mut out: Vec<u8> = vec![];
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|_| FetchError::Io)?;
            if let Some(data) = frame.data_ref() {
                let room = MAX_POST_ANSWER.saturating_sub(out.len());
                out.extend_from_slice(&data[..data.len().min(room)]);
                if out.len() >= MAX_POST_ANSWER {
                    break;
                }
            }
        }
        Ok((status, out))
    }
}
