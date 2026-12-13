use url::Url;

/// True when `url`'s host is one of `hosts` (exact, case-insensitive) or a
/// subdomain of one.
pub fn host_allowed(url: &Url, hosts: &[&str]) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    hosts.iter().any(|h| {
        let h = h.to_ascii_lowercase();
        host == h || host.strip_suffix(&h).is_some_and(|p| p.ends_with('.'))
    })
}

/// [`host_allowed`] for `https` URLs only.
pub fn https_host_allowed(url: &Url, hosts: &[&str]) -> bool {
    url.scheme() == "https" && host_allowed(url, hosts)
}
