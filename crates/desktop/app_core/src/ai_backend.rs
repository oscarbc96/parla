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
        AiProvider::Anthropic => Backend::Anthropic,
        AiProvider::OpenAi => Backend::OpenAi,
        AiProvider::Google => Backend::Google,
    }
}

/// Where requests for the settings go: the endpoint the user chose for a
/// local server, always the official host for a cloud provider (a
/// hand-edited `ai.endpoint` is ignored, so its key never goes elsewhere).
pub fn endpoint(s: &AiSettings) -> &str {
    if s.provider.is_cloud() {
        s.provider.default_endpoint()
    } else {
        &s.endpoint
    }
}

/// Whether direct and group messages are kept from the settings' model:
/// the "never send DMs" switch is on and the model is not on this computer.
pub fn withholds_dms(s: &AiSettings) -> bool {
    s.never_send_dms && !ai::is_local_endpoint(endpoint(s))
}

/// Whether messages of a conversation of `kind` may go to the settings' model.
pub fn may_send(s: &AiSettings, kind: domain::ConversationKind) -> bool {
    use domain::ConversationKind::{Direct, Group};
    !(matches!(kind, Direct | Group) && withholds_dms(s))
}

/// Whether a run started under `started` may still send under `now`. `Err`
/// once AI is off or the server it was made for is no longer the one set,
/// with the problem to show, if there is one.
pub fn still_allowed(started: &AiSettings, now: &AiSettings) -> Result<(), Option<AiProblem>> {
    if !now.enabled {
        return Err(Some(AiProblem::Off));
    }
    let same_server = now.provider == started.provider && endpoint(now) == endpoint(started);
    if same_server && now.has_consent(now.provider) {
        Ok(())
    } else {
        Err(None)
    }
}

/// The client configuration of the settings, without a key.
pub fn config(s: &AiSettings) -> ClientConfig {
    ClientConfig::new(backend(s.provider), endpoint(s))
}

/// The name the API key of the settings' server is kept under in
/// [`crate::secret_store::AppSecrets`]: `ai/<provider>` for a cloud provider
/// (`ai/anthropic`), `ai/<host>:<port>` for an OpenAI-compatible server.
/// `None` for the local servers that take no key and for an endpoint that is
/// not a web address.
pub fn key_name(s: &AiSettings) -> Option<String> {
    if s.provider.is_cloud() {
        return Some(["ai", s.provider.id()].join("/"));
    }
    if s.provider != AiProvider::OpenAiCompatible {
        return None;
    }
    ai::key_host(&s.endpoint).map(|host| format!("ai/{host}"))
}

/// The client for the settings, from the pinned factory or the real one.
/// `key` is the one saved under [`key_name`] for this very endpoint; it is
/// dropped for any other provider. A cloud provider the user has not
/// consented to gets no client at all: nothing is sent.
pub fn client(
    s: &AiSettings,
    key: Option<&SecretText>,
    cx: &App,
) -> Result<Arc<dyn AiClient>, AiError> {
    if !s.has_consent(s.provider) {
        return Err(AiError::Unauthorized);
    }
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
        AiProvider::Anthropic => "settings-ai-provider-anthropic",
        AiProvider::OpenAi => "settings-ai-provider-openai",
        AiProvider::Google => "settings-ai-provider-google",
    };
    l.format("parla", key, None).into_owned()
}

/// The company a cloud provider sends messages to, as the model chip names
/// it; `None` for a local server.
pub fn company(l: &i18n::Localizer, provider: AiProvider) -> Option<String> {
    provider.is_cloud().then(|| provider_name(l, provider))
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
            endpoint: short_endpoint(endpoint(s)).into(),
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
        AiError::RateLimited { retry_after } => AiProblem::RateLimited {
            provider,
            retry_after_secs: retry_after.map(|d| d.as_secs()),
        },
        AiError::QuotaExceeded => AiProblem::QuotaExceeded { provider },
    }
}
