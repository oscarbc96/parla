# Agent Identities, Plan 3: App Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** People see who is behind an agent and can block it, and an admin manages agents from the app without writing JSON.

**Architecture:** Provider-neutral types and `ChatProvider` methods in `domain`, implemented by the native provider over the admin API of plan 1. The badge and block live in the shared components, so the desktop and browser apps both get them. Administration is a new Settings page in the desktop app only.

**Tech Stack:** Rust, GPUI, `domain`, `native`, Fluent catalogs, visual baselines.

**Spec:** `docs/specs/2026-12-24-agent-identities-design.md` (sections 3, 4 and 5). Server side: plan 1, Tasks 7 and 8.

The app has no workspace administration today, so the Agents page is the first. It is a Settings page and not a new window. It is desktop only because the browser app signs in with the `chat` scope alone, while the desktop asks for `chat admin`.

## Global Constraints

- Load the `design-system` and `gpui-pitfalls` skills first. Colours from the theme, sizes from `themes::metrics`; a missing token goes into `docs/design/parla.tokens.json` first.
- Core code stays neutral: no `native` types in `crates/core` or `crates/desktop`; tests use `FakeProvider`. Everything is hidden when the capability is absent, so other providers look the same as today.
- Every text in English, `es` and `ca`, in the `.ftl` catalogs and in the docs, in the same PR.
- Visual scenarios in light and dark for every new state; screenshots and the visual report in the PR; the `design-reviewer` subagent checks it. Performance numbers for `domain`, `store*`, `components` and `settings_window`, or a `Perf-Unaffected` line.
- Every control has an accessible name and works with the keyboard.
- The sponsor is always visible on a profile. No setting hides it.
- An issuer label and a run label are text from outside: plain text, one line, cut at 80 characters, never a link. A run URL opens through the usual link confirmation.
- Builds run through `parla-remote`; signed commits; no em dashes.
- Not in this plan: the native mobile apps, and administration in the browser.

## Review Focus

1. The sponsor's name is not loaded yet: the profile shows "Agent" and fills in the name later, never an id (Task 1, `an_unknown_sponsor_is_not_shown_as_an_id`).
2. The admin loses the admin role while the page is open: the page closes to a sentence, nothing is retried in a loop (Task 4, `losing_admin_closes_the_page`).
3. Two admins edit one role: the second save shows the server's answer and keeps what was typed (Task 5, `a_failed_save_keeps_the_form`).
4. Two workspaces, admin in one only: the page offers only that one (Task 4, `only_administered_workspaces_are_offered`).
5. The admin switches agents off by mistake: a confirmation says how many live sessions end (Task 4, `turning_off_names_the_live_sessions`).

## File map

| File | Responsibility |
|---|---|
| `crates/core/domain/src/agents.rs` (new) | `AgentInfo`, admin types, `AgentCall` |
| `crates/core/domain/src/{model,people,provider,calls,caps}.rs` | Fields, trait methods, capabilities |
| `crates/core/store_sqlite`, `crates/core/store_indexeddb` | Keep `Member.agent` |
| `crates/providers/native/provider/src/{map,provider}.rs`, `agents.rs` (new) | Mapping and requests |
| `crates/desktop/components/src/{message_row,profile_panel}.rs` and the other `app_tag` users | Badge, sponsor line, block |
| `crates/desktop/settings_window/src/agents_page.rs` (new) | Access, roles, sessions, log |
| `crates/desktop/settings_window/src/agent_form.rs`, `agent_presets.rs` (new) | Role form; presets without IO |
| `crates/desktop/settings_window/src/{lib,host}.rs`, `apps/desktop/src/settings_window.rs` | Page, host methods |

---

### Task 1: Badge and sponsor

**Files:** Create `crates/core/domain/src/agents.rs`; modify `domain/src/{lib,model,people}.rs`, both stores, `native/provider/src/map.rs`, `components/src/{message_row,thread_panel,profile_panel,people_directory,channel_details,timeline}.rs`, catalogs, `site/content/docs/(desktop)/messaging{,.es,.ca}.mdx`.

**Interfaces**

```rust
pub struct AgentInfo { pub sponsor: UserId, pub issuer_label: Arc<str> }
// Member and Profile gain
pub agent: Option<Arc<AgentInfo>>,        // one pointer, as Avatar: most members have none
// components
pub enum AuthorTag { App, Agent }
pub fn author_tag(m: &Member) -> Option<AuthorTag>;   // replaces the is_bot checks beside app_tag
```

Copy: tag `AGENT`; profile line "Agent for {sponsor}", second line "Verified by {issuer}". The sponsor's name opens their profile.

- [ ] **Step 1: Failing tests:** `an_agent_survives_the_store` (both stores, and a row written before the change reads as `None`); `the_native_member_maps_its_agent`; `an_agent_shows_the_agent_tag_and_an_app_the_app_tag`; `the_profile_names_the_sponsor`; `an_unknown_sponsor_is_not_shown_as_an_id`; `an_issuer_label_is_one_plain_line`.
- [ ] **Step 2:** Run `mise run test:affected`. Expected: does not compile.
- [ ] **Step 3:** Implement, with a new store migration in each store (merged ones are never edited).
- [ ] **Step 4:** Add scenarios `agent-message` and `agent-profile`; run `mise run test:visual:shots`, `mise run test`, `mise run i18n:check`. Expected: pass; only the new images differ.
- [ ] **Step 5:** Commit `feat(desktop): show which messages come from an agent and who is behind it`.

### Task 2: Block

**Files:** Modify `domain/src/{agents,provider,calls,caps,reduce,state}.rs`, `native/provider/src/{agents,provider,map}.rs`, `components/src/profile_panel.rs`, `apps/desktop/src/{session,provider_calls}.rs`, `apps/web/src/session*`, the `messaging` docs.

**Interfaces**

```rust
// Capabilities
pub bot_block: bool,                       // from the server capability "bot_blocks"
// ChatProvider, default Unsupported
fn blocked_bots(&self) -> BoxFuture<'_, Result<Vec<UserId>, ProviderError>>;
fn set_bot_blocked(&self, u: &UserId, blocked: bool) -> BoxFuture<'_, Result<(), ProviderError>>;
// ProviderCall::SetBotBlocked { user: UserId, blocked: bool }
```

Copy on the profile of an agent or app: "Block", then "Blocked. It cannot message you or notify you." with "Unblock". No confirmation: it is undone with one click.

- [ ] **Step 1: Failing tests:** `block_shows_for_bots_and_agents_only`, `block_is_hidden_without_the_capability`, `a_failed_block_goes_back_and_says_why`, `blocked_bots_load_at_start`, `a_blocked_agent_keeps_its_old_messages`.
- [ ] **Step 2:** Run `mise run test:affected`. Expected: does not compile.
- [ ] **Step 3:** Implement. The list loads once after the bootstrap, not on every profile.
- [ ] **Step 4:** Scenario `agent-profile-blocked`; run `mise run test`, `mise run web:build`. Expected: pass.
- [ ] **Step 5:** Commit `feat(desktop): block an agent or app from its profile`.

### Task 3: Administration in the domain and the provider

**Files:** Modify `domain/src/{agents,provider,caps}.rs`, `domain/src/test_support`, `native/provider/src/{agents,provider,map}.rs`; test `domain/tests/agents.rs`, `native/provider/tests/agents.rs`.

**Interfaces**

```rust
pub agent_admin: bool,   // Capabilities: server capability "agents", and the signed-in user is a workspace admin
pub enum AgentMode { Off, Registered }
pub struct AgentAccess { pub mode: AgentMode, pub guests: bool }
pub struct AgentIssuer { pub id: Arc<str>, pub url: Arc<str>, pub label: Arc<str>, pub single_use: bool,
  pub max_lifetime_s: u64, pub keys: Option<Arc<str>> }                       // uploaded JWKS text
pub struct AgentRole { pub id: Arc<str>, pub user: UserId, pub disabled: bool, pub spec: AgentRoleSpec }
pub struct AgentRoleSpec { /* the fields of plan 1 `RoleSpec`, with domain ids */ }
pub struct AgentSession { pub run_label: Option<Arc<str>>, pub run_url: Option<Arc<str>>, pub created: i64, pub last_used: Option<i64>, pub expires: i64 }
pub struct AgentLogEntry { pub at: i64, pub kind: Arc<str>, pub role: Option<Arc<str>>, pub subject: Option<Arc<str>>, pub reason: Option<Arc<str>> }
pub trait AgentAdmin: Send + Sync {        // ChatProvider::agent_admin(&self) -> Option<&dyn AgentAdmin>, default None
  fn access(&self) -> ..; fn set_access(&self, mode: Option<AgentMode>, guests: Option<bool>) -> ..;
  fn issuers(&self) -> ..; fn save_issuer(&self, id: Option<&str>, i: &AgentIssuer) -> ..; fn delete_issuer(&self, id: &str) -> ..;
  fn roles(&self) -> ..; fn save_role(&self, id: Option<&str>, s: &AgentRoleSpec) -> ..; fn delete_role(&self, id: &str) -> ..;
  fn set_disabled(&self, id: &str, disabled: bool) -> ..; fn sessions(&self, id: &str) -> ..;
  fn test(&self, role: &str, token: &str) -> ..; fn log(&self) -> ..;
}
```

Every method returns `BoxFuture<'_, Result<T, ProviderError>>` with the matching type above; `test` returns `Option<Arc<str>>`, the failed check. A separate trait keeps twelve methods out of `ChatProvider`. These answers are never stored on the device.

- [ ] **Step 1: Failing tests:** `each_method_sends_its_route` (table of method, path and body against a local listener), `a_member_has_no_agent_admin`, `an_old_server_has_no_agent_admin`, `a_refusal_keeps_the_server_sentence`, `the_tested_token_is_not_in_debug_output`.
- [ ] **Step 2:** Run `cargo nextest run -p domain -p native`. Expected: does not compile.
- [ ] **Step 3:** Implement, with an in-memory `AgentAdmin` in `FakeProvider`.
- [ ] **Step 4:** Run the same command. Expected: pass.
- [ ] **Step 5:** Commit `feat(native): manage agent roles over the admin API`.

### Task 4: The Agents page

**Files:** Create `settings_window/src/agents_page.rs`; modify `settings_window/src/{lib,host}.rs`, `apps/desktop/src/settings_window.rs`, catalogs, `site/content/docs/server/agents{,.es,.ca}.mdx`.

**Interfaces**

```rust
Page::Agents                                                    // after Workspaces; hidden when agent_workspaces() is empty
// SettingsHost, default empty and None
fn agent_workspaces(&self, cx: &App) -> Vec<(WorkspaceKey, SharedString)>;
fn agent_admin(&self, ws: &WorkspaceKey, cx: &App) -> Option<Arc<dyn ChatProvider>>;
```

Layout, in this order:

```
Agents                                   [workspace, when more than one]
 Let agents in            Off | Registered agents only
 Agents and guests        [ ] Agents may write where there are guests
 Roles                                                      [Add role]
   Release agent   for Alice   2 running            [Stop] [...]
   Test agent      for Bob     Stopped              [Allow] [...]
 Recent activity     refusals first line says why; newest 200
```

Opening a role shows its running sessions (label, link, started, ends). `...` holds Edit and Delete. Delete says that its messages stay.

- [ ] **Step 1: Failing tests:** `the_page_is_hidden_without_an_administered_workspace`, `only_administered_workspaces_are_offered`, `turning_off_names_the_live_sessions`, `stop_and_allow_change_the_row`, `losing_admin_closes_the_page`, `a_load_error_offers_try_again`, `nothing_is_requested_until_the_page_opens`, `every_control_has_a_name`.
- [ ] **Step 2:** Run `cargo nextest run -p settings_window`. Expected: does not compile.
- [ ] **Step 3:** Implement. The page loads when it opens and after each change; no timer.
- [ ] **Step 4:** Scenarios `settings-agents`, `settings-agents-empty`, `settings-agents-off`; run `mise run test:visual:shots`, `mise run test`, `mise run lint`. Expected: pass.
- [ ] **Step 5:** Commit `feat(desktop): see and stop the agents of a workspace`.

### Task 5: Role form and presets

**Files:** Create `settings_window/src/{agent_form,agent_presets}.rs`; modify `agents_page.rs`, catalogs, the `agents` docs.

**Interfaces**

```rust
pub enum Preset { GitHubActions, Kubernetes, Aws, Custom }
pub struct Filled { pub issuer: AgentIssuer, pub claims: BTreeMap<String, String> }
pub fn fill(p: Preset, input: &PresetInput) -> Result<Filled, FieldError>;
pub fn warnings(issuer: &AgentIssuer, claims: &BTreeMap<String, String>) -> Vec<Warning>;
pub enum Warning { NoSubject, NameInsteadOfId, AnyBranch }
```

| Preset | Asks for | Saves |
|---|---|---|
| GitHub Actions | Repository id, and a branch or an environment | Issuer `https://token.actions.githubusercontent.com`; `repository_id` and `ref = refs/heads/<branch>` or `environment` |
| Kubernetes | Issuer, namespace, service account, optional keys | `sub = system:serviceaccount:<ns>:<name>`; `single_use = false`, `max_lifetime_s = 7200` |
| AWS | Issuer URL of the account, role ARN | `sub = <ARN>` |
| Custom | Issuer, claims | As typed |

The repository id is typed, with the command that prints it beside the field (`gh api repos/OWNER/REPO --jq .id`). The app makes no request to GitHub. An issuer that already exists in the workspace is reused, and its settings are shown before they change.

The form then asks: name, sponsor (the admin by default), "Only these channels" (selected) or "Like a member", read or write for each channel, groups, whom it may message first, session length. "Test a token" pastes a token, shows which check failed, and clears the field.

- [ ] **Step 1: Failing tests:** one for each preset row, exact values; `a_branch_name_with_a_slash_works`; `warnings_name_the_unsafe_conditions` (only `repository`: `NameInsteadOfId`; only `repository_id`: `AnyBranch`; only `ref`: `NoSubject`); `only_these_channels_is_the_default`; `a_failed_save_keeps_the_form`; `a_tested_token_is_cleared_and_not_kept`; `editing_a_role_shows_custom_when_no_preset_matches`.
- [ ] **Step 2:** Run `cargo nextest run -p settings_window`. Expected: does not compile.
- [ ] **Step 3:** Implement. Warnings do not block saving.
- [ ] **Step 4:** Scenarios `settings-agent-form` for each preset; run `mise run test:visual:shots`, `mise run test`, `mise run i18n:check`, `mise run lint`. Expected: pass. Then create a role in the real window against a local server with `mise run app:shot`, and run `parla-agent login` with it if plan 2 is merged.
- [ ] **Step 5:** Commit `feat(desktop): add an agent role from a form`.

## Delivery

One PR for each task. Tasks 1 and 3 need plan 1 Task 7, and can run at the same time. Task 2 needs Task 1 and plan 1 Task 8. Task 4 needs Task 3, and Task 5 needs Task 4. A `design-reviewer` pass on Tasks 1, 2, 4 and 5; a `reviewer` pass on Task 5, because a wrong preset lets the wrong job in.
