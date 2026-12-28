//! PostgreSQL support: the connection pool, the schema migrations and the
//! `doctor` checks. The store itself is not duplicated here.
//!
//! # Design decision
//!
//! The per-area store code (about 28 000 lines, 1 600 statements) is written
//! once, against [`super::db::Connection`], a small trait object that mirrors
//! the slice of `rusqlite` the code uses (`execute`, `query_row`,
//! `query_map`, `prepare`, `optional`, `params!`) over an owned `Value` enum.
//! `SqlStorage` holds either back end:
//!
//! * SQLite: the connection is `rusqlite` itself, statements pass through
//!   unchanged, so behaviour and tests are untouched.
//! * PostgreSQL: the synchronous `postgres` client. Each statement is
//!   rewritten once by `db::dialect` (`?N` to `$N`, `INSERT OR IGNORE`,
//!   upserts with declared conflict targets, `json_extract`/`json_set`/
//!   `json_each`, `LIKE` to `ILIKE`, quoting of `user`/`group`, `parla_now()`,
//!   ...) and cached in a bounded map; prepared statements are cached per
//!   connection. Full-text search is not translated: `search.rs` has its own
//!   `tsvector` statements next to the FTS5 ones. Values travel as
//!   `Integer`/`Real`/`Text`/`Blob`; booleans stay 0/1 integers, as in the
//!   SQLite schema, and the PostgreSQL schema (`migrations_pg/`) mirrors the
//!   SQLite one (`rowid` is an identity column where the code uses it).
//!
//! Hand-porting every statement into a parallel module was rejected: it would
//! double the code to review and let the two back ends drift.
//!
//! # Write path (spec 5.4)
//!
//! Every mutation is one transaction that first takes one transaction-scoped
//! advisory lock for the organisation database ([`WRITE_LOCK`]), the
//! counterpart of SQLite's single writer. `seq` (the workspace row counter)
//! and `ts` are allocated under that lock and committed in lock order, so the
//! log has no gaps and `ts` is monotonic. A failure rolls everything back.
//! This repository is single node: the bus is in process and PostgreSQL is a
//! storage option, not a way to run several servers.

pub(crate) mod client;
mod config;
pub mod doctor;

pub use config::{PostgresConfig, StorageBackend, StorageConfig};

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use client::{Client, PgError};

use super::db::pg::{Handle, PgConn, StmtCache, to_sqlite_error};
use super::error::{Result, StoreError};
use super::migrate::{BINARY_LEVEL, latest_version};
use super::types::SchemaInfo;

/// Runs `f` on a helper thread when the caller is inside an async runtime:
/// the blocking client cannot run there. Outside a runtime it runs inline.
pub fn off_runtime<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::scope(|s| {
            s.spawn(f)
                .join()
                .unwrap_or_else(|e| std::panic::resume_unwind(e))
        })
    } else {
        f()
    }
}

/// The statement every write transaction starts with.
pub(crate) const WRITE_LOCK: &str =
    "SELECT pg_advisory_xact_lock(hashtextextended('parla:write', 0))";

fn pg(e: PgError) -> StoreError {
    StoreError::from(to_sqlite_error(e))
}

/// Every PostgreSQL migration, by version: the twin of each SQLite one.
const PG_FILES: &[(u32, &str)] = &[
    (1, include_str!("../migrations_pg/0001_init.sql")),
    (3, include_str!("../migrations_pg/0003_action_records.sql")),
];

/// The highest migration version of the PostgreSQL schema.
pub fn latest_pg_version() -> u32 {
    PG_FILES.iter().map(|f| f.0).max().unwrap_or(0)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A bounded set of connections: at most `max` are open, a caller waits
/// (blocked, not polling) when all are in use, a broken connection (closed, or
/// given up on after a timeout) is dropped and replaced on demand.
struct Pool {
    cfg: PostgresConfig,
    state: Mutex<PoolState>,
    freed: Condvar,
}

struct PoolState {
    idle: Vec<PgClient>,
    open: usize,
}

/// A connection and the statements prepared on it.
pub(crate) struct PgClient {
    client: Client,
    cache: StmtCache,
}

pub(crate) struct Lease<'a> {
    pool: &'a Pool,
    client: Option<PgClient>,
    /// Close the connection instead of pooling it.
    discard: bool,
}

impl Lease<'_> {
    /// Lifts the idle-in-transaction limit, for a transaction that does other
    /// I/O between its statements. The connection is closed afterwards, so the
    /// setting never reaches another caller.
    ///
    /// The server then probes the TCP connection, unless its operator chose
    /// other values: with no idle limit, that is how it learns that the host
    /// of an import died and frees the write lock. The system's own default is
    /// often two hours.
    pub(crate) fn lift_idle_limit(&mut self) -> Result<()> {
        self.discard = true;
        let (client, _) = self.parts();
        client
            .batch_execute(
                "SET idle_in_transaction_session_timeout = 0;
                 SELECT set_config(v.name, v.setting, false)
                 FROM (VALUES ('tcp_keepalives_idle', '30'),
                              ('tcp_keepalives_interval', '10'),
                              ('tcp_keepalives_count', '3')) AS v (name, setting)
                 JOIN pg_settings s ON s.name = v.name
                 WHERE s.source = 'default'",
            )
            .map_err(pg)
    }

    pub(crate) fn parts(&mut self) -> (&mut Client, &mut StmtCache) {
        let c = self.client.as_mut().expect("held until drop");
        (&mut c.client, &mut c.cache)
    }
}

impl std::ops::Deref for Lease<'_> {
    type Target = Client;
    fn deref(&self) -> &Self::Target {
        &self.client.as_ref().expect("held until drop").client
    }
}

impl std::ops::DerefMut for Lease<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.client.as_mut().expect("held until drop").client
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let mut client = self.client.take();
        let mut st = lock(&self.pool.state);
        match client.take_if(|c| !self.discard && !c.client.is_closed()) {
            Some(c) => st.idle.push(c),
            None => st.open -= 1,
        }
        drop(st);
        self.pool.freed.notify_one();
        // Closing talks to the server: not under the lock.
        drop(client);
    }
}

impl Pool {
    fn new(cfg: PostgresConfig) -> Self {
        Self {
            cfg,
            state: Mutex::new(PoolState {
                idle: vec![],
                open: 0,
            }),
            freed: Condvar::new(),
        }
    }

    pub(crate) fn get(&self) -> Result<Lease<'_>> {
        let mut st = lock(&self.state);
        loop {
            if let Some(c) = st.idle.pop() {
                if c.client.is_closed() {
                    st.open -= 1;
                    continue;
                }
                return Ok(Lease {
                    pool: self,
                    client: Some(c),
                    discard: false,
                });
            }
            if st.open < self.cfg.pool {
                st.open += 1;
                drop(st);
                return match self.cfg.client() {
                    Ok(c) => Ok(Lease {
                        pool: self,
                        client: Some(PgClient {
                            client: c,
                            cache: StmtCache::default(),
                        }),
                        discard: false,
                    }),
                    Err(e) => {
                        lock(&self.state).open -= 1;
                        self.freed.notify_one();
                        Err(StoreError::Internal(e))
                    }
                };
            }
            st = self.freed.wait(st).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// The connection pool of one organisation database.
pub struct PgPool {
    pool: Pool,
}

impl PgPool {
    /// Connects and brings the schema up to date (when `migrate`) under a
    /// session advisory lock.
    pub(crate) fn open(cfg: &PostgresConfig, migrate_now: bool) -> Result<(Self, SchemaInfo)> {
        let pool = Pool::new(cfg.clone());
        let schema = {
            let mut c = pool.get()?;
            if migrate_now {
                c.unlimit().map_err(pg)?;
            }
            let schema = migrate(&mut c, migrate_now);
            if migrate_now {
                c.discard();
            }
            schema?
        };
        Ok((Self { pool }, schema))
    }

    pub(crate) fn get(&self) -> Result<Lease<'_>> {
        self.pool.get()
    }

    /// One read on a consistent snapshot.
    pub(crate) fn read<T>(
        &self,
        now: u64,
        f: impl FnOnce(&super::db::Connection) -> Result<T>,
    ) -> Result<T> {
        Self::read_on(self.pool.get()?, now, f)
    }

    /// [`Self::read`] without the idle limit (see [`Lease::lift_idle_limit`]).
    pub(crate) fn read_across_io<T>(
        &self,
        now: u64,
        f: impl FnOnce(&super::db::Connection) -> Result<T>,
    ) -> Result<T> {
        let mut lease = self.pool.get()?;
        lease.lift_idle_limit()?;
        Self::read_on(lease, now, f)
    }

    fn read_on<T>(
        mut lease: Lease<'_>,
        now: u64,
        f: impl FnOnce(&super::db::Connection) -> Result<T>,
    ) -> Result<T> {
        let (client, cache) = lease.parts();
        let t = client.snapshot().map_err(pg)?;
        let conn = PgConn::new(Handle::Tx(t), cache, now);
        let v = f(&conn)?;
        if let Some(t) = conn.into_tx() {
            t.commit().map_err(pg)?;
        }
        Ok(v)
    }

    /// Whether the database answers (`doctor`).
    pub(crate) fn ping(&self) -> Result<()> {
        off_runtime(|| {
            let mut c = self.pool.get()?;
            c.simple_query("SELECT 1").map_err(pg)?;
            Ok(())
        })
    }

    /// The server version string (`doctor`).
    pub(crate) fn server_version(&self) -> Result<String> {
        off_runtime(|| {
            let mut c = self.pool.get()?;
            Ok(c.query_one("SHOW server_version", &[]).map_err(pg)?.get(0))
        })
    }
}

impl Drop for PgPool {
    /// The blocking clients must not be dropped inside an async runtime.
    fn drop(&mut self) {
        let idle = std::mem::take(&mut lock(&self.pool.state).idle);
        off_runtime(move || drop(idle));
    }
}

fn migrate(c: &mut Client, migrate: bool) -> Result<SchemaInfo> {
    debug_assert_eq!(latest_pg_version(), latest_version());
    // The schema is migrated under a session lock, so a second starter that
    // runs at the same moment waits here and then finds nothing to do.
    c.batch_execute("SELECT pg_advisory_lock(hashtextextended('parla:migrate', 0))")
        .map_err(pg)?;
    let r = migrate_locked(c, migrate);
    let _ = c.batch_execute("SELECT pg_advisory_unlock(hashtextextended('parla:migrate', 0))");
    r
}

fn migrate_locked(c: &mut Client, migrate: bool) -> Result<SchemaInfo> {
    c.batch_execute(
        "CREATE TABLE IF NOT EXISTS schema_meta (
           id BIGINT PRIMARY KEY CHECK (id = 1), version BIGINT NOT NULL, min_binary BIGINT NOT NULL);
         CREATE TABLE IF NOT EXISTS schema_applied (version BIGINT PRIMARY KEY);",
    )
    .map_err(pg)?;
    let meta = c
        .query_opt(
            "SELECT version, min_binary FROM schema_meta WHERE id = 1",
            &[],
        )
        .map_err(pg)?
        .map(|r| SchemaInfo {
            version: r.get::<_, i64>(0) as u32,
            min_binary: r.get::<_, i64>(1) as u32,
        });
    if let Some(info) = &meta
        && info.min_binary > BINARY_LEVEL
    {
        return Err(StoreError::SchemaTooNew {
            required: info.min_binary,
            binary: BINARY_LEVEL,
        });
    }
    let done: Vec<u32> = c
        .query("SELECT version FROM schema_applied", &[])
        .map_err(pg)?
        .iter()
        .map(|r| r.get::<_, i64>(0) as u32)
        .collect();
    let mut files: Vec<&(u32, &str)> = PG_FILES.iter().filter(|f| !done.contains(&f.0)).collect();
    files.sort_by_key(|f| f.0);
    if files.is_empty() {
        return Ok(meta.unwrap_or(SchemaInfo {
            version: latest_pg_version(),
            min_binary: 1,
        }));
    }
    if !migrate {
        return Err(StoreError::NeedsMigration {
            current: meta.map_or(0, |m| m.version),
            latest: latest_pg_version(),
        });
    }
    let mut version = meta.map_or(0, |m| m.version);
    let mut min_binary = meta.map_or(1, |m| m.min_binary);
    for (v, sql) in files {
        let mb = super::migrate::min_binary(sql);
        if mb > BINARY_LEVEL {
            return Err(StoreError::SchemaTooNew {
                required: mb,
                binary: BINARY_LEVEL,
            });
        }
        let mut t = c.transaction().map_err(pg)?;
        t.batch_execute(sql).map_err(pg)?;
        t.execute(
            "INSERT INTO schema_applied (version) VALUES ($1)",
            &[&i64::from(*v)],
        )
        .map_err(pg)?;
        version = version.max(*v);
        min_binary = min_binary.max(mb);
        t.execute(
            "INSERT INTO schema_meta (id, version, min_binary) VALUES (1, $1, $2)
             ON CONFLICT (id) DO UPDATE SET version = excluded.version, min_binary = excluded.min_binary",
            &[&i64::from(version), &i64::from(min_binary)],
        )
        .map_err(pg)?;
        t.commit().map_err(pg)?;
    }
    Ok(SchemaInfo {
        version,
        min_binary,
    })
}
