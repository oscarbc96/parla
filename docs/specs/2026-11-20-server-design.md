# Parla Server: design spec

- Status: **draft for owner review** (rev 3, 2026-11-27). Choices are the
  author's proposals unless marked "owner". The owner answered the open
  questions on 2026-11-27 (§17).
- Companion to the client spec `docs/specs/2026-11-12-design.md` ("client
  spec", sections cited as `C§`).
- Wire protocol: `docs/providers/native/protocol.md` ("protocol", cited as
  `P§`). It is normative for everything between client and server.
- Spike: `docs/research/spikes/server-native-provider.md`, code under
  `server/` and `crates/providers/native/`.
- Scope of this repository: the client, the protocol and the self-hostable
  server. Anything built on top of the server by other projects lives in
  their own repositories and is not described here (§11).

## 1. Intent

Owner's request (2026-11-20): Parla gets its own chat server, so the same
client works with Slack, with other providers such as Microsoft Teams, and
with a server of our own that anyone can self-host.

Why it matters: today Parla is a client for someone else's service, on
undocumented endpoints (C§12a). A server of our own gives the project a
backend it controls and a documented protocol.

## 2. Goals, non-goals, anti-goals

### Goals

1. **One client, many backends.** The `ChatProvider` seam (C§2) carries
   Slack (today), Parla Server (this spec) and later Microsoft Teams (§13).
   No backend is privileged in the core.
2. **An open, documented wire protocol** with a permissively licensed types
   crate and a conformance suite (P§16).
3. **Self-hosting that is boring.** One static binary, one data directory,
   SQLite by default, no required external service, no outbound network
   access needed. A team is running in minutes on 1 vCPU and 512 MB.
4. **Complete for a team.** Unlimited users, channels and history; threads,
   reactions, files, search, read state across devices, presence, typing,
   reminders, scheduled messages, custom emoji, calls (optional, §8.6).
5. **Scales up without a rewrite.** The same binary can keep its data in
   Postgres and its files in object storage when configured to. This
   repository describes one server process; the `Bus` seam is where another
   carrier of events can be plugged in (§5.5, §10.4).
6. **Extensible without forking.** Every behaviour a deployment might need
   to replace sits behind a trait in `parla_server_ext` (§11).
7. **Low resource use**, measured and budgeted (§12).
8. **Secure by default** (§9): TLS, modern password hashing, two-factor
   sign-in, passkeys, encryption at rest, no telemetry.

### Non-goals (version 1)

- Federation between servers, and bridges to other networks.
- End-to-end encryption (reserved as an extension, P§15).
- Mobile or web chat clients. The server serves only sign-in and call-join
  pages to a browser.
- Imitating any other service's API.
- Bots, apps and interactive messages beyond incoming webhooks and personal
  access tokens.

### Anti-goals

- A server that needs a second product to be usable.
- Any path where a server sees a user's session for another provider.
  Third-party sessions stay on the device (C§12a). The only third-party
  data a server holds is an archive an admin imports on purpose (§8.8).
- Client features that special-case this provider in core code. Everything
  goes through capabilities and policies (P§7.2, P§12).

## 3. Constraints from the client spec

| Constraint | Source | Effect here |
|---|---|---|
| Core never depends on a provider crate; no provider type outside `crates/providers/` | C§2 | The client side is a normal provider, codename `native` |
| Performance budgets are hard limits; no polling, no idle timers, no unbounded caches | C§9 | Push-only realtime with a resumable log (P§10); bounded server caches |
| Bun only for JS; everything is a `mise` task | C§3 | `mise run server:*`. The server runs no JS; its few browser pages are one static bundle built with Bun and embedded in the binary |
| Secrets redacted in `Debug` and logs | C§12 | Same rule in the server (§9.5) |
| Licence | C§12a | **Owner, 2026-11-27: Elastic License 2.0** for `server/` (source available: self-hosting allowed, offering it to others as a hosted or managed service is not). The protocol crate stays Apache-2.0 OR MIT and the client MPL-2.0. Subject to the legal read (§15, risk 5) |

## 4. Approaches considered

**A. Own protocol and own server, shaped by `ChatProvider` (proposed).**
The protocol's nouns are the client's neutral types; the server is a Rust
binary in this monorepo. Smallest client mapping, full control of
capabilities and performance. Cost: a new protocol and every feature is
ours to build.

**B. Matrix as the native protocol.** Existing servers, bridges, federation
and encryption. But the event-graph model is far heavier than team chat
needs, fights the low-resource goal, and its thread, unread and search
semantics would leak into the client's core. A Matrix provider remains
possible later as one more backend (C§19).

**C. A server imitating Slack's web API.** No new client code, but clones an
undocumented API we do not control and sharpens the brand and terms risks
of C§12a. Rejected.

**Pick: A.** Confirmed by the owner on 2026-11-27 (§17, 1): the server
speaks its own protocol, is built separately from the client, and the
client reaches it through one more provider, as it reaches Slack.

## 5. Architecture

### 5.1 Process

One Rust binary, `parla-server`, built from a separate cargo workspace under
`server/` (own lockfile and `deny.toml`, so server dependencies never enter
the client's build or licence audit).

Owner rule (2026-11-27): the server depends on nothing under `crates/`,
tests included. The one crate both sides share is the protocol crate
(`protocol`), which moves out of `crates/providers/native/` to a
neutral top-level folder; the end-to-end tests that drive the client's
`native` provider against a running server move to the client side. Done
(plan, stage G1).

```text
              +--------------------- parla-server ----------------------+
 client ----> | http router (axum)        | event sockets (fan-out)     |
 browser ---> | sign-in pages, OAuth      | static web bundle           |
              +---------------------------+-----------------------------+
              | services: session, conversations, messages, threads,    |
              |   read state, reactions, files, search, people,         |
              |   presence, calls, admin, jobs (scheduler)              |
              +---------------------------------------------------------+
              | extension seams (parla_server_ext), default impls:       |
              |   OrgResolver | Authenticator | PolicyProvider |        |
              |   EventObserver | MessageHook | RouterExt | KeyProvider |
              +-------------+-------------+-------------+---------------+
              | Storage     | BlobStore   | Bus         | MediaServer   |
              | SQLite | PG | disk | S3   | local | seam| none | SFU    |
              +-------------+-------------+-------------+---------------+
```

- **Crates:** `server/core` (`parla_server`: library and binary) and
  `crates/server/ext` (`parla_server_ext`: the traits of §11, depending on
  `protocol` and, for the route and byte-stream types in their
  signatures, `axum`, `futures-util` and `tokio` (sync only); no storage
  engine). `core` depends on `ext`; implementations elsewhere depend on both.
- **Runtime:** one Tokio runtime sized to the machine; blocking storage
  work on a bounded pool. No per-user or per-conversation tasks at rest:
  an idle socket is a parked future.
- **Back ends:** SQLite or Postgres (`storage.backend`), disk or an
  S3-compatible object store (`blobs.backend`), always the in-process bus.
  The choice is configuration, not a build flag. One server process runs
  per set of organisations; two processes on one database, and two SQLite
  instances on one file, are not supported.

### 5.2 Organisations and workspaces

The data model is organisation -> workspaces -> conversations (P§2). A
server process serves requests through an `OrgResolver` (§11) that maps a
request's host and path to an organisation context: its storage handle,
blob location and keys. The built-in resolver returns the one organisation
of the data directory. Nothing in the services assumes there is only one,
and nothing in the schema carries an organisation id: **one organisation is
one database**. The server honours the resolver everywhere, not only in the
API handlers: sign-in, credentials, tokens, the setup page, throttling,
passkey challenges, mail links and background work all take the organisation
from the request (or, outside a request, from the job, mail or timer that
names it) and use that organisation's storage. Nothing is cached per
organisation at start: the setup token, throttle counters and challenges are
rows of the organisation's database, the sealer for the password pepper is made
from the key provider and the organisation id when it is needed, and the
public URL (links in mail, the issuer, the passkey relying party) comes from
the resolver, falling back to `server.public_url`. This keeps the schema simple, makes backup, restore, export
and deletion a per-database operation, and removes a whole class of
cross-organisation bugs by construction.

### 5.3 Request path

1. TLS (built in, or a proxy in front), HTTP/2 or HTTP/1.1.
2. `OrgResolver` -> organisation context, or `404`.
3. `TokenValidator` -> user, device and scope from the bearer token.
4. Rate limiter (token bucket per token, in memory, per process).
5. Handler: validate, load, authorise against membership and
   `PolicyProvider`, mutate in one transaction, emit events.
6. Response. Errors use the protocol's error body (P§6.4).

### 5.4 Write path and ordering

Every mutation runs in one database transaction that:

1. takes the write lock (SQLite's single writer; on Postgres an advisory
   transaction lock on the organisation database);
2. assigns `ts = max(now, last_ts + 1)` for new messages (P§6.3);
3. writes the rows;
4. appends one row per event to `events` with the next `seq`;
5. commits, then releases the lock and publishes the committed events to
   the bus.

Holding the lock from allocation to commit is what makes `seq` order,
commit order and delivery order the same (P§10.2). Throughput is bounded by
one writer per workspace, which is the right trade for chat: a busy
workspace is tens of writes a second, far below what one writer handles.

### 5.5 Fan-out

- The server keeps a registry: workspace -> connected sockets, each with its
  user, the set of conversation ids the user is in (kept current from
  membership events) and a bounded outbound queue.
- A committed event is published on the bus under its workspace. The sink
  filters by visibility and enqueues serialised frames (serialised once per
  event, shared by reference).
- **Bus implementations:** the in-process channel is the only one in this
  repository. The `Bus` seam (`Server::builder().bus(...)`) delivers
  committed events and ephemeral signals to a registered sink, and
  `Storage::events_after` reads event rows by `seq`, so an external crate can
  carry ids between processes and have each process read the rows. Nothing
  else in the server depends on the bus being in-process.
- **Wake-up message:** next to `Durable { key, rows }` (which the in-process
  bus uses) the bus carries `Wake { key, seq }`: rows of that workspace up to
  `seq` exist. On a wake-up the receiving sink reads the rows after its last
  delivered `seq` through `Storage`, skips what it already delivered and
  delivers in `seq` order. A `Durable` that arrives with a gap takes the same
  path, so gaps are filled in one place. The log is read in pages of 500 rows
  and the hub lock is held only while a page is delivered, never across a
  storage read. A gap longer than 10 000 rows closes the affected sockets
  with `4008` instead, and they resume from their own last `seq`. An empty
  page (the rows are not visible yet) closes nothing: their own wake-up
  follows.
- **Slow consumers:** a socket whose queue is full is closed with `4008`;
  the client resumes from its last `seq`. The server never buffers without
  bound for a client.
- **Resume:** `after={seq}` is answered from the `events` table. Retention
  of the log is by count and age (`limits.event_log`, default 100 000 events
  or 30 days per workspace, whichever is smaller). Older cursors get
  `reset`.
- **Ephemeral signals** (typing, presence) go over the bus without a row.
  Presence is derived from connected sockets plus the user's setting, with
  a 30 s debounce on going away; the socket count and the transition report
  are ordered under one lock, so a fast connect then disconnect ends inactive, and is sent only to sockets that
  subscribed to that user (P§10.4).

### 5.6 Jobs

One in-process scheduler with a lease in the database (so a job runs once): scheduled messages, reminders, event-log and
idempotency-key trimming, orphan-upload cleanup, retention purge (§8.7),
link-preview fetches, search-index maintenance, backup snapshots. Jobs are
driven by the next due time, not by a tick: an idle server sleeps.

Jobs run in four classes, each with its own loop and a bounded number of jobs
at once, so a long job of one class never delays another: urgent (call rings
and idle checks, scheduled sends, reminders, saved-item reminders, poll
closes; 4 at once), delivery (push, notification mail, system mail,
subscription deliveries; 4), heavy (exports, workflow runs and schedules; 2)
and housekeeping (`hk_*` and any kind this binary does not know, which is
re-armed hourly and otherwise left alone; 1). Each loop sleeps until the next
due job of its class and wakes when a job is enqueued or rescheduled.

A running job keeps its lease: a heartbeat about every 20 seconds extends the
60-second claim until the job ends, so a long job is not claimed twice. Every
claim carries a token of its own; extending, finishing and failing a job need
it, so a run whose lease lapsed cannot finish or fail the run that took the
job over. When the heartbeat finds the claim gone the run is stopped and
finalises nothing; a heartbeat that fails to write is reported and tried again
at the next beat. A worker that dies stops the heartbeat and its job is
claimed again after the lease lapses.

A failed next-due lookup or housekeeping seed is not "nothing due": the loop
tries again after one second, doubling up to a minute. The timer exists only
after an error. The housekeeping jobs count as seeded only once they are
written.

An export archive is assembled in scratch space and streamed into the blob
store (§7) under a name of its own in a separate `archives/` space, so
removing an expired archive never removes a file with the same bytes and the
file sweep never removes an archive. The job row holds `archive:<key>`; the
download streams from it. On an S3 store the multipart upload completes at the
final name (no copy, so no 5 GiB cap) with parts sized from the known length so
that 10 000 parts reach the 256 GiB limit. Expired archives are deleted after
the transaction that removes their rows has committed.

## 6. Data model

One database per organisation. Ids are `TEXT` (type prefix plus UUIDv7);
times are `INTEGER` microseconds.

```text
org(id, name, icon_file, created, settings_json)
workspaces(id, name, icon_file, created, archived)
users(id, handle UNIQUE, email UNIQUE, display_name, real_name, avatar_file,
      title, pronouns, tz, locale, is_bot, org_role, deactivated, created)
credentials(user, kind, data, created)        -- password hash, totp, passkey
devices(id, user, name, kind, created, last_seen, revoked)
tokens(hash PK, device, kind, scope, expires, rotated_from)
oauth_codes(hash PK, user, challenge, redirect, expires)
auth_state(kind, id, value, expires, PRIMARY KEY (kind, id))
                                              -- passkey challenges, setup token (generated: 24 h; configured: no expiry)
auth_throttle(id PK, fails, locked_until, last_at, provisional, prov_at)
memberships(workspace, user, role, joined, PRIMARY KEY (workspace, user))
groups(id, workspace, name, position)
conversations(id, workspace, kind, name, topic, purpose, group_id,
              created, creator, archived, last_ts, direct_key UNIQUE)
conversation_members(conversation, user, joined, last_read, mentions,
                     is_open, is_muted, notify_level,
                     PRIMARY KEY (conversation, user))
messages(conversation, ts, uuid UNIQUE, author, kind, content_json, text,
         thread_root, broadcast, edited, deleted, client_msg_id,
         reply_count, latest_reply, PRIMARY KEY (conversation, ts))
message_mentions(conversation, ts, user)
reactions(conversation, ts, emoji, user, created)
thread_followers(conversation, root_ts, user, last_read)
files(id, uploader, name, title, mime, size, kind, blob_key, sha256,
      width, height, duration_ms, state, created, deleted)
message_files(conversation, ts, file, position)
pins(conversation, ts, pinned_by, pinned_at)
bookmarks(id, conversation, title, url, emoji, position)
saved(user, conversation, ts, saved_at, due, state)
scheduled(id, user, conversation, thread_root, content_json, post_at)
reminders(id, creator, user, text, at, recurrence, complete, conversation, ts)
emoji(workspace, name, file, alias_for, creator)
user_groups(id, workspace, handle, name), user_group_members(group, user)
status(user, emoji, text, expires), dnd(user, snooze_until, schedule_json)
invites(id, workspace, email, role, token_hash, expires, used_by)
webhooks(id, conversation, name, secret_hash, can_broadcast, created_by)
events(workspace, seq, conversation, audience, type, payload_json, created,
       PRIMARY KEY (workspace, seq))
idempotency(user, key, request_hash, response_json, created)
jobs(id, kind, due, payload_json, lease_owner, lease_until)
search index: SQLite FTS5 virtual table / Postgres tsvector column + GIN
```

Notes:

- **`events.payload_json` holds ids, never content.** A frame is built from
  the current rows when it is delivered (live fan-out reuses the object just
  committed). Replaying an event about a message that has since been edited
  delivers its current state, and one about a message since deleted
  delivers nothing but the later `message_deleted`. Deletion, retention and
  erasure therefore need no second pass over the log. For the same reason
  `idempotency.response_json` stores the key of what was created, not a copy
  of it.
- `events.audience` says who may receive the event: a conversation's
  members, one user, or everyone in the workspace. Visibility at replay is
  evaluated against current membership (P§10.2), except events addressed to
  one user.
- Deleting a message sets `deleted` and clears `content_json` and `text` at
  once. The row stays as a tombstone while it has replies and is removed by
  the retention job otherwise. Files of a deleted message are deleted with
  it unless shared elsewhere.
- Read state lives in `conversation_members` (`last_read`, `mentions`), so
  it follows the user across devices and bootstrap needs one query.
- Migrations are forward-only SQL files embedded in the binary, one set per
  backend, applied at start under a lock (`serve --no-migrate` leaves that
  to `parla-server migrate`, for rolling upgrades). Each migration declares
  the oldest binary that can still run on it; a server starts on a newer
  database when that allows it and refuses otherwise.
  The schema starts from one initial migration per backend
  (`0001_init.sql`, the development history squashed before the first
  release); each later change is a new file after it, and a test pins the
  resulting schema of a fresh database on both backends.
- **Log epoch.** `org.settings_json` carries an epoch that `restore` and
  `import` change. It is sent in bootstrap and `hello` and echoed by the
  client on connect; a mismatch forces `reset` (P§10.3). A restored server
  can therefore never be mistaken for the one whose `seq` and `ts` values a
  client already holds.

## 7. Storage back ends

| Trait | Default | Also provided |
|---|---|---|
| `Storage` | SQLite, WAL (checkpoints on a thread of their own), one writer connection and a read pool; FTS5 | Postgres 15 or newer, `tsvector` search; every area (see below) |
| `BlobStore` | Directory tree, content-addressed by SHA-256 | Any S3-compatible store. Presigned upload and download when the store does the encryption; streamed through the server when the server does (§9.3) |
| `Bus` | In-process | A seam; no second implementation here |
| `MediaServer` | None (no `calls` capability), the built-in relay (§8.6, not built) or a configured media server | Same |

Both back ends run the same store code. It is written against a small
connection abstraction (`store/db`: `execute`, `query_row`, `query_map`,
`prepare` over an owned `Value`). On SQLite statements pass through to
`rusqlite` unchanged. On Postgres each statement is rewritten once by a
dialect translator (placeholders, `INSERT OR IGNORE` and upserts,
`json_extract`/`json_set`/`json_each`, `LIKE` as `ILIKE`, quoted `user` and
`group`, the store clock as `parla_now()`) and cached; full-text search is not
translated but has its own `tsvector` statements. Every Postgres write is one
transaction that first takes a transaction-scoped advisory lock for the
organisation database (the counterpart of SQLite's single writer), so `seq` is
gapless and `ts` increases; migrations run under a session lock. The black-box
suite runs on both (`PARLA_TEST_BACKEND=postgres` with `PARLA_TEST_POSTGRES_URL`);
the `Server` workflow runs it on each.
Backup and restore of a Postgres database use the database's own tools;
moving between back ends is `parla-server export` and `import` (§8.8).

## 8. Features

### 8.1 Sign-in

The server is its own OAuth authorisation server (P§5): authorisation code
with PKCE, issuer metadata per RFC 8414, the `iss` response parameter,
rotating refresh tokens bound to a device, revocation.

Behind the authorisation endpoint, the built-in `Authenticator` offers:

- email and password, hashed with Argon2id, with breach-list and length
  checks and per-account and per-address throttling;
- time-based one-time codes (RFC 6238) and recovery codes;
- passkeys (WebAuthn), as a second factor or as the only factor;
- invite links and email invites (email is optional: without SMTP
  configured, invites are links an admin shares).

An admin can require a second factor for a workspace. Development tokens
exist only when enabled in configuration (P§5.5). Other ways of proving
identity are supplied through two seams (§11): `Authenticator` judges the
form, and `RedirectSignIn` adds methods that send the browser to another site.

A `RedirectSignIn` method adds a button to the sign-in page
(`POST /signin/with/{name}`) and a callback route of its own, from a public
`RouterExt`. The server makes a one-time `state`, stores only a hash over the
method, the browser session and the state, and voids it after 10 minutes, on
use, or when the same browser starts again. The callback calls `take` with its
request and the state: another browser, a used or an expired state gets the
"expired" page and is recorded as a failed sign-in. Any web page can cause that,
so it is charged to a counter per address that only limits such callbacks, never
to the one of the other sign-ins. It then names the user (`complete`) or gives a reason (`fail`),
and the server does the rest as for a password: second factor, a new session
and `/oauth/continue`. A method can make an account without a password
(`create_account`, which the sign-up setting does not limit) and can turn off passwords and emailed codes for a user
(`password_allowed`): the person sees the answer for wrong credentials, whoever
the account belongs to. Passkeys, reset links and personal access tokens are not
affected by that. The session cookie is `SameSite=Lax`, so the other site has to
come back with a top-level `GET`, not a cross-site form post.

### 8.2 Messaging

As the protocol defines: rich-text content validated and stored as JSON
with a derived plain-text form; idempotent posting; edit and delete under
the workspace policies; threads with followers and per-thread read state;
reactions; mentions resolved by the server from mention inlines only, with
per-user mention counts pushed to the mentioned user.

### 8.3 Files

Three-step upload (P§9.2). The server sniffs the type, records the hash,
makes thumbnails for images in a sandboxed worker with size and time
limits, and never serves user content from the API origin with a type a
browser would execute (`Content-Disposition: attachment`,
`X-Content-Type-Options: nosniff`, a separate download path).

### 8.4 Search

Full-text over message text and file names, filtered by the structured
parameters of P§9.3, always intersected with the user's memberships. The
index is updated in the write transaction.

### 8.5 People and presence

Directory, profiles, status with expiry, do-not-disturb with schedule and
snooze, presence as in §5.5, user groups.

### 8.6 Calls

Owner direction (2026-11-21 and 2026-11-23): calls work from the one binary,
with no second service, no broker and no second database, and are deeply
integrated with the rest of the server. Media uses the wire format and the
client-side media crates of videocall-rs (`security-union/videocall-rs`,
<https://videocall.rs>, MIT or Apache-2.0) and none of its services. Someone
without the program can join from a browser with only a link. Owner rule
(2026-11-27): calls are not released before media is encrypted end to end
(§8.6.8).

This section is a design, not yet built. What exists today is the
signalling of P§9.5 (start, join, leave, ring, invite, decline, states,
call notes and call chat) behind the `MediaServer` seam, whose built-in is
"no media server".

#### 8.6.1 Approaches

| | Approach | Why not, or why |
|---|---|---|
| A | An external SFU the operator runs (LiveKit) | A second service to install, secure and upgrade. Stays possible through the seam; not the default. |
| B | Run videocall-rs as it ships | Needs NATS with JetStream, its own Postgres database and its own sign-in and meeting service. Two sources of truth for who is in a call. |
| C | A WebRTC SFU inside the server (a sans-IO WebRTC library) | Works in every browser and gives SRTP, but brings ICE, DTLS, a UDP port range and a much larger surface. The native client would need a full WebRTC stack. Kept as the fallback if D fails its spike. |
| D | **Chosen.** A relay inside the server that speaks the videocall-rs wire format, with the server's own tokens, permissions and events | One binary. About a thousand lines of relay. Reuses published client crates. Costs: no Firefox for browser guests (accepted by the owner, §17), no simulcast, media readable by the server until end-to-end encryption ships (§8.6.8). |

#### 8.6.2 What is reused and what is not

Reused, as pinned dependencies:

| Crate | Where | For |
|---|---|---|
| `videocall-types` (pinned exactly) | server, desktop client, guest page | The protobuf wire format: `PacketWrapper` and the media, connection, meeting, health and congestion packets |
| `web-transport-quinn` | server, desktop client | WebTransport over QUIC (quinn, rustls) |
| `neteq` | desktop client | Audio jitter buffer and loss concealment, with pure-Rust Opus |
| `videocall-codecs` | desktop client | Video jitter buffer, VP9 |
| `videocall-rate-control` | desktop client | Sender bitrate tiers from receiver feedback |
| `videocall-client` (wasm) | guest page only | Capture, encode, decode, render and transport in the browser |

Not reused: its relay binaries (`actix-api`), where NATS is the routing core
and the logic lives in actix actors and is not a library; its meeting
service (`meeting-api`) with its database, waiting room and JWT issuing; its
web interface (`dioxus-ui`), which assumes that meeting service and its
sign-in.

Upstream moves fast (the types crate is at a seventh major version). The
wire crate is pinned to one exact version, the desktop client and the guest
page are built against that same version, and the nine `.proto` files can be
vendored if a pinned version is withdrawn. Upgrades are deliberate and go
through the interoperability test of §8.6.11.

#### 8.6.3 The relay

A module of the server (`media/`), compiled in and switched on by
configuration. It is the built-in `MediaServer` and a builder part of its
own (`Part::Media`, §11): a process can start it together with the other
parts, which is the default, or alone. A deployment that wants an external
media server plugs it through the same seam and leaves the relay off.

The seam carries everything the rest of the server needs from a media
server, so the relay and an external one are interchangeable:

- `join(org, room, user, rights)` decides the transport addresses and issues
  the tickets (§8.6.5). The built-in relay answers with its own listeners.
- `remove(org, room, user)` ends a person's media sessions and
  `end(org, room)` ends a room. The server calls them from every path that
  closes an event socket (removal from the conversation, deactivation,
  ended sessions, a removed guest) and when a call ends.
- The media server reports back through one entry point of the server,
  `media_left(org, room, user)` and `media_empty(org, room)`. The relay's
  twenty second rule (§8.6.5) and an external media server's notifications
  both arrive there, so the effects on the call are the same.

Structure:

- A room is a call id. `RoomHub` maps a call to its sessions; a session is
  one media connection of one participant and owns a bounded outgoing
  queue. Rooms and sessions live in memory only. Nothing about media is
  written to the database and no media is stored.
- A `Transport` trait has two implementations: WebSocket on the existing
  listener, and WebTransport on one UDP port.
- A packet from a session goes through a filter, then to the queue of every
  other session of the room. The payload is reference counted, never copied
  per receiver.

The filter, applied to every packet from a client:

1. The server stamps `user_id` and `session_id`. What the client wrote there
   is ignored, so nobody can speak as someone else.
2. Media from a session without the right to publish is dropped (§8.6.5).
3. Packet types only the server may send (congestion, session assignment,
   meeting events) are dropped.
4. Key-exchange packets are dropped (§8.6.8).
5. Keyframe requests are limited to two a second per session, go only to
   the person they name (dropped when that is nobody in the call) and are
   written again from the target and the stream name alone.
6. Round-trip probes are answered by the server and not forwarded;
   diagnostics packets are dropped (no client reads them).
7. A packet over the size limit closes the session; an audio packet over
   8 KiB or a heartbeat over 4 KiB is dropped; a session over its byte or
   packet rate has the excess dropped.

The packet is parsed and written again with no lock held; each room has a
lock of its own, so one busy call never holds up another (security review
2026-11-28, finding 5).

Slow receivers: a full queue drops the packet for that receiver only (the
rule of §5.5). After five drops in a second the server sends congestion
feedback to the senders concerned, so their rate control steps down. The
relay never buffers without bound, never transcodes, and has no timers of
its own: a session's deadline is driven by its socket.

There is no simulcast and no layer selection: every participant uploads once
and downloads the streams of the others. That sets the limits of §8.6.9.

#### 8.6.4 Transports and certificates

- **WebSocket**, always available when the relay is on: an upgrade on the
  main listener, so it works behind any reverse proxy that passes
  WebSockets and needs no extra port. Media over TCP suffers under loss;
  it is the fallback.
- **WebTransport**, when configured: HTTP/3 on one UDP port, media on
  one-way streams and small control packets as datagrams, as upstream does.
  It needs a certificate browsers trust. The operator gives the certificate
  and key files (the same ones the reverse proxy uses, re-read on change),
  or lets the server terminate TLS itself. Without them WebTransport is off
  and the join response lists WebSocket only.
- The join response lists the transports in order of preference; the client
  tries WebTransport first and falls back within two seconds.

Pinning a self-signed certificate by hash would let a private network skip
the trusted certificate. Upstream's browser client does not support it; it
is left for later.

#### 8.6.5 Integration with the server

This is what "deeply integrated" means here. The relay has no accounts, no
rooms table and no admission logic of its own.

- **Tickets.** Joining a call (P§9.5) returns, per transport, an address and
  a media ticket: opaque, random, single use, valid for sixty seconds, bound
  to the call, the participant and one device. Tickets are issued by the
  media server through the seam; the built-in relay keeps them in memory
  and checks them itself, with no shared secret and no JWT. A ticket travels in the first message of the connection for the
  server's own clients. The browser library sends it in the address, so the
  media route never logs its query string and the ticket is spent on first
  use.
- **Rights.** The right to publish, the right to share a screen and the cap
  on video senders are decided by the server and enforced by the relay on
  every packet. Removing someone from the conversation, deactivating their
  account, ending their sessions or ending the call closes their media
  sessions at once: the paths that close their event socket also call
  `remove` or `end` on the seam (§8.6.3).
- **Presence in the call is the truth.** A participant whose last media
  session has been gone for twenty seconds has left the call: the relay
  reports it through `media_left`, with the same effects as
  `POST /calls/{id}/leave`. This removes ghost participants after
  a crash or a closed lid. A call with no member left ends.
- **Events both ways.** Joined, left, admitted and ended are announced on
  the event socket as today, and the relay injects the matching meeting
  packets so the browser library sees them. The speaking flag of the
  heartbeat packets is forwarded like any packet; the server does not
  interpret audio.
- **Call chat, notes and the call message** stay where they are (P§9.40.7).
  Guests do not see them.
- **Limits and policy** are workspace settings next to the existing call
  settings: who may start calls, who may create guest links, the largest
  call, the largest number of video senders.
- **Do not disturb, ringing and missed calls** are unchanged.

Mute stays a client matter, as upstream and as the reference product: the
relay does not enforce the `muted` flag. A moderator "mute everyone" is a
request the clients honour, not a guarantee.

#### 8.6.6 Protocol changes (to be written into the protocol document when built)

- Capability `calls` is advertised when the relay is on or an external media
  server is configured. New capabilities: `calls_relay` (the join response
  carries relay transports) and `call_guests`.
- `Join` gains `transports: [{ kind: "webtransport" | "websocket", url,
  ticket }]` and `limits: { max_bitrate_kbps, video, screen }`. The existing
  `url`, `token` and `allowed_origins` stay for an external media server and
  are absent for the relay; a native client needs no web origin.
- `GET /v1/media/{call}` is the WebSocket media route.
- `PUT /calls/{id}/state` answers `409` when turning the camera on would
  pass the cap on video senders.
- `POST /calls/{id}/reactions` with `{ emoji }`: a short-lived reaction
  shown to the participants (event `call_reaction`), rate limited, never
  stored.
- `DELETE /calls/{id}/participants/{user}`: the person who started the call
  or a conversation manager removes a participant; their media sessions
  close and they may be rung or join again.
- Guest routes, §8.6.7.

#### 8.6.7 Guests from a link

- **Routes and setting.** `POST
  /v1/workspaces/{w}/calls/{id}/guest-links` by a participant, when the
  workspace setting `call_guest_links` allows it (`off`, `admins`,
  `members`; default `members`). The result is `{ id, url, expires,
  max_uses }` with the address `<public_url>/call/<code>`. The code is 128
  random bits (base64url); only its SHA-256 is stored, so it is returned
  once. A link works while the call is active, at most 24 hours, for at
  most ten people (`max_uses`), and can be revoked. `GET
  /v1/workspaces/{w}/calls/{id}/guest-links` lists them without codes and
  `DELETE .../guest-links/{link}` revokes one. A person in the conversation
  but not in the call is `403`; an unknown or ended call is `404`.
- **Entry.** `POST /v1/call-guests/{code}` with no account and
  `{ display_name }` creates one guest and returns `{ guest_id,
  guest_secret }`. The name is 1 to 80 characters after trimming, shown
  with "(guest)" by clients; the secret is 256 random bits stored as its
  SHA-256. The guest then opens `GET /v1/call-guests/socket`, sends the
  secret as its first frame, and receives `waiting`, `admitted`
  (`transports`, `limits`, tickets for `guest:<guest_id>`), `denied`,
  `removed`, `ended` and `participants` (display names and the relay
  identity each stands for, and nothing else). The guest sends nothing
  else.
- The address serves the join page: a small page from the embedded web
  bundle with a name field and a microphone and camera check. It is built on
  the upstream browser library and talks only to this server.
- A guest is not an account. They pick a display name, then wait. Every
  participant sees `call_guest_waiting` and any member in the call admits or
  refuses (`POST /calls/{id}/guests/{g}/admit`, `/deny`), each a `204` and
  the events `call_guest_admitted` or `call_guest_left`. An admitted guest
  gets tickets like anyone else; a refused or ignored one (denied after
  two minutes) gets nothing.
- A guest sends and receives audio and video. Screen sharing by guests
  follows `call_guest_screen` (`true` by default), enforced as the relay's
  screen right on the guest's tickets and every packet. They see the names
  of the people in the call and nothing else: no messages, files, call
  chat, notes, member directory or other calls, and their secret is not a
  bearer token for any other route. There are no reactions: the relay has
  no packet for them (8.6.6).
- Any member in the call can remove a guest (`DELETE
  /v1/workspaces/{w}/calls/{id}/guests/{g}`): `call_guest_left`, and their
  socket and media close at once. Guests never keep a call alive: when the
  last member leaves, the call ends, the guests are told `ended` and
  disconnected, and their link stops working.
- The join page and the admit queue are rate limited by address and by
  link. More than 20 failed code guesses from one address in ten minutes
  locks that address out of that organisation's guest entry for ten
  minutes (keyed by organisation and address, so a shared office address is
  not shut out of other organisations; a full table never forgets a locked
  address); an unknown code is `404` after a constant-time comparison of
  hashes. A call has at most 20 usable links and 25 live (waiting or
  admitted) guests at once (`409 conflict`, `detail.limit`), and one
  organisation at most 256 of the process's 4096 guest sockets. The guest
  socket takes messages of at most 8 KiB, and after the hello a burst of
  ten frames, then one every two seconds; over either it closes.
- Browsers: current Chrome, Edge, Brave and Safari. Firefox is not supported
  by the upstream library; the page says so instead of failing.

Data: `call_guest_links` (id, call, code hash, creator, created, expires,
uses, max_uses, revoked) and `call_guests` (id, call, link, display name,
secret hash, state, admitted by, created), both removed with the call, its
conversation or its workspace, like its other rows. Capability
`call_guests`, advertised with `calls_relay`. The protocol details are
P§9.5.2.

Status (2026-11-27): built. Server side in C-3b; the join page in C-3
(now `apps/web/call`, embedded behind the `web-client` feature). Without
the page a server has no guest links (§8.6.10), so `call_guests` also needs
the page.

#### 8.6.8 Encryption and privacy

Media is encrypted in transit (TLS 1.3 on both transports). Without more,
the relay can read it, as any forwarding server without end-to-end
encryption can.

Owner rule (2026-11-27): **end-to-end encryption is required before calls
are released.** Stage C-E (§8.6.13) designs and builds it; until it ships,
the relay is a development feature and the operator documentation says the
server can read media.

Upstream's optional end-to-end scheme (an RSA key exchange, AES-CBC without
authentication) is not used: it does not protect against a relay that
modifies packets and its RSA dependency has an open timing advisory. The
relay drops its key-exchange packets and the clients ship with it off.

What C-E has to settle, in its own design document before code (written:
`docs/specs/2026-11-27-call-e2ee-design.md`, draft for owner review):

- Frame encryption with an authenticated cipher and a group key agreed
  among the participants' devices, rotated when someone joins or leaves.
  The server distributes key packages and never holds a group key.
- The relay keeps working on what it needs and nothing more: sender,
  packet type, size, keyframe requests and congestion feedback stay
  readable; media payloads do not. The filter of §8.6.3 is checked against
  that split.
- Guests from a link (§8.6.7) take part in the same scheme. The upstream
  browser library has only the scheme rejected above, so the guest page
  needs a patch to that library or a fork of it; this is the largest cost
  of the rule.
- How a participant checks who holds the key (device keys of members, a
  per-call key for a guest admitted by a member).

There is no recording and no transcription.

#### 8.6.9 Limits and budgets

Fan-out without simulcast grows with the square of the video senders, so
the defaults are conservative and enforced by the server:

| Setting | Default | Hard cap |
|---|---|---|
| People in a call | 50 | 100 |
| Video senders at once | 9 | 16 |
| Screen shares at once | 2 | 4 |
| Media sessions per person per call | 3 | 3 |
| Bitrate per sender (audio, video, screen together) | 2,500 kbit/s | 8,000 |
| Bitrate per call, all senders together | no cap | - |
| Bitrate per organisation, all calls together | no cap | - |
| Packet size | 1 MiB | 4 MiB |
| Outgoing queue per session | 64 packets | - |
| Guest links usable at once per call | 20 | 20 |
| Live guests per call (waiting or admitted) | 25 | 25 |
| Guest sockets, per organisation / process | 256 / 4096 | same |
| Guest socket message size | 8 KiB | 8 KiB |
| Guest socket frames after the hello | burst 10, 1 per 2 s | same |
| Guest key packages per guest and call | 5 a minute | same |
| Encrypted calls (groups), per organisation / process | 256 / 4096 | same |
| Key distribution bytes held, per organisation / process | 32 MiB / 256 MiB | same |
| Commit bytes kept per call (besides the last 16) | 256 KiB | same |
| Accepted commits per call | 10 a second | same |
| Commits posted per device and call | 10 a second | same |
| Bitrate per person, all their sessions together | the bitrate per sender | - |
| Bitrate per client address, all its sessions together | 10 times the bitrate per sender | - |
| Audio packet / heartbeat size | 8 KiB / 4 KiB | - |
| Tickets waiting, per organisation / in all | 2,000 / 20,000 | - |
| Joins (and starts) per person / per call | 10 / 100 a minute | - |
| WebTransport connections before their ticket, per address / in all | 8 / 256 | - |

The rows from guest links to commits posted are fixed in the binary (security review
of 2026-11-28; the owner accepted these defaults the same day): per-organisation shares keep one tenant from filling the
process's pools. A call's commit rate is spent only by a commit that wins
the epoch's compare-and-set, so another device's stale commits cannot
starve the committer; a waiting guest's key package is held for the two
minutes the guest may wait.

The rows from the bitrate per person on are fixed (security review
2026-11-28). Audio and heartbeats may overdraw a bitrate bucket by one
second's worth and no further, so they are dropped last but dropped. The
address is the one the rate limits use (an IPv6 address by its /64). A
WebTransport connection must answer a QUIC retry before the server holds
anything for it; before its ticket is spent it reads only the first one-way
stream, at most 256 bytes, with a 64 KiB connection window.

The two total caps are off by default and can be set in the configuration,
and through the limits seam per organisation. They matter because the
defaults allow a large call to move about a gigabit a second through the
relay. A call at its cap sends congestion feedback to its senders first and
drops video before audio; a new camera or screen share is refused with
`409` while the call is at its cap.

Budgets for §12, to be measured by the spike before the relay ships: memory
per session, processor time per forwarded megabit, and the added latency of
the relay at the 99th percentile. The relay must not affect message latency
budgets when a call is running: media runs on its own task set and its own
queues.

#### 8.6.10 Clients

- **Desktop client.** Native, no web view: capture, encode, send, receive,
  decode and play are client work under the client spec and its performance
  budgets. Upstream has a native sender (`videocall-cli`) but no native
  receiver, so the receive and render path is new work on `neteq` and
  `videocall-codecs`. Order: audio first (pure Rust), then video, then
  screen sharing. Native VP9 decoding upstream uses libvpx, a C dependency;
  whether to accept it or wait for a pure-Rust decoder is a client decision.
  Status: not in this tree. The desktop app cannot hold a call through the relay:
  it has no relay transport (WebSocket or WebTransport), no videocall-rs
  packet layout and no VP9 decoder, and `crates/desktop/calls` has no
  `relay` module. A call that uses the built-in relay, webinars included,
  cannot be joined from the desktop app, whose call window needs a join URL
  that the relay does not give. What exists today: the provider asks for a
  relay join and starts webinars; a member engine for the calls' encryption
  groups (`crates/providers/native/call_member`), which only the browser app
  drives; and in `crates/desktop/calls`, device audio, camera and screen
  capture and an H.264 video pipeline, none of them connected to the relay.
- **Guest page.** A WebAssembly bundle built from the upstream browser
  library by a build task and embedded in the server binary behind a cargo
  feature, so a build without the toolchain still produces a server (without
  guest links).
  Status: built. The page is the call module of the browser app
  (`apps/web/call`): `mise run web:build` builds it on `videocall-client`
  7.0.0 (the release on `videocall-types` 9.0.0) plus the three workers that
  library loads, from upstream's tag `videocall-client-v7.0.0`, and the server
  feature `web-client` embeds it. A
  server without it does not advertise `call_guests` and answers the guest
  routes with `422`. The page needs two fixed files at the site root
  (`/mic_encoder_worklet.js`, `/mic_encoder_bg.wasm`), as upstream fetches
  them there.
- **Mobile.** Upstream has bindings; out of scope here.

#### 8.6.11 Security

Added to the review list of §9: ticket lifetime and single use; the origin
check on the media WebSocket; identity stamped by the server on every
packet; publish rights and caps enforced per packet; size and rate limits
per session and per address; guest links (entropy, hashing, expiry, use
count, lockout, admission by a member only); the join page's content
security policy and its lack of access to any account cookie; closing media
on every end-of-access path; no media or ticket in logs.

The join page shares the origin of the account pages (sign-in, OAuth
consent, setup, invitations, reset, sign-up, passkeys), so a compromised
page bundle could open one of them and drive it with the account cookie
(review F-6). The recommended deployment serves `/call/*` from an origin of
its own (owner decision pending; the binary does not support it yet). Until
then the binary hardens the account pages:

- They send `Cross-Origin-Opener-Policy: noopener-allow-popups` and the
  guest page `same-origin`. The two values never match, so a page the guest
  page opens gets a browsing context group of its own and the opener's
  handle is closed (every browser with COOP; where `noopener-allow-popups`
  is unknown, as in Firefox, it falls back to `unsafe-none`, which a
  `same-origin` opener cuts as well). `same-origin` on both would keep them
  together. They also send `X-Frame-Options: DENY`, `frame-ancestors
  'none'` and `Referrer-Policy: same-origin`.
- A request check (`http/opener.rs`) refuses with `403` and a page that
  says to open it directly: a navigation into a frame or embed; a
  subresource request from another site; a same-origin navigation whose
  `Referer` is the guest page, or that has neither `Sec-Fetch-User: ?1` nor
  a same-origin `Referer` (what `window.open()` from a script of this origin
  outside a click looks like; the account pages' own links, posts,
  redirects and script navigations carry their `Referer`, Safari's too,
  though it never sends `Sec-Fetch-User`); and a post whose `Origin` is not
  the public URL's origin, or, with no or a `null` `Origin`, whose
  `Sec-Fetch-Site` is another site. The CSRF token stays required.
- Limits: browsers without Fetch Metadata pass the navigation rule; a script
  that opens the page inside the user's click sends `Sec-Fetch-User: ?1`
  (HTML gives a navigation the user activation of its source), and one that
  rewrites its address with `history.pushState` can present an account page
  as its referrer. The opener policy covers those; only a separate origin
  would cover everything, and the owner decided (2026-11-28) to keep one
  origin with this hardening.
- The guest page keeps `blob:` in `script-src` only: the upstream library
  builds its PCM audio worklet from a Blob (worklets fall under
  `script-src`), and the Safari capture polyfill does the same. Workers
  load from the site only (`worker-src 'self'`). It is cross-origin
  isolated (`Cross-Origin-Embedder-Policy: require-corp` on the page and its
  files; everything it loads is same-origin).

#### 8.6.12 Testing

- Unit tests of the filter, the hub and the congestion tracker.
- Integration tests with in-test clients over WebSocket and WebTransport:
  two and several participants, a slow receiver, a sender over its rate, a
  forged identity, a reused ticket, removal mid-call, the twenty second
  departure, guests admitted, refused and removed, a call ending under
  guests. On both storage back ends where the database is touched.
- Conformance checks for the new routes and capabilities.
- Interoperability, as a task outside the default gates: an unmodified
  upstream `videocall-cli` and the guest page hold a call through the relay.
  Run at every upgrade of the pinned crates.

#### 8.6.13 Stages

| Stage | Delivers |
|---|---|
| C-1 (spike) | Relay over WebSocket with tickets, two upstream command-line clients in a call; licences and advisories of the new dependencies through `cargo deny`; first numbers for §8.6.9 |
| C-2 | Relay complete (filter, limits, departure rule, end-of-access), WebTransport, protocol and conformance |
| C-3 | Guest links, admission, the join page bundle |
| C-4 | Desktop client audio over the relay (not in this tree, §8.6.10) |
| C-5 | Desktop client video and screen sharing over the relay (not in this tree, §8.6.10; VP9 decoding through libvpx accepted by the owner, §17) |
| C-E | End-to-end media encryption (§8.6.8): design document, desktop client, guest page. Calls are released only after C-E |

### 8.7 Retention (workspace-wide)

A workspace admin may set one retention period for messages and files
(`retention_days`). The purge job deletes what is older, emits
`message_deleted` and `file_deleted`, and the protocol obliges clients to
purge their caches (P§7.2). Deleted data leaves backups when those backups
expire (§10.2). Finer-grained rules are supplied through the
`PolicyProvider` and `MessageHook` seams (§11).

### 8.8 Import and export

- `parla-server export` writes an organisation as a documented archive
  (JSON lines plus blobs); `import` reads it. This is the backup-independent
  portability format and the SQLite-to-Postgres path.
- `parla-server import --format slack-export` reads a Slack export archive
  an admin supplies. Original timestamps are kept (P§6.3). No live session
  is ever used.

### 8.9 Administration

In the client, through the admin endpoints (P§11): workspace settings and
policies, members and roles (`owner`, `admin`, `member`, `guest`), invites,
channels. On the command line (§10.1): everything needed when nobody can
sign in.

### 8.10 Documents and concurrent edits

Documents (P§9.10) are titled rich text, attached to a conversation or
shared one by one, with a history of the last 50 revisions. People who edit
one document at once keep their changes without a CRDT on the wire: the
server is the single authority and works on blocks. Every block has a stable
id and a revision (the document revision of its last change), kept in a
column parallel to the content. Clients send batches of block operations
(insert after, update from a base revision, delete, move). One batch is one
write transaction and one document revision; operations on different blocks
always merge, two edits of one block merge with a word-level three-way merge
(`similar`, Apache-2.0) when they do not touch the same words and otherwise
answer `409` with the current block, so no change is dropped silently. The
batch applied is kept with its revision; the durable `document_ops` event
holds ids only (§6) and is built from it, falling back to `document_updated`
when the revision was pruned. A client op id makes retries idempotent. The
replacing calls (`PUT content`, block patch, restore) stay and keep ids of
unchanged blocks. Presence in a document is an ephemeral signal and may name
the block of the caret.

### 8.11 Conversations shared between organisations (proposal, not built)

Two organisations work in one conversation, each from its own workspace,
as mainstream team chat products offer on their paid plans. Nothing here is
built; it needs the owner's choice between the options below first.

What the feature is, whichever option is taken:

- An admin (or a member, by workspace setting) of the host workspace
  invites another organisation to one conversation with a single-use,
  expiring link. An admin on the other side accepts and picks who joins.
- Each side sees the conversation in its own sidebar with a mark that it
  is shared and with whom. People from the other side show their
  organisation next to their name and have a reduced profile.
- Each side keeps its own membership, notification settings, retention
  and export. Either side can disconnect; it keeps a read-only copy of
  what was said while connected.
- Direct messages across the link, files, reactions, threads, edits and
  deletes all work. Workflows, bots and email posting of one side never
  act on behalf of the other.

The hard constraint is §5.2: one organisation is one database, and the
schema carries no organisation id. Three ways to build it:

1. **Guests only (no new machinery).** The other organisation's people
   are invited as single-conversation guests of the host workspace. It
   exists today. They need a second account and see a second workspace;
   their own organisation has no copy, no retention and no admin view.
   This is what small teams do in practice, and it is not the feature.
2. **Shared conversation database (recommended).** A shared conversation
   lives in a database of its own, with its own `seq` log, attached to
   every participating organisation. The write path stays one transaction
   on one database. Each organisation's database holds a pointer row, its
   own membership and read state, and a mirror of profiles. Fan-out reads
   the shared log exactly as it reads a workspace log. Works on one
   server and for organisations on the same server only. Cost: every
   service that reads a conversation learns that a conversation can live
   in another database (search, files, retention, export, unread counts,
   jobs); retention is the stricter of the two sides.
3. **Server-to-server federation.** Each side stores its own copy and the
   servers exchange signed events. It is the only option that links two
   separate servers, and it is a different product: identity across
   servers, signing keys, backfill, conflict and abuse handling, and a
   protocol others must be able to implement. Out of scope for version 1.

Recommendation: option 2, behind a capability and a server setting that
is off by default, with option 1 documented as the answer until then.
With the built-in resolver a server holds one organisation, so option 2
only becomes usable where an `OrgResolver` serves several; the open-source
single-organisation server would advertise nothing and lose nothing.

Because the feature only has an effect with several organisations on one
server, the owner may prefer to keep the seam here (a conversation
resolved to another storage handle) and the feature itself outside this
repository. That is question 6 of §17.

**Decided by the owner (2026-11-27): the seam only.** This repository gets
the seam (a conversation resolved to another storage handle, with the
services listed under option 2 able to follow it); the feature itself is
built outside this repository. Option 1 stays the documented answer for a
self-hosted server.

## 9. Security

### 9.1 Transport

TLS 1.2 or newer, required except on loopback. The binary can obtain and
renew certificates itself (ACME) or sit behind a proxy; with a proxy,
forwarded headers are trusted only from configured addresses.

### 9.2 Credentials and tokens

- Passwords: Argon2id with parameters from current OWASP guidance, stored
  with a per-install pepper from the key provider.
- Access tokens: 256 random bits, stored as SHA-256, checked against the
  database on every request (cached for seconds), so revocation is
  immediate and open sockets are closed with `4003` (P§5.2).
- Refresh tokens rotate; reuse of a rotated token revokes the device.
- Webhook secrets and invite tokens are stored hashed.

### 9.3 Encryption at rest

Encryption at rest is on when `encryption.master_key` (32 random bytes,
base64) is configured, and off otherwise; with it off everything works as it
did and `doctor` says so. Discovery lists an `encryption-at-rest` extension
entry when it is on.

- **Keys (envelope).** The built-in `KeyProvider` keeps random data keys
  ("generations", numbered) in the organisation's database, wrapped with
  XChaCha20-Poly1305 under a key derived from the master key. Purpose keys
  (`blob`, `blob-path`, `field:*`, `password-pepper`) come from a data key
  with HKDF-SHA256, bound to the organisation id. Rotating the master key
  re-wraps the few data key rows (`parla-server admin rotate-key`, with the
  old key listed in `encryption.previous_master_keys`) and rewrites no
  content. `--new-data-key` adds a generation: new content uses it, old
  content names the generation it was sealed with. Keys are never logged or
  put in an error and are wiped from memory on drop.
- **Blobs.** Disk files are encrypted by the server in 64 KiB chunks with
  XChaCha20-Poly1305 under a per-file key (HKDF of the `blob` key and a
  random salt). The header carries the key id and chunk size; each chunk's
  associated data is the header and a last-chunk flag, so reordering,
  truncation and appending fail. Range reads decrypt only the chunks they
  touch. The content hash stays the plaintext SHA-256 (deduplication per
  organisation) but the file name is an HMAC of it under a stable key, so
  names reveal neither the hash nor equality across organisations. Files
  written before encryption was turned on stay readable under their plain
  name; `doctor` reports the mix, and `rotate-key` converts them. An
  S3-compatible store may instead do its own encryption under a key the
  `KeyProvider` names.
- **Database fields.** Secrets the server must read back (today the TOTP
  secret) are sealed with the same AEAD, with the row (`user:kind`) as
  associated data. Plaintext rows are sealed on their next read and by
  `rotate-key`, which then vacuums the file so the old plaintext does not
  linger. Webhook secrets, tokens and invite tokens are hashed, not sealed.
- **Passwords.** With a key, a password is run through HMAC-SHA256 under the
  pepper key before Argon2id, and the stored string carries a `pp1:<key id>:`
  marker. Hashes without the marker still verify and are upgraded on the next
  successful sign-in.
- **Whole-database encryption (SQLCipher)** is not part of the default build;
  see risk 6 in §15.
- On Postgres, the operator's disk or database encryption applies to the
  database, which means one key per database instance, not per
  organisation.

### 9.4 Application hardening

Strict input validation at the edge (sizes from `limits`); rich text has no
HTML; the link-preview fetcher refuses private, loopback and link-local
addresses after DNS resolution and redirects, with size and time caps
(P§15); sign-in pages send a strict content-security policy and are the
only HTML the server produces; all state-changing sign-in forms carry
anti-forgery tokens; rate limits on sign-in, token and invite endpoints are
always on.

### 9.5 Logging and privacy

- Logs and metrics never contain message content, file names, tokens or
  email addresses. They carry ids only. This is enforced by types
  (`Redacted<T>`) and a test that scans log output of the end-to-end suite.
- No telemetry. The only optional outbound calls are ACME, SMTP, link
  previews and an opt-out version check.
- A structured security log (sign-ins, failures, token and role changes,
  admin actions) is written to the normal log stream for the operator.
  Events also pass through the `EventObserver` seam (§11).

### 9.6 Supply chain

`cargo deny` (licences, advisories, bans) in `server:lint`; locked,
reproducible builds; signed release artefacts with an SBOM and build
provenance, the same pipeline as the client (C§3).

## 10. Operations

### 10.1 Command line

```text
parla-server init            create config, keys and the first owner
parla-server serve           run
parla-server migrate         apply migrations and exit
parla-server backup <dir>    consistent snapshot of database and blobs
parla-server restore <dir>
parla-server export|import   portable archive (§8.8)
parla-server admin ...       users, roles, password reset, tokens, check
parla-server doctor          configuration, connectivity and permission checks
```

### 10.2 Configuration, backup, upgrade

- One TOML file plus `PARLA_SERVER_*` environment overrides; every option
  has a safe default; `doctor` explains what is wrong.
- **Backup:** `backup` takes an online, consistent snapshot (SQLite backup
  API or `pg_dump` plus a blob manifest). Documented schedule and retention
  defaults (daily, 30 days). Restores are tested in the end-to-end suite.
- **Upgrade:** replace the binary and restart. Migrations run at start.
  Patch and minor versions are backwards compatible on disk within a major
  version; downgrade is restore-from-backup.
- **Packaging:** static binaries for Linux (x86_64, arm64) and macOS, a
  container image (distroless, non-root, read-only root filesystem), a
  systemd unit, and a minimal Helm chart for a single-organisation install.

### 10.3 Observability

Prometheus metrics (requests, latencies, sockets, queue depths, job lag,
database timings), structured JSON logs, OpenTelemetry traces when an
endpoint is configured, `/healthz` (process) and `/readyz` (database, blob
store, migrations).

### 10.4 Scaling out

Scale-out is not part of this repository. A process drains by closing its
sockets with `4010` and finishing in-flight requests; clients reconnect and
resume by `seq`. A shared bus supplied through the `Bus` seam is what would
let that resume land on another process.

## 11. Extension seams

`parla_server_ext` is a small crate of traits, with the built-in
implementations in `parla_server`. A program that wants different behaviour
depends on both crates, assembles the server with `Server::builder(config)`
(replacing what it wants, then `.build()` and `.serve(listener)`) and
everything else stays built in. To keep the `parla-server` command line too,
it calls `cli::main_with_builder(args, customise)` instead, and `serve` builds
through the same builder. `server/examples/custom.rs` is a complete small
example. The seams are generic; this repository ships one
implementation of each.

| Trait | Decides | Built-in |
|---|---|---|
| `OrgResolver<S>` | Which organisation a request belongs to, and its storage handle (`resolve(host, path) -> Option<OrgContext<S>>`). For work that is not a request it also answers `resolve_id(org_id)` (a job, a queued mail or a timer names its organisation by id; `None` when the resolver no longer serves it), `org_ids()` (the organisations to visit: timers, seeding of recurring jobs, readiness) and `public_url(org_id)` (links in mail, the issuer, the passkey relying party; `None` means `server.public_url`). The three have defaults built on `resolve(None, "/")`, so a resolver that implements only `resolve` keeps working and serves one organisation | One organisation from the data directory |
| `ConversationHome<S>` | Where a conversation's messages live: `home(org_id, conversation_id) -> Option<Arc<S>>`, `None` (the built-in answer) for the organisation's own storage, `Some(storage)` for another storage handle (a shared conversation database, §8.11 option 2). The services that read or write the conversation's messages use that handle instead. The request's workspace role, policy and hook checks stay in the organisation's own storage; the store calls on the other handle check conversation membership against its rows, so an implementation keeps the shared conversation's members there | Every conversation in its organisation's own storage |
| `Authenticator<S>` | Who a browser user is at the authorisation endpoint (`authenticate(org, form) -> SignIn`) and what `auth.methods` adds (`methods()`) | Password, with a second-factor flag |
| `RedirectSignIn<S>` | Sign-in methods that send the browser to another site (§8.1): `name`, `label` and `offered(org)` for the button and `auth.methods`, `start(org, start) -> RedirectTo`, `password_allowed(org, user)`, and `attach(server)`, which hands over the `SignInServer<S>` a callback uses (`take`, `create_account`). Names are validated at start: words of lower-case letters joined by `_`, without digits, at most 26 characters, none of a built-in method | None |
| `TokenValidator` | Whether a bearer token is valid, and for whom (`validate(org, bearer) -> Result<Principal, AuthError>`, `describe()`). `validate_with(org, bearer, context)` also gets the client's address (`None` when a trusted proxy does not name the client) and whether the server checks an open connection by itself (`recheck`) instead of someone using the token; its default asks `validate` | Database lookup |
| `PolicyProvider` | Adjusts the `policies` object of a user (`adjust(ctx, policies)`) and vetoes actions (`check(ctx, action) -> Option<reason>`) | Workspace settings and the four roles (no change) |
| `MessageHook` | `before_post`, `before_edit` (may transform; an `Err(Rejection)` is the error the author sees), `before_delete` (content still present; may veto), `after_commit` | Pass-through |
| `EventObserver` | Receives every committed event (`event(&ObservedEvent)`: ids and type only) and every security-log entry (`security(name, fields)`), inline after commit | Structured log |
| `RouterExt` | Adds HTTP routes under `/v1/ext/{name}` and an entry in discovery `extensions` (P§13); may also mount at declared fixed prefixes. The bearer token is checked before the route runs unless the extension is `public()`; handlers read the caller from `Extension<ExtRequest>`. Names and prefixes are validated at start and a prefix that collides with the core is refused | None |
| `KeyProvider` | Supplies keys by organisation, key id and purpose (`current`, `data_key`, `stable_key`) | Master key from the configuration, envelope data keys (§9.3), or none |
| `JobSchedule` | How the scheduler is woken and finds work: `notice(org, due)` when a job is enqueued or rescheduled, `next_due(class) -> Option<(org, due)>` and `waker(class)` per job class (§5.6) | The organisations the resolver serves (`org_ids()`), the earliest due job over them, in-process wake-ups. The loop for a class claims and runs a job against the organisation `next_due` names, found through `resolve_id` |
| `Storage` | Persistence | SQLite (§7). The trait lives in `parla_server`, next to its row types, and is implemented through that dependency |
| `BlobStore` | Content-addressed bytes (`put`, `get` with ranges, `delete`, `exists`) | Directory tree, optionally encrypted |
| `Bus<M>` | Fan-out transport for committed events and ephemeral signals (`publish`, `attach`); messages are rows (`Durable`), a wake-up to read rows from storage (`Wake`) or an ephemeral signal | In-process, carrying rows |
| `MediaServer` | Calls media: `enabled`, `join` today; with §8.6 also the organisation on `join`, transport addresses and tickets, `remove`, `end`, and the reports `media_left` and `media_empty` | None (no `calls` capability); the relay of §8.6 once built |
| `PresenceSource` | Who is active: told the local socket-count transition per organisation and user (none to some and back) and the setting changes, answers `is_active(org, user)`, and reports changes through a sink | In process: 30 s away debounce, the user's `auto` or `away` setting. Another implementation may keep this elsewhere |
| `JobSource<S>` | Adds scheduled work: `next_due_us`, `run`, an optional waker. Whatever a run commits is published to the bus. A due source runs once for each organisation served | None |

A custom `OrgResolver` also owns what is per organisation below the storage
handle: it opens each organisation's storage (and configures that storage's
sealer and blob store), and `TokenValidator` is told the organisation id on
every call (the built-in `Validator::per_org` looks the storage up through the
resolver by id). The built-in single-organisation resolver changes nothing:
`resolve_id` and `org_ids` answer its one organisation, `public_url` answers
the configured URL.

Rules: a seam never lets an implementation change the meaning of a protocol
field (P§13); hooks run inside the request's deadline and a failing hook
fails closed for writes (`before_*` errors stop the write; `after_commit`
cannot undo it); observers are called inline and must not block; the
built-in implementations are complete, so the server in this repository is
a whole product on its own. Seams that hand over a storage handle are
generic over its type (`S`, `dyn Storage` in the server) so `parla_server_ext`
does not depend on the storage engine.

Not yet wired to a consumer: `MediaServer` (calls, stage E5) and the
`Bus` (a custom bus receives wake-ups; there is no second implementation
here) are defined and held by the server with their
in-process built-ins. `MessageHook` runs on the message endpoints (post,
edit, delete); retention purges and scheduled sends do not call it yet.

`ConversationHome` (§8.11) is consulted only on the message paths: history
(before, after and around), one message, post, edit, delete, reactions on a
message, the thread replies list and one conversation. Not yet wired to it,
one sentence each:

- **Search** indexes only the organisation's own conversations.
- **Files** keep file rows, quotas and uploads in the organisation's own storage.
- **Retention** purges only the organisation's own conversations.
- **Export** exports only the organisation's own conversations.
- **Unread counts** read read state, mentions and counts from the organisation's own storage.
- **Jobs** (scheduled sends, reminders, housekeeping) work on the organisation's own storage.
- **The fan-out of events** publishes a write to a shared storage like any other commit, but sockets and resumes read the organisation's own log.

## 12. Performance budgets (proposal)

| Budget | Target |
|---|---|
| Idle RSS, single mode, 50 connected users | <= 64 MB |
| Per idle socket | <= 32 KB |
| Post to fan-out, p99, 1 000 connected users, SQLite | <= 25 ms |
| Bootstrap, 500 conversations, p95 | <= 150 ms |
| Cold start to serving | <= 500 ms |
| Idle CPU, no traffic | 0 wake-ups per second from the application |
| Client idle CPU with one native workspace | within C§9 |

First numbers from the spike (macOS arm64, in-memory storage, a floor and
not a promise): release binary 1.5 MB, idle RSS about 3.2 MB, six
end-to-end scenarios in under a second. Budgets become hard limits in S2,
measured as C§9 measures the client: a reference machine, a fixed fixture
and load script, three runs, a checked-in budget file, and a `server:perf`
task whose numbers go in the PR.

Relay numbers for §8.6.9 (2026-11-28, after the calls security review;
`server:perf`, perf profile, medians of three runs on a shared macOS arm64
virtual machine at load 1.3 to 3 on 12 cores; the load generator is a debug
build in the same machine, so latency is an upper bound). No targets are
set yet; they come from these numbers:

| Relay measurement | Measured |
|---|---|
| Memory per media session (50 WebSocket sessions, no traffic) | 37 KB (137 KB before the WebSocket buffer sizes were set; an idle event socket went from 137 KB to 16 KB) |
| Idle CPU, 50 sessions open, no packets | 0 ms in 5 s |
| CPU per forwarded megabit, 10 people, 10 microphones, 4 cameras (40 Mbit/s out) | 5.3 ms (21 % of one core) |
| CPU per forwarded megabit, 50 people, 50 microphones, 9 cameras (597 Mbit/s out) | 3.9 ms (2.35 cores) |
| One-way latency through the relay, p50 / p99: no load | 0.67 / 14.1 ms |
| Same, 10-person load | 0.73 / 14.6 ms |
| Same, 50-person load | 3.4 / 16.9 ms (one run 36 ms) |
| Packets lost under the 50-person load | 0 to 0.09 % |

The memory per session is the same as an idle event socket (137 KB, over
the 32 KB row above): the WebSocket buffers' defaults, not relay state.

Webinar relay numbers (P 9.5.5; 2026-11-29, `server:perf`'s
`webinar_relay_performance`, perf profile, medians of three runs on the same
virtual machine at load 5 to 12): one speaker, a microphone and a camera
(about 1 Mbit/s), to 500 attendee WebSocket sessions of one webinar. No
targets yet:

| Webinar relay measurement | Measured |
|---|---|
| Memory per attendee session (500 sessions, no traffic) | 16.1 KB |
| Idle CPU, 501 sessions open, no packets | 0 ms in 5 s |
| Packets forwarded, one speaker to 500 attendees | 37 900 a second (508 Mbit/s out, 0.97 Mbit/s in) |
| CPU under that load | 76 % of one core (1.50 ms per forwarded Mbit) |
| One-way latency at the attendees, p50 / p99 | 2.16 / 6.53 ms |
| Packets lost | 0 % |
| RSS with 500 attendees under load | 56 MB |

## 13. Client changes

- Provider `native` under `crates/providers/native/`: `protocol` (wire
  types; named with the `parla_` prefix because it is a published interface
  like the plugin API, an exception to `<codename>_*`) and `native`
  (`ChatProvider`, `ProviderFactory`). Registered in `parla` with one line.
  Display name "Parla Server".
- Sign-in flow for this provider: server address, discovery, system
  browser (P§5).
- `ChatProvider` reshape, expected by C§2. The spike found 17 points; those
  that shape the work: an opaque ordered timestamp key instead of a
  `secs.micros` string; a resync signal and a resume cursor for `reset`
  (P§10.3 cannot be built without them); sign-in as part of
  `ProviderFactory`; `NotFound` and `Conflict` errors; defaults for the
  eight methods that have none; a neutral "conversation group".
- The call surface takes its allowed origins from the provider instead of a
  fixed list (C§6.6).
- User docs: a "Parla Server" section in `site/content/docs`, in every
  locale, when the provider ships.

### Microsoft Teams

Not part of this work, but the seam must not be bent toward our own server
in a way that blocks it. Reading as of 2026-11-20, to be confirmed by recon:

- **Another provider's API with delegated sign-in** (documented): chats and
  channels are readable and writable, but it has no push to a desktop
  client. Change notifications go to a public webhook or to a message
  service in the tenant, and message subscriptions often need admin
  consent or metered APIs.
  Without server-side infrastructure this means polling, which C§9 forbids.
- **The web client's own session**, as for Slack: realtime works, same
  terms exposure as C§12a, new recon effort.

Proposal: decide in a Teams spike after the reshape lands, with its own
terms review (C§19). Teams' team -> channel layout is the "conversation
group" above.

## 14. Testing

- Unit tests per service; the shared `Storage` suite against SQLite and
  Postgres.
- End-to-end tests drive a real server through the real `native` provider
  (the spike's six scenarios are the seed).
- The protocol conformance suite (P§16) runs in `server:test`.
- Property tests for ordering: concurrent writers, then every client's
  replay equals the committed order.
- Fault tests: kill and restart during writes; slow consumers; expired
  cursors; clock steps backwards.
- Security tests: authorisation matrix (every endpoint, as non-member,
  guest, member, admin), the log-content scan (§9.5), the preview fetcher's
  address rules.
- `server:perf` for §12.

## 15. Risks

1. **Scope.** A chat server is a large product. Staging (§16) keeps the
   client's v0.1 independent of it.
2. **Protocol shaped by one client.** The Teams reading and the reshape are
   the check against baking in Slack-era assumptions.
3. **One writer per workspace** caps write throughput. Accepted; measured
   in `server:perf`; the lock is per workspace, so workspaces scale out.
4. **Two storage back ends** double the surface. The shared suite is the
   mitigation. The owner decided on 2026-11-27 to keep both. The
   `channel_json` import runs on both (plan G2). `backup` and `restore`
   stay SQLite only by decision: on PostgreSQL the database's own tools
   (`pg_dump` and `pg_restore`, physical backups, point-in-time recovery,
   a managed service's snapshots) are the backup, and `export` and
   `import` move an organisation between back ends.
5. **The project's position next to its unofficial Slack client** (C§12a)
   changes when it also publishes a server. To be covered by the legal read
   before any public release.
6. **No whole-database encryption in the default build.** The server
   encrypts blobs, sealed secrets and password hashes (§9.3) but leaves the
   SQLite file readable, so message text, names and the search index are
   protected by disk or volume encryption only. SQLCipher through rusqlite's
   `bundled-sqlcipher-vendored-openssl` feature was evaluated and left out.
   With the feature switched on, `cargo deny check` fails the licence check:
   the `sqlcipher-src` crate (reached through `libsqlite3-sys`) is licensed
   `MIT AND BSD-3-Clause AND blessing AND WTFPL` (the bundled libtomcrypt),
   and WTFPL is not on the allow list; `deny.toml` audits all features, so a
   feature that is off by default would still fail the gate. Beyond that, the
   build replaces the bundled SQLite with a C build that needs OpenSSL and a
   Perl toolchain, a key has to be applied on every connection the server and
   its command line open (writer, readers, backup, doctor, the key vault), and
   an existing plaintext database needs an export step. Disk or volume
   encryption is the supported answer until the licence question is settled
   by the owner and the work is scheduled behind a cargo feature that stays
   off by default.

## 16. Staging (proposal)

| Stage | Delivers | Gate |
|---|---|---|
| S0 (this branch) | Specs, protocol draft, spike | Owner review |
| S1 | Protocol approved; spike aligned with it (P§17); conformance suite started; `ChatProvider` reshape; `native` registered behind a dev setting with token sign-in | Client gates green; visual scenarios |
| S2 | SQLite storage, ordering and resume, OAuth sign-in with password, one-time codes and passkeys, files, threads, reactions, read state, search | `server:perf` budgets |
| S3 | Self-host release: extension seams complete, admin, backup, upgrade, packaging, docs in all locales | Legal read (licence decided: ELv2, §17); launch gate |
| S4 | Postgres storage (all areas), S3 object store (done), drain with `4010` (done); this repository is single node | Fault tests; the suite on both back ends |
| Later | Calls (stages C-1 to C-5 and C-E of §8.6.13; released only after C-E), import, Teams spike | - |

Nothing after S0 starts before the client's v0.1 (C§15, C§19). S1 touches
`domain`, a hot path, so it runs under the perf rules of C§9.

## 17. Owner decisions

The questions of the draft, answered by the owner on 2026-11-27. The
numbering is kept so references to "§17 question n" stay valid.

1. **Protocol: approach A (§4).** The server speaks its own protocol and is
   built separately from the client: `server/` depends on nothing under
   `crates/`, the protocol crate moves to a neutral folder, and the
   end-to-end tests that drive the client provider move to the client side
   (§5.1). In the client, `native` is one more provider, like Slack.
2. **Storage: SQLite and Postgres both** (§15, risk 4). SQLite stays the
   default. The `channel_json` import runs on both; backup and restore of
   a PostgreSQL database stay with its own tools (§15, risk 4).
3. **Calls (§8.6).** The built-in relay on the videocall-rs library crates,
   no broker and no second database (2026-11-23); an external media server
   stays possible through the seam.
   a. Browser guests without Firefox: accepted for now; approach C stays
      the fallback.
   b. End-to-end encryption: **required before calls are released**
      (§8.6.8, stage C-E).
   c. The default limits of §8.6.9: kept (50 people, 9 video senders, 2
      screen shares, 2,500 kbit/s per sender).
   d. Guest links: on by default for members (§8.6.7).
   e. libvpx in the desktop client for VP9 decoding: accepted (§8.6.10).
4. **Licence: Elastic License 2.0 for `server/`.** Self-hosting is allowed;
   offering the server to others as a hosted or managed service is not, so
   the owner is the only one who runs it as a service. It is source
   available, not open source, and the documentation says so. The protocol
   crate stays Apache-2.0 OR MIT, so anyone may write clients and servers;
   the client stays MPL-2.0. Contributions to `server/` are covered by the
   CLA, which lets the owner license them under ELv2 (`CLA.md`). The legal
   read (§15, risk 5) still comes before any public release and covers the
   licence and the CLA.
5. **Name: Parla Server.**
6. **Conversations shared between organisations (§8.11): the seam only in
   this repository;** the feature is built outside it.

Still open: the legal read (§15, risk 5).

## 18. Decisions made by the author in this draft

Provider codename `native`; `server/` as a separate cargo workspace; one
database per organisation with no organisation id in the schema; an
event log that stores ids and not content; a log epoch; a
per-workspace write lock for ordering; the `Bus` seam for a shared bus; opaque database-checked tokens; SQLCipher and per-file blob
encryption; the seam list in §11; the budgets in §12; the staging in §16.
