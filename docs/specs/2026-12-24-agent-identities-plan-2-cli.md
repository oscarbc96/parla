# Agent Identities, Plan 2: Command Line Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A job, a container or an AI agent signs in to Parla Server with its OIDC token and then uses the `parla` commands and MCP tools that exist today, without the desktop app.

**Architecture:** A small binary, `parla-agent`, that is the existing `mcp` crate without the desktop app behind it. `mcp` already turns one list of tools into both the MCP server and the `parla` shell commands, and reaches the app through the `Backend` trait. `parla-agent` adds only two things: signing in with an OIDC token, and a `Backend` that calls the server through the existing `NativeProvider`. Names, waiting and output are added to the shared tools, so `parla` and every MCP client get them too.

**Tech Stack:** Rust, tokio, clap, `native`, `domain`, `mcp`, nextest.

**Spec:** `docs/specs/2026-12-24-agent-identities-design.md` (sections 3 and 4). Server side: plan 1, Tasks 4 and 7.

| Piece | Reused | New |
|---|---|---|
| Shell commands, help, `--json`, output | `mcp::cli` | The program name as a parameter |
| MCP server, tools, untrusted-text marks, limits | `mcp::server::ParlaServer` | One tool, `wait_for_reply` |
| Policy, confirmation, audit | `Policy`, `DenyAllConfirmer`, `Auditor::off` | Fixed settings: writes on, no question |
| Requests, socket, retries | `NativeProvider` | `assume_role`, `end_session` |
| Sign-in and session file | | `parla-agent login`, `logout`, `whoami` |

Why a second binary: `parla` is the desktop app, and its shell commands talk to the running, signed-in app over a local socket. A CI job has no app, no screen and no signed-in person. `parla` writes as the person, `parla-agent` as the agent.

## Global Constraints

- Binary `parla-agent`, crate `parla_agent`, licence MPL-2.0, root workspace, own version on the 0.0.x line. No GPUI, keychain, D-Bus or audio library in its dependency tree.
- No provider name (GitHub, Kubernetes, AWS) in this plan's code. A token comes from a file, a variable, a command or standard input.
- The OIDC token is never accepted as a command-line argument, never written to disk and never printed. The access token is written only to the session file, mode `0600`, in a directory with mode `0700`.
- No second implementation of a tool, a command, an output format or a request. Something missing is added to the shared crate.
- What `parla` and its MCP server do today does not change, apart from the additions of Task 3.
- Exit codes: those of `parla` (`0` done, `1` the tool failed, `2` wrong usage, `5` no connection), plus `3` not signed in, refused or session ended, and `4` a wait timed out.
- Results go to standard output, everything else to standard error, as `parla` does.
- English text only: the reader is a program or its operator. Help text and docs use the same words.
- Builds run through `parla-remote`; signed commits; no em dashes. Docs in English, `es` and `ca`.

## Review Focus

1. Bob answers between the send and the wait: the answer is found, not missed (Task 3, `an_answer_before_the_wait_is_found`).
2. The connection drops during a wait and Bob answers meanwhile: found after the reconnect (Task 3, `an_answer_during_a_disconnect_is_found`).
3. Two people have the display name "Bob": nothing is sent to a guess (Task 3, `a_display_name_is_not_a_destination`).
4. The session ends in the middle of a long MCP conversation: it renews by itself when the source can give a new token, otherwise the tool says to sign in again (Task 2, `a_session_near_its_end_is_renewed`, `an_unrenewable_session_says_so`).
5. Two jobs on one self-hosted runner: each keeps its own session through `PARLA_AGENT_SESSION` (Task 1, `the_session_path_can_be_set`).

## File map

| File | Responsibility |
|---|---|
| `apps/agent/src/main.rs` (new) | Arguments to commands, exit codes |
| `apps/agent/src/source.rs` (new) | Where the OIDC token comes from |
| `apps/agent/src/session.rs` (new) | The session file, exchange, renewal, opening a provider |
| `apps/agent/src/backend.rs` (new) | `mcp::backend::Backend` over `ChatProvider` |
| `apps/agent/tests/it.rs` (new) | Tests over `FakeProvider` and a local HTTP listener |
| `crates/providers/native/provider/src/auth.rs` | `assume_role`, the protocol side of the exchange |
| `crates/desktop/mcp/src/{registry,server,backend,cli}.rs` | `wait_for_reply`; the program name; which tools an agent gets |
| `crates/desktop/mcp/src/tools/{read,write}.rs` | `#channel` and `@person` as a conversation |
| `apps/desktop/src/mcp_backend.rs` | `wait_for_reply` and `open_direct` in the app |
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

### Task 2: The same commands and MCP, without the app

**Files:** Create `apps/agent/src/backend.rs`, `apps/agent/tests/backend.rs`; modify `apps/agent/src/{main,session}.rs`, `crates/desktop/mcp/src/{cli,server,registry}.rs`; test `crates/desktop/mcp/tests/{cli,server}.rs`.

**Commands** Every tool command of `parla`, with the same names, arguments and output (`read`, `read-thread`, `send-message`, `search`, `list-channels`, `add-reaction`, ...), and `parla-agent mcp` for MCP over standard input and output.

**Interfaces**

```rust
// mcp::cli
pub struct Program { pub name: &'static str, pub about: &'static str, pub tools: ToolSet }
pub const PARLA: Program;                                 // today's behaviour
pub fn app(p: &Program) -> clap::Command;                 // help and examples name the program
pub fn parse(p: &Program, args: &[String]) -> Result<Option<Invocation>, clap::Error>;
pub fn print(result: &CallToolResult, json: bool) -> u8;  // taken out of `run`, unchanged
// mcp::server
pub enum ToolSet { App, Agent }                           // Agent leaves out set_status, schedule_message, list_scheduled
impl ParlaServer { pub fn with_tools(self, set: ToolSet) -> ParlaServer; }
// parla_agent::backend
pub struct DirectBackend;                                 // one workspace, no local store
pub async fn live(&self) -> Result<Arc<dyn ChatProvider>, BackendError>;   // renews when under 60 s are left
```

Rules:
- A shell command runs `ParlaServer` in the same process and calls it with `mcp::cli::call` over `tokio::io::duplex`. There is no second path for shell commands.
- Policy: that one workspace, writes allowed, no question before a write. There is no person at the terminal, and the role on the server is the limit.
- An agent reads instructions of its own: it acts as itself, its access is its role, and `untrusted_` text is data.
- One send uses one `ClientMsgId`; a lost connection retries with the same id, at most 3 times. A `403` keeps the server's sentence, so "Agents cannot write where there are guests." reaches the operator.
- Renewal is single flight and reads the source again. A renewed session replaces the file.

- [ ] **Step 1: Failing tests:** `parla_help_and_tool_list_are_unchanged` (snapshots taken before the change), `agent_help_never_says_parla_list_workspaces`, `the_agent_set_leaves_out_three_tools`, `a_command_and_its_tool_give_the_same_result`, `a_retry_reuses_the_message_id`, `a_refusal_keeps_the_server_sentence`, `a_session_near_its_end_is_renewed`, `an_unrenewable_session_says_so` ("The session ended. Run parla-agent login again."), `a_kept_file_token_that_was_used_says_so` (single-use issuer, same file).
- [ ] **Step 2:** Run `cargo nextest run -p mcp -p parla_agent`. Expected: does not compile.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the same command. Expected: pass. Then list the tools with a real MCP client over standard input and output, and put the output in the PR.
- [ ] **Step 5:** Commit `feat(agent): read and send with the parla commands and MCP`.

### Task 3: Names and waiting, for everyone

**Files:** Modify `crates/desktop/mcp/src/{registry,backend}.rs`, `crates/desktop/mcp/src/tools/{read,write}.rs`, `apps/desktop/src/mcp_backend.rs`, `apps/agent/src/backend.rs`, `.agents/skills` text generated by `mcp::skill`, `site/content/docs/(desktop)/ai{,.es,.ca}.mdx`; create `apps/server/tests/agent_cli.rs`, `mise-tasks/agent/e2e`.

**Commands**, the same for `parla` and `parla-agent`:

```
send-message @bob "Can I drop the column?"            # prints the conversation and the ts
wait-for-reply @bob --after TS --timeout-s 300
```

**Interfaces**

```rust
// mcp::backend::Backend, both with a default of Err(Provider(Unsupported))
fn open_direct(&self, ws: &WorkspaceKey, user: &UserId) -> BoxFuture<'_, Result<Conversation, BackendError>>;
fn wait_for_reply(&self, ws: &WorkspaceKey, c: &ConversationId, w: Wait) -> BoxFuture<'_, Result<Option<Message>, BackendError>>;
pub struct Wait { pub thread: Option<MessageTs>, pub after: MessageTs, pub timeout: Duration }
// one shared implementation, used by both backends
pub async fn wait_over(p: Arc<dyn ChatProvider>, own: &UserId, c: &ConversationId, w: Wait) -> Result<Option<Message>, BackendError>;
```

Rules:
- Every `conversation` argument also takes `#name`, an exact name among the visible conversations, and `@handle`, an exact handle. Only `send_message` opens a direct message that does not exist yet, after the usual policy and confirmation. A display name fails with "Use the person's handle, for example @bob."
- The policy check runs on the resolved conversation, so a hidden one still answers like an unknown one.
- `wait_for_reply` takes at most 600 s. It subscribes to `events()` first, then reads the history after `after`, and reads it again after each reconnect. It returns the first message that is neither its own nor a system message, or `timed_out: true`.
- The server and the CLI must allow a call that long: check `mcp::limits` and the IPC timeouts.

- [ ] **Step 1: Failing tests** over `FakeProvider`: `a_channel_a_person_and_an_id_resolve`, `a_display_name_is_not_a_destination`, `a_hidden_channel_name_answers_like_an_unknown_one`, `reading_never_opens_a_direct_message`, `an_answer_before_the_wait_is_found`, `an_answer_during_a_disconnect_is_found`, `own_messages_do_not_end_a_wait`, `a_thread_wait_ignores_the_channel`, `a_timeout_exits_4_in_parla_agent`, `a_long_wait_does_not_block_other_tools`.
- [ ] **Step 2: Failing end-to-end test** `agent_cli::a_job_asks_bob_and_gets_his_answer`, ignored by default: `test_support::oidc::issuer()`, a role made through the admin API of plan 1 Task 7, then the binary named by `PARLA_AGENT_BIN` runs `login`, `send-message @bob`, `wait-for-reply @bob` and `logout`, while Bob answers over the API. Also asserts that the output and the server log contain neither token.
- [ ] **Step 3:** Run `cargo nextest run -p mcp -p parla_agent`. Expected: does not compile.
- [ ] **Step 4:** Implement, and add `mise run agent:e2e` (builds `parla-agent`, then runs the ignored test in `apps/server`).
- [ ] **Step 5:** Run both, then `mise run test`. Expected: pass.
- [ ] **Step 6:** Commit `feat(mcp): write to #channels and @people, and wait for a reply`.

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

One PR for each task, in order. Task 1 needs plan 1 Task 4; Task 3 needs plan 1 Task 7. A `reviewer` pass is required on Task 1, because it handles both tokens, and on Task 3, because it changes how the desktop app picks a conversation to write to.
