# Parla Server

The in-house chat server for Parla. Design: `docs/specs/2026-11-20-server-design.md`.
Wire protocol: `docs/providers/native/protocol.md`.
Self-hosting guide: the Server section of the site docs, https://justparla.com/docs/server/ (source `site/content/docs/server/`).

This directory is its own cargo workspace, separate from the client, with its
own lockfile, `deny.toml` and licences. Run it through `mise run server:*`.

The binary crate `parla_server` is this directory (`src/`); its libraries live
in `crates/server/`:

- `http/` (`server_http`): the HTTP and event-socket layer over the storage
  layer (`server_store`).
- `base/` (`server_base`): leaf pieces below the store (tokens and scopes,
  blob stores, the language catalogue, workflow element checks).
- `store/` (`server_store`): the storage layer (SQLite and PostgreSQL back
  ends, migrations, jobs, flows).
- `realtime/` (`server_realtime`): the bus, the socket registry and fan-out.
- `media/` (`server_media`): the call media relay (hub, packet filter, wire
  loop, WebTransport listener).
- `ext/` (`parla_server_ext`): the extension seams (`OrgResolver`,
  `TokenValidator`), depending only on `protocol`.
- `extract/` (`server_extract`): text extraction from uploaded files
  (PDF, office and plain-text parsers, the child-process isolation and the
  sandbox); no dependency on the server crate.
- `conformance/` (`server_conformance`, binary `parla-conformance`): the
  black-box protocol conformance suite; it runs against any server.
- `test_support/` (`test_support`, never shipped): the helpers the crates'
  integration tests share (a store fixture and, with the `http` feature, the
  black-box test client).

## Run

```sh
mise run server:run          # 127.0.0.1:8085, demo organisation, tokens alice=tok1 bob=tok2
```

Configuration is one TOML file plus `PARLA_SERVER_*` environment variables
(the environment wins). The file is `--config <path>`, `PARLA_SERVER_CONFIG`, or
`./parla-server.toml`. `parla-server init` writes a commented one. Unknown keys
are rejected with their line number; secrets can be read from files
(`<key>_file`). Every key, its variable and its default:

| Key | Environment variable | Default | Meaning |
|---|---|---|---|
| `server.listen` | `PARLA_SERVER_ADDR` | `127.0.0.1:8085` | Address and port to listen on. |
| `server.public_url` | `PARLA_SERVER_PUBLIC_URL` | none | The URL clients use, with an optional path prefix (https://chat.example.org/parla). Default: http://<listen>. |
| `server.data_dir` | `PARLA_SERVER_DATA_DIR` | `parla-data` | Directory holding the database, files and the process lock. Relative to the config file. |
| `server.org_name` | `PARLA_SERVER_ORG_NAME` | `Parla` | Name of the organisation created on an empty data directory. |
| `server.drain_seconds` | `PARLA_SERVER_DRAIN_SECONDS` | `20` | How long shutdown waits for in-flight requests after closing sockets with 4010. |
| `server.trusted_proxies` | `PARLA_SERVER_TRUSTED_PROXIES` | `[]` | Reverse proxies (CIDR ranges) whose X-Forwarded-For header is believed when throttling sign-in attempts and rate limiting by address. Empty: the header is ignored. |
| `auth.setup_token` | `PARLA_SERVER_SETUP_TOKEN` | none | Token for the first-owner setup page. Default: a random one printed at start. Also `auth.setup_token_file` / `PARLA_SERVER_SETUP_TOKEN_FILE`. |
| `auth.dev_tokens` | `PARLA_SERVER_DEV_TOKENS` | none | Development bearer tokens as handle=token,handle=token. Seeds a demo organisation on an empty data directory. Never use in production. Also `auth.dev_tokens_file` / `PARLA_SERVER_DEV_TOKENS_FILE`. |
| `auth.password_login` | `PARLA_SERVER_AUTH_PASSWORD_LOGIN` | `true` | Offer sign-in with handle or email and a password. |
| `auth.access_token_ttl_seconds` | `PARLA_SERVER_AUTH_ACCESS_TOKEN_TTL_SECONDS` | `3600` | Lifetime of an access token. |
| `auth.refresh_token_ttl_seconds` | `PARLA_SERVER_AUTH_REFRESH_TOKEN_TTL_SECONDS` | `7776000` | Lifetime of a refresh token (ninety days). Each use rotates it. |
| `auth.web_refresh_token_ttl_seconds` | `PARLA_SERVER_AUTH_WEB_REFRESH_TOKEN_TTL_SECONDS` | `7776000` | Lifetime of a browser client's refresh token (ninety days). Each use rotates it. |
| `auth.web_redirect_uris` | `PARLA_SERVER_AUTH_WEB_REDIRECT_URIS` | `[]` | Extra https redirect addresses the browser client may use, matched exactly. |
| `auth.anon_sessions_per_address` | `PARLA_SERVER_AUTH_ANON_SESSIONS_PER_ADDRESS` | `50` | Anonymous sign-in page sessions one client address may hold; its oldest are dropped first. 0 removes the per-address cap (the global cap stays). |
| `files.quota_bytes` | `PARLA_SERVER_FILE_QUOTA_BYTES` | none | Bytes of files one workspace may hold. Default: no quota. |
| `files.upload_ttl_seconds` | `PARLA_SERVER_FILES_UPLOAD_TTL_SECONDS` | `900` | Lifetime of an upload link. |
| `previews.enabled` | `PARLA_SERVER_PREVIEWS_ENABLED` | `true` | Fetch link previews. Off removes the link_previews capability and nothing is fetched. |
| `previews.max_links` | `PARLA_SERVER_PREVIEWS_MAX_LINKS` | `3` | Links of one message that get a card. |
| `previews.workers` | `PARLA_SERVER_PREVIEWS_WORKERS` | `2` | Fetch workers (a fixed number). |
| `previews.queue` | `PARLA_SERVER_PREVIEWS_QUEUE` | `256` | Messages waiting for a worker; more are skipped. |
| `previews.cache_entries` | `PARLA_SERVER_PREVIEWS_CACHE_ENTRIES` | `512` | Cached preview results (per URL). |
| `previews.cache_ttl_seconds` | `PARLA_SERVER_PREVIEWS_CACHE_TTL_SECONDS` | `3600` | How long a cached result is used. |
| `previews.image_keep` | `PARLA_SERVER_PREVIEWS_IMAGE_KEEP` | `2000` | Preview images kept in the blob store. |
| `previews.allow_hosts` | `PARLA_SERVER_PREVIEWS_ALLOW_HOSTS` | `[]` | Hosts (names or addresses) exempt from the private-address rules, for previews of internal sites. |
| `previews.allow_ports` | `PARLA_SERVER_PREVIEWS_ALLOW_PORTS` | `[]` | Ports allowed besides 80 and 443. |
| `previews.connect_timeout_ms` | `PARLA_SERVER_PREVIEWS_CONNECT_TIMEOUT_MS` | `5000` | Connect timeout of a preview fetch. |
| `previews.total_timeout_ms` | `PARLA_SERVER_PREVIEWS_TOTAL_TIMEOUT_MS` | `10000` | Time budget of one preview fetch, redirects included. |
| `previews.max_html_bytes` | `PARLA_SERVER_PREVIEWS_MAX_HTML_BYTES` | `524288` | At most this much of a page is read. |
| `previews.max_image_bytes` | `PARLA_SERVER_PREVIEWS_MAX_IMAGE_BYTES` | `2097152` | Largest preview image accepted. |
| `log.format` | `PARLA_SERVER_LOG_FORMAT` | `text` | text or json; logs go to standard error. |
| `log.level` | `PARLA_SERVER_LOG_LEVEL` | `info` | error, warn, info or debug. |
| `metrics.listen` | `PARLA_SERVER_METRICS_LISTEN` | none | Serve /metrics and /healthz on this separate address (not public by default). Without it and without a token there is no /metrics. |
| `metrics.token` | `PARLA_SERVER_METRICS_TOKEN` | none | Bearer token for /metrics. With no separate listener it enables /metrics on the main listener. Also `metrics.token_file` / `PARLA_SERVER_METRICS_TOKEN_FILE`. |
| `webhooks.max_body_bytes` | `PARLA_SERVER_WEBHOOKS_MAX_BODY_BYTES` | `65536` | Largest body of an incoming webhook post. |
| `rate_limits.enabled` | `PARLA_SERVER_RATE_LIMITS_ENABLED` | `true` | Rate limiting of the API. Leave it on; turn it off only behind a proxy that limits for you. |
| `rate_limits.address_factor` | `PARLA_SERVER_RATE_LIMITS_ADDRESS_FACTOR` | `10` | An address's bucket is this many times a token's (many people may share an address). |
| `rate_limits.cap` | `PARLA_SERVER_RATE_LIMITS_CAP` | `50000` | Buckets kept in memory; the oldest idle ones go first. |
| `rate_limits.read_burst` | `PARLA_SERVER_RATE_LIMITS_READ_BURST` | `1000` | Burst of read requests (the bucket's size). |
| `rate_limits.read_per_second` | `PARLA_SERVER_RATE_LIMITS_READ_PER_SECOND` | `200` | Refill of read requests, per second. |
| `rate_limits.write_burst` | `PARLA_SERVER_RATE_LIMITS_WRITE_BURST` | `600` | Burst of write requests (the bucket's size). |
| `rate_limits.write_per_second` | `PARLA_SERVER_RATE_LIMITS_WRITE_PER_SECOND` | `100` | Refill of write requests, per second. |
| `rate_limits.upload_burst` | `PARLA_SERVER_RATE_LIMITS_UPLOAD_BURST` | `300` | Burst of uploads (the bucket's size). |
| `rate_limits.upload_per_second` | `PARLA_SERVER_RATE_LIMITS_UPLOAD_PER_SECOND` | `50` | Refill of uploads, per second. |
| `rate_limits.search_burst` | `PARLA_SERVER_RATE_LIMITS_SEARCH_BURST` | `300` | Burst of searches (the bucket's size). |
| `rate_limits.search_per_second` | `PARLA_SERVER_RATE_LIMITS_SEARCH_PER_SECOND` | `50` | Refill of searches, per second. |
| `rate_limits.auth_burst` | `PARLA_SERVER_RATE_LIMITS_AUTH_BURST` | `300` | Burst of sign-in and token requests (the bucket's size). |
| `rate_limits.auth_per_second` | `PARLA_SERVER_RATE_LIMITS_AUTH_PER_SECOND` | `30` | Refill of sign-in and token requests, per second. |
| `actions.source_address` | `PARLA_SERVER_ACTIONS_SOURCE_ADDRESS` | `true` | Keep the caller's address in action records. |
| `actions.retention_days` | `PARLA_SERVER_ACTIONS_RETENTION_DAYS` | `90` | Days an action record is kept before it is trimmed. |
| `actions.file_downloads` | `PARLA_SERVER_ACTIONS_FILE_DOWNLOADS` | `true` | Record served file contents, public links included. |
| `actions.exports` | `PARLA_SERVER_ACTIONS_EXPORTS` | `true` | Record export requests, completions, links and downloads. |
| `actions.csv_downloads` | `PARLA_SERVER_ACTIONS_CSV_DOWNLOADS` | `true` | Record members and list CSV downloads. |
| `actions.token_use` | `PARLA_SERVER_ACTIONS_TOKEN_USE` | `true` | Record the use of API tokens. |
| `actions.token_use_interval_seconds` | `PARLA_SERVER_ACTIONS_TOKEN_USE_INTERVAL_SECONDS` | `3600` | At most one record per token and address in this time. |
| `rate_limits.webhook_burst` | `PARLA_SERVER_RATE_LIMITS_WEBHOOK_BURST` | `120` | Burst of posts to one incoming webhook (the bucket's size). |
| `rate_limits.webhook_per_second` | `PARLA_SERVER_RATE_LIMITS_WEBHOOK_PER_SECOND` | `20` | Refill of posts to one incoming webhook, per second. |
| `rate_limits.socket_burst` | `PARLA_SERVER_RATE_LIMITS_SOCKET_BURST` | `200` | Burst of frames a client sends on one event socket (the bucket's size). |
| `rate_limits.socket_per_second` | `PARLA_SERVER_RATE_LIMITS_SOCKET_PER_SECOND` | `50` | Refill of frames a client sends on one event socket, per second. |
| `rate_limits.inbound_mail_burst` | `PARLA_SERVER_RATE_LIMITS_INBOUND_MAIL_BURST` | `20` | Burst of messages posted by email through one forwarding address (the bucket's size). Mail over the limit is dropped. |
| `rate_limits.inbound_mail_per_minute` | `PARLA_SERVER_RATE_LIMITS_INBOUND_MAIL_PER_MINUTE` | `6` | Refill of messages posted by email through one forwarding address, per minute. |
| `encryption.master_key` | `PARLA_SERVER_ENCRYPTION_MASTER_KEY` | none | Master key (32 random bytes, base64) that turns on encryption at rest: blobs, TOTP secrets and the password pepper. Keep it outside the data directory and back it up separately; without it the data cannot be read. Default: encryption at rest is off. Also `encryption.master_key_file` / `PARLA_SERVER_ENCRYPTION_MASTER_KEY_FILE`. |
| `encryption.previous_master_keys` | `PARLA_SERVER_ENCRYPTION_PREVIOUS_MASTER_KEYS` | `[]` | Earlier master keys, needed until `parla-server admin rotate-key` has re-wrapped the data keys. |
| `media.url` | `PARLA_SERVER_MEDIA_URL` | none | Address clients connect to for calls, for example wss://media.example.org. Setting it (with media.key) turns calls on; media never passes through this server. |
| `push.relay_url` | `PARLA_SERVER_PUSH_RELAY_URL` | none | HTTPS address of the push relay the server posts signed notification payloads to. Setting it (with push.relay_key) turns push on; the relay talks to the platform push services. |
| `push.relay_key` | `PARLA_SERVER_PUSH_RELAY_KEY` | none | Shared secret that signs each push relay request (header X-Parla-Signature). Also accepted as push.relay_key_file. |
| `media.key` | `PARLA_SERVER_MEDIA_KEY` | none | Shared secret (at least 32 characters) that signs the short-lived room tokens the media server checks. |
| `media.token_ttl_seconds` | `PARLA_SERVER_MEDIA_TOKEN_TTL_SECONDS` | `300` | Life of a call join token, in seconds (1 to 300). |
| `media.relay` | `PARLA_SERVER_MEDIA_RELAY` | `false` | Turns calls on with the server's own media relay (WebSocket on the main listener, WebTransport when configured). Cannot be combined with media.url. |
| `media.max_people` | `PARLA_SERVER_MEDIA_MAX_PEOPLE` | `50` | People in one call (at most 100). |
| `media.webinar_attendees` | `PARLA_SERVER_MEDIA_WEBINAR_ATTENDEES` | `500` | Attendees of one webinar (at most 900). |
| `media.max_video_senders` | `PARLA_SERVER_MEDIA_MAX_VIDEO_SENDERS` | `9` | People sending video at once in one call (at most 16). |
| `media.max_screen_shares` | `PARLA_SERVER_MEDIA_MAX_SCREEN_SHARES` | `2` | Screen shares at once in one call (at most 4). |
| `media.max_sessions_per_person` | `PARLA_SERVER_MEDIA_MAX_SESSIONS_PER_PERSON` | `3` | Devices one person can have in the same call (1 to 3). |
| `media.max_bitrate_kbps` | `PARLA_SERVER_MEDIA_MAX_BITRATE_KBPS` | `2500` | Most a single sender may send, in kilobits per second (at most 8000). |
| `media.call_bitrate_kbps` | `PARLA_SERVER_MEDIA_CALL_BITRATE_KBPS` | none | Optional cap on the total a call may send, in kilobits per second. |
| `media.org_bitrate_kbps` | `PARLA_SERVER_MEDIA_ORG_BITRATE_KBPS` | none | Optional cap on the total all calls of an organisation may send, in kilobits per second. |
| `media.max_packet_bytes` | `PARLA_SERVER_MEDIA_MAX_PACKET_BYTES` | `1048576` | Largest packet a client may send; a larger one ends its session (at most 4 MiB). |
| `media.webtransport_listen` | `PARLA_SERVER_MEDIA_WEBTRANSPORT_LISTEN` | none | UDP address for WebTransport over QUIC, for example 0.0.0.0:4433. Needs media.tls_cert_file and media.tls_key_file. |
| `media.webtransport_url` | `PARLA_SERVER_MEDIA_WEBTRANSPORT_URL` | none | Address clients use to reach WebTransport, for example https://calls.example.org:4433 (an https origin, no path). |
| `media.tls_cert_file` | `PARLA_SERVER_MEDIA_TLS_CERT_FILE` | none | PEM certificate chain for WebTransport; re-read when the file changes. |
| `media.tls_key_file` | `PARLA_SERVER_MEDIA_TLS_KEY_FILE` | none | PEM private key for WebTransport. |
| `mail.host` | `PARLA_SERVER_MAIL_HOST` | none | SMTP server that sends invitations, verification codes, password resets, missed-activity digests and export links. Default: no mail. |
| `mail.port` | `PARLA_SERVER_MAIL_PORT` | none | SMTP port. Default: 587 for starttls, 465 for tls, 25 for none. |
| `mail.encryption` | `PARLA_SERVER_MAIL_ENCRYPTION` | `starttls` | Connection security: starttls, tls or none (none only for a trusted local relay). |
| `mail.username` | `PARLA_SERVER_MAIL_USERNAME` | none | SMTP user name (AUTH PLAIN). Needs mail.password. |
| `mail.password` | `PARLA_SERVER_MAIL_PASSWORD` | none | SMTP password. |
| `mail.from` | `PARLA_SERVER_MAIL_FROM` | none | Sender address, `address` or `Name <address>`. Required with mail.host. |
| `mail.reply_to` | `PARLA_SERVER_MAIL_REPLY_TO` | none | Reply-To address. Default: none. |
| `mail.per_recipient_per_hour` | `PARLA_SERVER_MAIL_PER_RECIPIENT_PER_HOUR` | `10` | Messages one address may be sent per hour; further ones are refused. |
| `inbound_mail.domain` | `PARLA_SERVER_INBOUND_MAIL_DOMAIN` | none | Domain of the forwarding addresses people create to post to a conversation by email, for example mail.example.org. Setting it (with inbound_mail.secret) turns posting by email on; the operator's mail system hands messages to POST /v1/inbound/mail. |
| `inbound_mail.secret` | `PARLA_SERVER_INBOUND_MAIL_SECRET` | none | Shared secret the mail system sends in the X-Parla-Inbound-Secret header of every hand-off. At least 32 characters. Also accepted as inbound_mail.secret_file. |
| `inbound_mail.max_message_bytes` | `PARLA_SERVER_INBOUND_MAIL_MAX_MESSAGE_BYTES` | `10485760` | Largest raw message the hand-off accepts (answered 413 above it). |
| `blobs.backend` | `PARLA_SERVER_BLOBS_BACKEND` | `disk` | Where file contents are stored: `disk` (a directory under the data directory) or `s3` (any S3-compatible object store). Encryption at rest applies on top of either. |
| `blobs.s3_endpoint` | `PARLA_SERVER_BLOBS_S3_ENDPOINT` | none | Object store address, for example https://objects.example.org or http://127.0.0.1:9000. Required with blobs.backend = s3. |
| `blobs.s3_region` | `PARLA_SERVER_BLOBS_S3_REGION` | `us-east-1` | Region the requests are signed for. |
| `blobs.s3_bucket` | `PARLA_SERVER_BLOBS_S3_BUCKET` | none | Bucket holding the blobs. Required with blobs.backend = s3; it must exist. |
| `blobs.s3_prefix` | `PARLA_SERVER_BLOBS_S3_PREFIX` | none | Prefix of every object name, ending in `/` (for example `parla/`). Lets several organisations or servers share a bucket. |
| `blobs.s3_access_key` | `PARLA_SERVER_BLOBS_S3_ACCESS_KEY` | none | Access key id of the object store account. Also accepted as blobs.s3_access_key_file. Also `blobs.s3_access_key_file` / `PARLA_SERVER_BLOBS_S3_ACCESS_KEY_FILE`. |
| `blobs.s3_secret_key` | `PARLA_SERVER_BLOBS_S3_SECRET_KEY` | none | Secret access key of the object store account. Also accepted as blobs.s3_secret_key_file. Also `blobs.s3_secret_key_file` / `PARLA_SERVER_BLOBS_S3_SECRET_KEY_FILE`. |
| `blobs.s3_path_style` | `PARLA_SERVER_BLOBS_S3_PATH_STYLE` | `true` | Address the bucket as endpoint/bucket/key (true) or as bucket.endpoint/key (false). |
| `blobs.s3_sse` | `PARLA_SERVER_BLOBS_S3_SSE` | none | Value of the server-side encryption header sent with every write (for example AES256), when the store should encrypt as well. Default: none. |
| `blobs.s3_part_size_mib` | `PARLA_SERVER_BLOBS_S3_PART_SIZE_MIB` | `8` | Size in MiB of the parts of a multipart upload (5 to 512); it is also the memory one upload holds. |
| `storage.backend` | `PARLA_SERVER_STORAGE_BACKEND` | `sqlite` | `sqlite` (the database file in the data directory) or `postgres` (one server process on a PostgreSQL database; see docs/operations.md, PostgreSQL storage, for what it covers today). |
| `storage.postgres_url` | `PARLA_SERVER_STORAGE_POSTGRES_URL` | none | Connection string of the organisation's database, postgresql://user:password@host:5432/dbname. Required with storage.backend = postgres. Also accepted as storage.postgres_url_file. Also `storage.postgres_url_file` / `PARLA_SERVER_STORAGE_POSTGRES_URL_FILE`. |
| `storage.postgres_pool` | `PARLA_SERVER_STORAGE_POSTGRES_POOL` | `8` | Most connections this node opens to the database (1 to 256). |
| `storage.postgres_tls` | `PARLA_SERVER_STORAGE_POSTGRES_TLS` | `require` | `require` (TLS, verified against the system roots) or `disable` (plain connection, only on a trusted network). |

Details, precedence and examples: `docs/configuration.md`. Running it for real
(backup, restore, upgrade, reverse proxy, data directory layout):
`docs/operations.md`.

## Command line

```text
parla-server [--config PATH] <command>

init [--force] [--listen A] [--public-url U] [--data-dir D]   write parla-server.toml, create the data dir (0700)
serve [--no-migrate]          run (also the default with no command); SIGTERM/SIGINT drain
migrate [--check]             apply migrations; --check exits 0 current, 4 pending, 1 too new
backup PATH [--blobs copy|list|skip]   consistent snapshot, safe while serving
restore PATH [--force]        restore into the data dir (refuses a non-empty one without --force)
admin create-owner|reset-password|list-users|deactivate|create-invite|rotate-key   with the server stopped
doctor                        config, permissions, integrity, migrations, encryption at rest, blob store, clock, public URL
config check                  parse the file and environment
export PATH [--workspace W] [--since T] [--no-files]   portable archive (a directory or .tar), safe while serving
import PATH [--format parla-archive|channel-json] [--dry-run] [--map-users F]   with the server stopped
version
```

Exit codes: 0 success, 1 failure, 2 usage or configuration error, 4
migrations pending (`migrate --check`).

A custom build (a program that replaces seams) keeps this command line with
`parla_server::cli::main_with_builder`: see "Custom builds" in
`docs/operations.md` and `examples/custom.rs`.

## Operations endpoints

| Path | Meaning |
|---|---|
| `GET /healthz` | The process is up. |
| `GET /readyz` | The database answers and migrations are at this binary's level; `503` while draining. |
| `GET /metrics` | Prometheus text. Not public: served only with `metrics.token` (bearer) on the main listener, or on `metrics.listen`. |

Every response carries `X-Request-Id`. Logs go to standard error as text or
JSON (`log.format`); a request line has the method, route template, status,
duration and the request id, never the query string, tokens, names or content.

The server answers under the prefix of `PARLA_SERVER_PUBLIC_URL` and also at
the root, so it works behind a proxy that keeps or strips the prefix.

## Browser client

The `web-client` feature embeds the browser client (`apps/web/dist`; without a built
`index.html` it embeds nothing and the build warns) and serves it at `<public_url>/app/`. See
[docs/operations.md](docs/operations.md#browser-client).

## Call guest page

Guest links need the join page, the call module of the browser client
bundle (`apps/web/dist/call`): `mise run web:build`, then build with
`--features web-client`. Without it the server has no guest links. See
[docs/operations.md](docs/operations.md#guest-links-and-the-join-page).

## Passkeys

Sign-in with passkeys (WebAuthn, ES256, `none` attestation) is offered on https or loopback public URLs; see [docs/passkeys.md](docs/passkeys.md).

## Try it

```sh
curl -s localhost:8085/.well-known/parla | jq .
curl -s -H 'Authorization: Bearer tok1' localhost:8085/v1/session | jq .
W=$(curl -s -H 'Authorization: Bearer tok1' localhost:8085/v1/session | jq -r '.workspaces[0].id')
curl -s -H 'Authorization: Bearer tok1' localhost:8085/v1/workspaces/$W/bootstrap | jq '.seq, .epoch, .conversations[].name'
C=$(curl -s -H 'Authorization: Bearer tok1' localhost:8085/v1/workspaces/$W/bootstrap | jq -r '.conversations[] | select(.name=="general") | .id')
curl -s -X POST -H 'Authorization: Bearer tok1' -H 'Content-Type: application/json' \
  -d '{"text":"hello","client_msg_id":"k1"}' localhost:8085/v1/workspaces/$W/conversations/$C/messages | jq .
curl -s -H 'Authorization: Bearer tok2' "localhost:8085/v1/workspaces/$W/conversations/$C/messages?limit=5" | jq '.messages[].text'
# events: websocat -H 'Authorization: Bearer tok2' "ws://localhost:8085/v1/workspaces/$W/events?after=0"
```

## Tests

`mise run server:test` starts the real server on `127.0.0.1:0` with a temporary
data directory and speaks HTTP (`reqwest`) and WebSocket (`tokio-tungstenite`)
with `protocol` types. The reusable client is `crates/server/test_support/src/http.rs`
(`TestServer`, `Client`, `Events`). Each crate keeps its tests in its own
`tests/it.rs`.

The tests use SQLite, and those about PostgreSQL skip with a message unless
`PARLA_TEST_POSTGRES_URL` names a PostgreSQL 15 or newer whose user may create
databases (each test creates its own and drops it). With
`PARLA_TEST_BACKEND=postgres` as well, the black-box tests run every server on
PostgreSQL, and the tests that need the SQLite file skip:

```sh
docker run --rm -d --name parla-test-pg -p 5432:5432 -e POSTGRES_PASSWORD=test postgres:15
export PARLA_TEST_POSTGRES_URL=postgresql://postgres:test@127.0.0.1:5432/postgres
mise run server:test
PARLA_TEST_BACKEND=postgres mise run server:test
```

The `Server` workflow runs both against a throwaway PostgreSQL. In CI (`CI` is
set) a missing URL or an unreachable database fails the tests instead of
skipping them.

Beyond the per-feature tests:

- `crates/server/http/tests/conformance.rs` runs the conformance suite against the real
  server and asserts zero MUST and SHOULD failures.
- `crates/server/http/tests/resilience.rs` holds the ordering property tests (`proptest`:
  random interleavings of posts, edits, deletes, reactions, joins, leaves and
  socket connects, disconnects and resumes; concurrent writers) and the fault
  tests (a socket cut mid-frame, a slow consumer, a restart on the same data
  directory, a write that fails midway, a missing blob, corrupt uploads, a
  clock that steps backwards, a busy database).
- `crates/server/store/tests/statements.rs` proves bootstrap and history run a bounded number
  of SQL statements however much data sits behind pins, saved items, files,
  link cards, forwards, drafts, stars, sections and bookmarks.

## Conformance

`mise run server:conformance` starts a temporary server with three development
users, runs `parla-conformance` against it and stops it; arguments after `--`
go to the suite (`--only P10`, `--skip P9.2`, `--list`, `--json FILE`,
`--strict`). To test another implementation, run the binary directly:

```sh
cargo run -p server_conformance -- --url https://chat.example.org \
  --token ADMIN_TOKEN --token MEMBER_TOKEN --token MEMBER2_TOKEN
```

The check ids and levels are listed in
`docs/providers/native/conformance.md`.

## Performance budgets

`mise run server:perf` measures the budgets of the server spec, section 12:
idle RSS with 50 users, RSS per idle socket, post to fan-out to 1 000 sockets,
bootstrap of 500 conversations (time and SQL statements), history pages on a
30 000-message conversation, post latency, cold start, binary size and idle
CPU, then the call relay of section 8.6.9 on a fresh process (memory per
media session, CPU per forwarded megabit and one-way latency for 10 and 50
people sending synthetic media, and one webinar speaker to 500 attendee
sessions; reported, not judged). It builds only the `parla-server` binary with the `perf` cargo profile
(release without debug info, `lto = false`, 16 codegen units), seeds a
database in process, starts the binary on it and drives it over HTTP and
WebSocket from `apps/server/tests/perf.rs` (an `#[ignore]` test, so `server:test`
skips it). The report is printed and kept as `apps/server/target/perf-summary.md`;
`apps/server/target/perf` is deleted afterwards unless `PARLA_PERF_KEEP=1`. The
load generator is a debug build on the same machine, so latencies include its
overhead; run it on a quiet machine.

## Licence

Elastic License 2.0 (`apps/server/LICENSE`). It is source available, not open
source: anyone may run, change and self-host the server, but not offer it
to others as a hosted or managed service. The wire types in
`crates/core/protocol/` are Apache-2.0 OR MIT, so anyone may
write clients and servers for the protocol, as is `call_crypto`. The guest page the
server embeds also builds in `native_call_guest` (MPL-2.0, in the root workspace), so
the server binary carries that MPL-2.0 code. The client is MPL-2.0.

Dependency direction: server code may depend on `protocol`; client code
never depends on anything under `apps/server/` or `crates/server/`.
