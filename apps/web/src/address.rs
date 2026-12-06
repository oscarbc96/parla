//! A server address typed by the user, as the origin the app talks to.

use url::{Host, Url};

/// Why an address is not usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddressError {
    Empty,
    /// Not an `http` or `https` address.
    Scheme,
    /// Plain `http` is only for this machine.
    Insecure,
    /// A user name or password in the address.
    Credentials,
    Invalid,
}

fn is_loopback(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(d) => *d == "localhost" || d.ends_with(".localhost"),
        Host::Ipv4(ip) => ip.is_loopback(),
        Host::Ipv6(ip) => ip.is_loopback(),
    }
}

/// The origin (`https://host[:port]`, no path, query or trailing slash) of what
/// the user typed. A bare host gets `https`, or `http` on this machine; plain
/// `http` anywhere else, other schemes and credentials are refused.
pub fn normalise_server_address(input: &str) -> Result<String, AddressError> {
    let input = input.trim();
    if input.is_empty() {
        return Err(AddressError::Empty);
    }
    let has_scheme = input.contains("://");
    if !has_scheme && input.contains(':') {
        // `host:port` or `[::1]:port` has no scheme; `javascript:x` and `mailto:x` do.
        let before = input.split(':').next().unwrap_or("");
        let port_follows = input
            .rsplit_once(':')
            .is_some_and(|(_, p)| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        if !(input.starts_with('[') || port_follows && !before.is_empty()) {
            return Err(AddressError::Scheme);
        }
    }
    let with_scheme = if has_scheme {
        input.to_owned()
    } else {
        // Loopback is decided after parsing; `https` is the provisional scheme.
        format!("https://{input}")
    };
    let url = Url::parse(&with_scheme).map_err(|_| AddressError::Invalid)?;
    let loopback = url.host().as_ref().is_some_and(is_loopback);
    let scheme = match url.scheme() {
        "https" if !has_scheme && loopback => "http",
        "https" => "https",
        "http" if loopback => "http",
        "http" => return Err(AddressError::Insecure),
        _ => return Err(AddressError::Scheme),
    };
    if !url.username().is_empty() || url.password().is_some() {
        return Err(AddressError::Credentials);
    }
    let host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or(AddressError::Invalid)?;
    // Re-parse with the final scheme so default ports drop out.
    let mut origin =
        Url::parse(&format!("{scheme}://{host}")).map_err(|_| AddressError::Invalid)?;
    // Only a port the user typed: the provisional `https` one is not theirs.
    let typed_port = if has_scheme {
        url.port()
    } else {
        // `Url` drops the provisional scheme's default port: read what was typed.
        input
            .rsplit_once(':')
            .and_then(|(_, p)| p.parse::<u16>().ok())
    };
    if let Some(port) = typed_port {
        let _ = origin.set_port(Some(port));
    }
    Ok(origin.origin().ascii_serialization())
}
