//! Parse Excalidraw share (`#json=`) and live-room (`#room=`) links.

/// A recognised Excalidraw link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// A shared, encrypted snapshot: `#json=<id>,<key>`.
    Snapshot { id: String, key: String },
    /// A live collaboration room: `#room=<roomId>,<roomKey>`.
    Room { id: String, key: String },
}

/// Parse `url`. Accepts `https://excalidraw.com` and `https://www.excalidraw.com`
/// plus `extra_origin` (for example `https://draw.example.org`) when given.
pub fn parse(url: &str, extra_origin: Option<&str>) -> Option<Link> {
    let (origin, fragment) = url.split_once('#')?;
    let origin = origin.strip_suffix('/').unwrap_or(origin);
    if !origin_allowed(origin, extra_origin) {
        return None;
    }
    let (kind, rest) = fragment.split_once('=')?;
    let (id, key) = rest.split_once(',')?;
    if !valid_key(key) {
        return None;
    }
    match kind {
        "json" if valid_snapshot_id(id) => Some(Link::Snapshot {
            id: id.into(),
            key: key.into(),
        }),
        "room" if valid_room_id(id) => Some(Link::Room {
            id: id.into(),
            key: key.into(),
        }),
        _ => None,
    }
}

const BUILTIN_HOSTS: [&str; 2] = ["excalidraw.com", "www.excalidraw.com"];

/// `origin` is `scheme://host` with no path, query or fragment.
fn origin_allowed(origin: &str, extra: Option<&str>) -> bool {
    let Some(host) = https_host(origin) else {
        return false;
    };
    if BUILTIN_HOSTS.iter().any(|h| host.eq_ignore_ascii_case(h)) {
        return true;
    }
    let Some(extra) = extra else {
        return false;
    };
    let extra = extra.strip_suffix('/').unwrap_or(extra);
    https_host(extra).is_some_and(|e| e.eq_ignore_ascii_case(host))
}

/// The host (with an optional port) of a bare `https://host` origin.
fn https_host(origin: &str) -> Option<&str> {
    let (scheme, host) = origin.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") || host.is_empty() {
        return None;
    }
    let (name, port) = match host.split_once(':') {
        Some((n, p)) => (n, Some(p)),
        None => (host, None),
    };
    let name_ok = !name.is_empty()
        && !name.starts_with(['.', '-'])
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    let port_ok =
        port.is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()));
    (name_ok && port_ok).then_some(host)
}

fn is_url_safe(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// A 128-bit key as base64url without padding.
fn valid_key(key: &str) -> bool {
    key.len() == 22 && key.bytes().all(is_url_safe)
}

/// Excalidraw's store ids are short; refuse anything that could bloat the request path.
const MAX_SNAPSHOT_ID: usize = 64;

fn valid_snapshot_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_SNAPSHOT_ID && id.bytes().all(is_url_safe)
}

fn valid_room_id(id: &str) -> bool {
    id.len() == 20
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "AbCdEfGhIjKlMnOpQrSt_-";
    const ROOM: &str = "0123456789abcdef0123";

    #[test]
    fn snapshot_ids_are_capped() {
        let long = "a".repeat(64);
        let url = |id: &str| format!("https://excalidraw.com/#json={id},{KEY}");
        assert!(parse(&url(&long), None).is_some());
        assert_eq!(parse(&url(&format!("{long}a")), None), None);
        assert_eq!(parse(&url(&"a".repeat(5_000)), None), None);
    }

    #[test]
    fn snapshot() {
        let url = format!("https://excalidraw.com/#json=abc_DEF-123,{KEY}");
        assert_eq!(
            parse(&url, None),
            Some(Link::Snapshot {
                id: "abc_DEF-123".into(),
                key: KEY.into()
            })
        );
    }

    #[test]
    fn room_with_www_and_slash() {
        let url = format!("https://www.excalidraw.com/#room={ROOM},{KEY}");
        assert_eq!(
            parse(&url, None),
            Some(Link::Room {
                id: ROOM.into(),
                key: KEY.into()
            })
        );
    }

    #[test]
    fn room_without_path_slash() {
        let url = format!("https://excalidraw.com#room={ROOM},{KEY}");
        assert!(matches!(parse(&url, None), Some(Link::Room { .. })));
    }

    #[test]
    fn host_case_is_ignored() {
        let url = format!("HTTPS://Excalidraw.COM/#room={ROOM},{KEY}");
        assert!(parse(&url, None).is_some());
    }

    #[test]
    fn self_hosted_origin() {
        let url = format!("https://draw.example.org/#room={ROOM},{KEY}");
        assert_eq!(parse(&url, None), None);
        assert!(parse(&url, Some("https://draw.example.org")).is_some());
        assert!(parse(&url, Some("https://draw.example.org/")).is_some());
        assert!(parse(&url, Some("https://other.example.org")).is_none());
        // A configured origin never widens to plain http or to a path.
        assert!(parse(&url, Some("http://draw.example.org")).is_none());
        assert!(parse(&url, Some("https://draw.example.org/sub")).is_none());
    }

    #[test]
    fn rejects_bad_origins() {
        for host in [
            "http://excalidraw.com",
            "https://excalidraw.com.evil.org",
            "https://evil.org/excalidraw.com",
            "https://user@excalidraw.com",
            "https://excalidraw.com:444",
            "https://notexcalidraw.com",
        ] {
            let url = format!("{host}/#room={ROOM},{KEY}");
            assert_eq!(parse(&url, None), None, "{url}");
        }
    }

    #[test]
    fn rejects_bad_fragments() {
        let bad_room = [
            format!("#room={},{KEY}", "0123456789ABCDEF0123"), // uppercase
            format!("#room={},{KEY}", "0123456789abcdef012"),  // 19
            format!("#room={},{KEY}", "0123456789abcdef01234"), // 21
            format!("#room={ROOM},{}", &KEY[..21]),
            format!("#room={ROOM},{}A", KEY),
            format!("#room={ROOM},{}", "AbCdEfGhIjKlMnOpQrS+/="),
            format!("#room={ROOM}"),
            format!("#room=,{KEY}"),
            format!("#room={ROOM},{KEY},extra"),
            format!("#json=,{KEY}"),
            format!("#json=a b,{KEY}"),
            format!("#json=abc,{}", &KEY[..21]),
            format!("#json=abc,{KEY}&x=1"),
            format!("#other=abc,{KEY}"),
            format!("#room={ROOM},{KEY}\n"),
            String::new(),
            "#".into(),
        ];
        for frag in bad_room {
            let url = format!("https://excalidraw.com/{frag}");
            assert_eq!(parse(&url, None), None, "{url:?}");
        }
    }

    #[test]
    fn rejects_query_and_other_paths() {
        for url in [
            format!("https://excalidraw.com/?x=1#room={ROOM},{KEY}"),
            format!("https://excalidraw.com/foo#room={ROOM},{KEY}"),
            format!("https://excalidraw.com/#room={ROOM},{KEY} "),
            format!(" https://excalidraw.com/#room={ROOM},{KEY}"),
            "https://excalidraw.com/".into(),
            "https://excalidraw.com".into(),
        ] {
            assert_eq!(parse(&url, None), None, "{url:?}");
        }
    }

    #[test]
    fn never_panics_on_odd_input() {
        let pieces = [
            "https://",
            "excalidraw.com",
            "/",
            "#",
            "json=",
            "room=",
            ",",
            "é",
            "\u{0}",
            "%",
            "😀",
            "a",
            "0123456789abcdef0123",
            KEY,
            "www.",
            "@",
            ":",
            "?",
            " ",
        ];
        let mut seed = 0x9e3779b97f4a7c15u64;
        for _ in 0..20_000 {
            let mut s = String::new();
            for _ in 0..(seed % 9) {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                s.push_str(pieces[(seed >> 33) as usize % pieces.len()]);
            }
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let _ = parse(&s, None);
            let _ = parse(&s, Some(&s));
        }
        let long = format!("https://excalidraw.com/#room={}", "a".repeat(1_000_000));
        assert_eq!(parse(&long, None), None);
    }
}
