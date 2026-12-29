//! The configuration file and its environment overrides.
//!
//! One registry (`KEYS`) names every key, its environment variable, its
//! default and its documentation; parsing, `init`'s commented file and the
//! docs all come from it. Precedence: environment, then file, then default.
//! Unknown keys are rejected with their line number. A secret key `x` can
//! also be given as `x_file` (TOML) or `PARLA_SERVER_X_FILE` (environment): the
//! path of a file holding the value.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use crate::Config;
use crate::config::parse_dev_tokens;
use crate::ops::Level;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Str,
    Bool,
    Uint,
    /// A list of strings (TOML array, or comma separated in the environment).
    List,
    /// A string that may instead come from a file (`<key>_file`).
    Secret,
}

pub struct Key {
    /// `section.name`, as in the TOML file.
    pub name: &'static str,
    pub env: &'static str,
    pub kind: Kind,
    /// The default as written in the file; empty means "none".
    pub default: &'static str,
    pub doc: &'static str,
}

macro_rules! key {
    ($n:expr, $e:expr, $k:ident, $d:expr, $doc:expr) => {
        Key {
            name: $n,
            env: $e,
            kind: Kind::$k,
            default: $d,
            doc: $doc,
        }
    };
}

pub const KEYS: &[Key] = &[
    key!(
        "server.listen",
        "PARLA_SERVER_ADDR",
        Str,
        "127.0.0.1:8085",
        "Address and port to listen on."
    ),
    key!(
        "server.public_url",
        "PARLA_SERVER_PUBLIC_URL",
        Str,
        "",
        "The URL clients use, with an optional path prefix (https://chat.example.org/parla). Default: http://<listen>."
    ),
    key!(
        "server.data_dir",
        "PARLA_SERVER_DATA_DIR",
        Str,
        "parla-data",
        "Directory holding the database, files and the process lock. Relative to the config file."
    ),
    key!(
        "server.org_name",
        "PARLA_SERVER_ORG_NAME",
        Str,
        "Parla",
        "Name of the organisation created on an empty data directory."
    ),
    key!(
        "server.drain_seconds",
        "PARLA_SERVER_DRAIN_SECONDS",
        Uint,
        "20",
        "How long shutdown waits for in-flight requests after closing sockets with 4010."
    ),
    key!(
        "server.trusted_proxies",
        "PARLA_SERVER_TRUSTED_PROXIES",
        List,
        "[]",
        "Reverse proxies (CIDR ranges) whose X-Forwarded-For header is believed when throttling sign-in attempts and rate limiting by address. Empty: the header is ignored."
    ),
    key!(
        "auth.setup_token",
        "PARLA_SERVER_SETUP_TOKEN",
        Secret,
        "",
        "Token for the first-owner setup page. Default: a random one printed at start."
    ),
    key!(
        "auth.dev_tokens",
        "PARLA_SERVER_DEV_TOKENS",
        Secret,
        "",
        "Development bearer tokens as handle=token,handle=token. Seeds a demo organisation on an empty data directory. Never use in production."
    ),
    key!(
        "auth.password_login",
        "PARLA_SERVER_AUTH_PASSWORD_LOGIN",
        Bool,
        "true",
        "Offer sign-in with handle or email and a password."
    ),
    key!(
        "auth.access_token_ttl_seconds",
        "PARLA_SERVER_AUTH_ACCESS_TOKEN_TTL_SECONDS",
        Uint,
        "3600",
        "Lifetime of an access token."
    ),
    key!(
        "auth.refresh_token_ttl_seconds",
        "PARLA_SERVER_AUTH_REFRESH_TOKEN_TTL_SECONDS",
        Uint,
        "7776000",
        "Lifetime of a refresh token (ninety days). Each use rotates it."
    ),
    key!(
        "auth.web_refresh_token_ttl_seconds",
        "PARLA_SERVER_AUTH_WEB_REFRESH_TOKEN_TTL_SECONDS",
        Uint,
        "7776000",
        "Lifetime of a browser client's refresh token (ninety days). Each use rotates it."
    ),
    key!(
        "auth.web_redirect_uris",
        "PARLA_SERVER_AUTH_WEB_REDIRECT_URIS",
        List,
        "[]",
        "Extra https redirect addresses the browser client may use, matched exactly. The server's own /app/callback/ needs no entry."
    ),
    key!(
        "auth.anon_sessions_per_address",
        "PARLA_SERVER_AUTH_ANON_SESSIONS_PER_ADDRESS",
        Uint,
        "50",
        "Anonymous sign-in page sessions one client address may hold; its oldest are dropped first. 0 removes the per-address cap (the global cap stays)."
    ),
    key!(
        "files.quota_bytes",
        "PARLA_SERVER_FILE_QUOTA_BYTES",
        Uint,
        "",
        "Bytes of files one workspace may hold. Default: no quota."
    ),
    key!(
        "files.upload_ttl_seconds",
        "PARLA_SERVER_FILES_UPLOAD_TTL_SECONDS",
        Uint,
        "900",
        "Lifetime of an upload link."
    ),
    key!(
        "actions.source_address",
        "PARLA_SERVER_ACTIONS_SOURCE_ADDRESS",
        Bool,
        "true",
        "Keep the source address in action records."
    ),
    key!(
        "actions.retention_days",
        "PARLA_SERVER_ACTIONS_RETENTION_DAYS",
        Uint,
        "90",
        "Days action records are kept, at least 1. Reading from a trimmed cursor is an error."
    ),
    key!(
        "actions.file_downloads",
        "PARLA_SERVER_ACTIONS_FILE_DOWNLOADS",
        Bool,
        "true",
        "Record served file contents, public links included."
    ),
    key!(
        "actions.exports",
        "PARLA_SERVER_ACTIONS_EXPORTS",
        Bool,
        "true",
        "Record export requests, completions, links and downloads."
    ),
    key!(
        "actions.csv_downloads",
        "PARLA_SERVER_ACTIONS_CSV_DOWNLOADS",
        Bool,
        "true",
        "Record members and list CSV downloads."
    ),
    key!(
        "actions.token_use",
        "PARLA_SERVER_ACTIONS_TOKEN_USE",
        Bool,
        "true",
        "Record the use of API tokens."
    ),
    key!(
        "actions.token_use_interval_seconds",
        "PARLA_SERVER_ACTIONS_TOKEN_USE_INTERVAL_SECONDS",
        Uint,
        "3600",
        "At most one record per token and address in this time, at least 1."
    ),
    key!(
        "previews.enabled",
        "PARLA_SERVER_PREVIEWS_ENABLED",
        Bool,
        "true",
        "Fetch link previews. Off removes the link_previews capability and nothing is fetched."
    ),
    key!(
        "previews.max_links",
        "PARLA_SERVER_PREVIEWS_MAX_LINKS",
        Uint,
        "3",
        "Links of one message that get a card."
    ),
    key!(
        "previews.workers",
        "PARLA_SERVER_PREVIEWS_WORKERS",
        Uint,
        "2",
        "Fetch workers (a fixed number)."
    ),
    key!(
        "previews.queue",
        "PARLA_SERVER_PREVIEWS_QUEUE",
        Uint,
        "256",
        "Messages waiting for a worker; more are skipped."
    ),
    key!(
        "previews.cache_entries",
        "PARLA_SERVER_PREVIEWS_CACHE_ENTRIES",
        Uint,
        "512",
        "Cached preview results (per URL)."
    ),
    key!(
        "previews.cache_ttl_seconds",
        "PARLA_SERVER_PREVIEWS_CACHE_TTL_SECONDS",
        Uint,
        "3600",
        "How long a cached result is used."
    ),
    key!(
        "previews.image_keep",
        "PARLA_SERVER_PREVIEWS_IMAGE_KEEP",
        Uint,
        "2000",
        "Preview images kept in the blob store."
    ),
    key!(
        "previews.allow_hosts",
        "PARLA_SERVER_PREVIEWS_ALLOW_HOSTS",
        List,
        "[]",
        "Hosts (names or addresses) exempt from the private-address rules, for previews of internal sites."
    ),
    key!(
        "previews.allow_ports",
        "PARLA_SERVER_PREVIEWS_ALLOW_PORTS",
        List,
        "[]",
        "Ports allowed besides 80 and 443."
    ),
    key!(
        "previews.connect_timeout_ms",
        "PARLA_SERVER_PREVIEWS_CONNECT_TIMEOUT_MS",
        Uint,
        "5000",
        "Connect timeout of a preview fetch."
    ),
    key!(
        "previews.total_timeout_ms",
        "PARLA_SERVER_PREVIEWS_TOTAL_TIMEOUT_MS",
        Uint,
        "10000",
        "Time budget of one preview fetch, redirects included."
    ),
    key!(
        "previews.max_html_bytes",
        "PARLA_SERVER_PREVIEWS_MAX_HTML_BYTES",
        Uint,
        "524288",
        "At most this much of a page is read."
    ),
    key!(
        "previews.max_image_bytes",
        "PARLA_SERVER_PREVIEWS_MAX_IMAGE_BYTES",
        Uint,
        "2097152",
        "Largest preview image accepted."
    ),
    key!(
        "log.format",
        "PARLA_SERVER_LOG_FORMAT",
        Str,
        "text",
        "text or json; logs go to standard error."
    ),
    key!(
        "log.level",
        "PARLA_SERVER_LOG_LEVEL",
        Str,
        "info",
        "error, warn, info or debug."
    ),
    key!(
        "metrics.listen",
        "PARLA_SERVER_METRICS_LISTEN",
        Str,
        "",
        "Serve /metrics and /healthz on this separate address (not public by default). Without it and without a token there is no /metrics."
    ),
    key!(
        "metrics.token",
        "PARLA_SERVER_METRICS_TOKEN",
        Secret,
        "",
        "Bearer token for /metrics. With no separate listener it enables /metrics on the main listener."
    ),
    key!(
        "webhooks.max_body_bytes",
        "PARLA_SERVER_WEBHOOKS_MAX_BODY_BYTES",
        Uint,
        "65536",
        "Largest body of an incoming webhook post."
    ),
    key!(
        "rate_limits.enabled",
        "PARLA_SERVER_RATE_LIMITS_ENABLED",
        Bool,
        "true",
        "Rate limiting of the API. Leave it on; turn it off only behind a proxy that limits for you."
    ),
    key!(
        "rate_limits.address_factor",
        "PARLA_SERVER_RATE_LIMITS_ADDRESS_FACTOR",
        Uint,
        "10",
        "An address's bucket is this many times a token's (many people may share an address)."
    ),
    key!(
        "rate_limits.cap",
        "PARLA_SERVER_RATE_LIMITS_CAP",
        Uint,
        "50000",
        "Buckets kept in memory; the oldest idle ones go first."
    ),
    key!(
        "rate_limits.read_burst",
        "PARLA_SERVER_RATE_LIMITS_READ_BURST",
        Uint,
        "1000",
        "Burst of read requests (the bucket's size)."
    ),
    key!(
        "rate_limits.read_per_second",
        "PARLA_SERVER_RATE_LIMITS_READ_PER_SECOND",
        Uint,
        "200",
        "Refill of read requests, per second."
    ),
    key!(
        "rate_limits.write_burst",
        "PARLA_SERVER_RATE_LIMITS_WRITE_BURST",
        Uint,
        "600",
        "Burst of write requests (the bucket's size)."
    ),
    key!(
        "rate_limits.write_per_second",
        "PARLA_SERVER_RATE_LIMITS_WRITE_PER_SECOND",
        Uint,
        "100",
        "Refill of write requests, per second."
    ),
    key!(
        "rate_limits.upload_burst",
        "PARLA_SERVER_RATE_LIMITS_UPLOAD_BURST",
        Uint,
        "300",
        "Burst of uploads (the bucket's size)."
    ),
    key!(
        "rate_limits.upload_per_second",
        "PARLA_SERVER_RATE_LIMITS_UPLOAD_PER_SECOND",
        Uint,
        "50",
        "Refill of uploads, per second."
    ),
    key!(
        "rate_limits.search_burst",
        "PARLA_SERVER_RATE_LIMITS_SEARCH_BURST",
        Uint,
        "300",
        "Burst of searches (the bucket's size)."
    ),
    key!(
        "rate_limits.search_per_second",
        "PARLA_SERVER_RATE_LIMITS_SEARCH_PER_SECOND",
        Uint,
        "50",
        "Refill of searches, per second."
    ),
    key!(
        "rate_limits.auth_burst",
        "PARLA_SERVER_RATE_LIMITS_AUTH_BURST",
        Uint,
        "300",
        "Burst of sign-in and token requests (the bucket's size)."
    ),
    key!(
        "rate_limits.auth_per_second",
        "PARLA_SERVER_RATE_LIMITS_AUTH_PER_SECOND",
        Uint,
        "30",
        "Refill of sign-in and token requests, per second."
    ),
    key!(
        "rate_limits.webhook_burst",
        "PARLA_SERVER_RATE_LIMITS_WEBHOOK_BURST",
        Uint,
        "120",
        "Burst of posts to one incoming webhook (the bucket's size)."
    ),
    key!(
        "rate_limits.webhook_per_second",
        "PARLA_SERVER_RATE_LIMITS_WEBHOOK_PER_SECOND",
        Uint,
        "20",
        "Refill of posts to one incoming webhook, per second."
    ),
    key!(
        "rate_limits.socket_burst",
        "PARLA_SERVER_RATE_LIMITS_SOCKET_BURST",
        Uint,
        "200",
        "Burst of frames a client sends on one event socket (the bucket's size)."
    ),
    key!(
        "rate_limits.socket_per_second",
        "PARLA_SERVER_RATE_LIMITS_SOCKET_PER_SECOND",
        Uint,
        "50",
        "Refill of frames a client sends on one event socket, per second."
    ),
    key!(
        "rate_limits.inbound_mail_burst",
        "PARLA_SERVER_RATE_LIMITS_INBOUND_MAIL_BURST",
        Uint,
        "20",
        "Burst of messages posted by email through one forwarding address (the bucket's size). Mail over the limit is dropped."
    ),
    key!(
        "rate_limits.inbound_mail_per_minute",
        "PARLA_SERVER_RATE_LIMITS_INBOUND_MAIL_PER_MINUTE",
        Uint,
        "6",
        "Refill of messages posted by email through one forwarding address, per minute."
    ),
    key!(
        "inbound_mail.domain",
        "PARLA_SERVER_INBOUND_MAIL_DOMAIN",
        Str,
        "",
        "Domain of the forwarding addresses people create to post to a conversation by email, for example mail.example.org. Setting it (with inbound_mail.secret) turns posting by email on; the operator's mail system hands messages to POST /v1/inbound/mail."
    ),
    key!(
        "inbound_mail.secret",
        "PARLA_SERVER_INBOUND_MAIL_SECRET",
        Secret,
        "",
        "Shared secret the mail system sends in the X-Parla-Inbound-Secret header of every hand-off. At least 32 characters. Also accepted as inbound_mail.secret_file."
    ),
    key!(
        "inbound_mail.max_message_bytes",
        "PARLA_SERVER_INBOUND_MAIL_MAX_MESSAGE_BYTES",
        Uint,
        "10485760",
        "Largest raw message the hand-off accepts (answered 413 above it)."
    ),
    key!(
        "encryption.master_key",
        "PARLA_SERVER_ENCRYPTION_MASTER_KEY",
        Secret,
        "",
        "Master key (32 random bytes, base64) that turns on encryption at rest: blobs, TOTP secrets and the password pepper. Keep it outside the data directory and back it up separately; without it the data cannot be read. Default: encryption at rest is off."
    ),
    key!(
        "encryption.previous_master_keys",
        "PARLA_SERVER_ENCRYPTION_PREVIOUS_MASTER_KEYS",
        List,
        "[]",
        "Earlier master keys, needed until `parla-server admin rotate-key` has re-wrapped the data keys."
    ),
    key!(
        "media.url",
        "PARLA_SERVER_MEDIA_URL",
        Str,
        "",
        "Address clients connect to for calls, for example wss://media.example.org. Setting it (with media.key) turns calls on; media never passes through this server."
    ),
    key!(
        "media.key",
        "PARLA_SERVER_MEDIA_KEY",
        Secret,
        "",
        "Shared secret (at least 32 characters) that signs the short-lived room tokens the media server checks."
    ),
    key!(
        "media.token_ttl_seconds",
        "PARLA_SERVER_MEDIA_TOKEN_TTL_SECONDS",
        Uint,
        "300",
        "Life of a call join token, in seconds (1 to 300)."
    ),
    key!(
        "media.relay",
        "PARLA_SERVER_MEDIA_RELAY",
        Bool,
        "false",
        "Turns calls on with the server's own media relay (WebSocket on the main listener, WebTransport when configured). Media passes through this server; use media.url instead for an external media server. Cannot be combined with media.url."
    ),
    key!(
        "media.max_people",
        "PARLA_SERVER_MEDIA_MAX_PEOPLE",
        Uint,
        "50",
        "People in one call (relay). At most 100."
    ),
    key!(
        "media.webinar_attendees",
        "PARLA_SERVER_MEDIA_WEBINAR_ATTENDEES",
        Uint,
        "500",
        "Attendees of one webinar, members and guests together (relay). At most 900; the stage counts toward media.max_people."
    ),
    key!(
        "media.max_video_senders",
        "PARLA_SERVER_MEDIA_MAX_VIDEO_SENDERS",
        Uint,
        "9",
        "Cameras on at once in one call (relay). At most 16."
    ),
    key!(
        "media.max_screen_shares",
        "PARLA_SERVER_MEDIA_MAX_SCREEN_SHARES",
        Uint,
        "2",
        "Screen shares at once in one call (relay). At most 4."
    ),
    key!(
        "media.max_sessions_per_person",
        "PARLA_SERVER_MEDIA_MAX_SESSIONS_PER_PERSON",
        Uint,
        "3",
        "Media connections one person may hold in one call, one per device (relay). 1 to 3."
    ),
    key!(
        "media.max_bitrate_kbps",
        "PARLA_SERVER_MEDIA_MAX_BITRATE_KBPS",
        Uint,
        "2500",
        "Most one sender may send, audio, video and screen together, in kbit/s (relay). At most 8000; the excess is dropped."
    ),
    key!(
        "media.call_bitrate_kbps",
        "PARLA_SERVER_MEDIA_CALL_BITRATE_KBPS",
        Uint,
        "",
        "Cap on all senders of one call together, in kbit/s (relay). Video is dropped before audio. Default: no cap. An extension can set it per organisation."
    ),
    key!(
        "media.org_bitrate_kbps",
        "PARLA_SERVER_MEDIA_ORG_BITRATE_KBPS",
        Uint,
        "",
        "Cap on all calls of one organisation together, in kbit/s (relay). Default: no cap. An extension can set it per organisation."
    ),
    key!(
        "media.max_packet_bytes",
        "PARLA_SERVER_MEDIA_MAX_PACKET_BYTES",
        Uint,
        "1048576",
        "Largest media packet (relay); a larger one closes the connection. 1024 to 4194304."
    ),
    key!(
        "media.webtransport_listen",
        "PARLA_SERVER_MEDIA_WEBTRANSPORT_LISTEN",
        Str,
        "",
        "UDP address for WebTransport over QUIC, for example 0.0.0.0:4433 (relay). Needs media.tls_cert_file and media.tls_key_file. Default: WebTransport is off and calls use WebSocket only."
    ),
    key!(
        "media.webtransport_url",
        "PARLA_SERVER_MEDIA_WEBTRANSPORT_URL",
        Str,
        "",
        "Public address of the WebTransport listener, for example https://calls.example.org:4433. An https origin: host name or IPv4 address and optional port, no path; anything else stops the server at startup. Default: the host of the workspace's public URL and the port of media.webtransport_listen."
    ),
    key!(
        "media.tls_cert_file",
        "PARLA_SERVER_MEDIA_TLS_CERT_FILE",
        Str,
        "",
        "PEM certificate chain the WebTransport listener shows. Browsers need one they trust (the one the reverse proxy uses). Read again when the file changes: the first client after a change may still see the old one."
    ),
    key!(
        "media.tls_key_file",
        "PARLA_SERVER_MEDIA_TLS_KEY_FILE",
        Str,
        "",
        "PEM private key of media.tls_cert_file. Keep it readable by the server only."
    ),
    key!(
        "push.relay_url",
        "PARLA_SERVER_PUSH_RELAY_URL",
        Str,
        "",
        "HTTPS address of the push relay the server posts signed notification payloads to. Setting it (with push.relay_key) turns push on; the relay talks to the platform push services."
    ),
    key!(
        "push.relay_key",
        "PARLA_SERVER_PUSH_RELAY_KEY",
        Secret,
        "",
        "Shared secret that signs each push relay request (header X-Parla-Signature). Also accepted as push.relay_key_file."
    ),
    key!(
        "mail.host",
        "PARLA_SERVER_MAIL_HOST",
        Str,
        "",
        "SMTP server that sends invitations, verification codes, password resets, missed-activity digests and export links. Default: no mail."
    ),
    key!(
        "mail.port",
        "PARLA_SERVER_MAIL_PORT",
        Uint,
        "",
        "SMTP port. Default: 587 for starttls, 465 for tls, 25 for none."
    ),
    key!(
        "mail.encryption",
        "PARLA_SERVER_MAIL_ENCRYPTION",
        Str,
        "starttls",
        "Connection security: starttls, tls or none (none only for a trusted local relay)."
    ),
    key!(
        "mail.username",
        "PARLA_SERVER_MAIL_USERNAME",
        Str,
        "",
        "SMTP user name (AUTH PLAIN). Needs mail.password."
    ),
    key!(
        "mail.password",
        "PARLA_SERVER_MAIL_PASSWORD",
        Secret,
        "",
        "SMTP password."
    ),
    key!(
        "mail.from",
        "PARLA_SERVER_MAIL_FROM",
        Str,
        "",
        "Sender address, `address` or `Name <address>`. Required with mail.host."
    ),
    key!(
        "mail.reply_to",
        "PARLA_SERVER_MAIL_REPLY_TO",
        Str,
        "",
        "Reply-To address. Default: none."
    ),
    key!(
        "mail.per_recipient_per_hour",
        "PARLA_SERVER_MAIL_PER_RECIPIENT_PER_HOUR",
        Uint,
        "10",
        "Messages one address may be sent per hour; further ones are refused."
    ),
    key!(
        "blobs.backend",
        "PARLA_SERVER_BLOBS_BACKEND",
        Str,
        "disk",
        "Where file contents are stored: `disk` (a directory under the data directory) or `s3` (any S3-compatible object store, on this machine or a remote service). Encryption at rest applies on top of either."
    ),
    key!(
        "blobs.s3_endpoint",
        "PARLA_SERVER_BLOBS_S3_ENDPOINT",
        Str,
        "",
        "Object store address, for example https://objects.example.org or http://127.0.0.1:9000. Required with blobs.backend = s3."
    ),
    key!(
        "blobs.s3_region",
        "PARLA_SERVER_BLOBS_S3_REGION",
        Str,
        "us-east-1",
        "Region the requests are signed for."
    ),
    key!(
        "blobs.s3_bucket",
        "PARLA_SERVER_BLOBS_S3_BUCKET",
        Str,
        "",
        "Bucket holding the blobs. Required with blobs.backend = s3; it must exist."
    ),
    key!(
        "blobs.s3_prefix",
        "PARLA_SERVER_BLOBS_S3_PREFIX",
        Str,
        "",
        "Prefix of every object name, ending in `/` (for example `parla/`). Lets several organisations or servers share a bucket."
    ),
    key!(
        "blobs.s3_access_key",
        "PARLA_SERVER_BLOBS_S3_ACCESS_KEY",
        Secret,
        "",
        "Access key id of the object store account. Also accepted as blobs.s3_access_key_file."
    ),
    key!(
        "blobs.s3_secret_key",
        "PARLA_SERVER_BLOBS_S3_SECRET_KEY",
        Secret,
        "",
        "Secret access key of the object store account. Also accepted as blobs.s3_secret_key_file."
    ),
    key!(
        "blobs.s3_path_style",
        "PARLA_SERVER_BLOBS_S3_PATH_STYLE",
        Bool,
        "true",
        "Address the bucket as endpoint/bucket/key (true) or as bucket.endpoint/key (false)."
    ),
    key!(
        "blobs.s3_sse",
        "PARLA_SERVER_BLOBS_S3_SSE",
        Str,
        "",
        "Value of the server-side encryption header sent with every write (for example AES256), when the store should encrypt as well. Default: none."
    ),
    key!(
        "blobs.s3_part_size_mib",
        "PARLA_SERVER_BLOBS_S3_PART_SIZE_MIB",
        Uint,
        "8",
        "Size in MiB of the parts of a multipart upload (5 to 512); it is also the memory one upload holds."
    ),
    key!(
        "storage.backend",
        "PARLA_SERVER_STORAGE_BACKEND",
        Str,
        "sqlite",
        "`sqlite` (the database file in the data directory) or `postgres` (an external PostgreSQL database; one server process uses it, see docs/operations.md, PostgreSQL storage)."
    ),
    key!(
        "storage.postgres_url",
        "PARLA_SERVER_STORAGE_POSTGRES_URL",
        Secret,
        "",
        "Connection string of the organisation's database, postgresql://user:password@host:5432/dbname. Required with storage.backend = postgres. Also accepted as storage.postgres_url_file."
    ),
    key!(
        "storage.postgres_pool",
        "PARLA_SERVER_STORAGE_POSTGRES_POOL",
        Uint,
        "8",
        "Most connections the server opens to the database (1 to 256)."
    ),
    key!(
        "storage.postgres_tls",
        "PARLA_SERVER_STORAGE_POSTGRES_TLS",
        Str,
        "require",
        "`require` (TLS, verified against the system roots) or `disable` (plain connection, only on a trusted network)."
    ),
];

pub fn key(name: &str) -> Option<&'static Key> {
    KEYS.iter().find(|k| k.name == name)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    S(String),
    B(bool),
    U(u64),
    L(Vec<String>),
}

/// The settings after file and environment, before they become a `Config`.
#[derive(Debug, Default)]
pub struct Resolved {
    pub vals: BTreeMap<&'static str, Val>,
}

impl Resolved {
    pub fn str(&self, name: &str) -> Option<&str> {
        match self.vals.get(name) {
            Some(Val::S(s)) => Some(s),
            _ => None,
        }
    }
    pub fn bool(&self, name: &str) -> Option<bool> {
        match self.vals.get(name) {
            Some(Val::B(b)) => Some(*b),
            _ => None,
        }
    }
    pub fn uint(&self, name: &str) -> Option<u64> {
        match self.vals.get(name) {
            Some(Val::U(n)) => Some(*n),
            _ => None,
        }
    }
    pub fn list(&self, name: &str) -> Vec<String> {
        match self.vals.get(name) {
            Some(Val::L(v)) => v.clone(),
            _ => vec![],
        }
    }
}

/// What a loaded configuration says.
#[derive(Debug)]
pub struct Loaded {
    pub listen: SocketAddr,
    pub config: Config,
    pub path: Option<PathBuf>,
    pub resolved: Resolved,
}

// ---------------------------------------------------------------- the file

/// Line numbers (1-based) of every `section.key` in the file, found by a
/// light scan; unknown sections and keys are errors with their line.
fn scan(text: &str) -> Result<BTreeMap<String, usize>, String> {
    let mut lines = BTreeMap::new();
    let mut section = String::new();
    let mut depth = 0i32; // brackets of a multi-line array value
    let mut in_str = false;
    for (n, raw) in text.lines().enumerate() {
        let n = n + 1;
        if depth > 0 {
            for c in raw.chars() {
                match c {
                    '"' => in_str = !in_str,
                    '#' if !in_str => break,
                    '[' if !in_str => depth += 1,
                    ']' if !in_str => depth -= 1,
                    _ => {}
                }
            }
            continue;
        }
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(h) = line.strip_prefix('[') {
            let h = h.split('#').next().unwrap_or("").trim();
            let name = h
                .strip_suffix(']')
                .ok_or_else(|| format!("line {n}: malformed section header"))?
                .trim();
            if name.starts_with('[') || !KEYS.iter().any(|k| k.name.split('.').next() == Some(name))
            {
                return Err(format!("line {n}: unknown section `[{name}]`"));
            }
            section = name.to_owned();
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!("line {n}: expected `key = value`"));
        };
        let k = k.trim();
        let full = if section.is_empty() {
            k.to_owned()
        } else {
            format!("{section}.{k}")
        };
        let base = full.strip_suffix("_file").unwrap_or(&full);
        let known = key(&full).is_some() || key(base).is_some_and(|key| key.kind == Kind::Secret);
        if !known {
            return Err(format!("line {n}: unknown key `{full}`"));
        }
        if lines.insert(full.clone(), n).is_some() {
            return Err(format!("line {n}: `{full}` is set twice"));
        }
        for c in v.chars() {
            match c {
                '"' => in_str = !in_str,
                '#' if !in_str => break,
                '[' if !in_str => depth += 1,
                ']' if !in_str => depth -= 1,
                _ => {}
            }
        }
        in_str = false;
    }
    Ok(lines)
}

fn from_toml(
    key: &Key,
    v: &toml::Value,
    line: usize,
    base: &Path,
    is_file: bool,
) -> Result<Val, String> {
    let bad = |what: &str| format!("line {line}: `{}` must be {what}", key.name);
    if is_file {
        let p = v.as_str().ok_or_else(|| bad("a path (string)"))?;
        return read_secret(&resolve(base, p))
            .map(Val::S)
            .map_err(|e| format!("line {line}: {e}"));
    }
    match key.kind {
        Kind::Str | Kind::Secret => v
            .as_str()
            .map(|s| Val::S(s.to_owned()))
            .ok_or_else(|| bad("a string")),
        Kind::Bool => v.as_bool().map(Val::B).ok_or_else(|| bad("true or false")),
        Kind::Uint => v
            .as_integer()
            .and_then(|n| u64::try_from(n).ok())
            .map(Val::U)
            .ok_or_else(|| bad("a non-negative integer")),
        Kind::List => v
            .as_array()
            .and_then(|a| {
                a.iter()
                    .map(|x| match x {
                        toml::Value::String(s) => Some(s.clone()),
                        toml::Value::Integer(n) => Some(n.to_string()),
                        _ => None,
                    })
                    .collect::<Option<Vec<_>>>()
            })
            .map(Val::L)
            .ok_or_else(|| bad("a list of strings or numbers")),
    }
}

fn resolve(base: &Path, p: &str) -> PathBuf {
    let p = Path::new(p);
    if p.is_absolute() {
        p.to_owned()
    } else {
        base.join(p)
    }
}

/// A secret read from a file: the first line, trimmed.
pub fn read_secret(path: &Path) -> Result<String, String> {
    let s = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read secret file {}: {e}", path.display()))?;
    let v = s.trim().to_owned();
    if v.is_empty() {
        return Err(format!("secret file {} is empty", path.display()));
    }
    Ok(v)
}

fn from_env(key: &Key, raw: &str, var: &str) -> Result<Val, String> {
    let bad = |what: &str| format!("{var}: expected {what}");
    match key.kind {
        Kind::Str | Kind::Secret => Ok(Val::S(raw.to_owned())),
        Kind::Bool => match raw.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Ok(Val::B(true)),
            "0" | "false" | "no" | "off" => Ok(Val::B(false)),
            _ => Err(bad("true or false")),
        },
        Kind::Uint => raw
            .trim()
            .parse()
            .map(Val::U)
            .map_err(|_| bad("a non-negative integer")),
        Kind::List => Ok(Val::L(
            raw.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
        )),
    }
}

/// Reads the file (if any) and the environment into one set of values.
pub fn resolve_all(
    path: Option<&Path>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Resolved, String> {
    let nonempty = |k: &str| env(k).filter(|v| !v.trim().is_empty());
    let mut out = Resolved::default();
    let mut from_file: BTreeMap<&'static str, bool> = BTreeMap::new();
    if let Some(p) = path {
        let label = p.display().to_string();
        let text = std::fs::read_to_string(p).map_err(|e| format!("{label}: {e}"))?;
        let lines = scan(&text).map_err(|e| format!("{label}: {e}"))?;
        let table: toml::Table = text.parse().map_err(|e: toml::de::Error| {
            let msg = e.message().to_owned();
            match e.span() {
                Some(s) => {
                    let line = text[..s.start.min(text.len())].matches('\n').count() + 1;
                    format!("{label}: line {line}: {msg}")
                }
                None => format!("{label}: {msg}"),
            }
        })?;
        let base = p
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        for k in KEYS {
            let (sec, name) = k.name.split_once('.').expect("section.key");
            let Some(t) = table.get(sec).and_then(toml::Value::as_table) else {
                continue;
            };
            let direct = t.get(name);
            let file = (k.kind == Kind::Secret)
                .then(|| t.get(&format!("{name}_file")))
                .flatten();
            let wrap = |e: String| format!("{label}: {e}");
            match (direct, file) {
                (Some(_), Some(_)) => {
                    return Err(wrap(format!(
                        "line {}: set either `{}` or `{}_file`, not both",
                        lines[&format!("{}_file", k.name)],
                        k.name,
                        k.name
                    )));
                }
                (Some(v), None) => {
                    out.vals.insert(
                        k.name,
                        from_toml(k, v, lines[k.name], base, false).map_err(wrap)?,
                    );
                    from_file.insert(k.name, true);
                }
                (None, Some(v)) => {
                    let ln = lines[&format!("{}_file", k.name)];
                    out.vals
                        .insert(k.name, from_toml(k, v, ln, base, true).map_err(wrap)?);
                    from_file.insert(k.name, true);
                }
                (None, None) => {}
            }
        }
    }
    for k in KEYS {
        let file_var = format!("{}_FILE", k.env);
        let (direct, file) = (
            nonempty(k.env),
            (k.kind == Kind::Secret)
                .then(|| nonempty(&file_var))
                .flatten(),
        );
        match (direct, file) {
            (Some(_), Some(_)) => {
                return Err(format!("set either {} or {file_var}, not both", k.env));
            }
            (Some(v), None) => {
                out.vals.insert(k.name, from_env(k, &v, k.env)?);
            }
            (None, Some(f)) => {
                out.vals.insert(k.name, Val::S(read_secret(Path::new(&f))?));
            }
            (None, None) => {}
        }
    }
    // Relative data directories of the file are relative to the file.
    if let (Some(p), Some(true)) = (path, from_file.get("server.data_dir")) {
        if !out.vals.contains_key("server.data_dir") {
            return Ok(out);
        }
        // An environment value wins and stays as given; a file value is
        // resolved against the file's directory.
        let env_set = nonempty("PARLA_SERVER_DATA_DIR").is_some();
        if !env_set && let Some(Val::S(d)) = out.vals.get("server.data_dir").cloned() {
            let base = p
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            out.vals.insert(
                "server.data_dir",
                Val::S(resolve(base, &d).display().to_string()),
            );
        }
    }
    Ok(out)
}

/// `media.webtransport_url`: an https origin (scheme, host, optional port).
/// Clients are handed the value as set while the pages' policies get its
/// origin, so a path, a query or a scheme the policy cannot name would block
/// WebTransport without a word.
fn webtransport_url(value: Option<&str>) -> Result<String, String> {
    let Some(v) = value.filter(|v| !v.trim().is_empty()) else {
        return Ok(String::new());
    };
    let bad = || {
        format!(
            "media.webtransport_url: must be an https address of a host name or IPv4 address and an optional port, with no path, for example https://calls.example.org:4433 (got {v})"
        )
    };
    let u = url::Url::parse(v.trim()).map_err(|_| bad())?;
    if crate::web_client::https_origin(v).is_none()
        || u.path() != "/"
        || u.query().is_some()
        || u.fragment().is_some()
        || !u.username().is_empty()
        || u.password().is_some()
    {
        return Err(bad());
    }
    Ok(v.trim_end_matches('/').to_owned())
}

/// Builds the server `Config` from resolved values.
pub fn build(r: &Resolved) -> Result<(SocketAddr, Config), String> {
    let listen: SocketAddr = r
        .str("server.listen")
        .unwrap_or("127.0.0.1:8085")
        .parse()
        .map_err(|e| format!("server.listen: {e}"))?;
    let public = r
        .str("server.public_url")
        .map_or_else(|| format!("http://{listen}"), str::to_owned);
    let data = r.str("server.data_dir").unwrap_or("parla-data");
    let mut c = Config::new(&public, data);
    c.listen_ips = if listen.ip().is_unspecified() {
        vec![]
    } else {
        vec![listen.ip()]
    };
    if let Some(n) = r.str("server.org_name") {
        c.org_name = n.to_owned();
    }
    if let Some(n) = r.uint("server.drain_seconds") {
        c.ops.drain_seconds = n;
    }
    c.trusted_proxies = r
        .list("server.trusted_proxies")
        .iter()
        .map(|s| crate::config::Cidr::parse(s).map_err(|e| format!("server.trusted_proxies: {e}")))
        .collect::<Result<_, _>>()?;
    if let Some(v) = r.bool("actions.source_address") {
        c.actions.source_address = v;
    }
    if let Some(n) = r.uint("actions.retention_days") {
        if n == 0 {
            return Err("actions.retention_days: must be at least 1".into());
        }
        c.actions.retention_days = n;
    }
    if let Some(v) = r.bool("actions.file_downloads") {
        c.actions.file_downloads = v;
    }
    if let Some(v) = r.bool("actions.exports") {
        c.actions.exports = v;
    }
    if let Some(v) = r.bool("actions.csv_downloads") {
        c.actions.csv_downloads = v;
    }
    if let Some(v) = r.bool("actions.token_use") {
        c.actions.token_use = v;
    }
    if let Some(n) = r.uint("actions.token_use_interval_seconds") {
        if n == 0 {
            return Err("actions.token_use_interval_seconds: must be at least 1".into());
        }
        c.actions.token_use_interval_seconds = n;
    }
    c.auth.setup_token = r.str("auth.setup_token").map(str::to_owned);
    if let Some(t) = r.str("auth.dev_tokens") {
        c.dev_tokens = parse_dev_tokens(t)?;
        c.seed_demo = !c.dev_tokens.is_empty();
    }
    c.file_quota_bytes = r.uint("files.quota_bytes");
    if let Some(n) = r.uint("files.upload_ttl_seconds") {
        c.upload_ttl_s = n;
    }
    let p = &mut c.previews;
    if let Some(v) = r.bool("previews.enabled") {
        p.enabled = v;
    }
    macro_rules! num {
        ($f:ident, $k:expr, $t:ty) => {
            if let Some(v) = r.uint($k) {
                p.$f = <$t>::try_from(v).map_err(|_| format!("{}: too large", $k))?;
            }
        };
    }
    num!(max_links, "previews.max_links", usize);
    num!(workers, "previews.workers", usize);
    num!(queue, "previews.queue", usize);
    num!(cache_entries, "previews.cache_entries", usize);
    num!(cache_ttl_s, "previews.cache_ttl_seconds", u64);
    num!(image_keep, "previews.image_keep", usize);
    num!(connect_timeout_ms, "previews.connect_timeout_ms", u64);
    num!(total_timeout_ms, "previews.total_timeout_ms", u64);
    num!(max_html_bytes, "previews.max_html_bytes", usize);
    num!(max_image_bytes, "previews.max_image_bytes", usize);
    p.allow_hosts = r.list("previews.allow_hosts");
    p.allow_ports = r
        .list("previews.allow_ports")
        .iter()
        .map(|s| {
            s.parse::<u16>()
                .map_err(|_| format!("previews.allow_ports: `{s}` is not a port"))
        })
        .collect::<Result<_, _>>()?;
    match r.str("log.format").unwrap_or("text") {
        "text" => c.ops.log_json = false,
        "json" => c.ops.log_json = true,
        o => return Err(format!("log.format: `{o}` is not text or json")),
    }
    if let Some(l) = r.str("log.level") {
        c.ops.log_level = Level::parse(l)
            .ok_or_else(|| format!("log.level: `{l}` is not error, warn, info or debug"))?;
    }
    c.ops.metrics_listen = r
        .str("metrics.listen")
        .map(|s| s.parse().map_err(|e| format!("metrics.listen: {e}")))
        .transpose()?;
    c.ops.metrics_token = r.str("metrics.token").map(str::to_owned);
    if let Some(v) = r.bool("auth.password_login") {
        c.auth.password_login = v;
    }
    if let Some(n) = r.uint("auth.access_token_ttl_seconds") {
        c.auth.access_ttl_s = n;
    }
    if let Some(n) = r.uint("auth.refresh_token_ttl_seconds") {
        c.auth.refresh_ttl_s = n;
    }
    if let Some(n) = r.uint("auth.web_refresh_token_ttl_seconds") {
        c.auth.web_refresh_ttl_s = n;
    }
    c.auth.web_redirect_uris = r.list("auth.web_redirect_uris");
    if let Some(n) = r.uint("auth.anon_sessions_per_address") {
        c.auth.anon_sessions_per_addr = u32::try_from(n).unwrap_or(u32::MAX);
    }
    if let Some(n) = r.uint("webhooks.max_body_bytes") {
        c.webhook_body_bytes =
            usize::try_from(n).map_err(|_| "webhooks.max_body_bytes: too large".to_owned())?;
    }
    apply_rate_limits(r, &mut c.rate_limits)?;
    if let Some(k) = r.str("encryption.master_key") {
        c.encryption.master_key = Some(
            crate::crypt::SecretKey::parse(k).map_err(|e| format!("encryption.master_key: {e}"))?,
        );
    }
    if let Some(url) = r.str("media.url") {
        let key = r
            .str("media.key")
            .ok_or("media.key: required with media.url")?;
        if key.len() < 32 {
            return Err("media.key: must be at least 32 characters".into());
        }
        let ttl = r.uint("media.token_ttl_seconds").unwrap_or(300);
        if !(1..=crate::features::MAX_TOKEN_TTL_S).contains(&ttl) {
            return Err("media.token_ttl_seconds: must be between 1 and 300".into());
        }
        c.media = Some(crate::features::MediaConfig {
            url: url.to_owned(),
            key: key.to_owned(),
            token_ttl_s: ttl,
        });
    } else if r.str("media.key").is_some() {
        return Err("media.key: set without media.url".into());
    }
    if r.bool("media.relay") == Some(true) {
        if c.media.is_some() {
            return Err("media.relay: cannot be combined with media.url".into());
        }
        let mut rc = crate::media::RelayConfig::default();
        let bounded = |key: &str, lo: u64, hi: u64| -> Result<Option<u64>, String> {
            match r.uint(key) {
                Some(n) if !(lo..=hi).contains(&n) => {
                    Err(format!("{key}: must be between {lo} and {hi}"))
                }
                other => Ok(other),
            }
        };
        if let Some(n) = bounded("media.max_people", 1, 100)? {
            rc.max_people = n as u32;
        }
        if let Some(n) = bounded(
            "media.webinar_attendees",
            1,
            u64::from(crate::media::HARD_ATTENDEES),
        )? {
            rc.webinar_attendees = n as u32;
        }
        if let Some(n) = bounded("media.max_video_senders", 0, 16)? {
            rc.max_video = n as u32;
        }
        if let Some(n) = bounded("media.max_screen_shares", 0, 4)? {
            rc.max_screen = n as u32;
        }
        if let Some(n) = bounded("media.max_sessions_per_person", 1, 3)? {
            rc.max_sessions_per_person = n as u32;
        }
        if let Some(n) = bounded("media.max_bitrate_kbps", 1, 8000)? {
            rc.max_bitrate_kbps = n as u32;
        }
        rc.call_bitrate_kbps =
            bounded("media.call_bitrate_kbps", 1, u32::MAX.into())?.map(|n| n as u32);
        rc.org_bitrate_kbps =
            bounded("media.org_bitrate_kbps", 1, u32::MAX.into())?.map(|n| n as u32);
        if let Some(n) = bounded("media.max_packet_bytes", 1024, 4 * 1024 * 1024)? {
            rc.max_packet_bytes = n as usize;
        }
        if let Some(listen) = r.str("media.webtransport_listen") {
            let (Some(cert), Some(key)) =
                (r.str("media.tls_cert_file"), r.str("media.tls_key_file"))
            else {
                return Err(
                    "media.webtransport_listen: needs media.tls_cert_file and media.tls_key_file"
                        .into(),
                );
            };
            rc.webtransport = Some(crate::media::WtConfig {
                listen: listen
                    .parse()
                    .map_err(|_| "media.webtransport_listen: not an address and port".to_owned())?,
                cert_file: cert.into(),
                key_file: key.into(),
                url: webtransport_url(r.str("media.webtransport_url"))?,
            });
        }
        c.relay = Some(rc);
    } else if [
        "media.webtransport_listen",
        "media.tls_cert_file",
        "media.tls_key_file",
    ]
    .iter()
    .any(|k| r.str(k).is_some())
    {
        return Err("media.webtransport_listen and media.tls_*: set without media.relay".into());
    }
    if let Some(url) = r.str("push.relay_url") {
        let key = r
            .str("push.relay_key")
            .ok_or("push.relay_key: required with push.relay_url")?;
        if key.len() < 16 {
            return Err("push.relay_key: must be at least 16 characters".into());
        }
        c.push = Some(crate::push::PushConfig {
            relay_url: url.to_owned(),
            relay_key: key.to_owned(),
        });
    } else if r.str("push.relay_key").is_some() {
        return Err("push.relay_key: set without push.relay_url".into());
    }
    if let Some(domain) = r.str("inbound_mail.domain") {
        let secret = r
            .str("inbound_mail.secret")
            .ok_or("inbound_mail.secret: required with inbound_mail.domain")?;
        if secret.len() < 32 {
            return Err("inbound_mail.secret: must be at least 32 characters".into());
        }
        let domain = domain.trim().to_ascii_lowercase();
        if domain.is_empty()
            || !domain.contains('.')
            || domain.starts_with(['.', '-'])
            || domain.ends_with(['.', '-'])
            || !domain
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        {
            return Err("inbound_mail.domain: not a domain name".into());
        }
        let max = r
            .uint("inbound_mail.max_message_bytes")
            .unwrap_or(crate::inbound_mail::DEFAULT_MAX_MESSAGE_BYTES as u64);
        if max == 0 {
            return Err("inbound_mail.max_message_bytes: must be at least 1".into());
        }
        c.inbound_mail = Some(crate::inbound_mail::InboundMailConfig {
            domain,
            secret: secret.to_owned(),
            max_message_bytes: usize::try_from(max)
                .map_err(|_| "inbound_mail.max_message_bytes: too large".to_owned())?,
        });
    } else if let Some(k) = ["inbound_mail.secret", "inbound_mail.max_message_bytes"]
        .iter()
        .find(|k| r.vals.contains_key(*k))
    {
        return Err(format!("{k}: set without inbound_mail.domain"));
    }
    if let Some(host) = r.str("mail.host") {
        use crate::auth::smtp::{MailConfig, MailEncryption};
        let enc = r.str("mail.encryption").unwrap_or("starttls");
        let encryption = MailEncryption::parse(enc)
            .ok_or_else(|| format!("mail.encryption: `{enc}` not starttls, tls or none"))?;
        let port = match r.uint("mail.port") {
            Some(p) => u16::try_from(p)
                .ok()
                .filter(|p| *p != 0)
                .ok_or("mail.port: must be between 1 and 65535")?,
            None => encryption.default_port(),
        };
        let per = r.uint("mail.per_recipient_per_hour").unwrap_or(10);
        let mail = MailConfig {
            host: host.to_owned(),
            port,
            encryption,
            username: r.str("mail.username").map(str::to_owned),
            password: r.str("mail.password").map(str::to_owned),
            from: r.str("mail.from").unwrap_or_default().to_owned(),
            reply_to: r.str("mail.reply_to").map(str::to_owned),
            per_recipient_per_hour: u32::try_from(per)
                .map_err(|_| "mail.per_recipient_per_hour: too large")?,
            allow_plain_credentials: false,
        };
        mail.validate()?;
        c.mail = Some(mail);
    } else if let Some(k) = ["mail.from", "mail.username", "mail.password", "mail.port"]
        .iter()
        .find(|k| r.vals.contains_key(*k))
    {
        return Err(format!("{k}: set without mail.host"));
    }
    for k in r.list("encryption.previous_master_keys") {
        c.encryption.previous_master_keys.push(
            crate::crypt::SecretKey::parse(&k)
                .map_err(|e| format!("encryption.previous_master_keys: {e}"))?,
        );
    }
    apply_cluster(r, &mut c)?;
    Ok((listen, c))
}

fn apply_cluster(r: &Resolved, c: &mut Config) -> Result<(), String> {
    use crate::blob::{BlobsConfig, S3Config};
    use crate::store::{PostgresConfig, StorageBackend};
    match r.str("blobs.backend").unwrap_or("disk") {
        "disk" => {
            if let Some(k) = r.vals.keys().find(|k| k.starts_with("blobs.s3_")) {
                return Err(format!("{k}: set with blobs.backend = disk"));
            }
        }
        "s3" => {
            let need = |k: &str| {
                r.str(k)
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| format!("{k}: required with blobs.backend = s3"))
            };
            let mut s3 = S3Config::new(
                need("blobs.s3_endpoint")?,
                r.str("blobs.s3_region").unwrap_or("us-east-1"),
                need("blobs.s3_bucket")?,
                need("blobs.s3_access_key")?,
                need("blobs.s3_secret_key")?,
            );
            s3.prefix = r.str("blobs.s3_prefix").unwrap_or("").to_owned();
            s3.path_style = r.bool("blobs.s3_path_style").unwrap_or(true);
            s3.sse = r
                .str("blobs.s3_sse")
                .filter(|v| !v.is_empty())
                .map(str::to_owned);
            let mib = r.uint("blobs.s3_part_size_mib").unwrap_or(8);
            if !(5..=512).contains(&mib) {
                return Err("blobs.s3_part_size_mib: must be between 5 and 512".into());
            }
            s3.part_size = (mib as usize) * 1024 * 1024;
            // Validates the endpoint, bucket and prefix now, not at first use.
            crate::blob::S3BlobStore::new(s3.clone(), None)
                .map_err(|e| format!("blobs.s3: {e}"))?;
            c.blobs = BlobsConfig::S3(s3);
        }
        other => return Err(format!("blobs.backend: `{other}` is not disk or s3")),
    }
    match r.str("storage.backend").unwrap_or("sqlite") {
        "sqlite" => {
            if let Some(k) = r.vals.keys().find(|k| k.starts_with("storage.postgres_")) {
                return Err(format!("{k}: set with storage.backend = sqlite"));
            }
        }
        "postgres" => {
            let url = r
                .str("storage.postgres_url")
                .filter(|v| !v.is_empty())
                .ok_or("storage.postgres_url: required with storage.backend = postgres")?;
            let pool = r.uint("storage.postgres_pool").unwrap_or(8);
            if !(1..=256).contains(&pool) {
                return Err("storage.postgres_pool: must be between 1 and 256".into());
            }
            let tls = match r.str("storage.postgres_tls").unwrap_or("require") {
                "require" => true,
                "disable" => false,
                o => {
                    return Err(format!(
                        "storage.postgres_tls: `{o}` is not require or disable"
                    ));
                }
            };
            c.storage.backend = StorageBackend::Postgres;
            c.storage.postgres = Some(PostgresConfig::new(url, pool as usize, tls)?);
        }
        other => {
            return Err(format!(
                "storage.backend: `{other}` is not sqlite or postgres"
            ));
        }
    }
    Ok(())
}

fn apply_rate_limits(r: &Resolved, rl: &mut crate::ratelimit::RateLimits) -> Result<(), String> {
    if let Some(v) = r.bool("rate_limits.enabled") {
        rl.enabled = v;
    }
    if let Some(n) = r.uint("rate_limits.address_factor") {
        rl.address_factor = u32::try_from(n)
            .ok()
            .filter(|n| *n >= 1)
            .ok_or("rate_limits.address_factor: must be between 1 and 4294967295")?;
    }
    if let Some(n) = r.uint("rate_limits.cap") {
        rl.cap = usize::try_from(n)
            .ok()
            .filter(|n| *n >= 1)
            .ok_or("rate_limits.cap: must be at least 1")?;
    }
    macro_rules! tier {
        ($f:ident, $b:expr, $p:expr) => {
            if let Some(n) = r.uint($b) {
                rl.$f.burst = u32::try_from(n)
                    .ok()
                    .filter(|n| *n >= 1)
                    .ok_or(concat!($b, ": must be between 1 and 4294967295"))?;
            }
            if let Some(n) = r.uint($p) {
                if n == 0 {
                    return Err(concat!($p, ": must be at least 1").to_owned());
                }
                rl.$f.per_s = n as f64;
            }
        };
    }
    tier!(
        read,
        "rate_limits.read_burst",
        "rate_limits.read_per_second"
    );
    tier!(
        write,
        "rate_limits.write_burst",
        "rate_limits.write_per_second"
    );
    tier!(
        upload,
        "rate_limits.upload_burst",
        "rate_limits.upload_per_second"
    );
    tier!(
        search,
        "rate_limits.search_burst",
        "rate_limits.search_per_second"
    );
    tier!(
        auth,
        "rate_limits.auth_burst",
        "rate_limits.auth_per_second"
    );
    tier!(
        webhook,
        "rate_limits.webhook_burst",
        "rate_limits.webhook_per_second"
    );
    tier!(
        socket,
        "rate_limits.socket_burst",
        "rate_limits.socket_per_second"
    );
    if let Some(n) = r.uint("rate_limits.inbound_mail_burst") {
        rl.inbound_mail.burst = u32::try_from(n)
            .ok()
            .filter(|n| *n >= 1)
            .ok_or("rate_limits.inbound_mail_burst: must be between 1 and 4294967295")?;
    }
    if let Some(n) = r.uint("rate_limits.inbound_mail_per_minute") {
        if n == 0 {
            return Err("rate_limits.inbound_mail_per_minute: must be at least 1".into());
        }
        rl.inbound_mail.per_s = n as f64 / 60.0;
    }
    Ok(())
}

/// Finds the file: the given path (which must exist), `PARLA_SERVER_CONFIG`,
/// or `./parla-server.toml` when present.
pub fn find(
    explicit: Option<&Path>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<PathBuf>, String> {
    if let Some(p) = explicit {
        return if p.is_file() {
            Ok(Some(p.to_owned()))
        } else {
            Err(format!("config file {} not found", p.display()))
        };
    }
    if let Some(p) = env("PARLA_SERVER_CONFIG").filter(|v| !v.trim().is_empty()) {
        let p = PathBuf::from(p);
        return if p.is_file() {
            Ok(Some(p))
        } else {
            Err(format!("config file {} not found", p.display()))
        };
    }
    let d = PathBuf::from("parla-server.toml");
    Ok(d.is_file().then_some(d))
}

/// File (if any) plus environment, as a `Config`.
pub fn load(
    explicit: Option<&Path>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Loaded, String> {
    let path = find(explicit, env)?;
    let resolved = resolve_all(path.as_deref(), env)?;
    let (listen, config) = build(&resolved)?;
    Ok(Loaded {
        listen,
        config,
        path,
        resolved,
    })
}

/// The real environment.
pub fn process_env(k: &str) -> Option<String> {
    std::env::var(k).ok()
}

/// The commented file `init` writes: every key with its default and
/// description. `overrides` replace defaults (written uncommented).
pub fn template(overrides: &BTreeMap<&str, String>) -> String {
    let mut o = String::from(
        "# parla-server configuration. Every key can also be set in the environment\n\
         # (the variable is in the comment); the environment wins over this file.\n\
         # Relative paths are relative to this file. Secret keys also accept\n\
         # `<key>_file = \"/path\"`, a file holding the value.\n",
    );
    let mut section = "";
    for k in KEYS {
        let (sec, name) = k.name.split_once('.').expect("section.key");
        if sec != section {
            o.push_str(&format!("\n[{sec}]\n"));
            section = sec;
        }
        o.push_str(&format!("# {} ({})\n", k.doc, k.env));
        let quoted = |v: &str| match k.kind {
            Kind::Bool | Kind::Uint | Kind::List => v.to_owned(),
            _ => format!("\"{v}\""),
        };
        match overrides.get(k.name) {
            Some(v) => o.push_str(&format!("{name} = {}\n", quoted(v))),
            None if k.default.is_empty() => o.push_str(&format!(
                "# {name} = {}\n",
                if k.kind == Kind::Uint {
                    "1073741824"
                } else {
                    "\"\""
                }
            )),
            None => o.push_str(&format!("# {name} = {}\n", quoted(k.default))),
        }
    }
    o
}
