//! `network` hosts: https only, exact names.

use url::{Host, Url};

use super::Grant;
use crate::manifest::{NetworkHost, WebHost};

impl NetworkHost {
    /// Whether `host` is this host: exact, ignoring ASCII case and one
    /// trailing dot. No suffix or wildcard match.
    pub fn matches(&self, host: &str) -> bool {
        let host = host.strip_suffix('.').unwrap_or(host);
        host.eq_ignore_ascii_case(self.as_str())
    }
}

impl WebHost {
    /// Whether `host` is this host, ignoring ASCII case and one trailing
    /// dot. `*.name` matches any subdomain of `name`, at any depth, and not
    /// `name` itself.
    pub fn matches(&self, host: &str) -> bool {
        let host = host.strip_suffix('.').unwrap_or(host);
        match self.0.strip_prefix("*.") {
            Some(parent) => {
                host.len() > parent.len() + 1
                    && host.is_char_boundary(host.len() - parent.len() - 1)
                    && host[host.len() - parent.len() - 1..]
                        .strip_prefix('.')
                        .is_some_and(|tail| tail.eq_ignore_ascii_case(parent))
            }
            None => host.eq_ignore_ascii_case(&self.0),
        }
    }
}

/// Why a URL is not one `http` may fetch.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum BadUrl {
    NotHttps,
    /// A port other than 443, user info, or an IP address.
    Invalid,
}

/// The host of `url` when it is an https link to a named host on the
/// default port with no user info. `Url` drops `:443` itself.
pub(super) fn https_host(url: &Url) -> Result<&str, BadUrl> {
    if url.scheme() != "https" {
        return Err(BadUrl::NotHttps);
    }
    if url.port().is_some() || !url.username().is_empty() || url.password().is_some() {
        return Err(BadUrl::Invalid);
    }
    match url.host() {
        Some(Host::Domain(h)) => Ok(h),
        _ => Err(BadUrl::Invalid),
    }
}

/// Whether `raw` is a URL the app may load for a plugin with `grant`: one
/// [`https_host`] accepts, on a host of the grant's `network`. The one
/// rule for every URL a plugin hands over (images, avatars, media items).
pub(crate) fn granted_https(grant: &Grant, raw: &str) -> bool {
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    https_host(&url).is_ok_and(|host| grant.network.iter().any(|h| h.matches(host)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_hosts_match_exactly_or_by_subdomain() {
        let exact = WebHost::parse("excalidraw.com").unwrap();
        for ok in ["excalidraw.com", "EXCALIDRAW.com", "excalidraw.com."] {
            assert!(exact.matches(ok), "{ok}");
        }
        for bad in [
            "www.excalidraw.com",
            "xexcalidraw.com",
            "excalidraw.com.evil.test",
        ] {
            assert!(!exact.matches(bad), "{bad}");
        }
        let wild = WebHost::parse("*.example.org").unwrap();
        for ok in [
            "a.example.org",
            "a.b.example.org",
            "A.Example.ORG.",
            "-.example.org",
        ] {
            assert!(wild.matches(ok), "{ok}");
        }
        for bad in [
            "example.org",
            "xexample.org",
            ".example.org",
            "a.example.org.evil.test",
        ] {
            assert!(!wild.matches(bad), "{bad}");
        }
    }

    #[test]
    fn granted_https_is_a_plain_https_url_on_a_granted_host() {
        let mut grant = Grant::default();
        grant
            .network
            .insert(NetworkHost::parse("img.example.test").unwrap());
        for ok in [
            "https://img.example.test/a.png",
            "https://IMG.example.test:443/a.png",
            "https://img.example.test./a.png",
        ] {
            assert!(granted_https(&grant, ok), "{ok}");
        }
        for bad in [
            "https://evil.example.test/a.png",
            "https://sub.img.example.test/a.png",
            "https://img.example.test:8443/a.png",
            "https://user@img.example.test/a.png",
            "https://:pw@img.example.test/a.png",
            "https://127.0.0.1/a.png",
            "http://img.example.test/a.png",
            "assets/a.png",
            "",
        ] {
            assert!(!granted_https(&grant, bad), "{bad}");
        }
        assert!(!granted_https(
            &Grant::default(),
            "https://img.example.test/a.png"
        ));
    }
}
