# Configuration

`parla-server` reads one TOML file and the environment. Precedence, highest
first: environment variable, file value, built-in default.

- The file is `--config <path>`, else `PARLA_SERVER_CONFIG`, else
  `./parla-server.toml` when it exists. A path you name that does not exist is
  an error.
- `parla-server init` writes the file with every key described and commented
  out at its default. `parla-server config check` parses the file and the
  environment and reports problems; `parla-server doctor` runs the same check
  first.
- Unknown sections and keys are errors that name the line
  (`parla-server.toml: line 7: unknown key server.listn`), as are wrong types
  and keys set twice.
- Relative paths in the file are relative to the file. A relative path in an
  environment variable is relative to the working directory.
- A secret key `x` can also be given as `x_file = "/path"` in the file or as
  `<VARIABLE>_FILE=/path` in the environment: the file's first line, trimmed,
  is the value. Giving both the value and the file is an error. Keep such
  files at mode 0600.
- Lists are TOML arrays, or comma separated in the environment
  (`PARLA_SERVER_PREVIEWS_ALLOW_PORTS=8080,8443`). Booleans in the environment
  accept `true/false`, `1/0`, `yes/no`, `on/off`.

## Keys

### `[server]`

| Key | Variable | Type | Default |
|---|---|---|---|
| `server.listen` | `PARLA_SERVER_ADDR` | string | `127.0.0.1:8085` |
| `server.public_url` | `PARLA_SERVER_PUBLIC_URL` | string | none |
| `server.data_dir` | `PARLA_SERVER_DATA_DIR` | string | `parla-data` |
| `server.org_name` | `PARLA_SERVER_ORG_NAME` | string | `Parla` |
| `server.drain_seconds` | `PARLA_SERVER_DRAIN_SECONDS` | integer | `20` |
| `server.trusted_proxies` | `PARLA_SERVER_TRUSTED_PROXIES` | list | `[]` |

### `[auth]`

| Key | Variable | Type | Default |
|---|---|---|---|
| `auth.setup_token` | `PARLA_SERVER_SETUP_TOKEN` | secret string | none |
| `auth.dev_tokens` | `PARLA_SERVER_DEV_TOKENS` | secret string | none |
| `auth.password_login` | `PARLA_SERVER_AUTH_PASSWORD_LOGIN` | true/false | `true` |
| `auth.access_token_ttl_seconds` | `PARLA_SERVER_AUTH_ACCESS_TOKEN_TTL_SECONDS` | integer | `3600` |
| `auth.refresh_token_ttl_seconds` | `PARLA_SERVER_AUTH_REFRESH_TOKEN_TTL_SECONDS` | integer | `7776000` |
| `auth.web_refresh_token_ttl_seconds` | `PARLA_SERVER_AUTH_WEB_REFRESH_TOKEN_TTL_SECONDS` | integer | `7776000` |
| `auth.web_redirect_uris` | `PARLA_SERVER_AUTH_WEB_REDIRECT_URIS` | list | `[]` |
| `auth.anon_sessions_per_address` | `PARLA_SERVER_AUTH_ANON_SESSIONS_PER_ADDRESS` | integer | `50` |

### `[files]`

| Key | Variable | Type | Default |
|---|---|---|---|
| `files.quota_bytes` | `PARLA_SERVER_FILE_QUOTA_BYTES` | integer | none |
| `files.upload_ttl_seconds` | `PARLA_SERVER_FILES_UPLOAD_TTL_SECONDS` | integer | `900` |

### `[previews]`

| Key | Variable | Type | Default |
|---|---|---|---|
| `actions.source_address` | `PARLA_SERVER_ACTIONS_SOURCE_ADDRESS` | true/false | `true` |
| `actions.retention_days` | `PARLA_SERVER_ACTIONS_RETENTION_DAYS` | integer | `90` |
| `actions.file_downloads` | `PARLA_SERVER_ACTIONS_FILE_DOWNLOADS` | true/false | `true` |
| `actions.exports` | `PARLA_SERVER_ACTIONS_EXPORTS` | true/false | `true` |
| `actions.csv_downloads` | `PARLA_SERVER_ACTIONS_CSV_DOWNLOADS` | true/false | `true` |
| `actions.token_use` | `PARLA_SERVER_ACTIONS_TOKEN_USE` | true/false | `true` |
| `actions.token_use_interval_seconds` | `PARLA_SERVER_ACTIONS_TOKEN_USE_INTERVAL_SECONDS` | integer | `3600` |
| `previews.enabled` | `PARLA_SERVER_PREVIEWS_ENABLED` | true/false | `true` |
| `previews.max_links` | `PARLA_SERVER_PREVIEWS_MAX_LINKS` | integer | `3` |
| `previews.workers` | `PARLA_SERVER_PREVIEWS_WORKERS` | integer | `2` |
| `previews.queue` | `PARLA_SERVER_PREVIEWS_QUEUE` | integer | `256` |
| `previews.cache_entries` | `PARLA_SERVER_PREVIEWS_CACHE_ENTRIES` | integer | `512` |
| `previews.cache_ttl_seconds` | `PARLA_SERVER_PREVIEWS_CACHE_TTL_SECONDS` | integer | `3600` |
| `previews.image_keep` | `PARLA_SERVER_PREVIEWS_IMAGE_KEEP` | integer | `2000` |
| `previews.allow_hosts` | `PARLA_SERVER_PREVIEWS_ALLOW_HOSTS` | list | `[]` |
| `previews.allow_ports` | `PARLA_SERVER_PREVIEWS_ALLOW_PORTS` | list | `[]` |
| `previews.connect_timeout_ms` | `PARLA_SERVER_PREVIEWS_CONNECT_TIMEOUT_MS` | integer | `5000` |
| `previews.total_timeout_ms` | `PARLA_SERVER_PREVIEWS_TOTAL_TIMEOUT_MS` | integer | `10000` |
| `previews.max_html_bytes` | `PARLA_SERVER_PREVIEWS_MAX_HTML_BYTES` | integer | `524288` |
| `previews.max_image_bytes` | `PARLA_SERVER_PREVIEWS_MAX_IMAGE_BYTES` | integer | `2097152` |

### `[log]`

| Key | Variable | Type | Default |
|---|---|---|---|
| `log.format` | `PARLA_SERVER_LOG_FORMAT` | string | `text` |
| `log.level` | `PARLA_SERVER_LOG_LEVEL` | string | `info` |

### `[metrics]`

| Key | Variable | Type | Default |
|---|---|---|---|
| `metrics.listen` | `PARLA_SERVER_METRICS_LISTEN` | string | none |
| `metrics.token` | `PARLA_SERVER_METRICS_TOKEN` | secret string | none |

### `[webhooks]`

| Key | Variable | Type | Default |
|---|---|---|---|
| `webhooks.max_body_bytes` | `PARLA_SERVER_WEBHOOKS_MAX_BODY_BYTES` | integer | `65536` |

### `[rate_limits]`

| Key | Variable | Type | Default |
|---|---|---|---|
| `rate_limits.enabled` | `PARLA_SERVER_RATE_LIMITS_ENABLED` | true/false | `true` |
| `rate_limits.address_factor` | `PARLA_SERVER_RATE_LIMITS_ADDRESS_FACTOR` | integer | `10` |
| `rate_limits.cap` | `PARLA_SERVER_RATE_LIMITS_CAP` | integer | `50000` |
| `rate_limits.read_burst` | `PARLA_SERVER_RATE_LIMITS_READ_BURST` | integer | `1000` |
| `rate_limits.read_per_second` | `PARLA_SERVER_RATE_LIMITS_READ_PER_SECOND` | integer | `200` |
| `rate_limits.write_burst` | `PARLA_SERVER_RATE_LIMITS_WRITE_BURST` | integer | `600` |
| `rate_limits.write_per_second` | `PARLA_SERVER_RATE_LIMITS_WRITE_PER_SECOND` | integer | `100` |
| `rate_limits.upload_burst` | `PARLA_SERVER_RATE_LIMITS_UPLOAD_BURST` | integer | `300` |
| `rate_limits.upload_per_second` | `PARLA_SERVER_RATE_LIMITS_UPLOAD_PER_SECOND` | integer | `50` |
| `rate_limits.search_burst` | `PARLA_SERVER_RATE_LIMITS_SEARCH_BURST` | integer | `300` |
| `rate_limits.search_per_second` | `PARLA_SERVER_RATE_LIMITS_SEARCH_PER_SECOND` | integer | `50` |
| `rate_limits.auth_burst` | `PARLA_SERVER_RATE_LIMITS_AUTH_BURST` | integer | `300` |
| `rate_limits.auth_per_second` | `PARLA_SERVER_RATE_LIMITS_AUTH_PER_SECOND` | integer | `30` |
| `rate_limits.webhook_burst` | `PARLA_SERVER_RATE_LIMITS_WEBHOOK_BURST` | integer | `120` |
| `rate_limits.webhook_per_second` | `PARLA_SERVER_RATE_LIMITS_WEBHOOK_PER_SECOND` | integer | `20` |
| `rate_limits.socket_burst` | `PARLA_SERVER_RATE_LIMITS_SOCKET_BURST` | integer | `200` |
| `rate_limits.socket_per_second` | `PARLA_SERVER_RATE_LIMITS_SOCKET_PER_SECOND` | integer | `50` |
| `rate_limits.inbound_mail_burst` | `PARLA_SERVER_RATE_LIMITS_INBOUND_MAIL_BURST` | integer | `20` |
| `rate_limits.inbound_mail_per_minute` | `PARLA_SERVER_RATE_LIMITS_INBOUND_MAIL_PER_MINUTE` | integer | `6` |

Buckets are kept per organisation: the same address or token has its own
bucket on each organisation served by the process. `rate_limits.cap` bounds
the one table of all buckets together, so with several organisations the
buckets of each share the cap.

### `[encryption]`

| Key | Variable | Type | Default |
|---|---|---|---|
| `encryption.master_key` | `PARLA_SERVER_ENCRYPTION_MASTER_KEY` | secret string | none |
| `encryption.previous_master_keys` | `PARLA_SERVER_ENCRYPTION_PREVIOUS_MASTER_KEYS` | list | `[]` |

### `[media]`

| Key | Variable | Type | Default |
|---|---|---|---|
| `media.url` | `PARLA_SERVER_MEDIA_URL` | string | none |
| `media.key` | `PARLA_SERVER_MEDIA_KEY` | secret string | none |
| `media.token_ttl_seconds` | `PARLA_SERVER_MEDIA_TOKEN_TTL_SECONDS` | integer | `300` |
| `media.relay` | `PARLA_SERVER_MEDIA_RELAY` | boolean | `false` |
| `media.max_people` | `PARLA_SERVER_MEDIA_MAX_PEOPLE` | integer | `50` |
| `media.webinar_attendees` | `PARLA_SERVER_MEDIA_WEBINAR_ATTENDEES` | integer | `500` |
| `media.max_video_senders` | `PARLA_SERVER_MEDIA_MAX_VIDEO_SENDERS` | integer | `9` |
| `media.max_screen_shares` | `PARLA_SERVER_MEDIA_MAX_SCREEN_SHARES` | integer | `2` |
| `media.max_sessions_per_person` | `PARLA_SERVER_MEDIA_MAX_SESSIONS_PER_PERSON` | integer | `3` |
| `media.max_bitrate_kbps` | `PARLA_SERVER_MEDIA_MAX_BITRATE_KBPS` | integer | `2500` |
| `media.call_bitrate_kbps` | `PARLA_SERVER_MEDIA_CALL_BITRATE_KBPS` | integer | none |
| `media.org_bitrate_kbps` | `PARLA_SERVER_MEDIA_ORG_BITRATE_KBPS` | integer | none |
| `media.max_packet_bytes` | `PARLA_SERVER_MEDIA_MAX_PACKET_BYTES` | integer | `1048576` |
| `media.webtransport_listen` | `PARLA_SERVER_MEDIA_WEBTRANSPORT_LISTEN` | string | none |
| `media.webtransport_url` | `PARLA_SERVER_MEDIA_WEBTRANSPORT_URL` | string | none |
| `media.tls_cert_file` | `PARLA_SERVER_MEDIA_TLS_CERT_FILE` | string | none |
| `media.tls_key_file` | `PARLA_SERVER_MEDIA_TLS_KEY_FILE` | string | none |

### `[push]`

| Key | Variable | Type | Default |
|---|---|---|---|
| `push.relay_url` | `PARLA_SERVER_PUSH_RELAY_URL` | string | none |
| `push.relay_key` | `PARLA_SERVER_PUSH_RELAY_KEY` | secret string | none |

### `[mail]`

| Key | Variable | Type | Default |
|---|---|---|---|
| `mail.host` | `PARLA_SERVER_MAIL_HOST` | string | none |
| `mail.port` | `PARLA_SERVER_MAIL_PORT` | integer | none |
| `mail.encryption` | `PARLA_SERVER_MAIL_ENCRYPTION` | string | `starttls` |
| `mail.username` | `PARLA_SERVER_MAIL_USERNAME` | string | none |
| `mail.password` | `PARLA_SERVER_MAIL_PASSWORD` | secret string | none |
| `mail.from` | `PARLA_SERVER_MAIL_FROM` | string | none |
| `mail.reply_to` | `PARLA_SERVER_MAIL_REPLY_TO` | string | none |
| `mail.per_recipient_per_hour` | `PARLA_SERVER_MAIL_PER_RECIPIENT_PER_HOUR` | integer | `10` |

### `[inbound_mail]`

| Key | Variable | Type | Default |
|---|---|---|---|
| `inbound_mail.domain` | `PARLA_SERVER_INBOUND_MAIL_DOMAIN` | string | none |
| `inbound_mail.secret` | `PARLA_SERVER_INBOUND_MAIL_SECRET` | secret string | none |
| `inbound_mail.max_message_bytes` | `PARLA_SERVER_INBOUND_MAIL_MAX_MESSAGE_BYTES` | integer | `10485760` |

### `[blobs]`

| Key | Variable | Type | Default |
|---|---|---|---|
| `blobs.backend` | `PARLA_SERVER_BLOBS_BACKEND` | string | `disk` |
| `blobs.s3_endpoint` | `PARLA_SERVER_BLOBS_S3_ENDPOINT` | string | none |
| `blobs.s3_region` | `PARLA_SERVER_BLOBS_S3_REGION` | string | `us-east-1` |
| `blobs.s3_bucket` | `PARLA_SERVER_BLOBS_S3_BUCKET` | string | none |
| `blobs.s3_prefix` | `PARLA_SERVER_BLOBS_S3_PREFIX` | string | none |
| `blobs.s3_access_key` | `PARLA_SERVER_BLOBS_S3_ACCESS_KEY` | secret string | none |
| `blobs.s3_secret_key` | `PARLA_SERVER_BLOBS_S3_SECRET_KEY` | secret string | none |
| `blobs.s3_path_style` | `PARLA_SERVER_BLOBS_S3_PATH_STYLE` | true/false | `true` |
| `blobs.s3_sse` | `PARLA_SERVER_BLOBS_S3_SSE` | string | none |
| `blobs.s3_part_size_mib` | `PARLA_SERVER_BLOBS_S3_PART_SIZE_MIB` | integer | `8` |

### `[storage]`

| Key | Variable | Type | Default |
|---|---|---|---|
| `storage.backend` | `PARLA_SERVER_STORAGE_BACKEND` | string | `sqlite` |
| `storage.postgres_url` | `PARLA_SERVER_STORAGE_POSTGRES_URL` | secret string | none |
| `storage.postgres_pool` | `PARLA_SERVER_STORAGE_POSTGRES_POOL` | integer | `8` |
| `storage.postgres_tls` | `PARLA_SERVER_STORAGE_POSTGRES_TLS` | string | `require` |

Descriptions:

- `server.listen` (`PARLA_SERVER_ADDR`): Address and port to listen on.
- `server.public_url` (`PARLA_SERVER_PUBLIC_URL`): The URL clients use, with an optional path prefix (https://chat.example.org/parla). Default: http://<listen>.
- `server.data_dir` (`PARLA_SERVER_DATA_DIR`): Directory holding the database, files and the process lock. Relative to the config file.
- `server.org_name` (`PARLA_SERVER_ORG_NAME`): Name of the organisation created on an empty data directory.
- `server.drain_seconds` (`PARLA_SERVER_DRAIN_SECONDS`): How long shutdown waits for in-flight requests after closing sockets with 4010.
- `server.trusted_proxies` (`PARLA_SERVER_TRUSTED_PROXIES`): Reverse proxies (CIDR ranges) whose X-Forwarded-For header is believed when throttling sign-in attempts and rate limiting by address. Empty: the header is ignored.
- `auth.setup_token` (`PARLA_SERVER_SETUP_TOKEN`): Token for the first-owner setup page. Default: a random one printed at start.
- `auth.dev_tokens` (`PARLA_SERVER_DEV_TOKENS`): Development bearer tokens as handle=token,handle=token. Seeds a demo organisation on an empty data directory. Never use in production.
- `auth.password_login` (`PARLA_SERVER_AUTH_PASSWORD_LOGIN`): Offer sign-in with handle or email and a password.
- `auth.access_token_ttl_seconds` (`PARLA_SERVER_AUTH_ACCESS_TOKEN_TTL_SECONDS`): Lifetime of an access token.
- `auth.refresh_token_ttl_seconds` (`PARLA_SERVER_AUTH_REFRESH_TOKEN_TTL_SECONDS`): Lifetime of a refresh token (ninety days). Each use rotates it.
- `auth.web_refresh_token_ttl_seconds` (`PARLA_SERVER_AUTH_WEB_REFRESH_TOKEN_TTL_SECONDS`): Lifetime of a browser client's refresh token (ninety days). Each use rotates it.
- `auth.web_redirect_uris` (`PARLA_SERVER_AUTH_WEB_REDIRECT_URIS`): Extra https redirect addresses the browser client may use, matched exactly. The server's own /app/callback/ needs no entry.
- `auth.anon_sessions_per_address` (`PARLA_SERVER_AUTH_ANON_SESSIONS_PER_ADDRESS`): Anonymous sign-in page sessions one client address may hold; its oldest are dropped first. 0 removes the per-address cap (the global cap stays).
- `files.quota_bytes` (`PARLA_SERVER_FILE_QUOTA_BYTES`): Bytes of files one workspace may hold. Default: no quota.
- `files.upload_ttl_seconds` (`PARLA_SERVER_FILES_UPLOAD_TTL_SECONDS`): Lifetime of an upload link.
- `actions.source_address` (`PARLA_SERVER_ACTIONS_SOURCE_ADDRESS`): Keep the source address in action records.
- `actions.retention_days` (`PARLA_SERVER_ACTIONS_RETENTION_DAYS`): Days action records are kept, at least 1. See "Action records" in operations.md.
- `actions.file_downloads` (`PARLA_SERVER_ACTIONS_FILE_DOWNLOADS`): Record served file contents, public links included. See "Action records" in operations.md.
- `actions.exports` (`PARLA_SERVER_ACTIONS_EXPORTS`): Record export requests, completions, links and downloads.
- `actions.csv_downloads` (`PARLA_SERVER_ACTIONS_CSV_DOWNLOADS`): Record members and list CSV downloads.
- `actions.token_use` (`PARLA_SERVER_ACTIONS_TOKEN_USE`): Record the use of API tokens.
- `actions.token_use_interval_seconds` (`PARLA_SERVER_ACTIONS_TOKEN_USE_INTERVAL_SECONDS`): At most one record per token and address in this time, at least 1.
- `previews.enabled` (`PARLA_SERVER_PREVIEWS_ENABLED`): Fetch link previews. Off removes the link_previews capability and nothing is fetched.
- `previews.max_links` (`PARLA_SERVER_PREVIEWS_MAX_LINKS`): Links of one message that get a card.
- `previews.workers` (`PARLA_SERVER_PREVIEWS_WORKERS`): Fetch workers (a fixed number).
- `previews.queue` (`PARLA_SERVER_PREVIEWS_QUEUE`): Messages waiting for a worker; more are skipped.
- `previews.cache_entries` (`PARLA_SERVER_PREVIEWS_CACHE_ENTRIES`): Cached preview results (per URL).
- `previews.cache_ttl_seconds` (`PARLA_SERVER_PREVIEWS_CACHE_TTL_SECONDS`): How long a cached result is used.
- `previews.image_keep` (`PARLA_SERVER_PREVIEWS_IMAGE_KEEP`): Preview images kept in the blob store.
- `previews.allow_hosts` (`PARLA_SERVER_PREVIEWS_ALLOW_HOSTS`): Hosts (names or addresses) exempt from the private-address rules, for previews of internal sites.
- `previews.allow_ports` (`PARLA_SERVER_PREVIEWS_ALLOW_PORTS`): Ports allowed besides 80 and 443.
- `previews.connect_timeout_ms` (`PARLA_SERVER_PREVIEWS_CONNECT_TIMEOUT_MS`): Connect timeout of a preview fetch.
- `previews.total_timeout_ms` (`PARLA_SERVER_PREVIEWS_TOTAL_TIMEOUT_MS`): Time budget of one preview fetch, redirects included.
- `previews.max_html_bytes` (`PARLA_SERVER_PREVIEWS_MAX_HTML_BYTES`): At most this much of a page is read.
- `previews.max_image_bytes` (`PARLA_SERVER_PREVIEWS_MAX_IMAGE_BYTES`): Largest preview image accepted.
- `log.format` (`PARLA_SERVER_LOG_FORMAT`): text or json; logs go to standard error.
- `log.level` (`PARLA_SERVER_LOG_LEVEL`): error, warn, info or debug.
- `metrics.listen` (`PARLA_SERVER_METRICS_LISTEN`): Serve /metrics and /healthz on this separate address (not public by default). Without it and without a token there is no /metrics.
- `metrics.token` (`PARLA_SERVER_METRICS_TOKEN`): Bearer token for /metrics. With no separate listener it enables /metrics on the main listener.
- `webhooks.max_body_bytes` (`PARLA_SERVER_WEBHOOKS_MAX_BODY_BYTES`): Largest body of an incoming webhook post.
- `rate_limits.enabled` (`PARLA_SERVER_RATE_LIMITS_ENABLED`): Rate limiting of the API. Leave it on; turn it off only behind a proxy that limits for you.
- `rate_limits.address_factor` (`PARLA_SERVER_RATE_LIMITS_ADDRESS_FACTOR`): An address's bucket is this many times a token's (many people may share an address).
- `rate_limits.cap` (`PARLA_SERVER_RATE_LIMITS_CAP`): Buckets kept in memory; the oldest idle ones go first.
- `rate_limits.read_burst` (`PARLA_SERVER_RATE_LIMITS_READ_BURST`): Burst of read requests (the bucket's size).
- `rate_limits.read_per_second` (`PARLA_SERVER_RATE_LIMITS_READ_PER_SECOND`): Refill of read requests, per second.
- `rate_limits.write_burst` (`PARLA_SERVER_RATE_LIMITS_WRITE_BURST`): Burst of write requests (the bucket's size).
- `rate_limits.write_per_second` (`PARLA_SERVER_RATE_LIMITS_WRITE_PER_SECOND`): Refill of write requests, per second.
- `rate_limits.upload_burst` (`PARLA_SERVER_RATE_LIMITS_UPLOAD_BURST`): Burst of uploads (the bucket's size).
- `rate_limits.upload_per_second` (`PARLA_SERVER_RATE_LIMITS_UPLOAD_PER_SECOND`): Refill of uploads, per second.
- `rate_limits.search_burst` (`PARLA_SERVER_RATE_LIMITS_SEARCH_BURST`): Burst of searches (the bucket's size).
- `rate_limits.search_per_second` (`PARLA_SERVER_RATE_LIMITS_SEARCH_PER_SECOND`): Refill of searches, per second.
- `rate_limits.auth_burst` (`PARLA_SERVER_RATE_LIMITS_AUTH_BURST`): Burst of sign-in and token requests (the bucket's size).
- `rate_limits.auth_per_second` (`PARLA_SERVER_RATE_LIMITS_AUTH_PER_SECOND`): Refill of sign-in and token requests, per second.
- `rate_limits.webhook_burst` (`PARLA_SERVER_RATE_LIMITS_WEBHOOK_BURST`): Burst of posts to one incoming webhook (the bucket's size).
- `rate_limits.webhook_per_second` (`PARLA_SERVER_RATE_LIMITS_WEBHOOK_PER_SECOND`): Refill of posts to one incoming webhook, per second.
- `rate_limits.socket_burst` (`PARLA_SERVER_RATE_LIMITS_SOCKET_BURST`): Burst of frames a client sends on one event socket (the bucket's size).
- `rate_limits.socket_per_second` (`PARLA_SERVER_RATE_LIMITS_SOCKET_PER_SECOND`): Refill of frames a client sends on one event socket, per second.
- `rate_limits.inbound_mail_burst` (`PARLA_SERVER_RATE_LIMITS_INBOUND_MAIL_BURST`): Burst of messages posted by email through one forwarding address (the bucket's size). Mail over the limit is dropped.
- `rate_limits.inbound_mail_per_minute` (`PARLA_SERVER_RATE_LIMITS_INBOUND_MAIL_PER_MINUTE`): Refill of messages posted by email through one forwarding address, per minute.
- `encryption.master_key` (`PARLA_SERVER_ENCRYPTION_MASTER_KEY`): Master key (32 random bytes, base64) that turns on encryption at rest: blobs, TOTP secrets and the password pepper. Keep it outside the data directory and back it up separately; without it the data cannot be read. Default: encryption at rest is off.
- `encryption.previous_master_keys` (`PARLA_SERVER_ENCRYPTION_PREVIOUS_MASTER_KEYS`): Earlier master keys, needed until `parla-server admin rotate-key` has re-wrapped the data keys.
- `media.url` (`PARLA_SERVER_MEDIA_URL`): Address clients connect to for calls, for example wss://media.example.org. Setting it (with media.key) turns calls on; media never passes through this server.
- `media.key` (`PARLA_SERVER_MEDIA_KEY`): Shared secret (at least 32 characters) that signs the short-lived room tokens the media server checks.
- `media.token_ttl_seconds` (`PARLA_SERVER_MEDIA_TOKEN_TTL_SECONDS`): Life of a call join token, in seconds (1 to 300).
- `media.relay` (`PARLA_SERVER_MEDIA_RELAY`): Turns calls on with the server's own media relay (WebSocket on the main listener, WebTransport when configured). Media passes through this server; use media.url instead for an external media server. Cannot be combined with media.url.
- `media.max_people` (`PARLA_SERVER_MEDIA_MAX_PEOPLE`): People in one call (relay). At most 100.
- `media.webinar_attendees` (`PARLA_SERVER_MEDIA_WEBINAR_ATTENDEES`): Attendees of one webinar, members and guests together (relay). At most 900; the stage counts toward media.max_people.
- `media.max_video_senders` (`PARLA_SERVER_MEDIA_MAX_VIDEO_SENDERS`): Cameras on at once in one call (relay). At most 16.
- `media.max_screen_shares` (`PARLA_SERVER_MEDIA_MAX_SCREEN_SHARES`): Screen shares at once in one call (relay). At most 4.
- `media.max_sessions_per_person` (`PARLA_SERVER_MEDIA_MAX_SESSIONS_PER_PERSON`): Media connections one person may hold in one call, one per device (relay). 1 to 3.
- `media.max_bitrate_kbps` (`PARLA_SERVER_MEDIA_MAX_BITRATE_KBPS`): Most one sender may send, audio, video and screen together, in kbit/s (relay). At most 8000; the excess is dropped.
- `media.call_bitrate_kbps` (`PARLA_SERVER_MEDIA_CALL_BITRATE_KBPS`): Cap on all senders of one call together, in kbit/s (relay). Video is dropped before audio. Default: no cap. An extension can set it per organisation.
- `media.org_bitrate_kbps` (`PARLA_SERVER_MEDIA_ORG_BITRATE_KBPS`): Cap on all calls of one organisation together, in kbit/s (relay). Default: no cap. An extension can set it per organisation.
- `media.max_packet_bytes` (`PARLA_SERVER_MEDIA_MAX_PACKET_BYTES`): Largest media packet (relay); a larger one closes the connection. 1024 to 4194304.
- `media.webtransport_listen` (`PARLA_SERVER_MEDIA_WEBTRANSPORT_LISTEN`): UDP address for WebTransport over QUIC, for example 0.0.0.0:4433 (relay). Needs media.tls_cert_file and media.tls_key_file. Default: WebTransport is off and calls use WebSocket only.
- `media.webtransport_url` (`PARLA_SERVER_MEDIA_WEBTRANSPORT_URL`): Public address of the WebTransport listener, for example https://calls.example.org:4433. It must be an https origin: a host name or IPv4 address and an optional port, with no path or query. Anything else stops the server at startup, because clients are given the address as set while the pages' content security policy only names its origin. Default: the host of the workspace's public URL and the port of media.webtransport_listen.
- `media.tls_cert_file` (`PARLA_SERVER_MEDIA_TLS_CERT_FILE`): PEM certificate chain the WebTransport listener shows. Browsers need one they trust (the one the reverse proxy uses). Read again when the file changes: the first client after a change may still see the old one.
- `media.tls_key_file` (`PARLA_SERVER_MEDIA_TLS_KEY_FILE`): PEM private key of media.tls_cert_file. Keep it readable by the server only.
- `push.relay_url` (`PARLA_SERVER_PUSH_RELAY_URL`): HTTPS address of the push relay the server posts signed notification payloads to. Setting it (with push.relay_key) turns push on; the relay talks to the platform push services.
- `push.relay_key` (`PARLA_SERVER_PUSH_RELAY_KEY`): Shared secret that signs each push relay request (header X-Parla-Signature). Also accepted as push.relay_key_file.
- `mail.host` (`PARLA_SERVER_MAIL_HOST`): SMTP server that sends invitations, verification codes, password resets, missed-activity digests and export links. Default: no mail.
- `mail.port` (`PARLA_SERVER_MAIL_PORT`): SMTP port. Default: 587 for starttls, 465 for tls, 25 for none.
- `mail.encryption` (`PARLA_SERVER_MAIL_ENCRYPTION`): Connection security: starttls, tls or none (none only for a trusted local relay without credentials: `mail.username` is refused with `none`).
- `mail.username` (`PARLA_SERVER_MAIL_USERNAME`): SMTP user name (AUTH PLAIN). Needs mail.password.
- `mail.password` (`PARLA_SERVER_MAIL_PASSWORD`): SMTP password.
- `mail.from` (`PARLA_SERVER_MAIL_FROM`): Sender address, `address` or `Name <address>`. Required with mail.host.
- `mail.reply_to` (`PARLA_SERVER_MAIL_REPLY_TO`): Reply-To address. Default: none.
- `mail.per_recipient_per_hour` (`PARLA_SERVER_MAIL_PER_RECIPIENT_PER_HOUR`): Messages one address may be sent per hour; further ones are refused.
- `inbound_mail.domain` (`PARLA_SERVER_INBOUND_MAIL_DOMAIN`): Domain of the forwarding addresses people create to post to a conversation by email, for example mail.example.org. Setting it (with inbound_mail.secret) turns posting by email on; the operator's mail system hands messages to POST /v1/inbound/mail.
- `inbound_mail.secret` (`PARLA_SERVER_INBOUND_MAIL_SECRET`): Shared secret the mail system sends in the X-Parla-Inbound-Secret header of every hand-off. At least 32 characters. Also accepted as inbound_mail.secret_file.
- `inbound_mail.max_message_bytes` (`PARLA_SERVER_INBOUND_MAIL_MAX_MESSAGE_BYTES`): Largest raw message the hand-off accepts (answered 413 above it).
- `blobs.backend` (`PARLA_SERVER_BLOBS_BACKEND`): Where file contents are stored: `disk` (a directory under the data directory) or `s3` (any S3-compatible object store). Encryption at rest applies on top of either.
- `blobs.s3_endpoint` (`PARLA_SERVER_BLOBS_S3_ENDPOINT`): Object store address, for example https://objects.example.org or http://127.0.0.1:9000. Required with blobs.backend = s3.
- `blobs.s3_region` (`PARLA_SERVER_BLOBS_S3_REGION`): Region the requests are signed for.
- `blobs.s3_bucket` (`PARLA_SERVER_BLOBS_S3_BUCKET`): Bucket holding the blobs. Required with blobs.backend = s3; it must exist.
- `blobs.s3_prefix` (`PARLA_SERVER_BLOBS_S3_PREFIX`): Prefix of every object name, ending in `/` (for example `parla/`). Lets several organisations or servers share a bucket.
- `blobs.s3_access_key` (`PARLA_SERVER_BLOBS_S3_ACCESS_KEY`): Access key id of the object store account. Also accepted as blobs.s3_access_key_file.
- `blobs.s3_secret_key` (`PARLA_SERVER_BLOBS_S3_SECRET_KEY`): Secret access key of the object store account. Also accepted as blobs.s3_secret_key_file.
- `blobs.s3_path_style` (`PARLA_SERVER_BLOBS_S3_PATH_STYLE`): Address the bucket as endpoint/bucket/key (true) or as bucket.endpoint/key (false).
- `blobs.s3_sse` (`PARLA_SERVER_BLOBS_S3_SSE`): Value of the server-side encryption header sent with every write (for example AES256), when the store should encrypt as well. Default: none.
- `blobs.s3_part_size_mib` (`PARLA_SERVER_BLOBS_S3_PART_SIZE_MIB`): Size in MiB of the parts of a multipart upload (5 to 512); it is also the memory one upload holds.
- `storage.backend` (`PARLA_SERVER_STORAGE_BACKEND`): `sqlite` (the database file in the data directory) or `postgres` (a PostgreSQL database; one server process uses it, see docs/operations.md, PostgreSQL storage).
- `storage.postgres_url` (`PARLA_SERVER_STORAGE_POSTGRES_URL`): Connection string of the organisation's database, postgresql://user:password@host:5432/dbname. Required with storage.backend = postgres. Also accepted as storage.postgres_url_file.
- `storage.postgres_pool` (`PARLA_SERVER_STORAGE_POSTGRES_POOL`): Most connections the server opens to the database (1 to 256).
- `storage.postgres_tls` (`PARLA_SERVER_STORAGE_POSTGRES_TLS`): `require` (TLS, verified against the system roots) or `disable` (plain connection, only on a trusted network).

Secrets (`auth.setup_token`, `auth.dev_tokens`, `metrics.token`, `encryption.master_key`, `media.key`, `push.relay_key`, `mail.password`, `inbound_mail.secret`, `blobs.s3_access_key`, `blobs.s3_secret_key`, `storage.postgres_url`) also take a
`_file` form: `auth.setup_token_file`, `PARLA_SERVER_SETUP_TOKEN_FILE`, and so on.

## Notes

**Mail.** With `mail.host` and `mail.from` set the server sends invitations,
sign-up verification codes, password reset links, missed-activity digests and
export links over SMTP (`starttls` by default; `tls` for implicit TLS; `none`
only for a trusted local relay). Sending never happens in a request: the
message is queued as a scheduler job (`mail_send`), delivered in the
background and retried with a growing delay, five attempts at most. A
refusal that will not change (a `5xx` answer) is not retried. Each recipient
gets at most `mail.per_recipient_per_hour` messages an hour. Control
characters in an address or subject are refused, so a header cannot be
injected. `parla-server doctor` checks the shape of the settings and never
connects; `parla-server admin test-mail <address>` sends one message now and
prints the error if it fails. A queued message waits in the database job table
until it is sent or given up (it holds the link or code it carries, which
expire on their own). Without `mail.host` the features that need mail are
off and the `email_notifications` capability is not offered.

**Calls.** `media.url` and `media.key` turn calls on: the server mints
short-lived room tokens (`media.token_ttl_seconds`) for a media server that
shares the key. Media never passes through this server.

With `media.relay = true` the server carries the media itself (spec 8.6):
calls work from this one process, over WebSocket on the main listener and,
when `media.webtransport_listen` and the two TLS files are set, over
WebTransport on a UDP port. The two ways cannot be combined. The limits keys
are enforced on every packet; the two total caps are off by default. An
extension sets the bitrate caps of one organisation with
`Relay::set_org_caps` (the limits seam). See Operations, "Calls".

**Message hooks.** An extension's `MessageHook` runs for every way a message
is posted: the post request (forwards included), a poll (once for the question
and once for each option; a hook may rewrite the text but not turn it into rich
content), a scheduled send (when it falls due or is sent now), a slash command
or app answer that posts, a workflow post, an automatic reply, an inbound mail
and an incoming webhook post. A veto rejects the request with `400`; a
scheduled message vetoed when it falls due is marked failed with the hook's
reason and the author is told by a `scheduled_changed` event (the list shows
`failed` and `failure`); one vetoed on send now stays scheduled. For an automatic
reply the hook runs inside the write transaction: other writes wait for it, and on
PostgreSQL a hook slower than the idle-in-transaction limit (2 minutes by default,
see Operations, "PostgreSQL time limits") fails that write.

The hooks do not see text that is not a posted message: documents, lists and
their comments, file names and contents, channel names and topics (and the
system messages that quote them), link previews an app attaches, and messages
restored from an archive import.

**Public URL.** `server.public_url` is what clients are told (discovery, upload
links, OAuth issuer). Behind a reverse proxy set it to the proxy's address,
with the path prefix if there is one. `doctor` fails on plain `http` for a host
that is not loopback: terminate TLS at the proxy.

**Logs.** `log.format = "json"` writes one object per line with `ts`, `level`,
`msg` and fields. Levels: `error`, `warn`, `info`, `debug`. Request lines are
`info` (health and metrics requests are `debug`). Sign-in security events
(`msg` is `security`, field `event`) flow into the same stream.

**Metrics.** Off unless `metrics.token` or `metrics.listen` is set. With only a
token, `/metrics` is served on the main listener and needs
`Authorization: Bearer <token>`. With `metrics.listen`, a second listener
serves `/metrics`, `/healthz` and `/readyz` (and requires the token only if one
is set) and the main listener answers `404` for `/metrics`. Bind
`metrics.listen` to a private interface.

**Link previews.** The fetcher refuses loopback, private, link-local, shared
(CGNAT), multicast, unspecified, reserved and unique-local addresses, IPv6
forms that embed an IPv4 address, and this server's own address, after DNS
resolution and after every redirect (at most 3). It connects to the address it
vetted, so a name cannot change its answer between the check and the
connection. Only `http` and `https`, ports 80 and 443 (more with
`previews.allow_ports`), no credentials in the URL, no cookies, a total time
budget, a size cap and a content-type allow list. `previews.allow_hosts` names
hosts that skip the address rules, for example an internal wiki; use it
sparingly. A workspace admin can also switch previews off per workspace
(`PUT /v1/workspaces/{w}/admin/link-previews`).

**Deliveries.** Event subscriptions (bots) are delivered through the same
guarded fetcher but with their own rules: `https` only, ports 443, no host
exempt from the address rules (private and loopback receivers are refused),
and no relation to `previews.allow_hosts`. A failed registration says only that
the address could not be verified. Signing secrets of subscriptions, and
queued mail while it waits for the scheduler, are sealed at rest when
`encryption.master_key` is set.

**Text read out of files.** The server reads the text of uploaded text, PDF and
office files for file search (workspace setting `file_content_search`, default
on; protocol 9.2.2). That text is kept in the database in plain form, like the
text of messages: `encryption.master_key` and sealed blob storage protect the
file bytes and the secrets named above, not the search index. A workspace that
must not hold file text in the database turns the setting off, which deletes
what was read. The reading needs no setting of the server: no external
program, at most one file at a time, 25 MiB read and 128 KiB of text kept per
file.

**Development tokens.** `auth.dev_tokens` seeds a demo organisation on an empty
data directory and accepts those bearer tokens. It is for evaluation only;
`doctor` warns when it is set.

The language of the server's pages and mail, the sign-in records, the
integration log and the app user tokens (`app_user_tokens`) have no
configuration keys: the language is the organisation setting `default_language`
(`PATCH /v1/admin/org`), the member's own `language`, and the browser's
`Accept-Language`; the workspace setting `app_user_tokens` is `members`
(default), `approved` or `off`. See operations.md.

The workspace settings `calls_enabled`, `display_real_names`,
`members_edit_names` and `members_edit_email`, the channel fields
`calls_allowed` and `broadcast`, the invite note and guest end date and the
export schedules also have no configuration keys (`PATCH /workspaces/{w}/settings`
and the routes of protocol 9.60.7). An own email change needs `mail` to be
configured, because the new address must confirm it. See operations.md.
