//! Waiting for something a test server does in the background: a condition,
//! a frame, an activity item, mail or an export.

use super::auto::*;
use super::http::*;
use parla_protocol::*;
use serde_json::Value;
use std::time::Duration;

pub async fn until_some_within_a_minute<T, F, Fut>(mut f: F) -> T
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<T>>,
{
    // A background job on a loaded runner can take far longer than a moment;
    // wait for the condition for a minute, not a fixed count of short sleeps.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(v) = f().await {
            return v;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("condition not reached in time");
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

pub async fn wait_export(c: &Client, path: &str) -> Value {
    for _ in 0..200 {
        let v = c.get(path).await.expect(200).json();
        match v["state"].as_str() {
            Some("done") => return v,
            Some("failed") => panic!("export failed: {v}"),
            _ => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
        }
    }
    panic!("export did not finish");
}

pub async fn until_some<T, F, Fut>(mut f: F) -> T
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<T>>,
{
    for _ in 0..200 {
        if let Some(v) = f().await {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("condition not reached in time");
}

pub async fn next_frame(ev: &mut Events, ty: &str) -> Value {
    for _ in 0..40 {
        let f = quiet_jsons(ev).await;
        if let Some(v) = of_kind(&f, ty).first() {
            return (*v).clone();
        }
    }
    panic!("no {ty} frame");
}

pub async fn until_items(c: &Client, ty: &str, n: usize) -> Vec<Value> {
    for _ in 0..100 {
        let v = c.activity(&format!("types={ty}")).await["items"]
            .as_array()
            .unwrap()
            .clone();
        if v.len() >= n {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no {ty} item in time");
}

pub async fn sleep_ms(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

/// Sends `active` and waits until the server has handled it (a `pong` to the
/// ping behind it proves the frames before it were read).
pub async fn active(e: &mut Events) {
    e.send_text(r#"{"type":"active"}"#).await;
    e.send_text(r#"{"type":"ping"}"#).await;
    loop {
        if matches!(e.frame().await, ServerFrame::Pong) {
            return;
        }
    }
}

pub async fn wait_mail(
    m: &parla_server::auth::CapturingMailer,
    n: usize,
) -> Vec<parla_server::auth::Mail> {
    for _ in 0..200 {
        if m.sent().len() >= n {
            return m.take();
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("expected {n} mails, got {}", m.sent().len());
}

/// Polls (real, short sleeps) until `f` holds.
pub async fn until_holds(what: &str, f: impl Fn() -> bool) {
    for _ in 0..800 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

pub async fn until_holds_within_a_minute(what: &str, f: impl Fn() -> bool) {
    // Background jobs on a loaded runner need a real deadline, not a fixed
    // count of short sleeps.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        if f() {
            return;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("timed out waiting for {what}");
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub async fn until<T, F, Fut>(mut f: F) -> T
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<T>>,
{
    for _ in 0..100 {
        if let Some(v) = f().await {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("condition not reached in time");
}

pub async fn none_of(ev: &mut Events, ty: &str) -> bool {
    of_kind(&quiet_jsons(ev).await, ty).is_empty()
}
