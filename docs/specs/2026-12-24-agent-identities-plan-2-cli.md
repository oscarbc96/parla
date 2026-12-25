# Agent Identities, Plan 2: Command Line Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One command line, `parla`, for people and for agents. A job, a container or an AI agent signs in to Parla Server with its OIDC token and uses the commands and MCP tools that exist today, with or without the desktop app.

**Architecture:** The commands stay in the `mcp` crate. A new small crate, `apps/cli`, adds signing in with a role and a `Backend` that calls the server through the existing `NativeProvider`. The desktop binary links it, so the `parla` command the app installs gains it. The same crate also builds `parla` without the app, for machines with no screen, and the desktop release carries that file.

**Tech Stack:** Rust, tokio, clap, `native`, `domain`, `mcp`, nextest.

**Spec:** `docs/specs/2026-12-24-agent-identities-design.md` (sections 3 and 4). Server side: plan 1, Tasks 4 and 7.

| Piece | Reused | New |
|---|---|---|
| Shell commands, help, `--json`, output | `mcp::cli` | |
| Choosing who writes | `--workspace`, `list-workspaces` | Signed-in accounts are in the list |
| MCP server, tools, untrusted-text marks, limits | `mcp::server::ParlaServer` | One tool, `wait_for_reply` |
| Policy, confirmation, audit | `Policy`, `DenyAllConfirmer`, `Auditor::off` | Fixed settings: writes on, no question |
| Requests, socket, retries | `NativeProvider` | `assume_role`, `end_session` |
| Sign-in and session file | | `parla login`, `logout`, `whoami` |
| Installing | The app's **Install command** | |
| Releasing | The desktop release: version, tag, workflow | Two Linux archives in it |

The app's `parla` command is a link to the desktop binary, which needs its graphics libraries to start. A container does not have them, so the same command is also built without the app. It is the same program to its user: same name, commands, output and version.

**An agent is an account.** `parla login` adds an account, and `--workspace`, which every command has today, chooses it. The role is named once, at login, because the server has to know which one is asked for. There is no `--role` on other commands.

| | Desktop command | Without the app |
|---|---|---|
| `--workspace KEY` of a signed-in account | Straight to the server, as the agent | The same |
| No `--workspace`, no signed-in account | The app, as today | "Sign in first with parla login." |
| No `--workspace`, one signed-in account | Reading goes to the app; a command that needs a workspace asks for `--workspace` | That account |
| `parla mcp` | The app, as today; `--workspace KEY` serves that account | The account |

A command never moves from one account to another: when a session has ended it fails, and signing in never changes who a person's scripts or MCP clients write as.

## Global Constraints

- Crate `parla_cli` in `apps/cli` (library and binary), licence MPL-2.0, root workspace, workspace version. No GPUI, keychain, D-Bus or audio library in its dependency tree. The binary target is `parla_cli`, because two targets named `parla` collide in `target/`; it is packed as `parla`.
- `apps/cli` and the desktop binary wire the native provider. `mcp` stays free of providers.
- No provider name (GitHub, Kubernetes, AWS) in this plan's code. A token comes from a file, a variable, a command or standard input.
- The OIDC token is never accepted as a command-line argument, never written to disk and never printed. The access token is written only to the session file, mode `0600`, in a directory with mode `0700`.
- No second implementation of a tool, a command, an output format or a request. Something missing is added to the shared crate.
- With no signed-in account, what `parla` and its MCP server do today does not change, apart from the additions of Task 3.
- Exit codes: those of `parla` (`0` done, `1` the tool failed, `2` wrong usage, `5` no connection), plus `3` not signed in, refused or session ended, and `4` a wait timed out.
- Results go to standard output, everything else to standard error, as `parla` does.
- English text only: the reader is a program or its operator. Help text and docs use the same words.
- Builds run through `parla-remote`; signed commits; no em dashes. Docs in English, `es` and `ca`.

## Review Focus

1. Two jobs of one role each ask Bob something: each gets only the answer to its own question (Task 3, `two_jobs_do_not_take_each_others_answer`).
2. Bob answers between the send and the wait: the answer is found, not missed (Task 3, `an_answer_before_the_wait_is_found`).
3. The connection drops during a wait and Bob answers meanwhile: found after the reconnect (Task 3, `an_answer_during_a_disconnect_is_found`).
4. Two people have the display name "Bob": nothing is sent to a guess (Task 3, `a_display_name_is_not_a_destination`).
5. The session ends in the middle of a long MCP conversation: it renews by itself when the source can give a new token, otherwise the tool says to sign in again (Task 2, `a_session_near_its_end_is_renewed`, `an_unrenewable_session_says_so`).
6. Two jobs on one self-hosted runner: each keeps its own session through `PARLA_ACCOUNTS_DIR` (Task 1, `the_accounts_directory_can_be_set`).
7. An agent's session ended and the app is running on the same machine: the command fails and nothing is written as the person (Task 2, `an_ended_account_never_falls_back_to_the_app`).

## File map

| File | Responsibility |
|---|---|
| `apps/cli/src/lib.rs` (new) | `dispatch`: account or app, and the sign-in commands |
| `apps/cli/src/main.rs` (new) | `parla` without the app |
| `apps/desktop/src/main.rs` | Calls `parla_cli::dispatch` where it calls the shim and `mcp::cli` today |
| `apps/cli/src/source.rs` (new) | Where the OIDC token comes from |
| `apps/cli/src/session.rs` (new) | The session file, exchange, renewal, opening a provider |
| `apps/cli/src/backend.rs` (new) | `mcp::backend::Backend` over `ChatProvider` |
| `apps/cli/tests/it.rs` (new) | Tests over `FakeProvider` and a local HTTP listener |
| `crates/providers/native/provider/src/auth.rs` | `assume_role`, the protocol side of the exchange |
| `crates/desktop/mcp/src/{registry,server,backend,cli}.rs` | `wait_for_reply`; accounts in the workspace list; which tools an agent gets |
| `crates/desktop/mcp/src/tools/{read,write}.rs` | `#channel` and `@person` as a conversation |
| `crates/core/domain/src/slash.rs` | Its name search, shared |
| `apps/desktop/src/mcp_backend.rs` | `wait_for_reply` and `open_direct` in the app |
| `apps/server/tests/agent_cli.rs` (new) | Real server, real binary, fake issuer |

---

### Task 1: Sign in

**Files:** Create `apps/cli/{Cargo.toml,src/main.rs,src/lib.rs,src/source.rs,src/session.rs,tests/it.rs,tests/session.rs}`; modify `Cargo.toml` (members), `crates/providers/native/provider/src/auth.rs`, `apps/desktop/{Cargo.toml,src/main.rs}`, `crates/desktop/mcp/src/cli.rs`, `CLAUDE.md` and `CONTRIBUTING.md` (layout lines); test `crates/providers/native/provider/tests/auth.rs`.

**Commands**

```
parla login --server URL --workspace ID --role NAME
            (--token-file PATH | --token-env NAME | --token-command CMD | --token-stdin)
            [--run-label TEXT] [--run-url URL]
parla whoami [--workspace KEY] [--json]      # role, workspace, server, seconds left
parla logout [--workspace KEY]               # ends the session on the server, removes the account
```

`--role` is the handle of the agent's bot, for example `release-agent`.

**Interfaces**

Consumes: `POST /oauth/token` and `POST /oauth/revoke` of plan 1. Produces:

```rust
// native::auth
pub struct AssumeRole<'a> { pub assertion: &'a str, pub workspace: &'a str, pub role: &'a str,
  pub run_label: Option<&'a str>, pub run_url: Option<&'a str> }
pub async fn assume_role(http: &http::Client, address: &str, r: &AssumeRole<'_>) -> Result<Tokens, ProviderError>;
pub async fn end_session(http: &http::Client, address: &str, access: &str) -> Result<(), ProviderError>;
// parla_cli: what both binaries call first; None starts the desktop app
pub fn dispatch(args: Vec<OsString>, has_app: bool) -> Option<u8>;   // true in the desktop binary
// parla_cli::source
pub enum Source { File(PathBuf), Env(String), Command(String), Stdin }
impl Source { pub fn read(&self) -> Result<String, CliError>; pub fn renewable(&self) -> bool; }  // File and Command
// parla_cli::session
pub struct Saved { pub key: WorkspaceKey, pub server: String, pub workspace: String, pub role: String, pub user_id: String,
  pub access_token: String, pub expires_at: i64, pub source: Source, pub run_label: Option<String>, pub run_url: Option<String> }
pub fn accounts() -> Result<Vec<Saved>, CliError>;
pub async fn login(..) -> Result<Saved, CliError>;
pub async fn open(saved: &Saved) -> Result<Arc<dyn ChatProvider>, CliError>;   // NativeFactory::new with one with_token account
```

Accounts are one file each in `$PARLA_ACCOUNTS_DIR`, else `$XDG_RUNTIME_DIR/parla/accounts`, else `<user state directory>/parla/accounts`. `login` prints the account's `key`, which is never the key the app uses for the same workspace; a second login to the same server, workspace and role replaces the account. `whoami` and `logout` need `--workspace` only when there are several. An account whose session ended stays until `logout`. Without the app, `parla mcp` never tries to start it: it would start itself. A `Command` source runs through the platform shell with a 30 s limit; an error shows its exit code, never its output.

- [ ] **Step 1: Failing tests**
  - In `native`: `assume_role_sends_the_jwt_bearer_form` (exact form fields against a local listener), `a_refused_assertion_is_unauthorised`, `debug_output_hides_the_assertion`.
  - In `apps/cli`: `the_session_file_is_private` (`0600` in `0700`, replaced through a rename), `the_accounts_directory_can_be_set`, `a_second_login_replaces_the_account`, `an_account_key_is_never_an_app_key`, `the_assertion_is_never_saved`, `a_token_argument_does_not_exist` (`--token x` exits 2), `each_source_reads_and_trims`, `a_failing_command_does_not_leak_its_output`, `a_refusal_exits_3`, `logout_removes_the_file_even_offline`.
  - `the_desktop_binary_has_the_sign_in_commands` (`apps/desktop/tests/cli.rs`), `without_an_account_commands_go_to_the_app`, `without_the_app_mcp_does_not_start_itself`.
  - `no_desktop_library_is_linked`: `cargo tree -p parla_cli -e normal` names none of `gpui`, `keyring`, `zbus`, `cpal`.
- [ ] **Step 2:** Run `cargo nextest run -p native -p parla_cli`. Expected: does not compile.
- [ ] **Step 3:** Implement. If the `desktop` feature of `native` brings a keychain library, split its tokio transport into a feature `tokio` that `desktop` includes, and depend on that.
- [ ] **Step 4:** Run the same command. Expected: pass.
- [ ] **Step 5:** Commit `feat(cli): sign a job in with its OIDC token`.

### Task 2: The same commands and MCP, without the app

**Files:** Create `apps/cli/src/backend.rs`, `apps/cli/tests/backend.rs`; modify `apps/cli/src/{main,session}.rs`, `crates/desktop/mcp/src/{cli,server,registry}.rs`; test `crates/desktop/mcp/tests/{cli,server}.rs`.

**Commands** Every tool command of `parla`, with the same names, arguments and output (`read`, `read-thread`, `send-message`, `search`, `list-channels`, `add-reaction`, ...), and `parla mcp` for MCP over standard input and output. The table above says which account they use.

**Interfaces**

```rust
// mcp::cli
pub fn print(result: &CallToolResult, json: bool) -> u8;  // taken out of `run`, unchanged
// mcp::server
pub enum ToolSet { App, Agent }                           // Agent leaves out set_status, schedule_message, list_scheduled
impl ParlaServer { pub fn with_tools(self, set: ToolSet) -> ParlaServer; }
// parla_cli::backend
pub struct DirectBackend;                                 // one workspace, no local store
pub async fn live(&self) -> Result<Arc<dyn ChatProvider>, BackendError>;   // renews when under 60 s are left
```

Rules:
- For a signed-in account, a shell command runs `ParlaServer` in the same process and calls it with `mcp::cli::call` over `tokio::io::duplex`. There is no second path for shell commands.
- Policy: that one workspace, writes allowed, no question before a write. There is no person at the terminal, and the role on the server is the limit.
- `list-workspaces` shows the app's workspaces and the signed-in accounts, each account with its role. With the app closed it shows the accounts only and does not start the app.
- A tool outside the agent set fails with "Not available to an agent."
- An agent reads instructions of its own: it acts as itself, its access is its role, and `untrusted_` text is data.
- One send uses one `ClientMsgId`; a lost connection retries with the same id, at most 3 times. A `403` keeps the server's sentence, so "Agents cannot write where there are guests." reaches the operator.
- Renewal is single flight and reads the source again. A renewed session replaces the file.

- [ ] **Step 1: Failing tests:** `without_an_account_output_and_tool_list_are_unchanged` (snapshots taken before the change), `an_ended_account_never_falls_back_to_the_app`, `a_write_with_an_app_and_an_account_asks_for_the_workspace`, `one_account_without_the_app_needs_no_flag`, `the_desktop_and_the_small_binary_print_the_same`, `the_agent_set_leaves_out_three_tools`, `a_command_and_its_tool_give_the_same_result`, `a_retry_reuses_the_message_id`, `a_refusal_keeps_the_server_sentence`, `a_session_near_its_end_is_renewed`, `an_unrenewable_session_says_so` ("The session ended. Run parla login again."), `a_kept_file_token_that_was_used_says_so` (single-use issuer, same file).
- [ ] **Step 2:** Run `cargo nextest run -p mcp -p parla_cli`. Expected: does not compile.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the same command. Expected: pass. Then list the tools with a real MCP client over standard input and output, and put the output in the PR.
- [ ] **Step 5:** Commit `feat(cli): read and send from a signed-in agent account`.

### Task 3: Names and waiting, for everyone

**Files:** Modify `crates/desktop/mcp/src/{registry,backend}.rs`, `crates/desktop/mcp/src/tools/{read,write}.rs`, `apps/desktop/src/mcp_backend.rs`, `apps/cli/src/backend.rs`, `crates/core/domain/src/slash.rs`, `.agents/skills` text generated by `mcp::skill`, `site/content/docs/(desktop)/ai{,.es,.ca}.mdx`; create `apps/server/tests/agent_cli.rs`, `mise-tasks/cli/e2e`.

**Commands**, the same for a person and for an agent:

```
send-message @bob "Can I drop the column?"            # prints the conversation and the ts
wait-for-reply @bob --thread TS --timeout-s 300       # TS is the question; --after TS2 for a second reply
```

**Interfaces**

```rust
// mcp::backend::Backend, both with a default of Err(Provider(Unsupported))
fn open_direct(&self, ws: &WorkspaceKey, user: &UserId) -> BoxFuture<'_, Result<Conversation, BackendError>>;
fn wait_for_reply(&self, ws: &WorkspaceKey, c: &ConversationId, w: Wait) -> BoxFuture<'_, Result<Waited, BackendError>>;
pub struct Wait { pub thread: MessageTs, pub after: Option<MessageTs>, pub timeout: Duration }
pub enum Waited { Reply(Message), TimedOut { outside: u32 } }
// one shared implementation, used by both backends
pub async fn wait_over(p: Arc<dyn ChatProvider>, own: &UserId, c: &ConversationId, w: Wait) -> Result<Waited, BackendError>;
// domain::slash: the two searches that are private today, split so both callers share them
pub fn member_by_handle(name: &str, state: &WorkspaceState) -> Option<UserId>;
pub fn conversation_by_name(name: &str, state: &WorkspaceState) -> Option<ConversationId>;
```

Rules:
- Every `conversation` argument also takes `#name`, an exact name among the visible conversations, and `@handle`, an exact handle. Both use the search of the slash commands, without its fallback to a display name. Only `send_message` opens a direct message that does not exist yet, after the usual policy and confirmation. A display name fails with "Use the person's handle, for example @bob."
- The policy check runs on the resolved conversation, so a hidden one still answers like an unknown one.
- `wait_for_reply` takes at most 600 s. It subscribes to `events()` first, then reads the thread, and reads it again after each reconnect. It returns the first reply in that thread that is neither its own nor a system message, or `timed_out: true`.
- Only the thread of the question counts, because all jobs of one role share one direct chat. When time runs out, `outside` says how many messages other people wrote in the conversation outside the thread, so the agent can ask for an answer in the thread. It never takes one of them as the answer. The agent's instructions say to end a question with "Please reply in this thread."
- The server and the CLI must allow a call that long: check `mcp::limits` and the IPC timeouts.

- [ ] **Step 1: Failing tests** over `FakeProvider`: `a_channel_a_person_and_an_id_resolve`, `a_display_name_is_not_a_destination`, `a_hidden_channel_name_answers_like_an_unknown_one`, `reading_never_opens_a_direct_message`, `an_answer_before_the_wait_is_found`, `an_answer_during_a_disconnect_is_found`, `own_messages_do_not_end_a_wait`, `two_jobs_do_not_take_each_others_answer` (one bot, one conversation, two questions, two waits), `a_timeout_counts_what_was_written_outside_the_thread`, `the_slash_commands_find_the_same_names_as_before`, `a_timeout_exits_4`, `a_long_wait_does_not_block_other_tools`.
- [ ] **Step 2: Failing end-to-end test** `agent_cli::a_job_asks_bob_and_gets_his_answer`, ignored by default: `test_support::oidc::issuer()`, a role made through the admin API of plan 1 Task 7, then the binary named by `PARLA_CLI_BIN` runs `login`, `send-message @bob`, `wait-for-reply @bob --thread` and `logout`, while Bob answers in the thread over the API. Also asserts that the output and the server log contain neither token.
- [ ] **Step 3:** Run `cargo nextest run -p mcp -p parla_cli`. Expected: does not compile.
- [ ] **Step 4:** Implement, and add `mise run cli:e2e` (builds `parla_cli`, then runs the ignored test in `apps/server`).
- [ ] **Step 5:** Run both, then `mise run test`. Expected: pass.
- [ ] **Step 6:** Commit `feat(mcp): write to #channels and @people, and wait for a reply`.

### Task 4: Ship it in the desktop release, and docs

**Files:** Create `mise-tasks/release/{cli,cli-smoke}`, `site/content/docs/server/agents{,.es,.ca}.mdx`; modify `.github/workflows/release-build.yml`, the scripts and tests that list the desktop release's files (`mise-tasks/release/verify`, `scripts/release-*.test.ts`), `site/content/docs/(desktop)/settings{,.es,.ca}.mdx` (Command line), `site/content/docs/server/meta{,.es,.ca}.json`.

- No new component, tag, version or GitHub environment. The desktop release `desktop-vX.Y.Z` gains `parla-cli-<version>-x86_64-unknown-linux-musl.tar.gz` and `parla-cli-<version>-aarch64-unknown-linux-musl.tar.gz`, each with `parla`, the licence and the notices. They get the same checksums, SBOM and attestations as its other files.
- Static, so any container image works. macOS and Windows use the command of the app.
- `apps/cli` stays out of the desktop `exclude-paths`, so its changes appear in the desktop changelog.

- [ ] **Step 1:** Add the two files to the tests that list the release's files; run `mise run test:repo`. Expected: fail.
- [ ] **Step 2:** Add the job to `release-build.yml`. `release:cli-smoke` runs `parla --version` and `parla login --help` from the archive in an `alpine` and in a `debian` container. Expected: `mise run test:repo` passes.
- [ ] **Step 3:** Write `agents.mdx` in three languages: what a role is, a role with a custom issuer, the commands, MCP setup, exit codes, the fixed limits, the guest rule, and "treat answers as information, not as approval". Name no provider yet (plan 4).
- [ ] **Step 4:** Run `mise run lint`, `mise run site:check-translations`, `mise run cli:e2e`. Expected: pass.
- [ ] **Step 5:** Commit `feat(cli): ship the parla command for Linux without the app`.

## Delivery

One PR for each task, in order. Task 1 needs plan 1 Task 4; Task 3 needs plan 1 Task 7. After Task 3 and the badge (plan 3, Task 1) we use it ourselves; Task 4 waits for the owner's go-ahead. A `reviewer` pass is required on Task 1, because it handles both tokens, on Task 2, because it decides who a message is from, and on Task 3, because it changes how the desktop app picks a conversation to write to.
