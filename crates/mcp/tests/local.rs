//! The in-process read tools Ask uses: the same handlers as the MCP server,
//! no transport, read-only, every signed-in workspace whatever the MCP
//! settings say, and each message in a result labelled for citation.

use std::sync::Arc;

use domain::test_support::{FakeProvider, cid, conv};
use mcp::{
    limits::Limits,
    local::{LocalTools, MessageRef, read_tools},
    test_support::FakeBackend,
};
use serde_json::json;

use crate::common::{provider, text_msg};

fn seeded(p: &Arc<FakeProvider>) {
    p.add_conversation(conv("C1", "design"));
    p.add_messages(
        &cid("C1"),
        vec![
            text_msg("C1", 1, "Theme files keep the JSON shape"),
            text_msg("C1", 2, "Accent is one of five presets"),
        ],
    );
}

fn tools(p: Arc<FakeProvider>) -> (LocalTools, Arc<FakeBackend>) {
    let backend = Arc::new(FakeBackend::new(vec![p]));
    (
        LocalTools::new(backend.clone(), Arc::new(Limits::system())),
        backend,
    )
}

#[test]
fn only_read_tools_are_offered() {
    let names: Vec<String> = read_tools().iter().map(|t| t.name.clone()).collect();
    for read in [
        "search_messages",
        "read_thread",
        "read_channel",
        "list_channels",
    ] {
        assert!(names.contains(&read.to_owned()), "{names:?}");
    }
    for write in [
        "send_message",
        "schedule_message",
        "add_reaction",
        "set_status",
    ] {
        assert!(!names.contains(&write.to_owned()), "{names:?}");
    }
    let search = read_tools()
        .into_iter()
        .find(|t| t.name == "search_messages")
        .unwrap();
    assert_eq!(search.input_schema["type"], "object");
    assert!(!search.description.is_empty());
}

#[tokio::test]
async fn a_read_labels_each_message_for_citation() {
    let p = provider("W1");
    seeded(&p);
    // MCP itself is off (default settings): Ask still reads.
    let (t, _) = tools(p);
    let out = t
        .call(
            "read_channel",
            json!({ "workspace": "fake/W1", "conversation": "C1" }),
            4,
        )
        .await;
    assert!(out.ok, "{}", out.text);
    assert!(out.text.contains("Accent is one of five presets"));
    assert!(out.text.contains("\"cite\":\"[4]\""), "{}", out.text);
    assert!(out.text.contains("\"cite\":\"[5]\""), "{}", out.text);
    // Newest first, as the tool returns them.
    assert_eq!(
        out.sources,
        [
            MessageRef {
                workspace: "fake/W1".into(),
                conversation: "C1".into(),
                ts: "1700000002.000000".into(),
            },
            MessageRef {
                workspace: "fake/W1".into(),
                conversation: "C1".into(),
                ts: "1700000001.000000".into(),
            },
        ]
    );
}

#[tokio::test]
async fn list_channels_sees_every_workspace_and_cites_nothing() {
    let p = provider("W1");
    seeded(&p);
    let (t, _) = tools(p);
    let out = t.call("list_channels", json!({}), 1).await;
    assert!(out.ok, "{}", out.text);
    assert!(out.text.contains("design"));
    assert!(out.sources.is_empty());
}

#[tokio::test]
async fn write_tools_never_run() {
    let p = provider("W1");
    seeded(&p);
    let (t, backend) = tools(p);
    let out = t
        .call(
            "send_message",
            json!({ "workspace": "fake/W1", "conversation": "C1", "text": "hi" }),
            1,
        )
        .await;
    assert!(!out.ok);
    assert!(backend.sent().is_empty());
}

#[tokio::test]
async fn unknown_tools_and_bad_arguments_are_errors_for_the_model() {
    let (t, _) = tools(provider("W1"));
    let unknown = t.call("drop_tables", json!({}), 1).await;
    assert!(!unknown.ok);
    assert!(unknown.text.contains("unknown tool"), "{}", unknown.text);
    let bad = t.call("read_channel", json!({ "limit": "many" }), 1).await;
    assert!(!bad.ok);
    assert!(bad.sources.is_empty());
}
