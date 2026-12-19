//! Form client for the web-client API: POST, `token` field first, session cookie.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use reqwest::header::{CONTENT_TYPE, COOKIE, LOCATION, ORIGIN, RETRY_AFTER, USER_AGENT};
use serde::de::{DeserializeOwned, IgnoredAny};
use url::Url;

use backon::Retryable;

use crate::limit::Limiter;
use crate::method::{Method, Priority, Tier};
use crate::retry;
use crate::{ApiError, RateLimits, SessionCookie, XoxcToken};

/// The web-session API is the one a browser uses, so requests mimic the web
/// client's Chrome user agent on macOS.
pub const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36";

const ORIGIN_VALUE: &str = "https://app.slack.com";

/// Where the web client reads cached data (running huddles); one path per team.
pub const EDGE_BASE: &str = "https://edgeapi.slack.com/cache/";

#[derive(Debug, Clone)]
pub struct ClientConfig {
    pub api_base: Url,
    /// Edge cache API base (`https://edgeapi.slack.com/cache/`); `<team>/<path>` is appended.
    pub edge_base: Url,
    pub user_agent: String,
    pub timeout: Duration,
    pub limits: RateLimits,
    /// First retry delay; doubles (with jitter) up to 3 retries. A `Retry-After` replaces it.
    pub retry_base_delay: Duration,
    /// Hosts that may receive file requests with credentials.
    pub file_hosts: crate::FileHosts,
}

impl ClientConfig {
    /// `url` is the workspace (or Grid org) host; the API lives at `<origin>/api/`.
    pub fn for_workspace(url: &Url) -> ClientConfig {
        let mut api_base = url.clone();
        api_base.set_path("/api/");
        api_base.set_query(None);
        api_base.set_fragment(None);
        ClientConfig {
            api_base,
            edge_base: Url::parse(EDGE_BASE).expect("static url"),
            user_agent: DEFAULT_USER_AGENT.to_string(),
            timeout: Duration::from_secs(30),
            limits: RateLimits::default(),
            retry_base_delay: Duration::from_secs(1),
            file_hosts: crate::FileHosts::default(),
        }
    }
}

/// One file part of a multipart call.
#[derive(Clone, Debug)]
pub struct FilePart {
    /// The form field name.
    pub name: &'static str,
    pub file_name: String,
    pub mime: String,
    pub bytes: bytes::Bytes,
}

/// Retry policy of [`WebClient::call_ok`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Retry {
    /// Safe to repeat: retried on 429, 5xx and transport errors.
    Idempotent,
    /// Not safe to repeat: retried only on 429.
    Write,
}

#[derive(Clone)]
pub struct WebClient {
    pub(crate) http: reqwest::Client,
    pub(crate) cfg: ClientConfig,
    pub(crate) token: std::sync::Arc<XoxcToken>,
    pub(crate) cookie: std::sync::Arc<SessionCookie>,
    recorder: Option<std::sync::Arc<redact::record::Recorder>>,
    limiter: std::sync::Arc<Limiter>,
}

impl fmt::Debug for WebClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebClient")
            .field("api_base", &self.cfg.api_base.as_str())
            .field("credentials", &"REDACTED")
            .finish()
    }
}

pub(crate) fn transport(e: reqwest::Error) -> ApiError {
    let kind = if e.is_timeout() {
        "timeout"
    } else if e.is_connect() {
        "connect failed"
    } else if e.is_redirect() {
        "redirect"
    } else if e.is_decode() || e.is_body() {
        "body"
    } else {
        "request failed"
    };
    ApiError::Transport(kind.to_string())
}

/// A team id: `T` or `E` and upper-case alphanumerics, nothing that is special in a URL.
fn is_team_id(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some('T' | 'E' | 'W'))
        && s.len() > 1
        && c.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

fn ms_since(t: std::time::Instant) -> u64 {
    u64::try_from(t.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Where the time of one write call went, summed over its attempts.
#[derive(Default)]
struct WriteTiming {
    limiter_ms: AtomicU64,
    http_ms: AtomicU64,
    attempts: AtomicU64,
}

impl WriteTiming {
    /// One INFO line: `post timing: limiter_ms=.. http_ms=.. retries=.. wait_ms=.. total_ms=.. outcome=..`.
    /// `wait_ms` is the time spent between attempts (the server's 429 hold).
    fn log(&self, started: std::time::Instant, err: Option<&ApiError>) {
        let (limiter, http) = (
            self.limiter_ms.load(Ordering::Relaxed),
            self.http_ms.load(Ordering::Relaxed),
        );
        let total = ms_since(started);
        let attempts = self.attempts.load(Ordering::Relaxed);
        let outcome = match err {
            None => "ok",
            Some(ApiError::RateLimited { .. }) => "rate_limited",
            Some(ApiError::Transport(_)) => "transport",
            Some(ApiError::Http { .. }) => "http",
            Some(_) => "error",
        };
        log::info!(
            "post timing: limiter_ms={limiter} http_ms={http} retries={} wait_ms={} total_ms={total} outcome={outcome}",
            attempts.saturating_sub(1),
            total.saturating_sub(limiter + http),
        );
    }
}

/// The channel a post is rate limited under.
fn post_key<'a>(method: Method, params: &[(&str, &'a str)]) -> Option<&'a str> {
    if method.tier != Tier::PostMessage {
        return None;
    }
    params
        .iter()
        .find(|(k, _)| *k == "channel")
        .map(|(_, v)| *v)
}

/// The envelope fields of a reply. A key that repeats keeps its last value, and a
/// value of another type counts as absent.
#[derive(Default)]
struct Envelope {
    ok: bool,
    error: Option<String>,
    needed: Option<String>,
}

/// What [`Scan`] found: the scalars an envelope field can hold, or the envelope.
enum Seen {
    Bool(bool),
    Str(String),
    Envelope(Envelope),
    Other,
}

impl Seen {
    fn into_str(self) -> Option<String> {
        match self {
            Seen::Str(s) => Some(s),
            _ => None,
        }
    }
}

/// Reads one JSON value of any shape without building it. With `envelope`, an object
/// gives its envelope fields; everything else nested is skipped.
#[derive(Clone, Copy)]
struct Scan {
    envelope: bool,
}

impl<'de> serde::de::DeserializeSeed<'de> for Scan {
    type Value = Seen;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Seen, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for Scan {
    type Value = Seen;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any value")
    }
    fn visit_bool<E>(self, v: bool) -> Result<Seen, E> {
        Ok(Seen::Bool(v))
    }
    fn visit_str<E>(self, v: &str) -> Result<Seen, E> {
        Ok(Seen::Str(v.to_string()))
    }
    fn visit_i64<E>(self, _: i64) -> Result<Seen, E> {
        Ok(Seen::Other)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Seen, E> {
        Ok(Seen::Other)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Seen, E> {
        Ok(Seen::Other)
    }
    fn visit_unit<E>(self) -> Result<Seen, E> {
        Ok(Seen::Other)
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut a: A) -> Result<Seen, A::Error> {
        while a.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Seen::Other)
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut a: A) -> Result<Seen, A::Error> {
        if !self.envelope {
            while a.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            return Ok(Seen::Other);
        }
        let mut env = Envelope::default();
        let field = Scan { envelope: false };
        while let Some(key) = a.next_key::<std::borrow::Cow<'de, str>>()? {
            match &*key {
                "ok" => env.ok = matches!(a.next_value_seed(field)?, Seen::Bool(true)),
                "error" => env.error = a.next_value_seed(field)?.into_str(),
                "needed" => env.needed = a.next_value_seed(field)?.into_str(),
                _ => {
                    a.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(Seen::Envelope(env))
    }
}

fn envelope_of(bytes: &[u8]) -> Result<Envelope, serde_json::Error> {
    use serde::de::DeserializeSeed;
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let seen = Scan { envelope: true }.deserialize(&mut de)?;
    de.end()?;
    Ok(match seen {
        Seen::Envelope(env) => env,
        _ => Envelope::default(),
    })
}

/// Decodes a web-API reply: the `ok`/`error` envelope (with the `ratelimited` and
/// `invalid_auth` mappings), then the typed body. Shared by the token and cookie calls.
///
/// Both passes read the bytes directly: the first skips everything but the envelope,
/// the second fills the type. Neither builds a JSON tree, so raw fields are slices of
/// the reply as sent.
pub(crate) fn decode_response<R: DeserializeOwned>(
    method: &'static str,
    bytes: &[u8],
    retry_after: Duration,
) -> Result<R, ApiError> {
    let decode = |message: String| ApiError::Decode {
        method,
        pointer: String::new(),
        message,
    };
    let env = envelope_of(bytes).map_err(|e| decode(e.to_string()))?;
    if !env.ok {
        let error = env.error.unwrap_or_else(|| "unknown_error".to_string());
        if error == "ratelimited" {
            return Err(ApiError::RateLimited { retry_after });
        }
        if error == "invalid_auth" {
            return Err(ApiError::InvalidAuth);
        }
        return Err(ApiError::Slack {
            method,
            error,
            needed: env.needed,
        });
    }
    let mut de = serde_json::Deserializer::from_slice(bytes);
    serde_path_to_error::deserialize(&mut de).map_err(|e| {
        let inner = e.inner();
        // The parser adds where in the reply it stopped; the pointer already says.
        let raw = inner.to_string();
        let at = format!(" at line {} column {}", inner.line(), inner.column());
        ApiError::Decode {
            method,
            pointer: pointer_of(&e.path().to_string()),
            message: decode_message(raw.strip_suffix(&at).unwrap_or(&raw)),
        }
    })
}

/// A serde message without the value it quotes. serde embeds the offending value
/// (`invalid type: string "<content>", expected u64`), which can be message text or a
/// token, and `ApiError` messages hold no content. What stays is the kind and the
/// `, expected ...` tail, both of which come from our own types.
fn decode_message(raw: &str) -> String {
    // These name only a field of the target struct.
    if raw.starts_with("missing field `") || raw.starts_with("duplicate field `") {
        return raw.to_string();
    }
    const KINDS: [&str; 5] = [
        "invalid type",
        "invalid value",
        "invalid length",
        "unknown variant",
        "unknown field",
    ];
    let Some(kind) = KINDS.iter().find(|k| raw.starts_with(**k)) else {
        return "invalid data".to_string();
    };
    // These two endings have no `expected` tail, so one found in them is the value's.
    if raw.ends_with(", there are no variants") || raw.ends_with(", there are no fields") {
        return (*kind).to_string();
    }
    // The last one: the value comes before the tail and may hold the same words.
    match raw.rfind(", expected ") {
        Some(at) => format!("{kind}{}", &raw[at..]),
        None => (*kind).to_string(),
    }
}

fn pointer_of(path: &str) -> String {
    if path == "." || path.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    for seg in path.replace('[', ".").replace(']', "").split('.') {
        if !seg.is_empty() {
            out.push('/');
            out.push_str(seg);
        }
    }
    out
}

impl WebClient {
    pub fn new(
        cfg: ClientConfig,
        token: XoxcToken,
        cookie: SessionCookie,
    ) -> Result<WebClient, ApiError> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(cfg.timeout)
            .build()
            .map_err(transport)?;
        let limiter = std::sync::Arc::new(Limiter::new(cfg.limits));
        Ok(WebClient {
            http,
            cfg,
            token: std::sync::Arc::new(token),
            cookie: std::sync::Arc::new(cookie),
            recorder: None,
            limiter,
        })
    }

    /// The session cookie this client authenticates with.
    pub fn session_cookie(&self) -> std::sync::Arc<SessionCookie> {
        self.cookie.clone()
    }

    /// Hand one exchange to the recorder; a success status waits for its body.
    fn record(
        &self,
        tap: &Option<(String, Vec<(String, String)>)>,
        status: u16,
        body: &str,
        skip: bool,
    ) {
        if skip {
            return;
        }
        if let (Some(rec), Some((url, form))) = (&self.recorder, tap) {
            let headers = [("origin".to_string(), ORIGIN_VALUE.to_string())];
            rec.record_http("POST", url, &headers, form, status, body);
        }
    }

    /// Record every exchange, redacted, through `recorder` (debug tooling).
    pub fn with_recorder(mut self, recorder: std::sync::Arc<redact::record::Recorder>) -> Self {
        self.recorder = Some(recorder);
        self
    }

    /// Rate limited by tier and priority, retried on transient failures.
    pub async fn call<R: DeserializeOwned>(
        &self,
        method: Method,
        params: &[(&str, &str)],
        prio: Priority,
    ) -> Result<R, ApiError> {
        let key = post_key(method, params);
        (|| async {
            self.limiter
                .acquire(method.name, method.tier, key, prio)
                .await;
            self.send(method, params)
                .await
                .inspect_err(|e| self.note_rate_limit(method, key, e))
        })
        .retry(retry::backoff(self.cfg.retry_base_delay))
        .when(retry::is_retryable)
        .adjust(retry::delay_for)
        .sleep(tokio::time::sleep)
        .await
    }

    /// Rate limited like [`call`](Self::call) but never retried: for best
    /// effort background calls that must not hold up or repeat.
    pub async fn call_once<R: DeserializeOwned>(
        &self,
        method: Method,
        params: &[(&str, &str)],
        prio: Priority,
    ) -> Result<R, ApiError> {
        self.limiter
            .acquire(method.name, method.tier, None, prio)
            .await;
        self.send(method, params)
            .await
            .inspect_err(|e| self.note_rate_limit(method, None, e))
    }

    /// For non-idempotent writes: rate limited, and retried only when the server answered
    /// 429 (so nothing was done). A timeout, transport failure or 5xx after the request went
    /// out is never resent, since the write may already have happened.
    pub async fn call_write<R: DeserializeOwned>(
        &self,
        method: Method,
        params: &[(&str, &str)],
        prio: Priority,
    ) -> Result<R, ApiError> {
        let key = post_key(method, params);
        let timing = WriteTiming::default();
        let started = std::time::Instant::now();
        let out = (|| async {
            let t = std::time::Instant::now();
            self.limiter
                .acquire(method.name, method.tier, key, prio)
                .await;
            timing.limiter_ms.fetch_add(ms_since(t), Ordering::Relaxed);
            let t = std::time::Instant::now();
            let r = self
                .send(method, params)
                .await
                .inspect_err(|e| self.note_rate_limit(method, key, e));
            timing.http_ms.fetch_add(ms_since(t), Ordering::Relaxed);
            timing.attempts.fetch_add(1, Ordering::Relaxed);
            r
        })
        .retry(retry::backoff(self.cfg.retry_base_delay))
        .when(|e| matches!(e, ApiError::RateLimited { .. }))
        .adjust(retry::delay_for)
        .sleep(tokio::time::sleep)
        .await;
        // Message posts only: phases and milliseconds, never text or ids.
        if method.tier == Tier::PostMessage {
            timing.log(started, out.as_ref().err());
        }
        out
    }

    /// A call whose reply carries nothing but `ok`. `retry` picks the policy explicitly:
    /// [`Retry::Idempotent`] for [`call`](Self::call), [`Retry::Write`] for
    /// [`call_write`](Self::call_write).
    pub(crate) async fn call_ok(
        &self,
        method: Method,
        params: &[(&str, &str)],
        prio: Priority,
        retry: Retry,
    ) -> Result<(), ApiError> {
        match retry {
            Retry::Idempotent => self.call::<IgnoredAny>(method, params, prio).await,
            Retry::Write => self.call_write::<IgnoredAny>(method, params, prio).await,
        }
        .map(|_| ())
    }

    /// A 429 holds the method that got it (server limits are per method).
    fn note_rate_limit(&self, method: Method, key: Option<&str>, e: &ApiError) {
        if let ApiError::RateLimited { retry_after } = e {
            self.limiter.penalize(method.name, key, *retry_after);
        }
    }

    /// POST to the edge cache API like the web client: a JSON body (sent as `text/plain`)
    /// carrying the `token`, at `<edge_base><team>/<path>`. Rate limited and retried like
    /// [`call`](Self::call).
    pub async fn edge_call<R: DeserializeOwned>(
        &self,
        method: Method,
        team: &str,
        path: &str,
        body: serde_json::Value,
        prio: Priority,
    ) -> Result<R, ApiError> {
        (|| async {
            self.limiter
                .acquire(method.name, method.tier, None, prio)
                .await;
            self.send_edge(method, team, path, &body)
                .await
                .inspect_err(|e| self.note_rate_limit(method, None, e))
        })
        .retry(retry::backoff(self.cfg.retry_base_delay))
        .when(retry::is_retryable)
        .adjust(retry::delay_for)
        .sleep(tokio::time::sleep)
        .await
    }

    async fn send_edge<R: DeserializeOwned>(
        &self,
        method: Method,
        team: &str,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<R, ApiError> {
        let bad = || ApiError::Config("bad edge base".to_string());
        // The team goes into the URL path: anything but a team id could change the host.
        if !is_team_id(team) {
            return Err(bad());
        }
        let mut url = self
            .cfg
            .edge_base
            .join(&format!("{team}/{path}"))
            .map_err(|_| bad())?;
        url.query_pairs_mut()
            .append_pair("_x_app_name", "client")
            .append_pair("_x_num_retries", "0");
        let mut payload = body.clone();
        if let Some(o) = payload.as_object_mut() {
            o.insert(
                "token".to_string(),
                serde_json::Value::String(self.token.expose().to_string()),
            );
        }
        let text = serde_json::to_string(&payload).map_err(|e| ApiError::Decode {
            method: method.name,
            pointer: String::new(),
            message: e.to_string(),
        })?;
        let tap = self.recorder.as_ref().map(|_| {
            let mut form = vec![("token".to_string(), self.token.expose().to_string())];
            form.push(("json".to_string(), body.to_string()));
            (url.to_string(), form)
        });
        let resp = self
            .http
            .post(url)
            .header(COOKIE, self.cookie.header_value())
            .header(ORIGIN, ORIGIN_VALUE)
            .header(USER_AGENT, &self.cfg.user_agent)
            .header(CONTENT_TYPE, "text/plain;charset=UTF-8")
            .body(text)
            .send()
            .await
            .map_err(transport)?;
        self.finish(resp, method, &tap).await
    }

    /// [`call_write`](Self::call_write) with one file part next to the form fields
    /// (the web client's photo upload). The bytes are shared, not copied per attempt.
    pub(crate) async fn call_write_file<R: DeserializeOwned>(
        &self,
        method: Method,
        params: &[(&str, &str)],
        file: &FilePart,
        prio: Priority,
    ) -> Result<R, ApiError> {
        (|| async {
            self.limiter
                .acquire(method.name, method.tier, None, prio)
                .await;
            self.send_with(method, params, Some(file))
                .await
                .inspect_err(|e| self.note_rate_limit(method, None, e))
        })
        .retry(retry::backoff(self.cfg.retry_base_delay))
        .when(|e| matches!(e, ApiError::RateLimited { .. }))
        .adjust(retry::delay_for)
        .sleep(tokio::time::sleep)
        .await
    }

    async fn send<R: DeserializeOwned>(
        &self,
        method: Method,
        params: &[(&str, &str)],
    ) -> Result<R, ApiError> {
        self.send_with(method, params, None).await
    }

    async fn send_with<R: DeserializeOwned>(
        &self,
        method: Method,
        params: &[(&str, &str)],
        file: Option<&FilePart>,
    ) -> Result<R, ApiError> {
        let url = self
            .cfg
            .api_base
            .join(method.name)
            .map_err(|_| ApiError::Config("bad api base".to_string()))?;
        let mut fields: Vec<(String, String)> =
            vec![("token".to_string(), self.token.expose().to_string())];
        fields.extend(params.iter().map(|(k, v)| (k.to_string(), v.to_string())));

        let tap = self
            .recorder
            .as_ref()
            .map(|_| (url.to_string(), fields.clone()));
        let req = self
            .http
            .post(url)
            .header(COOKIE, self.cookie.header_value())
            .header(ORIGIN, ORIGIN_VALUE)
            .header(USER_AGENT, &self.cfg.user_agent);
        let mut form = reqwest::multipart::Form::new();
        for (k, v) in fields {
            form = form.text(k, v);
        }
        if let Some(f) = file {
            let part = reqwest::multipart::Part::stream_with_length(
                reqwest::Body::from(f.bytes.clone()),
                f.bytes.len() as u64,
            )
            .file_name(f.file_name.clone())
            .mime_str(&f.mime)
            .map_err(|_| ApiError::Config("bad mime".to_string()))?;
            form = form.part(f.name, part);
        }
        let req = req.multipart(form);
        let resp = req.send().await.map_err(transport)?;
        self.finish(resp, method, &tap).await
    }

    /// Status, rate-limit and `ok` handling shared by the form and edge calls.
    async fn finish<R: DeserializeOwned>(
        &self,
        resp: reqwest::Response,
        method: Method,
        tap: &Option<(String, Vec<(String, String)>)>,
    ) -> Result<R, ApiError> {
        let status = resp.status();
        self.record(tap, status.as_u16(), "", status.is_success());
        if status.is_redirection() {
            let to_sign_in = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|l| l.contains("sign"));
            return Err(if to_sign_in {
                ApiError::InvalidAuth
            } else {
                ApiError::Http {
                    status: status.as_u16(),
                }
            });
        }
        let retry_after = retry::parse_retry_after(
            resp.headers()
                .get(RETRY_AFTER)
                .and_then(|v| v.to_str().ok()),
        );
        if status.as_u16() == 429 {
            return Err(ApiError::RateLimited { retry_after });
        }
        if !status.is_success() {
            return Err(ApiError::Http {
                status: status.as_u16(),
            });
        }

        let bytes = resp.bytes().await.map_err(transport)?;
        self.record(
            tap,
            status.as_u16(),
            &String::from_utf8_lossy(&bytes),
            false,
        );
        decode_response(method.name, &bytes, retry_after)
    }
}
