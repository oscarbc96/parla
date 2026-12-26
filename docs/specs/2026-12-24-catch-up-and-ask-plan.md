# Catch-up and Ask: split plan

Status: proposed 2026-12-24, waiting for approval. Nothing here is built. Ticket
PAR-260 (design drift D2-12, D2-13, D2-14, D2-15, D2-16, D2-18).

**Goal:** the CatchupAll, CatchupWorkspace and AskAssistant boards are built,
and Ask chats are saved encrypted on this computer for up to 30 days, under the
user's control.

**Needs:** PAR-262 (never send direct messages to remote providers, and AI opt
in per workspace). It owns the rule for what may be sent. This plan only calls it.

**Not here:** the inline write confirmation (D2-17, the board follows the code),
the Redact switch, the index time estimate (D4-20), Ask in the browser app, and
the mobile boards (PAR-064, PAR-065).

## What the code does today

Read at `f8000f836`. Static reading, not run.

| Finding | State | Where |
| --- | --- | --- |
| D2-12 | Confirmed. One column with a model chip. No Ask card, suggested questions, Change, privacy line or time since generated. | `components/src/catch_up_all.rs` |
| D2-13 | Confirmed. Periods are Today, 24 hours and Week. No filter by workspace and no collapse per workspace (a single workspace's channel cards do collapse). Actions are plain bullets with no identity. Nothing records when the user was last here. | `components/src/{catch_up_all,catch_up}.rs`, `apps/desktop/src/catch_up_all.rs` |
| D2-14 | Confirmed. The thread panel only emits `Close` and `PopOut`. The settings text already promises summaries. | `components/src/thread_panel.rs`, `apps/desktop/i18n/en.app.ftl` |
| D2-15 | Confirmed. The model gets `author: text` lines without numbers, so a bullet cannot name its message. In the all-workspaces view a bullet names only its conversation. | `apps/desktop/src/catch_up.rs` (`conversation_text`, `parse_list`) |
| D2-16 | Confirmed. `AskHistory` is a global in memory: 20 chats, 20 turns each, listed for 7 days. | `apps/desktop/src/ask.rs` |
| D2-18 | Confirmed. No scope, attached context, model picker, token count, Copy or Regenerate. `retry` already asks the last question again, but only the error card offers it. Citations carry `[n]` and are listed under the answer. | `apps/desktop/src/ask.rs`, `components/src/ask.rs`, `crates/core/ai/src/agent.rs` |

The reading also found things the slices must handle:

1. **Ask reads everything.** `AskScope` in `crates/desktop/mcp/src/local.rs`
   gives Ask every signed-in workspace, direct messages included.
2. **The idle lock does not close `app.db`.** It closes the workspace stores, and
   `ask::close` closes the window but leaves the chats in memory.
3. **Remove workspace ignores a failed `app.db` cleanup.** The audit rows stay
   if the database is not open (`workspaces.rs`, `remove`).
4. **`app.db` can be rebuilt empty** from the audit log's error notice, and
   plugins and the audit log keep it open.
5. The user docs say nothing about a question is written to disk, and that
   Parla does not record when you were last here. Both change here.

## Decisions needed

Each has a recommendation. Only H1, H2 and H3 wait for the answers.

| # | Question | Recommended | Other option |
| --- | --- | --- | --- |
| 1 | Is saving on for people who already use Ask? The docs promised them that nothing is saved. | **Yes, 30 days, with a notice.** The first time Ask opens after the update it says chats are now saved, with **Change**. Nothing asked before that is saved. | Off for existing users, 30 days for new ones. |
| 2 | A workspace is opted out of AI. What happens to saved questions whose answers read it? | **Delete those questions**, after a confirmation with their number. Same rule as Remove workspace. Everything that did not read it stays, also in a chat about all workspaces. | Hide them until it is opted in again or they expire. |
| 3 | Where are chats stored? | **A database of their own, `ask.db`.** See below. | Tables in `app.db`. |

## Ask history

### Storage and encryption

`ask.db` is a third kind of database in `store_sqlite` (`DbId::Ask`): SQLCipher
with its own random key, held in the keychain as `parla://store/ask` (debug
builds use the development credentials file, as for the others). There is no
second layer of encryption and never a plaintext copy, log line or export.

Why not `app.db`:

- Turning history off, or a damaged file, deletes the file **and its key**
  without touching the audit log or plugin data. Rebuilding `app.db` for the
  audit log does not delete chats.
- It can close with the idle lock while plugins and the audit log go on.
- An older Parla refuses to open a database with a newer schema. That would
  cost it `app.db`; an unknown `ask.db` costs it nothing.

It opens when Ask opens, for a deletion, and for the expiry below, and only
if saving is on or the file exists.

| Saved per question | Never saved |
| --- | --- |
| the question and the finished or stopped answer | tool results (the messages Ask read) |
| the ids of the cited messages (workspace, conversation, time) | tool arguments |
| tool names, whether each worked, result size | text of attached context (only its ids) |
| time, duration, provider and model | API keys |
| the scope it was asked in, and the ids of attached context | questions still running |
| `read_from`: the workspaces it read (below) | |
| `used_dms`: whether direct message content was used | |

**`read_from` is not the scope.** Asking across all workspaces does not count as
reading them all. The tool layer adds a workspace only when a result, semantic
search or an attachment returned something from it: messages, conversations or
people. The plain list of workspace names does not count. A question also
inherits `read_from` from every earlier exchange sent with it, because its answer
can repeat them. Deletion and the opt-in rule use `read_from`, never the scope.

An answer can quote a message, so a saved chat is as private as the messages.
Channel and people names are looked up when shown, not saved. A cited message
that is gone shows as unavailable.

If `ask.db` cannot be opened, Ask still works, keeps chats in memory and says
that they are not being saved. It never falls back to an unencrypted file.

### Expiry

- Each question and its answer go 30 days (or 7) **after they were asked**. A
  chat goes with its last question, so an old chat kept alive does not keep old
  answers.
- Expired rows are **deleted from disk**, not only hidden. Parla remembers when
  the oldest question expires and compares it with the clock at events that
  already happen: launch, Ask opening, a question being saved, a Parla window
  becoming active or visible again (also after sleep), and Unlock. If it has
  passed, the purge runs off the main thread, even if Ask is never opened.
  Otherwise the check is one comparison and `ask.db` is not touched.
- The purge deletes the rows, returns the freed pages (incremental vacuum) and
  truncates the `-wal` file, so no expired page stays in either file.
- No timer. If nobody touches Parla, or it is locked or not running, on day 30, the
  purge runs at the next of these events. The user docs say this. Reads filter by age
  too, so an expired answer is never shown or sent in between.
- Size stays bounded: 200 chats, 20 questions each, oldest out first.
- Message retention (`storage.retention_days`) and a message deleted by its
  author do not change an answer already saved. The docs say so.

### The "Keep Ask history" control

Settings, AI, Privacy: **Off / 7 days / 30 days**, `ai.ask_history`, default 30.

- Shortening it deletes what is now too old, at once.
- **Off** asks first, then deletes `ask.db` and its key. Chats then live in
  memory until Parla quits, as today.
- **Clear Ask history** in the same place, and **Delete** on each chat. All of
  these work with AI off.
- The note under the history list says what is true now: kept 30 days, 7 days,
  or only until Parla quits.

### Deletion

| Action | What happens to chats |
| --- | --- |
| Remove workspace | Only the questions that read it go, with their answers. The other questions of the same chat stay, and a chat goes only when it has none left. An answer that mixed this workspace with another goes too, since its text cannot be split. This runs before the workspace's own data is removed, and a failure stops the removal with an error so it can be repeated. |
| Remove all local data (D4-19) | `ask.db`, its key and the chats in memory go. The dialog gets a fixed row for AI chats and the search index. |
| Opt a workspace out of AI | Decision 2: the same questions as Remove workspace. |
| Sign out | The questions that read it are hidden until the workspace is signed in again. They still expire. |
| Idle lock | `ask.db` closes, its key is dropped, and saved chats leave memory. Unlock opens it again when Ask opens. |
| Turn AI off | Kept, still expire, can still be cleared. |

A database that can no longer be decrypted is deleted with its key by the first
two actions, since its chats cannot be read or sorted by workspace.

Each of these also cancels a running question, and a late answer is dropped
rather than saved. The three that concern one workspace do so only if the question
has read it; otherwise it goes on without that workspace.

PAR-253 owns the dialog's index row and counts. Whoever lands second merges the
two into one row, "AI chats and search index", and moves
`DELETE_ALL_SETTINGS_ROW` with it.

## How this respects PAR-262

"Remote" is any endpoint that is not this computer (`ai::is_local_endpoint`),
so an Ollama server on another machine counts. "Direct messages" are
`ConversationKind::Direct` and `Group`, as in the MCP policy.

**One gate.** Every feature here asks PAR-262's rule before it reads: Ask tools,
semantic search, scopes, attached context, both catch-ups, action items and
thread summaries. It is checked when sending, with the settings of that moment. A
prompt instruction is never the control.

**Saved chats.** The danger is follow-up questions: Ask sends up to 6 earlier
exchanges as context. A chat about direct messages, answered by a local model,
must not reach a remote provider when it is continued later.

- The tool layer sets `used_dms` when a result holds anything from a direct
  message, a conversation or person listing included. A question also inherits it
  from every earlier exchange sent with it.
- With the switch on and a remote provider, exchanges with `used_dms` are left
  out of the context, and Ask says so above the composer. The same goes for
  exchanges whose `read_from` has a workspace that is not opted in. A chat about
  all workspaces keeps its other exchanges.
- They stay readable on this computer. The switch limits sending, not reading.
- Regenerate runs again under the current rule, so it can answer with less.
- The flag exists from the first saved chat, so no old chat has to be guessed.

**Ticked actions.** A tick is saved in the workspace's own encrypted database as
the source message's id and a time, with no text. It is never sent to a model and
never changes anything in the provider.

- With the switch on and a remote provider, direct messages are not read, so
  they give no actions and their ticks are not shown.
- A workspace that is not opted in has no catch-up and no actions. Opting out
  deletes its ticks. Remove workspace deletes them with its database.
- Ticks expire after 30 days. "Keep Ask history" does not control them, because
  they hold no question, answer or message text.

**Thread summary and attached context.** For a direct message thread with the
switch on and a remote provider, the action is disabled and says why. An
attachment is checked again when the question is sent.

## Order

```
PAR-262 -> C1 scopes -> C2 attached context
H1 ask.db -> H2 deletion and lock -> H3 turn on saving
A1 answer tools -> C3 model picker and tokens
S1 source chips -> S2 last visit, filter, collapse
S1 -> S3 tickable actions
C2 + S1 -> S4 thread summary
C1 + S2 -> R1 right column
```

| Slice | Needs | Why |
| --- | --- | --- |
| A1, S1 | nothing | |
| H1 | decision 3 | |
| H2 | H1 | |
| H3 | H2, PAR-262, decisions 1 and 2 | |
| C1 | PAR-262 | the rule for what may be sent |
| C2 | C1 | an attachment is part of the scope |
| C3 | A1 | same files, so one after the other |
| S2 | S1 | same files, so one after the other |
| S3 | S1, PAR-262 | an action cites its message |
| S4 | C2, S1 | attaches the thread; uses the numbered sources |
| R1 | C1, S2 | the filter becomes a scope of several workspaces |

One PR per slice. A1 and S1 can start at once, H1 after decision 3. H3 is the only slice
that writes a chat to disk, and it comes after everything that deletes one.

Every slice also has to:

- update user docs and strings in en, es and ca;
- add or update `FakeProvider` visual scenarios, light and dark, when it
  changes the UI, and pass the `design-reviewer` check;
- put perf numbers or a `Perf-Unaffected` line in the PR, with no timers;
- pass `mise run gates --quick`.

## Slices

`components/` is `crates/desktop/components/`, `store_sqlite/` is
`crates/core/store_sqlite/`.

### A1. Copy, Regenerate and inline sources (D2-18)

- Every finished answer gets **Copy**. The last one gets **Regenerate**, which
  uses the existing `retry`.
- `[n]` in the text becomes a chip with the conversation and time that opens the
  message. A number with no source stays plain text. The list under the answer
  goes away.

Files: `components/src/ask.rs`, `apps/desktop/src/ask.rs`.

Acceptance:
- [ ] Copy puts the answer on the clipboard, with sources as names, not `[n]`.
- [ ] Regenerate replaces only the last answer and cannot start while one runs.
- [ ] A chip opens the right message; an unknown `[9]` is not clickable.
- [ ] Chips are reachable by keyboard and have accessible names.

### H1. `ask.db` (D2-16)

- `DbId::Ask` with its key, first migration, open, close, rebuild and remove.
- An `AskStore` trait with a memory and an SQLite version, held to the same
  contract tests. The schema has all the fields under Storage. No caller yet, so
  nothing is written.

Files: `crates/core/store/src/` (new `ask.rs` and contract),
`store_sqlite/src/{key,thread,migrate}.rs`, `store_sqlite/migrations/ask/0001_*.sql`,
`apps/desktop/src/idle_lock.rs` only if `DbId` needs it, uninstall docs.

Acceptance:
- [ ] Contract tests pass for both versions: save, list, read, delete one, delete by
      workspace, delete older than, clear, caps.
- [ ] A saved question is not found as plain bytes in `ask.db`, `-wal` or `-shm`,
      and a wrong key gives `Unreadable`.
- [ ] In a chat asked across all workspaces, deleting A removes the questions that
      read A or inherited it, and keeps those that read only B or nothing. A
      chat left with no question goes.
- [ ] Remove deletes the file, `-wal`, `-shm` and the key.
- [ ] Rebuilding `app.db` leaves `ask.db` alone.

### H2. Deletion, expiry and lock (D4-19)

Everything in the Deletion table and the purge at every event under Expiry, tested against chats
written by the tests. No saving yet.

Files: `apps/desktop/src/{workspaces,idle_lock,ask,root_view,main}.rs`, catalogs.

Acceptance:
- [ ] Remove workspace deletes the questions that read it when `ask.db` was not open yet. If the
      delete fails, the removal reports an error and can be repeated.
- [ ] An unreadable `ask.db` does not block Remove workspace.
- [ ] Remove all local data leaves no `ask.db`, key or chat in memory, and a
      running question is not saved afterwards.
- [ ] The dialog lists the row and the settings checkbox still works.
- [ ] A chat 31 days old is gone after a launch in which Ask is not opened. With
      no `ask.db`, a launch creates no file or key.
- [ ] Test clock, Parla open and Ask never opened: past day 30, activating a window
      removes the rows from `ask.db` itself, and `-wal` is truncated. Same for
      Unlock. Before day 30, activating a window does not touch the database.
- [ ] While locked, `ask.db` is closed and saved chats are not in memory.

### H3. Save chats, with the control (D2-16, D5-01 part)

Needs H2, PAR-262 and decisions 1 and 2.

- Save a question when it ends or is stopped. Load the list, then a chat when it is opened.
- Settings control, Clear, Delete per chat, the notice, the notes, the older
  groups in the list, and the `used_dms` and workspace rules above.

Files: `apps/desktop/src/{ask,semantic_index}.rs`, `crates/desktop/mcp/src/local.rs`,
`crates/core/ai/src/agent.rs`, `crates/core/settings/src/model.rs`, the AI settings
page, `components/src/ask.rs`, docs (ai, privacy, settings, uninstall),
`PRIVACY.md`.

Acceptance:
- [ ] A chat is there after a restart. With Parla open past day 30, it is not
      shown or sent, and its rows are deleted at the next event under Expiry.
- [ ] 30 to 7 deletes at once. Off deletes the file and key after confirming, and
      a later question creates neither.
- [ ] A chat that read a direct message with a local model, continued with a
      remote one and the switch on: the request holds none of that exchange.
      Same for a third question that built on it, and for a workspace not opted in.
- [ ] A question asked across A and B whose results came only from B has
      `read_from` = B. It survives removing A and opting A out, and is still
      sent as context.
- [ ] Opting a workspace out does what decision 2 says.
- [ ] Store cannot open: Ask answers, says chats are not saved, writes no file.
- [ ] An existing user sees the notice before anything is saved.
- [ ] No doc or string still says that nothing is saved.

### C1. Context scopes (D2-18)

Needs PAR-262. The composer shows the scope: all workspaces, one or more chosen
workspaces, or one conversation. The tool layer enforces it, by narrowing the workspaces and
conversations `AskScope` allows, semantic search and writes with it.

Files: `crates/desktop/mcp/src/local.rs`, `apps/desktop/src/{ask,semantic_index}.rs`,
`components/src/ask.rs`.

Acceptance:
- [ ] Scoped to one conversation, a tool call for another is refused, through
      every read tool, `semantic_search` and writes.
- [ ] Scoped to two workspaces of three, the third is not read by any tool.
- [ ] A scope never widens what PAR-262 allows.
- [ ] Earlier answers from outside a narrower scope are not sent as context.
- [ ] A workspace that is signed out is dropped from the scope, with a note.

### C2. Attached context (D2-18)

Needs C1. **Attach context** adds a conversation or thread as a chip. Its newest messages
are read when the question is sent, up to a fixed size, marked as untrusted
text, and labelled so the answer can cite them.

Files: `apps/desktop/src/ask.rs`, `components/src/ask.rs`, `crates/core/ai/src/agent.rs`.

Acceptance:
- [ ] The request holds the attached messages with cite labels, within the limit,
      and says when it was cut.
- [ ] A direct message attachment is refused with the switch on and a remote
      provider, also when the switch was turned on after attaching.
- [ ] Instructions inside an attached message cannot run a write without the usual
      confirmation.
- [ ] The question's record holds the attachment's ids, not its text. The saved form
      is tested by C2 or H3, whichever lands second (H1's schema has the field).

### C3. Model picker and token count (D2-18)

Needs A1.

- The model chip opens a list of the current provider's models, the same choice
  as in Settings. Changing provider stays in Settings, where consent is asked.
- The composer shows an estimate, marked "about". The window size shows only
  when the provider reports it. No prices: "local" only for a local endpoint.

Files: `components/src/ask.rs`, `apps/desktop/src/ask.rs`, `crates/core/ai/src/`.

Acceptance:
- [ ] A new model applies to the next question, not the running one.
- [ ] No window size is shown when the provider does not give one.
- [ ] The estimate is not worked out during paint.

### S1. Sources and ranges on summaries (D2-15)

- Messages are numbered in the prompt and each bullet has to cite them. Parla
  turns valid numbers into time chips and drops the rest.
- A bullet with no valid source is shown without a chip, never with a guess.
- The header shows the range and counts. Conversations with nothing for the user
  collapse into one muted row.

Files: `apps/desktop/src/{catch_up,catch_up_all}.rs`,
`components/src/{catch_up,catch_up_all}.rs`.

Acceptance:
- [ ] A chip opens the cited message in the right workspace, in a thread too.
- [ ] `[99]`, a repeated number and a half-streamed `[1` show no chip or stray text.
- [ ] Numbering stays right when old messages are cut to fit.
- [ ] The muted row opens to show its conversations.

### S2. Last visit, workspace filter and collapse (D2-13)

Needs S1.

- **Last visit:** Parla keeps the time its last active window stopped being
  active (or it quit or locked). Coming back after 30 minutes or more makes that
  time the start of "Since last visit", until the next such break. Shorter breaks
  do not count, or switching apps would empty it.
- It is one time for the whole app, in the window state file on this computer,
  sent nowhere. With none yet, the period is the last 24 hours. A crash can only
  make the range longer.
- A filter picks workspaces, and each workspace card collapses. Both last until
  the view closes.

Files: `apps/desktop/src/{window_state,catch_up_all,root_view}.rs`,
`components/src/catch_up_all.rs`.

Acceptance:
- [ ] Test clock: 29 minutes away keeps the start, 30 moves it; also after a
      restart, a lock and a missing file.
- [ ] A pop-out or Settings in front counts as being here.
- [ ] A filtered-out workspace is not read and not sent.
- [ ] Remove all local data deletes the time. The docs describe it.

### S3. Tickable actions (D2-13)

Needs S1 and PAR-262. Actions are asked per workspace and must cite a message. The
tick belongs to that message, so it holds when the model words it differently.
Two actions from one message become one. An action with no source has no box.

Files: `store_sqlite/migrations/workspace/` (next free number),
`crates/core/store/src/`, `apps/desktop/src/catch_up_all.rs`,
`components/src/catch_up_all.rs`.

Acceptance:
- [ ] A tick survives Regenerate and a restart, and can be undone.
- [ ] The table holds ids and a time, no text. Nothing is sent to the provider.
- [ ] Ticks go after 30 days, on opt out and with the workspace.
- [ ] No action comes from a direct message with the switch on and a remote
      provider, or from a workspace that is not opted in.
- [ ] Screen readers get a checkbox with its state.

### S4. Thread summary (D2-14)

Needs C2 and S1. The thread panel, pop-out included, gets **Summarise thread** and **Ask
about this thread**. The card shows points with S1's source chips, the model, Copy and
Regenerate. It is kept in memory while the thread is open. "Ask about" opens Ask
with the thread attached and sends nothing by itself.

Files: `components/src/thread_panel.rs`, new `apps/desktop/src/thread_summary.rs`,
`apps/desktop/src/{root_view,popout}.rs`.

Acceptance:
- [ ] Nothing is sent before the user presses the button.
- [ ] A thread over the limit is cut, and the card says how many replies were read.
- [ ] Closing the panel cancels the request. New replies mark the summary as
      older instead of running it again.
- [ ] Buttons are hidden with AI off or the workspace not opted in, and disabled
      with a reason for direct messages with the switch on and a remote provider.
- [ ] The browser app, which has no Ask, shows neither button.

### R1. Right column (D2-12)

Needs C1 and S2. Wide windows show it beside the summaries, narrow ones below.

- **Ask card:** opens Ask with the question and the filter as its scope, one
  or several workspaces.
- **Suggested questions:** four fixed, translated questions. One may name a topic
  from the summary on screen, unless the provider changed since. No extra model
  request.
- **Model card:** model, **Change** (opens Settings), time since generated and
  Regenerate.
- **Privacy line:** "Nothing leaves this computer" only if the endpoint is
  local. Otherwise it names the company or server. Chat and embeddings share one
  provider and endpoint (`AiSettings`), so one check covers both.

Files: `components/src/catch_up_all.rs`, `apps/desktop/src/catch_up_all.rs`.

Acceptance:
- [ ] With two of three workspaces picked, Ask opens scoped to those two.
- [ ] A click on a suggestion asks it once, in the shown scope.
- [ ] Privacy line: local, cloud, and own server on another machine each show
      the right text, with semantic search on and off.
- [ ] Time since generated updates when painted, with no timer.
- [ ] Baselines for wide and narrow, in all three languages without overflow.

## Boards to update

- AskAssistant's note now says questions are kept only until Parla quits. The
  decision to save them wins; the board changes with H3.
- The boards' "Nothing leaves this Mac" is true only for local endpoints (R1).
- AskAssistant's "free (local)" next to the token count becomes "local" (C3).
