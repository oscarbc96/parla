# Parla Server implementation plan

**Spec:** `docs/specs/2026-11-20-server-design.md` (S§) and
`docs/providers/native/protocol.md` (P§). Owner's goal (2026-11-20):
implement a complete server on branch `spike/parla-server`, test first,
iterate; where the spec is silent, do what Slack does; cover every Slack
feature except those that belong to an enterprise tier.

This file is the tracker. Each stage is one or more small agent tasks. A
stage is done when its tests were written first and seen failing, then pass,
and `mise run server:build`, `server:test`, `server:lint` are green. Tick
the box and add one line of evidence (test count) when done.

## Rules for every task

- Work in `server/` and `crates/providers/native/` only. Core client crates
  change only where a stage says so.
- Test first: black-box tests against a real server on `127.0.0.1:0`,
  speaking the protocol over HTTP and WebSocket. Write them, see them fail,
  then implement.
- The protocol document is the contract. If the code needs something the
  protocol lacks, add it to `protocol.md` in the same change (additive,
  generic) and say so in the report.
- Nothing about paid tiers, SSO, SCIM, audit products or hosted services
  in this repository. A generic seam in `parla_server_ext` is fine.
- No brand names of other products in code, names or fixtures. No em dashes.
  British "licence" and "organisation" in prose.
- No polling, no idle timers, no unbounded caches (S§12).
- Do not commit; the lead reviews, commits and pushes.

## Stages

### A. Foundation

- [x] **A1 Protocol types.** `parla_protocol` rewritten to P§3 to P§13:
  discovery, session, bootstrap, conversation, member, message, rich text,
  file, every request body, every event, error body and codes, capability
  and policy names. Serde round-trip tests with JSON literals from the
  document.
- [x] **A2 Server core on SQLite.** Module layout of S§5.1; config;
  `Storage` trait with a SQLite implementation and the schema of S§6
  (migrations, compatibility level, log epoch); one database per
  organisation through `OrgResolver`; development-token auth behind
  `TokenValidator`; discovery, session, bootstrap; conversations create,
  list, join, leave; messages post (idempotent), edit, delete, history with
  `before`/`after`/`around`; the write path of S§5.4; `events` with ids
  only; socket with `hello`, replay, `reset`, epoch, keepalive, close
  codes, slow-consumer cut-off; error body and codes.
- [x] **A3 Provider and end-to-end.** `native` provider on the new protocol
  (workspace paths, microsecond `ts`, rich text to `domain::rich`,
  capabilities and policies), end-to-end tests through the provider.

### B. Messaging features

- [x] **B1 Threads and reactions.** Replies, broadcast, followers, thread
  read state, thread inbox, `thread_updated`; reactions with full-entry
  events.
- [x] **B2 Read state and mentions.** Read markers, mark unread, counts,
  mention resolution from inlines (users, user groups, `here`, `channel`,
  `everyone`), `mentions_changed`, notification levels, mute.
- [x] **B3 Conversations.** Direct and group conversations, browse and join,
  invite and remove, archive and unarchive, rename, topic and purpose,
  conversation groups, per-user prefs (`is_open`, muted), system messages
  for joins, leaves and renames, posting permissions per channel.
- [x] **B4 People.** Directory and lookup, profiles and custom fields,
  status with expiry, presence with subscriptions, typing, do-not-disturb
  (snooze and schedule), user groups.

### C. Content

- [x] **C1 Files.** Three-step upload, disk blob store, hashing, type
  sniffing, image thumbnails, download with safe headers, deletion,
  `file_deleted`, limits, orphan cleanup.
- [x] **C2 Search.** FTS5 index in the write transaction; structured
  parameters of P§9.3; messages, files, conversations; membership filter.
- [x] **C3 Kept lists.** Pins, bookmarks, saved for later, custom emoji and
  aliases, with their events.
- [x] **C4 Jobs.** The scheduler of S§5.6 (lease, next-due sleep);
  scheduled messages, reminders with recurrence, event-log and
  idempotency trimming, retention purge, status expiry.
- [x] **C5 Link previews.** Fetcher with the address rules of P§15, cards
  attached through `message_updated`, image proxy.

### D. Identity and administration

- [x] **D1 OAuth issuer.** RFC 8414 metadata, authorise with PKCE and
  `iss`, token, refresh rotation with reuse detection, revocation, devices,
  immediate revocation closing sockets; opaque hashed tokens.
- [x] **D2 Sign-in methods and pages.** Argon2id passwords with throttling,
  one-time codes and recovery codes, passkeys, invites (links and email),
  first-owner setup; the embedded static pages.
- [x] **D3 Other credentials.** Personal access tokens with scopes,
  incoming webhooks, rate limiting.
- [x] **D4 Administration.** Roles and the policy object (`can`), workspace
  settings, member management, invites, several workspaces per
  organisation, the admin endpoints of P§11.
- [x] **D5 Command line and operations.** `init`, `serve`, `migrate`,
  `backup`, `restore`, `export`, `import`, `admin`, `doctor`; TOML config;
  metrics, health endpoints, structured logs with the redaction test.

### E. Hardening and scale

- [x] **E1 Encryption at rest.** SQLCipher, blob encryption, `KeyProvider`.
- [x] **E2 Extension seams.** Every trait of S§11 in `parla_server_ext` with
  the built-in implementation and a test that swaps each one.
- [x] **E3 Storage back ends (single node).** Owner's rule (2026-11-21):
  this repository is single node; the shared bus and running several
  nodes are not here, only the `Bus` seam. Object storage blob store:
  done. Postgres `Storage`: done; the store code is written once over a
  connection trait with a statement translator, `serve` accepts
  `storage.backend = postgres`, and the black-box suite passes on both
  back ends.
- [x] **E4 Conformance and budgets.** The conformance suite of P§16 as a
  binary; `server:perf` with the budgets of S§12; ordering property tests;
  fault tests.
- [x] **E5 Calls.** Call lifecycle, ring and decline, tokens for a
  configured media server, join page.
- [x] **E6 Import.** Archive export and import; import of a chat export
  archive supplied by an admin.

### F. Parity extras (not yet in the spec; spec and protocol first)

- [x] **F1 Drafts and sidebar.** Drafts synced across devices, starred
  conversations, per-user sidebar sections.
- [x] **F2 Sharing.** Forward a message to another conversation, internal
  permalink previews, keyword notifications, email notifications for
  missed mentions (when SMTP is configured).
- [x] **F3 Automation.** Bot users, slash commands, outgoing event
  subscriptions, interactive message controls, automatic replies.
- [x] **F4 Documents.** Channel documents (collaborative notes attached to
  a conversation) and standalone documents, read and basic edit.

### G. Owner decisions of 2026-11-27 (S§17)

- [x] **G1 Server without client dependencies.** Move `parla_protocol` out of
  `crates/providers/native/` to the top-level `protocol/` folder (both
  workspaces point to it); move the server tests that drive the `native`
  provider (dev-dependencies `native`, `domain`, `settings`) to the client
  side, starting a server from a built binary; `server/` then depends on
  nothing under `crates/`. A repo test fails if a path under `server/`
  names `crates/`.
- [x] **G2 SQLite-only gaps.** `channel_json` import on Postgres (already
  done; see the 2026-11-27 G2 entry); `backup` and `restore` stay
  documented as the database's own tools on Postgres (decision, same entry).
- [ ] **G3 End-to-end call media (stage C-E, S§8.6.8).** Design document
  first (frame encryption, group key agreement, rotation on join and leave,
  key distribution through the server, guests); then the desktop client and
  the guest page (patch or fork of the upstream browser library). Calls are
  not released before G3.
- [x] **G4 Shared conversations seam (S§8.11).** Only the seam (a
  conversation resolved to another storage handle) in this repository; the
  feature is built outside it.
- [x] **G5 Licence.** `server/LICENSE` is the Elastic License 2.0; the
  server crates declare `Elastic-2.0`; `CLA.md` covers server contributions
  under ELv2. Legal read of the licence and the CLA before any public
  release.

## Feature parity checklist

What a team gets on Slack without an enterprise tier, and where it lands.

| Feature | Stage |
|---|---|
| Public and private channels, direct and group messages | A2, B3 |
| Rich text, mentions, emoji, code blocks, quotes, lists | A1, A3, B2 |
| Edit, delete, message history, jump to message | A2 |
| Threads, also-send-to-channel, threads view | B1 |
| Reactions, custom emoji | B1, C3 |
| Unread state synced across devices, mark unread, mention badges | B2 |
| Notification levels, mute, do not disturb, keywords | B2, B4, F2 |
| Presence, typing, custom status | B4 |
| Profiles, directory, user groups | B4 |
| Files, images, previews, downloads | C1 |
| Search with filters | C2 |
| Pins, bookmarks, saved for later | C3 |
| Scheduled messages, reminders | C4 |
| Link previews | C5 |
| Channel management, archive, topics, sections | B3, F1 |
| Invitations, roles, guests, workspace settings | D2, D4 |
| Sign-in with password, second factor, passkeys | D1, D2 |
| Tokens, incoming webhooks | D3 |
| Calls with a media server | E5 |
| Import and export | E6 |
| Drafts sync, starred conversations | F1 |
| Share and forward messages | F2 |
| Bots, slash commands, interactive messages | F3 |
| Channel documents | F4 |
| Workspace-wide retention | C4 |

Out of scope here by the owner's rule (enterprise tier): single sign-on,
provisioning, audit products, legal hold, data-loss rules, custom roles,
organisation-wide discovery, customer-managed keys.

## Log

(One line per finished task: date, stage, tests, notes.)

- 2026-11-20 A1: `parla_protocol` on protocol v1, round-trip tests (commit 087b7a1).
- 2026-11-20 A2: SQLite storage, write path, event log, HTTP and sockets;
  24 store, 18 API and 15 realtime tests (0fb835f, 51fd056).
- 2026-11-20 A3: `native` provider on v1, 14 end-to-end tests; ten
  `ChatProvider` gaps noted for a later core change (7ed232c).
- 2026-11-20 B1: threads 12, reactions 9 tests (7ed232c).
- 2026-11-20 B2: read state 7, mentions 12 tests; 111 server tests in all.
  Tests were mostly written alongside the code, not seen failing first.
- 2026-11-20 B3, B4: conversations 20, people 12, presence 7, do not
  disturb 6 tests. Open: avatar URL, guest directory scope, archived
  conversations still allow edit and reactions, search index cleanup on
  conversation delete.
- 2026-11-20 C1, C2: files 16, search 8 tests; 185 server tests in all.
  Written after the code. Open: `has=pin` and `is=saved` untested until C3,
  orphan cleanup unscheduled until C4.
- 2026-11-21 C3, C4: pins, bookmarks, saved, emoji, scheduled messages,
  reminders, scheduler, retention; 38 tests. Status expiry keeps its own
  timer.
- 2026-11-21 C5, D5: guarded preview fetcher and image proxy, command
  line, TOML config, health, metrics, logs; 59 tests. `export` and
  `import` are stubs until E6; permalink routes wait for F2.
- 2026-11-21 D1, D2: issuer, sessions, passwords, one-time codes,
  invites, setup, pages; 78 tests. Passkeys left out: the WebAuthn crate
  fails the advisory check (RUSTSEC-2023-0071 through `rsa`). One-time
  code secrets unencrypted until E1. Real SMTP not written.
- 2026-11-21 D3, D4: access tokens, webhooks, rate limits, roles,
  policies, settings, members, several workspaces; 65 tests; 425 server
  tests in all. Config keys of D3 are not yet in the CLI key registry.
  Most tests in these stages were written after the code.
- 2026-11-21 E1, E2: blob and field encryption, key provider, pepper,
  `rotate-key`; every seam of S§11 with a builder and an example; 31
  tests. Database encryption left out (the SQLCipher source crate fails
  the licence check); migrations now tracked per version.
- 2026-11-21 E5, F1, F2: calls signalling, drafts, stars, sections,
  forwarding, permalinks, keywords, email notifications; about 32 tests.
  Open: media keys not in the CLI key registry, `in_call` flag,
  `draft_changed` echo to the originating socket.
- 2026-11-21 Independent security review: 25 findings, all fixed with
  tests in `security_fixes.rs` except the per-address cap on anonymous
  browser sessions; hub lock across reads left as is. 526 server tests.
- 2026-11-21 F3, F4: bots, commands, event subscriptions, interactive
  messages, automatic replies, documents with revisions; 68 tests, seen
  failing first. Open: document comments; bots can see public channel
  names they have not joined; no typed protocol structs for these events.
- 2026-11-21 E6 and leftovers: archive export and import, channel-json
  import, SMTP mailer, passkeys (in-tree verifier, ES256), per-address
  session cap, hooks on scheduled, webhook and forwarded posts. Open:
  settings and mentions not rebuilt on import, export-ready mail.
- 2026-11-21 E4: conformance crate with 213 checks (199 MUST), property
  and fault tests, statement-count tests; 661 server tests in all. One
  defect found and fixed (image block naming a file not uploaded).
  Budgets measured only on a loaded machine: fan-out p99 and per-socket
  memory need a quiet rerun; replies, forwards and permalink cards still
  cost a few statements per message in history.
- 2026-11-21 E3 (partial): S3-compatible blob store with 26 tests against
  an in-process fake; Postgres storage core with 8 tests run against a
  real throwaway instance. Cluster bus and several-node work removed from
  this repository by the owner's rule.
- 2026-11-21 Second security review: 19 findings, fixed with tests in
  `security_fixes2.rs`; partial: channel documents readable by non-members
  of a public channel, passkey re-authentication by password only.
- 2026-11-21 Leftovers: history batching, bots hidden from channels they
  are not in, document comments, import of settings and mentions, typed
  protocol structs, provider wired for reactions, uploads, search, pins,
  status and presence. 742 server tests in all.
- Open: finish the Postgres port or drop it (owner to decide whether the
  community server is SQLite only); budgets on a quiet machine; provider
  methods with no slot in the client trait; status expiry timer separate.
- 2026-11-21 Builder parts (subset of routers and loops); provider wired
  for scheduling, reminders, saved items, bookmarks, do not disturb,
  notification prefs, thread inbox, profile, presence, emoji, permalinks;
  33 end-to-end scenarios.
- 2026-11-21 Independent parity audit against the non-enterprise feature
  set, then three gap rounds: activity view, account notification
  settings, push through an operator relay, email-code sign-in, invite
  requests, saved-item due, conversation retention, search modifiers,
  admin profile edits; clips, snippets, public file links, polls, lists,
  templates, call notes, bookmark folders, analytics rollups; workflows,
  bot modals, home views, shortcuts, installable integrations with
  consent. 840 server tests in all.
- Still open after the audit: shared conversations with other
  organisations, posting by email, sign-in through an upstream identity
  provider (left to an extension), live co-editing merges, list row
  comments, typed protocol structs for the newest events, budgets on a
  quiet machine.
- 2026-11-21 E3 done: Postgres port finished. Suite 873 passed, 1
  skipped on SQLite and on Postgres; 29 tests return early on Postgres
  because they read, lock or break the SQLite file or drive the CLI on
  it. Postgres write lock is one advisory lock per organisation
  database. Left: `channel_json` import has no Postgres path; backup and
  restore on Postgres point to the database's own tools; no highlight
  inside an accent-folded search match.
- 2026-11-21 third security review: 29 findings, 27 fixed with tests in
  `tests/security_fixes3.rs` (nine seen failing first, the rest landed
  with their fix), migrations 0018 and 0019. Partly done: workflow chain
  depth through `member_joined` is not carried, bounded by a cap of 600
  runs per workspace per hour. Disputed with a regression test: variables
  cannot produce mentions, since plain text is never parsed. Untested
  parts: manual run budget, event id cap, removal of push devices on
  leaving a workspace, cross-workspace rank check on address change.
- 2026-11-22 seams and scheduler, relayed from the owner through the
  private-repo session: `PresenceSource` seam with the in-process
  default; `BusMessage::Wake` with one catch-up path that reads rows
  from storage; passkey challenges, the setup token and the sign-in
  throttle in `Storage` (migration 0020); job classes (urgent, delivery,
  heavy, housekeeping) each with its own loop; lease renewal every 20 s;
  export archives through `BlobStore`; `JobSchedule` seam for wake and
  next due. 886 tests on SQLite and on Postgres. Tests seen failing
  first: the slow heavy job and the lease renewal; the rest were written
  after the code. Left: the cross-server passkey test checks challenge
  issue and take, not a full assertion over HTTP; observers see only
  `Durable` bus messages; the export tar is still built on local disk
  before it streams into the blob store.
- 2026-11-22 four gaps closed: comments on list rows (migration 0021,
  `tests/list_comments.rs`, event `list_row_comment`, `comment_count` on
  rows); workflow chain depth carried through `member_joined` made by an
  `add_to_conversation` step (`wf_depth` in the event payload; test in
  `tests/workflows.rs`); tests for the manual run budget, the workspace run
  cap, the activity id cap, push devices of people who leave and the admin
  token scope on polls and list shares (`tests/security_fixes4.rs`); typed
  events and list structs in `parla_protocol`. Bugs found by the tests and
  fixed: push devices were kept when their owner left or was removed from a
  workspace; `templates_changed` was never delivered. Seen failing first:
  list comments, join chain depth, push devices; the other new tests landed
  with existing code. The manual budget of 300 and the hourly caps count run
  rows, and a workflow keeps only its last 100 finished runs, so the budget
  of 300 is reachable only with unfinished runs; the tests seed rows.
- Built-in call relay: designed in S§8.6 (rewritten 2026-11-23: in-process relay on the videocall-rs wire format, media tickets, guest links, limits, stages C-1 to C-5); not started on that date. Stages C-1 and C-2 were built on 2026-11-25 (see that entry).
- 2026-11-22 fourth review (scheduler, bus catch-up, stored sign-in
  state, statement translator): 15 findings, all addressed; tests in
  `tests/review_fixes4.rs`, written with the fixes and not seen failing
  first. Each job claim now has its own token; next-due errors retry
  with a backoff; the throttle answers 503 when it cannot write; export
  archives have their own blob prefix and complete a multipart upload
  at the final key; catch-up reads in pages. Partly: the import of
  organisation flags on Postgres is covered by a translator unit test
  only. Also fixed, test seen failing first: history trimming no longer
  drops runs of the last hour, which the hourly budgets count.
  920 tests on SQLite and on Postgres.
- 2026-11-22 concurrent document edits (P§9.10.1, S§8.10): block ids and
  per-block revisions, `POST /documents/{id}/ops` (insert, update, delete,
  move; word-level three-way merge with `similar`; `409` with the current
  block on overlap; batch id for retries), one `document_ops` event per
  batch, `block` in document presence. Migration 0022. Tests in
  `tests/document_merge.rs` and `tests/protocol_types.rs`.
- 2026-11-22 posting to a conversation by email (P§9.61, capability
  `email_posting`): forwarding addresses (hashed, shown once, one live per
  conversation and creator, revocable), `POST /v1/inbound/mail` relay
  hand-off (shared secret header, `X-Parla-Envelope-To`, 10 MiB cap),
  `mail-parser` for MIME, system message on behalf of the creator, files
  through the upload path, per-address rate limit, loop protection, Message-ID
  idempotency, workspace setting `email_posting`. Migration 23. Tests in
  `tests/email_posting.rs`. No audit log exists in the code base, so none was
  written for address create and revoke.
- 2026-11-22 conversations shared between organisations: design options
  written in S§8.11 with a recommendation; nothing built, waits for the
  owner's choice (S§17 question 6).
- 2026-11-22 review of concurrent document edits and posting by email: 12
  findings. Document merge is bounded (32 KiB and 4096 tokens a block, 250 ms a
  batch, over it `overlap`; kept revisions are read once per batch); a replaced
  body gives an old id only to a real edit of that block. Email: the body is
  cut by bytes and lines before it is rendered and rendering runs on the
  blocking pool; storage or internal failures answer `503` with `Retry-After`
  (policy drops stay `202`); hooks see the final rendered text; the envelope
  header is required (`400`) and the `To` and `Cc` headers are no longer read;
  only the sender's address is shown; files of a dropped mail are deleted; the
  notes are known before the body is fitted; address creation is rate limited,
  a revoked address is deleted with its Message-IDs, and the hourly job prunes
  old Message-IDs. Docs: one inbound domain and secret, the organisation comes
  from the URL the relay calls; the document size is a constant, and an `op_id`
  replay is recognised only within the kept history. Tests in
  `tests/document_merge.rs`, `tests/email_posting.rs` and unit tests; each seen
  failing first except the identical-blocks ordering test (the behaviour
  already held) and the unit tests of the changed signatures. Not done: the
  merge is not computed before the write lock, because the operations of a
  batch depend on each other inside the transaction; the caps and the budget
  bound the hold instead.
- 2026-11-22 apps and bots parity (migration 26). More subscription events
  (member joined and left, conversation created, renamed, archived and
  unarchived, file shared, pins, emoji, profile, user joined, app mentioned,
  home opened, app uninstalled, tokens revoked), each with a token scope and
  delivered only for what the bot could see; link domains with admin approval
  and `link_shared` plus `POST .../messages/{ts}/unfurl` (app cards replace
  the server-made one, bounded, removable); app-initiated ephemeral messages
  (`POST .../ephemeral`, scope `commands`, rate limited per app and person);
  `POST /calls/{id}/invite`. Protocol 9.5, 9.9.6 to 9.9.8. Tests in
  `tests/parity_apps.rs`. No new capability names: the routes belong to
  `bots`, `event_subscriptions` and `calls`. Left open: server-made previews
  for PDF pages and video posters; a user removed from the workspace raises no
  `member_left`; `link_shared` and `file_shared` fire for posts only, not for
  edits; link domains of an integration are approved by an admin through the
  same route, the consent page does not list them yet.
- 2026-11-22 admin parity (migration 25). Invites name up to 20 conversations
(the inviter must be allowed to add people to each) and a guest kind, `multi`
or `single`; a single-conversation guest is refused on every path that adds a
member to a conversation (the check sits in `insert_member`) until an admin
converts them. Sign-in controls: organisation settings `require_two_factor`
(members without a factor are held at enrolment: only the enrolment routes,
`/v1/session` and the organisation settings answer; the owner turning it on
needs a factor, nobody may drop their last one, a held owner can lift it) and
`session_lifetime_hours` (1 to 2160, browser sign-ins and refresh tokens),
admin sign-out of a member everywhere and forced password reset at next
sign-in (the reset form replaces the session), with the rank rule. Retention
by conversation type and for files (the job deletes expired files, messages
stay). A member deactivates their own account (password, a code when they have
a second factor, never with a personal access token, refused for the last
owner). App approval requests modelled on invite requests: approving installs
for the requester with the requested scopes or fewer, the requester finishes
on the consent page. Member list as streamed CSV, formula safe. Mentions and
comments in documents make activity items (`document_mention`,
`document_comment`) with a per-mention record so an unchanged mention is told
once. Message activity: seen counts derived from read markers, names up to 50
members, workspace setting to turn it off. Protocol 5.8, 9.1, 9.10, 9.13,
9.60.1, 9.60.6, 11. Tests in `tests/parity_admin.rs`. No new capability names:
routes belong to `admin`, `integrations`, `activity` and `documents`. Left
open: document notifications reach the activity feed and the live event but
not push or the email digest; a forced reset does not apply to passkey or
email-code-less flows beyond the password and email-code sign-ins; the
per-conversation `policies.retention_days` only shows a conversation's own
value, the type defaults are in the settings.
- 2026-11-22 channel and people parity (migration 24). Search covers public
  channels the caller has not joined (guests and apps stay in their
  memberships); hits carry `joined: false` for them, files and documents
  follow the same rule (documents of a public channel were already readable
  by the workspace). Conversation managers: per-membership role, the creator
  (and the creator of a converted group) is the first manager, `PATCH
  /conversations/{c}/members/{u}` appoints and dismisses, `manager_ids` on the
  conversation, workspace setting `manage_channels` (`managers` default or
  `admins`) decides whether managers act at all, topic and purpose stay open.
  An owner or admin makes a private channel public (system message, history
  visible, not a default channel). Posting rules `managers` and `list`
  (people and user groups, at most 100 together) and `thread_replies`; the
  per-viewer `policies.can.post` and a `posting` object carry them. User
  groups gain `description`, `default_conversation_ids` (joining the group
  joins them, not retroactive) and `disabled` (mentions are `400`). Custom
  profile fields gain `type` (`text`, `date`, `link`, `choice`, `person`),
  `hint`, `order` and `options`, values validated by type; fixed a bug where
  patching profile fields reset every other workspace setting. Settings
  `hide_member_email` and `suggested_statuses`. `POST /read-all`: one
  transaction, one `read_marker` per changed conversation and one
  `thread_inbox_changed` (summary for threads). Built-in commands `join`,
  `remove`, `msg`. Do-not-disturb: `vips` (at most 50; their direct messages
  and personal mentions push through, mute and the `none` level still win),
  `allow_notify_anyway` and `POST .../messages/{ts}/notify-anyway` (author of a
  direct message, once, only while the person is in do-not-disturb). New
  capability names `channel_managers`, `posting_rules`, `read_all`,
  `notify_anyway`, `dnd_vips`, `profile_field_types`, `user_group_defaults`;
  gating checks for the first, `read_all` and `notify_anyway`. Protocol 8.5,
  8.6, 9.1, 9.3.1, 11, 12. Tests in `tests/parity_channels.rs`. Left open:
  a non-member admin cannot remove a member (removal still needs membership,
  as before); the data export and import do not carry the new group fields, posting
  allow lists or manager roles other than the creator's (an imported
  conversation's creator is its manager); email digests do not consult
  do-not-disturb or the VIP list.

- 2026-11-22: sixth security review of the parity commit, 21 of 22 findings
  fixed (the app ephemeral limit was already per app and person). Migration 27:
  indexes for user group channels and document activity, `call_rings.rings`,
  `notify_anyway_windows`. Invites accepted by a signed-in person keep their
  guest kind and conversations and re-check the creator's rights at acceptance;
  user group private defaults and adding people to groups with private defaults
  or posting rights need the invite right or channel management; broadcast
  replies are channel posts; email addresses and webhooks follow the `managers`
  and `list` posting rules; a passkey sign-in honours a forced reset, which
  also ends the member's sessions; sign-out and forced reset respect
  organisation ownership and rank in shared workspaces; file retention uses the
  conversation's period, every carrier and spares pinned messages; turning on
  the second factor requirement closes sockets of members without one;
  notify anyway is once per sender per window and for recent messages only;
  the session lifetime no longer slides; rings are capped and refused after a
  decline; guests stop managing; the last manager stays and managers cannot act
  on higher ranks; disabled groups grant no posting; message activity of a
  webhook message is `400`; a removed and restored document mention does not
  notify again (records are kept; the earlier behaviour changed); an uninstalled
  app gets only the uninstall notice; user groups show only readable default
  channels. Tests in `tests/security_fixes6.rs`. Left open: notify anyway
  limits the message age to one hour, not to the exact start of the window.
- 2026-11-22 Loose ends closed (tests in `tests/loose_ends.rs`, and
  `tests/passkeys.rs` for the passkey case): the archive carries manager roles,
  posting rules with allow lists and the thread replies flag, user group
  description, disabled flag and default channels, VIP lists, guest kind and
  conversation, retention by type and for files, documents with block ids and
  revisions, lists with rows and row comments, and app link domains (new
  optional entity files, version 1 unchanged and old archives import; email
  posting addresses are not exported, they hold only a hash); the channel-json
  import runs through the shared storage layer on both back ends; document
  mentions and comments push and join the email digest under the message
  preferences; the digest rule is documented (do-not-disturb does not hold it,
  mutes, `none` and a mode of off do, VIPs count as direct) and the mode is
  rechecked when it is built; a workspace admin outside a channel removes its
  members (public and private, admin scope); `member_left` follows removal
  from the workspace and `file_shared` and `link_shared` follow edits that add
  a file or link; notify anyway compares with the real start of the
  do-not-disturb window (`dnd.snooze_started`, migration 0028); a forced reset
  of a passkey-only account was checked and works (set a first password).
- 2026-11-22 Search inside files and previews for files the server cannot
  render (capability `file_content_search`, migration 0029, tests in
  `tests/file_content.rs`): a `file_text` job in the heavy class reads text,
  Markdown, CSV, JSON, HTML, PDF (`lopdf`) and the zipped XML office formats
  (`zip`, deflate only; Office Open XML and OpenDocument) in pure Rust, one
  extraction at a time under a 20 second budget with a caught panic, hard caps
  on input (25 MiB), kept text (128 KiB, below the PostgreSQL tsvector limit),
  zip entries, inflated size and ratio, PDF pages, objects and streams; the
  text joins the file's search body, file hits carry a `snippet`, and the
  index follows deletion, retention and detaching; workspace setting
  `file_content_search` (default on) purges the text when off and
  housekeeping backfills in batches of 100 (also files from before and from an
  import); `File` gains `pages`, `excerpt` and `preview_image`;
  `PUT`/`GET /files/{id}/preview` store a client's re-encoded preview image,
  counted in the quota. The extracted text is plain in the database and not
  exported. Left open: legacy binary office files, `type=document` still
  matches no file kind, and UTF-16 files are found only through the octet
  stream fallback of the job.
- 2026-11-22 Seventh security review: 15 findings on the last two commits,
  fixed with tests in `apps/server/tests/security_fixes7.rs`. Any registered
  second factor (authenticator or passkey) asks for a second step after a
  password or an emailed code; with a session lifetime set, personal access
  tokens need an expiry within it and a fresh password (or code); document
  push and digest re-check access at delivery; one rule
  (`parity_admin::require_org_action`) for every organisation-wide admin
  action (sign-out, forced reset, deactivate and reactivate, role, profile and
  address edits of someone else, removal from a workspace); archive import
  keeps group default channels in their workspace, bounds retention, never
  makes a guest a manager or a single guest of a foreign conversation,
  imports link domains pending (`--approve-link-domains` keeps approvals) and
  only for apps, keeps documents and lists in their own workspace and inside
  the API limits and skips far-future timestamps (as does the channel-json
  import); disabled groups join nobody and re-enabling needs the right to hand
  out their posting rights; the admin role needs the admin token scope for
  group changes; an outside admin removing a member gets the same answer
  whether or not an owner is in the channel; a message remembers what it
  announced to apps (migration 0030). Left open: the PostgreSQL overflow of a
  stored retention period is covered by bounding the SQL (`MIN`) and the
  import, but no test can plant such a value over HTTP.
- 2026-11-22 Eighth review round (11 findings on last commit, tests in
`apps/server/tests/security_fixes8.rs` and `tests/file_content.rs`, migration
0031): text extraction runs in a short-lived child process of the server
binary (`extract/isolate.rs`, hidden `extract-child` subcommand; address
space, CPU, file size and descriptor limits set by the child with `rustix`,
kill at 20 s wall clock, bounded answer, any abnormal end is "not
indexable") behind an `Extractor` trait whose in-process twin serves library
users and the test harness; PDF object streams are pre-validated before
`lopdf` loads them (any stream with `/First`, escaped names decoded, member
cap, strictly increasing offsets, members times size bound); a `reading`
mark is committed before a file is read and a file whose reading never
finished is retried once then marked not indexable; text extraction has its
own job class `text` with one slot and no waiting inside it; a file has one
search document however many messages carry it (carriers joined at query
time); zip entry count read from the end record first; backfill SQL equals
`is_candidate`; switching content search off tells the carrying messages
(`message_updated`, bounded at 2000); removal from a workspace depends only on
ranks there and an admin may act on a plain member who is also a plain member
elsewhere, admins still cannot act on fellow admins, the primary owner acts on
any member below an organisation owner; a passkey-only or email-code-only
account mints a personal access token after a sign-in within ten minutes.
Finding 11 (future-dated archive message failing the import) did not
reproduce: such a message is already skipped and counted in the report.
Left open: macOS does not enforce the address-space limit (the kill is the
bound there); zip64 end records are read but have no test.
- 2026-11-22 Ninth review round (9 findings on the last commit, tests in
`apps/server/tests/security_fixes9.rs` and `tests/file_content.rs`, migration
0032): actions that change an ACCOUNT (address, forced reset, sign-out,
deactivation, account profile) need an organisation owner or an actor who
outranks the target in every workspace the target is in (a workspace the actor
is not in blocks it; the primary owner has no extra power), while a role, a
removal and guest settings depend only on ranks in that workspace (the rule is
a table in `protocol.md` and `docs/server/operations.md`); PDF pre-check now
tokenises dictionaries, refuses `/Encrypt`, any object stream filter but one
`/FlateDecode`, an object stream it cannot inflate, and shares one work and
object budget across streams, and looks at `stop` while scanning; the
extraction child gets name and type on stdin, 8 open files, limits lowered to
the hard limits, a new session, a Landlock sandbox on Linux (fails open with
one warning) and, on macOS, a resident-memory watch by the parent; stop
signals and a shutting-down server retry the file instead of marking it, and
a graceful drain clears the `reading` marks; a binary that cannot start itself
reads plain text only; beginning a reading checks the workspace switch; the
PostgreSQL search triggers lock the file row (0032); file search cursors carry
the file id. Left open: the Landlock code is compiled for Linux but could not
run on this machine; the residual risk of a child without a sandbox is
documented in `docs/server/operations.md`.
- 2026-11-22 The server honours its organisation resolver everywhere (tests in
`apps/server/tests/multi_org.rs`, no migration): sign-in and every credential
path resolve the organisation from the request and use that organisation's
storage, as the API handlers already did. `Auth` no longer holds a storage;
`Auth::in_org(&org)` gives the throttle, the passkey challenges and the setup
token of one organisation, password hashing and the pepper take the
organisation id (a sealer is made from the key provider per organisation, on
use), `Validator::per_org` checks tokens against the storage of the request's
organisation, and the public URL (mail links, `iss`, the passkey relying party
and origin, the secure-cookie rule, hook and download URLs) comes from
`OrgResolver::public_url`, falling back to `server.public_url`. Mail is queued
in the job table of the organisation that sent it (`Mailer::send_in`).
`OrgResolver` gained `resolve_id`, `org_ids` and `public_url`, each with a
default that serves the one organisation. Background work: the scheduler claims
and runs a job against the organisation `JobSchedule::next_due` names and
seeds the housekeeping jobs in each organisation served; the status timer,
job sources, readiness, metrics gauges and the shutdown clean-up visit every
organisation. Setup is opened for an organisation that has no owner at start
and, for one that appears later, by its setup page. The single-organisation
server is unchanged and no existing test needed a change. Left open: an
organisation that appears after start gets its housekeeping jobs when the
scheduler is next woken (any job notice) rather than at once; the push relay
fetcher and sealed-field settings of a custom storage stay with the process and
the resolver's own setup.

- 2026-11-22 Tenth review round (tests in `apps/server/tests/security_fixes10.rs`
  and `multi_org.rs`). One account rule: nobody but an organisation owner acts
  on the primary owner of any workspace, equals never act on each other's
  account, a second factor can be reset by an admin, someone removed from their
  last workspace loses sessions and tokens, and organisation owners have routes
  that name no workspace (`/v1/admin/accounts`). Several organisations served by
  one process: job scheduling keeps a bounded next-due per organisation and
  class, rotates over ready organisations and skips a failing one; readiness
  follows the default organisation; mail counters, rate-limit buckets and
  hashing places are per organisation; the configured setup token only claims
  the default organisation; tokens and phantom users are refused per
  organisation; the resolver is checked at start; cookie path and own hosts
  follow each organisation's public URL. Reader child: the process group dies
  with the child, macOS watches the physical footprint, residual risks and a
  hardened unit are in `operations.md`. Left open: readiness cannot fail on a
  broken table because the schema level is read once at open.

- 2026-11-22 Eleventh review round (tests in `apps/server/tests/security_fixes11.rs`,
  `multi_org.rs`, `security_fixes10.rs`, `e2e.rs`). Several organisations served
  by one process through the resolver seam: the "job armed" flag belongs to the
  write that set it, so the commit wakes the organisation that committed; the
  fallback next-due leaves out organisations that back off or are stale; the
  hashing share follows the live organisation count; a resolver whose public
  URLs share a host with nested paths is refused at start; the own-host list is
  cached until the organisation list changes. Account rule: nobody acts on an
  organisation owner's account, not even another organisation owner (command
  line only). Removal paths (admin removal, leaving, guest expiry) end access
  and close sockets in the same write; a second factor reset is one write.
  Reader child: macOS sums the footprint of the whole group, and the group is
  killed before the leader is reaped. Provider: the socket address of a
  discovery must be secure and on a known host; a token sink may fail without
  ending the session. Documented: an account removed from its last workspace
  keeps its password.
- Review 11 regression fixes: the "job armed" and "access ended" marks are
  thread-local, and a PostgreSQL write runs on a helper thread (the blocking
  client cannot run inside the runtime), so the marks are carried back to the
  calling thread when the helper ends; before, the wake was lost. The command
  line's deactivation is the recovery path and may act on an organisation owner
  (`set_deactivated_by_operator`). Test fix: `a_slow_heavy_job_does_not_delay_an_urgent_one`
  waits for the export to start before judging, since the two class workers
  start independently.
- Review 12 fixes: the command line is the operator path with no borrowed actor
  (`operator_reset_second_factor`, `operator_set_password`,
  `operator_set_deactivated`; the last active organisation owner stays), new
  `admin reset-second-factor`; password reset ends web sessions and tokens in
  one write. Nobody removes an organisation owner from their last workspace.
  The "job armed" and "access ended" marks moved from thread-locals into `Tx`
  and `Committed` (`job_armed`, `ended_access`; a rollback drops them;
  `after_commit` returns its own flag); `file_text_queue` and
  `file_text_backfill` return `Committed`. `end_all_access` deletes push
  registrations of tokens. An expired guest is refused where the request is
  authenticated. Reader child: a failing `waitid` no longer kills the group
  with a live leader (retry on interrupt, skip on other errors); the
  `setpgid` escape and the 1024 id buffer are documented as residual risk.
  Provider: loopback by `IpAddr`, events base compares host and port, the
  sink failure flag is documented. Open items: the app must read
  `tokens_unsaved` when the provider is registered (no core event added);
  the `AFTER_REAP` counter assertion was removed from the reader test.
- 2026-11-23 Second parity batch A (A1 to A10), migration 0033 (one combined
  file, both back ends): reminders for another member or a channel (`creator`,
  `user`, `conversation`, `?set=by_me`, 100 open ones for others, 429 bucket,
  channel reminder posts a system message); `GET .../reactions/{emoji}` pages
  the people who reacted; directory search matches title and custom field
  values (`users.fields_text`) and filters by `role` and `group`; per
  conversation `push_level` and `ignore_channel_mentions` (honoured by mention
  resolution, so counts, badges, activity and push follow); synced user
  preferences (`user_prefs`, `/v1/me/preferences`, 64 keys, 16 KiB,
  `preferences_changed`); `PATCH /files/{f}` title with `file_updated`; the
  channel browser takes `archived`, `sort`, `order`; workspace owners and
  admins export their workspace's public data (`POST /workspaces/{w}/exports`,
  `manifest.scope.public_only`; private and direct conversations and the
  organisation settings stay with the organisation owner's export); profile
  `pronunciation`; `GET /admin/conversations` and, with the admin scope,
  member list, add and remove for channels the admin is not in. Nine new
  capabilities, 9 conformance checks (228 checks, 217 MUST, 11 SHOULD; the
  reminders check now expects 403 only without `reminders_for_others`), tests in
  `parity2_a.rs`. Open items: ignoring channel mentions is not retroactive.
- 2026-11-23 Second parity batch B1 and B3, migration 0034 (`forms`: `view_id`,
  `stack_id`, `depth`, `view_hash`, indexed; both back ends). B1: ten control
  kinds in `actions` blocks (`multi_select`, `person_picker`,
  `conversation_picker`, `date_picker`, `time_picker`, `overflow`, `checkboxes`,
  `radio_buttons` added; unknown kinds are 400 naming the valid ones) with
  bounds (overflow 2 to 5 options, checkboxes and radio buttons 10, multi
  select 100, `max_selected` 100, 25 controls), `values` in clicks and
  interactions, submissions checked against the definition (a conversation is
  accepted only when the person can read it); six more modal field types
  (`time`, `conversation`, `multi_person`, `multi_conversation`,
  `radio_buttons`, `checkboxes`), `initial`, `max_selected`; modal views with a
  stable id and hash: `PUT /views/{view}` (409 on a stale hash),
  `POST /views/{view}/push`, answer modes `modal_update` and `modal_push`,
  a stack of at most 3, closing pops (`form_closed`, `form.cleared`), only the
  top view submits. Events `form_updated`, `form_closed`. B3: workflow steps
  `reply_in_thread`, `create_channel`, `set_topic`, `add_reaction`,
  `update_list_row` and `if` (arms of 1 to 10 steps, 3 levels, 50 steps in all;
  compiled into one flat program so the cursor survives restarts; results carry
  `path` and `branch`), trigger `channel_created` (public channels; chain depth
  carried by `wf_depth` on the creation and reaction events); every step runs
  with the owner's rights and records `forbidden` when refused. Capabilities
  `interactive_elements`, `modal_views`, `workflow_branches`,
  `workflow_actions`; 4 conformance checks (232 checks, 221 MUST, 11 SHOULD);
  tests in `parity2_b1.rs` (11) and `parity2_b3.rs` (13). Open items: a bot has
  no way to put controls inside a modal view (only submit and close reach it);
  a submitted view keeps its slot in the stack until the bot answers or 10
  minutes pass; modal views and workflows are not part of export and import.
- 2026-11-23 Second parity batch B2, B4 and B5, migration 0035 (both back ends:
  `sign_in_records`, `integration_log`, `app_grants`, `oauth_codes.method` and
  `.user_scopes`, `integration_clients.user_scopes` and `.approved`). B2: one
  catalog (`lang.rs`, English, Spanish, Catalan, 3 columns per key so a missing
  language cannot exist) for every page and mail; language from `Accept-Language`
  (512 bytes, 24 entries, q-values, region ignored), else the organisation
  `default_language` (new setting in `PATCH /v1/admin/org`, exported and
  imported), else English; mail follows the recipient's `language` (profile
  field over `users.locale`, kept at first web sign-in), `lang` attribute and
  `Content-Language` on every page, passkey script texts as data attributes;
  capability `server_languages`. B4: sign-in records written at the code
  exchange with the method carried from the web session through the code (200
  per member, 90 days by `hk_idempotency`), `GET /me/sign-ins`, `GET
  /workspaces/{w}/members/{u}/sign-ins` (self, organisation owner, or an admin
  who outranks in every workspace), integration log (12 kinds, 1000 per
  workspace) at `GET /workspaces/{w}/integration-log`; capability `access_logs`;
  neither is exported. B5: apps ask for `user_scope` (status_write, search_read,
  post_as_user, conversations_read) through the integration client flow;
  `parla_ut_` tokens stored hashed, an allow-list of calls (`auth/user_token.rs`)
  with the workspace bound in the principal, revoked by the member, an admin,
  deactivation, removal, app deletion or a reused code; `GET /me/app-grants`,
  `DELETE /me/app-grants/{id}`, `GET`/`DELETE /workspaces/{w}/app-grants`, the
  workspace setting `app_user_tokens` (members, approved, off), `PUT
  /integrations/clients/{id}/approval`, event `app_grant_revoked`; capability
  `app_user_tokens`. 4 conformance checks (236 checks, 225 MUST, 11 SHOULD);
  tests in `parity2_b2.rs` (12), `parity2_b4.rs` (6) and `parity2_b5.rs` (12).
  Open items: the digest and other mail built from the CLI use English; email
  language is not set from an invite page; sign-in records have no per-method
  filter; B4 and B5 tests were written after the code, not before.
- 2026-11-23 Review 13 fixes, migration 0036 (both back ends: per-field search
  values `user_field_values` for people search, `wf_channels` for the hourly
  workflow channel cap, a unique index on live view rows with the duplicates
  closed first, and on PostgreSQL the `fields_text` rebuilt from string values
  only). Tokens: every end-all-access path (password and second-factor reset,
  operator, sign-out everywhere) revokes user tokens through `revoke_tx`; a user
  token may not forward, attach files or use drafts; `app_user_tokens` and the
  app's approval are checked while a token is used; `GET /v1/session` lists
  only the granted workspace; re-consent and a reused code revoke with log and
  event; the code link is written inside the grant's transaction; an app
  revokes its own token at `/oauth/revoke`; `lang::text` returns the key for an
  unknown key; page text is substituted in one pass. Workspace-admin export
  drops preferences, VIPs, foreign and deleted fields, and ids of private
  conversations. An outside admin cannot add themselves to a private channel.
  People search matches only the searching workspace's defined fields.
  Reminders: dropped when the setter is gone, deleted with a channel, readable
  message required for the target, channels only. `modal_errors` only answers
  a submitted row. Workflows: at most 3 `create_channel` steps and 20 channels
  an hour per owner. Pickers apply the guest directory scope. Imported
  preferences are validated. Member-count sorts use one grouped count. Tests:
  `security_fixes13.rs` (11), 6 in `parity2_b5.rs`, assertions in
  `parity2_a.rs` (a8, a10), a migration unit test. Open items: the
  sort-by-members cursor can still drift when counts change (documented);
  `plain()` in `lang.rs` still substitutes in sequence (mail text only).
- 2026-11-23 Fourteenth review fixes, migration 0037 (both back ends):
  `user_field_values` is keyed by (workspace, user, field) with a `folded`
  search column filled in by the migration runner in Rust (SQLite and
  PostgreSQL fold alike; existing values go to the workspaces that define the
  field and have the person as a member). Making a private channel public
  needs the admin to be a member. Every revoke of a member's tokens also
  revokes their app grants (password change, sign out of other devices, email
  confirmation), with the real actor in the log (`operator` for the command
  line), and the writes go through `commit`, so `app_grant_revoked` reaches
  connected clients (the frame builder now delivers it to its member).
  Deleting a profile field purges its values. The workspace export drops
  per-member conversation state and checks the workspace on its channel
  lookups. A picker's shared-conversation test is per workspace. The export
  mail is queued in the write that marks the export done (new
  `Mailer::queue_payload`). Tests: `security_fixes14.rs` (11) and a migration
  unit test. Tests not seen failing first: the migration 37 unit test and the
  workspace conditions on the export's channel lookups (ids are unique, so no
  request tells them apart); the export mail race did not reproduce under
  20 stress runs, so its test uses a slow mailer to force the order and was
  seen failing that way. Open items: the guest directory scope in
  `people::profile`, `ops::directory_scope` and `frames::guest_may_see` still
  compares conversation membership without the workspace; migration 37 does
  not copy values of fields no workspace defines.
- 2026-11-23 Fifteenth review fixes, migration 0038 (both back ends). Only a
  member of a private channel adds anyone to it (an outside admin adds nobody,
  not even a bot; the other add paths already required membership: user
  group default channels, invites, workflow step, installs). `PATCH
  /v1/me/profile` takes `workspace`, required with `fields`, and writes the
  values for that workspace only (`parla_protocol::PatchProfile.workspace`;
  `person` values are checked against that workspace; a refused value saves
  nothing; the provider crate sends no profile patch, so it needed no change).
  The admin second-factor reset goes through `commit`, so `app_grant_revoked`
  reaches connected clients (the `sweep_guests` callers already commit).
  Confirming a new email also ends personal access tokens (the current device
  stays). Removing a member deletes their field values; an import prunes values
  of undefined fields (after the settings records for workspaces it creates).
  Migration 0038 copies the numbers and booleans 0037 dropped as text, clears
  `users.fields_json` and `fields_text`, and stops being read
  (`self_profile`); the runner folds `folded` for 37 and 38 (rows still
  empty). 0037 was also fixed in place because it failed outright on a
  `profile_fields` that is null or not a list (PostgreSQL), now treated as no
  definitions on both back ends. The guest directory scope, the profile check
  and `frames::guest_may_see` require the conversation to be in the workspace.
  Tests: `security_fixes15.rs` (9), a migration unit test, `parity2_a.rs` a10
  and the field patches of older tests now name the workspace. Tests not seen
  failing first: the migration 38 unit test (written with the migration), the
  import pruning test and `s15_a_value_refused_by_the_named_workspace_saves_nothing`
  (both passed on the unfixed code), the 0037 PostgreSQL null case (no test),
  and the `frames::guest_may_see` and directory-list workspace conditions
  (only the profile route was seen failing). Findings 3, 4, 5 (drop) and 7
  (profile) were seen failing by reverting their fix after the test passed.
- 2026-11-23 Sixteenth review fixes. `PATCH /v1/me/profile` detects a change
  from what the write changed: a request that changed only `fields` sends
  `member_updated` to the named workspace alone (`set_field_value` reports
  whether a value changed), the answer carries that workspace's values, and
  every profile reader takes values from one explicit workspace, never a merge
  (`self_profile` takes the workspace; `user_workspaces` is ordered by
  `joined`, then id). An account column change still reaches every workspace.
  Migrations 0037 and 0038 (PostgreSQL twins, edited in place, never
  released) no longer depend on evaluation order: the definitions list goes
  through `CASE WHEN jsonb_typeof(..) = 'array' THEN .. ELSE '[]'`. The Rust
  runner pass normalises the numbers 0038 copies (`1e3` and `1000.0` are
  `1000`, `1.50` is `1.5`) so both back ends store the same text.
  Migration 0038 discards, by design, object, array and null values of the old
  map and values of fields no workspace defines (documented under Upgrade in
  `docs/server/operations.md`). A `person` field takes only `pickable_person`
  (active, in the workspace, visible to the writer) and not a bot. Scopes of
  profile writes were checked and needed no change: read-only, files-only and
  bot tokens without `write` get 403 (`require_write` and the personal token
  scope table), and an app user token has no way to the route (allow-list).
  Tests: `security_fixes16.rs` (6), two migration cases run on both back ends.
  Tests not seen failing first: the PostgreSQL legacy-value test (needs
  PostgreSQL; seen only passing on the fixed code, so whether the old 0037
  form failed there is unverified), the guest part of
  `s16_a_person_field_holds_only_a_person_the_writer_may_pick` (added after the
  fix), and the two scope tests and `s16_a_change_outside_the_fields_is_told_in_every_workspace`
  (they passed on the unfixed code: they pin behaviour that was already right).

## 2026-11-23, third parity audit, batch C1

Review 17 (six low findings), G8 (resending an invite), G9 (four app
subscription events) and G7 (deleting a workspace with a grace period, restore
and purge). Migration 0039 on both back ends (`invites.resent`,
`workspaces.deleted_at/deleted_by`, `deleted_memberships`); migration 0038 was
edited in place (raw JSON text of numbers). Tests: `parity3_c1.rs` (22), and
one case of `security_fixes16.rs` changed (an unchanged person value is no
longer checked again). Wire types and capabilities `workspace_deletion`,
`invite_resend`, `more_app_events` in `parla_protocol`; three conformance checks.

Design: a deleted workspace has its memberships moved to `deleted_memberships`,
so every check that reads `memberships` refuses it; webhooks, inbound mail,
retention and export read `deleted_at`; the job runner holds the jobs of a
deleted workspace (an hour at a time); the `ws_purge` job (heavy class) removes
every row (`WORKSPACE_TABLES`, checked against the schema by a test) and queues
the blobs. Not done: the purge is one transaction (long for a huge workspace).

Tests not seen failing first: the paging test of the fold pass (a case with
1300 rows passes on the old code too), the avatar tie-break test (its first run
failed only on a wrong JSON key, then passed with the fix), the PostgreSQL
variant of the long-number migration test (no PostgreSQL in my first runs;
seen only passing), `c1_the_new_event_names_can_be_subscribed_to_and_others_are_refused`
(its unknown-name half passed before), and the purge, restore-after-expiry and
several-paths tests, which were written together with the implementation of
G7 rather than run against it first.

## 2026-11-23, third parity audit, batch C2
G1, mobile push waits for the desktop. Migration 0040 on both back ends
(`device_activity`: device, user, active). Setting
`mobile_after_idle_minutes` (0, 1, 2, 5, 10, 30; default 1) in the
notification settings; client frame `active` (at most one write per 30
seconds per device, a per socket check first and a conditional write behind
it); the push job now asks `push_gate` (send, skip, or hold until last
desktop activity plus the setting, remembering what it saw) instead of the
old "any socket live" rule, using `Fanout::live_devices`. A device with a push
registration is mobile; a live mobile socket that reported in the last 30
seconds gets no push. Tests: `parity3_c2.rs` (15), `push.rs` changed (its
live socket now reports `active`, since a bare socket no longer silences the
phone), protocol tests for the frame and the setting, one conformance
check `P9.60.3-mobile-idle-setting`. The provider crate does not send
`active`: it has no source of user input to hang it on (the app would call it
from its input handling), so that is left to the client. Not done: rows of
`device_activity` of deleted tokens other than revoked devices stay until
the user is purged (one row per device).
Tests not seen failing first: all of `parity3_c2.rs` were written with the
implementation in the same pass; afterwards the gate was forced to always
send and nine of the fifteen then failed (the six that did not are the
ones about the setting, the frame, and pushes that go at once, which
the old code also did), then the gate was restored. The protocol tests
were not seen failing first, nor was the conformance check.

## 2026-11-23, third parity audit, batch C3
G4, messages of apps (protocol 9.9.8, 5.5.2), and G3, interactive views (9.12).
Migration 0041 on both back ends (`messages.override_name`, `override_icon`).
Capabilities `app_message_blocks` and `app_view_actions`; workspace setting
`app_name_override` (default true; off is `403`, policy `app_name_override`).
G4: `thread_root` on webhook posts (the root's author follows the thread, the
followers' inbox events fire); `display_name` and `icon_emoji` on bot and
webhook posts, stored as columns beside the real author and sent as
`app_override { app: true, ... }`; the icon is a Unicode emoji or a custom
emoji of the workspace (no list of standard shortcodes exists, so a shortcode
that is not a custom emoji is `400`); `section` (text, up to 10 fields, one
accessory), `context` and images by address (`store/app_blocks.rs`, shared by
messages, views and the workflow `send_message` step, which gained `blocks`
of display blocks); a section accessory is clicked like any control. Images by
address are never fetched when a message or view is posted: `GET .../messages/{ts}/images/{n}` and
`GET /forms/{handle}/images/{n}` fetch on request through the preview fetcher
(same address rules, size and type limits, nothing stored), for people who can
read the message or own the view. G3: modal `blocks` (events carry them), the
`view_action` interaction (`POST /forms/{handle}/actions/{action}` with the
view hash, 409 when stale), and `options_query` selects answered through
`POST /forms/{handle}/options`, which calls the bot's first active
`interaction` subscription once with a 3 second limit and answers
`200` with an empty list and an `error` code on any failure.
Tests: `parity3_c3.rs` (25), protocol tests (one, with the realtime blocks
field), three conformance checks (`P9.9.8-app-message-blocks`,
`P5.5.2-webhook-thread-root`, `P9.12-view-action-routes`). Not done: a bot
cannot yet use `options_query` in a message (views only); the provider crate
does not render the new blocks or call the new routes.
Tests not seen failing first: `c3_a_select_with_a_query_may_not_also_be_a_message_control`
(the unknown field was already `400`), `c3_the_image_of_a_view_is_served_to_its_person_only`
and `c3_options_query_is_checked_in_a_view` (written after the code), the
protocol test and the conformance checks. `c3_a_custom_emoji_is_a_known_icon`
passed vacuously in the first run (the field was ignored) and was tightened to
check the echoed `app_override` afterwards, so its tightened form was not seen
failing.

## 2026-11-23, rate limiter keyed by organisation

The request middleware and the webhook, address and token buckets were already
keyed by organisation. Four other call sites were not and are now: the small
per-feature buckets of `http::commands::take` (about thirty call sites: lists,
documents, apps, flows, calls, previews, reminders, email addresses, public
file links by address), the per-webhook bucket in `RateLimiter::check`, and the
inbound-mail bucket. Each key is now `(organisation id, subject)`. A request
handled before an organisation is resolved keeps the old key (an empty
organisation id). The table, its `rate_limits.cap` and the eviction (idle
buckets first, then the least recently used eighth) are unchanged; the cap
counts the buckets of every organisation together, so one organisation can
crowd out another's oldest buckets but never refuses it. One organisation:
same limits, responses and headers.
Tests (`multi_org.rs`, both back ends; the limiter is memory only):
`an_address_limited_on_one_organisation_is_not_limited_on_the_other` (the
request middleware, a slow-refill read tier; it guards behaviour that was
already per organisation, so it passed on the unfixed code) and
`a_feature_limit_used_up_on_one_organisation_is_not_used_up_on_the_other`
(public file link lookups; seen failing first, B answered 429).
`public_file_lookups_are_limited_per_address` (`rate_limit.rs`) pins that a
single organisation still limits; it passed on the unfixed code, as intended.

## 2026-11-23, third parity audit, batch C4

G5 (notifications of lists) and G6 (apps in workflows), migration 0042 on both
back ends (`activity.list`, `activity.list_row`, `list_row_comments.content_json`,
`list_row_follows`, `workflow_app_steps`, `workflow_waits`; the last three are in
`WORKSPACE_TABLES`). Capabilities `list_notifications` and `workflow_app_steps`.

G5. Columns take `due` (one `date`) and `done` (one `checkbox`). Activity types
`list_assigned` (a person column newly set to someone else who can read the
list), `list_due`, `list_comment_mention` and `list_row_changed`; items hold
`list` and `row` and are visible only while the list is. A list's conversation
muted by the person drops the item; do-not-disturb never removes one, as for
other types. `list_due` is one job per row (`list_due:{row}`, armed on create
and edit, replaced when the date moves because the payload names the date,
dropped when the date is cleared, the row is done or deleted, or the list goes,
and when columns are replaced); it fires at 00:00 UTC of the date to the person
columns' people and the followers. Row comments take `content` whose `user`
inlines are the mentions (`mentions::scan`, as for messages; text names nobody).
`PUT` and `DELETE /lists/{id}/rows/{row}/follow` (own rate bucket, 500 rows per
member, `413` beyond), `following` in the rows page. Not done: push and e-mail
for list items (the activity item and its `activity_added` frame are); open item.

G6. `POST /workflow-steps` (bot or its manager), `GET`, `DELETE
/workflow-steps/{bot}/{name}`; step `app` with typed inputs checked at create,
edit, publish and run; the run saves `waiting` with one `workflow_waits` row and
one `wf_run` job (`{ run, wait }`) due at the timeout (15 minutes for an app,
7 days for buttons); `complete` and `fail` under `/workflow-runs/{run}/steps/{i}`;
the first click of a `send_message` button continues the run (in
`click`, before the bot interaction path); removing the bot fails waiting steps
(`app_removed`) and makes workflows using its steps `inactive` with reason
`app_removed`. Trigger `list_row_changed` is driven by an invisible
`list_row_changed` event emitted by every row write; a change made by a
workflow's run carries the workflow id and depth, so the same workflow is
skipped and others need `allow_automated`. "Installed in the workspace" means
registered in it: bots belong to one workspace and a step is keyed by workspace.

Tests: `apps/server/tests/parity3_c4.rs` (27, both back ends), protocol tests
`list_notification_and_workflow_app_types_round_trip` and
`workflow_app_steps_round_trip`, three conformance checks. Tests not seen
failing first: every G6 test (the whole G6 block was written before it was
first run, after the implementation) and, of G5, `c4_one_due_column_and_one_done_column_at_most`,
`c4_a_due_date_tells_assignees_and_followers_once_through_one_job`,
`c4_the_due_job_goes_when_the_row_is_done_deleted_or_undated` and
`c4_a_member_follows_at_most_500_rows` (the first run's output was cut off
before they were listed); the protocol and conformance additions were written
with the code. Two defects the tests found in the first implementation: a moved
due date left the old payload on the re-armed job (the job fired for the old
date and was dropped), and following shared the list write limit, so 500
follows were refused.

## 2026-11-23, third parity audit, batch C5

G2. Named scopes (protocol 5.3.1, capability `named_scopes`). `auth/scopes.rs`
holds the route table (`TABLE`: pattern, scope for reads, scope for writes;
`free`, `admin`, `public`, `-` for a method the route lacks) and the event to
scope map; the vocabulary, aliases and `expand` live in `parla_protocol::scopes`.
`extract.rs` checks the bot or personal token against it and names the missing
scope in the message and `detail.scope`. Aliases expand when a token, client,
install or OAuth `scope` is made (`pat::normalize`, `expand_str`); migration 0043
(both back ends, plain SQL, no Rust pass needed) expands stored rows of `pats`,
`integration_clients`, `integrations` and `integration_requests`. Findings:
before this change a `read` bot saw member emails (the profile hides them only
under the setting `hide_member_email`), so migrated `read` rows get
`users_email_read`; new `read` tokens do not. `write` was first made to
include file writes, a widening that the eighteenth review corrected (see the
entry below). Deleting a conversation stays `admin`. Narrowing: `PATCH /bots/{id}` `scopes` and `PATCH
/integrations/clients/{id}`; subscriptions re-check the bot's live tokens at
enqueue (`bot_may_hear`). Admin app list and consent page show
`scope.<name>` lines in en, es, ca. Installing one app in several workspaces
stays out of scope.

Tests: `apps/server/tests/parity3_c5.rs` (16, both back ends), the unit test
`migration_43_expands_legacy_scopes_and_leaves_expanded_rows`, scope tests in
`parla_protocol`, one conformance check. Existing tests changed: 14 (they
asserted stored old names, `write` not reaching files or ephemerals, or a
narrow `read` token not seeing file or link events); every other test with old
names passed unchanged. Tests not seen failing first: all of them. The route table, aliases, migration
and narrowing were written before the tests (the tests were then run and
fixed, and found four table mistakes: routes with a method they lack, an
upload route that authenticates by its own token, personal-credential writes
that were `admin`, and `write` tokens that must still manage bots).

## 2026-11-23, eighteenth review, parts A and C

Part C (corrections to named scopes). C1: an alias never widens. `write` no
longer holds `files_write` (it could not upload files) nor `usergroups_write`
(that was `admin`); `chat` is `write` plus `files_write`. Migration 0043 (both
back ends, edited in place, not yet committed) no longer strips `files` from a
row that holds `write` and `files`, and expands `write` without those two. The
route table gained `documents_write` (documents and snippets: they were
`write` routes, `files` only for `/files`), `emoji_write` and `profile_write`
(C2: emoji writes and `/v1/me/*`, `/v1/devices/{id}`, `/v1/invites/accept`
writes were `write` routes), so old `write` still reaches them. The tests that
had been changed to rely on the widening got their old expectations back (a
`["read","write"]` bot cannot upload; a `read` token cannot subscribe to
`file_shared` or `link_shared`, which need `files_write` and `chat_write`).

Alias audit, enforced by the unit test `aliases_allow_exactly_what_they_did`
(`auth/scopes.rs`): for every route of the table and every method, a token made
with `read`, `write`, `files` or `chat` is compared with the old classifier
(`git show 2e43e639:apps/server/src/auth/pat.rs`, `required_scope` and
`allows`, kept in the test as the oracle). The test first failed on many route
and alias pairs (a first run listed them), all fixed; it now passes for all four aliases. What the audit
found, by group (all corrected, none left):

| Routes | Old need | Wrong in the first table | Now |
|---|---|---|---|
| `/exports`, `/exports/{id}/link`, `/members/{u}/sign-ins`, `/leave` | read or write | `admin` (narrowed) | `files_read`, `chat_write`, `users_read` |
| `conversations/{c}/read`, thread `follow` and `read` | write | `history_read` (a `read` token widened) | `chat_write` |
| `conversations/{c}/ephemeral` | commands | `chat_write` (a `write` token widened) | `commands` |
| `GET /scheduled`, `GET /reminders` | read | `chat_write`, `reminders_write` (a `read` token narrowed) | `history_read` |
| `GET /commands`, `/shortcuts`, `/workflow-steps`, `/bots/{id}/home` | read | the bot scope (narrowed) | `channels_read`, `users_read` |
| `commands/{name}`, `shortcuts/..` deletes | commands | n/a | `commands` |
| `/user-groups` writes | admin | `usergroups_write` (a `write` token widened) | unchanged scope, no longer in `write` |
| `/files` writes | files | `files_write` in `write` (widened) | not in `write` |
| `/snippets`, `/documents` writes | write | `files_write` (a `files` token widened, a `write` token narrowed) | `documents_write` |
| event types `file_shared`, `link_shared` | files, write | `files_read`, `history_read` (a `read` token widened) | `files_write`, `chat_write` |

Widenings found in the first C5 table: yes, all of the rows above marked
widened; after the fixes the audit finds none and no narrowing either.

C3. `subscriptions::failures_retry_with_backoff_under_the_same_delivery_id` got
two of three deliveries on PostgreSQL. Cause (read from the test and the
retry code; the retry is scheduled by `fail_job` at the clock of the write-back):
the test moved the manual clock after the first delivery had arrived at the
receiver but possibly before the failed run had been written back; the retry is due `backoff` after the clock
at that write, so a clock moved earlier made the second retry due 11 seconds
after a later time than the test assumed. A sleep of 300 ms was the test's
guess at "written back". Fixed in the test by waiting until the job is
rescheduled (`jobs_waiting_retry`, a read-only store query added for tests)
before each clock move; no retry or wait was lengthened.

Part A. A1: `ops::add_workspace_member_with` and both accept paths (`accept_invite`,
`accept_invite_as`) refuse a deleted workspace (`410`); restore inserts with
`ON CONFLICT DO NOTHING`. Inserts into `memberships`: `ops.rs` (the one used by
every invite, admin add, bot and operator path: guarded), `ws_delete.rs` restore
(copies back the deleted workspace's own rows: tolerant now),
`archive/import.rs` and `channel_json/mod.rs` (they create the workspace they
fill, in the same transaction: cannot target a deleted one), `migrate.rs` tests
(data). A2: `admin::primary_owner` reads `deleted_memberships` for a deleted
workspace. A3: a held push is judged again from the desktop's last activity
and the setting as they are at fire time, held again when the desktop was used,
and given up 24 hours after its first hold (`held_at` in the job payload). A4:
the purge asks `job_workspace` for every job instead of a payload substring,
and `job_workspace` knows `file_text`. A5: a member resends only their own
invite, and the invite keeps its original lifetime. A6: activity is recorded
for session devices only. A7: rows go on deactivation (`retire_bots_of`, which
every deactivation path calls) and in the sign-in housekeeping; migration 0044
(both back ends) removes rows of ids that are not devices. A8: while a push is
held (`HOLD_EPOCH`), the next `active` frame is written whatever the 30 second
window; the idle minutes are read again when the job fires. A9: a deletion is
refused unless another non-deleted workspace exists; an archived workspace
counts as existing (documented, behaviour unchanged). A10: both 0038 twins end
with `ON CONFLICT DO NOTHING`.

Tests: `apps/server/tests/security_fixes18.rs` (10), the audit unit test, the
changed migration unit tests. Tests not seen failing first: A2 (it failed on a
wrong status in the test itself, then passed with the fix), both A3 tests, both
A8 tests, A9 (no code change), the A10 repeated-key assertion, and the
migration 0043 expectations (rewritten with the code).

## 2026-11-23, eighteenth review, part B

Migration 0045 (both back ends): `list_rows.due_notified`. B1: `lists::due_plan`
and `due_sync` arm a due job only for a row that is not done and was not
announced for its date; a job already armed for the same date and time is left
alone (so a cell or column edit re-arms nothing); `fire_list_due` records the
date. B2: `button.value` comes from the stored button, the click's `value` is
ignored. B3: app `channel` outputs need the run owner's read right, `user`
outputs `pickable_person` (inputs and `send_message` already used the owner's
rights: checked, unchanged). B4: `finish_run` closes the waits of the run;
takeover, delete, bot removal and owner retirement close the waits of a
workflow's runs (`close_workflow_waits`). B5: `wf_post` takes a `WaitOnPost`
and writes the wait with the message; a click before the run sleeps is `409`.
B6: `check_override` refuses a name equal to an active member's display or real
name (the posting bot excepted) and `admin`, `owner`, `administrator`,
`system`, `parla`. B7: `Previews::fetch_for_proxy` keeps 32 images or 16 MB by
address for the preview cache lifetime. B8: 09:00 per person's zone, one job
at the earliest (documented; people added later hear at that time). B9: import
arms rows with a future date (`lists::due_on_import`). B10: `removed()` deletes
follows of whoever lost the list, `unfollow_list_row` needs no read, a follow at
the cap first drops follows of lists the person cannot read. B11: `hash`
required (the protocol type `OptionsQuery.hash` is a `String`). B12: depth
chains were already capped by `start_run` (`MAX_DEPTH`, a test now pins it);
waiting runs: 1000 per workspace (`MAX_WAITS_PER_WORKSPACE`); the per-workflow
100 is rejected: `MAX_ACTIVE_RUNS` (20, waiting runs included) is lower.

Flake: `c3_view_blocks_are_validated_and_limited` got 410 on a fresh response
handle because handles live 30 seconds of the server's wall clock and the
machine stalled; it now runs on the test clock.

Tests: `apps/server/tests/security_fixes18b.rs` (16). Tests not seen failing
first: `b12_list_row_workflows_that_feed_each_other_stop_at_the_depth_cap` (the
cap existed), `b1_a_job_already_armed_for_the_date_is_left_alone` (regression
guard), `b5` and the wait cap test of B12 (they call the new `wf_post`
signature, so they did not compile before), and B10's cap pruning (no test).
The c3 and c4 tests were changed for the required `hash` and the 09:00 time.

## 2026-11-23, nineteenth review (named scopes)

Migration 0046 (both back ends): `invites.lifetime`, `jobs.held_user` with the
index `jobs_held_user`. M1: `POST /v1/me/export` and the member link need
`history_read` and (unless `no_files`) `files_read` for a token
(`Authed::require_named`); sessions are unchanged, the `write` alias holds both
so no alias changes. M2: `GET /activity` and `GET /saved` are `history_read`
(drafts stay free). M3: `token_create` requires the minted scopes to be held by
the caller token (admin covers; sessions mint anything); creating a bot keeps
`chat_write`, what the old code needed. M4: `resend_invite` measures the
lifetime once (`invites.lifetime`, set at the first resend from
`expires - created`) and refuses an expired invite for everyone (`409`).
M5: `narrow_scopes_of` returns `Narrowed { revoked, narrowed }`; narrowed but
live tokens' sockets close with `4010` (revoked `4003`), for bots and clients;
a personal or bot token's socket is filtered by `socket_event_scope` live
(`wanted` in the fan-out) and on replay; a unit test lists every `Event` kind
and checks the `read` alias loses none; ephemerals are not filtered. L1: GET a
conversation is `channels_read` again. L2, L3: unit tests in `auth/scopes.rs`
read every `.route(..)` of the sources (the router cannot be listed): each
route and method has a non `-` cell on its own row, each cell and row has its
route, a `public` cell is a handler without `Authed`, and the alias audit runs
over the real routes, `free`, `public` and `HEAD` included (the `{prefix}`
well-known route, built from the operator's prefix, is skipped). L4: invite
requests drop `email` for a token without `users_email_read` (the filter,
not a refusal, as every other email surface does; the `read` alias holds no
email scope by design). L5: another member's sign-ins need `admin` for a token
(this narrows `read` and `write` tokens of owners, on purpose: the data is
addresses and devices; the alias cannot be widened to cover it). L6: the doc
event table says `files_write` and `chat_write`. L7: `hold_epoch(org)`
replaces the global counter; the waiting check reads `jobs.held_user`.

Tests: `apps/server/tests/security_fixes19.rs` (11) and 4 unit tests in
`auth/scopes.rs` (3 new, the audit rewritten). Not seen failing first for the
right reason: `m5_narrowing_closes_the_open_socket...` failed (no close frame)
but the two filter tests first failed only after the emoji request was fixed
(checked again by disabling `hears`).

## 2026-11-24, fourth parity audit, batch D1 (notifications)

Migration 0047 (both back ends): `activity.reminder`. N1: presence has an idle
flag. One `idle_away` job per person (`store/push.rs`, urgent class), queued
by the first socket (`ensure_idle_away`, before the socket registers) and moved
to now plus ten minutes by every `active` frame that `touch_device_active`
writes; `fire_idle_away` takes the latest `device_activity` of any session
device and either reports idle (`PresenceSource::idle_changed`, a default
method of the seam; `PresenceHub` keeps `idle` per person) or moves itself.
The next written `active` frame clears it. `@here` asks `LiveUsers::is_active`
(`FanoutLive` adds the presence source), so idle and manually away members are
left out; `@channel` and `@everyone` are unchanged. N2: `push::on_activity`
(reminder_due, saved `reminder`, list_assigned, list_due, list_comment_mention,
list_row_changed) and `push::on_ring` queue the usual `push` jobs (same gate,
`notifies_doc` preferences, privacy, idle hold); the plan re-checks the item is
unread and visible, or the person is still ringing; `cancel_ring` removes a
ring's jobs when the ring ends. N3: `activity::add_reminder` on a personal
(not channel) reminder firing, type `reminder_due`, `reminder: { id, text }`.
Not done: list items in the email digest (the gap's last clause). A person who
reconnects after the job already fired shows active until the next ten
minutes pass (the job is queued again at the socket).

Tests: `apps/server/tests/parity4_d1.rs` (18) and the conformance check
`P9.60.1-reminder-activity`.

## 2026-11-24, fourth parity audit, batch D2 (settings and account)

Migration 0048 (both back ends): `conversations.calls_allowed` and `broadcast`,
`invites.message` and `guest_expires`, `export_jobs.schedule` and the table
`export_schedules`. A1: workspace setting `calls_enabled` (also
`policies.can.calls`) and channel `calls_allowed`; `calls::require_calls` runs on
start and join by id and answers `403` with `detail.policy` `calls_enabled` or
`calls_allowed`; `calls::end_active` ends the covered calls when a switch turns
off. A2: setting `display_real_names`, a flag in `GET /settings` only. A3:
`NewInvite.message` and `guest_expires` (note at most 500 characters, plain
text; the mail template `invite_note`; approval of an invite request takes an
optional `message`); `finish_invite_join` sets `memberships.expires` and arms a
`guest_expire` job (`admin::arm_guest_expiry`, also armed or cancelled by the
admin edit), so the guest leaves at the date without a request. A4 was real
(only the admin edit wrote `pending_email`): `POST /v1/me/email` with
`require_reauth`, a new `email_change_self` mail, the existing confirm route and
its end of tokens and grants. A5: `conversations.broadcast`, checked in
`mentions::resolve` (`403` `detail.policy` `broadcast`; the workspace rule still
applies first); the channel's `policies` carry the setting and
`can.use_broadcast: false` for readers it excludes. A6: settings
`members_edit_names` and `members_edit_email`, checked for plain members in every
workspace of the person (`people::check_profile_lock`); a repeated value is not a
change. A7: `store/export_schedules.rs`, routes under
`/workspaces/{w}/export-schedules`, one job per schedule (`export_schedule`,
urgent class) that queues an ordinary workspace export of the creator under the
usual limits, re-arms itself with `next_occurrence` anchored on the creation
time, and prunes finished results beyond `keep` (archives removed after the
commit); the seven day sweep skips scheduled rows. `InviteRow` grew, so
`Resent::Sent` and the invite page's `InviteView::Open` are boxed.
Archives carry `calls_allowed` and `broadcast` of conversations.
Not done: the schedule has no `PATCH` (delete and create again), and the guest
end date is the existing membership removal (no deactivated state).

Tests: `apps/server/tests/parity4_d2.rs` (14) and four conformance checks in
`checks/parity4.rs`.

## 2026-11-24, fourth parity audit, batch D3 (documents and lists)

Migration 0049 (both back ends): `uuid` on `documents` and `lists` (backfilled,
unique), `documents.edit_mode` and `share_by`, `document_editors`,
`document_shares.everyone`, `list_rows.created_by`, `list_card_order` and
`list_imports`. L1 was real: `GET /d/{uuid}` and `/l/{uuid}` redirect like
`/m/`, `GET /v1/permalinks/{uuid}` resolves a message, then a document or a
list for a reader with access (`PermalinkTarget` grew `kind`, `document`,
`list`, `title`; `conversation` and `ts` became optional), and the preview
worker accepts the three prefixes; `internal_cards` builds document and list
cards per reader (`site` `Document` or `List`, `N rows`). L2 was real:
`share_by` and the workspace share (`shared_permission` adds `everyone = 1`
unless the person is a guest, also in `document_visible_sql`, `readers` and the
`shared` scope), `PUT /documents/{id}/access` for `edit` (`members`, `managers`,
`list`) with `channel_edit_ok` in the channel branch of `shared_permission`
(managers and admins always keep the right). L3 was real: `check_cell` takes the
writer and checks files with `files::visible` and conversations with
`ops::require_read`; `present` hides what the reader cannot open and fills the
automatic columns; `people` cells notify like `person`. L4 was real: `layout`
and `group_by` in `view_ok`, order in `list_card_order` with `GET` and `PUT
.../views/{view}/order`. L5 was real: `store/lists/csv.rs` (own RFC 4180
reader, conservative inference, `defuse` and `restore`), `rows.csv` written in
chunks, `POST /lists` with `from_file` (201 up to 64 KiB, else 202 and the
`list_import` job in `list_import.rs`, heavy class), `GET /list-imports/{id}`.
Archives carry `edit_mode`, `share_by`, `editors`, `created_by` and
`card_order`, and the `uuid` (kept on import unless taken). Not done: lists have no workspace
share, file cells are visible to readers only through the existing file rules
(uploader or a readable message), and CSV people are ids, not names.

## 2026-11-24, fourth parity audit, batch D4 (apps)

Migration 0050 (both back ends): `messages.metadata`. P1 was real: command
handles live 30 minutes and take 5 answers (`COMMAND_TTL_US`, `COMMAND_USES`),
and `in_channel` posts through `ops::post_message_via`, which needs the invoker
(not the bot) to be a member at answer time. P2 was real: `GET /members?email=`
(`find_by_email`, same query whatever the access) and email matching in the
directory search, by `EmailAccess` (`Never` for a token without
`users_email_read`, `ByRule` for sessions with `hide_member_email`, `Granted`).
P3 was real: section, field and context text may be a list of inlines
(`app_text`, scanned by `mentions::scan`, so notifications and broadcast
policies apply); workflow `send_message` and `reply_in_thread` take `content`
(`validate_message_content`, `render_content`: variables stay inside text
inlines, ids only from `{{trigger.user}}`, `{{trigger.conversation}}`,
`{{channel.id}}`, `{{owner}}`, literal link addresses). P4 was real:
`metadata { event_type, payload }` (8 KiB) on app posts, `Message.metadata`
(boxed) filled only when the viewer is a bot, the subscription event
`message_metadata_posted`. P5 was real: `number`, `email`, `url`, `file`
(checked with `files::visible`) and `rich_text` fields, 50 per form. P6 was
real: `POST /conversations/{c}/messages/{ts}/options` shares the round trip with
forms; the hash is the message's `edited` time. Not done: webhook posts take no
metadata, and the older tests that asserted the 30 s handle, 3 answers, bot
membership and no message `options_query` were changed.

## 2026-11-24, the native provider in the desktop app

The app's registry (`apps/desktop/src/providers.rs`) now lists `native` next to
the first provider, and the sign-in screen offers both. What was wired:

- `native::NativeFactory::stored` restores accounts from
  `<data_dir>/native_accounts.json` (no secret in it) and reads tokens from a
  `native::SecretStore`. `parla` implements that trait over the stores it
  already has: the keychain (item `parla://account/native/{workspace}`) in a
  release build, `development_credentials.json` in a debug build. The token
  type of the first provider's credential store stays with that provider;
  `native` did not borrow it.
- `native::NativeSignIn` is the sign-in screen: one option, "Sign in to a Parla
  server", one field, the server address. It follows protocol section 5 (the
  server's own pages in the system browser, loopback redirect, PKCE), so the
  email, password and second factor are typed in the browser, never in the
  app. The brief asked for email and password fields in the app; the protocol
  has no password grant, so the screen does not ask for them. `browser_flow`
  ignores stray requests, checks `state` and `iss`, times out after five
  minutes and aborts when the screen is cancelled.
- Renewed tokens are saved through `AsyncTokenSink` (awaited inside the
  renewal); a failed save turns `tokens_unsaved()` on. The app does not read
  it yet (open item).
- `ChatProvider::user_active` (default: nothing) is the one neutral seam
  added to `domain`. The window calls it on a key press, a mouse move and
  when it comes to the front; `native` rate-limits to one `active` frame per
  30 seconds (`realtime::Activity`), with no timer.
- `parla`'s `MultiSignIn` merges the sign-ins of several providers into one
  screen and routes a run or a sign-out to its owner. The consent notice of a
  provider that has one applies to the whole screen (open item).

Not done: choosing among several workspaces of one server (the first is
added), showing the issuer's host before the browser opens when it differs
from the address typed, revoking the device at the server on sign-out, the
site docs (spike branch).

## 2026-11-25, call media relay, stages C-1 and C-2 (spec 8.6)

The server carries call media itself, behind the calls seam, in one process.
Built in the order of the stage table.

- **Dependencies** (server workspace, `parla_server`): `videocall-types`
  7.0.0 pinned exactly (MIT OR Apache-2.0; the wire format) with
  `protobuf` 3.7.2 (MIT; the same pin its types crate uses),
  `web-transport-quinn` 0.14 (MIT OR Apache-2.0; WebTransport over `quinn`
  and `rustls`, its crypto provider is the pure Rust `rind`), and, for tests
  only, `rcgen` 0.14 (MIT OR Apache-2.0, `ring` backend, no default
  features) to make a self-signed certificate at test time. `cargo deny
  check` (advisories, bans, licences, sources) passes on the server
  workspace with no change to the allow list.
- **Seam** (`parla_server_ext::MediaServer`, defaults keep an external media
  server working): `join_media` (tickets and transports, only for a current
  participant), `remove(org, room, user)`, `end(org, room)`, plus
  `remove_user`, `remove_device`, `members`, `attach` and `wake`; the server
  side of `media_left(org, room, user)` and `media_empty(org, room)` is
  `MediaSink`. A room is the call id. `Part::Media` switches the relay, its
  route and its listener on and off.
- **Relay** (`apps/server/src/media/`): single-use tickets (60 s, bound to
  org, call, user, device; stored as hashes; the clock is the server's, so
  tests move it), the filter (`filter.rs`, pure), rooms and sessions with a
  64 packet queue per session (`hub.rs`), WebSocket route
  `GET /v1/media/{call}` and WebTransport listener (`ws.rs`, `wt.rs`) behind
  one session loop (`wire.rs`).
- **Decisions.** A packet whose claimed sender is not the ticket's person is
  dropped (and counted) and every other packet is stamped with the real
  sender, which is stricter than stamping alone; a client of the open source
  command line must use the Parla user id as its user id. `HEALTH` and
  `CONNECTION` packets are dropped, not forwarded. An oversized packet closes
  the session (the spec's rule), it is not just dropped. The 20 second rule is
  one armed sleep to the earliest departure and uses the server clock; after
  a sleep the deadline is evaluated against the clock, so a test clock that
  stands still does not spin. End of access: the paths that close event
  sockets call `remove_user` or `remove_device` (the fan-out's `AccessCut`),
  and after each commit that changes a call the relay follows the call's
  participants, which covers leaving, removal from the conversation, an ended
  call. `PUT /calls/{id}/state` answers `409` over the camera or screen cap.
  Bitrate caps per organisation are set with `Relay::set_org_caps`.
- **Protocol.** `protocol.md` section 9.5 and new 9.5.1; capability
  `calls_relay`; `Join` gains `transports` and `limits` and drops `url` and
  `token` for the relay; close codes `4020` to `4023` in `parla_protocol`.
  Conformance `P9.5-calls-relay`; the conformance script starts the server
  with the relay on.
- **Not done.** Reactions, removing a participant and guest links (8.6.6,
  8.6.7; C-3); the `muted` flag stays a client matter; the first client after
  a renewed certificate may still see the old one (the check runs on connect,
  not on a timer); the numbers of 8.6.9 (memory per session, processor time
  per megabit, latency) are not measured; the interoperability run with an
  unmodified `videocall-cli` is not done; deleting a workspace does not cut
  its calls' media (the calls go with the data); a restart leaves people who
  never reconnect listed in their call until they leave.

## 2026-11-27, owner decisions

The owner answered the open questions of S§17; the spec records them (S§4,
S§5.1, S§8.6, S§8.6.8, S§8.6.13, S§8.11, S§15, S§16, S§17) and stage G above
lists the work. Done in this change: the licence (`server/LICENSE`, the
`license` field of the three server crates, `server/deny.toml`,
`server/README.md`, `CLA.md`, `CONTRIBUTING.md`), and the README limit of
media sessions per person, which said 8 while the code and the spec allow
1 to 3.

## 2026-11-27, stage G1: the server depends on nothing under crates/

`parla_protocol` now lives in `protocol/` and both workspaces point at it.
`apps/server/tests/e2e.rs` moved to
`crates/providers/native/provider/tests/server_e2e.rs`: it starts the binary
named by `PARLA_SERVER_BIN`, learns a free loopback port, configures the
server with `PARLA_SERVER_*` (calls included), reimplements RFC 6238 in the
test and stops the child on drop; `mise run test:server-e2e` builds the
binary and runs it. `tests/repo/server-boundary.test.ts` fails on any
`crates/` path under `server/` or a Cargo path dependency outside it
(except `../protocol`). The session-lifetime case stays ignored on the client
side: a spawned server has no controllable clock and the shortest lifetime
is an hour.

Gates: server fmt, clippy and cargo deny pass; 1588 server tests on SQLite
pass; `mise run test:server-e2e` 44 passed, 1 ignored; `cargo check
--workspace --all-targets` and the `native` and `parla_protocol` tests pass on
the client; repo tests 278 pass; conformance 257 of 259 pass, 2 skipped. On
PostgreSQL with six test threads 1586 of 1588 pass; the two failures
(`s13_reminders_do_not_outlive_their_setter_or_their_channel`,
`the_queue_of_a_slow_receiver_is_bounded`) pass 3 of 3 alone. They and a few
others (`l5_a_large_file_is_imported_by_a_job`, `an_expired_status...`,
`a3_a_guest_invite...`, `a_huge_body...`) fail only under a full PostgreSQL
run on a loaded machine, before this change as well: open item, the timing
of those tests on PostgreSQL.

## 2026-11-27, stage G2: the SQLite-only paths

- **`channel_json` import on PostgreSQL: already there.** The log line of
  2026-11-21 ("`channel_json` import has no Postgres path") is out of date:
  `channel_json::open_storage` opens the configured back end and
  `tests/import_channel_json.rs` runs on both through
  `common::pg::select_backend` (7 tests pass on PostgreSQL in the G1 run).
  The one SQLite-only test runs the binary on a SQLite data directory and
  reads the file; a dry run into an empty PostgreSQL organisation uses a
  scratch SQLite database by design and leaves nothing behind.
- **`backup` and `restore` on PostgreSQL: decision, not built.** They stay
  SQLite only, and `doctor` and `docs/operations.md` keep pointing to the
  database's own tools. Reasons: `pg_dump` must be the server's major
  version or newer and is often not installed next to the server (a
  container image, a managed database); the operator of a PostgreSQL
  deployment already runs physical backups, point-in-time recovery or the
  provider's snapshots, which a logical dump would only duplicate more
  slowly; driving the tools would put the connection secret on a child
  process's command line or environment; and `export` and `import` already
  give a portable copy that moves between back ends. Files under the data
  directory (blobs on disk) are backed up with the file system, as
  documented. Revisit if an operator asks for one command.
- No code changed; docs only (spec 15 risk 4 and 17 question 2, this plan).

## 2026-11-27, stage G4: the shared conversations seam

The seam only (S§8.11, owner decision of 2026-11-27); no invites between
organisations, no shared database creation, no UI or protocol routes.

- **`ConversationHome<S>`** in `parla_server_ext` (`ext/src/conversations.rs`,
  re-exported): `home(org_id, conversation_id) -> Option<Arc<S>>`; `None` is
  the organisation's own storage, `Some` another storage handle. Documented
  as quick and non-blocking because it is called on the request path.
- **Built-in `LocalHome`** in `core/src/seams.rs` answers `None`; held as
  `Seams::conversation_home`, replaced with
  `ServerBuilder::conversation_home(...)`.
- **`AppState::storage_for(org, conversation_id)`** is the one helper that
  consults the seam. `AppState::read_on` and `commit_on` run a read or a
  commit against that handle while events, jobs, previews and metrics follow
  the organisation as before.
- **Wired paths:** history (before, after, around), one message, post, edit,
  delete, reactions (list, add, remove), the thread replies list and one
  conversation (`GET /conversations/{c}`). Workspace role, policy, hook and
  auth checks keep the organisation's own storage; the store calls on the
  other handle check conversation membership against that handle's rows.
- **Not wired** (listed in S§11): search, files, retention, export, unread
  counts, jobs and the fan-out of events.
- **Test** (`core/tests/seams.rs`): a custom `Shared` home returns a copy of
  the seeded database for one conversation id; a post, its history, one
  message, an edit, a reaction, thread replies and a delete all land in the
  second storage and not the first; `GET /conversations/{c}` reads the
  second; a conversation the home does not claim still uses the first. A
  second test checks that the built-in answers `None` and that
  `storage_for` returns the organisation's storage.
- **Seen failing first:** the test did not compile (`no
  ConversationHome in the root`); with the trait, builder and helper in
  place but the paths not wired, `a_conversation_can_live_in_another_storage`
  failed at `all(&shared).iter().any(|x| x.text == "shared words")` because
  the post went to the organisation's storage. Both tests pass after the
  wiring.
- **Docs:** the seam table and the "Not yet wired to a consumer" list in
  S§11. `server/README.md` has no list of seams and
  `server/examples/custom.rs` implements only two of them, so neither
  changed.
- **Left:** the feature itself (invites between organisations, shared
  database creation, the pointer rows and profile mirrors, fan-out and each
  service following the home), built outside this repository.

## 2026-11-27, stage C-3a: call reactions and removing a participant (spec 8.6.6)

No migration: nothing is stored. Both routes are server side only; the
client is a later task.

- **Reactions.** `POST /v1/workspaces/{w}/calls/{id}/reactions` with
  `{ emoji }` is for a current participant. The emoji is 1 to 64 characters
  with no control character (`400`, `detail.field` `emoji`); a conversation
  member outside the call is `403`; an unknown or ended call, or one the
  caller cannot see, is `404`. The call's participants get the ephemeral
  `call_reaction` frame (`call`, `user`, `emoji`, `ts`), the sender's own
  sockets excluded as for `call_state`. Nothing is stored: no event row, no
  message, no table. The rate limit is a bucket per person and per call in
  the existing limiter (5 at once, one back every 2 seconds, so 5 per 10
  seconds; `429` with `retry_after_s`), so nothing ticks.
- **The relay.** `videocall-types` 7.0.0 has no reaction packet (the packet
  types are media, key exchange, connection, diagnostics, health, meeting,
  session assignment and congestion), so the relay carries none and only the
  event goes out. P 9.5.1 says so.
- **Removal.** `DELETE /v1/workspaces/{w}/calls/{id}/participants/{user}` is
  for the person who started the call or a conversation manager. Manager is
  the existing rule (`convs::may_manage`: a conversation `manager`, or an
  admin, under `manage_channels`), so an admin can remove too. The target
  leaves through the same `leave_row` as `POST .../leave` (idle deadline,
  the call ending when they were the last, `call_updated`, the call message
  on ending) and the conversation also gets `call_participant_removed`
  (`conversation`, `call_id`, `user`, `by`), a durable event under
  `channels_read`. The media sessions close at once: the commit's
  `sync_calls` already follows the call's participants, and the route also
  calls the seam's `remove` so an external media server is told too. `403`
  for anyone else, `404` for an unknown or ended call or a person not in it;
  the removed person can be rung or join again.
- **Protocol.** `PostCallReaction` and `CallReaction` (with
  `into_ephemeral`/`from_ephemeral`), the `Ephemeral::CallReaction` variant
  and `Event::CallParticipantRemoved` in `parla_protocol`; P 9.5 gained both
  routes and the event, and 9.5.1 the relay note.
- **Tests.** `apps/server/tests/calls_c3a.rs`: reactions reach the other
  participants and not the sender, an outsider in the conversation or a call
  the caller cannot see; the emoji bounds; the per person per call rate
  limit and its refill; removing by the starter and by a manager, refused
  for a plain participant and for a non-member, `404` for a non-participant
  or an unknown call; the removed person's media session closes with `4023`
  and they join again with a fresh ticket; they are rung and join again.
  Conformance `P9.5-calls-reactions` and `P9.5-calls-remove`. All four core
  tests were seen failing first with `404` on the missing routes.
- **Not done.** The client surfaces (reaction picker, a remove action and
  who-removed-whom in the call view), and guest links (8.6.7, C-3b).
- **Gates.** Server fmt, clippy and cargo deny pass; conformance 259 checks
  pass or skip as before plus the two new ones. SQLite: 1593 of 1594, the
  one failure (`no_event_lost_or_duplicated_when_posts_race_a_connecting_socket`)
  passes 4 of 4 alone. PostgreSQL ran for an hour at a load average near 45
  (other builds on the machine): 9 timing tests failed, 8 pass alone with two
  threads and `a_second_viewer_receives_the_applied_ops` passes 2 of 3 alone.
  None is in calls code; recorded with the other load-sensitive PostgreSQL
  tests (G1 entry).

## 2026-11-27, O-2: the workspace purge runs in bounded batches

The `ws_purge` job no longer removes a deleted workspace in one transaction.
Each run removes at most `PURGE_WORKSPACE_BATCH` rows (5 000, in
`store/ws_delete.rs`) from every table it touches, commits, and arms itself
again at once; the last run deletes the `workspaces` row and the job row. The
whole job is the same walk as before, split by a row budget: jobs first (while
the rows they point at still exist), the search index, conversation-scoped
rows, lists, rows keyed by a workspace row, documents, the bot updates, then
`WORKSPACE_TABLES`. A run that spends its budget at any step stops there and
re-queues, so a child table is emptied before its parent is touched and
`conversations` (`group_id` is the one foreign key between these tables) goes
before `groups` in `WORKSPACE_TABLES`. A delete names its rows with `rowid` on
SQLite and `ctid` on PostgreSQL, so a batch never loads an id list.

A run is safe to interrupt and re-run: it is one transaction, every delete
matches rows that are still there, the workspace stays marked deleted until
the last batch, and the next run starts from the top. The jobs of the deleted
workspace therefore keep waiting (`job_in_deleted_workspace`) for as long as
the purge is unfinished. Blob keys are queued by the batch that deletes the
rows referring to them (`files.sha256`, `file_previews.blob_key`), so every key
is queued by the last batch and a blob shared with another workspace stays;
the sweep after each commit deletes what lost its last reference. The runner's
`finish_job` finds the claim already released by the re-arm and leaves the job
in place.

Tests: `core/tests/ws_purge_batches.rs` (2, both back ends): a workspace of
`2 * batch + 7` rows is purged over several runs, every run reports at most the
batch (the count is `PurgeProgress::removed`), the first run stops part way and
the job is due again, the next run resumes, the workspace and its
conversations and groups end empty, a repeated run changes nothing, and the
`push` job of the workspace is held while it is deleted. The schema check
`c1_the_purge_knows_every_table_that_carries_a_workspace`, the dynamic purge
test and `security_fixes18::a4_jobs_that_point_at_rows_leave_with_their_workspace`
still pass. Seen failing first: the new test did not compile against the
one-transaction API (no `PURGE_WORKSPACE_BATCH`, no `PurgeProgress`,
`purge_workspace_due` returned `bool`).

Gates: fmt, clippy (`-D warnings`) and `cargo deny check` pass; SQLite
`cargo nextest run --workspace --no-tests=pass` 1592 passed, 1 skipped;
PostgreSQL the same, 1579 passed, 13 failed, 1 skipped under the load of a
parallel gates run. Twelve of the thirteen pass alone or in a quieter batch
(the guest invite case failed in a 13-test batch and passed alone);
`the_queue_of_a_slow_receiver_is_bounded` fails alone in this environment
(it drops 24 of the 30 it wants), a subscription timing case unrelated to the
purge and the open item the G1 entry records. A second full PostgreSQL run
stopped at 1074 tests on one of the same realtime race cases, which passes
alone; the two new tests passed in both runs. Conformance 257 of 259 with 2
skipped.
Docs: `docs/server/operations.md` no longer says the purge is one transaction
or that a large workspace needs a quiet time.

## 2026-11-27, O-1: three small open items

- **Deleting a workspace ends its calls.** `delete_workspace` ends every
  active call of the workspace in the same commit (`calls::end_active`: the
  usual `call_ended` event and call message) and returns their ids; the
  route then calls the media seam's `end(org, room)` for each, so relay
  sessions and an external media server's rooms close at once (the relay
  entry of 2026-11-25 listed this as not done).
- **Webhook posts take metadata.** An incoming webhook post accepts
  `metadata { event_type, payload }` with the same check as app posts
  (`app_blocks::check_metadata`, 8 KiB), the same visibility (filled only
  when the viewer is a bot) and the `message_metadata_posted` subscription
  event. P 9.9.8.
- **`PATCH /workspaces/{w}/export-schedules/{id}`** changes `frequency`,
  `no_files` and `keep` with create's permission and validation; a new
  frequency re-arms the schedule's job from now (`next_occurrence`).
  P and conformance check in `checks/parity4.rs`.
- Tests: `core/tests/open_items2.rs` (one per item). Written before the
  code; the coder's run stopped before it reported which failures it saw,
  so they are not recorded as seen failing first.
- Gates: fmt, clippy and cargo deny pass; conformance passes. SQLite 1598
  of 1599 (`delivered_at_the_time_as_the_author` passes 3 of 3 alone).
  PostgreSQL at a load average near 35: 1596 of 1599; the two known
  load-sensitive tests and `people_over_the_limit_are_refused...` (a five
  second media timeout; passes 4 of 4 alone).
- Already done before this pass, found while scoping item 5 of the queue:
  the guest directory scope (fixed in the fifteenth review, see that entry)
  and push for list items (D1, N2). The queue's "PATCH on the DND schedule"
  was this export schedule.

## 2026-11-27, stage C-3b: guest links and admission (spec 8.6.7)

Server side only: routes, storage, events, relay wiring and docs. No join page
bundle and no browser code (that is C-3's other part; C-3a was part one).

- **Migration 0051 `call_guests`** (both back ends, same name and columns):
  `call_guest_links` (id, call, code_hash, creator, created, expires, uses,
  max_uses, revoked) and `call_guests` (id, call, link, display_name,
  secret_hash, state, admitted_by, created). Linked by call id, no foreign
  keys, as the other call tables. `ws_delete` empties them before `calls`,
  `calls::on_conversation_deleting` deletes them with a deleted conversation,
  and a call ending marks waiting and admitted guests `ended` and disarms
  their deadline jobs.
- **Settings.** `call_guest_links` (`off`, `admins`, `members`; default
  `members`, `403` and `detail.policy` when refused) and `call_guest_screen`
  (default `true`), validated by the settings route with `detail.field` and
  written like the other workspace flags. The screen flag becomes the relay
  ticket's screen right for the guest.
- **Capability** `call_guests`, advertised with `calls_relay` (the built-in
  relay on); the routes answer `422 unsupported` without the relay. The
  client side is a later task.
- **Member routes** (`apps/server/src/http/call_guests.rs`): create a link
  (`201` with `id`, `url` `<public_url>/call/<code>`, `expires`, `max_uses`
  10), list them without codes, revoke one, and admit, deny or remove a
  guest. Every one is for a person in the call; a conversation member outside
  it is `403`, an unknown or ended call `404`. The 128-bit code and the
  256-bit guest secret exist only in their one response; the store keeps
  SHA-256 hex.
- **Guest routes**: `POST /v1/call-guests/{code}` (no account, display name 1
  to 80 characters after trimming) and `GET /v1/call-guests/socket`. The
  socket takes `{ guest_secret }` as its first frame and is pushed `waiting`,
  `admitted` (relay tickets for `guest:<guest_id>`), `denied`, `removed`,
  `ended` and `participants` (display names and the relay identity each one
  stands for, nothing else). A decided guest who connects later is told the
  decision on that connection; an initial frame is written directly, and
  later decisions go through the bounded per-guest queue.
- **Admission and deadlines.** `call_guest_waiting`, `call_guest_admitted`
  and `call_guest_left` are durable events for the people in the call (one
  `Audience::User` row each, not the conversation audience, and replay
  drops a waiting or admitted event whose guest is no longer in that state).
  A waiting guest is denied by one `call_guest` job two minutes out; the
  scheduler keeps its single armed sleep, and admission, denial, removal and
  the call's end disarm it (`disarm_prefix` for the call).
- **Media.** Admission issues tickets through the relay's `join_media` with
  the guest identity, so the existing per-packet rights and limits apply
  without a second path. `is_call_participant` recognises `guest:<id>` as an
  admitted guest, `sync_calls` keeps admitted guests across member changes
  and closes them on `call_ended`, and a guest's twenty-second departure
  marks it `left`, sends `call_guest_left` and closes its socket. Removal
  calls the seam's `remove` at once and the media socket closes with `4023`.
  A conversation going away emits no `call_ended`, so `sync_calls` prunes
  guest sockets whose call is gone; a deleted workspace and server shutdown
  end them explicitly.
- **Rate limits.** Per address and per link in the existing limiter (60
  entry attempts per address and 30 per link in ten minutes, 30 socket
  handshakes per address), plus a bounded per-address failure count: more
  than 20 failed code guesses in ten minutes locks the address out of entry
  for 24 hours (the longest a link lives), with `429` and `retry_after_s`.
  Unknown, expired, revoked and exhausted codes are the same `404` after a
  constant-time hash comparison. Nothing ticks.
- **Protocol.** `CreatedCallGuestLink`, `CallGuestLink`, `StartCallGuest`,
  `CallGuestSession`, `CallGuestHello`, `CallGuestParticipant` and the
  `CallGuestFrame` enum in `parla_protocol`; `call_guests` in `caps`;
  `Event::CallGuestWaiting`, `CallGuestAdmitted` and `CallGuestLeft` with
  their socket scopes. P gained §9.5.2, the two settings and the capability;
  §9.5.1's "not served yet" note is gone. S §8.6.7 now names the routes,
  settings, frames, lockout and columns it left open.
- **Tests.** `apps/server/tests/calls_guests.rs`: the setting (`off`,
  `admins`, `members`, a member outside the call, an ended call); one guest
  per use up to ten; the 24-hour and call-end expiry; revocation; waiting,
  the event, admission, tickets that open the relay, the participant list,
  the secret opening no other route and not being a media ticket; denial and
  a late connection; the two-minute timeout on a controlled clock; removal
  closing the media with `4023`; the last member leaving ending the call for
  an admitted and a waiting guest; and the lockout after twenty failed
  guesses. All ten were seen failing first with `404` on the missing routes.
  Conformance `P9.5-calls-guest-links` and `P9.5-calls-guests`.
- **Gates.** Server fmt, clippy and cargo deny pass. SQLite: 1604 tests pass,
  1 skipped. PostgreSQL: 1604 run, 1603 passed (2 slow, 1 flaky) and 1
  failed. The failure is `subscriptions
  the_queue_of_a_slow_receiver_is_bounded`, which also fails alone at a load
  average near 30; it is one of the G1 load-sensitive PostgreSQL tests.
  `parity4_d3 l5_a_large_file_is_imported_by_a_job` stopped the stricter run
  first and also fails alone under the same load, as the G1 entry records;
  `email_posting a_huge_body_is_cut_before_it_is_rendered` flaked once and
  passed on nextest's retry. None is in calls code. The guest, calls,
  storage-parity and PostgreSQL-write tests pass on both back ends,
  migration 0051 included (`storage_parity::postgres_migrates_once_and_again`,
  `postgres_matches_sqlite`). Conformance: 261 pass, 2 skipped, no MUST
  failed (the two new checks included).
- **Rebased onto O-1 and O-2** (both touch `ws_delete.rs`): the guest tables
  join the purge's child tables and the `call_guest` job maps to its
  workspace. On the merged tree: fmt, clippy and cargo deny pass; SQLite
  1609 of 1609; conformance 262 of 264, 2 skipped; PostgreSQL 1603 of
  1609 at a load average near 35, the failures being the known load set
  plus `people_over_the_limit_are_refused_and_other_calls_are_not_affected`.
  That one was a race in the test, like the one fixed in
  `calls_are_isolated...`: the relay attaches sessions concurrently, so under
  load the third person could attach before the second and the second was
  refused. It now waits for both sessions before opening the third and
  passes 6 of 6 under load.
- **Not done.** The join page bundle and the browser client (C-3's other
  half), and the client's link, admit queue and guest view.

## 2026-11-27, O-4: list items in the missed-activity email digest

The D1 open item ("Not done: list items in the email digest"): the digest now
carries the four list activity types `list_assigned`, `list_due`,
`list_comment_mention` and `list_row_changed`. `notify::on_activity` runs from
`activity::add_list` after the push decision; when the person's email mode
asks for the type (a `list_comment_mention` counts as a mention, the other
three as direct notifications), the item queues one pending row under
`act:<id>` with the window's usual delay and arms the one `email_notify` job.
At build time `collect` sends those keys to `list_line`, which rechecks that
the item is unread and still of the same type, that the list is still readable
(`activity::visible_sql`), and that the list's conversation is neither muted
nor at level `none`; the line is named after the list and counts its items.
Lines group by list (`list:<id>`), so several items of one list make one line.
`mode_wants` gained `list_comment_mention` for the `mentions` mode (the
`all_direct` mode already covered it). New mail texts `m.digest.list.one` and
`m.digest.list.many` in English, Spanish and Catalan build the count. P §9.8
and §9.40.5a describe the digest line.

Tests: `core/tests/email_notifications.rs` (3): an assignment reaches the
digest line in en, es and ca; an item of a list the person was unshared from
is left out while another list's item stays; an item of a muted list
conversation is left out. `parity2_b2`'s digest fixture now carries a list
count and checks the Spanish text. All three new tests were seen failing
first with an empty `Digest` (`lines: []`).

Gates: fmt, clippy (`-D warnings`) and `cargo deny check` pass. SQLite
`cargo nextest run --workspace --no-tests=pass`: 1612 passed, 1 skipped.
PostgreSQL the same plus `--no-fail-fast`: 1611 passed, 1 skipped, 1 failed.
The failure is `subscriptions the_queue_of_a_slow_receiver_is_bounded`, which
also fails alone under the machine's load (it dropped 10); an earlier
PostgreSQL run stopped on `parity4_d1
n3_a_live_socket_hears_activity_added`, which passed alone in 2.3 s. Neither
is in the digest code; both are the G1 load-sensitive set. Conformance: 262
passed, 2 skipped, no MUST or SHOULD failed.


## 2026-11-27, O-3: the export tar is streamed into the blob store

- `BlobStore::open_archive(key, max)` returns a `Box<dyn ArchiveWriter>`:
  `write` appends chunks, `finish` publishes the archive under the key and
  `abort` discards a partial one. The default spools to a bounded temp file
  outside the data directory and then calls `put_archive`; the disk store
  writes `<archives>/<key>.part-<uuid>` (sealed when encryption is on) and
  renames it at `finish`; S3 sends multipart parts straight to
  `archives/<key>` (part size from `max` and the store's part limit) and
  completes at the final key. Memory stays one part or one chunk, and
  interrupted disk parts are removed when the store opens.
- `archive::export::export_to_blob` builds the tar into that writer. A tar
  header needs an entry's size, so each entity file is measured and hashed in
  a first pass over the same read transaction and written in a second; no
  `.work` directory and no tar under `data_dir/exports` exist any more. The
  `export` to a caller's `.tar` or directory still works and no longer stages
  `.work` files either. The job calls `export_to_blob` and records
  `archive:<key>`.
- Tests: `core/tests/export_stream.rs` (2; the scratch test runs on both back
  ends, the round trip's import on SQLite): a 300 KiB file produces an archive
  over one chunk that imports back with the same bytes, no export or temp path
  exists while the writer is open or after. `review_fixes4` streams 30 KiB
  through the S3 fake in parts to its final name, refuses a body over the
  limit and leaves no upload; `encryption` streams a 200 KiB archive and finds
  no plaintext and no `.part-` left. Seen failing first: the scratch test
  failed because `data_dir/exports` was created.
- Gates: fmt, clippy (`-D warnings`) and `cargo deny check` pass. SQLite
  `cargo nextest run --workspace --no-tests=pass` 1604 passed, 1 skipped.
  PostgreSQL the same, 1604 passed, 1 skipped (an earlier run at a load
  average near 25 timed out in `l5_a_large_file_is_imported_by_a_job` and on
  `the_queue_of_a_slow_receiver_is_bounded`; both are unrelated to archives and
  the full run above passed). Conformance 260 of 262 with 2 skipped.
- **Left.** Every error path aborts the writer, but a writer that is
  dropped without `finish` or `abort` (a crash or a killed process mid
  export) cleans nothing itself: the disk store removes stale `.part-`
  files the next time an archive opens, the default writer's temp file
  stays in the operating system's temp directory, and an S3 multipart
  upload stays until the bucket's lifecycle rule for incomplete uploads
  removes it (say so in operations.md when S3 docs are next touched).
  Entity files are produced twice in one read transaction (size and hash,
  then bytes), since a tar header needs the size first.

## 2026-11-27, the load-sensitive tests wait for their condition (G1 open item)

The G1 entry's open item ("the timing of those tests on PostgreSQL") is closed
for the eleven tests below. Each now waits for the background condition it
means: a job row, a socket frame, a token that the sweep has revoked, or an
index that has settled. No production timeout, limit or budget changed and no
assertion was weakened, removed or ignored. Before and after counts are 20
runs of each test per back end with `yes` CPU hogs started for the run (eight
for the "before" runs, sixteen for the "after" runs; the load average was
roughly 29 to 66 from those and other builds on the machine).

- `security_fixes13::s13_reminders_do_not_outlive_their_setter_or_their_channel`
  advanced the test clock and read one 300 ms quiet window, then asserted the
  due reminders had been processed; on a loaded machine the reminder job had
  not run yet. It polls `remind_list` (60 s) for the dropped rows before the
  event and history assertions. Before: 0/20 SQLite, 0/20 PostgreSQL. After:
  20/20 both.
- `retention::workspace_retention_purges_old_messages_files_and_side_rows`
  did the same after advancing 15 days, so `conversation_updated` was often
  still in flight (`retention.rs:47`, empty event list on PostgreSQL). It
  collects events until that event (60 s), then drains for the negative
  assertions. Before: 0/20 SQLite, 1/20 PostgreSQL. After: 20/20 both.
- `parity4_d2::a3_a_guest_invite_sets_when_the_account_ends_and_a_job_ends_it`
  waited for the membership to go but not for the job's own row, which the
  runner deletes in a second write after the handler; the `jobs_of_kind == 0`
  assertion then saw 1 (`parity4_d2.rs:277`). One `until` now waits for both,
  and the shared `until` in that file has a 60 s deadline instead of 5 s.
  Before: 1/20 SQLite, 5/20 PostgreSQL. After: 20/20 both.
- `parity_apps::invites_respect_do_not_disturb_time_out_and_are_bounded_per_minute`
  read `call_ring` and `call_ring_cancelled` from quiet windows after the ring
  job and its timeout. It collects until each frame (60 s). Before: 0/20
  SQLite, 0/20 PostgreSQL. After: 20/20 both.
- `email_notifications::a_missed_mention_is_emailed_once_after_the_delay_with_names_only`
  slept a fixed 600 ms after advancing the clock for the digest job. A new
  `mail_when` advances and polls the capturing mailer for the expected message
  (60 s); the negative "nothing before the delay" checks keep their short
  window because they assert an absence. Before: 0/20 SQLite, 0/20 PostgreSQL.
  After: 20/20 both.
- `files::thumbnails_sizes_cache_and_orientation`: the `?w=360` request builds
  the thumbnail under the production 10 s CPU budget and answered
  `503 unavailable` ("Making the thumbnail took too long") on a loaded
  machine (`http.rs:258`). The test retries a 503 until the image is made
  (60 s, `retry_unavailable`); the budget is unchanged. Before: 1/20 SQLite
  runs (both the `files` and `s3_files` binaries failed in that run), 0/20
  PostgreSQL. After: 20/20 both.
- `file_content::the_uploader_attaches_a_preview_that_is_re_encoded`: the PUT
  preview path has the same 10 s budget and can answer 503 while re-encoding
  the 1500x600 client image. The two successful PUTs retry a 503 (60 s).
  Before: 0/20 SQLite, 0/20 PostgreSQL; the cause is shared with the
  thumbnail failure above. After: 20/20 both.
- `security_fixes9::g07_beginning_a_reading_checks_the_switch` waited for the
  text job with an `until` capped at 8 s. Its shared `until` now has a 60 s
  deadline. Before: 0/20 SQLite, 0/20 PostgreSQL. After: 20/20 both.
- `security_fixes9::g09_a_page_boundary_does_not_drop_the_second_file_of_one_message`
  paged a file search while the `file_text` job was still rewriting the
  search bodies. Relevance rank changes when the extracted text lands, so the
  third file repeated across a page boundary (`security_fixes9.rs:455`, the
  same id twice on PostgreSQL in 5 of 20 runs). It waits until all three
  files are `indexed` before paging. Before: 0/20 SQLite, 5/20 PostgreSQL.
  After: 20/20 both.
- `scheduled::delivered_at_the_time_as_the_author` read `message_posted` and
  `scheduled_changed` from quiet windows after advancing the clock. It
  collects until both on the author's socket and until `message_posted` on
  the other person's (60 s). Before: 0/20 SQLite, 0/20 PostgreSQL. After:
  20/20 both.
- `security_fixes11::h06b_a_swept_guest_loses_tokens_and_sockets` advanced the
  clock and made one request. If that request passed token validation just
  before the expiry job's commit, it was served `200` after the sweep (with
  an empty workspace list) and the test failed at `http.rs:247`. **Server
  fix:** the request gate validated the token, then read the account state;
  a sweep committing in between had removed the last membership and ended
  the token, so the state showed no expired guest and the request was served
  on a revoked token. `AccessState` now says when the account is in no
  workspace (`unplaced`), and the gate validates the token again in that
  case (one extra check, only for people in no workspace; a sweep ends the
  tokens in the same commit as the last membership, so the window is
  closed). The test keeps its strict assertion (the guest's next request is
  `401 token_revoked`) and only waits up to 60 s for the socket's `4003`
  close. Before: 1/20 SQLite, 0/20 PostgreSQL. After, with eight CPU hogs:
  20/20 both.

Shared test helpers added in `core/tests/common/b34.rs`: `poll` (a condition
with a 60 s deadline), `collect_events` (durable events until a condition) and
`retry_unavailable` (a 503 with a deadline); `Events::close_code_within` in
`common/http.rs` is `close_code` with a longer deadline. The whole
`parity4_d2` and `security_fixes9` binaries were run too, because their shared
`until` changed.

Still open from the G1 entry, not in this list: `subscriptions
the_queue_of_a_slow_receiver_is_bounded`, `parity4_d3
l5_a_large_file_is_imported_by_a_job`, `email_posting
a_huge_body_is_cut_before_it_is_rendered` and the expired-status case.


## 2026-11-27, load-sensitive tests, list A

Socket, fan-out and queue timing. Test-only change; no production timeout,
limit or budget changed, no assertion weakened. Load: 16 to 32 CPU hogs
(`yes`) on 12 cores plus the other sessions, load average 25 to 68. Running
the test alone in a loop seldom failed it; running 20 (or 60) copies of one
test binary at once, as a full nextest run does, did. Counts below are those
parallel runs: failed of runs, before and after.

- `subscriptions::the_queue_of_a_slow_receiver_is_bounded` timed the stall: a
  receiver answering after 500 ms. Each delivery is its own scheduler job, so
  while 160 slow posts went in, the receiver drained much of the queue and
  fewer than 30 were dropped (`dropped 0 ... pending 86` under load). A
  receiver that never answers is no fix either: the 10 s attempt limit and
  `DISABLE_AFTER` would disable the subscription. The test now holds every
  `sub_delivery` job at the job probe (`Jobs::set_probe`, a semaphore closed
  after the posts) and asserts exactly: `dropped` 60, `pending` 100; after the
  gate opens a delivery reaches the receiver. Before: 20/20 failed
  PostgreSQL (20 at once), 0/20 SQLite. After: 0/20 both.
- `parity4_d3::l5_a_large_file_is_imported_by_a_job` gave the import job a
  fixed 400 tries of 25 ms (10 s). On PostgreSQL the 4000-row import takes
  16 s alone at load 54 and 35 s with 20 at once (3.5 s on SQLite; the
  import writes its rows one statement at a time in one transaction, one
  round trip each). The file's `until` now uses `b34::poll` (60 s deadline).
  Before: 13/20 PostgreSQL alone, 20/20 PostgreSQL at once, 0/20 SQLite.
  After: 0/20 both.
- `realtime::no_event_lost_or_duplicated_when_posts_race_a_connecting_socket`
  read the racing socket until 500 ms passed without a frame; under load
  that window ended before the first post was fanned out (`left: {}` in
  round 0). It now reads with `collect_events` until every sent ts arrived,
  then 500 ms more for a duplicate or extra event, and keeps the exact set,
  duplicate and order checks. Before: 5/20 PostgreSQL, 0/20 SQLite. After:
  0/20 both.
- `policies::a_change_reaches_every_socket_with_that_users_policies` read
  `policies_changed` from 300 ms quiet windows (and indexed `[0]`), also on
  the replay socket (`policies.rs:109`). It collects until the event. The
  check that a change of no policy sends none now posts a message after the
  change and reads up to that post: a socket delivers in seq order, so a
  `policies_changed` of the change would come first. Before: 1/60
  PostgreSQL, 0/60 SQLite. After: 0/60 both.
- `document_merge::a_second_viewer_receives_the_applied_ops` read the batch
  and the replay from 400 to 500 ms quiet windows (replay `left: 0, right: 1`
  at `document_merge.rs:494`). It collects until `document_ops` (then a quiet
  window for anything extra); the stranger and replay checks read up to a
  later post in `#general`, and the stranger must get that post and nothing
  else. Before: 4/60 PostgreSQL, 0/60 SQLite. After: 0/60 both.
- `parity3_c3::c3_options_queries_are_rate_limited_per_member` ran on real
  time against a bucket of 10 that refills 5 a second; when 25 requests take
  over about 3 s the bucket keeps up and nothing is limited. It now runs on
  the test clock (`options_setup_on(Some(clock()), ..)`; `options_setup`
  stays on real time for the other tests) and asserts exactly 15 limited.
  Before: 0/60 both (not reproduced here; the cause follows from the
  limiter's clock). After: 0/60 both.

No server bug found in this list. Shared helpers reused from list B
(`b34::poll`, `b34::collect_events`); the only new helpers are local
(`until_kind` in `document_merge.rs`, `options_setup_on` in `parity3_c3.rs`).

## 2026-11-27, stage C-E: end-to-end call encryption, design

Design only, no code: `docs/specs/2026-11-27-call-e2ee-design.md` (draft
for owner review), linked from S§8.6.8. It recommends SFrame (RFC 9605,
AES-128-GCM, suite 0x0004) on `MediaPacket.data` only, with the clear
fields the relay needs authenticated as associated data; one MLS group
(RFC 9420, suite 0x0001, `openmls`) per call with a leaf per device or
guest; a deterministic committer (lowest member leaf) with failover, and
the server ordering commits by a compare-and-set on the epoch while holding
no key; new routes and ephemeral frames on the event and guest sockets
(P§9.5.3, capability `call_e2ee`) with nothing stored but each device's
public call identity key; trust on first use, a visible roster bound to
the group, and an optional safety code from the epoch authenticator; a
`FrameCrypto` hook patched into the upstream browser library for guests;
a relay change limited to dropping media without an SFrame header; a new
`call_crypto` crate shared by the desktop client and the guest page.
Stages E-1 to E-5; calls are released after E-5.

Tests: none (design). Verification: no docs lint task exists; the
document's links and section references were checked by hand.

Open items: the nine owner decisions of the document's §12 (suite
strength, MLS library, cross-signing of devices, safety code placement,
speaking flag, guest library fork, the device key on the server, external
media servers, restarts). Performance figures in its §8.3 and §10.3 are
estimates to be measured in E-3 and E-4.

## 2026-11-27, stage C-4: desktop client audio over the relay (spec 8.6.10)

Built, client side only (the relay of C-1/C-2 is unchanged):

- `domain`: `RelayCallJoin` (call id, the user's relay identity, transports
  in order with single-use `SecretText` tickets, the bitrate limit),
  `RelayTransport`, `RelayTransportKind`, `Capabilities::relay_calls` and
  `ChatProvider::relay_call_join` (default unsupported). A separate type
  rather than an enum over `NativeCallJoin`: no change to the other
  provider. `FakeProvider` answers with fresh tickets per join
  (`Op::RelayCallJoin`, `Call::RelayCallJoin`).
- `calls::relay` (provider-neutral): `packet` maps Opus frames to the
  videocall-types 7.0.0 audio packet exactly as upstream's browser client
  does (`MediaPacket { AUDIO, data: raw Opus, frame_type "key", timestamp:
  wall-clock ms, audio_metadata.sequence }` in a `PacketWrapper { MEDIA }`,
  identity left to the relay) and reads session, meeting, audio, heartbeat
  and congestion packets; `link` connects WebTransport (web-transport-quinn
  0.14, system roots; media on one-way streams, heartbeats as datagrams)
  with a two second limit, then WebSocket, ticket first; `control` holds the
  bitrate (32 kbit/s or the limit, a quarter down per congestion report to
  12 kbit/s, 4 kbit/s back up every 10 s without one; a timer only while
  below the cap) and the speaking flag (level from the pipeline, 300 ms
  hangover); `RelayCall` is the engine: one thread, heartbeat every 5 s
  and on a change, a jitter stream per sender session, Live on the session
  id with the devices open, rejoin through a provider callback with backoff
  within 15 s of a drop, an application close code (4000 to 4999) or
  `MEETING_ENDED` ends the call with no reconnect, leave closes the
  connection normally. No key-exchange packets; the encryption seam is
  marked in `packet.rs` (no encryption code).
- `calls::native::MediaPipeline`: keyed sender streams
  (`push_stream_packet`, `drop_stream`, at most 100) mixed for playout,
  frame `level` on `EncodedFrame`, `set_bitrate`. The signalled call path
  is unchanged (stream 0).
- `calls::native::synthetic` (feature `test-support`): tone source and
  clocked sink for tests in other crates.
- `native` provider: `calls_relay` maps to `relay_calls`; `relay_call_join`
  posts `start_call` and maps the join (`map::relay_join`: known kinds with
  usable addresses, in order; default limit 2500 kbit/s); the user's id is
  kept from the bootstrap.
- `parla::call_manager`: `NativeEngine::join_relay`; a provider with
  `relay_calls` takes the native rung through `RelayCall`, with a rejoin
  that calls `relay_call_join` again on the app runtime. Same `CallEvent`
  stream, so the call bar is unchanged.

Tests: packet layout and round trip, roster, close codes, rate and speech
controllers (unit); pipeline mixing of two senders and dropping one, level
and bitrate; a fake tokio WebSocket relay with two `RelayCall`s on
synthetic tones (each hears the other's tone and not its own, sequences in
order without gaps, speaking seen), mute (heartbeat says so, no audio), a
cut connection rejoined with one fresh join and audio resumed, leave
(normal close, no rejoin) and a relay close (call over, no rejoin), an
unreachable WebTransport falling back within the limit, a refused ticket
failing before media, congestion shrinking the frames; `call_manager`
choosing the relay engine and rejoining with fresh tickets; and
`server_e2e::two_members_hear_each_other_through_the_servers_relay`
against the real binary with `PARLA_SERVER_MEDIA_RELAY=true`.

Decisions: receive through the client's own jitter buffer and decoder, not
`neteq`; round-trip probes are not sent (the relay answers them, the
client has no transport election to make); upstream's sequence is u64 and
the jitter buffer takes its low 16 bits (it extends them).

Open items: WebTransport success is not tested end to end (needs a trusted
certificate or a test-only trust hook); a server shutdown close (4010) ends
the call instead of rejoining; video and screen (C-5); end-to-end
encryption (C-E); the guest-page interop run (S 8.6.12) once the guest
page plays audio.

## 2026-11-27, stage E-1: the `call_crypto` crate

Built `call_crypto/` (package `parla_call_crypto`, Apache-2.0 OR MIT, a
member of the client workspace only), the E-1 stage of
`docs/specs/2026-11-27-call-e2ee-design.md` ("D"). No I/O, no clock (time
is a `Duration` argument), no threads; builds for `wasm32-unknown-unknown`.

- Suites: `SFRAME_SUITE` (0x0004), `MLS_CIPHERSUITE` (0x0001) and the join
  string `SUITE_NAME` are one constant each (D§12 questions 1 and 2). SFrame
  0x0005 is implemented too, so the flip is a constant change.
- SFrame (RFC 9605) on RustCrypto `aes-gcm` 0.10 and `hkdf` 0.13, the
  versions `openmls_rust_crypto` already uses. The `sframe` crate was read
  and not taken: its frame buffer layout carries the metadata inside the
  frame, and its replay and key stores do not match D§4.5 and §5.5; the
  in-house layer is about 300 lines. Header encode/parse refuses
  non-minimal encodings; encrypt-only `SealKey` and decrypt-only `OpenKey`;
  the raw counter-taking operations are under `sframe::hazmat` for vectors.
- KID layout of D§4.4 (`kid`), E = 4, S from the epoch's highest member
  leaf index plus one; the `parla-m1` metadata of D§4.3 (`aad`) from a
  plain `ClearFields` struct, no `videocall-types` dependency.
- `EpochKeys`: per-stream `SenderKey`s handed out once per epoch (so a
  counter never runs twice under one KID), counter refused at 2^48;
  receive keys derived on demand, the KID's leaf checked against the
  stamped sender and the media type before decrypting, the 256-counter
  replay window moved only after the tag verifies. `KeyStore`: current plus
  previous epoch for 5 s (dropped at once when the low 4 epoch bits
  repeat), `next_deadline` for the one armed deadline. `PendingQueue`:
  1 s / 64 frames per sender, at most 128 senders.
- Safety code (D§7.4): 8 emoji from a fixed list of 32 (with English
  names), and the same 40 bits modulo 10^12 as `ddd ddd ddd ddd`.
- MLS over `openmls` =0.9.2, `openmls_rust_crypto` =0.6.0 and
  `openmls_basic_credential` =0.6.0: `DeviceKey` (Ed25519, from and to its
  32-byte seed), `PendingJoin` (key package), `CallGroup` (create, add,
  remove, self update, confirm or discard after `204`/`409`, process
  commit, exporter base key, epoch authenticator, roster). The group
  context carries the private-use `parla_call` extension (0xF0C1; org, call,
  server URL) with required capabilities; a Welcome is refused for another
  call, group id or suite, or from a guest; commits by guest leaves are
  refused and guests cannot commit. `committer`: commit order, failover
  every 3 s (wrapping), and the D§7.2 roster check.
- Tests (39): RFC 9605 Appendix C, all 289 header cases and the
  encryption cases of 0x0004 and 0x0005 (`tests/rfc9605_vectors.json`,
  extracted from the RFC text); `tests/vectors.json` (KIDs, metadata of
  sample audio, RED audio, video key and delta, screen and heartbeat
  packets, frames, safety codes) regenerated only with
  `PARLA_WRITE_CALL_VECTORS=1` and otherwise recomputed case by case; round
  trips, wrong key, metadata, sender and stream, replay, a forged frame not
  moving the window, epoch retention, the hold queue; a four-device group
  adding and removing with every exporter key and safety code agreeing and
  the removed device unable to export or follow, media between members and
  not to a removed one, a lost commit race, a Welcome for another call.
- `deny.toml` ignores RUSTSEC-2026-0387 (crypto-bigint 0.5 timing) with a
  reason: it comes only through the P-256/P-384/k256 code that
  `openmls_rust_crypto` links for other suites, never run by suite 0x0001;
  remove it when that crate moves to elliptic-curve 0.14, and before any
  switch to a NIST suite.

Open items: the exporter output is not in `tests/vectors.json` (MLS group
secrets are random; RFC 9420 vectors run in `openmls`' CI, D§11.2); the
`wasm-bindgen-test` run of the vectors in headless Chrome comes with E-4;
the stamped `user_id` of a guest's media is assumed to be `guest:<id>`
(`Identity::media_user_id`) and E-2 must confirm it; `audio_sample_rate`
is not in the D§4.3 metadata, so the relay could change it unnoticed (an
owner call before `parla-m1` ships); the MLS group secrets sit in
`openmls`' in-memory storage, which does not zeroise on drop (our own
keys do).

## 2026-11-27, stage C-3: the call guest join page (spec 8.6.7, 8.6.10)

The browser part of C-3: the page `<public_url>/call/<code>` serves, its
bundle and its embedding. No end-to-end encryption (stage C-E).

- **Bundle** `apps/call-guest` (crate `parla_guest_page`, its own workspace
  and lockfile, excluded from the server workspace, nothing from `crates/`).
  On wasm32 it uses `videocall-client =6.0.1`, the published release on
  `videocall-types =8.0.0` (6.0.0 on 7.0.0 until 2026-11-29; the wire format
  is the same), with `videocall-transport =0.2.4` and `wasm-bindgen =0.2.130`
  pinned to match.
  The library also loads three workers that are not in that crate: the NetEq
  audio worker (`neteq`), the WebCodecs decoder worker (`videocall-codecs`)
  and the microphone encoder worklet (`videocall-mic-encoder`, not on
  crates.io). They are built from the upstream git commit of tag
  `videocall-client-v6.0.1` (`8011b395d598a78c14efe791190aa906ae675c17`,
  fetched by commit and checked), with upstream's lockfile plus three patch
  bumps for advisories fixed since (anyhow 1.0.105, crossbeam-epoch 0.9.21,
  spin 0.9.9). Upstream's capture polyfill (`track-processor.js`) is copied
  from the same commit. Upstream's page also polyfills
  `MediaStreamTrackGenerator`; ours does not, as nothing in the library
  version we use creates one (audio plays through the NetEq worker, video is
  drawn on a canvas), and the smoke test fails if anything does.
- **Logic on the host.** `model.rs` is the guest flow as a state machine
  (name check, entry, socket frames and close codes, transport fallback
  WebTransport then WebSocket one at a time because the relay keeps one
  session per device, fresh tickets by reopening the guest socket after a
  drop, at most three times, toggles, leave), `support.rs` the browser
  verdict (WebCodecs, audio worklet, WebAssembly, getUserMedia, WebSocket,
  and a native `MediaStreamTrackProcessor` on the page or in a worker, probed
  through the polyfill's worker; Firefox fails the last), `strings.rs` every
  sentence. `web/` (wasm only) carries out the effects with `web-sys`:
  `fetch` with `credentials: omit`, the guest socket, a microphone and camera
  check with a level meter, one `VideoCallClient` per attempt with
  `enable_e2ee: false`, remote tiles on canvases with names from the
  participant list, mute, camera and leave. A one-second refresh runs only
  in the call, as upstream's page does.
- **Build task** `mise run server:guest-page` (`scripts/server/guest-page.sh`):
  wasm-bindgen CLI 0.2.130 from mise (`github:wasm-bindgen/wasm-bindgen`),
  cargo deny of the page and of each worker against
  `apps/call-guest/deny.toml` (the server's rules plus RUSTSEC-2023-0071,
  `rsa`, accepted: upstream's RSA key exchange is off and never runs),
  release builds, content-hashed assets, `dist/` written atomically (about
  3 MB).
- **Server.** Feature `guest-page` of `parla_server`; `build.rs` lists
  `dist/` for `include_bytes!` and fails with a hint when it is missing.
  `Config::guest_page` (the embedded page by default, `None` without the
  feature; tests and embedders may pass their own). Routes
  (`core/src/guest_page.rs`): `GET /call/{code}` (shape-checked, `no-store`),
  `/call/assets/{file}` (immutable for a year) and the two root files the
  library fetches by fixed path, `/mic_encoder_worklet.js` and
  `/mic_encoder_bg.wasm` (`no-cache`, `ETag`, `304`). CSP: `default-src
  'none'`, scripts from self plus `wasm-unsafe-eval` and `blob:` (the
  library's PCM worklet), no inline script, `connect-src` limited to the
  guest routes, the media paths (WebSocket and the relay's WebTransport
  origin, `Relay::webtransport_base`) and the page's assets, never the whole
  origin; `frame-ancestors`, `form-action`, `base-uri` none; no cookie set.
- **Without the page guest links are off** (decision, S 8.6.10): no
  `call_guests` capability, `422 unsupported` on creating, listing and
  revoking links and on guest entry and socket, and `/call/<code>` answers
  `404` with "Guest links are not available on this server". Admit, deny and
  remove still only need the relay. `server:conformance` builds without the
  feature, so its two guest checks are skipped there.
- **Tests.** `apps/server/tests/calls_guest_page.rs` (a small bundle passed
  through the config): page headers and CSP, assets and root files with
  their caching and `304`, unknown assets and malformed codes `404`, the
  path prefix, and guest links off without a page; with the feature, the
  embedded bundle served whole. `calls_guests.rs` now gives its servers a
  page. Seen failing first (missing module and config field). Host tests of
  the page: `apps/call-guest/tests/model.rs`, 22 tests, seen failing first.
- **Open items.** The page was not run in a browser here (owner smoke test
  in Chrome). Reconnection after a media drop asks for fresh tickets three
  times, then gives up. No screen sharing from guests on the page yet (the
  right exists). The root files clash with a reverse proxy that forwards only
  the prefix. Spanish and Catalan strings of the page, and E2EE (C-E).

Closed on 2026-11-27 (follow-up to C-4):

- WebTransport is tested end to end. `calls` has a test-only trust hook
  (`Link::connect_trusting` and `RelayCall::join_trusting`, compiled under
  `cfg(test)` or the `test-support` feature; the app keeps the system roots)
  that pins one certificate in DER, with `RelayCall::transport` (same
  feature) reporting which way a call came in. `relay::wt_tests` starts a
  WebTransport relay in the test (web-transport-quinn 0.14 over a
  self-signed `rcgen` certificate) that reads the ticket from the
  connection's first stream as `apps/server/src/media/wt.rs` does, and two
  engines hear each other over it; a forged ticket is refused before media.
  `server_e2e::two_members_hear_each_other_through_the_servers_webtransport`
  does the same against the real binary with `media.webtransport_listen` and
  `media.tls_*` pointed at a certificate made in the test, and asserts both
  engines came in over WebTransport, not the WebSocket fallback.
- That found a client bug: the first heartbeat goes as a datagram on
  WebTransport and could overtake the ticket's stream, so the relay read the
  heartbeat as the ticket and closed with 4020. The engine now sends nothing
  (no heartbeat, no audio) until the relay answers with the connection's
  session id; WS ordering had hidden it until then.
- A 4010 ("going away", a server restart or drain) now rejoins with fresh
  tickets instead of ending the call. `domain::RelayCallJoin` carries
  `reconnect_close_codes` (the provider fills them from its protocol; the
  native provider uses `CLOSE_GOING_AWAY`), and the engine treats those
  codes as a dropped connection. Every other application close stays final.
  Tested against the fake relay (`a_going_away_close_rejoins_with_a_fresh_join`)
  plus unit tests of the decision and of the provider's mapping.
- Tests: `relay::wt_tests` (2), the 4010 fake-relay test, the WebTransport
  e2e; `cargo fmt --all --check`, clippy with `-D warnings` (with and
  without `test-support`), nextest for `calls`, `domain` and `native`
  (731 tests) and `cargo deny check` all pass.

Still open: video and screen (C-5); end-to-end encryption (C-E); the
guest-page interop run (S 8.6.12) once the guest page plays audio.

## 2026-11-27, desktop video pipeline (C-5 groundwork)

Sans-network video for the desktop client, in a new `crates/desktop/calls/src/video/`
module, mirroring the audio pipeline's shape (one media thread, traits for
tests, bounded queues, packets in and out by callback). Nothing is wired to
the call, the domain types, the native provider or the audio coder's
`call.rs`/`call_manager`; the C-4 transport can push packets in and forward
the out callback.

What was built:

- `frame.rs`: packed I420 frames with size validation, luma PSNR, and the
  BT.601 limited-range I420 to BGRA conversion GPUI paints.
- `source.rs`: the `VideoSource` trait, the deterministic colour-bar test
  pattern with a moving square, and a paced `SyntheticSource` (the only
  source that owns a clock; it stops on drop).
- `codec.rs`: a VP9 encoder wrapper (bitrate, keyframe interval, force
  keyframe, quantizer window, `cpu_used` realtime speed) and a libvpx VP9
  decoder wrapper, plus camera and screen profiles (screen: 10 fps, higher
  resolution, finer quantizer window, rare keyframes).
- `packet.rs`: the exact `videocall-types` 7.0.0 video layout upstream uses:
  one `MediaPacket` per encoded frame, `frame_type` `"key"`/`"delta"`,
  microsecond `timestamp`, `video_metadata.sequence`, codec
  `VP9_PROFILE0_LEVEL10_8BIT`, `VIDEO` or `SCREEN`; plus the keyframe request
  packet. Upstream does not fragment a frame (the browser falls back from a
  datagram to a reliable stream), so we keep one frame in one packet; a test
  holds that shape with a 600 KB keyframe.
- `jitter.rs`: per-stream reorder window of one frame, immediate keyframe
  playout, gap/overflow resets that request a keyframe instead of decoding a
  delta against a missing reference, bounded at 12 frames.
- `rate.rs`: `videocall-rate-control`'s tier ladder, one step down on the
  relay's `CONGESTION` packet, one step up per 4 s climb interval, capped by
  the maximum.
- `pipeline.rs`: the `parla-video` thread. Source queue is 3 frames with
  drop-oldest; the received-packet queue is 128 with counted drop-oldest;
  decoded frames go to a `VideoSink` per `StreamKey` (sender and
  camera/screen); keyframe requests leave as
  `OutgoingVideo::KeyframeRequest`; `stop`, `stop_within` and `Drop` join or
  detach like the audio pipeline.

Tests (28 in `video/tests.rs` plus 11 module unit tests: jitter 6, rate 2,
pipeline 2, vpx 1): I420 to BGRA known colours, encode/decode of the pattern
at PSNR >= 28 dB, forced keyframes, garbage decode, the memory-limit refusal
and that a refused decoder recovers, a zero limit meaning no cap, packet round
trip for both frame types and screen, large frame stays one packet, keyframe
request target, tier step down and climb, reorder, loss to keyframe request,
duplicate/late/overflow, capture queue drop-oldest, encode-to-packets,
packets-to-sink with PSNR, screen packets, congestion lowering the encoder
target, start/stop and drop joining, and the packet queue never blocking.

Decisions:

- Encoder: `videocall-codecs` 0.1.18 pure-Rust VP9. It is upstream's default
  native backend and its bitstream is validated against libvpx, so no C
  encoder is needed.
- Decoder: libvpx 1.17.0 through `env-libvpx-sys` 5.1.3 with `generate`, the
  bindings upstream's `videocall-codecs` itself uses, driven synchronously by
  `video/vpx.rs`. That wrapper is the minimal `unsafe`
  (`vpx_codec_dec_init_ver`, `vpx_codec_decode`, `vpx_codec_get_frame`,
  `vpx_codec_destroy`) plus a stream-size check through
  `vpx_codec_peek_stream_info` that refuses a packet over the memory budget
  before libvpx allocates for it, and a context rebuild after any error.
  `videocall-codecs`' `NativeDecoder` was rejected: it owns a printing worker
  thread and reports frames only through a callback, so a decode cannot return
  its frame to the pipeline thread. `videocall-codecs`' pure-Rust decoder was
  rejected because it decodes only that encoder's subset, not arbitrary
  browser VP9. `sk-vpx-sys` (the previous choice) was rejected on supply-chain
  grounds: published 11 days ago, 231 downloads, one owner, vendored C.
- libvpx is not vendored: `mise run deps:libvpx` downloads the pinned
  `libvpx-1.17.0.tar.gz` (sha256
  `7f98aae5c52c46e85b7b26feabcab9b1554605e771bd1df1d6e6a00ee22fa8ed`),
  checks the hash, configures a static VP9 build
  (`--disable-examples --disable-tools --disable-docs --disable-unit-tests
  --enable-vp9 --enable-pic --enable-static --disable-shared`) and installs it
  into `~/.cache/parla/libvpx-1.17.0-<os>-<arch>`, outside the repo; a second
  run is a no-op. On macOS the task patches libvpx's configure (both the
  `arm*-darwin-*` sysroot case and the `darwin` toolchain case) because
  upstream builds iPhoneOS objects that do not link into a macOS app; NEON
  intrinsics stay on. On x86_64 without nasm or yasm it builds the C-only
  generic target instead. `scripts/libvpx-env.sh`, sourced from `mise.toml`'s
  `[env]`, exports `VPX_LIB_DIR`, `VPX_INCLUDE_DIR`, `VPX_STATIC=1` and
  `VPX_VERSION` only when the prefix exists; outside mise, source it before
  `cargo`. Licence BSD-3-Clause plus the WebM PATENTS grant; `cargo deny check`
  passes.
- Feature gate: the module and `videocall-codecs`, `env-libvpx-sys` and
  `videocall-rate-control` are behind the `calls` crate's `video` feature,
  off by default, so `cargo build -p parla` needs no libvpx. `mise run
  test:video` builds the library when missing and runs
  `cargo nextest run -p calls --features video` (39 video tests; the default
  run has 125 and passes). `videocall-types` and `protobuf` stay
  unconditional for the audio coder, so `crates/desktop/calls/Cargo.toml` allows
  cargo's `unused_dependencies` manifest lint with that reason.
- Verified at the end of the round: `mise run deps:libvpx` twice (the second
  a no-op), `cargo fmt --all --check`, clippy with `-D warnings` both without
  and with `--features video`, nextest both ways, and `cargo deny check`
  (`advisories ok, bans ok, licenses ok, sources ok`).
- `videocall-codecs`' jitter buffer was rejected: it prints on every frame and
  is built around its own decoder thread; the module keeps the audio
  pipeline's small, silent buffer instead.
- The full `videocall-rate-control` viewer-report publisher needs diagnostics
  reports the native client does not send yet; the relay's `CONGESTION` bit
  drives the same AIMD shape over the crate's ladder.

Open items for the wiring task: route inbound packets to exactly one pipeline
per call (a second, encode-only pipeline for a simultaneous screen share must
not decode them twice); decide whether a hung source open needs the audio
pipeline's `begin`/`PendingPipeline` split (a real camera can hang, the
synthetic source cannot); turn an incoming keyframe request into
`VideoPipeline::force_keyframe` at the transport; feed the real capture clock
into `I420Frame::timestamp_us` (the test pattern's clock is synthetic); and
keep a keyframe under the relay's 1 MiB packet limit (a server default), since
the wire format has no fragmentation and upstream has the same constraint.
The 48 MB decoder budget is an estimate of twelve I420 frames, so it refuses
a 1440p or larger stream (about 66 MB at 1440p); when screen capture lands,
either raise the budget for a known peer or negotiate the incoming size down.

## 2026-11-27, stage E-4 part one: frame encryption on the guest page

Part one of E-4 in `docs/specs/2026-11-27-call-e2ee-design.md` ("D"):
the library patch of D§8.2 and the page's frame encryption on
`call_crypto`, frames only. Key distribution over the guest socket (D§6.3,
MLS in wasm) is part two, after the server's E-2.

- **The patch** (D§12 question 6: patch files, no fork repository).
  `apps/call-guest/patches/0001-frame-crypto-hook.patch`, one patch over
  the published `videocall-client` 6.0.1 crate. The build task
  (`scripts/server/guest-page.sh`) downloads that crate, checks its
  crates.io checksum, that its `.cargo_vcs_info.json` names the pinned
  upstream commit (`8011b395…`, tag `videocall-client-v6.0.1`) and that its
  `src/` is that commit's `videocall-client/src` byte for byte, unpacks it
  into `apps/call-guest/.upstream/videocall-client`, applies the patches
  with `git apply` (re-done only when the crate or a patch changes), and the
  page's `Cargo.toml` points `[patch.crates-io]` at it (`.upstream` excluded
  from the workspace). The published crate is used rather than the git tree
  because its manifest names crates.io versions; the git tree's path
  dependencies would bring a second `videocall-types`. `--prepare` (task
  `server:guest-page-prepare`) only fetches and patches, for plain cargo
  commands in a fresh checkout. The patch: a `FrameCrypto` trait
  (`seal(sender, &MediaPacket)`, `open(&PacketWrapper, &MediaPacket)`,
  synchronous, errors `Held` and `Refused`) in
  `VideoCallClientOptions::frame_crypto` (none: behaves as upstream with
  `enable_e2ee: false`); `transform_video_chunk`, `transform_screen_chunk`
  and `transform_audio_chunk` seal `MediaPacket.data` after WebCodecs or
  Opus and RED packing and send nothing on a refusal; heartbeats seal an
  empty payload; `peer_decode_manager` parses the `MediaPacket`, opens its
  `data` before sequence tracking, heartbeat flags or any decoder, and a
  frame that does not open is counted and dropped without resetting the
  peer's decoders or deleting the peer (upstream resets or deletes on any
  decode error, which a forged frame must not trigger);
  `VideoCallClient::deliver_media` takes held frames back. RTT probes and
  keyframe requests stay clear (D§4.2). Removed: `crypto/aes.rs`,
  `crypto/rsa.rs`, the `RSA_PUB_KEY`/`AES_KEY` handling (now ignored and
  never creating a peer), `enable_e2ee`, and the `rsa`, `aes` and `cbc`
  dependencies; `deny.toml` drops its RUSTSEC-2023-0071 exception.
- **The page** (`apps/call-guest/src/e2ee.rs`, host code): `FrameKeys`
  implements the hook on `call_crypto` (path dependency, Apache-2.0 OR MIT):
  `clear_fields` maps a parsed `MediaPacket` and the stamped sender to the
  `parla-m1` metadata (refusing metadata of another media type, which the
  encoding would not cover, a codec above 255 and counts above `u16`); the
  send key of each stream from the epoch (`EpochKeys::take_sender`, so a
  counter never runs twice under a KID), replaced at once on a new epoch;
  `KeyStore` for receiving (current plus previous epoch for 5 s, replay
  window); `PendingQueue` holds frames with no key yet and `install` hands
  them back. One `FrameKeys` per call, held by the page and not by a media
  attempt: the model reconnects (transport fallback, fresh tickets) by
  disconnecting and connecting the media again, and a new `FrameKeys` per
  attempt would restart the send counters of the same epoch at 0 and reuse
  nonces (D§4.5). It is cleared when the call ends (`Phase::Done`) and
  refuses any epoch after that. Keys come from a `KeySource`: `NoKeys` in the shipped page,
  `StaticTestKeys` (a fixed test base key) under `cfg(test)` only.
  `FRAME_ENCRYPTION = false` ("until key distribution lands") keeps the
  hook off in the shipped page, so the C-3 page works as before; on, with
  `NoKeys`, it sends and plays nothing (no clear fallback, D§11.4).
  `deny.toml` gains `call_crypto`'s RUSTSEC-2026-0387 exception (the same
  as the client workspace's).
- **Tests.** `tests/frames.rs` (host, seen failing first on the missing
  module): packets sealed by one device, carried as protobuf, open
  identical on another (audio, RED, video key and delta, heartbeat); each
  tampered clear field (frame type, timestamp, duration, sequence, codec,
  media type, foreign metadata, a ciphertext bit, heartbeat flag, audio
  format) fails and does not move the replay window; a restamped sender, a
  sender sealing as someone else, its own frames and another base key fail;
  replays fail; without keys nothing is sealed and frames are held, then
  dropped after 1 s; held frames come back in order when their epoch
  arrives; a new epoch replaces the send keys, keeps the old receive keys
  5 s, refuses a stale epoch; hang-up clears. `tests/vectors.rs` checks
  `crates/core/call_crypto/tests/vectors.json` (KIDs, metadata, keys, salts, frames,
  safety codes) from this crate's build, and opens each frame case through
  the page's glue from a rebuilt `MediaPacket`; it is a `wasm-bindgen-test`
  on wasm32 too.
- **Build.** `mise run server:guest-page` unchanged in use; every cargo
  command of the script that builds or edits a lockfile goes through
  `$CARGO` (the workers' `cargo update` pins too), so a wrapper that
  serialises builds can stand in. Bundle, release, page module
  (`parla_guest_page_bg.wasm`): before 1,200,366 bytes raw / 383,980 gzip
  -9 / 297,765 brotli; after 1,061,818 / 337,347 / 262,667 (dist 2,884 KB
  to 2,744 KB). Smaller because `rsa` and its bignum code are gone, and
  with the hook off the linker drops the unreached `call_crypto` code; the
  size with the hook on is measured in part two, with MLS.
- **Not run: the browser.** `wasm-bindgen-test` of `tests/vectors.rs` in
  headless Chrome was not run here: Chrome is not installed on the build
  machine, mise has `chromedriver` but no Chrome, and fetching Chrome for
  Testing was not allowed in this session. The test compiles for wasm32
  (clippy of all targets) and runs on the host; in a browser it runs with
  the `wasm-bindgen-test-runner` that mise's wasm-bindgen 0.2.130 install
  ships, a `chromedriver` of the browser's version and
  `CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner`.
- **Open items.** Part two: MLS (`CallGroup`) in the page and the guest
  socket frames of D§6.3 once E-2 lands, a `KeySource` fed from them,
  `FRAME_ENCRYPTION` on, the hold queue's one armed deadline
  (`FrameKeys::next_deadline`; today expiry runs only on the next frame),
  the safety code and fingerprint UI, processor numbers. The patch keeps
  the library's `FrameCryptoError::Held` path but nothing calls
  `deliver_media` with keys yet. `audio_sample_rate` stays outside the
  authenticated metadata (E-1's open item); packets that carry metadata of
  another media type are refused, so the desktop client (E-3) must not
  send any. The hook rebuilds the clear fields from the parsed
  `MediaPacket` and trusts `PacketWrapper.user_id` as the stamped sender,
  as D§4.3 says; E-2 must confirm the relay stamps guests as `guest:<id>`.
  Offering the hook upstream (D§12 question 6) is the owner's call.

## 2026-11-28, stage C-5b: macOS camera and screen capture

Real capture sources for the desktop video pipeline, in a new
`crates/desktop/calls/src/video/capture/` module (the `video` feature; macOS only,
every entry point returns `VideoError::Unsupported` elsewhere). Nothing is
wired to the relay call or the UI (stage C-5c does that).

What was built:

- `capture/convert.rs` (pure, every OS): NV12 to I420 (video range copied,
  full range rescaled through two stack lookup tables), BGRA to I420 (BT.601
  limited range, chroma averaged per 2x2 block), both into a caller buffer,
  honouring strides and cropping an odd source; `fit_within` (keep aspect,
  never upscale, even, at least 2x2); `choose_format` (reaches the frame
  rate with 0.5 fps slack for 29.97, then the smallest width+height
  distance, then the larger frame).
- `capture/mod.rs`: `Permission` (granted, denied, restricted, not
  determined, unsupported), `CaptureEvent` (disconnected, failed),
  `CameraRequest` (default 1280x720 at 30), `ScreenRequest` (the screen
  profile: 10 fps, 1920x1080 box, own windows excluded, cursor shown),
  camera and shareable-content listing, `CameraSource` / `ScreenSource`
  (both `VideoSource`) with `begin` returning a `Pending` handle resolved on
  an open thread, and `clock_us` (CMTime value/timescale to microseconds in
  i128).
- `capture/macos/camera.rs`: AVFoundation through `objc2-av-foundation`.
  Discovery of built-in and external cameras (the deprecated
  `ExternalUnknown` alias, because `AVCaptureDeviceTypeExternal` is a
  macOS 14 strong symbol that would stop the app launching on 13), default
  first; permission query and request; open on `parla-camera-open`
  (asks for permission there when not determined); format chosen by
  `choose_format`, frame duration taken from the format's own range when the
  request is outside it; output asks for NV12 video range at the format's
  even size, `alwaysDiscardsLateVideoFrames`; the configuration runs inside
  `objc2::exception::catch` so a refused format is an error, not an abort;
  `startRunning`/`stopRunning` on the session's own serial queue, never on
  the caller; disconnect and runtime-error notifications become events.
- `capture/macos/screen.rs`: ScreenCaptureKit through
  `objc2-screen-capture-kit` (macOS 12.3+ checked with `available!`).
  Shareable content (displays in pixels from the display mode, on-screen
  normal-layer windows, our pid excluded unless asked); a display filter
  excluding our application, or a desktop-independent window filter (our
  own window refused unless asked); size from the display mode or, on
  macOS 14, `infoForFilter`'s content rect times its pixel scale, fitted
  into the box; BGRA at `minimumFrameInterval` 1/fps, queue depth 3; start
  and stop are asynchronous; `didStopWithError` becomes an event.
- `capture/macos/mod.rs`: the shared `FrameSlot` the delegates feed (an
  active flag, the `FrameTx` behind a short mutex, a converter call into one
  new frame buffer, presentation timestamps from the capture clock with a
  monotonic fallback) and the pixel-buffer conversion (read-only lock,
  NV12 either range or BGRA). `VideoError::PermissionDenied` is new, so the
  UI can tell a refused permission from a device failure.

Tests: 15 headless in `capture/tests.rs` (BGRA known colours and a round
trip through the paint conversion, chroma averaging with stride, cropping
and short buffers, NV12 deinterleave with strides, full-range rescale,
bad sizes, a valid I420 result, `fit_within`, three `choose_format` cases,
request defaults, `clock_us`, and on macOS that both permission preflights
answer without prompting; elsewhere that every entry point is
Unsupported). Four `#[ignore]`d hardware tests: list cameras with stable
ids, camera open-capture-close through a real `VideoPipeline` with
increasing capture timestamps, list displays and windows without our own,
and screen open-capture-close. Run them from a terminal that holds Camera
and Screen Recording permission:
`cargo nextest run -p calls --features video --run-ignored ignored-only -E 'test(capture::)'`
(after `. scripts/libvpx-env.sh`). Written first and seen failing against
stub converters (11 failed, the bad-size test passed by accident) and a
stub backend (the permission test).

Decisions:

- Camera output is NV12 video range (cheap, the camera's native layout);
  the screen asks for BGRA and converts here, because ScreenCaptureKit's
  YCbCr output uses BT.709 by default and the pipeline paints BT.601.
- One frame buffer is allocated per frame (it moves into the pipeline's
  queue, so it cannot be reused without a pool shared with the encoder);
  nothing else allocates on the capture queue.
- `objc2` gains the `exception` feature for that one catch.
- Info.plist: the camera string exists; macOS has no usage-description key
  for screen recording (its prompt is the system's own), so
  `apps/desktop/macos` needs no change.

Open items: the camera's YCbCr matrix is not read from the pixel buffer's
attachments (an HD camera tags BT.709, the pipeline assumes BT.601: a slight
colour shift until the matrix is honoured); a screen permission granted
while Parla runs applies after a restart (macOS behaviour; the UI should
say so); the decoder's 48 MB budget still refuses a peer's 1440p share; the
hardware tests have not been run on this headless build machine.

## 2026-11-28, stage C-5c: video and screen sharing in desktop relay calls (spec 8.6.10)

Client side only; the relay is unchanged. Wires the C-5a pipeline and the
C-5b capture sources into `RelayCall` and the app, behind the `video`
features (off by default).

What was built:

- `calls::frames` (always compiled, so the app's tiles build without
  libvpx): `VideoKind`, `TileKey`, `LocalVideoState`, `VideoFrame` (BGRA)
  and `VideoFrames`, one latest-frame slot per tile (at most 24), filled only
  for tiles the window marks visible, a newer frame replacing an unread one,
  one coalesced wake-up on a one-slot channel per batch.
- `calls::relay::packet`: heartbeats carry `video_enabled` and
  `screen_enabled` (`Sending`); `VIDEO`/`SCREEN` packets and keyframe
  requests are read; `keyframe_request(target)` puts the target in the media
  packet's `user_id` and leaves the wrapper's empty (the C-5a
  `encode_keyframe_request` names the target on the wrapper too, which the
  relay's filter drops as spoofed).
- `calls::relay::video` (`Video`, owned by the engine thread): an
  encode-only `VideoPipeline` each for the camera and the screen (started on
  a short-lived thread, since a camera open may hang, with a generation
  counter so a stale start is stopped), and one receive pipeline (an idle
  source, a 16x16 encoder that never encodes) that owns every remote stream's
  decoder: each inbound packet has one owner. Frames go out one per packet
  (WebTransport one-way streams, WebSocket messages on the fallback); a
  frame over 1,000,000 bytes is dropped, the encoder steps down and the next
  frame is a keyframe. A lost frame asks its sender for a keyframe, held to
  one every 550 ms (the relay passes two a second); a request for us, a
  `PARTICIPANT_JOINED` and a new session id force a keyframe. Remote streams
  appear on their first packet or a heartbeat flag and go on the flag, a
  leave or the end of the call (`CallEvent::VideoStream`); local starts and
  stops are `CallEvent::LocalVideo`. Congestion steps the video encoders
  first and audio only when no video runs or every encoder reported its
  lowest rung (`VideoPipeline::at_floor`). The relay's per-sender limit is
  split (48 kbit/s for audio; camera or screen alone take the rest, both
  two fifths and three fifths), re-split on every start, stop and rejoin.
  Without the feature the type keeps the slots and does nothing.
- `video::pipeline`: `start_with_preview` (a sink that sees each captured
  frame: the self view), `at_floor`, `StatsReader`.
- `RelayCall::frames`, `set_video(kind, Option<VideoInput>)` (feature
  `video`), `relay::VIDEO`; test-support `test_video`, `video_bitrate_kbps`,
  `audio_bps`. `VideoInput` carries an opener run on the engine's open
  thread that returns the source and its frame size (the encoder is made for
  what the device delivers): `test_pattern`, `default_camera` (C-5b's
  `CameraSource::begin` with the camera request, waited on that thread) and
  `main_display` (`shareable_content` without our windows, the display whose
  id is `CGMainDisplayID`, the screen request). Capture events after the
  open stop that encoder and report `LocalVideo::Failed`; a
  `PermissionDenied` open is `LocalVideoState::Denied`.
- `domain`: `CallMedia`, `CallMediaAnswer` and
  `ChatProvider::set_call_media(c, call, media, on)` (default unsupported);
  `FakeProvider` logs `Call::SetCallMedia` and answers `Full` for media set
  with `set_call_media_full`.
- `native` provider: `set_call_media` sends `PUT /calls/{id}/state`
  (`map::call_media_state` sets only that flag; path `paths::call_state`),
  and a `409` (through the new `Api::put_json_or_conflict`) is `Full`.
  Changes go out one at a time, at least 550 ms apart: the server drops a
  flag change within 500 ms of the previous one silently (the e2e test
  caught a camera that stayed on for the server after a quick off).
  Documented in P§9.5 and `docs/providers/native/desktop-client.md`.
- `parla`: feature `video` (= `calls/video`). `NativeHandle` gains `video`,
  `frames`, `set_video`; `call_manager::video_source` is the one marked place
  the app picks the source: the default camera and the main display on
  macOS, the synthetic pattern elsewhere. A denied permission is a refusal
  that says where to allow it, and for the screen that macOS applies the
  grant after a restart (C-5b's open item). `CallManager::toggle_camera` and
  `toggle_screen` ask the provider (`Asking`), then the engine (`Starting`),
  `On` on `LocalVideo::On`; off stops and tells the provider; `Full` and a
  failed start are refusals with their reason; `video_stage` lists the tiles
  (remote cameras named from the members, the speaking ring, the self view,
  the first shared screen) and `tile_key` maps a tile to its slot.
  `call_video::CallVideoView` (its own entity under the call bar) marks the
  shown tiles visible, takes their frames on the wake-up, turns each buffer
  into the tile's image without a copy and drops the replaced image from the
  atlas at the next paint.
- `components`: the call bar's camera and screen buttons (`VideoControls`,
  `VideoControl::{Off, Starting, On, Refused}`; a refusal shows its reason;
  no buttons without video; events `ToggleCamera`, `ToggleScreen`) and
  `video_stage` (up to nine camera tiles, speakers kept in view, the self
  view always; a shared screen in a large view with up to four tiles under
  it; initials until a tile's first frame; `frame_image`). Tokens
  `layout.video-tile`, `video-tile-width`, `video-stage`. Strings in en, es
  and ca. Scenarios `call_video_grid` and `call_video_screen`.

Tests: relay fake (two engines see each other's camera and screen as
decoded frames, a hidden tile gets none, heartbeat flags, off and leave
remove the tiles; two lost deltas make the receiver ask the sender, which
answers with a keyframe; congestion lowers the camera and keeps audio until
video is at its floor), packet layout of the new packets, the bitrate split,
the frame slots; `FakeProvider` call media; the call bar's buttons (states,
refusal note, events, none without video) and the video stage (caps, strip,
visible ids, painted with and without a frame); `call_manager` (no buttons
without video, the provider asked before the engine, on and off, a full
call refusing the screen with its reason, a failed camera, remote streams as
named tiles and the stage view taking frames only for shown tiles); and
`server_e2e::two_members_see_each_others_video_through_the_servers_relay`
against the real binary with the cap at one camera: `409` for the second
camera, then (with `calls/video`) each member's synthetic camera or screen
decoded by the other.

Decisions: the keyframe request is built in `relay::packet`, not with the
C-5a helper (see above); the receive pipeline reuses `VideoPipeline` with an
idle source instead of a new receive-only type, so `video/` changed only by
the preview sink, `at_floor` and `StatsReader`; the stage is its own view so
a frame never repaints the shell; streams appear on their first packet as
well as the heartbeat, since a heartbeat may come up to five seconds late.

Open items: no camera or display picker yet (default camera, main
display); the receive
pipeline keeps a stream's decoder after the sender leaves (bounded at 24 by
the pipeline); only the first shared screen is shown when two run; the
decoder's 48 MB budget still refuses streams above 1080p; the real camera
and screen were not opened on this headless build machine (C-5b's hardware
tests, then a call between two machines, are the owner's smoke test); site
docs wait until the feature is on by default.

## 2026-11-28, stage E-3 part one: frame encryption in desktop relay calls

Part one of E-3 in `docs/specs/2026-11-27-call-e2ee-design.md` ("D"):
frames only, client side. Key distribution (MLS over the event socket) is
part two, after the server's E-2. The server, the protocol and `domain` are
unchanged: the join carries nothing new until E-2 defines it, and the key
seam lives on `RelayCall`.

- **`calls::relay::e2ee`**, on `parla_call_crypto` (now a dependency of
  `calls`), mirroring the guest page's `apps/call-guest/src/e2ee.rs` so
  both seal and open the same bytes: `clear_fields` maps a parsed
  `MediaPacket` and the stamped sender to the `parla-m1` metadata exactly as
  the page does (refusing another type's metadata, a codec above 255,
  counts above `u16`). Sending: a `Sealer` per stream seals
  `MediaPacket.data` in place in the packetiser and counts what it could not
  seal; a new epoch's `SenderKey` reaches it through that stream's
  `KeySlot`, a single-slot swap of one `AtomicPtr` (no lock, no queue,
  D§10.1). Each key has one owner at a time: the slot or one sealer. A
  sealer that stops (a camera restart) gives its key back to an empty slot,
  so the next encoder goes on with the counter; a key given back older than
  the sealer's is dropped, never used. Receiving: `CallKeys` (engine thread)
  holds the `KeyStore` (current and previous epoch for 5 s, replay windows)
  and a `PendingQueue` of raw packets for an epoch not yet installed;
  `install` refuses an epoch not newer than the current one and any epoch
  after hang-up (both would restart a counter); released frames are opened
  again once, and dropped if their epoch is still missing (no second hold).
  The stamped `MediaPacket.user_id`, when present, must equal the wrapper's
  (the video side reads the former). `FrameCounters`: sealed, unsealed,
  opened, refused, held, expired, read with `RelayCall::frame_counts`.
- **Where it sits.** Audio and heartbeats are sealed in `relay::packet`
  on the engine thread, where they are numbered, timestamped and stamped
  (the media thread only hands over Opus frames, and the sequence must stay
  gapless across mutes and the wait for the relay's session id); camera and
  screen frames are packetised and sealed in the encoder's output callback
  on the video worker thread (`Msg::Encoded` now carries wire bytes, so the
  engine only checks the size). A heartbeat seals an empty payload. Received
  `AUDIO`, `VIDEO`, `SCREEN` and `HEARTBEAT` packets are opened in
  `packet::parse_with` right after the `MediaPacket` parses, before the
  audio jitter stream or the video receive pipeline (`video::decode_media`
  takes the opened packet); one that does not open is `Inbound::Other`:
  dropped and counted, no decoder reset, no roster change, heartbeat flags
  ignored. RTT probes, keyframe requests, congestion, meeting and session
  packets stay clear (D§4.2). The key state lives in the engine for the
  whole call, so reconnects (fresh tickets, a WebTransport fallback) keep
  every counter. The engine's one sleep also covers `CallKeys::next_deadline`
  (old epoch keys, held frames); no new timer. Hang-up clears every key and
  held frame.
- **Seam.** `KeySource { next_epoch() }`, polled when the call starts and
  after `RelayCall::keys_changed()` (no polling). `RelayCall::join` uses no
  keys while `FRAME_ENCRYPTION = false` ("until key distribution lands") and
  `NoKeys` once it is on (sends and plays nothing, D§11.4);
  `RelayCall::join_with_keys` turns encryption on with a given source. The
  only source today is `e2ee::test_keys::TestKeys` (a fixed test base key
  per epoch, fed while the call runs), under `cfg(test)` or `test-support`.
- **Tests** (seen failing first: 24 compile errors on the missing
  `join_with_keys`, `keys_changed`, `frame_counts`, `parse_with` and sealing
  packet builders). `relay::e2ee::tests`: `crates/core/call_crypto/tests/vectors.json`
  through the desktop path (the mapping gives each packet's metadata bytes;
  the packetisers' `Sealer` at each frame case's counter gives its KID and
  ciphertext byte for byte; the frame, wrapped, stamped and re-encoded like
  the relay does, opens through `parse_with`); the desktop packets carry only
  their own type's metadata; no key, no seal; the slot's ownership rules and
  a counter handed from a stopped encoder to the next; each tampered clear
  field, a restamped sender, disagreeing stamps, plain media, own key and an
  outsider all refused without moving the replay window; replays; an unknown
  epoch held, released in order, dropped at its deadline; the previous epoch
  opening for 5 s, then its keys deleted at the deadline; stale epochs and
  source order. `relay::call_tests::encrypted` (two engines on the fake
  relay with the test source): audio and heartbeats round trip and every
  packet the relay saw is an SFrame frame under the sender's stream KID,
  counters from 0 up by one; a tampered sequence, a restamp as another
  member and replayed packets are refused and counted, Alice stays in the
  call and her frames open again at once; an epoch Alice enters first is
  held by Bob and opened when his arrives, then Bob first to the next epoch
  still opens Alice's old one; counters go on across a dropped connection
  (Bob's replay window would refuse a restart); with `NoKeys` nothing is
  sent; with `video`, camera and screen decode on the other side under their
  own KIDs, a new epoch reaches the encoder threads, and a camera restart
  never repeats a (KID, counter). The plaintext tests (frame encryption off)
  are unchanged and green.
- **Cost** (`seal_and_open_cost_per_frame`, printed, not asserted; this
  machine, a test build with the crypto crates at `opt-level = 3` through
  `--config` and the rest unoptimised, including the test's own relay
  stamping in the seal loop, so an upper bound): audio frame of 100 bytes
  9.1 us to packetise and seal, 8.5 us to parse and open; 8 KB video delta
  78 / 67 us; 100 KB key frame 761 / 756 us. Plain test build: 87 / 66 us,
  1.5 / 1.9 ms, 22 / 27 ms (AES-GCM unoptimised; not representative).
  Against C§9's `call.native` (6 % of one core, audio-only): a 5-person
  call is 50 frames a second sealed and 200 opened, about 2.2 ms a second at
  the upper bound, 0.2 % of a core. Video, 9 senders at 2.5 Mbit/s (3 MB/s)
  received: about 23 ms a second at the upper bound, 2.3 % of a core; the
  release build with hardware AES is expected well under D§10.3's estimate.
  `mise run test:perf` and the `call.native` scenario were not run (not in
  this brief's verification; the app does not encrypt yet).
- Decisions: audio is sealed on the engine thread, not the media thread
  (D§10.1 says the media thread): the engine is the audio packetiser and
  owns the sequence; moving numbering to the media thread would put gaps in
  it at every mute. The slot is a few lines of `unsafe` (`AtomicPtr` with
  `Box::into_raw`/`from_raw`) rather than a new dependency. A camera
  restart may drop a few frames until the old encoder hands its key on; the
  receiver asks for a keyframe as on any loss. The fake relay's tests count
  frames instead of listening after the first seconds: the tone source's
  processing fades a steady tone (seen at about 0.034 energy against the
  0.05 threshold), which also makes the existing plaintext reconnect tests
  fail under heavy parallel load (they pass alone and in the crate's run).
- Open items: part two (MLS, a real `KeySource`, `FRAME_ENCRYPTION` on,
  the joining keyframe request of D§5.5, the participant warnings and
  safety code UI, `test:perf`); the stamped identity of media is assumed to
  be `RelayCallJoin::user_id` (the relay's stamping), which E-2 must
  confirm together with the guests' `guest:<id>`; `audio_sample_rate` stays
  outside the metadata (E-1's open item); the browser interop of D§11.3
  (E-5) beyond the shared vectors.

Closed on 2026-11-28 (server fix for that client bug):

- The WebTransport relay read the ticket from one queue that merged one-way
  streams and datagrams, so a datagram sent before the ticket's stream could
  be taken for the ticket and the connection refused with 4020. `Wire` now
  has `ticket()` (default: the first message, which keeps WebSocket and the
  `?ticket=` path as they were); `WtWire` overrides it to read only the first
  one-way stream. It keeps streams and datagrams on separate bounded queues,
  drops datagrams until the ticket is redeemed (the reader discards them, and
  the queue bound caps what can wait), and drains what queued before
  redemption. `TICKET_WAIT` still bounds the wait; both `recv` and `ticket`
  are cancel-safe (`mpsc::recv`, no new timers or polling).
- Test: `calls_media::a_webtransport_datagram_before_the_ticket_does_not_become_it`
  sends more datagrams than the relay holds for a session before the ticket
  stream and one right after it, then asserts the session is admitted (the
  other side hears it join) and media flows on a stream. Seen failing first
  (the join event never arrived; the datagram was read as the ticket).
- Verification: `cargo fmt --all --check`, clippy `--workspace --all-targets
  -- -D warnings`, and the `media|relay|webtransport|call` nextest filter on
  SQLite and PostgreSQL, 39 tests passed on each. The filter over the whole
  workspace was not run: with 20 GB free the build wrapper refuses to link
  all ~146 server test binaries, so the run was restricted to
  `--lib --test calls_media --test calls --test calls_c3a --test
  calls_guests --test calls_guest_page`.
- No protocol change: the ticket is still the connection's first one-way
  stream on WebTransport and the first WebSocket message otherwise.

### C-3 follow-up (2026-11-28): smoke test fixes

Found by a headless Chromium smoke test (now `mise run
server:guest-page-smoke`, outside the default gates: a server with the page
and relay, two guests through Playwright with fake devices, a denied guest,
leave and call end).

- **Remote video was never drawn.** `on_peer_added` fires while the library
  holds its own state, so `set_peer_video_canvas` from inside it failed
  silently and the decoder had no canvas. The tile is made in the callback;
  its canvases are handed over afterwards and on each refresh until the
  library takes them.
- **Wasm paths.** The page's wasm is addressed relative to its module and
  the worker loaders' relative to the worker script (`new URL(.., ..)`), not
  to the page address.
- **No Matomo.** Upstream's `neteq` `web` feature enabled
  `matomo-logger/worker`, whose bridge evaluates a string (refused by the
  CSP) and exists to forward logs to Matomo. The build task drops it from the
  fetched `neteq/Cargo.toml` and fails if "matomo" appears in the bundle.
  Audit of what ships: `videocall-client` 6.0.0 (6.0.1 has the same
  source), `videocall-codecs`,
  `videocall-diagnostics`, `videocall-mic-encoder` and `neteq` have no other
  analytics or outside endpoints; the only fetch is the microphone wasm from
  this server, and diagnostics and health reports (packets to the relay) are
  off in the options. NetEq "telemetry" is local statistics posted to the
  page.
- **Inline style.** The microphone meter set a `style` attribute; it is a
  `<meter>` now, no style attribute.
- **Audio level.** `audio_level_for_peer` is never set in 6.0.0 (nor 6.0.1); the page
  listens to the library's `peer_speaking` events instead (outline and
  `data-level` on the tile). A console logger for the library's `log`
  output: warnings, or debug with `?debug`.
- `strip = false` in the page's release profile (wasm-bindgen needs the
  `target_features` section).
- **Devices before the encoders.** An encoder with no device id never
  starts and nothing retried it; ids exist only once the device list has
  loaded, and only with permission. A guest who skipped the device check
  therefore sent nothing. Now a toggle without an id asks for access, loads
  the list and applies the toggle when it is there. The smoke test has Ben
  join without the check.
- **Speaking events.** The library's event bus drops its oldest events for
  a receiver that falls behind and tells it so; the page's listener stopped
  on that the first time. It goes on now. Those events still reach the page unreliably
  in headless runs (open item), so the smoke test checks audio where it is
  played: the loudest level the remote NetEq worker reports (about 0.75 RMS
  from Chromium's fake microphone).
- **Smoke build.** The smoke task builds the server into its own target
  directory (`server/target/guest-page-smoke`, or `PARLA_SMOKE_TARGET_DIR`),
  optionally under a flock (`PARLA_BUILD_LOCK`), and deletes it afterwards:
  in a target shared with another checkout, cargo had handed back that
  checkout's `parla-server`, with its page. The task checks that the binary
  embeds this `dist`.

## 2026-11-27, stage E-2: the server side of call key distribution

Stage E-2 of `docs/specs/2026-11-27-call-e2ee-design.md` (D). The server is
now the MLS delivery service of RFC 9750: it orders commits and holds no key.
Group state is memory only; the one stored item is each device's public call
identity key (D 6.1 and 7.1).

What was built.

- `core/src/e2ee.rs`: one group per call (random 16-byte group id, epoch 0,
  creator, last 16 commits, roster, pending key packages, byte accounting),
  the compare-and-set on the epoch (409 with the current epoch), the roster,
  the limits of D 6.4, and the two hand-written parsers of D 6.5 on the TLS
  presentation language of RFC 9420: the clear `MLSMessage` header (version 1,
  private wire format 2, group id, epoch, content type commit 3, the three
  private-message vectors and a 16-byte tag) and a KeyPackage's version,
  cipher suite 0x0001, leaf signature key (32 bytes) and basic credential
  identity. No MLS library on the server and no signature check. Pending key
  packages expire by the clock when the next operation reads them (no timer);
  every map and buffer is bounded (4096 groups, 1024 roster entries, 512
  pending per group, 16 commits, 256 MiB of commits and pending together).
- Routes (`core/src/http/calls.rs`, `auth.rs`): `PUT
  /v1/devices/current/call-identity` (once; 409 on a change) and
  `call_identity` in `GET /v1/devices`; `e2ee` on `POST /calls/{id}/join` and
  on `POST /conversations/{c}/calls`, with `join.e2ee` in the answer;
  `POST .../calls/{id}/e2ee/group`, `POST .../e2ee/key-packages` (202, bound to
  `<user>/<device>` and the device's identity key), `POST .../e2ee/commits`
  (204, 409 `detail.epoch`) and `GET .../e2ee/commits?after=` (410 behind the
  last 16). The call roster (`{ user, device, identity_key }`) rides on every
  `Call`, so `call_started`, `call_updated` and `GET /calls/{id}` carry it; a
  device that joins a group without changing the participants causes a
  `call_updated`.
- Frames: ephemeral `call_e2ee_key_package`, `call_e2ee_commit` and
  `call_e2ee_welcome` (P§9.5.3), addressed to the devices' event sockets
  (`Fanout::send_to_devices`); the guest socket gains the incoming
  `key_package` frame, outgoing `e2ee_commit` and `e2ee_welcome`, and `e2ee`
  on `admitted`. A guest's package reaches members only after admission; a
  denied guest never does. Protocol types in `crates/core/protocol/src/calls.rs`,
  `realtime.rs`, `caps.rs` (`call_e2ee`) and `discovery.rs`; the one client
  test literal that built a `Join` (`providers/native/provider/src/map.rs`)
  gained `e2ee: None`.
- Relay (D 9): `media/sframe.rs` checks the RFC 9605 header (config byte, KID
  and counter, shortest encoding, a tag's worth of ciphertext).
  `filter::Dropped::Plain` drops `AUDIO`, `VIDEO`, `SCREEN` and `HEARTBEAT`
  payloads without one, only while the call has a group; frames are otherwise
  forwarded byte for byte. Calls without `e2ee` (and external media servers)
  are unchanged, so the pinned upstream clients keep working.
- Storage: migration 52 adds `devices.call_identity TEXT` to SQLite and
  PostgreSQL (`ADD COLUMN IF NOT EXISTS`). A development token, which has no
  device row, gets one on its first identity registration so its key still
  lives on a device record.
- `docs/providers/native/protocol.md` §9.5.3 (and §9.5.3.1) with every route,
  frame, limit and parser, and `call_e2ee` in the capability registry.
  D§11.1 marks E-2 built.
- Conformance (`conformance/src/checks/e2ee.rs`): `P9.5.3-e2ee-identity`,
  `-group`, `-key-package`, `-commit`, `-welcome`.

Tests and verification.

- `core/src/e2ee.rs` unit tests: both parsers (every refusal), the
  compare-and-set, `Moved`, the 16-commit ring and 410, pending expiry at 60 s
  with the manual clock, every size and suite limit, the creator race, the
  roster order/prune/end and a welcome's targets. `media/sframe.rs` unit tests:
  the four header forms, minimal encodings, a required tag.
- `core/tests/calls_e2ee.rs`: 12 end-to-end tests (identity once and listed,
  group once with the roster on the wire, key package binding and fan-out,
  commit order/409/GET/410, welcomes to named devices only, a participant
  leaving the roster, plain media dropped and SFrame media forwarded over the
  real relay, a guest's package before and after admission including commit
  and welcome frames, a bad guest credential closing with 4003, an external
  media server having no group, and a new call getting a new group).
- Local gates: `cargo fmt --all --check` and `cargo clippy --workspace
  --all-targets -- -D warnings` clean; the full SQLite workspace suite
  (`nextest run --workspace --no-tests=pass`) 1643 passed, 1 skipped. The
  same suite on PostgreSQL (`PARLA_TEST_BACKEND=postgres`, `--no-fail-fast`)
  1643 passed, 1 skipped; the exact command stopped once on the known
  load-sensitive `email_notifications
  the_unsubscribe_link_turns_mail_off_and_nothing_else`, which passes alone
  and in the full rerun. Conformance against a real server: 269 checks, 267
  passed, 2 skipped (one is the opt-in rate-limit exhaustion), 0 MUST
  failed, including the five new ones.
- `cargo deny check` (plain, no build): advisories, bans, licences and
  sources all ok. No dependency was added or changed.

Decisions and deviations.

- The first participant to join with `e2ee` creates the group; `create`,
  `group_id` and `epoch` in the request are hints (the server picks the id, as
  D 5.2 says, and answers the current group/epoch). `POST
  /conversations/{c}/calls` accepts the same `e2ee` object as `/join`, so an
  encrypted call needs no extra round trip; D only names `/join`.
- `GET .../commits?after=E` returns the commits made in epoch `E` and later:
  a device at epoch `E` needs the commit made in `E` to reach `E+1`. The 410
  boundary is `after < oldest kept`.
- `call_e2ee_welcome.epoch` is the epoch the commit was made in, like
  `call_e2ee_commit`; the Welcome's own GroupInfo carries the new epoch.
- The MLS header parser requires private messages and the commit content
  type, the KeyPackage parser basic credentials and MLS suite 0x0001: the
  clients this server has. A future suite is a new route-level string, never
  a downgrade.
- The relay's plain-media drop is gated on the call having a group, not on
  the capability alone, so the existing pinned upstream clients (and the
  E-5 interop relay mode) keep their behaviour; a call that never joins with
  `e2ee` is not encrypted and says so by having no `roster`.
- Identities read at join are the device record's key; a device that
  registers later is updated in every group of the organisation. A member
  device with no key is on the roster with `identity_key` absent ("joining").

Open items: E-3 (desktop client) and E-4 (guest page) consume these routes;
E-5 adds the interoperability test and the security review. The owner
decisions of D§12 are unchanged. A server restart drops every group (accepted
in D§12 question 9); no per-call key state is persisted.

E-2 review fix (2026-11-27): the parsers against RFC 9420 and real openmls.

- Bug fixed: `parse_key_package` read the credential type as one byte;
  RFC 9420 §5.3 defines `uint16 CredentialType` (basic = `0x0001`). It also
  expected a bare KeyPackage, while the clients send an `MLSMessage`
  (`MlsMessageOut::from(key_package)` in `crates/core/call_crypto/src/mls.rs`, wire
  format `mls_key_package` = 5), and the members' `commit_add` needs that
  form, so the server forwards it unchanged. Real openmls packages were
  refused ("malformed"); the hand-built blobs of the unit tests, the
  integration tests and the conformance check shared both mistakes, and all
  three now build the exact RFC framing.
- Checked field by field against the RFC text (rfc-editor.org rfc9420.txt):
  §2.1.2 varints (prefix `11` invalid; minimum encoding, 1/2/4 bytes for 6,
  14, 30 bits; minimums 0/64/16384: matches `Reader::varint`); §6
  `MLSMessage` (`uint16` version, mls10 = 1; `uint16` wire format, IANA
  §17.2: public 1, private 2, welcome 3, group_info 4, key_package 5);
  §6.3 `PrivateMessage` (group_id<V>, uint64 epoch, `uint8` ContentType
  application 1 / proposal 2 / commit 3, authenticated_data<V>,
  encrypted_sender_data<V>, ciphertext<V>: the header parser was already
  right); §6.2 `PublicMessage` (FramedContent: group_id, epoch, Sender,
  authenticated_data, then content_type, so its type sits after the
  sender, unlike the private message: not parsed, see below); §10
  KeyPackage (version, uint16 cipher_suite, init_key<V>, LeafNode,
  extensions<V>, signature<V>; its version equals the MLSMessage's; the leaf
  source MUST be key_package); §7.2 LeafNode (encryption_key<V>,
  signature_key<V>, Credential, Capabilities as five uint16 vectors,
  uint8 LeafNodeSource with Lifetime of two uint64, extensions<V> of
  `{uint16 type, opaque data<V>}`, signature<V>); §5.3 Credential. The key
  package parser now reads all of it to the end: X25519 and Ed25519 keys 32
  bytes (suite 0x0001), basic credential with a non-empty identity, even
  capability lists, leaf source 1, exact extension framing, no trailing
  bytes. Signatures and lifetime stay with the clients (D 6.5).
- Wire format of commits: `call_crypto` creates and joins groups with
  `PURE_CIPHERTEXT_WIRE_FORMAT_POLICY`, so commits are `PrivateMessage`
  (2); the real-commit test confirms it for add, update and remove. D 6.5
  and P say the server reads only the clear header of a private commit, so
  neither call_crypto nor the parser changed; `PublicMessage` stays refused.
  Welcomes are passed on unparsed (D 6.5 names two parsers only).
- `parla_call_crypto` is a dev-dependency of `parla_server` only. This
  worktree's base predates E-1, so `call_crypto/` was brought in unchanged
  from commit f67640da with E-1's root `Cargo.toml` member line and
  `deny.toml` ignore (RUSTSEC-2026-0387); the root `Cargo.lock` was taken
  from that commit and pruned by cargo. The server's `deny.toml` excludes
  dev-dependencies, so `cargo deny check` in `server/` needs no ignore.
- Tests: `core/src/e2ee.rs` builds key packages field by field and refuses
  each RFC violation (wire format, versions, suite, credential type
  including the old one-byte reading, key lengths, odd capability lists,
  leaf sources update and commit, broken extension framing, trailing bytes,
  every truncation). `core/tests/calls_e2ee.rs` gains a `real` module on
  openmls output: a member's and a guest's key package give the identity
  and the DeviceKey's public key and agree with
  `CallGroup::validate_key_package`; real add, update and remove commits
  give group id, epoch and type commit with wire format 2; a Welcome and a
  key package are not commits; and three real devices over the HTTP routes
  (group create, real key packages fanned out byte for byte, a stolen
  signing key refused, one add commit with a Welcome to two devices, both
  join and agree on the exporter key, a commit race at epoch 1 with 409
  `epoch: 2`, discard and catch-up by `?after=1`, a remove that Carol sees
  as `removed_self` and Bob applies from `?after=2`, the history from
  `?after=0` and nothing after 3). The guest admission test now sends a
  real guest key package.
- Open item: the server does not check that a Welcome is an `MLSMessage`
  of wire format 3; a cheap framing check would catch client mix-ups if
  wanted.

## 2026-11-28, the expired-status test waits for the expiry it announces

`followups::an_expired_status_is_not_returned_even_before_the_timer_fires`
failed once on PostgreSQL in a full run on a loaded machine (8 s instead of
1 to 2 s). Test-only change; no production timeout, limit or budget changed,
no assertion weakened or removed. Before and after counts are 20 sequential
runs of the whole `followups` binary per back end with 32 `yes` CPU hogs owned
by this session (load average 40 to 53).

**Cause.** The status write itself wakes the expiry timer
(`http/people.rs`, `st.people.expiry.notify_one()`). On a loaded machine that
wake can be handled after the test advanced the clock but before the test
opened its socket. The timer then expired the status and announced it to
nobody; the explicit `wake_timers` after the socket opened found nothing left
to expire, so the 300 ms `quiet` window saw no `member_updated` and the last
assertion failed. Reproduced by running the expiry (a wake plus a 2 s pause)
after the advance and before the socket: `followups.rs:312` failed in 8.2 s,
the reported duration.

**Fix.** The socket now opens after the status write but before the clock
moves, so any expiry announcement is queued for it whenever the timer runs,
and the test reads with `b34::collect_events` until `member_updated` (60 s
deadline) instead of a fixed 300 ms window. With the early-wake reproduction
in place again, the fixed test passed on SQLite and PostgreSQL.

Before: 20/20 SQLite, 20/20 PostgreSQL (the sequential loop did not reproduce
the flake; 60 concurrent copies on PostgreSQL at load 39 to 43 also passed).
After: 20/20 both. fmt and clippy (`--workspace --all-targets`) pass.

**Open.** The same fixed-window shape remains in other binaries where a
socket is expected to see an event the test itself caused; they were not
audited here.

## 2026-11-28, stage E-4 part two: key distribution and the UI on the guest page

Part two of E-4 in `docs/specs/2026-11-27-call-e2ee-design.md` ("D"): MLS
in the browser guest page over the guest socket of P§9.5.3, frame
encryption on in encrypted calls, the page's encryption UI, and an
encrypted browser smoke test with a real MLS member.

What was built.

- **The guest's MLS session** (`apps/call-guest/src/group.rs`,
  `GuestE2ee`, host code on `call_crypto` with openmls `js` in wasm): a
  fresh Ed25519 identity per call (D§7.5), in memory only, credential
  `guest:<guest_id>`; its key package goes out on the guest socket when
  `admitted` carries `e2ee` (not before: a package for a call with no
  group closes the socket with 4003). `e2ee_welcome` joins
  (`PendingJoin::join_as_guest`, checking group id, suite, a member sender,
  the call id and the server URL); `e2ee_commit` frames apply in epoch
  order: older ones skipped, ones that overtake the Welcome buffered (16),
  a gap or a commit that does not apply rejoins. Each epoch's keys reach
  `FrameKeys` through the part-one `KeySource` seam, which hands back the
  held frames (`VideoCallClient::deliver_media`). A guest never commits.
  Removal of its own leaf drops and zeroises the keys and ends the page.
- **Catch-up.** A guest has no commits fetch, so a gap, an unappliable
  commit or a reopened guest socket (frames may have been missed) sends a
  new key package of the same per-call key, like a member after `410`
  (D§6.2); the old group state is dropped and sending goes on under the old
  epoch's keys until the Welcome. Automatic rejoins: at most 4 a minute
  (the server takes 5 key packages a minute; one stays for Retry).
- **Frame encryption on** exactly when `admitted` says the call is
  encrypted (`group::security`): the hook (`PageCrypto`, delegating to the
  current `FrameKeys`) is set on every media attempt of an encrypted call;
  an unknown suite or a malformed group id ends the page ("This call is
  encrypted in a way this page does not support"), never a downgrade; a
  call that was encrypted and comes back plain ends it too; a plain call
  that becomes encrypted restarts its media with the hook on the fresh
  tickets. No keys within `KEYS_WAIT` (30 s) after admission: the page
  ends with "The call could not be secured end to end, so nothing was
  sent". `FRAME_ENCRYPTION` is gone.
- **Hold queue deadline.** `FrameKeys::set_on_hold` tells the page when the
  queue stops being empty; the page arms one `setTimeout` for
  `FrameKeys::next_deadline` (re-armed only for an earlier deadline, and
  after it fires), so held frames and the previous epoch's keys expire
  without a frame arriving.
- **UI** (`web/index.html`, `style.css`, every string in `strings.rs`): a
  mark in the call header ("End-to-end encrypted" / "Securing call…" / "Not
  end-to-end encrypted"); "Verify" (D§12 question 4's recommendation) opens
  the safety code (8 emoji with names, and the digits) and the guest's key
  fingerprint, with the advice to leave if codes differ; the D§11.5 states
  that apply to a guest: "Securing call…" on the own tile, per remote tile
  "Waiting for keys" after 1 s of failing frames and "Can't decrypt
  {name}'s audio and video" with Retry after 10 s (`FrameKeys::sender_state`,
  per stamped sender, bounded to 128, a sender quiet for 2 s is not shown
  as failing), shown on the existing one-second in-call refresh. Pinned keys,
  unknown devices and the roster count do not apply to a guest (it gets
  names only, P§9.5.2).
- **call_crypto** (additive): `PendingJoin::join_as_guest` (the guest
  cannot learn the organisation id but from the server, so it checks the
  call id and the server URL of `parla_call`; the waiting state comes back
  in `WelcomeRefused` when the Welcome did not name its key package, which
  openmls deletes as soon as it stages a Welcome naming it), and
  `key_fingerprint` (first 80 bits of SHA-256 of the 32-byte key, five
  groups of four hex digits), for E-3's admitting member to show the same.
- **Smoke test** (`mise run server:guest-page-smoke`): a member helper,
  `server/examples/smoke_member.rs` (an example of `parla_server`, so it
  builds with the server's dev-dependencies, `parla_call_crypto` among
  them; built by the smoke task beside the server): registers its call
  identity, starts the call with `e2ee`, creates the group, makes the
  link, runs the committer (200 ms batching, a stale leaf of the same
  identity removed before the add, 409 then catch-up), removes guests that
  leave the roster, and listens on the relay to decrypt the guests. The
  script checks two guests and the member in one encrypted call: both
  guests "End-to-end encrypted", video and audio decoded both ways, the
  member opening both guests' audio, video and heartbeats with no
  refusals, all three showing the same safety code, both fingerprints
  shown, a plain audio packet dropped by the relay and a sealed one with a
  bit flipped forwarded and refused by each guest (refused count +1, not
  +2), a denial, Ana leaving moving the member and Ben to a new epoch and
  code, the call ending. `PARLA_SMOKE_PLAIN=1` runs the same call without
  encryption (the baseline below).

Decisions.

- The context of a member's group is `org_id` = discovery
  `organisation.id`, `server_url` = discovery `api_url`, `call_id` = the
  call (the helper does this; E-3 should too). The guest compares its own
  origin and path prefix with `server_url`.
- Guests rejoin with a new key package and the committer removes the old
  leaf first, in its own commit: openmls refuses a second leaf with the
  same signature key (`DuplicateSignatureKey`), found by the host tests.
  P§9.5.3's guest bullet now says so (the server already allowed it).
- A Welcome that names the guest's package but is for another call or
  server is refused and nothing more is sent on the server's word; the
  30 s wait ends the page unless the guest retries.

Tests (test first: the page did not even compile at E-2's head, since the
model's match on `CallGuestFrame` missed E-2's three new frames; then the
new tests failed on the missing `group` module, `FrameKeys::sender_state`,
`set_on_hold`, `Protection` and the model's effects; the call_crypto tests
on the missing `join_as_guest` and `key_fingerprint`).

- `apps/call-guest/tests/group.rs` (12, a real member `CallGroup`
  commits): suite and group id reading, base64url, the key package and
  fingerprint, Welcome to keys and media both ways and the same code, held
  frames released by the Welcome, commit order (the add commit skipped, an
  overtaking update buffered, repeats skipped), a missed commit rejoining
  with the same key, a reopened socket rejoining, the rejoin bound per
  minute and Retry, removal dropping the keys, Welcomes for another call or
  server refused, garbage ignored. `tests/frames.rs` +2 (sender states over
  time, the hold notification), `tests/model.rs` +10 (plain stays plain,
  start before the media, MLS frames to the session, keys timeout,
  unknown suite, same group on fresh tickets, no downgrade, a new group, a
  plain call becoming encrypted, Retry and removal, frames ignored when
  plain or done). `crates/core/call_crypto/tests/mls.rs` +2.
- Verification: `CARGO=~/wt/srv-briefs/lcargo mise run server:guest-page`;
  in `apps/call-guest` `cargo fmt --check`, `cargo test` (56 tests),
  clippy host and wasm32 `--all-targets -D warnings`, `cargo deny check`;
  `call_crypto` tests (41) and clippy; the smoke task (all passed, and the
  plain baseline); `nextest -p parla_server --features guest-page --test
  calls_guests --test calls_guest_page --test calls_e2ee` 31 passed; the
  helper's clippy with `-D warnings`.

Numbers.

- Page module `parla_guest_page_bg.wasm`, release: part one (hook off)
  1,061,818 bytes raw / 337,347 gzip -9 / 262,667 brotli; now 4,439,479 /
  1,000,401 / 681,312 (+663 kB gzip, +419 kB brotli; D§8.3 estimated up
  to 650 kB compressed). dist 2,744 KB to 5.9 MB. openmls, its RustCrypto
  provider (including the P-256/P-384/k256 code it links for other suites)
  and AES-GCM are now reached.
- Processor, Chromium headless on this machine, each page's main thread
  (where frames are sealed and opened) over 10 s of a two-way 640x480
  camera and microphone call, `Performance.getMetrics` TaskDuration:
  plain 5.4 % / 6.1 % of one core (Ana / Ben), encrypted 9.3 % / 7.6 %,
  one run each (noisy; the encoders and decoders run in workers and are
  not in these numbers). Roughly 2 to 4 points of one core for about 150
  frames a second sealed and opened per page.

Open items.

- Bundle size: no `wasm-opt` pass yet, and the NIST-curve code of
  `openmls_rust_crypto` is linked though suite 0x0001 never runs it; a
  provider with X25519/Ed25519/AES-GCM only would cut it.
- A call whose group is created after a guest was admitted plain: the
  server sends the guest nothing until its socket reopens, so its plain
  media is dropped by the relay (safe, but silent) until then.
- `wasm-bindgen-test` of `tests/vectors.rs` in a browser still not run
  (Playwright's Chromium is now on the machine; a runner task would do it).
- The member side (E-3 part two) must implement the same committer rules
  the helper has (remove the stale leaf, then add; welcome guests as
  `guest:<id>`) and show `key_fingerprint` of a guest's roster key beside
  its name; the helper is not that client.
- The safety code panel does not say since when the code holds ("since
  Bea joined", D§7.4): a guest has names only, not the roster.

## 2026-11-28, a `wasm-opt` pass for the guest page bundle

Closes the bundle-size open item of E-4 part two. Every wasm-bindgen output
(the page and the three workers) now gets a `wasm-opt -Oz` pass before it is
content-hashed into the bundle; the fixed CSP-safe loaders (`main.js`,
`*_loader.js`) and the hashed asset names are unchanged.

What was built.

- `mise.toml`: the `server:guest-page` task installs
  `aqua:WebAssembly/binaryen` `133` beside wasm-bindgen 0.2.130 (through
  mise, never Homebrew).
- `scripts/server/guest-page.sh`: after wasm-bindgen, checks
  `wasm-opt --version` is 133, then runs `wasm-opt -Oz` in place over
  `.upstream/work/bg/*.wasm` (page, NetEq, video decoder, microphone
  encoder). The pass enables the features the module's `target_features`
  section names (also what `wasm-opt --print-features` prints): bulk-memory,
  bulk-memory-opt, call-indirect-overlong, multivalue, mutable-globals,
  nontrapping-float-to-int, reference-types and sign-ext. Binaryen already
  enables them by default; they are spelled out so that a change of defaults
  fails here instead. `--prepare` does not need binaryen.
- `tests/repo/guest-page.test.ts` (3): the task pins binaryen, the script
  runs `wasm-opt -Oz` over every binding output and lists those feature
  flags. All three failed before the change.

Numbers. Release bundle, per built file; raw / `gzip -9` / `brotli -q 11`,
before to after:

| file | raw | gzip | brotli |
| --- | --- | --- | --- |
| `parla_guest_page_bg.wasm` | 4,439,479 to 2,109,059 | 1,000,401 to 807,319 | 681,312 to 606,229 |
| `neteq_worker_bg.wasm` | 745,525 to 572,257 | 280,839 to 255,350 | 226,793 to 210,713 |
| `worker_decoder_bg.wasm` | 231,837 to 135,712 | 73,094 to 58,118 | 59,603 to 49,156 |
| `mic_encoder_bg.wasm` | 566,408 to 497,555 | 243,457 to 229,551 | 201,603 to 191,888 |
| all four | 5,983,249 to 3,314,583 | 1,597,791 to 1,350,338 | 1,169,311 to 1,057,986 |

The encrypted page gzip drops 193 kB (-19 %) and brotli 75 kB (-11 %); the
whole `dist` goes from 5.9 MB to 3.4 MB. `-Oz` needed no `-Os` fallback and
did not change behaviour: the encrypted smoke test still passes.

Decisions.

- The pass runs after wasm-bindgen and before `put`, so content hashes are
  taken of the optimised bytes and no loader has to learn a new name.
- NIST curves cannot be dropped by a feature flag. `openmls_rust_crypto`
  0.6.0 makes `p256` and `p384` non-optional dependencies and
  `provider.rs` dispatches `ECDSA_SECP256R1_SHA256` and the P-256/P-384
  HPKE KEMs unconditionally, so suite 0x0001's unused code stays linked. A
  provider with X25519, Ed25519 and AES-GCM only (a `[patch]` of
  `openmls_rust_crypto` or our own `openmls_traits::CryptoProvider`) is the
  next lever; recorded below, not done here.

Tests (test first: `tests/repo/guest-page.test.ts` failed 3/3 on the task's
tools, the missing `wasm-opt -Oz` loop and the missing feature flags).

- Verification: `CARGO=~/wt/srv-briefs/lcargo mise run server:guest-page`
  (twice; the second run rebuilds and rewrites the same bundle); in
  `apps/call-guest` `cargo fmt --check`, `cargo test` (56), clippy host and
  wasm32 `--all-targets -D warnings`, `cargo deny check` (advisories, bans,
  licenses, sources ok); `PARLA_SMOKE_TARGET_DIR=$HOME/wt/calls-smoke-target
  PARLA_BUILD_LOCK=$HOME/wt/srv-briefs/.build-srv.lock mise run
  server:guest-page-smoke` (all passed).

Open items.

- The custom X25519/Ed25519/AES-GCM provider above, for the rest of the page
  wasm's size (the E-4 estimate's NIST-curve share).
- `mise run test:repo` is red at this tip for `server-boundary.test.ts`
  (`../call_crypto` path dependencies in `apps/call-guest/Cargo.toml` and
  `apps/server/Cargo.toml`, and upstream files under `.upstream/`), before
  and after this change; not touched here.

## 2026-11-28, stage E-3 part two: key distribution and the UI in the desktop client

Part two of E-3 in `docs/specs/2026-11-27-call-e2ee-design.md` ("D"): the
desktop client keys its relay calls through the server's E-2 routes and turns
frame encryption on.

What was built.

- **Neutral seam** (`domain::call_keys`): `CallE2eeJoin` on
  `RelayCallJoin::e2ee` (group id and epoch of the join, the call binding of
  D§5.2, this device, its call identity seed, the roster, the app's pins and
  a `CallKeyDelivery`), `CallKeyDelivery` (create group, key package, commit
  with `409`, commits after an epoch with `410`, and the call's key events:
  roster, key package, commit, Welcome, resync), `CallKeyPin`, and
  `Capabilities::call_e2ee`. Bytes only; the provider is the delivery
  service and holds no key.
- **MLS driver** (`calls::relay::mls`): a sans-I/O `Driver` and the task
  `run` that drives it on the call engine's thread (events, the one request
  in flight, the window's controls, one armed deadline; no polling). Epoch 0
  claims the group, anyone else sends a key package; Welcomes are joined
  (one for another group or call is refused and a fresh package sent);
  commits of other devices applied in order, one ahead held and the gap
  fetched with `?after`, `410` or a commit that does not apply joins again.
  The committer of D§5.3: lowest member leaf on the roster, adds batched
  200 ms, removes at once, failover every 3 s, the hourly self-update; adds,
  removes, unknown leaves (after 5 s) and a re-joining device's stale leaf go
  in one commit with a path (`CallGroup::commit_changes`; openmls refuses
  two leaves with one signature key, so the stale leaf goes in the same
  commit as the new package). A `409` discards the staged commit, catches up
  and re-plans. The roster check of D§7.2 shows unknown leaves and joining
  devices. Trust on first use (D§7.1): first key per (user, device) pinned
  and marked new for the call, a different one marked changed and holds this
  device's media (a hold flag every sealer reads) until accepted. A device
  still securing after 15 s says so and sends one fresh key package. Each
  epoch's `EpochKeys` reach the engine through `MlsKeys` (a bounded queue)
  and `keys_changed`, then the sealers' slots (part one's seam).
- **Engine** (`RelayCall`): `FRAME_ENCRYPTION = true`; `join` with
  `e2ee` starts the driver, without it the call has no keys and sends and
  plays nothing; `accept_key`, `retry_keys`; a rejoin answer naming another
  group (server restart) ends the call. Per-sender decryption health
  (`CallKeys`): "waiting" after 1 s without an opened frame, "failing" after
  10 s, reported on change (`CallEvent::Decryption`); `CallEvent::E2ee`
  (status: phase, epoch, safety code, what changed, devices, held, slow) and
  `CallEvent::KeyPin`. `join_unencrypted` (test-support) keeps a plain
  client for tests.
- **Native provider** (`e2ee.rs`): the device key (Ed25519 seed) in the
  account's secret store under `<account>#call-identity`, bound to the
  session's device id (a new sign-in makes a new key), registered once with
  `PUT /v1/devices/current/call-identity` (`409`: a clear error, sign in
  again); the event socket routes `call_e2ee_*` frames and call rosters to
  the running call (bounded queues; a reconnect sends a resync); the
  delivery runs its requests on the provider's runtime. `relay_call_join`
  refuses a server without `call_e2ee` (`error-calls-not-encrypted`), sends
  `e2ee` with the suite, checks the answer's suite and group id. The group
  context uses discovery's `organisation.id` and `api_url` (the same values
  as the guest page, E-4 part two).
- **App** (`parla`): a relay call on a provider without `call_e2ee` does
  not start (`call-e2ee-unsupported`, no fallback rung); a provider's
  explained refusal of a relay join is shown, not fallen back from; pins
  loaded from the workspace store into the join and new pins saved
  (`Store::call_key_pins`, `call_key_pin_put`, SQLite migration 22
  `local_call_pins`); the status mapped to the call bar.
- **UI** (`components::call_bar`): the "Encrypted" / "Securing call..."
  mark (a warning icon and colour when a key changed or a device is
  unknown), **Verify** opening a panel (D§12 q4, recommended) with each
  person's devices and marks (You, new device, changed key with Accept,
  unknown device, joining, waiting for keys, can't decrypt with Retry, a
  guest's key fingerprint), the held-media warning, and the safety code
  (emoji and digits, "since Bea joined"). Strings in en, es and ca; user
  docs in `site/content/docs/messaging*.mdx`. Scenarios `call_bar_encrypted`,
  `call_bar_verify`, `call_bar_securing`, `call_bar_cannot_decrypt` (macOS
  baselines).
- `call_crypto` (additive): `CallGroup::commit_changes`,
  `CallGroup::contains_key_package`, and `safety::key_fingerprint` (the same
  text as E-4 part two's, for the guest fingerprint).

Tests.

- `calls::relay::mls::tests` (14): three and four in-process devices over an
  in-memory delivery service that compares and sets the epoch: creation and
  one batched add, a leave removed at once (the leaver keeps the old key), the
  committer leaving, a silent committer replaced after 3 s, a lost race
  (`409`, discard, catch up), a missed commit fetched on the gap, a device
  too far behind (`410`) re-added with its stale leaf removed in one epoch,
  hourly re-keys, an unknown leaf shown then removed after 5 s, a changed key
  holding media until accepted, a guest added (fingerprint) and its repeated
  re-joins with the same key, a forged Welcome, securing too long, and the
  printed commit cost.
- `calls::relay::call_tests::mls` (3): engines on the fake relay keyed by
  the driver: audio both ways and SFrame-only payloads, a member who left
  opens nothing after the next epoch, a changed key holding media until
  accepted.
- `server_e2e`: two members hold an encrypted call through the real server
  (same safety code, audio both ways, every forwarded audio and heartbeat
  payload an SFrame frame, a plain client's packets dropped by the relay);
  three members re-key on a join and a leave; no relay call on a server
  without `call_e2ee`; the existing relay audio, WebTransport and video
  tests now run encrypted.
- Components (4 new call bar tests), the call manager (3 new: refused
  without `call_e2ee`, the status on the bar with Accept and Retry, pins
  saved), store contract (pins, memory and SQLite), `call_crypto` (combined
  commit).

Cost (this machine, test build, printed): a commit adding one device to a
32-device group 12.1 ms to make, 7.0 ms to apply, 66 us for the epoch's
frame keys (commit 3.3 KB, Welcome 6.4 KB). Seal and open per frame (the
part one test, unoptimised crypto): audio 44 / 42 us, 8 KB video 1.35 /
1.35 ms, 100 KB key frame 16.8 / 16.7 ms. `mise run test:perf` was not run:
it builds and runs the whole client workspace, which the build wrapper's
rules exclude.

Decisions: the driver lives in `calls` (provider-neutral, beside the frame
keys) and the provider only carries bytes; pins live in the workspace store
(SQLCipher), not settings; a device whose Welcome never comes re-sends one
key package at 15 s instead of waiting for the person; a server restart
(another group on a rejoin) ends the call rather than re-keying a new group
mid-call (D§12 question 9, accepted, simplest safe behaviour).

Open items: the visual font subset lacks the 32 safety-code emoji (they show
as missing-glyph boxes in the baselines; add them to
`NotoEmoji-Regular-subset.ttf` with `pyftsubset`); a fixed (development)
account has no secret store, so its call key is new each run and a second
run gets `409` from a server that kept the first; an orphaned group (every
member device gone while one waits) is not detected beyond the slow state
and Retry; `test:perf` and the `call.native` scenario with encryption on;
the interop test of D§11.3 (E-5).

## 2026-11-28, security finding 14: the hold queue is bounded in bytes

Finding 14 of `~/wt/srv-briefs/calls/review-findings.md` (LOW): the client
hold queue for frames of an unknown epoch kept 64 frames x 128 senders of up
to 1 MiB, so a hostile server could make the client hold ~8 GiB for a second.

What was built.

- `call_crypto::PendingQueue` counts the bytes of every frame it holds and
  caps the total at `MAX_BYTES` (16 MiB, a constant). Push takes the frame's
  size; over the cap it drops the oldest frame across senders first, then the
  sender queue, and `push` returns how many frames it dropped (including the
  new one when that alone is over the cap). `held_bytes` exposes the total.
- `KeyStore::accepts_hold` is the cheap KID check: the SFrame header must
  parse, and once an epoch is installed its KID must decode with a stream and
  a leaf other than this device's under the current index width or one step
  either side (a roster crossing a power of two). Before the first epoch it
  accepts any parsed header, which is what carries the call's first second.
- Both users hold only frames that pass it and pass sizes: the desktop
  (`crates/desktop/calls/src/relay/e2ee.rs`) counts the raw packet bytes and its
  counters now take the number `push` dropped; the guest page
  (`apps/call-guest/src/e2ee.rs`) counts the serialized media packet and
  its sender id, and a NoKey frame that is not plausible is refused, not
  held.
- Design doc D§5.5 now states the 16 MiB cap and the KID check.

Tests.

- `call_crypto::frames::hold_queue_caps_the_total_bytes_oldest_first` pushes
  128 senders x 64 frames of 1 MiB with increasing arrival times, asserts
  `held_bytes` never passes `MAX_BYTES`, that 16 MiB is reached, and that the
  held frames are exactly the last 16 pushed.
- `call_crypto::frames::the_hold_queue_takes_only_plausible_kids`: another
  member's next-epoch frame is held, this device's own leaf, a far larger
  roster's KID, an empty frame and a store with no epoch yet behave as
  documented.
- The existing hold-queue tests pass sizes; `calls` (231 tests) and the guest
  page (host tests) are green, and clippy is clean for both.

Decisions: the cap is on the sizes callers pass (the queue is generic and
`call_crypto` stays free of the wire types); the next epoch's roster is not
known while its commit is in flight, so a leaf is not checked against it
(that would drop genuine frames from members added in that epoch) and the
byte cap is the real bound; an implausible NoKey frame is refused rather than
held, so it is counted (desktop: expired, guest: refused) instead of waiting
in the queue.

Open items: none.

## 2026-11-28, calls security review fixes, part B

The key distribution and guest findings of the read-only calls review
(at 855d6b8): 4, 7, 8, 11, 12, 13, 15 and the key distribution and guest
pools of 2. Part A (the relay: 1, 3, 5, 9, 10 and the ticket and join parts
of 2) is a separate change.

What was built.

- Guest socket (4): messages and frames at most 8 KiB before and after the
  hello (they were tungstenite's 64 MiB / 16 MiB); a `LocalBucket` per
  socket after the hello (burst 10, one every two seconds, pings count;
  over it `1008`); the five-a-minute key package limit is taken before the
  package is decoded or the guest's state read, and a sixth closes with
  `1008` instead of being ignored.
- Pools (2): `e2ee::Limits` with per-organisation shares besides the
  process caps: 256 groups and 32 MiB per organisation (4096 and 256 MiB
  in all), and 256 KiB of commits per call besides the last sixteen (the
  oldest go first). Guest sockets: 256 per organisation of the 4096. A
  call has at most 20 usable guest links and 25 live guests (`409
  conflict`, `detail.limit` `guest_links` / `guests`, a new
  `StoreError::LimitReached`).
- Byte accounting (8): one `Budget` check, `total - old + new` against both
  the organisation's and the process's caps, with the group's own bytes
  counted; eviction of the call's oldest pending package is rechecked on
  the new total. Found on the way: expired pending packages were taken off
  the group but never off the process total, so the total only grew; the
  purge now settles both.
- Roster identity (7): `Groups::key_package` takes no identity argument;
  it reads the signature key from the package itself, so the roster can no
  longer get the whole package as an identity key.
- Revoked devices (11): `MediaCut::device` (every sign-out and revocation
  path calls `Fanout::close_device`) removes the device from every group of
  the organisation and touches each call, so `call_updated` carries the
  shorter roster and members commit the removal.
- Waiting guests (12): a waiting guest's pending package lives
  `GUEST_PENDING_US` = `WAIT_US` (two minutes), not sixty seconds.
- Lockout (13): keyed by (organisation, address), lasts the ten-minute
  window (was 24 hours), and a full table evicts only unlocked entries
  (oldest window first); with every entry locked a new address is not
  counted (the entry route's per-address rate limit still holds).
- Commit rate (15): the route's bucket is per device and call; the call's
  ten a second is a bucket inside the group, spent only after the epoch's
  compare-and-set wins (`Error::RateLimited`, `429`, `retry_after_s` 1).

Tests. `tests/calls_security_b.rs` (both back ends): oversized frame,
frame flood, sixth key package, 20 links, 25 guests, revoked device off
the roster, stale commits do not starve another device. Unit tests in
`e2ee.rs` (signature key as identity, group's own bytes counted, expired
packages released, waiting guest package after 90 s, groups and bytes per
organisation, commit bytes per call, only winning commits spend the rate)
and `guests.rs` (lockout per organisation and ten minutes, full table
keeps locked entries, sockets per organisation). All failed first.

Decisions. The new limits are constants, not configuration (operators
cannot change them, so nothing in operations.md); they are listed in
S 8.6.9 and P 9.5.2 / 9.5.3. Lockout shortened to the counting window: a
128-bit code is not guessable at 20 tries per ten minutes, and a day-long
lockout of a shared address is the larger harm.

Open items. Departed devices are pruned through the access-cut path only;
a device that disappears without `close_device` (none known today) would
stay until the call's next `call_updated` for its person. The client hold
queue (finding 14) is client work.

## 2026-11-27, visual font subset for the safety-code emoji

The open item from E-3 part two is closed: the visual baselines'
`NotoEmoji-Regular-subset.ttf` now has the 32 safety-code emoji of
`crates/core/call_crypto/src/safety.rs`, so the Verify panel draws them instead of
missing-glyph boxes.

- `crates/desktop/ui_testing/fonts/subset-noto-emoji.sh` rebuilds the subset from
  `google/fonts` `ofl/notoemoji/NotoEmoji[wght].ttf` at commit
  `b979dba422e445492b0eb9951ac52ee0b4d648c3` (Noto Emoji 3.002, built from
  `googlefonts/noto-emoji`, SIL OFL 1.1), sha256
  `de6c18832938afc99caf132b39d6a30a19bac7f2e812e28db2535b4608d27551`;
  it checks the digest, instances the variable font at weight 400, runs
  `pyftsubset` from `fonttools==4.69.1` through `mise x uv -- uv run`
  (nothing installed globally), aliases U+270E to the pencil U+270F for the
  sidebar's draft mark, and writes the font. `NotoEmoji-unicodes.txt` is the
  explicit code point list (the old 174 plus the 30 missing safety emoji);
  the font is 113,592 bytes, 204 cmap entries, 208 glyphs.
- Baselines re-rendered on macOS: `call_bar_verify` and
  `call_bar_cannot_decrypt` (light and dark, the two scenarios whose Verify
  panel shows the code), plus `composer_emoji_button_picker` and
  `emoji_picker_open` (light and dark): those pickers already drew the
  skin-tone swatches as boxes, and the new source glyphs make them real
  hands. The first also carried a draft pencil drawn by an older UI (the
  baseline was 0.09% off, under the 0.1% tolerance); it now records the
  current SVG pencil at the row's end.

Tests: `ui_testing::harness::emoji_subset_covers_the_safety_code` (new) asks
the text system for a glyph for each of the 32 safety emoji; it failed with
30 names before the font and passes now. `visual_components` ran serially in
full: 200 of 202 pass. The two failures, `snippet_card` and
`snippet_card_expanded`, are pre-existing at this tip (their baseline reads
"taut" where the scenario now says "parla") and fail with the old font too,
so they were left alone. In parallel runs two or three tests can flake with
`index out of bounds` in `baseline.rs` while `write_reports` reads a record
another test is writing; each passed alone and in the serial run.

Decisions: source from `google/fonts` rather than a `noto-emoji` tag because
the monochrome static build is what `google/fonts` publishes (and its
variable font is already instanced at 400); keep the explicit code point
list in the repo so a rerun cannot silently grow the subset; alias U+270E in
every cmap subtable, as the old subset did. Open items: none for the font;
the stale snippet baselines and the `write_reports` race are separate fixes.

### 2026-11-28: calls security review fixes, part A (the media relay)

Findings 1, 3, 5, 9 and 10 of the calls security review, and of finding 2
the ticket quota per organisation and the join rate. Part B (E2EE pools,
guest sockets, findings 4, 7, 8, 11 to 15) is a sibling change.

Built.

- Finding 1 (`media/hub.rs`, `media/filter.rs`): a soft packet (audio,
  heartbeat, keyframe request) may overdraw a bucket only down to minus one
  second's worth, then it is dropped. New buckets per person (all their
  sessions, keyed by organisation and user) and per client address (every
  session from it, ten senders' bitrate; the address key of the rate limits,
  IPv6 by /64, from the WebSocket's `ClientAddr` and the QUIC peer). Shared
  buckets live in a weak pool: dropped with their last session, swept when
  the pool doubles, so memory follows the live sessions. Audio media packets
  over 8 KiB and heartbeats over 4 KiB are dropped.
- Finding 2 (part A): at most 2,000 waiting tickets per organisation
  (`TICKETS_PER_ORG`) beside the global 20,000; spent and expired tickets
  give the quota back. `start` and `join` are limited to 10 a minute per
  person and `join` to 100 a minute per call (the call budget is above a
  full call of 50 joining at once, plus reconnects).
- Finding 3 (`media/wt.rs`): the listener takes `quinn::Incoming` itself
  instead of `web_transport_quinn::Server`: an unvalidated address gets a
  QUIC retry; at most 8 connections per address and 256 in all may wait for
  their ticket (refused beyond, counted from `Incoming` until the ticket is
  spent or the connection ends); QUIC and HTTP/3 handshakes have 10 s.
  Before the ticket only the first one-way stream is accepted and read (at
  most 256 bytes), datagrams are discarded, and the connection window is
  64 KiB; `Wire::admitted` (new, called by `serve` once the session is open)
  raises the window to two packets and starts accepting streams.
- Finding 5 (`media/hub.rs`): the rooms map is a `RwLock` read once per
  packet to find the room; each room is a `Mutex<Room>` of its own. A packet
  is looked at under its room's lock (who sent it), parsed and re-encoded
  with no lock, then the room is locked again for the limits and the
  fan-out. Organisation caps are a `RwLock`. Whether a call is end-to-end
  encrypted is cached in its room (sticky once on): asked of the call groups
  when a session opens and, while off, at most every 100 ms on a packet.
- Finding 9 (`media/wire.rs`): `serve` asks the signalling side again after
  the session opened and cuts it when the person is no longer a participant.
- Finding 10 (`media/filter.rs`, `hub.rs`): a keyframe request with no
  target, or one not in the call (or the sender itself), is dropped; what is
  forwarded is written again with only the target and the stream name
  (`VIDEO`/`SCREEN`, which the browser library reads; anything else
  cleared). `DIAGNOSTICS` packets are dropped.

Tests. `apps/server/tests/calls_security.rs` (9 tests: the soft floor, a
person's sessions share a bitrate, an address's sessions share one, audio
and heartbeat size, the ticket quota, keyframe requests and diagnostics, a
removal racing a connection, the join rate on both storage back ends, and
WebTransport before the ticket: an overlong first stream is refused with
`4020`, the ninth waiting connection from one address is refused, a place
comes back once one closes) and `media::hub::tests::a_busy_room_does_not_hold_up_another`
(a packet of one call is handled while another call's room is locked).
Each failed first (person 9 of 3 passed, soft 40 of 40, size 2 of 0, the
quota never refused, address 33 of 31 once the test allowed eleven
cameras, keyframe requests reached everyone, joins 12 of 12 accepted, the
ninth WebTransport connection was accepted, the racing removal left the
session open, the busy room blocked the other for two seconds). The filter
unit test now expects diagnostics dropped.

Decisions.

- Constants, not configuration: the new limits are fixed and listed in S
  8.6.9 and P 9.5.1; operators change none of them.
- Keyframe request data is not cleared outright, as the review proposed:
  upstream's browser library reads `VIDEO`/`SCREEN` from it to pick the
  encoder, so those two values survive and nothing else does.
- A rate-limited `start` charges only the person (the call is not known
  before the commit); `join` charges both.
- The address retry adds one round trip to every WebTransport connection.

Open items.

- `encode_keyframe_request` in `crates/desktop/calls/src/video/packet.rs` (used by
  tests only; the live path is `relay::packet::keyframe_request`) puts the
  target in the wrapper's `user_id`, which the relay drops as forged.
- The guest routes mint tickets too: the per-organisation quota bounds them,
  but they have no join rate of their own here (part B's guest limits).

## 2026-11-28, stage E-5 interoperability: the desktop and browser guests in one encrypted call

The interop part of E-5 in `docs/specs/2026-11-27-call-e2ee-design.md`
("D", §11.3): one end-to-end encrypted call through a real server between the
real desktop engine and two browser guests.

What was built.

- **The desktop member** (`crates/providers/native/provider/examples/interop_member.rs`,
  an example of the `native` crate on its dev-dependencies, `calls` with
  `test-support`; built with `--features calls/video`): signs in with a
  development token, starts the call with the app's code path
  (`relay_call_join`, the provider's `CallKeyDelivery` and event socket, the
  MLS driver inside `RelayCall::join`), on the synthetic devices (a 440 Hz
  tone, the clock speaker, the 160x96 test pattern camera after
  `set_call_media`). It makes the guest link, admits the guests named by
  `--admit` when they wait and denies the others (over HTTP and its own
  event socket: the provider has no guest admission), and reports JSON lines:
  `ready`, `epoch` (epoch, safety code digits, devices), `admitted`/`denied`,
  `stats` (frames opened and refused per stamped sender and kind, decoded
  camera frames per sender, the loudest 20 ms played, the totals), `probe`,
  `left`. `probe` (`--tap-token`): bob joins with no keys on a raw
  `relay::link::Link`, sends a plain audio packet and a forwarded sealed
  frame with its last bit flipped, and leaves.
- **calls** (test-support only): `FrameCounters::by_sender` and
  `RelayCall::frames_by_sender`, opened, refused, held and dropped per sender
  and media kind (bounded to 256 senders; compiled out of the app).
- **The task** `mise run server:guest-page-interop` (`PARLA_SMOKE_INTEROP=1`
  for `scripts/server/guest-page-smoke.sh`): builds the server as before,
  then the member in the client workspace with `$CARGO` (default cargo),
  copied beside the data directory; `smoke.ts` with `SMOKE_INTEROP=1`. The
  existing `server:guest-page-smoke` is unchanged in what it checks.
- **smoke.ts** interop checks (45 in all): the desktop admits Ana and Ben;
  both "End-to-end encrypted"; each guest sees and hears the other guest
  (tiles picked by caption), has a tile for the desktop, plays two remote
  peers' audio (per NetEq worker level) and draws the desktop's camera; the
  desktop opens both guests' audio, video and heartbeats with none refused,
  decodes both cameras (640x480) and plays their audio, refused total 0; the
  three safety codes equal; the probe: each guest and the desktop refuse
  exactly one frame (the forged one; the plain one never arrives); Cat
  denied by the desktop; Ana leaving gives a new epoch and code on the
  desktop and Ben; the desktop leaving ends the call for Ben. A guest page
  that is denied before it shows its waiting state no longer fails the
  helper (`#s-wait` or `#s-done`).

Findings. No disagreement between the desktop and the page: metadata bytes,
KIDs, commit layout, Welcome addressing (`guest:<id>`), leaf removal order
and the safety code all held on the first run. Two defects showed after the
rebase onto the hold-queue byte cap (`8068b2c`) and the relay limits, both
fixed here:

- **`KeyStore::accepts_hold` refused genuine frames** (call_crypto, both
  users). It read a held frame's KID only under this epoch's index width and
  one step either side, but one commit can add or remove many leaves. Ana,
  added with Ben to a call of one member, joins epoch 1 as leaf 1 of three
  (S = 2); the desktop's last camera frames of epoch 0 (S = 0, KID 0x10)
  read as leaf 1 under S = 1, 2 and 3, so they were taken for her own and
  refused (the page counts that as a forged frame): 3 refusals before any
  probe. It now tries every width up to `HOLD_MAX_INDEX_BITS` (9, 512
  leaves; or this epoch's plus one if larger), which also holds the first
  frames of an epoch that grew by a batch of adds. Test
  `crates/core/call_crypto/tests/frames.rs::the_hold_queue_takes_frames_of_rosters_more_than_one_width_away`
  (failed on the lone member's frames, then passed; the existing
  plausible-KID test still passes: a far larger roster and the own leaf stay
  refused).
- **The probe's "plain" packet was not plain** (this test's bug). A run of
  `0xfc` bytes reads as a well-formed SFrame header (an 8-byte KID, a 5-byte
  counter) plus a tag's worth, so the relay rightly forwarded it; before the
  byte cap the pages held it for an unknown epoch and dropped it silently,
  which hid that the "never arrives" check proved nothing; after it, the page
  refused it (+2 instead of +1). The probe now sends a real 3-byte Opus
  silence frame (no header, no tag), and the desktop's check counts
  everything from the tap's relay identity: one refused, nothing opened,
  held or dropped. A check that no guest refused anything before the probe
  is added (both smoke variants).

The desktop engine, the native provider and the page code are otherwise
unchanged. The one failure of
the first run was the test's own (the desktop denies Cat before her page
shows the waiting state). A guest's leave takes about 20 s to become a new
epoch, the same with `smoke_member`: the server's departure rule for a
guest's media, not the committer.

Numbers (one run, this machine, debug member): over about 30 s, the desktop
opened about 1,460 audio, 585 video and 120 heartbeat frames from each guest
and decoded about 415 camera frames each; each guest page's main thread 8.9 %
of one core encrypted (three-way call, two remote peers).

Tests (test first: `relay::e2ee::tests::frames_are_counted_per_sender_and_kind`
failed to compile on the missing `by_sender` and `SenderCount`, then
passed).

- Verification: `mise run server:guest-page-interop` three runs in a row, all
  passed; `server:guest-page-smoke` all passed; `nextest -p calls -p native
  -p parla_call_crypto --features calls/test-support` with
  `PARLA_SERVER_BIN`; in `apps/call-guest` `cargo test`; clippy of the
  example with `-D warnings`.

Open items.

- D§11.3 also names an in-test client on `call_crypto` in the same call
  (only `smoke_member`, in the other task) and a bit flip by a test relay
  (here a forged frame sent through the real relay by a keyless member).
- D§11.3 "a removed participant stops decrypting" is covered by the server
  e2e test for members, not for a guest here (Ana's page ends on leave).
- The security review half of E-5 (S§8.6.11 with D§11.6).
- The task is not in any gate; run it at every bump of `openmls`,
  `videocall-*` or the page's patches.

## 2026-11-28, security finding 6: the account pages against the guest page

Review F-6: the guest join page (`/call/*`) shares the origin of the account
pages (OAuth consent and sign-in, setup, invitations, reset, sign-up,
passkeys and their `/webauthn/*` calls), so a compromised page bundle could
open one and drive it with the account cookie. A separate guest origin is the
recommended deployment (S 8.6.11, operations guide); it is an owner decision
and not built. Meanwhile, in the binary:

- Account pages send `Cross-Origin-Opener-Policy: noopener-allow-popups`; the
  guest page keeps `same-origin`. The brief asked for `same-origin` on the
  account pages, but two same-origin documents with `same-origin` share a
  browsing context group, so the opener would keep full DOM access (MDN COOP
  matching rules). With different values every COOP browser cuts the opener;
  Firefox, which does not know `noopener-allow-popups`, treats it as
  `unsafe-none`, which a `same-origin` opener also cuts.
- `http/opener.rs`, a layer on the account routes: refuses (`403`, a page
  "Open this page directly", localised en/es/ca) navigations into frames or
  embeds, subresource requests from another site, same-origin navigations
  with a guest-page `Referer` or with neither `Sec-Fetch-User: ?1` nor a
  same-origin `Referer`, and non-GET requests whose `Origin` is not the
  public URL's (or, with no or `null` `Origin`, whose `Sec-Fetch-Site` is
  another site). Sources checked: W3C Fetch Metadata (`Sec-Fetch-User` only
  on user-activated navigations; `none` for browser UI), HTML "create
  navigation params by fetching" (user activation comes from the source's
  transient activation, so `window.open()` inside a click carries `?1`),
  Fetch "append a request Origin header" (`no-referrer` turns a form post's
  `Origin` into `null`), MDN browser-compat-data (Safari sends no
  `Sec-Fetch-User`; `noopener-allow-popups` in Chrome 131, Safari 18.4).
  Hence the referrer rule instead of a bare `Sec-Fetch-User` rule, and
  account pages move to `Referrer-Policy: same-origin` (header and meta), so
  their own navigations carry a `Referer` and their posts an `Origin`.
  `passkey.js` navigates instead of `location.reload()` (a reload keeps the
  first request's empty referrer). Limits in S 8.6.11: no Fetch Metadata
  passes; a script inside a click, or one using `history.pushState`, passes
  rule 2; COOP covers those.
- Guest page: `blob:` stays in `script-src` (smoke without it: "Unable to
  load a worklet's module", both guests' audio RMS 0.000; upstream's PCM
  worklet is a Blob module, and worklets fall under `script-src`), dropped
  from `worker-src` (no Blob workers); `Cross-Origin-Embedder-Policy:
  require-corp` on the page and its files (smoke passes).

Tests (test first, against the unchanged sources: 7 failed, among them
`an_account_page_opened_by_script_from_this_site_is_refused` 200 for 403,
`account_pages_cut_their_opener_and_deny_framing` no COOP,
`form_posts_from_another_origin_are_refused` 303 for 403,
`the_page_is_isolated_from_what_it_opens` no COEP): `pages` (script-opened
refused, user navigation, direct visit, app, cross-site link, no Fetch
Metadata and Safari-from-an-account-page pass; a full sign-in with browser
headers; cross-origin, null-origin cross-site and same-site posts refused),
`calls_guest_page`, `opener` unit tests. Verification: fmt, clippy
`-D warnings`, nextest on the account and guest test binaries on SQLite and
PostgreSQL, `server:guest-page-smoke` all passed.

Open items.

- Owner: a separate origin for `/call/*` (and the two root files); needs a
  guest-origin setting, CSP and CORS on the guest routes, and the relay
  origin check.
- The opener header is not on the JSON and asset responses; they are not
  documents a script can drive.

## 2026-11-28, calls performance

Measured after the calls security review (per-room locks, per-person and
per-address buckets, the parse outside the lock). Machine: shared macOS
arm64 virtual machine, 12 cores; runs started at load 1.3 to 3 with no
other build running.

Built: a relay scenario in `apps/server/tests/perf.rs` (module `relay`, part
of the ignored test `server:perf` already runs, so outside the default
gates). After the section 12 rows it starts a fresh perf-profile server with
`PARLA_SERVER_MEDIA_RELAY=true`, starts a call in the 1 100-member channel,
and opens one WebSocket media session per person from in-process clients.
Audio 120 B every 20 ms from everyone, cameras 4 000 B at 30 frames a second
(about 1 Mbit/s each), a heartbeat a second; payloads carry an SFrame header
and tag (the shape of an encrypted call) with the send time inside. It
reports memory per session (50 sessions, no traffic), idle CPU with 50
sessions, one-way latency with no load (1 sender, 9 receivers), then CPU per
forwarded megabit and latency for 10 people with 4 cameras and for 50
people with 9 cameras (10 s each), and packets missing at the receivers.
The rows have no budget and judge nothing (S§8.6.9 asks for numbers first).

Numbers (medians of three runs, perf profile; the load generator is a debug
build in the same machine, so latency is an upper bound):

| Measurement | Run 1 / 2 / 3 | Median |
|---|---|---|
| Memory per media session | 139.5 / 137.3 / 134.4 KB | 137 KB |
| Idle CPU, 50 sessions, 5 s | 0 / 0 / 0 ms | 0 |
| CPU per forwarded Mbit, 10 people, 4 cameras (40 Mbit/s out) | 3.88 / 5.58 / 5.26 ms | 5.3 ms (21 % of a core) |
| CPU per forwarded Mbit, 50 people, 9 cameras (about 597 Mbit/s out) | 3.93 / 3.67 / 4.40 ms | 3.9 ms (2.35 cores) |
| Latency p99, no load | 16.3 / 14.1 / 13.5 ms (p50 0.67 ms) | 14.1 ms |
| Latency p99, 10 people | 12.9 / 14.6 / 15.5 ms (p50 0.73 ms) | 14.6 ms |
| Latency p99, 50 people | 16.9 / 11.7 / 36.3 ms (p50 3.4 ms) | 16.9 ms |
| Packets missing, 50 people | 0.09 / 0 / 0.07 % | 0.07 % |

The section 12 rows in the same runs: cold start 107 / 39 / 45 ms, idle RSS
with 50 users 53.1 to 53.2 MB, bootstrap p95 5.4 to 6.0 ms, fan-out p99
16.7 / 18.3 / 14.1 ms, idle CPU 0 ms, all within; **RSS per idle socket
137.4 KB against 32 KB, over in all three runs** (the test fails on it). That
row was already open since E4 ("per-socket memory needs a quiet rerun") and
is not from the calls work: a media session costs the same 137 KB, which
points at the WebSocket defaults (tungstenite allocates a 128 KiB read
buffer per connection; neither the event socket nor the media route sets
`read_buffer_size` or `write_buffer_size`). Not changed here.

Decisions. One address bucket for all clients (they all come from
127.0.0.1); the default bitrate keeps the 50-person load inside it. No MLS
group is made, so the relay's SFrame recheck stays off; the header check
itself is a few byte comparisons. A diagnostic run with `TCP_NODELAY` on the
clients gave the same no-load p99 (12.5 ms), so the tail is not client
Nagle; a debug server run at higher load showed p99 1.7 ms, so it is likely
worker wake-up on this virtual machine or Nagle on the server side (the
listener does not set `TCP_NODELAY`).

Client side (no change): `perf:suite` and the merge base `a35dc693` give the
same `idle.mem_mb` (80.3 against 79.2 MB, both over the 60 MB budget since
the GPUI migration) and the same `scroll.dropped_pct` artefact (the first run
0.2 % / 0 %, later runs about 100 % with no frames drawn: the window does not
come to the front on this machine). No regression from the calls work.

Verification: `server:perf` steps by hand through the build wrapper, three
runs, plus the diagnostic run; `cargo fmt --all --check` and `clippy
--workspace --all-targets -D warnings` on the server.

Open items.

- Budgets for S§8.6.9 from these numbers (a spec PR).
- RSS per idle socket over budget: set the WebSocket buffer sizes and
  measure again.
- The latency tail at no load: try `TCP_NODELAY` on the listener.
- `perf:call-native` needs real accounts (owner); `test:perf` as a task runs
  camera and screen capture and a real `.dmg` install among the ignored
  tests, so it was run on the perf crates only.

## 2026-11-28, WebSocket buffer sizes

Built: `apps/server/src/http/ws_buffers.rs` sets a read buffer of 8 KiB and
a write buffer of 0 (each message written as soon as it is queued) on every
WebSocket upgrade: the event socket, the media route and the guest socket.
tungstenite allocated a 128 KiB read buffer per connection by default. The
message and frame limits of each route are unchanged; a frame larger than
the read buffer is assembled across reads, and `calls_media` gains a test
that a media packet larger than 8 KiB still crosses the relay whole.

Numbers (`server:perf`, perf profile, three runs each; before is the branch
tip without the change). The machine was busy with other sessions' builds:
load 52 falling to 15 during the before runs, 40 to 60 during the after
runs, so the latency rows are noisy and only the memory rows compare well.

| Measurement | Before, run 1 / 2 / 3 | After, run 1 / 2 / 3 |
|---|---|---|
| RSS per idle socket (budget 32 KB) | 137.5 / 137.5 / 137.6 KB, over | 16.4 / 16.4 / 16.6 KB, within |
| RSS at 1 000 sockets | 181.0 / 182.4 / 181.1 MB | 64.0 / 63.7 / 63.8 MB |
| Idle RSS, 50 users | 53.4 / 54.9 / 53.5 MB | 48.8 / 48.4 / 48.3 MB |
| Memory per media session | 137.3 / 143.0 / 140.2 KB | 37.8 / 35.2 / 37.4 KB |
| Relay latency p99, no load | 1.21 / 1.27 / 16.35 ms | 4.62 / 3.02 / 8.64 ms |
| Relay latency p99, 50-person load | 52.2 / 53.9 / 106.8 ms | 27.4 / 19.9 / 57.9 ms |
| Fan-out p99, 1 000 users (budget 25 ms) | 64.2 / 25.1 / 296.5 ms | 84.2 / 75.3 / 130.3 ms |

The per-socket row now passes. The fan-out row was over in both sets, and
in the earlier quiet runs it was 14 to 18 ms with the same server, so its
failures here are machine load, not this change; it needs a quiet rerun.
S§12's relay table takes the new memory per media session (37 KB).

Not done: `TCP_NODELAY` on the listener. At load 40 to 60 a p99 comparison
cannot tell a change of a few milliseconds from noise, so it stays an open
item for a quiet machine.

Verification: `cargo fmt --all --check`, `clippy --workspace --all-targets
-D warnings`, `nextest` on the library and `realtime`, `calls_media`,
`calls_guests`, `calls_security`, `calls_security_b`, `subscriptions` on
SQLite and PostgreSQL, and the six perf runs above.

Open items.

- Fan-out p99 and the relay latency tail need a rerun on a quiet machine.
- `TCP_NODELAY` on the listener, measured on a quiet machine.

## 2026-11-30 migrations squashed

Nothing has been released, so no database from an earlier build has to be
upgraded. The 53 SQLite and 53 PostgreSQL migrations are squashed into one
`0001_init.sql` per backend; a fresh database records schema version 1. The
migration numbers named in the log above refer to the history before this
squash. `apps/server/tests/schema_dump.rs` dumps the schema of a fresh database
on both backends (SQLite `sqlite_master`; PostgreSQL columns, constraints,
indexes, triggers, functions, sequences and seeded rows from the catalogs)
against `tests/fixtures/schema/{sqlite,postgres}.txt`; the fixtures were taken
from the full chain before the squash and the squashed files reproduce them
exactly. The runner keeps per-version tracking, the out-of-order apply of a
missing lower version and the compatibility-level refusal; it drops the
backfill of databases from before per-version tracking, the Rust fold pass of
migrations 37 and 38 and the `parla_sha256` SQL function of migration 18.

- 2026-11-30 The integration tests in `apps/server/tests` were regrouped into files named by feature; the test file names in the entries above refer to the files before that regrouping.
