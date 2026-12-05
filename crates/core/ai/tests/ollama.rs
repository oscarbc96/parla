use std::time::Duration;

use ai::{AiError, Backend, ChatMessage, ChatRequest, Role, check, client};
use futures::StreamExt as _;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common::{closed_endpoint, config};

fn chat(model: &str) -> ChatRequest {
    ChatRequest {
        model: model.into(),
        messages: vec![ChatMessage {
            role: Role::User,
            content: "hi".into(),
        }],
    }
}

#[tokio::test]
async fn lists_installed_models() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "models": [
                { "name": "llama3.1:latest", "size": 1 },
                { "name": "nomic-embed-text:latest", "size": 2 }
            ]
        })))
        .mount(&server)
        .await;
    let c = client(config(Backend::Ollama, &server.uri())).unwrap();
    let models = c.list_models().await.unwrap();
    let ids: Vec<_> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["llama3.1:latest", "nomic-embed-text:latest"]);
}

#[tokio::test]
async fn a_trailing_slash_on_the_endpoint_is_fine() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"models": []})))
        .mount(&server)
        .await;
    let c = client(config(Backend::Ollama, &format!("{}/", server.uri()))).unwrap();
    assert!(c.list_models().await.unwrap().is_empty());
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "TODO(windows): a refused loopback connect is retried past the client timeout"
)]
async fn nothing_listening_is_not_reachable() {
    let c = client(config(Backend::Ollama, &closed_endpoint())).unwrap();
    assert_eq!(c.list_models().await.unwrap_err(), AiError::NotReachable);
}

#[tokio::test]
async fn a_slow_server_times_out() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"models": []}))
                .set_delay(Duration::from_secs(3)),
        )
        .mount(&server)
        .await;
    let c = client(config(Backend::Ollama, &server.uri())).unwrap();
    assert_eq!(c.list_models().await.unwrap_err(), AiError::Timeout);
}

#[tokio::test]
async fn garbage_is_a_bad_response() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>hello</html>"))
        .mount(&server)
        .await;
    let c = client(config(Backend::Ollama, &server.uri())).unwrap();
    assert_eq!(c.list_models().await.unwrap_err(), AiError::BadResponse);
}

#[tokio::test]
async fn an_oversized_body_is_a_bad_response() {
    let server = MockServer::start().await;
    let big = "x".repeat(200 * 1024);
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"models": [{"name": big}]})),
        )
        .mount(&server)
        .await;
    let c = client(config(Backend::Ollama, &server.uri())).unwrap();
    assert_eq!(c.list_models().await.unwrap_err(), AiError::BadResponse);
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", "https://example.com/api/tags"),
        )
        .mount(&server)
        .await;
    let c = client(config(Backend::Ollama, &server.uri())).unwrap();
    assert_eq!(c.list_models().await.unwrap_err(), AiError::BadResponse);
}

#[tokio::test]
async fn chat_streams_tokens() {
    let server = MockServer::start().await;
    let body = concat!(
        "{\"message\":{\"role\":\"assistant\",\"content\":\"Hel\"},\"done\":false}\n",
        "{\"message\":{\"role\":\"assistant\",\"content\":\"lo\"},\"done\":false}\n",
        "{\"message\":{\"role\":\"assistant\",\"content\":\"\"},\"done\":true}\n",
    );
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .and(body_partial_json(serde_json::json!({
            "model": "llama3.1",
            "stream": true,
            "messages": [{"role": "user", "content": "hi"}]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&server)
        .await;
    let c = client(config(Backend::Ollama, &server.uri())).unwrap();
    let tokens: Vec<_> = c.chat(chat("llama3.1")).await.unwrap().collect().await;
    let tokens: Vec<String> = tokens.into_iter().map(Result::unwrap).collect();
    assert_eq!(tokens, ["Hel", "lo"]);
}

#[tokio::test]
async fn chat_with_a_missing_model_says_which() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "error": "model \"llama3.1\" not found, try pulling it first"
        })))
        .mount(&server)
        .await;
    let c = client(config(Backend::Ollama, &server.uri())).unwrap();
    let err = c.chat(chat("llama3.1")).await.err().unwrap();
    assert_eq!(
        err,
        AiError::ModelNotInstalled {
            model: "llama3.1".into()
        }
    );
}

#[tokio::test]
async fn an_error_line_mid_stream_ends_it_with_an_error() {
    let server = MockServer::start().await;
    let body = concat!(
        "{\"message\":{\"role\":\"assistant\",\"content\":\"a\"},\"done\":false}\n",
        "{\"error\":\"out of memory\"}\n",
    );
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&server)
        .await;
    let c = client(config(Backend::Ollama, &server.uri())).unwrap();
    let items: Vec<_> = c.chat(chat("llama3.1")).await.unwrap().collect().await;
    assert_eq!(items[0].as_deref(), Ok("a"));
    assert_eq!(items[1], Err(AiError::BadResponse));
    assert_eq!(items.len(), 2);
}

#[tokio::test]
async fn an_endless_stream_stops_at_the_byte_limit() {
    let server = MockServer::start().await;
    let line =
        "{\"message\":{\"role\":\"assistant\",\"content\":\"xxxxxxxxxxxxxxxx\"},\"done\":false}\n";
    let body = line.repeat(2000);
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&server)
        .await;
    let c = client(config(Backend::Ollama, &server.uri())).unwrap();
    let items: Vec<_> = c.chat(chat("llama3.1")).await.unwrap().collect().await;
    assert_eq!(items.last().unwrap(), &Err(AiError::BadResponse));
}

#[tokio::test]
async fn embeds_inputs() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/embed"))
        .and(body_partial_json(serde_json::json!({
            "model": "nomic-embed-text",
            "input": ["a", "b"]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "embeddings": [[0.5, 1.0], [0.25, 0.0]]
        })))
        .mount(&server)
        .await;
    let c = client(config(Backend::Ollama, &server.uri())).unwrap();
    let v = c
        .embed("nomic-embed-text", vec!["a".into(), "b".into()])
        .await
        .unwrap();
    assert_eq!(v, vec![vec![0.5, 1.0], vec![0.25, 0.0]]);
}

#[tokio::test]
async fn embeddings_must_match_the_inputs() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/embed"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "embeddings": [[0.5, 1.0]] })),
        )
        .mount(&server)
        .await;
    let c = client(config(Backend::Ollama, &server.uri())).unwrap();
    let err = c
        .embed("nomic-embed-text", vec!["a".into(), "b".into()])
        .await
        .unwrap_err();
    assert_eq!(err, AiError::BadResponse);
}

#[tokio::test]
async fn check_reports_a_chosen_model_that_is_not_installed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "models": [{ "name": "mistral:latest" }]
        })))
        .mount(&server)
        .await;
    let c = client(config(Backend::Ollama, &server.uri())).unwrap();
    assert_eq!(
        check(c.as_ref(), Some("llama3.1")).await.unwrap_err(),
        AiError::ModelNotInstalled {
            model: "llama3.1".into()
        }
    );
    assert_eq!(check(c.as_ref(), Some("mistral")).await.unwrap().len(), 1);
    assert_eq!(check(c.as_ref(), None).await.unwrap().len(), 1);
}

#[tokio::test]
async fn an_ollama_server_never_gets_a_key() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"models": []})))
        .mount(&server)
        .await;
    let mut cfg = config(Backend::Ollama, &server.uri());
    cfg.api_key = Some(zeroize::Zeroizing::new("sk-local".into()));
    client(cfg).unwrap().list_models().await.unwrap();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert!(!requests[0].headers.contains_key("authorization"));
}
