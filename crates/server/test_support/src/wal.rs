//! Holds SQLite's checkpoint lock on a database, as a slow checkpoint does.
use std::path::Path;
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;

use rusqlite::Connection;

/// Another connection in the middle of a checkpoint: it has the checkpoint
/// lock, for which SQLite calls no busy handler, and not the write lock.
pub struct HeldCheckpoint {
    release: Sender<()>,
    thread: JoinHandle<()>,
}

impl HeldCheckpoint {
    /// Before anything wakes the store's own thread, which could be first.
    pub fn start(path: &Path) -> Self {
        // A checkpoint takes its lock, then waits for the writer in the busy
        // handler; that is where this one stays.
        let writer = Connection::open(path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let mut conn = Connection::open(path).unwrap();
        conn.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))
            .unwrap();
        let (held, is_held) = channel();
        let (release, released) = channel();
        conn.busy_handler(Some(move |_| {
            let _ = held.send(());
            let _ = released.recv();
            false
        }))
        .unwrap();
        let thread = std::thread::spawn(move || {
            conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
                .unwrap();
        });
        is_held.recv().unwrap();
        writer.execute_batch("ROLLBACK").unwrap();
        Self { release, thread }
    }

    pub fn finish(self) {
        drop(self.release);
        self.thread.join().unwrap();
    }
}
