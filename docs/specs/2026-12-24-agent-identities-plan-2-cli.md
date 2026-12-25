# Agent Identities, Plan 2: Command Line Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A job, a container or an AI agent signs in to Parla Server with its OIDC token and then writes, reads and waits for answers, from a shell or through MCP.

**Architecture:** A small binary, `parla-agent`, in `apps/agent`. It exchanges a token for a role session, keeps that session in a private file, and talks through the existing `NativeProvider` (`domain::ChatProvider`). Its MCP server is the existing `mcp::server::ParlaServer` over a new backend that calls the provider directly.

**Tech Stack:** Rust, tokio, clap, `native`, `domain`, `mcp`, nextest.

**Spec:** `docs/specs/2026-12-24-agent-identities-design.md` (sections 3 and 4). Server side: plan 1, Tasks 4 and 7.

Why not the `parla` command: `parla` is the desktop app. Its shell commands talk to the running, signed-in app over a local socket. A CI job has no app, no screen and no signed-in person.

## Global Constraints

- Binary `parla-agent`, crate `parla_agent`, licence MPL-2.0, root workspace, own version on the 0.0.x line. No GPUI, keychain, D-Bus or audio library in its dependency tree.
- No provider name (GitHub, Kubernetes, AWS) in this plan's code. A token comes from a file, a variable, a command or standard input.
- The OIDC token is never accepted as a command-line argument, never written to disk and never printed. The access token is written only to the session file, mode `0600`, in a directory with mode `0700`.
- Exit codes: `0` done, `1` failed, `2` wrong usage, `3` not signed in, refused or session ended, `4` a wait timed out.
- Results go to standard output, everything else to standard error. `--json` prints one JSON object per line.
- What people write is untrusted input for the agent. Output marks it the way the MCP server does today (`mcp::render`).
- English text only: the reader is a program or its operator. Help text and docs use the same words.
- Builds run through `parla-remote`; signed commits; no em dashes. Docs in English, `es` and `ca`.

## Review Focus

1. Bob answers between `send` and `wait`: the answer is found, not missed (Task 2, `an_answer_before_the_wait_is_found`).
2. The connection drops during a wait and Bob answers meanwhile: found after the reconnect (Task 2, `an_answer_during_a_disconnect_is_found`).
3. Two people have the display name "Bob": nothing is sent to a guess (Task 2, `a_display_name_is_not_a_destination`).
4. The session ends in the middle of a long MCP conversation: it renews by itself when the source can give a new token, otherwise the tool says to sign in again (Task 3, `a_session_near_its_end_is_renewed`, `an_unrenewable_session_says_so`).
5. Two jobs on one self-hosted runner: each keeps its own session through `PARLA_AGENT_SESSION` (Task 1, `the_session_path_can_be_set`).

## File map

| File | Responsibility |
|---|---|
| `apps/agent/src/main.rs` (new) | Arguments to commands, exit codes |
| `apps/agent/src/source.rs` (new) | Where the OIDC token comes from |
| `apps/agent/src/session.rs` (new) | The session file, exchange, renewal, opening a provider |
| `apps/agent/src/talk.rs` (new) | Destinations, send, read, wait over `ChatProvider` |
| `apps/agent/src/mcp.rs` (new) | `mcp::backend::Backend` over `ChatProvider` |
| `apps/agent/tests/it.rs` (new) | Tests over `FakeProvider` and a local HTTP listener |
| `crates/providers/native/provider/src/auth.rs` | `assume_role`, the protocol side of the exchange |
| `crates/desktop/mcp/src/{registry,server,backend}.rs` | Two tools that only an agent gets |
| `apps/server/tests/agent_cli.rs` (new) | Real server, real binary, fake issuer |

---

### Task 1: Sign in

**Files:** Create `apps/agent/{Cargo.toml,src/main.rs,src/lib.rs,src/source.rs,src/session.rs,tests/it.rs,tests/session.rs}`; modify `Cargo.toml` (members), `crates/providers/native/provider/src/auth.rs`, `CLAUDE.md` and `CONTRIBUTING.md` (layout lines); test `crates/providers/native/provider/tests/auth.rs`.

**Commands**

```
parla-agent login --server URL --workspace ID --role NAME
                  (--token-file PATH | --token-env NAME | --token-command CMD | --token-stdin)
                  [--run-label TEXT] [--run-url URL]
parla-agent whoami [--json]      # role, workspace, server, seconds left
parla-agent logout               # ends the session on the server, removes the file
```

**Interfaces**

Consumes: `POST /oauth/token` and `POST /oauth/revoke` of plan 1. Produces:

```rust
// native::auth
pub struct AssumeRole<'a> { pub assertion: &'a str, pub workspace: &'a str, pub role: &'a str,
  pub run_label: Option<&'a str>, pub run_url: Option<&'a str> }
pub async fn assume_role(http: &http::Client, address: &str, r: &AssumeRole<'_>) -> Result<Tokens, ProviderError>;
pub async fn end_session(http: &http::Client, address: &str, access: &str) -> Result<(), ProviderError>;
// parla_agent::source
pub enum Source { File(PathBuf), Env(String), Command(String), Stdin }
impl Source { pub fn read(&self) -> Result<String, AgentError>; pub fn renewable(&self) -> bool; }  // File and Command
// parla_agent::session
pub struct Saved { pub server: String, pub workspace: String, pub role: String, pub user_id: String,
  pub access_token: String, pub expires_at: i64, pub source: Source, pub run_label: Option<String>, pub run_url: Option<String> }
pub fn path() -> PathBuf;
pub async fn login(..) -> Result<Saved, AgentError>;
pub async fn open(saved: &Saved) -> Result<Arc<dyn ChatProvider>, AgentError>;   // NativeFactory::new with one with_token account
```

`path()` is `$PARLA_AGENT_SESSION`, else `$XDG_RUNTIME_DIR/parla-agent/session.json`, else `<user state directory>/parla-agent/session.json`. A `Command` source runs through the platform shell with a 30 s limit; an error shows its exit code, never its output.

- [ ] **Step 1: Failing tests**
  - In `native`: `assume_role_sends_the_jwt_bearer_form` (exact form fields against a local listener), `a_refused_assertion_is_unauthorised`, `debug_output_hides_the_assertion`.
  - In `apps/agent`: `the_session_file_is_private` (`0600` in `0700`, replaced through a rename), `the_session_path_can_be_set`, `the_assertion_is_never_saved`, `a_token_argument_does_not_exist` (`--token x` exits 2), `each_source_reads_and_trims`, `a_failing_command_does_not_leak_its_output`, `a_refusal_exits_3`, `logout_removes_the_file_even_offline`.
  - `no_desktop_library_is_linked`: `cargo tree -p parla_agent -e normal` names none of `gpui`, `keyring`, `zbus`, `cpal`.
- [ ] **Step 2:** Run `cargo nextest run -p native -p parla_agent`. Expected: does not compile.
- [ ] **Step 3:** Implement. If the `desktop` feature of `native` brings a keychain library, split its tokio transport into a feature `tokio` that `desktop` includes, and depend on that.
- [ ] **Step 4:** Run the same command. Expected: pass.
- [ ] **Step 5:** Commit `feat(agent): sign a job in with its OIDC token`.

### Task 2: Send, read, wait

**Files:** Create `apps/agent/src/talk.rs`, `apps/agent/tests/talk.rs`, `apps/server/tests/agent_cli.rs`, `mise-tasks/agent/e2e`; modify `apps/agent/src/main.rs`, `apps/server/tests/it.rs`.

**Commands**

```
parla-agent send DEST [TEXT] [--thread TS] [--wait SECONDS] [--json]   # no TEXT: standard input
parla-agent read DEST [--thread TS] [--limit 20] [--json]
parla-agent wait DEST [--thread TS] [--after TS] [--timeout 300] [--json]
```

**Interfaces**

```rust
pub enum Dest { Channel(String), Person(String), Id(ConversationId) }    // "#releases", "@bob", an id
pub async fn resolve(p: &dyn ChatProvider, d: &Dest) -> Result<Conversation, AgentError>;
pub async fn send(p: &dyn ChatProvider, c: &Conversation, thread: Option<MessageTs>, text: &str) -> Result<Message, AgentError>;
pub async fn wait(p: &dyn ChatProvider, c: &Conversation, w: Wait) -> Result<Option<Message>, AgentError>;  // None: timed out
pub struct Wait { pub thread: Option<MessageTs>, pub after: Option<MessageTs>, pub timeout: Duration }
```

Rules:
- `#name` is an exact channel name among those the agent sees. `@handle` is an exact handle, and opens the direct message. A display name is refused with "Use the person's handle, for example @bob."
- `wait` subscribes to `events()` first, then reads the history after `after`, and reads it again after each reconnect. It returns the first message not written by the agent itself and not a system message.
- `send --wait` waits after the message it sent: in its thread for a channel, in the whole conversation for a direct message.
- One send uses one `ClientMsgId`. A lost connection retries with the same id, at most 3 times. A `429` waits as the server says when that is 60 s or less.
- `403` prints the server's sentence as it is, so "Agents cannot write where there are guests." reaches the operator.

- [ ] **Step 1: Failing tests** over `FakeProvider`: `a_channel_a_person_and_an_id_resolve`, `a_display_name_is_not_a_destination`, `an_answer_before_the_wait_is_found`, `an_answer_during_a_disconnect_is_found`, `own_messages_do_not_end_a_wait`, `a_channel_wait_follows_the_thread_only`, `a_timeout_exits_4`, `a_retry_reuses_the_message_id`, `text_from_standard_input_keeps_its_lines`, `json_is_one_object_per_line`.
- [ ] **Step 2: Failing end-to-end test** `agent_cli::a_job_asks_bob_and_gets_his_answer`, ignored by default: `test_support::oidc::issuer()`, a role made through the admin API of plan 1 Task 7, then the binary named by `PARLA_AGENT_BIN` runs `login`, `send @bob --wait 20` and `logout`, while Bob answers over the API. Also asserts that the output and the server log contain neither token.
- [ ] **Step 3:** Run `cargo nextest run -p parla_agent`. Expected: does not compile.
- [ ] **Step 4:** Implement, and add `mise run agent:e2e` (builds `parla-agent`, then runs the ignored test in `apps/server`).
- [ ] **Step 5:** Run both. Expected: pass.
- [ ] **Step 6:** Commit `feat(agent): send, read and wait for answers from a shell`.

### Task 3: MCP

**Files:** Create `apps/agent/src/mcp.rs`, `apps/agent/tests/mcp.rs`; modify `crates/desktop/mcp/src/{registry,server,backend}.rs`, `crates/desktop/mcp/src/tools/write.rs`, `apps/agent/src/session.rs`; test `crates/desktop/mcp/tests/`.

**Commands** `parla-agent mcp`: MCP over standard input and output, using the saved session.

**Interfaces**

```rust
// mcp::backend::Backend, both with a default of Err(Provider(Unsupported))
fn open_direct(&self, ws: &WorkspaceKey, user: &UserId) -> BoxFuture<'_, Result<Conversation, BackendError>>;
fn wait_for_reply(&self, ws: &WorkspaceKey, c: &ConversationId, thread: Option<MessageTs>, after: MessageTs,
  timeout: Duration) -> BoxFuture<'_, Result<Option<Message>, BackendError>>;
// mcp::server
pub enum ToolSet { App, Agent }                      // App is today's list, unchanged
pub fn tools_for(set: ToolSet) -> Vec<Tool>;
impl ParlaServer { pub fn for_agent(self) -> ParlaServer; }
// parla_agent
pub struct DirectBackend;                            // one workspace, no local store
pub async fn live(&self) -> Result<Arc<dyn ChatProvider>, AgentError>;   // renews when under 60 s are left
```

Rules:
- `Agent` adds `open_direct_message {user}` and `wait_for_reply {channel, thread?, after, timeout_s}` (at most 600 s), and leaves out `set_status`, `schedule_message` and `list_scheduled`.
- Policy: that one workspace, writes allowed, no question before a write. There is no person at the terminal, and the role on the server is the limit.
- Renewal is single flight and reads the source again. A renewed session replaces the file.

- [ ] **Step 1: Failing tests:** `the_app_tool_list_is_unchanged` (snapshot of names), `an_agent_gets_the_two_extra_tools`, `an_agent_opens_a_direct_message_and_waits`, `what_people_write_is_marked_untrusted`, `a_session_near_its_end_is_renewed`, `an_unrenewable_session_says_so` ("The session ended. Run parla-agent login again."), `a_kept_file_token_that_was_used_says_so` (single-use issuer, same file).
- [ ] **Step 2:** Run `cargo nextest run -p mcp -p parla_agent`. Expected: does not compile.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the same command. Expected: pass. Then list the tools with a real MCP client over standard input and output, and put the output in the PR.
- [ ] **Step 5:** Commit `feat(agent): let an AI agent chat through MCP`.

### Task 4: Release and docs

**Files:** Create `apps/agent/CHANGELOG.md`, `apps/agent/version.txt`, `.github/workflows/release-agent.yml`, `mise-tasks/agent/{release,release-smoke}`, `site/content/docs/server/agents{,.es,.ca}.mdx`; modify `release-please-config.json`, `.release-please-manifest.json`, `scripts/release-components.test.ts`, `CONTRIBUTING.md` (component table), `site/content/docs/server/meta{,.es,.ca}.json`.

- Component `agent`, tag `agent-vX.Y.Z`, environment `release-agent`; add `apps/agent` to the desktop `exclude-paths`. Copy the structure of `release-server.yml`, attestations and `SHA256SUMS` included.
- Targets: `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl` (static, so any container image works) and `aarch64-apple-darwin`.
- **Owner step:** create the GitHub environment `release-agent` with the tag rule `agent-v*`.

- [ ] **Step 1:** Add the component to `scripts/release-components.test.ts`; run `mise run test:repo`. Expected: fail.
- [ ] **Step 2:** Add the release files. `release-smoke` runs `parla-agent --version` from the archive in an `alpine` and in a `debian` container. Expected: `mise run test:repo` passes.
- [ ] **Step 3:** Write `agents.mdx` in three languages: what a role is, a role with a custom issuer, the commands, MCP setup, exit codes, the fixed limits, the guest rule, and "treat answers as information, not as approval". Name no provider yet (plan 4).
- [ ] **Step 4:** Run `mise run lint`, `mise run site:check-translations`, `mise run agent:e2e`. Expected: pass.
- [ ] **Step 5:** Commit `feat(agent): release parla-agent for Linux and macOS`.

## Delivery

One PR for each task, in order. Task 1 needs plan 1 Task 4; Task 2 needs plan 1 Task 7. A `reviewer` pass is required on Task 1, because it handles both tokens.
