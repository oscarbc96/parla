//! Requests the server refuses before any tool runs: a tool it does not have
//! and a request line over the size cap. Both are bounded, and the unknown
//! tool is rate limited and audited like any other call.

use mcp::{limits::READ_BURST, server::MAX_REQUEST_LINE_BYTES};
use serde_json::{Value, json};
use store::{AppStore, AuditOutcome, AuditQuery, AuditRow};
use tokio::io::AsyncWriteExt;

use crate::common::*;

async fn world() -> World {
    World::new(Lifecycle::Inline, vec![provider("W1")], &["W1"]).await
}

async fn audit_rows(w: &World) -> Vec<AuditRow> {
    w.auditor.flush().await;
    w.audit_store
        .audit_page(AuditQuery {
            limit: 100,
            ..AuditQuery::default()
        })
        .await
        .unwrap()
}

async fn call_unknown(w: &mut World, name: &str) -> Value {
    w.client
        .rpc_result("tools/call", json!({"name": name, "arguments": {}}))
        .await
        .expect_err("an unknown tool is a protocol error")
}

#[tokio::test]
async fn an_unknown_tool_call_is_audited_without_its_name() {
    let mut w = world().await;
    let e = call_unknown(&mut w, "no_such_tool").await;
    assert_eq!(e["code"], json!(-32602), "{e}");
    assert_eq!(e["message"], json!("unknown tool \"no_such_tool\""));
    let rows = audit_rows(&w).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(&*rows[0].tool, "unknown_tool");
    assert_eq!(rows[0].outcome, AuditOutcome::Failed);
    assert_eq!(rows[0].detail.as_deref(), Some("unknown_tool"));
    assert_eq!(&*rows[0].client, "inline-client 9.9");
}

#[tokio::test]
async fn unknown_tool_calls_draw_on_the_read_budget() {
    let mut w = world().await;
    for i in 0..READ_BURST {
        let e = call_unknown(&mut w, "no_such_tool").await;
        assert!(
            e["message"].as_str().unwrap().starts_with("unknown tool"),
            "call {i}: {e}"
        );
    }
    let e = call_unknown(&mut w, "no_such_tool").await;
    assert!(
        e["message"].as_str().unwrap().starts_with("rate limited"),
        "{e}"
    );
    // The budget is the one real reads use.
    let r = w.client.call("list_workspaces", json!({})).await;
    assert_eq!(error_of(&r)["code"], json!("rate_limited"));
    let rows = audit_rows(&w).await;
    let limited = rows
        .iter()
        .filter(|r| &*r.tool == "unknown_tool" && r.outcome == AuditOutcome::RateLimited)
        .count();
    assert_eq!(limited, 1, "{rows:?}");
}

#[tokio::test]
async fn the_echoed_tool_name_is_short_and_printable() {
    let mut w = world().await;
    let name = format!("bad\u{1b}[31m\u{0}\u{202e}name{}", "x".repeat(50_000));
    let e = call_unknown(&mut w, &name).await;
    let message = e["message"].as_str().unwrap();
    assert_eq!(
        message,
        format!("unknown tool \"bad[31mname{}\"", "x".repeat(53))
    );
}

/// A `tools/call` line of exactly `len` bytes, newline included.
fn padded_call(id: u64, len: usize) -> String {
    let line = |pad: &str| {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": "list_workspaces",
                "arguments": {"pad": pad},
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientInfo": {"name": "inline-client", "version": "9.9"},
                    "io.modelcontextprotocol/clientCapabilities": {},
                },
            },
        })
        .to_string()
    };
    let overhead = line("").len() + 1;
    format!("{}\n", line(&"a".repeat(len - overhead)))
}

/// Sends `bytes`, then a `tools/list`, and returns every answer up to and
/// including the one to `tools/list`.
async fn answers_until_list(w: &mut World, bytes: &[u8]) -> Vec<Value> {
    let Client::Raw { w: out, r, id } = &mut w.client else {
        unreachable!()
    };
    *id += 1;
    let list = json!({"jsonrpc": "2.0", "id": *id, "method": "tools/list", "params": {"_meta": {
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "inline-client", "version": "9.9"},
        "io.modelcontextprotocol/clientCapabilities": {},
    }}});
    // One write: the next request shares a read with the end of the big line.
    let mut all = bytes.to_vec();
    all.extend_from_slice(format!("{list}\n").as_bytes());
    out.write_all(&all).await.unwrap();
    let mut seen = Vec::new();
    loop {
        let l = r.next_line().await.unwrap().expect("server closed");
        let v: Value = serde_json::from_str(&l).unwrap();
        let done = v["id"] == json!(*id);
        seen.push(v);
        if done {
            return seen;
        }
    }
}

/// Every answer to `bytes` and to the round trips after it. Requests run
/// concurrently, so the extra round trips give a request that was let through
/// the time to answer.
async fn answers(w: &mut World, bytes: &[u8]) -> Vec<Value> {
    let mut seen = answers_until_list(w, bytes).await;
    for _ in 0..3 {
        seen.extend(answers_until_list(w, b"").await);
    }
    seen
}

/// Reads answers until the one to `id`, so a request that runs past the
/// round trips in `answers` (a slow runner) is still seen. Bounded: a request
/// that never answers fails the test instead of hanging it.
async fn answers_until_id(w: &mut World, id: u64, mut seen: Vec<Value>) -> Vec<Value> {
    let Client::Raw { r, .. } = &mut w.client else {
        unreachable!()
    };
    let wait = async {
        while !seen.iter().any(|v| v["id"] == json!(id)) {
            let l = r.next_line().await.unwrap().expect("server closed");
            seen.push(serde_json::from_str(&l).unwrap());
        }
        seen
    };
    tokio::time::timeout(std::time::Duration::from_secs(30), wait)
        .await
        .unwrap_or_else(|_| panic!("no answer to request {id}"))
}

#[tokio::test]
async fn a_request_line_at_the_cap_is_served() {
    let mut w = world().await;
    let line = padded_call(900, MAX_REQUEST_LINE_BYTES);
    assert_eq!(line.len(), MAX_REQUEST_LINE_BYTES);
    let seen = answers(&mut w, line.as_bytes()).await;
    // It runs concurrently with the round trips; on a slow runner it can
    // answer after them.
    let seen = answers_until_id(&mut w, 900, seen).await;
    assert!(seen.iter().any(|v| v["id"] == json!(900)));
    assert!(seen.iter().all(|v| !v["id"].is_null()));
    assert_eq!(audit_rows(&w).await.len(), 1);
}

#[tokio::test]
async fn an_oversize_request_line_is_refused_and_the_connection_goes_on() {
    for len in [MAX_REQUEST_LINE_BYTES + 1, 3 * MAX_REQUEST_LINE_BYTES] {
        let mut w = world().await;
        let line = padded_call(900, len);
        // The connection still serves requests: the round trips complete.
        let seen = answers(&mut w, line.as_bytes()).await;
        // The request did not run, and the client is told one was refused. rmcp
        // 3.12 correlates the refusal with the request id it can read from the
        // line's prefix; an uncorrelatable one carries a null id.
        assert!(only_refused(&seen, 900), "{len}: {seen:?}");
        let refused: Vec<_> = seen
            .iter()
            .filter(|v| v["id"].is_null() || v["id"] == json!(900))
            .collect();
        // rmcp 3.12 answers with the request id and the line cap with a null one.
        assert!((1..=2).contains(&refused.len()), "{len}: {refused:?}");
        assert!(
            refused.iter().all(|v| v["error"]["code"] == json!(-32600)),
            "{len}"
        );
        assert!(audit_rows(&w).await.is_empty(), "{len}");
    }
}

#[tokio::test]
async fn an_oversize_line_with_a_complete_request_in_front_does_not_run_it() {
    let mut w = world().await;
    // A whole request, then spaces past the cap: cutting the line at the cap
    // must not leave something that parses.
    let mut line = padded_call(900, 1_000);
    line.pop();
    line.push_str(&" ".repeat(MAX_REQUEST_LINE_BYTES));
    line.push('\n');
    let seen = answers(&mut w, line.as_bytes()).await;
    assert!(only_refused(&seen, 900), "{seen:?}");
    assert!(audit_rows(&w).await.is_empty());
}

/// No answer to request `id` is a result: it is absent or an invalid-request refusal.
fn only_refused(seen: &[serde_json::Value], id: u64) -> bool {
    seen.iter()
        .filter(|v| v["id"] == json!(id))
        .all(|v| v.get("result").is_none() && v["error"]["code"] == json!(-32600))
}
