//! Server configuration (spec 5.1). Built by the binary from the
//! environment, or by tests directly.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use protocol::Limits;

/// Everything `AppState::open` needs.
#[derive(Clone, Debug)]
pub struct Config {
    /// Public base URL clients use, with an optional path prefix
    /// (`https://chat.example.org/parla`). Discovery URLs derive from it, never
    /// from the request's `Host`. No trailing slash.
    pub public_url: String,
    /// Directory holding the organisation database.
    pub data_dir: PathBuf,
    pub limits: Limits,
    /// Development tokens as `(token, handle)`; turned on when not empty.
    pub dev_tokens: Vec<(String, String)>,
    /// Scope granted to development tokens.
    pub dev_token_scope: String,
    /// Seed the demo organisation when the data directory has none.
    pub seed_demo: bool,
    /// Outbound frames queued per socket before a slow consumer is closed.
    pub socket_queue: usize,
    /// Events per page while replaying to a reconnecting socket.
    pub replay_page: usize,
    /// Bytes of files one workspace may hold; `None` for no quota.
    pub file_quota_bytes: Option<u64>,
    /// Lifetime of an upload link, seconds.
    pub upload_ttl_s: u64,
    /// Name of the organisation created on an empty data directory (before
    /// the first-owner setup).
    pub org_name: String,
    /// Sign-in settings.
    pub auth: crate::auth::AuthConfig,
    /// Rate limits per route class.
    pub rate_limits: crate::ratelimit::RateLimits,
    /// Largest body of an incoming webhook post.
    pub webhook_body_bytes: usize,
    /// Link previews.
    pub previews: crate::previews::PreviewConfig,
    /// Outgoing deliveries to subscriptions (separate from link previews).
    pub deliveries: crate::automation::DeliveryConfig,
    /// Logs, metrics and drain.
    pub ops: crate::ops::OpsConfig,
    /// Apply pending migrations at start (`serve --no-migrate` turns it off).
    pub migrate: bool,
    /// Addresses the server listens on, so the preview fetcher never connects
    /// to itself. Set by the binary; empty in tests.
    pub listen_ips: Vec<std::net::IpAddr>,
    /// The media server calls use (E5); `None` switches calls off.
    pub media: Option<crate::features::MediaConfig>,
    /// The built-in media relay (spec 8.6); `None` leaves it off.
    pub relay: Option<crate::media::RelayConfig>,
    /// The browser client served at `/app/`: the bundle embedded with the
    /// `web-client` feature by default (its call module serves the guest join
    /// page, S 8.6.7). `None` serves no client and no guest page.
    pub web_client: Option<std::sync::Arc<crate::web_client::WebClient>>,
    /// How long an event socket without an `Authorization` header has to send
    /// its `auth` frame.
    pub events_auth_wait: std::time::Duration,
    /// How long an open event socket goes at most between two checks that its
    /// token and its person still have access. Call media goes a twentieth
    /// longer.
    pub events_recheck: std::time::Duration,
    /// The push relay (9.60.3); `None` switches push off.
    pub push: Option<crate::push::PushConfig>,
    /// Outgoing mail over SMTP; `None` sends nothing.
    pub mail: Option<crate::auth::smtp::MailConfig>,
    /// Posting to conversations by email: the relay hand-off; `None` switches
    /// it off.
    pub inbound_mail: Option<crate::inbound_mail::InboundMailConfig>,
    /// Encryption at rest (E1): the master key and earlier ones.
    pub encryption: crate::crypt::EncryptionConfig,
    /// Storage engine (SQLite or PostgreSQL).
    pub storage: crate::store::StorageConfig,
    /// Where blobs are stored (`blobs.backend`).
    pub blobs: crate::blob::BlobsConfig,
    /// Reverse proxies whose `X-Forwarded-For` is believed (CIDR ranges).
    pub trusted_proxies: Vec<Cidr>,
    /// Action records.
    pub actions: ActionsConfig,
}

/// `actions.*`.
#[derive(Clone, Copy, Debug)]
pub struct ActionsConfig {
    /// Whether records keep the source address. It covers [`ActionLog`] and the
    /// storage the server opens itself; storage from `Server::storage` or an
    /// organisation resolver follows its own `StoreLimits`.
    ///
    /// [`ActionLog`]: parla_server_ext::ActionLog
    pub source_address: bool,
    /// Records older than this are trimmed.
    pub retention_days: u64,
    /// Whether served file contents are recorded.
    pub file_downloads: bool,
    /// Whether export requests, completions, links and downloads are recorded.
    pub exports: bool,
    /// Whether members and list CSV downloads are recorded.
    pub csv_downloads: bool,
    /// Whether API-token use is recorded.
    pub token_use: bool,
    /// One token and address give at most one record in this time.
    pub token_use_interval_seconds: u64,
}

impl Default for ActionsConfig {
    fn default() -> Self {
        Self {
            source_address: true,
            retention_days: 90,
            file_downloads: true,
            exports: true,
            csv_downloads: true,
            token_use: true,
            token_use_interval_seconds: 3600,
        }
    }
}

/// An address range, `10.0.0.0/8` or `fd00::/8`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cidr {
    addr: std::net::IpAddr,
    bits: u8,
}

impl Cidr {
    /// Parses `addr/bits` (or a single address).
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let (a, b) = s.split_once('/').unwrap_or((s, ""));
        let addr: std::net::IpAddr = a
            .parse()
            .map_err(|_| format!("`{s}` is not a CIDR range"))?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let bits = if b.is_empty() {
            max
        } else {
            b.parse::<u8>()
                .ok()
                .filter(|n| *n <= max)
                .ok_or_else(|| format!("`{s}` is not a CIDR range"))?
        };
        Ok(Self { addr, bits })
    }

    pub fn contains(&self, ip: std::net::IpAddr) -> bool {
        fn bits_of(ip: std::net::IpAddr) -> u128 {
            match ip {
                std::net::IpAddr::V4(v) => u128::from(u32::from(v)),
                std::net::IpAddr::V6(v) => u128::from(v),
            }
        }
        if self.addr.is_ipv4() != ip.is_ipv4() {
            return false;
        }
        let width: u32 = if ip.is_ipv4() { 32 } else { 128 };
        let drop = width - u32::from(self.bits);
        drop >= 128 || bits_of(self.addr) >> drop == bits_of(ip) >> drop
    }
}

pub(crate) use server_base::net::client_key;

impl Config {
    pub fn new(public_url: &str, data_dir: impl AsRef<Path>) -> Self {
        Self {
            public_url: public_url.trim_end_matches('/').to_owned(),
            data_dir: data_dir.as_ref().to_owned(),
            limits: Limits::default(),
            dev_tokens: vec![],
            dev_token_scope: "chat admin".into(),
            seed_demo: false,
            socket_queue: 256,
            replay_page: 200,
            file_quota_bytes: None,
            upload_ttl_s: 900,
            org_name: "Parla".into(),
            auth: crate::auth::AuthConfig::default(),
            rate_limits: crate::ratelimit::RateLimits::default(),
            webhook_body_bytes: 64 * 1024,
            previews: crate::previews::PreviewConfig::default(),
            deliveries: crate::automation::DeliveryConfig::default(),
            ops: crate::ops::OpsConfig::default(),
            migrate: true,
            listen_ips: vec![],
            media: None,
            relay: None,
            web_client: crate::web_client::WebClient::embedded(),
            events_auth_wait: std::time::Duration::from_secs(10),
            events_recheck: std::time::Duration::from_secs(50),
            push: None,
            mail: None,
            inbound_mail: None,
            encryption: crate::crypt::EncryptionConfig::default(),
            storage: crate::store::StorageConfig::default(),
            blobs: crate::blob::BlobsConfig::default(),
            trusted_proxies: vec![],
            actions: ActionsConfig::default(),
        }
    }

    /// The address of the client for throttling and rate limits. When the
    /// peer is a trusted proxy this is the right-most `X-Forwarded-For` hop
    /// that is not itself a trusted proxy; otherwise the peer (the header is
    /// then attacker-controlled and ignored).
    pub fn client_addr(&self, peer: Option<std::net::IpAddr>, forwarded: Option<&str>) -> String {
        self.client_ip(peer, forwarded)
            .map_or_else(|| "unknown".to_owned(), client_key)
    }

    /// The full address [`client_addr`](Self::client_addr) makes its key
    /// from, IPv4-mapped IPv6 as IPv4: what a record keeps. `None` when the
    /// peer is not known.
    pub fn client_ip(
        &self,
        peer: Option<std::net::IpAddr>,
        forwarded: Option<&str>,
    ) -> Option<std::net::IpAddr> {
        let peer = peer?;
        let trusted = |ip: std::net::IpAddr| self.trusted_proxies.iter().any(|c| c.contains(ip));
        let mut ip = peer;
        if trusted(peer)
            && let Some(f) = forwarded
        {
            for hop in f.rsplit(',') {
                match hop.trim().parse::<std::net::IpAddr>() {
                    Ok(h) if trusted(h) => {}
                    Ok(h) => {
                        ip = h;
                        break;
                    }
                    // A hop that is not an address ends the trustworthy chain.
                    Err(_) => break,
                }
            }
        }
        Some(ip.to_canonical())
    }

    /// The path prefix of `public_url` (`/parla`), or an empty string.
    pub fn prefix(&self) -> String {
        let rest = self
            .public_url
            .split_once("://")
            .map_or(self.public_url.as_str(), |(_, r)| r);
        match rest.find('/') {
            Some(i) => rest[i..].trim_end_matches('/').to_owned(),
            None => String::new(),
        }
    }

    /// `public_url` with its scheme switched to the WebSocket one.
    pub fn events_url(&self) -> String {
        events_url_of(&self.public_url)
    }

    /// Largest request body accepted: a rich-text message is bigger than its
    /// plain text, so allow a multiple of `limits.message_bytes`.
    pub fn max_body_bytes(&self) -> usize {
        (self.limits.message_bytes as usize)
            .saturating_mul(4)
            .saturating_add(16 * 1024)
    }

    /// Reads `PARLA_SERVER_ADDR`, `PARLA_SERVER_DATA_DIR`,
    /// `PARLA_SERVER_PUBLIC_URL` and `PARLA_SERVER_DEV_TOKENS`
    /// (`alice=tok1,bob=tok2`). Dev tokens turn on demo seeding of an empty
    /// data directory.
    pub fn from_env() -> Result<(SocketAddr, Self), String> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let addr: SocketAddr = var("PARLA_SERVER_ADDR")
            .unwrap_or_else(|| "127.0.0.1:8085".into())
            .parse()
            .map_err(|e| format!("PARLA_SERVER_ADDR: {e}"))?;
        let public = var("PARLA_SERVER_PUBLIC_URL").unwrap_or_else(|| format!("http://{addr}"));
        let data = var("PARLA_SERVER_DATA_DIR").unwrap_or_else(|| "parla-data".into());
        let mut cfg = Self::new(&public, data);
        if let Some(t) = var("PARLA_SERVER_DEV_TOKENS") {
            cfg.dev_tokens = parse_dev_tokens(&t)?;
            cfg.seed_demo = !cfg.dev_tokens.is_empty();
        }
        cfg.auth.setup_token = var("PARLA_SERVER_SETUP_TOKEN");
        if let Some(n) = var("PARLA_SERVER_ORG_NAME") {
            cfg.org_name = n;
        }
        if let Some(q) = var("PARLA_SERVER_FILE_QUOTA_BYTES") {
            cfg.file_quota_bytes = Some(
                q.parse()
                    .map_err(|e| format!("PARLA_SERVER_FILE_QUOTA_BYTES: {e}"))?,
            );
        }
        Ok((addr, cfg))
    }
}

/// Parses `alice=tok1,bob=tok2` into `(token, handle)` pairs.
pub fn parse_dev_tokens(s: &str) -> Result<Vec<(String, String)>, String> {
    let mut out = vec![];
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (handle, token) = part
            .split_once('=')
            .ok_or_else(|| "PARLA_SERVER_DEV_TOKENS: expected handle=token".to_owned())?;
        if handle.is_empty() || token.len() < 4 {
            return Err("PARLA_SERVER_DEV_TOKENS: empty handle or token shorter than 4".into());
        }
        out.push((token.to_owned(), handle.to_owned()));
    }
    Ok(out)
}

/// `url` with its scheme switched to the WebSocket one.
pub fn events_url_of(url: &str) -> String {
    if let Some(r) = url.strip_prefix("https://") {
        format!("wss://{r}")
    } else if let Some(r) = url.strip_prefix("http://") {
        format!("ws://{r}")
    } else {
        url.to_owned()
    }
}

#[cfg(test)]
mod cidr_tests {
    use super::*;

    #[test]
    fn ranges_match_and_keys_group_ipv6_by_64() {
        let r = Cidr::parse("10.0.0.0/8").unwrap();
        assert!(r.contains("10.9.9.9".parse().unwrap()));
        assert!(!r.contains("11.0.0.1".parse().unwrap()));
        assert!(!r.contains("::1".parse().unwrap()));
        assert!(Cidr::parse("::1").unwrap().contains("::1".parse().unwrap()));
        assert!(Cidr::parse("10.0.0.0/33").is_err());
        assert!(
            Cidr::parse("0.0.0.0/0")
                .unwrap()
                .contains("1.2.3.4".parse().unwrap())
        );
        let a = client_key("2001:db8:1:2::1".parse().unwrap());
        let b = client_key("2001:db8:1:2:ffff::9".parse().unwrap());
        let c = client_key("2001:db8:1:3::1".parse().unwrap());
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn forwarded_for_is_believed_only_from_trusted_peers_and_right_to_left() {
        let mut cfg = Config::new("http://x", "/tmp");
        let peer = Some("10.0.0.5".parse().unwrap());
        assert_eq!(cfg.client_addr(peer, Some("6.6.6.6")), "10.0.0.5");
        cfg.trusted_proxies = vec![Cidr::parse("10.0.0.0/8").unwrap()];
        assert_eq!(cfg.client_addr(peer, Some("6.6.6.6")), "6.6.6.6");
        // The client forges the left; the proxies append the true address.
        assert_eq!(
            cfg.client_addr(peer, Some("1.1.1.1, 7.7.7.7, 10.1.1.1")),
            "7.7.7.7"
        );
        assert_eq!(
            cfg.client_addr(Some("9.9.9.9".parse().unwrap()), Some("1.1.1.1")),
            "9.9.9.9"
        );
        assert_eq!(cfg.client_addr(peer, None), "10.0.0.5");
    }

    #[test]
    fn the_full_address_and_the_throttle_key_come_from_the_same_hop() {
        let mut cfg = Config::new("http://x", "/tmp");
        cfg.trusted_proxies = vec![Cidr::parse("10.0.0.0/8").unwrap()];
        let peer = Some("10.0.0.5".parse().unwrap());
        let hops = Some("1.1.1.1, 2001:db8:1:2::9, 10.1.1.1");
        let ip = "2001:db8:1:2::9".parse().unwrap();
        assert_eq!(cfg.client_ip(peer, hops), Some(ip));
        assert_eq!(cfg.client_addr(peer, hops), client_key(ip));
        let direct = Some("9.9.9.9".parse().unwrap());
        assert_eq!(cfg.client_ip(direct, hops), direct);
        assert_eq!(cfg.client_ip(None, hops), None);
        assert_eq!(cfg.client_addr(None, hops), "unknown");
    }
}
