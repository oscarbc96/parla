//! The single-workspace catch-up: opened by its action, it asks the model
//! for a summary of each unread conversation (bounded), streams the answers
//! in, marks conversations read, cancels its requests when it closes and
//! shows the provider error card when AI is off or the model server fails.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ai::{AiClient, AiError, ChatRequest, Model, Role, Tokens};
use components::ai_problem::AiProblem;
use components::catch_up::{CatchUp, CatchUpStatus, CatchUpTopics, SummaryState};
use domain::test_support::{Call, FakeFactory, FakeProvider, cid, conv, member, msg, ts, uid};
use futures::FutureExt as _;
use futures::StreamExt as _;
use futures::future::BoxFuture;
use gpui::{BorrowAppContext as _, TestAppContext};
use parla::ai_backend::AiClients;
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use parla::secret_store::{AppSecrets, MemoryKeychain};
use settings::ConfigPaths;
use store::{MemoryStore, Store};

const AI_ON: &str = r#"{ "locale": "en", "ai": { "enabled": true, "model": "llama3.1", "opted_in": ["fake/w1"] } }"#;

#[derive(Clone, Copy)]
enum Mode {
    /// Answers each conversation with two bullets naming it, and the topics.
    Answer,
    /// Every chat fails with this error.
    Fail(fn() -> AiError),
    /// The answer never ends (to see it cancelled).
    Hang,
}

/// A scripted model server: records every chat request and counts the
/// answer streams that were dropped before they ended.
#[derive(Clone)]
struct Fake {
    mode: Arc<Mutex<Mode>>,
    requests: Arc<Mutex<Vec<ChatRequest>>>,
    dropped: Arc<AtomicUsize>,
    clients: Arc<AtomicUsize>,
    /// The API key each client was made with.
    keys: Arc<Mutex<Vec<Option<String>>>>,
    /// Holds the next answer until the sender fires.
    hold: Arc<Mutex<Option<futures::channel::oneshot::Receiver<()>>>>,
}

impl Fake {
    fn new(mode: Mode) -> Self {
        Self {
            mode: Arc::new(Mutex::new(mode)),
            requests: Arc::new(Mutex::new(Vec::new())),
            dropped: Arc::new(AtomicUsize::new(0)),
            clients: Arc::new(AtomicUsize::new(0)),
            keys: Arc::new(Mutex::new(Vec::new())),
            hold: Arc::default(),
        }
    }
    fn requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().unwrap().clone()
    }
}

/// Counts its drop while the stream has not finished.
struct DropGuard(Arc<AtomicUsize>);

impl Drop for DropGuard {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn user_text(r: &ChatRequest) -> String {
    r.messages
        .iter()
        .filter(|m| m.role == Role::User)
        .map(|m| m.content.clone())
        .collect()
}

impl AiClient for Fake {
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<Model>, AiError>> {
        async { Ok(vec![]) }.boxed()
    }
    fn chat(&self, request: ChatRequest) -> BoxFuture<'_, Result<Tokens, AiError>> {
        let text = user_text(&request);
        self.requests.lock().unwrap().push(request);
        let mode = *self.mode.lock().unwrap();
        let dropped = self.dropped.clone();
        let hold = self.hold.lock().unwrap().take();
        async move {
            if let Some(h) = hold {
                let _ = h.await;
            }
            match mode {
                Mode::Fail(e) => Err(e()),
                Mode::Hang => {
                    let guard = DropGuard(dropped);
                    let s = futures::stream::pending::<Result<String, AiError>>().map(move |t| {
                        let _ = &guard;
                        t
                    });
                    Ok(s.boxed())
                }
                Mode::Answer => {
                    let answer = if text.contains("(2 messages)") || text.contains("messages)") {
                        "Launch plan | 3\nRelease notes | 1\n".to_string()
                    } else {
                        let name = text.lines().next().unwrap_or_default().to_string();
                        format!("- First point of {name}\n- Second point of {name}\n")
                    };
                    // Token by token, as a server streams them.
                    let tokens: Vec<Result<String, AiError>> = answer
                        .split_inclusive(' ')
                        .map(|t| Ok(t.to_string()))
                        .collect();
                    Ok(futures::stream::iter(tokens).boxed())
                }
            }
        }
        .boxed()
    }
    fn embed(&self, _: &str, _: Vec<String>) -> BoxFuture<'_, Result<Vec<Vec<f32>>, AiError>> {
        async { Err(AiError::BadResponse) }.boxed()
    }
}

fn init(cx: &mut TestAppContext, settings: &str, fake: &Fake) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    std::fs::write(&paths.settings, settings).unwrap();
    let fake = fake.clone();
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        cx.set_global(AppSecrets::new(Arc::new(MemoryKeychain::new())));
        cx.set_global(AiClients::new(move |config| {
            fake.clients.fetch_add(1, Ordering::SeqCst);
            fake.keys
                .lock()
                .unwrap()
                .push(config.api_key.as_ref().map(|k| k.to_string()));
            Ok(Arc::new(fake.clone()) as Arc<dyn AiClient>)
        }));
    });
    dir
}

/// `general` (2 unread, one mentions me), `random` (1 unread) and `quiet`
/// (read). No conversation is open, so the messages come from the provider.
fn provider() -> Arc<FakeProvider> {
    let p = Arc::new(FakeProvider::new("w1", uid("u1")));
    p.add_member(member("u1", "Me"));
    p.add_member(member("u2", "Bob"));
    let mut general = conv("C1", "general");
    general.unread = true;
    general.mentions = 1;
    general.last_read = Some(ts("1700000000.000000"));
    general.latest = Some(ts("1700000200.000000"));
    p.add_conversation(general);
    let mut random = conv("C2", "random");
    random.unread = true;
    random.last_read = Some(ts("1700000000.000000"));
    random.latest = Some(ts("1700000300.000000"));
    p.add_conversation(random);
    p.add_conversation(conv("C3", "quiet"));
    p.add_message(msg("C1", "1700000100.000000", "we ship on friday"));
    let mut ask = msg("C1", "1700000200.000000", "can you check the notes");
    ask.mentions = Arc::from([domain::Mention::User(uid("u1"))]);
    p.add_message(ask);
    p.add_message(msg("C2", "1700000300.000000", "lunch at noon"));
    p.add_message(msg("C3", "1699999999.000000", "old news"));
    p
}

type View<'a> = (gpui::Entity<RootView>, &'a mut gpui::VisualTestContext);

fn window(cx: &mut TestAppContext, p: Arc<FakeProvider>) -> View<'_> {
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    (view, vcx)
}

fn open(view: &gpui::Entity<RootView>, cx: &mut gpui::VisualTestContext) {
    cx.dispatch_action(CatchUp);
    cx.run_until_parked();
    assert!(
        view.read_with(cx, |v, cx| v.catch_up_view(cx).is_some()),
        "the action opens the catch-up"
    );
}

fn status(view: &gpui::Entity<RootView>, cx: &mut gpui::VisualTestContext) -> CatchUpStatus {
    view.read_with(cx, |v, cx| {
        v.catch_up_view(cx).unwrap().read(cx).data().status.clone()
    })
}

#[gpui::test]
async fn summaries_appear_per_channel_with_topics(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Answer);
    let _dir = init(cx, AI_ON, &fake);
    let (view, cx) = window(cx, provider());
    open(&view, cx);
    assert_eq!(status(&view, cx), CatchUpStatus::Ready);
    let data = view.read_with(cx, |v, cx| {
        v.catch_up_view(cx).unwrap().read(cx).data().clone()
    });
    let names: Vec<&str> = data.channels.iter().map(|c| &*c.label).collect();
    assert_eq!(
        names,
        ["general", "random"],
        "mentions first; read ones left out"
    );
    assert_eq!(data.channels[0].messages, 2);
    assert_eq!(data.channels[1].messages, 1);
    for c in &data.channels {
        assert_eq!(c.state, SummaryState::Done);
        assert_eq!(c.bullets.len(), 2, "{c:?}");
        assert!(c.bullets[0].starts_with("First point of"), "{c:?}");
        assert!(c.bullets[0].contains(&*c.label), "{c:?}");
    }
    assert_eq!(
        data.topics,
        CatchUpTopics::Ready(vec![("Launch plan".into(), 3), ("Release notes".into(), 1)])
    );
    assert_eq!(data.model.as_deref(), Some("llama3.1"));
    assert!(data.local);
    // Bob mentioned me in general.
    assert_eq!(data.people.len(), 1);
    assert_eq!(&*data.people[0].name, "Bob");
    // Two summaries and one topics call, each with the workspace's own text.
    let reqs = fake.requests();
    assert_eq!(reqs.len(), 3);
    assert!(reqs.iter().all(|r| r.model == "llama3.1"));
    assert!(user_text(&reqs[0]).contains("we ship on friday"));
    assert!(user_text(&reqs[0]).contains("Bob"));
    assert!(
        !user_text(&reqs[0]).contains("lunch"),
        "one conversation per request"
    );
    assert!(
        reqs.iter().all(|r| !user_text(r).contains("old news")),
        "read messages stay out"
    );
}

#[gpui::test]
async fn mark_read_marks_the_conversation_and_drops_its_card(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Answer);
    let _dir = init(cx, AI_ON, &fake);
    let p = provider();
    let (view, cx) = window(cx, p.clone());
    open(&view, cx);
    let v = view.read_with(cx, |v, cx| v.catch_up_view(cx).cloned().unwrap());
    v.update(cx, |v, cx| v.mark_read(&cid("C2"), cx));
    cx.run_until_parked();
    assert!(p.calls().iter().any(|c| matches!(c,
        Call::MarkRead { conversation, ts: t } if *conversation == cid("C2") && *t == ts("1700000300.000000"))));
    let names: Vec<String> = v.read_with(cx, |v, _| {
        v.data()
            .channels
            .iter()
            .map(|c| c.label.to_string())
            .collect()
    });
    assert_eq!(names, ["general"]);
    // Mark all read takes the rest.
    v.update(cx, |v, cx| v.mark_all_read(cx));
    cx.run_until_parked();
    assert!(p.calls().iter().any(|c| matches!(c,
        Call::MarkRead { conversation, ts: t } if *conversation == cid("C1") && *t == ts("1700000200.000000"))));
    assert!(v.read_with(cx, |v, _| v.data().channels.is_empty()));
}

#[gpui::test]
async fn closing_cancels_the_request_in_flight(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Hang);
    let _dir = init(cx, AI_ON, &fake);
    let (view, cx) = window(cx, provider());
    open(&view, cx);
    assert_eq!(fake.requests().len(), 1, "one conversation at a time");
    assert_eq!(fake.dropped.load(Ordering::SeqCst), 0);
    assert_eq!(status(&view, cx), CatchUpStatus::Generating);
    cx.dispatch_action(CatchUp);
    cx.run_until_parked();
    assert!(
        view.read_with(cx, |v, cx| v.catch_up_view(cx).is_none()),
        "asking again closes it"
    );
    assert_eq!(
        fake.dropped.load(Ordering::SeqCst),
        1,
        "the answer stream is dropped"
    );
    assert_eq!(fake.requests().len(), 1, "nothing more is asked");
}

#[gpui::test]
async fn ai_off_shows_the_card_and_sends_nothing(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Answer);
    let _dir = init(cx, r#"{ "locale": "en" }"#, &fake);
    let (view, cx) = window(cx, provider());
    open(&view, cx);
    assert_eq!(status(&view, cx), CatchUpStatus::Problem(AiProblem::Off));
    assert_eq!(
        fake.clients.load(Ordering::SeqCst),
        0,
        "no client is even made"
    );
    assert!(fake.requests().is_empty());
    // The conversations are still listed, to open or mark read.
    let n = view.read_with(cx, |v, cx| {
        v.catch_up_view(cx).unwrap().read(cx).data().channels.len()
    });
    assert_eq!(n, 2);
}

#[gpui::test]
async fn no_model_shows_the_card(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Answer);
    let _dir = init(
        cx,
        r#"{ "locale": "en", "ai": { "enabled": true } }"#,
        &fake,
    );
    let (view, cx) = window(cx, provider());
    open(&view, cx);
    assert_eq!(
        status(&view, cx),
        CatchUpStatus::Problem(AiProblem::NoModel)
    );
    assert!(fake.requests().is_empty());
}

#[gpui::test]
async fn a_cloud_provider_without_consent_is_the_no_model_state(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Answer);
    let _dir = init(
        cx,
        r#"{ "locale": "en", "ai": { "enabled": true, "provider": "anthropic",
            "model": "claude-haiku-4-5" } }"#,
        &fake,
    );
    let (view, cx) = window(cx, provider());
    open(&view, cx);
    assert_eq!(
        status(&view, cx),
        CatchUpStatus::Problem(AiProblem::NoModel)
    );
    assert_eq!(fake.clients.load(Ordering::SeqCst), 0);
    assert!(fake.requests().is_empty());
}

#[gpui::test]
async fn provider_errors_show_the_card(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Fail(|| AiError::NotReachable));
    let _dir = init(cx, AI_ON, &fake);
    let (view, cx) = window(cx, provider());
    open(&view, cx);
    assert_eq!(
        status(&view, cx),
        CatchUpStatus::Problem(AiProblem::NotReachable {
            provider: "Ollama".into(),
            endpoint: "localhost:11434".into(),
        })
    );
    assert_eq!(fake.requests().len(), 1, "stops at the first failure");
    // Retry with the model missing: the card offers the pull command.
    *fake.mode.lock().unwrap() = Mode::Fail(|| AiError::ModelNotInstalled {
        model: "llama3.1".into(),
    });
    let v = view.read_with(cx, |v, cx| v.catch_up_view(cx).cloned().unwrap());
    v.update(cx, |v, cx| v.regenerate(cx));
    cx.run_until_parked();
    assert_eq!(
        status(&view, cx),
        CatchUpStatus::Problem(AiProblem::ModelNotInstalled {
            model: "llama3.1".into(),
            install_command: Some("ollama pull llama3.1".into()),
        })
    );
    // Then the server answers: Regenerate fills the summaries.
    *fake.mode.lock().unwrap() = Mode::Answer;
    v.update(cx, |v, cx| v.regenerate(cx));
    cx.run_until_parked();
    assert_eq!(status(&view, cx), CatchUpStatus::Ready);
}

#[gpui::test]
async fn requests_are_bounded(cx: &mut TestAppContext) {
    use parla::catch_up::{MAX_CHANNELS, MAX_MESSAGES, MAX_PROMPT_CHARS};
    let fake = Fake::new(Mode::Answer);
    let _dir = init(cx, AI_ON, &fake);
    let p = Arc::new(FakeProvider::new("w1", uid("u1")));
    p.add_member(member("u2", "Bob"));
    let long = "word ".repeat(400);
    for i in 0..(MAX_CHANNELS + 2) {
        let id = format!("C{i}");
        let mut c = conv(&id, &format!("chan{i}"));
        c.unread = true;
        c.last_read = Some(ts("1700000000.000000"));
        c.latest = Some(ts(&format!("{}.000000", 1700000000 + MAX_MESSAGES + 10)));
        p.add_conversation(c);
        for n in 1..=(MAX_MESSAGES + 10) {
            p.add_message(msg(&id, &format!("{}.000000", 1700000000 + n), &long));
        }
    }
    let (view, cx) = window(cx, p);
    open(&view, cx);
    assert_eq!(status(&view, cx), CatchUpStatus::Ready);
    let data = view.read_with(cx, |v, cx| {
        v.catch_up_view(cx).unwrap().read(cx).data().clone()
    });
    assert_eq!(data.channels.len(), MAX_CHANNELS);
    let reqs = fake.requests();
    assert_eq!(
        reqs.len(),
        MAX_CHANNELS + 1,
        "one per conversation plus topics"
    );
    for r in &reqs {
        let text = user_text(r);
        assert!(text.chars().count() <= MAX_PROMPT_CHARS, "{}", text.len());
        assert!(text.lines().count() <= MAX_MESSAGES + 2);
    }
    assert!(
        data.channels
            .iter()
            .all(|c| c.messages as usize <= MAX_MESSAGES)
    );
}

/// Saves `key` where the AI page keeps the key of `settings`' server.
fn save_key(cx: &mut TestAppContext, endpoint: &str, key: &str) {
    let s = settings::AiSettings {
        provider: settings::AiProvider::OpenAiCompatible,
        endpoint: endpoint.into(),
        ..Default::default()
    };
    let name = parla::ai_backend::key_name(&s).expect("an OpenAI-compatible server takes a key");
    let secrets = cx.update(|cx| cx.global::<AppSecrets>().clone());
    futures::executor::block_on(secrets.set(&name, domain::SecretText::new(key))).unwrap();
}

#[gpui::test]
async fn an_openai_compatible_server_gets_its_saved_key(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Answer);
    let _dir = init(
        cx,
        r#"{ "locale": "en", "ai": { "enabled": true, "provider": "openai_compatible", "opted_in": ["fake/w1"],
            "endpoint": "http://localhost:8080/v1", "model": "qwen" } }"#,
        &fake,
    );
    save_key(cx, "http://localhost:8080/v1", "sk-local-test");
    let (view, cx) = window(cx, provider());
    open(&view, cx);
    assert_eq!(status(&view, cx), CatchUpStatus::Ready);
    assert_eq!(
        fake.keys.lock().unwrap().as_slice(),
        [Some("sk-local-test".to_string())]
    );
}

#[gpui::test]
async fn google_gets_its_own_key_and_the_chip_names_google(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Answer);
    let _dir = init(
        cx,
        r#"{ "locale": "en", "ai": { "enabled": true, "opted_in": ["fake/w1"], "provider": "google",
            "cloud_consent": ["google"], "model": "gemini-2.5-flash" } }"#,
        &fake,
    );
    let secrets = cx.update(|cx| cx.global::<AppSecrets>().clone());
    for (name, key) in [("ai/google", "AIza-test"), ("ai/anthropic", "sk-ant-test")] {
        futures::executor::block_on(secrets.set(name, domain::SecretText::new(key))).unwrap();
    }
    let (view, cx) = window(cx, provider());
    open(&view, cx);
    assert_eq!(status(&view, cx), CatchUpStatus::Ready);
    let data = view.read_with(cx, |v, cx| {
        v.catch_up_view(cx).unwrap().read(cx).data().clone()
    });
    assert!(!data.local);
    assert_eq!(data.company.as_deref(), Some("Google"));
    assert!(
        fake.keys
            .lock()
            .unwrap()
            .iter()
            .all(|k| k.as_deref() == Some("AIza-test"))
    );
}

#[gpui::test]
async fn anthropic_gets_its_key_and_the_chip_names_the_company(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Answer);
    let _dir = init(
        cx,
        r#"{ "locale": "en", "ai": { "enabled": true, "opted_in": ["fake/w1"], "provider": "anthropic",
            "cloud_consent": ["anthropic"], "model": "claude-haiku-4-5" } }"#,
        &fake,
    );
    let secrets = cx.update(|cx| cx.global::<AppSecrets>().clone());
    futures::executor::block_on(
        secrets.set("ai/anthropic", domain::SecretText::new("sk-ant-test")),
    )
    .unwrap();
    let (view, cx) = window(cx, provider());
    open(&view, cx);
    assert_eq!(status(&view, cx), CatchUpStatus::Ready);
    let data = view.read_with(cx, |v, cx| {
        v.catch_up_view(cx).unwrap().read(cx).data().clone()
    });
    assert_eq!(data.model.as_deref(), Some("claude-haiku-4-5"));
    assert!(!data.local, "Anthropic is Remote");
    assert_eq!(data.company.as_deref(), Some("Anthropic"));
    assert!(
        fake.keys
            .lock()
            .unwrap()
            .iter()
            .all(|k| k.as_deref() == Some("sk-ant-test"))
    );
}

#[gpui::test]
async fn ollama_gets_no_key(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Answer);
    let _dir = init(cx, AI_ON, &fake);
    // A key saved for the same address under the other provider stays put.
    save_key(cx, "http://localhost:11434", "sk-not-for-ollama");
    let (view, cx) = window(cx, provider());
    open(&view, cx);
    assert_eq!(status(&view, cx), CatchUpStatus::Ready);
    assert_eq!(fake.keys.lock().unwrap().as_slice(), [None]);
}

const REMOTE: &str = r#"{ "locale": "en", "ai": { "enabled": true, "provider": "openai",
    "model": "gpt", "cloud_consent": ["openai"], "opted_in": ["fake/w1"] } }"#;

/// `provider()` plus an unread direct message and an unread group message.
fn provider_with_dms() -> Arc<FakeProvider> {
    let p = provider();
    for (id, kind, text) in [
        (
            "D1",
            domain::ConversationKind::Direct,
            "dm: the pin is 4321",
        ),
        ("G1", domain::ConversationKind::Group, "group: salary talk"),
    ] {
        let mut c = conv(id, "bob");
        c.kind = kind;
        c.unread = true;
        c.last_read = Some(ts("1700000000.000000"));
        c.latest = Some(ts("1700000400.000000"));
        p.add_conversation(c);
        p.add_message(msg(id, "1700000400.000000", text));
    }
    p
}

fn sent(fake: &Fake) -> String {
    fake.requests().iter().map(user_text).collect()
}

#[gpui::test]
async fn dm_text_never_reaches_a_remote_provider(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Answer);
    let _dir = init(cx, REMOTE, &fake);
    let (view, cx) = window(cx, provider_with_dms());
    open(&view, cx);
    let all = sent(&fake);
    assert!(all.contains("we ship on friday"), "channels are sent");
    assert!(!all.contains("4321"), "{all}");
    assert!(!all.contains("salary"), "{all}");
}

#[gpui::test]
async fn a_local_provider_still_reads_dms(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Answer);
    let _dir = init(cx, AI_ON, &fake);
    let (view, cx) = window(cx, provider_with_dms());
    open(&view, cx);
    assert!(sent(&fake).contains("4321"));
}

#[gpui::test]
async fn with_the_switch_off_a_remote_provider_reads_dms(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Answer);
    let settings = REMOTE.replace(r#""opted_in""#, r#""never_send_dms": false, "opted_in""#);
    let _dir = init(cx, &settings, &fake);
    let (view, cx) = window(cx, provider_with_dms());
    open(&view, cx);
    assert!(sent(&fake).contains("4321"));
}

#[gpui::test]
async fn a_workspace_that_did_not_opt_in_sends_nothing(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Answer);
    let _dir = init(
        cx,
        r#"{ "locale": "en", "ai": { "enabled": true, "model": "llama3.1", "opted_in": ["fake/w2"] } }"#,
        &fake,
    );
    let (view, cx) = window(cx, provider());
    open(&view, cx);
    assert_eq!(
        status(&view, cx),
        CatchUpStatus::Problem(AiProblem::NotOptedIn)
    );
    assert_eq!(fake.clients.load(Ordering::SeqCst), 0);
    assert!(fake.requests().is_empty());
}

/// Rewrites `settings.json` and reloads it, as the Settings window does.
fn change(dir: &tempfile::TempDir, cx: &mut gpui::VisualTestContext, settings: &str) {
    std::fs::write(&ConfigPaths::at(dir.path()).settings, settings).unwrap();
    cx.update(|_, cx| cx.update_global::<settings::SettingsStore, _>(|s, _| s.reload()));
    cx.run_until_parked();
}

/// Opens the catch-up, changes the settings while the first request is in
/// flight and lets it answer.
fn change_mid_run(
    cx: &mut TestAppContext,
    p: Arc<FakeProvider>,
    before: &str,
    after: &str,
    then: impl FnOnce(&Fake, gpui::Entity<RootView>, &mut gpui::VisualTestContext),
) {
    let fake = Fake::new(Mode::Answer);
    let dir = init(cx, before, &fake);
    let (release, hold) = futures::channel::oneshot::channel();
    *fake.hold.lock().unwrap() = Some(hold);
    let (view, cx) = window(cx, p);
    open(&view, cx);
    assert_eq!(fake.requests().len(), 1);
    change(&dir, cx, after);
    release.send(()).unwrap();
    cx.run_until_parked();
    then(&fake, view, cx);
}

fn fetched(p: &FakeProvider) -> usize {
    p.calls()
        .iter()
        .filter(|c| matches!(c, Call::HistoryBetween { .. }))
        .count()
}

#[gpui::test]
async fn turning_ai_off_mid_run_sends_and_fetches_nothing_more(cx: &mut TestAppContext) {
    let p = provider();
    let calls = p.clone();
    let off = AI_ON.replace("\"enabled\": true", "\"enabled\": false");
    change_mid_run(cx, p, AI_ON, &off, |fake, view, cx| {
        assert_eq!(fake.requests().len(), 1);
        assert_eq!(fetched(&calls), 1);
        assert_eq!(status(&view, cx), CatchUpStatus::Problem(AiProblem::Off));
    });
}

#[gpui::test]
async fn opting_out_mid_run_sends_and_fetches_nothing_more(cx: &mut TestAppContext) {
    let p = provider();
    let calls = p.clone();
    let out = AI_ON.replace("[\"fake/w1\"]", "[]");
    change_mid_run(cx, p, AI_ON, &out, |fake, view, cx| {
        assert_eq!(fake.requests().len(), 1);
        assert_eq!(fetched(&calls), 1);
        assert_eq!(
            status(&view, cx),
            CatchUpStatus::Problem(AiProblem::NotOptedIn)
        );
    });
}

#[gpui::test]
async fn moving_to_a_remote_server_mid_run_sends_and_fetches_nothing_more(cx: &mut TestAppContext) {
    let p = provider();
    let calls = p.clone();
    let remote = AI_ON.replace(
        "\"enabled\": true",
        "\"enabled\": true, \"endpoint\": \"http://models.example.com:11434\"",
    );
    change_mid_run(cx, p, AI_ON, &remote, |fake, view, cx| {
        assert_eq!(fake.requests().len(), 1);
        assert_eq!(fetched(&calls), 1);
        assert_eq!(status(&view, cx), CatchUpStatus::Ready);
    });
}

#[gpui::test]
async fn the_dm_switch_turned_on_mid_run_keeps_the_dm_back(cx: &mut TestAppContext) {
    let p = provider();
    let mut dm = conv("D1", "bob");
    dm.kind = domain::ConversationKind::Direct;
    dm.unread = true;
    dm.last_read = Some(ts("1700000000.000000"));
    dm.latest = Some(ts("1700000050.000000"));
    p.add_conversation(dm);
    p.add_message(msg("D1", "1700000050.000000", "dm secret"));
    let open_dms = AI_ON.replace(
        "\"enabled\": true",
        "\"enabled\": true, \"endpoint\": \"http://models.example.com:11434\", \"never_send_dms\": false",
    );
    let withheld = open_dms.replace("\"never_send_dms\": false", "\"never_send_dms\": true");
    change_mid_run(cx, p, &open_dms, &withheld, |fake, view, cx| {
        let sent: Vec<String> = fake.requests().iter().map(user_text).collect();
        assert!(sent.iter().all(|t| !t.contains("dm secret")), "{sent:?}");
        assert!(sent.iter().any(|t| t.contains("lunch at noon")), "{sent:?}");
        assert_eq!(status(&view, cx), CatchUpStatus::Ready);
    });
}
