//! SQLite implementation: one writer connection (its mutex is the write
//! lock of spec 5.4), a small fixed pool of read-only connections, WAL.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use parla_server_ext::{ActionCursor, ActionPage, ActionRecord, NewAction};
use protocol::*;
use rusqlite::{Connection, OpenFlags, TransactionBehavior};

use super::clock::Clock;
use super::db::Connection as Db;
use super::error::{Result, StoreError};
use super::migrate;
use super::ops::{self, Tx};
use super::types::*;
use super::{Storage, frames};
use super::{actions, reactions, threads};

/// The store over either back end: SQLite (one database file) or PostgreSQL
/// (one database). The area code is written against [`Db`] and does not know
/// which one it runs on.
pub struct SqlStorage {
    backend: Backend,
    pub(crate) clock: Arc<dyn Clock>,
    limits: StoreLimits,
    schema: SchemaInfo,
    pub(crate) files: super::files::FilesExt,
    /// Seals secrets stored in the database (E1); unset when encryption is off.
    pub(crate) sealer: std::sync::OnceLock<Arc<crate::crypt::Sealer>>,
}

enum Backend {
    Sqlite {
        writer: Mutex<Connection>,
        readers: Vec<Mutex<Connection>>,
        next: AtomicUsize,
        /// Copies the write-ahead log back; stops when the store closes.
        _checkpoints: super::checkpoint::Checkpointer,
    },
    Postgres(super::pg::PgPool),
}

/// The store on SQLite (the name the tests and the SQLite code use).
pub type SqliteStorage = SqlStorage;

thread_local! {
    static STATEMENTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Statements run by counting read connections on the calling thread so far
/// (see `OpenOptions::count_statements`). A test takes the difference around
/// a call to prove a query count does not grow with the data.
pub fn statements_on_this_thread() -> u64 {
    STATEMENTS.with(std::cell::Cell::get)
}

/// `parla_now()` in SQL: the store's clock in microseconds, so queries that
/// compare against the time (an expired status) agree with a test's clock.
fn register_clock(conn: &Connection, clock: &Arc<dyn Clock>) -> rusqlite::Result<()> {
    let clock = clock.clone();
    conn.create_scalar_function(
        "parla_now",
        0,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8,
        move |_| Ok(clock.now_us().min(i64::MAX as u64) as i64),
    )
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SqlStorage {
    /// Opens (creating if needed) the database file of one organisation.
    pub fn open(path: impl AsRef<Path>, opts: OpenOptions) -> Result<Self> {
        let path = path.as_ref();
        let mut w = Connection::open(path)?;
        w.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 10000;",
        )?;
        register_clock(&w, &opts.clock)?;
        let schema = migrate::run(&mut w, opts.migrate)?;
        let mut readers = vec![];
        for _ in 0..opts.readers.max(1) {
            let r = Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            r.execute_batch("PRAGMA busy_timeout = 10000; PRAGMA query_only = ON;")?;
            register_clock(&r, &opts.clock)?;
            if opts.count_statements {
                let mut r = r;
                r.trace_v2(
                    rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
                    Some(|_: rusqlite::trace::TraceEvent<'_>| {
                        STATEMENTS.with(|c| c.set(c.get() + 1));
                    }),
                )?;
                readers.push(Mutex::new(r));
                continue;
            }
            readers.push(Mutex::new(r));
        }
        let checkpoints = super::checkpoint::Checkpointer::start(path, &mut w)?;
        Ok(Self {
            backend: Backend::Sqlite {
                writer: Mutex::new(w),
                readers,
                next: AtomicUsize::new(0),
                _checkpoints: checkpoints,
            },
            clock: opts.clock,
            limits: opts.limits,
            schema,
            files: Default::default(),
            sealer: Default::default(),
        })
    }

    /// The store's clock (microseconds).
    pub fn now_us(&self) -> u64 {
        self.clock.now_us()
    }

    pub fn schema_info(&self) -> Result<SchemaInfo> {
        Ok(self.schema)
    }

    /// Opens the organisation's PostgreSQL database and brings its schema up
    /// to date (when `opts.migrate`).
    pub fn open_pg(cfg: &super::PostgresConfig, opts: OpenOptions) -> Result<Self> {
        let (pool, schema) = super::pg::off_runtime(|| super::pg::PgPool::open(cfg, opts.migrate))?;
        Ok(Self {
            backend: Backend::Postgres(pool),
            clock: opts.clock,
            limits: opts.limits,
            schema,
            files: Default::default(),
            sealer: Default::default(),
        })
    }

    /// Whether the PostgreSQL database answers (`doctor`).
    pub fn ping(&self) -> Result<()> {
        self.pg_pool()
            .ok_or_else(|| StoreError::Internal("not a PostgreSQL store".into()))?
            .ping()
    }

    /// The PostgreSQL server version (`doctor`).
    pub fn server_version(&self) -> Result<String> {
        self.pg_pool()
            .ok_or_else(|| StoreError::Internal("not a PostgreSQL store".into()))?
            .server_version()
    }

    /// The PostgreSQL pool (`doctor`, tests).
    pub fn pg_pool(&self) -> Option<&super::pg::PgPool> {
        match &self.backend {
            Backend::Postgres(p) => Some(p),
            Backend::Sqlite { .. } => None,
        }
    }

    /// One transaction on the writer. Dropping on error rolls back, `seq`
    /// allocations included, so the log never has gaps. On PostgreSQL the
    /// transaction first takes the write lock of the organisation (a
    /// transaction-scoped advisory lock), the counterpart of SQLite's single
    /// writer: `seq` and `ts` are allocated and committed in lock order.
    pub fn write<T: Send>(
        &self,
        f: impl FnOnce(&mut Tx<'_>) -> Result<T> + Send,
    ) -> Result<Committed<T>> {
        self.write_in(false, f)
    }

    /// [`Self::write`] for a transaction that does other I/O between its
    /// statements (an import stores files): on PostgreSQL it has no
    /// idle-in-transaction limit.
    pub fn write_across_io<T: Send>(
        &self,
        f: impl FnOnce(&mut Tx<'_>) -> Result<T> + Send,
    ) -> Result<Committed<T>> {
        self.write_in(true, f)
    }

    fn write_in<T: Send>(
        &self,
        across_io: bool,
        f: impl FnOnce(&mut Tx<'_>) -> Result<T> + Send,
    ) -> Result<Committed<T>> {
        let collector = &self.files.collector;
        let r = if across_io {
            // This transaction may count on blobs the collector is about to
            // delete, and lasts long: they take turns.
            let _away = collector.hold();
            self.settle_doubts()
                .and_then(|()| self.write_raw(across_io, f))
        } else {
            self.write_raw(across_io, f)
        };
        let queued = r.as_ref().is_ok_and(|(_, queued)| *queued);
        // With neither the write lock nor a connection held: the blob store
        // may take its time.
        let armed = (queued || across_io && collector.waiting()) && self.collect_blobs();
        let (mut c, _) = r?;
        c.job_armed |= armed;
        Ok(c)
    }

    /// One transaction on the writer, without the collector. The flag says
    /// whether it queued blobs for deletion.
    pub(super) fn write_raw<T: Send>(
        &self,
        across_io: bool,
        f: impl FnOnce(&mut Tx<'_>) -> Result<T> + Send,
    ) -> Result<(Committed<T>, bool)> {
        let Backend::Sqlite { writer, .. } = &self.backend else {
            // Read here: the write runs on another thread.
            let source = super::actions::source();
            return super::pg::off_runtime(|| self.write_pg(source, across_io, f));
        };
        let mut guard = lock(writer);
        let now = self.clock.now_us();
        let tx = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut t = Tx {
            conn: &tx,
            now,
            events: vec![],
            replayed: false,
            limits: &self.limits,
            job_armed: Default::default(),
            ended_access: Default::default(),
            audience: Default::default(),
            actions: vec![],
            source: super::actions::source(),
        };
        let value = f(&mut t)?;
        let (events, replayed) = (std::mem::take(&mut t.events), t.replayed);
        let (job_armed, ended_access) = (t.job_armed.get(), t.ended_access.take());
        let audience = t.audience.take();
        let actions = std::mem::take(&mut t.actions);
        tx.commit()?;
        let c = Committed {
            value,
            events,
            replayed,
            job_armed,
            ended_access,
            audience,
            actions,
        };
        Ok((c, super::blob_gc::take_dirty()))
    }

    fn write_pg<T>(
        &self,
        source: super::actions::RecordSource,
        across_io: bool,
        f: impl FnOnce(&mut Tx<'_>) -> Result<T>,
    ) -> Result<(Committed<T>, bool)> {
        let Backend::Postgres(pool) = &self.backend else {
            unreachable!("write_pg is for PostgreSQL");
        };
        let mut lease = pool.get()?;
        if across_io {
            lease.lift_idle_limit()?;
        }
        let (client, cache) = lease.parts();
        let mut t = client
            .transaction()
            .map_err(super::db::pg::to_sqlite_error)?;
        t.batch_execute(super::pg::WRITE_LOCK)
            .map_err(super::db::pg::to_sqlite_error)?;
        // Read the clock once the lock is held, so `created` and `ts` follow lock order.
        let now = self.clock.now_us();
        let conn = super::db::pg::PgConn::new(t, cache, now);
        let mut tx = Tx {
            conn: &conn,
            now,
            events: vec![],
            replayed: false,
            limits: &self.limits,
            job_armed: Default::default(),
            ended_access: Default::default(),
            audience: Default::default(),
            actions: vec![],
            source,
        };
        let value = f(&mut tx)?;
        let (events, replayed) = (std::mem::take(&mut tx.events), tx.replayed);
        let (job_armed, ended_access) = (tx.job_armed.get(), tx.ended_access.take());
        let audience = tx.audience.take();
        let actions = std::mem::take(&mut tx.actions);
        conn.into_tx()
            .commit()
            .map_err(super::db::pg::to_sqlite_error)?;
        let c = Committed {
            value,
            events,
            replayed,
            job_armed,
            ended_access,
            audience,
            actions,
        };
        Ok((c, super::blob_gc::take_dirty()))
    }

    /// Runs `sql` on the writer connection outside a transaction (VACUUM).
    pub fn exec_writer(&self, sql: &str) -> Result<()> {
        match &self.backend {
            Backend::Sqlite { writer, .. } => lock(writer).execute_batch(sql)?,
            Backend::Postgres(_) => {}
        }
        Ok(())
    }

    /// Empties SQLite's write-ahead log; an error when it is not empty at the
    /// end.
    pub fn empty_log(&self) -> Result<()> {
        match &self.backend {
            Backend::Sqlite { writer, .. } => super::checkpoint::empty_log(&lock(writer)),
            Backend::Postgres(_) => Ok(()),
        }
    }

    /// One consistent snapshot on a pooled reader.
    pub fn read<T: Send>(&self, f: impl FnOnce(&Db) -> Result<T> + Send) -> Result<T> {
        self.read_in(false, f)
    }

    /// [`Self::read`] for a snapshot held across other I/O (an export copies
    /// files): on PostgreSQL it has no idle-in-transaction limit.
    pub fn read_across_io<T: Send>(&self, f: impl FnOnce(&Db) -> Result<T> + Send) -> Result<T> {
        self.read_in(true, f)
    }

    fn read_in<T: Send>(
        &self,
        across_io: bool,
        f: impl FnOnce(&Db) -> Result<T> + Send,
    ) -> Result<T> {
        let (readers, next) = match &self.backend {
            Backend::Sqlite { readers, next, .. } => (readers, next),
            Backend::Postgres(pool) => {
                let now = self.clock.now_us();
                return super::pg::off_runtime(|| {
                    if across_io {
                        pool.read_across_io(now, f)
                    } else {
                        pool.read(now, f)
                    }
                });
            }
        };
        let n = readers.len();
        let start = next.fetch_add(1, Ordering::Relaxed) % n;
        let guard = (0..n)
            .find_map(|k| readers[(start + k) % n].try_lock().ok())
            .unwrap_or_else(|| lock(&readers[start]));
        let tx = guard.unchecked_transaction()?;
        f(&tx)
    }
}

impl Storage for SqlStorage {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn create_org(&self, name: &str) -> Result<OrgInfo> {
        Ok(self.write(|t| ops::create_org(t, name))?.value)
    }
    fn get_org(&self) -> Result<OrgInfo> {
        self.read(ops::org)
    }
    fn epoch(&self) -> Result<String> {
        Ok(self.read(ops::org)?.epoch)
    }
    fn rotate_epoch(&self) -> Result<String> {
        Ok(self.write(ops::rotate_epoch)?.value)
    }

    fn create_workspace(&self, name: &str) -> Result<WorkspaceInfo> {
        Ok(self.write(|t| ops::create_workspace(t, name))?.value)
    }
    fn list_workspaces(&self) -> Result<Vec<WorkspaceInfo>> {
        self.read(ops::list_workspaces)
    }
    fn create_user(&self, new: NewUser) -> Result<User> {
        Ok(self.write(|t| ops::create_user(t, new))?.value)
    }
    fn get_user(&self, id: &str) -> Result<User> {
        self.read(|c| ops::get_user(c, id))
    }
    fn list_users(&self) -> Result<Vec<User>> {
        self.read(ops::list_users)
    }
    fn add_workspace_member(&self, ws: &str, user: &str, role: &str) -> Result<Committed<Member>> {
        self.write(|t| ops::add_workspace_member(t, ws, user, role))
    }
    fn workspace_role(&self, ws: &str, user: &str) -> Result<Option<String>> {
        self.read(|c| ops::workspace_role(c, ws, user))
    }
    fn list_members(&self, ws: &str) -> Result<Vec<Member>> {
        self.read(|c| ops::list_members(c, ws))
    }
    fn create_group(&self, ws: &str, name: &str, position: i64) -> Result<Committed<Group>> {
        self.write(|t| ops::create_group(t, ws, name, position))
    }
    fn list_groups(&self, ws: &str) -> Result<Vec<Group>> {
        self.read(|c| ops::list_groups(c, ws))
    }

    fn create_conversation(
        &self,
        ws: &str,
        actor: &str,
        req: CreateConversation,
    ) -> Result<Committed<Conversation>> {
        self.write(|t| ops::create_conversation(t, ws, actor, req))
    }
    fn open_direct(
        &self,
        ws: &str,
        actor: &str,
        user_ids: &[Id],
    ) -> Result<Committed<Conversation>> {
        self.write(|t| ops::open_direct(t, ws, actor, user_ids))
    }
    fn list_conversations(&self, ws: &str, user: &str) -> Result<Vec<Conversation>> {
        self.read(|c| ops::list_conversations(c, ws, user))
    }
    fn list_joinable(&self, ws: &str, user: &str) -> Result<Vec<Conversation>> {
        self.read(|c| ops::list_joinable(c, ws, user))
    }
    fn get_conversation(&self, ws: &str, user: &str, conv: &str) -> Result<Conversation> {
        self.read(|c| ops::conversation(c, ws, user, conv))
    }
    fn join_conversation(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
    ) -> Result<Committed<Conversation>> {
        self.write(|t| ops::join_conversation(t, ws, user, conv))
    }
    fn leave_conversation(&self, ws: &str, user: &str, conv: &str) -> Result<Committed<()>> {
        self.write(|t| ops::leave_conversation(t, ws, user, conv))
    }
    fn add_members(
        &self,
        ws: &str,
        actor: &str,
        conv: &str,
        user_ids: &[Id],
    ) -> Result<Committed<Conversation>> {
        self.write(|t| ops::add_members(t, ws, actor, conv, user_ids))
    }
    fn remove_member(
        &self,
        ws: &str,
        actor: &str,
        conv: &str,
        target: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| ops::remove_member(t, ws, actor, conv, target, false))
    }
    fn conversation_members(&self, ws: &str, user: &str, conv: &str) -> Result<Vec<Id>> {
        self.read(|c| ops::conversation_members(c, ws, user, conv))
    }

    fn post_message_as(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        post: PostMessage,
        perms: &Perms,
    ) -> Result<Committed<Message>> {
        self.write(|t| ops::post_message(t, ws, user, conv, post, perms))
    }
    fn get_message(&self, ws: &str, user: &str, conv: &str, ts: Micros) -> Result<Message> {
        self.read(|c| ops::get_message(c, ws, user, conv, ts))
    }
    fn edit_message(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: Micros,
        edit: EditMessage,
        perms: &Perms,
    ) -> Result<Committed<Message>> {
        self.write(|t| ops::edit_message(t, ws, user, conv, ts, edit, perms))
    }
    fn delete_message(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: Micros,
        perms: &Perms,
    ) -> Result<Committed<()>> {
        self.write(|t| ops::delete_message(t, ws, user, conv, ts, perms))
    }
    fn history(&self, ws: &str, user: &str, conv: &str, q: &HistoryQuery) -> Result<HistoryPage> {
        self.read(|c| ops::history(c, ws, user, conv, q, &self.limits))
    }
    fn history_around(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        around: Micros,
        limit: Option<u32>,
    ) -> Result<AroundPage> {
        self.read(|c| ops::history_around(c, ws, user, conv, around, limit, &self.limits))
    }

    fn conversation_audience(&self, conv: &str) -> Result<Vec<Id>> {
        self.read(|c| ops::conversation_audience(c, conv))
    }
    fn thread_replies(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        root: Micros,
        q: &ThreadQuery,
    ) -> Result<HistoryPage> {
        self.read(|c| ops::thread_replies(c, ws, user, conv, root, q, &self.limits))
    }

    fn set_read_marker(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: Micros,
    ) -> Result<Committed<ReadState>> {
        self.write(|t| ops::set_read_marker(t, ws, user, conv, ts))
    }
    fn get_read_marker(&self, ws: &str, user: &str, conv: &str) -> Result<ReadState> {
        self.read(|c| ops::read_state(c, ws, user, conv))
    }

    fn counts(&self, ws: &str, user: &str) -> Result<Vec<CountsEntry>> {
        self.read(|c| ops::counts(c, ws, user))
    }

    fn add_reaction(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: Micros,
        emoji: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| reactions::add(t, ws, user, conv, ts, emoji))
    }
    fn remove_reaction(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: Micros,
        emoji: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| reactions::remove(t, ws, user, conv, ts, emoji))
    }

    fn follow_thread(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        root: Micros,
    ) -> Result<Committed<()>> {
        self.write(|t| threads::follow(t, ws, user, conv, root))
    }
    fn unfollow_thread(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        root: Micros,
    ) -> Result<Committed<()>> {
        self.write(|t| threads::unfollow(t, ws, user, conv, root))
    }
    fn set_thread_read(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        root: Micros,
        ts: Micros,
    ) -> Result<Committed<()>> {
        self.write(|t| threads::set_read(t, ws, user, conv, root, ts))
    }
    fn thread_inbox(
        &self,
        ws: &str,
        user: &str,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Page<ThreadInboxItem>> {
        self.read(|c| threads::inbox(c, ws, user, cursor, limit))
    }

    fn set_prefs(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        prefs: ConversationPrefs,
    ) -> Result<Committed<Conversation>> {
        self.write(|t| ops::set_prefs(t, ws, user, conv, prefs))
    }
    fn set_general_channel(&self, ws: &str, conv: &str) -> Result<Committed<()>> {
        self.write(|t| ops::set_general(t, ws, conv))
    }

    fn bootstrap(&self, ws: &str, user: &str) -> Result<Bootstrap> {
        self.read(|c| ops::bootstrap(c, ws, user))
    }

    fn events_after(&self, ws: &str, user: &str, after: u64, limit: usize) -> Result<EventPage> {
        self.read(|c| ops::events_after(c, ws, user, after, limit))
    }
    fn events_raw(&self, ws: &str, after: u64, limit: usize) -> Result<Vec<EventRow>> {
        self.read(|c| ops::events_raw(c, ws, after, limit))
    }
    fn frames(&self, ws: &str, viewer: &str, rows: &[EventRow]) -> Result<Vec<DurableEvent>> {
        self.read(|c| frames::build_all(c, ws, viewer, rows, self.clock.now_us()))
    }
    fn log_head(&self, ws: &str) -> Result<u64> {
        self.read(|c| ops::head_seq(c, ws))
    }
    fn oldest_retained(&self, ws: &str) -> Result<u64> {
        self.read(|c| ops::oldest_retained(c, ws))
    }
    fn resume_decision(&self, ws: &str, after: u64, epoch: Option<&str>) -> Result<Resume> {
        self.read(|c| ops::resume_decision(c, ws, after, epoch))
    }
    fn trim_events(&self, ws: &str, policy: &TrimPolicy) -> Result<TrimStats> {
        Ok(self.write(|t| ops::trim_events(t, ws, policy))?.value)
    }
    fn trim_idempotency(&self, older_than: Micros) -> Result<u64> {
        let c = self.write(|t| {
            Ok(t.conn.execute(
                "DELETE FROM idempotency WHERE created < ?1",
                [ops::i(older_than)],
            )? as u64)
        })?;
        Ok(c.value)
    }
    fn record_action(&self, action: NewAction) -> Result<Committed<ActionRecord>> {
        self.write(|t| t.record(action))
    }
    fn read_actions(&self, after: Option<&ActionCursor>, limit: u32) -> Result<ActionPage> {
        self.read(|c| actions::read(c, after, limit))
    }
    fn trim_actions(&self, older_than: Micros) -> Result<u64> {
        Ok(self.write(|t| actions::trim(t, older_than))?.value)
    }
}
