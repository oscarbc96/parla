# Agent Identities, Plan 1: Server Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A job with an OIDC token from any trusted issuer assumes a named role on Parla Server and acts as a badged member, limited to the channels, groups and people of that role.

**Architecture:** A provider-neutral token verifier (`auth/oidc.rs`) feeds the OAuth `jwt-bearer` grant. An agent is an ordinary bot with one more way to get a token: a **role**, which is settings on that bot (trusted claims, reach, session length), not a second object. The role's name is the bot's handle and its sponsor is `bots.owner`. Channel access is the bot's ordinary membership plus one store module (`agents.rs`) that answers "may this agent do this here". Access tokens are ordinary bot tokens tied to the role.

**Tech Stack:** Rust, axum, rusqlite and PostgreSQL (both schemas), `jsonwebtoken`, nextest.

**Spec:** `docs/specs/2026-12-24-agent-identities-design.md` (sections 3, 4, 5, 8; phase 1 of section 9)

This is the first of four plans, each shippable alone: **1 server** (this), **2 command line** (`parla`: sign in with a role, then the commands and MCP tools that exist today), **3 app** (badge and sponsor, block, admin page), **4 real providers** (a run against GitHub, Kubernetes and AWS, then their presets in the admin form and the user docs that name them). Asks and `open` mode are later phases of the spec.

## Global Constraints

- Start a fresh branch from `origin/main`. The code on `spike/agent-identities` is a reference: port `oidc.rs`, `Kind::Json` and the test signer and issuer helpers; do not merge the branch.
- No provider name in server code, only in docs and tests: GitHub, Kubernetes and AWS are claims and a URL.
- Grant type `urn:ietf:params:oauth:grant-type:jwt-bearer`. Every refusal answers `400 invalid_grant`, "The assertion was not accepted."; the reason goes to the security log and the action record (Task 7), never to the caller. Tokens never reach a log, an event or an error.
- Reuse before building. Replay state is `auth_state`, the message limit is the server's `RateLimiter`, group membership is `user_group_members`, the policy hook is `PolicyProvider`, the record is the action record of PAR-304, and creating, renaming, taking over and deleting an agent are the existing bot functions and routes. Do not add a table, limiter, trait or log beside them.
- Verifier: RS256 and ES256, algorithm decided by the key, RSA at least 2048 bits, `aud` equal to the server's public URL, 60 s leeway, token at most 16 KiB, no request to an issuer that is not listed.
- Issuer defaults: `single_use = true`, `max_lifetime_s = 3600` (range 60 to 86400). Role session `ttl_s` 60 to 3600, default 900.
- Fixed limits, not settings: 32 issuers per workspace, the existing `MAX_BOTS` (100, agents included), 500 live sessions per role, 20 claims per role, 60 new messages at once and then one a second per agent (Task 5). Claims match by exact string only. The limits stop accidents, such as an agent in a loop; they are not a licence check.
- Agents do not talk with guests unless an admin allows it (`guests`, default `false`). Plain bots do not change.
- Task 2 creates every table of this plan. A merged migration is never edited, because each merge can ship as a beta. Every table goes into both `migrations/0002_agents.sql` and `migrations_pg/0002_agents.sql`, with `min_binary: 2` and `BINARY_LEVEL = 2`: an older binary would ignore the channel limits. PAR-304 has migration `0003`; when it merges first, keep the number `0002` and take the next free binary level in both places.
- An agent is never an admin. The scopes `admin`, `subscriptions` and `commands` are refused in a role: a webhook or a command registered by a job would outlive its session.
- Docs in `site/content/docs/protocol/` in English, `es` and `ca`, in the same PR as the behaviour. Never edit `apps/server/inputs.sha256`.
- Gates: `mise run server:lint`, `mise run server:test`, `mise run lint`. Builds run through `parla-remote`; signed commits; no em dashes.
- Task 6 waits for PAR-292 (sockets close on revocation) and Task 7 for PAR-304 (the action record). Use what they leave; do not build a second mechanism.

## Review Focus

1. A role is narrowed while its job is connected: the removed channel must stop delivering at once (Task 3, `narrowing_a_role_removes_it_from_the_channel`).
2. Two jobs of one new role start at the same moment: one bot, two sessions, no error (Task 4, `two_first_exchanges_share_one_bot`).
3. A Kubernetes pod signs in twice with the same file token: works when the issuer allows reuse, refused otherwise (Task 4, `reuse_follows_the_issuer`).
4. An admin who is not in a private channel names it in a role: refused without revealing the channel (Task 3, `a_private_channel_needs_its_member`).
5. Someone invites a channel-limited agent to another channel: a clear refusal, not a silent removal later (Task 3, `a_listed_agent_cannot_be_invited_elsewhere`).
6. A stopped agent left a scheduled message: it does not go out, not even after the agent is allowed again (Task 6, `a_stopped_agents_scheduled_message_is_not_sent`).
7. A guest joins a channel where an agent already posts: the agent's next post is refused with the reason, and works again when the guest leaves (Task 5, `a_guest_joining_silences_the_agent_there`).

## File map

| File (under `crates/server/`) | Responsibility |
|---|---|
| `http/src/auth/oidc.rs` (new) | Verify a token against an issuer. Knows nothing of agents |
| `store/src/agents.rs` (new) | Issuers, roles, grants, sessions, access questions |
| `store/src/migrations{,_pg}/0002_agents.sql` (new) | Schema |
| `ext/src/policy.rs` | `PolicyProvider` also decides on agents |
| `http/src/http/agents.rs` (new) | Admin routes and the grant |
| `http/src/http/bots.rs` | `agent` in a bot's answer |
| `http/tests/agents.rs`, `store/tests/agents.rs` (new) | Tests; add each as `mod agents;` in its `it.rs` |
| `store/src/{ops,convs,people,search,automation}.rs` | Call the access questions; stop one bot |
| `crates/core/protocol/src/{workspace,caps}.rs` (root workspace) | `Member.agent`, capability `agents` |

---

### Task 1: Token verifier

**Files:** Create `http/src/auth/oidc.rs`; modify `http/src/auth/mod.rs`, `http/src/previews/fetch.rs`, `http/src/state.rs`; test `http/tests/oidc.rs`, helpers `test_support/src/oidc.rs`.

**Interfaces**

Produces:

```rust
pub struct IssuerPolicy { pub url: String, pub max_lifetime_s: u64, pub jwks: Option<Value> } // Some: uploaded keys, never fetched
pub struct Verified { pub issuer: String, pub sub: String, pub token_key: String, pub expires_s: u64, pub claims: Map<String, Value> }
pub type Refusal = &'static str;
pub fn unverified_issuer(token: &str) -> Result<String, Refusal>;
impl Verifier { pub async fn verify(&self, st: &AppState, issuer: &IssuerPolicy, audience: &str, token: &str) -> Result<Verified, Refusal>; }
// test_support::oidc
pub enum Signer; pub struct Issuer { pub rx: Receiver, pub key: Signer, pub url: String }
pub async fn issuer() -> Issuer;
```

`token_key` is `sha256(issuer + "\n" + jti)`, or the hash of the signing input without a `jti` (an ES256 signature has a second valid form). The verifier keeps no replay state; Task 4 does. `Verifier` lives in `AppState` as `oidc`.

- [ ] **Step 1: Failing tests** in `http/tests/oidc.rs`, calling `verify` on a started server's state, one assertion per row:
  - `good_tokens_pass`: ES256 and RS256; `aud` as a string and as an array.
  - `bad_tokens_are_refused`: table of expired, future `iat`, future `nbf`, lifetime above `max_lifetime_s`, wrong `aud`, no `sub`, `alg: none`, `HS256` signed with the public key, RS256 header on an EC key, `crit` present, unknown `kid`, tampered payload, 17 KiB token.
  - `a_malleated_signature_has_the_same_token_key`.
  - `uploaded_keys_cause_no_request`: `jwks: Some(..)`, assert `iss.rx` received 0 hits.
  - `an_unknown_kid_refetches_once_a_minute`: 5 tokens with a new `kid`, at most 2 fetches of `/jwks`.
  - `a_discovery_document_naming_another_issuer_is_refused` (`/liar`).
- [ ] **Step 2:** Run `cargo nextest run -p server_http -E 'test(/^oidc::/)'`. Expected: does not compile, `Verifier` missing.
- [ ] **Step 3:** Use `jsonwebtoken` 12 (`default-features = false, features = ["rust_crypto"]`: pure Rust, the same `p256` and `sha2` the server has) for decoding, signature and `exp`, `nbf` and `aud`. The spike did this by hand; do not port that part. Allow only the algorithm of the chosen key, turn `nbf` checking on and set the leeway to 60 s. The library does not check these, so they stay ours: token size, any `crit`, RSA under 2048 bits, `use` and `alg` of the key, `iat`, lifetime, `sub`, `token_key`. If `cargo deny check` refuses the library, stop and ask; do not go back to hand-written code.
- [ ] **Step 4:** Port the rest of the spike's `oidc.rs` (discovery and the key cache), moving the lifetime limit into `IssuerPolicy` and removing `Replay` and `settings`. Move the signer and issuer helpers to `test_support`.
- [ ] **Step 5:** Run the same command, then `mise exec -- cargo deny check` in `apps/server`. Expected: all pass.
- [ ] **Step 6:** Commit `feat(server): verify tokens of outside OIDC issuers`.

### Task 2: Issuers and roles in the store

**Files:** Create both `0002_agents.sql`, `store/src/agents.rs`, `store/tests/agents.rs`; modify `store/src/{migrate,automation,ws_delete}.rs`, `store/src/pg/mod.rs`.

**Schema** (SQLite form; the PostgreSQL file mirrors it as `0001` does)

```sql
-- min_binary: 2
CREATE TABLE agent_issuers (id TEXT PRIMARY KEY, workspace TEXT NOT NULL, url TEXT NOT NULL,
  label TEXT NOT NULL, single_use INTEGER NOT NULL DEFAULT 1, max_lifetime_s INTEGER NOT NULL DEFAULT 3600,
  jwks_json TEXT, created INTEGER NOT NULL, UNIQUE (workspace, url));
CREATE TABLE agent_roles (bot TEXT PRIMARY KEY, workspace TEXT NOT NULL,       -- a bot with a row here is an agent
  issuer TEXT NOT NULL REFERENCES agent_issuers(id), claims_json TEXT NOT NULL,
  reach TEXT NOT NULL, message_reach TEXT NOT NULL, scopes TEXT NOT NULL, ttl_s INTEGER NOT NULL,
  disabled INTEGER NOT NULL DEFAULT 0, created INTEGER NOT NULL);
CREATE INDEX agent_roles_workspace ON agent_roles(workspace);
CREATE TABLE agent_grants (bot TEXT NOT NULL, conversation TEXT NOT NULL, access TEXT NOT NULL,
  PRIMARY KEY (bot, conversation));
CREATE TABLE agent_message_groups (bot TEXT NOT NULL, "group" TEXT NOT NULL,
  PRIMARY KEY (bot, "group"));                                         -- whom it may message first
CREATE TABLE agent_sessions (pat TEXT PRIMARY KEY, bot TEXT NOT NULL, run_label TEXT, run_url TEXT);
CREATE INDEX agent_sessions_bot ON agent_sessions(bot);
CREATE TABLE agent_blocks (user TEXT NOT NULL, agent TEXT NOT NULL, created INTEGER NOT NULL,
  PRIMARY KEY (user, agent));                                           -- Task 8
```

The groups a role belongs to are not stored here: its bot is a row in the existing `user_group_members`, and `RoleSpec.groups` is read from and written there. Used tokens go in the existing `auth_state` (Task 4).

**Interfaces**

Produces (on `SqliteStorage`; every method takes `ws` and `actor` first and requires a workspace admin):

```rust
pub enum Reach { Listed, Member }           // stored "listed" | "member"
pub enum MessageReach { Anyone, Groups, Nobody }
pub enum Access { Read, Write }
pub struct RoleSpec { pub issuer: Id, pub claims: BTreeMap<String, String>,
  pub sponsor: Id, pub reach: Reach, pub channels: BTreeMap<Id, Access>, pub groups: Vec<Id>,
  pub message_reach: MessageReach, pub message_groups: Vec<Id>, pub scopes: Vec<String>, pub ttl_s: u64 }
pub struct RoleRow { pub bot: Id, pub disabled: bool, pub spec: RoleSpec }     // BotRow gains `agent: Option<RoleRow>`
pub fn put_agent_issuer(&self, ws, actor, id: Option<&str>, spec: IssuerSpec) -> Result<IssuerRow>;
pub fn delete_agent_issuer(&self, ws, actor, id) -> Result<()>;   // Conflict while a role uses it
pub fn put_agent_role(&self, ws, actor, bot: &str, spec: RoleSpec) -> Result<Committed<RoleRow>>;   // sets or replaces
```

An admin makes an agent in two steps: `create_bot`, as today, then `put_agent_role` on that bot, which also sets `bots.owner` to the sponsor. The sponsor needs no `create_bots`. A failure between the steps leaves a bot without a token. `list_bots` and `get_bot` show the role, so there is no second list.

`put_agent_role` answers `Conflict` for a bot that has live tokens, subscriptions, commands or an integration, unless it is already an agent: the admin ends those first, nothing is revoked silently. Afterwards `no_integration_bot` covers agents too: no subscription, no command, and an ordinary token only when its owner is also an admin (the no-OIDC path of the spec). There is no way back to a plain bot; `delete_bot` deletes the agent, and `remove_bot` removes its rows.

- [ ] **Step 1: Failing tests** in `store/tests/agents.rs`:
  - `a_role_moves_its_bot_to_the_sponsor`: sponsor is a plain member while `create_bots` is `admins`; `bot.owner == sponsor`.
  - `a_bot_in_use_does_not_become_an_agent`: one case each for a live token, a subscription, a command and an integration.
  - `an_agent_gets_no_subscription_command_or_ordinary_token`: asked for by a sponsor who is a plain member.
  - `deleting_the_bot_deletes_the_role`.
  - `a_role_needs_a_claim`: empty `claims` is `InvalidRequest`; a role with only `{"ref": "x"}` is accepted by the store (which claim identifies a subject depends on the issuer; the app warns).
  - `bad_roles_are_refused`: guest sponsor, bot sponsor, deactivated sponsor, each of the scopes `admin`, `subscriptions` and `commands`, `ttl_s` 59 and 3601, 21 claims, unknown issuer, a bot of another workspace.
  - `only_admins_touch_roles_and_issuers`.
  - `an_issuer_in_use_cannot_be_deleted`.
  - `deleting_a_workspace_leaves_no_agent_rows`.
- [ ] **Step 2:** Run `cargo nextest run -p server_store -E 'test(/^agents::/)'`. Expected: does not compile.
- [ ] **Step 3:** Add the migrations and implement. `create_bot` does not change.
- [ ] **Step 4:** Run the same command, then the PostgreSQL suite as `docs/server/operations.md` describes. Expected: pass.
- [ ] **Step 5:** Commit `feat(server): store agent issuers and roles`.

### Task 3: What a role reaches

**Files:** Modify `store/src/agents.rs`, `ops.rs`, `convs.rs`, `people.rs`, `search.rs`; test `store/tests/agents.rs`.

**Interfaces**

Consumes: Task 2 types. Produces, in `store::agents`:

```rust
pub(crate) fn reach_of(conn: &Connection, user: &str) -> Result<Option<Reach>>;   // None: not an agent
pub(crate) fn require_write(conn: &Connection, user: &str, conv: &str) -> Result<()>;
pub(crate) fn require_first_contact(conn: &Connection, ws: &str, agent: &str, people: &[Id]) -> Result<()>;
pub(crate) fn reconcile(tx: &mut Tx, ws: &str, bot: &str) -> Result<()>;     // put_agent_role calls it from here on
```

Rules:
- `reconcile` makes the bot's channel memberships equal to its listed channels plus the linked channels of the groups its bot is in. Joining is the existing `join_group_channels`; `reconcile` adds what that does not do, the removals. It drops others only for `Listed`. It runs when the role is saved and when a group's channels or members change.
- Only a workspace admin may add an agent to a user group, even where members manage groups: the group's channels widen the role.
- `Listed` agents cannot join, create or be invited to channels. `Member` agents read, search and join public channels as a member does; today's plain bots do not change.
- `require_write` refuses a channel granted as `read`: messages, edits, files, reactions, pins and topic. Direct messages are always writable.
- `require_first_contact` runs in `open_direct` only when the conversation does not exist yet. A person may always open one with an agent.
- A private channel passes the existing `may_hand_out` for the admin who saves the role.

- [ ] **Step 1: Failing tests:**
  - `a_listed_agent_is_in_exactly_its_channels`: `#releases` write, `#incidents` read, a group linked to `#ops`; membership is those 3.
  - `read_means_read`: in `#incidents`, history works; post, react and pin are `Forbidden`.
  - `a_listed_agent_cannot_join_or_create`.
  - `a_listed_agent_cannot_be_invited_elsewhere`: `Forbidden`, message "This agent only works in the channels of its role."
  - `a_member_agent_reads_and_joins_public_channels`; and `a_plain_bot_still_cannot_read_unjoined_channels`.
  - `first_contact_follows_the_groups`: `engineers` allowed, another member `Forbidden`, `Nobody` refuses all, and after that member writes first the agent can answer.
  - `a_private_channel_needs_its_member`: an admin outside it gets `NotFound`.
  - `narrowing_a_role_removes_it_from_the_channel`; `a_channel_added_to_the_group_reaches_the_agent`; `only_an_admin_adds_an_agent_to_a_group`.
- [ ] **Step 2:** Run the Task 2 command. Expected: the new tests fail on assertions.
- [ ] **Step 3:** Implement the functions and call them from `require_read`, `join_conversation`, `create_conversation_chain`, `add_members_inner`, `open_direct`, `require_can_post`, the reaction and pin writes, `search.rs:394`, `set_group_channels`, `set_group_members` and `delete_user_group`.
- [ ] **Step 4:** Run `cargo nextest run -p server_store -p server_http`. Expected: all pass, `bots::` included.
- [ ] **Step 5:** Commit `feat(server): limit agents to the channels, groups and people of their role`.

### Task 4: Assuming a role

**Files:** Create `http/src/http/agents.rs`, `http/tests/agents.rs`; modify `http/src/http/{auth,mod}.rs`, `store/src/{agents,auth_state,automation}.rs`, `ext/src/{lib,policy}.rs`, `http/src/state.rs`.

**Interfaces**

Consumes: `Verifier::verify`, `RoleRow`. Produces:

```rust
// ext/src/policy.rs: one more method of the existing trait. It can only refuse; the built-in allows.
pub struct AgentRequest<'a> { pub org: &'a str, pub workspace: &'a str, pub issuer: &'a str, pub subject: &'a str,
  pub role: &'a str, pub scopes: &'a [String], pub ttl_s: u64 }
pub trait PolicyProvider { /* adjust, check, and: */ fn check_agent(&self, _r: &AgentRequest<'_>) -> Option<String> { None } }  // Some(reason): recorded, never sent to the caller
// store
pub struct NewSession<'a> { pub role: &'a str, pub token_key: Option<&'a str>, pub token_expires_s: u64,
  pub shown: &'a str, pub hash: &'a str, pub expires_us: u64, pub run_label: Option<&'a str>, pub run_url: Option<&'a str> }
pub fn open_agent_session(&self, ws: &str, s: NewSession<'_>) -> Result<PatRow>;
```

Request form: `grant_type`, `assertion`, `workspace`, `role` (the bot's handle), optional `run_label` (80 characters) and `run_url` (https, 500). The run fields are the job's own words, so they are stored as unverified. Answer: `access_token`, `token_type`, `expires_in`, `scope`, `user_id`; no refresh token.

`open_agent_session` does everything in one transaction: role enabled, sponsor active, `token_key` unused (`None` when the issuer allows reuse), insert. A used token is an `auth_state` row of kind `agent_token` that expires with the token; split the body of `auth_state_put_new` into a function that takes the open transaction and call that. The hourly job already purges the table. Task 5 adds the session limit. It also deletes expired rows. The mode is the workspace setting `agent_access`, `off` or `registered`, default `off`.

- [ ] **Step 1: Failing tests** in `http/tests/agents.rs`:
  - `a_job_assumes_a_role_and_talks`: exchange, post in `#releases`, message Bob, receive Bob's reply on the socket.
  - `off_and_unlisted_issuers_cause_no_request`.
  - `every_refusal_looks_the_same`: unknown role, other role's claims, disabled role, mode off, wrong workspace; identical status and body.
  - `every_claim_must_match`: role with `repository_id` and `ref`; a token with another `ref` is refused.
  - `reuse_follows_the_issuer`; `a_used_token_stays_used_after_a_restart` (restart on the same data directory).
  - `two_first_exchanges_share_one_bot`: `tokio::join!` of two.
  - `a_deactivated_sponsor_ends_the_agent`.
  - `a_policy_can_refuse_but_not_widen`.
  - `successes_do_not_use_up_the_address_throttle`: 40 exchanges from one address.
- [ ] **Step 2:** Run `cargo nextest run -p server_http -E 'test(/^agents::/)'`. Expected: fail with `unsupported_grant_type`.
- [ ] **Step 3:** Implement. Agent sessions skip `MAX_BOT_TOKENS`; ordinary bot tokens keep it.
- [ ] **Step 4:** Run the same command. Expected: pass.
- [ ] **Step 5:** Commit `feat(server): let a job assume an agent role with its OIDC token`.

### Task 5: Limits and guests

**Files:** Modify `store/src/{agents,ops,convs}.rs`, `http/src/http/{limits,call_guests,messages,commands,content_extras}.rs`; test `store/tests/agents.rs`, `http/tests/agents.rs`.

**Interfaces**

Consumes: Task 3 `reach_of` and `require_write`, Task 4 `open_agent_session`. Produces, in `store::agents`:

```rust
pub const MAX_AGENT_SESSIONS: u32 = 500;               // live, per role
pub const AGENT_MESSAGES_PER_MINUTE: u32 = 60;         // per agent, all its sessions together; used by http
pub fn agent_guests(&self, ws, actor) -> Result<bool>;                 // default false
pub fn set_agent_guests(&self, ws, actor, allowed: bool) -> Result<()>;
```

Rules:
- The guest switch is `agent_guests` in the workspace's `settings_json`. It is the only setting of this task.
- The message limit is a bucket of the existing `RateLimiter`, keyed by organisation and bot, not by token: 60 at once, then one a second. Use the `take` helper of `http/call_guests.rs`, moved to `http/limits.rs`, and call it beside each `policy_check(.., "post")` when the author is an agent. It lives in memory, so each server node counts apart and a restart starts again: enough to stop a loop.
- Only new messages count, not edits or reactions. A scheduled message counts when it is scheduled.
- Over the limit: `429` with `Retry-After` and `detail` `{retry_after_s}`, as the helper already answers.
- Too many sessions: `400 invalid_grant` like every refusal, reason `too_many_sessions`.
- With `agent_guests` false, `require_write` refuses an agent in any conversation that has a guest, channels included, and `open_direct` refuses a conversation that has both an agent and a guest, whoever opens it. `Forbidden`: "Agents cannot write where there are guests. An admin can allow it." Reading is unaffected. The check runs at each write, so a person who becomes a guest counts at once.

- [ ] **Step 1: Failing tests:**
  - `session_501_is_refused_and_expired_ones_do_not_count`.
  - `message_61_waits`: two sessions of one role share the 60; with the clock still, the 61st answers `429` with `Retry-After`; allowed after the clock moves 1 s; a person and a plain bot in the same channel are not limited.
  - `guests_are_off_by_default`: agent to guest, guest to agent, and a group conversation with both are `Forbidden`; all work after `set_agent_guests(true)`; a plain member cannot change it.
  - `a_guest_joining_silences_the_agent_there`: the next post is `Forbidden`, history still reads, and posting works after the guest leaves.
- [ ] **Step 2:** Run `cargo nextest run -p server_store -p server_http -E 'test(/^agents::/)'`. Expected: does not compile, `set_agent_guests` missing.
- [ ] **Step 3:** Implement. Check the limit only for agents, so people pay one indexed lookup at most.
- [ ] **Step 4:** Run the same command, then the PostgreSQL suite. Expected: pass.
- [ ] **Step 5:** Commit `feat(server): slow down looping agents and keep agents away from guests`.

### Task 6: Stopping agents

**Files:** Modify `store/src/{agents,automation}.rs`, `http/src/http/agents.rs`; test `http/tests/agents.rs`.

An agent's bot is active only while the mode is `registered`, its role is not disabled and its sponsor is active. `refresh_agent` applies that rule after every change that touches it: mode, disable, allow, sponsor, `takeover_bot`. Stopping goes through `stop_bot`, the body `retire_bots_of` has today for each bot: tokens revoked, subscriptions disabled, account deactivated. That is what stops a scheduled message, which needs no session: `deliver_scheduled` marks it failed for a deactivated author, and it stays failed when the agent is allowed again. Deleting is the existing `delete_bot`.

**Interfaces** Produces (the first three return the ended session ids, for the mechanism PAR-292 leaves):

```rust
pub fn set_agent_disabled(&self, ws, actor, bot, disabled: bool) -> Result<Committed<Vec<Id>>>;
pub fn set_agent_mode(&self, ws, actor, mode: AgentMode) -> Result<Committed<Vec<Id>>>;     // Off stops every agent
pub(crate) fn refresh_agent(tx: &mut Tx, ws: &str, bot: &str) -> Result<Vec<Id>>;
pub(crate) fn stop_bot(tx: &mut Tx, ws: &str, bot: &str) -> Result<()>;           // automation.rs
pub fn end_agent_session(&self, bearer_hash: &str) -> Result<Option<Id>>;        // through POST /oauth/revoke
```

- [ ] **Step 1: Failing tests.** For each cause (disable, bot deleted, mode off, sponsor deactivated, issuer's keys replaced, claims, scopes or issuer of the role changed): the next request is `401` and the open socket closes with `4003`. Plus `a_job_can_end_its_own_session`, `a_new_sponsor_keeps_the_agent` (bot owner moves, session survives, old sponsor leaving changes nothing), `a_deleted_agent_keeps_its_messages`, `a_stopped_agents_scheduled_message_is_not_sent` (disable and mode off; still not sent after it is allowed again), `turning_the_mode_on_wakes_only_allowed_agents` (one disabled, one whose sponsor left: both stay stopped), `takeover_does_not_wake_a_disabled_agent`.
- [ ] **Step 2:** Run the Task 4 command. Expected: the new tests fail.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run it again. Expected: pass.
- [ ] **Step 5:** Commit `feat(server): stop agents at once`.

### Task 7: Admin API, record and docs

**Files:** Modify `http/src/http/{agents,bots}.rs`, `base/src/auth/scopes.rs`, `store/src/agents.rs`, `crates/core/protocol/src/{workspace,caps}.rs`; docs `site/content/docs/protocol/{automation,authentication,administration,capabilities}{,.es,.ca}.mdx`.

**Interfaces** Produces, all under `/v1/workspaces/{w}` and needing an admin with the `admin` scope:

| Route | Methods |
|---|---|
| `/agent-access` | `GET`, `PUT {mode, guests}`; a missing field keeps its value |
| `/agent-issuers`, `/agent-issuers/{id}` | `GET`, `POST`; `PUT`, `DELETE` |
| `/bots/{id}/agent` | `GET`, `PUT` (the role) |
| `/bots/{id}/agent/disabled` | `PUT {disabled}` |
| `/bots/{id}/agent/sessions` | `GET`: run label, url, created, last used, expires |
| `/bots/{id}/agent/test` | `POST {assertion}`: which check failed; opens no session, uses up no token |

Creating, listing, renaming, taking over and deleting are the `/bots` routes of today, with their rules of today: the sponsor may rename or delete the agent, as any bot they own, but not change its role. A bot in `GET /bots` and `GET /bots/{id}` gains an optional `agent`.

The scope table is not applied to browser and desktop sessions (found in PR #961), so these handlers check both the admin role and the `admin` scope themselves. An admin's browser session has `chat` only and gets `403`.

`Member` gains `#[serde(default, skip_serializing_if = "Option::is_none")] pub agent: Option<AgentInfo>` with `AgentInfo { sponsor: Id, issuer_label: String }`. Capability string `agents`.

Record: use the action record of PAR-304, with its names and its way to write; nothing goes to the integration log. Each entry is written in the transaction of its change:

| What | Actor | Target | Identifiers |
|---|---|---|---|
| Role saved, agent stopped, agent allowed | The admin | The bot | Issuer id, sponsor |
| Issuer added, changed, removed | The admin | The issuer | |
| Mode or guest switch changed | The admin | The workspace | The setting's name |
| Session opened | The bot | The bot | Session id, issuer id, subject, sponsor |
| Session refused | `system` | The bot, when the role exists | Issuer id, subject, reason |

- The record holds no email addresses, so a subject that contains `@` is written as its SHA-256.
- A refusal is recorded only after the token's signature was checked. Earlier ones come from anybody, so they get only the security log line that every failed sign-in has, and the address throttle.
- PAR-305 and PAR-306 record bots, settings and token exchanges in general. Whichever merges second removes the double entry.
- There is no log route here: an admin finds why a job is refused with `/bots/{id}/agent/test`.

- [ ] **Step 1: Failing tests:** `admin_routes_refuse_members_bots_and_tokens_without_admin` (every route in the table); `an_admins_chat_session_is_refused` (every route, with a browser session of scope `chat`); `the_member_list_shows_the_sponsor`; `an_observer_sees_exchanges_and_refusals_without_the_token` (search every field for the assertion and the access token); `the_role_test_names_the_failed_check_and_uses_nothing`; `each_change_has_one_action_record` (one case per row of the record table); `an_unsigned_token_writes_no_action_record`; `a_partial_access_change_keeps_the_rest`; and the existing scope-table test, which fails for an unlisted route.
- [ ] **Step 2:** Run the Task 4 command. Expected: fail.
- [ ] **Step 3:** Implement. Check the role before parsing the body, so a member always gets `403`.
- [ ] **Step 4:** Write the docs in the three languages, with one custom issuer example, the fixed limits and the guest rule. Do not claim support for a named provider before plan 4.
- [ ] **Step 5:** Run `mise run server:lint`, `mise run server:test`, `mise run lint`, `mise run site:check-translations`. Expected: pass.
- [ ] **Step 6:** Commit `feat(server): manage agent roles and see what agents did`.

### Task 8: Block an agent

**Files:** Modify `store/src/{agents,ops}.rs`, `http/src/http/agents.rs`, the three `people` docs; test `http/tests/agents.rs`.

**Interfaces** Uses `agent_blocks` from Task 2. Routes for any member: `GET /v1/me/blocked-agents`, `PUT` and `DELETE /v1/me/blocked-agents/{user}`. Plain bots can be blocked too; people cannot (`400`). Capability string `bot_blocks`, apart from `agents`, so an app knows whether to offer it.

- [ ] **Step 1: Failing tests:** `a_blocked_agent_cannot_message_the_person` (new and existing direct conversation: `403`, "This person does not accept messages from this agent."); `a_blocked_agent_does_not_notify` (a mention in a shared channel raises no mention count or push for that person); `blocking_twice_and_unblocking`; `a_person_cannot_be_blocked`.
- [ ] **Step 2:** Run the Task 4 command. Expected: fail.
- [ ] **Step 3:** Implement in `open_direct`, `post_message_via` and the mention counting.
- [ ] **Step 4:** Run `mise run server:test`. Expected: pass.
- [ ] **Step 5:** Commit `feat(server): block an agent or bot`.

## Delivery

One PR for each task, in order, each behind mode `off`. Tasks 1 and 2 change nothing a user sees. The mode can only be turned on from Task 7, after the limits and the guest rule are in. Before Task 4 merges, a real GitHub token has passed the verifier (plan 4, Task 1). Task 6 needs PAR-292 and Task 7 needs PAR-304. A `reviewer` pass is required on Tasks 1, 3, 4 and 5 before merge: a mistake there lets the wrong agent in or shows it the wrong channel or person.
