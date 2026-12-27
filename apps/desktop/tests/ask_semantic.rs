//! Semantic search in Ask: while the index builds, Ask shows the progress
//! card instead of the question box; Ask anyway answers with the keyword
//! tools only; once complete `semantic_search` is offered and returns the
//! messages nearest in meaning, cited like the other tools; Pause and
//! Remove index hold a workspace; a cloud provider needs its consent before
//! anything is indexed.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use ai::{
    AiClient, AiError, ChatEvent, ChatRequest, Events, Model, Tokens, ToolCall, ToolChatRequest,
    TurnMessage,
};
use components::ask::{AskEvent, AskState};
use components::index_progress::IndexRowState;
use domain::test_support::{FakeProvider, cid, conv, member, mid, uid};
use domain::{ConversationKind, Message, PersistOp, SecretText};
use futures::FutureExt as _;
use futures::StreamExt as _;
use futures::future::BoxFuture;
use gpui::BorrowAppContext as _;
use gpui::{Entity, TestAppContext, VisualTestContext};
use i18n::LocalePref;
use mcp::test_support::FakeBackend;
use parla::ai_backend::AiClients;
use parla::ask::{AskBackend, AskRoot};
use parla::secret_store::{AppSecrets, MemoryKeychain};
use parla::semantic_index::{self, IndexState, SemanticIndexer, SemanticStore};
use serde_json::{Value, json};
use settings::{ConfigPaths, SettingsStore, WorkspaceKey};
use store::{MemoryStore, Store as _, VectorIndex as _, VectorScope};

fn w() -> WorkspaceKey {
    WorkspaceKey::new("fake", "W1")
}

fn ts(n: u64) -> String {
    format!("{}.000000", 1_700_000_000 + n)
}

/// A model with scripted turns whose embeddings place texts by topic:
/// releases on one axis, food on another. `embed_fails` stands in for an
/// embeddings server that is down.
#[derive(Clone, Default)]
struct Model2 {
    steps: Arc<Mutex<VecDeque<Vec<ChatEvent>>>>,
    seen: Arc<Mutex<Vec<ToolChatRequest>>>,
    embed_fails: Arc<Mutex<bool>>,
    /// Holds the next `embed` call until the sender fires or drops.
    hold: Arc<Mutex<Option<futures::channel::oneshot::Receiver<()>>>>,
    /// The held `embed` call started, and it returned.
    embed_started: Arc<std::sync::atomic::AtomicBool>,
    embed_returned: Arc<std::sync::atomic::AtomicBool>,
    /// Every text sent to `embed`.
    embedded: Arc<Mutex<Vec<String>>>,
}

fn topic(text: &str) -> Vec<f32> {
    let t = text.to_lowercase();
    let release = ["deploy", "release", "rollback", "shipped"]
        .iter()
        .filter(|w| t.contains(*w))
        .count() as f32;
    let food = ["lunch", "pizza", "dinner", "hungry"]
        .iter()
        .filter(|w| t.contains(*w))
        .count() as f32;
    vec![release + 0.01, food + 0.01, 0.1]
}

impl AiClient for Model2 {
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<Model>, AiError>> {
        async { Ok(Vec::new()) }.boxed()
    }
    fn chat(&self, _: ChatRequest) -> BoxFuture<'_, Result<Tokens, AiError>> {
        async { Err(AiError::BadResponse) }.boxed()
    }
    fn embed(&self, _: &str, inputs: Vec<String>) -> BoxFuture<'_, Result<Vec<Vec<f32>>, AiError>> {
        let fail = *self.embed_fails.lock().unwrap();
        let gate = self.hold.lock().unwrap().take();
        let started = self.embed_started.clone();
        let returned = self.embed_returned.clone();
        self.embedded.lock().unwrap().extend(inputs.iter().cloned());
        async move {
            if let Some(gate) = gate {
                started.store(true, std::sync::atomic::Ordering::SeqCst);
                let _ = gate.await;
                returned.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            if fail {
                return Err(AiError::NotReachable);
            }
            Ok(inputs.iter().map(|t| topic(t)).collect())
        }
        .boxed()
    }
    fn chat_with_tools(&self, request: ToolChatRequest) -> BoxFuture<'_, Result<Events, AiError>> {
        self.seen.lock().unwrap().push(request);
        let step = self
            .steps
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| vec![ChatEvent::Token("ok".into())]);
        async move { Ok(futures::stream::iter(step.into_iter().map(Ok)).boxed()) }.boxed()
    }
}

fn texts() -> Vec<(u64, &'static str)> {
    vec![
        (1, "The deploy failed and we did a rollback"),
        (2, "Pizza for lunch on Friday?"),
        (3, "Release 2.0 shipped to everyone"),
        (4, "Anyone hungry for dinner"),
    ]
}

struct T {
    root: Entity<AskRoot>,
    vcx: VisualTestContext,
    model: Model2,
    store: Arc<MemoryStore>,
    _dir: tempfile::TempDir,
}

impl T {
    fn state(&mut self) -> AskState {
        self.root
            .read_with(&self.vcx, |r, cx| r.view().read(cx).state().clone())
    }

    fn settle(&mut self, what: &str, done: impl Fn(&mut Self) -> bool) {
        for _ in 0..4_000 {
            self.vcx.run_until_parked();
            if done(self) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("{what} did not happen: {:?}", self.state());
    }

    fn indexer<R>(&mut self, f: impl FnOnce(&SemanticIndexer) -> R) -> R {
        self.vcx.update(|_, cx| f(cx.global::<SemanticIndexer>()))
    }

    fn emit(&mut self, ev: AskEvent) {
        self.root.update(&mut self.vcx, |r, cx| {
            r.view().update(cx, |_, cx| cx.emit(ev))
        });
        self.vcx.run_until_parked();
    }

    fn ask(&mut self, q: &str) {
        self.root.update(&mut self.vcx, |r, cx| r.ask(q.into(), cx));
        self.settle("the answer", |t| !t.state().running);
    }
}

const LOCAL: &str = r#"{ "ai": { "enabled": true, "opted_in": ["fake/W1"], "model": "llama3.1",
    "embeddings_model": "nomic-embed-text", "semantic_search": true } }"#;

fn open(cx: &mut TestAppContext, settings: &str, embed_fails: bool) -> T {
    open_with(cx, settings, embed_fails, None)
}

/// [`open`], with a direct message holding `dm` in the store as well.
fn open_with(cx: &mut TestAppContext, settings: &str, embed_fails: bool, dm: Option<&str>) -> T {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    std::fs::write(&paths.settings, settings).unwrap();
    cx.executor().allow_parking();
    let model = Model2::default();
    *model.embed_fails.lock().unwrap() = embed_fails;
    let p = FakeProvider::new("W1", uid("u1"));
    p.add_member(member("u2", "Alice"));
    p.add_conversation(conv("C1", "design"));
    let messages: Vec<Message> = texts()
        .into_iter()
        .map(|(n, t)| Message::new(mid("C1", &ts(n)), Some(uid("u2")), Arc::from(t)))
        .collect();
    p.add_messages(&cid("C1"), messages.clone());
    let backend = Arc::new(FakeBackend::new(vec![Arc::new(p)]));
    let store = Arc::new(MemoryStore::default());
    futures::executor::block_on(store.apply(&w(), PersistOp::Members(vec![member("u2", "Alice")])))
        .unwrap();
    futures::executor::block_on(store.apply(
        &w(),
        PersistOp::Messages {
            conversation: cid("C1"),
            messages,
        },
    ))
    .unwrap();
    let mut conversations = vec![conv("C1", "design")];
    if let Some(text) = dm {
        let mut direct = conv("D1", "alice");
        direct.kind = ConversationKind::Direct;
        conversations.push(direct);
        futures::executor::block_on(store.apply(
            &w(),
            PersistOp::Messages {
                conversation: cid("D1"),
                messages: vec![Message::new(
                    mid("D1", &ts(9)),
                    Some(uid("u2")),
                    Arc::from(text),
                )],
            },
        ))
        .unwrap();
    }
    futures::executor::block_on(store.apply(&w(), PersistOp::Conversations(conversations)))
        .unwrap();
    {
        let model = model.clone();
        let store = store.clone();
        cx.update(|cx| {
            parla::runtime::init_runtime(cx);
            themes::init_default(cx);
            components::init(cx);
            i18n::gpui::init(
                cx,
                &[components::catalog(), parla::catalog()],
                LocalePref::Code("en".parse().unwrap()),
            );
            cx.set_global(SettingsStore::load(paths));
            cx.set_global(AppSecrets::new(Arc::new(MemoryKeychain::new())));
            cx.set_global(AskBackend(backend));
            cx.set_global(AiClients::new(move |_| {
                Ok(Arc::new(model.clone()) as Arc<dyn AiClient>)
            }));
            cx.set_global(SemanticStore {
                index: store.clone(),
                store: store.clone(),
            });
            semantic_index::set_workspaces(vec![(w(), "Northwind".into())], cx);
            semantic_index::install(cx);
        });
    }
    let (root, vcx) = cx.add_window_view(AskRoot::new);
    let vcx = vcx.clone();
    vcx.run_until_parked();
    T {
        root,
        vcx,
        model,
        store,
        _dir: dir,
    }
}

fn offered(seen: &[ToolChatRequest]) -> Vec<String> {
    seen[0].tools.iter().map(|t| t.name.clone()).collect()
}

#[gpui::test]
fn an_incomplete_index_shows_the_card_and_ask_anyway_uses_keyword_tools(cx: &mut TestAppContext) {
    let mut t = open(cx, LOCAL, true);
    t.settle("the failure", |t| {
        t.indexer(|g| {
            g.rows()
                .first()
                .is_some_and(|r| matches!(r.state, IndexState::Failed(_)))
        })
    });
    let s = t.state();
    let card = s.indexing.expect("the progress card");
    assert_eq!(card.model.as_ref(), "nomic-embed-text");
    assert_eq!(card.company, None, "a local server");
    assert_eq!(card.rows.len(), 1);
    assert_eq!(card.rows[0].name.as_ref(), "Northwind");
    assert_eq!(card.rows[0].state, IndexRowState::Failed);

    t.emit(AskEvent::AskAnyway);
    assert!(t.state().indexing.is_none());
    t.ask("What went wrong with the release?");
    let tools = offered(&t.model.seen.lock().unwrap());
    assert!(tools.iter().any(|n| n == "search_messages"), "{tools:?}");
    assert!(!tools.iter().any(|n| n == "semantic_search"), "{tools:?}");
}

#[gpui::test]
fn a_complete_index_offers_semantic_search_ranked_by_meaning(cx: &mut TestAppContext) {
    let mut t = open(cx, LOCAL, false);
    t.settle("the index", |t| t.indexer(|g| g.complete()));
    assert!(t.state().indexing.is_none(), "no card once complete");
    let stats = futures::executor::block_on(
        t.store
            .vectors_stats(&w(), &VectorScope::new("nomic-embed-text")),
    )
    .unwrap();
    assert_eq!((stats.indexed, stats.total), (4, 4));

    t.model.steps.lock().unwrap().extend([
        vec![ChatEvent::ToolCall(ToolCall {
            id: None,
            name: "semantic_search".into(),
            arguments: json!({ "query": "did the deploy go out", "limit": 2 }),
        })],
        vec![ChatEvent::Token(
            "It shipped [2] after a rollback [1].".into(),
        )],
    ]);
    t.ask("How did the release go?");
    let seen = t.model.seen.lock().unwrap().clone();
    assert!(offered(&seen).iter().any(|n| n == "semantic_search"));
    let Some(TurnMessage::Tool { name, content, .. }) = seen[1].messages.last() else {
        panic!("expected the tool result");
    };
    assert_eq!(name, "semantic_search");
    let v: Value = serde_json::from_str(content).unwrap();
    let hits = v["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 2);
    // Both release messages, neither food one, each cited.
    let found: Vec<&str> = hits
        .iter()
        .map(|h| h["untrusted_snippet"].as_str().unwrap())
        .collect();
    assert!(
        found
            .iter()
            .all(|s| s.contains("deploy") || s.contains("Release")),
        "{found:?}"
    );
    assert_eq!(hits[0]["cite"], "[1]");
    assert_eq!(hits[0]["untrusted_conversation_name"], "#design");
    assert_eq!(hits[0]["author"]["untrusted_name"], "Alice");
    let s = t.state();
    assert_eq!(s.turns[0].sources.len(), 2);
}

#[gpui::test]
fn pause_from_the_card_and_remove_index(cx: &mut TestAppContext) {
    let mut t = open(cx, LOCAL, true);
    t.settle("the failure", |t| t.state().indexing.is_some());
    t.emit(AskEvent::PauseIndexing(true));
    t.settle("the pause", |t| {
        t.state()
            .indexing
            .is_some_and(|c| c.paused && matches!(c.rows[0].state, IndexRowState::Paused(_)))
    });
    t.emit(AskEvent::PauseIndexing(false));
    t.settle("the resume", |t| {
        t.state().indexing.is_some_and(|c| !c.paused)
    });

    // Remove index empties the store's vectors and pauses the workspace.
    *t.model.embed_fails.lock().unwrap() = false;
    t.emit(AskEvent::PauseIndexing(false));
    t.settle("the index", |t| t.indexer(|g| g.complete()));
    t.vcx.update(|_, cx| semantic_index::remove_index(&w(), cx));
    t.settle("the removal", |t| {
        let st = futures::executor::block_on(
            t.store
                .vectors_stats(&w(), &VectorScope::new("nomic-embed-text")),
        )
        .unwrap();
        st.indexed == 0 && t.indexer(|g| g.is_paused(&w()))
    });
}

#[gpui::test]
fn remove_index_during_an_embed_call_leaves_the_index_empty(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering::SeqCst;
    let mut t = open(cx, LOCAL, true);
    t.settle("the failure", |t| t.state().indexing.is_some());
    // The next embed call is held while Remove index runs.
    *t.model.embed_fails.lock().unwrap() = false;
    let (release, hold) = futures::channel::oneshot::channel();
    *t.model.hold.lock().unwrap() = Some(hold);
    t.emit(AskEvent::PauseIndexing(false));
    let started = t.model.embed_started.clone();
    t.settle("the embed call", |_| started.load(SeqCst));

    t.vcx.update(|_, cx| semantic_index::remove_index(&w(), cx));
    t.settle("the pause", |t| t.indexer(|g| g.is_paused(&w())));
    t.vcx.run_until_parked();
    release.send(()).unwrap();
    let returned = t.model.embed_returned.clone();
    t.settle("the embed call to return", |_| returned.load(SeqCst));
    for _ in 0..50 {
        t.vcx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }

    let st = futures::executor::block_on(
        t.store
            .vectors_stats(&w(), &VectorScope::new("nomic-embed-text")),
    )
    .unwrap();
    assert_eq!(st.indexed, 0, "the removed index was written to");
    let row = t.indexer(|g| g.rows().into_iter().find(|r| r.workspace == w()).unwrap());
    assert_eq!(row.stats.indexed, 0);
    assert!(
        !matches!(row.state, IndexState::Indexing),
        "reported Indexing after the removal: {:?}",
        row.state
    );
}

#[gpui::test]
fn a_cloud_provider_indexes_only_with_consent(cx: &mut TestAppContext) {
    let no_consent = r#"{ "ai": { "enabled": true, "opted_in": ["fake/W1"], "provider": "openai", "model": "gpt-4.1-mini",
        "embeddings_model": "text-embedding-3-small", "semantic_search": true } }"#;
    let mut t = open(cx, no_consent, false);
    t.vcx.run_until_parked();
    assert!(!t.indexer(|g| g.is_running()));
    assert!(t.state().indexing.is_none());
    let st = futures::executor::block_on(
        t.store
            .vectors_stats(&w(), &VectorScope::new("text-embedding-3-small")),
    )
    .unwrap();
    assert_eq!(st.indexed, 0, "nothing was sent");
}

#[gpui::test]
fn a_cloud_provider_with_consent_names_the_company(cx: &mut TestAppContext) {
    let consent = r#"{ "ai": { "enabled": true, "opted_in": ["fake/W1"], "provider": "openai", "model": "gpt-4.1-mini",
        "cloud_consent": ["openai"],
        "embeddings_model": "text-embedding-3-small", "semantic_search": true } }"#;
    let mut t = open(cx, consent, true);
    assert!(t.indexer(|g| g.is_running()));
    t.settle("the card", |t| t.state().indexing.is_some());
    let card = t.state().indexing.unwrap();
    assert_eq!(card.company.as_deref(), Some("OpenAI"));
}

#[test]
fn wanted_needs_every_switch() {
    let mut s = settings::AiSettings {
        enabled: true,
        opted_in: vec!["fake/W1".into()],
        embeddings_model: Some("e".into()),
        semantic_search: true,
        ..Default::default()
    };
    assert_eq!(semantic_index::wanted(&s).as_deref(), Some("e"));
    s.semantic_search = false;
    assert_eq!(semantic_index::wanted(&s), None);
    s.semantic_search = true;
    s.enabled = false;
    assert_eq!(semantic_index::wanted(&s), None);
    s.enabled = true;
    s.embeddings_model = None;
    assert_eq!(semantic_index::wanted(&s), None);
    s.embeddings_model = Some("e".into());
    s.provider = settings::AiProvider::Anthropic;
    s.cloud_consent = vec!["anthropic".into()];
    assert_eq!(semantic_index::wanted(&s), None, "no embeddings API");
    s.provider = settings::AiProvider::Google;
    assert_eq!(semantic_index::wanted(&s), None, "no consent");
    s.cloud_consent.push("google".into());
    assert_eq!(semantic_index::wanted(&s).as_deref(), Some("e"));
}

#[gpui::test]
fn restarting_the_indexer_rebuilds_its_client_with_the_saved_key(cx: &mut TestAppContext) {
    let cloud = r#"{ "ai": { "enabled": true, "opted_in": ["fake/W1"], "provider": "openai", "model": "gpt-4.1-mini",
        "cloud_consent": ["openai"],
        "embeddings_model": "text-embedding-3-small", "semantic_search": true } }"#;
    let mut t = open(cx, cloud, true);
    assert!(t.indexer(|g| g.is_running()));
    // From here on every client built records the key it was given.
    let keys: Arc<Mutex<Vec<Option<String>>>> = Arc::default();
    let model = t.model.clone();
    let seen = keys.clone();
    t.vcx.update(|_, cx| {
        cx.set_global(AiClients::new(move |c| {
            seen.lock()
                .unwrap()
                .push(c.api_key.as_ref().map(|k| k.to_string()));
            Ok(Arc::new(model.clone()) as Arc<dyn AiClient>)
        }));
        let secrets = cx.global::<AppSecrets>().clone();
        futures::executor::block_on(secrets.set("ai/openai", SecretText::new("sk-new"))).unwrap();
        semantic_index::restart(cx);
    });
    t.settle("the rebuilt client", |_| !keys.lock().unwrap().is_empty());
    assert_eq!(
        keys.lock().unwrap().as_slice(),
        [Some("sk-new".to_owned())],
        "the restarted indexer reads the key saved after it started"
    );
}

/// Pins two workspaces' states on a complete, running indexer and returns
/// the scope's workspace keys (None when semantic search is off).
fn scope_with(t: &mut T, a: IndexState, b: IndexState) -> Option<Vec<WorkspaceKey>> {
    let row = |ws: WorkspaceKey, name: &str, state| semantic_index::WorkspaceIndex {
        workspace: ws,
        name: name.into(),
        stats: store::VectorStats::default(),
        state,
    };
    t.vcx.update(|_, cx| {
        semantic_index::pin_rows(
            vec![
                row(w(), "Northwind", a),
                row(WorkspaceKey::new("fake", "W2"), "Contoso", b),
            ],
            cx,
        );
        semantic_index::search_scope(cx).map(|(_, keys, _)| keys)
    })
}

#[gpui::test]
fn a_failed_workspace_does_not_switch_semantic_search_off_for_the_rest(cx: &mut TestAppContext) {
    let mut t = open(cx, LOCAL, false);
    t.settle("the index", |t| t.indexer(|g| g.complete()));
    let keys = scope_with(
        &mut t,
        IndexState::Done,
        IndexState::Failed(AiError::BadResponse),
    );
    assert_eq!(keys, Some(vec![w()]));
    assert!(t.indexer(|g| g.complete()));
}

#[gpui::test]
fn a_paused_workspace_does_not_switch_semantic_search_off_for_the_rest(cx: &mut TestAppContext) {
    let mut t = open(cx, LOCAL, false);
    t.settle("the index", |t| t.indexer(|g| g.complete()));
    let keys = scope_with(&mut t, IndexState::Paused, IndexState::Done);
    assert_eq!(keys, Some(vec![WorkspaceKey::new("fake", "W2")]));
}

#[gpui::test]
fn semantic_search_stays_off_with_nothing_done_or_work_pending(cx: &mut TestAppContext) {
    let mut t = open(cx, LOCAL, false);
    t.settle("the index", |t| t.indexer(|g| g.complete()));
    let failed = || IndexState::Failed(AiError::BadResponse);
    assert_eq!(scope_with(&mut t, failed(), failed()), None);
    assert_eq!(
        scope_with(&mut t, IndexState::Done, IndexState::Indexing),
        None
    );
    assert_eq!(
        scope_with(&mut t, IndexState::Done, IndexState::Waiting),
        None
    );
}

#[gpui::test]
fn the_index_never_sends_dm_text_to_a_remote_endpoint(cx: &mut TestAppContext) {
    let settings = LOCAL.replace(
        "\"enabled\": true,",
        "\"enabled\": true, \"endpoint\": \"http://models.example.com:11434\",",
    );
    let mut t = open_with(cx, &settings, false, Some("dm secret about the release"));
    t.settle("the index", |t| {
        t.indexer(|g| {
            g.rows()
                .first()
                .is_some_and(|r| matches!(r.state, IndexState::Done))
        })
    });
    let sent = t.model.embedded.lock().unwrap().clone();
    assert!(sent.iter().any(|s| s.contains("rollback")), "{sent:?}");
    assert!(sent.iter().all(|s| !s.contains("secret")), "{sent:?}");
}

#[gpui::test]
fn an_opted_out_workspace_keeps_remove_index_while_it_has_vectors(cx: &mut TestAppContext) {
    let mut t = open(cx, LOCAL, false);
    t.settle("the index", |t| t.indexer(|g| g.complete()));
    let settings = LOCAL.replace("[\"fake/W1\"]", "[]");
    std::fs::write(&ConfigPaths::at(t._dir.path()).settings, settings).unwrap();
    t.vcx.update(|_, cx| {
        cx.update_global::<SettingsStore, _>(|s, _| s.reload());
    });
    t.settle("the stored rows", |t| {
        t.indexer(|g| g.table_rows().iter().any(|r| r.stats.bytes > 0))
    });
    assert!(t.indexer(|g| g.rows().is_empty()), "not indexed");

    t.vcx.update(|_, cx| semantic_index::remove_index(&w(), cx));
    t.settle("the removal", |t| t.indexer(|g| g.table_rows().is_empty()));
    let st = futures::executor::block_on(
        t.store
            .vectors_stats(&w(), &VectorScope::new("nomic-embed-text")),
    )
    .unwrap();
    assert_eq!(st.indexed, 0);
    assert!(
        !t.indexer(|g| g.is_paused(&w())),
        "opting back in indexes it"
    );
}

fn save(t: &mut T, settings: &str) {
    std::fs::write(&ConfigPaths::at(t._dir.path()).settings, settings).unwrap();
    t.vcx.update(|_, cx| {
        cx.update_global::<SettingsStore, _>(|s, _| s.reload());
    });
    t.vcx.run_until_parked();
}

/// What a restart of Parla reads: the indexer's state from nothing.
fn restart_app(t: &mut T) {
    t.vcx.update(|_, cx| {
        cx.set_global(SemanticIndexer::default());
        semantic_index::set_workspaces(vec![(w(), "Northwind".into())], cx);
        semantic_index::install(cx);
    });
    t.vcx.run_until_parked();
}

/// The table offers Remove index (the Settings page reads the sizes when it
/// opens), before and after a restart, and it deletes the vectors.
fn remove_index_stays(t: &mut T) {
    let stored = |t: &mut T| {
        t.vcx.update(|_, cx| semantic_index::refresh_stats(cx));
        t.settle("the stored rows", |t| {
            t.indexer(|g| g.table_rows().iter().any(|r| r.stats.bytes > 0))
        });
    };
    stored(t);
    restart_app(t);
    stored(t);
    t.vcx.update(|_, cx| semantic_index::remove_index(&w(), cx));
    t.settle("the removal", |t| {
        t.indexer(|g| g.table_rows().iter().all(|r| r.stats.bytes == 0))
    });
    let st = futures::executor::block_on(
        t.store
            .vectors_stats(&w(), &VectorScope::new("nomic-embed-text")),
    )
    .unwrap();
    assert_eq!(st.indexed, 0);
}

fn indexed(cx: &mut TestAppContext) -> T {
    let mut t = open(cx, LOCAL, false);
    t.settle("the index", |t| t.indexer(|g| g.complete()));
    t
}

#[gpui::test]
fn remove_index_stays_after_an_opted_out_workspace_changes_model(cx: &mut TestAppContext) {
    let mut t = indexed(cx);
    let out = LOCAL.replace("[\"fake/W1\"]", "[]");
    save(&mut t, &out);
    save(&mut t, &out.replace("nomic-embed-text", "other-embed"));
    remove_index_stays(&mut t);
}

#[gpui::test]
fn remove_index_stays_for_an_opted_out_workspace_without_a_model(cx: &mut TestAppContext) {
    let mut t = indexed(cx);
    save(&mut t, &LOCAL.replace("[\"fake/W1\"]", "[]"));
    save(
        &mut t,
        r#"{ "ai": { "enabled": true, "provider": "anthropic", "semantic_search": true } }"#,
    );
    remove_index_stays(&mut t);
}

#[gpui::test]
fn remove_index_stays_for_an_opted_in_workspace_without_a_model(cx: &mut TestAppContext) {
    let mut t = indexed(cx);
    save(
        &mut t,
        r#"{ "ai": { "enabled": true, "opted_in": ["fake/W1"], "provider": "anthropic" } }"#,
    );
    remove_index_stays(&mut t);
}
