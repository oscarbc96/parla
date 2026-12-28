//! Settings › AI: off by default, local providers only, and nothing reaches a
//! model server while the switch is off. With it on, the page lists the
//! models once when it opens (never on a timer), Test connection reports
//! the provider error states, and every control writes its key under `ai`.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ai::{AiClient, AiError, ChatRequest, Model, Tokens};
use domain::MessageId;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use gpui::{
    Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TestAppContext, TouchPhase,
    VisualTestContext, point, px,
};
use i18n::LocalePref;
use parla::ai_backend::AiClients;
use parla::secret_store::{AppSecrets, MemoryKeychain};
use parla::settings_window::{AiChange, Page, SettingChange as _, SettingsView};
use settings::{AiProvider, ConfigPaths, SettingsStore};
use store::{PendingCursor, PendingText, VectorHit, VectorIndex, VectorScope, VectorStats};

/// A scripted model server: answers every list with `answer` and counts
/// the calls.
#[derive(Clone)]
struct Fake {
    answer: Arc<Mutex<Result<Vec<String>, AiError>>>,
    calls: Arc<AtomicUsize>,
    /// The endpoints the page built a client for.
    endpoints: Arc<Mutex<Vec<String>>>,
    /// The key each of those clients carried.
    keys: Arc<Mutex<Vec<Option<String>>>>,
}

impl Fake {
    fn new(answer: Result<Vec<&str>, AiError>) -> Self {
        Self {
            answer: Arc::new(Mutex::new(
                answer.map(|v| v.into_iter().map(String::from).collect()),
            )),
            calls: Arc::new(AtomicUsize::new(0)),
            endpoints: Arc::new(Mutex::new(Vec::new())),
            keys: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn set(&self, answer: Result<Vec<&str>, AiError>) {
        *self.answer.lock().unwrap() = answer.map(|v| v.into_iter().map(String::from).collect());
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    /// The endpoint and key of the last client the page built.
    fn last(&self) -> (String, Option<String>) {
        (
            self.endpoints
                .lock()
                .unwrap()
                .last()
                .cloned()
                .unwrap_or_default(),
            self.keys.lock().unwrap().last().cloned().flatten(),
        )
    }
}

impl AiClient for Fake {
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<Model>, AiError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let answer = self.answer.lock().unwrap().clone();
        async move { answer.map(|v| v.into_iter().map(|id| Model { id }).collect()) }.boxed()
    }
    fn chat(&self, _: ChatRequest) -> BoxFuture<'_, Result<Tokens, AiError>> {
        async { Err(AiError::BadResponse) }.boxed()
    }
    fn embed(&self, _: &str, _: Vec<String>) -> BoxFuture<'_, Result<Vec<Vec<f32>>, AiError>> {
        async { Err(AiError::BadResponse) }.boxed()
    }
}

/// A vector index whose clear waits until released: the settings row must
/// say Removing while it runs.
#[derive(Clone)]
struct HeldClear {
    started: Arc<AtomicBool>,
    gate: Arc<Mutex<Option<futures::channel::oneshot::Receiver<()>>>>,
    release: Arc<Mutex<Option<futures::channel::oneshot::Sender<()>>>>,
}

impl HeldClear {
    fn new() -> Self {
        let (release, gate) = futures::channel::oneshot::channel();
        Self {
            started: Arc::default(),
            gate: Arc::new(Mutex::new(Some(gate))),
            release: Arc::new(Mutex::new(Some(release))),
        }
    }

    fn release(&self) {
        if let Some(release) = self.release.lock().unwrap().take() {
            let _ = release.send(());
        }
    }
}

impl VectorIndex for HeldClear {
    fn vectors_pending_after(
        &self,
        _: &settings::WorkspaceKey,
        _: &VectorScope,
        _: usize,
        _: Option<&PendingCursor>,
    ) -> BoxFuture<'_, Result<Vec<PendingText>, store::StoreError>> {
        async { Ok(Vec::new()) }.boxed()
    }
    fn vectors_put(
        &self,
        _: &settings::WorkspaceKey,
        _: &VectorScope,
        _: Vec<(MessageId, Vec<f32>)>,
    ) -> BoxFuture<'_, Result<(), store::StoreError>> {
        async { Ok(()) }.boxed()
    }
    fn vectors_stats(
        &self,
        _: &settings::WorkspaceKey,
        _: &VectorScope,
    ) -> BoxFuture<'_, Result<VectorStats, store::StoreError>> {
        async { Ok(VectorStats::default()) }.boxed()
    }
    fn vectors_stored(
        &self,
        _: &settings::WorkspaceKey,
    ) -> BoxFuture<'_, Result<VectorStats, store::StoreError>> {
        async { Ok(VectorStats::default()) }.boxed()
    }
    fn vectors_nearest(
        &self,
        _: &settings::WorkspaceKey,
        _: &VectorScope,
        _: Vec<f32>,
        _: usize,
    ) -> BoxFuture<'_, Result<Vec<VectorHit>, store::StoreError>> {
        async { Ok(Vec::new()) }.boxed()
    }
    fn vectors_clear(
        &self,
        _: &settings::WorkspaceKey,
    ) -> BoxFuture<'_, Result<(), store::StoreError>> {
        let gate = self.gate.lock().unwrap().take();
        let started = self.started.clone();
        async move {
            started.store(true, Ordering::SeqCst);
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            Ok(())
        }
        .boxed()
    }
}

fn setup(
    cx: &mut TestAppContext,
    seed: Option<&str>,
    fake: &Fake,
) -> (tempfile::TempDir, ConfigPaths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    if let Some(seed) = seed {
        std::fs::write(&paths.settings, seed).unwrap();
    }
    let p = paths.clone();
    let fake = fake.clone();
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::init(
            cx,
            &[components::catalog(), parla::catalog()],
            LocalePref::Code("en".parse().unwrap()),
        );
        cx.set_global(SettingsStore::load(p));
        parla::settings_window::install_host(cx);
        cx.set_global(AppSecrets::new(Arc::new(MemoryKeychain::new())));
        cx.set_global(AiClients::new(move |config| {
            assert!(
                !format!("{config:?}").contains("sk-"),
                "the key never prints"
            );
            fake.endpoints.lock().unwrap().push(config.endpoint.clone());
            fake.keys
                .lock()
                .unwrap()
                .push(config.api_key.as_ref().map(|k| k.to_string()));
            Ok(Arc::new(fake.clone()) as Arc<dyn AiClient>)
        }));
    });
    (dir, paths)
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    paths: &ConfigPaths,
) -> (gpui::Entity<SettingsView>, &'a mut VisualTestContext) {
    let path = paths.settings.clone();
    let (view, vcx) = cx.add_window_view(move |_, _| {
        parla::settings_window::view_on(path, "1.2.3".into(), Page::Ai)
    });
    vcx.run_until_parked();
    (view, vcx)
}

fn reload(vcx: &mut VisualTestContext) {
    vcx.update(|_, cx| {
        cx.global_mut::<SettingsStore>().reload();
    });
    vcx.run_until_parked();
}

fn live(vcx: &mut VisualTestContext) -> settings::Settings {
    vcx.update(|_, cx| cx.global::<SettingsStore>().current().clone())
}

fn drawn(vcx: &mut VisualTestContext, id: &str) -> bool {
    let key = Box::leak(id.to_string().into_boxed_str());
    vcx.debug_bounds(key).is_some()
}

fn click(vcx: &mut VisualTestContext, id: &str) {
    let key = Box::leak(id.to_string().into_boxed_str());
    let mut b = vcx
        .debug_bounds(key)
        .unwrap_or_else(|| panic!("{id} is drawn"));
    let win = vcx.update(|window, _| window.bounds());
    let below = b.origin.y + b.size.height + px(12.0) - win.size.height;
    if below > px(0.0) {
        vcx.simulate_event(ScrollEvent {
            position: point(win.size.width * 0.5, win.size.height * 0.5),
            delta: ScrollDelta::Pixels(point(px(0.0), -below)),
            modifiers: Modifiers::none(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
        vcx.run_until_parked();
        b = vcx
            .debug_bounds(key)
            .unwrap_or_else(|| panic!("{id} is drawn after scrolling"));
    }
    vcx.simulate_click(b.center(), Modifiers::none());
    vcx.run_until_parked();
}

#[test]
fn ai_changes_name_their_key_and_json_value() {
    let c = |ch: AiChange| (ch.path().join("."), ch.raw_json());
    assert_eq!(
        c(AiChange::Enabled(true)),
        ("ai.enabled".into(), "true".into())
    );
    assert_eq!(
        c(AiChange::Provider(AiProvider::LmStudio)),
        ("ai.provider".into(), "\"lmstudio\"".into())
    );
    assert_eq!(
        c(AiChange::Endpoint("http://localhost:1234/v1".into())),
        ("ai.endpoint".into(), "\"http://localhost:1234/v1\"".into())
    );
    assert_eq!(
        c(AiChange::Model(Some("llama3.1".into()))),
        ("ai.model".into(), "\"llama3.1\"".into())
    );
    assert_eq!(
        c(AiChange::EmbeddingsModel(None)),
        ("ai.embeddings_model".into(), "null".into())
    );
}

#[gpui::test]
fn the_page_replaces_the_placeholder_and_is_off_by_default(cx: &mut TestAppContext) {
    let fake = Fake::new(Ok(vec!["llama3.1:latest"]));
    let (_dir, paths) = setup(cx, None, &fake);
    let (_view, vcx) = open(cx, &paths);
    assert!(!drawn(vcx, "settings-placeholder"));
    assert!(drawn(vcx, "settings-ai-enabled"));
    assert!(drawn(vcx, "settings-ai-provider-ollama"));
    assert!(drawn(vcx, "settings-ai-local-note"));
    // The cloud providers are Remote cards; the ones not offered yet do
    // nothing.
    for p in ["anthropic", "openai", "google"] {
        assert!(drawn(vcx, &format!("settings-ai-provider-{p}")), "{p}");
        assert!(!drawn(
            vcx,
            &format!("settings-ai-provider-{p}-unavailable")
        ));
    }
    click(vcx, "settings-ai-test");
    click(vcx, "settings-ai-refresh");
    assert_eq!(fake.calls(), 0, "nothing is sent while AI is off");
    assert!(!live(vcx).ai.enabled);
    assert_eq!(live(vcx).ai.provider, AiProvider::Ollama);
}

#[gpui::test]
fn turning_it_on_lists_the_models_once(cx: &mut TestAppContext) {
    let fake = Fake::new(Ok(vec!["llama3.1:latest", "nomic-embed-text:latest"]));
    let (_dir, paths) = setup(cx, None, &fake);
    let (_view, vcx) = open(cx, &paths);
    click(vcx, "settings-ai-enabled");
    reload(vcx);
    assert!(live(vcx).ai.enabled);
    assert_eq!(fake.calls(), 1, "the switch lists the models");
    for _ in 0..3 {
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        vcx.run_until_parked();
    }
    assert_eq!(fake.calls(), 1, "redraws do not ask again");

    click(vcx, "settings-ai-model");
    click(vcx, "settings-ai-model-0");
    reload(vcx);
    assert_eq!(live(vcx).ai.model.as_deref(), Some("llama3.1:latest"));
    click(vcx, "settings-ai-embeddings");
    click(vcx, "settings-ai-embeddings-1");
    reload(vcx);
    assert_eq!(
        live(vcx).ai.embeddings_model.as_deref(),
        Some("nomic-embed-text:latest")
    );
    click(vcx, "settings-ai-refresh");
    assert_eq!(fake.calls(), 2, "Refresh asks again");
}

#[gpui::test]
fn opening_the_page_with_ai_on_lists_the_models(cx: &mut TestAppContext) {
    let fake = Fake::new(Ok(vec!["llama3.1:latest"]));
    let (_dir, paths) = setup(cx, Some(r#"{"ai":{"enabled":true}}"#), &fake);
    let (_view, vcx) = open(cx, &paths);
    assert_eq!(fake.calls(), 1);
    assert_eq!(
        fake.endpoints.lock().unwrap().as_slice(),
        ["http://localhost:11434"]
    );
    assert!(drawn(vcx, "settings-ai-status-connected"));
}

#[gpui::test]
fn choosing_a_provider_writes_it_and_its_local_endpoint(cx: &mut TestAppContext) {
    let fake = Fake::new(Ok(vec![]));
    let (_dir, paths) = setup(cx, Some(r#"{"ai":{"enabled":true}}"#), &fake);
    let (_view, vcx) = open(cx, &paths);
    click(vcx, "settings-ai-provider-lmstudio");
    reload(vcx);
    let ai = live(vcx).ai;
    assert_eq!(ai.provider, AiProvider::LmStudio);
    assert_eq!(ai.endpoint, "http://localhost:1234/v1");
    click(vcx, "settings-ai-provider-openai_compatible");
    reload(vcx);
    assert_eq!(live(vcx).ai.endpoint, "http://localhost:8080/v1");
}

#[gpui::test]
fn a_typed_endpoint_is_saved_and_a_remote_one_is_flagged(cx: &mut TestAppContext) {
    let fake = Fake::new(Ok(vec![]));
    let (_dir, paths) = setup(
        cx,
        Some(
            r#"{"ai":{"enabled":true,"provider":"openai_compatible","endpoint":"http://localhost:8080/v1"}}"#,
        ),
        &fake,
    );
    let (_view, vcx) = open(cx, &paths);
    assert!(!drawn(vcx, "settings-ai-remote-warning"));
    click(vcx, "settings-ai-endpoint");
    vcx.simulate_keystrokes("cmd-a");
    vcx.simulate_input("https://llm.example.internal/v1");
    vcx.simulate_keystrokes("enter");
    reload(vcx);
    assert_eq!(live(vcx).ai.endpoint, "https://llm.example.internal/v1");
    assert!(drawn(vcx, "settings-ai-remote-warning"));
}

#[gpui::test]
fn test_connection_shows_not_reachable_and_retries(cx: &mut TestAppContext) {
    let fake = Fake::new(Err(AiError::NotReachable));
    let (_dir, paths) = setup(cx, Some(r#"{"ai":{"enabled":true}}"#), &fake);
    let (_view, vcx) = open(cx, &paths);
    assert!(drawn(vcx, "settings-ai-test-not-reachable"));
    fake.set(Ok(vec!["llama3.1:latest"]));
    click(vcx, "settings-ai-test-retry");
    assert!(!drawn(vcx, "settings-ai-test-problem"));
    assert!(drawn(vcx, "settings-ai-status-connected"));
}

#[gpui::test]
fn test_connection_names_a_missing_model_with_its_pull_command(cx: &mut TestAppContext) {
    let fake = Fake::new(Ok(vec!["mistral:latest"]));
    let (_dir, paths) = setup(
        cx,
        Some(r#"{"ai":{"enabled":true,"model":"llama3.1"}}"#),
        &fake,
    );
    let (_view, vcx) = open(cx, &paths);
    click(vcx, "settings-ai-test");
    assert!(drawn(vcx, "settings-ai-test-model-missing"));
    click(vcx, "settings-ai-test-copy");
    let copied = vcx
        .read_from_clipboard()
        .and_then(|c| c.text())
        .unwrap_or_default();
    assert_eq!(copied, "ollama pull llama3.1");
}

#[gpui::test]
fn an_lm_studio_missing_model_has_no_pull_command(cx: &mut TestAppContext) {
    let fake = Fake::new(Ok(vec!["qwen"]));
    let (_dir, paths) = setup(
        cx,
        Some(
            r#"{"ai":{"enabled":true,"provider":"lmstudio","endpoint":"http://localhost:1234/v1","model":"llama"}}"#,
        ),
        &fake,
    );
    let (_view, vcx) = open(cx, &paths);
    click(vcx, "settings-ai-test");
    assert!(drawn(vcx, "settings-ai-test-model-missing"));
    assert!(!drawn(vcx, "settings-ai-test-command"));
}

const CUSTOM: &str = r#"{"ai":{"enabled":true,"provider":"openai_compatible","endpoint":"http://localhost:8080/v1"}}"#;

fn stored(vcx: &mut VisualTestContext, name: &str) -> Option<String> {
    let secrets = vcx.update(|_, cx| cx.global::<AppSecrets>().clone());
    futures::executor::block_on(secrets.get(name))
        .unwrap()
        .map(|k| k.expose().to_owned())
}

fn type_key(vcx: &mut VisualTestContext, key: &str) {
    click(vcx, "settings-ai-key");
    vcx.simulate_input(key);
    click(vcx, "settings-ai-key-save");
}

fn type_endpoint(vcx: &mut VisualTestContext, endpoint: &str) {
    click(vcx, "settings-ai-endpoint");
    vcx.simulate_keystrokes("cmd-a");
    vcx.simulate_input(endpoint);
    vcx.simulate_keystrokes("enter");
    reload(vcx);
}

#[gpui::test]
fn the_key_field_is_only_for_an_openai_compatible_server(cx: &mut TestAppContext) {
    let fake = Fake::new(Ok(vec![]));
    let (_dir, paths) = setup(cx, Some(r#"{"ai":{"enabled":true}}"#), &fake);
    let (_view, vcx) = open(cx, &paths);
    assert!(!drawn(vcx, "settings-ai-key"), "not for Ollama");
    click(vcx, "settings-ai-provider-lmstudio");
    reload(vcx);
    assert!(!drawn(vcx, "settings-ai-key"), "not for LM Studio");
    click(vcx, "settings-ai-provider-openai_compatible");
    reload(vcx);
    assert!(drawn(vcx, "settings-ai-key"));
    assert!(!drawn(vcx, "settings-ai-key-saved"));
}

#[gpui::test]
fn a_saved_key_goes_to_the_keychain_and_only_to_its_server(cx: &mut TestAppContext) {
    let fake = Fake::new(Ok(vec!["qwen"]));
    let (_dir, paths) = setup(cx, Some(CUSTOM), &fake);
    let (_view, vcx) = open(cx, &paths);
    assert_eq!(fake.last(), ("http://localhost:8080/v1".into(), None));

    type_key(vcx, "sk-test-123");
    assert_eq!(
        stored(vcx, "ai/localhost:8080").as_deref(),
        Some("sk-test-123")
    );
    assert!(drawn(vcx, "settings-ai-key-saved"));
    let file = std::fs::read_to_string(&paths.settings).unwrap_or_default();
    assert!(!file.contains("sk-test"), "never in settings.json");

    click(vcx, "settings-ai-test");
    assert_eq!(
        fake.last(),
        (
            "http://localhost:8080/v1".into(),
            Some("sk-test-123".into())
        )
    );

    // Another server never gets it.
    type_endpoint(vcx, "http://localhost:9090/v1");
    click(vcx, "settings-ai-test");
    assert_eq!(fake.last(), ("http://localhost:9090/v1".into(), None));
    assert!(!drawn(vcx, "settings-ai-key-saved"));

    // Back on its server, it is used again.
    type_endpoint(vcx, "http://localhost:8080/v1");
    click(vcx, "settings-ai-test");
    assert_eq!(
        fake.last(),
        (
            "http://localhost:8080/v1".into(),
            Some("sk-test-123".into())
        )
    );
    assert!(drawn(vcx, "settings-ai-key-saved"));
}

#[gpui::test]
fn lm_studio_on_the_same_address_gets_no_key(cx: &mut TestAppContext) {
    let fake = Fake::new(Ok(vec![]));
    let (_dir, paths) = setup(
        cx,
        Some(
            r#"{"ai":{"enabled":true,"provider":"openai_compatible","endpoint":"http://localhost:1234/v1"}}"#,
        ),
        &fake,
    );
    let (_view, vcx) = open(cx, &paths);
    type_key(vcx, "sk-local");
    click(vcx, "settings-ai-provider-lmstudio");
    reload(vcx);
    click(vcx, "settings-ai-test");
    assert_eq!(fake.last(), ("http://localhost:1234/v1".into(), None));
}

#[gpui::test]
fn remove_deletes_the_key(cx: &mut TestAppContext) {
    let fake = Fake::new(Ok(vec![]));
    let (_dir, paths) = setup(cx, Some(CUSTOM), &fake);
    let (_view, vcx) = open(cx, &paths);
    type_key(vcx, "sk-gone");
    assert!(stored(vcx, "ai/localhost:8080").is_some());
    click(vcx, "settings-ai-key-remove");
    assert!(stored(vcx, "ai/localhost:8080").is_none());
    assert!(!drawn(vcx, "settings-ai-key-saved"));
    click(vcx, "settings-ai-test");
    assert_eq!(fake.last(), ("http://localhost:8080/v1".into(), None));
}

#[gpui::test]
fn unauthorized_points_at_the_key_field(cx: &mut TestAppContext) {
    let fake = Fake::new(Err(AiError::Unauthorized));
    let (_dir, paths) = setup(cx, Some(CUSTOM), &fake);
    let (_view, vcx) = open(cx, &paths);
    assert!(drawn(vcx, "settings-ai-test-unauthorized"));
    // "Check API key" (not "AI settings": this is that page) focuses the
    // key field: typing goes straight into it.
    assert!(!drawn(vcx, "settings-ai-test-settings"));
    click(vcx, "settings-ai-test-check-key");
    vcx.simulate_input("sk-fixed");
    click(vcx, "settings-ai-key-save");
    assert_eq!(
        stored(vcx, "ai/localhost:8080").as_deref(),
        Some("sk-fixed")
    );
}

const OFFICIAL: &str = "https://api.anthropic.com/v1";

fn consent_open(vcx: &mut VisualTestContext) -> bool {
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.run_until_parked();
    drawn(vcx, "confirm-ok")
}

fn answer(vcx: &mut VisualTestContext, confirm: bool) {
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.run_until_parked();
    click(
        vcx,
        if confirm {
            "confirm-ok"
        } else {
            "confirm-cancel"
        },
    );
    reload(vcx);
}

#[gpui::test]
fn choosing_anthropic_asks_for_consent_once(cx: &mut TestAppContext) {
    let fake = Fake::new(Ok(vec!["claude-haiku-4-5"]));
    let (_dir, paths) = setup(cx, Some(r#"{"ai":{"enabled":true}}"#), &fake);
    let (_view, vcx) = open(cx, &paths);
    click(vcx, "settings-ai-provider-anthropic");
    assert!(consent_open(vcx), "the consent dialog opens");
    answer(vcx, false);
    let ai = live(vcx).ai;
    assert_eq!(ai.provider, AiProvider::Ollama, "cancel keeps the provider");
    assert!(ai.cloud_consent.is_empty());
    assert!(!fake.endpoints.lock().unwrap().iter().any(|e| e == OFFICIAL));

    click(vcx, "settings-ai-provider-anthropic");
    answer(vcx, true);
    let ai = live(vcx).ai;
    assert_eq!(ai.provider, AiProvider::Anthropic);
    assert_eq!(ai.cloud_consent, ["anthropic"]);
    assert_eq!(ai.endpoint, OFFICIAL);

    // Consent is asked once per provider.
    click(vcx, "settings-ai-provider-ollama");
    reload(vcx);
    click(vcx, "settings-ai-provider-anthropic");
    assert!(!consent_open(vcx));
    reload(vcx);
    assert_eq!(live(vcx).ai.provider, AiProvider::Anthropic);
}

#[gpui::test]
fn openai_and_google_each_ask_for_their_own_consent(cx: &mut TestAppContext) {
    let fake = Fake::new(Ok(vec!["m"]));
    let (_dir, paths) = setup(
        cx,
        Some(r#"{"ai":{"enabled":true,"cloud_consent":["anthropic"]}}"#),
        &fake,
    );
    let (_view, vcx) = open(cx, &paths);
    for (id, provider) in [
        ("openai", AiProvider::OpenAi),
        ("google", AiProvider::Google),
    ] {
        click(vcx, &format!("settings-ai-provider-{id}"));
        assert!(consent_open(vcx), "{id}: Anthropic's consent is not theirs");
        answer(vcx, false);
        assert_eq!(live(vcx).ai.provider, AiProvider::Ollama);
        click(vcx, &format!("settings-ai-provider-{id}"));
        answer(vcx, true);
        let ai = live(vcx).ai;
        assert_eq!(ai.provider, provider);
        assert!(ai.cloud_consent.iter().any(|c| c == id));
        assert_eq!(ai.endpoint, provider.default_endpoint());
        click(vcx, "settings-ai-provider-ollama");
        reload(vcx);
    }
    assert_eq!(
        live(vcx).ai.cloud_consent,
        ["anthropic", "openai", "google"]
    );
}

#[gpui::test]
fn each_cloud_key_goes_only_to_its_own_host(cx: &mut TestAppContext) {
    let fake = Fake::new(Ok(vec!["m"]));
    let (_dir, paths) = setup(
        cx,
        Some(
            r#"{"ai":{"enabled":true,"provider":"openai","model":"m",
                "cloud_consent":["anthropic","openai","google"]}}"#,
        ),
        &fake,
    );
    let (_view, vcx) = open(cx, &paths);
    assert!(drawn(vcx, "settings-ai-embeddings"), "OpenAI embeds");
    type_key(vcx, "sk-openai-test");
    assert_eq!(stored(vcx, "ai/openai").as_deref(), Some("sk-openai-test"));
    click(vcx, "settings-ai-test");
    assert_eq!(
        fake.last(),
        (
            "https://api.openai.com/v1".into(),
            Some("sk-openai-test".into())
        )
    );

    click(vcx, "settings-ai-provider-google");
    reload(vcx);
    assert!(drawn(vcx, "settings-ai-embeddings"), "Gemini embeds");
    click(vcx, "settings-ai-test");
    assert_eq!(
        fake.last(),
        (
            "https://generativelanguage.googleapis.com/v1beta".into(),
            None
        ),
        "the OpenAI key never goes to Google"
    );
    type_key(vcx, "AIza-test");
    assert_eq!(stored(vcx, "ai/google").as_deref(), Some("AIza-test"));
    click(vcx, "settings-ai-test");
    assert_eq!(fake.last().1.as_deref(), Some("AIza-test"));

    click(vcx, "settings-ai-provider-anthropic");
    reload(vcx);
    click(vcx, "settings-ai-test");
    assert_eq!(fake.last(), ("https://api.anthropic.com/v1".into(), None));
}

const ANTHROPIC: &str = r#"{"ai":{"enabled":true,"provider":"anthropic","cloud_consent":["anthropic"],"endpoint":"https://llm.example.com/v1"}}"#;

#[gpui::test]
fn the_anthropic_key_goes_only_to_the_official_host(cx: &mut TestAppContext) {
    let fake = Fake::new(Ok(vec!["claude-haiku-4-5"]));
    let (_dir, paths) = setup(cx, Some(ANTHROPIC), &fake);
    let (_view, vcx) = open(cx, &paths);
    // The endpoint is fixed: no field, and a hand-edited one is ignored.
    assert!(!drawn(vcx, "settings-ai-endpoint"));
    assert!(drawn(vcx, "settings-ai-key"));
    assert_eq!(fake.last(), (OFFICIAL.into(), None));

    type_key(vcx, "sk-ant-test");
    assert_eq!(stored(vcx, "ai/anthropic").as_deref(), Some("sk-ant-test"));
    let file = std::fs::read_to_string(&paths.settings).unwrap_or_default();
    assert!(!file.contains("sk-ant"), "never in settings.json");
    click(vcx, "settings-ai-test");
    assert_eq!(fake.last(), (OFFICIAL.into(), Some("sk-ant-test".into())));

    // A local server never gets the Anthropic key.
    click(vcx, "settings-ai-provider-ollama");
    reload(vcx);
    click(vcx, "settings-ai-test");
    assert_eq!(fake.last(), ("http://localhost:11434".into(), None));
}

#[gpui::test]
fn a_cloud_provider_without_consent_is_never_asked(cx: &mut TestAppContext) {
    let fake = Fake::new(Ok(vec!["claude-haiku-4-5"]));
    let (_dir, paths) = setup(
        cx,
        Some(r#"{"ai":{"enabled":true,"provider":"anthropic"}}"#),
        &fake,
    );
    let (_view, vcx) = open(cx, &paths);
    click(vcx, "settings-ai-test");
    // It reads as Ollama: the page asks the local server, never Anthropic.
    assert_eq!(live(vcx).ai.provider, AiProvider::Ollama);
    assert!(
        fake.endpoints
            .lock()
            .unwrap()
            .iter()
            .all(|e| e == "http://localhost:11434")
    );
}

#[test]
fn cloud_keys_are_named_by_provider() {
    let s = settings::AiSettings {
        provider: AiProvider::Anthropic,
        endpoint: "https://llm.example.com/v1".into(),
        ..Default::default()
    };
    assert_eq!(
        parla::ai_backend::key_name(&s).as_deref(),
        Some("ai/anthropic")
    );
    assert_eq!(parla::ai_backend::config(&s).endpoint, OFFICIAL);
    assert_eq!(
        parla::ai_backend::config(&s).backend,
        ai::Backend::Anthropic
    );
    for (provider, name, backend) in [
        (AiProvider::OpenAi, "ai/openai", ai::Backend::OpenAi),
        (AiProvider::Google, "ai/google", ai::Backend::Google),
    ] {
        let s = settings::AiSettings {
            provider,
            endpoint: "https://llm.example.com/v1".into(),
            ..Default::default()
        };
        assert_eq!(parla::ai_backend::key_name(&s).as_deref(), Some(name));
        assert_eq!(
            parla::ai_backend::config(&s).endpoint,
            provider.default_endpoint()
        );
        assert_eq!(parla::ai_backend::config(&s).backend, backend);
    }
}

#[test]
fn the_semantic_search_change_names_its_key() {
    let c = AiChange::SemanticSearch(true);
    assert_eq!(
        (c.path().join("."), c.raw_json()),
        ("ai.semantic_search".into(), "true".into())
    );
}

#[gpui::test]
fn semantic_search_needs_an_embeddings_model(cx: &mut TestAppContext) {
    let fake = Fake::new(Ok(vec!["llama3.1:latest"]));
    let (_dir, paths) = setup(
        cx,
        Some(r#"{"ai":{"enabled":true,"model":"llama3.1:latest"}}"#),
        &fake,
    );
    let (_view, vcx) = open(cx, &paths);
    click(vcx, "settings-ai-semantic");
    reload(vcx);
    assert!(!live(vcx).ai.semantic_search, "no embeddings model: off");
}

#[gpui::test]
fn semantic_search_turns_on_and_the_table_pauses_and_removes(cx: &mut TestAppContext) {
    use parla::semantic_index::{self, IndexState, SemanticIndexer, WorkspaceIndex};
    let fake = Fake::new(Ok(vec!["llama3.1:latest"]));
    let (_dir, paths) = setup(
        cx,
        Some(
            r#"{"ai":{"enabled":true,"model":"llama3.1:latest","opted_in":["fake/W1"],"embeddings_model":"nomic-embed-text"}}"#,
        ),
        &fake,
    );
    let ws = settings::WorkspaceKey::new("fake", "W1");
    cx.update(|cx| {
        semantic_index::pin_rows(
            vec![WorkspaceIndex {
                workspace: ws.clone(),
                name: "Northwind".into(),
                stats: store::VectorStats {
                    indexed: 0,
                    total: 40,
                    bytes: 0,
                },
                state: IndexState::Indexing,
            }],
            cx,
        )
    });
    let (_view, vcx) = open(cx, &paths);
    assert!(
        !drawn(vcx, "settings-ai-index"),
        "no table while off and empty"
    );
    click(vcx, "settings-ai-semantic");
    reload(vcx);
    assert!(live(vcx).ai.semantic_search);
    assert!(drawn(vcx, "settings-ai-index-row-0"));
    click(vcx, "settings-ai-index-pause-0");
    assert!(vcx.update(|_, cx| cx.global::<SemanticIndexer>().is_paused(&ws)));
    click(vcx, "settings-ai-index-pause-0");
    assert!(!vcx.update(|_, cx| cx.global::<SemanticIndexer>().is_paused(&ws)));
    click(vcx, "settings-ai-index-remove-0");
    assert!(
        vcx.update(|_, cx| cx.global::<SemanticIndexer>().is_paused(&ws)),
        "Remove index pauses the workspace"
    );
}

#[gpui::test]
fn removing_the_index_shows_removing_and_offers_no_other_button(cx: &mut TestAppContext) {
    use parla::semantic_index::{self, IndexState, SemanticIndexer, SemanticStore, WorkspaceIndex};
    let fake = Fake::new(Ok(vec!["llama3.1:latest"]));
    let (_dir, paths) = setup(
        cx,
        Some(
            r#"{"ai":{"enabled":true,"model":"llama3.1:latest","opted_in":["fake/W1"],"embeddings_model":"nomic-embed-text","semantic_search":true}}"#,
        ),
        &fake,
    );
    let ws = settings::WorkspaceKey::new("fake", "W1");
    let slow = HeldClear::new();
    let index = Arc::new(slow.clone());
    cx.update(|cx| {
        cx.set_global(SemanticStore {
            index,
            store: Arc::new(store::MemoryStore::default()),
        });
        semantic_index::pin_rows(
            vec![WorkspaceIndex {
                workspace: ws.clone(),
                name: "Northwind".into(),
                stats: store::VectorStats {
                    indexed: 3,
                    total: 40,
                    bytes: 64,
                },
                state: IndexState::Indexing,
            }],
            cx,
        );
    });
    let (_view, vcx) = open(cx, &paths);
    assert!(
        drawn(vcx, "settings-ai-index-remove-0"),
        "the row starts with Remove index"
    );
    click(vcx, "settings-ai-index-remove-0");
    let state = vcx.update(|_, cx| {
        cx.global::<SemanticIndexer>()
            .table_rows()
            .into_iter()
            .find(|r| r.workspace == ws)
            .map(|r| format!("{:?}", r.state))
    });
    assert_eq!(
        state.as_deref(),
        Some("Removing"),
        "the row says it is removing"
    );
    assert!(
        !drawn(vcx, "settings-ai-index-pause-0"),
        "no Pause or Resume while removing"
    );
    assert!(
        !drawn(vcx, "settings-ai-index-remove-0"),
        "no Remove index while removing"
    );
    assert!(
        drawn(vcx, "settings-ai-index-removing-0"),
        "the live region announces Removing"
    );
    vcx.simulate_accessibility_activation();
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
    let json = vcx
        .update(|window, _| window.debug_a11y_tree_json())
        .expect("accessibility is active");
    let tree: serde_json::Value = serde_json::from_str(&json).unwrap();
    let nodes = tree["nodes"].as_object().expect("nodes");
    assert!(
        nodes
            .values()
            .any(|n| n["aria"]["role"] == "Status" && n["aria"]["label"] == "Removing"),
        "no Status Removing in {tree:#?}"
    );
    slow.release();
    vcx.run_until_parked();
}

#[gpui::test]
fn a_failed_removal_offers_resume(cx: &mut TestAppContext) {
    use parla::semantic_index::{self, IndexState, SemanticIndexer, WorkspaceIndex};
    let fake = Fake::new(Ok(vec!["llama3.1:latest"]));
    let (_dir, paths) = setup(
        cx,
        Some(
            r#"{"ai":{"enabled":true,"model":"llama3.1:latest","opted_in":["fake/W1"],"embeddings_model":"nomic-embed-text","semantic_search":true}}"#,
        ),
        &fake,
    );
    let ws = settings::WorkspaceKey::new("fake", "W1");
    cx.update(|cx| {
        // Remove index paused it before it failed.
        semantic_index::set_paused(&ws, true, cx);
        semantic_index::pin_rows(
            vec![WorkspaceIndex {
                workspace: ws.clone(),
                name: "Northwind".into(),
                stats: store::VectorStats {
                    indexed: 3,
                    total: 40,
                    bytes: 64,
                },
                state: IndexState::RemoveFailed,
            }],
            cx,
        );
    });
    let (_view, vcx) = open(cx, &paths);
    click(vcx, "settings-ai-index-pause-0");
    assert!(
        !vcx.update(|_, cx| cx.global::<SemanticIndexer>().is_paused(&ws)),
        "the button resumes"
    );
}

#[test]
fn the_removal_error_uses_the_buttons_verb() {
    for (code, verb, failed) in [
        ("es", "Eliminar", "eliminar"),
        ("ca", "Elimina", "eliminar"),
    ] {
        let l = crate::support::localizer(code, &[components::catalog(), parla::catalog()]);
        let button = l
            .format("parla", "settings-ai-index-remove", None)
            .into_owned();
        let error = l
            .format("parla", "settings-ai-index-remove-failed", None)
            .into_owned();
        assert!(button.starts_with(verb), "{button}");
        assert!(error.contains(failed), "{error}");
    }
}

#[gpui::test]
fn a_cloud_provider_says_every_indexed_message_is_sent(cx: &mut TestAppContext) {
    let fake = Fake::new(Ok(vec!["gpt-4.1-mini"]));
    let (_dir, paths) = setup(
        cx,
        Some(
            r#"{"ai":{"enabled":true,"provider":"openai","cloud_consent":["openai"],
                "model":"gpt-4.1-mini","embeddings_model":"text-embedding-3-small"}}"#,
        ),
        &fake,
    );
    let (_view, vcx) = open(cx, &paths);
    assert!(drawn(vcx, "settings-ai-semantic-cloud"));
}

#[gpui::test]
fn a_workspace_is_opted_in_and_the_dm_switch_turns_off(cx: &mut TestAppContext) {
    use crate::support::{env_with_parser, workspaces};
    let p = std::sync::Arc::new(domain::test_support::FakeProvider::new(
        "w1",
        domain::test_support::uid("u1"),
    ));
    let e = env_with_parser(cx, "{}", vec![p], None);
    let w = workspaces(cx, &e);
    let fake = Fake::new(Ok(vec!["llama3.1:latest"]));
    let (_dir, paths) = setup(cx, Some(r#"{"ai":{"enabled":true}}"#), &fake);
    cx.update(|cx| cx.set_global(parla::workspaces::WorkspacesHandle(w)));
    let key = cx.update(|cx| {
        let h = cx.global::<parla::workspaces::WorkspacesHandle>().0.clone();
        h.read(cx).accounts()[0].key.to_string()
    });
    let (_view, vcx) = open(cx, &paths);

    click(vcx, &format!("settings-ai-opt-{key}"));
    reload(vcx);
    assert_eq!(live(vcx).ai.opted_in, std::slice::from_ref(&key));

    assert!(live(vcx).ai.never_send_dms);
    click(vcx, "settings-ai-never-dms");
    reload(vcx);
    assert!(!live(vcx).ai.never_send_dms);

    click(vcx, &format!("settings-ai-opt-{key}"));
    reload(vcx);
    assert!(live(vcx).ai.opted_in.is_empty());
}
