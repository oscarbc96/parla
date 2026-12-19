//! Slash commands and the composer host functions through the host with a
//! real guest (`plugins/client/examples/test-guests/views`).

use crate::common;

use std::sync::Arc;

use client_plugin_host::backend::{MemoryBackend, UiRequest};
use client_plugin_host::caps::Grant;
use client_plugin_host::engine::{PluginEngine, PluginInstance};
use client_plugin_host::guest::GuestError;
use client_plugin_host::slash::{ComposerDraft, MAX_ARGS_BYTES, SlashOutcome, run_slash};
use client_plugin_host::view::InvokeContext;
use client_plugin_host::views::view_event;
use client_plugin_view::{NodeKind, ViewEvent};

async fn instance(engine: &PluginEngine, backend: &Arc<MemoryBackend>) -> PluginInstance {
    let m = common::manifest(
        r#"id = "slash-guest"
name = "Slash guest"
version = "0.1.0"
api = "0.2"

[capabilities]
clipboard_write = true

[[slash]]
name = "/edit"
description = "Edit"
"#,
    );
    let grant = Grant::from_manifest(&m);
    common::instantiate(
        engine,
        &common::guest("views"),
        common::context(m, grant, backend.clone()),
    )
    .await
}

fn cx() -> InvokeContext {
    InvokeContext {
        workspace: Some("W1".to_owned()),
        conversation: Some("C1".to_owned()),
        ..InvokeContext::default()
    }
}

fn draft(text: &str, cursor: usize) -> ComposerDraft {
    ComposerDraft {
        text: text.to_owned(),
        cursor,
    }
}

async fn run(
    engine: &PluginEngine,
    plugin: &mut PluginInstance,
    name: &str,
    args: &str,
    d: ComposerDraft,
) -> Result<(SlashOutcome, String), GuestError> {
    run_slash(engine, plugin, "slash-view", name, args, &cx(), d).await
}

#[test]
fn a_command_that_returns_nothing_leaves_the_draft_as_it_was() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let mut plugin = instance(&engine, &common::memory_backend()).await;
        let out = run(&engine, &mut plugin, "/none", "", draft("keep", 4)).await;
        assert_eq!(out.unwrap(), (SlashOutcome::None, "keep".to_owned()));
    });
}

#[test]
fn replace_draft_result_is_the_final_draft() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let mut plugin = instance(&engine, &common::memory_backend()).await;
        let out = run(&engine, &mut plugin, "/replace", "", draft("old", 3)).await;
        assert_eq!(
            out.unwrap(),
            (
                SlashOutcome::ReplaceDraft("replaced".to_owned()),
                "replaced".to_owned()
            )
        );
    });
}

#[test]
fn the_guest_gets_the_args_and_the_context() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let mut plugin = instance(&engine, &common::memory_backend()).await;
        let out = run(&engine, &mut plugin, "/args", "a b  c", draft("", 0)).await;
        assert_eq!(out.unwrap().1, "a b  c|C1");
    });
}

#[test]
fn the_guest_reads_replaces_and_inserts_into_the_draft() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let mut plugin = instance(&engine, &common::memory_backend()).await;
        // Replace puts the cursor at the end, so `<>` lands after the `!`.
        let out = run(&engine, &mut plugin, "/edit", "", draft("hello", 1)).await;
        assert_eq!(out.unwrap(), (SlashOutcome::None, "hello!<>".to_owned()));
    });
}

#[test]
fn an_ephemeral_tree_is_validated() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let mut plugin = instance(&engine, &common::memory_backend()).await;
        let (out, draft_after) = run(&engine, &mut plugin, "/ephemeral", "", draft("d", 1))
            .await
            .unwrap();
        let SlashOutcome::Ephemeral(tree) = out else {
            panic!("wanted a tree, got {out:?}");
        };
        assert!(matches!(tree.nodes[0].kind, NodeKind::Column));
        assert_eq!(draft_after, "d");
        let err = run(&engine, &mut plugin, "/invalid", "", draft("d", 1)).await;
        assert!(matches!(err, Err(GuestError::Invalid(_))), "{err:?}");
    });
}

#[test]
fn open_returns_the_view_id() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let mut plugin = instance(&engine, &common::memory_backend()).await;
        let out = run(&engine, &mut plugin, "/open", "", draft("", 0)).await;
        assert_eq!(out.unwrap().0, SlashOutcome::Open("panel-1".to_owned()));
    });
}

#[test]
fn a_slash_command_is_a_user_action() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = common::memory_backend();
        let mut plugin = instance(&engine, &backend).await;
        run(&engine, &mut plugin, "/copy", "", draft("", 0))
            .await
            .unwrap();
        assert_eq!(
            backend.ui_requests(),
            [UiRequest::Copy {
                text: "from slash".to_owned()
            }]
        );
    });
}

#[test]
fn the_view_is_owned_by_the_instance() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let mut plugin = instance(&engine, &common::memory_backend()).await;
        run(&engine, &mut plugin, "/none", "", draft("", 0))
            .await
            .unwrap();
        assert!(plugin.owns_view("slash-view"));
    });
}

#[test]
fn args_over_4_kb_are_a_limit_and_the_guest_is_not_called() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = common::memory_backend();
        let mut plugin = instance(&engine, &backend).await;
        let args = "x".repeat(MAX_ARGS_BYTES + 1);
        let err = run(&engine, &mut plugin, "/copy", &args, draft("", 0)).await;
        assert!(matches!(err, Err(GuestError::Limit(_))), "{err:?}");
        assert!(backend.ui_requests().is_empty());
        // Exactly 4 KB goes through.
        let args = "x".repeat(MAX_ARGS_BYTES);
        run(&engine, &mut plugin, "/none", &args, draft("", 0))
            .await
            .unwrap();
    });
}

#[test]
fn a_replacement_over_40_kb_is_a_limit() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let mut plugin = instance(&engine, &common::memory_backend()).await;
        // Through the composer host function: the guest gets `limit`.
        let err = run(&engine, &mut plugin, "/big", "", draft("d", 1)).await;
        assert!(matches!(err, Err(GuestError::Limit(_))), "{err:?}");
        // As the result of the command.
        let err = run(&engine, &mut plugin, "/bigresult", "", draft("d", 1)).await;
        assert!(matches!(err, Err(GuestError::Limit(_))), "{err:?}");
    });
}

#[test]
fn a_failed_command_still_clears_the_composer() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let mut plugin = instance(&engine, &common::memory_backend()).await;
        let err = run(&engine, &mut plugin, "/fail", "", draft("d", 1)).await;
        assert!(matches!(err, Err(GuestError::Failed(_))), "{err:?}");
        let err = view_event(
            &engine,
            &mut plugin,
            "view-1",
            &ViewEvent::Click("composer".to_owned()),
        )
        .await;
        assert!(matches!(err, Err(GuestError::Unsupported)), "{err:?}");
    });
}

#[test]
fn outside_a_slash_command_the_composer_is_unsupported() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let mut plugin = instance(&engine, &common::memory_backend()).await;
        let err = view_event(
            &engine,
            &mut plugin,
            "view-1",
            &ViewEvent::Click("composer".to_owned()),
        )
        .await;
        assert!(matches!(err, Err(GuestError::Unsupported)), "{err:?}");
        // And after a successful command too.
        run(&engine, &mut plugin, "/edit", "", draft("x", 1))
            .await
            .unwrap();
        let err = view_event(
            &engine,
            &mut plugin,
            "view-1",
            &ViewEvent::Click("composer".to_owned()),
        )
        .await;
        assert!(matches!(err, Err(GuestError::Unsupported)), "{err:?}");
    });
}
