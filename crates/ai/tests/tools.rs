//! Native tool calling on both wire formats: the request carries the tool
//! definitions, earlier tool calls and their results; the answer's tool
//! calls come back as events.

use ai::{AiError, Backend, ChatEvent, ToolCall, ToolChatRequest, ToolSpec, TurnMessage, client};
use futures::StreamExt as _;
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common::config;

fn search_spec() -> ToolSpec {
    ToolSpec {
        name: "search_messages".into(),
        description: "Search messages by words.".into(),
        parameters: json!({
            "type": "object",
            "properties": { "query": { "type": "string" } },
            "required": ["query"]
        }),
    }
}

fn request(messages: Vec<TurnMessage>) -> ToolChatRequest {
    ToolChatRequest {
        model: "m".into(),
        messages,
        tools: vec![search_spec()],
        no_calls: false,
    }
}

async fn events(c: &dyn ai::AiClient, r: ToolChatRequest) -> Vec<ChatEvent> {
    c.chat_with_tools(r)
        .await
        .unwrap()
        .map(Result::unwrap)
        .collect()
        .await
}

#[tokio::test]
async fn ollama_sends_tools_and_returns_the_tool_call() {
    let server = MockServer::start().await;
    let body = concat!(
        "{\"message\":{\"role\":\"assistant\",\"content\":\"\",\"tool_calls\":[{\"function\":{\"name\":\"search_messages\",\"arguments\":{\"query\":\"theme\"}}}]},\"done\":false}\n",
        "{\"message\":{\"role\":\"assistant\",\"content\":\"\"},\"done\":true}\n",
    );
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .and(body_partial_json(json!({
            "model": "m",
            "stream": true,
            "tools": [{
                "type": "function",
                "function": { "name": "search_messages", "description": "Search messages by words." }
            }]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&server)
        .await;
    let c = client(config(Backend::Ollama, &server.uri())).unwrap();
    let got = events(
        c.as_ref(),
        request(vec![TurnMessage::User("what about the theme?".into())]),
    )
    .await;
    assert_eq!(
        got,
        [ChatEvent::ToolCall(ToolCall {
            id: None,
            name: "search_messages".into(),
            arguments: json!({ "query": "theme" }),
        })]
    );
}

#[tokio::test]
async fn ollama_sends_earlier_calls_and_results_back() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .and(body_partial_json(json!({
            "messages": [
                { "role": "user", "content": "q" },
                {
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [{ "function": { "name": "search_messages", "arguments": { "query": "x" } } }]
                },
                { "role": "tool", "content": "{\"items\":[]}", "tool_name": "search_messages" }
            ]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_string(concat!(
            "{\"message\":{\"content\":\"Nothing \"},\"done\":false}\n",
            "{\"message\":{\"content\":\"found.\"},\"done\":false}\n",
            "{\"done\":true}\n",
        )))
        .mount(&server)
        .await;
    let c = client(config(Backend::Ollama, &server.uri())).unwrap();
    let got = events(
        c.as_ref(),
        request(vec![
            TurnMessage::User("q".into()),
            TurnMessage::Assistant {
                content: String::new(),
                calls: vec![ToolCall {
                    id: None,
                    name: "search_messages".into(),
                    arguments: json!({ "query": "x" }),
                }],
            },
            TurnMessage::Tool {
                call_id: None,
                name: "search_messages".into(),
                content: "{\"items\":[]}".into(),
            },
        ]),
    )
    .await;
    assert_eq!(
        got,
        [
            ChatEvent::Token("Nothing ".into()),
            ChatEvent::Token("found.".into())
        ]
    );
}

#[tokio::test]
async fn ollama_without_tool_support_is_a_bad_response() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": "registry.ollama.ai/library/gemma:2b does not support tools"
        })))
        .mount(&server)
        .await;
    let c = client(config(Backend::Ollama, &server.uri())).unwrap();
    let err = c
        .chat_with_tools(request(vec![TurnMessage::User("q".into())]))
        .await
        .err()
        .unwrap();
    assert_eq!(err, AiError::BadResponse);
}

#[tokio::test]
async fn openai_assembles_streamed_tool_call_pieces() {
    let server = MockServer::start().await;
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"search_messages\",\"arguments\":\"\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"query\\\":\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"theme\\\"}\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n",
    );
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(json!({
            "model": "m",
            "stream": true,
            "tools": [{ "type": "function", "function": { "name": "search_messages" } }]
        })))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body),
        )
        .mount(&server)
        .await;
    let c = client(config(
        Backend::OpenAiCompatible,
        &format!("{}/v1", server.uri()),
    ))
    .unwrap();
    let got = events(c.as_ref(), request(vec![TurnMessage::User("q".into())])).await;
    assert_eq!(
        got,
        [ChatEvent::ToolCall(ToolCall {
            id: Some("call_1".into()),
            name: "search_messages".into(),
            arguments: json!({ "query": "theme" }),
        })]
    );
}

#[tokio::test]
async fn openai_sends_tool_results_with_their_call_id() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(json!({
            "messages": [
                { "role": "system", "content": "s" },
                { "role": "user", "content": "q" },
                {
                    "role": "assistant",
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": { "name": "search_messages", "arguments": "{\"query\":\"x\"}" }
                    }]
                },
                { "role": "tool", "tool_call_id": "call_1", "content": "[]" }
            ]
        })))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(concat!(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"None.\"}}]}\n\n",
                    "data: [DONE]\n\n",
                )),
        )
        .mount(&server)
        .await;
    let c = client(config(
        Backend::OpenAiCompatible,
        &format!("{}/v1", server.uri()),
    ))
    .unwrap();
    let got = events(
        c.as_ref(),
        request(vec![
            TurnMessage::System("s".into()),
            TurnMessage::User("q".into()),
            TurnMessage::Assistant {
                content: String::new(),
                calls: vec![ToolCall {
                    id: Some("call_1".into()),
                    name: "search_messages".into(),
                    arguments: json!({ "query": "x" }),
                }],
            },
            TurnMessage::Tool {
                call_id: Some("call_1".into()),
                name: "search_messages".into(),
                content: "[]".into(),
            },
        ]),
    )
    .await;
    assert_eq!(got, [ChatEvent::Token("None.".into())]);
}

#[tokio::test]
async fn openai_tool_call_with_broken_arguments_is_a_bad_response() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(concat!(
                    "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c\",\"function\":{\"name\":\"search_messages\",\"arguments\":\"{oops\"}}]}}]}\n\n",
                    "data: [DONE]\n\n",
                )),
        )
        .mount(&server)
        .await;
    let c = client(config(
        Backend::OpenAiCompatible,
        &format!("{}/v1", server.uri()),
    ))
    .unwrap();
    let items: Vec<_> = c
        .chat_with_tools(request(vec![TurnMessage::User("q".into())]))
        .await
        .unwrap()
        .collect()
        .await;
    assert_eq!(items, [Err(AiError::BadResponse)]);
}

#[tokio::test]
async fn openai_forbids_calls_on_the_capped_turn_but_keeps_the_tools() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(body_partial_json(json!({ "tool_choice": "none" })))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n",
                ),
        )
        .mount(&server)
        .await;
    let c = client(config(Backend::OpenAiCompatible, &server.uri())).unwrap();
    let mut r = request(vec![TurnMessage::User("q".into())]);
    r.no_calls = true;
    let got = events(c.as_ref(), r).await;
    assert_eq!(got, [ChatEvent::Token("ok".into())]);
    let seen = server.received_requests().await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&seen[0].body).unwrap();
    assert!(body["tools"].is_array());
}
