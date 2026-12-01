//! The Ask window over a scripted model and real read tools on
//! `FakeProvider` data: a tool call runs the MCP read handler and its result
//! feeds the next turn, the answer cites the message it used, the tool-call
//! cap and Stop work, write tools never run, AI off and server failures show
//! the error card, and the history stays in memory, bounded.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use ai::{
    AiClient, AiError, ChatEvent, ChatRequest, Events, Model, Tokens, ToolCall, ToolChatRequest,
    TurnMessage,
};
use components::ai_problem::AiProblem;
use components::ask::{AskPhase, AskState};
use domain::test_support::{FakeProvider, cid, conv, member, mid, uid};
use domain::{Message, MessageId};
use futures::FutureExt as _;
use futures::StreamExt as _;
use futures::future::BoxFuture;
use gpui::{Entity, TestAppContext, VisualTestContext};
use i18n::LocalePref;
use mcp::test_support::FakeBackend;
use parla::ai_backend::AiClients;
use parla::ask::{AskBackend, AskHistory, AskRoot, MAX_CONVERSATIONS};
use parla::secret_store::{AppSecrets, MemoryKeychain};
use serde_json::{Value, json};
use settings::{ConfigPaths, SettingsStore};

enum Step {
    Say(Vec<ChatEvent>),
    /// A turn that never ends.
    Hang,
    Fail(AiError),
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

const ON: &str = r#"{ "ai": { "enabled": true, "model": "llama3.1" } }"#;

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
    assert!(a.script.seen().last().unwrap().tools.is_empty());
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
fn write_tools_are_never_offered_and_never_run(cx: &mut TestAppContext) {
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
fn no_model_shows_the_card(cx: &mut TestAppContext) {
    let mut a = open(cx, r#"{ "ai": { "enabled": true } }"#);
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
