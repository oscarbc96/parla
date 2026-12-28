//! The collector: deletes the bytes nothing refers to any more from the blob
//! store. Their keys wait in the table `blob_gc`, queued by the transaction
//! that removed the last reference.
//!
//! The store may be on the network and may not answer, so a deletion runs with
//! neither the write lock nor a database connection. What keeps it safe:
//!
//! - A key is chosen in a write transaction, which finds no reference to it
//!   and names it as the one being deleted. From then on a write that would
//!   refer to these bytes again is refused ([`Collector::keep`]).
//! - A deletion that got no answer (a timeout, a lost connection) may still be
//!   carried out later: its key stays refused until the store has answered a
//!   deletion of it.
//! - One deletion runs at a time. An import, whose one transaction refers to
//!   many blobs, and the collector exclude each other ([`Collector::hold`]).
//!
//! This state is in memory: one process at a time serves an organisation
//! (the lock of its data directory), on SQLite and on PostgreSQL.
//!
//! A run ends at the first deletion without an answer. After a failure a job tries again, at a
//! wait that grows up to [`LONGEST_WAIT_US`]; nothing runs while the queue is
//! empty.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use serde_json::json;

use super::error::{Result, StoreError};
use super::ops::i;
use super::sqlite::SqliteStorage;
use crate::blob::{BlobError, BlobStore};
use crate::db::{Connection, OptionalExtension, params};

/// The job that goes on with the queue.
pub const KIND_BLOB_GC: &str = "blob_gc";

/// The wait after the first failure; it doubles with every further one.
const FIRST_WAIT_US: u64 = 30 * 1_000_000;
const LONGEST_WAIT_US: u64 = 600 * 1_000_000;
/// A call of [`SqliteStorage::collect_blobs`] starts no deletion after this
/// long, however many runs it makes; the job does the rest. The caller waits
/// for at most this and one more deletion. On an object store that is one
/// request of at most the store's limit (60 s), two with encryption at rest:
/// 70 s, or 130 s with encryption. The short database writes come on top.
const RUN: Duration = Duration::from_secs(10);
/// Keys one transaction looks at.
const BATCH: usize = 500;
/// Sorts after every key.
const END: &str = "z";

thread_local! {
    static GC_DIRTY: Cell<bool> = const { Cell::new(false) };
}

/// Queues `key`; the write path runs the collector after the commit.
pub(super) fn mark_gc(conn: &Connection, key: &str) -> Result<()> {
    conn.execute("INSERT OR IGNORE INTO blob_gc (key) VALUES (?1)", [key])?;
    GC_DIRTY.with(|d| d.set(true));
    Ok(())
}

/// Runs the collector after this write when keys of earlier ones wait.
pub(super) fn resume(conn: &Connection) -> Result<()> {
    if conn.query_row("SELECT EXISTS(SELECT 1 FROM blob_gc)", [], |r| {
        r.get::<_, bool>(0)
    })? {
        GC_DIRTY.with(|d| d.set(true));
    }
    Ok(())
}

/// Whether a write on this thread queued a key since the last call.
pub(super) fn take_dirty() -> bool {
    GC_DIRTY.with(|d| d.replace(false))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the collector of one storage is doing.
#[derive(Default)]
pub(super) struct Collector {
    /// Held for a run of the collector and for an import. Taken before the
    /// write lock, never while holding it.
    gate: Mutex<()>,
    /// The queue got new keys; whoever holds the gate looks again.
    again: AtomicBool,
    /// Changes together with the queue, under the write lock.
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The key whose deletion is under way.
    deleting: Option<String>,
    /// `deleting` was queued again meanwhile, so its row stays.
    requeued: bool,
    /// Keys whose last deletion got no answer.
    doubt: BTreeSet<String>,
    /// The key of `doubt` a write asked for: the next run begins with it.
    wanted: Option<String>,
    /// Where a run that ended early stopped; the next one goes on after it.
    stopped_at: String,
    /// No run before this time (microseconds).
    retry_at: u64,
    failures: u32,
}

enum Step {
    Delete(String),
    /// The transaction looked at enough keys; the scan goes on.
    More,
    Done,
}

/// How a run ended.
#[derive(Default)]
struct Run {
    /// When the job must go on with what is left, if anything is.
    due: Option<u64>,
    /// It ended before the end of the queue.
    stopped: bool,
}

/// Where a run is in the queue: keys above `after`, up to `until`.
struct Scan {
    after: String,
    until: String,
    /// The key the run began with, which the scan passes over.
    first: Option<String>,
}

impl Collector {
    /// Keeps the collector away until the guard is dropped.
    pub(super) fn hold(&self) -> MutexGuard<'_, ()> {
        lock(&self.gate)
    }

    /// Whether keys were queued while the collector was kept away.
    pub(super) fn waiting(&self) -> bool {
        self.again.load(Ordering::SeqCst)
    }

    /// For a write that is about to refer to `key`: takes it off the queue.
    /// False when the bytes are gone, are being deleted or may still be; the
    /// caller refuses the write, and the client sends the bytes again.
    pub(super) fn keep(
        &self,
        conn: &Connection,
        blobs: Option<&dyn BlobStore>,
        key: &str,
    ) -> Result<bool> {
        if self.is_leaving(key) {
            return Ok(false);
        }
        if let Some(b) = blobs
            && !matches!(b.exists(key), Ok(true))
        {
            return Ok(false);
        }
        conn.execute("DELETE FROM blob_gc WHERE key = ?1", [key])?;
        Ok(true)
    }

    /// Whether `key` is being deleted, or may still be after a timeout. In
    /// the second case the next run asks the store again at once.
    pub(super) fn is_leaving(&self, key: &str) -> bool {
        let mut s = lock(&self.state);
        if s.deleting.as_deref() == Some(key) {
            return true;
        }
        if s.doubt.contains(key) {
            s.wanted = Some(key.to_owned());
            s.retry_at = 0;
            return true;
        }
        false
    }

    /// [`mark_gc`] for bytes that were just stored: if their deletion is under
    /// way, it may have come before them.
    pub(super) fn release(&self, conn: &Connection, key: &str) -> Result<()> {
        mark_gc(conn, key)?;
        let mut s = lock(&self.state);
        if s.deleting.as_deref() == Some(key) {
            s.requeued = true;
        }
        Ok(())
    }
}

/// Whether the store may still carry out the deletion that failed with `e`.
fn no_answer(e: &BlobError) -> bool {
    use std::io::ErrorKind::{
        BrokenPipe, ConnectionAborted, ConnectionReset, TimedOut, UnexpectedEof,
    };
    matches!(e, BlobError::Io(e) if matches!(
        e.kind(),
        TimedOut | ConnectionAborted | ConnectionReset | BrokenPipe | UnexpectedEof
    ))
}

fn referenced(conn: &Connection, key: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM files WHERE sha256 = ?1 AND deleted = 0)
             OR EXISTS(SELECT 1 FROM file_thumbs WHERE thumb_key = ?1)
             OR EXISTS(SELECT 1 FROM file_previews WHERE blob_key = ?1)",
        [key],
        |r| r.get(0),
    )?)
}

impl SqliteStorage {
    /// Deletes queued blobs, unless a failure is too recent. Does nothing when
    /// another thread is at it: that one takes the new keys as well. True when
    /// a job was queued for the rest. Blocks for as long as [`RUN`] says; never
    /// call it inside a write.
    pub fn collect_blobs(&self) -> bool {
        let Some(blobs) = self.files.blob().cloned() else {
            return false;
        };
        let c = &self.files.collector;
        let began = Instant::now();
        let mut armed = false;
        c.again.store(true, Ordering::SeqCst);
        // The gate is free again before `again` is read, so a key queued by a
        // thread that found the gate taken is not left behind.
        while c.again.load(Ordering::SeqCst) {
            let gate = match c.gate.try_lock() {
                Ok(g) => g,
                Err(TryLockError::Poisoned(e)) => e.into_inner(),
                Err(TryLockError::WouldBlock) => return armed,
            };
            if !c.again.swap(false, Ordering::SeqCst) {
                continue;
            }
            let run = self.collect_run(blobs.as_ref(), began);
            // The job is queued with the gate free: it may start at once, and
            // finding the gate taken it would leave the rest to this call.
            drop(gate);
            if let Some(due) = run.due {
                armed |= self.arm(due);
            }
            if run.stopped {
                // The job takes the keys queued meanwhile, too.
                break;
            }
        }
        armed
    }

    /// Before an import, with the gate held: a deletion that got no answer
    /// must not hit bytes the import counts on.
    pub(super) fn settle_doubts(&self) -> Result<()> {
        let Some(blobs) = self.files.blob().cloned() else {
            return Ok(());
        };
        let c = &self.files.collector;
        let open = |s: &State| !s.doubt.is_empty();
        if !open(&lock(&c.state)) {
            return Ok(());
        }
        lock(&c.state).retry_at = 0;
        // A job that finds the gate taken leaves its work to the caller, which
        // looks at the queue again after the import.
        if let Some(due) = self.collect_run(blobs.as_ref(), Instant::now()).due {
            self.arm(due);
        }
        if open(&lock(&c.state)) {
            return Err(StoreError::Conflict(
                "the file store has not answered an earlier deletion; try again later".into(),
            ));
        }
        Ok(())
    }

    /// One pass over the queue, with the gate held. It starts no deletion once
    /// [`RUN`] has passed since `began`.
    fn collect_run(&self, blobs: &dyn BlobStore, began: Instant) -> Run {
        let c = &self.files.collector;
        let mut scan = {
            let mut s = lock(&c.state);
            let now = self.clock.now_us();
            // A time further away than any wait means the clock was set back.
            if now < s.retry_at && s.retry_at - now <= LONGEST_WAIT_US {
                // A job armed before a later failure moved the wait runs
                // before it: ask for that wait again, never sooner.
                return Run {
                    due: Some(s.retry_at),
                    stopped: false,
                };
            }
            Scan {
                after: std::mem::take(&mut s.stopped_at),
                until: END.to_owned(),
                first: s.wanted.take(),
            }
        };
        // A run that goes on in the middle looks at the start afterwards.
        let mut wrap = (!scan.after.is_empty()).then(|| scan.after.clone());
        let mut begin = scan.first.clone();
        let mut deleted: Option<String> = None;
        let (mut failed, mut why) = (0u32, String::new());
        let stopped = loop {
            let go_on = began.elapsed() < RUN;
            let first = if go_on { begin.take() } else { None };
            let step = self.collect_step(deleted.take(), &mut scan, first, go_on);
            let key = match step {
                Ok(Some(Step::Delete(key))) => key,
                Ok(Some(Step::More)) => continue,
                Ok(Some(Step::Done)) => match wrap.take() {
                    Some(end) => {
                        scan.after.clear();
                        scan.until = end;
                        continue;
                    }
                    None => break false,
                },
                Ok(None) => break true,
                Err(e) => {
                    lock(&c.state).deleting = None;
                    failed += 1;
                    why = format!("database: {}", e.code().as_str());
                    break true;
                }
            };
            match blobs.delete(&key) {
                Ok(()) => deleted = Some(key),
                Err(e) => {
                    failed += 1;
                    why = e.to_string();
                    let mut s = lock(&c.state);
                    s.deleting = None;
                    if no_answer(&e) {
                        s.doubt.insert(key);
                        break true;
                    }
                }
            }
        };
        if let Some(k) = begin {
            // No time was left for the key a write asked for.
            lock(&c.state).wanted.get_or_insert(k);
        }
        Run {
            due: self.collect_end(scan, stopped, failed, &why),
            stopped,
        }
    }

    /// One short write: records that `deleted` is gone, and when `go_on`
    /// chooses the next key. `None` when it chose none because of `go_on`.
    fn collect_step(
        &self,
        deleted: Option<String>,
        scan: &mut Scan,
        begin: Option<String>,
        go_on: bool,
    ) -> Result<Option<Step>> {
        let c = &self.files.collector;
        let (r, _) = self.write_raw(false, |t| {
            if let Some(k) = deleted {
                let requeued = {
                    let mut s = lock(&c.state);
                    s.deleting = None;
                    s.doubt.remove(&k);
                    std::mem::take(&mut s.requeued)
                };
                if requeued {
                    c.again.store(true, Ordering::SeqCst);
                } else {
                    t.conn.execute("DELETE FROM blob_gc WHERE key = ?1", [&k])?;
                }
            }
            if !go_on {
                return Ok(None);
            }
            let mut begin = begin;
            for _ in 0..BATCH {
                let key = match begin.take() {
                    Some(k) => k,
                    None => {
                        let next: Option<String> = t
                            .conn
                            .query_row(
                                "SELECT key FROM blob_gc WHERE key > ?1 AND key <= ?2
                                 ORDER BY key LIMIT 1",
                                [&scan.after, &scan.until],
                                |r| r.get(0),
                            )
                            .optional()?;
                        let Some(k) = next else {
                            return Ok(Some(Step::Done));
                        };
                        scan.after.clone_from(&k);
                        if scan.first.as_ref() == Some(&k) {
                            continue;
                        }
                        k
                    }
                };
                if referenced(t.conn, &key)? {
                    t.conn
                        .execute("DELETE FROM blob_gc WHERE key = ?1", [&key])?;
                    continue;
                }
                // The thumbnails go with the bytes they were made from.
                let thumbs: Vec<String> = t
                    .conn
                    .prepare("SELECT thumb_key FROM file_thumbs WHERE sha256 = ?1")?
                    .query_map([&key], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?;
                if !thumbs.is_empty() {
                    for k in &thumbs {
                        t.conn
                            .execute("INSERT OR IGNORE INTO blob_gc (key) VALUES (?1)", [k])?;
                    }
                    t.conn
                        .execute("DELETE FROM file_thumbs WHERE sha256 = ?1", [&key])?;
                    c.again.store(true, Ordering::SeqCst);
                }
                let mut s = lock(&c.state);
                s.requeued = false;
                s.deleting = Some(key.clone());
                return Ok(Some(Step::Delete(key)));
            }
            Ok(Some(Step::More))
        })?;
        Ok(r.value)
    }

    /// Notes how a run ended. When the job must run for what is left.
    fn collect_end(&self, scan: Scan, stopped: bool, failed: u32, why: &str) -> Option<u64> {
        let now = self.clock.now_us();
        let mut s = lock(&self.files.collector.state);
        if stopped {
            s.stopped_at = scan.after;
        }
        if failed == 0 {
            (s.failures, s.retry_at) = (0, 0);
            return stopped.then_some(now);
        }
        let wait = FIRST_WAIT_US
            .saturating_mul(1 << s.failures.min(10))
            .min(LONGEST_WAIT_US);
        s.failures = s.failures.saturating_add(1);
        s.retry_at = now + wait;
        eprintln!(
            "parla-server: the bytes of {failed} deleted files stay in the file store \
                     for now, next try in {} s: {why}",
            wait / 1_000_000
        );
        Some(s.retry_at)
    }

    /// Queues the job, or moves the one that waits.
    fn arm(&self, due: u64) -> bool {
        let armed = self.write_raw(false, |t| {
            // A job that runs now ends after this; one that waits is moved.
            let n = t.conn.execute(
                "UPDATE jobs SET due = ?2 WHERE kind = ?1 AND lease_owner IS NULL",
                params![KIND_BLOB_GC, i(due)],
            )?;
            if n == 0 {
                super::jobs::enqueue(t.conn, KIND_BLOB_GC, due, &json!({}), None)?;
            }
            Ok(())
        });
        if let Err(e) = &armed {
            eprintln!(
                "parla-server: could not queue the job that deletes file bytes: {}",
                e.code().as_str()
            );
        }
        armed.is_ok()
    }
}
