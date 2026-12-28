//! The write-ahead log of SQLite is copied back by a thread of its own: no
//! commit waits for the disk syncs of a checkpoint.

use std::time::{Duration, Instant};

use server_store::*;

#[test]
fn a_commit_runs_no_automatic_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let s = SqliteStorage::open(dir.path().join("org.db"), OpenOptions::default()).unwrap();
    // SQLite reports 0 once its own checkpoint-in-the-commit is replaced.
    let pages: i64 = s
        .write(|t| {
            Ok(t.conn
                .query_row("PRAGMA wal_autocheckpoint", [], |r| r.get(0))?)
        })
        .unwrap()
        .value;
    assert_eq!(pages, 0);
}

#[test]
fn a_full_log_is_copied_back_without_another_write() {
    const BYTES: u64 = 6_000_000;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("org.db");
    let s = SqliteStorage::open(&path, OpenOptions::default()).unwrap();
    s.write(|t| {
        t.conn.execute("CREATE TABLE filler (b BLOB)", [])?;
        t.conn.execute(
            "INSERT INTO filler VALUES (zeroblob(?1))",
            &[&(BYTES as i64)],
        )?;
        Ok(())
    })
    .unwrap();
    // Only a checkpoint grows the database file.
    let started = Instant::now();
    while std::fs::metadata(&path).unwrap().len() < BYTES {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the log was never copied back"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    // Closing the store stops the thread and removes the log.
    drop(s);
    assert!(!dir.path().join("org.db-wal").exists());
}
