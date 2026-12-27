//! Limits on PostgreSQL connections (`PARLA_TEST_POSTGRES_URL`): a database
//! that stops answering cannot hang a call for ever. A small TCP proxy stands
//! between the store and the server, and can go silent: it then keeps every
//! socket open, reads what arrives and passes nothing on, as a dead network
//! does.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use pg::TempDb;
use server_store::*;
use test_support::pg;

/// The longest any call may take here: far above the limits the tests set.
const PATIENCE: Duration = Duration::from_secs(30);

/// Short limits an operator writes in the connection string.
const SHORT: &str = "connect_timeout=2&options=-c%20statement_timeout%3D2000\
%20-c%20idle_in_transaction_session_timeout%3D2000";

#[derive(Default)]
struct Net {
    /// Connections accepted so far.
    accepted: AtomicUsize,
    /// Connections numbered below this are silent.
    silent_below: AtomicUsize,
    /// Every new connection is silent too.
    down: AtomicBool,
}

impl Net {
    fn silent(&self, id: usize) -> bool {
        self.down.load(Ordering::SeqCst) || id < self.silent_below.load(Ordering::SeqCst)
    }

    /// The open connections die without a reset; new ones work.
    fn cut(&self) {
        self.silent_below
            .store(self.accepted.load(Ordering::SeqCst), Ordering::SeqCst);
    }
}

fn pump(net: Arc<Net>, id: usize, mut from: TcpStream, mut to: TcpStream) {
    let mut buf = [0u8; 16 * 1024];
    loop {
        match from.read(&mut buf) {
            Ok(n) if n > 0 => {
                if !net.silent(id) && to.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            _ => break,
        }
    }
    // A dead network does not tell the other side.
    if net.silent(id) {
        std::mem::forget(to);
    } else {
        let _ = to.shutdown(std::net::Shutdown::Both);
    }
}

fn proxy(server: String) -> (SocketAddr, Arc<Net>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let net = Arc::new(Net::default());
    let shared = net.clone();
    std::thread::spawn(move || {
        for client in listener.incoming().flatten() {
            let id = shared.accepted.fetch_add(1, Ordering::SeqCst);
            let upstream = TcpStream::connect(&server).expect("the test PostgreSQL answers");
            let (a, b) = (client.try_clone().unwrap(), upstream.try_clone().unwrap());
            let (up, down) = (shared.clone(), shared.clone());
            std::thread::spawn(move || pump(up, id, client, upstream));
            std::thread::spawn(move || pump(down, id, b, a));
        }
    });
    (addr, net)
}

/// The throwaway database of `db`, reached through a proxy, with `params` in
/// the connection string.
fn through_proxy(db: &TempDb, params: &str) -> (PostgresConfig, Arc<Net>) {
    let url = std::env::var("PARLA_TEST_POSTGRES_URL").unwrap();
    let target = db.cfg.describe();
    let server = target.split('/').next().unwrap().to_owned();
    let (addr, net) = proxy(server.clone());
    assert!(
        url.contains(&server),
        "the test URL names its host and port"
    );
    let base = url.replacen(&server, &addr.to_string(), 1);
    let (head, _) = base
        .rsplit_once('/')
        .expect("the test URL names a database");
    (with_params(&format!("{head}/{}", db.name), params), net)
}

fn with_params(url: &str, params: &str) -> PostgresConfig {
    let sep = if url.contains('?') { '&' } else { '?' };
    let url = if params.is_empty() {
        url.to_owned()
    } else {
        format!("{url}{sep}{params}")
    };
    PostgresConfig::new(&url, 4, false).unwrap()
}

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
