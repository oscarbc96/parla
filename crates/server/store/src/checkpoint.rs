//! WAL checkpoints away from the commit.
//!
//! SQLite's own automatic checkpoint runs inside the `COMMIT` that takes the
//! write-ahead log past 1000 pages: that write waits for two disk syncs, with
//! the write lock held. Here the commit only wakes a thread that copies the
//! pages back on a connection of its own.

use std::ffi::c_int;
use std::path::Path;
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rusqlite::{Connection, ErrorCode, OpenFlags};

use super::error::{Result, StoreError};

/// Pages in the log that wake the thread (SQLite's own default).
const WAKE_PAGES: c_int = 1000;
/// Pages in the log (32 MiB of 4 KiB pages) from which a commit checkpoints
/// itself: the thread is not keeping up. The commit waits for a checkpoint
/// under way, then copies the rest, so that the next write starts the log
/// again. The log grows past this only while a reader holds it or a
/// checkpoint takes longer than [`INLINE_WAIT`].
const INLINE_PAGES: c_int = 8 * WAKE_PAGES;
/// The longest a commit waits for a checkpoint under way.
const INLINE_WAIT: Duration = Duration::from_secs(1);

enum Wake {
    Checkpoint,
    Stop,
}

/// The thread; dropping this stops it and waits for a checkpoint under way.
pub(crate) struct Checkpointer {
    wake: SyncSender<Wake>,
    thread: Option<JoinHandle<()>>,
}

impl Checkpointer {
    /// Replaces the automatic checkpoint of `writer`, the only connection that
    /// writes to the database at `path`.
    pub(crate) fn start(path: &Path, writer: &mut Connection) -> rusqlite::Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::ZERO)?;
        // One waiting wake-up is enough: a checkpoint copies all it finds.
        let (wake, wakes) = sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("wal-checkpoint".into())
            .spawn(move || run(&conn, &wakes))
            .ok();
        replace_automatic(writer, wake.clone())?;
        Ok(Self { wake, thread })
    }
}

/// Commits wake the thread instead of running SQLite's automatic checkpoint.
fn replace_automatic(writer: &mut Connection, wake: SyncSender<Wake>) -> rusqlite::Result<()> {
    writer.wal_hook(Some(move |wal: &mut rusqlite::hooks::Wal, pages: c_int| {
        if pages >= WAKE_PAGES {
            let gone = matches!(
                wake.try_send(Wake::Checkpoint),
                Err(TrySendError::Disconnected(_))
            );
            if gone || pages >= INLINE_PAGES {
                checkpoint_in_commit(wal);
            }
        }
        Ok(())
    }))
}

/// SQLite calls no busy handler while another connection runs a checkpoint, so
/// this tries again until that one is done. As in SQLite's own hook, a failed
/// checkpoint does not fail the commit; the next one tries again.
fn checkpoint_in_commit(wal: &mut rusqlite::hooks::Wal) {
    let started = Instant::now();
    while let Err(e) = wal.checkpoint() {
        let busy = e.sqlite_error_code() == Some(ErrorCode::DatabaseBusy);
        if !busy || started.elapsed() >= INLINE_WAIT {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Runs until [`Wake::Stop`]. A passive checkpoint never waits for readers or
/// the writer, nor makes them wait.
fn run(conn: &Connection, wakes: &Receiver<Wake>) {
    while let Ok(Wake::Checkpoint) = wakes.recv() {
        let _ = conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()));
    }
}

/// How long [`empty_log`] waits for a checkpoint under way elsewhere.
const EMPTY_LOG_WAIT: Duration = Duration::from_secs(5);

/// Copies the whole log back and truncates it, or fails. SQLite reports a log
/// it could not empty in the `busy` column, not as an error, and calls no busy
/// handler while another connection (the thread above) runs a checkpoint.
pub(crate) fn empty_log(conn: &Connection) -> Result<()> {
    let started = Instant::now();
    loop {
        let busy: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
        if busy == 0 {
            return Ok(());
        }
        if started.elapsed() >= EMPTY_LOG_WAIT {
            return Err(StoreError::Internal(
                "the database journal (org.db-wal) could not be emptied and may still hold old \
                 plaintext: close every other program that has org.db open and try again"
                    .into(),
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

impl Drop for Checkpointer {
    fn drop(&mut self) {
        let _ = self.wake.send(Wake::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn writer(path: &Path) -> Connection {
        let writer = Connection::open(path).unwrap();
        writer
            .execute_batch("PRAGMA journal_mode = WAL; CREATE TABLE filler (b BLOB);")
            .unwrap();
        writer
    }

    /// Commits `bytes` more and returns the size of the database file, which
    /// only a checkpoint grows.
    fn commit(writer: &Connection, path: &Path, bytes: u64) -> u64 {
        writer
            .execute_batch(&format!("INSERT INTO filler VALUES (zeroblob({bytes}));"))
            .unwrap();
        std::fs::metadata(path).unwrap().len()
    }

    #[test]
    fn a_commit_checkpoints_itself_when_the_thread_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("org.db");
        let mut writer = writer(&path);
        drop(Checkpointer::start(&path, &mut writer).unwrap());
        assert!(commit(&writer, &path, 6_000_000) >= 6_000_000);
    }

    #[test]
    fn a_commit_checkpoints_itself_when_the_thread_falls_far_behind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("org.db");
        let mut writer = writer(&path);
        // A thread that is there but never gets to its wake-ups.
        let (wake, _wakes) = sync_channel(1);
        replace_automatic(&mut writer, wake).unwrap();
        assert!(commit(&writer, &path, 6_000_000) < 6_000_000);
        assert!(commit(&writer, &path, 33_000_000) >= 39_000_000);
    }
}
