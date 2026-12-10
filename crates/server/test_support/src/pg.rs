//! A throwaway PostgreSQL database for tests, on the server named by
//! `PARLA_TEST_POSTGRES_URL` (a URL that may create databases). Without that
//! variable `TempDb::create` returns `None` after printing why, and the test
//! returns early.

#![allow(dead_code)]

use server_store::PostgresConfig;

/// A throwaway database on the server `PARLA_TEST_POSTGRES_URL` names; dropped at the end.
pub struct TempDb {
    base: PostgresConfig,
    pub name: String,
    pub cfg: PostgresConfig,
}

/// Runs blocking client code on its own thread, so it is safe inside an async test.
fn on_thread<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| s.spawn(f).join().expect("the helper thread did not panic"))
}

impl TempDb {
    pub fn create() -> Option<Self> {
        let Ok(url) = std::env::var("PARLA_TEST_POSTGRES_URL") else {
            eprintln!(
                "skipped: PARLA_TEST_POSTGRES_URL is not set (no PostgreSQL to test against)"
            );
            return None;
        };
        let base = PostgresConfig::new(&url, 8, false).expect("a valid PARLA_TEST_POSTGRES_URL");
        let name = format!("parla_test_{}", uuid_hex());
        on_thread(|| {
            let mut admin = base.connect().expect("the test PostgreSQL answers");
            admin
                .batch_execute(&format!("CREATE DATABASE {name}"))
                .unwrap();
        });
        let cfg = base.with_database(&name).unwrap();
        Some(Self { base, name, cfg })
    }
}

/// True when `PARLA_TEST_BACKEND=postgres` and `PARLA_TEST_POSTGRES_URL` is set:
/// the black-box suite then runs every server on its own PostgreSQL database.
pub fn suite_on_postgres() -> bool {
    std::env::var("PARLA_TEST_BACKEND").is_ok_and(|v| v == "postgres")
        && std::env::var("PARLA_TEST_POSTGRES_URL").is_ok()
}

/// True (after saying so) when the suite runs on PostgreSQL and the test
/// reads, locks or breaks the SQLite database file directly: it is about that
/// file, not about the server's behaviour.
pub fn sqlite_only(why: &str) -> bool {
    if suite_on_postgres() {
        eprintln!("skipped on PostgreSQL: {why}");
        return true;
    }
    false
}

/// Points `cfg` at a fresh database when the suite runs on PostgreSQL; the
/// returned guard drops it. Does nothing otherwise.
#[cfg(feature = "http")]
pub fn select_backend(cfg: &mut server_http::Config) -> Option<TempDb> {
    if !suite_on_postgres() {
        return None;
    }
    let db = TempDb::create()?;
    let mut pg = db.cfg.clone();
    pg.pool = 4;
    cfg.storage.backend = server_store::StorageBackend::Postgres;
    cfg.storage.postgres = Some(pg);
    Some(db)
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let (base, name) = (self.base.clone(), self.name.clone());
        on_thread(move || {
            if let Ok(mut admin) = base.connect() {
                let _ =
                    admin.batch_execute(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"));
            }
        });
    }
}

fn uuid_hex() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!(
        "{t:x}_{}_{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}
