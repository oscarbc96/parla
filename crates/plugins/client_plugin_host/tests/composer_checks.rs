//! Pre-send checks through the host with a real guest
//! (`plugins/client/examples/todo-check`): the draft goes to the guest's
//! `composer-transforms` export and the issues come back checked.

use crate::common;

use client_plugin_host::caps::Grant;
use client_plugin_host::composer_checks::{CheckIssue, MAX_DRAFT_BYTES, check_draft, checks};
use client_plugin_host::engine::{PluginEngine, PluginInstance};
use client_plugin_host::guest::GuestError;

const MANIFEST: &str = include_str!("../../../../plugins/client/examples/todo-check/plugin.toml");

async fn instance(engine: &PluginEngine) -> PluginInstance {
    let m = common::manifest(MANIFEST);
    let grant = Grant::from_manifest(&m);
    common::instantiate(
        engine,
        &common::example("todo_check"),
        common::context(m, grant, common::memory_backend()),
    )
    .await
}

#[test]
fn the_manifest_lists_its_check() {
    let m = common::manifest(MANIFEST);
    let ids: Vec<&str> = checks(&m).map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["todo"]);
    // A check reads the draft: the consent card says so.
    assert!(Grant::from_manifest(&m).implied.composer_check);
}

#[test]
fn a_draft_with_a_todo_comes_back_with_its_issue_and_fix() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let mut plugin = instance(&engine).await;
        let draft = "Tagging TODO: tomorrow";
        let issues = check_draft(&engine, &mut plugin, "todo", draft)
            .await
            .unwrap();
        assert_eq!(
            issues,
            [CheckIssue {
                range: 8..14,
                message: "\"TODO\" is still in the message".to_owned(),
                fix: Some(String::new()),
            }]
        );
        assert!(
            check_draft(&engine, &mut plugin, "todo", "All done")
                .await
                .unwrap()
                .is_empty()
        );
    });
}

#[test]
fn a_draft_over_the_limit_is_not_sent_to_the_plugin() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let mut plugin = instance(&engine).await;
        let draft = "a".repeat(MAX_DRAFT_BYTES + 1);
        assert!(matches!(
            check_draft(&engine, &mut plugin, "todo", &draft).await,
            Err(GuestError::Limit(_))
        ));
    });
}

#[test]
fn an_unknown_check_is_the_guest_error() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let mut plugin = instance(&engine).await;
        assert_eq!(
            check_draft(&engine, &mut plugin, "spelling", "x").await,
            Err(GuestError::NotFound)
        );
    });
}
