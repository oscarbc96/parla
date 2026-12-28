//! The Ask window over a scripted model and real read tools on
//! `FakeProvider` data: a tool call runs the MCP read handler and its result
//! feeds the next turn, the answer cites the message it used, the tool-call
//! cap and Stop work, write tools never run, AI off and server failures show
//! the error card, and the history stays in memory, bounded. Writes (while
//! MCP allows them) open the confirmation, run on a yes, are audited, tell
//! the model about a no, and stay within the caps.

use gpui::BorrowAppContext as _;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use ai::{
    AiClient, AiError, ChatEvent, ChatRequest, Events, Model, Tokens, ToolCall, ToolChatRequest,
    TurnMessage,
};
use components::ai_problem::AiProblem;
use components::ask::{AskEvent, AskPhase, AskState, AskWrite};
use domain::test_support::{FakeProvider, cid, conv, member, mid, uid};
use domain::{Message, MessageId};
use futures::FutureExt as _;
use futures::StreamExt as _;
use futures::future::BoxFuture;
use gpui::{Entity, TestAppContext, VisualTestContext};
use i18n::LocalePref;
use mcp::audit::Auditor;
use mcp::confirm::{Confirmation, Confirmer, WriteRequest};
use mcp::local::LocalWrites;
use mcp::policy::SettingsSource;
use mcp::test_support::FakeBackend;
use parla::ai_backend::AiClients;
use parla::ask::{AskBackend, AskHistory, AskRoot, AskWrites, MAX_CONVERSATIONS};
use parla::secret_store::{AppSecrets, MemoryKeychain};
use serde_json::{Value, json};
use settings::{ConfigPaths, SettingsStore};
use store::{AppStore as _, AuditQuery, MemoryAppStore, WriteDecision};

enum Step {
    Say(Vec<ChatEvent>),
    /// A turn that never ends.
    Hang,
    Fail(AiError),
    /// A turn held until the sender fires.
    Held(futures::channel::oneshot::Receiver<()>, Vec<ChatEvent>),
}

/// A model whose turns are scripted, shared by every client the app makes.
#[derive(Clone, Default)]
struct Script {
    steps: Arc<Mutex<VecDeque<Step>>>,
    seen: Arc<Mutex<Vec<ToolChatRequest>>>,
    clients: Arc<Mutex<usize>>,
}

impl Script {
    fn push(&self, s: Step) {
        self.steps.lock().unwrap().push_back(s);
    }
    fn seen(&self) -> Vec<ToolChatRequest> {
        self.seen.lock().unwrap().clone()
    }
}

impl AiClient for Script {
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<Model>, AiError>> {
        async { Ok(Vec::new()) }.boxed()
    }
    fn chat(&self, _: ChatRequest) -> BoxFuture<'_, Result<Tokens, AiError>> {
        async { Err(AiError::BadResponse) }.boxed()
    }
    fn embed(&self, _: &str, _: Vec<String>) -> BoxFuture<'_, Result<Vec<Vec<f32>>, AiError>> {
        async { Err(AiError::BadResponse) }.boxed()
    }
    fn chat_with_tools(&self, request: ToolChatRequest) -> BoxFuture<'_, Result<Events, AiError>> {
        self.seen.lock().unwrap().push(request);
        let step = self
            .steps
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Step::Say(vec![ChatEvent::Token("ok".into())]));
        async move {
            match step {
                Step::Say(events) => Ok(futures::stream::iter(events.into_iter().map(Ok)).boxed()),
                Step::Hang => Ok(futures::stream::pending().boxed()),
                Step::Fail(e) => Err(e),
                Step::Held(hold, events) => {
                    let _ = hold.await;
                    Ok(futures::stream::iter(events.into_iter().map(Ok)).boxed())
                }
            }
        }
        .boxed()
    }
}

fn call(name: &str, args: Value) -> ChatEvent {
    ChatEvent::ToolCall(ToolCall {
        id: None,
        name: name.into(),
        arguments: args,
    })
}

fn ts(n: u64) -> String {
    format!("{}.000000", 1_700_000_000 + n)
}

fn world() -> (Arc<FakeProvider>, Arc<FakeBackend>) {
    let p = FakeProvider::new("W1", uid("u1"));
    p.add_member(member("u1", "Me"));
    p.add_member(member("u2", "Alice"));
    p.add_conversation(conv("C1", "design"));
    // No history: the fake numbers a sent message past the newest one.
    p.add_conversation(conv("C2", "general"));
    let mut dm = conv("D1", "alice");
    dm.kind = domain::ConversationKind::Direct;
    p.add_conversation(dm);
    p.add_message(Message::new(
        mid("D1", &ts(3)),
        Some(uid("u2")),
        Arc::from("dm: the pin is 4321"),
    ));
    p.add_messages(
        &cid("C1"),
        vec![
            Message::new(
                mid("C1", &ts(1)),
                Some(uid("u2")),
                Arc::from("Theme files keep the JSON shape"),
            ),
            Message::new(
                mid("C1", &ts(2)),
                Some(uid("u2")),
                Arc::from("Accent is one of five presets"),
            ),
        ],
    );
    let p = Arc::new(p);
    let backend = Arc::new(FakeBackend::new(vec![p.clone()]));
    (p, backend)
}

struct Ask {
    root: Entity<AskRoot>,
    vcx: VisualTestContext,
    script: Script,
    backend: Arc<FakeBackend>,
    dir: tempfile::TempDir,
}

impl Ask {
    fn state(&mut self) -> AskState {
        self.root
            .read_with(&self.vcx, |r, cx| r.view().read(cx).state().clone())
    }

    /// Asks `q` and waits until the answer ends.
    fn ask(&mut self, q: &str) {
        self.root.update(&mut self.vcx, |r, cx| r.ask(q.into(), cx));
        self.settle(|s| !s.running);
    }

    /// The tools run on the Tokio runtime: park until `done` holds.
    fn settle(&mut self, done: impl Fn(&AskState) -> bool) {
        for _ in 0..4_000 {
            self.vcx.run_until_parked();
            if done(&self.state()) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("Ask did not settle: {:?}", self.state());
    }
}

const ON: &str = r#"{ "ai": { "enabled": true, "model": "llama3.1", "opted_in": ["fake/W1"] } }"#;

fn open(cx: &mut TestAppContext, settings: &str) -> Ask {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    std::fs::write(&paths.settings, settings).unwrap();
    cx.executor().allow_parking();
    let script = Script::default();
    let (_, backend) = world();
    {
        let script = script.clone();
        let backend = backend.clone();
        cx.update(|cx| {
            parla::runtime::init_runtime(cx);
            themes::init_default(cx);
            components::init(cx);
            i18n::gpui::init(
                cx,
                &[components::catalog(), parla::catalog()],
                LocalePref::Code("en".parse().unwrap()),
            );
            cx.set_global(SettingsStore::load(paths));
            cx.set_global(AppSecrets::new(Arc::new(MemoryKeychain::new())));
            cx.set_global(AskBackend(backend));
            cx.set_global(AiClients::new(move |_| {
                *script.clients.lock().unwrap() += 1;
                Ok(Arc::new(script.clone()) as Arc<dyn AiClient>)
            }));
        });
    }
    let (root, vcx) = cx.add_window_view(AskRoot::new);
    let vcx = vcx.clone();
    vcx.run_until_parked();
    Ask {
        root,
        vcx,
        script,
        backend,
        dir,
    }
}

#[gpui::test]
fn a_tool_call_runs_the_real_read_tool_and_the_answer_cites_its_message(cx: &mut TestAppContext) {
    let mut a = open(cx, ON);
    a.script.push(Step::Say(vec![call(
        "read_channel",
        json!({ "workspace": "fake/W1", "conversation": "C1" }),
    )]));
    a.script.push(Step::Say(vec![ChatEvent::Token(
        "Five accent presets [1].".into(),
    )]));
    a.ask("What did we decide about accents?");

    // The tool's real result, from FakeProvider, fed the second turn.
    let seen = a.script.seen();
    assert_eq!(seen.len(), 2);
    let Some(TurnMessage::Tool { name, content, .. }) = seen[1].messages.last() else {
        panic!("expected the tool result: {:?}", seen[1].messages.last());
    };
    assert_eq!(name, "read_channel");
    assert!(
        content.contains("Accent is one of five presets"),
        "{content}"
    );
    assert!(content.contains("\"cite\":\"[1]\""), "{content}");

    let s = a.state();
    let t = &s.turns[0];
    assert_eq!(t.phase, AskPhase::Done);
    assert_eq!(t.answer.as_ref(), "Five accent presets [1].");
    assert_eq!(t.trace.len(), 1);
    assert_eq!(t.trace[0].name.as_ref(), "read_channel");
    assert!(t.trace[0].ok);
    assert!(
        t.trace[0].args.contains("conversation=\"C1\""),
        "{}",
        t.trace[0].args
    );
    assert_eq!(t.sources.len(), 1);
    assert_eq!(t.sources[0].number, 1);
    assert!(
        t.sources[0].label.starts_with("#design · "),
        "{}",
        t.sources[0].label
    );
    // The citation opens the newest message, which the tool listed first.
    let target = a
        .root
        .read_with(&a.vcx, |r, cx| r.citation_target(0, 1, cx))
        .unwrap();
    assert_eq!(target.0.to_string(), "fake/W1");
    assert_eq!(
        target.1,
        MessageId {
            conversation: cid("C1"),
            ts: domain::test_support::ts(&ts(2)),
        }
    );
    assert!(!s.running);
}

#[gpui::test]
fn two_opens_in_one_turn_make_one_window_and_close_cancels_a_pending_open(cx: &mut TestAppContext) {
    let mut ask = open(cx, ON);
    let base = ask.vcx.update(|_, cx| cx.windows().len());
    ask.vcx.update(|_, cx| {
        parla::ask::open(cx);
        parla::ask::open(cx);
    });
    ask.vcx.run_until_parked();
    assert_eq!(ask.vcx.update(|_, cx| cx.windows().len()), base + 1);
    ask.vcx.update(|_, cx| parla::ask::close(cx));
    ask.vcx.run_until_parked();
    assert_eq!(ask.vcx.update(|_, cx| cx.windows().len()), base);
    ask.vcx.update(|_, cx| {
        parla::ask::open(cx);
        parla::ask::close(cx);
    });
    ask.vcx.run_until_parked();
    assert_eq!(ask.vcx.update(|_, cx| cx.windows().len()), base);
}

#[gpui::test]
fn a_follow_up_sends_the_earlier_exchange(cx: &mut TestAppContext) {
    let mut a = open(cx, ON);
    a.script
        .push(Step::Say(vec![ChatEvent::Token("First answer.".into())]));
    a.ask("first?");
    a.script
        .push(Step::Say(vec![ChatEvent::Token("Second answer.".into())]));
    a.ask("second?");
    let seen = a.script.seen();
    let m = &seen[1].messages;
    assert!(m.contains(&TurnMessage::User("first?".into())));
    assert!(m.contains(&TurnMessage::Assistant {
        content: "First answer.".into(),
        calls: Vec::new()
    }));
    assert_eq!(a.state().turns.len(), 2);
    assert_eq!(a.state().history.len(), 1);
}

#[gpui::test]
fn the_tool_call_cap_holds(cx: &mut TestAppContext) {
    let mut a = open(cx, ON);
    for _ in 0..8 {
        a.script
            .push(Step::Say(vec![call("list_channels", json!({}))]));
    }
    a.ask("list everything, again and again");
    let s = a.state();
    let t = &s.turns[0];
    assert_eq!(t.trace.len(), 6);
    assert!(t.limit_reached);
    assert!(a.script.seen().last().unwrap().no_calls);
    assert_eq!(t.phase, AskPhase::Done);
}

#[gpui::test]
fn stop_cancels_the_question(cx: &mut TestAppContext) {
    let mut a = open(cx, ON);
    a.script
        .push(Step::Say(vec![call("list_channels", json!({}))]));
    a.script.push(Step::Hang);
    a.root.update(&mut a.vcx, |r, cx| r.ask("q".into(), cx));
    a.settle(|s| s.turns[0].trace.first().is_some_and(|t| t.ok) && s.running);
    // The second turn has started and hangs.
    for _ in 0..200 {
        if a.script.seen().len() == 2 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(a.state().running);
    assert_eq!(a.state().turns[0].trace.len(), 1);
    a.root.update(&mut a.vcx, |r, cx| r.cancel(cx));
    a.vcx.run_until_parked();
    let s = a.state();
    assert!(!s.running);
    assert_eq!(s.turns[0].phase, AskPhase::Stopped);
    assert_eq!(a.script.seen().len(), 2);
    // A new question can start.
    a.script
        .push(Step::Say(vec![ChatEvent::Token("Again.".into())]));
    a.ask("again");
    assert_eq!(a.state().turns[1].phase, AskPhase::Done);
}

#[gpui::test]
fn write_tools_are_never_offered_and_never_run_while_mcp_is_off(cx: &mut TestAppContext) {
    let mut a = open(cx, ON);
    a.script.push(Step::Say(vec![call(
        "send_message",
        json!({ "workspace": "fake/W1", "conversation": "C1", "text": "hi" }),
    )]));
    a.script
        .push(Step::Say(vec![ChatEvent::Token("I cannot send.".into())]));
    a.ask("post a summary");
    let offered: Vec<String> = a.script.seen()[0]
        .tools
        .iter()
        .map(|t| t.name.clone())
        .collect();
    assert!(offered.contains(&"search_messages".to_owned()));
    for write in [
        "send_message",
        "schedule_message",
        "add_reaction",
        "set_status",
    ] {
        assert!(!offered.contains(&write.to_owned()), "{offered:?}");
    }
    let s = a.state();
    assert!(!s.turns[0].trace[0].ok);
    assert!(a.backend.sent().is_empty());
}

#[gpui::test]
fn ai_off_and_no_model_show_the_card_and_reach_no_server(cx: &mut TestAppContext) {
    let mut a = open(cx, r#"{ "ai": { "enabled": false, "model": "llama3.1" } }"#);
    assert_eq!(a.state().blocked, Some(AiProblem::Off));
    a.ask("q");
    assert!(a.state().turns.is_empty());
    assert_eq!(*a.script.clients.lock().unwrap(), 0);
}

#[gpui::test]
fn the_model_chip_names_a_cloud_company_as_remote(cx: &mut TestAppContext) {
    let mut a = open(
        cx,
        r#"{ "ai": { "enabled": true, "provider": "anthropic", "opted_in": ["fake/W1"],
            "cloud_consent": ["anthropic"], "model": "claude-haiku-4-5" } }"#,
    );
    let model = a.state().model.expect("a model is chosen");
    assert_eq!(&*model.label, "claude-haiku-4-5 · Anthropic");
    assert!(!model.local);
}

#[gpui::test]
fn the_model_chip_names_openai_as_remote(cx: &mut TestAppContext) {
    let mut a = open(
        cx,
        r#"{ "ai": { "enabled": true, "provider": "openai", "opted_in": ["fake/W1"],
            "cloud_consent": ["openai"], "model": "gpt-4.1-mini" } }"#,
    );
    let model = a.state().model.expect("a model is chosen");
    assert_eq!(&*model.label, "gpt-4.1-mini · OpenAI");
    assert!(!model.local);
}

#[gpui::test]
fn no_model_shows_the_card(cx: &mut TestAppContext) {
    let mut a = open(
        cx,
        r#"{ "ai": { "enabled": true, "opted_in": ["fake/W1"] } }"#,
    );
    assert_eq!(a.state().blocked, Some(AiProblem::NoModel));
    assert!(a.state().model.is_none());
    a.ask("q");
    assert_eq!(*a.script.clients.lock().unwrap(), 0);
}

#[gpui::test]
fn a_server_failure_shows_the_problem_card(cx: &mut TestAppContext) {
    let mut a = open(cx, ON);
    a.script.push(Step::Fail(AiError::NotReachable));
    a.ask("q");
    let s = a.state();
    assert!(matches!(
        &s.turns[0].phase,
        AskPhase::Failed(AiProblem::NotReachable { .. })
    ));
    assert!(!s.running);
    // Retry asks again.
    a.script
        .push(Step::Say(vec![ChatEvent::Token("Back.".into())]));
    a.root.update(&mut a.vcx, |r, cx| {
        r.view()
            .update(cx, |_, cx| cx.emit(components::ask::AskEvent::Retry))
    });
    a.settle(|s| !s.running);
    assert_eq!(a.state().turns.len(), 1);
    assert_eq!(a.state().turns[0].answer.as_ref(), "Back.");
}

#[gpui::test]
fn history_stays_in_memory_and_is_bounded(cx: &mut TestAppContext) {
    let mut a = open(cx, ON);
    let settings = ConfigPaths::at(a.dir.path()).settings;
    let before = std::fs::read_to_string(&settings).ok();
    for i in 0..MAX_CONVERSATIONS + 3 {
        a.root.update(&mut a.vcx, |r, cx| {
            r.view()
                .update(cx, |_, cx| cx.emit(components::ask::AskEvent::NewChat))
        });
        a.ask(&format!("secret question {i}"));
    }
    let kept = a
        .vcx
        .update(|_, cx| cx.global::<AskHistory>().conversations().len());
    assert_eq!(kept, MAX_CONVERSATIONS);
    assert_eq!(a.state().history.len(), MAX_CONVERSATIONS);
    // Nothing about a question reached the config folder.
    let mut stack = vec![a.dir.path().to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let bytes = std::fs::read(&p).unwrap();
                assert!(
                    !String::from_utf8_lossy(&bytes).contains("secret question"),
                    "{} holds a question",
                    p.display()
                );
            }
        }
    }
    assert_eq!(std::fs::read_to_string(&settings).ok(), before);
}

// Writes.

type Reply = futures::channel::oneshot::Sender<Confirmation>;

/// The confirmation window, scripted: each prompt goes to the test, or is
/// answered at once with `auto`.
struct Prompts {
    tx: std::sync::mpsc::Sender<(WriteRequest, Reply)>,
    auto: Option<Confirmation>,
}

impl Confirmer for Prompts {
    fn confirm(&self, req: WriteRequest) -> BoxFuture<'static, Confirmation> {
        if let Some(a) = self.auto {
            return async move { a }.boxed();
        }
        let (reply, answer) = futures::channel::oneshot::channel();
        let _ = self.tx.send((req, reply));
        async move { answer.await.unwrap_or(Confirmation::Declined) }.boxed()
    }
}

struct McpSettingsFake(Mutex<settings::McpSettings>);

impl SettingsSource for McpSettingsFake {
    fn mcp(&self) -> Arc<settings::McpSettings> {
        Arc::new(self.0.lock().unwrap().clone())
    }
    fn include_content(&self) -> bool {
        false
    }
}

struct Writes {
    prompts: std::sync::mpsc::Receiver<(WriteRequest, Reply)>,
    audit: Arc<MemoryAppStore>,
    auditor: Auditor,
}

/// MCP on with W1's writes allowed (`allow_writes`), not confirmed: Ask
/// still asks.
fn with_writes(a: &mut Ask, allow_writes: bool, auto: Option<Confirmation>) -> Writes {
    let mut s = settings::McpSettings {
        enabled: true,
        ..settings::McpSettings::default()
    };
    s.workspaces.insert(
        "fake/W1".into(),
        settings::McpWorkspaceSettings {
            enabled: true,
            allow_writes,
            confirm_writes: false,
            ..settings::McpWorkspaceSettings::default()
        },
    );
    let settings: Arc<dyn SettingsSource> = Arc::new(McpSettingsFake(Mutex::new(s)));
    let audit = Arc::new(MemoryAppStore::default());
    let (tx, prompts) = std::sync::mpsc::channel();
    let auditor = a.vcx.update(|_, cx| {
        let rt = parla::runtime::handle(cx).unwrap();
        let _enter = rt.enter();
        Auditor::new(audit.clone(), settings.clone(), || 1_000)
    });
    let writes = AskWrites {
        writes: LocalWrites {
            settings,
            auditor: auditor.clone(),
            confirmer: Arc::new(Prompts { tx, auto }),
            idempotency: Arc::default(),
        },
        ready: None,
    };
    a.vcx.update(|_, cx| cx.set_global(writes));
    Writes {
        prompts,
        audit,
        auditor,
    }
}

fn send_call(text: &str) -> ChatEvent {
    call(
        "send_message",
        json!({ "workspace": "fake/W1", "conversation": "C2", "text": text }),
    )
}

fn audit_rows(a: &mut Ask, w: &Writes) -> Vec<store::AuditRow> {
    let rt = a.vcx.update(|_, cx| parla::runtime::handle(cx).unwrap());
    rt.block_on(async {
        w.auditor.flush().await;
        w.audit
            .audit_page(AuditQuery {
                limit: 50,
                ..AuditQuery::default()
            })
            .await
            .unwrap()
    })
}

/// Waits for the write's prompt, showing in the trace as waiting.
fn prompt(a: &mut Ask, w: &Writes) -> (WriteRequest, Reply) {
    a.settle(|s| {
        s.turns
            .last()
            .is_some_and(|t| t.trace.iter().any(|r| r.write == Some(AskWrite::Waiting)))
    });
    w.prompts
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("the confirmation opened")
}

#[gpui::test]
fn a_write_opens_the_confirmation_and_runs_once_confirmed(cx: &mut TestAppContext) {
    let mut a = open(cx, ON);
    let w = with_writes(&mut a, true, None);
    a.script
        .push(Step::Say(vec![send_call("Summary: five presets")]));
    a.script
        .push(Step::Say(vec![ChatEvent::Token("Posted.".into())]));
    a.root.update(&mut a.vcx, |r, cx| {
        r.ask("post a summary to #general".into(), cx)
    });
    let (req, reply) = prompt(&mut a, &w);
    match &req.action {
        mcp::confirm::WriteAction::Send { text, .. } => {
            assert_eq!(&**text, "Summary: five presets")
        }
        other => panic!("{other:?}"),
    }
    // Waiting: nothing sent, the trace says so.
    assert!(a.backend.sent().is_empty());
    let s = a.state();
    assert!(s.running);
    assert!(s.turns[0].waiting_for_confirmation());
    assert_eq!(s.turns[0].trace[0].result.as_ref(), "Waiting for you");
    // The model was offered the write tools and told about confirmation.
    let first = &a.script.seen()[0];
    assert!(first.tools.iter().any(|t| t.name == "send_message"));
    reply.send(Confirmation::Approved).unwrap();
    a.settle(|s| !s.running);

    let sent = a.backend.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(&*sent[0].1.text, "Summary: five presets");
    let t = &a.state().turns[0];
    assert_eq!(t.trace[0].write, Some(AskWrite::Confirmed));
    assert_eq!(t.trace[0].result.as_ref(), "Confirmed");
    assert_eq!(t.answer.as_ref(), "Posted.");
    let rows = audit_rows(&mut a, &w);
    assert_eq!(rows.len(), 1, "the write is audited, reads are not");
    assert_eq!(&*rows[0].tool, "send_message");
    assert_eq!(rows[0].decision, Some(WriteDecision::Confirmed));
}

#[gpui::test]
fn a_denied_write_sends_nothing_and_the_model_is_told(cx: &mut TestAppContext) {
    let mut a = open(cx, ON);
    let w = with_writes(&mut a, true, None);
    a.script.push(Step::Say(vec![send_call("no")]));
    a.script
        .push(Step::Say(vec![ChatEvent::Token("Not sent.".into())]));
    a.root
        .update(&mut a.vcx, |r, cx| r.ask("post it".into(), cx));
    let (_, reply) = prompt(&mut a, &w);
    reply.send(Confirmation::Declined).unwrap();
    a.settle(|s| !s.running);
    assert!(a.backend.sent().is_empty());
    let seen = a.script.seen();
    let Some(TurnMessage::Tool { content, .. }) = seen[1].messages.last() else {
        panic!("{:?}", seen[1].messages.last());
    };
    assert!(content.contains("declined"), "{content}");
    let t = &a.state().turns[0];
    assert_eq!(t.trace[0].write, Some(AskWrite::Denied));
    assert_eq!(t.trace[0].result.as_ref(), "Denied");
    let rows = audit_rows(&mut a, &w);
    assert_eq!(rows[0].decision, Some(WriteDecision::Declined));
}

#[gpui::test]
fn writes_are_blocked_while_mcp_writes_are_off(cx: &mut TestAppContext) {
    let mut a = open(cx, ON);
    let w = with_writes(&mut a, false, None);
    a.script.push(Step::Say(vec![send_call("x")]));
    a.ask("post it");
    let offered = &a.script.seen()[0].tools;
    assert!(!offered.iter().any(|t| t.name == "send_message"));
    assert!(w.prompts.try_recv().is_err(), "no confirmation");
    assert!(a.backend.sent().is_empty());
    let t = &a.state().turns[0];
    assert_eq!(t.trace[0].write, Some(AskWrite::NotRun));
    assert!(!t.trace[0].ok);
}

#[gpui::test]
fn the_caps_hold_for_writes(cx: &mut TestAppContext) {
    let mut a = open(cx, ON);
    let _w = with_writes(&mut a, true, Some(Confirmation::Approved));
    for i in 0..8 {
        a.script.push(Step::Say(vec![send_call(&format!("m{i}"))]));
    }
    a.ask("spam the channel");
    let t = &a.state().turns[0];
    // The tool-call cap, then the MCP write burst.
    assert_eq!(t.trace.len(), 6);
    assert!(t.limit_reached);
    assert_eq!(a.backend.sent().len(), mcp::limits::WRITE_BURST as usize);
}

const REMOTE: &str = r#"{ "ai": { "enabled": true, "provider": "openai", "model": "gpt",
    "cloud_consent": ["openai"], "opted_in": ["fake/W1"] } }"#;

fn tool_text(a: &Ask) -> String {
    format!(
        "{:?}",
        a.script
            .seen()
            .iter()
            .map(|r| r.messages.clone())
            .collect::<Vec<_>>()
    )
}

#[gpui::test]
fn ask_never_hands_dm_text_to_a_remote_provider(cx: &mut TestAppContext) {
    let mut a = open(cx, REMOTE);
    a.script.push(Step::Say(vec![
        call("list_channels", json!({ "workspace": "fake/W1" })),
        call(
            "read_channel",
            json!({ "workspace": "fake/W1", "conversation": "D1" }),
        ),
    ]));
    a.script
        .push(Step::Say(vec![ChatEvent::Token("Done.".into())]));
    a.ask("What did Alice say?");
    let all = tool_text(&a);
    assert!(all.contains("design"), "channels are listed: {all}");
    assert!(!all.contains("4321"), "{all}");
}

#[gpui::test]
fn ask_reads_dms_with_a_local_provider(cx: &mut TestAppContext) {
    let mut a = open(cx, ON);
    a.script.push(Step::Say(vec![call(
        "read_channel",
        json!({ "workspace": "fake/W1", "conversation": "D1" }),
    )]));
    a.script
        .push(Step::Say(vec![ChatEvent::Token("Done.".into())]));
    a.ask("What did Alice say?");
    assert!(tool_text(&a).contains("4321"));
}

#[gpui::test]
fn ask_drops_earlier_answers_read_from_dms_once_the_provider_is_remote(cx: &mut TestAppContext) {
    let mut a = open(cx, ON);
    a.script
        .push(Step::Say(vec![ChatEvent::Token("The pin is 4321.".into())]));
    a.ask("pin?");
    std::fs::write(&ConfigPaths::at(a.dir.path()).settings, REMOTE).unwrap();
    a.vcx.update(|_, cx| {
        cx.update_global::<SettingsStore, _>(|s, _| s.reload());
    });
    a.script
        .push(Step::Say(vec![ChatEvent::Token("Ok.".into())]));
    a.ask("again?");
    let last = a.script.seen().last().unwrap().messages.clone();
    assert!(!format!("{last:?}").contains("4321"), "{last:?}");
}

#[gpui::test]
fn ask_is_blocked_until_a_workspace_opts_in(cx: &mut TestAppContext) {
    let mut a = open(cx, r#"{ "ai": { "enabled": true, "model": "llama3.1" } }"#);
    assert_eq!(a.state().blocked, Some(AiProblem::NotOptedIn));
}

/// Asks under `before`, changes the settings to `after` while the model's
/// first turn is in flight, then lets it call a tool.
fn change_mid_question(cx: &mut TestAppContext, before: &str, after: &str) {
    let mut a = open(cx, before);
    let (release, hold) = futures::channel::oneshot::channel();
    a.script.push(Step::Held(
        hold,
        vec![call(
            "read_channel",
            json!({ "workspace": "fake/W1", "conversation": "D1" }),
        )],
    ));
    a.root
        .update(&mut a.vcx, |r, cx| r.ask("What did Alice say?".into(), cx));
    let script = a.script.clone();
    a.settle(|_| !script.seen().is_empty());
    std::fs::write(&ConfigPaths::at(a.dir.path()).settings, after).unwrap();
    a.vcx.update(|_, cx| {
        cx.update_global::<SettingsStore, _>(|s, _| s.reload());
    });
    a.vcx.run_until_parked();
    // The run may be gone, and with it the turn's receiver.
    let _ = release.send(());
    a.settle(|s| !s.running);
    for _ in 0..50 {
        a.vcx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(a.script.seen().len(), 1, "nothing more goes to the model");
    assert_eq!(a.state().turns[0].phase, AskPhase::Stopped);
}

#[gpui::test]
fn turning_ai_off_stops_the_question_in_flight(cx: &mut TestAppContext) {
    change_mid_question(
        cx,
        ON,
        &ON.replace("\"enabled\": true", "\"enabled\": false"),
    );
}

#[gpui::test]
fn opting_out_stops_the_question_in_flight(cx: &mut TestAppContext) {
    change_mid_question(cx, ON, &ON.replace("[\"fake/W1\"]", "[]"));
}

#[gpui::test]
fn the_dm_switch_stops_the_question_in_flight(cx: &mut TestAppContext) {
    let dms = REMOTE.replace(
        "\"enabled\": true",
        "\"enabled\": true, \"never_send_dms\": false",
    );
    change_mid_question(cx, &dms, REMOTE);
}

#[gpui::test]
fn a_remote_provider_stops_the_question_in_flight(cx: &mut TestAppContext) {
    change_mid_question(cx, ON, REMOTE);
}

#[gpui::test]
fn retry_is_blocked_like_a_new_question(cx: &mut TestAppContext) {
    let mut a = open(cx, ON);
    a.ask("pin?");
    for off in [
        ON.replace("\"enabled\": true", "\"enabled\": false"),
        ON.replace("[\"fake/W1\"]", "[]"),
    ] {
        std::fs::write(&ConfigPaths::at(a.dir.path()).settings, off).unwrap();
        a.vcx.update(|_, cx| {
            cx.update_global::<SettingsStore, _>(|s, _| s.reload());
        });
        let before = (a.script.seen().len(), *a.script.clients.lock().unwrap());
        a.root.update(&mut a.vcx, |r, cx| {
            r.view().update(cx, |_, cx| cx.emit(AskEvent::Retry))
        });
        a.vcx.run_until_parked();
        assert!(!a.state().running);
        assert_eq!(
            (a.script.seen().len(), *a.script.clients.lock().unwrap()),
            before
        );
        assert_eq!(a.state().turns[0].phase, AskPhase::Done, "the answer stays");
    }
}
