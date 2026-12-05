use ai::{AiError, Backend, ChatMessage, ChatRequest, Role, client};
use futures::StreamExt as _;
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};
use zeroize::Zeroizing;

use crate::common::{closed_endpoint, config};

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

fn base(server: &MockServer) -> String {
    format!("{}/v1", server.uri())
}

#[tokio::test]
async fn lists_models() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "object": "list",
            "data": [{ "id": "qwen2.5-7b-instruct", "object": "model" }, { "id": "text-embedding-nomic" }]
        })))
        .mount(&server)
        .await;
    let c = client(config(Backend::OpenAiCompatible, &base(&server))).unwrap();
    let ids: Vec<_> = c
        .list_models()
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(ids, ["qwen2.5-7b-instruct", "text-embedding-nomic"]);
}

#[tokio::test]
async fn sends_the_key_as_a_bearer_token_only_when_set() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", "Bearer sk-local"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": []})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    let mut cfg = config(Backend::OpenAiCompatible, &base(&server));
    assert_eq!(
        client(cfg.clone())
            .unwrap()
            .list_models()
            .await
            .unwrap_err(),
        AiError::Unauthorized
    );
    cfg.api_key = Some(Zeroizing::new("sk-local".into()));
    assert!(client(cfg).unwrap().list_models().await.unwrap().is_empty());
    let without_key = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r: &Request| !r.headers.contains_key("authorization"))
        .count();
    assert_eq!(without_key, 1);
}

#[tokio::test]
async fn forbidden_is_unauthorized() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&server)
        .await;
    let c = client(config(Backend::OpenAiCompatible, &base(&server))).unwrap();
    assert_eq!(c.list_models().await.unwrap_err(), AiError::Unauthorized);
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "TODO(windows): a refused loopback connect is retried past the client timeout"
)]
async fn nothing_listening_is_not_reachable() {
    let c = client(config(
        Backend::OpenAiCompatible,
        &format!("{}/v1", closed_endpoint()),
    ))
    .unwrap();
    assert_eq!(c.list_models().await.unwrap_err(), AiError::NotReachable);
}

#[tokio::test]
async fn chat_streams_server_sent_events() {
    let server = MockServer::start().await;
    let body = concat!(
        ": keep-alive\n\n",
        "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\r\n\r\n",
        "data: [DONE]\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"after done\"}}]}\n\n",
    );
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(serde_json::json!({
            "model": "qwen",
            "stream": true,
            "messages": [
                {"role": "system", "content": "be brief"},
                {"role": "user", "content": "hi"}
            ]
        })))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body),
        )
        .mount(&server)
        .await;
    let c = client(config(Backend::OpenAiCompatible, &base(&server))).unwrap();
    let tokens: Vec<String> = c
        .chat(chat("qwen"))
        .await
        .unwrap()
        .map(Result::unwrap)
        .collect()
        .await;
    assert_eq!(tokens, ["Hel", "lo"]);
}

#[tokio::test]
async fn chat_with_an_unknown_model_says_which() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "error": { "message": "model not found", "code": "model_not_found" }
        })))
        .mount(&server)
        .await;
    let c = client(config(Backend::OpenAiCompatible, &base(&server))).unwrap();
    assert_eq!(
        c.chat(chat("qwen")).await.err().unwrap(),
        AiError::ModelNotInstalled {
            model: "qwen".into()
        }
    );
}

#[tokio::test]
async fn embeds_in_input_order() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .and(body_partial_json(serde_json::json!({
            "model": "nomic",
            "input": ["a", "b"]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [
                { "index": 1, "embedding": [0.0, 1.0] },
                { "index": 0, "embedding": [1.0, 0.0] }
            ]
        })))
        .mount(&server)
        .await;
    let c = client(config(Backend::OpenAiCompatible, &base(&server))).unwrap();
    let v = c
        .embed("nomic", vec!["a".into(), "b".into()])
        .await
        .unwrap();
    assert_eq!(v, vec![vec![1.0, 0.0], vec![0.0, 1.0]]);
}

#[tokio::test]
async fn the_key_never_follows_a_redirect_to_another_server() {
    let other = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": []})))
        .mount(&other)
        .await;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{}/v1/models", other.uri())),
        )
        .mount(&server)
        .await;
    let mut cfg = config(Backend::OpenAiCompatible, &base(&server));
    cfg.api_key = Some(Zeroizing::new("sk-local".into()));
    assert!(client(cfg).unwrap().list_models().await.is_err());
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    assert!(
        other.received_requests().await.unwrap().is_empty(),
        "nothing, and so no key, reaches the redirect target"
    );
}
