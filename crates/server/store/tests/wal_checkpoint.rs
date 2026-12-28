//! The write-ahead log of SQLite is copied back by a thread of its own: no
//! commit waits for the disk syncs of a checkpoint, and `scrub` still leaves
//! an empty log.

use std::path::Path;
use std::time::{Duration, Instant};

use server_store::*;
use test_support::wal::HeldCheckpoint;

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
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("org.db");
    let s = SqliteStorage::open(&path, OpenOptions::default()).unwrap();
    fill(&s);
    // Only a checkpoint grows the database file.
    let started = Instant::now();
    while std::fs::metadata(&path).unwrap().len() < FILLER {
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

const FILLER: u64 = 6_000_000;

/// Well over the 1000 pages that wake the thread.
fn fill(s: &SqliteStorage) {
    fill_with(s, FILLER);
}

fn fill_with(s: &SqliteStorage, bytes: u64) {
    s.write(|t| {
        t.conn.execute("CREATE TABLE filler (b BLOB)", [])?;
        t.conn.execute(
            "INSERT INTO filler VALUES (zeroblob(?1))",
            [&(bytes as i64)],
        )?;
        Ok(())
    })
    .unwrap();
}

fn log_len(dir: &Path) -> u64 {
    std::fs::metadata(dir.join("org.db-wal")).unwrap().len()
}

/// Past the 8000 pages from which a commit copies the log back itself.
const FAR_BEHIND: u64 = 34_000_000;

#[test]
fn a_commit_far_behind_waits_for_the_checkpoint_under_way() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("org.db");
    let s = SqliteStorage::open(&path, OpenOptions::default()).unwrap();
    let held = HeldCheckpoint::start(&path);
    let log = dir.path().join("org.db-wal");
    let finish = std::thread::spawn(move || {
        // The commit is about to look at the log once its pages are in it.
        while std::fs::metadata(&log).unwrap().len() < FAR_BEHIND {
            std::thread::sleep(Duration::from_millis(1));
        }
        std::thread::sleep(Duration::from_millis(300));
        held.finish();
    });
    fill_with(&s, FAR_BEHIND);
    // Only a checkpoint grows the database file.
    let copied = std::fs::metadata(&path).unwrap().len();
    finish.join().unwrap();
    assert!(copied >= FAR_BEHIND, "the commit left the log: {copied}");
}

#[test]
fn a_commit_far_behind_does_not_wait_for_ever() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("org.db");
    let s = SqliteStorage::open(&path, OpenOptions::default()).unwrap();
    let held = HeldCheckpoint::start(&path);
    fill_with(&s, FAR_BEHIND);
    assert!(std::fs::metadata(&path).unwrap().len() < FAR_BEHIND);
    held.finish();
}

#[test]
fn scrub_leaves_an_empty_log_in_a_large_database() {
    let dir = tempfile::tempdir().unwrap();
    let s = SqliteStorage::open(dir.path().join("org.db"), OpenOptions::default()).unwrap();
    fill(&s);
    s.scrub().unwrap();
    assert_eq!(log_len(dir.path()), 0);
}

#[test]
fn scrub_waits_for_a_checkpoint_under_way() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("org.db");
    let s = SqliteStorage::open(&path, OpenOptions::default()).unwrap();
    let held = HeldCheckpoint::start(&path);
    fill(&s);
    let finish = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        held.finish();
    });
    s.scrub().unwrap();
    assert_eq!(log_len(dir.path()), 0);
    finish.join().unwrap();
}

#[test]
fn scrub_fails_when_the_log_cannot_be_emptied() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("org.db");
    let s = SqliteStorage::open(&path, OpenOptions::default()).unwrap();
    let held = HeldCheckpoint::start(&path);
    fill(&s);
    let scrubbed = s.scrub();
    assert!(log_len(dir.path()) > 0);
    assert!(scrubbed.is_err(), "scrub hid a log it did not empty");
    held.finish();
    // What the next `rotate-key` does, with no secret left to seal.
    s.empty_log().unwrap();
    assert_eq!(log_len(dir.path()), 0);
}
