//! Provider-neutral client for local language models: list the installed
//! models, chat with streamed tokens, and embed text. Two wire formats are
//! spoken: the Ollama API (`/api/tags`, `/api/chat`, `/api/embed`) and the
//! OpenAI-compatible API (`/models`, `/chat/completions` as server-sent
//! events, `/embeddings`) that LM Studio and other local servers offer.
//! The cloud APIs are spoken too, each only at its official host: the
//! Anthropic Messages API (`/v1/models`, `/v1/messages` as server-sent
//! events, the key in `x-api-key`), OpenAI's own API (the OpenAI-compatible
//! client at api.openai.com, a key required) and the Gemini API
//! (`models`, `:streamGenerateContent`, `:batchEmbedContents`, the key in
//! `x-goog-api-key`, never in the URL).
//!
//! Every request has bounded timeouts and a bounded response size, never
//! follows a redirect and never goes through a proxy, so a request reaches
//! exactly the endpoint the user typed. Errors are typed ([`AiError`]) and
//! never carry a response body, a key or message text.

use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use futures::stream::BoxStream;
use zeroize::Zeroizing;

pub mod agent;
mod anthropic;
mod google;
mod http;
mod ollama;
mod openai;
pub mod semantic;
mod tools;

pub use tools::{ChatEvent, Events, ToolCall, ToolChatRequest, ToolSpec, TurnMessage};

/// The wire format an endpoint speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// The Ollama API; the endpoint is the server root.
    Ollama,
    /// The OpenAI-compatible API (LM Studio, llama.cpp server, vLLM, ...);
    /// the endpoint includes the version path, e.g. `http://localhost:1234/v1`.
    OpenAiCompatible,
    /// The Anthropic Messages API; the endpoint includes `/v1`. A key is
    /// required and sent in `x-api-key`, never as a bearer token.
    Anthropic,
    /// OpenAI's own API, spoken by the OpenAI-compatible client; the
    /// endpoint includes `/v1`. A key is required (a bearer token).
    OpenAi,
    /// Google's Gemini API; the endpoint includes `/v1beta`. A key is
    /// required and sent in `x-goog-api-key`.
    Google,
}

impl Backend {
    /// Where the server listens out of the box.
    pub fn default_endpoint(self) -> &'static str {
        match self {
            Backend::Ollama => "http://localhost:11434",
            Backend::OpenAiCompatible => "http://localhost:1234/v1",
            Backend::Anthropic => "https://api.anthropic.com/v1",
            Backend::OpenAi => "https://api.openai.com/v1",
            Backend::Google => "https://generativelanguage.googleapis.com/v1beta",
        }
    }

    /// Whether the backend is a company's cloud API rather than a server the
    /// user runs.
    pub fn is_cloud(self) -> bool {
        matches!(self, Backend::Anthropic | Backend::OpenAi | Backend::Google)
    }
}

/// Timeouts and size caps of one client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Longest wait for the TCP (and TLS) connection.
    pub connect_timeout: Duration,
    /// Longest whole request for everything but a streamed chat.
    pub request_timeout: Duration,
    /// Longest silence between two reads of a streamed chat.
    pub stream_idle_timeout: Duration,
    /// Largest response body read for a model list or embeddings.
    pub max_body_bytes: usize,
    /// Largest total of a streamed chat answer, in wire bytes.
    pub max_stream_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(3),
            request_timeout: Duration::from_secs(60),
            stream_idle_timeout: Duration::from_secs(120),
            max_body_bytes: 32 * 1024 * 1024,
            max_stream_bytes: 4 * 1024 * 1024,
        }
    }
}

/// Where and how to reach a model server.
#[derive(Clone)]
pub struct ClientConfig {
    pub backend: Backend,
    /// `http` or `https` URL of the server (see [`Backend`]).
    pub endpoint: String,
    /// Sent as a bearer token to an OpenAI-compatible endpoint, in
    /// `x-api-key` to Anthropic, in `x-goog-api-key` to Google; never logged.
    pub api_key: Option<Zeroizing<String>>,
    pub limits: Limits,
}

impl ClientConfig {
    /// `backend` at `endpoint`, no key, default limits.
    pub fn new(backend: Backend, endpoint: &str) -> Self {
        Self {
            backend,
            endpoint: endpoint.to_owned(),
            api_key: None,
            limits: Limits::default(),
        }
    }
}

impl std::fmt::Debug for ClientConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientConfig")
            .field("backend", &self.backend)
            .field("endpoint", &self.endpoint)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("limits", &self.limits)
            .finish()
    }
}

/// Why a request failed. Display strings are for logs, never for the UI:
/// the app words each kind in the user's language.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AiError {
    /// Nothing answered at the endpoint (refused, unknown host, reset).
    #[error("endpoint not reachable")]
    NotReachable,
    /// The server answered, but does not have this model.
    #[error("model not installed: {model}")]
    ModelNotInstalled { model: String },
    /// The server wants a (different) key.
    #[error("unauthorized")]
    Unauthorized,
    /// The answer was not what the API promises (status, shape or size).
    #[error("bad response")]
    BadResponse,
    /// The server took longer than the limit.
    #[error("timed out")]
    Timeout,
    /// The endpoint is not an `http` or `https` URL.
    #[error("invalid endpoint")]
    InvalidEndpoint,
    /// Too many requests (or the service is overloaded); `retry_after` is
    /// how long the server asked to wait, when it said.
    #[error("rate limited")]
    RateLimited { retry_after: Option<Duration> },
    /// The account's credit or quota is spent.
    #[error("quota exceeded")]
    QuotaExceeded,
}

/// One model the server offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    /// The name requests use (`llama3.1:latest`, `qwen2.5-7b-instruct`).
    pub id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    System,
    User,
    Assistant,
}

impl Role {
    pub(crate) fn wire(self) -> &'static str {
        match self {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
}

/// The tokens of a chat answer as they arrive. A failure mid-answer is the
/// last item.
pub type Tokens = BoxStream<'static, Result<String, AiError>>;

/// A model server. Object-safe so the app and its tests can swap one in.
pub trait AiClient: Send + Sync {
    /// The models the server has installed or loaded.
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<Model>, AiError>>;
    /// Starts a chat answer; the tokens stream as the model writes them.
    fn chat(&self, request: ChatRequest) -> BoxFuture<'_, Result<Tokens, AiError>>;
    /// One vector per input, in input order.
    fn embed(
        &self,
        model: &str,
        inputs: Vec<String>,
    ) -> BoxFuture<'_, Result<Vec<Vec<f32>>, AiError>>;
    /// Starts an answer that may call `request.tools`; text and complete
    /// tool calls stream as they arrive. A server or model without native
    /// tool calling fails with [`AiError::BadResponse`] (the default), and
    /// the caller falls back to [`AiClient::chat`].
    fn chat_with_tools(&self, request: ToolChatRequest) -> BoxFuture<'_, Result<Events, AiError>> {
        let _ = request;
        Box::pin(async { Err(AiError::BadResponse) })
    }
}

/// A client for `config`. Fails only on an endpoint that is not an `http`
/// or `https` URL; nothing is sent until a method is called.
pub fn client(config: ClientConfig) -> Result<Arc<dyn AiClient>, AiError> {
    let mut config = config;
    // Only the OpenAI-compatible API takes a key; an Ollama server never
    // gets one.
    if config.backend == Backend::Ollama {
        config.api_key = None;
    }
    let http = http::Http::new(&config)?;
    Ok(match config.backend {
        Backend::Ollama => Arc::new(ollama::Ollama { http }),
        Backend::OpenAiCompatible | Backend::OpenAi => Arc::new(openai::OpenAi { http }),
        Backend::Google => Arc::new(google::Google { http }),
        Backend::Anthropic => Arc::new(anthropic::Anthropic { http }),
    })
}

/// Whether `endpoint` names this machine (`localhost`, `127.0.0.1`, `::1`),
/// so nothing sent to it leaves the device.
pub fn is_local_endpoint(endpoint: &str) -> bool {
    let Ok(url) = url::Url::parse(endpoint.trim()) else {
        return false;
    };
    match url.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// The server a key belongs to: `host:port` of `endpoint`, lowercased, with
/// the scheme's default port when none is written. A key saved for one
/// server is sent only to an endpoint with the same host and port. `None`
/// for an endpoint that is not an `http` or `https` URL.
pub fn key_host(endpoint: &str) -> Option<String> {
    let url = url::Url::parse(endpoint.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let port = url.port_or_known_default()?;
    Some(format!("{host}:{port}"))
}

/// Whether `model` is in `installed`. Ollama lists `name:latest` for a
/// model pulled as `name`, so a bare name also matches its `latest` tag.
pub fn has_model(installed: &[Model], model: &str) -> bool {
    installed
        .iter()
        .any(|m| m.id == model || (!model.contains(':') && m.id == format!("{model}:latest")))
}

/// Test connection: lists the models and, when `model` is chosen, checks
/// that it is installed. Returns the list.
pub async fn check(client: &dyn AiClient, model: Option<&str>) -> Result<Vec<Model>, AiError> {
    let models = client.list_models().await?;
    if let Some(model) = model.filter(|m| !m.is_empty())
        && !has_model(&models, model)
    {
        return Err(AiError::ModelNotInstalled {
            model: model.to_owned(),
        });
    }
    Ok(models)
}
