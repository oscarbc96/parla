//! The scheduler's job classes (spec 5.6): urgent, delivery, heavy and
//! housekeeping work each run in their own loop, a running job keeps its
//! lease, and the wake and next-due lookup is a seam.

use test_support as common;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::convs_people::{SEC, T0, clock};
use common::http::TestServer;
use parla_server_ext::{BoxFuture, JobSchedule};
use serde_json::json;
use server_http::services::jobs::{JobClass, Probe};
use server_http::store::sql;
use tokio::sync::Notify;

const WAIT: Duration = Duration::from_secs(5);

fn count(srv: &TestServer, kind: &str) -> i64 {
    i64::try_from(sql(&*srv.storage()).jobs_of_kind(kind).unwrap()).unwrap()
}

async fn until(mut ok: impl FnMut() -> bool) -> bool {
    for _ in 0..200 {
        if ok() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    ok()
}

/// Holds jobs of `kind` until `release` is notified; counts the starts.
fn hold(kind: &'static str, release: Arc<Notify>, started: Arc<AtomicU64>) -> Probe {
    Arc::new(move |k: &str| {
        let hold = k == kind;
        let (release, started) = (release.clone(), started.clone());
        Box::pin(async move {
            if hold {
                started.fetch_add(1, Ordering::SeqCst);
                release.notified().await;
            }
        })
    })
}

#[test]
fn every_kind_has_a_class_and_an_unknown_kind_is_housekeeping() {
    for k in [
        "call_ring",
        "call_idle",
        "scheduled_send",
        "reminder",
        "saved_due",
        "poll_close",
    ] {
        assert_eq!(JobClass::of(k), JobClass::Urgent, "{k}");
    }
    for k in ["push", "email_notify", "mail_send", "sub_delivery"] {
        assert_eq!(JobClass::of(k), JobClass::Delivery, "{k}");
    }
    for k in ["export", "wf_run", "wf_schedule"] {
        assert_eq!(JobClass::of(k), JobClass::Heavy, "{k}");
    }
    for k in ["hk_events", "hk_retention", "from_a_newer_binary"] {
        assert_eq!(JobClass::of(k), JobClass::Housekeeping, "{k}");
    }
}

#[tokio::test]
async fn a_slow_heavy_job_does_not_delay_an_urgent_one() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let release = Arc::new(Notify::new());
    let started = Arc::new(AtomicU64::new(0));
    srv.state
        .jobs
        .set_probe(hold("export", release.clone(), started.clone()));
    let st = srv.storage();
    // The export is the earlier job: a single worker would take it first.
    sql(&*st)
        .enqueue_job("export", T0 - 5, &json!({"id": "x_none"}), None)
        .unwrap();
    sql(&*st)
        .enqueue_job("poll_close", T0 - 1, &json!({"id": "p_none"}), None)
        .unwrap();
    srv.state.wake_timers();
    // The export is claimed by its own class worker, which may start after the
    // urgent one: wait until it runs, then the urgent job must still finish
    // while it is held.
    let export_running = until(|| started.load(Ordering::SeqCst) == 1).await;
    let urgent_done = until(|| count(&srv, "poll_close") == 0).await;
    let export_held = count(&srv, "export") == 1 && started.load(Ordering::SeqCst) == 1;
    release.notify_waiters();
    assert!(export_running, "the export never started");
    assert!(urgent_done, "the urgent job waited for the export");
    assert!(export_held, "the export was meant to be running");
    assert!(until(|| count(&srv, "export") == 0).await);
}

#[tokio::test]
async fn a_running_job_renews_its_lease_and_is_not_claimed_twice() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let release = Arc::new(Notify::new());
    let started = Arc::new(AtomicU64::new(0));
    srv.state
        .jobs
        .set_probe(hold("export", release.clone(), started.clone()));
    let st = srv.storage();
    let export = sql(&*st)
        .enqueue_job("export", T0 - 1, &json!({"id": "x_none"}), None)
        .unwrap();
    srv.state.wake_timers();
    assert!(until(|| started.load(Ordering::SeqCst) == 1).await);
    // 25 s, 50 s, 75 s, 100 s of job time: well past the 60 s lease. Each
    // step lets the heartbeat run on the injected clock.
    for step in 1..=4u64 {
        let target = T0 + step * 25 * SEC;
        let mut renewed = false;
        for _ in 0..200 {
            clk.set(target);
            srv.state.wake_timers();
            tokio::time::sleep(Duration::from_millis(25)).await;
            // The lease must reach beyond the clock by most of a lease.
            let due = sql(&*st).next_job_due().unwrap().unwrap();
            if due > target + 30 * SEC {
                renewed = true;
                break;
            }
        }
        assert!(renewed, "the lease was not renewed at step {step}");
        // Another job falls due between the look above and the claim below, as
        // the housekeeping jobs do when the server queues them late.
        sql(&*st)
            .enqueue_job("poll_close", target, &json!({"id": "p_none"}), None)
            .unwrap();
        let second = sql(&*st).lease_job("other", 60 * SEC).unwrap();
        eprintln!("LAB forced step {step}: export {export}, second lease {second:?}");
        assert!(
            second.is_none(),
            "a second worker claimed the running job at step {step}"
        );
    }
    assert_eq!(started.load(Ordering::SeqCst), 1, "claimed a second time");
    release.notify_waiters();
    assert!(until(|| count(&srv, "export") == 0).await);
}

/// LAB (temporary): the test as it was on main, printing what was leased.
#[tokio::test]
async fn lab_original() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let release = Arc::new(Notify::new());
    let started = Arc::new(AtomicU64::new(0));
    srv.state
        .jobs
        .set_probe(hold("export", release.clone(), started.clone()));
    let st = srv.storage();
    let export = sql(&*st)
        .enqueue_job("export", T0 - 1, &json!({"id": "x_none"}), None)
        .unwrap();
    srv.state.wake_timers();
    assert!(until(|| started.load(Ordering::SeqCst) == 1).await);
    for step in 1..=4u64 {
        let target = T0 + step * 25 * SEC;
        for _ in 0..200 {
            clk.set(target);
            srv.state.wake_timers();
            tokio::time::sleep(Duration::from_millis(25)).await;
            let hk = sql(&*st).jobs_of_kind("hk_events").unwrap();
            let due = sql(&*st).next_job_due().unwrap().unwrap();
            if due > target + 30 * SEC {
                let second = sql(&*st).lease_job("other", 60 * SEC).unwrap();
                assert!(
                    second.is_none(),
                    "LAB step {step}: export {export}; hk_events rows before the look: {hk}; due - T0 = {} s; second lease {second:?}",
                    (due - T0) / SEC
                );
                break;
            }
        }
    }
    release.notify_waiters();
}

// ------------------------------------------------------------- the seam

struct Custom {
    org: Mutex<String>,
    next: Mutex<Option<u64>>,
    notices: Mutex<Vec<(String, u64)>>,
    asked: AtomicU64,
    wake: Arc<Notify>,
}

impl JobSchedule for Custom {
    fn notice(&self, org: &str, due_us: u64) {
        self.notices.lock().unwrap().push((org.to_owned(), due_us));
    }
    fn next_due<'a>(
        &'a self,
        _class: &'a str,
    ) -> BoxFuture<'a, Result<Option<(String, u64)>, String>> {
        Box::pin(async move {
            self.asked.fetch_add(1, Ordering::SeqCst);
            let n = *self.next.lock().unwrap();
            Ok(n.map(|t| (self.org.lock().unwrap().clone(), t)))
        })
    }
    fn waker(&self, _class: &str) -> Arc<Notify> {
        self.wake.clone()
    }
}

#[tokio::test]
async fn a_custom_schedule_is_told_of_jobs_and_decides_when_the_loops_run() {
    let sched = Arc::new(Custom {
        org: Mutex::new(String::new()),
        next: Mutex::new(None),
        notices: Mutex::new(vec![]),
        asked: AtomicU64::new(0),
        wake: Arc::new(Notify::new()),
    });
    let srv = TestServer::start_built(|_| {}, {
        let s = sched.clone();
        move |b| b.job_schedule(s)
    })
    .await;
    let org = srv.state.resolver.resolve(None, "/").unwrap().org_id;
    *sched.org.lock().unwrap() = org.clone();
    let st = srv.storage();
    sql(&*st)
        .enqueue_job("poll_close", 1, &json!({"id": "p_none"}), None)
        .unwrap();
    // The server tells the schedule that a job changed.
    srv.state.jobs.wake();
    assert!(
        sched.notices.lock().unwrap().iter().any(|(o, _)| *o == org),
        "no notice for the organisation"
    );
    // The schedule says nothing is due: the job stays, however long we wait.
    sched.wake.notify_waiters();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(sched.asked.load(Ordering::SeqCst) > 0, "never consulted");
    assert_eq!(count(&srv, "poll_close"), 1);
    // The schedule says it is due: the loop runs it.
    *sched.next.lock().unwrap() = Some(1);
    let ran = tokio::time::timeout(WAIT, async {
        while count(&srv, "poll_close") != 0 {
            sched.wake.notify_waiters();
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await;
    assert!(ran.is_ok(), "the job did not run");
}

// -------------------------------------------------------------- exports

#[tokio::test]
async fn an_export_archive_lives_in_the_blob_store_and_downloads_from_there() {
    if common::pg::sqlite_only("it reads the SQLite file") {
        return;
    }
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let started = a
        .post_json("/v1/admin/exports", &json!({ "no_files": true }))
        .await
        .expect(202)
        .json();
    let id = started["id"].as_str().unwrap().to_owned();
    let c = rusqlite::Connection::open_with_flags(
        srv.dir.path().join("org.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let mut path = None;
    for _ in 0..200 {
        let p: Option<String> = c
            .query_row(
                "SELECT path FROM export_jobs WHERE id = ?1 AND state = 'done'",
                [&id],
                |r| r.get(0),
            )
            .ok();
        if p.is_some() {
            path = p;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let path = path.expect("the export did not finish");
    let key = path.strip_prefix("archive:").expect("an archive reference");
    // Nothing is left in the scratch directory.
    let left: Vec<_> = std::fs::read_dir(srv.dir.path().join("exports"))
        .map(|d| d.flatten().collect())
        .unwrap_or_default();
    assert!(left.is_empty(), "scratch left behind: {left:?}");
    // The bytes are in the disk blob store, and the link serves them.
    assert!(srv.dir.path().join("files").exists());
    let link = a
        .post_json(&format!("/v1/admin/exports/{id}/link"), &json!({}))
        .await
        .expect(200)
        .json();
    let got = reqwest::get(link["url"].as_str().unwrap()).await.unwrap();
    assert_eq!(got.status(), 200);
    let body = got.bytes().await.unwrap();
    assert!(body.len() > 512 && body.len() % 512 == 0, "a tar archive");
    use sha2::{Digest, Sha256};
    let digest: String = Sha256::digest(&body)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_ne!(
        digest, key,
        "an archive has a name of its own, not its digest"
    );
    assert_eq!(key.len(), 64);
}
