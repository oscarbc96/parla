//! [`BlobStore`] on any S3-compatible object store (spec 7).
//!
//! Layout under the configured prefix: finished blobs at
//! `blobs/<first two characters of the name>/<name>`, the name being the
//! SHA-256 key (or, with encryption at rest, the same keyed name the disk
//! store uses); uploads in progress at `tmp/<uuid>`. Because the key is the
//! hash of the whole body, which is known only at the end, a body that fits in
//! one part is written straight to its final name and a larger one is sent as
//! a multipart upload to `tmp/` and then copied to its name (the copy is
//! limited by the store, typically 5 GiB, which bounds the largest file) and
//! the temporary object removed. Export archives live apart, at
//! `archives/<name>`, under a name chosen up front, so their multipart upload
//! completes at the final name with no copy; a body of known length gets
//! parts large enough to stay within the store's part limit. Memory is
//! bounded by one part.
//!
//! Client-side sealing ([`BlobCrypto`]) works exactly as for the disk store:
//! the object holds the sealed format and ranged reads fetch only the chunks
//! a range covers. The store never sees a key or plaintext.
//!
//! Requests are signed with signature version 4 over a plain HTTP/1.1
//! connection (rustls for `https`), one connection per request; no
//! background tasks and no pools. A request has a time limit up to the head of
//! its answer, and the body after it may not stop for that long. There is no
//! limit on the whole body, so a large file on a slow link still arrives.

use std::io;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::body::Bytes;
use futures_util::StreamExt;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use parla_server_ext::BoxFuture;
use parla_server_ext::{
    ArchiveWriter, BlobBody, BlobError, BlobPut, BlobRead, BlobStore, HEAD_BYTES,
};
use sha2::{Digest, Sha256};
use tokio::net::TcpStream;
use url::Url;

use super::seal::{self, BlobCrypto};
use super::sigv4::{Signer, sha256_hex, uri_encode};

/// How a bucket is reached.
#[derive(Clone)]
pub struct S3Config {
    /// `https://objects.example.org` or `http://127.0.0.1:9000`.
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    /// Prepended to every object name; empty or ending in `/`.
    pub prefix: String,
    pub access_key: String,
    pub secret_key: String,
    /// `endpoint/bucket/key` instead of `bucket.endpoint/key`.
    pub path_style: bool,
    /// Value of `x-amz-server-side-encryption` (`AES256`, `aws:kms`) when the
    /// store should encrypt as well; none by default.
    pub sse: Option<String>,
    /// Bytes per multipart part; a real store needs at least 5 MiB. A body
    /// of known length gets larger parts (multiples of this) when it would
    /// otherwise need more than `max_parts`.
    pub part_size: usize,
    /// Parts one multipart upload may have (10,000 on a real store).
    pub max_parts: usize,
    /// The largest object the store copies in one request (5 GiB on S3).
    /// Only used to say why a larger copy was refused.
    pub copy_limit: u64,
    /// Connect here instead of resolving the host name (tests, split-horizon
    /// networks). The signed host name is unchanged.
    pub resolve_to: Option<std::net::SocketAddr>,
    /// Time limit for the response head of one request, and the longest its
    /// body may then go without a byte. Only waiting for the store counts, not
    /// the time a reader takes between two chunks.
    pub request_timeout: Duration,
}

impl S3Config {
    pub const DEFAULT_PART: usize = 8 * 1024 * 1024;
    pub const DEFAULT_MAX_PARTS: usize = 10_000;

    pub fn new(
        endpoint: impl Into<String>,
        region: impl Into<String>,
        bucket: impl Into<String>,
        access_key: impl Into<String>,
        secret_key: impl Into<String>,
    ) -> Self {
        Self {
            endpoint: endpoint.into(),
            region: region.into(),
            bucket: bucket.into(),
            prefix: String::new(),
            access_key: access_key.into(),
            secret_key: secret_key.into(),
            path_style: true,
            sse: None,
            part_size: Self::DEFAULT_PART,
            max_parts: Self::DEFAULT_MAX_PARTS,
            copy_limit: 5 << 30,
            resolve_to: None,
            request_timeout: Duration::from_secs(60),
        }
    }
}

impl std::fmt::Debug for S3Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Config")
            .field("endpoint", &self.endpoint)
            .field("region", &self.region)
            .field("bucket", &self.bucket)
            .field("prefix", &self.prefix)
            .field("path_style", &self.path_style)
            .field("access_key", &"..")
            .field("secret_key", &"..")
            .finish_non_exhaustive()
    }
}

struct Inner {
    cfg: S3Config,
    tls: bool,
    /// Host name or address, without port.
    host: String,
    port: u16,
    connector: tokio_rustls::TlsConnector,
    crypto: Option<BlobCrypto>,
}

pub struct S3BlobStore {
    inner: Arc<Inner>,
    /// Runs the synchronous trait methods (`delete`, `exists`); created on
    /// first use.
    rt: OnceLock<tokio::runtime::Runtime>,
}

impl Drop for S3BlobStore {
    fn drop(&mut self) {
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }
}

fn io_err(msg: impl Into<String>) -> BlobError {
    BlobError::Io(io::Error::other(msg.into()))
}

/// The store sent nothing for `limit`.
fn stalled(limit: Duration) -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        format!("the object store sent nothing for {} s", limit.as_secs()),
    )
}

/// The next data of a response body, `None` at its end. An error when the
/// store sends nothing for `limit`; drop the body then, which closes the
/// connection.
async fn next_data(body: &mut Incoming, limit: Duration) -> io::Result<Option<Bytes>> {
    loop {
        let frame = tokio::time::timeout(limit, body.frame())
            .await
            .map_err(|_| stalled(limit))?;
        match frame {
            None => return Ok(None),
            Some(Err(e)) => return Err(io::Error::other(e.to_string())),
            Some(Ok(f)) => match f.into_data() {
                Ok(d) if !d.is_empty() => return Ok(Some(d)),
                // Trailers, or an empty frame.
                _ => continue,
            },
        }
    }
}

/// An encrypted object that cannot be read as one, whatever the store does.
fn damaged(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

fn unexpected(op: &str, status: StatusCode, body: &[u8]) -> BlobError {
    // The error code of the XML body is useful and never secret.
    let code = text_of(body, "Code").unwrap_or_default();
    let msg = format!("object store {op} failed: {status} {code}");
    if status == StatusCode::GATEWAY_TIMEOUT {
        // A proxy gave up waiting; the store may still carry the request out.
        return BlobError::Io(io::Error::new(io::ErrorKind::TimedOut, msg));
    }
    io_err(msg)
}

/// The text of the first `<tag>` element of an XML body.
fn text_of(body: &[u8], tag: &str) -> Option<String> {
    let s = std::str::from_utf8(body).ok()?;
    let open = format!("<{tag}>");
    let from = s.find(&open)? + open.len();
    let to = s[from..].find(&format!("</{tag}>"))? + from;
    Some(s[from..to].to_owned())
}

/// A 404 answer is a missing object only when its body says `NoSuchKey`. A
/// missing bucket is an error, and a body with no code (some stores send none)
/// cannot be told apart from one.
fn absent(body: &[u8]) -> Result<(), BlobError> {
    match text_of(body, "Code").as_deref() {
        Some("NoSuchKey") => Ok(()),
        Some("NoSuchBucket") => Err(unexpected("GET", StatusCode::NOT_FOUND, body)),
        _ => Err(BlobError::Uncertain),
    }
}

fn valid_key(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

type Query = Vec<(String, String)>;

impl S3BlobStore {
    // rustls 0.23.48 deprecates the ring provider (no post-quantum groups); the server stays on ring.
    #[allow(deprecated)]
    pub fn new(cfg: S3Config, crypto: Option<BlobCrypto>) -> Result<Self, String> {
        let url = Url::parse(&cfg.endpoint).map_err(|e| format!("endpoint: {e}"))?;
        let tls = match url.scheme() {
            "https" => true,
            "http" => false,
            s => return Err(format!("endpoint: scheme `{s}` is not http or https")),
        };
        let host = url
            .host_str()
            .ok_or("endpoint: no host")?
            .trim_matches(['[', ']'])
            .to_owned();
        let port = url.port_or_known_default().ok_or("endpoint: no port")?;
        if cfg.bucket.is_empty() || cfg.bucket.contains('/') {
            return Err("bucket: must be a bucket name".into());
        }
        if !cfg.prefix.is_empty() && (!cfg.prefix.ends_with('/') || cfg.prefix.starts_with('/')) {
            return Err("prefix: must end with `/` and not start with one".into());
        }
        if cfg.part_size == 0 {
            return Err("part size must be positive".into());
        }
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let tls_cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
        Ok(Self {
            inner: Arc::new(Inner {
                cfg,
                tls,
                host,
                port,
                connector: tokio_rustls::TlsConnector::from(Arc::new(tls_cfg)),
                crypto,
            }),
            rt: OnceLock::new(),
        })
    }

    /// Runs `f` on the store's own runtime and waits for it; for the trait's
    /// synchronous methods, callable from any thread.
    fn run_sync<T, F, Fut>(&self, f: F) -> T
    where
        T: Send + 'static,
        F: FnOnce(Arc<Inner>) -> Fut,
        Fut: std::future::Future<Output = T> + Send + 'static,
    {
        let rt = self.rt.get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("s3-blob")
                .enable_all()
                .build()
                .expect("a runtime can be built")
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let fut = f(self.inner.clone());
        rt.spawn(async move {
            let _ = tx.send(fut.await);
        });
        rx.recv().expect("the object store task ran")
    }
}

impl Inner {
    fn object_key(&self, name: &str) -> String {
        format!("{}blobs/{}/{name}", self.cfg.prefix, &name[..2])
    }

    /// Where an export archive lives: apart from the content-addressed blobs.
    fn archive_object(&self, key: &str) -> String {
        format!("{}archives/{key}", self.cfg.prefix)
    }

    /// Bytes per part for a body of `exact` bytes (when known): the
    /// configured size, or the smallest multiple of it that keeps the part
    /// count within the limit (sealing adds a little, and a few parts stay
    /// in reserve). Never above 5 GiB, the most a part may hold.
    fn part_for(&self, exact: Option<u64>) -> usize {
        let base = self.cfg.part_size;
        let Some(len) = exact else { return base };
        let parts =
            (self.cfg.max_parts.max(2) as u64).saturating_sub(self.cfg.max_parts as u64 / 100 + 1);
        let want = (len + len / 32).div_ceil(parts.max(1));
        if want <= base as u64 {
            return base;
        }
        let steps = want.div_ceil(base as u64);
        usize::try_from(steps.saturating_mul(base as u64).min(5 << 30)).unwrap_or(base)
    }

    fn tmp_key(&self) -> String {
        format!("{}tmp/{}", self.cfg.prefix, uuid::Uuid::now_v7().simple())
    }

    /// The object name of `key` as stored now.
    fn name_of(&self, key: &str) -> Result<String, BlobError> {
        if !valid_key(key) {
            return Err(BlobError::BadKey);
        }
        match &self.crypto {
            Some(c) => c.name_of(key),
            None => Ok(key.to_owned()),
        }
    }

    /// One signed request; the response head only.
    async fn send(
        &self,
        method: &str,
        object: Option<&str>,
        query: Query,
        mut extra: Vec<(String, String)>,
        body: Bytes,
    ) -> Result<Response<Incoming>, BlobError> {
        let cfg = &self.cfg;
        let port_part = match (self.tls, self.port) {
            (true, 443) | (false, 80) => String::new(),
            (_, p) => format!(":{p}"),
        };
        let (host_name, path) = if cfg.path_style {
            let p = match object {
                Some(o) => format!("/{}/{o}", cfg.bucket),
                None => format!("/{}", cfg.bucket),
            };
            (self.host.clone(), p)
        } else {
            let p = match object {
                Some(o) => format!("/{o}"),
                None => "/".to_owned(),
            };
            (format!("{}.{}", cfg.bucket, self.host), p)
        };
        let host_header = format!("{host_name}{port_part}");
        let canonical_uri = uri_encode(&path, true);
        let payload_hash = sha256_hex(&body);
        let date = jiff::Timestamp::now()
            .strftime("%Y%m%dT%H%M%SZ")
            .to_string();
        extra.push(("host".into(), host_header.clone()));
        extra.push(("x-amz-date".into(), date.clone()));
        extra.push(("x-amz-content-sha256".into(), payload_hash.clone()));
        let auth = Signer {
            access_key: &cfg.access_key,
            secret_key: &cfg.secret_key,
            region: &cfg.region,
            service: "s3",
        }
        .authorization(method, &canonical_uri, &query, &extra, &payload_hash, &date);
        let mut uri = canonical_uri;
        if !query.is_empty() {
            let mut q: Vec<(String, String)> = query
                .iter()
                .map(|(k, v)| (uri_encode(k, false), uri_encode(v, false)))
                .collect();
            q.sort();
            uri.push('?');
            uri.push_str(
                &q.iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join("&"),
            );
        }
        let mut req = Request::builder().method(method).uri(uri);
        for (k, v) in &extra {
            req = req.header(k.as_str(), v.as_str());
        }
        let req = req
            .header("authorization", auth)
            .header("connection", "close")
            .body(Full::new(body))
            .map_err(|e| io_err(e.to_string()))?;
        let timeout = cfg.request_timeout;
        tokio::time::timeout(timeout, self.exchange(&host_name, req))
            .await
            .map_err(|_| BlobError::Io(stalled(timeout)))?
    }

    async fn exchange(
        &self,
        host_name: &str,
        req: Request<Full<Bytes>>,
    ) -> Result<Response<Incoming>, BlobError> {
        let tcp = match self.cfg.resolve_to {
            Some(addr) => TcpStream::connect(addr).await?,
            None => TcpStream::connect((host_name, self.port)).await?,
        };
        let _ = tcp.set_nodelay(true);
        if self.tls {
            let name = rustls::pki_types::ServerName::try_from(host_name.to_owned())
                .map_err(|_| io_err("endpoint host is not a valid name"))?;
            let stream = self.connector.connect(name, tcp).await?;
            Self::drive(TokioIo::new(stream), req).await
        } else {
            Self::drive(TokioIo::new(tcp), req).await
        }
    }

    async fn drive<T>(io: T, req: Request<Full<Bytes>>) -> Result<Response<Incoming>, BlobError>
    where
        T: hyper::rt::Read + hyper::rt::Write + Unpin + Send + 'static,
    {
        let (mut sender, conn) = hyper::client::conn::http1::handshake(io)
            .await
            .map_err(|e| io_err(e.to_string()))?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        // The store may have the request, and may still carry it out.
        sender.send_request(req).await.map_err(|e| {
            BlobError::Io(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                e.to_string(),
            ))
        })
    }

    /// The whole (small) body of a response.
    async fn collect(&self, res: Response<Incoming>) -> Result<(StatusCode, Vec<u8>), BlobError> {
        let (parts, mut body) = res.into_parts();
        let mut bytes = Vec::new();
        while let Some(d) = next_data(&mut body, self.cfg.request_timeout).await? {
            if bytes.len() + d.len() > 1 << 20 {
                return Err(io_err("the answer of the object store is too long"));
            }
            bytes.extend_from_slice(&d);
        }
        Ok((parts.status, bytes))
    }

    fn sse(&self) -> Vec<(String, String)> {
        match &self.cfg.sse {
            Some(v) => vec![("x-amz-server-side-encryption".into(), v.clone())],
            None => vec![],
        }
    }

    /// Size of an object, `None` when it does not exist.
    async fn head(&self, object: &str) -> Result<Option<u64>, BlobError> {
        let res = self
            .send("HEAD", Some(object), vec![], vec![], Bytes::new())
            .await?;
        match res.status() {
            StatusCode::NOT_FOUND => Ok(None),
            s if s.is_success() => Ok(Some(
                res.headers()
                    .get("content-length")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse().ok())
                    .ok_or_else(|| io_err("object store sent no size"))?,
            )),
            s => Err(unexpected("HEAD", s, b"")),
        }
    }

    async fn put_object(&self, object: &str, body: Bytes) -> Result<(), BlobError> {
        let res = self
            .send("PUT", Some(object), vec![], self.sse(), body)
            .await?;
        let (st, b) = self.collect(res).await?;
        if st.is_success() {
            Ok(())
        } else {
            Err(unexpected("PUT", st, &b))
        }
    }

    async fn start_multipart(&self, object: &str) -> Result<String, BlobError> {
        let res = self
            .send(
                "POST",
                Some(object),
                vec![("uploads".into(), String::new())],
                self.sse(),
                Bytes::new(),
            )
            .await?;
        let (st, b) = self.collect(res).await?;
        if !st.is_success() {
            return Err(unexpected("multipart start", st, &b));
        }
        text_of(&b, "UploadId").ok_or_else(|| io_err("object store sent no upload id"))
    }

    async fn upload_part(
        &self,
        object: &str,
        id: &str,
        n: usize,
        body: Bytes,
    ) -> Result<String, BlobError> {
        let res = self
            .send(
                "PUT",
                Some(object),
                vec![
                    ("partNumber".into(), n.to_string()),
                    ("uploadId".into(), id.to_owned()),
                ],
                vec![],
                body,
            )
            .await?;
        let etag = res
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let (st, b) = self.collect(res).await?;
        if !st.is_success() {
            return Err(unexpected("part upload", st, &b));
        }
        etag.ok_or_else(|| io_err("object store sent no part tag"))
    }

    async fn complete(&self, object: &str, id: &str, etags: &[String]) -> Result<(), BlobError> {
        let mut xml = String::from("<CompleteMultipartUpload>");
        for (i, e) in etags.iter().enumerate() {
            xml.push_str(&format!(
                "<Part><PartNumber>{}</PartNumber><ETag>{}</ETag></Part>",
                i + 1,
                e.replace('&', "&amp;").replace('<', "&lt;")
            ));
        }
        xml.push_str("</CompleteMultipartUpload>");
        let res = self
            .send(
                "POST",
                Some(object),
                vec![("uploadId".into(), id.to_owned())],
                vec![],
                Bytes::from(xml),
            )
            .await?;
        let (st, b) = self.collect(res).await?;
        // A store may answer 200 and report the failure in the body.
        if !st.is_success()
            || text_of(&b, "Error").is_some()
            || b.windows(7).any(|w| w == b"<Error>")
        {
            return Err(unexpected("multipart complete", st, &b));
        }
        Ok(())
    }

    async fn abort(&self, object: &str, id: &str) {
        if let Ok(res) = self
            .send(
                "DELETE",
                Some(object),
                vec![("uploadId".into(), id.to_owned())],
                vec![],
                Bytes::new(),
            )
            .await
        {
            let _ = self.collect(res).await;
        }
    }

    async fn copy(&self, from: &str, to: &str) -> Result<(), BlobError> {
        let mut headers = self.sse();
        headers.push((
            "x-amz-copy-source".into(),
            uri_encode(&format!("/{}/{from}", self.cfg.bucket), true),
        ));
        let res = self
            .send("PUT", Some(to), vec![], headers, Bytes::new())
            .await?;
        let (st, b) = self.collect(res).await?;
        if !st.is_success() || b.windows(7).any(|w| w == b"<Error>") {
            return Err(unexpected("copy", st, &b));
        }
        Ok(())
    }

    /// One request, with one time limit for the whole answer: the collector's
    /// caller waits for it. The kind of the error says whether the object may
    /// still go: a store that failed may have done so half way, and a proxy
    /// may have passed the request on.
    async fn delete_object(&self, object: &str) -> Result<(), BlobError> {
        let unanswered =
            |e: String| BlobError::Io(io::Error::new(io::ErrorKind::ConnectionAborted, e));
        let limit = self.cfg.request_timeout;
        let (st, b) = tokio::time::timeout(limit, async {
            let res = self
                .send("DELETE", Some(object), vec![], vec![], Bytes::new())
                .await?;
            self.collect(res)
                .await
                .map_err(|e| unanswered(e.to_string()))
        })
        .await
        .map_err(|_| BlobError::Io(stalled(limit)))??;
        if st.is_success() || st == StatusCode::NOT_FOUND {
            return Ok(());
        }
        let e = unexpected("DELETE", st, &b);
        Err(match st {
            StatusCode::INTERNAL_SERVER_ERROR
            | StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE => unanswered(e.to_string()),
            _ => e,
        })
    }

    /// A ranged read of `[from, to)` as a response; `None` for a missing
    /// object. Returns the response with its total size and first byte.
    async fn ranged(
        &self,
        object: &str,
        from: u64,
        to: u64,
    ) -> Result<Option<(Response<Incoming>, u64, u64)>, BlobError> {
        let res = self
            .send(
                "GET",
                Some(object),
                vec![],
                vec![("range".into(), format!("bytes={from}-{}", to - 1))],
                Bytes::new(),
            )
            .await?;
        match res.status() {
            StatusCode::NOT_FOUND => {
                let (_, b) = self.collect(res).await?;
                absent(&b)?;
                Ok(None)
            }
            StatusCode::PARTIAL_CONTENT => {
                let cr = res
                    .headers()
                    .get("content-range")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.strip_prefix("bytes "))
                    .ok_or_else(|| io_err("object store sent no content range"))?;
                let (span, total) = cr
                    .split_once('/')
                    .ok_or_else(|| io_err("bad content range"))?;
                let first = span
                    .split_once('-')
                    .and_then(|(a, _)| a.parse::<u64>().ok())
                    .ok_or_else(|| io_err("bad content range"))?;
                let total = total
                    .parse::<u64>()
                    .map_err(|_| io_err("bad content range"))?;
                Ok(Some((res, total, first)))
            }
            s => {
                let (st, b) = self.collect(res).await?;
                let _ = s;
                Err(unexpected("GET", st, &b))
            }
        }
    }

    /// The bytes of `[from, to)` of an object with its total size.
    async fn fetch(
        &self,
        object: &str,
        from: u64,
        to: u64,
    ) -> Result<Option<(Vec<u8>, u64)>, BlobError> {
        let Some((res, total, _)) = self.ranged(object, from, to).await? else {
            return Ok(None);
        };
        let mut body = res.into_body();
        let mut bytes = Vec::new();
        while let Some(d) = next_data(&mut body, self.cfg.request_timeout).await? {
            bytes.extend_from_slice(&d);
        }
        Ok(Some((bytes, total)))
    }

    async fn put(
        &self,
        body: BlobBody,
        max: u64,
        exact: Option<u64>,
    ) -> Result<BlobPut, BlobError> {
        self.put_to(None, body, max, exact).await
    }

    /// Stores an archive under a name the caller chose, in the archive space.
    async fn put_archive(
        &self,
        key: &str,
        body: BlobBody,
        max: u64,
        exact: Option<u64>,
    ) -> Result<BlobPut, BlobError> {
        if !valid_key(key) {
            return Err(BlobError::BadKey);
        }
        self.put_to(
            Some((key.to_owned(), self.archive_object(key))),
            body,
            max,
            exact,
        )
        .await
    }

    /// The upload: `fixed` is `(key, object)` for a name chosen up front,
    /// which a multipart upload then completes directly (no copy, so no
    /// 5 GiB limit); otherwise the name is the content's hash, known only at
    /// the end, so a large body goes to `tmp/` first and is copied.
    async fn put_to(
        &self,
        fixed: Option<(String, String)>,
        mut body: BlobBody,
        max: u64,
        exact: Option<u64>,
    ) -> Result<BlobPut, BlobError> {
        let mut enc = self.crypto.as_ref().map(|c| c.encryptor()).transpose()?;
        let part = self.part_for(exact);
        let mut buf: Vec<u8> = Vec::new();
        // What the store will hold: the sealed object when encrypting, a
        // little larger than the plaintext.
        let mut stored_bytes = 0u64;
        if let Some(e) = &enc {
            buf.extend_from_slice(e.header());
            stored_bytes += e.header().len() as u64;
        }
        let mut hasher = Sha256::new();
        let mut size = 0u64;
        let mut head = Vec::new();
        // (temporary object, upload id, part tags)
        let mut multipart: Option<(String, String, Vec<String>)> = None;
        let result: Result<(), BlobError> = async {
            while let Some(chunk) = body.next().await {
                let chunk = chunk?;
                size += chunk.len() as u64;
                if size > max || exact.is_some_and(|e| size > e) {
                    return Err(BlobError::TooLarge);
                }
                if head.len() < HEAD_BYTES {
                    let take = (HEAD_BYTES - head.len()).min(chunk.len());
                    head.extend_from_slice(&chunk[..take]);
                }
                hasher.update(&chunk);
                match &mut enc {
                    Some(e) => {
                        let sealed = e.push(&chunk);
                        stored_bytes += sealed.len() as u64;
                        buf.extend_from_slice(&sealed);
                    }
                    None => {
                        stored_bytes += chunk.len() as u64;
                        buf.extend_from_slice(&chunk);
                    }
                }
                while buf.len() >= part {
                    let rest = buf.split_off(part);
                    let data = Bytes::from(std::mem::replace(&mut buf, rest));
                    if multipart.is_none() {
                        let tmp = match &fixed {
                            Some((_, object)) => object.clone(),
                            None => self.tmp_key(),
                        };
                        let id = self.start_multipart(&tmp).await?;
                        multipart = Some((tmp, id, vec![]));
                    }
                    let (tmp, id, tags) = multipart.as_mut().expect("started above");
                    let etag = self.upload_part(tmp, id, tags.len() + 1, data).await?;
                    tags.push(etag);
                }
            }
            if exact.is_some_and(|e| size != e) {
                return Err(BlobError::SizeMismatch);
            }
            if let Some(e) = enc.take() {
                let tail = e.finish();
                stored_bytes += tail.len() as u64;
                buf.extend_from_slice(&tail);
            }
            Ok(())
        }
        .await;
        if let Err(e) = result {
            if let Some((tmp, id, _)) = &multipart {
                self.abort(tmp, id).await;
            }
            return Err(e);
        }
        let (key, dest) = match &fixed {
            Some((k, object)) => (k.clone(), object.clone()),
            None => {
                let key = crate::auth::tokens::hex(&hasher.finalize());
                let dest = self.object_key(&self.name_of(&key)?);
                (key, dest)
            }
        };
        let stored: Result<(), BlobError> = async {
            match &mut multipart {
                None => {
                    self.put_object(&dest, Bytes::from(std::mem::take(&mut buf)))
                        .await
                }
                Some((tmp, id, tags)) => {
                    if !buf.is_empty() {
                        let etag = self
                            .upload_part(
                                tmp,
                                id,
                                tags.len() + 1,
                                Bytes::from(std::mem::take(&mut buf)),
                            )
                            .await?;
                        tags.push(etag);
                    }
                    self.complete(tmp, id, tags).await?;
                    // The multipart upload is complete from here on.
                    if fixed.is_some() {
                        multipart = None;
                        return Ok(());
                    }
                    let copied = match self.copy(tmp, &dest).await {
                        Err(e) if stored_bytes > self.cfg.copy_limit => Err(io_err(format!(
                            "the stored file of {stored_bytes} bytes is larger than one copy \
                             of the object store takes (limit {} bytes, 5 GiB on S3): {e}",
                            self.cfg.copy_limit
                        ))),
                        r => r,
                    };
                    let _ = self.delete_object(tmp).await;
                    multipart = None;
                    copied
                }
            }
        }
        .await;
        if let Err(e) = stored {
            if let Some((tmp, id, _)) = &multipart {
                self.abort(tmp, id).await;
            }
            return Err(e);
        }
        Ok(BlobPut { key, size, head })
    }

    /// Opens a writer that sends an archive's bytes as multipart parts to its
    /// final object as they arrive. Nothing is visible until the upload
    /// completes.
    async fn open_archive_writer(
        self: &Arc<Self>,
        key: &str,
        max: u64,
    ) -> Result<S3ArchiveWriter, BlobError> {
        if !valid_key(key) {
            return Err(BlobError::BadKey);
        }
        let enc = self.crypto.as_ref().map(|c| c.encryptor()).transpose()?;
        let mut buf = Vec::new();
        if let Some(e) = &enc {
            buf.extend_from_slice(e.header());
        }
        Ok(S3ArchiveWriter {
            inner: self.clone(),
            key: key.to_owned(),
            object: self.archive_object(key),
            max,
            part: self.part_for(Some(max)),
            buf,
            enc,
            size: 0,
            head: Vec::new(),
            multipart: None,
        })
    }

    async fn get_plain(
        &self,
        object: &str,
        range: Option<(u64, u64)>,
    ) -> Result<Option<BlobRead>, BlobError> {
        let (res, total, start, end) = match range {
            None => {
                // Whole object: a plain GET.
                let res = self
                    .send("GET", Some(object), vec![], vec![], Bytes::new())
                    .await?;
                match res.status() {
                    StatusCode::NOT_FOUND => {
                        let (_, b) = self.collect(res).await?;
                        absent(&b)?;
                        return Ok(None);
                    }
                    s if s.is_success() => {
                        let total = res
                            .headers()
                            .get("content-length")
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| v.parse::<u64>().ok())
                            .ok_or_else(|| io_err("object store sent no size"))?;
                        (res, total, 0, total)
                    }
                    s => {
                        let (_, b) = self.collect(res).await?;
                        return Err(unexpected("GET", s, &b));
                    }
                }
            }
            Some((s, e)) => {
                if e <= s {
                    let Some(total) = self.head(object).await? else {
                        return Ok(None);
                    };
                    let at = s.min(total);
                    return Ok(Some(BlobRead {
                        total,
                        start: at,
                        end: at,
                        body: Box::pin(futures_util::stream::empty()),
                    }));
                }
                match self.ranged(object, s, e).await {
                    Ok(None) => return Ok(None),
                    Ok(Some((res, total, first))) => {
                        let len = res
                            .headers()
                            .get("content-length")
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| v.parse::<u64>().ok())
                            .ok_or_else(|| io_err("object store sent no size"))?;
                        (res, total, first, first + len)
                    }
                    Err(e) => {
                        // A start past the end is answered with 416; answer
                        // like the disk store does, with an empty range.
                        if let Some(total) = self.head(object).await?
                            && s >= total
                        {
                            return Ok(Some(BlobRead {
                                total,
                                start: total,
                                end: total,
                                body: Box::pin(futures_util::stream::empty()),
                            }));
                        }
                        return Err(e);
                    }
                }
            }
        };
        let limit = self.cfg.request_timeout;
        // An error ends the stream and drops the body, and with it the connection.
        let stream = futures_util::stream::unfold(Some(res.into_body()), move |b| async move {
            let mut b = b?;
            match next_data(&mut b, limit).await {
                Ok(d) => d.map(|d| (Ok(d), Some(b))),
                Err(e) => Some((Err(e), None)),
            }
        });
        Ok(Some(BlobRead {
            total,
            start,
            end,
            body: Box::pin(stream),
        }))
    }

    /// A sealed object: the header says how to decrypt; only the chunks the
    /// range covers are fetched (several per request).
    async fn get_sealed(
        self: &Arc<Self>,
        crypto: &BlobCrypto,
        object: &str,
        range: Option<(u64, u64)>,
    ) -> Result<Option<BlobRead>, BlobError> {
        let Some((header, file_len)) = self.fetch(object, 0, seal::HEADER_LEN as u64).await? else {
            return Ok(None);
        };
        if header.len() != seal::HEADER_LEN {
            return Err(damaged("truncated encrypted blob").into());
        }
        let dec = crypto.decryptor(&header)?;
        let total = dec.plain_len(file_len)?;
        let (start, end) = match range {
            Some((s, e)) => (s.min(total), e.min(total)),
            None => (0, total),
        };
        let end = end.max(start);
        let chunk = dec.chunk();
        struct State {
            inner: Arc<Inner>,
            object: String,
            dec: seal::Decryptor,
            file_len: u64,
            index: u64,
            skip: usize,
            left: u64,
            window: std::collections::VecDeque<Bytes>,
        }
        // How many chunks one request fetches (bounds memory: about 1 MiB).
        const WINDOW: u64 = 16;
        let st = State {
            inner: self.clone(),
            object: object.to_owned(),
            dec,
            file_len,
            index: start / chunk,
            skip: (start % chunk) as usize,
            left: end - start,
            window: Default::default(),
        };
        async fn step(st: &mut State) -> io::Result<Bytes> {
            if st.window.is_empty() {
                let n = st.dec.chunks(st.file_len).map_err(io::Error::other)?;
                let last_index = (st.index + WINDOW).min(n) - 1;
                let (off, _, _) = st
                    .dec
                    .locate(st.index, st.file_len)
                    .map_err(io::Error::other)?;
                let (loff, llen, _) = st
                    .dec
                    .locate(last_index, st.file_len)
                    .map_err(io::Error::other)?;
                let to = loff + llen as u64;
                let (bytes, _) = st
                    .inner
                    .fetch(&st.object, off, to)
                    .await
                    .map_err(|e| match e {
                        BlobError::Io(e) => e,
                        e => io::Error::other(e),
                    })?
                    .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
                if bytes.len() as u64 != to - off {
                    return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
                }
                let mut at = 0usize;
                for i in st.index..=last_index {
                    let (_, len, last) = st.dec.locate(i, st.file_len).map_err(io::Error::other)?;
                    let plain = st
                        .dec
                        .open(i, last, &bytes[at..at + len])
                        .map_err(|_| damaged("an encrypted blob failed authentication"))?;
                    at += len;
                    st.window.push_back(Bytes::from(plain));
                }
            }
            let plain = st.window.pop_front().expect("filled above");
            let from = st.skip.min(plain.len());
            let take = ((plain.len() - from) as u64).min(st.left) as usize;
            st.skip = 0;
            st.index += 1;
            st.left -= take as u64;
            if take == 0 && st.left > 0 {
                return Err(damaged("damaged encrypted blob"));
            }
            Ok(plain.slice(from..from + take))
        }
        let mut st = st;
        // Decrypt the first chunks before answering, so a wrong key or a
        // damaged object is an error here and not a truncated download.
        let first = if st.left > 0 {
            Some(step(&mut st).await.map_err(BlobError::Io)?)
        } else {
            None
        };
        let rest = futures_util::stream::unfold(st, |mut st| async move {
            if st.left == 0 {
                return None;
            }
            let r = step(&mut st).await;
            if r.is_err() {
                st.left = 0;
            }
            Some((r, st))
        });
        let body = futures_util::stream::iter(first.map(Ok)).chain(rest);
        Ok(Some(BlobRead {
            total,
            start,
            end,
            body: Box::pin(body),
        }))
    }

    async fn get(
        self: &Arc<Self>,
        key: &str,
        range: Option<(u64, u64)>,
    ) -> Result<BlobRead, BlobError> {
        if !valid_key(key) {
            return Err(BlobError::BadKey);
        }
        let mut unclear = false;
        if let Some(c) = &self.crypto {
            let object = self.object_key(&c.name_of(key)?);
            match self.get_sealed(c, &object, range).await {
                Ok(Some(r)) => return Ok(r),
                Ok(None) => {}
                Err(BlobError::Uncertain) => unclear = true,
                Err(e) => return Err(e),
            }
        }
        // Written before encryption was turned on: the plain name.
        let object = self.object_key(key);
        match self.get_plain(&object, range).await {
            Ok(Some(r)) => Ok(r),
            Ok(None) if unclear => Err(BlobError::Uncertain),
            Ok(None) => Err(BlobError::NotFound),
            Err(e) => Err(e),
        }
    }

    async fn get_archive(
        self: &Arc<Self>,
        key: &str,
        range: Option<(u64, u64)>,
    ) -> Result<BlobRead, BlobError> {
        if !valid_key(key) {
            return Err(BlobError::BadKey);
        }
        let object = self.archive_object(key);
        let mut unclear = false;
        if let Some(c) = &self.crypto {
            match self.get_sealed(c, &object, range).await {
                Ok(Some(r)) => return Ok(r),
                Ok(None) => {}
                Err(BlobError::Uncertain) => unclear = true,
                Err(e) => return Err(e),
            }
        }
        match self.get_plain(&object, range).await {
            Ok(Some(r)) => Ok(r),
            Ok(None) if unclear => Err(BlobError::Uncertain),
            Ok(None) => Err(BlobError::NotFound),
            Err(e) => Err(e),
        }
    }

    async fn delete_archive(&self, key: &str) -> Result<(), BlobError> {
        if !valid_key(key) {
            return Err(BlobError::BadKey);
        }
        self.delete_object(&self.archive_object(key)).await
    }

    async fn delete(&self, key: &str) -> Result<(), BlobError> {
        if !valid_key(key) {
            return Err(BlobError::BadKey);
        }
        self.delete_object(&self.object_key(key)).await?;
        if self.crypto.is_some() {
            self.delete_object(&self.object_key(&self.name_of(key)?))
                .await?;
        }
        Ok(())
    }

    async fn exists(&self, key: &str) -> Result<bool, BlobError> {
        if !valid_key(key) {
            return Err(BlobError::BadKey);
        }
        if self.head(&self.object_key(key)).await?.is_some() {
            return Ok(true);
        }
        if self.crypto.is_some() {
            return Ok(self
                .head(&self.object_key(&self.name_of(key)?))
                .await?
                .is_some());
        }
        Ok(false)
    }
}

/// A streaming archive writer for S3: bytes become multipart parts at the
/// archive's final object as soon as a part is full. Memory is one part.
struct S3ArchiveWriter {
    inner: Arc<Inner>,
    key: String,
    object: String,
    max: u64,
    part: usize,
    buf: Vec<u8>,
    enc: Option<seal::Encryptor>,
    size: u64,
    head: Vec<u8>,
    /// `(object, upload id, part tags)` once a multipart upload started.
    multipart: Option<(String, String, Vec<String>)>,
}

impl S3ArchiveWriter {
    async fn write_chunk(&mut self, chunk: &[u8]) -> Result<(), BlobError> {
        self.size += chunk.len() as u64;
        if self.size > self.max {
            return Err(BlobError::TooLarge);
        }
        if self.head.len() < HEAD_BYTES {
            let take = (HEAD_BYTES - self.head.len()).min(chunk.len());
            self.head.extend_from_slice(&chunk[..take]);
        }
        match &mut self.enc {
            Some(e) => {
                let sealed = e.push(chunk);
                self.buf.extend_from_slice(&sealed);
            }
            None => self.buf.extend_from_slice(chunk),
        }
        let part = self.part;
        while self.buf.len() >= part {
            let rest = self.buf.split_off(part);
            let data = Bytes::from(std::mem::replace(&mut self.buf, rest));
            self.put_part(data).await?;
        }
        Ok(())
    }

    async fn put_part(&mut self, data: Bytes) -> Result<(), BlobError> {
        if self.multipart.is_none() {
            let id = self.inner.start_multipart(&self.object).await?;
            self.multipart = Some((self.object.clone(), id, vec![]));
        }
        let (object, id, tags) = self.multipart.as_mut().expect("started above");
        let n = tags.len() + 1;
        let etag = self.inner.upload_part(object, id, n, data).await?;
        tags.push(etag);
        Ok(())
    }
}

impl<'a> ArchiveWriter<'a> for S3ArchiveWriter {
    fn write<'b>(&'b mut self, chunk: &'b [u8]) -> BoxFuture<'b, Result<(), BlobError>> {
        Box::pin(self.write_chunk(chunk))
    }

    fn finish(self: Box<Self>) -> BoxFuture<'a, Result<BlobPut, BlobError>> {
        Box::pin(async move {
            let mut me = *self;
            if let Some(e) = me.enc.take() {
                let tail = e.finish();
                me.buf.extend_from_slice(&tail);
            }
            match me.multipart.take() {
                None => {
                    let body = Bytes::from(std::mem::take(&mut me.buf));
                    me.inner.put_object(&me.object, body).await?;
                }
                Some((object, id, mut tags)) => {
                    let result: Result<(), BlobError> = async {
                        if !me.buf.is_empty() {
                            let body = Bytes::from(std::mem::take(&mut me.buf));
                            let etag = me
                                .inner
                                .upload_part(&object, &id, tags.len() + 1, body)
                                .await?;
                            tags.push(etag);
                        }
                        me.inner.complete(&object, &id, &tags).await
                    }
                    .await;
                    if let Err(e) = result {
                        me.inner.abort(&object, &id).await;
                        return Err(e);
                    }
                }
            }
            Ok(BlobPut {
                key: me.key,
                size: me.size,
                head: me.head,
            })
        })
    }

    fn abort(self: Box<Self>) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let me = *self;
            if let Some((object, id, _)) = me.multipart {
                me.inner.abort(&object, &id).await;
            }
        })
    }
}

impl BlobStore for S3BlobStore {
    fn put<'a>(
        &'a self,
        body: BlobBody,
        max: u64,
        exact: Option<u64>,
    ) -> BoxFuture<'a, Result<BlobPut, BlobError>> {
        Box::pin(async move { self.inner.put(body, max, exact).await })
    }

    fn get<'a>(
        &'a self,
        key: &'a str,
        range: Option<(u64, u64)>,
    ) -> BoxFuture<'a, Result<BlobRead, BlobError>> {
        Box::pin(async move { self.inner.get(key, range).await })
    }

    fn delete(&self, key: &str) -> Result<(), BlobError> {
        let key = key.to_owned();
        self.run_sync(move |i| async move { i.delete(&key).await })
    }

    fn exists(&self, key: &str) -> Result<bool, BlobError> {
        let key = key.to_owned();
        self.run_sync(move |i| async move { i.exists(&key).await })
    }

    fn put_archive<'a>(
        &'a self,
        key: &'a str,
        body: BlobBody,
        max: u64,
        exact: Option<u64>,
    ) -> BoxFuture<'a, Result<BlobPut, BlobError>> {
        Box::pin(async move { self.inner.put_archive(key, body, max, exact).await })
    }

    fn open_archive<'a>(
        &'a self,
        key: &'a str,
        max: u64,
    ) -> BoxFuture<'a, Result<Box<dyn ArchiveWriter<'a> + 'a>, BlobError>> {
        Box::pin(async move {
            let writer = self.inner.open_archive_writer(key, max).await?;
            Ok(Box::new(writer) as Box<dyn ArchiveWriter<'a> + 'a>)
        })
    }

    fn get_archive<'a>(
        &'a self,
        key: &'a str,
        range: Option<(u64, u64)>,
    ) -> BoxFuture<'a, Result<BlobRead, BlobError>> {
        Box::pin(async move { self.inner.get_archive(key, range).await })
    }

    fn delete_archive(&self, key: &str) -> Result<(), BlobError> {
        let key = key.to_owned();
        self.run_sync(move |i| async move { i.delete_archive(&key).await })
    }
}

/// Where blobs live (`blobs.backend`).
#[derive(Clone, Debug, Default)]
#[allow(clippy::large_enum_variant)] // built once at start-up
pub enum BlobsConfig {
    /// A directory tree under the data directory.
    #[default]
    Disk,
    S3(S3Config),
}
