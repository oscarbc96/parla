//! The app's side of the `ai` crate: which client a setting makes, the
//! provider's display name, and the error card for a failure. Tests and
//! visual scenarios pin the client through [`AiClients`], so nothing they
//! render depends on a model server running on the machine.

use std::sync::Arc;

use ai::{AiClient, AiError, Backend, ClientConfig};
use components::ai_problem::{AiProblem, ollama_pull_command};
use domain::SecretText;
use gpui::{App, Global};
use settings::{AiProvider, AiSettings};
use zeroize::Zeroizing;

/// Makes the client for a configuration.
pub type ClientFactory =
    Arc<dyn Fn(ClientConfig) -> Result<Arc<dyn AiClient>, AiError> + Send + Sync>;

/// The client factory, a global so tests swap in a scripted server. Without
/// it the app uses [`ai::client`].
#[derive(Clone)]
pub struct AiClients(pub ClientFactory);

impl Global for AiClients {}

impl AiClients {
    pub fn new(
        f: impl Fn(ClientConfig) -> Result<Arc<dyn AiClient>, AiError> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(f))
    }
}

/// The wire format a provider speaks.
pub fn backend(provider: AiProvider) -> Backend {
    match provider {
        AiProvider::Ollama => Backend::Ollama,
        AiProvider::LmStudio | AiProvider::OpenAiCompatible => Backend::OpenAiCompatible,
    }
}

/// The client configuration of the settings, without a key.
pub fn config(s: &AiSettings) -> ClientConfig {
    ClientConfig::new(backend(s.provider), &s.endpoint)
}

/// The name the API key of the settings' server is kept under in
/// [`crate::secret_store::AppSecrets`]: `ai/<host>:<port>`. Only an
/// OpenAI-compatible server takes a key; `None` for the others and for an
/// endpoint that is not a web address.
pub fn key_name(s: &AiSettings) -> Option<String> {
    if s.provider != AiProvider::OpenAiCompatible {
        return None;
    }
    ai::key_host(&s.endpoint).map(|host| format!("ai/{host}"))
}

/// The client for the settings, from the pinned factory or the real one.
/// `key` is the one saved under [`key_name`] for this very endpoint; it is
/// dropped for any other provider.
pub fn client(
    s: &AiSettings,
    key: Option<&SecretText>,
    cx: &App,
) -> Result<Arc<dyn AiClient>, AiError> {
    let mut config = config(s);
    if key_name(s).is_some() {
        config.api_key = key.map(|k| Zeroizing::new(k.expose().to_owned()));
    }
    match cx.try_global::<AiClients>() {
        Some(f) => (f.0)(config),
        None => ai::client(config),
    }
}

/// The provider's name as the page and the error card show it.
pub fn provider_name(l: &i18n::Localizer, provider: AiProvider) -> String {
    let key = match provider {
        AiProvider::Ollama => "settings-ai-provider-ollama",
        AiProvider::LmStudio => "settings-ai-provider-lmstudio",
        AiProvider::OpenAiCompatible => "settings-ai-provider-openai-compatible",
    };
    l.format("parla", key, None).into_owned()
}

/// The endpoint without its scheme and trailing slash (`localhost:11434`),
/// as the error card names it.
pub fn short_endpoint(endpoint: &str) -> String {
    let e = endpoint.trim();
    let e = e
        .strip_prefix("http://")
        .or_else(|| e.strip_prefix("https://"))
        .unwrap_or(e);
    e.trim_end_matches('/').to_owned()
}

/// The error card's content for `err` under settings `s`.
pub fn problem(err: &AiError, s: &AiSettings, l: &i18n::Localizer) -> AiProblem {
    let provider = provider_name(l, s.provider).into();
    match err {
        AiError::NotReachable => AiProblem::NotReachable {
            provider,
            endpoint: short_endpoint(&s.endpoint).into(),
        },
        AiError::ModelNotInstalled { model } => AiProblem::ModelNotInstalled {
            model: model.clone().into(),
            install_command: (s.provider == AiProvider::Ollama)
                .then(|| ollama_pull_command(model).into()),
        },
        AiError::Unauthorized => AiProblem::Unauthorized { provider },
        AiError::Timeout => AiProblem::Timeout { provider },
        AiError::BadResponse => AiProblem::BadResponse { provider },
        AiError::InvalidEndpoint => AiProblem::InvalidEndpoint,
    }
}
