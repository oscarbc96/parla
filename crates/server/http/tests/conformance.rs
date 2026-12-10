//! The protocol conformance suite (`server_conformance`) against the real server.

use test_support as common;

use common::http::TestServer;
use server_conformance::{Outcome, Settings, run};

fn settings(base: &str) -> Settings {
    Settings::new(
        base,
        ["alice", "bob", "carol"]
            .iter()
            .map(|h| format!("tok-{h}"))
            .collect(),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_server_passes_every_must_check() {
    let srv = TestServer::start().await;
    let report = run(&settings(&srv.base)).await.expect("suite runs");
    println!("{}", report.table());
    assert!(
        report.rows.len() > 150,
        "only {} checks ran",
        report.rows.len()
    );
    assert_eq!(
        report.must_failures(),
        0,
        "MUST failures:\n{}",
        report.failures()
    );
    assert_eq!(
        report.should_failures(),
        0,
        "SHOULD failures:\n{}",
        report.failures()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_server_exposes_a_report_and_every_check_ran_or_says_why_not() {
    let srv = TestServer::start().await;
    let mut s = settings(&srv.base);
    s.select.only = vec!["P3".into(), "P5".into(), "P12".into()];
    let report = run(&s).await.expect("suite runs");
    for r in &report.rows {
        if let Outcome::Skip(why) = &r.outcome {
            assert!(!why.is_empty(), "{} skipped without a reason", r.id);
        }
    }
    let j = report.json();
    assert_eq!(j["summary"]["must_failed"], 0, "{}", report.failures());
    assert!(j["checks"].as_array().is_some_and(|c| !c.is_empty()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_and_skip_select_checks_by_prefix() {
    let srv = TestServer::start().await;
    let mut s = settings(&srv.base);
    s.select.only = vec!["P3.".into()];
    s.select.skip = vec!["P3.2".into()];
    let report = run(&s).await.expect("suite runs");
    assert!(
        report
            .rows
            .iter()
            .all(|r| r.id.starts_with("P3.") && !r.id.starts_with("P3.2"))
    );
    assert!(!report.rows.is_empty());
}
