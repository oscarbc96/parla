# Operations

Running `parla-server` on one machine: first start, backups, upgrades, reverse
proxy and TLS, the data directory, shutdown and monitoring. Keys are in
`configuration.md`.

## First start

```sh
parla-server init --public-url https://chat.example.org
parla-server doctor
parla-server admin create-owner --handle ada --email ada@example.org --password-file ./pw
parla-server serve
```

`init` writes `parla-server.toml` (mode 0600) and creates the data directory
(mode 0700). `create-owner` needs the server stopped: it takes the data
directory's process lock and refuses when another process holds it. You can
also skip it, start the server and open `/setup` with the setup token printed
in the log.

Recovery from the command line (server stopped; the CLI needs no borrowed actor
and none of the account rules, so it also reaches organisation owners and the
primary owner of a workspace):

```sh
parla-server admin reset-password ada --password-file ./pw   # new password, all access ends
parla-server admin reset-second-factor ada                    # removes the factors, all access ends
parla-server admin deactivate ada [--undo]                    # in every workspace
```

Each of these ends the account's browser sessions, devices and tokens (with
their push registrations) in the same write as the change. Deactivating the
last active organisation owner is refused.

Access ended through the API closes the open event sockets with `4003` at once.
In case that notice is lost, each open event socket also checks again whether
its token, account and membership still stand, every 40 to 50 seconds, and
closes with `4003` within 60 seconds of the change. Queued events wait while a
check runs (5 seconds at most), and the check goes on while a client reads
slowly, so not reading keeps no socket open. Sockets that fall due together ask
the store together, up to 256 in one read; only a socket whose session is not
plainly open there is then looked at on its own. When that read found the
account and the membership standing (a personal or app token, a session that was
refreshed), only the token is looked at again. A session or account found ended
this way also loses its call media in that process.

The check goes through the server's token validator, so a custom
`TokenValidator` (`parla_server_ext`) can end an open socket: it is asked for
every socket, unless it says with `trusts_store_sessions` that it adds nothing
to the store's answer. The check shares the socket's keepalive timer (a ping
goes out at the first of sixty ticks per `keepalive_s` after the silence, 60 to
61 seconds by default, so that many idle sockets wake the server together) and does
not count as use of the session. After a client refreshes its token its socket
goes on with the replaced one: `Invalid` from a validator is then expected and
keeps the socket, `Revoked` still ends it, and the socket closes at the old
token's own expiry at the latest.

When the store or the validator fails or does not answer, nobody is signed out:
the socket stays open for as long as that lasts, at most until its token expires
(an hour after it was issued by default) and without a limit for a personal or
app token that has no expiry. It asks again after a quarter of the interval, and
once the store answers again a socket whose access ended closes within about 20
seconds. To cut every socket during an outage, stop the server. A store that
hangs gets no pile of reads: per organisation at most 4 shared reads and 32
sockets asking alone are under way, and a socket asks nothing new before its own
last question is answered. A custom validator should give its own calls a time
limit; one that never returns counts as lost after 10 minutes. Even one that
answers can take a check past the 60 seconds when it is slow: with calls of 2
seconds the 32 places serve about 64 sockets before the others give up and ask
again 10 to 13 seconds later.

Call media on the built-in relay is checked the same way, by the same check, so
a device in a call without an event socket is covered too: when the session, the
account or the membership ended, the media connection closes with `4003`,
normally within 60 seconds, and nothing still queued for it is sent. Media
packets never wait for a check. A device with both connections is asked for once:
the media connection checks itself only when no event socket of the same device
has found the access open in the interval. Two things differ from event sockets:

- Call media does not end because an access token expired, so a long call goes
  on. The check then goes by the session: it stands while its device is signed
  in and can still get a new token. With a custom `TokenValidator` whose
  sessions are not in the server's store, a revocation made after the token
  expired cannot be seen that way; the deactivated account, the ended membership
  and a revoked device still end the call.
- During an outage of the store or the validator the call goes on without a time
  limit. The checks go on too, and close the connections whose access ended
  within about 20 seconds after it.

Guests who joined with a call link have no account and are not checked.

## Data directory layout

```text
parla-data/                 0700
  parla-server.lock         process lock (serve, migrate, restore, admin)
  org.db                   the organisation's SQLite database (WAL mode)
  org.db-wal, org.db-shm   SQLite's journal; never copy these by hand
  files/                   uploaded files, content-addressed (blobs/ab/<sha256>), tmp/
  preview-images/          link-preview images fetched by the server (a cache)
```

SQLite's journal is copied back into `org.db` by a thread of the server, so
requests do not wait for it. The journal is usually about 4 MB; it grows while
the disk cannot keep up or a long read holds it. From 32 MB on, each write
copies it back itself, after waiting up to 1 second for a copy under way, so
on a slow disk writes slow down instead of the journal growing. It grows past
32 MB only while a long read holds it or one copy takes longer than that.

Back up the directory with `parla-server backup`, not with a file copy, unless
the server is stopped.

## Backup

```sh
parla-server backup /backups/parla-2026-11-20            # databases and blobs
parla-server backup /backups/parla-2026-11-20 --blobs list   # databases, blob list only
parla-server backup /backups/parla-2026-11-20 --blobs skip   # databases only
```

- The databases are copied with SQLite's online backup API: consistent, and
  safe while the server is serving (writers are never blocked for long). Each
  copy is checked with `PRAGMA integrity_check`.
- `manifest.json` records the format, version, schema level, size and SHA-256
  of every database and which blob directories were included.
- Blobs are immutable and named by their hash. With `--blobs copy` they are
  copied after the snapshot, so every file the snapshot refers to is there.
  With `--blobs list` the bytes are not copied; `blobs.list` lists path and
  size so a file-level tool (rsync, a snapshotting filesystem, an object
  store's versioning) can carry them.
- The target must not exist or must be empty, and is created with mode 0700.

A sensible schedule is daily with 30 days of retention, and a copy kept on
another machine. Test a restore from time to time.

## Restore

```sh
parla-server restore /backups/parla-2026-11-20             # into an empty data dir
parla-server restore /backups/parla-2026-11-20 --force     # replace what is there
```

Restore checks every database against the manifest (a damaged backup is
refused), takes the process lock (a running server refuses it), refuses a
data directory that is not empty unless `--force`, then rotates the log epoch:
connected clients see a reset and reload, because the history they hold may no
longer match. With `--blobs list` or `skip` backups, put the blobs back under
`files/` before starting.

## Upgrade

1. `parla-server backup` the current data.
2. Replace the binary and restart. Migrations run at start.
3. `parla-server migrate --check` tells you beforehand: exit 0 current, 4
   pending, 1 when the database is newer than the binary.

Patch and minor versions are backwards compatible on disk within a major
version. A database written by a newer binary is refused (compatibility
level); downgrading means restoring a backup taken before the upgrade. With
`serve --no-migrate` the server refuses to start when migrations are pending,
for deployments that want to run `migrate` as a separate step.

**nginx configured from an earlier version of this page:** add the
`proxy_set_header X-Forwarded-For` line of the
[sample](#reverse-proxy-and-tls) and reload nginx. Without it, a server that
trusts that nginx believes the address a client writes.

## Deleting a workspace

An organisation owner (or the workspace's primary owner) deletes a workspace
with `DELETE /v1/admin/workspaces/{w}` after proving who they are again, or on
the command line (server stopped) with `parla-server admin delete-workspace <id>`.
Never the organisation's last workspace. The workspace is refused at once by
every route, socket, token, webhook, inbound mail address and job; its members
are set aside (so the people whose only workspace it was lose their sessions and
tokens), and exports and the retention jobs skip it. For seven days (the grace
period) `POST /v1/admin/workspaces/{w}/restore`, or `parla-server admin
restore-workspace <id>`, brings it back with its members and roles; jobs that
came due meanwhile (a scheduled post, a reminder) run within an hour of the
restore. The people who lost their sessions sign in again.

Seven days after the deletion the `ws_purge` job (heavy class) removes every
row of the workspace in bounded batches: one run deletes at most 5 000 rows in
one transaction, queues itself again until nothing is left, and the last run
removes the workspace row. Its files' blobs are queued for removal as their
rows go; a blob that a file of another workspace also holds stays. A run may
be interrupted between batches: the workspace stays marked deleted and the
next run carries on where the last one stopped. After that nothing can bring
it back. A very large workspace takes several short transactions instead of
one long one. The deletion and the purge are written to the log
(`workspace_deleted`, `workspace_restored`), not to the archive.

### Upgrading profile field values (schema 37 and 38)

Custom profile field values move from one per-person map to one value per
workspace, member and field. The upgrade copies a value to every workspace that
defines the field and has the person as a member. It copies text, number and
boolean values (a number or boolean becomes its text, whole numbers without a
fraction: `1e3` is stored as `1000`, `1.50` as `1.5`, the same on SQLite and
PostgreSQL; a number written with many digits keeps the digits it was written
with: the upgrade copies the JSON text, not a rounded value). It drops what cannot be a field value: objects, arrays and nulls,
and values of fields no workspace defines. The old map is cleared afterwards.
Take a backup first if you need the old map.
## Reverse proxy and TLS

The server speaks plain HTTP. Terminate TLS (1.2 or newer) at a reverse proxy
and set `server.public_url` to the address clients use. Requirements:

- **WebSocket upgrade** for `/v1/workspaces/{w}/events`: pass `Upgrade` and
  `Connection` headers and use a read timeout longer than the server's
  keepalive interval (a few minutes at least).
- **Path prefix.** With `public_url = "https://chat.example.org/parla"` the
  server answers under `/parla` and also at the root, so the proxy may keep or
  strip the prefix. Do not rewrite other paths.
- **Request bodies.** Allow uploads up to your file limit (`limits` in
  discovery) and do not buffer them to disk if you can avoid it.
- **Do not cache** `/v1/` responses. Pass `X-Request-Id` through unchanged.
- **Client address.** Set or append `X-Forwarded-For`, and list the proxy in
  `server.trusted_proxies`: see [below](#client-address).

Caddy:

```text
chat.example.org {
    reverse_proxy 127.0.0.1:8085
}
```

nginx:

```text
location /parla/ {
    proxy_pass http://127.0.0.1:8085;
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_read_timeout 3600s;
    client_max_body_size 100m;
}
```

A load balancer that drains a process works with the server's close code
`4010`: sockets closed with it reconnect and resume by `seq`.

### Client address

Sign-in throttling, rate limits by address, the action records and
[token validators](#token-validators) of a custom build use the client's
address. Without `server.trusted_proxies` that is the peer of the
connection and `X-Forwarded-For` is ignored. With it:

- The proxy must set `X-Forwarded-For` or append the address it sees to it.
  One that passes the header on as it came lets a client write its own address.
  Caddy sets it without configuration. nginx does so only with the
  `proxy_set_header X-Forwarded-For` line above.
- The header is read from its last line and last address to the left. The first
  address that is no trusted proxy is the client.
- When there is none, or something that is not a plain IP address stands there
  (a port or brackets are not accepted), the client is unknown. Its records have
  no address, and the unknown clients of one proxy are throttled together.
- List only the proxies themselves, not a network that clients are in: a client
  in a trusted range can write its own address, and is otherwise unknown.
- An IPv4 proxy needs an IPv4 range, also when the server listens on `[::]`.

To check it, send a header of your own through the proxy, then read the newest
record in the database:

```sh
curl -H 'X-Forwarded-For: 192.0.2.1' -d grant_type=refresh_token \
  -d client_id=parla-desktop -d refresh_token=check \
  https://chat.example.org/parla/oauth/token
```

```sql
SELECT source_ip FROM actions
WHERE action = 'token_exchange.failed' ORDER BY seq DESC LIMIT 1;
```

It must be the address you called from. `192.0.2.1` means that the proxy passes
the client's header on, the proxy's own address that `server.trusted_proxies`
does not name it, and no address that the proxy sends no usable header.

## Shutdown

`SIGTERM` and `SIGINT` start a drain: `/readyz` turns to `503` (so a load
balancer stops sending traffic), the listener stops accepting, every event
socket is closed with code `4010` ("going away", clients resume elsewhere),
and in-flight requests, and the action records of requests just refused, get
`server.drain_seconds` to finish. Records still waiting then are lost, with one
warning that has their number. The exit status is 0 after a clean stop.

## Monitoring

- `GET /healthz`: the process is up.
- `GET /readyz`: the process is ready when its default organisation's
  database answers and migrations are current (or, for a resolver with no
  default organisation, when at least one organisation is); `503` while
  draining. An organisation that is not ready among several does not make the
  process not ready: the body then lists `organisations_failing` (a count) and
  `failing` (up to 20 ids), and the `parla_organisations_failing` gauge counts
  organisations whose storage did not answer the last scrape.
- `GET /metrics`: Prometheus text; see `configuration.md` for how to expose it.
  Series: `parla_http_requests_total{route,status}`,
  `parla_http_request_duration_seconds` (histogram by route template),
  `parla_open_sockets`, `parla_events_appended_total`, `parla_fanout_queue_depth`,
  `parla_slow_consumer_cuts_total`, `parla_db_busy_total`, `parla_blob_bytes`,
  `parla_jobs_pending`, `parla_organisations_failing`, `parla_job_runs_total`, `parla_job_failures_total`,
  `parla_auth_failures_total`, `parla_security_events_total{event}`,
  `parla_link_previews_attached_total`, `parla_draining`. Labels are route
  templates and status codes only; there are no ids.
- Logs on standard error, text or JSON. Request lines carry a request id that
  is also returned in `X-Request-Id`, so a user's report can be matched to a
  line. Logs never contain message text, file names, tokens, email addresses or
  query strings.

`parla-server doctor` checks the configuration, directory permissions, database
integrity and migration level, blob store, clock and public URL, and exits
non-zero when something is wrong.

## PostgreSQL storage and object storage

`blobs.backend = s3` keeps file contents in any S3-compatible object store
(`blobs.s3_*`); encryption at rest applies on top, with the same keys. Run
`parla-server doctor` to check that the bucket answers and the credentials are
accepted. A request fails when the store sends no answer for 60 seconds, or when
it stops for 60 seconds in the middle of a file. There is no limit on a whole
file, so a large one on a slow link still arrives. A download that fails this way
ends early, and an import or export stops with an error. So does one whose
store refuses a connection or answers with an error, whose bucket or blob
folder is wrong or gone, or whose key provider fails; only a file the store
says is missing, a damaged file, and a file sealed with a key the server no
longer has are counted and left out of an export
([archive format](archive-format.md)).

The bytes of a deleted file go when nothing refers to them any more. The server
asks the store to delete them after the change is saved and outside the database
write, so a store that does not answer never holds up other writes; only the
request that queued the deletion waits (one that deletes a file, or an upload
that is refused, whose copy goes again). It starts no deletion after 10 seconds and
waits at most 60 seconds for the last one, 120 seconds with encryption at rest
(two requests each): about 70 seconds in all, or 130 with encryption. A job
(`blob_gc`) deletes the rest.

The server stops at the first deletion without an answer and logs it. No answer
is a timeout, a lost connection, or a `500`, `502`, `503` or `504`: the store may
still delete the file. The rest stays queued in the database, and the job tries
again after 30 seconds, then a minute, up to 10 minutes between tries. A file the
store refuses to delete (`403`, for example) does not stop the others. A restart
tries at once, and startup waits for it: when files are queued and the store
stalls, the server starts to answer up to 70 seconds later, or 130 with
encryption.

While bytes are being deleted, or a deletion of them got no answer, an upload of
the same bytes fails with `409`. During an outage of the store this can last as
long as the outage, and the first try after it can still fail. The `409` tells
someone who already has exactly these bytes that somebody in the organisation
deleted them a short time ago; it does not say who, or where the file was. An
import waits for a running deletion, and fails with `409` when an earlier one
still has no answer.

`storage.backend = postgres` (`storage.postgres_*`) keeps the organisation's
database in PostgreSQL 15 or newer instead of a SQLite file. It is a storage
option for one server process: every feature works on it, full-text search
uses `tsvector` columns with GIN indexes, and every write takes one
transaction-scoped advisory lock so `seq` stays gapless and `ts` increases,
exactly as SQLite's single writer does. `parla-server migrate` and
`parla-server doctor` work on both back ends; the schema is migrated under a
session lock when `serve` starts, unless you pass `--no-migrate`.

Backup and restore of a PostgreSQL database use the database's own tools
(`pg_dump` and `pg_restore`, or physical backups); `parla-server backup` and
`restore` handle the SQLite file and the files directory only, and `doctor`
says so. `parla-server export` and `import` (the portability format) work on
both back ends and move an organisation between them.

The server runs as one process per organisation; two processes on one
database, and two SQLite instances on one file, are not supported. A process
still drains with close code `4010` (see Shutdown).

### PostgreSQL time limits

A database that stops answering, for example behind a network that drops packets
without closing connections, fails the calls that wait for it instead of holding
them for ever. A call that times out is a server error, never a refusal or an
ended session (a token the database cannot look up gets `503`, not `401`); a write whose commit got no answer is reported as failed, never
as saved (the database may still have committed it, as after any lost
connection). The connection is closed and the next call opens a new one.

| Limit | Default | What it covers | Set your own in `storage.postgres_url` |
|---|---|---|---|
| connect | 10 s per host | the TCP connection, TLS and sign in | `connect_timeout` (seconds) |
| statement (server) | 2 min | a slow or blocked statement, including the wait for the write lock | `options=-c%20statement_timeout%3D300000` (milliseconds) |
| answer (server's statement limit plus as much again, at most 30 s) | 2 min 30 s | a silent database or pooler, which the server limit cannot see | follows `statement_timeout` |
| idle in transaction | 2 min | a session the server still holds for a client that is gone, with its locks | `options=-c%20idle_in_transaction_session_timeout%3D300000` |
| TCP user timeout | 30 s | data the other host never acknowledged (not on every system, not on Unix sockets) | `tcp_user_timeout` (milliseconds) |
| TCP keepalive | 30 s idle, every 10 s, 3 probes | a dead host while nothing is being sent | `keepalives_idle`, `keepalives_interval`, `keepalives_retries` |

The server applies the two statement limits with `SET` after it connects. A
value you set in the connection string, or on the role or the database
(`ALTER ROLE ... SET`), is kept, and so is a non-zero one from the server's
configuration file. `statement_timeout = 0` in the connection string, role or
database removes both the server limit and the answer limit. `0` for
`connect_timeout` or `tcp_user_timeout` does not turn that limit off: it counts
as unset and the default applies, so write a large value instead.

Migrations (`serve` without `--no-migrate`, and `parla-server migrate`) have no
statement, answer or idle limit: they may wait for another server that is
migrating, and may build tables and indexes over much data. The connect and TCP
limits still apply.

An export reads, and an import writes, in one transaction, and copies files
between its statements. Those two transactions have no idle-in-transaction
limit, and their connection is closed afterwards; the statement, answer and TCP
limits still apply to each call.

What bounds an import that is stuck, since it holds the write lock:

- **The object store stops answering**: the 60-second limits above. The import
  fails and is rolled back, so no part of it stays in the database. Files it had
  already copied may stay in the store, unused; running the import again uses them.
- **The database stops answering**: the statement, answer and TCP limits.
- **The disk stops answering**: nothing in Parla. If the files directory or the
  archive is on a network mount that hangs, the import waits until the mount
  answers again or its process ends.
- **The import's process dies**: the system closes its connection, and PostgreSQL
  rolls back and frees the write lock when it notices, normally at once.
- **The import's host dies or loses its network**: PostgreSQL probes the
  connection of an import or export after 30 seconds without traffic, every 10
  seconds, and rolls back after 3 probes without an answer: about a minute. If an
  answer was on its way when the host died, the system's own retry limit applies
  instead, often around 15 minutes. Values you set for `tcp_keepalives_idle`,
  `tcp_keepalives_interval` or `tcp_keepalives_count` on the server, role or
  database are kept. Behind a connection pooler the probes only reach the pooler,
  so set its own client keepalive. To free the lock sooner, end the session with
  `pg_terminate_backend`.

Every other statement fits well within two minutes: retention and workspace
deletion remove rows in batches and search indexes are maintained as rows are
written. An import holds the write lock until it ends, so other writes that wait
for it longer than `statement_timeout` fail. If a long import or a very large
organisation makes that happen, raise `statement_timeout`. `pg_dump` and other tools
of your own are not affected. SQLite has none of these settings.

## Link previews

The server fetches the links users post, so it has outbound network access by
design. Previews are optional: set `previews.enabled = false` for a server
with no outbound access. The fetcher never connects to private or loopback
addresses unless you name the host in `previews.allow_hosts`. See
`configuration.md`.

## Custom builds

A program that replaces seams (an authenticator, message hooks, extra routes
and so on) does not need its own `serve`.
`parla_server::cli::main_with_builder(args, customise)` runs every
`parla-server` command, and `serve` builds its server through
`Server::builder(config)` after `customise` has changed it, with the same
configuration, data directory lock, extraction child, metrics listener and
drain as the stock binary. `customise` only affects `serve`: the other commands
are the stock ones.

The program's `main` must handle the extraction child (`isolate::CHILD_CMD`)
before it starts a runtime; `apps/server/examples/custom.rs` is a complete
program that does both.

### Token validators

`Server::builder(config).token_validator(v)` replaces the check of bearer tokens
(the `TokenValidator` trait of `parla_server_ext`). The server calls
`validate_with(org, bearer, context)`, whose default asks `validate(org, bearer)`:
a validator that needs no context implements only that one, and one written
before `validate_with` existed compiles and works as before. A validator that
wraps another one implements `validate_with` and passes the context on.
`CheckContext` says:

- `client_ip`: the client's address, IPv4 or IPv6 (an IPv4-mapped address as
  IPv4). Behind a proxy it is right only when the proxy sets or appends
  `X-Forwarded-For` and `server.trusted_proxies` names the proxy, and nothing
  else: set up and check both as in [Client address](#client-address) before you
  rely on a rule by address. `None` means that the client is unknown, because a
  trusted proxy did not name it; the validator never gets the address of a
  trusted proxy instead. What a rule does with `None` is the validator's choice;
  refuse it unless you have a reason not to.
- `recheck`: `false` when someone uses the token (a request, the opening of an
  event socket), `true` when the server checks an open event socket or call media
  by itself, about once a minute. A validator that keeps when a token was last
  used leaves re-checks out, or every open idle socket counts as activity.

A re-check gives the address the event socket was opened from. For call media
it is the address of the request that joined the call; the media connection
itself may come from another one.

To end an open connection because of its address, answer `Revoked` to the
re-check: `Invalid` keeps a socket whose token was refreshed. `Revoked` and
`Invalid` count for the whole device: its other event sockets and call media in
that process close too, and a client told `Revoked` signs out.

Decide a rule by address before you look at the token's expiry. A call goes on
after the token it was joined with expires: `Expired`, or `Invalid` past the
token's time, does not end it; of the validator's answers only `Revoked` does.

The server does not ask the validator at sign-in, at the refresh of a token, for
guest call links or for public file links, so a rule by address does not apply
there.

### Sign-in methods that redirect the browser

`Server::builder(config).redirect_sign_in(method)` adds a button to the sign-in
page for a method that sends the browser to another site (the
`RedirectSignIn` trait of `parla_server_ext`). The method also needs a callback
route, from a public `RouterExt`:

1. `start` gets a one-time `state` and answers with the address to go to
   (`https`, or `http` on a loopback host) and up to 4096 bytes to keep. What is
   kept stays on the server.
2. The other site sends the browser to the callback with that `state`. It has to
   be a top-level `GET`: the session cookie is `SameSite=Lax`, so it is missing
   from a form posted by another site.
3. The callback calls `take(parts, state)` on the handle from `attach`. That works
   once, within 10 minutes, and only in the browser that started.
4. It checks the answer, finds the user or makes one with `create_account`, and
   returns what `complete(user_id)` or `fail(reason)` gives.

The method's name is words of lower-case letters joined by `_`, without digits,
and has at most 26 characters. The server refuses any other name at start.

`create_account` ignores the sign-up setting and the list of sign-up domains, so
the method decides who may have an account. It answers `Taken` when an account
has the handle or the address already. That account's address may never have been
verified, and the server cannot tell, so do not link by address or handle alone:
somebody else may have typed the address. Store the other site's stable id for
the person next to the user id, and make that link only once the person has
signed in to the account in another way, or when an administrator does it. Until
then, answer with `fail`.

A callback without a valid `state` (unknown, used, expired or from another
browser) gets the "expired" page and is recorded as a failed sign-in with the
reason `invalid_state`. Any web page can make a browser send one, so these have
a counter of their own per address. When it is full, bad callbacks get a "too
many attempts" page. A valid callback still works, and so do passwords, emailed
codes and token refresh.

The server asks for the second factor, changes the session, records the method
and goes on to the app. `password_allowed` turns off passwords and emailed codes
for a user; the page answers as for wrong credentials. It is only asked while the
method is offered to the organisation. It does not turn off passkeys, reset links
or personal access tokens.

## Several organisations in one process

An embedding that serves several organisations through the resolver seam
(`OrgResolver`) must implement `resolve`, `resolve_id`, `org_ids` and
`public_url` together: the defaults of the last three only suit one
organisation. At start the server checks that they agree (every listed id
resolves by id, the default organisation is listed, each organisation has its
own public URL) and refuses to start with a message naming the mismatch.

What is per organisation then: the mail recipient counters (at most 10,000
recipients and 256 organisations are tracked; the least recently used
organisation's counters are dropped first), the request rate-limit buckets
(keyed by organisation, the client address before the credential; the
smaller per-feature buckets, such as public file links, link previews of
blocks, reminders for others and inbound mail, are keyed by organisation too,
so an address or person that uses up a limit on one organisation is not
refused on another. All buckets share one table of `rate_limits.cap` entries,
evicted as before, idle buckets first and then the least recently used), a share of
the password hashing places (half of them each when several are served), the
cookie path (the path of the organisation's public URL), the first-run setup
token (a configured `setup_token` only for the default organisation), and the
next-due time of scheduled jobs (ready organisations take turns; one whose
storage fails is logged and skipped with its own backoff, the others keep
running). Link previews, pushes and event deliveries share one rule for the
server's own hosts: every organisation's public host is never fetched.

## Encryption at rest

Off unless `encryption.master_key` is set (`doctor` says which). With a key,
the server encrypts uploaded files on disk, seals the secrets it must read
back (the authenticator-app secret of a user) and adds a pepper to password
hashes. The database file itself (message text, names, the search index) is
not encrypted by the server: use an encrypted volume for that.

1. Make a key and keep it outside the data directory, with a copy somewhere
   else. Without it the files cannot be read.
   `head -c 32 /dev/urandom | base64 > /etc/parla/master.key; chmod 600 /etc/parla/master.key`
2. Set `encryption.master_key_file = "/etc/parla/master.key"` (or
   `PARLA_SERVER_ENCRYPTION_MASTER_KEY_FILE`).
3. Existing data: with the server stopped, run `parla-server admin rotate-key`.
   It seals the plaintext secrets, encrypts the files written before the key
   existed and vacuums the database so the old plaintext is gone from the
   file and its journal. If another program has `org.db` open and the journal
   cannot be emptied, the command does the rest, then fails and says so: close
   that program, then run the command again. Until then both kinds are read as
   they are (`doctor` shows the mix), and password hashes are upgraded one by
   one at the next sign-in.

Back up the key separately from backups of the data: a backup holds the
encrypted files and the wrapped data keys, and is useless without the key.

**Rotating the master key.** Put the new key in `encryption.master_key` and
the old one in `encryption.previous_master_keys`, stop the server and run
`parla-server admin rotate-key`. It re-wraps the data keys (a few rows) under
the new key and rewrites no file. Then remove the old key from the
configuration. `--new-data-key` also starts a new data key generation: new
files and secrets use it, old ones are still read with theirs.

The command works on the configured database. With `storage.backend = postgres`
the data keys are the rows of `enc_keys` in PostgreSQL, and an `org.db` in the
data directory is neither read nor created. PostgreSQL is not vacuumed: after
sealing secrets that were in the clear, run `VACUUM FULL credentials;` to drop
their old row versions.
With `blobs.backend = s3`, `rotate-key` encrypts only the files in the local
`files` directory; plain objects in the bucket stay as they are.

A wrong or missing key stops the server at start with an error that names
the setting and never prints a key.

### After a rotation with an older version on PostgreSQL

Server versions before 0.0.11, and the 0.0.11 betas without this fix, ran
`admin rotate-key` with the data keys of `org.db` in the data directory even
with PostgreSQL storage. SQLite installs are not affected.

**Keep the old master key, whatever the command printed.** Most of these
versions said "you can now remove the previous master keys" while the data keys
in PostgreSQL were still wrapped by the old one. Without the old master key
those data keys, and everything encrypted with them, are lost. Do this first:

1. Leave the old master key in `encryption.previous_master_keys`, or put it
   back. A server that stops at start with `no configured master key opens the
   data keys of this database` needs it.
2. Keep `org.db`, its backups and every master key it was used with. They are
   the only way to read what the old command encrypted.
3. Stop the server, install a version with the fix and run
   `parla-server admin rotate-key` again, without `--new-data-key`. This one
   re-wraps the keys in PostgreSQL. If you do not know which version ran the old
   rotation, find out first (below).

Remove the old master key only after that run, a start of the server without the
old key, and the recovery below if you need it.

**What the old command did.** It was wrong in two ways, by version:

| | Every version up to 0.0.11-beta.15 | 0.0.11-beta.16 |
| --- | --- | --- |
| Data keys in PostgreSQL | not touched: still under the old master key | re-wrapped under the new master key |
| Data keys in `org.db` | re-wrapped under the new master key | not touched: still under the old master key |
| Key of `--new-data-key` | only in `org.db` | only in PostgreSQL |
| Server without the old master key | does not start | starts |
| Files that were in the clear | encrypted, the server cannot read them | the same |
| Authenticator-app secrets that were in the clear | sealed, the server cannot open them | the same, but fine with `--new-data-key` |

What was encrypted before the rotation is fine in both. If you do not know which
version ran, compare the two before you rotate again. Run
`SELECT id, master_id FROM enc_keys ORDER BY id` in PostgreSQL and in a copy of
`org.db` (`master_id` identifies a master key, it is not the key). In the earlier
form the generation that `--new-data-key` printed is a row of `org.db` only, in
0.0.11-beta.16 a row of PostgreSQL only. After a change of the master key, a
server that does not start without the old one is the earlier form.

With no `org.db` in the data directory, all of them stopped with `no such table:
enc_keys` before changing anything, and left an empty `org.db`. Delete that file
(0 bytes) and rotate again with the fixed version; there is nothing to recover.

**Check.** You have something to recover only if the old command printed more
than 0 for `secrets sealed` or `blobs encrypted`; otherwise the three steps above
are all there is to do. Those files then answer as
missing, `parla-server export` counts them as `missing_blobs` in the `scope` of
its manifest, and the people whose secrets were sealed cannot sign in with their
code.

**Recover.**

1. Do the three steps above. Then stop the server and back up the PostgreSQL
   database (`pg_dump`), the data directory with `org.db`, and all master keys,
   old and new.
2. Make a scratch copy: restore the dump into a new, empty database, copy the
   data directory, and write a configuration that names both copies, with the
   new master key in `encryption.master_key` and the old one in
   `encryption.previous_master_keys`. Never change the keys of the real database
   by hand.
3. In the scratch database, put in all the keys of `org.db`: they replace those
   with the same id, and a generation that only `org.db` has is added. This
   prints the statements (the keys in them are still wrapped by a master key);
   run them with `psql` on the scratch database:

   ```sh
   sqlite3 scratch/org.db "SELECT 'INSERT INTO enc_keys (id, wrapped, master_id, created) VALUES ('
     || id || ', decode(''' || hex(wrapped) || ''', ''hex''), ''' || master_id || ''', '
     || created || ') ON CONFLICT (id) DO UPDATE SET wrapped = excluded.wrapped,
     master_id = excluded.master_id, created = excluded.created;' FROM enc_keys"
   ```

   The new generation of an earlier version must be among them: its files can be
   read with that key alone. Only for a run of 0.0.11-beta.16 with
   `--new-data-key`, keep the row that PostgreSQL has for the generation it
   printed: add `WHERE id <> <that number>` at the end of the query.
4. Still in the scratch database, list the pictures made from files, which an
   export leaves out:

   ```sql
   INSERT INTO files (id, name, state, created, sha256)
   SELECT 'recover-' || k, k, 'attached', 0, k
   FROM (SELECT thumb_key AS k FROM file_thumbs
         UNION SELECT blob_key FROM file_previews
         UNION SELECT sha256 FROM preview_images) AS derived;
   ```

5. Run `parla-server export recovered` with the scratch configuration.
   `recovered/blobs/` now holds the affected files in the clear, each named by
   its SHA-256. `missing_blobs` counts the others. Those should be the files that
   the real server reads. If `recovered/blobs/` has far fewer files than the old
   command printed as `blobs encrypted`, a key of `org.db` may be missing in the
   scratch database: go back to step 3 and delete nothing.
6. Copy each of them to `files/blobs/<first two characters>/<name>` in the real
   data directory, owned by the user of the server. Set `DATA_DIR` to the
   `data_dir` of the real configuration first:

   ```sh
   DATA_DIR=/path/to/the/real/data_dir
   for f in recovered/blobs/*; do
     n=$(basename "$f"); d="$DATA_DIR/files/blobs/$(printf %.2s "$n")"
     install -d -m 700 "$d" && install -m 600 "$f" "$d/$n"
   done
   ```

7. With the real configuration, the old master key still in
   `encryption.previous_master_keys`, run `parla-server admin rotate-key`. It
   encrypts the files with the keys in PostgreSQL. Then take the old master key
   out of the configuration, start the server and open a few of the files.
8. Authenticator-app secrets are not in an export. Run
   `parla-server admin reset-second-factor <login>` for each person whose code
   is refused; it also ends their sessions, and they set the app up again.
9. When the server runs without the old master key and the files open, delete
   `recovered`, the scratch database and the scratch directory: they hold files
   in the clear. Move `org.db` to a backup, and keep the old master key with it
   and with every database backup from before step 1: they cannot be read
   without it. What the old command wrote stays in `files/blobs` as files that
   nothing reads.

## Calls

`media.relay = true` turns calls on with the server's own media relay: a
call's audio and video pass through this process, between the people of that
call only, and nothing is stored or recorded. The relay is part of the
builder's `Part::Media`, so a process can leave it out. Read this before
turning it on.

- **The server cannot read the media.** Media is encrypted in transit (TLS 1.3
  on both transports) and end to end: every frame is sealed with SFrame under
  keys the people in the call agree with MLS (protocol section 9.5.3, design
  `docs/specs/2026-11-27-call-e2ee-design.md`), so the relay forwards packets
  it cannot open. There is no recording and no transcription.
- **Transports.** WebSocket is always on and rides the main listener: the
  proxy must pass the upgrade for `/v1/media/{call}` as it does for the event
  socket, with a read timeout longer than a quiet call. Media over TCP
  suffers under packet loss, so it is the fallback. WebTransport (HTTP/3 over
  QUIC) is the primary transport: set `media.webtransport_listen` to a UDP
  address and open that UDP port in the firewall; the reverse proxy does not
  carry it. It needs a certificate clients trust: point `media.tls_cert_file`
  and `media.tls_key_file` at the files the proxy uses (the server terminates
  TLS itself on that port). The files are read again when they change; the
  check happens when a client connects, so the first client after a renewal
  may still be shown the old certificate. Without them WebTransport is off and
  the join answer lists WebSocket only. If the files cannot be read at start
  the server says so and runs without WebTransport.
- **Bandwidth.** Without simulcast every camera is sent to every other person,
  so traffic grows with the square of the video senders. The defaults (50
  people, 9 cameras, 2 screen shares, 2,500 kbit/s per sender) allow a large
  call to move about a gigabit a second. Set `media.call_bitrate_kbps` and
  `media.org_bitrate_kbps` to bound the total; over a cap, video is dropped
  before audio and a new camera or screen share is refused with `409`.
- **Memory.** A session holds an outgoing queue of at most 64 packets
  (`1 MiB` each at most). A receiver that cannot keep up loses packets, never
  memory: the queue does not grow. Rooms and sessions exist only while people
  are connected.
- **Ghost participants.** A person whose last media connection has been gone
  for twenty seconds has left the call, so a crash or a closed lid does not
  leave them in it. A call with no one left ends. The deadline is one armed
  sleep to the earliest pending departure; with none pending there is no timer.
- **Access.** Leaving a call or its conversation, deactivating an account, ending
  a session or token, and ending the call close the media connections at once
  (but see the webinar attendee under "A database that does not answer").
  A restart of the server drops every connection; clients reconnect with a new
  join. A person who was in a call at the restart and never reconnects stays
  listed in it until they leave or the call ends.
- **A database that does not answer.** A failed read after a change to a call
  ends nothing: the media goes on and the call is read again, soon and then
  every five seconds. A person or guest a host removes loses the media with
  the change itself, before any read. 45 seconds after a change that no read
  could follow, because reads fail or hang, the media connections of that call
  are cut (close code `4023`), because someone who is no longer in it could
  still be connected. This does not depend on the request that made the
  change. Clients may join again; who does not has left after the usual twenty
  seconds. After a failed read, an encrypted webinar takes no new key commit
  until a read works (`503`), and a person whose role changed sends nothing
  while the reads of their rights fail; after a few failed tries their
  connection is cut. Two cases are not covered yet. A webinar attendee who is
  not on the stage and loses the channel, also while the database works, can
  keep receiving until the next change to the people on the stage; to cut them
  at once, remove them from the webinar before the channel. And a person moved
  off the stage while the database hangs, instead of failing, can keep sending
  until it answers or the statement times out.
- **Logs.** The ticket travels in the first message (or the address of a
  browser client); the media route's query string is never logged, and
  neither media nor tickets are written to any log.
- **Pointers and remote control.** Shared cursors and remote control
  during a screen share (capability `call_control`, protocol section 9.5.4)
  ride the relay as sealed packets like the media: the server cannot read
  them, forwards them between the call's members only (never to or from a
  guest), and drops plain ones, ones over 1 KiB and more than 60 a second per
  person.
- **Webinars.** A webinar (capability `call_webinars`, protocol section
  9.5.5) is one relay call whose audience only receives: attendees send no
  media, so the relay's cost is the stage's traffic plus one outgoing copy
  per attendee. The stage keeps `media.max_people`; the audience is held to
  `media.webinar_attendees` (default 500, at most 900). The relay's
  `no_right` count rises when an attendee's client sends media anyway. A role
  change applies at once to open media connections, and to one that is still
  connecting: the role counts, not the ticket's age. Who
  may start one is the workspace setting `call_webinars`; questions are
  stored with the call and deleted with it.

### Guest links and the join page

Guest links (a person without an account joins one call from
`<public_url>/call/<code>`) need the relay and the join page, the call module
of the browser app, a WebAssembly bundle built on the upstream browser library
`videocall-client` and embedded in the server binary with the app (cargo
feature `web-client`). A server built without it has no guest links: no
`call_guests` capability, `422 unsupported` on the link and guest routes, and
the address answers `404` with "Guest links are not available on this
server".

The page is the call module of the browser app bundle: `mise run web:build`
writes it to `apps/web/dist/call` (`index.html`, content-hashed `assets/`, and
`root/` with the two microphone files), and the `web-client` feature embeds it
with the app, so a server with the app has guest links. A bundle without a
call module has none. The call page never loads the app's own module, and
`/call/assets/` serves only the call module's files.

Building it needs the `wasm32-unknown-unknown` Rust target, `git` and network
access the first time:

```sh
mise run web:build                          # writes apps/web/dist, call module included
cd apps/server && cargo build --release -p parla_server --features web-client
```

`web:build` installs the `wasm-bindgen` CLI of the version the lockfile uses
(through mise), fetches the upstream source at the pinned tag
`videocall-client-v7.0.0` into `apps/web/call/.upstream/` (for the three
workers the library loads: the NetEq audio worker, the video decoder worker
and the microphone encoder worklet), checks every dependency of the page and
of the workers with `cargo deny` against `apps/web/call/deny.toml`, and
builds in release mode (`PARLA_WEB_CALL_PROFILE=dev` for a quicker,
slower-running module). `PARLA_WEB_DIST` points the server build at another
directory. The module is about 3 MB.
The page's logic that needs no browser (the join flow, the webinar state, the
MLS session and the frame encryption glue) is the crate
`crates/providers/native/call_guest`, in the root workspace, where its tests run
(`mise run test`); the browser app uses it too.

What the page is allowed to do:

- Its Content-Security-Policy allows scripts only from this server (plus
  WebAssembly; the audio worklets, the workers and the Safari capture
  polyfill all load from the server's files, so `blob:` is not a script
  source), no inline script, and connections only to the guest routes, the media relay
  (WebSocket and, when on, WebTransport) and its own assets, not to the rest
  of the origin. It sets no cookie and its requests send none, so the
  sign-in cookie (`HttpOnly`, on the same path) is out of its reach.
- Assets live under `/call/assets/` with a content hash in the name and are
  cached for a year (`immutable`); the page itself is `no-store`.
- Two files keep fixed names at the **root of the site**, because the
  upstream library fetches them there: `/mic_encoder_worklet.js` and
  `/mic_encoder_bg.wasm` (revalidated with an `ETag`). With a path prefix in
  the public URL, the reverse proxy must pass these two root paths to the
  server as well.
- Browsers: current Chrome, Edge, Brave and Safari. The page checks for
  WebCodecs, audio worklets, camera access and a native
  `MediaStreamTrackProcessor` (on the page or, as in Safari, in a worker);
  where one is missing, as in Firefox, it says which and asks for another
  browser. Without WebTransport it uses WebSocket.
- Upstream's own encryption stays off; the page seals and opens frames with
  the call's SFrame keys through its frame-crypto hook, so guest media is end
  to end encrypted like everyone's (above).

#### Guests on the same origin (owner decision)

The join page lives on the same origin as the sign-in, consent, setup,
invitation, reset, sign-up and passkey pages. Its policy keeps its own
requests away from them, but a compromised page bundle could still open one
of them in a new window. The owner decided (2026-11-28) to keep one origin
and harden the account pages rather than give `/call/*` an origin of its
own; serve everything from the public URL.

What the binary does:

- The account pages send `Cross-Origin-Opener-Policy: noopener-allow-popups`
  and the join page `same-origin`: a window the join page opens never keeps
  a handle on an account page, in any browser with that header (Chrome,
  Edge, Firefox, Safari 15.2 and later).
- The account pages refuse (`403`, "Open this page directly") a request that
  looks opened by a script of this site without a click (same-origin, no
  `Sec-Fetch-User`, no same-origin `Referer`), one whose `Referer` is the
  join page, a frame or embed, and a form post whose `Origin` is not the
  public URL's. They send `Referrer-Policy: same-origin` (so their own posts
  carry an `Origin`), `X-Frame-Options: DENY` and `frame-ancestors 'none'`.
- A reverse proxy must pass the browser's `Origin`, `Referer` and
  `Sec-Fetch-*` headers unchanged, and the public URL must be the address
  browsers use: a post whose `Origin` differs from it is refused.
- What it does not stop: a script that opens an account page inside the
  user's own click, in a browser without the opener header. Only a separate
  origin would close that; it is not supported (owner decision above).

- No analytics. Upstream's NetEq worker would forward its logs to Matomo
  (`matomo-logger`); the build task removes that from the worker's features
  and fails if the word appears anywhere in the bundle. The page's library
  logs go to the browser console only: warnings by default, everything from
  debug with `?debug` after the address.

`mise run server:conformance` builds without the `web-client` feature, so its two guest
checks are skipped there; they run against a server built with it.

`mise run server:guest-page-smoke` (the guest call smoke, outside the default gates; it builds the
browser app first) starts a server with the app embedded (`--features
web-client`) and the relay on a temporary data directory and drives the
system's Chrome (`CHROME` overrides the macOS default; nothing is downloaded)
through Playwright (bun) on `/call/<code>` as the app build serves it: the
page's policy must have no `blob:` script and a policy violation of a page or
worker fails the run; two admitted guests must see
each other's video drawn and decode each other's audio, a denied guest is
told so, and leaving and the call's end show their messages.
`SMOKE_VERBOSE=1` prints every console line of the pages and their workers.

## Browser client

With the cargo feature `web-client` the server embeds the browser client from
`apps/web/dist` (or `PARLA_WEB_DIST`) and serves it at `<public_url>/app/`, with its hashed files under
`/app/assets/`. Discovery then announces `web_url` and `web.version`. A server
built without the feature, or with it but without a built `index.html` (the
build warns, and a bad asset name or type fails it), serves no client: `/app/`
answers `404` and discovery has no `web_url`. A build whose client has no `call/index.html` warns; a release build (`PARLA_RELEASE_BUILD`) fails.
When the bundle has a `call/` directory (`index.html`, `assets/*.{js,wasm,css}`,
`root/mic_encoder_*`), the build embeds it too (a bad name or type fails the
build) and it serves the guest join page at `/call/<code>`; see "Guest links and
the join page".
Release builds (`mise-tasks/server/release`) set `PARLA_RELEASE_BUILD=1`: there a
missing `index.html` fails the build instead of warning, so a released server
always embeds the client (docs/server/releases.md).

The page is served with a strict policy: scripts, styles and WebAssembly from
the server only (`script-src 'self' 'wasm-unsafe-eval'`), connections to the
server and its event socket only, no framing, `Cross-Origin-Opener-Policy:
same-origin`, no referrer.

The browser signs in as the public client `parla-web` (PKCE, single-use codes).
Its redirect address is `https` and either the server's own
`<public_url>/app/callback/` or an exact entry of `auth.web_redirect_uris`;
`http` loopback callbacks are accepted only on a development server (one with
`auth.dev_tokens`). A browser gets the `chat` scope and `device_kind` `web`,
so administration calls answer it `403` whatever the person's role;
its refresh tokens last `auth.web_refresh_token_ttl_seconds` and are separate
from the desktop's. Its event socket sends `{ "type": "auth", "token": ... }` as
the first frame within 10 seconds (capability `events_auth_frame`); failed or
timed-out handshakes without an `Authorization` header are rate limited per
address (a successful sign-in costs nothing).

## Process parts and outbound work

A process can leave parts out (`Part::Jobs`, `Part::Delivery`, ...). With
`Delivery` left out, no outbound delivery runs there: event-subscription
deliveries and push notifications wait in the job queue (they are looked at
again an hour later, so a process that runs `Delivery` picks them up), and a
workflow's outbound `webhook` step fails with `delivery_off`. With `Jobs` left
out, nothing in that process runs scheduled messages, reminders, workflows on a
schedule or retention; when retention is configured the server prints a warning
once at start so this is never a silent no-op.

## Push waits for the desktop

A push for a person who is active on a desktop does not go at once. Clients
send the socket frame `active`; the server keeps one last-active time per
device (table `device_activity`, at most one write per 30 seconds per device,
rows removed when the device is revoked). The push job, when it first runs,
either sends (no connected desktop socket, presence set to away, the member's
`mobile_after_idle_minutes` is 0, or no desktop ever reported activity) or
moves itself to last activity plus that many minutes (default 1; 0, 1, 2, 5,
10 or 30) and records the activity it saw. At the new due time it sends only
if no desktop reported activity since and the message is still unread, not
deleted and readable. A phone whose own socket reported activity in the last 30
seconds gets no push. A device with a push registration counts as mobile. There
is no timer and no polling: the wait is the job's due time, so the usual
`jobs` limits and the process parts apply.

Activity does not prove the message was seen, so a held push whose desktop was
used again is held once more, until the last activity plus the member's setting
(read again when the job fires), and still needs the message to be unread. A
push is given up 24 hours after its first hold. While a push is held, the next
`active` frame of the member's desktop is written even inside the 30 second
window: the wake-up is counted per organisation (one organisation holding
pushes does not make the sockets of another write), and the check reads the
indexed column `jobs.held_user`, set when a push is held (a push held before
the upgrade gets it at its next hold). Only session devices record activity (not personal or app tokens); the
rows go with the device, when the person is deactivated and in the sign-in
housekeeping.

## Idle away and `@here`

A person with an event socket is shown away after ten minutes without an
`active` frame (see "Push waits for the desktop" for the frame). It is one job
of kind `idle_away` per person (dedupe key `idle_away:<user>`), queued when a
socket opens (when none is queued) and moved to ten minutes ahead by every
`active` frame the server writes; when it runs it looks at the latest report of
any of the person's session devices and either tells the presence source the
person is idle or moves itself to the time they would be. There is no timer
per socket and no polling. The presence source (`PresenceSource::idle_changed`)
keeps the idle flag in memory next to the socket state; an idle person is not
active, so `@here` skips them, as it skips people away by their own setting
(`@channel` and `@everyone` are not changed). The job is urgent class.

## Pushes for rings, reminders, saved items and lists

Besides messages and documents, a phone gets a push for a call ring, a
personal reminder that fired, a saved item that came due and the list items
`list_assigned`, `list_due`, `list_comment_mention` and `list_row_changed`.
They are `push` jobs, one per device, under the same checks as a message
(do-not-disturb, level, schedule, the privacy setting, the idle wait of the
desktop). Items wait 3 seconds and are skipped once read; a ring is queued at
once and removed with the ring. A firing personal reminder is also an activity
item (`reminder_due`, the reminder in `activity.reminder`) counted as
unread until seen.

## Deleted workspaces

A workspace in its seven day period takes no new members: invites to it answer
`410` until a restore, and adding a member is refused. The primary owner who
deleted it can restore it. At the purge each job is asked which workspace it
belongs to (scheduled sends, reminders, polls, deliveries, calls, workflow runs
and schedules, file text extraction, lists, pushes); the ones that do are
removed. The last live workspace cannot be deleted; an archived workspace is
still a workspace for that rule.

## Guest end dates, recurring exports and the settings of batch D2

None of these has a configuration key; they are workspace settings and
requests (protocol 9.60.7).

- **Guest end dates.** A guest invite may carry `guest_expires`, and an admin
  may set it on a guest. One `guest_expire` job per guest is armed for that
  moment (urgent class); it removes the guest from the workspace, ends their
  access when that leaves them in none, and does nothing for a person who was
  made a member or got a later date. The first request after the date is
  refused even before the job runs. No timer scans the members.
- **Recurring exports.** `POST /v1/workspaces/{w}/export-schedules` makes the
  workspace export (public data) recur daily, weekly or monthly. One
  `export_schedule` job per schedule is armed for its next run; a run inserts an
  ordinary export of the creator (heavy class, same daily limit of three per
  workspace, skipped while another export of the creator runs), arms the next
  run, and deletes the results beyond the schedule's `keep` (1 to 30, default 7)
  with their archives. Scheduled results are not removed by the seven day rule;
  they leave with the schedule's retention, or age out like any export once the
  schedule is deleted. A schedule ends when its creator is no longer an owner or
  admin of the workspace. Disk use is up to `keep` archives per workspace.
- **Calls off.** The workspace setting `calls_enabled` and a channel's
  `calls_allowed` end the calls they cover when turned off.
- **Mail.** An invite note and the confirmation code of an own email change
  go through the configured mail server; changing an own address needs it.
  Changing the address ends the person's other devices, personal tokens and app
  grants at confirmation.

## Job classes and exports

The scheduler runs five classes of job, each in its own loop with its own
limit on jobs running at once: urgent (call rings, scheduled sends,
reminders, idle away, poll closes, guest end dates and export schedules; 4), delivery (push, mail, subscription deliveries;
4), heavy (exports, workflow runs; 2), text (reading uploaded files for
search; 1) and housekeeping (trimming, retention, deleting the bytes of deleted files again
after a failure, unknown kinds; 1). A long
export therefore never delays a call ring or a scheduled send, and a burst of
uploads never takes a slot from exports or workflow runs. A running job extends its 60-second lease about every 20
seconds, so a job that takes longer than that is not started twice. Each claim
has its own token: a run whose lease lapsed cannot finish or fail the run that
took the job over, and is stopped when its heartbeat finds the claim gone
(the log says `lost its claim`). If the job table cannot be read, the loop
tries again after a second, then two, up to a minute, and logs the error.

A finished export archive is stored in the blob store (by default the
`files` directory of the data directory, or the S3 bucket when configured),
not under `exports/`. That directory is scratch space where the archive is
assembled; it is empty when no export is running. An archive is removed
after seven days, and downloads stream from the blob store. Archives are kept
apart from uploaded files (`archives/` in the files directory or under the S3
prefix) under names of their own, so expiring an archive never touches a file
and the file sweep never touches an archive. On S3 a large archive is
uploaded in parts straight to its final name; the part size grows with the
archive so that 10 000 parts are enough for the 256 GiB limit.

## Reading uploaded files for search

`parla-server` reads the text out of uploaded files (plain text, HTML, PDF,
zipped office formats) so file search can match what a file says. The files
are untrusted, so the server never parses one inside its own process. Every
file is read by a short-lived child process of the same binary (the hidden
`parla-server extract-child` subcommand, started with an empty environment,
a header line with the file's name and type and then the file on its standard
input, nothing about the file on the command line, one JSON answer of at most
1 MiB on its standard output). Before it looks at a byte the child limits
itself, each limit lowered to the hard limit it already has: 2 GiB of address
space, 25 seconds of CPU time, no file it may write and 8 open files. It also
leaves the server's session, so a signal sent to the server's process group does
not reach it, and its working directory is `/`. The address-space limit is
enforced on Linux; on macOS, which does not enforce it, the server looks at the
child's resident memory every quarter of a second for as long as the child
runs and kills it above 1 GiB. The server also kills the child after 20 seconds
of wall-clock time. A non-zero exit, a crash signal (SIGSEGV, SIGABRT, SIGKILL
from a limit or the kernel), the server's own timeout or memory kill, or an
answer that does not parse leaves the file not indexable: it stays searchable by
name, nothing is reported to the uploader, and it is not retried. A stop signal
(SIGTERM, SIGINT, SIGHUP, which a service manager sends to the whole unit), and
any bad end while the server itself is shutting down, are not held against the
file: its job is tried again later. The `reading` marks are also cleared when
the server drains. If the binary cannot be started at all (it was removed while
running), the job is retried later and the file is not marked; on Linux the
server starts the child from `/proc/self/exe`, so an upgrade that replaced the
file does not matter. A production binary that cannot find itself to start
the child reads plain text only and says so once in its log: PDF and zipped
files are not indexed then, because no parser runs inside the server's process.

### Residual risk of the reading child

The child is a crash boundary first. It runs as the server's own user. On Linux
it enters a Landlock sandbox before it reads a byte: no file may be opened and
no TCP connection made or accepted (the rights the running kernel knows; with
Landlock off or on a kernel older than 5.13 the child runs without it and the
server logs one warning). On other systems there is no sandbox, so a parser
bug that gives code execution in the child could open the files the server's
user can open (the configuration, the database, blobs) or use the network. The
cheap measures that remain are the empty environment, the narrow limits, the
separate session, and nothing about the file on the command line. A stricter
sandbox (a dedicated user, seccomp filters, a container) is left to the
deployment. The child's processes are bounded by its group: when the child
ends, times out or is dropped, the whole process group it leads is killed, so
processes it forked do not survive it. (`RLIMIT_NPROC` counts per user and is
no use for that.) Code that leaves the session on purpose escapes this.

What the sandbox does not cover, and what to do about it:

- The Linux sandbox covers files and TCP only. UDP sockets, Unix domain
  sockets and signals sent to the server's processes remain possible for code
  running in the child.
- The PDF pre-check does not bound the sizes of cross-reference streams; the
  child's limits (address space, data size, CPU time, the budget, the output
  cap) are the backstop for those.
- On macOS the parent watches the child's physical footprint (which counts
  compressed and swapped pages) of every process in the child's group about
  every 250 ms and kills the group once the total passes the cap;
  a data-size limit is set too where the system honours it, but a child can
  still allocate a lot between two checks, and a worker that leaves the child's
  group (a new session) is not counted. The group is killed before the child is
  reaped, so a recycled group id is never signalled. Residual risk: a worker
  that calls `setpgid(0, 0)` leaves the child's group, so it drops out of the
  footprint sum and out of the group kill, and the process list the watcher
  reads holds 1024 process ids, so a group of more processes than that is
  undercounted. The service manager sandbox below is the backstop for both.

Run the server under a service manager sandbox so the whole process, the
child included, is confined. A hardened systemd unit, as a starting point:

```ini
[Service]
User=parla
ExecStart=/usr/local/bin/parla-server serve
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ReadWritePaths=/var/lib/parla
RestrictAddressFamilies=AF_INET AF_INET6
RestrictNamespaces=yes
SystemCallFilter=@system-service
SystemCallArchitectures=native
MemoryMax=2G
TasksMax=256
```

Adjust `ReadWritePaths` to the data directory, and add `AF_UNIX` to
`RestrictAddressFamilies` if the server talks to a local database or relay
over a socket.

Before a PDF is handed to the parser the server reads the header of every
object stream and refuses a file whose streams list more than 2048 members,
repeat or overlap offsets, or multiply members by decoded size past 64 MiB; a
PDF whose object streams use any filter other than exactly one plain
`/FlateDecode`, that carries `/Encrypt` anywhere, or whose dictionaries cannot be read as
PDF syntax (strings, hex strings, comments and nesting are tokenised), is
refused rather than guessed at. One budget covers all object streams of a file:
the bytes a parser could re-read (each member times the data after its offset)
may not pass 64 MiB, and the compressed objects together may not pass the
object limit. Ordinary files from common tools, which use a single Flate
filter, are still read; some unusual ones are not content-searchable. A zip file that declares more than 2000 entries is
refused from its end record, before the directory is read. These limits are
constants, not settings. Reading runs in its own job class (`text`, one file at
a time), so a burst of uploads does not delay exports or workflow runs.

A file whose reading never finishes (the process died) leaves a `reading` mark
that is committed before the reading starts. The job is retried once; if that
attempt also dies, the file is marked not indexable and neither the retries nor
the hourly backfill read it again. Embeddings of the server library that have
no binary to re-run read in process on a worker thread, one file at a time, with
the same budget; there a runaway parser cannot be killed and keeps its slot
until it ends.

## Who may act on whom

What an action reaches decides who may do it.

| Action | Reaches | Who may |
| --- | --- | --- |
| Change someone's role here | this workspace | an admin or owner of this workspace who outranks the target here; admins change only members and guests, only the primary owner changes owners |
| Remove someone from here | this workspace | the same ranks here; only the primary owner removes an owner |
| Guest expiry and guest kind | this workspace | the same ranks here |
| Change someone's address | the account | an organisation owner, or an admin of this workspace who outranks the target in every workspace the target is in |
| Force a password reset | the account | the same as an address change |
| Sign someone out everywhere | the account | the same as an address change |
| Deactivate or reactivate the account | the account | the same as an address change (never the primary owner of a workspace) |
| Edit the account profile (name, title, pronouns, phone) | the account | the same as an address change |
| Reset someone's second factor | the account | the same as an address change |

In this table "outranks" means a strictly higher rank; equals (two owners of
one workspace, two admins) never act on each other's account: an owner cannot
change the address of, reset or deactivate another owner, and an admin cannot
do it to a fellow admin. A workspace where the actor is not a member never
covers the target: if the target is in one, only an organisation owner may
change the account. The primary owner of any workspace is out of reach of
every account action except an organisation owner's, whichever workspace the
action is taken from. Being the primary owner of a workspace gives no power
over accounts beyond the ranks held. Nobody but an organisation owner acts on
an organisation owner, and an organisation owner acts on anyone except another
organisation owner (an organisation owner's account is recovered with the
command line only; the workspace and the account routes both answer `403`). A person's
personal access token with a session lifetime set needs a recent proof: the
password, an authenticator code, or for an account that has neither (passkey or
emailed code only) a sign-in within the last ten minutes.

An organisation owner who lost their second factor is recovered with
`parla-server admin reset-second-factor <login>`: no other organisation owner
may reset it from a route.

Nobody removes an organisation owner from their last workspace (`403`; removal
would end all their access): change their role there, or deactivate the
account with the command line. Removal from one of several workspaces is
allowed under the workspace rule.

Resetting a second factor (`POST /v1/workspaces/{w}/admin/members/{u}/reset-second-factor`)
removes the member's authenticator, recovery codes and passkeys, ends their
sessions, devices and tokens, mails them, and writes a `second_factor_reset`
line to the security log (who, by whom). It is the way back for a member who
lost the device when the organisation requires a second factor: they sign in
with their password and enrol again.

A guest whose expiry has passed is refused at their next request (the check is
where the request is authenticated, no timer): the membership is removed with
its events and, when it was their last one, their access ends in that write
and their sockets close. Push registrations made through a token end with the
token.

Someone removed from their last workspace (removed by an admin, leaving, or an
expired guest) has their sessions, devices, tokens and push registrations ended
in the same write, and their sockets closed (the account stays). The account
keeps its password and may sign in again; it then sees no workspace. Deactivate
it to block sign-in. A second factor reset ends sessions in the same write too. A
person in no workspace cannot be reached through a workspace route, so
organisation owners have routes that name no workspace:
`GET /v1/admin/accounts?in_no_workspace=true` (paged, at most 200 per page) and
`POST /v1/admin/accounts/{u}/sign-out`, `.../deactivate`, `.../reactivate` and
`.../reset-second-factor`. They need scope `admin` and an organisation owner;
they never act on oneself (deactivation) or on a workspace's primary owner
(deactivation).

## Posting by email

People can create a forwarding address for a conversation and post to it by
email. The server does not listen on port 25: your mail system receives the
mail for one domain and hands each message to the server over HTTP.

1. Pick a domain for the addresses (for example `mail.example.org`) and point
   its MX record at your mail system. Set `inbound_mail.domain` to it and
   `inbound_mail.secret` to a random string of at least 32 characters
   (`inbound_mail.secret_file` reads it from a file). Both together turn the
   feature on and add the `email_posting` capability. Keep the secret out of
   the mail system's logs.
2. Make the mail system, for every message it accepts for that domain, send
   `POST {public_url}/v1/inbound/mail` with the raw message as the body
   (`Content-Type: message/rfc822`) and two headers: `X-Parla-Inbound-Secret`
   with the secret, and `X-Parla-Envelope-To` with the envelope recipient the
   mail was accepted for (the SMTP `RCPT TO`, which is the only reliable
   record when a mail was sent as a blind copy or through a list). The header
   is required: the `To` and `Cc` headers are the sender's and are never used,
   and a hand-off without it is answered `400`. Any program that can run
   `curl --data-binary @message` from a mail filter or a pipe transport does
   this. Use HTTPS to the server; the secret is the whole credential.
   One domain and one secret serve the server, but the organisation is taken
   from the URL the relay calls (its host or path prefix), not from the
   recipient: call the URL of the organisation the address belongs to.
3. Accept the mail for unknown addresses at the SMTP stage too if you like:
   the server answers `202` to every well formed message, delivered or
   dropped, so that the hand-off cannot be used to find out which addresses
   exist. It answers `401` for a wrong secret, `413` over
   `inbound_mail.max_message_bytes` (10 MiB by default) and `400` for something
   that is not a message or has no envelope header. When storage fails it
   answers `503` with `Retry-After`: keep the mail and retry. With several
   recipients one failure makes the whole hand-off `503`; the retry is safe,
   because an address that already posted the mail drops the repeat by its
   `Message-ID`. Retry only on `5xx` and connection failures.

Mail from the server's own sending address (`mail.from`), mail marked
`Auto-Submitted` (other than `no`), and bulk or list mail (`Precedence`) is
dropped, so a forwarding address set as the recipient of a mailing list or an
auto reply cannot loop. Each address is limited by
`rate_limits.inbound_mail_burst` and `rate_limits.inbound_mail_per_minute`;
mail over the limit is dropped, not queued. The workspace setting
`email_posting` (`off`, `admins`, `members`; default `members`) controls who
may create addresses. Addresses are stored as SHA-256 hashes;
the address cannot be read back from the database or from the API, and a lost
one is replaced by revoking it and creating another. Attachments count
against the file quota and rules like any upload; files of a mail that is
dropped after they were uploaded are deleted again. The parsing is done by the
`mail-parser` crate; HTML is reduced to text and never rendered. Only the
sender's address is shown, not the display name, and a body is cut to the
message limit (and 1000 lines) before it is rendered; the full text is
attached. Creating addresses is limited to ten in a burst and ten an hour per
person. Revoking an address deletes its record, and the hourly housekeeping
removes Message-IDs older than seven days.

## Concurrent document edits

Two edits of one block from different revisions are merged word by word while
the write lock is held, so the merge is bounded: a block of more than 32 KiB
of JSON or 4096 tokens a side is not merged, and all merges of one batch share
a 250 ms budget. Over either, the later editor gets the `overlap` conflict
with the current block, as for any edit that cannot be merged, and no other
write waits for it. Replacing a document body keeps a block id only for a real
edit of that block.

## Secrets stored hashed

Public file link tokens are stored as their SHA-256, so the token itself
cannot be read from the database. Inbound workflow secrets have
always been stored hashed; send them in the `X-Parla-Workflow-Secret` header
rather than the URL path so they stay out of access logs.

## Sign-in state in the database

Passkey challenges, the first-run setup token and the sign-in throttle
counters are rows in the organisation's database (`auth_state`,
`auth_throttle`), not process memory, so they survive a restart: a passkey
challenge begun before one can be finished after it, and the throttle's
lock-outs stay. Every row has an expiry and the hourly housekeeping job
removes expired challenges and throttle rows that are no longer locked. The
tables are bounded: at most 4096 live challenges, and the throttle keeps its
configured number of rows (twice that while rows are locked). Nothing needs
configuring.

A generated setup token is valid for 24 hours. A server that starts with no
owner and no valid token generates a new one and prints it; one printed at an
earlier start still works until it expires. A `setup_token` you configure
replaces the stored token at every start and does not expire; it applies to
the default organisation only, and any other organisation served by the same
process gets a generated token (one token never claims two organisations).

If the throttle cannot be written (a full disk, a read-only database), sign-in
and the other guess-limited endpoints answer `503` with `Retry-After` rather
than letting the attempt through, so guesses are never unlimited. A failed
password sign-in costs the same number of database writes whether or not the
account exists, so its timing says nothing about it.

### What the throttle counts

| Counter | Free failures | What counts |
|---|---|---|
| Account | 5 | wrong passwords, emailed codes and second factors of that account |
| Address | 30 | the same guesses for any account, plus bad token and revocation requests and guesses in the invite, reset and sign-up forms, and every request for an emailed code or a password reset |
| Requests for mail, per mail address | 5 | requests for an emailed code, and requests for a password reset (counted apart) |
| Address, invite links | 30 | opening an invite link that is not valid, and guesses in the invite form (those count for the address too) |
| Address, callbacks | 30 | callbacks of a sign-in on another site without a valid `state` |

Every failure after the free ones locks the counter for 2 seconds, then 4, 8 and
so on up to 15 minutes. A counter without a failure for 30 minutes starts again
at zero.

- An attempt counts while it is being checked, so attempts sent at the same time
  cannot pass the limit. When a sign-in or a token refresh succeeds, its own
  count is taken back: many people behind one address do not lock each other out
  by signing in. The failures already counted for the address stay, and a
  success does not make them last longer.
- A successful sign-in clears the counter of its own account only.
- Asking for an emailed code or a password reset is counted as a failure of the
  address and of the mail address, because nobody has proved anything yet. The
  right code, or a finished reset, takes back the one failure its own request
  left on the address, wherever it is entered; it takes back nothing else and
  ends no lock-out. Requests that are never answered stay counted like every
  other failure, until 30 minutes pass without one. So people who sign in with
  emailed codes do not lock each other out, and the limit on asking for mail is
  the same as without this. The server keeps what to take back for 4,096
  requests of an organisation at most; past that a request simply stays counted.
- What ends without a sign-in and without a wrong guess counts until two minutes
  pass at that address without another attempt that did not succeed: starting a
  sign-in on another site (taken back when the browser returns and is signed
  in), the first step of the sign-up form, a sign-up form that is refused
  although its emailed code is right (the handle is taken, for example), an
  account made without an emailed code, an invite or setup form that is refused,
  opening an invite link that is valid or has ended (for the invite counter
  only), and revoking a token that was revoked before. Attempts that succeed do
  not make this longer. Where the server cannot tell, it counts for longer, never
  for less: while attempts at an address overlap without a gap, or while more
  than 4,096 attempts of an organisation were answered out of order in the last
  two minutes.
- `POST /oauth/token` and `POST /oauth/revoke` answer `403` to a request that a
  browser sent from another site, before anything is counted. The check reads
  the `Sec-Fetch-Site` header, or `Origin` when that is missing. Apps and
  command line clients send neither and are not affected. A reverse proxy must
  pass both headers on, and `server.public_url` must be the address people use.

## Languages of pages and mail

The sign-in, invite, reset, sign-up and consent pages and every email the
server sends are in English, Spanish or Catalan (one catalog in
`crates/server/base/src/lang.rs`). A page follows the browser's `Accept-Language`,
then the organisation default language, then English. Set the default with
`PATCH /v1/admin/org` `{"default_language": "es"}` (organisation owners; `null`
clears it). Mail follows the recipient's own language (`language` on their
profile, kept at their first web sign-in), then the default. No setting in the
configuration file is involved. `parla-server admin test-mail` always sends in
English.

## Scopes of bot tokens and apps

Bot tokens, integration clients and personal tokens carry named scopes such as
`history_read`, `chat_write` or `users_email_read` (the list is in the protocol
document, section 5.3.1); any other name is refused with `400`. A bot token
made without scopes gets every named scope except `users_email_read`,
`files_write`, `usergroups_write`, `commands` and `subscriptions`. A call outside a token's scopes is `403` and names the missing
scope. Administration needs the `admin` scope besides the role: since this
release a personal token without it can no longer read `/storage` or
`/link-domains`, approve a link domain, change automatic replies or take over a
bot or a workflow. The same holds for what other members own: without the scope
an administrator lists and manages only their own bots, bot tokens, commands,
workflows, webhooks, invite requests and posting addresses, manages user groups
only where the `manage_user_groups` policy lets members, and does not replace an
app another member installed. A browser session never has the scope, so use the
desktop client or a token with it for these; moderation works from any session.
`policies.can` tells a personal or app token without the scope that it may not
`invite_workspace` or `manage_workspace`.
To replace an app somebody else installed, uninstall it with the scope and
install it again (this creates a new bot, which has to be added to its
conversations again), or ask the person who installed it to reinstall it. The
link domains it adds to an app wait for approval, and it
sets a conversation's retention only where the `set_conversation_retention`
policy lets members. To take scopes away from a bot or an app at once, `PATCH
/v1/workspaces/{w}/bots/{id}` with `scopes` or `PATCH
/v1/workspaces/{w}/integrations/clients/{id}` with `scopes`; adding scopes
needs a new token or install. Installing one app in several workspaces of the
organisation is not supported yet.

## Sign-in records, the integration log and app tokens

Successful sign-ins are recorded per member (time, address, device name,
method; at most 200 per member), and bot, app, token and grant changes in a
workspace's integration log (at most 1000 entries); both are trimmed after 90
days by the existing hourly housekeeping job and are not exported. They hold no
message content and are not an audit log. Apps can act for a member with a
`parla_ut_` token (stored as a hash); an admin lists and revokes grants with
`GET`/`DELETE /v1/workspaces/{w}/app-grants`, and turns them off or limits them
to approved apps with the workspace setting `app_user_tokens` (`members`,
`approved`, `off`). Deleting an app, deactivating a member or removing them
from the workspace ends their grants at once. Approving a waiting app request of
somebody who was deactivated or removed installs nothing: the request is closed
as `denied`, and its `note` says why. A request still waiting when the person
comes back can be approved as usual.

## Lists, workflow waits and the image proxy

Due dates of list rows (a job per row, no polling) are announced at 09:00 in
the time zone of each person told: the profile zone, else the workspace
`default_tz`, else UTC. The row keeps the date it was announced for (migration
45, `due_notified`), so editing a cell or the columns, or unticking `done`,
never announces it again; a row set to a date already past is announced at
once, and a row arriving by archive import is armed only when its date is still
ahead. One job serves the row, at the earliest 09:00 among its people when it
was armed.

A run that waits (for an app step or for a button) holds one row of
`workflow_waits` and one job. A workspace holds at most 1000 waiting runs; a
step that would exceed it fails the run (`invalid`, or `too_many_waits` for an
app step). Takeover of a workflow, deleting it, removing a bot it uses and
deactivating its owner close the waits and disarm their jobs. A message with
buttons and its wait are written in one transaction.

Images by address in app messages and views are fetched when somebody asks and
kept in memory by address for the link-preview cache lifetime (at most 32
images and 16 MB), so a page of the same picture asks the remote host once.

## Documents and lists, batch D3

Documents and lists have a `uuid` (links `/d/{uuid}` and
`/l/{uuid}`, resolved by `GET /v1/permalinks/{uuid}` and shown as cards with the
reader's own rights). Batch D3 also brought the workspace share and the edit
rules of channel documents (`document_shares.everyone`, `documents.edit_mode`, `share_by`,
`document_editors`), the order of board cards (`list_card_order`) and the record
of CSV imports (`list_imports`).

A CSV file up to 64 KiB is imported while the request waits. A larger one (at
most 5 MiB, 5000 rows, 50 columns) is a `list_import` job of the heavy class:
the file is read and parsed outside any transaction and the list and its rows
are one write, so a failed import leaves no list and the reason in
`GET /list-imports/{id}`. A person has at most 3 open imports. Exports write
`GET /lists/{id}/rows.csv` 200 rows at a time and prefix cells that start with
`=`, `+`, `-`, `@`, a tab or a carriage return with `'`. A deleted workspace's
imports go with it; they are not archived.

## Apps, batch D4

Command and click response handles live 30 minutes and take 5 answers; an
`in_channel` answer posts as the app in the conversation of the invoker even when
the app is not a member, and is refused once the invoker has left it. Looking a
member up by email (`GET /members?email=`, and email in directory search) needs
the token scope `users_email_read`, or for people the workspace setting
`hide_member_email` off. Messages of apps may carry `metadata` (event type and a
JSON object of at most 8 KiB, column `messages.metadata`), which only app
viewers read; the subscription event `message_metadata_posted` needs the scope
`history_read`. Selects of messages may load options from the app through
`POST /conversations/{c}/messages/{ts}/options`, with the limits of the form
options route. Forms hold up to 50 fields, with number, email, URL, file and
rich text types.

## Extension names

A custom build adds routes with `RouterExt`. Its name is reverse-DNS style, as
[protocol section 13](../providers/native/protocol.md#13-extensions) says, for
example `com.example.audit`:

- labels of 1 to 63 lower-case letters, digits and `-`, none starting or ending
  with `-`, joined by `.`, at least two, starting with a letter, at most 96
  characters in all;
- no name of a route extension or job source may be another one followed by
  `.` and more (`com.example` with `com.example.audit`, or a job source `com`
  with either), since the shorter could record actions as the longer. The
  server refuses to start and names both;
- the routes are under `/v1/ext/<name>` and discovery lists the name in
  `extensions`. The path is matched as written: no percent-encoded or
  upper-case form reaches it;
- a name without a dot is reserved for the core. The server refuses to start
  with one, as it does with any other bad name.

A build made for an earlier server must rename undotted extensions. Their
routes and action record names change with them; records already written keep
the old name.

## Action records

A durable, typed record of who did what, for programs that observe the server
through the extension API (`parla_server_ext`). The server writes one for each
[administrative change](#administrative-changes), each
[account security change](#account-security-records), each
[sign-in and token event](#sign-in-and-token-records) and records of
[data leaving it](#downloads-exports-and-token-use), listed below; an extension
adds its own, under `ext.<name>.`.

- A record holds an id, the organisation, an optional workspace, the time, the
  action, the actor (user, app, system or operator), the target kind and id, an
  optional source address and device id, the outcome, at most eight further
  identifiers and at most eight counts.
- A count is a name and a whole number from 0 up (unsigned 64-bit), for
  example `messages` removed by a run. There are none unless the writer adds
  them, and `ActionLog::read` returns them with the record.
- The target id, actor id, workspace, device and each further identifier must
  be an id in the server's form (a prefix such as `u_` and 32 lower-case hex
  digits) or an enum word (lower-case letters joined by `_`, at most 32 bytes).
  The only other form is the id of an app made by an earlier server: `ic_` and
  16 letters, digits, `_` or `-`.
  Everything else is refused, including anything with a `.`, `-`, `:`, `/`,
  `@`, a space, an upper-case letter or other digits, so file names, IP and
  email addresses, URLs, tokens and sentences do not fit. Ids from a custom
  token validator or storage must use the same form. Action names are
  lower-case letters, digits, `_` and `.` (`-` only in the extension name), and
  never an IP address. Target kinds and the names of further identifiers and
  counts are lower-case letters, digits and `_`, without a `.`. Each of these
  names is at most 128 bytes.
- That is all the server can check. A single lower-case word, or content shaped
  like an id or a name, passes: keeping content out of a record is the duty of
  the extension that writes it.
- An extension's job source needs a name that fits an action name: a
  lower-case letter, then letters, digits, `-` and `_` (no `.`), at most 32.
  The server refuses to start otherwise.
- What follows `ext.<name>.` is lower-case letters, digits, `_` and `.`, and
  never an IP address. The whole action name is at most 128 bytes. `ActionLog` holds route extensions and job sources
  to `ext.<name>.`, and observers to `ext.`. Job sources and organisation
  resolvers also hold the storage itself, and are trusted code: what they write
  there is not checked against any prefix.
- It is written in the same transaction as the change it describes, on SQLite
  and on PostgreSQL. A write that rolls back leaves no record.
- `EventObserver::action` is called after the commit. It is a hint: it is lost
  if the process stops first, and threads may call out of order. Keep a cursor
  and read with `ActionLog::read`, which returns records in commit order. Each
  has a stable id, so a repeated delivery can be recognised.
- Records are trimmed after `actions.retention_days` (default 90) by the hourly
  housekeeping. Reading from a cursor behind the trim fails with `Trimmed`,
  which names the oldest record left.
- A cursor names the record it stands after. After a restore from a backup, a
  cursor whose record is not at that place in the restored log fails with
  `UnknownCursor`, on SQLite and on PostgreSQL, with no extra step. A cursor
  also fails that way after an import. In both cases start again without a
  cursor.
- `actions.source_address = false` stores no source address from then on.
  Records already stored keep theirs until they are trimmed. The setting covers
  `ActionLog` and the storage the server opens itself: a program that passes its
  own storage or organisation resolver sets `record_source_address` on the
  `StoreLimits` it opens that storage with.
- Deleting a workspace keeps its records. Organisation archives do not include
  them; database backups do.

### Downloads, exports and token use

Each group has its own setting, all on by default. As in the records of
administrative changes, the actor is the person, or the app when it was a bot.

| Action | When | Setting |
|---|---|---|
| `file.downloaded` | A file's content is served, or refused | `actions.file_downloads` |
| `export.requested`, `export.completed`, `export.linked`, `export.downloaded` | An export is asked for, finished, linked or fetched | `actions.exports` |
| `members.csv_downloaded`, `list.csv_downloaded` | A CSV is downloaded | `actions.csv_downloads` |
| `token.used` | A personal, bot or app user token signs a request in | `actions.token_use` |

- `file.downloaded` names the file, the member, the source address and the
  outcome: `ok`, `denied` (no such file for that member) or `failed` (the bytes
  could not be read). A public link has the `system` actor and `via` =
  `public_link`. Range requests for one file by one member from one address are
  one record for a minute; a request for the whole file is always its own.
  Thumbnails, previews, `HEAD` and "not modified" answers give no record.
  Repeats of a refused request within that minute are one record; every
  failure is recorded. An id from an import that a record may not hold is
  `unknown`, and so is the file of a refused request when the workspace has no
  such file: what was typed is not recorded.
- Export records have the export's id as their target, `scope` (`admin`,
  `member` or `workspace`) and, for a scheduled one, `schedule`. A download
  link has no sign-in, so `export.downloaded` has the `system` actor and `via`
  = `link`. A link sent by mail is `export.linked` with `via` = `mail`.
- `token.used` names the token and its owner, at most once per token and source
  address every `actions.token_use_interval_seconds` (default 3600).
- The repeat windows are held in memory, per process, for at most 4096 files
  and tokens each: after a restart, or past that, a repeat is recorded again.
- `export.requested`, `export.completed` and `export.linked` are written with
  the change. The others are written in batches after the request: a crash
  loses at most 1280 of them, and they are dropped (with a warning in the log)
  when the database cannot keep up. A shutdown writes what is queued, waiting at
  most five seconds. Observers see these from their own thread.
- Exports run from the command line are not recorded.

### Administrative changes

| Action | When | Target | Further identifiers |
| --- | --- | --- | --- |
| `member.joined` | A person joins a workspace: by an invite, a sign-up or an administrator, or by creating it | `member` | `role` |
| `member.left` | They leave it themselves | `member` | |
| `member.removed` | An administrator removes them | `member` | |
| `member.expired` | The time of a guest is up (actor: the system) | `member` | |
| `member.deactivated`, `member.reactivated` | An account is closed or opened again | `member` | |
| `member.role_changed` | A role in the workspace changes | `member` | `old_role`, `new_role` |
| `workspace.ownership_transferred` | Another person becomes the primary owner | `member`, the new owner | |
| `conversation.role_changed` | A person becomes or stops being a channel manager | `member` | `conversation`, `old_role`, `new_role` |
| `member.guest_expiry_changed` | The end date of a guest is set, moved or removed | `member` | |
| `member.guest_kind_changed` | A guest is limited to one conversation, or no longer | `member` | `old_kind`, `new_kind` (`single`, `multi`) |
| `workspace.created` | A workspace is created | `workspace` | |
| `workspace.deleted`, `workspace.restored` | It is deleted, or brought back within its grace period | `workspace` | |
| `workspace.purged` | Its grace period is over and its data is gone (actor: the system) | `workspace` | |
| `conversation.created` | A channel is created, public or private | `conversation` | `kind` (`channel`, `private`) |
| `conversation.renamed` | Its name changes | `conversation` | |
| `conversation.archived`, `conversation.unarchived` | It is archived or opened again | `conversation` | |
| `conversation.converted` | A channel becomes private or public, or a group conversation a private channel | `conversation` | `old_kind`, `new_kind` |
| `conversation.deleted` | It is deleted | `conversation` | `kind` |
| `invite.created` | An invite link is made or an invite is mailed | `invite` | `role` |
| `invite.resent`, `invite.revoked` | It is sent again with a new link, or withdrawn | `invite` | |
| `invite.accepted` | A person joins with it | `invite` | |
| `invite_request.approved`, `invite_request.denied` | A member's request to invite someone is decided | `invite_request` | `invite`, the one an approval made |
| `app.created`, `app.deleted` | An app is registered or deleted | `app` | |
| `app.scopes_narrowed`, `app.secret_rotated` | It loses scopes, or gets a new client secret | `app` | |
| `app.approved`, `app.unapproved` | An admin lets members install it, or no longer | `app` | |
| `app.installed`, `app.uninstalled` | It is installed or removed | `app` | `bot`, `installation` |
| `app.access_granted`, `app.access_revoked` | It may act for a member, or no longer | `app` | `account`, `grant` |
| `app_request.approved`, `app_request.denied` | A member's request for an app is decided | `app_request` | `app` |
| `bot.created`, `bot.updated`, `bot.deleted` | A bot is made, its profile changes, or it is deleted | `bot` | |
| `bot.scopes_narrowed`, `bot.taken_over` | Its tokens lose scopes, or an admin becomes its owner | `bot` | |
| `token.created`, `token.revoked` | A token of a bot is made or revoked; a rotation gives both | `token` | `account`, the bot |
| `webhook.created` | An incoming webhook is made | `webhook` | `conversation` |
| `webhook.renamed`, `webhook.secret_rotated`, `webhook.revoked` | Its name or address changes, or it is revoked | `webhook` | |
| `subscription.created`, `subscription.changed` | An event subscription is made, or its events, address or state change | `subscription` | `bot` |
| `subscription.secret_rotated`, `subscription.deleted` | It gets a new signing secret, or is deleted | `subscription` | `bot` |
| `workspace.setting_changed` | A workspace setting changes | `workspace` | `setting`, and `permission` when it is `permissions` |
| `org.setting_changed` | An organisation setting changes | `org` | `setting` |
| `encryption.key_rotated` | `admin rotate-key` ran | `org` | counts `rewrapped` (data keys) and `new_data_keys` |
| `retention.applied` | A [retention run](#retention-runs) removed something | `conversation` or `workspace` | counts `messages`, `revisions`, `files` |

- The actor is the person who asked, or the app when it was a bot. A record of a
  deactivation has no workspace when it was done for the whole organisation.
- The actor of `app.installed` is the person who allowed it. When an admin
  approves a member's request, that is the admin, with the admin's device and
  address; the installation itself belongs to the member who asked. When someone
  installs the app through its consent page, it is that person, but the request
  comes from the app's server as it redeems the code: the address is that
  server's, and there is no device. A member who opens the consent page after the
  approval gives a second `app.installed`, of this second kind.
- `app.access_granted` works like that second kind too, and so do the
  `token.revoked` and `app.access_revoked` of a code sent twice or of a token the
  app gives back: they name the person, with the address of the app's server.
- For a change made with `parla-server admin` the actor is the operator. Each
  change gives one record, stored with it. `list-users`, `test-mail` and a
  command that changes nothing give none, but each `rotate-key` gives one. An
  invite's link, token and address, and the keys, are never in a record.
  `create-owner` also gives the `member.joined` of the new owner and, on a new
  server, the `conversation.created` of the first channel; the actor of both is
  that owner.
- `encryption.key_rotated` is stored with the new keys, before the command seals
  old secrets and encrypts old files. It says nothing about a later failure of
  that step: check the exit status of the command, and run it again.
- Settings give one record for each setting whose value really changed, never the
  value. `icon_url` stands for the workspace picture. A request that repeats the
  current role or value, and a profile edit, give no record.
- The person who creates a channel becomes its first manager. That has no record
  of its own: the actor of `conversation.created` is that manager. Starting a
  direct or group conversation gives no record.
- A channel a workflow creates has the owner of the workflow as its actor, and
  neither an address nor a device: the workflow runs later, without a request.
- The built-in commands `rename` and `archive` give the same records as the
  settings of the channel, also when they are refused.
- The first workspace of a server has no `workspace.created`: `setup.completed`
  names it.
- No record holds a name, a secret, the address of a webhook or a subscription,
  an invite link, the email address of an invite or the end date of a guest.
- A refused rotation of a bot token gives one record, `token.revoked`.
- A bot token that reaches its end date stops working and leaves no record: only
  one that somebody revokes gives `token.revoked`.
- What ends with something else has no record of its own. `app.installed` stands
  for the token an app gets, and for the older one it replaces. `bot.deleted`,
  `app.uninstalled` and the record of a bot's owner who left, was removed or
  was deactivated stand for the bot's tokens and subscriptions,
  `app.deleted` for the app's installations and their bots,
  `bot.scopes_narrowed` for a token left with no scope, `conversation.deleted`
  for its webhooks and `workspace.deleted` for all that is in the workspace.
- The server disables a subscription whose deliveries keep failing. That
  `subscription.changed` has the actor `system` and no address.
- A record has the caller's device or token id and their full source address,
  unless `actions.source_address` is off. A page opened without a token, such as
  an invite link, gives no device; housekeeping gives neither. Nor does any
  record with the actor `system`, also when someone's request set it off, such as
  what ends with a guest whose time is up. The address is personal data: what is
  said of it [below](#sign-in-and-token-records) holds here too.
- An id in another form than the server's (an import may keep one) never stops a
  change: the record has `unknown` in its place.
- An app made by an earlier server has a shorter id, `ic_` and 16 characters.
  Records name it as it is.
- Not recorded yet: imports; the commands, shortcuts and link domains of a bot;
  the email addresses of a channel; and workflows.

### Retention runs

The hourly retention job leaves `retention.applied` records when it removed
something, and none when it did not. The actor is the system.

- One record for each conversation, with how many `messages` and old document
  `revisions` were removed from it.
- One record for each workspace with how many `files` were removed. A file can be
  in several conversations, so it is counted once, for the workspace.
- They hold numbers only: no text, name or file name. A message its author had
  already deleted is not counted.
- They are written at the end of the run, one for each target however much there
  was to remove. If the server stops during a run, what was removed until then is
  counted in the record of the next run.

### Refused requests

A signed-in caller who asks for one of these changes, or to sign someone out,
force a password reset or remove a second factor, and is answered `403` gives
the same action with the outcome `denied`, because they lack the role, their
token lacks the scope, or a rule protects the target (for example the primary
owner).

- The record has the caller's device or token id, and their full source address
  unless `actions.source_address` is off. The address is personal data: what is
  said of it [below](#sign-in-and-token-records) holds here too.
- The target and the conversation are named only when they exist in a workspace
  the caller is in, and their ids have the server's form. Otherwise the target
  id is `unknown`; a workspace the caller is not in is left out too. What the
  request would have created has no id yet, so its target is `unknown` as well.
- A refused settings request gives one record. It names the setting when it asked
  to change one, and has the count `settings` when it asked for more. A request
  with more than 128 settings gives a record with neither.
- Reads, failed sign-ins (`401`), invalid requests (`400`) and requests that
  would have changed nothing give none. For the scopes of a bot that is a request
  to keep all that its tokens and its installation hold. Closing your own account
  and accepting an invite give none when they are refused.
- A refused request whose body never arrives in full, and a `403` because the
  caller must set up a second factor first, give none.
- The record is written after the answer, in a transaction of its own, so it can
  appear a moment later. If that fails, the server logs a warning. At most four
  are under way at once: a refusal over that gives no record, and one warning
  says how many (`count`). A shutdown waits for those under way, within
  `server.drain_seconds`. Those still waiting when it ends are lost, and one
  warning says how many (`count`).
- A client that disconnects before it gets its `403` may leave no record.
- The `write` rate limit bounds how many a caller can cause, and trimming removes
  them like any other record.

### Account security records

| Action | When | Target | Further ids and counts |
|---|---|---|---|
| `password.changed` | A person changed their password | `account` | |
| `password.reset` | A new password was set through a reset link, or with the command line | `account` | |
| `password.reset_required` | An administrator forced a password reset | `account` | |
| `second_factor.enabled`, `second_factor.disabled` | A person turned their authenticator on or off | `account` | |
| `second_factor.reset` | An administrator or the command line removed someone's second factors | `account` | |
| `passkey.added`, `passkey.removed` | A person added or removed a passkey | `account` | |
| `device.signed_out` | A person signed one device out: from the list of sessions, or an app by revoking its own token | `device` | |
| `account.signed_out` | A person signed out everywhere or confirmed a new email address, or an administrator signed them out | `account` | count `devices` |
| `setup.completed` | The first owner set the server up, in the browser or with the command line | `account` | |
| `account.created` | A person signed up, or the command line made another owner | `account` | `method` |

- The actor is the person themselves, the administrator, or the operator for the
  command line. The record has the device or token that asked and the source
  address. A browser page has no device, and the command line has neither.
- `password.reset_required` names the workspace the administrator acted from, as
  do `second_factor.reset` and `account.signed_out` when there was one.
  `setup.completed` and `account.created` name the workspace the person joined,
  and come with its `member.joined`.
- An event gives one of these records, also when it ends sessions: a password
  change or reset and a removed second factor give no `account.signed_out`. Each
  personal access token that ends with it still gives its own `token.revoked`.
- `devices` counts the signed-in devices that ended, not browser sessions or
  tokens.
- `account.created` has the `method` the person signs in with. By a method an
  extension adds, neither it nor its `member.joined` has an address; the
  `sign_in.completed` that follows does.
- A passkey is never named: neither its id nor the name the person gave it.
- A request that changed nothing gives none, such as signing out a device that
  was signed out already. A wrong current password or code gives none either;
  the security log has it.
- Not recorded yet: asking for a reset link, and a new email address itself (its
  sign-outs are).
- The record commits with the change. An id in another form than the server's
  becomes `unknown`, and never stops the change.

They hold the network address, which is personal data, as
[below](#sign-in-and-token-records).

### Sign-in and token records

| Action | When | Target | Further ids and counts |
|---|---|---|---|
| `sign_in.completed` | A browser is signed in | `account` | `method`, `second_factor` |
| `sign_in.first_factor_passed` | A second factor is asked next | `account` | `method` |
| `sign_in.failed` | A password, code, passkey or added method was refused | `account` | `method`, `second_factor`, `reason` |
| `sign_in.throttled` | Attempts were refused without a check | `account`, always `unknown` | count `attempts` |
| `authorization_code.issued` | The person let a client or app in | `account` | `method`, `second_factor` |
| `token_exchange.completed` | A code became a signed-in device | `device` | `method`, `second_factor` |
| `token_exchange.failed` | The token endpoint refused | `account` | `method`, `reason`, `token` |
| `token.created` | A personal access token was made, or one of a bot ([above](#administrative-changes)) | `token` | `account`, for a bot |
| `token.revoked` | It was revoked, by its owner, an admin or the command line | `token` | `account` |
| `token.expired` | A personal access token ran out; one of a bot gives none | `token` | `account` |

- `method` is `password`, `email_code`, `passkey`, the name of a sign-in method
  an extension adds, or `unknown`. In `token_exchange.failed` it is the grant
  type. `second_factor` is `code` when an authenticator or recovery code was
  asked.
- `reason` is one fixed word, such as `wrong_credentials`, `wrong_code`,
  `invalid_code`, `invalid_state`, `code_mismatch`, `code_reused` or
  `refresh_reused`. `invalid_state` is a callback of an added method that no
  waiting sign-in belongs to. A reused
  code or refresh token also names the device it signed out, or for an app the
  `token`. `password_off` is a right password or code for an account that a
  sign-in method does not let use them. `password_reset_required` is a right
  password, emailed code, passkey or second factor for an account an
  administrator marked: the person gets a reset link and no session. An added method gives its own word, or
  `no_account`, `deactivated` or `bot` when it named an account that cannot sign
  in.
- When a valid code is refused later on, `token_exchange.failed` names the
  account that let the app in, with `invalid_scope` when the app asked for more
  than was granted, `account_refused` when that account may not let it in (any
  more), or `server_error`. An app's code ends when the person who approved it
  is deactivated or leaves the workspace, and stays ended when they come back:
  the app gets the answer for an invalid code, the record says `account_refused`
  with their account, and no bot, grant or token is made. The approval on the
  consent page and the sign-in of a device check the account in the write that
  stores them: one that meets a deactivation leaves no code, device or token.
- A failure for an account that does not exist has the target `unknown`. What
  was typed is never recorded. The actor of a failure is the system, because
  nobody has proved who they are.
- The record of a sign-in commits with its browser session, and the record of a
  token exchange with its device.
- Once the throttle refuses an address, its attempts are counted instead of
  recorded one by one. One `sign_in.throttled` record with the count follows at
  the next attempt from there that is let through, or in the hourly
  housekeeping. It covers every form and endpoint behind that throttle, sign-up
  and password reset too. Callbacks with an `invalid_state` and invite links
  have throttles of their own and `sign_in.throttled` records of their own.
  Counts are kept for
  as many addresses as the throttle keeps rows; the rest share one record
  without an address.
- The hourly housekeeping writes `token.expired`, once per token also with
  several nodes on one database. Tokens that expired before the first run of a
  server with this feature get none.
- A successful refresh of a device's tokens is not recorded. The security log
  lines for operators are unchanged.

These records hold personal data: the network address a person signed in from.

- What: `source_ip` is the full address, by the same rule the throttle uses
  ([Client address](#client-address)), or empty when the client is unknown. `sign_in.throttled` holds the /64 network of an IPv6 address.
  `token.expired`, and a `token.revoked` that ended all of a person's access,
  hold none.
- Who can read them: whoever can read the database or its backups, and the
  extensions built into the server. No route of the API returns them, to
  members or to admins.
- How long: `actions.retention_days` (default 90), then the hourly housekeeping
  deletes them. Backups keep theirs as long as you keep the backup.
- To store no address, set `actions.source_address = false`.

## Speed test

`mise run server:perf` measures the budgets of the server spec, section 12: it
builds `parla-server` with the `perf` profile, runs `apps/server/tests/perf.rs`
against it and writes `apps/server/target/perf-summary.md`, one row per
measurement. Every row is printed, then the run fails if any is over budget.
It needs no other service. `CARGO_TARGET_DIR` may be relative or absolute; the
report stays in that place.

The workflow `Server performance` (`.github/workflows/server-perf.yml`) runs it
on a Linux runner every Monday on `main`, and by hand on any branch that has the
file:

```sh
gh workflow run server-perf.yml --ref <branch>
```

The report is the run's `server-perf` artifact. A hosted runner is slower and
noisier than a quiet machine: confirm a row near its budget on one before
acting on it.
