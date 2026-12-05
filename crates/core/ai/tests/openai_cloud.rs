//! OpenAI's own API: the OpenAI-compatible client at api.openai.com with a
//! required key (no key, nothing sent), chat, tools and embeddings, and the
//! rate-limit and quota failures typed.

use std::time::Duration;

use ai::{AiError, Backend, ChatMessage, ChatRequest, Role, client};
use futures::StreamExt as _;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};
use zeroize::Zeroizing;

use crate::common::config;

const KEY: &str = "sk-openai-test";

fn base(server: &MockServer) -> String {
    format!("{}/v1", server.uri())
}

fn keyed(server: &MockServer) -> ai::ClientConfig {
    let mut cfg = config(Backend::OpenAi, &base(server));
    cfg.api_key = Some(Zeroizing::new(KEY.into()));
    cfg
}

fn chat() -> ChatRequest {
    ChatRequest {
        model: "gpt-4.1-mini".into(),
        messages: vec![ChatMessage {
            role: Role::User,
            content: "hi".into(),
        }],
    }
}

#[test]
fn the_official_endpoint_is_the_openai_api() {
    assert_eq!(
        Backend::OpenAi.default_endpoint(),
        "https://api.openai.com/v1"
    );
    assert!(Backend::OpenAi.is_cloud());
}

#[tokio::test]
async fn without_a_key_nothing_is_sent() {
    let server = MockServer::start().await;
    let c = client(config(Backend::OpenAi, &base(&server))).unwrap();
    assert_eq!(c.list_models().await.unwrap_err(), AiError::Unauthorized);
    assert_eq!(c.chat(chat()).await.err(), Some(AiError::Unauthorized));
    assert_eq!(
        c.embed("text-embedding-3-small", vec!["x".into()])
            .await
            .unwrap_err(),
        AiError::Unauthorized
    );
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn chat_streams_with_the_key_as_a_bearer_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", "Bearer sk-openai-test"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\ndata: [DONE]\n\n",
                ),
        )
        .mount(&server)
        .await;
    let c = client(keyed(&server)).unwrap();
    let text: Vec<_> = c.chat(chat()).await.unwrap().collect().await;
    assert_eq!(text, [Ok("Hi".to_owned())]);
}

#[tokio::test]
async fn embeddings_come_back_in_input_order() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .and(header("authorization", "Bearer sk-openai-test"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [
                { "index": 1, "embedding": [0.5] },
                { "index": 0, "embedding": [0.25] }
            ]
        })))
        .mount(&server)
        .await;
    let c = client(keyed(&server)).unwrap();
    let v = c
        .embed("text-embedding-3-small", vec!["a".into(), "b".into()])
        .await
        .unwrap();
    assert_eq!(v, [vec![0.25], vec![0.5]]);
}

#[tokio::test]
async fn insufficient_quota_and_rate_limits_are_typed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(429).set_body_json(serde_json::json!({
            "error": { "type": "insufficient_quota", "code": "insufficient_quota" }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "2")
                .set_body_json(serde_json::json!({
                    "error": { "type": "requests", "code": "rate_limit_exceeded" }
                })),
        )
        .mount(&server)
        .await;
    let c = client(keyed(&server)).unwrap();
    assert_eq!(c.list_models().await.unwrap_err(), AiError::QuotaExceeded);
    assert_eq!(
        c.chat(chat()).await.err(),
        Some(AiError::RateLimited {
            retry_after: Some(Duration::from_secs(2))
        })
    );
}
