//! The scheduler (spec 5.6): a jobs table with due times and leases, one task
//! that sleeps until the earliest due time and wakes on insert, bounded
//! retries with backoff, crash safety, idempotent handlers, housekeeping, and
//! claims that a run loses when it lapses.

use test_support as common;

use common::convs_people::{SEC, T0, clock, events_of, quiet};
use common::http::{Opts, TestServer};
use common::kept::count;
use parla_server::store::sql;
use serde_json::json;

fn db(srv: &TestServer) -> rusqlite::Connection {
    rusqlite::Connection::open_with_flags(
        srv.dir.path().join("org.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap()
}

fn n(c: &rusqlite::Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn a_job_is_leased_once_and_picked_up_again_when_the_lease_expires() {
    let f = common::fx();
    let s = &f.s;
    let id = s
        .enqueue_job("test", T0 + 10 * SEC, &json!({"x": 1}), None)
        .unwrap();
    f.clock.set(T0);
    assert!(
        s.lease_job("w1", 30 * SEC).unwrap().is_none(),
        "not due yet"
    );
    assert_eq!(s.next_job_due().unwrap(), Some(T0 + 10 * SEC));
    f.clock.set(T0 + 10 * SEC);
    let j = s.lease_job("w1", 30 * SEC).unwrap().expect("due");
    assert_eq!(
        (j.id.as_str(), j.kind.as_str(), j.attempts),
        (id.as_str(), "test", 1)
    );
    assert_eq!(j.payload["x"], 1);
    // Leased: nobody else gets it, and the next wake-up is the lease expiry.
    assert!(s.lease_job("w2", 30 * SEC).unwrap().is_none());
    assert_eq!(s.next_job_due().unwrap(), Some(T0 + 40 * SEC));
    // The worker crashed: after the lease the job is taken again.
    f.clock.set(T0 + 41 * SEC);
    let again = s.lease_job("w2", 30 * SEC).unwrap().expect("lease expired");
    assert_eq!((again.id, again.attempts), (j.id.clone(), 2));
    assert!(s.finish_job(&j.id, &again.claim).unwrap());
    assert!(s.lease_job("w2", 30 * SEC).unwrap().is_none());
    assert_eq!(s.next_job_due().unwrap(), None);
}

#[test]
fn failures_back_off_and_stop_after_five_attempts() {
    let f = common::fx();
    let s = &f.s;
    s.enqueue_job("flaky", T0, &json!({}), None).unwrap();
    f.clock.set(T0);
    let mut waits = vec![];
    for round in 1..=5 {
        let j = s.lease_job("w", 30 * SEC).unwrap().expect("due");
        assert_eq!(j.attempts, round);
        let now = f.clock.now_us();
        let alive =
            s.fail_job(&j.id, &j.claim, "boom").unwrap() == parla_server::store::JobFailure::Retry;
        if round < 5 {
            assert!(alive);
            let due = s.next_job_due().unwrap().unwrap();
            waits.push(due - now);
            f.clock.set(due);
        } else {
            assert!(!alive, "the fifth failure drops the job");
        }
    }
    assert!(
        waits.windows(2).all(|w| w[1] >= 2 * w[0] - 1),
        "exponential: {waits:?}"
    );
    assert!(waits[0] >= 5 * SEC);
    assert_eq!(s.next_job_due().unwrap(), None);
}

#[test]
fn a_job_with_a_key_is_queued_once() {
    let f = common::fx();
    let a =
        f.s.enqueue_job("k", T0 + 5, &json!({}), Some("only"))
            .unwrap();
    let b =
        f.s.enqueue_job("k", T0 + 9, &json!({}), Some("only"))
            .unwrap();
    assert_eq!(a, b);
    assert_eq!(f.s.next_job_due().unwrap(), Some(T0 + 5));
}

#[tokio::test]
async fn a_handler_run_twice_acts_once() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let item = a
        .sched_new(&g.id, "once only", T0 + 30 * SEC)
        .await
        .expect(201)
        .json();
    let st = srv.storage();
    let s = sql(&*st);
    clk.set(T0 + 31 * SEC);
    // Run the delivery by hand, twice, as a crash after commit would.
    let id = item["id"].as_str().unwrap();
    s.deliver_scheduled(id, &|_| parla_server::store::Perms::default())
        .unwrap();
    s.deliver_scheduled(id, &|_| parla_server::store::Perms::default())
        .unwrap();
    srv.state.wake_timers();
    let _ = quiet(&mut a.live().await).await;
    let posted = common::kept::texts(&a, &g.id).await;
    assert_eq!(posted.iter().filter(|t| *t == "once only").count(), 1);
}

#[tokio::test]
async fn an_insert_wakes_the_sleeping_task_for_an_earlier_job() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    let mut wa = a.live().await;
    // The task sleeps until the later job; the earlier one must still fire on time.
    a.remind_new(&json!({"text": "late", "at": T0 + 3600 * SEC}))
        .await
        .expect(201);
    a.remind_new(&json!({"text": "early", "at": T0 + 10 * SEC}))
        .await
        .expect(201);
    let _ = quiet(&mut wa).await;
    srv.advance(&clk, 11);
    let evs = events_of(&quiet(&mut wa).await);
    assert_eq!(count(&evs, "reminder_due"), 1);
    // And nothing runs while nothing is due: the next wake-up is the later job.
    let st = srv.storage();
    let due = sql(&*st).next_job_due().unwrap().unwrap();
    assert!(due > T0 + 11 * SEC);
}

#[tokio::test]
async fn housekeeping_trims_keys_orphans_and_the_event_log() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let clk = clock();
    let srv = TestServer::start_with_clock(
        clk.clone(),
        Opts {
            tweak: Box::new(|c| c.limits.event_log = 20),
            ..Opts::default()
        },
    )
    .await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    // An idempotency key, an unattached upload, and many events.
    a.bookmark_new(
        &g.id,
        &json!({"title": "k", "url": "https://example.org", "idempotency_key": "kk"}),
    )
    .await
    .expect(201);
    let t = a
        .create_file_resp("o.txt", "text/plain", 3, None)
        .await
        .expect(201)
        .json();
    for i in 0..60 {
        a.post(&g.id, &format!("m{i}")).await;
    }
    assert!(n(&db(&srv), "SELECT COUNT(*) FROM events") > 60);
    assert_eq!(
        n(
            &db(&srv),
            "SELECT COUNT(*) FROM idempotency WHERE key = 'bookmark:kk'"
        ),
        1
    );
    srv.advance(&clk, 2 * 3600);
    wait_until(|| n(&db(&srv), "SELECT COUNT(*) FROM events") <= 20).await;
    // The uploads are younger than a day, the keys than a week: still there.
    assert_eq!(
        n(
            &db(&srv),
            "SELECT COUNT(*) FROM idempotency WHERE key = 'bookmark:kk'"
        ),
        1
    );
    assert_eq!(
        n(
            &db(&srv),
            "SELECT COUNT(*) FROM files WHERE state = 'pending'"
        ),
        1
    );
    srv.advance(&clk, 25 * 3600);
    wait_until(|| {
        n(
            &db(&srv),
            "SELECT COUNT(*) FROM files WHERE state = 'pending'",
        ) == 0
    })
    .await;
    a.file_meta(t["file"]["id"].as_str().unwrap())
        .await
        .expect(404);
    srv.advance(&clk, 8 * 86_400);
    wait_until(|| {
        n(
            &db(&srv),
            "SELECT COUNT(*) FROM idempotency WHERE key = 'bookmark:kk'",
        ) == 0
    })
    .await;
    // The job table keeps a next due time for each; no tick. The other
    // housekeeping jobs are due at the same moment and run one after the
    // other, so wait until none is left due (a wake that never came would
    // leave one due for ever and fail here).
    let st = srv.storage();
    wait_until(|| sql(&*st).next_job_due().unwrap().unwrap() > clk.now_us()).await;
}

async fn wait_until(mut ok: impl FnMut() -> bool) {
    for _ in 0..400 {
        if ok() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    assert!(ok(), "condition not reached");
}

#[allow(clippy::module_inception)]
mod jobs {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use common::convs_people::{SEC, T0, clock};
    use common::http::TestServer;
    use parla_server::services::jobs::Probe;
    use parla_server::store::{JobFailure, sql};
    use parla_server_ext::{BoxFuture, JobSchedule};
    use serde_json::json;
    use test_support as common;
    use tokio::sync::Notify;

    #[test]
    fn a_lapsed_run_cannot_extend_finish_or_fail_the_run_that_took_over() {
        let f = common::fx();
        let s = &f.s;
        let id = s.enqueue_job("t", T0, &json!({}), None).unwrap();
        f.clock.set(T0);
        let a = s.lease_job("w", 30 * SEC).unwrap().expect("due");
        // The first run stalls past its lease; the same process claims again.
        f.clock.set(T0 + 31 * SEC);
        let b = s.lease_job("w", 30 * SEC).unwrap().expect("lapsed");
        assert_ne!(a.claim, b.claim, "each claim has its own token");
        assert!(!s.extend_lease(&id, &a.claim, 30 * SEC).unwrap());
        assert!(s.extend_lease(&id, &b.claim, 30 * SEC).unwrap());
        assert_eq!(s.fail_job(&id, &a.claim, "late").unwrap(), JobFailure::Lost);
        assert!(!s.finish_job(&id, &a.claim).unwrap());
        assert_eq!(s.jobs_of_kind("t").unwrap(), 1, "the new run's job stands");
        assert!(s.finish_job(&id, &b.claim).unwrap());
        assert_eq!(s.jobs_of_kind("t").unwrap(), 0);
    }

    struct Dropped(Arc<Notify>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.notify_one();
        }
    }

    #[tokio::test]
    async fn a_run_that_loses_its_claim_stops_and_does_not_finish_the_job() {
        let clk = clock();
        let srv = TestServer::start_clocked(clk.clone()).await;
        let started = Arc::new(Notify::new());
        let dropped = Arc::new(Notify::new());
        let (s2, d2) = (started.clone(), dropped.clone());
        let probe: Probe = Arc::new(move |k: &str| {
            let hold = k == "export";
            let (s2, d2) = (s2.clone(), d2.clone());
            Box::pin(async move {
                if hold {
                    let _guard = Dropped(d2);
                    s2.notify_one();
                    std::future::pending::<()>().await;
                }
            })
        });
        srv.state.jobs.set_probe(probe);
        let st = srv.storage();
        sql(&*st)
            .enqueue_job("export", T0 - 1, &json!({"id": "x_none"}), None)
            .unwrap();
        srv.state.wake_timers();
        tokio::time::timeout(Duration::from_secs(10), started.notified())
            .await
            .expect("the export started");
        // No heartbeat has run; the lease lapses and a second worker takes
        // the job over.
        clk.set(T0 + 61 * SEC);
        let thief = sql(&*st)
            .lease_job("thief", 60 * SEC)
            .unwrap()
            .expect("the lapsed lease can be taken");
        // The next heartbeat finds the claim gone and ends the first run.
        let mut stopped = false;
        for _ in 0..400 {
            srv.state.wake_timers();
            if tokio::time::timeout(Duration::from_millis(25), dropped.notified())
                .await
                .is_ok()
            {
                stopped = true;
                break;
            }
        }
        assert!(stopped, "the run kept going after it lost its claim");
        assert_eq!(sql(&*st).jobs_of_kind("export").unwrap(), 1);
        assert!(sql(&*st).finish_job(&thief.id, &thief.claim).unwrap());
    }

    struct Flaky {
        org: Mutex<String>,
        failing: AtomicBool,
        asked: AtomicU64,
        wake: Arc<Notify>,
    }

    impl JobSchedule for Flaky {
        fn notice(&self, _org: &str, _due_us: u64) {}
        fn next_due<'a>(
            &'a self,
            _class: &'a str,
        ) -> BoxFuture<'a, Result<Option<(String, u64)>, String>> {
            Box::pin(async move {
                self.asked.fetch_add(1, Ordering::SeqCst);
                if self.failing.load(Ordering::SeqCst) {
                    return Err("the storage is down".to_owned());
                }
                Ok(Some((self.org.lock().unwrap().clone(), 1)))
            })
        }
        fn waker(&self, _class: &str) -> Arc<Notify> {
            self.wake.clone()
        }
    }

    #[tokio::test]
    async fn a_failed_next_due_lookup_is_retried_not_slept_on_forever() {
        let sched = Arc::new(Flaky {
            org: Mutex::new(String::new()),
            failing: AtomicBool::new(true),
            asked: AtomicU64::new(0),
            wake: Arc::new(Notify::new()),
        });
        let srv = TestServer::start_built(|_| {}, {
            let s = sched.clone();
            move |b| b.job_schedule(s)
        })
        .await;
        // Waits of a few milliseconds instead of seconds.
        srv.state
            .jobs
            .set_retry_backoff(Duration::from_millis(1), Duration::from_millis(8));
        *sched.org.lock().unwrap() = srv.state.resolver.resolve(None, "/").unwrap().org_id;
        let st = srv.storage();
        sql(&*st)
            .enqueue_job("poll_close", 1, &json!({"id": "p_none"}), None)
            .unwrap();
        // Four loops, each asking again after growing waits, with nobody
        // waking them.
        let mut asks = 0;
        for _ in 0..400 {
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(5)).await;
            asks = sched.asked.load(Ordering::SeqCst);
            if asks >= 12 {
                break;
            }
        }
        assert!(
            asks >= 12,
            "the loops stopped asking after an error: {asks}"
        );
        sched.failing.store(false, Ordering::SeqCst);
        let mut ran = false;
        for _ in 0..400 {
            tokio::time::sleep(Duration::from_millis(5)).await;
            if sql(&*st).jobs_of_kind("poll_close").unwrap() == 0 {
                ran = true;
                break;
            }
        }
        assert!(ran, "the job never ran once the lookup worked again");
    }
}
