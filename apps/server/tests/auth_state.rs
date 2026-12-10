//! Sign-in state in the organisation's database: passkey challenges, the
//! setup token and throttle counters are rows there, so they survive a
//! restart; their writes run off the async threads and fail closed.

use test_support as common;

use common::fx;
use common::http::TestServer;
use parla_server::auth::passkey::{CHALLENGE_TTL_US, Challenges, Kind};
use parla_server::auth::{Throttle, ThrottleConfig};
use parla_server::store::{SqliteStorage, Storage, sql};
use std::sync::Arc;

const SEC: u64 = 1_000_000;

fn cfg(cap: usize) -> ThrottleConfig {
    ThrottleConfig {
        free_account: 2,
        free_address: 2,
        base_s: 10,
        max_s: 100,
        cap,
    }
}

#[test]
fn a_challenge_begun_on_one_handle_finishes_on_a_reopened_one() {
    let f = fx();
    let second = Arc::new(
        SqliteStorage::open(f.dir.path().join("org.db"), common::open_opts(&f.clock)).unwrap(),
    );
    let a = Challenges::new(Some(f.s.clone()));
    let b = Challenges::new(Some(second));
    let now = 1_000_000_000;
    let ch = a.issue(Kind::Assert, "s:x", now).unwrap();
    assert_eq!(b.take(Kind::Assert, "s:x", now), Some(ch));
    assert!(a.take(Kind::Assert, "s:x", now).is_none(), "single use");
    let _ = a.issue(Kind::Assert, "s:y", now).unwrap();
    assert!(
        b.take(Kind::Assert, "s:y", now + CHALLENGE_TTL_US + 1)
            .is_none()
    );
}

#[test]
fn throttle_counts_survive_a_restart() {
    let f = fx();
    let s: &dyn Storage = &*f.s;
    let now = 1_000 * SEC;
    {
        let t = Throttle::new(cfg(10));
        for _ in 0..4 {
            t.fail(s, "acct:x", now, 2);
        }
        assert!(t.check(s, "acct:x", now).is_err());
    }
    drop(f.s.clone());
    // A new throttle on a reopened handle sees the same lock-out.
    let again =
        SqliteStorage::open(f.dir.path().join("org.db"), common::open_opts(&f.clock)).unwrap();
    let t = Throttle::new(cfg(10));
    assert!(t.check(&again, "acct:x", now).is_err());
    assert_eq!(t.fails(&again, "acct:x"), 4);
    t.succeed(&again, "acct:x");
    assert_eq!(t.fails(s, "acct:x"), 0);
}

#[test]
fn reserving_counts_attempts_before_their_outcome_and_a_failure_costs_nothing_more() {
    let f = fx();
    let s: &dyn Storage = &*f.s;
    let t = Throttle::new(cfg(10));
    let now = 1_000 * SEC;
    for _ in 0..3 {
        assert!(t.reserve(s, &[("acct:x", 2)], now).is_ok());
    }
    assert!(t.reserve(s, &[("acct:x", 2)], now).is_err());
    let before = t.fails(s, "acct:x");
    t.fail(s, "acct:x", now, 2);
    assert_eq!(t.fails(s, "acct:x"), before);
    t.succeed(s, "acct:x");
    assert_eq!(t.fails(s, "acct:x"), 0);
}

#[test]
fn an_attempt_that_never_reports_stops_counting_after_two_minutes() {
    let f = fx();
    let s: &dyn Storage = &*f.s;
    let t = Throttle::new(cfg(10));
    let now = 1_000 * SEC;
    assert!(t.reserve(s, &[("addr:1.2.3.4", 2)], now).is_ok());
    assert_eq!(t.fails(s, "addr:1.2.3.4"), 1);
    assert!(
        t.reserve(s, &[("addr:1.2.3.4", 2)], now + 121 * SEC)
            .is_ok()
    );
    assert_eq!(t.fails(s, "addr:1.2.3.4"), 1);
}

#[test]
fn a_locked_row_is_never_evicted_to_make_room_and_the_table_is_bounded() {
    let f = fx();
    let s: &dyn Storage = &*f.s;
    let t = Throttle::new(cfg(2));
    let now = 1_000 * SEC;
    for _ in 0..5 {
        t.fail(s, "acct:locked", now, 2);
    }
    for i in 0..20 {
        t.fail(s, &format!("acct:other{i}"), now + 1, 2);
    }
    assert!(t.check(s, "acct:locked", now + 2).is_err());
    assert!(t.len(s) <= 4, "len {}", t.len(s));
}

#[test]
fn housekeeping_removes_expired_state_and_forgotten_throttle_rows() {
    let f = fx();
    let s: &dyn Storage = &*f.s;
    let now = 1_000 * SEC;
    let c = Challenges::new(Some(f.s.clone()));
    c.issue(Kind::Assert, "s:old", now).unwrap();
    Throttle::new(cfg(10)).fail(s, "acct:old", now, 0);
    let later = now + 10_000 * SEC;
    assert!(sql(s).auth_state_purge(later, 100).unwrap() >= 2);
    assert_eq!(sql(s).throttle_len().unwrap(), 0);
    assert_eq!(c.len(later), 0);
}

#[tokio::test]
async fn the_setup_token_is_kept_in_the_database() {
    let srv = TestServer::start_with(common::http::Opts {
        tweak: Box::new(|c| {
            c.dev_tokens.clear();
            c.seed_demo = false;
            c.auth.setup_token = Some(["setup", "-", "value"].concat());
        }),
        ..Default::default()
    })
    .await;
    assert!(srv.state.auth.setup_open().await);
    assert!(srv.state.auth.setup_token_ok("setup-value").await);
    let n = sql(&*srv.storage())
        .auth_state_get("setup", "token", 0)
        .unwrap();
    assert_eq!(n.as_deref(), Some("setup-value"));
    srv.state.auth.close_setup().await;
    assert!(!srv.state.auth.setup_open().await);
}

#[tokio::test]
async fn a_challenge_and_throttle_counts_begun_before_a_restart_are_there_after_it() {
    if common::pg::sqlite_only("it reopens one SQLite file through the data directory") {
        return;
    }
    let a = TestServer::start().await;
    let dir = a.dir.path().to_owned();
    let b = TestServer::start_with(common::http::Opts {
        tweak: Box::new(move |c| {
            c.seed_demo = false;
            c.data_dir = dir;
        }),
        ..Default::default()
    })
    .await;
    let now = a.state.auth.now_us();
    let ch = a
        .state
        .auth
        .passkeys()
        .issue(Kind::Assert, "s:shared", now)
        .unwrap();
    assert_eq!(
        b.state.auth.passkeys().take(Kind::Assert, "s:shared", now),
        Some(ch)
    );
    // The throttle counts are rows of the same database.
    a.state.auth.throttle_fail("acct:shared", 0).await;
    assert_eq!(b.state.auth.throttle_fails("acct:shared").await, 1);
}

mod signin {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::ThreadId;

    use common::auth::*;
    use parla_server::auth::passkey::{Challenges, Kind};
    use parla_server::auth::{Auth, AuthConfig, Denied};
    use parla_server::store::{Clock, ManualClock, OpenOptions, SqliteStorage, sql};
    use test_support as common;

    /// The store's clock: notes the thread of every call (a write reads it).
    struct ThreadClock {
        inner: ManualClock,
        threads: Mutex<Vec<ThreadId>>,
        on: AtomicBool,
    }

    impl Clock for ThreadClock {
        fn now_us(&self) -> u64 {
            if self.on.load(Ordering::SeqCst) {
                self.threads
                    .lock()
                    .unwrap()
                    .push(std::thread::current().id());
            }
            self.inner.now_us()
        }
    }

    // One thread runs the whole test, so the thread that runs the async
    // code is the one an async worker would be.
    #[tokio::test(flavor = "current_thread")]
    async fn throttle_challenge_and_setup_writes_run_off_the_async_thread() {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(ThreadClock {
            inner: ManualClock::new(1_000_000_000),
            threads: Mutex::new(vec![]),
            on: AtomicBool::new(false),
        });
        let store = Arc::new(
            SqliteStorage::open(
                dir.path().join("org.db"),
                OpenOptions::default().with_clock(clock.clone()),
            )
            .unwrap(),
        );
        let auth = Auth::new(
            AuthConfig::default(),
            Arc::new(ManualClock::new(1_000_000_000)),
        );
        auth.set_store(store.clone());
        let here = std::thread::current().id();
        clock.on.store(true, Ordering::SeqCst);
        assert!(auth.throttle_reserve(&[("acct:x", 5)]).await.is_ok());
        auth.throttle_fail("acct:x", 5).await;
        auth.throttle_fail_many(&[("acct:y".to_owned(), 5)]).await;
        auth.throttle_succeed_many(&["acct:x".to_owned(), "acct:y".to_owned()])
            .await;
        let c: Challenges = auth.passkeys();
        let now = auth.now_us();
        let ch = c.issue_async(Kind::Assert, "s:a", now).await.unwrap();
        assert_eq!(c.take_async(Kind::Assert, "s:a", now).await, Some(ch));
        auth.close_setup().await;
        clock.on.store(false, Ordering::SeqCst);
        let threads = clock.threads.lock().unwrap().clone();
        assert!(threads.len() >= 6, "the writes ran: {}", threads.len());
        assert!(
            threads.iter().all(|t| *t != here),
            "a database write ran on the async thread"
        );
    }

    #[tokio::test]
    async fn the_throttle_does_not_let_attempts_through_when_it_cannot_write() {
        let f = common::fx();
        // Reads still work, writes fail: the counters' table is gone.
        let c = rusqlite::Connection::open(f.dir.path().join("org.db")).unwrap();
        c.execute_batch("DROP TABLE auth_throttle").unwrap();
        drop(c);
        let t = parla_server::auth::Throttle::new(Default::default());
        assert_eq!(
            t.reserve(&*f.s, &[("acct:x", 5)], 1_000),
            Err(Denied::Unavailable)
        );
    }

    #[tokio::test]
    async fn sign_in_answers_503_when_the_throttle_cannot_be_written() {
        if common::pg::sqlite_only("it breaks the SQLite file") {
            return;
        }
        let srv = start_empty(|_| {}).await;
        let mut b = Browser::new(&srv);
        let csrf = b.get("/setup").await.csrf();
        let c = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
        c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
        c.execute_batch("DROP TABLE auth_throttle").unwrap();
        drop(c);
        let p = b
            .post(
                "/setup",
                &[
                    ("csrf", &csrf),
                    ("setup_token", "setup-token-for-tests"),
                    ("workspace", "Acme"),
                    ("handle", "ada"),
                    ("display_name", "Ada"),
                    ("email", "ada@example.org"),
                    ("password", "owner passphrase here"),
                ],
            )
            .await;
        assert_eq!(p.status, 503);
        assert!(!p.header("retry-after").is_empty());
    }

    /// Commits made by other connections so far, as SQLite counts them.
    fn commits(c: &rusqlite::Connection) -> i64 {
        c.query_row("PRAGMA data_version", [], |r| r.get(0))
            .unwrap()
    }

    #[tokio::test]
    async fn a_wrong_password_costs_the_same_writes_for_known_and_unknown_accounts() {
        if common::pg::sqlite_only("it counts commits in the SQLite file") {
            return;
        }
        let srv = start().await;
        give_password(&srv, "alice", "correct horse battery staple");
        let watch = rusqlite::Connection::open_with_flags(
            srv.dir.path().join("org.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let mut deltas = vec![];
        for who in ["alice", "nobody-by-that-name"] {
            let mut b = Browser::new(&srv);
            let p = b.get(&authorize_path(&auth_req())).await;
            let csrf = p.csrf();
            let before = commits(&watch);
            let r = b
                .post(
                    "/signin",
                    &[
                        ("csrf", &csrf),
                        ("identifier", who),
                        ("password", "not the password"),
                    ],
                )
                .await;
            assert_eq!(r.status, 401);
            deltas.push(commits(&watch) - before);
        }
        assert!(deltas[0] > 0, "the failure is recorded: {deltas:?}");
        assert_eq!(deltas[0], deltas[1], "known and unknown differ: {deltas:?}");
    }

    #[test]
    fn a_generated_setup_token_expires_and_a_configured_one_replaces_it() {
        let f = common::fx();
        let clock = f.clock.clone();
        let get = |at: u64| sql(&*f.s).auth_state_get("setup", "token", at).unwrap();
        let mk = |token: Option<&str>| {
            let cfg = AuthConfig {
                setup_token: token.map(str::to_owned),
                ..AuthConfig::default()
            };
            let a = Auth::new(cfg, clock.clone());
            a.set_store(f.s.clone());
            a.open_setup();
            a
        };
        let t0 = clock.now_us();
        mk(None);
        let first = get(t0).expect("a token was generated");
        // A restart within the lifetime keeps it.
        mk(None);
        assert_eq!(get(t0).as_deref(), Some(first.as_str()));
        // Past its lifetime it is no longer valid, and a restart makes a new one.
        let later = t0 + parla_server::auth::SETUP_TTL_US + 1;
        assert_eq!(get(later), None, "a generated token has an expiry");
        clock.set(later);
        mk(None);
        let second = get(later).expect("regenerated at start");
        assert_ne!(first, second);
        // A token configured later replaces the stored one and does not expire.
        mk(Some("configured-value"));
        assert_eq!(get(later).as_deref(), Some("configured-value"));
        assert_eq!(
            get(later + 400 * 24 * 3_600 * 1_000_000).as_deref(),
            Some("configured-value")
        );
    }
}

#[test]
fn a_full_challenge_table_refuses_new_challenges_instead_of_evicting_live_ones() {
    use parla_server::auth::passkey::{CHALLENGE_CAP, Challenges, Kind};
    let f = common::fx();
    let c = Challenges::new(Some(f.s.clone()));
    let now = 1_000_000_000;
    for i in 0..CHALLENGE_CAP {
        let _ = c.issue(Kind::Assert, &format!("s:{i}"), now + i as u64);
    }
    let _ = c.issue(Kind::Assert, "s:extra", now + CHALLENGE_CAP as u64);
    assert!(
        c.take(Kind::Assert, "s:0", now).is_some(),
        "a live challenge was evicted to make room"
    );
    assert!(
        c.take(Kind::Assert, "s:extra", now).is_none(),
        "a challenge was issued although the table is full"
    );
}
