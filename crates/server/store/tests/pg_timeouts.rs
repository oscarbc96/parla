//! Limits on PostgreSQL connections (`PARLA_TEST_POSTGRES_URL`): a database
//! that stops answering cannot hang a call for ever. A small TCP proxy stands
//! between the store and the server (`test_support::pg::through_proxy`) and can
//! go silent, as a dead network does.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Duration;

use pg::TempDb;
use server_store::*;
use test_support::pg::{self, through_proxy};

/// The longest any call may take here: far above the limits the tests set.
const PATIENCE: Duration = Duration::from_secs(30);

/// Short limits an operator writes in the connection string.
const SHORT: &str = "connect_timeout=2&options=-c%20statement_timeout%3D2000\
%20-c%20idle_in_transaction_session_timeout%3D2000";

/// Runs `f` on its own thread and fails, instead of hanging, when it does not return.
fn returns<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || tx.send(f()));
    let got = rx.recv_timeout(PATIENCE);
    assert!(got.is_ok(), "{what} still waits after {PATIENCE:?}");
    got.unwrap()
}

fn open(cfg: PostgresConfig) -> Arc<SqlStorage> {
    Arc::new(returns("opening the store", move || {
        SqlStorage::open_pg(&cfg, OpenOptions::default()).unwrap()
    }))
}

fn setting(s: &SqlStorage, name: &str) -> String {
    let sql = format!("SELECT current_setting('{name}')");
    s.read(|c| Ok(c.query_row(&sql, [], |r| r.get::<_, String>(0))?))
        .unwrap()
}

#[test]
fn a_silent_database_fails_the_call_and_the_next_one_works() {
    let Some(db) = TempDb::create() else { return };
    let (cfg, net) = through_proxy(&db, SHORT);
    let s = open(cfg);
    s.create_org("Acme").unwrap();

    net.cut();
    let t = s.clone();
    let err = returns("a read on a silent connection", move || t.get_org()).unwrap_err();
    assert_eq!(err.code(), protocol::ErrorCode::ServerError, "{err}");

    let t = s.clone();
    let org = returns("the read after it", move || t.get_org()).unwrap();
    assert_eq!(org.name, "Acme");
}

#[test]
fn a_write_whose_commit_gets_no_answer_is_not_reported_as_saved() {
    let Some(db) = TempDb::create() else { return };
    let (cfg, net) = through_proxy(&db, SHORT);
    let s = open(cfg);

    let (t, n) = (s.clone(), net.clone());
    let saved = returns("a commit on a silent connection", move || {
        t.write(|_| {
            n.cut();
            Ok(())
        })
        .map(|_| ())
    });
    assert!(saved.is_err(), "the commit was never answered");

    // The dead session still holds the write lock until the server ends it.
    let t = s.clone();
    returns("the write after it", move || {
        t.write(|_| Ok(())).map(|_| ())
    })
    .unwrap();
}

#[test]
fn a_database_that_never_answers_the_connection_is_an_error() {
    let Some(db) = TempDb::create() else { return };
    let (cfg, net) = through_proxy(&db, SHORT);
    net.down.store(true, Ordering::SeqCst);
    let opened = returns("connecting", move || {
        SqlStorage::open_pg(&cfg, OpenOptions::default()).map(|_| ())
    });
    assert!(opened.is_err());
}

#[test]
fn statements_have_a_limit_and_the_operators_own_value_wins() {
    let Some(db) = TempDb::create() else { return };
    let s = SqlStorage::open_pg(&db.cfg, OpenOptions::default()).unwrap();
    assert_eq!(setting(&s, "statement_timeout"), "2min");
    assert_eq!(setting(&s, "idle_in_transaction_session_timeout"), "2min");

    let (cfg, _net) = through_proxy(&db, "options=-c%20statement_timeout%3D7000");
    let s = open(cfg);
    assert_eq!(setting(&s, "statement_timeout"), "7s");
}

#[test]
fn a_migration_waits_longer_than_a_statement_may() {
    let Some(db) = TempDb::create() else { return };
    // Another server is migrating: it holds the migration lock for a while.
    let cfg = db.cfg.clone();
    let (locked, is_locked) = mpsc::channel();
    let holder = std::thread::spawn(move || {
        let mut c = cfg.connect().unwrap();
        c.batch_execute("SELECT pg_advisory_lock(hashtextextended('parla:migrate', 0))")
            .unwrap();
        locked.send(()).unwrap();
        std::thread::sleep(Duration::from_secs(5));
    });
    is_locked.recv().unwrap();
    let (cfg, _net) = through_proxy(&db, SHORT);
    let opened = returns("migrating", move || {
        SqlStorage::open_pg(&cfg, OpenOptions::default()).map(|_| ())
    });
    holder.join().unwrap();
    assert!(opened.is_ok(), "the migration was cut: {opened:?}");
}

/// The idle limit is lifted for a transaction that copies files between its
/// statements, and the connection it was lifted on goes to nobody else,
/// however that transaction ended.
#[test]
fn the_lifted_idle_limit_does_not_reach_the_next_caller() {
    const IDLE: &str = "idle_in_transaction_session_timeout";
    let Some(db) = TempDb::create() else { return };
    let s = SqlStorage::open_pg(&db.cfg, OpenOptions::default()).unwrap();
    s.create_org("Acme").unwrap();
    let sql = format!("SELECT current_setting('{IDLE}')");
    let failed = || StoreError::Internal("the copy failed".into());

    for fails in [false, true] {
        let mut inside = String::new();
        let r = s.read_across_io(|c| {
            inside = c.query_row(&sql, [], |r| r.get(0))?;
            if fails { Err(failed()) } else { Ok(()) }
        });
        assert_eq!((inside.as_str(), r.is_err()), ("0", fails), "the export");
        assert_eq!(setting(&s, IDLE), "2min", "a read after an export");

        let mut inside = String::new();
        let r = s.write_across_io(|t| {
            inside = t.conn.query_row(&sql, [], |r| r.get(0))?;
            if fails { Err(failed()) } else { Ok(()) }
        });
        assert_eq!((inside.as_str(), r.is_err()), ("0", fails), "the import");
        assert_eq!(setting(&s, IDLE), "2min", "a read after an import");
        let next = s
            .write(|t| Ok(t.conn.query_row(&sql, [], |r| r.get::<_, String>(0))?))
            .unwrap();
        assert_eq!(next.value, "2min", "a write after an import");
    }
}

/// Without the idle limit, only the TCP connection tells the database that the
/// host of an import died while it held the write lock.
#[test]
fn a_transaction_without_an_idle_limit_has_the_server_probe_the_client() {
    let Some(db) = TempDb::create() else { return };
    let s = SqlStorage::open_pg(&db.cfg, OpenOptions::default()).unwrap();
    let sql = "SELECT current_setting('tcp_keepalives_idle') || ' '
                   || current_setting('tcp_keepalives_interval') || ' '
                   || current_setting('tcp_keepalives_count')";
    let probes = s
        .write_across_io(|t| Ok(t.conn.query_row(sql, [], |r| r.get::<_, String>(0))?))
        .unwrap();
    assert_eq!(probes.value, "30 10 3");
}
