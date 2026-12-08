//! API calls over `fetch`: the plan is plain data, only sending it needs a
//! browser.

use std::fmt;

/// Every call uses this redirect mode: a redirect is an error, so the bearer
/// token never follows one (protocol section 15).
pub const REDIRECT_MODE: &str = "error";

/// How long the server may take to answer with its headers before the call
/// is aborted (the desktop client's timeout; `fetch` has none). The body has
/// its own, larger bound: [`body_timeout`].
pub const FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// How long reading the answer body may take once the headers are in: the
/// plain timeout plus one second per 64 KiB of the caller's size limit, so a
/// large download on a slow link is not cut short.
pub fn body_timeout(max_body: Option<u64>) -> std::time::Duration {
    let extra = max_body.unwrap_or(0) / (64 * 1024);
    FETCH_TIMEOUT + std::time::Duration::from_secs(extra)
}

/// One call.
#[derive(Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    /// The most the caller reads of the answer's body: a body the server
    /// declares larger is not read at all.
    pub max_body: Option<u64>,
}

impl fmt::Debug for HttpRequest {
    // Headers can hold the bearer token: never printed.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

/// The answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Why a call was not sent or got no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestError {
    /// The address is not `https` (or `http` on this machine).
    Insecure,
    /// A method `fetch` does not take.
    Method,
    /// The browser could not reach the server, or it answered with a redirect.
    Network(String),
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RequestError::Insecure => f.write_str("the address is not secure"),
            RequestError::Method => f.write_str("unsupported method"),
            RequestError::Network(e) => f.write_str(e),
        }
    }
}

/// Whether a `Content-Length` value says the body is over `max`.
pub fn declared_over(content_length: Option<&str>, max: Option<u64>) -> bool {
    match (
        content_length.and_then(|v| v.trim().parse::<u64>().ok()),
        max,
    ) {
        (Some(n), Some(max)) => n > max,
        _ => false,
    }
}

impl HttpRequest {
    pub fn new(method: &str, url: &str) -> HttpRequest {
        HttpRequest {
            method: method.to_ascii_uppercase(),
            url: url.to_owned(),
            headers: Vec::new(),
            body: None,
            max_body: None,
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> HttpRequest {
        self.headers
            .push((name.to_ascii_lowercase(), value.to_owned()));
        self
    }

    pub fn bearer(self, token: &str) -> HttpRequest {
        let value = format!("Bearer {token}");
        self.header("authorization", &value)
    }

    pub fn json(mut self, body: &impl serde::Serialize) -> HttpRequest {
        self.body = serde_json::to_vec(body).ok();
        self.header("content-type", "application/json")
    }

    /// Checks what `fetch` would refuse or what must not be sent: only
    /// `https`, or `http` to this machine (development), and a known method.
    pub fn check(&self) -> Result<(), RequestError> {
        if !matches!(
            self.method.as_str(),
            "GET" | "POST" | "PUT" | "PATCH" | "DELETE"
        ) {
            return Err(RequestError::Method);
        }
        let u = url::Url::parse(&self.url).map_err(|_| RequestError::Insecure)?;
        let local = matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        match u.scheme() {
            "https" => Ok(()),
            "http" if local => Ok(()),
            _ => Err(RequestError::Insecure),
        }
    }
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}
