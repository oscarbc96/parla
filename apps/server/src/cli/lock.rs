//! The data directory's process lock: one `serve`, `admin`, `migrate` or
//! `restore` at a time. Backups and `doctor` do not take it.

use std::fs::{File, OpenOptions, TryLockError};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;

pub const LOCK_FILE: &str = "parla-server.lock";

pub struct DataLock {
    _file: File,
}

/// Creates the directory with mode 0700 when it does not exist.
pub fn make_private_dir(p: &Path) -> std::io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(p)
}

impl DataLock {
    pub fn acquire(dir: &Path) -> Result<Self, String> {
        make_private_dir(dir).map_err(|e| format!("data dir {}: {e}", dir.display()))?;
        let path = dir.join(LOCK_FILE);
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(TryLockError::WouldBlock) => Err(format!(
                "another parla-server process is using {}; stop it first",
                dir.display()
            )),
            Err(TryLockError::Error(e)) => Err(format!("{}: {e}", path.display())),
        }
    }
}
