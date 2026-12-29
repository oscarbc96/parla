//! The Ask window: a question about the user's conversations, answered by
//! the model chosen in Settings › AI with the app's own tools (the MCP
//! server's handlers, in-process: [`mcp::local`]). The loop itself
//! is [`ai::agent`]; this module runs it off the main thread, bounds it in
//! time, cancels it, and keeps the questions of this session.
//!
//! History lives in memory only ([`AskHistory`], bounded): nothing about a
//! question or its answer is written to disk, as the uninstall docs promise.
//! Writes: while MCP is on ([`AskWrites`]) the model is also offered the
//! write tools, in workspaces where Settings › External AI integrations allows writes. Every
//! write opens the app's write confirmation window (the one MCP clients
//! get), is audited, and draws on the MCP write limits; a declined write
//! tells the model so. The trace shows each write and its outcome.

use std::collections::HashMap;
use std::str::FromStr as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ai::AiError;
use ai::agent::{AgentEvent, AgentLimits, AgentRequest, Citation, Exchange, Source, ToolOutput};
use components::ai_problem::AiProblem;
use components::ask::{
    AskEvent, AskHistoryEntry, AskModelInfo, AskPhase, AskSourceChip, AskState, AskTraceRow,
    AskTurn, AskView, AskWrite,
};
use domain::{ConversationId, ConversationKind, MessageId, MessageTs};
use futures::FutureExt as _;
use futures::StreamExt as _;
use futures::future::BoxFuture;
use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, Focusable as _, Global,
    IntoElement, ParentElement as _, Render, Styled as _, Subscription, Task, Window, div, size,
};
use mcp::backend::Backend;
use mcp::confirm::{Confirmation, Confirmer};
use mcp::limits::Limits;
use mcp::local::{LocalTools, LocalWrites, ReadScope};
use serde_json::Value;
use settings::{AiSettings, SettingsStore, WorkspaceKey};

use crate::ai_backend;
use crate::secret_store::AppSecrets;

/// Conversations the history keeps; the oldest goes first.
pub const MAX_CONVERSATIONS: usize = 20;
/// Questions one conversation keeps; a further one starts a new conversation.
pub const MAX_TURNS: usize = 20;
/// Earlier exchanges sent to the model with a follow-up.
const CONTEXT_EXCHANGES: usize = 6;
/// Longest a question may take, tool calls included.
pub const OVERALL_TIMEOUT: Duration = Duration::from_secs(180);
/// Longest argument value the trace shows.
const MAX_ARG_CHARS: usize = 32;
/// Longest argument summary the trace shows.
const MAX_ARGS_CHARS: usize = 96;
/// Days a conversation shows in the history ("This week").
const HISTORY_DAYS: i64 = 7;

/// The backend Ask's tools read through. Tests install a `FakeBackend`;
/// without it Ask uses the MCP host's.
#[derive(Clone)]
pub struct AskBackend(pub Arc<dyn Backend>);

impl Global for AskBackend {}

/// What Ask writes through: the MCP host's (while MCP is on), or a test's.
#[derive(Clone)]
pub struct AskWrites {
    pub writes: LocalWrites,
    /// Resolves once the audit log is open.
    pub ready: Option<futures::future::Shared<BoxFuture<'static, ()>>>,
}

impl Global for AskWrites {}

/// Where a write call is with the user's confirmation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteState {
    /// Not asked yet (the policy checks run first).
    Pending,
    Waiting,
    Confirmed,
    Denied,
}

/// One tool call as the trace shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallRecord {
    pub name: String,
    pub args: String,
    /// `None` while it runs.
    pub ok: Option<bool>,
    pub bytes: usize,
    /// `Some` for a write tool.
    pub write: Option<WriteState>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Thinking,
    Answering,
    Done,
    Stopped,
    Failed(AiError),
}

/// One question and what came of it.
#[derive(Clone, Debug)]
pub struct Turn {
    pub question: String,
    pub calls: Vec<CallRecord>,
    pub limit_reached: bool,
    pub answer: String,
    pub citations: Vec<Citation>,
    /// `(workspace, conversation)` to the name a source chip shows.
    pub names: HashMap<(String, String), String>,
    pub phase: Phase,
    pub elapsed: Option<Duration>,
    /// What the answer could read: it is sent again only to a model that
    /// may read all of it.
    scope: ReadScope,
}

impl Turn {
    fn new(question: String) -> Self {
        Self {
            question,
            calls: Vec::new(),
            limit_reached: false,
            answer: String::new(),
            citations: Vec::new(),
            names: HashMap::new(),
            scope: ReadScope::default(),
            phase: Phase::Thinking,
            elapsed: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Conversation {
    pub id: u64,
    pub started: jiff::Timestamp,
    pub turns: Vec<Turn>,
}

/// The questions asked since Parla started. Memory only; at most
/// [`MAX_CONVERSATIONS`] of [`MAX_TURNS`] questions each.
#[derive(Default)]
pub struct AskHistory {
    next_id: u64,
    /// Oldest first.
    conversations: Vec<Conversation>,
}

impl Global for AskHistory {}

impl AskHistory {
    pub fn conversations(&self) -> &[Conversation] {
        &self.conversations
    }

    pub fn get(&self, id: u64) -> Option<&Conversation> {
        self.conversations.iter().find(|c| c.id == id)
    }

    fn get_mut(&mut self, id: u64) -> Option<&mut Conversation> {
        self.conversations.iter_mut().find(|c| c.id == id)
    }

    fn start(&mut self, started: jiff::Timestamp) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.conversations.push(Conversation {
            id,
            started,
            turns: Vec::new(),
        });
        if self.conversations.len() > MAX_CONVERSATIONS {
            self.conversations.remove(0);
        }
        id
    }

    fn turn_mut(&mut self, id: u64, turn: usize) -> Option<&mut Turn> {
        self.get_mut(id)?.turns.get_mut(turn)
    }
}

/// The tools Ask offers: the MCP tools, in-process, and `semantic_search`
/// while the semantic index is complete.
struct AskTools {
    local: LocalTools,
    semantic: Option<SemanticTool>,
}

/// What `semantic_search` searches with.
pub struct SemanticTool {
    pub client: Arc<dyn ai::AiClient>,
    pub scope: store::VectorScope,
    pub workspaces: Vec<WorkspaceKey>,
    pub store: crate::semantic_index::SemanticStore,
    pub backend: Arc<dyn Backend>,
    /// Whether hits from direct and group messages may be returned.
    pub include_dms: bool,
}

impl SemanticTool {
    /// Embeds the query, then the nearest stored messages over the
    /// workspaces asked for, best first, labelled from `first_cite`.
    pub async fn call(&self, arguments: Value, first_cite: usize) -> ToolOutput {
        let fail = |text: String| ToolOutput {
            ok: false,
            text,
            sources: Vec::new(),
        };
        let args = match ai::semantic::parse_args(arguments) {
            Ok(a) => a,
            Err(text) => return fail(text),
        };
        let targets: Vec<WorkspaceKey> = match &args.workspace {
            Some(w) => match WorkspaceKey::from_str(w) {
                Ok(k) if self.workspaces.contains(&k) => vec![k],
                _ => return fail(ai::semantic::failure(ai::semantic::UNKNOWN_WORKSPACE)),
            },
            None => self.workspaces.clone(),
        };
        let query = match self.client.embed(&self.scope.model, vec![args.query]).await {
            Ok(mut v) if v.len() == 1 => v.remove(0),
            _ => return fail(ai::semantic::failure(ai::semantic::FAILED)),
        };
        let mut conversations: HashMap<WorkspaceKey, Vec<domain::Conversation>> = HashMap::new();
        // Ask for more when some of the hits may be dropped.
        let limit = if self.include_dms {
            args.limit
        } else {
            args.limit * 4
        };
        let mut found = Vec::new();
        for ws in targets {
            let Ok(hits) = self
                .store
                .index
                .vectors_nearest(&ws, &self.scope, query.clone(), limit)
                .await
            else {
                continue;
            };
            let list = self.backend.conversations(&ws).await.unwrap_or_default();
            // A conversation of unknown kind could be a DM: dropped too.
            found.extend(
                hits.into_iter()
                    .filter(|h| {
                        self.include_dms
                            || list.iter().any(|c| {
                                c.id == h.id.conversation
                                    && matches!(
                                        c.kind,
                                        ConversationKind::Channel
                                            | ConversationKind::PrivateChannel
                                    )
                            })
                    })
                    .map(|h| (ws.clone(), h)),
            );
            conversations.insert(ws, list);
        }
        found.sort_by(|a, b| b.1.score.total_cmp(&a.1.score));
        found.truncate(args.limit);
        let mut members: HashMap<WorkspaceKey, Vec<domain::Member>> = HashMap::new();
        let mut out = Vec::with_capacity(found.len());
        for (ws, hit) in found {
            let Ok(Some(m)) = self
                .store
                .store
                .message(&ws, &hit.id.conversation, &hit.id.ts)
                .await
            else {
                continue;
            };
            let place = conversations
                .get(&ws)
                .and_then(|l| l.iter().find(|c| c.id == m.id.conversation))
                .map(display_name)
                .unwrap_or_else(|| m.id.conversation.0.to_string());
            if !members.contains_key(&ws) {
                let list = self.store.store.members(&ws).await.unwrap_or_default();
                members.insert(ws.clone(), list);
            }
            let author = match &m.author {
                Some(u) => {
                    let stored = members
                        .get(&ws)
                        .and_then(|l| l.iter().find(|x| x.id == *u).cloned());
                    let found = match stored {
                        Some(x) => Some(x),
                        None => self.backend.member(&ws, u).await.ok().flatten(),
                    };
                    let name = match found {
                        Some(x) if !x.display_name.is_empty() => x.display_name.to_string(),
                        Some(x) if !x.real_name.is_empty() => x.real_name.to_string(),
                        _ => u.0.to_string(),
                    };
                    Some(ai::semantic::SemanticAuthor {
                        user: u.0.to_string(),
                        untrusted_name: name,
                    })
                }
                None => None,
            };
            out.push(ai::semantic::SemanticHit {
                workspace: ws.to_string(),
                conversation: m.id.conversation.0.to_string(),
                untrusted_conversation_name: place,
                ts: m.id.ts.0.to_string(),
                thread_ts: m.thread_root.as_ref().map(|t| t.0.to_string()),
                author,
                untrusted_snippet: ai::semantic::snippet(&m.plain),
                score: hit.score,
            });
        }
        let (text, sources) = ai::semantic::render(&out, first_cite);
        ToolOutput {
            ok: true,
            text,
            sources,
        }
    }
}

impl ai::agent::ToolRunner for AskTools {
    fn prepare(&self) -> BoxFuture<'_, ()> {
        self.local.refresh().boxed()
    }

    fn can_write(&self) -> bool {
        self.local.can_write()
    }

    fn specs(&self) -> Vec<ai::ToolSpec> {
        let mut specs: Vec<ai::ToolSpec> = self
            .local
            .tools()
            .into_iter()
            .map(|t| ai::ToolSpec {
                name: t.name,
                description: t.description,
                parameters: t.input_schema,
            })
            .collect();
        if self.semantic.is_some() {
            specs.push(ai::semantic::spec());
        }
        specs
    }

    fn call(&self, name: &str, arguments: Value, first_cite: usize) -> BoxFuture<'_, ToolOutput> {
        let name = name.to_owned();
        async move {
            if name == ai::semantic::TOOL
                && let Some(sem) = &self.semantic
            {
                return sem.call(arguments, first_cite).await;
            }
            let out = self.local.call(&name, arguments, first_cite).await;
            ToolOutput {
                ok: out.ok,
                text: out.text,
                sources: out
                    .sources
                    .into_iter()
                    .map(|m| Source {
                        workspace: m.workspace,
                        conversation: m.conversation,
                        ts: m.ts,
                    })
                    .collect(),
            }
        }
        .boxed()
    }
}

/// The arguments of a call as the trace shows them: `key=value` pairs,
/// strings quoted and long values cut.
pub fn short_args(args: &Value) -> String {
    let Value::Object(o) = args else {
        return String::new();
    };
    let mut parts = Vec::new();
    for (k, v) in o {
        let shown = match v {
            Value::String(s) => {
                let cut: String = s.chars().take(MAX_ARG_CHARS).collect();
                let more = if s.chars().count() > MAX_ARG_CHARS {
                    "…"
                } else {
                    ""
                };
                format!("{k}=\"{cut}{more}\"")
            }
            Value::Number(_) | Value::Bool(_) => format!("{k}={v}"),
            Value::Null => continue,
            Value::Array(_) | Value::Object(_) => format!("{k}=…"),
        };
        parts.push(shown);
    }
    let joined = parts.join(" ");
    if joined.chars().count() > MAX_ARGS_CHARS {
        let cut: String = joined.chars().take(MAX_ARGS_CHARS).collect();
        cut + "…"
    } else {
        joined
    }
}

/// What the run sends the window.
enum Msg {
    Agent(AgentEvent),
    Names(Vec<((String, String), String)>),
    /// The write in flight was put to the user, or answered.
    Write(WriteState),
}

/// The app's confirmer, reporting to the trace when it asks and what the
/// user answered.
struct Watched {
    inner: Arc<dyn Confirmer>,
    tx: futures::channel::mpsc::UnboundedSender<Msg>,
}

impl Confirmer for Watched {
    fn confirm(&self, req: mcp::confirm::WriteRequest) -> BoxFuture<'static, Confirmation> {
        let _ = self.tx.unbounded_send(Msg::Write(WriteState::Waiting));
        let answer = self.inner.confirm(req);
        let tx = self.tx.clone();
        async move {
            let a = answer.await;
            let state = match a {
                Confirmation::Approved | Confirmation::ApprovedForSession => WriteState::Confirmed,
                Confirmation::Declined | Confirmation::TimedOut => WriteState::Denied,
            };
            let _ = tx.unbounded_send(Msg::Write(state));
            a
        }
        .boxed()
    }
}

/// Stops a Tokio task when dropped (a cancelled question).
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Running {
    /// What it was started under: a change that takes any of it away stops it.
    settings: AiSettings,
    scope: ReadScope,
    conversation: u64,
    turn: usize,
    started: Instant,
    /// Dropping it stops the question.
    _task: Task<()>,
}

/// The Ask window's root: the view and the questions in flight.
pub struct AskRoot {
    view: Entity<AskView>,
    current: Option<u64>,
    running: Option<Running>,
    _subs: Vec<Subscription>,
}

impl AskRoot {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let view = cx.new(AskView::new);
        let subs = vec![
            cx.subscribe_in(&view, window, |this, _, ev: &AskEvent, window, cx| {
                this.on_event(ev, window, cx)
            }),
            cx.observe_global::<SettingsStore>(|this, cx| {
                this.stop_if_withdrawn(cx);
                this.refresh(cx)
            }),
            cx.observe_global::<crate::semantic_index::SemanticIndexer>(|this, cx| {
                this.refresh(cx)
            }),
        ];
        cx.default_global::<AskHistory>();
        let current = cx
            .global::<AskHistory>()
            .conversations()
            .last()
            .map(|c| c.id);
        let mut root = Self {
            view,
            current,
            running: None,
            _subs: subs,
        };
        root.refresh(cx);
        let focus = root.view.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        root
    }

    pub fn view(&self) -> &Entity<AskView> {
        &self.view
    }

    /// The conversation shown.
    pub fn current(&self) -> Option<u64> {
        self.current
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    fn on_event(&mut self, ev: &AskEvent, _: &mut Window, cx: &mut Context<Self>) {
        match ev {
            AskEvent::Submit(q) => self.ask(q.clone(), cx),
            AskEvent::Cancel => self.cancel(cx),
            AskEvent::OpenSource { turn, number } => self.open_source(*turn, *number, cx),
            AskEvent::OpenSettings => {
                crate::app_state::open_settings_page(cx, crate::settings_window::Page::Ai)
            }
            AskEvent::Retry => self.retry(cx),
            AskEvent::NewChat => {
                self.cancel(cx);
                self.current = None;
                self.refresh(cx);
            }
            AskEvent::PauseIndexing(pause) => crate::semantic_index::set_all_paused(*pause, cx),
            AskEvent::AskAnyway => crate::semantic_index::ask_anyway(cx),
            AskEvent::Select(id) => {
                if self.running.is_none() {
                    self.current = Some(*id);
                    self.refresh(cx);
                }
            }
        }
    }

    /// Asks `question` in the conversation shown (a new one when there is
    /// none or it is full).
    pub fn ask(&mut self, question: String, cx: &mut Context<Self>) {
        let question = question.trim().to_owned();
        if question.is_empty() || self.running.is_some() {
            return;
        }
        if !self.may_ask(cx) {
            return;
        }
        let now = components::now(cx);
        let history = cx.global_mut::<AskHistory>();
        let id = match self.current {
            Some(id) if history.get(id).is_some_and(|c| c.turns.len() < MAX_TURNS) => id,
            _ => history.start(now),
        };
        let Some(conversation) = history.get_mut(id) else {
            return;
        };
        conversation.turns.push(Turn::new(question));
        let turn = conversation.turns.len() - 1;
        self.current = Some(id);
        self.start(id, turn, cx);
    }

    /// Whether a question may be sent now; shows why not otherwise.
    fn may_ask(&mut self, cx: &mut Context<Self>) -> bool {
        let s = &cx.global::<SettingsStore>().current().ai;
        let may = s.enabled && !s.opted_in.is_empty() && s.model.is_some();
        if !may {
            self.refresh(cx);
        }
        may
    }

    /// Stops the question in flight once the settings no longer allow what
    /// it may read or where it sends it.
    fn stop_if_withdrawn(&mut self, cx: &mut Context<Self>) {
        let Some(r) = &self.running else { return };
        let now = &cx.global::<SettingsStore>().current().ai;
        if ai_backend::still_allowed(&r.settings, now).is_err()
            || !covers(&read_scope(now), &r.scope)
        {
            self.cancel(cx);
        }
    }

    /// Asks the last question of the conversation shown again.
    fn retry(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.current else { return };
        if self.running.is_some() || !self.may_ask(cx) {
            return;
        }
        let Some(c) = cx.global_mut::<AskHistory>().get_mut(id) else {
            return;
        };
        let Some(last) = c.turns.last_mut() else {
            return;
        };
        *last = Turn::new(std::mem::take(&mut last.question));
        let turn = c.turns.len() - 1;
        self.start(id, turn, cx);
    }

    /// Stops the question in flight; what was answered so far stays.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.running.take() else { return };
        let elapsed = r.started.elapsed();
        if let Some(t) = cx
            .global_mut::<AskHistory>()
            .turn_mut(r.conversation, r.turn)
        {
            t.phase = Phase::Stopped;
            t.elapsed = Some(elapsed);
            for c in t.calls.iter_mut().filter(|c| c.ok.is_none()) {
                c.ok = Some(false);
                if c.write == Some(WriteState::Waiting) {
                    c.write = Some(WriteState::Denied);
                }
            }
        }
        self.refresh(cx);
    }

    fn start(&mut self, id: u64, turn: usize, cx: &mut Context<Self>) {
        let s = cx.global::<SettingsStore>().current().ai.clone();
        let Some(model) = s.model.clone() else { return };
        let scope = read_scope(&s);
        let (question, earlier) = {
            let c = cx.global::<AskHistory>().get(id).expect("conversation");
            let earlier: Vec<Exchange> = c.turns[..turn]
                .iter()
                .filter(|t| t.phase == Phase::Done && !t.answer.is_empty())
                .filter(|t| covers(&scope, &t.scope))
                .map(|t| Exchange {
                    question: t.question.clone(),
                    answer: t.answer.clone(),
                })
                .collect();
            let skip = earlier.len().saturating_sub(CONTEXT_EXCHANGES);
            (
                c.turns[turn].question.clone(),
                earlier.into_iter().skip(skip).collect::<Vec<_>>(),
            )
        };
        if let Some(t) = cx.global_mut::<AskHistory>().turn_mut(id, turn) {
            t.scope = scope.clone();
        }
        let request = AgentRequest {
            model,
            history: earlier,
            question,
        };
        let backend = cx
            .try_global::<AskBackend>()
            .map(|b| b.0.clone())
            .or_else(|| crate::mcp_host::McpHost::backend(cx));
        let limits = cx.default_global::<AskLimitsSlot>().get().clone();
        let writes = cx
            .try_global::<AskWrites>()
            .cloned()
            .or_else(|| crate::mcp_host::McpHost::ask_writes(cx));
        let lookup = ai_backend::key_name(&s)
            .and_then(|name| Some((cx.try_global::<AppSecrets>()?.clone(), name)));
        // Offered only once the index is complete (Ask anyway answers
        // with the keyword tools).
        let semantic = crate::semantic_index::search_scope(cx);
        let handle = crate::runtime::handle(cx);
        let started = Instant::now();
        let (settings, reach) = (s.clone(), scope.clone());
        let task = cx.spawn(async move |this, cx| {
            let key = match lookup {
                Some((secrets, name)) => secrets.get(&name).await.ok().flatten(),
                None => None,
            };
            let made = this.update(cx, |_, cx| ai_backend::client(&s, key.as_ref(), cx));
            drop(key);
            let client = match (made, backend) {
                (Ok(Ok(c)), Some(b)) => (c, b),
                (Ok(Err(e)), _) => {
                    let _ = this.update(cx, |v, cx| v.finish_with(Phase::Failed(e), cx));
                    return;
                }
                (Ok(Ok(_)), None) => {
                    let _ = this.update(cx, |v, cx| {
                        v.finish_with(Phase::Failed(AiError::BadResponse), cx)
                    });
                    return;
                }
                (Err(_), _) => return,
            };
            let (client, backend) = client;
            let (tx, mut rx) = futures::channel::mpsc::unbounded::<Msg>();
            let run = run_question(
                client,
                backend,
                limits,
                writes,
                (request, scope),
                semantic,
                tx,
            );
            // Kept here: dropping this task (Stop, a new question, the
            // window closing) stops the run.
            let _guard: Box<dyn std::any::Any> = match handle {
                Some(h) => Box::new(AbortOnDrop(h.spawn(run))),
                None => Box::new(cx.background_spawn(run)),
            };
            let mut timeout = cx.background_executor().timer(OVERALL_TIMEOUT).fuse();
            loop {
                let next = futures::select! {
                    m = rx.next() => m,
                    _ = timeout => {
                        let _ = this.update(cx, |v, cx| {
                            v.finish_with(Phase::Failed(AiError::Timeout), cx)
                        });
                        return;
                    }
                };
                let Some(msg) = next else { break };
                if this.update(cx, |v, cx| v.apply(msg, cx)).is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |v, cx| v.finish_with(Phase::Done, cx));
        });
        self.running = Some(Running {
            settings,
            scope: reach,
            conversation: id,
            turn,
            started,
            _task: task,
        });
        self.refresh(cx);
    }

    /// Ends the question in flight with `phase`, unless it already ended.
    fn finish_with(&mut self, phase: Phase, cx: &mut Context<Self>) {
        let Some(r) = self.running.take() else { return };
        if let Some(t) = cx
            .global_mut::<AskHistory>()
            .turn_mut(r.conversation, r.turn)
        {
            if matches!(t.phase, Phase::Thinking | Phase::Answering) {
                t.phase = phase;
            }
            t.elapsed = Some(r.started.elapsed());
        }
        self.refresh(cx);
    }

    fn apply(&mut self, msg: Msg, cx: &mut Context<Self>) {
        let Some(r) = &self.running else { return };
        let (id, turn) = (r.conversation, r.turn);
        let mut ended = None;
        {
            let Some(t) = cx.global_mut::<AskHistory>().turn_mut(id, turn) else {
                return;
            };
            match msg {
                Msg::Names(names) => t.names.extend(names),
                Msg::Write(state) => {
                    if let Some(c) = t.calls.iter_mut().rev().find(|c| c.ok.is_none()) {
                        c.write = c.write.map(|_| state);
                    }
                }
                Msg::Agent(e) => match e {
                    AgentEvent::Token(s) => {
                        t.phase = Phase::Answering;
                        t.answer.push_str(&s);
                    }
                    AgentEvent::ResetAnswer => {
                        t.phase = Phase::Thinking;
                        t.answer.clear();
                    }
                    AgentEvent::ToolStarted { name, arguments } => t.calls.push(CallRecord {
                        write: mcp::local::is_write_tool(&name).then_some(WriteState::Pending),
                        name,
                        args: short_args(&arguments),
                        ok: None,
                        bytes: 0,
                    }),
                    AgentEvent::ToolFinished { ok, result_bytes } => {
                        if let Some(c) = t.calls.iter_mut().rev().find(|c| c.ok.is_none()) {
                            c.ok = Some(ok);
                            c.bytes = result_bytes;
                            // The prompt gave up (timeout) without an answer.
                            if c.write == Some(WriteState::Waiting) {
                                c.write = Some(WriteState::Denied);
                            }
                        }
                    }
                    AgentEvent::ToolLimitReached => t.limit_reached = true,
                    AgentEvent::Finished { answer, citations } => {
                        t.answer = answer;
                        t.citations = citations;
                        ended = Some(Phase::Done);
                    }
                    AgentEvent::Failed(e) => ended = Some(Phase::Failed(e)),
                },
            }
        }
        match ended {
            Some(p) => self.finish_with(p, cx),
            None => self.refresh(cx),
        }
    }

    /// Where source `number` of answer `turn` (of the conversation shown) is.
    pub fn citation_target(
        &self,
        turn: usize,
        number: usize,
        cx: &App,
    ) -> Option<(WorkspaceKey, MessageId)> {
        let c = cx.try_global::<AskHistory>()?.get(self.current?)?;
        let s = &c
            .turns
            .get(turn)?
            .citations
            .iter()
            .find(|c| c.number == number)?
            .source;
        let ws = WorkspaceKey::from_str(&s.workspace).ok()?;
        Some((
            ws,
            MessageId {
                conversation: ConversationId(s.conversation.as_str().into()),
                ts: MessageTs(s.ts.as_str().into()),
            },
        ))
    }

    /// Shows the cited message in a main window.
    fn open_source(&mut self, turn: usize, number: usize, cx: &mut Context<Self>) {
        let Some((ws, id)) = self.citation_target(turn, number, cx) else {
            return;
        };
        let front = cx
            .try_global::<crate::workspaces::WorkspacesHandle>()
            .and_then(|h| {
                let w = h.0.read(cx);
                w.window_showing(&ws).or_else(|| w.front_window())
            });
        let Some(root) = front.and_then(|h| h.downcast::<crate::root_view::RootView>()) else {
            return;
        };
        let _ = root.update(cx, |root, window, cx| {
            root.navigate(ws, id.conversation.clone(), Some(id), window, cx);
            window.activate_window();
        });
        cx.activate(true);
    }

    /// Redraws the view from the history and the settings.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let state = self.state(cx);
        self.view.update(cx, |v, cx| v.set_state(state, cx));
    }

    fn state(&self, cx: &App) -> AskState {
        let l = i18n::gpui::localizer(cx);
        let s = &cx.global::<SettingsStore>().current().ai;
        let blocked = if !s.enabled {
            Some(AiProblem::Off)
        } else if s.opted_in.is_empty() {
            Some(AiProblem::NotOptedIn)
        } else if s.model.is_none() {
            Some(AiProblem::NoModel)
        } else {
            None
        };
        let model = s.model.as_ref().map(|m| AskModelInfo {
            label: t!(
                l,
                "ask-model-label",
                model = m.clone(),
                provider = ai_backend::provider_name(&l, s.provider)
            )
            .into_owned()
            .into(),
            local: ai::is_local_endpoint(ai_backend::endpoint(s)),
        });
        let tz = components::time_zone(cx);
        let now = components::now(cx);
        let today = tz.to_datetime(now).date();
        let clock = cx.global::<SettingsStore>().current().messages.clock;
        let history = cx.try_global::<AskHistory>();
        let entries = history
            .map(|h| {
                h.conversations()
                    .iter()
                    .rev()
                    .filter(|c| !c.turns.is_empty())
                    .filter(|c| (now - c.started).as_secs() < HISTORY_DAYS * 86_400)
                    .map(|c| AskHistoryEntry {
                        id: c.id,
                        title: c.turns[0].question.clone().into(),
                        earlier: tz.to_datetime(c.started).date() < today,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let turns = self
            .current
            .and_then(|id| history?.get(id))
            .map(|c| {
                c.turns
                    .iter()
                    .map(|t| self.turn_state(t, s, clock, &tz, today, &l))
                    .collect()
            })
            .unwrap_or_default();
        let indexing = if blocked.is_none() && self.running.is_none() {
            indexing_card(s, &l, cx)
        } else {
            None
        };
        AskState {
            model,
            turns,
            history: entries,
            selected: self.current,
            running: self.running.is_some(),
            blocked,
            indexing,
        }
    }

    fn turn_state(
        &self,
        t: &Turn,
        s: &settings::AiSettings,
        clock: settings::Clock,
        tz: &jiff::tz::TimeZone,
        today: jiff::civil::Date,
        l: &i18n::Localizer,
    ) -> AskTurn {
        let trace = t
            .calls
            .iter()
            .map(|c| {
                let write = c.write.map(|w| match (w, c.ok) {
                    // Allowed earlier in this question ("Always for this session").
                    (WriteState::Pending, Some(true)) => AskWrite::Confirmed,
                    (WriteState::Pending, Some(false)) => AskWrite::NotRun,
                    (WriteState::Pending, None) => AskWrite::Pending,
                    (WriteState::Waiting, _) => AskWrite::Waiting,
                    (WriteState::Confirmed, Some(false)) => AskWrite::NotRun,
                    (WriteState::Confirmed, _) => AskWrite::Confirmed,
                    (WriteState::Denied, _) => AskWrite::Denied,
                });
                let result: SharedStr = match (write, c.ok) {
                    (Some(AskWrite::Waiting), _) => t!(l, "ask-trace-waiting").into_owned().into(),
                    (Some(AskWrite::Denied), _) => t!(l, "ask-trace-denied").into_owned().into(),
                    (_, None) => SharedStr::from("…"),
                    (_, Some(false)) => t!(l, "ask-trace-failed").into_owned().into(),
                    (Some(_), Some(true)) => t!(l, "ask-trace-confirmed").into_owned().into(),
                    (None, Some(true)) => {
                        let kb = ((c.bytes as f64 / 1024.0) * 10.0).round().max(1.0) / 10.0;
                        t!(l, "ask-trace-size", size = kb).into_owned().into()
                    }
                };
                AskTraceRow {
                    name: c.name.clone().into(),
                    args: c.args.clone().into(),
                    result,
                    ok: c.ok != Some(false) || write == Some(AskWrite::Denied),
                    write,
                }
            })
            .collect::<Vec<_>>();
        let count = t.calls.len();
        let trace_summary = match t.elapsed {
            _ if count == 0 => SharedStr::default(),
            Some(d) => {
                let seconds = (d.as_secs_f64() * 10.0).round() / 10.0;
                t!(l, "ask-trace-summary", count = count, seconds = seconds)
                    .into_owned()
                    .into()
            }
            None => t!(l, "ask-trace-running", count = count)
                .into_owned()
                .into(),
        };
        let sources = t
            .citations
            .iter()
            .map(|c| AskSourceChip {
                number: c.number,
                label: source_label(c, &t.names, clock, tz, today, l).into(),
            })
            .collect();
        let phase = match &t.phase {
            Phase::Thinking => AskPhase::Thinking,
            Phase::Answering => AskPhase::Answering,
            Phase::Done => AskPhase::Done,
            Phase::Stopped => AskPhase::Stopped,
            Phase::Failed(e) => AskPhase::Failed(ai_backend::problem(e, s, l)),
        };
        AskTurn {
            question: t.question.clone().into(),
            trace,
            trace_summary,
            limit_reached: t.limit_reached,
            answer: t.answer.clone().into(),
            sources,
            phase,
        }
    }
}

type SharedStr = gpui::SharedString;

/// The progress card while the semantic index is incomplete, unless Ask
/// anyway was chosen.
fn indexing_card(
    s: &settings::AiSettings,
    l: &i18n::Localizer,
    cx: &App,
) -> Option<components::index_progress::IndexProgress> {
    use crate::semantic_index::IndexState;
    use components::index_progress::{IndexProgress, IndexRow, IndexRowState, percent};
    let g = cx.try_global::<crate::semantic_index::SemanticIndexer>()?;
    if !g.is_running() || g.complete() || g.ask_anyway() {
        return None;
    }
    let rows = g
        .rows()
        .into_iter()
        .map(|r| {
            let p = percent(r.stats.indexed, r.stats.total);
            IndexRow {
                name: r.name.into(),
                state: match r.state {
                    IndexState::Done => IndexRowState::Done,
                    IndexState::Indexing => IndexRowState::Indexing(p),
                    IndexState::Waiting => IndexRowState::Waiting,
                    IndexState::Paused | IndexState::Removing => IndexRowState::Paused(p),
                    IndexState::Failed(_) | IndexState::RemoveFailed => IndexRowState::Failed,
                },
                indexed: r.stats.indexed,
            }
        })
        .collect();
    Some(IndexProgress {
        model: s.embeddings_model.clone().unwrap_or_default().into(),
        company: ai_backend::company(l, s.provider).map(Into::into),
        rows,
        paused: g.all_paused(),
    })
}

/// `#design · 09:12`: where the cited message is and when it was written
/// (with the date when not today).
fn source_label(
    c: &Citation,
    names: &HashMap<(String, String), String>,
    clock: settings::Clock,
    tz: &jiff::tz::TimeZone,
    today: jiff::civil::Date,
    l: &i18n::Localizer,
) -> String {
    let place = names
        .get(&(c.source.workspace.clone(), c.source.conversation.clone()))
        .cloned()
        .unwrap_or_else(|| c.source.conversation.clone());
    let ts = MessageTs(c.source.ts.as_str().into());
    let same_day = c
        .source
        .ts
        .split('.')
        .next()
        .and_then(|s| s.parse::<i64>().ok())
        .and_then(|s| jiff::Timestamp::from_second(s).ok())
        .is_some_and(|t| tz.to_datetime(t).date() == today);
    let time = if same_day {
        components::message_row::format_time(&ts, clock, tz, l)
    } else {
        components::message_row::format_date_time(&ts, clock, tz, l)
    };
    t!(l, "ask-source-label", place = place, time = time).into_owned()
}

/// What a question under `s` may read.
fn read_scope(s: &AiSettings) -> ReadScope {
    ReadScope {
        workspaces: s
            .opted_in
            .iter()
            .filter_map(|w| WorkspaceKey::from_str(w).ok())
            .collect(),
        include_dms: !ai_backend::withholds_dms(s),
    }
}

/// Whether everything `earlier` could read is within `now`.
fn covers(now: &ReadScope, earlier: &ReadScope) -> bool {
    (now.include_dms || !earlier.include_dms)
        && earlier
            .workspaces
            .iter()
            .all(|w| now.workspaces.contains(w))
}

/// The question's run, off the main thread: the agent loop, then the
/// names of the conversations its citations point at. Sends everything to
/// the window; ends when done.
async fn run_question(
    client: Arc<dyn ai::AiClient>,
    backend: Arc<dyn Backend>,
    limits: Arc<Limits>,
    writes: Option<AskWrites>,
    (request, read): (AgentRequest, ReadScope),
    semantic: Option<crate::semantic_index::SearchScope>,
    tx: futures::channel::mpsc::UnboundedSender<Msg>,
) {
    let semantic = semantic.map(|(scope, workspaces, store)| SemanticTool {
        client: client.clone(),
        scope,
        workspaces: workspaces
            .into_iter()
            .filter(|w| read.workspaces.contains(w))
            .collect(),
        store,
        backend: backend.clone(),
        include_dms: read.include_dms,
    });
    let mut local = LocalTools::new(backend.clone(), limits).with_scope(read);
    if let Some(w) = writes {
        if let Some(ready) = w.ready {
            ready.await;
        }
        local = local.with_writes(LocalWrites {
            confirmer: Arc::new(Watched {
                inner: w.writes.confirmer.clone(),
                tx: tx.clone(),
            }),
            ..w.writes
        });
    }
    let tools = AskTools { local, semantic };
    let mut finished = None;
    {
        let mut emit = |e: AgentEvent| {
            if matches!(e, AgentEvent::Finished { .. }) {
                finished = Some(e);
            } else {
                let _ = tx.unbounded_send(Msg::Agent(e));
            }
        };
        ai::agent::run(
            client.as_ref(),
            &tools,
            request,
            &AgentLimits::default(),
            &mut emit,
        )
        .await;
    }
    if let Some(AgentEvent::Finished { citations, .. }) = &finished {
        let names = names(backend.as_ref(), citations).await;
        let _ = tx.unbounded_send(Msg::Names(names));
    }
    if let Some(f) = finished {
        let _ = tx.unbounded_send(Msg::Agent(f));
    }
}

/// The display names of the cited conversations: `#name` for a channel,
/// the name of a direct message or group.
async fn names(backend: &dyn Backend, citations: &[Citation]) -> Vec<((String, String), String)> {
    let mut out = Vec::new();
    let mut workspaces: Vec<&str> = citations
        .iter()
        .map(|c| c.source.workspace.as_str())
        .collect();
    workspaces.sort_unstable();
    workspaces.dedup();
    for ws in workspaces {
        let Ok(key) = WorkspaceKey::from_str(ws) else {
            continue;
        };
        let Ok(conversations) = backend.conversations(&key).await else {
            continue;
        };
        for c in citations.iter().filter(|c| c.source.workspace == ws) {
            let Some(conv) = conversations
                .iter()
                .find(|x| *x.id.0 == *c.source.conversation)
            else {
                continue;
            };
            out.push((
                (ws.to_owned(), c.source.conversation.clone()),
                display_name(conv),
            ));
        }
    }
    out
}

/// `#name` for a channel, the name of a direct message or group.
fn display_name(conv: &domain::Conversation) -> String {
    match conv.kind {
        ConversationKind::Channel | ConversationKind::PrivateChannel => {
            format!("#{}", conv.name)
        }
        ConversationKind::Direct | ConversationKind::Group => {
            if conv.name.is_empty() {
                conv.peer
                    .as_ref()
                    .map(|p| p.0.to_string())
                    .unwrap_or_default()
            } else {
                conv.name.to_string()
            }
        }
    }
}

/// Ask's own rate limits: one budget for the app, apart from MCP
/// clients', made on first use.
#[derive(Default)]
struct AskLimitsSlot(Option<Arc<Limits>>);

impl Global for AskLimitsSlot {}

impl AskLimitsSlot {
    fn get(&mut self) -> &Arc<Limits> {
        self.0.get_or_insert_with(|| Arc::new(Limits::system()))
    }
}

impl Render for AskRoot {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .font_family(components::live_settings::ui_font(cx).0)
            .child(self.view.clone())
    }
}

/// The open Ask window, if any.
#[derive(Default)]
struct AskWindow(Option<AnyWindowHandle>, components::open_window::Opening);

impl Global for AskWindow {}

/// Registers `ai::Ask`.
pub fn install(cx: &mut App) {
    cx.on_action(|_: &crate::actions::Ask, cx| {
        open(cx);
    });
}

/// Opens the Ask window, or brings it forward. A new window appears in a
/// later turn: [`window`] then returns it.
pub fn open(cx: &mut App) {
    if crate::idle_lock::is_locked(cx) {
        return;
    }
    if let Some(h) = cx.default_global::<AskWindow>().0
        && h.update(cx, |_, w, _| w.activate_window()).is_ok()
    {
        crate::tray::bring_to_front(cx);
        return;
    }
    if cx.default_global::<AskWindow>().1.busy() {
        return;
    }
    let id = cx.default_global::<AskWindow>().1.begin();
    let bounds = Bounds::centered(
        None,
        size(
            themes::metrics::LAYOUT_WINDOW_ASK_WIDTH,
            themes::metrics::LAYOUT_WINDOW_ASK_HEIGHT,
        ),
        cx,
    );
    components::open_window::open_then(
        cx,
        crate::window_options::ask(bounds),
        |window, cx| cx.new(|cx| AskRoot::new(window, cx)),
        move |opened, cx| {
            let wanted = cx.default_global::<AskWindow>().1.finish(id);
            if let Some(opened) = opened {
                if !wanted || crate::idle_lock::is_locked(cx) {
                    // Closed, or the app locked, while it opened.
                    let _ = opened.update(cx, |_, window, _| window.remove_window());
                    return;
                }
                cx.default_global::<AskWindow>().0 = Some(opened.into());
                crate::tray::bring_to_front(cx);
            }
        },
    );
}

/// The open Ask window, if any.
pub fn window(cx: &App) -> Option<AnyWindowHandle> {
    cx.try_global::<AskWindow>().and_then(|w| w.0)
}

/// Closes the Ask window if it is open (the idle lock); the question in
/// flight stops with it.
pub fn close(cx: &mut App) {
    cx.default_global::<AskWindow>().1.cancel();
    if let Some(h) = cx.try_global::<AskWindow>().and_then(|w| w.0) {
        let _ = h.update(cx, |_, window, _| window.remove_window());
        cx.default_global::<AskWindow>().0 = None;
    }
}
