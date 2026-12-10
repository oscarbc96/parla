//! Log and metrics redaction (D5, spec 9.5): drive a full flow with
//! recognisable canaries and prove none of them reaches the logs or `/metrics`.

use test_support as common;

use std::sync::{Arc, Mutex};

use common::auth::{self, REDIRECT, give_password};
use common::http::{Opts, TestServer};
use serde_json::json;

fn capture(srv: &TestServer) -> Arc<Mutex<Vec<String>>> {
    let lines: Arc<Mutex<Vec<String>>> = Arc::default();
    let l2 = lines.clone();
    srv.state
        .ops
        .log
        .set_sink(move |l| l2.lock().unwrap().push(l.to_owned()));
    lines
}

async fn drive(srv: &TestServer) -> Vec<String> {
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    // Sign-in: a failed bearer, a failed code exchange, then a real sign-in.
    reqwest::Client::new()
        .get(format!("{}/v1/session", srv.base))
        .bearer_auth("CANARY-BAD-BEARER-0001")
        .send()
        .await
        .unwrap();
    auth::exchange(srv, "CANARY-CODE-0002", "CANARY-VERIFIER-0003", REDIRECT).await;
    give_password(srv, "bob", "CANARY-password-phrase-0004");
    let bob = auth::sign_in(srv, "bob", "CANARY-password-phrase-0004").await;
    let b = bob.client(srv).await;
    // Post with canary text, canary query strings and a canary idempotency key.
    let m = a
        .post_json(
            &a.wpath(&format!(
                "/conversations/{}/messages?canary_q=CANARY-QUERY-0005",
                g.id
            )),
            &json!({"text": "CANARY-MESSAGE-TEXT-0006", "client_msg_id": "CANARY-CLIENT-ID-0007"}),
        )
        .await;
    m.expect(201);
    // Upload a file with a canary name and body.
    let body = b"CANARY-FILE-BODY-0008".to_vec();
    let t: protocol::UploadTicket = a
        .create_file_resp("CANARY-FILE-NAME-0009.txt", "text/plain", body.len(), None)
        .await
        .expect(201)
        .typed();
    a.put_bytes(&t, body).await.expect(204);
    a.complete_resp(&t.file.id).await.expect(200);
    // Search for the canary.
    let _ = b.search_resp("messages", "q=CANARY-SEARCH-0010").await;
    let _ = a
        .search_resp("messages", "q=CANARY-MESSAGE-TEXT-0006")
        .await;
    // A link preview request with a canary URL (never fetched by default).
    a.post(
        &g.id,
        "see https://CANARY-LINK-0011.example/path?token=CANARY-0012",
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    vec![bob.access, bob.refresh]
}

fn assert_clean(haystack: &str, what: &str, secrets: &[String]) {
    let lower = haystack.to_lowercase();
    assert!(
        !lower.contains("canary"),
        "{what} contains a canary:\n{haystack}"
    );
    for s in secrets {
        assert!(!haystack.contains(s.as_str()), "{what} contains a token");
    }
}

#[tokio::test]
async fn logs_and_metrics_never_carry_content_tokens_names_or_queries() {
    let srv = auth::start_with(|c| {
        c.ops.metrics_token = Some("scrape-secret-0013".into());
        c.dev_tokens = vec![
            ("tok-alice".into(), "alice".into()),
            ("tok-bob".into(), "bob".into()),
            ("tok-carol".into(), "carol".into()),
        ];
    })
    .await;
    let lines = capture(&srv);
    let secrets = drive(&srv).await;
    let logs = lines.lock().unwrap().join("\n");
    assert!(logs.lines().count() > 8, "requests were logged:\n{logs}");
    assert_clean(&logs, "the logs", &secrets);
    for t in ["tok-alice", "tok-bob", "scrape-secret-0013"] {
        assert!(!logs.contains(t), "{t} in logs");
    }
    // The request line has the documented fields and nothing else of the request.
    let line = logs
        .lines()
        .find(|l| {
            l.contains("route=/v1/workspaces/{w}/conversations/{c}/messages")
                && l.contains("status=201")
        })
        .unwrap_or_else(|| panic!("no post line:\n{logs}"));
    for k in ["method=POST", "request_id=req_", "duration_ms="] {
        assert!(line.contains(k), "{line}");
    }
    assert!(!line.contains('?'), "no query string: {line}");
    // Failed sign-ins reached the structured log as security events.
    assert!(
        logs.contains(" security "),
        "security events flow into the log:\n{logs}"
    );
    // Metrics: same rule.
    let m = reqwest::Client::new()
        .get(format!("{}/metrics", srv.base))
        .bearer_auth("scrape-secret-0013")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_clean(&m, "/metrics", &secrets);
    assert!(!m.contains("scrape-secret"));
    assert!(m.contains("parla_auth_failures_total"));
}

#[tokio::test]
async fn json_logs_are_one_object_per_line_with_the_same_discipline() {
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(|c| c.ops.log_json = true),
        ..Opts::default()
    })
    .await;
    let lines = capture(&srv);
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    a.post(&g.id, "CANARY-JSON-0001").await;
    srv.stranger().get("/v1/session?x=CANARY-Q-0002").await;
    let all = lines.lock().unwrap().clone();
    assert!(!all.is_empty());
    let mut saw_post = false;
    for l in &all {
        let v: serde_json::Value = serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}"));
        assert!(v["ts"].is_string() && v["level"].is_string() && v["msg"].is_string());
        if v["msg"] == "request" {
            assert!(v["status"].is_u64() && v["duration_ms"].is_u64());
            assert!(v["request_id"].as_str().unwrap().starts_with("req_"));
            saw_post |= v["method"] == "POST" && v["status"] == 201;
        }
        assert!(!l.to_lowercase().contains("canary"), "{l}");
    }
    assert!(saw_post);
}

#[tokio::test]
async fn the_log_level_filters_records() {
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(|c| c.ops.log_level = parla_server::ops::Level::Warn),
        ..Opts::default()
    })
    .await;
    let lines = capture(&srv);
    srv.client("alice")
        .await
        .get("/v1/session")
        .await
        .expect(200);
    assert!(lines.lock().unwrap().is_empty());
}
