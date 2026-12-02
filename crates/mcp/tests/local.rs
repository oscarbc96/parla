//! The in-process tools Ask uses: the same handlers as the MCP server, no
//! transport. Reads see every signed-in workspace whatever the MCP settings
//! say, and each message in a result is labelled for citation. Writes need
//! the app's write access, follow the MCP write policy and limits, always
//! ask the user and are audited.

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

// Writes: offered only with the app's write access, every one confirmed,
// audited, and within the MCP write policy and limits.

mod writes {
    use std::sync::{Mutex, atomic::AtomicBool};
    use std::time::Duration;

    use futures::future::BoxFuture;
    use mcp::{
        audit::Auditor,
        confirm::{Confirmation, Confirmer, WriteAction, WriteRequest},
        idempotency::Idempotency,
        local::{LocalWrites, write_tool_names},
    };
    use settings::{McpSettings, McpWorkspaceSettings};
    use store::{AppStore, AuditQuery, MemoryAppStore, WriteDecision};
    use tokio::sync::{mpsc, oneshot};

    use super::*;
    use crate::common::{Settings, ws};

    type Reply = oneshot::Sender<Confirmation>;

    struct Scripted(mpsc::UnboundedSender<(WriteRequest, Reply)>);

    impl Confirmer for Scripted {
        fn confirm(&self, req: WriteRequest) -> BoxFuture<'static, Confirmation> {
            let (reply, answer) = oneshot::channel();
            let _ = self.0.send((req, reply));
            Box::pin(async move { answer.await.unwrap_or(Confirmation::Declined) })
        }
    }

    struct W {
        tools: LocalTools,
        backend: Arc<FakeBackend>,
        settings: Arc<Settings>,
        audit: Arc<MemoryAppStore>,
        auditor: Auditor,
        prompts: mpsc::UnboundedReceiver<(WriteRequest, Reply)>,
        writes: LocalWrites,
        limits: Arc<Limits>,
    }

    /// W1 with MCP on and writes allowed, but not confirmed: Ask still asks.
    fn world() -> W {
        // No seeded history: the fake provider numbers a sent message past
        // the newest one it holds.
        let p = provider("W1");
        p.add_conversation(conv("C1", "design"));
        let backend = Arc::new(FakeBackend::new(vec![p]));
        let mut s = McpSettings {
            enabled: true,
            ..McpSettings::default()
        };
        s.workspaces.insert(
            ws("W1").to_string(),
            McpWorkspaceSettings {
                enabled: true,
                allow_writes: true,
                confirm_writes: false,
                ..McpWorkspaceSettings::default()
            },
        );
        let settings = Arc::new(Settings(Mutex::new(s), AtomicBool::new(false)));
        let audit = Arc::new(MemoryAppStore::default());
        let auditor = Auditor::new(audit.clone(), settings.clone(), || 1_000);
        let (tx, prompts) = mpsc::unbounded_channel();
        let writes = LocalWrites {
            settings: settings.clone(),
            auditor: auditor.clone(),
            confirmer: Arc::new(Scripted(tx)),
            idempotency: Arc::new(Idempotency::default()),
        };
        let limits = Arc::new(Limits::system());
        let tools = LocalTools::new(backend.clone(), limits.clone()).with_writes(writes.clone());
        W {
            tools,
            backend,
            settings,
            audit,
            auditor,
            prompts,
            writes,
            limits,
        }
    }

    fn send(text: &str) -> serde_json::Value {
        json!({ "workspace": "fake/W1", "conversation": "C1", "text": text })
    }

    async fn rows(w: &W) -> Vec<store::AuditRow> {
        w.auditor.flush().await;
        w.audit
            .audit_page(AuditQuery {
                limit: 50,
                ..AuditQuery::default()
            })
            .await
            .unwrap()
    }

    async fn answer(w: &mut W, c: Confirmation) -> WriteRequest {
        let (req, reply) = tokio::time::timeout(Duration::from_secs(5), w.prompts.recv())
            .await
            .expect("a prompt within 5 s")
            .expect("confirmer alive");
        reply.send(c).unwrap();
        req
    }

    #[tokio::test]
    async fn write_tools_are_offered_only_with_write_access() {
        let reads: Vec<String> = LocalTools::new(
            Arc::new(FakeBackend::new(vec![provider("W1")])),
            Arc::new(Limits::system()),
        )
        .tools()
        .into_iter()
        .map(|t| t.name)
        .collect();
        assert!(reads.contains(&"read_channel".to_owned()));
        for name in write_tool_names() {
            assert!(!reads.contains(&name.to_owned()), "{reads:?}");
        }
        let w = world();
        w.tools.refresh().await;
        let all: Vec<String> = w.tools.tools().into_iter().map(|t| t.name).collect();
        for name in [
            "send_message",
            "schedule_message",
            "add_reaction",
            "set_status",
        ] {
            assert!(all.contains(&name.to_owned()), "{all:?}");
        }
        assert!(all.contains(&"read_channel".to_owned()));
    }

    #[tokio::test]
    async fn no_write_tools_while_mcp_writes_are_off() {
        let w = world();
        w.tools.refresh().await;
        w.settings.0.lock().unwrap().enabled = false;
        let names: Vec<String> = w.tools.tools().into_iter().map(|t| t.name).collect();
        assert!(!names.contains(&"send_message".to_owned()), "{names:?}");
        w.settings.0.lock().unwrap().enabled = true;
        w.settings
            .0
            .lock()
            .unwrap()
            .workspaces
            .get_mut(&ws("W1").to_string())
            .unwrap()
            .allow_writes = false;
        let names: Vec<String> = w.tools.tools().into_iter().map(|t| t.name).collect();
        assert!(!names.contains(&"send_message".to_owned()), "{names:?}");
    }

    #[tokio::test]
    async fn a_confirmed_write_is_sent_once_and_audited() {
        let mut w = world();
        let t = w.tools.clone();
        let call = tokio::spawn(async move { t.call("send_message", send("hello team"), 1).await });
        let req = answer(&mut w, Confirmation::Approved).await;
        assert!(req.in_app, "the prompt names Ask, not an MCP client");
        match &req.action {
            WriteAction::Send { text, .. } => assert_eq!(&**text, "hello team"),
            other => panic!("unexpected {other:?}"),
        }
        let out = call.await.unwrap();
        assert!(out.ok, "{}", out.text);
        assert!(out.write);
        let sent = w.backend.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!(&*sent[0].1.text, "hello team");
        let rows = rows(&w).await;
        assert_eq!(rows.len(), 1, "only the write is audited");
        assert_eq!(&*rows[0].tool, "send_message");
        assert_eq!(&*rows[0].client, mcp::local::CLIENT_NAME);
        assert_eq!(rows[0].decision, Some(WriteDecision::Confirmed));
    }

    #[tokio::test]
    async fn a_declined_write_sends_nothing_and_the_model_is_told() {
        let mut w = world();
        let t = w.tools.clone();
        let call = tokio::spawn(async move { t.call("send_message", send("no"), 1).await });
        answer(&mut w, Confirmation::Declined).await;
        let out = call.await.unwrap();
        assert!(!out.ok);
        assert!(out.text.contains("declined"), "{}", out.text);
        assert!(w.backend.sent().is_empty());
        let rows = rows(&w).await;
        assert_eq!(rows[0].decision, Some(WriteDecision::Declined));
    }

    #[tokio::test]
    async fn writes_are_refused_when_mcp_writes_are_off() {
        let mut w = world();
        w.settings
            .0
            .lock()
            .unwrap()
            .workspaces
            .get_mut(&ws("W1").to_string())
            .unwrap()
            .allow_writes = false;
        let out = w.tools.call("send_message", send("x"), 1).await;
        assert!(!out.ok);
        assert!(w.prompts.try_recv().is_err(), "no prompt");
        w.settings.0.lock().unwrap().enabled = false;
        let out = w.tools.call("add_reaction", json!({ "workspace": "fake/W1", "conversation": "C1", "ts": "1700000001.000000", "emoji": "tada" }), 1).await;
        assert!(!out.ok);
        assert!(w.prompts.try_recv().is_err(), "no prompt");
        assert!(w.backend.sent().is_empty());
    }

    #[tokio::test]
    async fn reads_stay_unaudited_with_writes_on() {
        let w = world();
        let out = w.tools.call("list_channels", json!({}), 1).await;
        assert!(out.ok, "{}", out.text);
        assert!(!out.write);
        assert!(rows(&w).await.is_empty());
    }

    #[tokio::test]
    async fn the_write_rate_limit_holds_across_questions() {
        let mut w = world();
        let mut results = Vec::new();
        for i in 0..=mcp::limits::WRITE_BURST {
            // Each question builds its own tools on the app's one limiter.
            let t =
                LocalTools::new(w.backend.clone(), w.limits.clone()).with_writes(w.writes.clone());
            let mut call =
                tokio::spawn(
                    async move { t.call("send_message", send(&format!("m{i}")), 1).await },
                );
            let out = loop {
                tokio::select! {
                    out = &mut call => break out.unwrap(),
                    Some((_, reply)) = w.prompts.recv() => {
                        let _ = reply.send(Confirmation::Approved);
                    }
                }
            };
            if !out.ok {
                assert!(out.text.contains("rate limited"), "{}", out.text);
            }
            results.push(out.ok);
        }
        assert_eq!(results, [true, true, true, false]);
        assert_eq!(w.backend.sent().len(), 3);
    }
}

/// The backend's workspace list waits on the app's main thread; a read must
/// not park a runtime worker on it.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_read_does_not_block_the_runtime_while_the_workspace_list_waits() {
    use std::time::{Duration, Instant};

    let p = provider("W1");
    seeded(&p);
    let (t, backend) = tools(p);
    backend.set_sync_delay_ms(400);
    let ticker = tokio::spawn(async {
        let mut worst = Duration::ZERO;
        let mut last = Instant::now();
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            worst = worst.max(last.elapsed());
            last = Instant::now();
        }
        worst
    });
    let call = tokio::spawn(async move {
        t.call(
            "read_channel",
            json!({ "workspace": "fake/W1", "conversation": "C1" }),
            1,
        )
        .await
    });
    let out = call.await.unwrap();
    assert!(out.ok, "{}", out.text);
    let worst = ticker.await.unwrap();
    assert!(
        worst < Duration::from_millis(200),
        "the worker was stuck for {worst:?}"
    );
}
