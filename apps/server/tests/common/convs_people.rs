//! Helpers of the conversation and people tests.
#![allow(dead_code, clippy::missing_panics_doc)]

use std::sync::Arc;
use std::time::Duration;

use parla_protocol::{DurableEvent, Ephemeral, Event, ServerFrame};
use parla_server::store::ManualClock;
use serde_json::{Value, json};

use super::http::{Client, Events, Got, Resp, TestServer, event_type};

/// 2026-11-20 12:00:00 UTC, a Friday, in microseconds.
pub const T0: u64 = 1_795_176_000_000_000;
pub const SEC: u64 = 1_000_000;

pub fn clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(T0))
}

impl TestServer {
    /// Moves the controllable clock and wakes the timers.
    pub fn advance(&self, clock: &ManualClock, secs: u64) {
        clock.advance(secs * SEC);
        self.state.wake_timers();
    }
}

impl TestServer {
    /// Sets the controllable clock to `us` and wakes the timers.
    pub fn advance_to(&self, clock: &ManualClock, us: u64) {
        clock.set(us);
        self.state.wake_timers();
    }
}

impl Client {
    pub async fn put_json(&self, path: &str, body: &Value) -> Resp {
        self.send(
            reqwest::Method::PUT,
            path,
            Some(serde_json::to_vec(body).unwrap()),
        )
        .await
    }

    pub async fn patch_conv(&self, conv: &str, body: &Value) -> Resp {
        self.patch_json(&self.wpath(&format!("/conversations/{conv}")), body)
            .await
    }

    pub async fn direct(&self, ids: &[&str]) -> Resp {
        self.post_json(
            &self.wpath("/conversations/direct"),
            &json!({ "user_ids": ids }),
        )
        .await
    }

    /// Opens a socket at the current head and consumes `hello`.
    pub async fn live(&self) -> Events {
        let mut e = self.events(None, None).await;
        e.hello().await;
        e
    }
}

/// Every frame until the socket is quiet for `quiet`.
pub async fn frames(e: &mut Events, quiet: Duration) -> Vec<ServerFrame> {
    let mut out = vec![];
    while let Got::Frame(f) = e.next(quiet).await {
        out.push(f);
    }
    out
}

pub async fn quiet(e: &mut Events) -> Vec<ServerFrame> {
    frames(e, Duration::from_millis(300)).await
}

pub fn events_of(fs: &[ServerFrame]) -> Vec<DurableEvent> {
    fs.iter()
        .filter_map(|f| match f {
            ServerFrame::Event(e) => Some(e.clone()),
            _ => None,
        })
        .collect()
}

pub fn ephemerals(fs: &[ServerFrame]) -> Vec<Ephemeral> {
    fs.iter()
        .filter_map(|f| match f {
            ServerFrame::Ephemeral(e) => Some(e.clone()),
            _ => None,
        })
        .collect()
}

/// `(user, active)` of the presence frames, in order.
pub fn presence(fs: &[ServerFrame]) -> Vec<(String, bool)> {
    ephemerals(fs)
        .into_iter()
        .filter_map(|e| match e {
            Ephemeral::Presence { user, active } => Some((user, active)),
            _ => None,
        })
        .collect()
}

pub fn typing_count(fs: &[ServerFrame]) -> usize {
    ephemerals(fs)
        .iter()
        .filter(|e| matches!(e, Ephemeral::Typing { .. }))
        .count()
}

pub fn types(evs: &[DurableEvent]) -> Vec<String> {
    evs.iter().map(|e| event_type(&e.event)).collect()
}

pub fn has(evs: &[DurableEvent], ty: &str) -> bool {
    evs.iter().any(|e| event_type(&e.event) == ty)
}

pub fn of<'a>(evs: &'a [DurableEvent], ty: &str) -> Vec<&'a Event> {
    evs.iter()
        .map(|e| &e.event)
        .filter(|e| event_type(e) == ty)
        .collect()
}

/// How long a test waits for a background condition (a job, a timer, a
/// socket frame): long enough for a loaded shared CI runner, never a sleep
/// that merely hopes the work finished.
pub const WAIT: Duration = Duration::from_secs(60);

/// Polls `f` until it returns `Some`, for at most [`WAIT`]. A background job
/// or timer is what the caller waits for, so the wait is a condition, not a
/// fixed sleep.
pub async fn poll<T, Fut>(what: &str, mut f: impl FnMut() -> Fut) -> T
where
    Fut: std::future::Future<Output = Option<T>>,
{
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        if let Some(v) = f().await {
            return v;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("timed out waiting for {what}");
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Reads durable events until `done` holds or [`WAIT`] passes, then returns
/// what arrived. Background work is awaited by condition instead of a short
/// quiet window.
pub async fn collect_events(
    e: &mut Events,
    mut done: impl FnMut(&[DurableEvent]) -> bool,
) -> Vec<DurableEvent> {
    let deadline = tokio::time::Instant::now() + WAIT;
    let mut out = vec![];
    loop {
        if done(&out) {
            return out;
        }
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return out;
        }
        match e.next(left).await {
            Got::Frame(ServerFrame::Event(ev)) => out.push(ev),
            Got::Frame(_) | Got::Ping => {}
            _ => return out,
        }
    }
}

/// Repeats `f` while the server answers `503 unavailable`, for at most
/// [`WAIT`]. The image paths say "try again shortly" when work over their
/// CPU budget; on a loaded machine the test waits instead of failing.
pub async fn retry_unavailable<Fut>(what: &str, mut f: impl FnMut() -> Fut) -> Resp
where
    Fut: std::future::Future<Output = Resp>,
{
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let r = f().await;
        if r.status != 503 {
            return r;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!(
                "{what} stayed unavailable: {}",
                String::from_utf8_lossy(&r.body)
            );
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Waits (at most `within`) for a frame that satisfies `want`.
pub async fn wait_for(
    e: &mut Events,
    within: Duration,
    mut want: impl FnMut(&ServerFrame) -> bool,
) -> Option<ServerFrame> {
    let end = tokio::time::Instant::now() + within;
    loop {
        let left = end.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return None;
        }
        match e.next(left).await {
            Got::Frame(f) if want(&f) => return Some(f),
            Got::Frame(_) | Got::Ping => {}
            _ => return None,
        }
    }
}
