//! Network helpers shared by the HTTP and the media listeners.

/// The key a client address is throttled and rate limited by: IPv6
/// addresses by their /64.
pub fn client_key(ip: std::net::IpAddr) -> String {
    match ip {
        std::net::IpAddr::V4(v) => v.to_string(),
        std::net::IpAddr::V6(v) => {
            let mut o = v.octets();
            o[8..].fill(0);
            format!("{}/64", std::net::Ipv6Addr::from(o))
        }
    }
}
