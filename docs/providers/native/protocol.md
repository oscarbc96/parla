# Parla protocol, version 1

- Status: **draft for owner review** (2026-11-20). Normative once approved.
- Design context: `docs/specs/2026-11-20-server-design.md` ("server spec").
- Types: `protocol/` (`protocol`). The spike
  implements a subset with some older shapes; §17 lists the differences.

The words MUST, SHOULD and MAY are used as in RFC 2119 and RFC 8174.

## 1. Scope and design rules

The Parla protocol is how a Parla client talks to a Parla server. It is written
so that very different deployments can implement it without the client
telling them apart:

1. **A small self-hosted server**: one binary, one organisation, on any
   host, port or path prefix, possibly on a private network with a private
   certificate authority.
2. **A larger or extended deployment**: the same server with other
   implementations of its extension seams (server spec §11), on several
   nodes, each at its own address.

Rules that follow from this:

- **R1. One protocol, no variants.** A client never branches on which
  build or deployment it is talking to. Everything optional is a **capability** (§12), a
  **policy** value (§7.2) or an **extension** (§13).
- **R2. The protocol does not know how a user proves who they are.** The
  client runs a standard OAuth flow in the system browser (§5). Passwords,
  passkeys, single sign-on and whatever else are pages behind the authorisation
  endpoint. A server can add a sign-in method without a client release, and
  the authorisation server may live on a different host from the API.
- **R3. Every URL comes from discovery.** The client is given one address and
  learns the rest (§3). Nothing assumes a domain, a port, a path prefix or
  that the API, the sign-in pages, the event socket and the file store share
  a host.
- **R4. Extending a server needs no fork of the protocol.** New behaviour
  attaches through generic seams defined here: sign-in behind OAuth,
  policies, capabilities, namespaced extensions and admin endpoints. Every
  server, extended or not, passes the same conformance suite (§16).
- **R5. Additive evolution.** Clients and servers MUST ignore unknown JSON
  fields, unknown event types, unknown capabilities and unknown extension
  names.
- **R6. No polling.** State changes reach the client over one event socket
  with a resumable log (§10). No endpoint is meant to be called on a timer.
- **R7. A complete self-hosted server needs nothing else.** No required call
  to any service run by the project: no licence server, no telemetry, no
  push relay, no central identity.

## 2. Terms

| Term | Meaning |
|---|---|
| Server | One deployment speaking this protocol at one discovery URL |
| Organisation | The tenant. Each organisation has its own discovery URL. A typical self-hosted server has exactly one |
| Workspace | A set of members and conversations inside an organisation. An organisation has one or more |
| User | A person or bot account in an organisation |
| Device | One signed-in client installation; owns a refresh token |
| Conversation | A channel, private channel, direct or group conversation |
| Message | An entry in a conversation, identified by `(conversation, ts)` |

## 3. Discovery

The user types a server address, for example `chat.example.org` or
`https://intranet.example.org/parla`. The client normalises it to an https
origin plus optional path prefix (http is accepted only for loopback
addresses) and requests:

```http
GET {address}/.well-known/parla
Accept: application/json
```

This is Parla's discovery path. With a path prefix it is not a registered
well-known URI in the sense of RFC 8615; it is simply a fixed suffix.

No authentication. The response MUST be cacheable (`Cache-Control: max-age`
of at least 300) and looks like:

```json
{
  "protocol": { "versions": [1], "preferred": 1 },
  "server": { "name": "Parla Server", "version": "0.3.0" },
  "organisation": { "id": "org_01JD...", "name": "Example Org", "icon_url": null },
  "api_url": "https://chat.example.org/api",
  "events_url": "wss://chat.example.org/api",
  "web_url": "https://chat.example.org/app/",
  "web": { "version": "0.1.2" },
  "permalink": "https://chat.example.org/m/{uuid}",
  "auth": {
    "issuer": "https://chat.example.org",
    "client_id": "parla-desktop",
    "web_client_id": "parla-web",
    "methods": ["password", "passkey"],
    "dev_tokens": false
  },
  "capabilities": ["threads", "edit", "delete", "typing", "presence", "search"],
  "limits": {
    "message_bytes": 40000,
    "file_bytes": 1073741824,
    "files_per_message": 10,
    "history_page": 200,
    "event_log": 100000,
    "idempotency_s": 604800,
    "keepalive_s": 60,
    "reactions_per_message": 50
  },
  "extensions": []
}
```

- `organisation` identifies the tenant this address serves. A deployment
  serving several gives each organisation its own address (a subdomain or a path); the
  client stores the address, never a tenant id of its own making.
- `auth.issuer` is the authorisation server. The client fetches its
  metadata from the issuer itself (RFC 8414) and takes the authorisation,
  token and revocation endpoints from there, never from this document, so a
  server cannot pair someone else's sign-in page with its own token
  endpoint (§5.1).
- `web_url` and `permalink` let the client build and recognise message
  links. `{uuid}` is the message's `uuid` (§8.2). `GET /v1/permalinks/{uuid}`
  resolves one to `{ workspace, conversation, ts, thread_root }`. Both
  fields are optional; a server with no web pages omits them. A server that
  serves the browser client (§5.1.1) sets `web_url` to its address
  (`{public_url}/app/`) and may add `web: { "version" }`, the build of that
  client (diagnostics only).
- `auth.web_client_id` names the public client a browser uses (§5.1.1). It is
  present whether or not this server serves the browser client, so a client
  hosted elsewhere can sign in; it is absent only on servers that do not
  support browser sign-in.
- `auth.methods` is informational, for the sign-in screen's wording only
  (for example "Sign in with your company account" when it contains `sso`).
  The client MUST NOT change its flow because of it. Known values:
  `password`, `email_code`, `passkey`, `sso`, `token`. A method that an
  extension of the server adds is listed under its own name. Unknown values are
  shown generically.
- `auth.dev_tokens: true` means the server accepts static bearer tokens for
  development (§5.5). Production servers MUST send `false`.
- `capabilities` here are server-wide. Bootstrap returns the effective set
  for the signed-in user and workspace (§7.2), which may be smaller.
- `server.version` is for diagnostics. The client MUST NOT infer behaviour
  from it.
- `extensions` is a list of `{ "name": "...", "version": 1, "url": "..." }`
  (§13).

If the address serves no discovery document, the sign-in screen says so and
offers nothing else. There is no fallback guess.

## 4. Versions and compatibility

- The protocol version is an integer. All HTTP paths in this document are
  under `{api_url}/v1`; the event socket is under `{events_url}/v1`.
- A breaking change makes version 2 under `/v2`. A server MAY serve several
  versions; the client picks the highest it shares with
  `protocol.versions`.
- Within a version, changes are additive only (R5). New optional behaviour is
  always announced by a new capability string.
- A client that shares no version with the server shows "this server needs a
  newer Parla" (or older) and stops.

## 5. Authentication

### 5.1 Flow

OAuth 2 authorisation code with PKCE for a public native client (RFC 6749,
RFC 7636 with `S256`, RFC 8252 loopback redirect, practice per RFC 9700).

0. The client fetches the issuer's metadata (RFC 8414). If the host of its
   `authorization_endpoint`, the page the browser opens, differs from the
   server address the user typed, the sign-in screen shows that host before the
   browser opens. The issuer's own host does not count.
1. The client listens on `http://127.0.0.1:{random port}/callback` and opens
   the system browser at the issuer's `authorization_endpoint` with `response_type=code`,
   `client_id`, `redirect_uri`, `code_challenge`, `code_challenge_method=S256`,
   `state` and `scope`.
2. The user signs in on the server's pages, by whatever method the server
   offers (R2). The protocol does not describe those pages.
3. The browser is redirected to the loopback address with `code`, `state`
   and `iss` (RFC 9207). The client MUST check that `iss` equals
   `auth.issuer` and that `state` matches, and MUST ignore any other request
   to the listener (other paths, a wrong `state`) without ending the flow.
4. The client posts to the issuer's `token_endpoint` (`grant_type=authorization_code`,
   `code`, `code_verifier`, `redirect_uri`, `client_id`, plus `device_name`
   and `device_kind`) and receives:

```json
{
  "access_token": "...", "token_type": "Bearer", "expires_in": 3600,
  "refresh_token": "...", "scope": "chat",
  "device_id": "dev_01JD...", "user_id": "u_01JD..."
}
```

The server MUST accept any loopback port for the registered client
(RFC 8252 §7.3) and MUST reject non-loopback redirect URIs for it.

#### 5.1.1 Browser client (`parla-web`)

A browser signs in with the same flow as a native client, as the public
client `auth.web_client_id` (default `parla-web`): authorisation code with
PKCE `S256`, `state`, and `iss` on the redirect, codes single-use and valid
for 60 seconds. It differs in four ways.

- **Redirects.** The redirect URI is `https` and matches exactly one of: the
  server's own `{public_url}/app/callback/` (when the server serves the
  client), or an entry of the operator's `auth.web_redirect_uris` list. No
  port is variable, no wildcard, no fragment. In development only
  (`dev_tokens: true`) the own callback may be `http`, and
  `http://127.0.0.1:{port}/app/callback/` is accepted for any port.
- **Device.** The token request's `device_kind` is `web` whatever the client
  sends, and the scope defaults to `chat`. A web grant never carries more
  than `chat`.
- **Refresh.** A web refresh token is only valid for the web client and a
  native one only for the native client, rotating as in §5.2. Its lifetime is
  the operator's `auth.web_refresh_token_ttl_seconds` (default: the native
  refresh lifetime); an organisation session lifetime still caps it.
- **Event socket.** The browser cannot set `Authorization` on a WebSocket, so
  it authenticates by a first frame (§10.1).

### 5.2 Tokens

- Tokens are opaque to the client. Servers are free to use random strings or
  signed tokens.
- The access token is sent as `Authorization: Bearer ...` on every HTTP
  request and on the WebSocket upgrade request, or, where the client cannot
  set headers (a browser), in the first frame of the event socket (§10.1).
  It is never put in a URL.
- Refresh: `grant_type=refresh_token`. Refresh tokens rotate on every use;
  reuse of an old one revokes the device (RFC 9700).
- The issuer's `revocation_endpoint` (RFC 7009) signs the device out.
- When a device, a user or a membership is revoked by any means (sign-out,
  an admin, a provisioning system), the server MUST reject its access
  tokens at once and close its open event sockets with `4003`. Access tokens
  are therefore checked against server state, or are short enough lived
  that the operator accepts the gap; the reference server checks.
- The OAuth endpoints follow RFC 6749 for their own request and error
  formats (`{"error": "invalid_grant", "error_description": ...}`); §6.4
  does not apply to them. A sign-in the server refuses for policy reasons
  (for example "use your company sign-in") is an `invalid_grant` or
  `access_denied` with a description the client shows.
- A token belongs to one user in one organisation and covers every
  workspace the user belongs to there.

### 5.3 Scopes

| Scope | Grants |
|---|---|
| `chat` | Everything a member can do in the client |
| `admin` | Admin endpoints (§11), still limited by the user's role |
| `read` | Read-only: what `chat` may read, no changes (`chat` covers it) |
| named scopes | Bot tokens and integration clients (§5.3.1) |

The desktop client requests `chat admin`; the server grants what the user's
role allows and returns the granted scope.

An administration call needs both the role and the `admin` scope, on every kind
of token. A session without the scope (a browser's is `chat`) is `403 forbidden`
with `detail.scope` `admin`, whatever the user's role. Besides §11 these are
administration: deciding invite and app requests, app clients, the list of
members' app grants and the integration log, another member's sign-ins, link
previews and link domains, conversation groups, deleting a conversation,
automatic replies, taking over a bot or a workflow, `GET /storage` and, for a
person, event subscriptions. A personal access token with the `subscriptions`
scope and no `admin` reaches only the subscriptions of bots its administrator
owns (§9.9.3). Where a member may do the same for what is theirs
(bots and their tokens, commands, shortcuts, workflow steps and link domains,
workflows and their runs, webhooks, posting addresses, invite requests,
installed apps, app requests, revoking an app grant, creating a workspace, user
groups, setting a conversation's retention), an administrator without the scope
counts as a member: lists hold only their own items, and another member's item
is answered as it is to a member who does not own it. Moderating a conversation
one is in (removing a member, a message or somebody in a call) needs the role alone, and
so do the policies of what a member may do (archiving, custom emoji, creating
bots). The consent page carries no scope, so there an administrator
counts as a member toward an app another member installed (§9.13). A member the
`invite_workspace` policy lets invite does so with any session; an administrator
needs the scope for it.

#### 5.3.1 Named scopes (capability `named_scopes`)

Bot tokens, integration clients and personal access tokens carry fine-grained
named scopes. The server stores and returns them by name; every route a token
can reach checks exactly one of them (or none, for the caller's own identity
and state), from one table in the server. A call outside the token's scopes is
`403 forbidden` with `detail.scope` naming the missing scope and the message
`This token lacks the `<scope>` scope.`; `admin` covers every scope.

| Scope | Allows |
|---|---|
| `history_read` | Messages and threads of the conversations the bot is in, and searching them |
| `channels_read` | The conversation list and conversation metadata, members, bookmarks, calls, workflows |
| `channels_manage` | Create, rename, archive, set topic, add and remove members, bookmarks, where the bot's rights allow |
| `chat_write` | Post, edit and delete its own messages, ephemeral messages, polls, scheduled sends, calls, acting on its own account and bots |
| `reactions_read`, `reactions_write` | See reactions; add and remove its own |
| `pins_read`, `pins_write` | See pins; pin and unpin |
| `users_read` | The member directory and profiles, without email addresses |
| `users_email_read` | Email addresses in profile payloads (needs `users_read` to read profiles) |
| `usergroups_read`, `usergroups_write` | See user groups; create and change them and their members |
| `files_read`, `files_write` | See and download files and documents; upload, change and delete files |
| `documents_write` | Create and change documents and snippets |
| `emoji_write` | Add and remove custom emoji |
| `profile_write` | Change the caller's own profile, status, presence, preferences and account settings |
| `reminders_write` | Reminders |
| `emoji_read` | The custom emoji list |
| `dnd_read` | Do not disturb state of members |
| `commands` | Register and remove commands and shortcuts, answer through response handles |
| `subscriptions` | Manage event subscriptions (and each event needs its read scope, §9.9.6) |
| `views_write` | Open forms and views, set the app home |
| `workflow_steps` | Register workflow steps, complete or fail runs, manage workflows |
| `lists_read`, `lists_write` | See lists and rows; change them |

**Names.** A token or a client is made with the names of this table and, where
allowed, `admin`, which also brings every `*_read` scope except
`users_email_read`. Any other name, including the sign-in scopes `chat` and
`read` of §5.3, is `400`. Each event type is subscribed with its own scope
(`file_shared` needs `files_write`, `link_shared` needs `chat_write`).

**Emails.** `email` appears in profile payloads to a token only with
`users_email_read` (a member's own session always sees what the workspace
setting `hide_member_email` allows).

**Narrowing.** `PATCH /bots/{id}` with `scopes` and `PATCH
/integrations/clients/{id}` with `{ scopes }` keep only the scopes named: every
live token of the bot (of the client's installations) loses the others at
once, a token left with none is revoked, and an installation keeps what is
left. Naming a scope the bot or client does not hold is `400`; adding scopes
takes the install approval (a new token by an owner, or a new install). A
subscription whose bot no longer holds the read scope of an event stops
receiving it. A token that lives on with fewer scopes has its open event
sockets closed with `4010` (it reconnects, and the socket route checks
`history_read` again); a revoked token's close with `4003`.

**Minting.** A token (a personal token with `chat_write`, or a bot's) never
mints a bot token with a scope it does not hold itself: `403` with
`detail.scope` naming the first one missing (`admin` covers every scope but is
never given to a bot token). A person's session mints any scope.

**What a token's event socket hears.** The socket route needs `history_read`;
a personal or bot token is then sent, live and when it resumes, only the
durable events its scopes cover: messages, threads, read markers, saved,
scheduled and reminder events, activity and templates need `history_read`;
`reaction_changed` `reactions_read`; conversations, groups, bookmarks, calls,
commands and workflows `channels_read`; `member_updated` `users_read`;
`dnd_changed` `dnd_read`; `emoji_changed` `emoji_read`; `user_groups_changed`
`usergroups_read`; `pins_changed` `pins_read`; file and document events
`files_read`; list events `lists_read`. The member's own state (drafts, stars,
sections, sidebar and notification settings, preferences, call rings, invite
requests) reaches every token. Ephemeral frames (typing, presence, call state)
are not filtered.

App user tokens (`parla_ut_`, §9.13a) have their own scope set.
Installing one app in several workspaces of the organisation is not done for
now.

### 5.4 Session

`GET /v1/session` returns who the token is and where it can go. It is the
first call after sign-in and after every start.

```json
{
  "user": { "id": "u_01JD...", "handle": "ada", "display_name": "Ada" },
  "device_id": "dev_01JD...",
  "scope": "chat admin",
  "workspaces": [
    { "id": "w_01JD...", "name": "Engineering", "icon_url": null, "role": "member" }
  ]
}
```

The client creates one workspace entry per element. `GET /v1/devices` lists
the user's devices as `{ id, name, kind, created, last_seen, current }`; `DELETE /v1/devices/{id}` signs one out.

### 5.5 Other credentials

- **Personal access tokens** are created by a user in settings, carry a
  scope and an optional expiry, and are used as bearer tokens. They cannot
  open the OAuth endpoints. Scope is `read` or `chat`; `admin` only if the
  creator is an admin and the `allow_admin_tokens` policy permits it.
- **Development tokens** (`dev_tokens: true`): static bearer tokens
  configured on the server, for tests and local work. The client offers a
  "paste a token" field only when discovery says so.
- **Incoming webhooks** post a message to one conversation:
  `POST {webhook_url}` with `text` or `content`. The message has
  `kind: "webhook"`, the webhook's own name and icon, and never a user as
  author. `broadcast` mentions are dropped unless the webhook was created
  with permission to use them. The URL is a secret; servers SHOULD also
  accept the secret in a header so it stays out of proxy logs, and MUST let
  an admin rotate it.

#### 5.5.1 Personal access tokens

- **Scopes.** A personal access token carries one or more named scopes
  (§5.3.1) and may carry `admin` (the administration calls of §11, and
  everything else; it brings every `*_read` scope except
  `users_email_read`). An unknown name is `400`. A call outside the token's scopes is
  `403 forbidden` with `detail.scope` naming the scope it needed.
- **Calls.** `POST /v1/me/tokens` takes `{ name, scopes, expires_in_s? }`
  (name 1 to 100 characters, a lifetime of 60 s to 366 days) and returns
  `201` with `{ id, name, prefix, scopes, created, expires, last_used,
  token }`. `token` (`parla_pat_` and 43 random characters) is shown once and
  stored only as a hash; `prefix` is its first 13 characters, which is not
  secret. `GET /v1/me/tokens` lists `{ items }` without the secret;
  `DELETE /v1/me/tokens/{id}` revokes (`204`; another user's token is
  `404`) and closes the token's open sockets with `4003`. A token cannot
  create or revoke tokens. At most 50 live tokens per user (`409`). While the
  organisation sets `session_lifetime_hours` (§11), a token needs an
  `expires_in_s` no longer than that lifetime (`400` otherwise) and the
  caller's password in `password` (or, for an account without a password, a
  second-factor `code`; `403` when wrong). An account with neither (it signs in
  with a passkey or an emailed code) proves itself by a sign-in, by any method,
  or a password confirmation within the last ten minutes, else `403`, so
  a session near its end cannot leave a token that outlives the cap. Bot and
  integration tokens are made by admins on their own routes and are not
  affected.
- **Admin tokens.** `admin` needs a session with the `admin` scope and a creator who is
  an owner or admin of some workspace (`403`, `detail.scope` `admin`) and the organisation setting
  `allow_admin_tokens`, off by default (`403`, `detail.policy`
  `allow_admin_tokens`). `GET`/`PATCH /v1/admin/org` (organisation owners,
  scope `admin`) read and change `{ allow_admin_tokens, members_create_workspaces, email_code_sign_in }`. A token is only as strong as its user: an
  admin token of a demoted admin stops working for admin calls.
- **Expiry and revocation** answer `401 token_expired` and `401
  token_revoked`, also when the owner is deactivated. `last_used` is
  recorded at most once an hour, so it is accurate to the hour.

#### 5.5.1a Passkeys
Servers that offer `passkey` in `auth.methods` (a secure context only)
support WebAuthn credentials of the signed-in user. All binary fields are
base64url without padding. Not available to personal access tokens.

- `POST /v1/me/passkeys/options` returns `{ challenge, public_key }`, the
  options for `navigator.credentials.create` (`public_key.challenge` equals
  `challenge`). The challenge is single use, lives about two minutes and is
  bound to the calling token's device.
- `POST /v1/me/passkeys` takes `{ id, client_data_json,
  attestation_object, name? }` and answers `201` with `{ id, name, created,
  last_used, user_verified }`. Only `none` attestation and ES256 are accepted;
  the server checks challenge, origin and relying party id and requires user
  verification. `401` for a failed ceremony, `409` when the credential id is
  already registered, `413` `too_large` past 20 passkeys per user.
- `GET /v1/me/passkeys` lists `{ items }`; `PATCH /v1/me/passkeys/{id}` with
  `{ name }` renames; `DELETE /v1/me/passkeys/{id}` removes (`204`, `404`
  for another user's, `409` when it is the last way to sign in).
- `POST /v1/me/passkeys/link` returns `{ url, expires_in_s }`: a single-use
  link (valid 2 minutes) to a browser page that manages passkeys.
- Registering a passkey (`POST /v1/me/passkeys/options`, `POST
  /v1/me/passkeys`) and minting the link need a recent sign-in: the device
  signed in, or `POST /v1/me/reauth` with `{ password }` succeeded, within the
  last 10 minutes; otherwise `403 forbidden`. `reauth` answers `204`, `403`
  for a wrong password (it counts as a failed attempt), and is refused for
  personal access tokens. When the server can send mail, the owner is mailed
  whenever a passkey is added. When the table of pending ceremonies is full of
  live ones, new options are `503 unavailable` (no pending ceremony is evicted).
- Sign-in with a passkey happens in the server's browser pages, not in the
  API (`POST /webauthn/options`, `POST /webauthn/assert`); a passkey assertion
  with user verification is a complete sign-in and satisfies a second factor.
  An account that has any second factor, a confirmed authenticator or a
  passkey, is asked for a second step after its password or an emailed code
  (the authenticator or recovery code, or a passkey); a password alone never
  gives a session to such an account.

#### 5.5.2 Webhook administration

- `POST /v1/workspaces/{w}/webhooks` takes `{ conversation, name,
  avatar_file?, can_broadcast? }` and returns `201` with `{ id,
  conversation, name, avatar_url, can_broadcast, created_by, created,
  last_used, url }`. `url` (`{api_url}/v1/hooks/{id}/{secret}`) is shown once,
  at creation and at rotation. `GET` lists `{ items }` without it (an admin
  with the `admin` scope sees every webhook of the workspace, anyone else their
  own); `PATCH
  .../{id}` renames; `DELETE .../{id}` revokes (`204`); `POST
  .../{id}/rotate` issues a new secret and the old URL stops at once.
- Creating needs `policies.can.create_webhooks` (admins by default;
  `403`, `detail.policy` `create_webhooks`) and a conversation the creator
  can see (`404` otherwise; a channel, not a direct or group conversation,
  `400`; an archived one, `409`). Only an admin may set `can_broadcast`.
  `avatar_file` is one of the creator's uploaded files.
- **Posting.** `POST {api_url}/v1/hooks/{id}/{secret}`, or `POST
  {api_url}/v1/hooks/{id}` with the secret in `Authorization: Bearer` or
  `X-Parla-Webhook-Secret`, with `{ text }` or `{ content }` (rich text). No
  user token is involved. An unknown, wrong or revoked secret is `404
  not_found` (the cases are not told apart); a body over the server's cap
  (64 KiB by default) is `413 too_large`; an archived conversation is `409
  conflict`; a webhook over its own rate limit is `429` (§6.7). The result
  is `201` with `{ conversation, ts, uuid }`. Without `can_broadcast` a
  `broadcast` inline is posted as plain `@channel` text and mentions
  nobody. A webhook posts as its creator: a channel whose posting rule is
  `admins`, `managers` or `list` refuses it (`403`, `detail.policy` `post`)
  unless its creator may post there. The body may also carry `thread_root`
  (the `ts` of a message of the same conversation; a reply's `ts` names its
  thread's root; an unknown one is `404` and nothing is posted), which makes
  the post a reply in that thread, and the name and icon of this one post
  (`display_name`, `icon_emoji`, §9.9.8). Both need `app_message_blocks`.
  A webhook post is an app's: it may also carry `metadata { event_type,
  payload }` with the rules, storage and visibility of §9.9.8 (8 KiB, `400`
  otherwise), and a post with metadata raises `message_metadata_posted`.

### 5.6 Failure

`401` with error code `token_expired` means refresh and retry once.
`401` with `token_revoked` or a failed refresh means the session is over:
the client drops the tokens and shows sign-in for that server.

### 5.7 Issuer rules

Where RFC 6749, RFC 7636, RFC 8252, RFC 9207 and RFC 9700 leave a choice,
the issuer behaves as follows. A server MAY be stricter, never looser.

- **Metadata** (RFC 8414). With an issuer that has a path (`https://h/parla`)
  the metadata is at `https://h/.well-known/oauth-authorization-server/parla`
  (the well-known segment goes between host and path); a server MAY also
  answer at `{issuer}/.well-known/oauth-authorization-server`. It names
  `authorization_endpoint`, `token_endpoint`, `revocation_endpoint`,
  `response_types_supported: ["code"]`,
  `grant_types_supported: ["authorization_code", "refresh_token"]`,
  `code_challenge_methods_supported: ["S256"]`,
  `token_endpoint_auth_methods_supported: ["none"]` and
  `authorization_response_iss_parameter_supported: true`.
- **Redirect URIs.** For the desktop client: `http://127.0.0.1:{port}/{path}`
  with any port and any path (no userinfo, no fragment), or a private-use
  URI the server has registered, compared exactly. `localhost`, other
  hosts, `https` and everything else is refused. When the client or the
  redirect URI is unacceptable the server shows an error page and never
  redirects (RFC 6749 4.1.2.1). Every other error (missing `state`,
  missing or non-`S256` challenge, unknown scope, a `response_type` other
  than `code`) is a redirect to the (valid) redirect URI with `error`,
  `error_description`, `state` when present, and `iss`.
- **Codes** are single use, valid for 60 seconds, bound to the client, the
  redirect URI and the challenge, and are spent by the first redemption
  attempt even when it fails. A second redemption revokes the device the
  first one created and closes its sockets.
- **Token endpoint.** The request body is
  `application/x-www-form-urlencoded`. Responses carry
  `Cache-Control: no-store` and `Pragma: no-cache`. `device_name` and
  `device_kind` are optional hints, stored for the device list. The granted
  `scope` is the requested one reduced to what the user's role allows.
  Failures are `invalid_request`, `invalid_client` (unknown `client_id`),
  `invalid_grant` (bad, spent, expired or mismatched code or refresh token,
  wrong verifier) and `unsupported_grant_type`. Too many failures from one
  address answer `429 rate_limited` with `Retry-After`.
  A request that a browser sends from another site is `403 invalid_request`,
  here and on the revocation endpoint. Clients that send neither
  `Sec-Fetch-Site` nor `Origin` are not affected.
- **Tokens.** Access tokens are opaque and live one hour; refresh tokens
  are opaque and rotate on every use. Presenting a refresh token that was
  already rotated revokes the device (the whole family) and closes its
  sockets. A successful refresh invalidates the previous access token.
- **Revocation** (RFC 7009) answers `200` for any token, known or not, and
  revokes the device the token belongs to, whichever token type it was.
- **Browser session.** The server's sign-in pages keep their own cookie
  (`HttpOnly`, `SameSite=Lax`, `Secure` except for a loopback `http` origin,
  scoped to the issuer's path). It is not an API credential and is replaced
  when the signed-in user changes. Every form post carries an anti-forgery
  token tied to that session. Pages send `Content-Security-Policy` with
  `default-src 'none'` and `frame-ancestors 'none'`, `Referrer-Policy:
  no-referrer`, and contain no script and no third-party asset.
- **Throttling.** Failed sign-ins are slowed per account and per address
  with exponential backoff, answering `429` and `Retry-After`. An unknown
  account is indistinguishable from a wrong password in body, status and
  timing. An attempt that succeeds does not count against its address and
  does not clear the failures counted there.
- **Sockets.** Revoking a device closes its sockets with `4003`. A socket
  opened with an access token closes with `4001` when that token expires,
  without the client having to send anything. The server also checks each open
  socket's access again, normally within 60 seconds, and closes it with `4003` when the
  session, the account or the membership has ended, so a revocation made
  elsewhere ends the socket too; while the check cannot be answered (a storage
  failure) the socket stays open and the server asks again soon. A socket whose
  access ended can so stay open for as long as an outage of the server's
  database lasts, at most until its token expires, and closes within about 20
  seconds after it. A server with a slow token validator of its own can take
  longer than the 60 seconds. A socket that waits for a check gets no events meanwhile,
  for 5 seconds at most. Call media is checked the same way
  (§9.5.1). This check does not count as use of the session. When
  the server forces a close
  (such as `4003`), the frames already queued for that socket when the close
  is requested are sent first, best effort within the write timeout; frames
  queued later are not, because the server stops queueing for the socket as
  soon as the close is requested. This does not apply to `4008`, which cuts a
  slow consumer at once, nor to `4001` on token expiry, nor to the closes for
  an expired guest or a rate limit: those close without a flush.

### 5.8 Sessions and account security

All of these need a bearer token; `read`-only tokens cannot change anything.

| Call | Notes |
|---|---|
| `GET /v1/me/sessions` | `{ "items": [{ id, name, kind, created, last_used, current }] }`; `last_used` is rounded down to five minutes. `GET /v1/devices` is the same list with `last_seen` (§5.4) |
| `DELETE /v1/me/sessions/{id}` | Signs one session out (`204`) and ends the user's browser sign-ins; another user's session is `404`. Needs a write scope. `DELETE /v1/devices/{id}` is the same call |
| `DELETE /v1/me/sessions[?keep_current=true]` | Signs the user out everywhere (`204`): every session, browser sign-in and personal access token ends, and their sockets close with `4003`. Needs a write scope |
| `POST /v1/me/password` | `{ current_password, new_password }` (`204`); the minimum is 10 characters, very common passwords are refused (`400`, `detail.field`), a wrong current password is `403`, and every other session, browser sign-in and personal access token is signed out (their sockets close with `4003`) |
| `POST /v1/me/email` | `{ email, password?, code? }` asks to change the caller's own address (`204`, §9.60.7) |
| `GET /v1/me/totp` | `{ enabled, recovery_codes_left }` |
| `POST /v1/me/totp` | `{ password }` starts enrolment: `{ secret, otpauth_uri }` (RFC 6238: SHA-1, six digits, 30 s) |
| `POST /v1/me/totp/confirm` | `{ code }` turns it on and returns `{ recovery_codes }` (ten, shown once). A code is accepted within one step either side and a step is accepted once |
| `DELETE /v1/me/totp` | `{ password, code }` (a code or a recovery code) turns it off |

Invites belong to the administration calls of §11, under a workspace:
`POST /v1/workspaces/{w}/admin/invites` takes `{ role?: member | admin |
guest, email?, expires_in_s?, max_uses?, conversations?: [ids],
guest_kind?: multi | single, message?, guest_expires? }` and returns `201` with the
invite and, once, its `url` (`{issuer}/invite/{token}`) and `emailed`;
`GET` lists live invites (`{ items }`, no urls); `DELETE .../{id}` revokes
one (`204`). They need scope `admin` and the role `owner` or `admin`. An
invite with an address is single use by default and fixes the account's
address; a link without one allows 100 uses. Expired, revoked and used-up
invites answer `410` on their page.

**Resending an invite (`invite_resend`).** `POST /v1/admin/invites/{id}/resend`
(no body; the same rights as creating that invite) replaces the invite's
token with a new single-use one, starts its expiry again and returns `200`
with the invite as at creation: `{ id, workspace, email, role, expires,
max_uses, uses, created, conversations, guest_kind, url, emailed }` (the new
`url` is shown once; an invite with an address is mailed again when the
server sends mail; the invite keeps the lifetime it was made with, measured once
and kept (repeated resends never lengthen it), and a member
the `invite_workspace` policy lets invite resends only their own invites, `403`
otherwise). The old link stops working at once. `409 conflict` for a
revoked invite, one that is used up or one that has expired (an expired invite
is never revived, not even by an admin), `404` for an unknown id, `403` for a
caller who may not invite with that role, and `429 rate_limited` (with
`Retry-After`) when the invite was resent less than 60 seconds ago.

**Invites that name conversations, and guest kinds.** `conversations` is a
list of at most 20 channel or private-channel ids (`400` beyond that or for a
direct conversation; repeated ids are merged). The inviter must be allowed
to add people to each: a member of it (an admin may also name a public channel
they are not in; a private channel the inviter cannot see is `404`), the
`invite` permission (§11) for a private channel (`403` with `detail.policy`),
and not archived (`409`). Accepting adds the new member to those
conversations, on top of the default channels; for a **guest** invite that
names conversations the guest joins only those and not the defaults. A guest
has a `guest_kind`: `multi` (the default: any conversation a member adds the
guest to) or `single` (exactly one conversation; the invite must name exactly
one, `400` otherwise, and `guest_kind` is `400` on any other role). A
single-conversation guest is refused (`403`) on every path that would add them
to another conversation (adding members, creating a conversation with them, a
direct conversation) until an admin converts them with `PATCH
/admin/members/{u} { guest_kind: "multi" }`; converting a guest to `single`
needs them to be in at most one conversation (`409` otherwise) and keeps that
one. A role change resets the kind to `multi`. `guest_expires` works as for
every guest. Invites list `conversations` and, for guests, `guest_kind`;
`GET /admin/members` shows `guest_kind` for guests. An invite carries the same
limits when a signed-in person accepts it (`POST /v1/invites/accept`) as when
a new account does: the guest kind, the named conversations and no default
channels for a guest of named conversations. Each named conversation is
checked again at acceptance against what the creator may do then (still a
member of a private channel and holding the `invite` policy, the channel not
archived or made direct); one that fails is skipped, and a `single` invite
with none left is `410`.

**Deactivating your own account.** `POST /v1/me/deactivate` with `{ password,
code? }` (the password again, and a code or recovery code when the account has
an authenticator; a wrong value is `403`; a personal access token is `403`)
deactivates the caller (`204`) with the effects of §9.1: sessions, browser
sign-ins and tokens end and sockets close with `4003`. It is `409` for a
workspace's last or primary owner and for the last organisation owner:
transfer ownership first. An admin can reactivate the account.

A server with no users offers first-owner setup at `{issuer}/setup`: a
one-time setup token (printed in the server's log, or configured) opens a
form that creates the first workspace and its owner, once. Open sign-up
(`{issuer}/signup`) exists only when the organisation enables it, may be
limited to email domains, and verifies the address with an emailed code
when the server can send email. **Email-code sign-in** (`{issuer}/signin/code`,
method `email_code` in `auth.methods`) exists only when the server can send
email and the organisation setting `email_code_sign_in` is `true` (default `false`; set by organisation owners with `PATCH /v1/admin/org`, not per workspace) and the built-in sign-in is in use (password sign-in is on and no other authenticator replaces it): the page asks for an address, emails a six digit code that lives 10
minutes and works once, and signs in whoever enters it. The code is stored
only as a hash; at most five wrong entries are allowed per code, and requests
are throttled per address and per client like sign-up codes. The page
answers the same for an address that has no account (no email is sent), so it
does not reveal who has one. An account with a second factor (§5.8) still has
to pass it. `auth.methods` lists `email_code` only when the method is
available; the server may add other values for methods an extension provides. Password reset by emailed link
(`{issuer}/reset`) exists only when the server can send email; a reset
signs the user out everywhere, personal access tokens included.

An extension of the server can add **sign-in methods that redirect the browser**.
The sign-in page then has a button for each (`{issuer}/signin/with/{name}`) that
leads to another site and back. The client needs nothing for this: the browser
ends at the client's redirect address with a code, as after a password. The
sign-in belongs to the browser that started it, works once and ends after 10
minutes, and an account with a second factor still has to pass it. Such a method
can turn off passwords and emailed codes for some accounts; the page answers as
for wrong credentials, so it does not reveal which.

## 6. Conventions

### 6.1 Requests and responses

JSON, UTF-8. Requests with a body send `Content-Type: application/json`.
Field names are `snake_case`. In responses, absent and `null` mean the
same. In `PATCH` bodies, an absent field is left unchanged and `null` clears
it. All integers on the wire fit in 53 bits, so any JSON parser reads them
exactly. Servers
SHOULD support HTTP/2 and gzip or zstd response compression.

### 6.2 Identifiers

Ids are opaque strings of at most 64 ASCII characters from
`[A-Za-z0-9_-]`, unique within an organisation. Clients MUST NOT parse them.
(The reference server uses a type prefix and a UUIDv7.)

### 6.3 Time and message identity

- `ts` is an integer: **microseconds since the Unix epoch**, assigned by the
  server when the message is committed.
- Within one conversation `ts` is unique, and for messages posted through
  this protocol it is strictly increasing in commit order: the server
  assigns `ts = max(now, last_ts + 1)` while holding the workspace's write
  lock (§10.2). `(conversation_id, ts)` is the identity of a message and the
  only way to address one. A thread is addressed by the `ts` of its root.
- Microseconds are used so that imported history keeps its original
  timestamps and so the value maps without loss onto the client's ordered
  timestamp key. Import writes old `ts` values directly, before the
  conversation is live or strictly older than its first live message, and
  nudges a colliding `ts` forward by one microsecond.
- Every other time (`created`, `edited`, `expires`) is also integer
  microseconds.

### 6.4a Languages of the server's pages and mail (`server_languages`)

The pages the server renders itself (sign-in, second step, invite, password
reset, sign-up, enrolment, passkeys, the consent pages, the unsubscribe page)
and every email it sends come in English (`en`), Spanish (`es`) and Catalan
(`ca`), from one small catalog in the server, not the client's.

- **Pages.** The language of a request is the best match of `Accept-Language`
  (q-values honoured, `q=0` and unknown tags skipped, region ignored: `es-MX`
  is `es`; at most 512 bytes and 24 entries are read, anything else is
  ignored), else the organisation default language, else English. The page has
  `<html lang>` and a `Content-Language` header; HTML escaping is unchanged.
- **Default language.** `default_language` (`en`, `es`, `ca` or `null`) is an
  organisation setting in `GET`/`PATCH /v1/admin/org`, changed by organisation
  owners (`400` for another value). It is also carried by export and import.
- **Mail.** An email uses the recipient's own `language` when the server knows
  it, else the default, else English; the language of the request that
  triggered the mail does not matter (a password reset asked for in Catalan by
  someone whose language is Spanish is sent in Spanish).
- **Member language.** `PATCH /v1/me/profile` takes `language` (`en`, `es`,
  `ca` or `null` to clear; `400` otherwise) and the member's own profile
  (`GET /members/{self}/profile`) returns it; other people never see it. A
  web sign-in that completes with an `Accept-Language` the server has sets it
  when the member has none; it is never overwritten that way. Imported
  accounts keep their `locale`, which is the same field.
- A decision where the mainstream chat product could go either way: the
  language of the member beats the language of the browser for mail, and the
  organisation default beats the browser's language only when the browser asks
  for nothing the server has.

### 6.4 Errors

Any non-2xx response has this body:

```json
{ "error": { "code": "not_member", "message": "You are not in this conversation.", "detail": {} } }
```

`code` is stable and machine-readable; `message` is for people, in the
language of `Accept-Language` when the server has it. Core codes:

| HTTP | Code | Meaning |
|---|---|---|
| 400 | `invalid_request` | Malformed or failed validation; `detail.field` names it |
| 401 | `token_expired`, `token_revoked`, `unauthenticated` | §5.6 |
| 403 | `forbidden` | Role or policy forbids it; `detail.policy` MAY name the policy |
| 403 | `not_member` | Not in the conversation or workspace |
| 404 | `not_found` | Also returned instead of 403 when existence is itself private |
| 409 | `conflict` | State changed underneath (for example already archived, name taken) |
| 409 | `idempotency_mismatch` | The key was already used with a different body |
| 410 | `gone` | The resource was deleted or expired by retention |
| 413 | `too_large` | Over a value in `limits` |
| 422 | `unsupported` | The server lacks the capability for this call |
| 429 | `rate_limited` | With `Retry-After` in seconds |
| 5xx | `server_error`, `unavailable` | Retry with backoff |

Extensions use their own codes prefixed with their name (§13).

### 6.5 Idempotency

Every request that creates something takes a client-generated
`idempotency_key` (a UUID). Repeating a request with the same key by the
same user within `limits.idempotency_s` MUST return the original result and
MUST NOT create a second resource or a second event; the same key with a
different body is `409 idempotency_mismatch`. For messages the field is
called `client_msg_id` and is echoed in the message so the client can match
its pending copy. A client whose outbox holds a message for longer than the
window MUST first look for its `client_msg_id` in recent history before
sending again.

### 6.6 Pagination

List endpoints take `limit` and an opaque `cursor`, and return
`{ "items": [...], "next_cursor": "..." | null }`. Message history is the
exception: it pages by `ts` (§8.1) because the client fills gaps by time.

### 6.7 Rate limits

Servers MAY limit by token. A limited request gets `429 rate_limited` and
`Retry-After`. Servers MAY also send the `RateLimit` and `RateLimit-Policy`
header fields of the current IETF draft; clients only rely on `Retry-After`. Limits are the operator's choice; a self-hosted server
MAY have none.

**Classes and tiers.** The reference server charges every request to a token
bucket per credential and per address, in one of six classes: `read` (other
`GET`s), `write` (other calls), `upload` (everything under `/files` that
changes anything), `search`, `auth` (the sign-in and OAuth endpoints, which
answer in the RFC 6749 format: `{ "error": "rate_limited",
"error_description" }`) and `webhook` (posts to an incoming webhook, limited
per webhook). The limit of an address is a multiple of the limit of a token
because many people can share one address. Each class has a burst size and a
refill rate in the server's configuration, which has defaults generous
enough for ordinary use. A bucket refills continuously, worked out from the
clock when the next request arrives; the server keeps a bounded number of
buckets and forgets idle ones first.

A limited request is `429 rate_limited` with `Retry-After` (whole seconds,
at least 1) and `detail { retry_after_s, class }`. The client waits that long
before retrying the same request.

Frames a client sends on the event socket are limited per socket. A socket
over its limit is closed with the WebSocket code `1008` (policy violation),
not `4008`; reconnecting with `after` loses nothing.

## 7. Workspace

All paths below are under `{api_url}/v1/workspaces/{workspace_id}` unless
they start with `/v1`.

### 7.1 Objects

```json
// Conversation
{
  "id": "c_01JD...", "kind": "channel",
  "name": "general", "topic": "", "purpose": "",
  "is_member": true, "is_archived": false, "is_open": true, "is_muted": false,
  "peer": null, "member_ids": [], "member_count": 42,
  "notify_level": "default",
  "policies": null,
  "group_id": null,
  "created": 1763640000000000,
  "last_read": 1763640100000000, "latest": 1763640200000000,
  "unread": true, "mentions": 1
}
```

`kind` is `channel`, `private`, `direct` or `group`. `peer` is the other
user of a `direct`. `member_ids` is filled for `group` only. `group_id`
places the conversation in a conversation group (a folder or team, §8.6);
`null` means top level. `policies`, when present, overrides keys of the
workspace's policies (§7.2) for this conversation only, for example a
different `retention_days` or `can.upload` (a key present in the override's
`can`, true or false, replaces the workspace value; an absent key inherits); the client applies the same
rules with the overridden values. `notify_level` is `default`, `all`, `mentions` or
`none`. The last four fields are the signed-in user's read state: `latest`
is the newest top-level or broadcast message, `unread` is
`latest > last_read`, and thread replies that were not broadcast move
neither (they count in the thread's own unread state, §8.4). `mentions` is
the number of messages since `last_read` that mention the user (§8.7),
thread replies included, and is tracked whatever the user's mute and
`notify_level` settings are: those only tell the client what to show.
`is_general` (omitted when false) marks the workspace-wide default channel,
the only place an `everyone` mention works (§8.7).

Directory data (members, their status and do-not-disturb) belongs to the
organisation; conversations, including direct ones, belong to one
workspace. An organisation-level change is written to the event log of
every workspace the affected user is in.

```json
// Member
{
  "id": "u_01JD...", "handle": "ada", "display_name": "Ada", "real_name": "Ada Lovelace",
  "avatar_url": null, "is_bot": false, "deleted": false, "role": "member",
  "status": { "emoji": ":palm_tree:", "text": "Away", "expires": null },
  "tz": "Europe/Madrid", "in_call": false
}
```

`role` is `owner`, `admin`, `member` or `guest`, or a custom role name; the
client treats unknown roles as `member` for display and relies on policies
and server errors for permissions.

**Roles.** Every workspace has exactly one *primary owner*, who may be
transferred (§11), any number of other owners, admins, members and guests.
There is one kind of guest. Owners and admins are administrators
(`can.manage_workspace`); only owners promote and demote admins, only the
primary owner makes or removes owners, admins manage members and guests,
nobody can demote, deactivate or remove the primary owner, and the last owner
cannot leave. A guest sees only the conversations they were added to and may
have an expiry date (§11).

**Workspaces are separate.** A workspace a person is not in does not exist
for them: every call under it answers `404 not_found`, not `403`. An id from
one workspace never resolves in another, and events never cross.

### 7.2 Bootstrap

`GET /bootstrap` returns everything needed to paint the workspace:

```json
{
  "self": "u_01JD...",
  "workspace": { "id": "w_01JD...", "name": "Engineering", "icon_url": null },
  "conversations": [ ... ],
  "members": [ ... ],
  "groups": [ { "id": "g_01JD...", "name": "Platform", "position": 0 } ],
  "capabilities": ["threads", "edit", "delete", "typing", "presence", "search"],
  "policies": {
    "can": {
      "create_channel": true, "create_private": true, "invite": false,
      "delete_any": false, "upload": true, "use_broadcast": true,
      "manage_workspace": false
    },
    "edit_window_s": null,
    "delete_own": true,
    "retention_days": null,
    "history_days": null,
    "external_links": "allow"
  },
  "prefs": { "dnd": { "enabled": false, "next_start": null, "next_end": null, "snooze_until": null, "schedule": null } },
  "epoch": "e_01JD...",
  "seq": 48213
}
```

- `conversations` holds every conversation the user is in, plus open direct
  and group conversations. Public channels the user has not joined are
  listed by `GET /conversations?filter=joinable`.
- `members` MAY be partial on large workspaces (the people the user is
  likely to see first). The rest are fetched by id (§9.1) when the server
  has the `member_lookup` capability; without it, `members` is complete.
- `capabilities` is the effective set for this user and workspace.
- `policies` tells the client what to offer. `can` holds booleans already
  resolved **for this user**, so the client needs no knowledge of roles,
  custom or otherwise; the other keys are values (`null` means "no limit").
  The client hides or disables what a policy forbids; the server enforces it
  regardless. **Policies are the seam for organisation rules**: a server
  with retention, data-loss or link-handling rules reports them here and the
  client needs no knowledge of where they come from. Unknown keys are
  ignored.
- `history_days`, when set, is how far back the server lets this user read.
  History calls return nothing older and report `has_more: false`; the
  client shows that older messages are not available and does not treat it
  as a gap. Cached messages older than the window are hidden, not deleted.
- `retention_days`, when set, is also a duty: the client MUST delete cached
  messages and files older than that, and MUST delete cached content on
  `message_deleted` and `file_deleted`.
- `epoch` names the event log this `seq` belongs to (§10.2).
- `seq` is the event-log position this snapshot reflects (§10.2): the
  snapshot contains the effect of every event up to `seq` and of none after
  it. The client opens the event socket with `after={seq}` and misses
  nothing.

## 8. Conversations and messages

### 8.1 History

`GET /conversations/{c}/messages?before={ts}&after={ts}&limit={n}`

- Returns `{ "messages": [...], "has_more": true }`, **newest first**,
  strictly between `after` and `before` (both optional). `limit` defaults to
  50 and is capped by `limits.history_page`.
- Top-level view: thread replies are not included unless they were
  broadcast to the conversation.
- `GET /conversations/{c}/messages/{ts}` returns one message.
- The `around` form below returns a different shape:
  `{ messages, has_more_before, has_more_after }`.
- `GET /conversations/{c}/messages?around={ts}&limit={n}` returns up to
  `limit` messages centred on `ts`, with `has_more_before` and
  `has_more_after`. Used for jump-to-message.

### 8.2 Message object

```json
{
  "conversation": "c_01JD...", "ts": 1763640200000000,
  "uuid": "m_01JD...",
  "author": "u_01JD...",
  "content": { "blocks": [ { "type": "paragraph", "inlines": [ { "type": "text", "text": "hello" } ] } ] },
  "text": "hello",
  "thread_root": null, "broadcast": false,
  "reply_count": 0, "latest_reply": null, "reply_users": [],
  "edited": null,
  "client_msg_id": "6f1c...",
  "reactions": [ { "emoji": ":+1:", "users": ["u_01JD..."], "count": 1, "me": false } ],
  "files": [],
  "pinned": false, "saved": false,
  "kind": "user"
}
```

A message that forwards another has `forwarded` (§9.8), resolved per viewer.

- `content` is rich text (§8.7). `text` is the server-produced plain-text
  form, always present, used for search, notifications and clients that do
  not render a block type.
- `files` holds full File objects (§9.2); a post request names them by id.
- `uuid` is a stable id for permalinks and external references. Tombstones
  MAY omit it. It is never used to
  address a message.
- `author` is `null` for system messages; `kind` is `user`, `system` (joins,
  renames, topic changes; `content` describes them) or `webhook`.
- A `webhook` message has no `author` and instead `webhook: { id, name,
  icon_url? }`, the webhook's name and icon (kept after the webhook is
  revoked).
- `reactions[].users` MAY be truncated; `count` and `me` (whether the
  signed-in user reacted) are authoritative.
- A deleted message that still has replies is returned as a tombstone:
  `kind: "deleted"`, no `content`, empty `text`.

### 8.3 Writing

| Call | Body | Result |
|---|---|---|
| `POST /conversations/{c}/messages` | `content` or `text`, `thread_root`, `broadcast`, `files` (ids), `client_msg_id`, `forwarded` (§9.8), `draft_id` (§9.6) | `201` with the message |
| `PATCH /conversations/{c}/messages/{ts}` | `content` or `text` | the message; `403 forbidden` outside `edit_window_s` or when not the author |
| `DELETE /conversations/{c}/messages/{ts}` | - | `204`; authors may when `delete_own` is true, others when `can.delete_any` is |
| `PUT /conversations/{c}/messages/{ts}/reactions/{emoji}` | - | `204`, idempotent. `{emoji}` is the name with its colons (`:+1:`) or the Unicode sequence, percent-encoded |
| `DELETE /conversations/{c}/messages/{ts}/reactions/{emoji}` | - | `204`, idempotent |
| `GET /conversations/{c}/messages/{ts}/reactions/{emoji}` | - | `200` `{ items: [{ user, at }], next_cursor }`, oldest reaction first (`limit` default 50, at most 200, opaque `cursor`). Needs read access to the conversation and a live message (`404` otherwise); an emoji nobody used gives an empty list. Capability `reaction_users` |

Reaction rules. A name is `:name:` with `name` of 1 to 64 characters from
`[a-z0-9_+-]`; otherwise `{emoji}` must be a Unicode emoji sequence
(pictographs, flags, keycaps, joiners, variation selectors, skin tones and
tags; plain letters, digits and punctuation are not emoji). Anything else is
`400 invalid_request` with `detail.field` `emoji`. Reacting needs membership
of the conversation (`403 not_member` on a public channel, `404` on a
private one) and a message that exists and is not deleted (`404`). A message
carries at most `limits.reactions_per_message` different emoji (default 50):
a new emoji past that is `413 too_large`, while joining an emoji already on
the message is always allowed. Adding a reaction already made, or removing
one not made, changes nothing and sends no event. Reactions are removed with
their message. In a Message, `reactions` lists entries in the order each
emoji was first used; `users` holds the first 20 reactors in order (the rest through the route above), while
`count` and `me` (computed for the viewer, so two sockets can receive
different frames for the same event) are exact. `reaction_changed` carries
the whole entry as of delivery, with `count` 0 and no users once the last
reaction goes.
| `POST /conversations/{c}/typing` | `thread_root` | `204`; at most one signal per user and conversation every 3 s: extra calls are answered `204` and dropped without a signal; the sender never receives its own |

A client sending only `text` gets a single paragraph. The server validates
`content`, fills `text`, resolves mentions and returns the stored form. The
poster receives its own message both as the HTTP response and as an event;
`client_msg_id` lets it deduplicate.

### 8.4 Threads

- `GET /conversations/{c}/threads/{root_ts}?after={ts}&limit={n}` returns
  `{ messages, has_more }` with replies **oldest first**, the root first
  when `after` is absent.
- Replying is `POST .../messages` with `thread_root`. `broadcast: true` also
  shows the reply in the conversation.
- `GET /threads?cursor=` lists threads the user follows, newest activity
  first, as items `{ conversation, root, unread_count, last_read }` where
  `root` is the root message (capability `thread_inbox`). The event
  `thread_inbox_changed` tells the client the list moved.
- `PUT /conversations/{c}/threads/{root_ts}/follow` and `DELETE` of the same:
  `204`, idempotent.

Thread rules.

- `thread_root` may name any message of the thread; a reply to a reply
  attaches to the thread's root. The root must exist in the same
  conversation (`404` otherwise); a deleted root that still has replies
  (a tombstone) takes further replies. `broadcast` needs `thread_root`.
- The root's `reply_count`, `latest_reply` and `reply_users` change in the
  transaction of the reply and are announced with `thread_updated` to the
  conversation. `reply_users` is the up to five most recent distinct
  authors of replies, most recent first. Deleting a reply updates them the
  same way; deleting the last reply of a tombstoned root removes the root.
- A user follows a thread when they wrote its root, replied to it, are named
  in a reply by a `user` or `user_group` mention (broadcasts do not follow),
  or call `PUT .../follow`. `DELETE .../follow` stops it: later replies by
  others do not bring it back, replying or being named again does.
  Following starts caught up; the author of the root and the mentioned start
  with the new reply unread; a replier who was caught up stays caught up.
- `POST .../threads/{root_ts}/read` moves the user's marker in that thread
  (backwards too, clamped to the conversation's newest message) and sends
  `thread_read_marker` to the user's sockets. It does not follow the thread.
- `GET /threads?limit=&cursor=` lists the followed threads that have at
  least one reply, in conversations the user is in, newest reply first
  (default 20, at most 100, `next_cursor` is opaque).
  `unread_count` is the number of replies by other people after `last_read`.
  `thread_inbox_changed` goes to every follower of a thread whose replies
  change, and to a user who follows or unfollows.

### 8.5 Read state

- `POST /conversations/{c}/read` with `{ "ts": ... }` moves the read marker
  (it may move backwards: "mark unread"). A `ts` past the newest message the
  conversation has had is clamped to it, so a marker never covers messages
  not yet posted. The user's own post advances their marker only when they
  were caught up. `read_marker` goes to all the user's sockets and carries
  `unread` and `mentions` as of delivery; the marker also recomputes
  `mentions` (messages that mention the user after the new marker).
- `POST /conversations/{c}/threads/{root_ts}/read` with `{ "ts": ... }`.
- `POST /read-all` (capability `read_all`, empty body) marks everything the
  user has in the workspace as read in one transaction: every conversation
  that was unread or had mentions moves to its newest message, and every
  followed thread with replies moves to its latest reply. It answers
  `{ conversations, threads }`, the numbers that changed (nothing left to
  do is `0, 0` and sends nothing). The events are one `read_marker` per
  conversation that changed (the same event and payload as a single read) and
  a single summarising `thread_inbox_changed` when any thread moved, to the
  user's sockets only. Mentions are recounted and the `activity` feed is
  untouched.
- `GET /counts` returns `[{ conversation, latest, last_read, unread, mentions }]`
  for every conversation of the user. It is called after a `reset` (§10.3),
  not on a timer.

### 8.6 Managing conversations

| Call | Notes |
|---|---|
| `GET /conversations?filter=joinable&query=&cursor=` | Browse public channels |
| `POST /conversations` | `kind`, `name`, `topic`, `member_ids`, `group_id`, `idempotency_key` |
| `POST /conversations/direct` | `{ "user_ids": [...] }` opens or returns the direct or group conversation (capability `open_direct`) |
| `GET /conversations/{c}` | One conversation as the caller sees it; `404` when not visible |
| `PATCH /conversations/{c}` | `name`, `topic`, `purpose`, `is_archived`, `group_id`, `kind`, `retention_days`, `posting`, `posting_users`, `posting_groups`, `thread_replies` |
| `POST /conversations/{c}/join`, `/leave` | |
| `GET /conversations/{c}/members?cursor=` | Member ids |
| `POST /conversations/{c}/members`, `DELETE .../members/{u}` | Invite (`{ "user_ids": [...] }`), remove |
| `PATCH /conversations/{c}/members/{u}` | `{ "role": "manager" \| "member" }`: appoint or dismiss a conversation manager; returns the Conversation |
| `PUT /conversations/{c}/prefs` | The user's `is_muted`, `is_open`, `notify_level`, `push_level` and `ignore_channel_mentions` (capabilities `notify_prefs`, `notify_prefs_split`). Absent fields are left alone. Returns `200` Conversation; `prefs_changed` (all current values) goes to the user's sockets when something changed. A level outside `default`, `all`, `mentions`, `none` is `400`. `push_level` is the level that applies to push notifications on phones; `default` follows `notify_level`. With `ignore_channel_mentions` true the user is not notified by `@channel`, `@here` or `@everyone` in the conversation (no mention count, badge, activity item or push); a mention that names them or one of their groups still counts. The Conversation shows `push_level` and `ignore_channel_mentions` only when they differ from `default` and false; mentions already recorded stay |
| `GET /groups`, `POST /groups`, `PATCH /groups/{g}`, `DELETE /groups/{g}` | Conversation groups (capability `groups`); bodies take `name` and `position` |

Conversation rules.

- **Direct and group.** `POST /conversations/direct` takes the other
  people's ids; the caller is added. One other person returns the `direct`
  conversation of the pair, two to eight a `group` conversation of exactly
  that set (the order of ids does not matter), created on first use. No other
  person (or only the caller's own id) is a conversation with yourself, a
  `direct` whose `peer` is the caller. More than eight others, or someone who
  is not in the workspace, is `400`. A `group` conversation has no stored
  name: `name` is the other participants' display names (handle when empty),
  sorted and joined with `, `, built for each viewer.
- **Open and closed.** `is_open` is per user: closing a direct or group
  conversation (`PUT .../prefs`) hides it from `conversations` and bootstrap.
  Opening it again with `POST /conversations/direct`, or any new message in
  it, reopens it for the users it was closed for, and each of them gets
  `conversation_updated`.
- **Channel names** are lower case letters, digits, `-` and `_`, 1 to 80
  characters; upper case input is lower-cased, anything else is `400`. A name
  is unique in the workspace among public and private channels, in any
  case (`409 conflict`). Renaming needs a channel manager or an admin;
  old names do not redirect.
- **Topic and purpose** (2000 characters at most, `413 too_large` above) can
  be changed by any member. Archiving, unarchiving, renaming, converting,
  `posting` and its allow list, `thread_replies`, `group_id`, `retention_days`
  and removing members need a conversation manager or a workspace owner or
  admin (`403 forbidden`); `is_default`, making a private channel public and
  deleting need an owner or admin; making a private channel public also needs
  the admin to be a member of that channel (`403 forbidden` otherwise), so an
  outside admin cannot read a private history by publishing it.
- **Archive.** An archived conversation is read-only: posting is
  `409 conflict`, joining is `409 conflict`, and it leaves the joinable list;
  history, search and members stay readable and the conversation stays in the
  members' list with `is_archived: true` (the client moves it out of the
  sidebar). `PATCH` with the value it already has changes nothing and sends
  nothing; other changes to an archived channel are `409` until it is
  unarchived.
- **Convert.** `PATCH {"kind": "private"}` turns a public channel private;
  non-members lose access, members keep it. `PATCH {"kind": "channel"}` on a
  private channel makes it public: a workspace owner or admin only (`403`
  for a manager, who cannot expose a private history; the admin need not be a
  member), the members stay, the whole history becomes readable and joinable
  by the workspace (guests excepted), and a system message records it. It
  does not become a default channel. A `group` or direct conversation never
  converts to a public channel (`403` or `400`).
- **Managers.** Every channel member has a conversation role, `member` or
  `manager`; the creator of a channel (or of the group it was converted from)
  is its first manager. `PATCH /conversations/{c}/members/{u}` with
  `{"role": "manager"}` appoints and `{"role": "member"}` dismisses; it needs
  a manager or an owner or admin (`403`), the target must be a member
  (`404`), a guest cannot be a manager and a channel has at most 50 (`400`).
  The last manager cannot be dismissed (`409`), and a manager cannot dismiss or
  remove a member of a higher workspace rank (`403`). A member who becomes a
  guest stops being a manager everywhere in the workspace.
  The Conversation object lists `manager_ids`, and the change sends
  `conversation_updated` (to the workspace for a public channel, else to the
  members). Managers may do everything the previous bullets give them; owners
  and admins keep all of it. The workspace setting `manage_channels`
  (`managers`, the default, or `admins`) decides whether managers may act at
  all: with `admins` only owners and admins rename, archive, change posting
  rules, remove members and appoint managers. Topic and purpose stay open to
  every member.
- **Convert a group.** `PATCH {"kind": "private", "name": "..."}` on a
  `group` conversation turns it into a private channel: `name` is required
  (channel name rules above; a missing or bad one is `400`, a taken one
  `409`), the members and the history are kept, the one-way rule holds (a
  channel never becomes a group) and any member of the group may do it. Every
  member gets `conversation_updated`; a system message records it.
  Converting needs the `create_private` policy and membership: only a member
  converts (a non-member admin neither converts nor renames a group). Members
  added after the conversion see the whole history, including what was said
  before it (a per-member history floor would touch every read path and is not
  kept); clients should say so when a group is converted.
- **Retention.** `PATCH {"retention_days": n}` sets how long messages of this
  conversation are kept (1 to 36500; `null` means the workspace default). It
  needs the permission `set_conversation_retention` (§11; `admins` by
  default, `403` with `detail.policy` `set_conversation_retention`
  otherwise, and in `policies.can`); an administrator whose token has no
  `admin` scope counts as a member here. `conversation_updated` carries the value
  in the conversation's `policies.retention_days`; the purge (§9.4.1) already
  honours it.
- **Delete.** `DELETE /conversations/{c}` (owner or admin, `204`) removes the
  conversation and its messages; every member (for a public channel, every
  workspace member) gets `conversation_removed`.
- **General and default channels.** The `is_general` channel cannot be left,
  archived, made private, deleted, or have a member removed (`403`). Channels
  with `is_default` (the general one always) are joined automatically by new
  workspace members. `PATCH {"is_default": true}` is for public channels.
- **Posting permission.** `PATCH {"posting": mode}` with `everyone`
  (default), `admins` (an announcement channel), `managers` or `list`. Owners
  and admins may always post; under `managers` so may the conversation's
  managers; under `list` managers and the people in `posting_users` and the
  members of the user groups in `posting_groups` too (arrays of ids, replaced
  as a whole, at most 100 entries together, unknown ids `400`; they are kept
  while the mode is something else). `thread_replies: true` leaves replies
  in threads open to every member whatever the mode, except a reply sent to the
  channel too (`broadcast`), which is a channel post. Members of a disabled
  user group get no posting right from it. A restricted
  conversation carries a `policies` override `{ "can": { "post": <bool> } }`
  for the viewer (plus `reply` when `thread_replies` is on) and a `posting`
  object `{ mode, users?, groups?, thread_replies? }`; posting by others
  (replies included, unless `thread_replies`) is `403 forbidden` with
  `detail.policy` `post`. Leaving a user group takes its channel posting
  right away at once. The workspace policy `can.post` is true.
- **Browse.** `GET /conversations?filter=joinable&query=&archived=&sort=&order=&cursor=&limit=`
  lists public channels the user has not joined (default 50, at most 200);
  `query` is a case-insensitive substring of the name, topic or purpose.
  `archived` is `exclude` (default: unarchived only), `include` or `only`
  (archived channels show `is_archived`; they cannot be joined). `sort` is
  `name` (default, ascending), `members` (member count) or `created`; `members`
  and `created` list the largest and newest first. `order` (`asc` or `desc`)
  reverses the default. Ties break by id, and the cursor keeps the order. With
  `sort=members` the counts may change between two pages, so a channel can
  then appear on two pages or be skipped; the other sorts are stable while
  channels come and go. Any other value is `400`, and
  the three options need `filter=joinable` (`400` otherwise). Capability
  `channel_browser_options`. `GET .../members?cursor=&limit=` pages member ids in
  join order (default 100, at most 500). Cursors are opaque.
- **Invite and remove.** Any member may invite to a public channel; for a
  private one `policies.can.invite` is needed (`403`, `detail.policy`
  `invite`). Guests never invite. Removing someone else needs a manager or an
  owner or admin (see Managers), and an owner or admin who is not in the
  channel may remove its members from a public or a private channel when the
  token has scope `admin` (as for the other changes an admin makes there;
  direct and group conversations stay private to their members); anybody may
  leave.
- **Guests.** A user with role `guest` sees only the conversations they were
  added to: public channels they are not in are neither readable, joinable nor
  browsable (`403` on browse and join, `404` on reading), and their creation
  and changes are not sent to the guest. Guests cannot create channels.
- **Conversation groups.** `GET /groups` (members) returns a page; `POST`,
  `PATCH` and `DELETE` are for owners and admins. Deleting a group moves its
  conversations to the top level (`conversation_updated` for each, then
  `group_removed`). Creating or changing one sends `group_updated`.
- **System messages.** Joining, leaving, being added or removed, renaming,
  topic and purpose changes, archiving, unarchiving and converting (to private
  or to public) post a
  message with `kind: "system"` and no `author` to the conversation. Its
  `content` is one paragraph whose inlines are `user` inlines for the people
  involved and `text` inlines for the words, so a client can render the names
  from its member cache; `text` is the same sentence in plain English. The
  acting user stays caught up: a system message about their own action is
  never unread for them.

### 8.7 Rich text

`content` is `{ "blocks": [Block] }`.

| Block `type` | Fields |
|---|---|
| `paragraph` | `inlines` |
| `heading` | `inlines`, `level` (1 to 3) |
| `quote` | `blocks` |
| `code` | `text`, `language` |
| `list` | `style` (`bullet` or `ordered`), `start`, `items` (each `{ inlines, indent }`; nesting is by `indent`, as in the client's model) |
| `divider` | - |
| `image` | `file` (file id), `alt`, `width`, `height` |
| `table` | `rows` (rows of cells, each a list of inlines), `header` (boolean: the first row is a header) |
| `card` | `title`, `url`, `description`, `image_url`, `site` (link previews, set by the server) |
| `call` | `call_id`, `kind` (call cards, set by the server) |
| `checklist` | `items` (each `{ inlines, checked, indent }`; documents, §9.10) |
| `actions` | `elements` (buttons and menus; bots and webhooks only, §9.9.4) |

| Inline `type` | Fields |
|---|---|
| `text` | `text`, `style` (`bold`, `italic`, `strike`, `code` booleans) |
| `link` | `url`, `inlines` |
| `user` | `id` |
| `conversation` | `id` |
| `user_group` | `id` |
| `broadcast` | `scope` (`here`, `channel`, `everyone`) |
| `emoji` | `name` (`:name:`), or `unicode` |
| `date` | `ts`, `format` |
| `line_break` | - |

Mention rules. A message mentions the people its `user` inlines name, the
members of the `user_group` inlines it holds, and for a `broadcast` inline:
`channel` every member of the conversation, `here` the members who are
active when the message is committed: a live event socket, not idle (ten
minutes without an `active` frame, §9.1 Presence) and not away by their own
setting (an edit that keeps `here` keeps who it reached and does not add
people who became active since); `channel` and `everyone` are not changed by
presence, `everyone` every
member of the conversation, and only in the conversation marked `is_general`
(`400` elsewhere). The author never counts. Only members are notified: a
mention does not add anyone to a conversation. Any broadcast inline needs
`policies.can.use_broadcast` (`403 forbidden`, `detail.policy`
`use_broadcast`), on edits as well. The server stores the recipients and
keeps each member's `mentions` equal to the number of mentioning messages
after their read marker, so it follows posts, edits that add or remove a
mention, deletes and read markers; `mentions_changed` goes only to the user
whose count changed, with `ts` of the message that caused it. A thread reply
counts like any message and, for `user` and `user_group` mentions, also
makes the user a follower (§8.4).

**Link previews** (capability `link_previews`). After a message with links is
posted or edited, the server MAY fetch up to a few of its `http`/`https` links
(three by default) and attach one `card` block per link at the end of the
message `content`, then send `message_updated`. Cards are never part of what a
client sends; an edit replaces them. `card.image_url` is always a URL on the
server (`GET {api_url}/v1/workspaces/{w}/previews/{sha256}`, bearer token,
`nosniff`, PNG, JPEG, GIF or WebP only), never a third-party address, so a
client never contacts the linked site. A link to a message of the same
organisation (`{permalink}` form `{api_url}/m/{uuid}`) is not fetched: the card
is built when the message is read, for that reader, and only when the reader
may read the target (title is the author, `description` an excerpt, `site` the
conversation as `#name`); readers who may not see the target get no card. The
author or a workspace admin removes cards with `DELETE
/v1/workspaces/{w}/conversations/{c}/messages/{ts}/previews` (all cards) or
`...?url=<link>` (one); it answers `204`, sends `message_updated`, and an edit
does not bring a removed card back. An admin turns previews on or off for a
workspace with `GET`/`PUT /v1/workspaces/{w}/admin/link-previews`
(`{ "enabled": bool }`). A server that does not fetch, or whose operator
switched previews off, omits the capability. The fetch rules are in §15.

Rules: a renderer that meets an unknown block or inline type MUST show the
message's `text` for that message rather than drop content. Servers MUST
reject `card` and `call` blocks from clients, MUST reject images that are
not uploaded files, and MUST reject `link.url` values whose scheme is not
`http`, `https` or `mailto`. Mentions are the `user`,
`user_group` and `broadcast` inlines; the server derives notifications from
them and from nothing else (no parsing of `@` in text). Interactive
controls are the `actions` block of §9.9.4; `checklist` is for documents (§9.10).
Servers MUST also reject `actions` blocks from anyone but bots and webhooks.

## 9. People, files, search and the rest

### 9.1 People

| Call | Notes |
|---|---|
| `GET /members?ids=a,b,c` | Up to 100 ids (capability `member_lookup`); a page of members (§6.6) |
| `GET /members?query=&role=&group=&cursor=&limit=` | Directory search. `query` matches handle, display name, real name, title and the values of the custom profile fields the searching workspace defines (word
prefixes, case-insensitive; a value of a field another workspace defines, or of
a field since deleted, never matches); `role` (`owner`, `admin`, `member` or `guest`, `400` otherwise) and `group` (a user group id) filter the result and combine with `query`. Capability `people_filters` |
| `GET /members/{u}/profile` | Member plus `title`, `pronouns`, `pronunciation`, `email`, `phone`, `fields` |
| `PATCH /v1/me/profile` | Own `display_name`, `real_name`, `avatar_file` (a file id), `title`, `pronouns`, `pronunciation` (capability `name_pronunciation`), `language` (§6.4a), `tz`, `phone`; `fields` needs `workspace` (the workspace the values belong to; the caller must be a member, `403`; absent with `fields` is `400`); a workspace may lock the names (§9.60.7) |
| `GET /v1/me/preferences`, `PATCH /v1/me/preferences` | The user's synced general preferences (capability `user_preferences`): `{ preferences: { ... } }` |
| `PUT /v1/me/status` | `{ emoji, text, expires }` or `null` (capability `status`) |
| `PUT /v1/me/presence` | `{ "setting": "auto" | "away" }` (capability `presence`) |
| `GET /v1/me/dnd`, `PUT /v1/me/dnd` | Snooze and schedule (capability `dnd`). Shape: `{ enabled, next_start, next_end, snooze_until, schedule, allow_notify_anyway, vips }`, where `schedule` and `vips` (own state only) are `{ start, end, days }` in the user's time zone and a list of user ids |
| `GET /dnd?users=a,b,c` | Other users' do-not-disturb state as an object keyed by user id, same shape, up to 100 ids |
| `GET /user-groups`, `GET /user-groups/{id}` | Capability `user_groups`. Shape `{ id, handle, name, member_ids, description?, default_conversation_ids?, disabled? }` (capability `user_group_defaults` for the last three); `POST`, `PATCH` and `DELETE` for admins |

Presence of other users is pushed, not fetched: the client subscribes over
the socket (§10.4).

People rules.

- **Lookup.** `GET /members?ids=` takes at most 100 ids (`400` above) and
  returns the workspace members among them, deactivated ones included with
  `deleted: true`; unknown ids are left out. Without `ids`, `GET /members`
  searches: `query` matches, case-insensitively, the start of the handle, of
  the display name or real name, or of any word of the two; an empty query
  lists everyone. Results are ordered by display name, deactivated people are
  not listed, and `limit` (default 50, at most 200) and `cursor` page them.
- **By email.** `GET /members?email=` returns the one member whose address
  equals `email` (case-insensitive, exact; a page of at most one) and needs a
  token with `users_email_read` (`403 forbidden`, `detail.scope`, whether or
  not the address exists; the lookup runs the same either way, so neither the
  answer nor its time tells). A person's own session may use it by the same
  visibility rule as profile emails: with the setting `hide_member_email` on,
  only admins find people by email and everyone else gets an empty page. The
  directory search `query` also matches the start of an email address, but
  only for a caller who may find people by email in this way: a session by the
  rule above, a token with `users_email_read`; for anyone else email is
  ignored (no error, no match).
- **Phone.** `phone` is 3 to 32 characters of digits, spaces and `+-().`
  (loosely validated, not normalised; `null` or `""` clears it, otherwise
  `400`). It appears in `GET /members/{u}/profile` only to the member
  themselves and to admins, unless the workspace setting `show_phone` is
  `true` (default `false`), then to every member.
- **Profile.** `PATCH /v1/me/profile` returns the caller's profile and sends
  `member_updated` to every workspace the caller is in when an account
  column changed (`handle`, names, `title`, `pronouns`, `pronunciation`,
  `phone`, `tz`, `avatar_file`); a request that changed only `fields` sends it
  to the named workspace alone, and only when a stored value changed. The
  returned `fields` are the named workspace's values (none without
  `workspace`). `handle` (also
  accepted) is 1 to 32 characters of `a-z`, `0-9`, `.`, `_` and `-`, starting
  with a letter or digit, unique in the organisation (`409`). `display_name`,
  `real_name`, `title` are at most 100 characters, `pronouns` 40, `pronunciation` (how to say the name, plain text, capability `name_pronunciation`) 100, `tz` an
  IANA time zone name. `null` clears `real_name`, `title`, `pronouns`, `pronunciation` and
  `tz`. `avatar_file` must be one of the caller's uploaded files.
- **Synced preferences.** `GET /v1/me/preferences` answers `{ preferences }`,
  the user's own small JSON object, shared by all their devices and
  workspaces (capability `user_preferences`). `PATCH /v1/me/preferences` takes
  an object of changes (`null` removes a key) and answers the whole result;
  keys are 1 to 48 characters of `a-z`, `0-9`, `_`, `.` and `-`. Two keys are
  defined: `skin_tone` (a whole number 0 to 5, 0 meaning none) and
  `frequent_emoji` (a list of at most 42 emoji, in reaction syntax). Every
  other key is the client's own and may hold any JSON value (clients prefix
  theirs, for example `x_sidebar_width`). The document holds at most 64 keys and
  16 KiB serialized (`413 too_large`, nothing is stored); an invalid value is
  `400`. A change that alters the document sends `preferences_changed` with the
  whole `preferences` object to the user's own sockets in every workspace;
  patching what is already there sends nothing. Preferences travel in the
  archive (`users` records, `preferences`).
- **Custom field values belong to one workspace.** A value is stored per
  workspace, member and field id. `PATCH /v1/me/profile` with `fields` names
  the workspace in `workspace` (required with `fields`: `400` without it;
  `403` when the caller is not a member of it, whether or not `fields` is sent: a
  named workspace is always checked) and writes the values for that
  workspace only, checked against its own definition (a `person` value must
  be an active, non-bot member of it whom the writer may pick: a guest
  can name only people they share a conversation with there; a value sent back
  unchanged is not checked again, so a person who has since been deactivated
  does not block saving the other fields); the whole request is refused when any value is, so
  nothing is saved partly. Another workspace that defines the same id shows
  no value until the member sets one there. A member removed from a workspace
  loses their values there, and an archive import stores values only for
  fields their workspace defines. Removing a field from
  a workspace's `profile_fields` deletes its values in that workspace, so
  defining the id again starts empty. Profile reads, directory search and the
  archive (`users` records, `workspace_fields`) follow the same rule.
- **Custom fields.** A workspace defines profile fields in its settings
  (`GET /settings` for members, `PATCH /settings` with `profile_fields`
  `[ { id, label } ]` for owners and admins; at most 20, ids `a-z0-9_` up to
  32). A field may also carry `type` (capability `profile_field_types`):
  `text` (default, omitted on the wire), `date` (`YYYY-MM-DD`, a real
  calendar date), `link` (an http or https URL without whitespace),
  `choice` (the value is one of `options`, 1 to 20 distinct strings of at
  most 60 characters, given only for this type) or `person` (the id of a
  workspace member); `hint` (at most 200 characters), and `order` (0 to
  10000; fields are listed by `order`, then as defined). Anything else is
  `400`. `fields` in `PATCH /v1/me/profile` maps field ids to strings of at
  most 500 characters that must be valid for the field's type (`400`
  otherwise), `null` removes a value; an undefined id is `400`. Values
  already stored are not revalidated when a definition changes. The profile
  lists the values of fields the workspace still defines.
- **Email addresses.** `email` in `GET /members/{u}/profile` is shown to
  every member unless the workspace setting `hide_member_email` is `true`
  (default `false`); then only the member and admins see it.
- **Status.** `PUT /v1/me/status` takes `{ emoji, text, expires }` (`text`
  at most 100 characters, `expires` a future time or absent) or `null`, and
  answers `204`. Setting the value it already has sends nothing. At `expires`
  the server clears the status and sends `member_updated`.
- **Presence.** A user is active while they have an event socket in any
  workspace, their setting is `auto` and they are not idle. They become idle
  (and are reported away) ten minutes after the last `active` frame (§10.4) of
  any of their session devices, or ten minutes after a socket opened when no
  device ever reported; the next `active` frame that is written reports them
  active again. One job per person, moved by each `active` frame that is
  written, does this (no timer per socket, no polling).
  `PUT /v1/me/presence` with `away`
  reports them away at once, and `auto` restores it. When the last socket
  closes the server reports away only after 30 s, and a socket that opens in
  that time cancels it. `presence_subscribe` (§10.4) is answered with the
  current state of each listed person; only subscribers get changes.
- **Do not disturb.** `PUT /v1/me/dnd` takes `snooze_until` (a future time)
  and `schedule` `{ start, end, days }`; absent leaves a field, `null` clears
  it. `start` and `end` are `HH:MM` in the user's time zone (UTC when unset),
  `end` at or before `start` means the next day, and `days` lists the weekdays
  (`mon` to `sun`) on which a window starts. `enabled` is true while a snooze
  or a window is on, so it is worked out at the time of the call; `next_end` is
  when the current quiet period ends (or, when off, when the next window
  closes) and `next_start` when the next window opens. Daylight saving
  changes move the wall-clock times, not the rule. `dnd_changed` goes to the
  workspace when the settings change, without the schedule except to the
  user. `GET /dnd?users=` takes 1 to 100 ids (`400` otherwise).
- **Breaking through.** `PUT /v1/me/dnd` also takes `vips` (capability
  `dnd_vips`), a list that replaces the user's VIPs (at most 50 workspace
  members, never the user; unknown ids `400`). While the user is in
  do-not-disturb, a VIP's direct message or personal mention (a `user`
  mention, not a group or broadcast) still sends push; muting a conversation
  or the `none` level still wins. `allow_notify_anyway` (default true, visible to
  others in `GET /dnd`) lets the sender of a direct message push it through
  once: `POST /conversations/{c}/messages/{ts}/notify-anyway` (capability
  `notify_anyway`, `204`) by the author of a message in a direct conversation,
  while the other person is in do-not-disturb. It is `403` for anyone else, in
  other conversations, or when the person disallows it, `409` when the message
  was already notified anyway, the person is not in do-not-disturb, the
  sender already used it for this person during this do-not-disturb window,
  or the message was sent before the person's current do-not-disturb began
  (the start of a snooze is the moment it was set, that of a scheduled window
  its start time; a snooze set before the server recorded starts counts from
  the last hour). Only
  the push is sent; `vips` and the schedule never reach other people.
- **User groups.** `GET /user-groups` and `GET /user-groups/{id}` are open to
  members. `POST` (`handle`, `name`, `member_ids`), `PATCH` (a given
  `member_ids` replaces the set), `DELETE`, `POST .../members` (`user_ids`)
  and `DELETE .../members/{u}` are for whoever the
  `manage_user_groups` permission allows (`policies.can`; by default owners and
  admins, who need the `admin` scope for it). A handle follows the
  profile handle rules, is unique in the workspace and is not `here`,
  `channel` or `everyone` (`409` when taken). Every change sends
  `user_groups_changed`; mentions of a group resolve to its members at the
  time of the post. A group also has a `description` (at most 500
  characters), `default_conversation_ids` (channels and private channels, at
  most 20, replaced as a whole; `400` for an unknown or direct conversation)
  and `disabled`. Whoever joins the group (created with it, `POST .../members`,
  or a `PATCH` whose `member_ids` adds them) is added to its default
  conversations they are not in yet, unless archived; guests are skipped, the
  conversation's members and apps are told as for any join, and people who
  leave the group keep the channels. Setting default conversations does not
  add existing members. A private channel may be a default only for someone
  who is in it and holds the `invite` policy (`404` otherwise, `403` for the
  policy), the same is needed to add people to a group that has private
  defaults, and adding people to a group that is on a posting allow list needs
  a manager of that channel or an admin (`403`). `default_conversation_ids`
  only lists channels the viewer can read. A default channel must belong to the
  group's workspace (an archive import drops one that does not). A disabled
  group keeps its members and settings but a post that mentions it is `400`,
  it gives no posting right and joins nobody to its default conversations;
  enabling restores it, and needs the same right as adding its members (a
  manager of the channels that list it, or an admin, and the `invite` rule for
  private defaults). The admin role counts for these checks only on a token
  with the `admin` scope. Deleting a channel drops it from the lists.
- **Deactivation.** `PATCH /admin/members/{u}` with `{ "deactivated": true }`
  (owners and admins; an owner only by an owner; never yourself, who use
  `POST /v1/me/deactivate`, §5.8) makes the
  user unable to sign in: their tokens answer `401 token_revoked`, their
  sockets close with `4003`, they show as `deleted: true` and drop out of
  presence. `false` reactivates. Both send `member_updated` to every
  workspace the user is in.

### 9.2 Files

Upload is three steps so bytes never pass through JSON and may go straight
to an object store:

1. `POST /files` with `{ name, mime, size, idempotency_key }` returns
   `{ file: File, upload: { url, method, headers } }`. `url` may be on a
   different host and is valid for a short time.
2. The client sends the bytes to `upload.url` with the given method and
   headers. A server with disk storage simply points this at itself.
3. `POST /files/{id}/complete`. The file is now attachable by id in
   `POST .../messages`. Files not attached within 24 hours are discarded.

```json
// File
{
  "id": "f_01JD...", "name": "plan.pdf", "title": null, "mime": "application/pdf",
  "size": 482113, "kind": "pdf", "uploader": "u_01JD...", "created": 1763640200000000,
  "width": null, "height": null, "duration_ms": null,
  "url": "https://chat.example.org/api/v1/workspaces/w_01JD.../files/f_01JD.../content",
  "thumbs": [ { "url": "https://chat.example.org/api/v1/.../content?w=360", "width": 360, "height": 240 } ],
  "preview": null,
  "video": null,
  "deleted": false
}
```

`preview` is a short text excerpt for snippets and text files. `pages`,
`excerpt` and `preview_image` (§9.2.2) are absent unless the server read the
file or its uploader attached an image. `video` is
`{ mp4, mp4_low, poster: { url, width, height } }` when the server
transcodes. `deleted: true` is a tombstone for a file removed from a message
that remains.

File URLs are always absolute and under `api_url` (so a path prefix is
never lost), require the bearer token and MAY answer with a `302` to a short-lived address on another host. The client MUST send
the bearer token only to `api_url`'s origin and MUST NOT forward it across
that redirect. `DELETE /files/{id}` removes a file (uploader or admin).

#### 9.2.1 File rules

- **Title.** `PATCH /files/{f}` with `{ "title": "text" | null }` sets or clears
  the file's title (capability `file_titles`; 1 to 200 characters without
  control characters, `400` otherwise, also when `title` is absent). Only the
  uploader or an admin may (`403`); someone who cannot see the file gets `404`,
  as does a deleted file. It answers the File, updates the search entry, and
  sends `file_updated` (`file`) and `message_updated` for each carrying message
  to those conversations (or `file_updated` to the uploader when none carries it).

Where the steps above are silent, servers behave as follows.

- **States.** A file is `pending` until its bytes arrive and `complete`
  is called, then `uploaded`, then `attached` once a message carries it.
  Files that never reach `attached` are discarded 24 hours after creation.
- **Upload link.** `upload.url` is absolute, keeps the path prefix of
  `api_url`, carries a single-use token and expires after a short time
  (15 minutes by default). It needs no bearer token. A failed attempt
  uses the link up: repeat `POST /files` with the same `idempotency_key` to
  get the same file and a fresh link. The body must be exactly `size`
  bytes: more is `413 too_large`, fewer is `400 invalid_request`
  (`detail.field` `size`). `size` above `limits.file_bytes` is `413` at
  creation; `size` 0 is `400`.
- **Type.** The server decides `mime` and `kind` from the bytes. The
  declared `mime` is only a hint for plain text. Text of any other
  declared type (HTML, SVG, XML, scripts) is stored as `text/plain`.
  `kind` is `image`, `video`, `audio`, `pdf`, `snippet` (text) or `other`.
  `preview` is the first 4 KB of a text file when it is valid UTF-8.
  `width` and `height` are those of the displayed image (EXIF orientation
  applied) for PNG, JPEG, GIF and WebP.
- **Attaching.** `files` in a post names ids of the poster's own completed
  files (`400 invalid_request` otherwise), at most
  `limits.files_per_message` (`413 too_large`). A message may carry files
  and no text. The uploader may attach the same file to messages in other
  conversations.
- **Visibility.** The uploader sees a file; so does anyone who can read a
  message that carries it. Everyone else gets `404 not_found`.
- **Content.** `GET {file.url}` needs the bearer token, honours a single
  `Range` (`206`, or `416` with `Content-Range: bytes */size`), sends a
  strong `ETag` and answers `If-None-Match` with `304`. It is always
  `Content-Disposition: attachment`, with `X-Content-Type-Options: nosniff`,
  `Content-Security-Policy: sandbox` and `Cache-Control: private`. Types a
  browser would run are sent as `application/octet-stream`. A deleted file is
  `410 gone`.
- **Thumbnails.** `GET {file.url}?w=` with `w` one of 64, 360, 720 or 1280
  (`400` otherwise) returns a re-encoded image (JPEG for JPEG, PNG for the
  rest), orientation applied, metadata removed, never enlarged.
  `File.thumbs` lists the sizes that are smaller than the original. Other
  types are `422 unsupported`; an image beyond the server's decoding limits
  is `413 too_large`.
- **Deleting.** `DELETE /files/{id}` (uploader or admin; `403` for others)
  turns the file into a tombstone (`deleted: true`, no name or URL) in the
  messages that carry it. Those messages get `message_updated` and the
  conversation gets `file_deleted`. Deleting a message deletes its files
  unless another message carries them (`file_deleted` for each). A blob is
  removed when no file refers to its content.
- **Quota.** `GET /storage` (admins) returns
  `{ bytes_used, file_count, quota_bytes }` for the workspace. When the
  operator sets a quota, `POST /files` past it is `413 too_large` with
  `detail.policy` `storage_quota`.

#### 9.2.2 Reading and previewing files (`file_content_search`)

Capability `file_content_search`. The server reads the text out of some
files so file search (§9.3.2) can match what a file says, and a client can
attach a preview image to a file the server cannot draw. It renders nothing
itself: **the server does not render PDF pages and does not decode video; a
preview of those is made by a client** and uploaded as below.

- **Reading.** After the bytes of an upload are stored, a job of the `text`
  class (its own class, one job at a time, so a burst of uploads never takes a
  slot from exports or workflow runs) reads the file. Formats, by the bytes and the sniffed type, never by
  the name alone: plain text and everything the server stores as text
  (`text/*`, JSON, NDJSON; UTF-8, or UTF-16 with a byte order mark, anything
  else is read lossily as UTF-8), Markdown, CSV, HTML (tags, script and style
  removed; HTML is stored as `text/plain`, so it is recognised by its first
  bytes or a `.html` name), PDF (text of the first 500 pages), and the zipped
  XML office formats: word processing, spreadsheet and presentation files of
  Office Open XML and of OpenDocument, of which only the text parts are
  opened. Images, audio, video and other binary files are not read.
- **Limits.** At most 25 MiB of a file is read; at most 128 KiB of text is
  kept (whitespace folded, so a long document is indexed by its beginning);
  a zip file may list 2000 entries and one entry inflates to at most 16 MiB,
  the entries read to 48 MiB together, and an entry over 1 MiB that inflates
  more than 100 times its stored size is refused; a zip file's declared entry
  count is read from its end record and refused before the directory is
  parsed; a PDF may declare 100000 objects and 256 object streams, and one
  stream or page inflates to at most 4 MiB. Before a PDF is parsed, the header
  of every object stream (any stream with `/First`, names with `#xx` escapes
  decoded) is checked: at most 2048 members, strictly increasing offsets (a
  header that repeats or overlaps offsets is refused), members times decoded
  size at most 64 MiB, one budget for all object streams of the file; a file
  with `/Encrypt`, an object stream with any filter other than exactly one
  `/FlateDecode`, a predictor, a stream the check cannot inflate, or a
  dictionary that cannot be read as PDF syntax is refused rather than guessed
  at. The server binary reads every file in a
  short-lived child process of itself with limits on address space (2 GiB,
  where the system enforces it), CPU time (25 s), file size (none may be
  written) and open files (8), a wall-clock budget of 20 seconds after which the
  child is killed, and, on Linux, a Landlock sandbox that removes file and TCP
  access where the kernel has it; its answer is read back through a bounded
  pipe. A non-zero exit, a crash signal, a timeout or an answer that does not
  parse leaves the file not indexable; a stop signal or a shutdown of the
  server retries the job instead. An embedding that has no binary to re-run
  reads in process, one file at a time, under the same budget; the server's own
  binary then reads plain text only. Where
  the reader takes the process down, a `reading` mark is committed before each
  start: a file whose reading never finished is tried once more and then
  stays not indexable, and the hourly backfill does not queue it again.
  Encrypted, damaged and over-limit files are skipped without any error to the
  uploader: they stay searchable by name.
- **File fields.** For a file that was read, `File.excerpt` is its first 240
  characters of text (whitespace folded), and for a PDF `File.pages` is the
  page count (also when no text could be read, as with a scanned file). Both
  are absent for other files and while the file waits for the job. When they
  appear or change, the conversations that carry the file get
  `message_updated`.
- **Setting.** The workspace setting `file_content_search` (default true,
  administrators) turns the reading off: the text of every file of the
  workspace is deleted at once, content hits stop, names and titles still
  match and no new file is read; the conversations that carried a file with an
  excerpt or a page count get `message_updated` (for at most 2000 messages at
  once, the others see the change when they next load the message). Turning it on again lets housekeeping queue
  the files that were not read, a bounded batch at a time. Files stored
  before the capability existed, and files imported from an archive, are
  queued the same way (the extracted text is derived data and is not exported).
- **Storage.** The text is kept in the database in plain form, like message
  text: sealing of blob storage at rest protects the file bytes, not this
  index. Deleting a file, the file retention purge and the deletion of its
  last message remove the text with it.
- **Preview image.** `PUT /files/{id}/preview` takes the bytes of one image as
  the body (PNG, JPEG, GIF or WebP, decided from the bytes; 16 MiB and 16
  megapixels at most, as for thumbnails). It is for the file's uploader only
  (`403` for someone else who can see the file, `404` for someone who cannot),
  for a completed file that is not an image (`409` while incomplete, `422
  unsupported` for an image, `410` when deleted), and needs a write scope. The
  server decodes the image under the thumbnail limits (`413` over them, `400`
  for something that is not a decodable image or an empty body), scales it to
  at most 1280 pixels wide, never enlarging, and stores the re-encoded copy
  (JPEG for JPEG, PNG otherwise, no metadata); no client bytes are served as
  they came. A second `PUT` replaces the preview. The response is the `File`
  with `preview_image` `{ url, width, height }`, and the conversations that
  carry the file get `message_updated`. The preview counts in the workspace
  quota (`413` with `detail.policy` `storage_quota` when it does not fit) and
  is deleted with the file.
- **Reading the preview.** `GET /files/{id}/preview` (the URL of
  `preview_image`) has the visibility and headers of the file content, an
  `ETag`, and answers `404` when there is no preview.

### 9.3 Search

Capability `search`. Queries are structured parameters, the same fields as
the client's parsed query, so there is no grammar to keep in step:

`GET /search/messages?q=&in=&from=&before=&after=&has=&is=&sort=&limit=&cursor=`

- `q` is free text; `in` and `from` take ids and may repeat; `before` and
  `after` take a `ts`; `has` is `file`, `link`, `reaction` or `pin`; `is` is
  `thread` or `saved`; `sort` is `relevance` or `newest`.
- Result items are `{ message, snippet, rank, joined? }`.
- `GET /search/files` takes the same parameters and returns
  `{ file, conversation, ts, author, joined? }`, the message the file was shared in.
- `GET /search/conversations?q=&limit=` and member search (§9.1) back the
  quick switcher when the local cache is not enough.
- Only what the user may read is searched.

#### 9.3.1 Search rules

- **Scope.** The conversations the user is a member of are searched, and
  public channels the user has not joined, archived ones included; private
  channels and direct conversations only for their members. Guests and bots
  are limited to their memberships. A hit in a public channel the user has
  not joined carries `joined: false` (absent when true), so a client can offer
  to join (`POST /conversations/{c}/join`). Files and documents follow the
  same rule (a channel document is readable by the whole workspace when the
  channel is public). Deleted messages are never found.
- **Query text.** `q` is words, `"quoted phrases"` and `-excluded` terms,
  all combined with AND; operators, column names and wildcards typed by the
  user are plain words. The last bare word matches as a prefix. Case and
  accents are ignored. `q` is at most 512 bytes and 32 terms. Without `q`
  the filters alone select messages, newest first.
- **Snippet.** `snippet` is an excerpt of the text in which each matched
  run is wrapped in U+0002 (start) and U+0003 (end); those characters never
  occur in message text, so a client styles what lies between them.
  `rank` is higher for a better match (0 without `q`).
- **Filters.** Repeated `in`, `from` are alternatives; several `has` or `is`
  values must all hold. `before` and `after` are exclusive `ts` bounds. A
  bad `has`, `is`, `sort` or `cursor` is `400`.
- **Order and paging.** `sort` defaults to `relevance` with `q` and
  `newest` without. `limit` defaults to 20, at most 100. `next_cursor` is
  opaque and only valid with the same `sort`.
- **More modifiers** (structured parameters; clients parse the typed query
  text themselves, the server has no query parser): `with=<user>` limits to
  the direct conversation of the caller and that user (repeatable);
  `to=<user>` to messages in a direct conversation with that user that
  the user did not write (messages addressed to them); `is=dm` to direct and group conversations; `has=reaction` with
  `reaction=<name>` to messages carrying that emoji (`name` without colons,
  or a Unicode sequence; repeatable); `mentions=me` or `mentions=<user id>`
  to messages that mention that person. An unknown user in `with`, `to` or
  `mentions` matches nothing. `GET /search/files` also takes `type`
  (`image`, `video`, `audio`, `pdf`, `snippet`, `document`; repeatable
  alternatives; anything else is `400`).
- **Files.** `GET /search/files` matches file names and titles with the
  same filters; each hit names the message the file was shared in. With the
  capability `file_content_search` it also matches the text read out of the
  file (§9.3.2).
- **Conversations.** `GET /search/conversations?q=&limit=` returns a page
  (no cursor) of channels whose name or topic contains `q`: the user's own
  and public ones. `%` and `_` are literal.

#### 9.3.2 File content search (`file_content_search`)

- **What matches.** A file hit is found by its name, its title, a clip
  transcript (§9.40.1) or, once the server has read the file (§9.2.2), its
  text. Reading is asynchronous: a file uploaded a moment ago is found by name
  at once and by content after its job has run (normally within seconds).
- **Snippet.** A file hit has `snippet` when `q` has text: an excerpt of the
  matching part of the name or text, each matched run between U+0002 and
  U+0003 as for messages (§9.3.1). It is absent for a query of filters alone.
- **One document per file.** The name, title, transcript and text of a file
  are one search document however many messages carry the file; a hit is made
  for every carrying message the caller may see, so storage and the cost of
  reading a file again do not grow with the number of shares.
- **Visibility.** Content hits follow exactly the visibility of the file and
  of name hits: the conversations of the caller, public channels the caller
  has not joined (`joined: false`), nothing but memberships for guests and
  bots. A file that is deleted, expires by retention or is no longer carried
  by any message is not found by content or by name.
- **Switch.** With the workspace setting `file_content_search` off the
  capability stays advertised and only names, titles and transcripts match.

### 9.4 Lists the user keeps

| Feature | Capability | Calls |
|---|---|---|
| Pins | `pins` | `GET /conversations/{c}/pins`, `PUT`/`DELETE /conversations/{c}/pins/{ts}` |
| Bookmarks | `bookmarks` | `GET`/`POST /conversations/{c}/bookmarks`, `PATCH`/`DELETE .../{id}` |
| Saved for later | `saved` | `GET /saved`, `PUT`/`DELETE /saved/{c}/{ts}` |
| Scheduled messages | `scheduled_send` | `GET`/`POST /scheduled`, `PATCH`/`DELETE /scheduled/{id}`, `POST /scheduled/{id}/send` |
| Reminders | `reminders` | `GET`/`POST /reminders`, `POST /reminders/{id}/complete`, `POST /reminders/{id}/snooze`, `DELETE /reminders/{id}` |
| Custom emoji | `custom_emoji` | `GET /emoji`, `POST /emoji`, `DELETE /emoji/{name}` |

Shapes (lists use §6.6; creating calls take `idempotency_key`):

- Pin: `{ message, pinned_by, pinned_at }`.
- Bookmark: `{ id, title, url, emoji, position }`; create and patch take
  `title`, `url`, `emoji`, `position`.
- Saved item: `{ message, saved_at, due, state }` with `state` `open`,
  `done` or `archived`; `PUT` takes `{ due, state }`.
- Scheduled: `{ id, conversation, thread_root, content, text, post_at, failed, failure }`;
  create takes the body of `POST .../messages` plus `conversation` and
  `post_at`.
- Reminder: `{ id, text, at, recurrence, creator, user, complete, message }`
  (`complete` is a boolean);
  create takes `{ text, at, recurrence, user, message }` where `at` is a
  `ts` (the client resolves "tomorrow at 9" itself), `recurrence` is `null`,
  `daily`, `weekdays`, `weekly`, `monthly` or `yearly`, and `message` is an
  optional `{ conversation, ts }`.
- Emoji: `{ name, url, alias_for, creator }`; create takes
  `{ name, file }` or `{ name, alias_for }`.

#### 9.4.1 Kept-list rules

Where the table above is silent, servers behave as follows.

- **Pins.** `PUT` and `DELETE /conversations/{c}/pins/{ts}` answer `204`,
  need membership (`403 not_member` on a public channel, `404` on a private
  one) and `policies.can.pin` (`403`, `detail.policy` `pin`; guests lack it),
  and are idempotent: pinning what is pinned, or unpinning what is not,
  changes nothing and sends nothing. Only user and webhook messages can be
  pinned (`400` otherwise); a missing or deleted message is `404`. A
  conversation holds at most 100 pins (`413 too_large`). Pinning posts a
  system message ("X pinned a message to this conversation."); unpinning
  posts none. Both send `message_updated` (the whole message, `pinned`
  changed) and `pins_changed` to the conversation. `GET .../pins` is open to
  anyone who can read the conversation and lists pins newest first (`limit`
  default 50, at most 200, opaque `cursor`). Deleting a pinned message removes
  its pin and sends `pins_changed`. `Message.pinned` is true for every viewer
  of a pinned message; `Message.saved` is the viewer's own.
- **Bookmarks.** Members add, edit, reorder and remove bookmarks (`201` on
  create, `404` for an unknown id); readers list them. `title` is 1 to 100
  characters, `url` an `http`, `https` or `mailto` address of at most 2000
  characters without spaces, `emoji` a reaction-style emoji. Positions are
  dense from 0: a new bookmark goes last unless `position` says otherwise,
  and a `PATCH` with `position` moves it (that is the reorder). A conversation
  holds at most 100 (`413`). Every change sends `bookmarks_changed` to the
  conversation.
- **Saved due time.** A saved item with `due` and state `open` reaches its
  due time once: the owner's sockets get `saved_due` (`{ conversation, ts,
  due }`, durable, to that user only) and an activity item of type `reminder`
  is added (§9.60.1). Completing the item, deleting it, or changing or
  clearing `due` cancels the pending notice; a new `due` arms a new one. A
  `due` in the past fires at once.
- **Saved for later.** Anyone who can read a message may save it; `PUT`
  creates or updates the item and answers `200` with the Saved item (`state`
  `open` for a new one; absent `due` and `state` keep their values, `due: null`
  clears the time; an unknown `state` is `400`). `DELETE` answers `204` and is
  idempotent. A user keeps at most 1000 items (`413`). `GET /saved` takes
  `state`, `limit` (default 50, at most 200) and `cursor`, lists the newest
  saved first and leaves out items whose message is gone or whose
  conversation the user can no longer read. `saved_changed` goes only to the
  user's own sockets; deleting a message removes everyone's item for it and
  tells each owner. `has=pin` and `is=saved` of search follow these lists.
- **Custom emoji.** A `name` is 1 to 64 characters of `a-z`, `0-9`, `_`, `+`
  and `-`, written without colons in `/emoji` and with them in reactions and
  `emoji` inlines (`:name:`). `POST /emoji` answers `201` and sends
  `emoji_changed` to the workspace; guests may not add emoji. `file` is one of
  the caller's own completed uploads: PNG, GIF, JPEG or WebP, at most 256 KiB
  and 512 by 512 pixels (`413` above, `400` for another type); one file serves
  one emoji. `alias_for` names an existing custom emoji; an alias of an alias
  points at the original. A taken name is `409`. `url` is the image's content
  URL under `api_url` (an alias has its target's); every workspace member may
  download it. `DELETE /emoji/{name}` (`204`) is for the creator or an admin,
  removes the aliases of the emoji and deletes its image. `GET /emoji` lists
  by name (`limit` default 50, at most 200, `cursor`). A reaction may use any
  name of the reaction syntax, defined or not; clients show an undefined name
  as text. Avatars are served the same way: `Member.avatar_url` is the
  content URL of `avatar_file` with `?w=64`, and every workspace member may
  fetch it.
- **Scheduled messages.** `post_at` is at least 5 seconds and at most 120 days
  from now (`400`, `detail.field` `post_at`); the body is that of a post (text,
  content, `thread_root`, `broadcast`, files), and a user keeps at most 100
  (`413`). Only the author lists, edits (`PATCH` with `text`, `content` or
  `post_at`), deletes (`204`) or sends one now (`POST .../scheduled/{id}/send`,
  `201` with the posted message); others get `404`. Delivery is a normal post
  by the author at `post_at`. If it cannot be made (the conversation was
  archived, the author left it or the workspace, the account was deactivated)
  the item stays in the list with `failed: true` and `failure` in words, and
  `scheduled_changed` tells the author; it is not retried until the author
  edits it (a new `post_at` re-arms it) or deletes it. Every change, and every
  delivery, sends `scheduled_changed` to the author only.
- **Reminders.** `text` is 1 to 1000 characters and `at` a future time.
  `message` must be readable by the caller. A reminder is for the caller unless
  it names someone else (capability `reminders_for_others`): `user` (another
  member of the workspace, `404` for anyone else) or `conversation` (a channel
  the caller is in; `user` and `conversation` together are `400`). Guests may
  remind only themselves (`403`). A channel reminder is for a public or
  private channel only (a direct or group conversation is `400`) and needs
  posting rights there (`403`, `detail.policy` `post`; `409` for an archived
  channel; `404` for a private channel the caller is not in). The `message`
  of a reminder for someone else must be readable by that person, and the
  `message` of a channel reminder must be in that channel (`404` otherwise). A user keeps at most 500 open
  reminders (`413`) and sets at most 100 open ones for other people or
  channels (`413`); creating those is also rate limited per setter (`429`).
  A reminder carries `creator` (the setter) and `user` (the target); a channel
  reminder carries `conversation` and has the setter as `user`. The server
  fires it at `at`: a personal or for-someone reminder sends the target's
  sockets `reminder_due` (the whole reminder, and the client's notification)
  and `reminders_changed`; a channel reminder posts a system message "Reminder
  from @setter: text" into the channel instead (nothing is posted if the setter
  left the channel, the channel is archived or posting is no longer allowed)
  and is then complete. A reminder set for someone else, or for a channel,
  lives only while its setter is an active member of the workspace: when it
  fires after the setter was deactivated or removed it is dropped without
  reaching anyone. Deleting a channel deletes the reminders set for it,
  recurring ones included. The target lists it in `GET /reminders`, completes it
  (`POST .../complete`, `200`, idempotent), snoozes it or dismisses it
  (`DELETE`, `204`). The setter lists what they set for others with `GET
  /reminders?set=by_me` and may delete it (`DELETE`, `204`); they cannot
  complete or snooze it (`404`) and both sides get `reminders_changed`. A
  one-off reminder stays listed, not complete, until completed or deleted.
  `POST .../snooze` with `{ "at": ts }` moves it to a later time and reopens
  it. A recurring reminder moves to its next occurrence when it fires (never
  more than one firing per time, however long the server was down), on the same
  wall-clock time in the target's `tz` (UTC when unset) so a daylight saving
  change moves the instant, not the hour; `weekdays` skips Saturday and Sunday
  and `monthly` clamps to the last day of a short month. Completing a
  recurring reminder ends the series. A reminder whose target left the
  workspace is dropped when it fires.
- **Retention.** A workspace policy `retention_days` and a conversation's own
  `policies.retention_days` (which replaces the workspace value for that
  conversation; absent inherits) make the server delete messages older than
  that, with their files, pins, saved items, reactions and mention records.
  A thread root that still has newer replies stays as a tombstone. The server
  announces a purge with one `conversation_updated` per affected conversation
  and no `message_deleted` or `file_deleted` per message; clients apply the
  same retention to their own caches (§7.2), so they need no per-message
  event.
- **Archived conversations** are read-only for these lists too: editing,
  deleting (except by someone with `can.delete_any`), reacting, pinning,
  unpinning and bookmark changes are `409 conflict`; reading and search work.
- **Guests** see in `GET /members`, member lookups, member profiles and
  bootstrap `members` only people who share a conversation with them (and
  themselves); others are not listed and a profile is `404`.

### 9.5 Calls

Capability `calls`. The server coordinates the call (signalling). Audio and
video go either to a separate media server the operator configures, or, with
capability `calls_relay`, through the server's own media relay (§9.5.1). There
is no recording and no transcription. A server without a media server or a
relay does not advertise `calls`, and every call route answers `422
unsupported`.

- `POST /conversations/{c}/calls` with an optional body `{ name?, ring?,
  webinar? }` (`webinar`: §9.5.5) starts the conversation's call, or joins it when one is active (one active
  call per conversation). `201` when it started, `200` when it joined;
  the result is `{ call: Call, join: Join }`. Joining twice is harmless and
  returns a fresh `join`. The caller must be a member and the conversation
  not archived. `ring` (default `true`) rings the other members of a
  `direct` or `group` conversation; channels never ring.
- **Turning calls off (§9.60.7).** With the workspace setting `calls_enabled`
  off, or the channel's `calls_allowed` off, starting and joining answer `403
  forbidden` with `detail.policy` `calls_enabled` or `calls_allowed`. Turning
  either off ends the calls it covers (outcome `ended`).
- `POST /calls/{id}/join` returns a fresh `{ call, join }` for a call the
  user may join (a member of its conversation, call not ended); it joins the
  user if they were not in it. Joining while ringing counts as accepting.
- `POST /calls/{id}/leave`: `204`, idempotent. The call ends when its last
  participant leaves.
- `POST /calls/{id}/invite` with `{ user_ids }` (1 to 8 other people): returns
  the `Call`. Only a participant who is in the call may invite (`403`); a
  caller who cannot see the call gets `404`. Each person is rung as at the
  start of a call: they get `call_ring` (`from` is the inviter) unless they
  are in do-not-disturb, they join to accept or `decline`, and the existing
  ring deadline (30 seconds, re-armed by an invitation) marks the rest as
  missed. People already in the call or already ringing are skipped; someone
  who declined is not rung again (`409`) and a person is rung at most three
  times into one call (`409`). A person
  outside a channel or private channel is added to it first under the same
  rules as adding members (the `invite` policy decides for a private
  channel); a `direct` or `group` conversation never gains a person (`403`).
  Bounds: at most 50 invited people per call (`413`) and, per call, 10 people
  a minute (`429`).
- `POST /calls/{id}/decline`: `204`. Only for a user being rung; otherwise
  `409 conflict`. Declining in a `direct` conversation ends the call as
  "declined"; in a `group` the call goes on for the others.
- `PUT /calls/{id}/state` with `{ muted?, camera?, screen?, hand? }` (booleans,
  absent leaves a flag): `204`. Participants only. The flags are the user's
  own and are also kept, so a joiner sees them in `call.states`. At most one
  change per user and call every 500 ms: extra calls are answered `204` and
  dropped without a signal. `hand` raises or lowers a hand. With the media
  relay (`calls_relay`), turning `camera` (or `screen`) on while the call
  already has as many on as `limits.video` (`limits.screen`) is `409
  conflict`; turning one off is always accepted. A client asks here before it
  sends video, and shows a `409` as "the call is full".
- `POST /calls/{id}/reactions` with `{ emoji }`: `204`. Any current
  participant. The emoji is 1 to 64 characters with no control characters;
  an empty or overlong one is `400` with `detail.field` `emoji`. A member of
  the conversation who is not in the call is `403 forbidden`; an unknown or
  ended call, or one the caller cannot see, is `404`. The reaction is
  short-lived and never stored: the call's participants get the ephemeral
  `call_reaction` frame (`call`, `user`, `emoji`, `ts`), the sender's own
  sockets do not, like `call_state`. One person sends at most 5 reactions in
  one call, then one more every 2 seconds (5 per 10 seconds); over it is
  `429` with `retry_after_s`.
- `DELETE /calls/{id}/participants/{user}`: `204`. The person who started
  the call, a host of a webinar (§9.5.5), or a conversation manager (a conversation `manager`, or an admin,
  under the workspace setting `manage_channels`; §9.60.7), removes a
  participant. Anyone else is `403 forbidden`. An unknown or ended call, or a
  person not in the call, is `404`. The removed person leaves with the
  effects of `POST /calls/{id}/leave` (a `call_updated` to the conversation,
  the call ending when they were its last participant) and their media
  sessions close at once (§9.5.1, close code `4023`). The conversation also
  gets `call_participant_removed` (`conversation`, `call_id`, `user`, `by`).
  They may be rung or join again afterwards, like anyone else.
- `GET /calls` lists active calls in conversations the user is in.
  `GET /calls/{id}` returns one call (members only, ended calls too).
- Call: `{ id, conversation, started, created_by, participants: [user ids],
  is_direct, name, ended?, ringing: [user ids], states: { user: { muted,
  camera, screen, hand } }, message? }`. `participants` are the people in the
  call now. `ringing` are the people still being rung. `message` is the `ts`
  of the call's message in the conversation. `kind` is `meeting` or
  `webinar`; a webinar also has `webinar`, and its `participants`, `ringing`
  and `states` cover the stage only (§9.5.5).
- Join, for an external media server: `{ url, token, expires,
  allowed_origins }`. `url` is a join page or a media-server address on any
  host. `token` is short-lived (a few minutes), valid for this call only, and
  is handed to the call surface in memory (a fragment or a post-message),
  never as a query parameter. The client's call surface allows exactly
  `allowed_origins`.
- Join, for the relay (`calls_relay`): `{ expires, transports, limits }`. The
  fields `url`, `token` and `allowed_origins` are absent: a native client
  needs no web origin. `transports` is a list of `{ kind, url, ticket }` in
  order of preference, `kind` being `webtransport` or `websocket`. A
  `webtransport` entry is present only when the operator configured it; a
  `websocket` entry is always last, so the client tries WebTransport first and
  falls back within two seconds. `expires` is when the tickets stop working.
  `limits` is `{ max_bitrate_kbps, video, screen }`: the most a sender may send
  (audio, video and screen together), and the cameras and screen shares the
  call takes at once. A client treats an unknown `kind` as absent. `role`
  (capability `call_webinars`, §9.5.5) is the joiner's role: `host`,
  `panelist` or `attendee`, `panelist` in a meeting.

Rules.

- **Message.** Starting a call posts a `system` message in the conversation
  ("<name> started a call") and records `message` on the call. When the call
  ends the same message is updated with the outcome: its duration and
  participants ("Call ended, 12 min, with A and B"), "Call declined" or
  "Missed call". It is announced with `message_updated`.
- **Ringing.** Each rung user gets `call_ring` (only they). Their ring ends
  after 30 seconds, when they accept (join) or decline, or when the call ends,
  and they get `call_ring_cancelled`. A ring that ends without an answer is a
  **missed call**: the user's mention count for the conversation goes up by
  one (the call message counts as a mention of them, with the usual
  `mentions_changed`) until they read it. A user in do-not-disturb (§9.1) is not
  rung (no `call_ring`) but the miss is still recorded.
- **Ending.** A call ends when its last participant leaves, when a direct call
  is declined, when everyone rung has answered or missed it and the caller is
  alone for longer than the idle deadline (5 minutes), or when the
  conversation is deleted or the last participant is removed from it.
  Ending sends `call_ended` and cancels any ring.
- **Events.** `call_started` (the whole call), `call_updated` (the whole
  call: someone joined, left, was rung or answered), `call_ended`, all to the
  conversation's members; `call_ring` and `call_ring_cancelled` to the rung
  user only; `call_participant_removed` to the conversation's members when
  someone removes a participant. Flag changes are the ephemeral `call_state`
  frame (`call`, `conversation`, `user`, `muted`, `camera`, `screen`, `hand`)
  to the call's conversation members except the sender, and reactions the
  ephemeral `call_reaction` frame (`call`, `user`, `emoji`, `ts`) to the
  call's participants except the sender. Clients that do not know the type
  ignore it (R5).
- **Built-in room token.** A server that brokers a media server it shares a
  secret with mints an HS256 token: header `{"alg":"HS256","typ":"JWT"}`,
  claims `iss`, `sub` (the user id), `iat`, `nbf`, `exp` (at most 5 minutes
  after `iat`), `room` (an unguessable name made for the call, not its id)
  and `grants` `{ room_join: true, room: <same name>, can_publish,
  can_subscribe: true }`. The token names no other room.

#### 9.5.1 The media relay (`calls_relay`)

Capability `calls_relay` (always with `calls`). The server forwards the media
of one call between its participants, in the wire format of the open source
project videocall-rs (`videocall-types`, protocol buffers: a `PacketWrapper`
holding `MediaPacket`, `MeetingPacket` and the other packet types; the
server builds on `videocall-types` 9.0.0, whose protocol buffers are those of
8.0.0 byte for byte: version 9 only adds display-name validation helpers
the relay does not use, so clients and servers on either version interoperate). The
server reads media unless the call runs **end-to-end encryption**
(§9.5.3), and media is encrypted in transit (TLS 1.3 on both transports).
No media is stored.

- **Tickets.** Each entry of `join.transports` carries a ticket: opaque,
  random, single use, valid for sixty seconds, bound to the call, the person
  and the device (the session or token the join was made with). Tickets are
  issued only to a current participant of a call that has not ended, and
  checked again when spent: a person who left in the meantime is refused. A
  ticket spent, expired, unknown or presented for another call is refused with
  close code `4020`.
- **WebSocket.** `GET /v1/media/{call}` (no `Authorization` header; the ticket
  is the credential), upgraded to a WebSocket. The first message is the ticket
  as text. A browser library that cannot send one puts it in the address
  (`?ticket=`); the server never logs the query string of this route. A
  request with an `Origin` header other than the server's own is `403`. Every
  later message is one binary packet. Media over TCP suffers under loss: it
  is the fallback.
- **WebTransport.** HTTP/3 over QUIC at the address of the `webtransport`
  entry, path `/v1/media/{call}`, with a certificate the client trusts. The
  ticket travels in the address (`?ticket=`) or in the first one-way stream.
  The server sends each packet on its own one-way stream. A client sends each
  packet on its own one-way stream or, when small, as a datagram; it has at
  most 16 streams open at once.
- **The first packets.** The server sends `SESSION_ASSIGNED` (the session id),
  then `MEETING` packets (`PARTICIPANT_JOINED` for each person already there;
  later `PARTICIPANT_JOINED`, `PARTICIPANT_LEFT` and `MEETING_ENDED`, with
  the person in `target_user_id`) so a browser library sees the same
  events as the event socket.
- **What the server does to every packet from a client.** It stamps `user_id`
  and `session_id` with who really sent it. A packet whose claimed sender is
  someone else is dropped. Dropped too: media from a person without the right
  to publish (or to share a screen), packets only the server sends
  (`CONGESTION`, `SESSION_ASSIGNED`, `MEETING`), key exchange (`RSA_PUB_KEY`,
  `AES_KEY`), `CONNECTION` and `HEALTH` (for the server, not the others),
  `DIAGNOSTICS`, packets that do not parse and types it does not know, an
  `AUDIO` media packet over 8 KiB and a `HEARTBEAT` over 4 KiB. Keyframe
  requests are forwarded to the person they name, at most two a second per
  session; one that names nobody in the call is dropped, and what is
  forwarded carries only the target (`user_id`) and the stream (`data`,
  `VIDEO` or `SCREEN`, else empty).
  Round-trip probes (`RTT`) are answered to the sender and not forwarded. A
  packet over the size limit closes the session with `4022`.
- **Limits** (`media.*` configuration; defaults, and the hard caps in
  brackets): 50 people in a call (100), 9 senders of video at once (16), 2
  screen shares (4), 3 media sessions per person (3, one per device; a new
  session of the same device replaces the old one), 2,500 kbit/s per sender
  for audio, video and screen together (8,000), packets of 1 MiB (4 MiB).
  What a sender sends over its bitrate, or over the cap of its call or its
  organisation when the operator set one, is dropped, video before audio. A
  video sender is counted from its first video packet until its heartbeat says
  its camera is off. The sessions of one person share the per-sender bitrate,
  and the sessions from one client address share ten times it. Audio and
  heartbeats are dropped last, but past one second's worth of debt they are
  dropped too. A person or a call over a limit is refused with `4021`.
- **Joins and tickets.** Starting or joining a call is limited to 10 a minute
  per person and 100 a minute per call (`429` with `retry_after_s`). One
  organisation has at most 2,000 tickets waiting (`503` beyond that).
- **WebTransport before the ticket.** The server validates the client's
  address with a QUIC retry, takes at most 8 such connections per address
  (256 in all) and refuses more, reads only the first one-way stream (at most
  256 bytes) and accepts nothing else until the ticket is spent.
- **Slow receivers.** Each session has an outgoing queue of 64 packets. A
  packet for a full queue is dropped for that receiver only; after five drops
  in a second the server sends the sender a `CONGESTION` packet (`user_id` the
  receiver, `session_id` the sender's session), at most once a second, so its
  rate control steps down. Nothing waits on a slow receiver and the queue
  never grows.
- **Presence in the call is the truth.** A person whose last media session has
  been gone for twenty seconds has left the call, with the effects of `POST
  /calls/{id}/leave`; coming back with a new ticket inside the twenty seconds
  cancels it. A call with no one left ends.
- **End of access.** Leaving the call, being removed from the call or its
  conversation, the end of the call, deactivation of the account and the end
  of the session or token the media was opened with close the media sessions
  at once, with `4023` (left, removed or ended) or `4003` (account or
  session ended). The server also checks the access behind each open media
  connection again, normally within 60 seconds, and closes it with `4003` when
  the session, the account or the membership has ended, so a revocation made
  elsewhere ends the media of a device without an event socket too. While the
  check cannot be answered (a storage failure) the call goes on; the connection
  closes within about 20 seconds after it. An access token that only expired
  does not end a call. Guests from a link are not part of this check. The relay does not enforce the `muted` flag: mute is a
  request the clients honour.
- **Reactions stay on the event socket.** The wire format of `videocall-types`
  7.0.0 has no reaction or emoji packet (the packet types are media, key
  exchange, connection, diagnostics, health, meeting, session assignment and
  congestion), so the relay adds none: a reaction reaches the participants as
  the ephemeral `call_reaction` frame of §9.5 and nowhere else.
- **Guest links.** They are §9.5.2, served by this relay.
- **Webinars.** A session carries its person's role (§9.5.5): an attendee's
  media, heartbeats and control packets are dropped, attendees are never
  announced in `MEETING` packets and never cause `CONGESTION`, the
  audience's keyframe requests are coalesced, and a role change applies to
  live sessions at once. Attendees have their own limit,
  `media.webinar_attendees`.

Close codes of the media socket: `4003` access ended, `4010` server going
away, `4020` ticket refused, `4021` limit reached, `4022` packet too large,
`4023` left or removed or call ended.

#### 9.5.2 Guests from a link (`call_guests`)

Capability `call_guests`, advertised only when the built-in relay carries the
media (it is `calls_relay`'s companion) and the server has the join page that
`<public_url>/call/<code>` serves; without either, the routes below and the
link routes answer `422 unsupported`. A guest has no account: no bearer
token, no workspace membership, and no route of this document except the two
below. The workspace has two settings: `call_guest_links` (`off`, `admins` or
`members`, default `members`) decides who may create links, and
`call_guest_screen` (default `true`) decides whether an admitted guest may
share a screen.

- **A link.** `POST /v1/workspaces/{w}/calls/{id}/guest-links` with no body,
  by a person in the call, returns `201` with
  `{ id, url, expires, max_uses }`. `url` is `<public_url>/call/<code>`, and
  the code is 128 random bits in base64url. The server stores only the
  code's SHA-256, so the code appears once, in this answer. `expires` is the
  earlier of the call's end and 24 hours after creation, and `max_uses` is
  10. A person in the conversation but not in the call is `403 forbidden`;
  the setting forbids it with `403 forbidden` and `detail.policy`
  `call_guest_links`; an unknown or ended call, or one the caller cannot
  see, is `404`.
- `GET /v1/workspaces/{w}/calls/{id}/guest-links` lists the call's links as
  `{ items: [{ id, created, expires, uses, max_uses, revoked }], next_cursor }`;
  never a code or an address. `DELETE
  /v1/workspaces/{w}/calls/{id}/guest-links/{link}` revokes one (`204`;
  `404` for an unknown or already revoked link). A revoked, expired, used-up
  or call-ended link is not found by the guest route.
- **A guest arrives.** `POST /v1/call-guests/{code}` with
  `{ display_name }` needs no account and returns `201` with
  `{ guest_id, guest_secret }`. The display name is 1 to 80 characters after
  trimming and without control characters (`400`, `detail.field`
  `display_name`); clients always show "(guest)" beside it. `guest_secret`
  is 256 random bits in base64url, stored as its SHA-256 and valid only for
  this guest. Every use of a link creates one guest and counts as one use.
  Unknown, expired, revoked or exhausted codes are `404` with the same body,
  after a constant-time comparison of hashes.
- **The guest socket.** The guest opens `GET /v1/call-guests/socket` (a
  WebSocket, no bearer token) and sends `{ guest_secret }` as its first text
  frame within ten seconds. The server then pushes text frames:
  `{ "type": "waiting", call, guest, display_name }`,
  `{ "type": "admitted", call, guest, transports, limits, expires, role?,
  qa? }` (`role` and `qa` in a webinar only, §9.5.5) where
  `transports` and `limits` are as in §9.5.1 and the tickets belong to the
  identity `guest:<guest_id>`, `{ "type": "denied", call, guest }`,
  `{ "type": "removed", call, guest }`, `{ "type": "ended", call, guest }`
  and `{ "type": "participants", call, participants }` with
  `participants: [{ user, display_name, guest }]`. The `user` field is the
  relay's media identity (`guest:<guest_id>` for a guest), so a browser can
  label the streams it receives; no other data about a person is sent. The
  guest sends nothing else (in a webinar, also the audience frames of
  §9.5.5). A wrong secret closes the socket with `4003`;
  `denied` closes with `4003`; `removed` and `ended` close with `4023`.
- **Admission.** Every person in the call gets the durable event
  `call_guest_waiting` (`call`, `guest`, `display_name`). Any person in the
  call admits or denies: `POST
  /v1/workspaces/{w}/calls/{id}/guests/{g}/admit` and `/deny`, both `204`.
  An admission sends `call_guest_admitted` (`call`, `guest`) to the people in
  the call and `admitted` with fresh tickets to the guest's socket; a
  denial sends `call_guest_left` and `denied`. A guest nobody decides within
  two minutes is denied by one deadline the server sleeps until. A guest
  already decided, or not of this call, is `404`.
- **Removal and the end.** `DELETE
  /v1/workspaces/{w}/calls/{id}/guests/{g}` by a person in the call: `204`,
  `call_guest_left`, and the guest's socket and media sessions close at once
  with `4023`. Guests never keep a call alive: when its last member leaves
  the call ends, every guest socket gets `ended` and closes with `4023`, and
  its media ends. A guest whose media is gone for the twenty seconds of
  §9.5.1 has left: `call_guest_left`, and its socket is closed.
- **What a guest sees.** The names in `participants`, and the audio, video
  and (with `call_guest_screen`) screen of the call. No messages, files,
  call chat, notes, directory, other calls or event socket: the guest secret
  is not a bearer token for any other route.
- **Limits.** The guest entry route is rate limited per client address and
  per link. More than 20 failed code guesses from one address in ten minutes
  locks that address out of this organisation's guest entry for ten
  minutes, answering `429 rate_limited` with `retry_after_s`; the socket
  handshake is rate limited per address too. A call has at most 20 usable
  links (not revoked, expired or used up) and 25 live guests (waiting or
  admitted) at once (a webinar counts its guests toward its audience
  instead, §9.5.5): one more link, or one more guest at the entry route,
  is `409 conflict` with `detail.limit` `guest_links` or `guests`. The
  guest socket takes messages and frames of at most 8 KiB (larger closes
  it) and, after the hello, a burst of ten frames then one every two
  seconds (pings count); over that it closes with `1008`. A server holds
  at most 4096 guest sockets, 256 per organisation; over either the
  socket closes with `4021`.
- **Data.** `call_guest_links` (id, call, code hash, creator, created,
  expires, uses, max_uses, revoked) and `call_guests` (id, call, link,
  display name, secret hash, state, admitted by, created), both removed with
  the call, its conversation or its workspace, like the call's other rows.
  Nothing about a guest's media is stored.


#### 9.5.3 End-to-end encryption of call media (`call_e2ee`)

Capability `call_e2ee`, advertised with `calls_relay`. The relay of §9.5.1
carries the media, but its audio, video, screen and heartbeat payloads are
encrypted on the sender's device and decrypted on the receivers' devices
with keys the server never sees (design D). The server is the MLS delivery
service of RFC 9750: it orders commits and holds no key. There is no
setting to turn this off, on the client or the server.

- **What is stored.** Each member device registers one public key, its call
  identity key (an Ed25519 public key, 32 bytes, base64url), once:
  `PUT /v1/devices/current/call-identity` with `{ public_key }` is `204`.
  Setting the same key again is `204`; a different key for a device that
  already has one is `409 conflict`: the person signs out and in again as a
  new device. A key that is not 32 bytes of base64url is `400
  invalid_request` with `detail.field` `public_key`. The item of `GET
  /v1/devices` for that device carries `call_identity`. Nothing else about a
  call's keys is stored: the group, its epoch, its commits and its pending
  key packages live in memory and go when the call ends or the server
  restarts.
- **Joining a group.** `POST /calls/{id}/join` and `POST
  /conversations/{c}/calls` take an optional `e2ee` object:
  `{ suite, group_id?, epoch?, create? }`. `suite` is
  `"mls1-0x0001+sframe-0x0004"` (MLS `0x0001`, SFrame `0x0004`); any other
  is `400 invalid_request` with `detail.field` `suite`, never a downgrade.
  `group_id` (16 bytes, base64url) and `epoch` are what the device knows;
  `create` says no device has created the group yet. The server creates the
  group the first time a participant joins with `e2ee`, with a random group
  id and epoch 0 and that device alone, and returns it in the answer's
  `join.e2ee` as `{ suite, group_id, epoch }`; later joins get the same
  group and the current epoch. A call through an external media server has
  no `e2ee` object and no group.
- **The roster.** `Call` gains `roster: [{ user, device, identity_key }]`:
  every member device in the group and every admitted guest, as
  `guest:<guest id>` for both `user` and `device`, with its call identity
  key (`identity_key` is absent until a device has registered one). It is
  on every call object, so `call_started`, `call_updated` and `GET
  /calls/{id}` carry it; a device that joins the group without changing who
  is in the call also causes a `call_updated`.
- **Creating the group explicitly.** `POST
  /v1/workspaces/{w}/calls/{id}/e2ee/group` with `{ group_id }` is `204`
  when this device is the group's creator and confirms it (epoch 0, alone
  in it), and `409 conflict` with `detail.epoch` (the current epoch) when
  another device won the race. The loser sends a key package instead and is
  added by a member's commit.
- **Resetting an orphaned group.** The same route with `{ group_id,
  replaces }`, where `replaces` is the group id the caller holds and
  `group_id` a fresh one, replaces a group no device can apply the commits
  of (the server took a commit that nobody applied, so every device waits
  for a Welcome that cannot come). It is `204` only when the group is
  orphaned: `replaces` is the current group id, `group_id` is another id,
  and the caller and every other member device (a webinar attendee does not
  count) except the author of the last accepted commit have a key package
  pending that has not expired. Otherwise it is `409 conflict` with
  `detail.epoch`, as for a lost race. A reset makes the caller the creator
  of the new group at epoch 0, drops the commits kept and the caller's own
  pending key package, keeps the roster and the other members' pending key
  packages, and sends `call_e2ee_group` to every other member device and a
  fresh `admitted` frame (with the new `e2ee`) to every admitted guest,
  whose pending key package is dropped; the caller receives the kept key
  packages again as `call_e2ee_key_package` frames and Welcomes the devices
  in a commit. Repeating the claim with the same `group_id` is `204`; a
  second claim of the old group is `409`. A webinar attendee never claims a
  reset: its claim is `409`. The server also wants the group quiet: a reset is
  `409` unless the group accepted no commit (and was not created) in the last
  10 seconds, and unless the caller's pending key package has waited at least
  10 seconds (a package replaced by a newer one keeps its first arrival time;
  its sixty seconds run from the newest). Expired key packages, guests'
  included, are dropped before the rule is checked, and a device that posts an
  accepted commit loses its own pending package. Clients wait a little longer
  than that (the desktop client waits 12 s) before claiming.
- **Key packages.** `POST /v1/workspaces/{w}/calls/{id}/e2ee/key-packages`
  with `{ key_package }` (an MLS KeyPackage in an `MLSMessage`, wire format
  `mls_key_package` (`5`), serialised and base64url; a bare KeyPackage is
  refused) is `202`.
  The caller must be a current participant of the call and a device in its
  group. The server parses the KeyPackage (§9.5.3.1): its basic credential's identity must be `<user id>/<device
  id>` and its signature key the device's call identity key; another
  credential or a malformed package is `400 invalid_request` with
  `detail.field` `key_package`. The server passes it to the group's other
  member devices as the ephemeral `call_e2ee_key_package` frame. One
  package is pending per device per call and a new one replaces it; it is
  dropped after sixty seconds if no commit welcomes it.
- **Commits.** `POST /v1/workspaces/{w}/calls/{id}/e2ee/commits` with
  `{ epoch, commit, welcome?, welcome_to? }` is `204` when accepted. Only a
  device in the group (never a guest) may commit. `commit` is a serialised
  MLS message (base64url) carrying a private commit; its clear header must
  name this call's group, the same epoch and the content type commit, else
  `400 invalid_request` with `detail.field` `commit`. The server accepts it
  only when `epoch` is the group's current epoch and then increments it, a
  compare-and-set in memory; a second commit for the same epoch is `409
  conflict` with `detail.epoch` (the current epoch), and its author drops
  the commit and applies the winner. The accepted commit goes to every
  device in the group except its author as the ephemeral `call_e2ee_commit`
  frame (`epoch` is the epoch the commit was made in). With `welcome`
  (base64url), `welcome_to` names the devices (`de_...`) and guests
  (`guest:<id>`) it is for; each gets the ephemeral `call_e2ee_welcome`
  frame, and those on the roster are no longer pending. Unknown names are
  ignored. A device's pending key package is dropped when its Welcome is
  accepted.
- **Fetching commits.** `GET
  /v1/workspaces/{w}/calls/{id}/e2ee/commits?after={epoch}` returns `{
  commits: [{ epoch, commit }] }` from memory: the accepted commits made in
  `after` or any later epoch, so a device at epoch `after` can apply them in
  order. When `after` is older than the ones kept (the last sixteen per
  call), it is `410 gone`; the device joins again with a new key package.
  Only a device in the group may ask. The page also carries `group_id` (the
  current group id, base64url; omitted by an older server), so a device that
  missed `call_e2ee_group` learns the new group from a fetch: a page that
  names another group than the device holds means the group was reset. An
  `after` newer than the group's epoch returns an empty page that still names
  the group.
- **Frames on the event socket.** Four ephemeral frames, addressed to the
  event sockets of the devices named, with no `seq` and never replayed:
  `call_e2ee_key_package` (`call`, `user`, `device`, `key_package`, and
  `identity_key` for a webinar attendee, §9.5.5) to the group's other member
  devices, `call_e2ee_commit` (`call`, `epoch`,
  `commit`) to every device in the group except its author, and
  `call_e2ee_welcome` (`call`, `epoch`, `welcome`) to the devices it names,
  and `call_e2ee_group` (`call`, `group_id`) to the member devices that did
  not claim a reset group.
  A device with no open socket misses the frame; the group state and the
  commits fetch cover it. Clients that do not know these types ignore them
  (R5).
- **Guests.** A guest's credential is `guest:<guest id>`; it has no
  identity record and its per-call key is the signature key of the key
  package it sends. After `waiting`, a guest may send one kind of frame,
  `{ "type": "key_package", "key_package" }`; a credential other than its
  own, or a malformed package, closes its socket with `4003`, and so does a
  package for a call that has no group (the guest page therefore sends it
  only once `admitted` carries `e2ee`). A guest has no commits fetch: when it
  sees an epoch gap, a commit it cannot apply, or its socket was reopened, it
  sends a new key package of the same per-call key (at most 5 a minute, like
  members), which reaches the members as before; the committer removes the
  guest's old leaf in one commit, then adds the new package in the next
  (openmls refuses a second leaf with the same signature key). A sixth
  package within a minute closes the socket with `1008`. The package
  is held (for the two minutes a guest may wait) and reaches the members
  only when a member admits the guest
  (`call_e2ee_key_package` with `user` and `device` `guest:<guest id>`), and
  the guest then joins the roster; a denied guest never reaches them. The
  guest's `admitted` frame gains the `e2ee` object of §9.5.3. Commits reach
  an admitted guest's socket as `{ "type": "e2ee_commit", call, epoch,
  commit }` and welcomes as `{ "type": "e2ee_welcome", call, epoch,
  welcome }`. A guest never commits and never sees other key packages.
- **Webinars.** Attendees are passive members, key packages of attendees
  go to the stage only with `identity_key` in the frame, the roster on the
  Call is the stage's, and a Welcome may be 1 MiB (§9.5.5).
- **Limits.** A key package is at most 4 KiB, a commit 64 KiB and a welcome
  256 KiB (1 MiB in a webinar, §9.5.5) (decoded; over is `413 too_large` with `detail.field` naming it).
  At most 10 commits a second per device and call, and 10 accepted commits
  a second per call (only a commit that wins the epoch's compare-and-set
  counts), then `429 rate_limited` with `retry_after_s`; at most 5 key
  packages a minute per device and call. The server keeps the last 16
  commits per call within 256 KiB (older ones go first, and a fetch after
  them is `410 gone`), and drops a member's pending key package after 60
  seconds and a waiting guest's after the two minutes it may wait. A group
  has at most 1024 roster entries. The server holds at most 4096 groups and
  256 MiB of commits and pending key packages, and one organisation at most
  256 groups and 32 MiB; over any of them a new group, commit or key
  package is `503 unavailable` (a key package first replaces the call's
  oldest pending one when that makes room).
- **Devices that go.** A device that is signed out or revoked leaves the
  roster of every group of its organisation at once, even when its person
  stays in the call, and the call is announced again (`call_updated`) so a
  member commits its removal.
- **Errors.** A key distribution route needs the built-in relay (`422
  unsupported` otherwise), a workspace member and a current participant of
  a call that has not ended (`404` for a call the caller cannot see, `403`
  for a conversation member who is not in it). `409 conflict` is also used
  when the call has no encrypted group yet.
- **The relay.** With a group on the call, the relay of §9.5.1 drops an
  `AUDIO`, `VIDEO`, `SCREEN` or `HEARTBEAT` packet whose `MediaPacket.data`
  does not start with a well-formed SFrame header and carry at least a
  tag's worth of ciphertext: an old or broken client cannot send readable
  media. The relay never reads `MediaPacket.data` and needs no key, epoch or
  KID layout; frames it forwards are byte for byte the sender's.
- **Restarts.** Group state is in memory only. A server restart mid-call
  makes the next join create a new group, with a new id and epoch 0; devices
  get the new group in the join answer.

#### 9.5.3.1 What the server parses

Two hand-written parsers on the TLS presentation language of RFC 9420; no
MLS library runs on the server, and no MLS signature is checked (clients
check those). Anything that does not parse is `400 invalid_request`.

- The clear header of an `MLSMessage` (RFC 9420 section 6): protocol version
  `1`, wire format `mls_private_message` (`2`), the group id, the epoch, the
  content type (`commit`, `3`), then the private message's three vectors
  (`authenticated_data`, `encrypted_sender_data`, `ciphertext`) and no
  trailing bytes; the ciphertext is at least a 16-byte tag. Vector lengths
  must use the shortest encoding.
- An `MLSMessage` carrying a KeyPackage (RFC 9420 sections 6, 10 and 7.2),
  read to its end: protocol version `1`, wire format `mls_key_package`
  (`5`), the KeyPackage's version (`1`, as the message's) and cipher suite
  (`0x0001`), the init key, the leaf's encryption key and signature key (32
  bytes each in that suite), a credential of type `basic` (a uint16,
  `0x0001`) with a non-empty identity, the five capability lists (uint16
  values), the leaf source `key_package` (`1`) with its lifetime, the leaf's
  extensions, its signature, the KeyPackage's extensions and signature, and
  no trailing bytes. The identity and the signature key are kept; the
  signatures and the lifetime are left to the clients.
- A commit is always a private message: clients use openmls's pure
  ciphertext wire format policy, so the server never needs to read a
  `PublicMessage`. A Welcome is passed on unparsed.
- For the relay, the SFrame header (RFC 9605 section 4.3): the config byte,
  the KID and counter with their shortest encoding, and a tag's worth of
  bytes after the header.

#### 9.5.4 Pointers and remote control (`call_control`)

Capability `call_control`, advertised with `calls_relay` and `call_e2ee`.
While someone shares their screen in a relay call, the members watching it
can point at it, and one of them can control the sharer's computer once the
sharer allows it (design `docs/specs/2026-11-28-call-remote-control-design.md`).
Every event travels as a sealed packet over the relay of §9.5.1. The server
reads none of it.

- **The packet.** A `MEDIA` packet whose `MediaPacket.media_type` is the raw
  value **64** (control), outside the enum of `videocall-types` 9.0.0, whose
  clients drop it as an unknown type. `MediaPacket.data` is an SFrame frame
  sealed like media (§9.5.3) under the stream context **4** (control) in its
  KID: `KID = (context << (S + E)) | (leaf_index << E) | (epoch mod 2^E)`,
  where contexts 0 to 3 are audio, video, screen and heartbeat. The plaintext
  is one event, at most 512 bytes; the sealed `data` is at most 600 bytes.
- **Sealed only.** The relay drops a control packet whose `data` is not a
  well-formed SFrame frame (§9.5.3.1) in every call, encrypted or not: there
  is no plain control.
- **Members only.** A control packet from a guest is dropped, and none is
  ever delivered to a guest's session.
- **Unicast.** A packet whose `MediaPacket.user_id` names a user id goes to
  that member's sessions in the call only (`Request`, `Cancel`, `Deny`,
  `Input`). A target that is not a member in the call, a guest or the
  sender itself is dropped. Without a target the packet goes to every
  member session except the sending one. What is forwarded carries the
  sender's user id in both `PacketWrapper.user_id` and `MediaPacket.user_id`
  (the target is replaced) and the sender's sealed `data` byte for byte;
  nothing else the sender put in the packet is passed on. A sender therefore
  leaves every other field of the media packet at its default (no
  `timestamp`): the AAD (§9.5.3) covers them, so a value there would not
  open at the receiver.
- **Limits.** A control packet over 1 KiB (`PacketWrapper.data`) is dropped.
  One person sends at most 60 control packets a second, all their sessions
  together, with a burst of 120; over it they are dropped.
- **Authenticated senders.** The relay's `user_id` only routes. A receiver
  acts only on an event whose SFrame KID names the MLS leaf of the member it
  expects: the sharer it asked, or the person it granted control. An event
  that does not open, or opens under another leaf, is dropped. The server
  can drop or delay these packets but cannot read or forge them.
- **The events.** One event per packet, in this encoding: a version byte
  (`1`), a tag byte, then the fields in table order; integers little-endian,
  strings as a `u8` length and UTF-8 bytes. A receiver drops an unknown
  version or tag. Coordinates `x`, `y` are fractions of the shared frame in
  `0..=65535` (`u16`).

  | Event | From | To | Fields |
  |---|---|---|---|
  | `Pointer` | any member watching a share | everyone | `share` (sharer user id), `x`, `y`, `visible` |
  | `Request` | viewer | sharer | `share` |
  | `Cancel` | viewer | sharer | `share` |
  | `Grant` | sharer | everyone | `to` (user id), `grant_id` (random u64) |
  | `Deny` | sharer | requester | `to` |
  | `Revoke` | sharer | everyone | `grant_id`, `reason` (`stopped`, `local_shortcut`, `share_ended`, `left`, `timeout`) |
  | `Release` | controller | everyone | `grant_id` |
  | `State` | sharer, once a second while sharing | everyone | `controller` (user id or none), `grant_id`, `accepting_requests`, `paused` |
  | `Input` | controller | sharer | `grant_id`, `seq` (u32), one of `Move{x,y}`, `Down{button,x,y,clicks}`, `Up{button,x,y}`, `Scroll{dx,dy,x,y}`, `Key{down,code,mods}`, `Text{s}` (at most 64 characters) |

  `State` makes the state converge after a loss or a late join; a
  controller whose `grant_id` is no longer the sharer's stops. `Key.code` is
  a platform-neutral key name and `mods` a bit set (shift 1, ctrl 2, alt 4,
  cmd 8, fn 16). The sharer drops an `Input` whose `seq` is not newer than
  the last one applied for that grant. `Pointer` is sent at most 30 times a
  second and only on change, plus one `visible: false` when the pointer
  leaves the shared screen; a move the limit holds back is not lost: the
  newest one goes as soon as the limit allows.
- **The sharer's machine.** The sharer's own mouse or keyboard pauses remote
  input for 750 ms (dropped, not queued); `State.paused` is true meanwhile,
  sent at once when the pause starts and ends, so the controller can show it.
  A button held down by the controller with no `Input` for 2 s is let go. A
  controller who sends nothing (no `Input`, no `Pointer`) for 10 minutes loses
  the grant (`Revoke`, `timeout`).
- **Consent.** Nothing is injected without an explicit Allow by the sharer
  for that person in that share; a grant ends with the share, the call, a
  leave or a rejoin.

#### 9.5.5 Webinars (`call_webinars`)

Capability `call_webinars`, advertised with `calls_relay` and `call_e2ee`. A
webinar is a call of a channel with a **stage** (hosts and panelists, who
speak, show video and share screens as in any call) and an **audience**
(attendees, who watch and listen). Design
`docs/specs/2026-11-29-call-webinars-design.md`. Without the capability the
`webinar` start body and every route of this section answer `422
unsupported`.

- **Roles.** `host`, `panelist` and `attendee`. Hosts are the person who
  started the webinar and anyone a host makes a host; panelists are on the
  stage; everyone else in the call is an attendee. A guest can be a
  panelist, never a host. In a meeting every person is a `panelist`.

  | | host | panelist | attendee | guest attendee |
  |---|---|---|---|---|
  | audio, video | yes | yes | no | no |
  | screen | yes | yes | no | no (on stage, under `call_guest_screen`) |
  | in `participants`, `states`, `roster` | yes | yes | no (counted) | no (counted) |
  | hand, reactions, ask and vote | yes | yes | yes | yes |
  | answer and dismiss questions, attendee list | yes | yes | no | no |
  | roles, removing people, guest links, admission | yes | no | no | no |
  | pointers and remote control (§9.5.4), commits (§9.5.3) | yes | yes | no | no |
- **Starting.** `POST /conversations/{c}/calls` takes `webinar: { panelists?,
  hosts?, qa? }`: `panelists` at most 49 and `hosts` at most 9 user ids,
  each a member of the conversation (the starter and duplicates are left
  out), `qa` default `true`. Otherwise `400 invalid_request` with
  `detail.field` `webinar`, as for a conversation that is not a `channel` or
  `private` channel. The workspace setting `call_webinars` (`off`, `admins`,
  `managers`, `members`; default `managers`: conversation managers and
  admins, under `manage_channels`) decides who may start one; otherwise `403
  forbidden` with `detail.policy` `call_webinars`. A webinar never rings the
  channel: the people named get `call_ring` (`from` the starter, with the
  ring deadline of §9.5) and join on the stage. The starter's answer has
  `join.role` `host`. Starting a webinar while a call is active in the
  conversation is `409 conflict`; a plain start or join of a conversation
  whose active call is a webinar joins the webinar. The call's message says
  "<name> started a webinar".
- **Joining.** `POST /calls/{id}/join` (or the conversation route): a person
  with a stage role (named at the start or given one since) joins on the
  stage; everyone else joins as an attendee. An attendee joining past
  `media.webinar_attendees` (members and guests together) is `409 conflict`
  with `detail.limit` `attendees`. An attendee's join answer has tickets
  whose rights send nothing (§9.5.1 below). The per-call join limit of
  §9.5.1 (100 a minute) is, for a webinar, as many a minute as the webinar
  holds (`media.webinar_attendees` plus `media.max_people`).
- **The Call.** `kind` is `"meeting"` or `"webinar"`, on every call. A
  webinar has `webinar: { roles: { <user id or guest:<id>>: "host" |
  "panelist" }, attendees, hands, qa }`; `roles` lists every stage role,
  also of people not in the call now; `attendees` counts the attendees in
  the call now (members and admitted guests) and `hands` the raised hands
  among them. `participants`, `ringing`, `states` and `roster` cover the
  stage only.
- **Join.** `join.role` is `host`, `panelist` or `attendee`, and `panelist`
  for everyone in a meeting.
- **The audience frame.** An attendee joining, leaving, being removed or
  raising or lowering a hand sends no `call_updated`. The conversation's
  members get the ephemeral `call_audience` frame (`call`, `conversation`,
  `attendees`, `hands`) instead, at most once a second per call and only
  when a number changed; the server sleeps until a call may send again,
  nothing ticks. `GET /calls/{id}` always has the current numbers. Nobody
  sees who is in the audience but the stage (`GET /calls/{id}/attendees`).
- **Roles.** `PUT /calls/{id}/roles/{user}` with `{ role }` (`host`,
  `panelist`, `attendee`) is `204`. `user` is a user id or `guest:<guest
  id>` in the call now (`404` otherwise); the caller must be in the call
  (`403`). A host may set any role; a panelist may set only their own, to
  `attendee`; a conversation manager (or an admin under `manage_channels`)
  in the call may set their own to `host`; anyone else is `403 forbidden`.
  `host` for a guest, or a role that is none of the three, is `400
  invalid_request` with `detail.field` `role`. Demoting the last host (of
  `webinar.roles`) is `409 conflict` with `detail.reason` `last_host`;
  bringing an attendee on stage when the stage holds `media.max_people`
  people is `409 conflict` with `detail.limit` `stage`. The same role again
  is `204` with no event. In a meeting the route is `409 conflict` with
  `detail.reason` `not_webinar`. A change lowers the person's hand, sets
  them muted with camera and screen off, sends `call_updated` to the
  conversation and `call_audience` when the numbers change, the ephemeral
  `call_role` frame (`call`, `user`, `role`, `by`) to the person's event
  sockets and `{ "type": "role", call, role }` to a guest's socket. Their
  media sessions get the new rights at once (below); nobody reconnects.
  After each of these frames, and after each `admitted` frame a guest gets
  from an admission (§9.5.2) or a group reset (§9.5.3), the server compares
  the role it said with the stored one and sends the stored one when they
  differ. So after changes made close together the last frame
  a socket gets carries the stored role: a client keeps the last one, and a
  role may repeat. A guest on stage whose `call_guest_screen` cannot be read
  may not share a screen; the server reads it again, after 1 s and then at
  doubling waits up to 60 s until a read works, the guest is gone, the call
  ends or the server stops, and gives the right back on the live session.
  It then reads the setting and the role once more, and takes the right back
  unless both still allow it.
- **Removing.** In a webinar hosts also remove participants (`DELETE
  /calls/{id}/participants/{user}`, §9.5) and guests (`DELETE
  .../guests/{g}`, §9.5.2). For an attendee, `call_participant_removed` goes
  only to the removed person and the stage.
- **Hands and flags.** `PUT /calls/{id}/state` from an attendee takes only
  `hand`: `muted`, `camera` or `screen` is `403 forbidden` with
  `detail.role` `attendee`. The 500 ms rule of §9.5 applies. An attendee's
  hand is not a `call_state` frame: it is the ephemeral `call_hand` frame
  (`call`, `user`, `hand`, `ts`) to the event sockets of the stage's members
  except the sender, and it changes `hands`. A stage person's hand stays a
  `call_state` flag.
- **The attendee list.** `GET /calls/{id}/attendees?cursor=&limit=`, for
  hosts and panelists in the call (`403` for anyone else): `{ items: [{
  user, display_name, guest, hand, hand_ts?, joined }], next_cursor }`,
  raised hands first by the time they went up, then by join time. `limit`
  is 1 to 200 (default 100; otherwise `400`, `detail.field` `limit`); the
  cursor is opaque.
- **Questions (when `webinar.qa`).** `POST /calls/{id}/questions` with `{
  text, anonymous? }` is `201` with the Question, from anyone in the call
  (stage or audience). `text` is 1 to 500 characters after trimming with no
  control character but newlines (`400`, `detail.field` `text`). A webinar
  with `qa` off, or a meeting, is `409 conflict` with `detail.reason`
  `qa_off`. A Question is `{ id, text, author?, anonymous, ts, votes, voted,
  state, mine }`: `state` is `open`, `answered` or `dismissed`; `author` is
  absent when `anonymous`, for everyone, hosts too (the server keeps it for
  the limits and `mine`); `voted` and `mine` are the reader's and absent
  when false. `GET /calls/{id}/questions` returns `{ items }`: every
  question for the stage; for an attendee the `open` and `answered` ones
  and their own dismissed ones. Open questions come first by votes then
  time, then answered ones, then dismissed ones, each by time. `PUT
  /calls/{id}/questions/{q}/vote` and `DELETE` of it are `204` and
  idempotent; voting for one's own question is `409 conflict` with
  `detail.reason` `own`. `PATCH /calls/{id}/questions/{q}` with `{ state }`
  is the stage's (`403` otherwise) and returns the Question. `DELETE
  /calls/{id}/questions/{q}` by its author while it is open, or by a host,
  is `204` (`403` otherwise). An unknown question is `404`.
- **Question frames.** Ephemeral, to everyone in the call (stage and
  audience; guests on their socket): `call_question` (`call`, `question`,
  without `voted` and `mine`) when a question is asked, changes state or is
  deleted (then `question.deleted` is `true`); a dismissed question goes
  only to the stage and its author. `call_question_votes` (`call`, `votes: {
  <question id>: n }`) carries the counts that changed, at most once a
  second per call. A guest gets `{ "type": "question", question }` and `{
  "type": "question_votes", votes }`.
- **Q&A limits.** One question per person every 10 seconds (`429` with
  `retry_after_s`), 200 questions per call (`409 conflict`, `detail.limit`
  `questions`), 20 votes per person per 10 seconds (`429`). A refused
  question costs no rate.
- **Reactions.** An attendee's reaction (`POST /calls/{id}/reactions`) is not
  sent as `call_reaction`: the server sums the audience's reactions per emoji
  and sends the ephemeral `call_reactions` frame (`call`, `counts: { emoji:
  n }`, `ts`) to the call's members, and `{ "type": "reactions", counts }`
  to its guests, at most once a second per call. Stage people's reactions
  stay `call_reaction`. The per-person limit of §9.5 applies to both.
- **Guests.** `POST .../calls/{id}/guest-links` of a webinar is a host's
  (`403` otherwise), and so are listing, revoking, admitting and denying.
  It takes an optional body `{ max_uses?, lobby? }`: `max_uses` 1 to
  `media.webinar_attendees` (default 100; otherwise `400`, `detail.field`
  `max_uses`) and `lobby` (default `false`). A link without a lobby admits
  its guests at once as attendees: no `waiting` and no
  `call_guest_waiting`; the guest's socket gets `admitted` first. With a
  lobby, admission is §9.5.2's, by a host. Guests count toward
  `media.webinar_attendees` (`409 conflict`, `detail.limit` `attendees`); the
  25 live guests of §9.5.2 do not apply. In a webinar the guest events of
  §9.5.2 (`call_guest_waiting`, `call_guest_admitted`, `call_guest_left`)
  go to the stage only.
- **The guest socket in a webinar.** `admitted` carries `role` (`attendee`
  or `panelist`) and `qa`; both are absent in a meeting, and a page starts
  no capture before it knows the role. An attendee's tickets send nothing.
  Server to guest, besides §9.5.2: `{ "type": "role", call, role }`, `{
  "type": "audience", call, attendees }` (once after `admitted`, then with
  the throttle of `call_audience`), `question`, `question_votes` and
  `reactions` as above; `participants` lists the stage only. Guest to
  server, once admitted: `{ "type": "hand", up }`, `{ "type": "question",
  text, anonymous? }`, `{ "type": "vote", question, on }` and `{ "type":
  "reaction", emoji }`, under the rules and limits of the routes above and
  the socket's frame rate; a refused one is dropped, a malformed one
  closes the socket with `1008`. A guest's hand reaches the stage as
  `call_hand` with `user` `guest:<guest id>`.
- **The relay (§9.5.1).** A media session carries its person's role. An
  attendee's session has no right to publish or share: its `AUDIO`,
  `VIDEO`, `SCREEN`, `HEARTBEAT` and control (§9.5.4) packets are dropped
  (counted as `no_right`); it still sends `RTT` and keyframe requests.
  Keyframe requests from the audience are limited to two a second per named
  sender and stream (`VIDEO` or `SCREEN`) from all attendees together, on
  top of the per-session rule. `MEETING` packets name stage people only:
  nobody gets `PARTICIPANT_JOINED` or `PARTICIPANT_LEFT` for an attendee,
  and `participant_count` counts the stage. A full attendee queue drops for
  that attendee only and never sends `CONGESTION`; stage receivers keep the
  rule of §9.5.1. Control packets reach and target stage sessions only. A
  role change applies to the person's live sessions at once: promotion
  grants publish and screen (for a guest, screen only under
  `call_guest_screen`) and announces them to everyone with
  `PARTICIPANT_JOINED`; demotion revokes both, frees their video and screen
  slots and sends `PARTICIPANT_LEFT`. A session opened later with an older
  ticket gets the current rights. The stage counts toward
  `media.max_people` and the video and screen limits, attendees toward
  `media.webinar_attendees` (default 500, at most 900); over either a new
  person's session closes with `4021`.
- **End-to-end encryption (§9.5.3).** The whole webinar is one MLS group:
  the audience decrypts the stage's media and the server sees none of it.
  Attendees (member devices and guests) are passive members: they send key
  packages, get Welcomes, apply commits and fetch commits, and never commit:
  a member attendee's commit is `403 forbidden` with `detail.role`
  `attendee` (a guest's is refused as in §9.5.3). An attendee's key package
  goes only to the stage's member devices, and its `call_e2ee_key_package`
  frame carries `identity_key` (the package's signature key, which the
  server checked is the device's registered call identity key, or for a
  guest its per-call key), since attendees are not on `call.roster`. The
  group's roster still holds the audience's devices and counts toward its
  1024 entries. A Welcome in a webinar is at most 1 MiB decoded (the
  ratchet tree of a large group); commits stay at 64 KiB. The clients elect
  one committer among the stage's online devices (the smallest device id),
  others commit only when the committer's pending adds are older than 5
  seconds, and the committer adds up to 50 key packages per commit and
  removes leavers in one, at most a commit a second; the epoch's
  compare-and-set settles races as before. Attendees joining or leaving
  send no `call_updated`, so the stage learns who left from the attendee
  list: on each `call_audience` frame a stage device reads `GET
  /calls/{id}/attendees` (every page) and removes, half a second later, the
  leaves of people neither on the stage nor in that list (the delay covers
  a promotion whose `call_updated` arrives after the list). An attendee who left keeps the
  current epoch's keys until the next commit removes them (about a second
  with batching) and can decrypt only what is still sent to them, which the
  relay stops at once.
- **Data.** `calls.kind` and `calls.qa`, `call_roles` (call, user, role),
  `call_questions` (id, call, author, anonymous, text, ts, state) and
  `call_question_votes` (call, question, user), removed with the call, its
  conversation or its workspace; hands keep the time they went up
  (`call_participants.hand_ts`, `call_guests.hand_ts`) and guest links
  whether they have a lobby.
- **Configuration.** `media.webinar_attendees` (default 500, at most 900).
  The workspace setting `call_webinars` (§9.60.7).

### 9.6 Drafts

Capability `drafts`. A draft is unsent text a user is composing, kept on the
server so every device of the user shows it. There is at most one per user,
conversation and thread root (`thread_root` absent means the conversation
itself). A draft is private to its author.

- Draft: `{ id, conversation, thread_root?, content?, text, files: [ids],
  revision, updated }`. `id` is stable for that target.
- `PUT /conversations/{c}/draft` with `{ thread_root?, content?, text?,
  files?, revision? }` stores the draft and returns it (`200`). `revision` is
  the revision the client edited from (absent when it believes there is no
  draft). If the stored draft has another revision, or there is none and the
  client sent one, the answer is `409 conflict` with `detail.draft` holding
  the current draft (or `null`); the client merges and retries with that
  revision. Otherwise the new `revision` is the old one plus one. The
  conversation must be one the user is a member of.
- `GET /conversations/{c}/draft?thread_root=` returns one draft (`404` if
  none). `DELETE` of the same is `204`, idempotent.
- `GET /drafts?limit=&cursor=` pages the user's drafts, most recently updated
  first (default 50, at most 200).
- Limits: `text` at most `limits.message_bytes`, at most `limits.files_per_message`
  file ids (files the user uploaded and has not attached yet), at most 200 drafts per user and
  workspace (`413 too_large` for a new one past that).
- Posting with `draft_id` (an optional field of the post body, §8.3) naming
  the user's draft for that same target deletes the draft in the
  transaction of the post. A `draft_id` that names no draft, or one for
  another target, is ignored.
- `draft_changed` (`conversation`, `thread_root`, `draft` or `null` when
  deleted) goes to the author's sockets only. The socket whose request made
  the change receives it too and recognises it by `revision`, unless the
  client named its connection: a socket opened with `?connection=<id>`
  (1 to 64 characters of `A-Z a-z 0-9 - _ .`) is not sent the
  `draft_changed` events caused by a draft request that carries the same id
  in the optional `X-Parla-Connection` header. A malformed id is ignored
  (everyone is told). Other sockets of the user are always told.
- Drafts are removed when the user leaves or is removed from the
  conversation, and when it is deleted.

### 9.7 Sidebar

Capabilities `stars`, `sections`. All of this is per user and per
workspace, returned in bootstrap `prefs` and announced only to that user.

- **Stars** (`stars`). `PUT /conversations/{c}/star` and `DELETE` of the same:
  `204`, idempotent, members only, at most 500. Event
  `stars_changed { starred: [conversation ids] }` (the whole list, oldest
  star first). Bootstrap `prefs.starred`.
- **Sections** (`sections`). A section is `{ id, name, emoji?, conversations:
  [ids in order], collapsed, position }`. `name` is 1 to 40 characters, `emoji`
  at most 64 bytes, at most 50 sections of at most 500 conversations each.
  A conversation sits in at most one section; adding it to another moves it.
  Only conversations the user is a member of may be added (`400`).
  - `GET /sections` returns `{ items: [Section] }` in order.
  - `POST /sections` with `{ name, emoji?, conversations? }`: `201`, the section.
  - `PATCH /sections/{id}` with any of `name`, `emoji` (`null` clears),
    `collapsed`, `conversations` (the full new list): the section.
  - `DELETE /sections/{id}`: `204`. Its conversations return to the
    default list.
  - `PUT /sections/order` with `{ ids: [...] }`, a permutation of every section id:
    `204`; anything else is `400`.
  - Event `sections_changed { sections: [Section] }` (all of them, in order).
    Bootstrap `prefs.sections`.
  - Leaving or being removed from a conversation, or its deletion, removes
    it from the user's stars and sections (with the events above).
- **Sidebar preferences.** `PUT /prefs/sidebar` with `{ sort?, only_unreads? }`
  (`sort` is `alphabetical`, `recent` or `priority`) returns the preferences.
  Event `sidebar_prefs_changed { sidebar }`. Bootstrap `prefs.sidebar`.
  The server stores them; how the client orders its list is its business.

### 9.8 Sharing

- **Forwarding** (capability `forward`). A post may carry `forwarded: {
  conversation, ts }` naming another message. The poster must be able to read
  the source (`404 not_found` otherwise, and for a source that is deleted or not
  a user or webhook message). The post may have no text of its own. No
  snapshot is stored: a message with `forwarded` resolves the reference for
  **each viewer, when it is read** (history, events, search results):
  `forwarded: { conversation, ts, state, message? }` where `state` is
  `ok` (with `message`, the source as that viewer sees it, itself without
  `forwarded`), `no_access` (the viewer cannot read the source; the stub carries an
  empty `conversation` and `ts` 0, no content and no file) or `deleted` (the source is gone). Files are shown only inside an
  `ok` source, so forwarding never shares a file with someone who could not
  already see it. A forward of a forward points at the original message.
- **Permalinks** (capability `permalinks`). `uuid` of a message (§8.2) is its
  permalink id; the discovery `permalink` template is `{public_url}/m/{uuid}`.
  `GET /v1/permalinks/{uuid}` answers `{ workspace, conversation, ts,
  thread_root }` for a viewer who can read the message, `404` otherwise
  (also for a deleted message). `GET /m/{uuid}` needs no sign-in and reveals
  nothing: it redirects (`302`) to `parla://m/{uuid}?origin={public_url}`.
- **Keywords** (capability `keywords`). `PUT /prefs/keywords` with `{ keywords:
  [...] }` (at most 50, each 1 to 50 characters; blanks and case-insensitive
  duplicates are dropped) returns `{ keywords }`; bootstrap `prefs.keywords`;
  event `keywords_changed { keywords }`. A message whose text contains a keyword as
  a whole word (case-insensitive; a word ends at a character that is not a
  letter or digit; a keyword of several words matches that phrase) counts as a
  mention for that user: the same counters and `mentions_changed` as any
  mention. Not in a conversation the user muted, not for their own messages,
  not for people who are not members. The server checks at most 500 members
  of a conversation that have keywords per message; past that it stops.
- **Email notifications** (capability `email_notifications`, present only when the
  server can send email). `PUT /prefs/email` with `{ mode, delay_s? }` where
  `mode` is `off` (default), `mentions` (mentions and keywords) or
  `all_direct` (also every message in direct and group conversations);
  `delay_s` 60 to 86400, default 900. Bootstrap `prefs.email_notifications`,
  event `email_prefs_changed`. After a notifying message the server waits
  `delay_s`, then sends one email per user listing, per conversation, how many
  mentions and direct messages are still unread, and names only; the message
  text is added only when the workspace setting `email_include_text` is true
  (default false). Nothing is sent when the user read it all or has a live
  socket (is active) at that moment, or muted the conversation. One email
  covers a whole window. Do-not-disturb (a snooze or a schedule) does not hold
  a digest back: it is delayed mail, not an interruption. What stops a
  notification is what turns it off: a muted conversation, a conversation
  level of `none`, and a mode that does not ask for it (`off`, or `mentions`
  for a plain direct message); all of these are checked when the notification
  is queued and again when the digest is built, so a change made during the
  window counts. With `all_direct`, a message from one of the user's VIPs
  (§9.1) counts as a direct notification even in a channel. A mention of the
  user in a document, and a comment on a document they follow (§9.10), are
  listed as a line named after the document (a mention, or a direct
  notification for a comment, with the same mode rules). A list item that
  concerns the user (§9.40.5a) is listed as a line named after the list,
  counting as a mention for `list_comment_mention` and as a direct
  notification for `list_assigned`, `list_due` and `list_row_changed`, with
  the same mode rules; it is left out once the item was read, the list is no
  longer readable, or the list's conversation is muted or at level `none`.
  Each email links to
  `{public_url}/v1/unsubscribe/{token}`: `GET` shows a page with a button, `POST`
  sets the mode to `off`. The token turns off nothing else.
- `can.forward`, `can.keywords` are not policies; the capabilities are enough.

### 9.9 Automation

Capabilities `bots`, `commands`, `event_subscriptions`, `interactive`,
`auto_replies`. Each is independent: a server may offer some. Paths are under
`/v1/workspaces/{w}`. All of it is generic: nothing here names an outside
product, and a bot is an ordinary member that a program drives instead of a
person.

#### 9.9.1 Bots (`bots`)

- **Bot.** `{ id, handle, display_name, description, avatar_url?, owner,
  created, deactivated }`. The bot is also a member (§7.1) with `is_bot`
  true, so every place that shows people shows it. `handle` follows the user
  handle rules; `description` is at most 300 characters; `avatar_file` is the
  id of an uploaded image the creator owns.
- **Creating.** `POST /bots` with `{ handle, display_name, description?,
  avatar_file? }` returns `201` with the bot. Workspace owners and admins may
  create bots; a plain member may when the workspace permission
  `create_bots` (§11) is `members` (default `admins`; `403 forbidden`,
  `detail.policy` `create_bots` otherwise; also in `policies.can`). Guests and bots may
  not. A taken handle is `409 conflict`. At most 100 live bots per workspace
  (`413 too_large`).
- **Reading and changing.** `GET /bots` pages the bots the caller manages
  (`{ items, next_cursor }`; admins with the `admin` scope see all, anyone
  else the ones they own); `GET /bots/{id}`; `PATCH /bots/{id}` with `display_name`,
  `description`, `avatar_file` (`null` clears). The owner and workspace
  admins with the `admin` scope manage a bot; anyone else, an admin without the
  scope included, gets `404`. `DELETE /bots/{id}` removes
  it (`204`): its tokens are revoked and its sockets closed with `4003`,
  its commands and subscriptions are removed, it leaves every conversation,
  and the member becomes deactivated (`member_updated`). Its old messages
  keep its name.
- **Tokens.** A bot authenticates with its own tokens, which are personal
  access tokens (§5.5.1) owned by the bot: `POST /bots/{id}/tokens` with `{
  name, scopes?, expires_in_s? }` (without `scopes`: every named scope of
  §5.3.1 except `users_email_read`, `files_write`, `usergroups_write`,
  `commands` and `subscriptions`) returns `201`
  with the token, shown once and stored only as a hash. `GET
  /bots/{id}/tokens` lists them without secrets, `DELETE
  /bots/{id}/tokens/{token_id}` revokes (`204`, open sockets closed with
  `4003`), and `POST /bots/{id}/tokens/{token_id}/rotate` issues a new token
  with the same name and scopes and revokes the old one at once. A bot token
  never carries `admin` (`400`). At most 10 live tokens per bot. Only the bot's
  **owner** mints or rotates tokens (an admin who is not the owner gets `403`):
  an admin could otherwise read private conversations through the bot. Admins
  with the `admin` scope may list and revoke tokens, deactivate or delete the bot, or take it over.
- **Owner leaves.** When a bot's owner is deactivated or removed from the
  workspace, the bot's tokens are revoked, its subscriptions are disabled, its
  sockets are closed (`4003`) and the bot member is deactivated (`deactivated:
  true`). An admin can `POST /bots/{id}/takeover` (`200`, the bot): the admin
  becomes the owner, the bot is active again and it leaves the private and
  direct conversations the admin is not in. Its old tokens stay revoked; the
  new owner mints new ones.
- **What a bot is.** It posts, edits and deletes its own messages, reacts,
  uploads files and uses the other calls its scopes allow, in conversations
  it is a member of. Unlike a person it reads **only conversations it is a
  member of**: a public channel it has not joined is `404` to it, as are
  search results from there. It cannot sign in interactively (no password,
  code or passkey exists for it, and sign-in names for bots are refused),
  cannot be given the role `admin` or `owner` (`400`), cannot create bots,
  webhooks or tokens through `/me`, and never counts as the recipient of
  `@channel`, `@here` and `@everyone` mentions: it gets no mention counts
  from them (a `user` inline naming it still counts). A person adds a bot to a
  conversation with the normal member calls (§8.6); a bot may join a public
  channel itself.
- **Scopes.** The named scopes of §5.3.1; omitted, a token gets the default
  set above (Tokens). `commands` (register and remove commands, answer
  invocations through a response handle) and `subscriptions` (manage event
  subscriptions) are never in the default; they are asked for by name, and
  `admin` covers them. A call outside the
  token's scopes is `403` with `detail.scope`. Rate limits (§6.7) apply per
  principal, so each bot has its own bucket.

#### 9.9.2 Slash commands (`commands`)

- **Registering.** `POST /commands` with `{ name, description, usage?, bot? }`
  returns `201` with `{ name, description, usage, builtin: false, bot,
  created }`. A bot token registers for itself; its owner, or an admin
  with the `admin` scope, names the `bot`. `name` is 1 to 32 characters of `a-z`, `0-9`, `_` and `-`, starting
  with a letter or digit, case-folded to lower case, and unique in the
  workspace (`409 conflict`; a built-in name is always `409`). `description`
  is 1 to 200 characters, `usage` at most 100 (for example `<when> <text>`).
  At most 50 commands per bot. `DELETE /commands/{name}` (`204`) is for the
  bot that owns it, the bot's owner and admins with the `admin` scope. Registering or removing sends
  `commands_changed` to the workspace.
- **Listing.** `GET /commands` returns `{ items }` of `{ name, description,
  usage, builtin, bot? }`, built-ins included, sorted by name, for client
  autocomplete. The client refetches on `commands_changed`.
- **Invoking.** `POST /commands/{name}/invoke` with `{ conversation,
  thread_ts?, text }` (`text` is what follows the command name, at most
  `limits.message_bytes`). The caller must be a member of the conversation and
  allowed to post there. An unknown command is `404 not_found` with
  `detail.command` and a message naming it.
- **Built-in commands** are carried out by the server for the caller, with the
  caller's own permissions, and answer `200 { "ok": true, "reply"?: string }`
  where `reply`, when present, is text for the caller only (not stored, not
  sent to anyone else): `me` (posts the text in italics), `shrug` (posts the
  text followed by the shrug emoticon), `topic` (sets the topic), `invite`
  (adds the `@handle`s named), `leave`, `remind` (`in <n> minutes|hours|days
  <text>`, sets a reminder), `mute` (`off` unmutes), `dnd` (`<minutes>` or
  `off`), `status` (`<text>` or `clear`), `away` (toggles manual away),
  `archive`, `rename` (`<name>`), `who` (replies with the members), `join`
  (`#channel`, joins a public channel by name; `400` when none has the name,
  otherwise the rules of `POST .../join`), `remove` (`@handle`, the rules of
  `DELETE .../members/{u}`: a manager or an admin) and `msg` (`@handle
  <text>`, opens the direct conversation and posts the text there as the
  caller, with the post policy and hooks). A
  built-in whose rule is broken answers `400` with the usage; a built-in the
  caller lacks the right for answers `403` as the underlying call would.
- **Commands of a bot.** The server creates an invocation and delivers
  `command_invoked` to the bot (§9.9.3): `{ invocation, command, text,
  conversation, thread_ts?, user, response, deadline }`. `response` is a
  short-lived response handle (an unguessable string) and `deadline` the time
  it expires, 30 minutes after the call. The call answers `202 { invocation,
  deadline }`. When the bot has neither a connected socket nor an active
  subscription for `command_invoked`, the call is `503 unavailable` and
  nothing is delivered.
- **Responding.** `POST /responses/{handle}` with `{ mode, text?, content? }`,
  authenticated as the bot the handle was issued to (any other caller is
  `404`), scope `commands`. `mode` is `ephemeral` (only the invoking user sees
  it: the ephemeral event `ephemeral_message`, never stored, replayed or
  searchable), `in_channel` (a normal message from the bot in the
  invocation's conversation or thread) or `update` (interaction handles only,
  §9.9.4). `in_channel` works where the person who invoked the command is, even
  when the bot is not a member of the conversation (the invoker's presence is
  the authority; the bot does not become a member): it is refused (`403` or
  `404` as for the invoker) once the invoker has lost access to the
  conversation. The same holds for a click's handle. A handle works until its
  `deadline` (30 minutes) and for at most 5 responses (`410 gone` afterwards).
  `text` or `content` is required and obeys the message limits.
  The ephemeral event is `{ type: "ephemeral_message", conversation,
  thread_ts?, bot, text, content? }`.

#### 9.9.3 Delivery to bots and event subscriptions (`event_subscriptions`)

A bot learns what happens in two ways, which it may combine.

1. **Its own socket.** The bot opens the normal event socket (§10) with its
   token. It receives the durable events of the conversations it is a member
   of (as any member), and the ephemeral events `command_invoked` and
   `interaction` addressed to it. Ephemeral events have no `seq`, are not
   replayed after a reconnect, and expire with their handle.
2. **Subscriptions.** The server POSTs signed JSON to a URL the bot registered.
   - `POST /subscriptions` with `{ url, events, include_bots?, bot? }` (scope
     `subscriptions`; an admin names `bot` and must be its owner). Messages
     (and reactions) written by other bots and by webhooks are delivered only
     when `include_bots` is true; a bot's own actions never are, so two bots
     cannot loop on each other by default. `events` is a non-empty set
     of `message_posted`, `message_updated`, `message_deleted`,
     `reaction_changed`, `command_invoked`, `interaction` and the events of
     §9.9.6; the first four are
     delivered only for conversations the bot is a member of, and never for
     the bot's own actions. At most 5 subscriptions per bot. `url` is an
     absolute `http` or `https` URL of at most 2048 characters without
     credentials.
   - **Address rules.** Every connection goes through the guarded fetcher of
     §15: names are resolved by the server, private, loopback, link-local and
     the server's own addresses are refused (deliveries have their own
     allow list, empty by default, separate from the one of link previews),
     only `https` is used, redirects are never followed (a `3xx` answer is a failure),
     connect and total timeouts apply and the answer body is read up to 64 KiB.
     A refused address is `400 invalid_request` at registration (`detail.field`
     `url`) and a failure at delivery.
   - **Verification.** Before answering `201`, the server POSTs `{ "type":
     "url_verification", "challenge": "<random>" }` to the URL, signed as
     below. The receiver MUST answer `200` with a JSON body `{ "challenge":
     "<the same>" }` within 5 seconds, else the registration is `400`
     (`detail.field` `url`, a generic message that does not say why) and
     nothing is stored. Success returns the
     subscription `{ id, bot, url, events, state: "active", failures, dropped,
     created, secret }`; `secret` (`whsec_` and 43 random characters) is shown
     only now and on rotation.
   - **Managing.** `GET /subscriptions` (the bot's own; for an
     administrator all of them with the `admin` scope, without it those of the
     bots they own, and any other subscription is `404 not_found`),
     `PATCH /subscriptions/{id}` with `events`, `url` (verified again) or
     `enabled: true` (re-enables a disabled subscription, resets `failures`) or
     `enabled: false` (disables it and empties its queue; any workspace admin
     with the `admin` scope, the bot's owner or the bot itself may, while
     editing or enabling stays with the bot's owner and the bot),
     `DELETE /subscriptions/{id}` (`204`) and `POST /subscriptions/{id}/rotate`
     (new secret, old one invalid at once). `state` is `active` or `disabled`.
   - **Delivery.** One request per event: `POST` with `Content-Type:
     application/json` and the body `{ "id": "<delivery id>", "type":
     "<event type>", "workspace": "<id>", "time": <micros>, "data": {...} }`.
     `data` is the event exactly as the bot would receive it on a socket
     (the durable frame with its `seq`, or the ephemeral frame), built for the
     bot as viewer at delivery time. Headers:
     `X-Parla-Delivery` (the id, the same on every retry), `X-Parla-Event` (the
     type), `X-Parla-Timestamp` (whole seconds since the epoch, when this attempt
     was made) and `X-Parla-Signature: v1=<hex>`, the lower-case hex HMAC-SHA256
     with the subscription secret over the text `v1:{timestamp}:{body}`. A
     receiver recomputes it over the raw body, compares in constant time and
     refuses a timestamp more than 300 seconds from its clock (the replay
     window); it MAY also remember delivery ids.
   - **Retries.** A `2xx` answer is success. Anything else (another status, a
     timeout, a refused address) is a failure: the delivery is retried at 5 s,
     10 s, 20 s and 40 s after the previous attempt (five attempts) through the
     server's job scheduler, then dropped. Order across deliveries is not
     guaranteed; `data.seq` orders durable events.
   - **Bounds and disabling.** Each subscription queues at most 100
     undelivered events; later ones are dropped and counted in `dropped`.
     After 10 consecutive failed attempts the subscription becomes `disabled`,
     its queue is emptied, and the bot's owner receives the durable event
     `subscription_disabled { subscription, bot, reason }` (`reason` is a
     short code such as `unreachable`, `timeout`, `status_500`, `address`).
     A delivery attempt that succeeds resets the count.

#### 9.9.4 Interactive messages (`interactive`)

- **Blocks.** Rich text (§8.7) gains the block `actions`: `{ "type":
  "actions", "elements": [Element] }`, where an element is a `button` `{ id,
  label, value?, style?, confirm? }` (`style` `primary` or `danger`) or a
  `select` `{ id, placeholder?, options: [{ value, label }], confirm? }`
  (single choice), or one of the kinds of "More controls" below. `id` is 1 to
  64 characters of letters, digits, `_`, `-` and
  `.`, unique within the message; `label`, `placeholder` and option labels at
  most 75 characters; `value` and option values at most 200; `confirm` (text
  the client asks before sending the click) at most 200; at most 25 elements
  in a message and 100 options per select. A violation is `400`. An unknown
  `type` is `400` with a message that names it and lists the valid kinds; the
  message is not stored (capability `interactive_elements`).
- **More controls (`interactive_elements`).** Every control also takes
  `confirm` and, where it shows a prompt, `placeholder`. Unknown fields are
  `400`. Option lists are `[{ value, label, description? }]` with values
  unique within the control and `description` at most 75 characters.
  - `multi_select`: `{ options (1 to 100), max_selected? (1 to 100, default
    100), initial? (a list of offered values) }`.
  - `checkboxes`: `{ options (1 to 10), initial? }`; `radio_buttons`: `{
    options (1 to 10), initial? (one offered value) }`; `overflow` (the "more"
    menu): `{ options }` with 2 to 5 options.
  - `person_picker`: `{ multiple?, max_selected?, initial? }`, one or (with
    `multiple`) several members of the workspace; `conversation_picker`: the
    same, plus `include?`, a non-empty list of conversation kinds (`channel`,
    `private`, `direct`, `group`) the choice is limited to. `max_selected` is
    only with `multiple`; `initial` is one id, or a list with `multiple`.
  - `date_picker`: `{ initial? }` as `YYYY-MM-DD`; `time_picker`: `{ initial?
    }` as `HH:MM` (24 hours).
  Decisions where the product is silent: the option limits follow what the
  mainstream team chat product allows (an overflow menu holds 2 to 5 options,
  radio buttons and checkboxes at most 10); a date has no time zone and a time
  has no date, the client shows them in the person's own settings.
- **Who may post them.** Only bots, and incoming webhooks (§5.5.2), may post a
  message with an `actions` block, or edit one in. For anyone else it is `403
  forbidden`. A bot may only edit its own messages. A message with actions
  also carries a plain `text`, shown by clients that do not render controls.
- **Clicking.** `POST /conversations/{c}/messages/{ts}/actions/{action_id}`
  with `{ value?, values? }`. The caller must be able to read the message (`404`
  otherwise, indistinguishable from a missing message or action). A button
  uses its own `value`; a select needs a `value` equal to one of its options
  (`400`). The new controls are checked against their definition (`400`
  `invalid_request`, nothing is delivered): `multi_select`, `checkboxes` and
  a picker with `multiple` take `values` (a list of distinct values, possibly
  empty to clear; at most `max_selected`, 10 for checkboxes) and never
  `value`; every other kind takes `value` and never `values`. Each value must
  be an option offered by the control (`multi_select`, `checkboxes`,
  `radio_buttons`, `overflow`), a date or a time in the format above, an
  active member of the workspace (`person_picker`), or a conversation the
  caller can read and that `include` allows (`conversation_picker`; one the
  caller cannot see is refused the same way as one that does not exist).
  Clicks are limited to 10 in a burst and 1 per second sustained
  per user (`429`). The call answers `202 { interaction }` once delivered.
  The click goes to the bot that wrote the message as `interaction`:
  `{ interaction, user, conversation, message: { ts, thread_root? },
  action: { id, kind, value, values? }, response, deadline }` (`kind` is the
  control's `type`; `values` is set for the multiple-choice kinds and then
  `value` is empty); `response` is a handle
  as in §9.9.2, valid 30 minutes and for at most 5 responses. A message from a
  webhook has no bot to answer: `422 unsupported`. A bot with no socket and
  no subscription for `interaction` is `503 unavailable`.
- **Answering.** Through `POST /responses/{handle}`: `ephemeral` (to the user
  who clicked), `in_channel` (a new message from the bot) or `update`, which
  replaces the content of the clicked message (it must still be the bot's own
  message; `message_updated`, `edited` set).

#### 9.9.5 Automatic replies (`auto_replies`)

- **Rules.** A workspace admin defines up to 100 rules `{ id, phrase, reply,
  created_by, created }`. `phrase` is 1 to 100 characters, case-insensitive
  and unique; `reply` is plain text of 1 to 2000 characters.
  `GET /auto-replies` (members), `POST /auto-replies` (`201`), `PATCH
  /auto-replies/{id}` and `DELETE /auto-replies/{id}` (`204`), the three
  changes for admins only (`403`). A 101st rule is `413 too_large`. A reply is
  an ordinary post by the built-in assistant, in channels and private
  channels only (the assistant joins the conversation; direct conversations
  get no automatic replies), and goes through the same policy check, message
  hooks, mentions, notifications and search as any other post. Bot answers
  (`mode` `in_channel` and `update`) and the built-in `/me` and `/shrug`
  follow the same pipeline.
- **Matching.** When a person posts a message (a reply included), the server
  compares its plain text against the rules in creation order. A rule matches
  when its phrase appears as a whole phrase: the characters before and after
  it are not letters or digits, ignoring case. The first matching rule
  answers; one message gets at most one reply. Messages of bots, webhooks, the
  built-in assistant itself and system messages never trigger a reply, nor do
  edits.
- **The reply** is posted in the same conversation, as a thread reply to the
  triggering message, by the built-in assistant, a bot member of the
  workspace (`handle` `assistant`) that the server creates on first use. It is
  not a member of the conversation and need not be.

#### 9.9.6 More events for subscriptions (`event_subscriptions`)

Besides the events of §9.9.3 a subscription may ask for the events below.
Each is delivered as `{ id, type, workspace, time, data }` with `data.type`
the event type; `data` holds ids and short names only (read the rest through
the API). Subscribing needs the read scope in the second column (§5.3.1;
`admin` covers every scope), else `403 forbidden` with `detail.scope`; the
events of §9.9.3 need `history_read` (`message_posted`, `message_updated`,
`message_deleted`) and `reactions_read` (`reaction_changed`), the command
events `commands`. `file_shared` needs `files_write` and `link_shared`
`chat_write`.
A subscription whose bot is later narrowed below that scope
stops receiving those events. The app's own lifecycle events
(`app_uninstalled`, `tokens_revoked`, `home_opened`) need only `subscriptions`.

| Event | Scope | `data` besides `type` |
|---|---|---|
| `member_joined`, `member_left` | channels_read | `conversation`, `user` (`by` when added). `member_left` also follows the removal of a person from the workspace, once for each conversation of theirs the app can see |
| `conversation_created` | channels_read | `conversation`, `name`, `kind`, `creator` |
| `conversation_renamed` | channels_read | `conversation`, `name`, `previous_name`, `by` |
| `conversation_archived`, `conversation_unarchived` | channels_read | `conversation`, `by` |
| `file_shared` | files_write | `conversation`, `ts`, `user`, `thread_root`, `files` (ids); `edited: true` when an edit added the file (an image block) |
| `pin_added`, `pin_removed` | pins_read | `conversation`, `ts`, `user` |
| `app_mentioned` | history_read | `conversation`, `ts`, `user`, `thread_root`, `text` |
| `emoji_changed` | emoji_read | none |
| `user_profile_changed` | users_read | `user` (profile, status and deactivation) |
| `user_joined` | users_read | `user` (a person joined the workspace; not bots) |
| `user_group_changed` | usergroups_read | `group`, `change` (`created`, `updated`, with membership changes, or `deleted`) |
| `conversation_topic_changed` | channels_read | `conversation`, `field` (`topic` or `purpose`), `by`; only when the value changed |
| `user_status_changed` | users_read | `user` (status set, cleared or expired; the profile event follows as before) |
| `conversation_deleted` | channels_read | `conversation`, `kind`, `by` (told before the conversation goes) |
| `home_opened` | subscriptions | `user` (someone opened the app's home view) |
| `app_uninstalled` | subscriptions | `app` (the bot id; delivered to that app only) |
| `tokens_revoked` | subscriptions | `tokens` (ids; delivered to that app only) |
| `link_shared` | chat_write | `conversation`, `message_ts`, `user`, `links` (§9.9.7); `edited: true` when an edit added the link |

An event reaches a subscription only when the app's bot user could see what
it is about. What happens inside a conversation (members and their changes,
pins, files, mentions, links) is delivered only when the bot is a member of
that conversation, so nothing of a private conversation reaches an app that is
not in it. The creation, name and archive state of a public channel are facts
every workspace member sees, so they are delivered whether or not the bot is a
member (a private channel only when the bot is in it). Workspace-wide events
(`emoji_changed`, `user_profile_changed`, `user_joined`, `user_group_changed`,
`user_status_changed`) go to every subscription. The topic and the deletion of
a conversation follow the rule of its name: a public channel is told to every
subscription, any other conversation only when the bot is in it
(capability `more_app_events`). `include_bots` applies to `file_shared`, `app_mentioned` and
`link_shared` as it does to messages, and a bot's own post never triggers
them. `app_mentioned` needs a structured mention of the bot (plain text is
never parsed); `file_shared` is raised by a post that carries files and by
an edit that adds a file, `link_shared` by a post with a link and by an edit that
adds one (only what the edit added, with the same visibility checks). Each
message remembers, in a bounded record, the links and files it already
announced or carried, so an edit that takes a link away and puts it back
announces nothing again.
`app_uninstalled` is the last delivery of an uninstalled integration: its
subscription stays until it is sent or its attempts run out, then goes. All
deliveries use the queue, retries, signing and budgets of §9.9.3.

#### 9.9.7 Link unfurling (`bots`)

An app asks to unfurl links on domains an admin approved.

- `PUT /bots/{id}/link-domains` with `{ domains }` replaces the app's domains
  (the bot itself, its owner or an admin with the `admin` scope; at most 10, else
  `413`). A domain is
  a plain lower-case host name of two or more labels (`docs.example.com`; no
  wildcard, port, scheme or address, else `400`). A new domain is
  `approved` at once when an admin whose token has the `admin` scope writes the
  list; any other (the owner's `chat` session, an admin's included) waits as `pending` until
  an admin calls `POST /bots/{id}/link-domains/{domain}/approve` (`403` for
  anyone else, and without the scope). A domain already in the list keeps its
  state.
  `GET /bots/{id}/link-domains` lists them with their `state`, and
  `GET /link-domains` (admins) lists the whole workspace. A domain matches the
  host itself and its subdomains.
- When a message is posted where the app is a member and one of its first
  five links is on an approved domain, a subscription for `link_shared`
  (scope `write`) is sent `{ conversation, message_ts, user, links: [{ url,
  domain }] }` (at most five).
- `POST /conversations/{c}/messages/{ts}/unfurl` with `{ links: [{ url, title?,
  text?, image_url?, image_file? }] }` (1 to 5; scope `write`; rate limited)
  attaches a preview card to each named link of that message. Only a bot that
  is a member of the conversation may; each `url` must be one of the
  message's first five links and on an approved domain of the app (`403`
  otherwise). The fields are plain text and nothing else: `title` up to 120
  characters, `text` up to 500, with at least one of them; no HTML or markup
  is read and the card's `site` is the app's name. An image is named by
  `image_url` (fetched by the server through the guarded fetcher of §15 under
  the link-preview rules and allow list) or by `image_file` (an image the app
  uploaded, PNG, JPEG, GIF or WebP up to the preview image size); either is
  stored by the server and served from its own origin like preview images.
  The card replaces the server-made one for that link, a later server fetch
  does not bring it back, and it is removed with the link when the message is
  edited. The message author and admins remove cards as for any preview
  (§8.7); once removed the app cannot put a card back (`409 conflict`), and
  another app's card is not replaced (`409`). Observers get `message_updated`.

#### 9.9.8 Messages of apps (`app_message_blocks`)

What a bot or an incoming webhook (§5.5.2) may put in a message beyond text.
Everything here is for apps only: a person gets `403 forbidden`, and the same
rules hold for a bot post, a webhook post, an edit a bot makes of its own
message and the `send_message` step of a workflow (§9.11).

- **Name and icon of one message.** The post body (`POST .../messages`, or a
  webhook post) may carry `display_name` (1 to 100 characters without control
  characters, like a profile's display name) and `icon_emoji` (a Unicode emoji,
  or `:name:` of a custom emoji of the workspace; anything else is `400`). The
  stored message keeps the real bot or webhook as its author (`author`, or
  `webhook`), so mentions, permissions and audits are unchanged. The message
  wire carries `app_override: { app: true, display_name?, icon_emoji? }`: `app`
  is always `true`, and a client must show such a message as coming from an app
  (for example with an app badge), whatever name it carries. A workspace may
  forbid it with the setting `app_name_override` (default true; §11): while
  false a post that names either field is `403`, `detail.policy`
  `app_name_override`. A message without either has no `app_override`. A
  `display_name` may not equal (case and white space folded) the display or
  real name of an active member of the workspace (the app's own bot excepted),
  nor be `admin`, `owner`, `administrator`, `system` or `parla` (`400`).
- **`section`.** `{ type: "section", text?, fields?, accessory? }` with
  `text` 1 to 3000 characters, `fields` 1 to 10 of `{ text }` (1 to 200
  characters) and at least one of the two. `accessory` is one element: an
  image by address (below) or a control of §9.9.4 (a button, a select ...)
  with an `id` that is unique within the message; a click on it is delivered
  exactly like a click on a control of an `actions` block.
- **`context`.** `{ type: "context", elements }` with 1 to 10 elements, each
  `{ type: "text", text }` (1 to 300 characters) or an image by address.
- **Image by address.** `{ type: "image", url, alt? }` (also as a section
  accessory and as a context element): `url` is an `http` or `https` address
  of at most 2000 characters without credentials, `alt` at most 200. An image
  that names a file (`file`) is the existing block of §8.7. The server never
  fetches the address when the message is posted. A client asks for the `n`th
  image of a message (counting image blocks, section accessories and context
  images in document order, from 0) with `GET
  /conversations/{c}/messages/{ts}/images/{n}`; only people who can read the
  message may, the server fetches the address then, through the guarded
  fetcher of link previews (the same address rules, size limit and types: PNG,
  JPEG, GIF and WebP) and sends the image on with `nosniff` and a `sandbox`
  content security policy. A fetched image is kept in memory briefly (at
  most 32 images and 16 MB, for the link-preview cache lifetime), keyed by
  address, so a repeated request does not ask the remote host again. An address
  that cannot be fetched, or is not such
  an image, is `404`. The limit is 20 requests in a burst and 5 a second per
  person (`429`).
- **Limits.** At most 20 `section`, `context` and image-by-address blocks and
  10 images by address in a message, and at most 25 controls together with the
  `actions` blocks. Unknown fields and unknown block types are `400`; a
  workflow step's `blocks` (at most 20 display blocks: no controls, only an
  image as accessory) follow the same rules and are checked when the workflow
  is saved. Search and notifications use the text of sections and contexts.
- **Formatted text.** The `text` of a `section`, of a section field and of a
  `context` text element is a plain string as before, or a list of inlines
  (§8.7: `text` with styles, `link`, `user`, `conversation`, `user_group`,
  `broadcast`, `emoji`, `date`, `line_break`) checked like the text of a
  message (at most 100 inlines; links `http`, `https` or `mailto`; the plain
  form obeys the character limit of the element; unknown inlines are `400`).
  Mentions in such text count like mentions in a paragraph: people, groups and
  the broadcasts `@here`, `@channel` and `@everyone` notify under the rules of
  §8.8 and the policy `use_broadcast`, including the channel setting
  `broadcast` (`403` when the app may not use them there).
- **Metadata.** The post body of an app (`POST .../messages`) or of an
  incoming webhook (§5.5.2) may carry `metadata: { event_type, payload }`:
  `event_type` is 1 to 64 characters of
  `a-z`, `0-9`, `_`, `.` and `-`, `payload` a JSON object of at most 8 KiB
  (`400` otherwise; `403` for a person). It is stored with the message. The
  message wire carries `metadata` only for a caller that is an app (a bot
  token, and so with a history scope): in the answer of the post, `GET` of
  the message, history, threads and in the `message` of the events delivered
  to its subscriptions. A person's client never gets the field, whether a bot
  or a webhook wrote the message. The
  subscription event `message_metadata_posted` (scope `history_read`, §9.9.6
  rules: the app's bot must be in the conversation, bot-written messages need
  `include_bots`) is delivered when a message with metadata is posted:
  `{ type, conversation, ts, user, thread_root, event_type, payload }`.

#### 9.9.8 Ephemeral messages from an app (`bots`)

`POST /conversations/{c}/ephemeral` with `{ user, text | content,
thread_root? }` (scope `commands`) shows a message to one person without a
command or click to answer. The caller must be a bot that is a member of the
conversation and `user` a member of it too (`404` otherwise, so it reveals
nothing of a conversation the person cannot see). The content rules are those
of every bot message. The person's sockets get the ephemeral event
`ephemeral_message { conversation, thread_root, bot, text, content }`; it is
never stored, never in the event log and never replayed. Rate limits: 30
requests per app burst (then one a second) and, for requests that would be
shown, 5 per app and person (then one every five seconds): `429`.

### 9.10 Documents

Capability `documents`. A document is a titled, shared text kept on the
server. It either belongs to one conversation as its **channel document**
(shown by clients as a tab; at most one per conversation) or stands alone and
is shared explicitly. Paths are under `/v1/workspaces/{w}`.

- **Object.** `{ id, title, conversation?, author, created, updated,
  updated_by, revision, size, can_edit }`; `GET /documents/{id}` adds
  `content` and `block_meta` (§9.10.1). `revision` starts at 1 and grows by one
  on each change of the content. `size` is the stored size of the content in bytes. `can_edit` is
  for the caller.
- **Content.** The rich text of §8.7 (`{ blocks }`) with one more block:
  `checklist` `{ items: [{ inlines, checked, indent? }] }`. Headings, lists,
  tables, quotes, code, dividers and images are the existing blocks. `card`,
  `call` and `actions` are refused (`400`). At most 5000 blocks and
  262144 bytes of JSON (a fixed limit of the reference server, not a setting; `413 too_large`). `title`
  is 1 to 200 characters. A workspace holds at most 5000 documents.
- **Who may read.** The author. For a channel document, whoever can read the
  conversation (§8.1; bots only as members). For a standalone document, the
  users it is shared with and the members of the conversations it is shared
  with. Anyone else gets `404`, which does not reveal that it exists. **Who
  may edit:** the author, and holders of an `edit` share; for a channel
  document, the members of the conversation (not archived, §8.6). Workspace
  owners and admins may delete any document but read only what they can
  otherwise read.
- **Calls.**
  - `POST /documents` with `{ title, content?, conversation? }` returns `201`.
    With `conversation` the caller must be a member and the conversation
    must have no channel document yet (`409 conflict`, `detail.document` the
    existing id).
  - `GET /documents?scope=mine|shared|conversation&conversation=&cursor=&limit=`
    pages summaries (no content) newest-updated first, `{ items, next_cursor }`
    (default 50, at most 200). `mine` (default) is the caller's own
    documents, `shared` those others shared with the caller directly or through
    a conversation the caller is in, `conversation` the channel document and
    the documents shared with that conversation (the caller must read it).
  - `PATCH /documents/{id}` with `{ title }` renames (editors); the
    revision does not change.
  - `DELETE /documents/{id}`: the author or a workspace owner or admin;
    `204`, with its shares and history.
  - **Sharing** (standalone documents; the author and admins manage it, and
    anyone who may edit it when its `share_by` is `editors`; a channel
    document answers `400`). `GET /documents/{id}/shares` lists `{
    items: [{ id, user?, conversation?, workspace?, permission }] }`. `POST
    /documents/{id}/shares` with `{ user | conversation | workspace: true,
    permission }` (`read` or `edit`; exactly one target) returns `201`, or
    `200` when it changed the permission of an existing share. A conversation
    share needs the caller to be a member of it. A `workspace` share reaches
    every member of the workspace (never a guest), at most one per document.
    `DELETE /documents/{id}/shares/{share}` is `204`. At most 100 shares per
    document.
  - **Permalinks.** The object (and a list's) carries `uuid`. `GET
    /d/{uuid}` and `GET /l/{uuid}` need no sign-in, reveal nothing and
    redirect (`302`) to `parla://d/{uuid}?origin=` and `parla://l/{uuid}?origin=`.
    `GET /v1/permalinks/{uuid}` answers for a message `{ kind: "message",
    workspace, conversation, ts, thread_root? }`, for a document `{ kind:
    "document", workspace, document, title }` and for a list `{ kind: "list",
    workspace, list, title }`, `404` for anyone who cannot read it. A message
    that links `{public_url}/d/{uuid}` or `/l/{uuid}` gets a `card` block built
    for each reader when the message is read: `title`, `site` `Document` or
    `List` and, for a list, `description` `N rows`; a reader without access gets
    no card and no title.
  - **Access.** The object carries `share_by` (`author`, the default, or
    `editors`) and, for a channel document, `edit` (`members`, the default,
    `managers` or `list`). `GET /documents/{id}/access` answers `{ share_by,
    edit?, editors? }`; `PUT /documents/{id}/access` with any of `share_by`
    (author or admin), `edit` and `editors` (a channel document only; the
    author, a manager of the channel or an admin; `editors` are members of the
    channel, only with `edit: list`, at most 100) answers the same. Under
    `managers` only the channel's managers and workspace admins edit; under
    `list` they and the named editors edit; everyone else in the channel reads
    (`can_edit: false`, `403` on a write). Anything else is `400`.
- **Editing and revisions.** The two calls below replace content and are
  guarded by the revision: every change names the `revision` the client edited
  from, and the server accepts it only when that is the current revision;
  otherwise it answers `409 conflict` with `detail.revision` (the current one).
  Clients that want concurrent editing use the block operations of §9.10.1
  (`POST /documents/{id}/ops`), which merge instead.
  - `PUT /documents/{id}/content` with `{ revision, content, title? }`
    replaces the whole body.
  - `PATCH /documents/{id}/blocks` with `{ revision, ops }`, at most 100
    `ops` applied in order on the block list: `{ op: "replace", index, block }`,
    `{ op: "insert", index, block }` (`index` may equal the length) and
    `{ op: "delete", index }`. An index out of range is `400` and nothing is
    applied.
  - Both return the new document (`200`) with `revision` plus one. A
    change that produces identical content still counts as a change.
  - `GET /documents/{id}/revisions?cursor=&limit=` lists `{ items: [{
    revision, author, created, size }], next_cursor }` newest first.
    `GET /documents/{id}/revisions/{n}` returns one with its `content`.
    `POST /documents/{id}/revisions/{n}/restore` with `{ revision }` (the
    current one) makes the content of revision `n` the new current content as
    a new revision (history is never rewritten). The server keeps the last 50
    revisions of a document and prunes older ones in the same write; asking
    for a pruned one is `404`.
  - Both replacing calls and a restore keep block ids: a block equal to one of
    the old content keeps its id and revision (identical blocks keep theirs in
    order); a changed block keeps the id of the block it is an edit of, with
    the new revision: in a changed stretch with as many old as new blocks they
    pair in order, otherwise a new block takes the id of a later old block of
    the same type that is at least half the same text. Every other block gets
    a new id, so a concurrent `delete` or `update` of an old block never lands
    on a block that is not an edit of it. They announce `document_updated`, not
    `document_ops`.
- **Search.** `GET /search/documents?q=&limit=&cursor=` finds documents by
  title and text among those the caller can read (§9.3: the same query rules,
  paging and no leakage); items are `{ document, snippet }`.
- **Events.** `document_updated { document }` (the summary, no content) goes
  to everyone who can read the document at that moment after a create, a
  replacement of content, a rename or a change of sharing; a client with an
  older `revision` refetches. `document_ops` (§9.10.1) goes to the same people
  after a batch of block operations. `document_removed { document }` (id) goes to anyone who could read
  it before and cannot now (deleted, unshared, conversation left or deleted).
  Both are durable.
- **Presence.** `PUT /documents/{id}/presence` with `{ state, block? }`
  (`viewing`, `editing` or `left`; `block` is the id of the block holding the
  caret; readers only; `204`; one call per second per user and document, `429`
  beyond; a `block` that is not a block id is `400`) sends the ephemeral event
  `document_presence { document, user, state, block? }` to the other readers. It is not stored; a client
  treats a state older than 30 seconds as `left`.
- **Retention and removal.** A channel document is deleted with its
  conversation. Under a workspace retention period (§9.4.1), old revisions of a
  channel document older than the period are removed with the conversation's
  messages; the current content stays. Writes are rate limited per user like
  message posts.
- **Comments.** Each document has one flat thread of comments, oldest first,
  under the same capability `documents`. Whoever can read a document may
  comment on it. A comment is `{ id, document, author, text, mentions?, created, edited?,
  resolved, resolved_by?, resolved_at? }`; `text` is plain text of 1 to 4000
  characters (surrounding whitespace is trimmed), and a document holds at most
  2000 comments (`400` beyond).
  - `GET /documents/{id}/comments?resolved=&cursor=&limit=` returns `{ items,
    next_cursor }` oldest first (default 50, at most 200); `resolved=true` or
    `false` filters.
  - `POST /documents/{id}/comments` with `{ text, mentions?: [user ids] }`
    returns `201` with the comment (readers; writes share the document rate
    limit). `mentions` names people (at most 20; plain text is never parsed) and is absent
    from a comment that names nobody.
  - `PATCH /documents/{id}/comments/{cid}` with `{ text }` and/or `{ resolved }`
    returns the comment. Only the author edits the text (`403` otherwise,
    `edited` is set). The author of the comment and the editors of the document
    resolve it or reopen it (`resolved: false`); other readers get `403`.
  - `DELETE /documents/{id}/comments/{cid}`: the author only; `204`. Deleting
    the document deletes its comments.
  - **Notifications.** A `user` inline in a document body, and a name in a
    comment's `mentions`, make an activity item (§9.60.1) of type
    `document_mention` for that person if they can read the document; a new
    comment makes a `document_comment` item for the document's author and for
    people who commented earlier (a person already told of a mention in the
    comment gets only that). Each item also pushes and joins the email
    digest under the person's notification preferences (§9.60.2, §9.60.3, §9.8).
    Access is checked again when the push is sent and when the digest is built:
    someone removed from the channel or the share since the item was made gets
    neither the title nor a digest line.
    Nothing goes to people who cannot read the
    document, to the person who made the change, or twice for a mention that
    stays or comes back: an edit that keeps a mention does not tell again, and
    neither does one that removes it and later restores it (the server keeps
    who was told for each body or comment), and `PATCH` of a comment with `mentions` tells
    only the newly named. The item is live (`activity_added`) and hidden once
    the reader loses access.
  - Event `document_comment { document, action, comment }` goes to everyone who
    can read the document at that moment; `action` is `created`, `edited`,
    `resolved`, `reopened` or `deleted` (then `comment` is `{ id, document }`).
    It is durable.

#### 9.10.1 Concurrent edits: block operations

Capability `document_ops`, advertised with `documents` by a server that
accepts block operations; additive. The server stays authoritative; there is no
CRDT on the wire. A document is a list of blocks and every block has a stable
**id** and its own **revision**: the revision of the document at which the
block's content last changed (a move does not change it). `GET
/documents/{id}` and the answers of the replacing calls carry `block_meta: [{
id, revision }]`, one entry per block of `content.blocks`, in the same order.
A document written before this existed has ids `l0`, `l1`, ... (positions) at
its current revision until its first write; they are then kept.

`POST /documents/{id}/ops` with `{ op_id, ops }` (editors only: a reader gets
`403`, a non-reader `404`; rate limited like other document writes). `op_id` is
the client's id of the batch, 1 to 64 of `A-Za-z0-9_-.:`. `ops` holds 1 to 100
operations applied in order, in one transaction:

- `{ op: "insert", id?, after?, block }`: a block after block `after` (the
  start when absent). `id` is chosen by the client (so later operations of the
  same batch can name it) or by the server; an id already in the document is
  `400`. An `after` that no longer exists puts the block at the end.
- `{ op: "update", id, base, block }`: replaces block `id`, which the client
  edited from its revision `base` (from `block_meta` or from an event). A
  `base` newer than the block is `400`.
- `{ op: "delete", id, base? }`: deletes the block. A block that is gone is
  skipped. With `base`, the delete conflicts when the block changed since.
- `{ op: "move", id, after? }`: moves the block after `after` (the start when
  absent; a missing anchor means the end; itself is `400`).

**Merging.** Operations on different blocks always merge. An `update` whose
`base` is the block's current revision replaces it. Otherwise the server reads
the block as it was at revision `base` from the kept history (the last 50
revisions, §9.10) and merges the two edits with a word-level three-way merge of
the block's JSON: edits that touch different words, even inside one text, both
stay; edits that overlap or touch the same stretch do not merge. The merge
is bounded, because it runs while the document is being written: a block of
more than 32 KiB of JSON, or more than 4096 tokens on a side, is not merged
(two edits of it from different revisions answer `overlap`), and so is a merge
that runs past a time budget of 250 ms for the whole batch. A block made
or changed earlier in the same batch needs no `base`.

**Result.** A batch is all or nothing. Every accepted batch that changes
something makes exactly one revision (current plus one) and one event; a
batch that changes nothing (only skipped deletes) makes none. `200 { revision,
applied, replayed?, document }`: `applied` are the operations as applied (ids
filled in, `after` resolved to the block really preceding, an `update` carrying
the merged block with `merged: true` when a merge happened) and `document` is
the summary. Refused operations give `409 conflict` with `detail: { revision,
conflicts: [{ index, id, reason, current?, block_revision? }] }` and apply
nothing; `reason` is `overlap` (the edits overlap), `deleted` (the block is
gone; no `current`), `modified` (a delete with a stale `base`) or `stale_base`
(the revision `base` is no longer kept). `current` is the block as it is now,
so the client can redo its edit on it and retry with `base` set to
`block_revision`. Nothing is dropped silently: a change either lands, merged
or whole, or is reported.

**Retries.** A batch with an `op_id` already applied by the same user to this
document (within the kept history) is not applied again: the answer is the
first one (`replayed: true`, its `revision` and `applied`). A replay is
recognised only while the revision that applied the batch is still kept (the
last 50); after that the same `op_id` is a new batch.

**Limits.** At most 100 operations per batch (`400`), 5000 blocks and
262144 bytes of content after the batch (`413 too_large`, nothing
applied); blocks are validated like any document content (`400`).

**Event.** `document_ops { document, revision, author, ops }` goes to everyone
who can read the document at that moment, durable, one per accepted batch.
`document` is the summary at delivery, `revision` the revision the batch made
and `ops` the applied operations. The event log keeps ids only (server spec §6): the
frame is built from the batch kept with that revision, and when the revision
was pruned a replayed event is `document_updated` instead, so a client that
sees a `revision` other than its own plus one (or any `document_updated`)
refetches the document. A client applies `insert`, `update` (set the block and
its revision to `revision`), `delete` and `move` to its copy in order and sets
its `revision`. Own batches arrive as events too.

**Presence.** The ephemeral `document_presence` (above) carries the block of
the caret; nothing of it is stored.

### 9.40 Clips, snippets, public links, polls, lists, templates and call notes

All paths are under `/v1/workspaces/{w}`. Every new capability below is
advertised only when the server implements it (and, where stated, when the
workspace setting allows it); a client MUST NOT call the routes without it.
Writes are rate limited per user like message posts. Three workspace settings
(`GET`/`PATCH /settings`, admins) are added: `public_links` (default `false`),
`member_templates` (default `false`) and `member_analytics` (default `true`).

#### 9.40.1 Clips

Capability `clips`. A clip is a short audio or video message: a file of kind
`audio` or `video` that carries metadata supplied by the client. The server
does not transcode, extract frames or transcribe; it validates and stores what
it is given. Range requests on the content URL work as for any file (§9.2).

- `POST /files` accepts one more field, `clip: { duration_ms, poster?,
  waveform?, transcript? }`. `duration_ms` is 1 to 300000 (five minutes).
  `poster` is the id of an image file the caller uploaded and completed in
  this workspace. `waveform` is at most 256 integers from 0 to 255.
  `transcript` is plain text of at most 20000 characters. Any violation is
  `400 invalid_request`.
- When the bytes arrive (§9.2 step 2) the server checks the sniffed
  container against an allow list: MP4 and M4A, WebM, Ogg (Opus), MP3 and
  WAV. Another container, or a file that is not audio or video, is
  `400 invalid_request` and the upload link is used up (§9.2.1).
- File object: `clip: { duration_ms, poster?, waveform?, transcript? }` (null
  for other files), `duration_ms` is set, and for a video clip `video` is
  `{ mp4: <content url>, poster? }` (`mp4` names the original bytes, whatever
  the container; no `mp4_low`). `poster` in `video` is `{ url, width, height }` for the poster
  file's content (sizes 0 when unknown) when there is one.
- `PUT /files/{id}/transcript` with `{ transcript }` (the uploader only,
  empty string clears) replaces the transcript. Messages that carry the file
  get `message_updated`.
- Transcripts are indexed: `GET /search/files` finds a clip by the words of
  its transcript among the files the caller can see (§9.3).

#### 9.40.2 Snippets and posts

Capability `snippets`. `POST /snippets` with `{ title, language?, text }`
creates a completed file of kind `snippet` (`text/plain`) and returns `201`
with the File. `title` is 1 to 200 characters; `language` is a free string of
at most 32 characters of `a-z`, `0-9`, `+`, `#`, `.`, `-` and `_`; `text` is at
most `limits.file_bytes` bytes (`413 too_large`) and not empty. File objects
of snippets carry `language` (null otherwise) and `title`.

- `PUT /snippets/{id}` with `{ title?, language?, text? }` is for the author
  only (`403` for others, `404` when the file is not a snippet made this way).
  It keeps the file id and replaces the bytes: the next download returns the
  new text and the ETag changes. Messages that carry the file get
  `message_updated`.
- The raw text is `GET {file.url}` (§9.2); `preview` is the first 4 KB.
- **Posts.** Long-form posts are documents (§9.10): a standalone document
  shared with a conversation, or a channel document, with revisions and
  comments. No separate object exists for them.

#### 9.40.3 Public file links

**Security rules (additive).** A link is made only for a file the caller can see:
an admin outside the private conversation that carries a file cannot publish it,
and an uploader who lost access to every carrying conversation cannot either
(`404`). The token is shown once: only its SHA-256 is stored, so `PUT` answers
`201 { url, created }` when it creates the link and `200 { created }` (no `url`)
when one exists, and `GET` answers `{ created }` without `url`. To get a new URL,
`DELETE` the link and `PUT` again. A link stops serving at once when its uploader
is deactivated or leaves the workspace.

Capability `public_links`, advertised only while the workspace setting
`public_links` is `true`. With it the uploader of a file (and admins) may
publish one file through an unguessable link that needs no bearer token.

- `PUT /files/{id}/public-link` creates the link (`201`, or `200` with the
  existing one) and returns `{ url, created }`. `GET /files/{id}/public-link`
  returns the same object, or `404` when there is none (so a client can show
  whether one exists). `DELETE /files/{id}/public-link` revokes it (`204`,
  idempotent). Only the uploader or an admin; `403` otherwise; `403
  policy_forbidden` (`detail.policy` `public_links`) when the setting is off.
  Turning the setting off disables every existing link at once (they answer
  `404`); turning it on again re-enables them.
- `url` is absolute, under `api_url`, of the form `/public/files/{token}`
  (a 256-bit random token; only its hash is stored). It is not under
  `/v1/workspaces` and is not listed anywhere.
- `GET /public/files/{token}` serves the bytes with the headers of §9.2
  (`attachment`, `nosniff`, `Content-Security-Policy: sandbox`, active types
  as `application/octet-stream`, `Range` and `ETag`) and adds
  `Referrer-Policy: no-referrer` and `Cache-Control: public, max-age=0,
  must-revalidate`. `HEAD` is allowed. There is no listing: `GET
  /public/files` and `GET /public/files/` are `404`. An unknown, revoked or
  expired token and a deleted file are the same `404` (no `410`). Revocation
  and deletion take effect on the next request. Requests are rate limited per
  address (`429`).

#### 9.40.4 Polls

**Timing limitation of anonymous polls (documented, not changed).** An anonymous
poll never reveals who voted for what, but the order and timing of `total_voters`
changes can let a viewer who watches a poll live infer who voted; a poll that must
resist that needs voting through a path the server does not time.

Capability `polls`. A poll is a message with a `poll` content block. Any
member who can post in the conversation may start one.

- `POST /conversations/{c}/polls` with `{ question, options, multiple?,
  anonymous?, closes_at? }` posts the message and returns `201` with it.
  `question` is 1 to 300 characters, `options` 2 to 10 distinct texts of 1 to
  100 characters, `closes_at` a time in the future at most one year away.
  `multiple` (default `false`) lets a voter pick several options; `anonymous`
  (default `false`) hides who voted for what.
- The message `content` holds the question as a paragraph and one block `{
  type: "poll", id, question, options: [{ id, text, votes, voters? }],
  multiple, anonymous, closed, closes_at?, total_voters, my_votes: [option
  ids] }`. `votes` is a count; `voters` (user ids) is present only when the
  poll is not anonymous. `my_votes` is the viewer's own and differs between
  viewers: the server builds every frame for one viewer (§10.2). Clients MUST
  NOT send a `poll` block in `POST .../messages` or an edit (`400`).
- `PUT /conversations/{c}/polls/{ts}/vote` with `{ options: [ids] }` records or
  changes the caller's vote (a single option unless `multiple`; an empty list
  retracts); `DELETE .../vote` retracts it. Both return the message (`200`).
  Votes need membership and an open poll (`409 conflict` once closed). Every
  change sends `message_updated` to the conversation.
- `POST .../polls/{ts}/close` closes it (the author or an admin; `409` if
  closed already). The server also closes it by itself at `closes_at`
  through the scheduler. Closing sends `message_updated`. Results stay
  visible after closing; an anonymous poll never reveals voters.

#### 9.40.5 Lists

Capability `lists`. A list is a lightweight tracker: typed columns, rows and
saved views. It belongs to the workspace and may be attached to a conversation.
Sharing, readers and editors, deletion rights and the `document_updated`-style
events follow documents exactly (§9.10): a list attached to a conversation
follows that conversation's audience, a standalone list is shared with `POST
/lists/{id}/shares` (`{ user | conversation, permission }`), `GET
/lists/{id}/shares`, `DELETE /lists/{id}/shares/{share}`, with the same codes.

- `POST /lists` with `{ title, conversation?, columns? }`; `GET /lists?scope=
  mine|shared|conversation&conversation=&cursor=&limit=`; `GET`, `PATCH`
  (`{ title }`) and `DELETE /lists/{id}`. The object is `{ id, title,
  conversation?, author, created, updated, revision, columns, views,
  row_count, can_edit }`. A workspace holds at most 1000 lists.
- Column kinds added in batch D3: `multi_select` (`options` as `select`; a
  cell is a list of distinct options), `people` (a list of at most 50 distinct
  user ids), `email`, `phone` (digits with `+ - . ( )` and spaces, 5 to 15
  digits), `rating` (a whole number 1 to 5), `file` (a list of at most 10 file
  ids the writer can see) and `conversation` (a conversation id the writer can
  read), and the read-only `created_by`, `created`, `updated_by` and `updated`
  (written never, `400`; the row's own values appear in `cells`, and they sort
  and filter like cells). A reader sees only the files and the conversation
  they could open themselves: other ids are left out of the cell. A `people`
  cell tells the people it names like a `person` cell.
- Column: `{ id, name, type, options?, due?, done? }`, `type` one of `text`, `number`,
  `date` (`YYYY-MM-DD`), `person` (a user id of the workspace), `select`
  (`options`: 1 to 50 distinct texts; a cell is one of them), `checkbox`
  (boolean), `link` (an `http` or `https` address of at most 2000
  characters). `PUT /lists/{id}/columns` with `{ revision, columns }`
  replaces the columns (the list `revision` is checked; a column dropped
  loses its cells). At most 50 columns, names 1 to 60 characters. `due: true`
  marks the one `date` column that says when a row is due and `done: true` the
  one `checkbox` column that marks it done (§9.40.5a); on any other type, twice
  in one list or not a boolean it is `400`.
- Rows: `POST /lists/{id}/rows` with `{ cells }` (`201`), `PATCH
  /lists/{id}/rows/{row}` with `{ revision, cells }` merges the given cells
  (`null` clears one), `DELETE` is `204`, `GET /lists/{id}/rows?cursor=&limit=
  &sort=<column>&dir=asc|desc&filter=<column>:<value>` pages `{ items,
  next_cursor }` (default 50, at most 200). A row is `{ id, list, cells,
  revision, created, updated, updated_by }` (`following` is added in the
  rows page: whether the caller follows the row, §9.40.5a). A cell that does not fit its
  column type, or an unknown column, is `400`; a row `revision` that is not
  the current one is `409 conflict` with `detail.revision`. At most 5000 rows
  per list (`413`) and 20000 bytes of cells per row.
- Board views (batch D3): a view has `layout` `table` (the default) or `board`
  and, for a board, `group_by`, the id of a `select` or `person` column (`400`
  otherwise; `group_by` on a table view is `400`). The server stores the
  definition and the order of the cards: `GET /lists/{id}/views/{view}/order`
  answers `{ groups: { <group>: [row ids] } }` (the group is the option or user
  id, `""` for rows with no value; only rows still in that group are listed)
  and `PUT` with `{ group?, rows }` (an editor; at most 1000 rows, each in that
  group, none twice; an empty list forgets the group) sets it. Moving a card to
  another group is a cell edit. Dropping the column or the view drops its
  order. The list object carries `uuid`.
- CSV (batch D3). `GET /lists/{id}/rows.csv` is `text/csv` with a header row of
  the column names and the rows the reader may see (lists and people as ids,
  several values joined by `;`, times as RFC 3339); a cell or name that starts
  with `=`, `+`, `-`, `@`, a tab or a carriage return is prefixed with `'`.
  `POST /lists` with `from_file` (an uploaded CSV the caller can read, at most
  5 MiB, 5000 rows, 50 columns; `413` beyond) takes the first row as column
  names and guesses kinds conservatively (number, date, checkbox, email, else
  text); `columns` (one entry per CSV column, `{ name?, type, options? }`) maps
  them instead, and a value that does not fit refuses the whole file (`400`
  naming the row). The leading `'` of a defused cell is removed. A file up to
  64 KiB answers `201` with the list; a larger one `202` with `{ import, state:
  "queued" }`, and `GET /list-imports/{id}` (the caller only) answers `{ id,
  state: queued|running|done|failed, list?, rows?, error? }`; at most 3 open
  imports per person.
- Views: `PUT /lists/{id}/views/{view}` with `{ name, layout?, group_by?, sort?: { column, dir },
  filter?: [{ column, op, value }] }` saves a view (at most 20; `op` is `eq`,
  `neq`, `contains`, `empty` or `not_empty`), `DELETE` removes it. The view is
  stored for the whole list; a client applies it by passing the same
  parameters to the rows call.
- Row comments. Each row has a comment thread, oldest first, readable by
  everyone who can read the list; any reader may comment (writes share the
  list rate limit). `GET /lists/{id}/rows/{row}/comments?cursor=&limit=`
  pages `{ items, next_cursor }` (default 50, at most 200), `POST` with
  `{ text }` (1 to 4000 characters, `201`; at most 500 per row, `400`
  beyond) or `{ content }` (blocks as in a message, at most 50; the comment's
  `text` is their plain text and `content` comes back on the comment; exactly
  one of the two, else `400`), `PATCH /lists/{id}/rows/{row}/comments/{cid}` with `{ text }`
  (the author only, `403` otherwise; `edited` is set) and `DELETE` (`204`)
  by the author, or by a workspace owner or admin whose token carries the
  `admin` scope, even on a list not shared with them. A comment is `{ id,
  list, row, author, text, created, edited? }`. A row carries
  `comment_count`. Deleting a row or its list deletes the comments; an
  unknown row is `404`.
- **Notifications (`list_notifications`).** §9.40.5a.
- **Search.** `GET /search/lists?q=` finds lists by title and row text among
  those the caller can read; items are `{ list, row?, snippet }`.
- **Events.** `list_updated { list }` (the object without rows; also for row
  changes, so `row_count` and `updated` move; `revision` moves only when the
  columns change) goes to everyone who can read
  the list; `list_removed { list }` to those who lost access. Both durable.
  `list_row_comment { list, row, action, comment, comment_count }` goes to
  everyone who can read the list at that moment; `action` is `created`,
  `edited` or `deleted` (then `comment` is `{ id, list, row }`). Durable.

#### 9.40.5a Notifications of lists (`list_notifications`)

Four activity types (§9.60.1) concern list rows. An item has `conversation`
empty, `ts` 0, `list: { id, title }`, `row` (the row id) and, for a mention,
`comment`. Every item is for a person who is an active member, can read the
list at that moment and has not muted the list's conversation (a list of no
conversation has none to mute); do-not-disturb never removes an item, as for
every other type. The author of the change is never told.

- `list_assigned`: a person column of a row was set to someone other than the
  one who set it, on create or edit (the same person set again tells nobody
  again). `actor` is who assigned.
- `list_due`: the row has a due date (§9.40.5, `due` column), is not done and
  the day begins at 09:00 in a time zone (the zone of the profile of each
  person told, else the workspace `default_tz`, else UTC). It goes to the
  people the row's person columns name and to its followers, once per row and
  date (the row records the date it was announced for; editing a cell, the
  columns, or unticking `done` re-announces nothing, a new date does), no
  `actor`. One job per row holds the time, at the earliest of those people's
  09:00 (people who join the row later hear at that time too): armed when the
  row has a date and is not done and was not announced for that date, left
  alone by an edit that keeps the date and time, replaced when they change,
  dropped when the date is cleared, the row is done (the `done` checkbox is
  true), the row or list is deleted. A row set to a date already past is
  announced at once; a row arriving by archive import is armed only for a
  date still ahead. Nothing polls. A person who lost the list by then is not told.
- `list_comment_mention`: a comment written with `content` names a person with
  a `user` inline (the parser of messages: text names nobody; at most 20
  people). The same visibility rule as a message: someone who cannot read the
  list is not told. `comment` is the comment id.
- `list_row_changed`: a row someone follows was edited (`detail` `updated`) or
  deleted (`detail` `deleted`); an assignee told by the same edit hears only
  `list_assigned`.
- **Following.** `PUT /lists/{id}/rows/{row}/follow` and `DELETE` (`204`,
  idempotent; `404` for a list the caller cannot read or a row that does not
  exist). Following is per member; at most 500 followed rows per member
  (`413`; follows of lists the person can no longer read do not count and are
  removed when the limit is reached). A deleted row's follows go with it, and
  so do a person's follows of a list they lose access to. `DELETE` never needs
  the right to read the list. `GET /lists/{id}/rows` marks
  each row `following`.
- Every item also joins the email digest (§9.8) as a line named after the
  list. Visibility, the list conversation's mute and the email mode are
  checked again when the digest is built, so an item that was read, or a list
  the person can no longer read, leaves no line.
- Activity still reaches only the user it concerns (`activity_added`).

#### 9.40.6 Templates

Capability `templates`. A template pre-fills a new channel or document.
Workspace templates are managed by admins (`POST`/`PATCH`/`DELETE
/templates`), and by members too while the setting `member_templates` is
`true`; everyone lists and reads them. `GET /templates?kind=channel|document`
returns `{ items }` of `{ id, kind, name, builtin, spec }`. The server ships
built-in templates (read-only, `builtin: true`): channel `project`, `team`,
`announcements`; document `meeting-notes`, `weekly-update`. Their ids are
`tpl_builtin_<name>`.

- Channel `spec`: `{ name_prefix?, topic?, purpose?, document?: { title,
  blocks }, bookmarks?: [{ title, url }], posting? }` (`posting` is
  `everyone` or `admins`, §8.6). Document `spec`: `{ title, blocks }`. At most
  20 bookmarks, 100 blocks, 100 templates per workspace (`413`).
- `POST /conversations` and `POST /documents` accept `template_id`. For a
  channel the name is `name_prefix` plus the requested `name`, the topic,
  purpose, posting mode, starter bookmarks and starter channel document are
  applied in the same write, and explicit fields of the request win. For a
  document the template's blocks are the content unless `content` is sent, and
  `title` falls back to the template's. An unknown id is `404`.
- Event `templates_changed` (workspace; clients refetch when the picker is
  open).

#### 9.40.7 Call notes and call chat

**Access (additive).** The notes document belongs to the call's conversation like
a channel document: members of the conversation edit it and others who can read
the conversation read it. Whoever opened the notes first has no standing of their
own once they have left the conversation.

A call has a **notes document** and a **chat**. Capability `calls` covers
both. `GET /calls/{id}/notes` (members of the conversation) returns the
document summary (§9.10) of the call's notes, creating it on first use: a
standalone document titled "Call notes <date>", authored by the caller,
shared with the conversation (`edit`), with `call` set to the call id. The
document keeps `participants` (the users who were ever in the call). When the
call ends the call's system message gets a link block to the document if one
exists. The call's chat is the thread of the call's message (§9.5), which
already works with the normal thread calls.

#### 9.40.8 Bookmark folders

Capability `bookmark_folders` (needs `bookmarks`). Bookmarks (§9.4.1) gain an
optional `folder` (a folder id, one level only). `GET`/`POST
/conversations/{c}/bookmark-folders` (`{ name, position? }`, name 1 to 60
characters, at most 20 folders), `PATCH`/`DELETE .../{id}` (`{ name?,
position? }`; deleting moves its bookmarks to the top level). Bookmarks are
created and patched with `folder` (`null` for none). Positions are dense per
folder. Changes send `bookmarks_changed`.

#### 9.40.9 Admin analytics

**Privacy (additive).** The call needs a token with the `admin` scope.
`top_conversations` lists public channels by id; private and direct (and group)
conversations appear only as two totals, `{ conversation: null, kind: "private" }`
and `{ conversation: null, kind: "direct" }`, never by id or name. Turning
`member_analytics` off deletes the per-member rows already kept.

Capability `analytics` (admins and owners only, `403` otherwise). `GET
/admin/analytics?from=&to=&granularity=day|week|month` (dates `YYYY-MM-DD`,
UTC; at most 400 days) returns `{ from, to, granularity, series: [{ day,
messages: { public, private, direct }, files, storage_bytes, active_members,
active_7d, active_28d }], top_conversations: [{ conversation, name,
messages }], members?: [{ user, last_active, messages }] }`. The server keeps
daily counters updated in the write path of posts and uploads; it never scans
messages for a request and tracks no reads. `last_active` is a date. Rollups
older than 13 months are deleted. With the setting `member_analytics` off,
`members` is absent and only aggregates are kept and returned.

New durable events: `list_updated`, `list_removed`, `list_row_comment`, `templates_changed`.
`message_updated` also covers poll votes (frames built for each viewer).

### 9.11 Workflows (`workflows`)

**Security rules (additive, round three).**

- A workflow whose trigger is `message_posted`, `reaction_added` or
  `member_joined` is created, changed and published only when its owner can read
  the trigger conversation (`404` otherwise). When the owner later loses access,
  the workflow does not fire and is unpublished (`state: draft`, `reason:
  owner_lost_access`).
- Only the owner changes the definition (trigger, steps, `allow_automated`),
  publishes and rotates the webhook secret (`403` for anyone else). Admins
  with the `admin` scope may read, unpublish, delete and take over; without it
  another member's workflow is `404` for them too. A takeover cancels queued, running and
  waiting runs and open forms of the old owner and clears the inbound webhook
  secret (a new one is issued by the next publish or rotation).
- A manual run needs a `conversation` (`400` without) that the workflow lists
  (when it lists any) and that the runner is a member of. Manual runs have their
  own budget (20 per person and hour, 300 per workflow and hour); a workspace
  starts at most 600 runs per hour.
- A target that comes from run-time variables (`input.*`, `form.*`, `hook.*`) must
  also be allowed for the person the run acts for (a member of the conversation);
  a run with no person (webhook, schedule) refuses such targets. The workflow
  identity posts only in conversations its owner is a member of.
- Rendered text is plain text: a variable never becomes a mention, broadcast or
  markup. The outbound `webhook` step builds its body as JSON from the `body`
  template (a JSON document; variables fill string values only) and
  percent-encodes variables in the URL, which takes variables only in its path
  and query, never in the scheme, host or port. With the `Delivery` part left out
  of a process, outbound steps fail with `delivery_off`.
- The inbound secret may also be sent as `POST /v1/workflow-hooks` with the header
  `X-Parla-Workflow-Secret: wfh_...` (preferred: URLs reach logs); the path form
  still works.

No-code automation. Paths are under `/v1/workspaces/{w}`. A workflow belongs
to a workspace and has one trigger and an ordered list of steps. It acts
through a built-in **workflow bot** (a bot member with handle `workflows`
that the server creates on first use and that is never a member of a
conversation longer than one write), but every permission check uses the
rights of the workflow's **owner** at the moment a step runs.

- **Object.** `{ id, name, description, owner, state, reason?,
  schema_version, version, trigger, steps, allow_automated, webhook?,
  created, updated }`. `state` is `draft`, `published` or `inactive`;
  `reason` is set for `inactive` (`owner_deactivated`, `owner_lost_access` or
  `unpublished_by_admin`). `schema_version` is 1; a body with another value is
  `400`. `name` is 1 to 80 characters, `description` at most 300. The
  definition (`trigger` and `steps`) is validated when it is stored and again
  when it is published: at most 20 steps and 64 KiB of JSON, unknown fields and types are `400`, and the message names the path (`steps[2].to`).
  At most 100 workflows per workspace (`413 too_large`).
- **Who.** Workspace owners and admins create workflows; a plain member may
  when the workspace permission `create_workflows` (§11) is `members`
  (default `admins`; `403 forbidden`, `detail.policy` `create_workflows`
  otherwise; also in `policies.can`). Guests and bots may not. The owner and
  workspace admins list, read, change, publish, unpublish, run and delete a
  workflow; anyone else gets `404`.
- **Calls.** `POST /workflows` (`201`), `GET /workflows` (`{ items }`: all for
  admins with the `admin` scope, the caller's own for anyone else), `GET /workflows/{id}`, `PATCH
  /workflows/{id}` with `name`, `description`, `trigger`, `steps`,
  `allow_automated` (a change of the definition raises `version` by one and
  returns a published workflow to `draft`), `DELETE /workflows/{id}` (`204`),
  `POST /workflows/{id}/publish` and `POST /workflows/{id}/unpublish` (`200`,
  the workflow; only a published workflow reacts to its trigger).
  `GET /workflows/{id}/versions` lists the last 20 versions `{ version,
  created, by, trigger, steps }`, newest first. `POST
  /workflows/{id}/takeover` (admins; `200`) makes the caller the owner of a
  workflow whose owner left, sets it to `draft` and clears `reason`.
- **Triggers.** `trigger.kind` is one of
  - `manual`: `{ kind, conversations? }`. Run by a person with `POST
    /workflows/{id}/run` `{ conversation?, variables? }` (`202 { run }`). The
    caller must be able to read the conversation (`404` otherwise) and, when
    `conversations` is given, the conversation must be listed. `GET
    /workflow-shortcuts?conversation={c}` returns `{ items: [{ id, name,
    description }] }`, the published manual workflows the caller may start in
    that conversation, for a client's shortcut menu.
  - `schedule`: `{ kind, at }` (one run, at a time in microseconds) or `{
    kind, recurrence }` with `recurrence` one of `daily`, `weekly`, `monthly`, `yearly` or `weekdays` (as in §9.4.1); recurring
    times are read in the **owner's time zone** (§9.1, or the workspace
    default). The scheduler (§5.6) runs them; a missed run during downtime is
    run once when the server returns.
  - `member_joined`: `{ kind, conversation }`; fires when a person other than a
    bot becomes a member of that conversation.
  - `reaction_added`: `{ kind, conversation, emoji? }`; fires when someone adds
    a reaction (any, or the named one) to a message there.
  - `message_posted`: `{ kind, conversation, phrase }`; fires when a message
    contains the phrase as a whole phrase, ignoring case (the rule of §9.9.5).
  - `channel_created` (capability `workflow_actions`): `{ kind }`; fires when
    a **public** channel is created in the workspace (never for private
    channels, direct or group conversations) by a person; the owner must be
    able to read the channel, else that channel is skipped. Variables:
    `trigger.conversation`, `trigger.channel_name`, `trigger.user` (the creator).
    A channel made by a bot starts it only with `allow_automated`; a channel
    made by a `create_channel` step continues the chain one level deeper
    (`depth`, at most 3) instead of starting a new one.
  - `webhook`: `{ kind, variables: [name] }` (at most 10 names of `a-z`, `0-9`
    and `_`). Creating or publishing it returns `webhook: { url }` once: a URL
    `/v1/workflow-hooks/{secret}` whose `secret` is `wfh_` and 43 random
    characters, stored only as a hash. `POST /workflows/{id}/webhook/rotate`
    issues a new URL and invalidates the old one at once. `POST
    /v1/workflow-hooks/{secret}` needs no other credential, takes a JSON object
    of the declared variables (strings of at most 1000 characters; undeclared
    names are ignored) and answers `202 { run }`, or `404` for an unknown or
    unpublished secret. Webhook calls are limited per secret (§6.7).
- **Variables.** Text of steps may use `{{name}}`. Built-in: `trigger.kind`,
  `trigger.user` and `trigger.user_handle` (the person who caused the run, if any), `input.{name}` (variables of a manual run), `trigger.conversation`,
  `trigger.message` (the text that matched), `trigger.message_ts` (the timestamp
  of the message that matched, of the message reacted to, as text), `trigger.emoji`,
  `trigger.channel_name`, `channel.id` and `channel.name` (set by `create_channel`), `owner`, and the
  declared webhook variables as `hook.{name}`; a form adds `form.{name}` for
  each field, and a webhook step the names it maps. An unknown name renders as
  an empty string. Values are plain text of at most 2000 characters; a
  rendered message obeys the message limits. A rendered text is never parsed
  as rich markup or mentions beyond its plain text.
- **Steps.** `{ type, ... }`:
  - `send_message`: `{ to, text }` with `to` one of `{ conversation }`, `{ user }`
    (a direct conversation with that person) or `{ variable }` (the name of a
    variable holding a conversation or a person). Posted as the workflow bot.
  - `form`: `{ title, fields, submit_label?, to? }`. `to` is `trigger_user`
    (default, or the owner when the run has no person) or `owner`. See Forms.
  - `add_to_conversation`: `{ conversation, user? , variable? }` adds a person
    to a conversation as the owner would.
  - `create_document`: `{ template, title }`; `add_list_row`: `{ list, values }`.
    They act with the owner's rights; an unknown template or list fails the step with `not_found`. When the server has no lists (checked when the step runs), `add_list_row` is recorded `failed` with error `feature_unavailable` and the run goes on.
  - `webhook`: `{ url, body?, map? }` posts JSON (`body` is a template string)
    through the guarded fetcher of §15 with the same address rules as
    subscriptions (`https` only, no private addresses, no redirects, answer
    read up to 64 KiB). `map` is `{ variable: "/json/pointer" }`; each mapped
    value is stored as text of at most 2000 characters, the rest of the answer
    is dropped. A failed call fails the step.
  - `wait`: `{ seconds }` (1 to 2592000); the run sleeps through the
    scheduler, not in memory, and survives a restart.
  - `condition`: `{ variable, equals | contains }` (exactly one); when it does not hold the run ends with status `stopped`, else it continues.
  - `if` (capability `workflow_branches`): `{ variable, equals | contains,
    then: [step], else?: [step] }`, a real branch: when the test holds the
    `then` arm runs, else the `else` arm (when given); the run then goes on
    with the step after the `if`. `then` and `else` are 1 to 10 steps each,
    of any type (also `if`, `form`, `wait` and `condition`; a `condition` that
    does not hold still stops the whole run), `if` nests at most 3 levels and
    a definition has at most 50 steps in all, arms included (the top level is
    still at most 20). An error names the path (`steps[0].then[1]`). A run
    stores nothing about the arm it did not take.
  - `reply_in_thread` (capability `workflow_actions`): `{ text,
    conversation?, message_ts? }` posts `text` as the workflow bot under the
    thread of a message. `conversation` defaults to `{{trigger.conversation}}`
    and `message_ts` to `{{trigger.message_ts}}` (the message that matched a
    `message_posted` or `reaction_added` trigger); for a manual run give both,
    for example `{{input.ts}}`. When the message is itself a reply, the reply
    goes under its thread root. The owner must be able to post there
    (`forbidden`); a message that does not exist is `not_found`, a timestamp
    that is not a number `invalid`.
  - `create_channel`: `{ name, private?, topic? }` makes a public (or, with
    `private`, private) channel as the owner would by hand: the owner is its
    creator and member, the owner's channel-creation permission applies
    (`forbidden`) and the name rules of §8.6 (`invalid`, also for a name that
    is taken). A definition holds at most 3 `create_channel` steps, both arms
    of an `if` counted (`400`), and one person's workflows create at most 20
    channels an hour (the step then fails `invalid`). The step sets the variables `channel.id` and `channel.name`
    for the steps after it. `topic` is at most 250 characters after
    rendering.
  - `set_topic`: `{ topic, conversation? }` (`conversation` defaults to
    `{{trigger.conversation}}`; `topic` at most 250 characters after
    rendering, else `invalid`; an empty topic clears it) with the owner's
    rights over the conversation, as `PATCH /conversations/{c}` (§8.6).
  - `add_reaction`: `{ emoji, conversation?, message_ts? }` (defaults as for
    `reply_in_thread`) adds the reaction as the workflow bot. The owner must be
    a member of the conversation (`forbidden`); the emoji rules of §8.3
    apply (`invalid`). A reaction that is already there is not an error.
  - `update_list_row`: `{ list, row, values }` merges `values` (column id to
    text; text may use variables) into a row of a list the owner may edit, as
    the owner. An unknown list or row is `not_found`; without lists on the
    server the step is recorded `failed` with `feature_unavailable` and the
    run goes on, as for `add_list_row`.
  A step that fails ends the run `failed` except as stated for the two
  optional features. A step the owner may not perform (a conversation they
  cannot post in, a permission they lack) fails the run with the recorded
  reason `forbidden`, exactly like the older steps.
- **Forms.** `fields` is 1 to 50 of `{ name, label, type, required?, options?,
  placeholder? }` where `name` is `a-z`, `0-9` and `_` (unique), `label` at most
  75 characters and `type` one of `short_text` (at most 200 characters),
  `long_text` (at most 4000), `select` (one of `options`), `multi_select`
  (a list of `options`), `person` (a user id of a workspace member), `date`
  (`YYYY-MM-DD`) and `checkbox` (boolean). `options` is 1 to 25 of `{ value,
  label }` (labels at most 75, values at most 100). With `interactive_elements`
  there are six more types: `time` (`HH:MM`), `conversation` (the id of a
  conversation the person submitting can read, else the field is refused),
  `radio_buttons` (one of `options`) and `checkboxes` (a list of `options`;
  both take 1 to 10 options of `{ value, label, description? }`), `multi_person`
  (a list of distinct workspace members) and `multi_conversation` (a list of
  distinct conversations the person can read). Five more types: `number` (a
  JSON number; `min` and `max` bound it, `decimal: true` allows fractions,
  otherwise only whole numbers), `email` (one address, at most 254 characters,
  `name@host.tld`), `url` (an `http` or `https` address of at most 2000
  characters without credentials or white space), `file` (the id of a file the
  submitter may use: their own upload, or a file of a message they can read,
  checked when the form is submitted, else the field is refused; no `initial`)
  and `rich_text` (a `{ blocks }` of rich text, §8.7: paragraphs, headings,
  quotes, lists, code and dividers, at most 4000 characters of text and 16 KiB;
  card and call blocks are refused). `min`, `max` and `decimal` are `400` on any
  other type, `min` above `max` is `400`. A field may carry `initial` (a
  value that fits its type and, for choices, its options) and `max_selected`
  (1 to 100, for `multi_select`, `multi_person` and `multi_conversation`; at
  most that many values). An `overflow` menu is for messages only: as a field
  type it is `400`, as the product allows overflow menus in neither forms nor
  dialogs. The server sends the
  person the ephemeral event `form_opened { form, title, fields,
  submit_label, expires, source }` where `form` is the **handle** (`wfm_` and 32
  random characters, stored only as a hash), `source` is `{ kind: "workflow",
  workflow, name }` and `expires` 24 hours after. The handle is bound to that
  person, works once and is refused for anyone else (`404`).
  `POST /forms/{handle}` with `{ values }` submits it: a violation is `400`
  with `detail.fields` `{ field: message }` and the form stays open; a
  success is `200 { ok: true }` and spends the handle (`410 gone` after, or
  after `expires`). `DELETE /forms/{handle}` cancels it (`204`; the run ends
  `stopped`). The same call and event carry modals (§9.12): `source.kind` is
  then `bot`.
- **Runs.** `GET /workflows/{id}/runs` (newest first, `{ items, next_cursor }`)
  and `GET /workflows/{id}/runs/{run}` show `{ id, workflow, version, status,
  trigger, depth, steps: [{ index, type, status, error?, at, path?, branch? }], started,
  finished? }` to the owner and admins with the `admin` scope. `status` is `queued`, `running`,
  `waiting`, `completed`, `failed` or `stopped`; a step is `ok`, `skipped`,
  `failed` or `waiting`. `path` is the step's place in the definition (`2`,
  `2.then.0`, `2.else.1`; `index` counts the steps in the order the run laid
  them out) and `branch` (`then` or `else`) tells which arm an `if` chose. Only the last 100 runs of a workflow are kept.
  Errors are short codes (`forbidden`, `not_found`, `feature_unavailable`,
  `blocked`, `timeout`, `status_500`, `invalid`, `expired`); never a URL or a
  response body.
- **Rights and loops.** A step runs with the owner's rights: a conversation
  the owner cannot read or post in (or a person they could not add) fails the
  step with `forbidden`, and an owner who is no longer a member of the
  workspace makes the workflow `inactive`. A workflow never fires on messages
  or reactions of the workflow bot or of any other bot or webhook unless
  `allow_automated` is true, and never on its own run's output unless it is;
  a chain of runs caused by workflow output is at most 3 deep (`depth`), including a `member_joined` workflow started by an `add_to_conversation` step, which continues the chain one level deeper instead of starting a new one. A
  workflow runs at most 60 times per hour (extra triggers are dropped), a person may start at most 20 manual runs per hour of one workflow, and at most 20 runs of a workflow are queued, executing or waiting at once. A dropped manual or webhook start is `429 rate_limited`.
- **Owner leaves.** When the owner is deactivated or removed from the
  workspace, the workflow becomes `inactive` with `reason`
  `owner_deactivated`, waiting runs end `failed` and scheduled work is
  cancelled; an admin may take it over.
- **Event.** `workflow_changed { workflow }` goes (durably) to the owner
  when a workflow's state changes by something other than the owner's own
  call.

### 9.11a Apps in workflows (`workflow_app_steps`)

- **Trigger `list_row_changed`** `{ kind, list }`: fires when a row of that list
  is created, updated or deleted. The owner must be able to read the list
  (`404` at creation, the workflow stops being run for an owner who lost it).
  Variables `trigger.list`, `trigger.row`, `trigger.change` (`created`,
  `updated`, `deleted`) and `trigger.user`. A change made by a workflow's own
  run (`update_list_row`, `add_list_row`) never starts that workflow; it starts
  others only when they allow automated starts, one level deeper (the depth
  limit of §9.11 applies).
- **Steps supplied by apps.** A bot registers a step of its own with `POST
  /workflow-steps` `{ name, description?, inputs, outputs }` (a person who
  manages the bot adds `bot`): `201` when new, `200` when it replaces one.
  Inputs and outputs are lists of `{ name, type, required?, description? }`,
  `type` one of `text`, `user`, `channel`, `number`, `boolean`; at most 20
  of each, distinct names of a-z, 0-9 and `_`; at most 50 steps per bot.
  `GET /workflow-steps` lists the steps of the workspace, `DELETE
  /workflow-steps/{bot}/{name}` (`204`) removes one. A step belongs to its
  bot and to the workspace it was registered in; only workflows of that
  workspace use it.
- **Using it.** A workflow step `{ type: "app", bot, step, as?, inputs: { name:
  template } }`. Creating, editing or publishing a workflow refuses (`400`) a
  step that is not registered, an input it does not take or a required input
  that is missing. Steps per definition and run rates are those of §9.11.
- **Running.** When the run reaches the step, inputs are rendered and checked
  against their types (`number` and `boolean` from their text; a `user` must be
  a member, a `channel` one the owner can read); a mismatch fails the step with
  `invalid`, a registration that has gone with `broken`. The run is saved
  `waiting` and holds no thread or timer, only one job due 15 minutes later. The bot gets an `interaction`
  (§9.9.4) whose `data` is `{ kind: "step_executed", run, step, name, inputs,
  workflow, user, deadline }` (`inputs` typed). A bot that is not
  listening fails the step with `unavailable`. Interactions of different steps
  are not ordered.
- **Answering.** `POST /workflow-runs/{run}/steps/{step}/complete` with
  `{ outputs? }` and `.../fail` with `{ error? }` (at most 200 characters),
  both `204`, accepted only from that bot, once, while the step waits: a person
  is `403`, an unknown run `404`, and any other case (another bot, an answer
  already given, a timeout, a step that is not waiting) is `409`. Outputs
  must be declared and fit their types (`400`, and the step still waits); a
  `channel` output is one the run's owner can read and a `user` output an
  active member the owner can see. They
  become variables `{as}.{output}` (`as` defaults to the step name) for later
  steps. `fail` ends the run `failed` with `error` `app_failed` and the text as
  `detail` on the step result.
- **Timeout and removal.** Nobody answered in 15 minutes: the run is `failed`
  with `timeout`. Removing the bot fails the runs waiting on it (`app_removed`),
  deletes its steps and makes the workflows that use them `inactive` with
  `reason` `app_removed`.
- **Buttons.** `send_message` takes `buttons: [{ id, label }]` (1 to 5, ids
  of 1 to 64 letters, digits, `_ - .`, distinct, labels 1 to 30). The message
  gets an `actions` block of buttons and the run waits. A click through `POST
  /conversations/{c}/messages/{ts}/actions/{id}` (§9.9.4) by any member who can
  see the message continues the run (`202 { run }`) with variables
  `button.action`, `button.label`, `button.value` and `button.user`.
  `button.value` is the value the message's button carries (its id); a `value`
  sent with the click is ignored. The wait is written in the same transaction
  as the message, so a click can never find the message without it; a click
  that arrives before the run is asleep is `409` and may be repeated. A
  workspace holds at most 1000 waiting runs: a step that would exceed it fails
  with `invalid` (an app step with `too_many_waits`). Stopping a run (taking
  the workflow over, deleting it, removing a bot it uses, deactivating its
  owner) closes its waits and their jobs. The first
  click wins: the others get `409`; an id the message does not have is `404`.
  The wait ends after 7 days: the run is `failed` with `timeout` (through one
  job, as for an app step) and later clicks are `409`.

### 9.12 Bot surfaces (`bot_modals`, `bot_home`, `bot_shortcuts`)

For bots only; each capability is independent. A person never calls the bot
side of these paths (`403`/`404`).

- **Modals (`bot_modals`).** A bot answers a command or interaction handle
  (§9.9.2, §9.9.4) with `POST /responses/{handle}` `{ mode: "modal", modal }`
  where `modal` is `{ title, fields, submit_label?, callback?,
  private_metadata? }`: `title` 1 to 80 characters, `fields` as in the forms
  of §9.11, `submit_label` at most 25, `callback` at most 100 and
  `private_metadata` at most 2000 characters (returned to the bot unchanged).
  An invalid description is `400` with `detail.field`. The server sends the
  invoking person the ephemeral event `form_opened` (§9.11) with `source: {
  kind: "bot", bot }` and a single-use handle that expires after 10 minutes.
  Opening a modal uses one answer of the handle. `POST /forms/{handle}`
  validates `values` by the field rules and, on success, delivers the bot an
  `interaction` event `{ interaction, kind: "modal_submit", user, form:
  { callback, private_metadata }, values, response, deadline }`, where
  `response` is a handle as in §9.9.4 (30 minutes, 5 answers), and answers `202`.
- **Blocks and controls in a view (`app_view_actions`).** A modal description
  may also carry `blocks`: at most 50 of `section`, `context`, `divider`, an
  image by address and `actions` (§9.9.4, §9.9.8), with control ids unique in
  the view and at most 25 controls and 10 images by address. A view of blocks
  alone may leave `fields` empty. The blocks are in the events `form_opened`,
  `form_updated` and `form_errors` (`blocks`), and an update replaces them.
  A `select` or `multi_select` may give `options_query: {
  min_length? }` (1 to 10, default 1) instead of a list of options (a list,
  if given, is a first page); this holds in a view and in a message (below). The images of a view are served by `GET
  /forms/{handle}/images/{n}` (for the person the view was opened for; the
  rules of §9.9.8: fetched when asked, through the preview fetcher, never when
  the view is opened).
- **`view_action`.** `POST /forms/{handle}/actions/{action}` with `{ hash,
  value?, values? }`: the person the view was opened for used a control (any
  other caller is `404`; an expired or closed view `410`). `hash` must be the
  current hash of the view, else `409 conflict` and nothing is delivered; a
  view under another one of its stack takes no actions (`409`). The value is
  checked as for a click (§9.9.4); a select with `options_query` takes any
  value of 1 to 200 characters, a multi select distinct values. Clicks are
  limited to 10 in a burst and 1 a second per person (`429`). The call
  answers `202 { interaction }` and delivers the bot `interaction` `{
  interaction, kind: "view_action", user, conversation?, form: { callback,
  private_metadata, view, hash, depth }, action: { id, kind, value, values? },
  response, deadline }`, signed and delivered like the other interactions (`503`
  when the bot is not listening). The bot answers with `PUT /views/{view}` and
  the `hash` it was sent.
- **Options from the bot.** `POST /forms/{handle}/options` with `{ action,
  query, hash }` for a select with `options_query`: `query` is at least
  `min_length` and at most 200 characters (`400`), `action` names a select of
  that kind (`400`, unknown `404`), `hash` is required (`400` when missing) and
  must be current (`409`). The
  server sends the bot's first active subscription for `interaction` (§9.9.3,
  the same address rules and signing, one attempt and no retries) the body
  `{ id, type: "interaction", workspace, time, data: { type: "interaction",
  interaction, kind: "options_query", user, query, conversation?, form: {
  callback, private_metadata, view, hash, depth }, action: { id, kind } } }`
  and waits at most 3 seconds. The bot answers `2xx` with `{ options: [{
  value, label, description? }] }`: at most 100 options (more are cut), `value`
  1 to 200, `label` 1 to 75 and `description` at most 75 characters, values
  distinct. The call answers `200 { options }`. Anything else (no endpoint,
  an error status, a refused address, a bad answer, no answer in time) is still
  `200`, with `options: []` and `error`: `timeout`, `unavailable` or
  `invalid_response`. Limited to 10 in a burst and 5 a second per person (`429`).
  `DELETE /forms/{handle}` delivers `{ kind: "modal_cancel", ... }` without
  `values`. Delivery errors are as in §9.9.2 (`503` when the bot is not
  listening; the form stays open). The bot may answer the submit handle with
  `{ mode: "modal_errors", errors: { field: message } }`: the form reopens for that person with the ephemeral event `form_errors { form, errors, title, fields, submit_label, expires }`, where `form` is a **new** single-use handle (the old one stays spent), or with any other mode as before. The handle answers only the submission it came from: after a `modal_update` replaced that view the same handle is `400` for `modal_errors`, so a view never has two live copies.
- **Options in a message.** `POST /conversations/{c}/messages/{ts}/options`
  with `{ action, query, hash }` does the same for a `select` or `multi_select`
  of a message (an `actions` element or a section accessory) that has
  `options_query`. The caller must be able to read the conversation (`404`
  otherwise); `hash` is required and names the message as it is now: its
  `edited` time as a decimal string, `"0"` when it was never edited (`409` when
  stale). The message must be an app's (`400` for a person's or a webhook's);
  `query` and `action` are checked as for a view; the round trip, the 3 second
  limit, the answer and the rate limit are those of `POST /forms/{handle}/options`.
  The app gets the `options_query` interaction with `form: null` and `message:
  { conversation, ts, hash }`. Scope `chat_write`.
- **Views: update, push, close (`modal_views`).** Every modal is a **view**
  with a stable `view` id (`vw_...`) and a `hash`, which changes with every
  replacement; `form_opened` (and `form_errors`) carry `view`, `hash` and
  `depth` (1 for a first view), and answering with `modal` returns `{ ok, view,
  hash }`. A bot only touches its own views (`404` for another's, an unknown
  or a closed one, and for a person).
  - *Update.* `PUT /views/{view}` with `{ modal, hash? }` (`modal` as above)
    replaces title, fields, submit label, callback and metadata of the view and
    answers `{ view, hash }` with the new hash. With a `hash` that is not the
    view's current one it is `409 conflict` and nothing changes (a lost
    update); without one the replacement is unconditional. The person's
    clients get the ephemeral event `form_updated { view, hash, depth, title,
    fields, submit_label, expires, form? }` and keep the view's handle; a
    replacement gets 10 more minutes. The same through an answer handle:
    `POST /responses/{handle}` with `{ mode: "modal_update", view?, hash?,
    modal }`, where `view` may be left out when the handle answers a
    `modal_submit` (it then names the submitted view). Updating a view that
    was already submitted reopens it under a **new** handle, sent as `form` in
    `form_updated`, and the old handle stays spent.
  - *Push.* `POST /views/{view}/push` with `{ modal }`, or `{ mode:
    "modal_push", view?, modal }` on a handle, opens a new view on top of the
    stack `view` is in: `form_opened` with the new `view`, `depth` 2 or 3. A
    stack holds at most **3** views; a fourth, or a push under the view that is
    on top, is `409 conflict`. A view that was submitted stays in the stack
    below the one pushed on it.
  - *Close.* The person closes the top view with `DELETE /forms/{handle}`:
    the view pops and the bot gets `modal_cancel` with `form.view`,
    `form.depth` and `form.cleared` (the views above it, which close with it,
    top first; empty for the top view). Closing a view that is not on top
    closes everything above it. The person's clients get the ephemeral event
    `form_closed { view, reason: "cancelled", depth }` for each view that
    closed. Only the top view can be submitted (`409`); the other handles
    wait. Submission (`modal_submit`) now carries `form.view`, `form.hash` and
    `form.depth`. Views of a stack expire 10 minutes after their last change
    and a view that was submitted counts in its stack until then.
- **Home view (`bot_home`).** `PUT /bots/{id}/home` (a default view) and `PUT
  /bots/{id}/home/{user}` (one person's view) with `{ content }` (rich
  content with `actions`, §8.7, §9.9.4; at most 64 KiB) by the bot itself or
  its owner (scope `write`); `204`. `GET /bots/{id}/home` returns `{ bot,
  content, updated }` for the caller (their own view, else the default, else
  `404`) and sends the bot the ephemeral event `home_opened { user }`
  (limited to one per person and bot every 10 seconds; no answer when the
  bot is not listening). `POST /bots/{id}/home/actions/{action_id}` `{ value?
  }` clicks a control of the caller's view, delivered to the bot as `{ kind:
  "home_action", user, action, response, deadline }`.
- **Shortcuts (`bot_shortcuts`).** A bot registers with `POST /shortcuts` `{
  id, kind, name, description?, bot? }` (`kind` `global` or `message`; `id` 1
  to 64 of `a-z`, `0-9`, `_`, `-`, `.`; `name` at most 40; `description` at most
  100; scope `commands`; the bot's owner, or an admin with the `admin`
  scope, names `bot`; at most 20 per bot;
  `409` for a duplicate id), removes with `DELETE /shortcuts/{bot}/{id}`
  (`204`), and everyone lists with `GET /shortcuts` (`{ items: [{ bot, id,
  kind, name, description }] }`). The event `shortcuts_changed` (to the
  workspace) tells clients to refetch. `POST /shortcuts/{bot}/{id}/invoke`
  `{ conversation?, message_ts? }` delivers the bot `interaction` `{ kind:
  "shortcut", shortcut, user, conversation?, message?, response, deadline }`
  and answers `202 { interaction }`. A message shortcut needs `conversation`
  and `message_ts` and the invoker must be able to read that message (`404`
  otherwise); the event then carries the message as the bot may see it only
  when the bot is a member of the conversation, else just `{ ts }`.
  Invocations are limited like clicks (§9.9.4).
- Removing a bot (§9.9.1) removes its shortcuts, home views and open modals.

### 9.13 Installable integrations (`integrations`)

**Security rules (additive, round three).** An integration's bot gets tokens
only through the OAuth exchange, with scopes never wider than were granted:
people cannot mint or rotate its tokens (`403`). Only the
person who installed an integration reinstalls it, and only an admin widens the
scopes of theirs. A code
redeemed twice revokes the token it issued. `/workspaces/{w}/integrations/...`
needs the `admin` scope on a personal access token, and a session needs it for
what is not its member's own (§5.3) (and so does approving or
denying an invite request; listing one's own and submitting stay `read` and
`write`). The consent form carries a hidden `req` field, a digest of the
request it shows (client, redirect, scopes, state, challenge): `allow` and
`deny` with a stale `req`, for example after a second `authorize` in another tab,
answer `400`.

A third-party program that acts as one bot in one workspace, installed by
an OAuth consent. The first-party client flow (§5.3) is unchanged.

- **Registering.** `POST /integrations/clients` `{ name, description?,
  redirect_uris, scopes }` (workspace administrators; `201`) returns `{ id,
  name, description, redirect_uris, scopes, created, client_secret }`; `id`
  starts with `ic_`, `client_secret` (`ics_` and 43 random characters) is
  shown only now and on `POST /integrations/clients/{id}/rotate` and is stored
  only as a hash. `redirect_uris` is 1 to 5 absolute `https` URLs without
  fragment or credentials (`http://127.0.0.1` only for development when the
  server allows it) and each is compared **exactly**. `scopes` come from the
  list below. `GET /integrations/clients`, `DELETE /integrations/clients/{id}`
  (uninstalls it first, `204`). At most 20 clients per workspace.
- **Scopes.** The named scopes of §5.3.1 only (any other name is `400`);
  `admin` is never offered. The
  consent page and the client list (`scope_descriptions`: `{ scope: { en, es,
  ca } }`) give each scope a one-line plain description in the server's three
  languages. `PATCH /integrations/clients/{id}` narrows (§5.3.1).
- **Consent.** The authorisation endpoint `GET /oauth/authorize` (§5.3) takes
  `client_id` of an integration, an exactly registered `redirect_uri`,
  `state` (required), PKCE `S256` (required) and `scope` (a subset of the
  client's scopes; empty means all of them). After sign-in the person sees a
  consent page naming the integration, the workspace and every scope in
  words, with a form protected by the session's CSRF token (a post without it
  is refused). Approval is by a workspace administrator, or by any member when
  the permission `install_integrations` (§11, default `admins`) is `members`;
  a person who may not sees the refusal and the redirect carries `error=access_denied`.
  An app that another member installed is not approved here, whatever the person's
  role: the page (`403`) says so without naming that member. Either the person who
  installed it reinstalls it, or an administrator uninstalls it with the `admin`
  scope (`DELETE /integrations/{id}`) and installs it again. A new install is a
  new bot, with a new id: the old bot has left its conversations, and its
  commands, shortcuts and subscriptions are gone.
  Approval redirects with `code`, `state` and `iss`; denial with
  `error=access_denied`.
- **Install.** `POST /oauth/token` with `grant_type=authorization_code`,
  `client_id`, `client_secret`, `code`, `code_verifier`, `redirect_uri` and,
  optionally, `scope` (never wider than the granted scopes, else
  `invalid_scope`) installs the integration: the server creates a bot (handle
  from the client's name) owned by the approving person, a token limited to
  the granted scopes and the row of the installation. The secret is compared
  in constant time; a wrong secret is `401 invalid_client`. The answer is `{
  access_token, token_type: "Bearer", scope, workspace, bot, installation }`
  without a refresh token. A second approval by the same person replaces the
  token and scopes of the same bot.
- **Managing.** `GET /integrations` lists `{ items: [{ id, client, name, bot,
  scopes, installed_by, created }] }` for administrators (a member sees the
  ones they installed); `DELETE /integrations/{id}` (`204`, administrators and
  the installer) revokes the token, removes the bot as in §9.9.1 with its
  commands, shortcuts and subscriptions. A bot installed this way has no
  other tokens; the bot's owner leaving revokes it as in §9.9.1.
- **App requests.** When `install_integrations` is not `members`, a member (not
  a guest) who may not install can ask: `POST /integrations/requests` with
  `{ client, scopes?, reason? }` (`scopes` within the client's, default all of
  them; `reason` at most 500 characters) answers `201 { id, requester, client,
  client_name, reason, scopes, state: "pending", created }`; `409` when the
  caller may install directly or already has a pending request for the client,
  `404` for an unknown client, `400` for wider scopes, `429` past 10 a day.
  `GET /integrations/requests?state=` (`pending` by default; `approved`,
  `denied`, `all`) lists them for admins and a member's own for members.
  `POST /integrations/requests/{id}/approve` (`{ scopes? }`, a subset of the
  requested ones: "or fewer") installs the integration for the requester with
  those scopes (the bot is owned by the requester) and answers the request with
  `installation`; the requester then completes the app's consent page (§9.13
  Consent), which is open to them because they hold the installation, and
  cannot widen the scopes. When the requester is deactivated or no longer a
  member, approving installs nothing: the answer is the request with
  `state: "denied"`, a `note` that says why and no `installation`.
  `POST /integrations/requests/{id}/deny` takes `{
  note? }`. Deciding is for admins (`403` otherwise, `409` when already
  decided). Admins get `integration_request_added { id }` and the requester and
  admins get `integration_request_decided { id, state }` (durable, to those
  users).
- **Apps acting for a member (`app_user_tokens`, §9.13a).** See below.
- **Limits of an integration.** It is a bot (§9.9.1): it reads only
  conversations it is a member of, its token carries only the granted scopes
  and never `admin`, and a call outside them is `403` with `detail.scope`.

### 9.13a Apps acting for a member (`app_user_tokens`)

An app (an integration client, §9.13) can ask a member for a user-scoped
token that lets it act for them, through the same code flow as sign-in
(§5.1) and as the install in §9.13.

- **Scopes.** A client registers `user_scopes` (with `POST
  /integrations/clients`; `scopes` may then be empty, but not both) from this
  documented set: `status_write` (`PUT /v1/me/status`), `search_read` (`GET
  .../search/messages|files|conversations`), `post_as_user` (`POST
  .../conversations/{c}/messages`) and `conversations_read` (`GET
  .../conversations`). Anything else is `400`. Clients list `user_scopes` and
  `approved`.
- **Consent.** `GET /oauth/authorize` takes `user_scope` (a subset of the
  client's, space separated) instead of `scope`; both together, an unknown or
  unregistered scope, or the desktop client asking, redirects with
  `error=invalid_scope`. The redirect address is compared exactly with one
  registered; state and PKCE `S256` are required as in §9.13. After sign-in the
  member sees a page naming the app, the workspace and each scope in words
  (the workspace must be one they are in), and `allow` or `deny`, with the CSRF
  and request-digest protections of §9.13. A member of another workspace, a
  workspace that turned grants off, or an app that is not approved when
  approval is required get `error=access_denied`.
- **Exchange.** `POST /oauth/token` with `grant_type=authorization_code`,
  `client_id`, `client_secret`, `code`, `code_verifier`, `redirect_uri` and
  optionally a narrower `scope`; answers `{ access_token, token_type, scope,
  workspace, user, grant }`. The code is single use (a second use revokes the
  token it issued), expires as every code does, and a wrong secret, verifier or
  redirect address is `invalid_client`/`invalid_grant`; asking for a wider
  `scope` is `invalid_scope`. The token (`parla_ut_` and 43 characters) has no
  refresh token and is stored as a SHA-256 hash only. A member has one live
  grant per app (a new approval replaces the old) and at most 50 in all.
- **What a token can do.** Only the four scopes' calls plus `GET /v1/session`,
  in the workspace it was granted in, as the member and under their rights:
  everything else, administration included, is `403` with `detail.scope` (the
  scope it lacks, or empty when no scope would do). It stops working (`401`
  `token_revoked`) when it is revoked, the member is deactivated or removed from
  the workspace, or the app is deleted. It also stops (`401 token_revoked`)
  for as long as the workspace setting `app_user_tokens` is `off`, or is
  `approved` and the app's approval is withdrawn; the grant is kept, so the
  token works again when the setting or the approval is restored. Every way of
  ending all of a member's access (a password or second-factor reset by an
  administrator, an organisation owner or the operator, signing out everywhere
  and removal from the last workspace) revokes their user tokens too. So do
  the member's own changes that keep one device: changing the password,
  signing out the other devices (`keep_current=true`) and confirming a new
  email address; only the device session that did it survives. Each revoke
  writes the `app_grant_revoked` event (delivered to the member's connected
  sockets, as `{ type, id, client, user, by }`) and an integration log entry
  whose actor is who acted: the member, the administrator, or `operator` for
  the command line.
- **Reading through the member.** A user token posts text only: `POST
  .../messages` with `forwarded`, `files` or `draft_id` is `403` (otherwise the
  app could read any message or file the member can see). `GET /v1/session`
  lists only the workspace the token was granted in. `PUT /v1/me/status`
  (`status_write`) changes the member's status everywhere: a status belongs to
  the account, not to a workspace. A new approval of the same app revokes the
  earlier grant with the same event and log entry, and a code that is used a
  second time revokes the grant it produced (the link is recorded in the write
  that creates the grant).
- **Revoking a token.** `POST /oauth/revoke` (RFC 7009) with the token
  also revokes a user token, by the app that holds it.
- **Managing.** `GET /v1/me/app-grants` lists the caller's grants `{ id,
  workspace, client, app, scopes, created, last_used }`; `DELETE
  /v1/me/app-grants/{id}` (`204`) revokes one. `GET /workspaces/{w}/app-grants?
  client=&user=&limit=&cursor=` and `DELETE /workspaces/{w}/app-grants/{id}` are
  for workspace admins (`404` for a grant of another workspace). The member
  gets the durable event `app_grant_revoked { id, client, user, by }`.
  Grants and revocations are in the integration log (§9.62).
- **Setting and approval.** The workspace setting `app_user_tokens` is
  `members` (default: any member may grant), `approved` (only apps an admin
  approved) or `off`. `PUT /integrations/clients/{id}/approval` `{ approved }`
  (admins) sets the app's flag (not needed under `members`).

### 9.60 Activity, notification settings, push and invite requests

Paths are under `/v1/workspaces/{w}` unless written with `/v1/me`.

#### 9.60.1 Activity (`activity`)

`GET /activity?types=&unread=&cursor=&limit=` (a token needs `history_read`:
the items carry message bodies; `GET /saved` needs it too) lists, newest first, the items
that concern the caller: `{ items, next_cursor, unread }`. An item is `{ id,
type, created, read, conversation, ts, thread_root?, actor?, detail?, message
}`. `type` is `mention` (a `user` inline), `group_mention`, `broadcast`
(`@here`, `@channel`, `@everyone`), `thread_reply` (a reply in a thread the
caller follows), `reaction` (to the caller's message; `detail` is the emoji),
`keyword` (`detail` is the matched keyword), `invite` (the caller was added to
a conversation by someone else; `ts` is 0), `missed_call` (`detail` is the call
id), `reminder` (a saved item reached its due time), `reminder_due` (a
personal reminder fired, for the person it is for; `conversation` is empty,
`ts` is 0, `detail` is the reminder's text, `actor` the person who set it
when it was not them, and the item has `reminder: { id, text }`; it is unread
until seen, so a person who was away finds it later; a reminder posted into a
channel adds no item), `document_mention` and
`document_comment` (§9.10; `conversation` is empty, `ts` is 0, and the item has
`document: { id, title }` and, for a comment, `comment`: its id), and
`list_assigned`, `list_due`, `list_comment_mention` and `list_row_changed`
(§9.40.5a; `conversation` is empty, `ts` is 0, and the item has `list: { id,
title }`, `row` and, for a mention, `comment`). `types` is a comma
separated list of these; an unknown one is `400`; `unread=true` lists unread
items only; `limit` defaults to 30, at most 100; `cursor` is opaque.

- **Per viewer.** `message` is built for the caller when the page is read (the
  same object as in history) or is `null` for types that have none. Permission
  is checked at read time: an item whose conversation the caller can no longer
  read, or whose message was deleted, is left out of the page and of
  `unread`.
- **Read state.** `POST /activity/read` with `{ ids: [...] }` marks those
  items read, `{ all: true }` marks every item (with `types` only those of
  the types); it answers `200 { unread }`. Marking is idempotent.
- **Events.** `activity_added { item }` (the item as above, built for the
  viewer) and `activity_read { ids?, all?, unread }`, both durable and sent
  only to the user they concern.
- **Bounds.** The server keeps the newest 1000 items per user and drops older
  ones. The author of a message never gets an item for it, nor does anyone
  for a muted conversation. A reply that mentions someone makes one item of
  the strongest type, not two.
- `GET /counts` is unchanged; the number of unread items is `unread` of the
  activity page and of both events.

#### 9.60.2 Notification settings (`notification_settings`)

`GET` and `PUT /v1/me/notification-settings` hold the caller's account level
settings. `PUT` merges the fields it names and answers the whole object.

```json
{ "level": "mentions", "desktop": null, "mobile": null,
  "thread_replies": true, "keywords": true, "mobile_after_idle_minutes": 1,
  "schedule": { "start": "09:00", "end": "18:00", "days": ["mon", "tue", "wed", "thu", "fri"] },
  "sound": null, "badge": null }
```

`mobile_after_idle_minutes` (§9.60.3) is `0`, `1` (default), `2`, `5`, `10` or
`30`; any other value, and `null`, is `400`.

`level` is `all`, `mentions` (default) or `none`; `desktop` and `mobile` are
the same values or `null` (use `level`). `thread_replies` and `keywords`
switch those kinds of notification (default `true`). `schedule` is `null` or
the same object as the do-not-disturb schedule of §9.1 (`start`, `end`,
`days`) with the meaning inverted: notifications are wanted only inside the
window (outside it, and on days not listed, they are off), evaluated in the
time zone of the user's profile (`tz`, UTC when unset) with daylight saving
time. `sound` and `badge` are opaque client hints (any JSON
value up to 256 bytes) the server stores and returns. `notification_settings_changed`
(durable, to the user) follows a change. Invalid values are `400`.

Whether a message notifies a user on a device class (`desktop` or `mobile`)
is decided in one place and in this order: the user is not the author; the
conversation is not muted by them; their do-not-disturb (snooze or schedule)
is not active; their notification schedule is on; the per-conversation
`notify_level` (when not `default`) replaces the account level for that
conversation; otherwise the level of the device class, or `level`; `none`
notifies nobody, `mentions` only messages that mention the user (and keyword
hits when `keywords`, and direct and group conversation messages always count
as mentions), `all` every message; a thread reply to a followed thread counts
only when `thread_replies` is `true`.

#### 9.60.3 Push (`push`)

**Ownership and lifetime (additive).** A push token belongs to one person:
registering a token removes it from every other account, so a device handed to
someone else stops receiving the previous person's pushes. Tokens that begin with
the sealed-value prefix `enc1:` are refused (`400`). A device is removed when the
session that registered it is revoked.

The capability is present only when the operator configured a push sender.
`POST /v1/me/push-devices` with `{ platform, token, app_id, locale?,
device_class }` registers a device (`platform` is a short name such as
`ios`, `android` or `web`; `device_class` is `mobile` or `desktop`; `token` is
opaque, up to 4096 bytes and never returned) and answers `201 { id, platform,
app_id, locale, device_class, created }`; registering the same token again
answers `200` for the same device. `GET /v1/me/push-devices` lists the
caller's devices; `DELETE /v1/me/push-devices/{id}` removes one (`204`). At
most 20 devices per user (`413`). Without the capability they answer `422
unsupported`.

- **Privacy.** The workspace setting `push_payload` is `full`,
  `sender_and_conversation` (default; sender and conversation name, no text) or
  `minimal` (a generic notice with no names). `GET /settings` shows it, admins
  `PATCH` it.
- **Delivery.** A notifying message (§9.60.2, device class of the device)
  makes one job per device. The payload is
  `{ "collapse_key": <conversation id>, "badge": <unread count>, "title",
  "body", "conversation", "ts" }` with `title` and `body` shaped by the privacy
  setting; a newer payload for the same collapse key replaces an older one.
  The job is skipped when, at the time it runs, the user has read the message
  (or it was deleted, or they can no longer read the conversation), or their
  do-not-disturb, mute, level or schedule is off for it, or the idle rule
  below holds the push back or drops it. A mention
  of the user in a document, and a comment on a document they follow (§9.10),
  push the same way under the same preferences (a mention counts as a mention,
  a comment as a thread reply, a VIP's mention breaks through do-not-disturb;
  a document of a conversation the user muted tells them nothing): the payload
  is `{ "collapse_key": "doc:<id>", "badge", "title", "body", "document",
  "comment" }`, the title is the document's title and the body names the
  person and the action (no document text), shaped by the privacy setting; the
  job is skipped once the activity item was read. A call ring (a person rung
  into a direct or group call), a personal reminder that fires, a saved item
  that comes due and the list items `list_assigned`, `list_due`,
  `list_comment_mention` and `list_row_changed` push the same way, under the
  same preferences and the idle rule below (each counts as a mention, except
  `list_row_changed`, which counts as a thread reply): the payload is
  `{ "collapse_key", "badge", "title", "body", "item" }` with `item` the
  activity type or `call_ring`, plus `activity` (the item's id, and the job is
  skipped once it was read or left the person's sight), `conversation`, `ts`,
  `list`, `row` and `reminder` where they apply; a ring has `call` and
  `conversation`, is queued at once (the activity items wait 3 seconds), and is
  cancelled when the ring ends (answered, declined, missed or withdrawn). A
  reminder's text is in the body only under the `full` privacy setting.
  Failures retry with growing delay and stop after a few attempts.
- **Waiting for the desktop to go idle (`mobile_after_idle_minutes`).** A
  device with a push registration is a *mobile* device, any other a desktop or
  web one. Clients report activity with the socket frame `active` (§10.4); the
  server stores one last-active time per device, at most one write per 30
  seconds per device. When a push job runs: (1) if the push device's own
  socket is connected and reported activity in the last 30 seconds, nothing is
  sent (the app is in front); (2) if the person has no connected desktop
  socket, or has set their presence to `away`, or the setting is `0`, or no
  desktop has ever reported activity, the push is sent now; (3) otherwise the
  one job moves to the last desktop activity plus the setting, and when it
  runs again it sends the push only if no desktop reported activity since,
  and the message is still unread, not deleted and readable by the person
  (do-not-disturb, mute and levels are evaluated at that time, exactly as for
  an immediate push). No timer or polling is involved: the wait is the job's
  due time, and a newer notification for the same conversation replaces it.
- **Relay.** The built-in sender POSTs the payload as JSON to the operator's
  relay URL with the headers `X-Parla-Timestamp` and `X-Parla-Signature` (hex
  HMAC-SHA-256 over `timestamp "." body` with the relay key) and the device's
  `platform`, `app_id`, `token` and `locale` in the body. The relay talks to
  the platform's push service. The answer `410` or `{ "invalid_token": true }`
  removes the device. The server contacts only the address the operator
  configured, under the outbound rules of §9.9.3.

#### 9.60.4 Invite requests (`invite_requests`)

When the workspace permission `invite_workspace` is `admins` or `owners`, a
member who is not allowed to invite may ask: `POST /invite-requests` with
`{ email, reason?, channels?: [ids] }` answers `201 { id, email, reason,
channels, requester, state: "pending", created }` (a given email is a single
pending request per requester; `409` on a repeat, `429` past 10 a day).
Admins with the `admin` scope `GET /invite-requests?state=` (`pending` by default; `approved`,
`denied`, `all`) to list, `POST /invite-requests/{id}/approve` to create the
invite (§5.8, emailed when the server can send email; the answer is the
request with `invite_id`) and `POST /invite-requests/{id}/deny` (`{ note? }`).
Anyone else lists only their own. A token without `users_email_read` is listed the
requests without `email`. The requester gets `invite_request_decided { id,
state }` (durable, to that user); admins get `invite_request_added { id }` and
`invite_request_decided`. Members who are allowed to invite directly get `409`.

#### 9.60.5 Admin edits of a member

**Address changes (additive).** An administrator changes a member's `email` only
when the server can send email (otherwise `400`): the new address must confirm
it and the old one is told. It follows the rule for organisation-wide actions
(§11, sign-in controls).

`PATCH /admin/members/{u}` (§11) also takes `display_name`, `real_name`,
`title`, `pronouns`, `phone` and `email`. Owners edit anyone, admins edit
members and guests (`403` otherwise). A changed `email` must be unused
(`409`). When the server can send email, the account's address changes only
after the owner of the new address proves it: a six digit code is mailed to
the new address (10 minutes, a few wrong tries) and the member confirms it
with `POST /v1/me/email/confirm { code }` (`204`; `400` for a wrong code),
and the old address is told of the change. Confirming ends every other
device, personal access token and app grant of the member (the device that
confirms stays). Without email the address changes
at once. `member_updated` follows a change.

#### 9.60.6 Message activity (seen by)

`GET /conversations/{c}/messages/{ts}/seen` answers `{ seen_count,
member_count, seen_by? }` for a message of a conversation (not a thread
reply: `400`; a webhook or system message, which has no author: `400`; unknown: `404`) to its author and to admins who can read the
conversation (`403` for anyone else). It is derived from the members' read
markers: a member has seen the message when their marker has reached `ts`;
the author, bots, deactivated members and people who joined after the message
are not counted. Reading writes nothing extra. `seen_by` (user ids) is present
only when the audience is at most 50 members. The workspace setting
`message_seen_enabled` (§11) turns it off: `403` with `detail.policy`
`message_seen_enabled`.

#### 9.60.7 Workspace, channel and account settings (fourth audit, batch D2)

- **Calls off.** The workspace setting `calls_enabled` (default true) and a
  channel's `calls_allowed` (`PATCH /conversations/{c}`, a manager or an admin)
  decide whether calls start. Refusals are `403 forbidden` with `detail.policy`
  `calls_enabled` or `calls_allowed`; turning either off ends the running calls
  it covers. `policies.can.calls` is the workspace answer; a channel with calls
  off lists `can.calls: false` and `calls_allowed: false` in its `policies`.
- **Webinars.** The workspace setting `call_webinars` (`off`, `admins`,
  `managers` or `members`, default `managers`: conversation managers and
  admins, under `manage_channels`) decides who may start a webinar (§9.5.5);
  a refusal is `403 forbidden` with `detail.policy` `call_webinars`. Another
  value is `400` with `detail.field` `call_webinars`.
- **Real names.** The workspace setting `display_real_names` (boolean, default
  false) is read by every member in `GET /settings`; clients choose which name
  to show. The server does not rewrite names.
- **Invite note and guest end date.** `POST /admin/invites` takes `message` (at
  most 500 characters of plain text, line breaks allowed, no other control
  character; `400` otherwise) and, for a guest invite only, `guest_expires`
  (microseconds, ahead; `400` otherwise). The note is shown in the invitation
  mail (also when the invite is resent) and listed with the invite; the end date
  is listed too. When a guest joins with it, their membership ends at that time:
  one job per guest is armed for the moment (nothing polls) and removes the
  guest from the workspace, as a lazy removal on the first request after the
  date does. `POST /invite-requests/{id}/approve` takes an optional body
  `{ message }` for the mail.
- **Own email.** `POST /v1/me/email` `{ email, password?, code? }` asks to use a
  new address (`204`). The person proves who they are again as for other
  account changes (password, else a code of the authenticator, else a sign-in
  within ten minutes; `403`), the address must be valid (`400`) and unused
  (`409`), and the server must send mail (`400` otherwise). A six digit code
  goes to the new address and the old one is told. The address changes only
  when `POST /v1/me/email/confirm { code }` succeeds, which ends other devices,
  personal tokens and app grants as in §9.60.5.
- **Channel mentions.** `PATCH /conversations/{c}` takes `broadcast`:
  `everyone` (default), `managers` (the channel's managers and admins) or
  `admins` (a manager or an admin may change it; `400` for another value). A
  message that uses `@here`, `@channel` or `@everyone` from someone the rule
  leaves out is refused like the workspace rule: `403 forbidden`, `detail.policy`
  `broadcast`; plain messages still post. The channel lists `broadcast` in its
  `policies` and `can.use_broadcast: false` for readers the rule leaves out.
- **Locked names and email.** The workspace settings `members_edit_names` and
  `members_edit_email` (default true) lock `display_name` and `real_name` in
  `PATCH /v1/me/profile`, and `POST /v1/me/email`, for plain members and guests
  of the workspace (`403`, `detail.policy` the setting). Owners and admins are
  exempt, and an administrator may still edit a member (§9.60.5). A person
  in several workspaces is held by any workspace that locks them. A repeated
  value is not a change.
- **Recurring exports.** `POST /workspaces/{w}/export-schedules` `{ frequency:
  daily | weekly | monthly, no_files?, keep? }` (owner or admin, scope `admin`;
  `keep` 1 to 30, default 7) makes the workspace export (§11) recur: `201` with
  `{ id, workspace, creator, frequency, no_files, keep, next_run, created }`;
  one schedule per workspace (`409`); `GET` lists `{ schedules }`; `PATCH
  .../{id}` changes the fields create takes (`frequency`, `no_files`, `keep`;
  the same validation and the same right, with the schedule returned) and a
  new `frequency` re-arms the next run from now, one period of the new one
  away; `DELETE .../{id}` is `204`. The first run is one period after
  creation, and later
  runs keep the day and hour of that moment (a month is a calendar month). Each
  run is an ordinary export of the creator, listed in `GET /workspaces/{w}/exports`
  with `schedule` set, under the same limits as a hand-made one: a run is
  skipped while another export of the creator runs or the daily limit of three is
  used. Only the last `keep` results of a schedule are kept (older archives are
  deleted, and scheduled results are not removed by the seven day rule). A run
  by a creator who is no longer an owner or admin ends the schedule. The next
  run is one job armed at its time; nothing polls.

### 9.61 Posting by email (`email_posting`)

Capability `email_posting`, advertised only when the operator configured the
mail hand-off (`inbound_mail.domain` and `inbound_mail.secret`). Without it
every route below answers `422 unsupported`. Paths are under
`/v1/workspaces/{w}` except the hand-off.

**Workspace setting.** `GET`/`PATCH /settings` (admins) carry `email_posting`:
`off`, `admins` or `members` (default `members`). It decides who may create
an address; turned `off`, mail to existing addresses is dropped and the
addresses are kept. The channel's posting rule (§8.6) applies to the owner of
an address like to any post: an address is refused (`403`, `detail.policy`
`post`) where the person may not post, and mail to one that no longer may is
dropped and the address turned off.

**Forwarding addresses.**

- `POST /email-addresses` takes `{ conversation, allow_bulk? }` and returns
  `201` with `{ id, conversation, created_by, allow_bulk, disabled, created,
  last_used, address }`. `address` (`{random}@{inbound domain}`, a random
  local part of 160 bits in lower case) is shown once, here. The server keeps
  only its SHA-256. The caller must be a member of the conversation who may
  post in it, and the setting must allow them: `403` with `detail.policy`
  `email_posting` (setting, or a guest) or `post` (a channel only admins post
  in), `404` for a conversation they cannot see, `409` for an archived
  conversation or when they already have a live address for the conversation
  (one per conversation and creator; revoke it first). A person holds at most
  50 live addresses and may create ten in a burst, then ten an hour (`429
  rate_limited`).
- `GET /email-addresses?conversation=` lists `{ items }` without the address:
  an admin with the `admin` scope sees every live address of the workspace,
  anyone else their own.
  `disabled` is `true` after the creator lost the right to post (below); a
  disabled address stays until revoked.
- `DELETE /email-addresses/{id}` revokes (`204`): the creator or an admin with
  the `admin` scope; anyone else, and a revoked or unknown id, gets `404`. A revoked address
  stops working at once and its slot is free again; the server deletes its
  record and the Message-IDs it remembered.

**Hand-off.** The server does not listen for SMTP. The operator's mail system
posts each message it accepts for the inbound domain to `POST
{api_url}/v1/inbound/mail`, body the raw RFC 5322 message
(`message/rfc822`), with these headers:

- `X-Parla-Inbound-Secret`: the configured shared secret (compared in constant
  time). A missing or wrong secret, and a server without a configured secret,
  answer `401`.
- `X-Parla-Envelope-To`: the envelope recipient(s) the relay accepted the mail
  for, comma separated, optionally in angle brackets (it may be repeated).
  It is required: without it (or with no address in it) the answer is `400`.
  The `To` and `Cc` headers are never used to find an address, since the
  sender writes them and a mail copied to several envelope recipients would
  repeat in each. Only addresses at the inbound domain count; at most 20 are
  looked at; a mail to two addresses is posted through both.

**Which organisation.** One inbound domain and one secret serve the whole
server, but the call is resolved like every other: the organisation comes
from the host of the request (or its path prefix), not from the recipient
address. The relay therefore calls the URL of the organisation the address
belongs to; an address that belongs to another organisation is unknown there
and is dropped like any unknown address.

The answer never depends on the address. A message within the size cap
(`inbound_mail.max_message_bytes`, 10 MiB by default; `413 too_large`
above it) that parses gets `202` with `{ "status": "accepted" }` whether it
was posted or dropped: unknown, revoked or disabled address, wrong domain,
rate limited, duplicate, loop protection, creator no longer allowed, a hook's
veto. A body that is not a message at all, or a hand-off without the
envelope header, is `400`. A storage or internal failure is not a policy
decision and is not hidden: it answers `503` with `Retry-After`, and the relay
must keep the mail and retry. With several recipients, one failed delivery
makes the whole hand-off `503`; the retry is safe, because an address that
already posted the mail recognises its `Message-ID` and drops the repeat. A
relay should retry on a `5xx` or a connection failure and on nothing else.

**What is posted.** One message of `kind: "system"` (no `author`) in the
address's conversation, a durable `message_posted` event like any message. Its
content is the subject (bold), a line `Email from {address}, posted on behalf
of {creator}` (italic), a divider, and the body: `text/plain`, else the
`text/html` part reduced to text. Only `text` and `line_break` inlines are
made: nothing in a mail becomes a mention, broadcast, link or markup, and
HTML is never kept. `{address}` is the address of the `From` header only: its
display name is not authenticated and could imitate another sender, so it is
not shown. A body over the message limit, or of more than 1000 lines, is cut
(on a line where it can) before anything is rendered, leaving room for the
notes that follow it, and the full text is attached as a `.txt` file. Attachments and inline
images become files uploaded by the creator through the ordinary upload
rules (type sniffing, `limits.file_bytes`, the workspace quota,
`limits.files_per_message`, the `upload` policy); a file that is refused,
empty or over the count is not attached and a last paragraph names it
(`Files not attached: ...`). The message is posted in any case. Files
uploaded for a mail that is then dropped (a hook's veto, a duplicate, the
creator no longer allowed, an error) are deleted again.

**Safety.** At delivery the creator must still be a workspace member (not a
guest, not deactivated) and a member of the conversation, and the conversation
must not restrict posting to admins when they are not one: otherwise the mail
is dropped and the address is disabled. When the setting does not allow the
creator any more, or the conversation is archived, the mail is dropped and the
address is kept. Mail with `Auto-Submitted` other than `no`, with a null
return path, from the server's own sending address, or with `Precedence`
`bulk`, `list` or `junk` (unless the address was created with `allow_bulk`)
is dropped. A `Message-ID` already posted through the same address in the
last seven days is dropped. Each address has its own rate limit
(`rate_limits.inbound_mail_burst` and `_per_minute`); mail over it is
dropped. Message hooks see the final plain text of the message (subject,
sender line, body and notes) like any post and may veto or rewrite it; a
rewrite is posted as plain paragraphs.

### 9.62 Sign-in records and the integration log (`access_logs`)

Neither holds message content, neither is called an audit log, and neither
has an export: they are not part of an organisation export, so no address
leaves the server through one.

- **Sign-in records.** Every sign-in that completes (the code exchange of
  §5.1, whatever the method) writes `{ id, at, address, device, method,
  outcome }`: the client address, the device name the app gave, the `method`
  (`password`, `password+second_factor`, `email_code`, `email_code+second_factor`,
  `passkey`, `link`) and `outcome` (`success`; failed attempts are not
  recorded, the throttle and the security log handle them). At most 200 per
  member are kept (the oldest go first) and the housekeeping job deletes those
  older than 90 days (no new timer).
- `GET /v1/me/sign-ins?limit=&cursor=` lists the caller's own, newest first
  (`limit` 1 to 100, default 30; `400` otherwise); `GET
  /workspaces/{w}/members/{u}/sign-ins` the same for another member, allowed to
  the member, to organisation owners and to an admin of `w` who outranks the
  member in every workspace they are in (the account rule of §11); `403`
  otherwise, `404` for someone not in `w`. A user token (§9.13a) cannot read
  either, and any other token reads another member's only with the
  `admin` scope.
- **Integration log.** `GET /workspaces/{w}/integration-log?kind=&limit=&cursor=`
  (workspace admins, scope `admin`) lists `{ id, at, actor, kind, target: {
  kind, id, name } }` newest first. `kind` is `bot_created`, `bot_removed`,
  `bot_token_rotated`, `app_created`, `app_removed`, `app_secret_rotated`,
  `app_installed`, `app_uninstalled`, `app_approved`, `app_unapproved`,
  `user_token_granted` or `user_token_revoked`; an unknown `kind` is `400`. The
  newest 1000 entries per workspace are kept, and none older than 90 days.

## 10. Realtime

### 10.1 Connection

```http
GET {events_url}/v1/workspaces/{workspace_id}/events?after={seq}&epoch={epoch}
Authorization: Bearer ...
Upgrade: websocket
```

A client that cannot set headers (a browser) omits `Authorization` and sends
the token as its first frame, when the server lists the capability
`events_auth_frame`:

```json
{ "type": "auth", "token": "..." }
```

The frame MUST arrive within 10 seconds, be text, at most 4096 bytes, and the
token the same access token as the header would carry. Until then the server
sends nothing. A missing, late or malformed frame closes the socket with
`1008`; an expired token with `4001`; a revoked or otherwise unacceptable one,
or a user outside the workspace, with `4003`; a server that cannot check the
token right now (a storage failure) with `1013` (try again later), after which
the client reconnects with backoff. After a valid frame the socket
behaves exactly as one opened with the header. A token in the URL is never
read. A server MAY rate-limit handshakes without a header per client address.

One socket per workspace, one log per workspace. Text frames, one JSON
object each. The WebSocket
upgrade runs over HTTP/1.1. `permessage-deflate` SHOULD be offered.

### 10.2 The log

Every durable change a user could observe is recorded once per workspace
with a `seq`, a positive integer below 2^53 that only increases.

**Ordering rule.** A server MUST NOT deliver an event, or report a `seq` in
bootstrap or `hello`, while an event with a lower `seq` could still become
visible. Allocating `seq` inside a transaction is not enough, because a
later number can commit first. A server either serialises commits per
workspace (the reference server: a workspace write lock held from
allocation to commit) or delivers only up to the lowest in-flight `seq`.
The same lock gives `ts` its order (§6.3). The `seq` values one user
receives have gaps (events they may not see); the client only compares and
stores them.

Server frames:

```json
{ "type": "hello", "seq": 48213, "epoch": "e_01JD..." }
{ "seq": 48214, "type": "message_posted", "message": { ... } }
{ "type": "typing", "conversation": "c_01JD...", "user": "u_01JD...", "thread_root": null }
{ "type": "reset", "reason": "log_trimmed" }
```

- Frames with `seq` are durable events. The client stores the last `seq`
  it has **applied** and passes it as `after` on the next connect.
- Frames without `seq` are ephemeral (typing, presence) and are never
  replayed.
- After `hello` (whose `seq` is the current head) the server sends either
  `reset` (§10.3) or every durable event with `seq > after` that the user
  may see **as of now** (membership at replay time), then live events.
  Joining a conversation produces `conversation_updated` and the client
  loads history; replay never reveals more than bootstrap plus history
  would.
- Events about the user's own membership (`conversation_removed`, removal
  from the workspace) are always delivered to that user, whatever their
  membership is at replay time.
- Delivery is at-least-once. Applying an event twice MUST be harmless; every
  event carries the full new state of what it changes, not a delta.
- A replayed event carries the state **at delivery time**, not at the time
  it was recorded. Content that has since been deleted is never sent again;
  the client sees only the deletion.

### 10.3 Reset

If the client's `epoch` is not the server's (the server was restored from a
backup or the organisation was re-imported, so `seq` and `ts` values the
client holds may no longer mean the same thing), if `after` is older than the retained log (`limits.event_log` events, or a
time window the operator sets), or the server cannot resume for any other
reason, it sends `reset` instead of events. The client then calls
`/bootstrap`, replaces conversation and member state, **discards its cached
messages for the workspace** (edits, deletes and retention removals it
missed cannot be recovered any other way), refills the visible windows from
history, and reconnects with the new `seq`. A client that has been offline
for a long time takes this path; it is correct, just slower.

The client's provider seam has no way to express this today (no resync
event, no cursor in its bootstrap type; spike findings 4 and 5). Version 1
of the provider depends on that change to the client's core.

### 10.4 Client frames

```json
{ "type": "presence_subscribe", "users": ["u_01JD...", "u_01JE..."] }
{ "type": "ping" }
{ "type": "active" }
```

`active` says the person is using this device (§9.60.3). It also keeps the
person from going idle (§9.1 Presence): the idle job of the person moves to
ten minutes after the written report. The server keeps one
last-active time per device and accepts at most one write per 30 seconds per
device; frames inside that span are ignored without a database write and
without an answer, so a client may send it on every input burst or about every
30 seconds while it has focus. It has no body and needs no capability; older
servers ignore it.

`presence_subscribe` replaces the set of users whose presence this socket
receives (at most 500; capability `presence_watch`; a longer list is ignored
and the set stays). The server answers with one `presence` frame per listed
workspace member and then sends changes only to subscribers. The server answers a
`ping` with `{ "type": "pong" }`. Everything else a client does goes over
HTTP, so that it gets a status and an error body.

### 10.5 Keepalive and closing

- Either side MAY send a WebSocket ping after `limits.keepalive_s` (default
  60) seconds without traffic and SHOULD NOT send one sooner. A side that
  sees no traffic for two and a half times that treats the socket as dead.
  Operators behind a proxy set its idle read timeout above the keepalive
  (many proxies default to exactly 60 s) or lower `keepalive_s`.
- The client reconnects with jittered exponential backoff from 1 s to 60 s.
- Close codes: `4001` token expired (refresh, reconnect), `4003` token
  revoked or membership removed (stop, show sign-in or remove the
  workspace), `4008` slow consumer (reconnect with `after`), `4010` server
  going away (re-read discovery, then reconnect; MAY carry a `retry_after`
  reason).
  `1008` is sent to a client that exceeded the per-socket frame limit (§6.7).
  The media socket of a call (§9.5.1) has its own codes, `4020` to `4023`.

### 10.6 Durable events

| `type` | Payload | Notes |
|---|---|---|
| `message_posted` | `message` | |
| `message_updated` | `message` | Edit, link preview, file change, pin flag: always the whole message |
| `message_deleted` | `conversation`, `ts` | Not sent for retention removals (§9.4.1) |
| `reaction_changed` | `conversation`, `ts`, `reaction` (the whole entry: `emoji`, `count`, `users`), `user`, `added` | State, not a delta: `count` 0 removes the entry. `user` and `added` say what happened, for the client's own `me` flag and for notifications |
| `thread_updated` | `conversation`, `root_ts`, `reply_count`, `latest_reply`, `reply_users` | |
| `read_marker` | `conversation`, `ts`, `unread`, `mentions` | The user's own marker, from any device |
| `mentions_changed` | `conversation`, `mentions`, `ts` | Sent only to the mentioned user when their mention count for a conversation changes; the client never works out group or broadcast mentions itself. Plain unread state needs no event: it follows from `message_posted` |
| `thread_inbox_changed` | - | Client refetches `/threads` when the view is open |
| `thread_read_marker` | `conversation`, `root_ts`, `ts` | |
| `conversation_updated` | `conversation` | Created, renamed, archived, joined; whole object |
| `conversation_removed` | `conversation` (id) | Left, removed from, or deleted. The provider maps it to the conversation with `is_member` false, or drops it |
| `workspace_updated` | `workspace` | Name or icon changed |
| `member_updated` | `member` | Profile, status, role, deactivation, and `in_call` going true or false (sent when a person joins a call and when they leave or the call ends) |
| `group_updated`, `group_removed` | `group` / id | |
| `prefs_changed` | `conversation`, `prefs` | Mute and notification level |
| `dnd_changed` | `user`, `dnd` | |
| `emoji_changed` | - | Client refetches `/emoji` |
| `user_groups_changed` | - | Client refetches `/user-groups` |
| `file_deleted` | `file` (id) | |
| `file_updated` | `file` (id) | A file's title changed (§9.2.1); the File itself is read with `GET /files/{f}` |
| `preferences_changed` | `preferences` | The user's synced preferences changed; to that user's sockets only (§9.1) |
| `pins_changed`, `bookmarks_changed` | `conversation` | Client refetches when the panel is open |
| `saved_changed`, `scheduled_changed`, `reminders_changed` | - | Same; sent to the owning user only |
| `reminder_due` | `reminder` | A reminder reached its time; to its user only (§9.4.1) |
| `saved_due` | `conversation`, `ts`, `due` | A saved item reached its due time; to its user only (§9.4.1) |
| `activity_added` | `item` | A new activity item, built for the viewer; to that user only (§9.60.1) |
| `activity_read` | `ids?`, `all?`, `unread` | Items were marked read; to that user only |
| `notification_settings_changed` | `settings` | Account notification settings changed; to that user only (§9.60.2) |
| `invite_request_added` | `id` | A member asked to invite; to admins (§9.60.4) |
| `invite_request_decided` | `id`, `state` | A request was approved or denied; to the requester and admins |
| `integration_request_added` | `id` | A member asked for an app; to admins (§9.13) |
| `integration_request_decided` | `id`, `state` | An app request was approved or denied; to the requester and admins |
| `call_started`, `call_updated` | `call` | The whole call (§9.5); to the conversation |
| `call_ended` | `conversation`, `call_id`, `ended` (a time) | |
| `draft_changed` | `conversation`, `thread_root`, `draft` (or `null`) | To the author only (§9.6) |
| `stars_changed` | `starred` | To the user only (§9.7) |
| `sections_changed` | `sections` | To the user only |
| `sidebar_prefs_changed` | `sidebar` | To the user only |
| `keywords_changed` | `keywords` | To the user only (§9.8) |
| `email_prefs_changed` | `email` | To the user only |
| `call_ring`, `call_ring_cancelled` | `conversation`, `call_id`, `from` | |
| `policies_changed` | `policies` | An admin changed a rule; the client updates what it offers |
| `capabilities_changed` | `capabilities` | Same, for capabilities |
| `commands_changed` | - | Client refetches `/commands` (§9.9.2) |
| `subscription_disabled` | `subscription`, `bot`, `reason` | To the bot's owner only (§9.9.3) |
| `document_updated` | `document` | The summary; to everyone who can read it (§9.10) |
| `document_removed` | `document` (id) | To those who lost access (§9.10) |
| `shortcuts_changed` | - | Client refetches `/shortcuts` (§9.12) |
| `workflow_changed` | `workflow` (id) | To the owner (§9.11) |
| `list_updated`, `list_removed` | `list` | Like the document events (§9.40.5) |
| `list_row_comment` | `list`, `row`, `action`, `comment`, `comment_count` | To everyone who can read the list (§9.40.5) |
| `templates_changed` | - | Client refetches `/templates` (§9.40.6) |

Ephemeral: `typing` (`conversation`, `user`, `thread_root`; expires after
5 s on the client), `presence` (`user`, `active`), `call_state` (`call`,
`conversation`, `user`, `muted`, `camera`, `screen`, `hand`; §9.5),
`ephemeral_message` (`conversation`, `thread_ts`, `bot`, `text`, `content`; to one user, §9.9.2),
`command_invoked` and `interaction` (to a bot, §9.9.2, §9.9.4),
`form_opened`, `form_errors`, `form_updated` and `form_closed` (to one user, §9.11, §9.12), `home_opened`
(to a bot, §9.12) and `document_presence` (`document`, `user`, `state`; §9.10).

## 11. Administration

A small admin surface is part of the core protocol so a self-hosted team can
be run from the client. All calls need scope `admin` and a sufficient role.

| Call | Notes |
|---|---|
| `GET`/`PATCH /settings` | Workspace name, icon, and the writable policies of §7.2 |
| `GET /admin/members?cursor=`, `PATCH /admin/members/{u}` | Role, deactivate, reactivate |
| `GET`/`POST /admin/invites`, `DELETE /admin/invites/{id}` | Invite links and email invites |
| `POST /admin/members/{u}/sign-out`, `POST /admin/members/{u}/force-password-reset` | Sign-in controls (below) |
| `GET /admin/members.csv` | The member list as CSV |
| `GET /admin/conversations` | Every channel of the workspace (§11, Channel list) |
| `POST /workspaces/{w}/exports`, `GET .../exports`, `GET .../exports/{id}`, `POST .../exports/{id}/link` | The workspace's public data as an archive (§11, Workspace export) |
| `GET /v1/admin/workspaces`, `POST /v1/admin/workspaces` | Organisation owners |

Paths are under `/v1/workspaces/{w}` unless they start with `/v1`. Every
change is one transaction that also appends its events.

**Roles and ownership.** `PATCH /admin/members/{u}` takes any of `{ role:
owner | admin | member | guest, guest_expires: time | null, deactivated }`
and returns the member. The rules are those of §7.1: `403` when the actor's
role does not allow the change (including any change to the primary owner),
`400` for an unknown role, `404` for a non-member. A role change sends
`member_updated` to the workspace and `policies_changed` (the person's own,
refreshed policies) to that person. `POST /admin/transfer-ownership` with `{
user_id }` (primary owner only; the target must be an active member who is
not a guest) makes the target an owner and the primary owner; the previous
primary owner stays an owner. `POST /leave` leaves the workspace (`204`); the
last owner and the primary owner get `409` until ownership is transferred.

**Members.** `GET /admin/members?role=&status=&query=&limit=&cursor=` lists
`{ items, next_cursor }` in join order (limit 50, at most 200), each `{ id,
handle, display_name, email, role, status, joined, guest_expires,
primary_owner }`; `status` is `active` or `deactivated`, `query` matches the
handle, display name or email. `DELETE /admin/members/{u}` removes someone
from the workspace (`204`): they leave its conversations and groups, their
sockets on it close with `4003`, the others get `member_updated` with
`deleted: true` and `conversation_updated` for each conversation they were
in. Removing yourself is `400` (use `/leave`); an admin cannot remove an
admin or an owner; only the primary owner removes an owner. Deactivation
(§9.1) is organisation-wide; removal is per workspace. A guest whose
`guest_expires` has passed is no longer a member from that moment (calls
answer `404`); the membership is removed, with its events, at the guest's own
next authenticated request (`401 token_revoked` when it was their last
workspace), or by the next administration call.

**Second factor reset and people in no workspace.**
`POST /admin/members/{u}/reset-second-factor` (`204`, scope `admin`, under the
account rule above) removes the member's authenticator, recovery codes and
passkeys and ends their sessions, devices and tokens in one write, mails them, and logs
`second_factor_reset`. Removing someone from their last workspace (by an admin, by leaving, or
because a guest expired) ends their sessions, devices, tokens and push
registrations in the same write and closes their sockets. The account stays
active, keeps its password and may sign in again (it then sees no workspace);
deactivate it to block sign-in.
Organisation owners act on accounts without naming a workspace:
`GET /v1/admin/accounts?in_no_workspace=true&limit=&cursor=` lists the people
in no workspace (`{items: [{id, handle, display_name, email, deactivated}],
next_cursor}`, at most 200 per page), and
`POST /v1/admin/accounts/{u}/sign-out`, `/deactivate`, `/reactivate` and
`/reset-second-factor` (`204`) act as the workspace routes do. They need scope
`admin` and an organisation owner (`403` otherwise), `404` for an unknown
account or a bot, `403` for deactivating oneself or the primary owner of a
workspace.

**Sign-in controls.** `POST /admin/members/{u}/sign-out` (`204`) ends every
browser sign-in, device session and personal access token of the member,
closes their sockets (`4003`) and leaves the account active: they sign in
again as usual. `POST /admin/members/{u}/force-password-reset` (`204`) marks
the account: at its next sign-in, once the password (and a second factor, if
any) is right, the person is taken to the password reset form instead of
getting a session, and the mark ends when a new password is set. Both need
scope `admin` and the role `owner` or `admin`, and an admin cannot act on a
member of a higher rank (`403`; an owner or an admin acts on peers, an admin
never on an owner), `404` for a non-member. What an action reaches decides who may do it
(`403` otherwise; the `admin` scope and the role `owner` or `admin` are always
needed):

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

"Outranks" is a strictly higher rank; equals never act on each other's
account (two owners, or two admins: an owner cannot change the address of,
reset or deactivate another owner). A workspace where the actor is not a member
never covers the target: if the target is in one, only an organisation owner
may change the account. The primary owner of any workspace is out of reach of
every account action except an organisation owner's, whichever workspace the
action is taken from. Being the primary owner of a workspace adds no power over
accounts. An organisation owner acts on anyone except another organisation
owner: an organisation owner's account is recovered with the command line only
(both route families answer `403`). Nobody removes an organisation owner
from their last workspace (`403`); roles inside a workspace stay editable.
Workspace-scoped actions never depend on
ranks elsewhere. Forcing a
reset also ends the member's sessions, devices and tokens and closes their
sockets, and a passkey sign-in leads to the reset form like a password one.
An account whose only way in is a passkey (no password) is not locked out: the
reset form lets the person choose a first password, which ends the mark, and
the passkey keeps working. Two organisation settings, written
by organisation owners with `PATCH /v1/admin/org`: `require_two_factor`
(default false) makes every member without a second factor (a confirmed
authenticator or a passkey) wait at an enrolment step: after sign-in their
token works only for `GET /v1/session`, `/v1/me/totp`, `/v1/me/passkeys`,
`/v1/me/reauth`, `/v1/me/password`, `/v1/me/sessions`, `/v1/devices` and the
organisation settings, and every other call is `403` with `detail.policy`
`require_two_factor`; bots are not held. Turning it on also closes the open
sockets of members without a second factor (`4003`). Turning it on is `409` unless the
owner doing it has a second factor already, nobody may turn off their last
factor while it is on (`409`), and an owner who is held can still turn the
setting off. `session_lifetime_hours` (`null`, or 1 to 2160; `400` otherwise)
sets how long a browser sign-in lasts and how long a device session's refresh
token lives, replacing the server's configured values for sign-ins and
refreshes made afterwards; `null` restores them. With it set, a device
session ends that long after the sign-in however often it refreshes.

**Member list as CSV.** `GET /admin/members.csv?role=&status=&query=` (scope
`admin`, an owner or admin) streams the member list a page at a time as
`text/csv` with the columns `id, handle, display_name, email, role, status,
joined, guest_expires, guest_kind` (CRLF line ends, cells with a comma, quote
or line break quoted). A cell that starts with `=`, `+`, `-`, `@`, a tab or a
carriage return is prefixed with `'` so a spreadsheet does not run it as a
formula. The `email` column is there because the caller is an admin.

**Channel list.** `GET /admin/conversations?query=&kind=&archived=&sort=&order=&cursor=&limit=`
(capability `admin_channels`; scope `admin`, role `owner` or `admin`, `403`
otherwise) lists every channel of the workspace, public, private and archived,
whether or not the caller is in it. Items are `{ id, name, kind (channel or
private), topic, archived, is_general, member_count, creator, created,
last_activity, is_member }`; `last_activity` is the time of the newest message
and absent for an empty channel. `query` is a case-insensitive substring of the
name or topic; `kind` is `all` (default), `public` or `private`; `archived` is
`include` (default), `exclude` or `only`; `sort` is `name` (default,
ascending), `members`, `created` or `activity` (the last three newest or
largest first), reversed by `order=asc|desc`; anything else is `400`. Paging
is as in the channel browser (§8.6), default 50, at most 200 (with
`sort=members` a page may repeat or skip a channel when counts change between
pages). Direct and group
conversations are never listed. Listing a private channel shows its name,
numbers and members, never its messages: an admin who is not a member still
gets `404` for its history, files and search. Through the existing routes and
with the admin scope, an admin who is not in a public or private channel may
rename it, archive and unarchive it, delete it, read its member list
(`GET .../members`), add people (`POST .../members`, for a private channel the
`invite` permission applies; only a member of a private channel adds anyone
to it, whatever their role: an administrator outside it gets `403`, because
they could otherwise read its history through a bot or a second account) and remove people (`DELETE .../members/{u}`, never
someone of higher rank and never from the general channel); each leaves the
usual system message in the channel.

**Export routes.** Exports are jobs. `POST /v1/admin/exports` (organisation
owners, scope `admin`) starts an export of the whole organisation or of one
`workspace`; `POST /v1/me/export` starts one of the caller's own data (a token needs
`history_read`, and `files_read` unless the body says `no_files`; its link call
the same; the route's `profile_write` alone is not enough);
`POST /workspaces/{w}/exports` starts the **workspace export** for an owner or
admin of that workspace (scope `admin`; `403` otherwise). Bodies take
`no_files` and `since` (microseconds or an RFC 3339 time); a workspace export
ignores any `workspace` in the body. All answer `202` with `{ id, state:
"queued", scope }`. `GET` on the collection (the caller's own, newest first,
50 at most) and on `.../{id}` give `{ id, scope, state (queued, running, done or
failed), created, finished, size, error }`, and `POST .../{id}/link` on a
finished export answers `{ url, expires_at, single_use }`: the URL (under
`/v1/exports/download/`) needs no sign-in, works once for ten minutes and
serves the tar archive of `docs/server/archive-format.md`. Only one export of
a person runs at a time (`409`). Daily limits per person and kind: 10 for the
organisation, 1 for the member's own data, 3 per workspace for workspace
exports (`429`, `detail.retry_after_s`). The workspace export holds the
workspace's **public data only**: its members and groups, public channels with
their messages, reactions, pins, bookmarks, files and attached documents and
lists, custom emoji and the workspace settings. It never holds private channels,
direct or group conversations, their files, or the organisation settings;
`manifest.scope.public_only` is `true`. It carries no member's synced
preferences or VIP list, only the custom fields the workspace defines, no
per-member conversation state (`conversation_members` records hold the
conversation, the user, `joined` and `role`, without read position, muting or
notification levels), no
conversation id of a private channel (a guest's bound conversation, a user
group's default channels, the source of a forwarded message) and no file or
document of a private conversation. The full export of private
conversations stays with the organisation owner.

**Overview.** `GET /admin/overview` returns `{ members, deactivated, guests,
conversations, archived_conversations, messages, pending_invites, storage }`
(counts only; `storage` is as `GET /storage`).

**Settings.** `GET /settings` (any member) and `PATCH /settings` (an
administrator, scope `admin`) work on one object; absent fields stay,
`null` clears the clearable ones, and a patch that fails changes nothing:

| Field | Meaning |
|---|---|
| `name`, `icon_file` (an uploaded file of the admin, or `null`), `description` | Sent as `workspace_updated` (`description` is only in settings); `icon_url` is read-only |
| `profile_fields` | Custom profile fields (§9.1) |
| `default_channels` | Public channels new members join (the general channel always is one) |
| `allowed_email_domains`, `open_signup` | Sign-up of the organisation: the domains that may sign up, and whether sign-up is open |
| `permissions` | Per policy, who may: `members`, `admins` or `owners` (a guest never may). Keys: `create_channel`, `create_private`, `invite` (to private channels), `invite_workspace`, `archive`, `manage_user_groups`, `add_emoji`, `create_webhooks`, `create_bots`, `create_workflows` (§9.11), `install_integrations` (§9.13), `use_broadcast`, `pin`, `set_conversation_retention` (§8.6). Defaults: `admins` for `invite_workspace`, `manage_user_groups`, `create_webhooks`, `create_bots`, `create_workflows` and `install_integrations`, `members` for the rest except `set_conversation_retention`, which is `admins` |
| `edit_own`, `delete_own` | May authors edit and delete their own messages (default true); an administrator may delete any |
| `edit_window_minutes` | `null` or 1 to 525600; the policy `edit_window_s` is this in seconds |
| `retention_days` | Default retention (`null` or 1 to 36500), the policy of the same name |
| `retention_public_days`, `retention_private_days`, `retention_direct_days`, `retention_files_days` | Retention by conversation type (public channels, private channels, direct and group conversations) and for files carried by messages (`null` or 1 to 36500; `null` falls back to `retention_days`). A conversation's own retention (§8.6) still wins: a file is deleted only when every message that carries it is older than its conversation's period (own `retention_days`, else `retention_files_days`), counted from when the message was posted, and the files of a pinned message are kept. An expired file is deleted and its message stays, showing the file as deleted |
| `message_seen_enabled` | Whether message activity (§9.60.6) is available (default true) |
| `app_name_override` | Whether bots and webhooks may give one message a name and an icon of its own (§9.9.8; default true) |
| `display_name_guidelines` | A flag clients show next to the display name field |
| `default_tz` | IANA time zone for people who set none |
| `join_leave_messages` | Whether joins and leaves post a system message (default true) |
| `show_phone` | Whether every member sees profile phone numbers (§9.1; default false) |
| `hide_member_email` | Whether member email addresses are shown only to the member and to admins (§9.1; default false) |
| `manage_channels` | Who may manage channels beyond admins: `managers` (default, conversation managers) or `admins` (§8.6) |
| `suggested_statuses` | Up to 20 `{ emoji, text, expires_in_minutes? }` (text 1 to 100 characters, expiry 1 to 525600) a client offers as one-click statuses; read by every member with `GET /settings`, written by admins |
| `push_payload` | `full`, `sender_and_conversation` (default) or `minimal` (§9.60.3) |
| `email_include_text` | Whether notification emails (§9.8) include message text (default false) |
| `calls_enabled` | Whether calls may be started and joined in the workspace (§9.5; default true); turning it off ends the running calls |
| `call_guest_links` | Who may create call guest links (§9.5.2): `off`, `admins` or `members` (default `members`) |
| `call_guest_screen` | Whether an admitted call guest may share a screen (§9.5.2; default true) |
| `call_webinars` | Who may start a webinar (§9.5.5): `off`, `admins`, `managers` or `members` (default `managers`) |
| `display_real_names` | Whether clients show members' full names instead of display names (default false); a flag for clients, the server does not rewrite names |
| `members_edit_names`, `members_edit_email` | Whether plain members and guests may change their display and real names, and their email address (default true; owners and admins are exempt; §9.60.7) |
| `file_content_search` | Whether the server reads the text of uploaded files for file search (§9.2.2, §9.3.2; default true). Turning it off deletes the text read so far |

Each `policies.can` key of §7.2 is the person's role compared with the level
of its permission (plus the fixed `post`, `upload`, `delete_any`,
`manage_workspace` and `edit_own`). For `create_webhooks`, `manage_user_groups` and
`set_conversation_retention` an administrator whose token has no `admin` scope
counts as a member, so the key says what the call will do. A change to a rule sends
`policies_changed` to every member, carrying that member's policies as the
connection's token sees them. Every route enforces its
policy: `403 forbidden` with `detail.policy` naming the key (`edit_own` and
`delete_own` for messages). A policy a server sets for other reasons is
unaffected.

**Several workspaces.** `GET /v1/admin/workspaces` lists `{ items: [{ id,
name, icon_url, members, created, deleted_at, purge_at }] }` (organisation
owners; the last two are `null` unless the workspace waits for its purge, see
below). `POST
/v1/admin/workspaces` with `{ name }` creates a workspace (`201`, `{ id,
name, icon_url, role: "owner" }`) whose first owner and primary owner is the
caller, with a general channel; organisation owners may always, other
non-guests only when the organisation setting `members_create_workspaces` is
on (`403`, `detail.policy` `create_workspace`). `POST /v1/invites/accept`
with `{ token }` (the token of an invite link) lets a signed-in person join
the invite's workspace with the invite's role (`200`, as above); `404` for
an unknown token, `410` for an expired, revoked or used-up one, `403` for an
invite made for another address, `409` when already a member. A person's
workspaces are in `GET /v1/session`.

**Deleting a workspace (`workspace_deletion`).** `DELETE
/v1/admin/workspaces/{w}` with `{ password?, code? }` (the proof of identity
of the other sensitive calls: the password, else a code of the authenticator
or a recent sign-in) deletes a workspace. Who: an organisation owner or the
workspace's primary owner (`403` for a member without that right, `404` for
someone who is not in it), scope `admin`. The organisation's last workspace is
`409`, a workspace already deleted `404`. The answer is `200` `{ id,
deleted_at, purge_at }` (`purge_at` is seven days later). At once: every
route of the workspace answers `404` (its members, bots, tokens, webhooks,
inbound mail addresses and links included), its sockets close with 4003, its
running calls end like any ended call (the `call_ended` event and the call
message, and every media session closes), it
is gone from `GET /v1/session` and from search and exports, jobs that belong
to it (scheduled posts, reminders, notifications, workflow runs, file text
extraction, lists and workflow waits) wait and go with it at the purge, and the
people whose last workspace it was lose their sessions and tokens as after a
removal (bots keep their tokens; the workspace refuses them). `GET
/v1/admin/workspaces` still lists it, with `deleted_at` and `purge_at`. `POST
/v1/admin/workspaces/{w}/restore` (the same right, no proof needed) brings it
back until `purge_at`: `200` with its list row, `404` when it is not deleted
or already purged, `410` once the period is over and the purge has not yet
run, `403` without the right (the primary owner is read from the members kept
aside, so the person who deleted it can restore it). Nobody joins a deleted
workspace: an invite to it, a link or an address one, is `410 gone` until the
restore, and adding a member is refused; a restore keeps a row that already
exists. Members come back with their roles; those who
lost their sessions sign in again. After `purge_at` a job removes every row
of the workspace and the blobs only it held (bytes that another workspace's
files also hold stay). The command line has `admin delete-workspace <id>` and
`admin restore-workspace <id>` (no proof needed; server stopped).

Anything beyond this is not in the core protocol. A server that offers more
administration does so through extensions (§13) or its own web pages.

## 12. Capabilities

A capability is a lowercase string. Presence means the calls and events that
name it work; absence means the client MUST hide the feature and MUST NOT
call it (`422 unsupported` if it does).

Core registry, version 1: `threads`, `thread_inbox`, `edit`, `delete`,
`typing`, `presence`, `presence_watch`, `open_direct`, `member_lookup`,
`user_groups`, `groups`, `search`, `files`, `custom_emoji`, `status`, `dnd`,
`notify_prefs`, `pins`, `bookmarks`, `saved`, `scheduled_send`, `reminders`,
`calls`, `calls_relay` (§9.5.1, only when the server's own media relay is on), `call_guests` (§9.5.2, with `calls_relay`), `call_e2ee` (§9.5.3, with `calls_relay`), `call_control` (§9.5.4, with `call_e2ee`), `admin`, `link_previews`, `drafts`, `stars`, `sections`, `forward`,
`permalinks`, `keywords`, `email_notifications`, `bots`, `commands`,
`event_subscriptions`, `interactive`, `auto_replies`, `documents`, `document_ops`, `clips`,
`snippets`, `public_links` (only while the workspace setting allows it),
`polls`, `lists`, `templates`, `bookmark_folders`, `analytics` (§9.40),
`activity`, `notification_settings`, `invite_requests` and `push` (§9.60;
`push` only when the operator configured a push sender), `email_posting`
(§9.61, only when the operator configured the mail hand-off), `channel_managers`,
`posting_rules` (§8.6), `read_all` (§8.5), `notify_anyway`, `dnd_vips`,
`profile_field_types` and `user_group_defaults` (§9.1), `file_content_search` (§9.2.2),
`reminders_for_others` (§9.4.1), `reaction_users` (§8.3), `people_filters`,
`user_preferences` and `name_pronunciation` (§9.1), `notify_prefs_split` and
`channel_browser_options` (§8.6), `file_titles` (§9.2.1), `admin_channels` (§11, Channel list), `interactive_elements`
(§9.9.4), `modal_views` (§9.12), `workflow_branches` and `workflow_actions` (§9.11),
`server_languages` (§6.4a), `access_logs` (§9.62), `app_user_tokens` (§9.13a),
`workspace_deletion` (§11, Several workspaces), `invite_resend` (§6, Invites)
`more_app_events` (§9.9.6), `app_message_blocks` (§9.9.8, §5.5.2) and
`app_view_actions` (§9.12), `list_notifications` (§9.40.5a, §9.60.1) and
`workflow_app_steps` (§9.11a) and `events_auth_frame` (§10.1).

New core capabilities are added to this document. A capability containing a
dot belongs to an extension (§13).

## 13. Extensions

An extension adds endpoints, events, policies, capabilities or error codes
without changing this document. It is how features developed outside the
reference server reach clients.

- **Name.** Reverse-DNS style, owned by whoever controls the domain, for
  example `com.example.wiki`. Names without a dot are
  reserved for the core. Each label is 1 to 63 lower-case letters, digits and
  `-`, with no `-` at its start or end; the whole name is at most 96
  characters.
- **Discovery.** Listed in `extensions` as `{ name, version, url }`. `url`
  is the base for the extension's HTTP endpoints and MAY be on another host.
  Conventionally it is `{api_url}/v1/ext/{name}`.
- **Events.** Types are prefixed with the name:
  `{"seq": 9, "type": "com.example.wiki/page_updated", ...}`. Unknown types are
  ignored (R5), so an extension can ship before any client knows it.
- **Policies, capabilities and extra fields** on core objects are prefixed
  the same way (`com.example.wiki/can_edit`, `dev.parla.e2ee`,
  a message field `dev.parla.e2ee/enc`). Core clients ignore them.
- **Errors** use `{name}/{code}`.
- **Authentication.** Extension endpoints on the API origin accept the same
  bearer token. An extension on another origin MUST use its own token,
  obtained from an endpoint on the API origin; the client never sends the
  chat token elsewhere.
- **What an extension MUST NOT do:** change the meaning of a core field,
  endpoint or event; require a core client to understand it in order to
  read or send ordinary messages; or make a core capability depend on it.
  A client that knows no extensions is always a complete chat client.

The reference server exposes matching seams (server spec §11): sign-in
back ends (invisible to the protocol, R2), policy providers (§7.2), event
observers, message hooks (which surface as ordinary errors and
`message_deleted`) and extension routers (this section).

## 14. Hosting notes

Things the protocol guarantees so both deployment styles work.

**Self-hosted**
- Works on a single origin with a path prefix, behind any reverse proxy
  that passes WebSocket upgrades. No wildcard DNS or certificate is needed.
- Works with a private certificate authority: the client uses the operating
  system's trust store.
- Works with no outbound internet access. Link previews and email invites
  are optional features that degrade, not requirements.
- http is accepted for loopback only, so local evaluation needs no
  certificate.
- Disk-backed file storage needs no second service: upload and download
  URLs point back at the API.

**Moving and load shedding**
- `api_url`, `events_url`, the OAuth endpoints, upload URLs, file redirects
  and call join URLs may each be on different hosts, so the operator can
  split identity, API, sockets and storage, or move the server to a new
  address by changing its discovery document. Clients re-read discovery on
  start, on a `421` response, on close code `4010`, and after repeated
  connection failures, with the reconnect backoff as the limit.
- `429` with `Retry-After`, `4008` and `4010` let the operator shed load or
  restart the process without the client treating it as an error.

## 15. Security considerations

- TLS 1.2 or newer everywhere except loopback. The client does not offer a
  "trust this certificate anyway" button.
- The bearer token is sent only to `api_url`'s and `events_url`'s origin,
  never in a URL and never across a redirect. The client refuses an
  `events_url` that is not `wss` (loopback may use `ws`), and a later discovery
  (after a `4010` close or a long outage) may move it only to the host and
  port of the server address or to the host and port the first discovery
  named. "Loopback" means the exact name `localhost` or an address that parses
  as an IP address in a loopback range (`127.0.0.0/8`, `::1`); a name that
  merely starts with `127.` is not loopback.
- Client note on token storage: the provider hands renewed tokens to an
  app-supplied sink. A sink failure is only logged: the tokens in memory stay
  in use, and the provider's `tokens_unsaved()` turns `true` (nothing else
  tells the app, and no core event carries it). The app MUST read
  `tokens_unsaved()` when it registers the provider and after a renewal, and
  ask the person to sign in again at the next start if tokens were not saved.
- OAuth: PKCE `S256`, `state` and the `iss` check are mandatory. Endpoints
  come from the issuer's own metadata, which defeats mix-up between servers
  that share the public `client_id`. The loopback listener binds `127.0.0.1`
  only, ignores anything but a `/callback` with the right `state`, and
  closes after it or after a timeout.
- Link previews make the server fetch URLs chosen by users. The fetcher
  MUST refuse private, loopback and link-local addresses (including after
  redirects and DNS resolution) unless the operator allows named hosts, and
  MUST cap size and time.
  Concretely: only `http` and `https`; ports 80 and 443 unless the operator
  allows more; no credentials in the URL; resolve the name itself and connect
  to the vetted address (no second resolution); refuse loopback, private,
  link-local, shared (100.64.0.0/10), multicast, unspecified, reserved,
  documentation and unique-local addresses, IPv6 forms that embed an IPv4
  address, and the server's own addresses; check again at every redirect (at
  most 3); send no cookies and no request body, with a user agent that names
  the product and "link preview"; cap the time for the whole fetch, the
  response size, and the content type (HTML for pages, PNG, JPEG, GIF or WebP
  for images).
- The server authorises every request and every delivered event; hiding a
  control in the client is never the enforcement.
- `404 not_found` instead of `403` where existence is private (private
  channel ids, other users' files).
- Content from the server is data: clients MUST NOT execute or load remote
  content from message fields other than image and file URLs under
  `api_url`, and link-preview images through the server's proxy
  (`card.image_url` is always a server URL).
- Rich text has no HTML anywhere.
- End-to-end encryption is not in version 1. It is reserved as the
  extension `dev.parla.e2ee`, which will carry its own fields (§13).

## 16. Conformance

The protocol is only useful to several implementations if they are held to
the same behaviour. The repository ships a black-box **conformance suite**
(`crates/server/conformance`, binary `parla-conformance`): given a discovery address
and two or three bearer tokens it exercises every core call and event in this
document (ordering, idempotency, resume and reset, authorisation of
replayed events, error codes, capability gating). Every check has a stable id
that names the section it covers (for example `P10.3-resume-after`) and a
level (MUST or SHOULD); the run exits non-zero when a MUST check fails. The
ids, the options and how to add a check are in
[`conformance.md`](conformance.md).

- The public server runs it in its own gates.
- Any other server, extended or written from scratch, can run the same
  suite unchanged, which is what keeps R1 and R4 true in practice.

## 17. Differences from the spike

The code on branch `spike/parla-server` predates this document:

| Spike | This document |
|---|---|
| `/v1/bootstrap`, `/v1/events` (one implicit workspace) | Paths under `/v1/workspaces/{id}` and `/v1/session` |
| `ts_ms` (milliseconds), message id `<conversation>:<ts_ms>` | `ts` in microseconds, addressed by `(conversation, ts)` |
| `PATCH`/`DELETE /v1/messages/{id}` | `.../conversations/{c}/messages/{ts}` |
| `text` only | `content` rich text plus `text` |
| Discovery with a flat `auth` list | `auth` with an issuer; `limits`; `extensions` |
| Static tokens only | OAuth with PKCE; static tokens behind `dev_tokens` |
| `Hello { last_seq }`, `Reset` | `hello { seq }`, `reset { reason }` |
| Bootstrap without read state, policies or `seq` name | As §7.2 |
| Error body `{ code, message }` | `{ "error": { code, message, detail } }` |

## 18. Open points

1. Whether `GET /bootstrap` should support a conditional form
   (`If-None-Match`) to make a cold start after a short offline period
   cheaper than `reset`. Proposed: not in version 1; the event log covers it.
2. One socket per workspace is simple but costs a connection per workspace
   on servers with many. A multiplexed socket could be a later capability.
3. Bots are created by people in the workspace or installed by consent
   (§9.13). Interactive controls are buttons, menus, pickers and choices
   (§9.9.4); modals are forms with views that can be updated and stacked
   three deep (§9.12). A view may carry display blocks and controls
   whose use is delivered as `view_action` (§9.12).
4. `mentions_changed` puts mention counting on the server. If the client
   later wants to count offline from its cache, messages need a resolved
   per-recipient mention flag, which costs shared fan-out.
5. Posting by email (§9.61) is a hand-off over HTTP from the operator's mail
   system; the server never speaks SMTP to the world. Replying from a chat
   message to the sender, and a per-person address for direct messages to
   oneself, are not part of it.
