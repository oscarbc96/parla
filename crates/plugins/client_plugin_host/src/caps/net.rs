//! `network` and `web` hosts: https only, exact names or `*.name`.

use url::{Host, Url};

use super::Grant;
use crate::manifest::{NetworkHost, WebHost};

/// Whether `host` is `entry`, ignoring ASCII case and one trailing dot.
/// `*.name` matches any subdomain of `name`, at any depth, and not `name`
/// itself.
pub fn host_matches(entry: &str, host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    match entry.strip_prefix("*.") {
        Some(parent) => {
            host.len() > parent.len() + 1
                && host.is_char_boundary(host.len() - parent.len() - 1)
                && host[host.len() - parent.len() - 1..]
                    .strip_prefix('.')
                    .is_some_and(|tail| tail.eq_ignore_ascii_case(parent))
        }
        None => host.eq_ignore_ascii_case(entry),
    }
}

impl NetworkHost {
    /// Whether `host` is this host, ignoring ASCII case and one trailing
    /// dot. `*.name` matches any subdomain of `name`, not `name` itself.
    pub fn matches(&self, host: &str) -> bool {
        host_matches(self.as_str(), host)
    }
}

impl WebHost {
    /// Same rule as [`NetworkHost::matches`].
    pub fn matches(&self, host: &str) -> bool {
        host_matches(self.as_str(), host)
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

impl Grant {
    /// Whether `url` is a page `web.open` may load for this grant: the very
    /// rule the host applies to a `web` call ([`https_host`], then the
    /// grant's [`WebHost::matches`]). The web view's navigation policy calls
    /// this, so a link inside a page is held to the same rule as the page.
    pub fn web_url_allowed(&self, url: &Url) -> bool {
        https_host(url).is_ok_and(|host| self.web.iter().any(|h| h.matches(host)))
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
    fn network_hosts_match_exactly_or_by_subdomain() {
        let exact = NetworkHost::parse("atlassian.net").unwrap();
        assert!(exact.matches("ATLASSIAN.net."));
        assert!(!exact.matches("acme.atlassian.net"));
        let wild = NetworkHost::parse("*.atlassian.net").unwrap();
        for ok in [
            "acme.atlassian.net",
            "a.b.atlassian.net",
            "A.Atlassian.NET.",
        ] {
            assert!(wild.matches(ok), "{ok}");
        }
        for bad in [
            "atlassian.net",
            "evilatlassian.net",
            ".atlassian.net",
            "acme.atlassian.net.evil.test",
        ] {
            assert!(!wild.matches(bad), "{bad}");
        }
        let mut grant = Grant::default();
        grant.network.insert(wild);
        assert!(granted_https(&grant, "https://acme.atlassian.net/a.png"));
        assert!(!granted_https(&grant, "https://atlassian.net/a.png"));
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

    #[test]
    fn web_url_allowed_is_the_host_rule_on_the_accepted_grant() {
        let grant = |hosts: &[&str]| {
            let mut g = Grant::default();
            for h in hosts {
                g.web.insert(WebHost::parse(h).unwrap());
            }
            g
        };
        let exact = grant(&["excalidraw.com"]);
        let wild = grant(&["*.example.org"]);
        let none = Grant::default();
        // (grant, url, allowed)
        let table: [(&Grant, &str, bool); 14] = [
            (&exact, "https://excalidraw.com/x", true),
            (&exact, "https://EXCALIDRAW.com./x", true),
            (&exact, "https://app.excalidraw.com/x", false),
            (&wild, "https://a.example.org/", true),
            (&wild, "https://example.org/", false),
            (&exact, "https://excalidraw.com:8443/", false),
            (&exact, "https://excalidraw.com:443/", true),
            (&exact, "https://user@excalidraw.com/", false),
            (&exact, "https://:pw@excalidraw.com/", false),
            (&exact, "http://excalidraw.com/", false),
            (&exact, "https://127.0.0.1/", false),
            (&exact, "file:///etc/hosts", false),
            (&none, "https://excalidraw.com/", false),
            (&exact, "about:blank", false),
        ];
        for (g, raw, want) in table {
            let url = Url::parse(raw).unwrap();
            assert_eq!(g.web_url_allowed(&url), want, "{raw}");
            // Parity: allowed exactly when the host check would pass.
            let by_host = https_host(&url).is_ok_and(|h| g.web.iter().any(|w| w.matches(h)));
            assert_eq!(g.web_url_allowed(&url), by_host, "{raw}");
        }
    }
}
