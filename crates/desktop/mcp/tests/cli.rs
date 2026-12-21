//! The shell adapter drives the same MCP tools over the same transport. These
//! tests compare it with a direct MCP client against one FakeProvider world.

use std::sync::{Arc, Mutex};

use domain::test_support::{cid, conv};
use futures::future::{BoxFuture, ready};
use mcp::confirm::{Confirmation, Confirmer, WriteRequest};
use serde_json::{Value, json};
use store::{AppStore, AuditQuery};

use crate::common::*;

fn command(args: &[&str]) -> mcp::cli::Invocation {
    let args = args.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    mcp::cli::parse(&args).unwrap().expect("a CLI command")
}

#[test]
fn every_backend_tool_has_a_cli_command() {
    for tool in mcp::server::tools() {
        assert!(
            mcp::cli::command_for_tool(tool.name.as_ref()).is_some(),
            "backend tool {} has no CLI command",
            tool.name
        );
    }
}

/// `(tool, MCP arguments, CLI arguments after the tool name)`. Write calls are
/// valid but writes are off, which makes their results deterministic. The
/// separate write test below covers a successful, confirmed CLI write.
fn examples() -> Vec<(&'static str, Value, Vec<&'static str>)> {
    vec![
        ("list_workspaces", json!({}), vec![]),
        (
            "list_channels",
            json!({"workspace": "fake/W1"}),
            vec!["--workspace", "fake/W1"],
        ),
        (
            "get_unreads",
            json!({"workspace": "fake/W1"}),
            vec!["--workspace", "fake/W1"],
        ),
        (
            "read_channel",
            json!({"workspace": "fake/W1", "conversation": "C1"}),
            vec!["C1", "--workspace", "fake/W1"],
        ),
        (
            "read_thread",
            json!({"workspace": "fake/W1", "conversation": "C1", "ts": "0.000100"}),
            vec!["C1", "0.000100", "--workspace", "fake/W1"],
        ),
        ("search_messages", json!({"query": "hello"}), vec!["hello"]),
        (
            "get_user",
            json!({"workspace": "fake/W1", "user": "U2"}),
            vec!["U2", "--workspace", "fake/W1"],
        ),
        (
            "search_users",
            json!({"workspace": "fake/W1", "query": "Alice"}),
            vec!["Alice", "--workspace", "fake/W1"],
        ),
        (
            "list_scheduled",
            json!({"workspace": "fake/W1"}),
            vec!["--workspace", "fake/W1"],
        ),
        (
            "send_message",
            json!({"workspace": "fake/W1", "conversation": "C1", "text": "hello"}),
            vec!["C1", "hello", "--workspace", "fake/W1"],
        ),
        (
            "schedule_message",
            json!({"workspace": "fake/W1", "conversation": "C1", "text": "hello", "at": "2030-01-31T09:00:00+01:00"}),
            vec![
                "C1",
                "2030-01-31T09:00:00+01:00",
                "hello",
                "--workspace",
                "fake/W1",
            ],
        ),
        (
            "add_reaction",
            json!({"workspace": "fake/W1", "conversation": "C1", "ts": "0.000100", "emoji": "tada"}),
            vec!["C1", "0.000100", "tada", "--workspace", "fake/W1"],
        ),
        (
            "set_status",
            json!({"workspace": "fake/W1", "text": "lunch"}),
            vec!["lunch", "--workspace", "fake/W1"],
        ),
    ]
}

#[tokio::test]
async fn every_tool_matches_through_mcp_and_cli() {
    let examples = examples();
    assert_eq!(examples.len(), mcp::server::tools().len());
    for (tool, mcp_args, cli_args) in examples {
        // A fresh world keeps the two write calls below the shared burst cap;
        // this test compares adapters, not rate limiting.
        let p = provider("W1");
        p.add_conversation(conv("C1", "general"));
        p.add_messages(&cid("C1"), vec![text_msg("C1", 1, "hello")]);
        let mut w = World::new(Lifecycle::Initialize, vec![p], &["W1"]).await;
        w.warm().await;
        let expected = w.client.call(tool, mcp_args).await;
        let mut full_args = vec![tool];
        full_args.extend(cli_args);
        let invocation = command(&full_args);
        assert_eq!(invocation.tool, tool);
        let actual = mcp::cli::call(w.cli_stream().await, &invocation)
            .await
            .unwrap();
        let actual = serde_json::to_value(actual).unwrap();
        assert_eq!(
            actual["isError"], expected["isError"],
            "{tool}: error status differs"
        );
        assert_eq!(
            actual["structuredContent"], expected["structuredContent"],
            "{tool}: result differs"
        );
    }
}

#[derive(Clone, Default)]
struct AllowAndRecord(Arc<Mutex<Vec<WriteRequest>>>);

impl Confirmer for AllowAndRecord {
    fn confirm(&self, req: WriteRequest) -> BoxFuture<'static, Confirmation> {
        self.0.lock().unwrap().push(req);
        Box::pin(ready(Confirmation::Approved))
    }
}

#[tokio::test]
async fn cli_write_uses_the_same_confirmation_and_audit_as_mcp() {
    let p = provider("W1");
    p.add_conversation(conv("C1", "general"));
    let confirmer = AllowAndRecord::default();
    let prompts = confirmer.0.clone();
    let mut w = World::build(
        Lifecycle::Initialize,
        vec![p],
        &["W1"],
        Arc::new(confirmer),
        None,
    )
    .await;
    w.settings
        .0
        .lock()
        .unwrap()
        .workspaces
        .get_mut(&ws("W1").to_string())
        .unwrap()
        .allow_writes = true;
    w.settings
        .0
        .lock()
        .unwrap()
        .workspaces
        .get_mut(&ws("W1").to_string())
        .unwrap()
        .confirm_writes = true;

    let args = json!({"workspace": "fake/W1", "conversation": "C1", "text": "hello"});
    let mcp_result = w.client.call("send_message", args).await;
    payload(&mcp_result);
    let invocation = command(&["send_message", "C1", "hello", "--workspace", "fake/W1"]);
    let cli_result = mcp::cli::call(w.cli_stream().await, &invocation)
        .await
        .unwrap();
    assert_ne!(cli_result.is_error, Some(true));

    let client_name = format!("parla-cli {}", env!("CARGO_PKG_VERSION"));
    {
        let prompts = prompts.lock().unwrap();
        assert_eq!(prompts.len(), 2, "both adapters asked once");
        assert_eq!(prompts[0].workspace.key, prompts[1].workspace.key);
        assert_eq!(prompts[0].action, prompts[1].action);
        assert_eq!(prompts[1].client.name.as_ref(), client_name);
    }

    w.auditor.flush().await;
    let rows = w
        .audit_store
        .audit_page(AuditQuery {
            limit: 2,
            ..AuditQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    let (cli, direct) = (&rows[0].entry, &rows[1].entry);
    assert_eq!(cli.client.as_ref(), client_name);
    assert_eq!(cli.tool, direct.tool);
    assert_eq!(cli.workspace, direct.workspace);
    assert_eq!(cli.target, direct.target);
    assert_eq!(cli.outcome, direct.outcome);
    assert_eq!(cli.decision, direct.decision);
    assert_eq!(cli.content, direct.content);
}

#[test]
fn short_commands_and_json_output_are_supported() {
    let search = command(&["search", "hello", "--json"]);
    assert_eq!(search.tool, "search_messages");
    assert!(search.json);
    let read = command(&["read", "C1", "--workspace", "fake/W1"]);
    assert_eq!(read.tool, "read_channel");
    let duplicate = mcp::cli::parse(&[
        "read_channel".into(),
        "C1".into(),
        "--conversation".into(),
        "C2".into(),
        "--workspace".into(),
        "fake/W1".into(),
    ])
    .unwrap_err();
    assert!(duplicate.contains("more than once"), "{duplicate}");
    assert_eq!(
        mcp::cli::human_text(&json!({"workspaces": [{"workspace": "fake/W1"}]})),
        "workspaces:\n  - workspace: fake/W1"
    );
}
