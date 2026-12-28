//! A blocking PostgreSQL connection on which every call has a deadline.
//!
//! The `postgres` crate offers none: a peer that goes silent without a reset
//! (a dead network, a hung server or pooler) keeps a call waiting for ever,
//! and a server-side `statement_timeout` cannot help, as its answer is never
//! read. So the store drives `tokio-postgres` itself, one runtime per
//! connection, and gives up on a call after [`Limits::client`]. A connection
//! a call was given up on is never used again.
//!
//! Like the `postgres` crate, this must not run inside an async runtime.

use std::fmt;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::runtime::Runtime;
use tokio::task::JoinHandle;
use tokio_postgres::types::ToSql;
use tokio_postgres::{Row, SimpleQueryMessage, Statement, ToStatement};

/// `statement_timeout` and `idle_in_transaction_session_timeout`, in
/// milliseconds, unless the connection string, the role or the database sets
/// its own.
const STATEMENT_MS: u64 = 120_000;
/// The most the client waits beyond the server's `statement_timeout`.
const MAX_GRACE: Duration = Duration::from_secs(30);
const MIN_GRACE: Duration = Duration::from_secs(1);
/// How long closing a healthy connection may take.
const CLOSE: Duration = Duration::from_secs(1);

/// Why a call failed.
#[derive(Debug)]
pub(crate) enum PgError {
    Db(tokio_postgres::Error),
    /// The database did not answer in time.
    TimedOut(Duration),
    /// An earlier call on this connection timed out.
    Broken,
}

impl PgError {
    pub(crate) fn as_db_error(&self) -> Option<&tokio_postgres::error::DbError> {
        match self {
            Self::Db(e) => e.as_db_error(),
            _ => None,
        }
    }
}

impl fmt::Display for PgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Db(e) => match std::error::Error::source(e) {
                Some(s) => write!(f, "{s}"),
                None => f.write_str("the connection failed"),
            },
            Self::TimedOut(d) => write!(f, "no answer within {} s", d.as_secs()),
            Self::Broken => f.write_str("the connection was given up after a timeout"),
        }
    }
}

/// What the client waits for one call when the server ends a statement after
/// `statement_ms` (0: no limit, and then none here either).
fn client_limit(statement_ms: u64) -> Option<Duration> {
    let server = Duration::from_millis(statement_ms);
    (statement_ms > 0).then(|| server + server.clamp(MIN_GRACE, MAX_GRACE))
}

/// Whether the store sets its own default over the server's value: only when
/// nobody chose one (no limit, from the built-in default or the server's file).
fn takes_default(ms: u64, source: &str) -> bool {
    ms == 0 && matches!(source, "default" | "configuration file")
}

/// The deadline of the calls of one connection.
struct Io<'a> {
    rt: &'a Runtime,
    limit: Option<Duration>,
    broken: &'a AtomicBool,
}

impl Io<'_> {
    fn run<T>(
        &self,
        f: impl Future<Output = Result<T, tokio_postgres::Error>>,
    ) -> Result<T, PgError> {
        if self.broken.load(Ordering::Relaxed) {
            return Err(PgError::Broken);
        }
        self.rt.block_on(async {
            match self.limit {
                Some(limit) => match tokio::time::timeout(limit, f).await {
                    Ok(r) => r.map_err(PgError::Db),
                    Err(_) => {
                        self.broken.store(true, Ordering::Relaxed);
                        Err(PgError::TimedOut(limit))
                    }
                },
                None => f.await.map_err(PgError::Db),
            }
        })
    }
}

macro_rules! statements {
    () => {
        pub(crate) fn prepare(&mut self, sql: &str) -> Result<Statement, PgError> {
            let (io, c) = self.split();
            io.run(c.prepare(sql))
        }

        pub(crate) fn batch_execute(&mut self, sql: &str) -> Result<(), PgError> {
            let (io, c) = self.split();
            io.run(c.batch_execute(sql))
        }

        pub(crate) fn execute<T: ?Sized + ToStatement>(
            &mut self,
            st: &T,
            params: &[&(dyn ToSql + Sync)],
        ) -> Result<u64, PgError> {
            let (io, c) = self.split();
            io.run(c.execute(st, params))
        }

        pub(crate) fn query<T: ?Sized + ToStatement>(
            &mut self,
            st: &T,
            params: &[&(dyn ToSql + Sync)],
        ) -> Result<Vec<Row>, PgError> {
            let (io, c) = self.split();
            io.run(c.query(st, params))
        }

        pub(crate) fn query_one<T: ?Sized + ToStatement>(
            &mut self,
            st: &T,
            params: &[&(dyn ToSql + Sync)],
        ) -> Result<Row, PgError> {
            let (io, c) = self.split();
            io.run(c.query_one(st, params))
        }
    };
}

/// One connection. See the module docs.
pub(crate) struct Client {
    /// `Some` until drop.
    inner: Option<tokio_postgres::Client>,
    connection: Option<JoinHandle<()>>,
    rt: Runtime,
    limit: Option<Duration>,
    broken: AtomicBool,
}

impl Client {
    /// Connects, within `connect_limit` for the whole exchange (the
    /// `connect_timeout` of `tokio-postgres` covers the socket only), and sets
    /// the statement limits.
    pub(crate) fn connect<T>(
        config: &tokio_postgres::Config,
        tls: T,
        connect_limit: Duration,
    ) -> Result<Self, PgError>
    where
        T: tokio_postgres::tls::MakeTlsConnect<tokio_postgres::Socket>,
        T::Stream: Send + 'static,
    {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime for the database connection");
        let connected = rt.block_on(async {
            tokio::time::timeout(connect_limit, config.connect(tls))
                .await
                .map_err(|_| PgError::TimedOut(connect_limit))?
                .map_err(PgError::Db)
        });
        let (client, connection) = connected?;
        // The error of a connection also reaches the call that hit it.
        let connection = rt.spawn(async move {
            let _ = connection.await;
        });
        let mut c = Self {
            inner: Some(client),
            connection: Some(connection),
            rt,
            limit: Some(connect_limit),
            broken: AtomicBool::new(false),
        };
        c.set_limits()?;
        Ok(c)
    }

    fn set_limits(&mut self) -> Result<(), PgError> {
        let rows = self.query(
            "SELECT name::text, setting::bigint, source::text FROM pg_settings
             WHERE name IN ('statement_timeout', 'idle_in_transaction_session_timeout')",
            &[],
        )?;
        let mut statement_ms = 0;
        for row in rows {
            let name: String = row.get(0);
            let mut ms = u64::try_from(row.get::<_, i64>(1)).unwrap_or(0);
            if takes_default(ms, row.get::<_, &str>(2)) {
                ms = STATEMENT_MS;
                // `name` is one of the two names of the query.
                self.batch_execute(&format!("SET {name} = {ms}"))?;
            }
            if name == "statement_timeout" {
                statement_ms = ms;
            }
        }
        self.limit = client_limit(statement_ms);
        Ok(())
    }

    /// Takes the limits off, for a migration: it may wait for another server
    /// to finish migrating, and may build an index over a large table. Do not
    /// put the connection back in the pool afterwards ([`Client::discard`]).
    pub(crate) fn unlimit(&mut self) -> Result<(), PgError> {
        self.batch_execute(
            "SET statement_timeout = 0; SET idle_in_transaction_session_timeout = 0",
        )?;
        self.limit = None;
        Ok(())
    }

    /// The pool closes this connection instead of reusing it.
    pub(crate) fn discard(&self) {
        self.broken.store(true, Ordering::Relaxed);
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.broken.load(Ordering::Relaxed) || self.inner.as_ref().is_none_or(|c| c.is_closed())
    }

    fn split(&mut self) -> (Io<'_>, &mut tokio_postgres::Client) {
        (
            Io {
                rt: &self.rt,
                limit: self.limit,
                broken: &self.broken,
            },
            self.inner.as_mut().expect("held until drop"),
        )
    }

    statements!();

    pub(crate) fn query_opt<T: ?Sized + ToStatement>(
        &mut self,
        st: &T,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Option<Row>, PgError> {
        let (io, c) = self.split();
        io.run(c.query_opt(st, params))
    }

    pub(crate) fn simple_query(&mut self, sql: &str) -> Result<Vec<SimpleQueryMessage>, PgError> {
        let (io, c) = self.split();
        io.run(c.simple_query(sql))
    }

    pub(crate) fn transaction(&mut self) -> Result<Transaction<'_>, PgError> {
        let (io, c) = self.split();
        let tx = io.run(c.transaction())?;
        Ok(Transaction { tx: Some(tx), io })
    }

    /// A read-only transaction on one consistent snapshot.
    pub(crate) fn snapshot(&mut self) -> Result<Transaction<'_>, PgError> {
        let (io, c) = self.split();
        let tx = io.run(
            c.build_transaction()
                .isolation_level(tokio_postgres::IsolationLevel::RepeatableRead)
                .read_only(true)
                .start(),
        )?;
        Ok(Transaction { tx: Some(tx), io })
    }
}

impl Drop for Client {
    /// Says goodbye to a healthy server, without waiting for a silent one.
    fn drop(&mut self) {
        let healthy = !self.is_closed();
        drop(self.inner.take());
        if let Some(connection) = self.connection.take()
            && healthy
        {
            let _ = self
                .rt
                .block_on(async { tokio::time::timeout(CLOSE, connection).await });
        }
    }
}

/// An open transaction: rolled back when dropped without [`Transaction::commit`].
pub(crate) struct Transaction<'a> {
    /// `Some` until commit or drop.
    tx: Option<tokio_postgres::Transaction<'a>>,
    io: Io<'a>,
}

impl<'a> Transaction<'a> {
    fn split(&mut self) -> (&Io<'a>, &tokio_postgres::Transaction<'a>) {
        (&self.io, self.tx.as_ref().expect("held until commit"))
    }

    statements!();

    pub(crate) fn commit(mut self) -> Result<(), PgError> {
        let tx = self.tx.take().expect("held until commit");
        self.io.run(tx.commit())
    }
}

impl Drop for Transaction<'_> {
    /// Waits for the rollback: a connection that only queued it would keep its
    /// locks while it sits in the pool.
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = self.io.run(tx.rollback());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_client_waits_a_little_longer_than_the_server() {
        let s = Duration::from_secs;
        assert_eq!(client_limit(0), None);
        assert_eq!(client_limit(100), Some(Duration::from_millis(1100)));
        assert_eq!(client_limit(2_000), Some(s(4)));
        assert_eq!(client_limit(STATEMENT_MS), Some(s(150)));
        assert_eq!(client_limit(600_000), Some(s(630)));
    }

    #[test]
    fn a_value_somebody_chose_is_kept() {
        assert!(takes_default(0, "default"));
        assert!(takes_default(0, "configuration file"));
        assert!(!takes_default(5_000, "configuration file"));
        for source in ["client", "user", "database", "database user"] {
            assert!(!takes_default(0, source), "{source}");
        }
    }
}
