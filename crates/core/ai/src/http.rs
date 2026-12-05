//! The shared HTTP layer: one `reqwest` client per [`crate::client`], error
//! mapping, capped body reads and a line splitter for streamed answers.

use futures::StreamExt as _;
use reqwest::StatusCode;
use serde::de::DeserializeOwned;
use zeroize::Zeroizing;

use crate::{AiError, Backend, ClientConfig, Limits};

/// Longest single line of a streamed answer.
const MAX_LINE_BYTES: usize = 1024 * 1024;

pub(crate) struct Http {
    client: reqwest::Client,
    /// The endpoint without a trailing slash.
    base: String,
    api_key: Option<Zeroizing<String>>,
    backend: Backend,
    pub(crate) limits: Limits,
}

/// The API version header every Anthropic request carries.
const ANTHROPIC_VERSION: &str = "2023-06-01";

/// Largest error body read to tell a spent quota from other failures.
const MAX_ERROR_BYTES: usize = 16 * 1024;

impl Http {
    pub(crate) fn new(config: &ClientConfig) -> Result<Self, AiError> {
        let endpoint = config.endpoint.trim();
        let url = url::Url::parse(endpoint).map_err(|_| AiError::InvalidEndpoint)?;
        if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
            return Err(AiError::InvalidEndpoint);
        }
        let client = reqwest::Client::builder()
            .connect_timeout(config.limits.connect_timeout)
            .read_timeout(config.limits.stream_idle_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()
            .map_err(|_| AiError::InvalidEndpoint)?;
        Ok(Self {
            client,
            base: endpoint.trim_end_matches('/').to_owned(),
            api_key: config.api_key.clone(),
            backend: config.backend,
            limits: config.limits.clone(),
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn authorize(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let key = self.api_key.as_ref().filter(|k| !k.is_empty());
        match (self.backend, key) {
            (Backend::Anthropic, Some(key)) => req
                .header("x-api-key", key.as_str())
                .header("anthropic-version", ANTHROPIC_VERSION),
            (Backend::Anthropic, None) => req.header("anthropic-version", ANTHROPIC_VERSION),
            (Backend::Google, Some(key)) => req.header("x-goog-api-key", key.as_str()),
            (Backend::Google, None) => req,
            (_, Some(key)) => req.bearer_auth(key.as_str()),
            (_, None) => req,
        }
    }

    /// Whether a non-empty key is set.
    fn has_key(&self) -> bool {
        self.api_key.as_ref().is_some_and(|k| !k.is_empty())
    }

    /// A cloud API is never asked without a key: `Unauthorized` before any
    /// request.
    pub(crate) fn ready(&self) -> Result<(), AiError> {
        if self.backend.is_cloud() && !self.has_key() {
            Err(AiError::Unauthorized)
        } else {
            Ok(())
        }
    }

    pub(crate) fn get(&self, path: &str) -> reqwest::RequestBuilder {
        self.authorize(self.client.get(self.url(path)))
            .timeout(self.limits.request_timeout)
    }

    /// A POST with a whole-request timeout (`timed`) or only the idle read
    /// timeout (a streamed answer).
    pub(crate) fn post(
        &self,
        path: &str,
        body: &serde_json::Value,
        timed: bool,
    ) -> reqwest::RequestBuilder {
        let req = self.authorize(self.client.post(self.url(path)).json(body));
        if timed {
            req.timeout(self.limits.request_timeout)
        } else {
            req
        }
    }
}

/// Maps a transport failure to its kind.
pub(crate) fn transport(e: reqwest::Error) -> AiError {
    if e.is_timeout() && !e.is_connect() {
        AiError::Timeout
    } else if e.is_connect() || e.is_request() {
        AiError::NotReachable
    } else if e.is_timeout() {
        AiError::Timeout
    } else {
        AiError::BadResponse
    }
}

/// Sends `req`; a status other than success becomes an error. `model` is the
/// model the request names, for a 404 that means "no such model".
pub(crate) async fn send(
    req: reqwest::RequestBuilder,
    model: Option<&str>,
) -> Result<reqwest::Response, AiError> {
    let resp = req.send().await.map_err(transport)?;
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let retry = retry_after(&resp);
    if matches!(
        status,
        StatusCode::TOO_MANY_REQUESTS | StatusCode::BAD_REQUEST
    ) {
        match error_kind(resp).await {
            Some(BodyKind::Quota) => return Err(AiError::QuotaExceeded),
            Some(BodyKind::BadKey) => return Err(AiError::Unauthorized),
            None => {}
        }
    }
    Err(match (status, model) {
        (StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN, _) => AiError::Unauthorized,
        (StatusCode::NOT_FOUND, Some(model)) => AiError::ModelNotInstalled {
            model: model.to_owned(),
        },
        (StatusCode::PAYMENT_REQUIRED, _) => AiError::QuotaExceeded,
        (StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE, _) => {
            AiError::RateLimited { retry_after: retry }
        }
        // Anthropic's "overloaded".
        (s, _) if s.as_u16() == 529 => AiError::RateLimited { retry_after: retry },
        _ => AiError::BadResponse,
    })
}

/// The `retry-after` header in whole seconds, when the server sent one.
fn retry_after(resp: &reqwest::Response) -> Option<std::time::Duration> {
    let value = resp.headers().get(reqwest::header::RETRY_AFTER)?;
    let secs: u64 = value.to_str().ok()?.trim().parse().ok()?;
    Some(std::time::Duration::from_secs(secs.min(24 * 60 * 60)))
}

/// What an error body says, when it names one of the failures below.
enum BodyKind {
    /// The account's credit or quota is spent.
    Quota,
    /// The key is not valid (Gemini answers 400 for it).
    BadKey,
}

/// Reads what an error body says, by the error codes the cloud APIs use.
/// Only a small prefix is read, and nothing of it is kept.
async fn error_kind(mut resp: reqwest::Response) -> Option<BodyKind> {
    let mut body = Vec::new();
    while body.len() < MAX_ERROR_BYTES {
        match resp.chunk().await {
            Ok(Some(chunk)) => body.extend_from_slice(&chunk),
            _ => break,
        }
    }
    body.truncate(MAX_ERROR_BYTES);
    let text = String::from_utf8_lossy(&body).to_ascii_lowercase();
    const QUOTA: [&str; 3] = ["insufficient_quota", "credit balance", "billing"];
    if QUOTA.iter().any(|m| text.contains(m)) {
        Some(BodyKind::Quota)
    } else if text.contains("api_key_invalid") {
        Some(BodyKind::BadKey)
    } else {
        None
    }
}

/// Reads the whole body, at most `max` bytes, and parses it.
pub(crate) async fn json<T: DeserializeOwned>(
    mut resp: reqwest::Response,
    max: usize,
) -> Result<T, AiError> {
    if resp.content_length().is_some_and(|n| n > max as u64) {
        return Err(AiError::BadResponse);
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(transport)? {
        if body.len() + chunk.len() > max {
            return Err(AiError::BadResponse);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| AiError::BadResponse)
}

/// What a line parser makes of one line of a streamed answer.
pub(crate) enum Line {
    /// A piece of the answer (may be empty).
    Token(String),
    /// Nothing to report (a comment, a role-only delta, a blank line).
    Skip,
    /// The answer is complete.
    Done,
}

/// Splits a streamed body into lines and hands each to `parse`; yields the
/// tokens. Ends at `Done`, at the end of the body, or at the first error,
/// which is the last item. The total read is capped at `max_stream_bytes`.
pub(crate) fn lines(
    resp: reqwest::Response,
    limits: &Limits,
    parse: fn(&str) -> Result<Line, AiError>,
) -> crate::Tokens {
    struct State {
        resp: reqwest::Response,
        buf: Vec<u8>,
        read: usize,
        max: usize,
        ended: bool,
        parse: fn(&str) -> Result<Line, AiError>,
    }
    let state = State {
        resp,
        buf: Vec::new(),
        read: 0,
        max: limits.max_stream_bytes,
        ended: false,
        parse,
    };
    futures::stream::unfold(state, |mut s| async move {
        loop {
            if s.ended {
                return None;
            }
            // A whole line in the buffer: parse it.
            if let Some(pos) = s.buf.iter().position(|b| *b == b'\n') {
                let raw: Vec<u8> = s.buf.drain(..=pos).collect();
                let text = String::from_utf8_lossy(&raw);
                match (s.parse)(text.trim_end_matches(['\n', '\r'])) {
                    Ok(Line::Token(t)) if !t.is_empty() => return Some((Ok(t), s)),
                    Ok(Line::Token(_) | Line::Skip) => continue,
                    Ok(Line::Done) => return None,
                    Err(e) => {
                        s.ended = true;
                        return Some((Err(e), s));
                    }
                }
            }
            if s.buf.len() > MAX_LINE_BYTES {
                s.ended = true;
                return Some((Err(AiError::BadResponse), s));
            }
            match s.resp.chunk().await {
                Ok(Some(chunk)) => {
                    s.read += chunk.len();
                    if s.read > s.max {
                        s.ended = true;
                        return Some((Err(AiError::BadResponse), s));
                    }
                    s.buf.extend_from_slice(&chunk);
                }
                Ok(None) => {
                    // A last line without its newline still counts.
                    if s.buf.is_empty() {
                        return None;
                    }
                    s.buf.push(b'\n');
                }
                Err(e) => {
                    s.ended = true;
                    return Some((Err(transport(e)), s));
                }
            }
        }
    })
    .boxed()
}

/// What a stateful line parser makes of one line.
pub(crate) enum Step<T> {
    /// Items to yield now (may be none).
    Items(Vec<T>),
    /// The answer is complete.
    Done,
}

/// A line parser that keeps state between lines (a tool call streamed in
/// pieces) and may hold items until the answer ends.
pub(crate) trait Parse: Send + 'static {
    type Item: Send + 'static;
    fn line(&mut self, line: &str) -> Result<Step<Self::Item>, AiError>;
    /// The answer ended: whatever the parser still holds.
    fn finish(&mut self) -> Result<Vec<Self::Item>, AiError>;
}

/// [`lines`] for a stateful parser: splits the streamed body into lines,
/// hands each to `parser` and yields its items. Ends at `Done` or the end of
/// the body (after [`Parse::finish`]), or at the first error, which is the
/// last item. The total read is capped at `max_stream_bytes`.
pub(crate) fn parsed<P: Parse>(
    resp: reqwest::Response,
    limits: &Limits,
    parser: P,
) -> futures::stream::BoxStream<'static, Result<P::Item, AiError>> {
    struct State<P: Parse> {
        resp: reqwest::Response,
        buf: Vec<u8>,
        read: usize,
        max: usize,
        ended: bool,
        ready: std::collections::VecDeque<Result<P::Item, AiError>>,
        parser: P,
    }
    impl<P: Parse> State<P> {
        fn finish(&mut self) {
            self.ended = true;
            match self.parser.finish() {
                Ok(items) => self.ready.extend(items.into_iter().map(Ok)),
                Err(e) => self.ready.push_back(Err(e)),
            }
        }
        fn fail(&mut self, e: AiError) {
            self.ended = true;
            self.ready.push_back(Err(e));
        }
    }
    let state = State {
        resp,
        buf: Vec::new(),
        read: 0,
        max: limits.max_stream_bytes,
        ended: false,
        ready: std::collections::VecDeque::new(),
        parser,
    };
    futures::stream::unfold(state, |mut s| async move {
        loop {
            if let Some(item) = s.ready.pop_front() {
                return Some((item, s));
            }
            if s.ended {
                return None;
            }
            if let Some(pos) = s.buf.iter().position(|b| *b == b'\n') {
                let raw: Vec<u8> = s.buf.drain(..=pos).collect();
                let text = String::from_utf8_lossy(&raw);
                match s.parser.line(text.trim_end_matches(['\n', '\r'])) {
                    Ok(Step::Items(items)) => s.ready.extend(items.into_iter().map(Ok)),
                    Ok(Step::Done) => s.finish(),
                    Err(e) => s.fail(e),
                }
                continue;
            }
            if s.buf.len() > MAX_LINE_BYTES {
                s.fail(AiError::BadResponse);
                continue;
            }
            match s.resp.chunk().await {
                Ok(Some(chunk)) => {
                    s.read += chunk.len();
                    if s.read > s.max {
                        s.fail(AiError::BadResponse);
                        continue;
                    }
                    s.buf.extend_from_slice(&chunk);
                }
                Ok(None) => {
                    if s.buf.is_empty() {
                        s.finish();
                    } else {
                        // A last line without its newline still counts.
                        s.buf.push(b'\n');
                    }
                }
                Err(e) => s.fail(transport(e)),
            }
        }
    })
    .boxed()
}
