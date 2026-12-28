//! An in-process object store speaking enough of the S3 API for the blob
//! store: PUT (with copy source), GET with `Range`, HEAD, DELETE and
//! multipart upload. Every request is checked: the signature is recomputed
//! from what arrived (independently of the client's signer) and the body is
//! hashed and compared with `x-amz-content-sha256`; a mismatch is answered
//! with `403 SignatureDoesNotMatch`, as a real store does.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode};
use futures_util::StreamExt;
use hmac::{Hmac, KeyInit, Mac};
use server_http::blob::S3Config;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

pub const ACCESS: &str = "AKIATESTACCESS";
pub const SECRET: &str = "test/secret+key/for+the+fake";
pub const REGION: &str = "eu-test-1";
pub const BUCKET: &str = "parla-test";

#[derive(Default)]
struct State {
    objects: BTreeMap<String, Vec<u8>>,
    uploads: HashMap<String, (String, BTreeMap<u32, Vec<u8>>)>,
    next_upload: u64,
    requests: Vec<String>,
    rejected: u64,
    verified: u64,
    sse: Vec<String>,
    /// Parts but the last must be at least this big (a real store says 5 MiB).
    min_part: usize,
    virtual_host: bool,
    /// A copy of an object bigger than this is refused (a real store says
    /// 5 GiB); 0 means no limit.
    copy_limit: usize,
    /// Highest part number accepted (a real store says 10,000); 0 means no limit.
    max_parts: u32,
    /// How the bodies of successful answers to one method are sent.
    pace: Option<(Method, Pace)>,
    /// What happens to the requests of one method before they are handled.
    gate: Option<(Method, Gate)>,
    /// Requests a [`Gate::Hold`] has caught.
    held: usize,
    /// Every request with this method is answered with this status and error
    /// code (`None` for a body without one).
    refuse: Option<(Method, u16, Option<String>)>,
    /// A GET or HEAD for a missing object answers 404 with no body.
    missing_without_code: bool,
    /// Lets the halted bodies and the held requests go on.
    resume: Option<watch::Sender<bool>>,
    halted: Arc<AtomicUsize>,
}

#[derive(Clone)]
enum Gate {
    /// Not handled and not answered until the receiver says true; never
    /// handled when the client closes the connection first.
    Hold(watch::Receiver<bool>),
    /// `403` for the objects whose name ends so.
    Refuse(String),
}

#[derive(Clone)]
enum Pace {
    /// Half of the body, then nothing until the receiver says true.
    Halt(watch::Receiver<bool>),
    /// Ten pieces with this pause before each.
    Slow(Duration),
}

/// Counts a halted answer while its connection is open.
struct Halted(Arc<AtomicUsize>);

impl Halted {
    fn new(n: &Arc<AtomicUsize>) -> Self {
        n.fetch_add(1, Ordering::SeqCst);
        Self(n.clone())
    }
}

impl Drop for Halted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub struct FakeS3 {
    pub addr: SocketAddr,
    state: Arc<Mutex<State>>,
    /// Closing this stops the server thread (it runs on its own runtime, so
    /// a blocking call on the test's runtime cannot starve it).
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Drop for FakeS3 {
    fn drop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn mac(key: &[u8], data: &str) -> Vec<u8> {
    let mut m = <Hmac<Sha256> as KeyInit>::new_from_slice(key).unwrap();
    m.update(data.as_bytes());
    m.finalize().into_bytes().to_vec()
}

fn error(status: u16, code: &str) -> Response<Body> {
    Response::builder()
        .status(status)
        .body(Body::from(format!(
            "<?xml version=\"1.0\"?><Error><Code>{code}</Code><Message>{code}</Message></Error>"
        )))
        .unwrap()
}

/// Recomputes the signature of a received request. `None` when it is right.
fn check_signature(
    method: &Method,
    uri_path: &str,
    raw_query: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Option<&'static str> {
    let auth = headers.get("authorization")?.to_str().ok()?;
    let rest = auth.strip_prefix("AWS4-HMAC-SHA256 ")?;
    let field = |name: &str| {
        rest.split(',')
            .map(str::trim)
            .find_map(|p| p.strip_prefix(&format!("{name}=")))
            .map(str::to_owned)
    };
    let (Some(cred), Some(signed), Some(sig)) = (
        field("Credential"),
        field("SignedHeaders"),
        field("Signature"),
    ) else {
        return Some("AuthorizationHeaderMalformed");
    };
    let mut c = cred.split('/');
    let (ak, day, region, service, term) = (c.next(), c.next(), c.next(), c.next(), c.next());
    if ak != Some(ACCESS) {
        return Some("InvalidAccessKeyId");
    }
    if region != Some(REGION) || service != Some("s3") || term != Some("aws4_request") {
        return Some("AuthorizationHeaderMalformed");
    }
    let day = day.unwrap();
    let date = headers.get("x-amz-date")?.to_str().ok()?;
    if !date.starts_with(day) || date.len() != 16 {
        return Some("AuthorizationHeaderMalformed");
    }
    // The date must be close to now (a real store allows 15 minutes).
    let now = jiff::Timestamp::now()
        .strftime("%Y%m%dT%H%M%SZ")
        .to_string();
    let parse = |s: &str| jiff::civil::DateTime::strptime("%Y%m%dT%H%M%SZ", s).ok();
    let (Some(a), Some(b)) = (parse(date), parse(&now)) else {
        return Some("AuthorizationHeaderMalformed");
    };
    let skew = (a
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .ok()?
        .timestamp()
        .as_second()
        - b.to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .ok()?
            .timestamp()
            .as_second())
    .abs();
    if skew > 900 {
        return Some("RequestTimeTooSkewed");
    }
    let claimed = headers.get("x-amz-content-sha256")?.to_str().ok()?;
    if claimed != hex(&Sha256::digest(body)) {
        return Some("XAmzContentSHA256Mismatch");
    }
    // Canonical request from what arrived.
    let mut q: Vec<(&str, &str)> = raw_query
        .split('&')
        .filter(|s| !s.is_empty())
        .map(|p| p.split_once('=').unwrap_or((p, "")))
        .collect();
    q.sort();
    let canon_query = q
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let mut canon_headers = String::new();
    for name in signed.split(';') {
        let v = headers.get(name)?.to_str().ok()?.trim();
        canon_headers.push_str(&format!("{name}:{v}\n"));
    }
    let canonical =
        format!("{method}\n{uri_path}\n{canon_query}\n{canon_headers}\n{signed}\n{claimed}");
    let scope = format!("{day}/{REGION}/s3/aws4_request");
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{date}\n{scope}\n{}",
        hex(&Sha256::digest(canonical.as_bytes()))
    );
    let k = mac(format!("AWS4{SECRET}").as_bytes(), day);
    let k = mac(&k, REGION);
    let k = mac(&k, "s3");
    let k = mac(&k, "aws4_request");
    if hex(&mac(&k, &to_sign)) == sig {
        None
    } else {
        Some("SignatureDoesNotMatch")
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_value(raw: &str, name: &str) -> Option<String> {
    raw.split('&')
        .filter_map(|p| p.split_once('=').or(Some((p, ""))))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| percent_decode(v))
}

fn xml_all(body: &str, tag: &str) -> Vec<String> {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let mut out = vec![];
    let mut rest = body;
    while let Some(a) = rest.find(&open) {
        let from = a + open.len();
        let Some(b) = rest[from..].find(&close) else {
            break;
        };
        out.push(rest[from..from + b].to_owned());
        rest = &rest[from + b + close.len()..];
    }
    out
}

async fn handle(state: Arc<Mutex<State>>, req: Request<Body>) -> Response<Body> {
    let (parts, body) = req.into_parts();
    let body = axum::body::to_bytes(body, usize::MAX)
        .await
        .unwrap()
        .to_vec();
    let raw_query = parts.uri.query().unwrap_or("").to_owned();
    let raw_path = parts.uri.path().to_owned();
    let mut st = state.lock().unwrap();
    st.requests.push(format!(
        "{} {}{}",
        parts.method,
        raw_path,
        if raw_query.is_empty() {
            String::new()
        } else {
            format!("?{raw_query}")
        }
    ));
    if let Some(code) = check_signature(&parts.method, &raw_path, &raw_query, &parts.headers, &body)
    {
        st.rejected += 1;
        return error(403, code);
    }
    st.verified += 1;
    if let Some((_, status, code)) = st.refuse.as_ref().filter(|(m, _, _)| *m == parts.method) {
        return match code {
            Some(c) => error(*status, c),
            None => Response::builder()
                .status(*status)
                .body(Body::empty())
                .unwrap(),
        };
    }
    // Which bucket and key.
    let path = percent_decode(&raw_path);
    let key = if st.virtual_host {
        let host = parts
            .headers
            .get("host")
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        if !host.starts_with(&format!("{BUCKET}.")) {
            return error(404, "NoSuchBucket");
        }
        path.trim_start_matches('/').to_owned()
    } else {
        match path.strip_prefix(&format!("/{BUCKET}/")) {
            Some(k) => k.to_owned(),
            None => return error(404, "NoSuchBucket"),
        }
    };
    if let Some(v) = parts.headers.get("x-amz-server-side-encryption") {
        st.sse.push(v.to_str().unwrap_or("").to_owned());
    }
    let etag = |b: &[u8]| format!("\"{}\"", &hex(&Sha256::digest(b))[..32]);
    let ok = |b: Body| Response::builder().status(200).body(b).unwrap();
    match parts.method {
        Method::PUT => {
            if let Some(src) = parts.headers.get("x-amz-copy-source") {
                let src = percent_decode(src.to_str().unwrap_or(""));
                let Some(src_key) = src.strip_prefix(&format!("/{BUCKET}/")) else {
                    return error(404, "NoSuchBucket");
                };
                let Some(data) = st.objects.get(src_key).cloned() else {
                    return error(404, "NoSuchKey");
                };
                if st.copy_limit > 0 && data.len() > st.copy_limit {
                    return error(400, "InvalidRequest");
                }
                let tag = etag(&data);
                st.objects.insert(key, data);
                return ok(Body::from(format!(
                    "<CopyObjectResult><ETag>{tag}</ETag></CopyObjectResult>"
                )));
            }
            if let (Some(n), Some(id)) = (
                query_value(&raw_query, "partNumber"),
                query_value(&raw_query, "uploadId"),
            ) {
                if st.max_parts > 0 && n.parse::<u32>().unwrap_or(0) > st.max_parts {
                    return error(400, "InvalidArgument");
                }
                let Some((_, parts_map)) = st.uploads.get_mut(&id) else {
                    return error(404, "NoSuchUpload");
                };
                let tag = etag(&body);
                parts_map.insert(n.parse().unwrap(), body);
                return Response::builder()
                    .status(200)
                    .header("etag", tag)
                    .body(Body::empty())
                    .unwrap();
            }
            let tag = etag(&body);
            st.objects.insert(key, body);
            Response::builder()
                .status(200)
                .header("etag", tag)
                .body(Body::empty())
                .unwrap()
        }
        Method::POST => {
            if raw_query == "uploads" || raw_query == "uploads=" {
                st.next_upload += 1;
                let id = format!("upload-{}", st.next_upload);
                st.uploads
                    .insert(id.clone(), (key.clone(), BTreeMap::new()));
                return ok(Body::from(format!(
                    "<InitiateMultipartUploadResult><Bucket>{BUCKET}</Bucket><Key>{key}</Key><UploadId>{id}</UploadId></InitiateMultipartUploadResult>"
                )));
            }
            let Some(id) = query_value(&raw_query, "uploadId") else {
                return error(400, "InvalidRequest");
            };
            let Some((upload_key, have)) = st.uploads.get(&id).cloned() else {
                return error(404, "NoSuchUpload");
            };
            let xml = String::from_utf8_lossy(&body).into_owned();
            let numbers: Vec<u32> = xml_all(&xml, "PartNumber")
                .iter()
                .map(|n| n.parse().unwrap())
                .collect();
            let tags = xml_all(&xml, "ETag");
            if numbers.is_empty()
                || numbers.len() != tags.len()
                || numbers.windows(2).any(|w| w[0] >= w[1])
            {
                return error(400, "InvalidPartOrder");
            }
            let mut data = vec![];
            for (i, (n, t)) in numbers.iter().zip(&tags).enumerate() {
                let Some(part) = have.get(n) else {
                    return error(400, "InvalidPart");
                };
                if &etag(part) != t {
                    return error(400, "InvalidPart");
                }
                if i + 1 < numbers.len() && part.len() < st.min_part {
                    return error(400, "EntityTooSmall");
                }
                data.extend_from_slice(part);
            }
            st.uploads.remove(&id);
            st.objects.insert(upload_key.clone(), data);
            ok(Body::from(format!(
                "<CompleteMultipartUploadResult><Key>{upload_key}</Key></CompleteMultipartUploadResult>"
            )))
        }
        Method::DELETE => {
            if let Some(id) = query_value(&raw_query, "uploadId") {
                st.uploads.remove(&id);
            } else {
                st.objects.remove(&key);
            }
            Response::builder().status(204).body(Body::empty()).unwrap()
        }
        Method::GET | Method::HEAD => {
            let Some(data) = st.objects.get(&key) else {
                if st.missing_without_code {
                    let mut r = Response::new(Body::empty());
                    *r.status_mut() = StatusCode::NOT_FOUND;
                    return r;
                }
                return error(404, "NoSuchKey");
            };
            let total = data.len();
            let head = parts.method == Method::HEAD;
            let mut b = Response::builder()
                .header("etag", etag(data))
                .header("accept-ranges", "bytes");
            if let Some(r) = parts.headers.get("range").and_then(|r| r.to_str().ok()) {
                let spec = r.strip_prefix("bytes=").unwrap_or("");
                let (a, e) = spec.split_once('-').unwrap_or(("", ""));
                let (Ok(a), e) = (a.parse::<usize>(), e.parse::<usize>().ok()) else {
                    return error(416, "InvalidRange");
                };
                if a >= total {
                    return error(416, "InvalidRange");
                }
                let e = e.map_or(total - 1, |e| e.min(total - 1));
                let slice = data[a..=e].to_vec();
                b = b
                    .status(206)
                    .header("content-range", format!("bytes {a}-{e}/{total}"));
                return b
                    .header("content-length", slice.len())
                    .body(if head {
                        Body::empty()
                    } else {
                        Body::from(slice)
                    })
                    .unwrap();
            }
            b.status(200)
                .header("content-length", total)
                .body(if head {
                    Body::empty()
                } else {
                    Body::from(data.clone())
                })
                .unwrap()
        }
        _ => error(405, "MethodNotAllowed"),
    }
}

/// [`handle`], once the request got past the gate of its method, with the body
/// sent at the pace the test asked for.
async fn paced(state: Arc<Mutex<State>>, req: Request<Body>) -> Response<Body> {
    let method = req.method().clone();
    let gate = {
        let mut st = state.lock().unwrap();
        let gate = st.gate.clone().filter(|(m, _)| *m == method);
        if let Some((_, Gate::Hold(_))) = gate {
            st.held += 1;
        }
        gate.map(|(_, g)| (g, st.halted.clone()))
    };
    match gate {
        Some((Gate::Hold(mut go), halted)) => {
            let _open = Halted::new(&halted);
            let _ = go.wait_for(|on| *on).await;
        }
        Some((Gate::Refuse(name), _)) if req.uri().path().ends_with(&name) => {
            return error(403, "AccessDenied");
        }
        _ => {}
    }
    let res = handle(state.clone(), req).await;
    let (pace, halted) = {
        let st = state.lock().unwrap();
        (st.pace.clone(), st.halted.clone())
    };
    let Some((_, pace)) = pace.filter(|(m, _)| *m == method && res.status().is_success()) else {
        return res;
    };
    let (mut parts, body) = res.into_parts();
    let mut bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    if bytes.is_empty() {
        // A store may send a body where the client needs none.
        bytes = Bytes::from_static(b"<Result></Result>");
        if parts.status == 204 {
            parts.status = StatusCode::OK;
        }
    }
    parts
        .headers
        .insert("content-length", HeaderValue::from(bytes.len()));
    let body = match pace {
        Pace::Halt(mut go) => {
            let half = bytes.len() / 2;
            let (first, rest) = (bytes.slice(..half), bytes.slice(half..));
            let open = Halted::new(&halted);
            let rest = async move {
                let _open = open;
                let _ = go.wait_for(|on| *on).await;
                Ok::<_, std::io::Error>(rest)
            };
            Body::from_stream(
                futures_util::stream::iter([Ok(first)]).chain(futures_util::stream::once(rest)),
            )
        }
        Pace::Slow(gap) => {
            let pieces: Vec<Bytes> = bytes
                .chunks(bytes.len().div_ceil(10))
                .map(Bytes::copy_from_slice)
                .collect();
            Body::from_stream(
                futures_util::stream::iter(pieces).then(move |b| async move {
                    tokio::time::sleep(gap).await;
                    Ok::<_, std::io::Error>(b)
                }),
            )
        }
    };
    Response::from_parts(parts, body)
}

impl FakeS3 {
    pub async fn start() -> Self {
        Self::start_with(false, 0).await
    }

    /// `virtual_host`: buckets are addressed as `bucket.host`; `min_part`:
    /// the smallest part but the last that completes a multipart upload.
    pub async fn start_with(virtual_host: bool, min_part: usize) -> Self {
        Self::start_limited(virtual_host, min_part, 0, 0).await
    }

    /// [`start_with`](Self::start_with) plus the two limits a real store has:
    /// the largest object a copy accepts and the highest part number.
    pub async fn start_limited(
        virtual_host: bool,
        min_part: usize,
        copy_limit: usize,
        max_parts: u32,
    ) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(Mutex::new(State {
            virtual_host,
            min_part,
            copy_limit,
            max_parts,
            ..State::default()
        }));
        let st = state.clone();
        let app = axum::Router::new().fallback(move |req: Request<Body>| {
            let st = st.clone();
            async move { paced(st, req).await }
        });
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let std_listener = listener.into_std().unwrap();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(std_listener).unwrap();
                let _ = axum::serve(listener, app)
                    .with_graceful_shutdown(async {
                        let _ = stopped.await;
                    })
                    .await;
            });
        });
        Self {
            addr,
            state,
            stop: Some(stop),
        }
    }

    /// A store configuration that reaches this server.
    pub fn config(&self) -> S3Config {
        let virtual_host = self.state.lock().unwrap().virtual_host;
        let endpoint = if virtual_host {
            format!("http://s3.test:{}", self.addr.port())
        } else {
            format!("http://{}", self.addr)
        };
        let mut c = S3Config::new(endpoint, REGION, BUCKET, ACCESS, SECRET);
        c.path_style = !virtual_host;
        c.resolve_to = Some(self.addr);
        c
    }

    /// From now on the body of every successful answer to `method` stops
    /// halfway, with the connection open, until [`resume`](Self::resume).
    pub fn halt(&self, method: Method) {
        let (tx, rx) = watch::channel(false);
        let mut st = self.state.lock().unwrap();
        st.pace = Some((method, Pace::Halt(rx)));
        st.resume = Some(tx);
    }

    /// From now on every request with `method` is answered with `status`.
    pub fn refuse(&self, method: Method, status: u16) {
        self.refuse_code(method, status, Some("InternalError"));
    }

    /// From now on every request with `method` is answered with `status` and
    /// the XML error `code`; `None` sends the status with no body.
    pub fn refuse_code(&self, method: Method, status: u16, code: Option<&str>) {
        self.state.lock().unwrap().refuse = Some((method, status, code.map(str::to_owned)));
    }

    /// Replaces what is stored under `key`, as damage in the store would.
    pub fn overwrite(&self, key: &str, bytes: Vec<u8>) {
        self.state
            .lock()
            .unwrap()
            .objects
            .insert(key.to_owned(), bytes);
    }

    /// From now on a missing object (GET or HEAD) is answered with a 404 that
    /// has no body, as some stores do.
    pub fn missing_without_code(&self) {
        self.state.lock().unwrap().missing_without_code = true;
    }

    /// Removes what is stored under `key`.
    pub fn remove(&self, key: &str) {
        self.state.lock().unwrap().objects.remove(key);
    }

    /// From now on the body of every successful answer to `method` comes in
    /// ten pieces with `gap` before each.
    pub fn slow(&self, method: Method, gap: Duration) {
        self.state.lock().unwrap().pace = Some((method, Pace::Slow(gap)));
    }

    /// From now on no request of `method` is handled or answered until
    /// [`resume`](Self::resume).
    pub fn hold(&self, method: Method) {
        let (tx, rx) = watch::channel(false);
        let mut st = self.state.lock().unwrap();
        st.gate = Some((method, Gate::Hold(rx)));
        st.resume = Some(tx);
    }

    /// From now on requests of `method` for objects whose name ends with
    /// `name` are refused with `403`.
    pub fn refuse_object(&self, method: Method, name: &str) {
        self.state.lock().unwrap().gate = Some((method, Gate::Refuse(name.to_owned())));
    }

    /// Requests caught by [`hold`](Self::hold) so far.
    pub fn held(&self) -> usize {
        self.state.lock().unwrap().held
    }

    /// Answers normally again, and lets the halted bodies and the held
    /// requests end.
    pub fn resume(&self) {
        let mut st = self.state.lock().unwrap();
        st.pace = None;
        st.gate = None;
        st.refuse = None;
        if let Some(tx) = st.resume.take() {
            let _ = tx.send(true);
        }
    }

    /// Halted answers and held requests whose connection is still open.
    pub fn halted(&self) -> usize {
        self.state.lock().unwrap().halted.load(Ordering::SeqCst)
    }

    /// Whether the client closes the connection of every halted answer within
    /// ten seconds.
    pub async fn all_closed(&self) -> bool {
        for _ in 0..200 {
            if self.halted() == 0 {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    }

    pub fn object_keys(&self) -> Vec<String> {
        self.state.lock().unwrap().objects.keys().cloned().collect()
    }

    pub fn object(&self, key: &str) -> Option<Vec<u8>> {
        self.state.lock().unwrap().objects.get(key).cloned()
    }

    pub fn open_uploads(&self) -> usize {
        self.state.lock().unwrap().uploads.len()
    }

    pub fn requests(&self) -> Vec<String> {
        self.state.lock().unwrap().requests.clone()
    }

    /// (requests whose signature and body hash were right, requests refused).
    pub fn verdicts(&self) -> (u64, u64) {
        let s = self.state.lock().unwrap();
        (s.verified, s.rejected)
    }

    pub fn sse_values(&self) -> Vec<String> {
        self.state.lock().unwrap().sse.clone()
    }
}
