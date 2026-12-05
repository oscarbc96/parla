//! The Gemini API against a mock: the key goes only in `x-goog-api-key`
//! (never in the URL), models list without their `models/` prefix, answers
//! stream from `streamGenerateContent?alt=sse`, function calls round-trip,
//! embeddings batch, and failures are typed.

use std::time::Duration;

use ai::{
    AiError, Backend, ChatEvent, ChatMessage, ChatRequest, Role, ToolCall, ToolChatRequest,
    ToolSpec, TurnMessage, client,
};
use futures::StreamExt as _;
use wiremock::matchers::{body_partial_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};
use zeroize::Zeroizing;

use crate::common::config;

const KEY: &str = "AIza-test-key";

fn base(server: &MockServer) -> String {
    format!("{}/v1beta", server.uri())
}

fn keyed(server: &MockServer) -> ai::ClientConfig {
    let mut cfg = config(Backend::Google, &base(server));
    cfg.api_key = Some(Zeroizing::new(KEY.into()));
    cfg
}

fn sse(chunks: &[serde_json::Value]) -> ResponseTemplate {
    let body: String = chunks
        .iter()
        .map(|c| ["data: ", &c.to_string(), "\r\n\r\n"].concat())
        .collect();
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

/// No request carried the key anywhere but its header.
async fn key_only_in_header(server: &MockServer) {
    for r in server.received_requests().await.unwrap() {
        assert!(!r.url.as_str().contains(KEY), "key in URL: {}", r.url);
        assert!(r.url.query_pairs().all(|(k, _)| k != "key"));
        assert_eq!(
            r.headers.get("x-goog-api-key").map(|v| v.to_str().unwrap()),
            Some(KEY)
        );
        assert!(r.headers.get("authorization").is_none());
    }
}

#[test]
fn the_official_endpoint_is_the_gemini_api() {
    assert_eq!(
        Backend::Google.default_endpoint(),
        "https://generativelanguage.googleapis.com/v1beta"
    );
    assert!(Backend::Google.is_cloud());
}

#[tokio::test]
async fn lists_models_without_the_prefix() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1beta/models"))
        .and(header("x-goog-api-key", KEY))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "models": [
                { "name": "models/gemini-2.5-flash", "supportedGenerationMethods": ["generateContent"] },
                { "name": "models/text-embedding-004", "supportedGenerationMethods": ["embedContent"] }
            ]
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
    assert_eq!(ids, ["gemini-2.5-flash", "text-embedding-004"]);
    key_only_in_header(&server).await;
}

#[tokio::test]
async fn without_a_key_nothing_is_sent() {
    let server = MockServer::start().await;
    let c = client(config(Backend::Google, &base(&server))).unwrap();
    assert_eq!(c.list_models().await.unwrap_err(), AiError::Unauthorized);
    assert_eq!(
        c.chat(chat("gemini-2.5-flash")).await.err(),
        Some(AiError::Unauthorized)
    );
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn chat_streams_text_with_the_system_instruction_apart() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1beta/models/gemini-2.5-flash:streamGenerateContent"))
        .and(query_param("alt", "sse"))
        .and(body_partial_json(serde_json::json!({
            "systemInstruction": { "parts": [{ "text": "be brief" }] },
            "contents": [{ "role": "user", "parts": [{ "text": "hi" }] }]
        })))
        .respond_with(sse(&[
            serde_json::json!({"candidates":[{"content":{"role":"model","parts":[{"text":"Hel"}]}}]}),
            serde_json::json!({"candidates":[{"content":{"role":"model","parts":[{"text":"lo"}]},"finishReason":"STOP"}]}),
        ]))
        .mount(&server)
        .await;
    let c = client(keyed(&server)).unwrap();
    let text: String = c
        .chat(chat("gemini-2.5-flash"))
        .await
        .unwrap()
        .map(Result::unwrap)
        .collect()
        .await;
    assert_eq!(text, "Hello");
    key_only_in_header(&server).await;
}

#[tokio::test]
async fn a_model_name_cannot_reach_another_path() {
    let server = MockServer::start().await;
    let c = client(keyed(&server)).unwrap();
    assert_eq!(
        c.chat(chat("../../files?x=1")).await.err(),
        Some(AiError::ModelNotInstalled {
            model: "../../files?x=1".into()
        })
    );
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn function_calls_round_trip() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1beta/models/gemini-2.5-flash:streamGenerateContent"))
        .and(body_partial_json(serde_json::json!({
            "tools": [{ "functionDeclarations": [{ "name": "search", "description": "Search messages" }] }],
            "contents": [
                { "role": "user", "parts": [{ "text": "deploy?" }] },
                { "role": "model", "parts": [
                    { "functionCall": { "name": "search", "args": { "query": "x" } }, "thoughtSignature": "sig-0" }
                ]},
                { "role": "user", "parts": [
                    { "functionResponse": { "name": "search", "response": { "content": "nothing" } } }
                ]}
            ]
        })))
        .respond_with(sse(&[serde_json::json!({"candidates":[{"content":{"role":"model","parts":[
            {"text":"Looking."},
            {"functionCall":{"name":"search","args":{"query":"deploy"}},"thoughtSignature":"sig-1"}
        ]}}]})]))
        .mount(&server)
        .await;
    let c = client(keyed(&server)).unwrap();
    let request = ToolChatRequest {
        model: "gemini-2.5-flash".into(),
        messages: vec![
            TurnMessage::User("deploy?".into()),
            TurnMessage::Assistant {
                content: String::new(),
                calls: vec![ToolCall {
                    id: Some("sig-0".into()),
                    name: "search".into(),
                    arguments: serde_json::json!({ "query": "x" }),
                }],
            },
            TurnMessage::Tool {
                call_id: Some("sig-0".into()),
                name: "search".into(),
                content: "nothing".into(),
            },
        ],
        tools: vec![ToolSpec {
            name: "search".into(),
            description: "Search messages".into(),
            parameters: serde_json::json!({ "type": "object" }),
        }],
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
                id: Some("sig-1".into()),
                name: "search".into(),
                arguments: serde_json::json!({ "query": "deploy" }),
            }),
        ]
    );
}

#[tokio::test]
async fn embeddings_batch_in_input_order() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1beta/models/text-embedding-004:batchEmbedContents"))
        .and(body_partial_json(serde_json::json!({
            "requests": [
                { "model": "models/text-embedding-004", "content": { "parts": [{ "text": "a" }] } },
                { "model": "models/text-embedding-004", "content": { "parts": [{ "text": "b" }] } }
            ]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "embeddings": [{ "values": [0.25] }, { "values": [0.5] }]
        })))
        .mount(&server)
        .await;
    let c = client(keyed(&server)).unwrap();
    let v = c
        .embed("text-embedding-004", vec!["a".into(), "b".into()])
        .await
        .unwrap();
    assert_eq!(v, [vec![0.25], vec![0.5]]);
    key_only_in_header(&server).await;
}

#[tokio::test]
async fn an_invalid_key_is_unauthorized_and_exhausted_is_rate_limited() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1beta/models"))
        .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
            "error": { "code": 400, "status": "INVALID_ARGUMENT",
                "details": [{ "reason": "API_KEY_INVALID" }] }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "30")
                .set_body_json(serde_json::json!({
                    "error": { "code": 429, "status": "RESOURCE_EXHAUSTED" }
                })),
        )
        .mount(&server)
        .await;
    let c = client(keyed(&server)).unwrap();
    assert_eq!(c.list_models().await.unwrap_err(), AiError::Unauthorized);
    assert_eq!(
        c.chat(chat("gemini-2.5-flash")).await.err(),
        Some(AiError::RateLimited {
            retry_after: Some(Duration::from_secs(30))
        })
    );
}

#[tokio::test]
async fn the_key_never_follows_a_redirect() {
    let target = MockServer::start().await;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{}/v1beta/models", target.uri())),
        )
        .mount(&server)
        .await;
    let c = client(keyed(&server)).unwrap();
    assert_eq!(c.list_models().await.unwrap_err(), AiError::BadResponse);
    assert!(target.received_requests().await.unwrap().is_empty());
}
