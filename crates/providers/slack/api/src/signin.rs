//! Sign-in calls on the bare `slack.com` host, cookie authenticated: `signin.findWorkspaces`
//! lists the workspaces a browser session can open. One attempt per call, no retry: the
//! caller decides what next.

use std::time::Duration;

use reqwest::header::{COOKIE, ORIGIN, REFERER, RETRY_AFTER, USER_AGENT};
use serde::Deserialize;
use url::Url;
use zeroize::Zeroizing;

use crate::client::{DEFAULT_USER_AGENT, decode_response, transport};
use crate::retry::parse_retry_after;
use crate::team::Icon;
use crate::{ApiError, SessionCookie};

/// One workspace the session can open, as the sign-in picker needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigninWorkspace {
    pub id: String,
    pub name: String,
    /// Subdomain: `<domain>.slack.com`.
    pub domain: String,
    pub icon: Option<String>,
    pub sso_required: bool,
    pub two_factor_required: bool,
    pub is_logged_out: bool,
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(default)]
    current_teams: Vec<Account>,
}

#[derive(Deserialize)]
struct Account {
    #[serde(default)]
    teams: Vec<Team>,
}

#[derive(Deserialize)]
struct Team {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    domain: String,
    #[serde(default)]
    icon: Option<Icon>,
    #[serde(default)]
    sso_required: bool,
    #[serde(default)]
    two_factor_required: bool,
    #[serde(default)]
    is_logged_out: bool,
}

/// Every team with an id, once each, in the order listed.
fn teams(env: Envelope) -> Vec<SigninWorkspace> {
    let mut out: Vec<SigninWorkspace> = Vec::new();
    for t in env.current_teams.into_iter().flat_map(|a| a.teams) {
        // A team without an id cannot be opened: skip it rather than fail the list.
        let Some(id) = t.id.filter(|i| !i.is_empty()) else {
            continue;
        };
        if out.iter().any(|w| w.id == id) {
            continue;
        }
        out.push(SigninWorkspace {
            id,
            name: t.name,
            domain: t.domain,
            icon: t.icon.and_then(Icon::best),
            sso_required: t.sso_required,
            two_factor_required: t.two_factor_required,
            is_logged_out: t.is_logged_out,
        });
    }
    out
}

/// A form value in a buffer wiped on drop.
fn z(s: &str) -> Zeroizing<String> {
    Zeroizing::new(s.to_string())
}

struct Reply {
    retry_after: Duration,
    bytes: Zeroizing<Vec<u8>>,
}

/// One multipart POST to `/api/<method>` on the bare host. A 429 is a rate limit;
/// any other non-success status is an HTTP error. Nothing here logs.
async fn post(
    base: &Url,
    method: &'static str,
    form: Vec<(&'static str, Zeroizing<String>)>,
    cookie: Option<&str>,
    referer: &'static str,
) -> Result<Reply, ApiError> {
    let mut url = base
        .join(&format!("/api/{method}"))
        .map_err(|_| ApiError::Config("bad api base".to_string()))?;
    url.query_pairs_mut()
        .append_pair("_x_version_ts", "noversion");
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(transport)?;
    let mut multipart = reqwest::multipart::Form::new();
    for (k, v) in form {
        // reqwest owns its copy of the value; the form's own buffer is wiped on drop.
        multipart = multipart.text(k, v.as_str().to_string());
    }
    let mut req = http
        .post(url)
        .header(ORIGIN, "https://slack.com")
        .header(REFERER, referer)
        .header(USER_AGENT, DEFAULT_USER_AGENT)
        .multipart(multipart);
    if let Some(c) = cookie {
        req = req.header(COOKIE, c);
    }
    let resp = req.send().await.map_err(transport)?;
    let retry_after = parse_retry_after(
        resp.headers()
            .get(RETRY_AFTER)
            .and_then(|v| v.to_str().ok()),
    );
    let status = resp.status();
    if status.as_u16() == 429 {
        return Err(ApiError::RateLimited { retry_after });
    }
    if !status.is_success() {
        return Err(ApiError::Http {
            status: status.as_u16(),
        });
    }
    let bytes = Zeroizing::new(resp.bytes().await.map_err(transport)?.to_vec());
    Ok(Reply { retry_after, bytes })
}

/// Lists the signed-in workspaces for `cookie`. `base` is `https://slack.com/` (a test
/// server in tests). One attempt, no retry: the caller falls back to the browser flow.
pub async fn find_workspaces(
    base: &Url,
    cookie: &SessionCookie,
) -> Result<Vec<SigninWorkspace>, ApiError> {
    let form = vec![
        ("only_logged_in_teams", z("true")),
        ("ssb_signin", z("false")),
        ("_x_reason", z("get_started_already_signed_into")),
        ("_x_mode", z("online")),
    ];
    let header = Zeroizing::new(cookie.header_value());
    let reply = post(
        base,
        "signin.findWorkspaces",
        form,
        Some(&header),
        "https://slack.com/signin",
    )
    .await?;
    let env: Envelope = decode_response("signin.findWorkspaces", &reply.bytes, reply.retry_after)?;
    Ok(teams(env))
}
