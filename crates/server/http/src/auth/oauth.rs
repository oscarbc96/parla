//! Pure OAuth helpers: redirect URI rules, PKCE, scope grants.

use super::AuthConfig;
use super::tokens::{ct_eq_str, sha256_b64url};

/// RFC 8252: `http://127.0.0.1:{any port}/path` for the loopback redirect,
/// or one of the registered private-use URIs, compared exactly.
pub fn redirect_allowed(cfg: &AuthConfig, uri: &str) -> bool {
    if uri.len() > 512
        || uri
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '#' || c == '\\')
    {
        return false;
    }
    if cfg.redirect_uris.iter().any(|r| r == uri) {
        return true;
    }
    let Some(rest) = uri.strip_prefix("http://127.0.0.1") else {
        return false;
    };
    let (port, path) = match rest.strip_prefix(':') {
        Some(r) => match r.find('/') {
            Some(i) => (&r[..i], &r[i..]),
            None => return false,
        },
        None => ("", rest),
    };
    if !path.starts_with('/') || path.starts_with("//") {
        return false;
    }
    port.is_empty()
        || (port.len() <= 5 && port.parse::<u16>().is_ok_and(|p| p > 0) && !port.starts_with('0'))
}

/// Where the browser client (`parla-web`) may be sent back to. Exact matches
/// only, and `https` except for the loopback form of development:
/// `{public_url}/app/callback/` when this server serves the client, the
/// operator's list, and `http://127.0.0.1:{port}/app/callback/` in development.
pub fn web_redirect_allowed(
    cfg: &AuthConfig,
    public_url: &str,
    serves_client: bool,
    development: bool,
    uri: &str,
) -> bool {
    if uri.len() > 512
        || uri
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '#' || c == '\\')
    {
        return false;
    }
    if uri.starts_with("https://") {
        let own = format!("{}/app/callback/", public_url.trim_end_matches('/'));
        return (serves_client && public_url.starts_with("https://") && uri == own)
            || cfg.web_redirect_uris.iter().any(|r| r == uri);
    }
    if serves_client {
        // A development server on plain http names its own callback too.
        let own = format!("{}/app/callback/", public_url.trim_end_matches('/'));
        if development && public_url.starts_with("http://") && uri == own {
            return true;
        }
    }
    development
        && uri
            .strip_prefix("http://127.0.0.1:")
            .and_then(|r| r.strip_suffix("/app/callback/"))
            .is_some_and(|port| {
                port.len() <= 5
                    && !port.starts_with('0')
                    && port.parse::<u16>().is_ok_and(|p| p > 0)
            })
}

/// RFC 7636: a challenge is 43 base64url characters (a SHA-256 digest).
pub fn challenge_wellformed(c: &str) -> bool {
    c.len() == 43
        && c.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// RFC 7636: a verifier is 43 to 128 unreserved characters.
pub fn verifier_wellformed(v: &str) -> bool {
    (43..=128).contains(&v.len())
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

pub fn pkce_matches(verifier: &str, challenge: &str) -> bool {
    verifier_wellformed(verifier) && ct_eq_str(&sha256_b64url(verifier), challenge)
}

pub const SCOPES: &[&str] = &["chat", "admin", "read"];

/// The scope to grant for a request: unknown scopes are an error
/// (`invalid_scope`); `admin` is granted only when `may_admin`; nothing
/// requested means `chat`.
#[allow(clippy::result_unit_err)]
pub fn grant_scope(requested: &str, may_admin: bool) -> Result<String, ()> {
    let mut want: Vec<&str> = requested.split_whitespace().collect();
    if want.iter().any(|s| !SCOPES.contains(s)) {
        return Err(());
    }
    if want.is_empty() {
        want.push("chat");
    }
    let mut out: Vec<&str> = SCOPES
        .iter()
        .copied()
        .filter(|s| want.contains(s) && (*s != "admin" || may_admin))
        .collect();
    if out.is_empty() {
        out.push("chat");
    }
    // `chat` covers `read`.
    if out.contains(&"chat") {
        out.retain(|s| *s != "read");
    }
    Ok(out.join(" "))
}

/// `uri` with `params` added to its query.
pub fn with_query(uri: &str, params: &[(&str, &str)]) -> String {
    let q = serde_urlencoded::to_string(params).unwrap_or_default();
    let sep = if uri.contains('?') { '&' } else { '?' };
    format!("{uri}{sep}{q}")
}
