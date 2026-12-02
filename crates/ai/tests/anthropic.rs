//! The Anthropic Messages API client against a mock server: the key goes in
//! `x-api-key` with the `anthropic-version` header, answers stream as
//! server-sent events, tools round-trip as `tool_use` / `tool_result`
//! blocks, and the rate-limit and quota failures are typed.

use std::time::Duration;

use ai::{
    AiError, Backend, ChatEvent, ChatMessage, ChatRequest, Role, ToolCall, ToolChatRequest,
    ToolSpec, TurnMessage, client,
};
use futures::StreamExt as _;
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};
use zeroize::Zeroizing;

use crate::common::config;

const KEY: &str = "sk-ant-test";

fn base(server: &MockServer) -> String {
    format!("{}/v1", server.uri())
}

fn keyed(server: &MockServer) -> ai::ClientConfig {
    let mut cfg = config(Backend::Anthropic, &base(server));
    cfg.api_key = Some(Zeroizing::new(KEY.into()));
    cfg
}

/// A server-sent-events body from `(event, data)` pairs.
fn sse(events: &[(&str, serde_json::Value)]) -> String {
    events
        .iter()
        .map(|(e, d)| ["event: ", e, "\ndata: ", &d.to_string(), "\n\n"].concat())
        .collect()
}

fn sse_response(body: String) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(body)
}

fn chat(model: &str) -> ChatRequest {
    ChatRequest {
        model: model.into(),
        messages: vec![
            ChatMessage {
                role: Role::System,
                content: "be brief".into(),
            },
            ChatMessage {
                role: Role::User,
                content: "hi".into(),
            },
        ],
    }
}

#[test]
fn the_official_endpoint_is_the_anthropic_api() {
    assert_eq!(
        Backend::Anthropic.default_endpoint(),
        "https://api.anthropic.com/v1"
    );
}

#[tokio::test]
async fn lists_models_with_the_key_header_and_version() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("x-api-key", KEY))
        .and(header("anthropic-version", "2023-06-01"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [
                { "type": "model", "id": "claude-sonnet-4-5", "display_name": "Claude Sonnet 4.5" },
                { "type": "model", "id": "claude-haiku-4-5", "display_name": "Claude Haiku 4.5" }
            ],
            "has_more": false
        })))
        .mount(&server)
        .await;
    let c = client(keyed(&server)).unwrap();
    let ids: Vec<_> = c
        .list_models()
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(ids, ["claude-sonnet-4-5", "claude-haiku-4-5"]);
    let req = &server.received_requests().await.unwrap()[0];
    assert!(
        req.headers.get("authorization").is_none(),
        "the key goes only in x-api-key"
    );
}

#[tokio::test]
async fn without_a_key_nothing_is_sent() {
    let server = MockServer::start().await;
    let c = client(config(Backend::Anthropic, &base(&server))).unwrap();
    assert_eq!(c.list_models().await.unwrap_err(), AiError::Unauthorized);
    assert_eq!(
        c.chat(chat("claude-haiku-4-5")).await.err(),
        Some(AiError::Unauthorized)
    );
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn chat_streams_text_deltas_with_the_system_prompt_apart() {
    let server = MockServer::start().await;
    let body = sse(&[
        (
            "message_start",
            serde_json::json!({"type":"message_start","message":{"id":"m","role":"assistant","content":[]}}),
        ),
        (
            "content_block_start",
            serde_json::json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        ),
        ("ping", serde_json::json!({"type":"ping"})),
        (
            "content_block_delta",
            serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hel"}}),
        ),
        (
            "content_block_delta",
            serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"lo"}}),
        ),
        (
            "content_block_stop",
            serde_json::json!({"type":"content_block_stop","index":0}),
        ),
        (
            "message_delta",
            serde_json::json!({"type":"message_delta","delta":{"stop_reason":"end_turn"}}),
        ),
        ("message_stop", serde_json::json!({"type":"message_stop"})),
    ]);
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("x-api-key", KEY))
        .and(header("anthropic-version", "2023-06-01"))
        .and(body_partial_json(serde_json::json!({
            "model": "claude-haiku-4-5",
            "system": "be brief",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }]
        })))
        .respond_with(sse_response(body))
        .mount(&server)
        .await;
    let c = client(keyed(&server)).unwrap();
    let tokens: Vec<_> = c
        .chat(chat("claude-haiku-4-5"))
        .await
        .unwrap()
        .collect()
        .await;
    let text: String = tokens.into_iter().map(Result::unwrap).collect();
    assert_eq!(text, "Hello");
    let sent: serde_json::Value =
        serde_json::from_slice(&server.received_requests().await.unwrap()[0].body).unwrap();
    assert!(
        sent["max_tokens"].as_u64().is_some_and(|n| n > 0),
        "max_tokens is required"
    );
}

#[tokio::test]
async fn an_error_event_mid_answer_ends_the_stream_with_its_kind() {
    let server = MockServer::start().await;
    let body = sse(&[
        (
            "content_block_delta",
            serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hi"}}),
        ),
        (
            "error",
            serde_json::json!({"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}),
        ),
    ]);
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(sse_response(body))
        .mount(&server)
        .await;
    let c = client(keyed(&server)).unwrap();
    let items: Vec<_> = c
        .chat(chat("claude-haiku-4-5"))
        .await
        .unwrap()
        .collect()
        .await;
    assert_eq!(
        items,
        [
            Ok("Hi".to_owned()),
            Err(AiError::RateLimited { retry_after: None })
        ]
    );
}

#[tokio::test]
async fn rate_limit_carries_the_retry_after() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "7")
                .set_body_json(serde_json::json!({
                    "type": "error",
                    "error": { "type": "rate_limit_error", "message": "slow down" }
                })),
        )
        .mount(&server)
        .await;
    let c = client(keyed(&server)).unwrap();
    assert_eq!(
        c.chat(chat("claude-haiku-4-5")).await.err(),
        Some(AiError::RateLimited {
            retry_after: Some(Duration::from_secs(7))
        })
    );
}

#[tokio::test]
async fn a_spent_credit_balance_is_quota_exceeded() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
            "type": "error",
            "error": {
                "type": "invalid_request_error",
                "message": "Your credit balance is too low to access the Anthropic API."
            }
        })))
        .mount(&server)
        .await;
    let c = client(keyed(&server)).unwrap();
    assert_eq!(
        c.chat(chat("claude-haiku-4-5")).await.err(),
        Some(AiError::QuotaExceeded)
    );
}

#[tokio::test]
async fn a_refused_key_is_unauthorized_and_an_unknown_model_is_not_installed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let c = client(keyed(&server)).unwrap();
    assert_eq!(c.list_models().await.unwrap_err(), AiError::Unauthorized);
    assert_eq!(
        c.chat(chat("claude-nope")).await.err(),
        Some(AiError::ModelNotInstalled {
            model: "claude-nope".into()
        })
    );
}

#[tokio::test]
async fn the_key_never_follows_a_redirect() {
    let target = MockServer::start().await;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(
            ResponseTemplate::new(307)
                .insert_header("location", format!("{}/v1/models", target.uri())),
        )
        .mount(&server)
        .await;
    let c = client(keyed(&server)).unwrap();
    assert_eq!(c.list_models().await.unwrap_err(), AiError::BadResponse);
    assert!(target.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn embeddings_are_not_offered_and_send_nothing() {
    let server = MockServer::start().await;
    let c = client(keyed(&server)).unwrap();
    assert_eq!(
        c.embed("claude-haiku-4-5", vec!["x".into()])
            .await
            .unwrap_err(),
        AiError::BadResponse
    );
    assert!(server.received_requests().await.unwrap().is_empty());
}

fn search_spec() -> ToolSpec {
    ToolSpec {
        name: "search".into(),
        description: "Search messages".into(),
        parameters: serde_json::json!({
            "type": "object",
            "properties": { "query": { "type": "string" } },
            "required": ["query"]
        }),
    }
}

#[tokio::test]
async fn tool_use_streams_in_pieces_and_results_go_back_as_blocks() {
    let server = MockServer::start().await;
    let body = sse(&[
        (
            "content_block_start",
            serde_json::json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        ),
        (
            "content_block_delta",
            serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Looking."}}),
        ),
        (
            "content_block_start",
            serde_json::json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_1","name":"search","input":{}}}),
        ),
        (
            "content_block_delta",
            serde_json::json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"query\": "}}),
        ),
        (
            "content_block_delta",
            serde_json::json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"\"deploy\"}"}}),
        ),
        (
            "content_block_stop",
            serde_json::json!({"type":"content_block_stop","index":1}),
        ),
        ("message_stop", serde_json::json!({"type":"message_stop"})),
    ]);
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(body_partial_json(serde_json::json!({
            "system": "use tools",
            "tools": [{
                "name": "search",
                "description": "Search messages",
                "input_schema": { "type": "object" }
            }],
            "messages": [
                { "role": "user", "content": "what about the deploy?" },
                { "role": "assistant", "content": [
                    { "type": "tool_use", "id": "toolu_0", "name": "search", "input": { "query": "x" } }
                ]},
                { "role": "user", "content": [
                    { "type": "tool_result", "tool_use_id": "toolu_0", "content": "nothing" }
                ]}
            ]
        })))
        .respond_with(sse_response(body))
        .mount(&server)
        .await;
    let c = client(keyed(&server)).unwrap();
    let request = ToolChatRequest {
        model: "claude-haiku-4-5".into(),
        messages: vec![
            TurnMessage::System("use tools".into()),
            TurnMessage::User("what about the deploy?".into()),
            TurnMessage::Assistant {
                content: String::new(),
                calls: vec![ToolCall {
                    id: Some("toolu_0".into()),
                    name: "search".into(),
                    arguments: serde_json::json!({ "query": "x" }),
                }],
            },
            TurnMessage::Tool {
                call_id: Some("toolu_0".into()),
                name: "search".into(),
                content: "nothing".into(),
            },
        ],
        tools: vec![search_spec()],
        no_calls: false,
    };
    let events: Vec<_> = c
        .chat_with_tools(request)
        .await
        .unwrap()
        .map(Result::unwrap)
        .collect()
        .await;
    assert_eq!(
        events,
        [
            ChatEvent::Token("Looking.".into()),
            ChatEvent::ToolCall(ToolCall {
                id: Some("toolu_1".into()),
                name: "search".into(),
                arguments: serde_json::json!({ "query": "deploy" }),
            }),
        ]
    );
}

/// Anthropic rejects `tool_use` / `tool_result` blocks in a request that
/// defines no `tools`, so the turn after the tool-call cap keeps the tools and
/// sets `tool_choice` to none.
#[tokio::test]
async fn the_capped_turn_keeps_the_tools_and_forbids_calls() {
    use ai::agent::{AgentEvent, AgentLimits, AgentRequest, ToolOutput, ToolRunner, run};
    use futures::FutureExt as _;

    struct Tools;
    impl ToolRunner for Tools {
        fn specs(&self) -> Vec<ToolSpec> {
            vec![search_spec()]
        }
        fn call(
            &self,
            _: &str,
            _: serde_json::Value,
            _: usize,
        ) -> futures::future::BoxFuture<'_, ToolOutput> {
            async {
                ToolOutput {
                    ok: true,
                    text: "{}".into(),
                    sources: Vec::new(),
                }
            }
            .boxed()
        }
    }

    let tool_turn = sse(&[
        (
            "content_block_start",
            serde_json::json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_1","name":"search","input":{}}}),
        ),
        (
            "content_block_delta",
            serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"query\":\"x\"}"}}),
        ),
        (
            "content_block_stop",
            serde_json::json!({"type":"content_block_stop","index":0}),
        ),
        ("message_stop", serde_json::json!({"type":"message_stop"})),
    ]);
    let answer = sse(&[
        (
            "content_block_start",
            serde_json::json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        ),
        (
            "content_block_delta",
            serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"From what I found."}}),
        ),
        ("message_stop", serde_json::json!({"type":"message_stop"})),
    ]);
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(move |req: &wiremock::Request| {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            if !body.to_string().contains("tool_use") {
                return sse_response(tool_turn.clone());
            }
            if body.get("tools").is_none() {
                return ResponseTemplate::new(400);
            }
            if body["tool_choice"] != serde_json::json!({"type":"none"}) {
                return ResponseTemplate::new(500);
            }
            sse_response(answer.clone())
        })
        .mount(&server)
        .await;
    let c = client(keyed(&server)).unwrap();
    let mut events = Vec::new();
    run(
        c.as_ref(),
        &Tools,
        AgentRequest {
            model: "claude-haiku-4-5".into(),
            history: Vec::new(),
            question: "broad question".into(),
        },
        &AgentLimits {
            max_tool_calls: 1,
            ..AgentLimits::default()
        },
        &mut |e| events.push(e),
    )
    .await;
    assert!(
        matches!(
            events.last(),
            Some(AgentEvent::Finished { answer, .. }) if answer == "From what I found."
        ),
        "{events:?}"
    );
}
