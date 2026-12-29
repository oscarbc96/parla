//! Where a request comes from: the peer of the connection, or what a trusted
//! proxy says in `X-Forwarded-For`.

use std::net::{IpAddr, SocketAddr};

use axum::extract::ConnectInfo;
use axum::http::{Extensions, HeaderMap};

use server_base::net::client_key;

use crate::config::{Cidr, Config};

/// The address of a client, IPv4-mapped IPv6 as IPv4.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientAddress {
    Known(IpAddr),
    /// The client's address is not known. `peer` is the trusted proxy that
    /// did not say it in a form that can be read, never the client.
    Unknown {
        peer: Option<IpAddr>,
    },
}

impl ClientAddress {
    /// The client of a request with these extensions and headers.
    pub fn of(config: &Config, extensions: &Extensions, headers: &HeaderMap) -> Self {
        let peer = extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip());
        Self::resolve(&config.trusted_proxies, peer, headers)
    }

    /// The peer, unless it is one of the `trusted` proxies. Then the hops of
    /// `X-Forwarded-For` are read from the last one, the only one the peer
    /// vouches for, to the left: a trusted hop vouches for the one before it,
    /// and the first other hop is the client. Whatever is left of a hop that
    /// is not trusted or cannot be read may be the client's own text.
    fn resolve(trusted: &[Cidr], peer: Option<IpAddr>, headers: &HeaderMap) -> Self {
        let Some(peer) = peer.map(|ip| ip.to_canonical()) else {
            return Self::Unknown { peer: None };
        };
        let is_proxy = |ip: IpAddr| trusted.iter().any(|range| range.contains(ip));
        if !is_proxy(peer) {
            return Self::Known(peer);
        }
        let lines = headers.get_all("x-forwarded-for").iter().rev();
        for hop in lines.flat_map(|line| line.as_bytes().rsplit(|b| *b == b',')) {
            match address(hop) {
                Some(ip) if is_proxy(ip) => {}
                Some(ip) => return Self::Known(ip),
                None => break,
            }
        }
        Self::Unknown { peer: Some(peer) }
    }

    /// The full address, for records and access rules; `None` when unknown.
    pub fn known(self) -> Option<IpAddr> {
        match self {
            Self::Known(ip) => Some(ip),
            Self::Unknown { .. } => None,
        }
    }

    /// What throttles and rate limits count by: the address, or its IPv6
    /// network. The unknown clients of one proxy share a key, which names the
    /// proxy and is no address, so a record made from it has none.
    pub fn throttle_key(self) -> String {
        match self {
            Self::Known(ip) => client_key(ip),
            Self::Unknown { peer: Some(peer) } => format!("via:{}", client_key(peer)),
            Self::Unknown { peer: None } => "unknown".to_owned(),
        }
    }
}

/// The address a hop is, with nothing but blanks around it.
fn address(hop: &[u8]) -> Option<IpAddr> {
    let hop = std::str::from_utf8(hop.trim_ascii()).ok()?;
    hop.parse().ok().map(|ip: IpAddr| ip.to_canonical())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    /// The client behind `peer` when `10.0.0.0/8` is trusted.
    fn client(peer: &str, lines: &[&str]) -> ClientAddress {
        let trusted = [Cidr::parse("10.0.0.0/8").unwrap()];
        let mut headers = HeaderMap::new();
        for line in lines {
            headers.append("x-forwarded-for", line.parse().unwrap());
        }
        ClientAddress::resolve(&trusted, Some(ip(peer)), &headers)
    }

    #[test]
    fn forwarded_for_is_believed_only_from_trusted_peers_and_right_to_left() {
        let known = |s| ClientAddress::Known(ip(s));
        assert_eq!(client("10.0.0.5", &["6.6.6.6"]), known("6.6.6.6"));
        assert_eq!(client("9.9.9.9", &["6.6.6.6"]), known("9.9.9.9"));
        assert_eq!(client("::ffff:9.9.9.9", &["6.6.6.6"]), known("9.9.9.9"));
        // The client forges the left; the proxies append the true address.
        let forged = ["1.1.1.1, 7.7.7.7, 10.1.1.1"];
        assert_eq!(client("10.0.0.5", &forged), known("7.7.7.7"));
        assert_eq!(client("::ffff:10.0.0.5", &forged), known("7.7.7.7"));

        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "6.6.6.6".parse().unwrap());
        let untrusting = ClientAddress::resolve(&[], Some(ip("10.0.0.5")), &headers);
        assert_eq!(untrusting, known("10.0.0.5"));
        let no_peer = ClientAddress::resolve(&[], None, &headers);
        assert_eq!(no_peer, ClientAddress::Unknown { peer: None });
    }

    #[test]
    fn the_full_address_and_the_throttle_key_come_from_the_same_hop() {
        let v6 = client("10.0.0.5", &["1.1.1.1, 2001:db8:1:2::9, 10.1.1.1"]);
        assert_eq!(v6.known(), Some(ip("2001:db8:1:2::9")));
        assert_eq!(v6.throttle_key(), client_key(ip("2001:db8:1:2::9")));

        let unknown = client("::ffff:10.0.0.5", &["1.1.1.1, nonsense"]);
        let peer = Some(ip("10.0.0.5"));
        assert_eq!(unknown, ClientAddress::Unknown { peer });
        assert_eq!(unknown.known(), None);
        assert_eq!(unknown.throttle_key(), "via:10.0.0.5");
        let no_peer = ClientAddress::Unknown { peer: None };
        assert_eq!(no_peer.throttle_key(), "unknown");
    }
}
