//! Operations (D5): health, readiness, drain, metrics and request ids.

use test_support as common;

use std::time::Duration;

use common::http::{Opts, TestServer};
use serde_json::json;

fn with_metrics_token() -> Opts {
    Opts {
        tweak: Box::new(|c| c.ops.metrics_token = Some("scrape-secret".into())),
        ..Opts::default()
    }
}

#[tokio::test]
async fn healthz_and_readyz_answer_without_a_token() {
    let srv = TestServer::start().await;
    let c = srv.stranger();
    let h = c.get("/healthz").await;
    h.expect(200);
    assert_eq!(h.json()["status"], "ok");
    let r = c.get("/readyz").await;
    r.expect(200);
    assert_eq!(r.json()["status"], "ready");
}

#[tokio::test]
async fn health_endpoints_also_answer_under_the_path_prefix() {
    let srv = TestServer::start_with(Opts {
        prefix: "/parla".into(),
        ..Opts::default()
    })
    .await;
    let c = srv.stranger();
    c.get("/healthz").await.expect(200);
    c.get("/readyz").await.expect(200);
}

#[tokio::test]
async fn readyz_is_503_while_draining_and_sockets_close_with_4010() {
    let mut srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let mut w = a.events(None, None).await;
    w.hello().await;
    srv.state.ops.begin_drain();
    let r = srv.stranger().get("/readyz").await;
    r.expect(503);
    assert_eq!(r.json()["status"], "draining");
    // Liveness is unaffected.
    srv.stranger().get("/healthz").await.expect(200);
    srv.stop().await;
    assert_eq!(w.close_code().await, Some(4010));
}

#[tokio::test]
async fn shutdown_does_not_wait_longer_than_the_drain_deadline() {
    let mut srv = TestServer::start_with(Opts {
        tweak: Box::new(|c| c.ops.drain_seconds = 1),
        ..Opts::default()
    })
    .await;
    // A request that never finishes: an upload that sends nothing.
    let a = srv.client("alice").await;
    let _w = a.events(None, None).await;
    let t = std::time::Instant::now();
    srv.stop().await;
    assert!(t.elapsed() < Duration::from_secs(4));
}

#[tokio::test]
async fn metrics_are_not_public_by_default() {
    let srv = TestServer::start().await;
    srv.stranger().get("/metrics").await.expect(404);
    srv.client("alice").await.get("/metrics").await.expect(404);
}

#[tokio::test]
async fn metrics_need_the_token_and_have_the_prometheus_shape() {
    let srv = TestServer::start_with(with_metrics_token()).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    a.post(&g.id, "hello").await;
    a.get(&format!("/v1/workspaces/{}/conversations", a.ws))
        .await
        .expect(200);
    srv.stranger().get("/metrics").await.expect(401);
    let bad = reqwest::Client::new()
        .get(format!("{}/metrics", srv.base))
        .bearer_auth("wrong")
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 401);
    let ok = reqwest::Client::new()
        .get(format!("{}/metrics", srv.base))
        .bearer_auth("scrape-secret")
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), 200);
    assert!(
        ok.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/plain; version=0.0.4")
    );
    let body = ok.text().await.unwrap();
    for needle in [
        "# TYPE parla_http_requests_total counter",
        "parla_http_requests_total{route=\"/v1/workspaces/{w}/conversations/{c}/messages\",status=\"201\"} 1",
        "# TYPE parla_http_request_duration_seconds histogram",
        "parla_http_request_duration_seconds_bucket{route=\"/v1/workspaces/{w}/conversations/{c}/messages\",le=\"+Inf\"} 1",
        "parla_http_request_duration_seconds_count{route=\"/v1/workspaces/{w}/conversations/{c}/messages\"} 1",
        "# TYPE parla_open_sockets gauge",
        "parla_events_appended_total",
        "parla_fanout_queue_depth",
        "parla_slow_consumer_cuts_total",
        "parla_db_busy_total",
        "parla_blob_bytes",
        "parla_job_runs_total",
        "parla_job_failures_total",
        "parla_auth_failures_total",
        "parla_build_info{version=",
    ] {
        assert!(body.contains(needle), "missing {needle}\n{body}");
    }
    // No ids in any label: the posted message's conversation id never appears.
    assert!(!body.contains(&g.id), "labels carry no ids");
    assert!(!body.contains(&a.ws));
    // Every sample line is `name{labels} value` or `name value`.
    for l in body
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let (_, v) = l.rsplit_once(' ').unwrap_or_else(|| panic!("bad line {l}"));
        v.parse::<f64>()
            .unwrap_or_else(|_| panic!("bad value in {l}"));
    }
}

#[tokio::test]
async fn open_sockets_and_events_are_counted() {
    let srv = TestServer::start_with(with_metrics_token()).await;
    let a = srv.client("alice").await;
    let mut w = a.events(None, None).await;
    w.hello().await;
    let g = a.conversation("general").await;
    a.post(&g.id, "one").await;
    a.post(&g.id, "two").await;
    let body = scrape(&srv).await;
    assert!(sample(&body, "parla_open_sockets") >= 1.0, "{body}");
    assert!(sample(&body, "parla_events_appended_total") >= 2.0);
    drop(w);
}

#[tokio::test]
async fn a_separate_metrics_listener_needs_no_token_unless_one_is_set() {
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(|c| c.ops.metrics_listen = Some("127.0.0.1:0".parse().unwrap())),
        ..Opts::default()
    })
    .await;
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let app = parla_server::ops::http::metrics_app(srv.state.clone());
    tokio::spawn(async move { axum::serve(l, app).await });
    // The main listener does not serve it when a separate one is configured.
    srv.stranger().get("/metrics").await.expect(404);
    let r = reqwest::get(format!("http://{addr}/metrics"))
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert!(r.text().await.unwrap().contains("parla_build_info"));
    assert_eq!(
        reqwest::get(format!("http://{addr}/healthz"))
            .await
            .unwrap()
            .status(),
        200
    );
}

#[tokio::test]
async fn every_response_has_a_request_id() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let r1 = a.get("/v1/session").await;
    let r2 = a.get("/v1/session").await;
    let (i1, i2) = (
        r1.headers["x-request-id"].to_str().unwrap().to_owned(),
        r2.headers["x-request-id"].to_str().unwrap().to_owned(),
    );
    assert!(i1.starts_with("req_") && i1 != i2);
    // Errors and unknown paths have one too, and a client-sent id is not echoed.
    let e = srv.stranger().get("/v1/session").await;
    e.expect(401);
    assert!(e.headers.contains_key("x-request-id"));
    let n = reqwest::Client::new()
        .get(format!("{}/no/such/path", srv.base))
        .header("x-request-id", "attacker-chosen")
        .send()
        .await
        .unwrap();
    assert_eq!(n.status(), 404);
    let got = n.headers()["x-request-id"].to_str().unwrap().to_owned();
    assert!(got.starts_with("req_"), "{got}");
    // Unknown paths are one `unmatched` series, not one per path.
    let body = srv.state.ops.metrics.render(&Default::default());
    assert!(body.contains("route=\"unmatched\""));
    assert!(!body.contains("no/such/path"));
    let _ = json!(null);
}

async fn scrape(srv: &TestServer) -> String {
    reqwest::Client::new()
        .get(format!("{}/metrics", srv.base))
        .bearer_auth("scrape-secret")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap()
}

fn sample(body: &str, name: &str) -> f64 {
    body.lines()
        .find(|l| l.starts_with(&format!("{name} ")))
        .and_then(|l| l.rsplit_once(' '))
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(-1.0)
}
