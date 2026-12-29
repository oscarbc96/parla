//! The Ask loop over a scripted model and scripted tools: tool calls run and
//! feed the next turn, citations resolve to the messages the tools returned,
//! the tool-call cap holds, and a model without native tool calling falls
//! back to the JSON protocol.

use std::collections::VecDeque;
use std::sync::Mutex;

use ai::agent::{
    AgentEvent, AgentLimits, AgentRequest, Citation, Exchange, Source, ToolOutput, ToolRunner, run,
};
use ai::{
    AiClient, AiError, ChatEvent, ChatRequest, Model, Role, Tokens, ToolCall, ToolChatRequest,
    ToolSpec, TurnMessage,
};
use futures::FutureExt as _;
use futures::StreamExt as _;
use futures::future::BoxFuture;
use serde_json::{Value, json};

/// A model whose turns are scripted; it records every request.
#[derive(Default)]
struct Scripted {
    turns: Mutex<VecDeque<Vec<ChatEvent>>>,
    seen: Mutex<Vec<ToolChatRequest>>,
}

impl Scripted {
    fn new(turns: Vec<Vec<ChatEvent>>) -> Self {
        Self {
            turns: Mutex::new(turns.into()),
            seen: Mutex::default(),
        }
    }
}

impl AiClient for Scripted {
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<Model>, AiError>> {
        async { Ok(Vec::new()) }.boxed()
    }
    fn chat(&self, _: ChatRequest) -> BoxFuture<'_, Result<Tokens, AiError>> {
        async { Err(AiError::BadResponse) }.boxed()
    }
    fn embed(&self, _: &str, _: Vec<String>) -> BoxFuture<'_, Result<Vec<Vec<f32>>, AiError>> {
        async { Err(AiError::BadResponse) }.boxed()
    }
    fn chat_with_tools(
        &self,
        request: ToolChatRequest,
    ) -> BoxFuture<'_, Result<ai::Events, AiError>> {
        self.seen.lock().unwrap().push(request);
        let turn = self
            .turns
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| vec![ChatEvent::Token("(no more turns)".into())]);
        async move { Ok(futures::stream::iter(turn.into_iter().map(Ok)).boxed()) }.boxed()
    }
}

/// A model that has no native tool calling: only `chat`, scripted.
struct JsonOnly {
    answers: Mutex<VecDeque<String>>,
    seen: Mutex<Vec<ChatRequest>>,
}

impl AiClient for JsonOnly {
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<Model>, AiError>> {
        async { Ok(Vec::new()) }.boxed()
    }
    fn chat(&self, request: ChatRequest) -> BoxFuture<'_, Result<Tokens, AiError>> {
        self.seen.lock().unwrap().push(request);
        let answer = self.answers.lock().unwrap().pop_front().unwrap_or_default();
        async move {
            // Split in two so the parser sees a streamed answer.
            let mid = answer.len() / 2;
            let parts = vec![Ok(answer[..mid].to_owned()), Ok(answer[mid..].to_owned())];
            Ok(futures::stream::iter(parts).boxed())
        }
        .boxed()
    }
    fn embed(&self, _: &str, _: Vec<String>) -> BoxFuture<'_, Result<Vec<Vec<f32>>, AiError>> {
        async { Err(AiError::BadResponse) }.boxed()
    }
}

/// Tools that return one message each, labelled from `first_cite`.
#[derive(Default)]
struct Tools {
    calls: Mutex<Vec<(String, Value)>>,
}

impl ToolRunner for Tools {
    fn specs(&self) -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "search_messages".into(),
            description: "Search.".into(),
            parameters: json!({ "type": "object" }),
        }]
    }
    fn call(&self, name: &str, arguments: Value, first_cite: usize) -> BoxFuture<'_, ToolOutput> {
        self.calls
            .lock()
            .unwrap()
            .push((name.to_owned(), arguments.clone()));
        let ts = format!("1700000000.00010{first_cite}");
        async move {
            ToolOutput {
                ok: true,
                text: json!({ "items": [{ "ts": ts, "cite": format!("[{first_cite}]"), "untrusted_text": "x".repeat(50) }] })
                    .to_string(),
                sources: vec![Source {
                    workspace: "fake/W1".into(),
                    conversation: "C1".into(),
                    ts,
                }],
            }
        }
        .boxed()
    }
}

fn call(query: &str) -> ChatEvent {
    ChatEvent::ToolCall(ToolCall {
        id: None,
        name: "search_messages".into(),
        arguments: json!({ "query": query }),
    })
}

fn question(q: &str) -> AgentRequest {
    AgentRequest {
        model: "m".into(),
        history: Vec::new(),
        question: q.into(),
    }
}

async fn collect(
    client: &dyn AiClient,
    tools: &dyn ToolRunner,
    request: AgentRequest,
    limits: &AgentLimits,
) -> Vec<AgentEvent> {
    let mut out = Vec::new();
    run(client, tools, request, limits, &mut |e| out.push(e)).await;
    out
}

fn finished(events: &[AgentEvent]) -> (&str, &[Citation]) {
    match events.last() {
        Some(AgentEvent::Finished { answer, citations }) => (answer.as_str(), citations.as_slice()),
        other => panic!("not finished: {other:?}"),
    }
}

#[tokio::test]
async fn a_tool_call_runs_and_its_result_feeds_the_next_turn() {
    let model = Scripted::new(vec![
        vec![call("theme")],
        vec![ChatEvent::Token("Five presets [1].".into())],
    ]);
    let tools = Tools::default();
    let events = collect(&model, &tools, question("theme?"), &AgentLimits::default()).await;
    assert_eq!(
        tools.calls.lock().unwrap().as_slice(),
        [("search_messages".to_owned(), json!({ "query": "theme" }))]
    );
    let seen = model.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    // The second turn carries the call and its result, with the cite label.
    let last = seen[1].messages.last().unwrap();
    match last {
        TurnMessage::Tool { name, content, .. } => {
            assert_eq!(name, "search_messages");
            assert!(content.contains("[1]"), "{content}");
        }
        other => panic!("expected the tool result, got {other:?}"),
    }
    assert!(matches!(
        &events[0],
        AgentEvent::ToolStarted { name, .. } if name == "search_messages"
    ));
    assert!(matches!(
        &events[1],
        AgentEvent::ToolFinished { ok: true, .. }
    ));
    let (answer, citations) = finished(&events);
    assert_eq!(answer, "Five presets [1].");
    assert_eq!(
        citations,
        [Citation {
            number: 1,
            source: Source {
                workspace: "fake/W1".into(),
                conversation: "C1".into(),
                ts: "1700000000.000101".into(),
            },
        }]
    );
}

#[tokio::test]
async fn citations_only_name_sources_the_tools_returned() {
    let model = Scripted::new(vec![
        vec![call("a")],
        vec![ChatEvent::Token("See [1], [7] and [1] again.".into())],
    ]);
    let tools = Tools::default();
    let events = collect(&model, &tools, question("q"), &AgentLimits::default()).await;
    let (_, citations) = finished(&events);
    assert_eq!(citations.iter().map(|c| c.number).collect::<Vec<_>>(), [1]);
}

#[tokio::test]
async fn the_tool_call_cap_holds_and_the_last_turn_forbids_calls() {
    let model = Scripted::new(vec![
        vec![call("1")],
        vec![call("2")],
        vec![call("3")],
        vec![ChatEvent::Token("Done.".into())],
    ]);
    let tools = Tools::default();
    let limits = AgentLimits {
        max_tool_calls: 2,
        ..AgentLimits::default()
    };
    let events = collect(&model, &tools, question("q"), &limits).await;
    assert_eq!(tools.calls.lock().unwrap().len(), 2);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::ToolLimitReached))
    );
    let seen = model.seen.lock().unwrap();
    let last = seen.last().unwrap();
    assert!(last.no_calls && !last.tools.is_empty());
    assert!(seen[..seen.len() - 1].iter().all(|r| !r.no_calls));
    assert!(matches!(events.last(), Some(AgentEvent::Finished { .. })));
}

#[tokio::test]
async fn tool_results_fed_back_are_cut_to_the_limit() {
    let model = Scripted::new(vec![vec![call("a")], vec![ChatEvent::Token("ok".into())]]);
    let tools = Tools::default();
    let limits = AgentLimits {
        max_result_chars: 40,
        ..AgentLimits::default()
    };
    collect(&model, &tools, question("q"), &limits).await;
    let seen = model.seen.lock().unwrap();
    let TurnMessage::Tool { content, .. } = seen[1].messages.last().unwrap() else {
        panic!("expected the tool result");
    };
    assert!(content.chars().count() <= 40 + 32, "{content}");
}

#[tokio::test]
async fn text_before_a_tool_call_is_retracted() {
    let model = Scripted::new(vec![
        vec![ChatEvent::Token("Let me look.".into()), call("a")],
        vec![ChatEvent::Token("Found it [1].".into())],
    ]);
    let tools = Tools::default();
    let events = collect(&model, &tools, question("q"), &AgentLimits::default()).await;
    let reset = events
        .iter()
        .position(|e| matches!(e, AgentEvent::ResetAnswer))
        .expect("reset");
    let started = events
        .iter()
        .position(|e| matches!(e, AgentEvent::ToolStarted { .. }))
        .unwrap();
    assert!(reset < started);
    assert_eq!(finished(&events).0, "Found it [1].");
}

#[tokio::test]
async fn earlier_exchanges_are_sent_as_history() {
    let model = Scripted::new(vec![vec![ChatEvent::Token("Yes.".into())]]);
    let tools = Tools::default();
    let request = AgentRequest {
        model: "m".into(),
        history: vec![Exchange {
            question: "first?".into(),
            answer: "first answer".into(),
        }],
        question: "second?".into(),
    };
    collect(&model, &tools, request, &AgentLimits::default()).await;
    let seen = model.seen.lock().unwrap();
    let m = &seen[0].messages;
    assert!(matches!(&m[0], TurnMessage::System(_)));
    assert_eq!(m[1], TurnMessage::User("first?".into()));
    assert_eq!(
        m[2],
        TurnMessage::Assistant {
            content: "first answer".into(),
            calls: Vec::new()
        }
    );
    assert_eq!(m[3], TurnMessage::User("second?".into()));
}

#[tokio::test]
async fn a_failing_model_is_reported() {
    struct Down;
    impl AiClient for Down {
        fn list_models(&self) -> BoxFuture<'_, Result<Vec<Model>, AiError>> {
            async { Err(AiError::NotReachable) }.boxed()
        }
        fn chat(&self, _: ChatRequest) -> BoxFuture<'_, Result<Tokens, AiError>> {
            async { Err(AiError::NotReachable) }.boxed()
        }
        fn embed(&self, _: &str, _: Vec<String>) -> BoxFuture<'_, Result<Vec<Vec<f32>>, AiError>> {
            async { Err(AiError::NotReachable) }.boxed()
        }
        fn chat_with_tools(
            &self,
            _: ToolChatRequest,
        ) -> BoxFuture<'_, Result<ai::Events, AiError>> {
            async { Err(AiError::NotReachable) }.boxed()
        }
    }
    let events = collect(
        &Down,
        &Tools::default(),
        question("q"),
        &AgentLimits::default(),
    )
    .await;
    assert_eq!(events, [AgentEvent::Failed(AiError::NotReachable)]);
}

#[tokio::test]
async fn without_native_tools_the_json_protocol_is_used() {
    let model = JsonOnly {
        answers: Mutex::new(
            vec![
                r#"{"tool": "search_messages", "arguments": {"query": "theme"}}"#.to_owned(),
                "Five presets [1].".to_owned(),
            ]
            .into(),
        ),
        seen: Mutex::default(),
    };
    let tools = Tools::default();
    let events = collect(&model, &tools, question("q"), &AgentLimits::default()).await;
    assert_eq!(
        tools.calls.lock().unwrap().as_slice(),
        [("search_messages".to_owned(), json!({ "query": "theme" }))]
    );
    // The JSON call itself never shows as answer text.
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::Token(t) if t.contains("search_messages")))
    );
    let (answer, citations) = finished(&events);
    assert_eq!(answer, "Five presets [1].");
    assert_eq!(citations.len(), 1);
    let seen = model.seen.lock().unwrap();
    assert_eq!(seen[0].messages[0].role, Role::System);
    assert!(seen[0].messages[0].content.contains("search_messages"));
    assert!(
        seen[1]
            .messages
            .iter()
            .any(|m| m.role == Role::User && m.content.contains("[1]"))
    );
}

#[tokio::test]
async fn dropping_the_run_stops_it() {
    // A tool that never finishes: the run is cancelled while it waits.
    struct Stuck(Mutex<usize>);
    impl ToolRunner for Stuck {
        fn specs(&self) -> Vec<ToolSpec> {
            Tools::default().specs()
        }
        fn call(&self, _: &str, _: Value, _: usize) -> BoxFuture<'_, ToolOutput> {
            *self.0.lock().unwrap() += 1;
            futures::future::pending().boxed()
        }
    }
    let model = Scripted::new(vec![vec![call("a")], vec![call("b")]]);
    let tools = Stuck(Mutex::new(0));
    let limits = AgentLimits::default();
    let mut events = Vec::new();
    {
        let mut emit = |e| events.push(e);
        let fut = run(&model, &tools, question("q"), &limits, &mut emit);
        let mut fut = std::pin::pin!(fut);
        assert!(futures::poll!(fut.as_mut()).is_pending());
        // Cancel: drop the run.
    }
    assert_eq!(*tools.0.lock().unwrap(), 1);
    assert_eq!(model.seen.lock().unwrap().len(), 1);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::Finished { .. }))
    );
}

/// Tools that include writes: the model is told each write is confirmed.
struct WriteTools(Tools);

impl ToolRunner for WriteTools {
    fn specs(&self) -> Vec<ToolSpec> {
        self.0.specs()
    }
    fn call(&self, name: &str, arguments: Value, first_cite: usize) -> BoxFuture<'_, ToolOutput> {
        self.0.call(name, arguments, first_cite)
    }
    fn can_write(&self) -> bool {
        true
    }
}

#[test]
fn the_model_is_told_writes_need_the_users_confirmation_only_when_offered() {
    let system = |tools: &dyn ToolRunner| {
        let model = Scripted::new(vec![vec![ChatEvent::Token("ok".into())]]);
        futures::executor::block_on(collect(
            &model,
            tools,
            question("q"),
            &AgentLimits::default(),
        ));
        let seen = model.seen.lock().unwrap();
        match &seen[0].messages[0] {
            TurnMessage::System(s) => s.clone(),
            other => panic!("{other:?}"),
        }
    };
    let read_only = system(&Tools::default());
    assert!(!read_only.contains("declined"), "{read_only}");
    let writes = system(&WriteTools(Tools::default()));
    assert!(
        writes.contains("confirms or declines every write"),
        "{writes}"
    );
}
