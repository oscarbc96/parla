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
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

/// Pages in the log that wake the thread (SQLite's own default).
const WAKE_PAGES: c_int = 1000;
/// Pages in the log from which a commit checkpoints itself: the thread is not
/// keeping up, and the log must not grow without bound (32 MiB of 4 KiB pages).
const INLINE_PAGES: c_int = 8 * WAKE_PAGES;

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
        let commits = wake.clone();
        writer.wal_hook(Some(move |wal: &mut rusqlite::hooks::Wal, pages: c_int| {
            if pages >= WAKE_PAGES {
                let gone = matches!(
                    commits.try_send(Wake::Checkpoint),
                    Err(TrySendError::Disconnected(_))
                );
                if gone || pages >= INLINE_PAGES {
                    // As in SQLite's own hook, a failed checkpoint does not
                    // fail the commit; the next one tries again.
                    let _ = wal.checkpoint();
                }
            }
            Ok(())
        }))?;
        Ok(Self { wake, thread })
    }
}

/// Runs until [`Wake::Stop`]. A passive checkpoint never waits for readers or
/// the writer, nor makes them wait.
fn run(conn: &Connection, wakes: &Receiver<Wake>) {
    while let Ok(Wake::Checkpoint) = wakes.recv() {
        let _ = conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()));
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

    #[test]
    fn a_commit_checkpoints_itself_when_the_thread_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("org.db");
        let mut writer = Connection::open(&path).unwrap();
        writer
            .execute_batch("PRAGMA journal_mode = WAL; CREATE TABLE filler (b BLOB);")
            .unwrap();
        drop(Checkpointer::start(&path, &mut writer).unwrap());
        writer
            .execute_batch("INSERT INTO filler VALUES (zeroblob(6000000));")
            .unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() >= 6_000_000);
    }
}
