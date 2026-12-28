//! Network helpers shared by the HTTP and the media listeners.

/// The key a client address is throttled and rate limited by: IPv6
/// addresses by their /64. An IPv4-mapped IPv6 address, as a dual-stack
/// listener shows an IPv4 peer, is that IPv4 address.
pub fn client_key(ip: std::net::IpAddr) -> String {
    match ip.to_canonical() {
        std::net::IpAddr::V4(v) => v.to_string(),
        std::net::IpAddr::V6(v) => {
            let mut o = v.octets();
            o[8..].fill(0);
            format!("{}/64", std::net::Ipv6Addr::from(o))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str) -> String {
        client_key(s.parse().unwrap())
    }

    #[test]
    fn a_mapped_ipv4_address_has_the_key_of_that_ipv4_address() {
        assert_eq!(key("::ffff:192.0.2.7"), key("192.0.2.7"));
        assert_eq!(key("::ffff:192.0.2.7"), "192.0.2.7");
        assert_eq!(key("2001:db8:1:2::9"), "2001:db8:1:2::/64");
    }
}
