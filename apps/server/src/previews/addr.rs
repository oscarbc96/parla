//! Address rules of the link-preview fetcher (protocol 15): which addresses a
//! user-chosen URL may make the server connect to.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Whether the server must refuse to connect to `ip`: loopback, private,
/// link-local, shared (CGNAT), multicast, unspecified, reserved and
/// documentation ranges, unique-local IPv6, and IPv6 forms that embed an IPv4
/// address (mapped, compatible, NAT64, 6to4, Teredo), which are refused whole.
pub fn blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => blocked_v4(a),
        IpAddr::V6(a) => blocked_v6(a),
    }
}

fn blocked_v4(a: Ipv4Addr) -> bool {
    let [o0, o1, o2, _] = a.octets();
    a.is_unspecified()
        || a.is_loopback()
        || a.is_private()
        || a.is_link_local()
        || a.is_broadcast()
        || a.is_multicast()
        || o0 == 0
        // 100.64.0.0/10 shared address space (CGNAT)
        || (o0 == 100 && (64..128).contains(&o1))
        // 192.0.0.0/24 protocol assignments, 192.0.2.0/24 documentation
        || (o0 == 192 && o1 == 0 && (o2 == 0 || o2 == 2))
        // 192.88.99.0/24 6to4 relay anycast
        || (o0 == 192 && o1 == 88 && o2 == 99)
        // 198.18.0.0/15 benchmarking
        || (o0 == 198 && (o1 == 18 || o1 == 19))
        // 198.51.100.0/24 and 203.0.113.0/24 documentation
        || (o0 == 198 && o1 == 51 && o2 == 100)
        || (o0 == 203 && o1 == 0 && o2 == 113)
        // 192.31.196.0/24 AS112, 192.52.193.0/24 AMT, 192.175.48.0/24 AS112
        || (o0 == 192 && o1 == 31 && o2 == 196)
        || (o0 == 192 && o1 == 52 && o2 == 193)
        || (o0 == 192 && o1 == 175 && o2 == 48)
        // 240.0.0.0/4 reserved
        || o0 >= 240
}

fn blocked_v6(a: Ipv6Addr) -> bool {
    let s = a.segments();
    if a.is_unspecified() || a.is_loopback() || a.is_multicast() {
        return true;
    }
    // ::ffff:0:0/96 mapped, ::/96 compatible
    if s[..5] == [0; 5] && (s[5] == 0xffff || s[5] == 0) {
        return true;
    }
    // 64:ff9b::/96 NAT64, 64:ff9b:1::/48 local-use NAT64
    if s[0] == 0x64 && s[1] == 0xff9b {
        return true;
    }
    // fc00::/7 unique local, fe80::/10 link-local, fec0::/10 site-local
    if (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80 || (s[0] & 0xffc0) == 0xfec0 {
        return true;
    }
    // ::ffff:0:0:0/96 IPv4-translated (SIIT)
    if s[..4] == [0; 4] && s[4] == 0xffff && s[5] == 0 {
        return true;
    }
    // 2001::/23 IETF protocol assignments: Teredo, PCP and TURN anycast,
    // benchmarking (2001:2::/48), AMT, AS112, ORCHID and drone ID ranges
    if s[0] == 0x2001 && s[1] < 0x0200 {
        return true;
    }
    // 2001:db8::/32 documentation
    if s[0] == 0x2001 && s[1] == 0x0db8 {
        return true;
    }
    // 3fff::/20 documentation, 5f00::/16 segment routing SIDs
    if (s[0] == 0x3fff && s[1] & 0xf000 == 0) || s[0] == 0x5f00 {
        return true;
    }
    // 100:0:0:1::/64 dummy prefix
    if s[0] == 0x100 && s[1] == 0 && s[2] == 0 && s[3] == 1 {
        return true;
    }
    // 2002::/16 6to4
    if s[0] == 0x2002 {
        return true;
    }
    // 100::/64 discard-only
    if s[0] == 0x100 && s[1] == 0 && s[2] == 0 && s[3] == 0 {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(s: &str) -> bool {
        blocked_ip(s.parse().unwrap())
    }

    #[test]
    fn refuses_every_non_public_range() {
        for ip in [
            "127.0.0.1",
            "127.255.255.254",
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.255.255",
            "0.0.0.0",
            "0.1.2.3",
            "224.0.0.1",
            "239.255.255.255",
            "240.0.0.1",
            "255.255.255.255",
            "192.0.0.8",
            "192.0.2.1",
            "198.18.0.1",
            "198.51.100.7",
            "203.0.113.9",
            "192.88.99.1",
            "192.31.196.1",
            "192.52.193.1",
            "192.175.48.1",
            "::ffff:0:8.8.8.8",
            "::ffff:0:0:0",
            "2001:2::1",
            "2001:1::1",
            "2001:3::1",
            "2001:4:112::1",
            "2001:30::1",
            "2001:1ff::1",
            "3fff::1",
            "3fff:fff::1",
            "5f00::1",
            "100:0:0:1::1",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:8.8.8.8",
            "::8.8.8.8",
            "64:ff9b::7f00:1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "2001:db8::1",
            "2001::1",
            "2002:7f00:1::1",
            "100::1",
        ] {
            assert!(b(ip), "{ip} must be refused");
        }
    }

    #[test]
    fn allows_public_addresses() {
        for ip in [
            "8.8.8.8",
            "1.1.1.1",
            "93.184.216.34",
            "172.15.0.1",
            "172.32.0.1",
            "100.63.0.1",
            "100.128.0.1",
            "198.17.0.1",
            "198.20.0.1",
            "2606:4700:4700::1111",
            "2a00:1450:4001::1",
        ] {
            assert!(!b(ip), "{ip} must be allowed");
        }
    }
}
