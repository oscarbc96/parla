//! Limits that hold across connections: a client that reconnects, or opens
//! several connections, draws on the same write budget and confirmation queue,
//! and a connection that is dropped leaves no limiter state behind.

use std::{sync::Arc, time::Duration};

use domain::{
    Capabilities,
    test_support::{FakeProvider, conv, member, uid},
};
use futures::future::BoxFuture;
use mcp::{
    confirm::{Confirmation, Confirmer, WriteRequest},
    limits::{MAX_PENDING_CONFIRMATIONS, WRITE_BURST},
    server::{DenyAllConfirmer, ParlaServer},
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{mpsc, oneshot},
};

use crate::common::*;

type Reply = oneshot::Sender<Confirmation>;

/// Hands each request to the test and waits for its answer.
struct Scripted {
    tx: mpsc::UnboundedSender<(WriteRequest, Reply)>,
}

impl Confirmer for Scripted {
    fn confirm(&self, req: WriteRequest) -> BoxFuture<'static, Confirmation> {
        let (reply, answer) = oneshot::channel();
        let _ = self.tx.send((req, reply));
        Box::pin(async move { answer.await.unwrap_or(Confirmation::Declined) })
    }
}

fn provider() -> Arc<FakeProvider> {
    let p = FakeProvider::new("W1", uid("u1")).with_capabilities(Capabilities {
        status: true,
        ..Capabilities::default()
    });
    p.add_member(member("u1", "Me"));
    p.add_conversation(conv("C1", "general"));
    Arc::new(p)
}

/// W1 with writes allowed; `confirm` says whether the user is asked.
async fn world(lc: Lifecycle, confirmer: Arc<dyn Confirmer>, confirm: bool) -> World {
    let w = World::build(lc, vec![provider()], &["W1"], confirmer, None).await;
    {
        let mut s = w.settings.0.lock().unwrap();
        let ws = s.workspaces.get_mut(&ws("W1").to_string()).unwrap();
        ws.allow_writes = true;
        ws.confirm_writes = confirm;
    }
    w
}

fn status(text: &str) -> Value {
    json!({"workspace": "fake/W1", "text": text})
}

fn code(r: &Value) -> &str {
    r["structuredContent"]["error"]["code"]
        .as_str()
        .unwrap_or("ok")
}

#[tokio::test]
async fn reconnecting_does_not_refill_the_write_budget() {
    for lc in LIFECYCLES {
        let mut w = world(lc, Arc::new(DenyAllConfirmer), false).await;
        for i in 0..WRITE_BURST {
            let r = w.client.call("set_status", status(&format!("s{i}"))).await;
            assert_eq!(code(&r), "ok", "{lc:?} write {i}: {r}");
        }
        let r = w.client.call("set_status", status("over")).await;
        assert_eq!(code(&r), "rate_limited", "{lc:?}");
        let mut again = w.reconnect(lc).await;
        let r = again.call("set_status", status("after reconnect")).await;
        assert_eq!(
            code(&r),
            "rate_limited",
            "{lc:?}: a new connection got a fresh write budget"
        );
    }
}

#[tokio::test]
async fn pending_confirmations_are_capped_across_connections() {
    const CONNECTIONS: usize = 8;
    let (tx, mut prompts) = mpsc::unbounded_channel();
    let w = world(Lifecycle::Inline, Arc::new(Scripted { tx }), true).await;
    let mut clients = Vec::new();
    for _ in 0..CONNECTIONS {
        clients.push(w.reconnect(Lifecycle::Inline).await);
    }
    let calls = clients.iter_mut().enumerate().map(|(i, c)| {
        c.call(
            "send_message",
            json!({"workspace": "fake/W1", "conversation": "C1", "text": format!("m{i}")}),
        )
    });
    let user = async {
        let mut held = Vec::new();
        while let Ok(Some(p)) =
            tokio::time::timeout(Duration::from_millis(300), prompts.recv()).await
        {
            held.push(p);
        }
        let shown = held.len();
        for (_req, reply) in held {
            let _ = reply.send(Confirmation::Declined);
        }
        shown
    };
    let (results, shown) = tokio::join!(futures::future::join_all(calls), user);
    assert!(
        shown <= MAX_PENDING_CONFIRMATIONS,
        "{shown} prompts were pending at once over {CONNECTIONS} connections"
    );
    let limited = results.iter().filter(|r| code(r) == "rate_limited").count();
    assert_eq!(limited, CONNECTIONS - shown);
}

#[tokio::test]
async fn dropped_connection_leaves_no_limiter_state() {
    let w = world(Lifecycle::Inline, Arc::new(DenyAllConfirmer), false).await;
    let server = ParlaServer::new(
        w.backend.clone(),
        w.settings.clone(),
        w.limits.clone(),
        w.auditor.clone(),
        Arc::new(DenyAllConfirmer),
        Some(7),
    );
    let (a, b) = tokio::io::duplex(1 << 20);
    // The app drops the serve future when MCP is turned off.
    let serving = tokio::spawn(server.serve(a));
    let (r, mut wr) = tokio::io::split(b);
    let mut lines = BufReader::new(r).lines();
    let line = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
        "name": "list_workspaces", "arguments": {},
        "_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": {"name": "inline-client", "version": "9.9"},
            "io.modelcontextprotocol/clientCapabilities": {},
        },
    }});
    wr.write_all(format!("{line}\n").as_bytes()).await.unwrap();
    loop {
        let l = lines.next_line().await.unwrap().expect("server closed");
        if serde_json::from_str::<Value>(&l).unwrap()["id"] == json!(1) {
            break;
        }
    }
    assert_eq!(w.limits.client_count(), 1, "the call made limiter state");
    serving.abort();
    let _ = serving.await;
    assert_eq!(w.limits.client_count(), 0);
}
