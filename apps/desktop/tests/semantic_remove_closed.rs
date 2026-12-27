//! Remove index with a workspace database that is closed: lean, or not open
//! yet after a restart. A closed database is unknown, not empty.

use std::sync::Arc;

use ai::{AiClient, AiError, ChatRequest, Model, Tokens};
use domain::PersistOp;
use domain::test_support::{cid, msg};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use gpui::{BorrowAppContext as _, Entity, TestAppContext};
use parla::ai_backend::AiClients;
use parla::secret_store::{AppSecrets, MemoryKeychain};
use parla::semantic_index::{self, SemanticIndexer, SemanticStore};
use parla::workspaces::{Workspaces, WorkspacesHandle};
use settings::{ConfigPaths, SettingsStore, WorkspaceKey};
use store::{Store as _, StoreError, VectorIndex as _, VectorScope};

use crate::support::{Env, env, key, settle, settle_until, workspaces};

const IN: &str = r#"{ "ai": { "enabled": true, "opted_in": ["fake/w1"] } }"#;
const OUT: &str = r#"{ "ai": { "enabled": true, "opted_in": [] } }"#;
const RUNNING: &str = r#"{ "ai": { "enabled": true, "opted_in": ["fake/w1"], "model": "llama3.1",
    "embeddings_model": "nomic-embed-text", "semantic_search": true } }"#;

struct Local;

impl AiClient for Local {
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<Model>, AiError>> {
        async { Ok(Vec::new()) }.boxed()
    }
    fn chat(&self, _: ChatRequest) -> BoxFuture<'_, Result<Tokens, AiError>> {
        async { Err(AiError::BadResponse) }.boxed()
    }
    fn embed(&self, _: &str, inputs: Vec<String>) -> BoxFuture<'_, Result<Vec<Vec<f32>>, AiError>> {
        async move { Ok(inputs.iter().map(|_| vec![1.0, 0.0]).collect()) }.boxed()
    }
}

/// `w1` holds one vector, its database open.
fn start(cx: &mut TestAppContext, settings: &str) -> (Env, Entity<Workspaces>, WorkspaceKey) {
    let e = env(cx, settings);
    let w = workspaces(cx, &e);
    let ws = key("w1");
    let scope = VectorScope::new("nomic-embed-text");
    futures::executor::block_on(async {
        e.sqlite
            .apply(
                &ws,
                PersistOp::Messages {
                    conversation: cid("C1"),
                    messages: vec![msg("C1", "1.000000", "hello")],
                },
            )
            .await
            .unwrap();
        let pending = e.sqlite.vectors_pending(&ws, &scope, 1).await.unwrap();
        e.sqlite
            .vectors_put(&ws, &scope, vec![(pending[0].id.clone(), vec![1.0, 2.0])])
            .await
            .unwrap();
    });
    let index = Arc::new(e.sqlite.clone());
    let handle = w.clone();
    cx.update(|cx| {
        cx.set_global(WorkspacesHandle(handle));
        cx.set_global(AppSecrets::new(Arc::new(MemoryKeychain::new())));
        cx.set_global(AiClients::new(|_| Ok(Arc::new(Local) as Arc<dyn AiClient>)));
        cx.set_global(SemanticStore {
            index: index.clone(),
            store: index,
        });
    });
    (e, w, ws)
}

fn install(cx: &mut TestAppContext) {
    cx.update(semantic_index::install);
    settle(cx);
}

/// What a restart of Parla reads: the indexer's state from nothing.
fn restart(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(SemanticIndexer::default()));
    install(cx);
}

fn save(cx: &mut TestAppContext, e: &Env, settings: &str) {
    std::fs::write(&ConfigPaths::at(&e.config).settings, settings).unwrap();
    cx.update(|cx| cx.update_global::<SettingsStore, _>(|s, _| s.reload()));
    settle(cx);
}

fn stored(e: &Env, ws: &WorkspaceKey) -> Result<usize, StoreError> {
    futures::executor::block_on(e.sqlite.vectors_stored(ws)).map(|s| s.indexed)
}

fn closed(e: &Env, ws: &WorkspaceKey) -> bool {
    matches!(stored(e, ws), Err(StoreError::Closed))
}

fn lean(cx: &mut TestAppContext, w: &Entity<Workspaces>, e: &Env, ws: &WorkspaceKey) {
    let session = w.read_with(cx, |w, _| w.session(ws)).unwrap();
    session.update(cx, |s, cx| s.set_lean(true, cx));
    settle_until(cx, |_| closed(e, ws));
}

/// The bytes the Settings table shows for `ws`, `None` without a row.
fn row(cx: &mut TestAppContext, ws: &WorkspaceKey) -> Option<u64> {
    cx.update(|cx| {
        cx.global::<SemanticIndexer>()
            .table_rows()
            .iter()
            .find(|r| &r.workspace == ws)
            .map(|r| r.stats.bytes)
    })
}

/// Opens the database the lean session closed and reads what is left.
fn left(e: &Env, ws: &WorkspaceKey) -> usize {
    futures::executor::block_on(e.sqlite.open(ws, Arc::new(domain::NoExtCodec))).unwrap();
    stored(e, ws).unwrap()
}

#[track_caller]
fn offers(cx: &mut TestAppContext, ws: &WorkspaceKey) {
    settle_until(cx, |cx| row(cx, ws).is_some_and(|b| b > 0));
}

fn remove(cx: &mut TestAppContext, e: &Env, ws: &WorkspaceKey) {
    cx.update(|cx| semantic_index::remove_index(ws, cx));
    settle_until(cx, |cx| row(cx, ws).is_none_or(|b| b == 0));
    settle(cx);
    assert!(closed(e, ws), "a lean workspace's database is closed again");
    assert_eq!(left(e, ws), 0, "the vectors are deleted");
}

#[gpui::test]
fn opting_out_a_lean_workspace_still_offers_remove_index(cx: &mut TestAppContext) {
    let (e, w, ws) = start(cx, IN);
    install(cx);
    lean(cx, &w, &e, &ws);
    save(cx, &e, OUT);
    offers(cx, &ws);
    settle(cx);
    assert!(closed(&e, &ws), "closed again after the read");
    remove(cx, &e, &ws);
}

#[gpui::test]
fn a_restart_before_the_database_opened_offers_remove_index(cx: &mut TestAppContext) {
    let (e, _w, ws) = start(cx, OUT);
    futures::executor::block_on(e.sqlite.close(&ws)).unwrap();
    install(cx);
    offers(cx, &ws);
}

#[gpui::test]
fn a_restart_of_a_lean_workspace_offers_remove_index(cx: &mut TestAppContext) {
    let (e, w, ws) = start(cx, OUT);
    lean(cx, &w, &e, &ws);
    restart(cx);
    offers(cx, &ws);
    remove(cx, &e, &ws);
}

#[gpui::test]
fn remove_index_after_the_workspace_went_lean_deletes_the_vectors(cx: &mut TestAppContext) {
    let (e, w, ws) = start(cx, OUT);
    install(cx);
    offers(cx, &ws);
    lean(cx, &w, &e, &ws);
    remove(cx, &e, &ws);
}

#[gpui::test]
fn remove_index_deletes_a_lean_opted_in_workspaces_vectors(cx: &mut TestAppContext) {
    let (e, w, ws) = start(cx, IN);
    lean(cx, &w, &e, &ws);
    install(cx);
    cx.update(semantic_index::refresh_stats);
    offers(cx, &ws);
    remove(cx, &e, &ws);
}

#[gpui::test]
fn remove_index_with_the_indexer_running_reaches_a_lean_workspace(cx: &mut TestAppContext) {
    let (e, w, ws) = start(cx, RUNNING);
    install(cx);
    offers(cx, &ws);
    lean(cx, &w, &e, &ws);
    remove(cx, &e, &ws);
}

#[gpui::test]
fn a_failed_removal_keeps_the_row_and_says_so(cx: &mut TestAppContext) {
    let (e, _w, ws) = start(cx, OUT);
    install(cx);
    offers(cx, &ws);
    e.sqlite.shutdown();
    cx.update(|cx| semantic_index::remove_index(&ws, cx));
    settle(cx);
    let state = cx.update(|cx| {
        cx.global::<SemanticIndexer>()
            .table_rows()
            .into_iter()
            .find(|r| r.workspace == ws)
            .map(|r| (r.stats.bytes > 0, format!("{:?}", r.state)))
    });
    assert_eq!(state, Some((true, "RemoveFailed".into())));
}
