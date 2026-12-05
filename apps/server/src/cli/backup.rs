//! `backup` and `restore`: a consistent snapshot of every organisation
//! database (SQLite's online backup, safe while serving) plus a manifest, and
//! the blobs copied, listed or left out.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::backup::Backup;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::lock::{LOCK_FILE, make_private_dir};

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum BlobMode {
    /// Copy the blob directories into the backup (the default).
    Copy,
    /// Write `blobs.list` (path, size) and leave the bytes to a file-level tool.
    List,
    /// Databases only.
    Skip,
}

impl BlobMode {
    fn as_str(self) -> &'static str {
        match self {
            BlobMode::Copy => "copy",
            BlobMode::List => "list",
            BlobMode::Skip => "skip",
        }
    }
}

#[derive(Serialize, Deserialize, Debug)]
pub struct DbEntry {
    pub file: String,
    pub bytes: u64,
    pub sha256: String,
    pub schema_version: u32,
    pub min_binary: u32,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Manifest {
    pub format: u32,
    pub created: String,
    pub server_version: String,
    pub blobs: String,
    pub databases: Vec<DbEntry>,
    pub blob_dirs: Vec<String>,
}

/// Directories of blobs under the data directory.
pub const BLOB_DIRS: [&str; 2] = ["files", "preview-images"];

fn io(p: &Path, e: impl std::fmt::Display) -> String {
    format!("{}: {e}", p.display())
}

fn sha256_file(p: &Path) -> Result<(String, u64), String> {
    let mut f = fs::File::open(p).map_err(|e| io(p, e))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut n = 0u64;
    loop {
        let k = f.read(&mut buf).map_err(|e| io(p, e))?;
        if k == 0 {
            break;
        }
        h.update(&buf[..k]);
        n += k as u64;
    }
    Ok((crate::auth::tokens::hex(&h.finalize()), n))
}

/// The databases of a data directory: `*.db` files at its top level.
pub fn databases(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut v = vec![];
    for e in fs::read_dir(dir).map_err(|e| io(dir, e))? {
        let e = e.map_err(|e| io(dir, e))?;
        let p = e.path();
        if p.extension().is_some_and(|x| x == "db") && e.file_type().is_ok_and(|t| t.is_file()) {
            v.push(p);
        }
    }
    v.sort();
    Ok(v)
}

fn schema_of(c: &Connection) -> (u32, u32) {
    c.query_row(
        "SELECT version, min_binary FROM schema_meta WHERE id = 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap_or((0, 0))
}

fn copy_tree(
    from: &Path,
    to: &Path,
    list: &mut Vec<(String, u64)>,
    rel: &str,
    copy: bool,
) -> Result<(), String> {
    if copy {
        make_private_dir(to).map_err(|e| io(to, e))?;
    }
    let Ok(rd) = fs::read_dir(from) else {
        return Ok(());
    };
    for e in rd {
        let e = e.map_err(|e| io(from, e))?;
        let name = e.file_name();
        let name = name.to_string_lossy().into_owned();
        let ft = e.file_type().map_err(|e| io(from, e))?;
        let rel2 = format!("{rel}/{name}");
        if ft.is_dir() {
            if name == "tmp" {
                continue;
            }
            copy_tree(&e.path(), &to.join(&name), list, &rel2, copy)?;
        } else if ft.is_file() {
            let size = e.metadata().map(|m| m.len()).unwrap_or(0);
            if copy {
                match fs::copy(e.path(), to.join(&name)) {
                    Ok(_) => {}
                    // Deleted while we copied: the database snapshot predates it or no longer needs it.
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(err) => return Err(io(&e.path(), err)),
                }
            }
            list.push((rel2, size));
        }
    }
    Ok(())
}

pub fn backup(data_dir: &Path, dest: &Path, mode: BlobMode) -> Result<Manifest, String> {
    if dest.exists()
        && fs::read_dir(dest)
            .map_err(|e| io(dest, e))?
            .next()
            .is_some()
    {
        return Err(format!("{} exists and is not empty", dest.display()));
    }
    let dbs = databases(data_dir)?;
    if dbs.is_empty() {
        return Err(format!("no database in {}", data_dir.display()));
    }
    make_private_dir(dest).map_err(|e| io(dest, e))?;
    let mut entries = vec![];
    for src in &dbs {
        let name = src.file_name().unwrap().to_string_lossy().into_owned();
        let out = dest.join(&name);
        let from = Connection::open_with_flags(src, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| io(src, e))?;
        from.busy_timeout(Duration::from_secs(30))
            .map_err(|e| io(src, e))?;
        {
            let mut to = Connection::open(&out).map_err(|e| io(&out, e))?;
            let b = Backup::new(&from, &mut to).map_err(|e| io(src, e))?;
            // Pages are copied in steps so writers are never blocked for long.
            b.run_to_completion(256, Duration::from_millis(5), None)
                .map_err(|e| io(src, e))?;
            drop(b);
            let ok: String = to
                .query_row("PRAGMA integrity_check", [], |r| r.get(0))
                .map_err(|e| io(&out, e))?;
            if ok != "ok" {
                return Err(format!("{name}: the snapshot failed its integrity check"));
            }
            let _ = to.pragma_update(None, "journal_mode", "DELETE");
        }
        let (version, min_binary) = schema_of(
            &Connection::open_with_flags(&out, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|e| io(&out, e))?,
        );
        let (sha, bytes) = sha256_file(&out)?;
        entries.push(DbEntry {
            file: name,
            bytes,
            sha256: sha,
            schema_version: version,
            min_binary,
        });
    }
    let mut dirs = vec![];
    // Blobs are copied after the snapshot: they are immutable and named by
    // their hash, so everything the snapshot refers to is there.
    if mode != BlobMode::Skip {
        let mut list: Vec<(String, u64)> = vec![];
        for d in BLOB_DIRS {
            let from = data_dir.join(d);
            if from.is_dir() {
                copy_tree(&from, &dest.join(d), &mut list, d, mode == BlobMode::Copy)?;
                dirs.push(d.to_owned());
            }
        }
        if mode == BlobMode::List {
            let text: String = list.iter().map(|(p, n)| format!("{p}\t{n}\n")).collect();
            let p = dest.join("blobs.list");
            fs::write(&p, text).map_err(|e| io(&p, e))?;
        }
    }
    let m = Manifest {
        format: 1,
        created: jiff::Timestamp::now()
            .strftime("%Y-%m-%dT%H:%M:%SZ")
            .to_string(),
        server_version: env!("CARGO_PKG_VERSION").to_owned(),
        blobs: mode.as_str().to_owned(),
        databases: entries,
        blob_dirs: dirs,
    };
    let p = dest.join("manifest.json");
    fs::write(
        &p,
        serde_json::to_vec_pretty(&m).map_err(|e| e.to_string())?,
    )
    .map_err(|e| io(&p, e))?;
    Ok(m)
}

fn is_empty_dir(dir: &Path) -> bool {
    match fs::read_dir(dir) {
        Ok(rd) => rd
            .filter_map(Result::ok)
            .all(|e| e.file_name().to_string_lossy() == LOCK_FILE),
        Err(_) => true,
    }
}

pub fn read_manifest(src: &Path) -> Result<Manifest, String> {
    let p = src.join("manifest.json");
    let m: Manifest = serde_json::from_slice(&fs::read(&p).map_err(|e| io(&p, e))?)
        .map_err(|e| format!("{}: {e}", p.display()))?;
    if m.format != 1 {
        return Err(format!(
            "backup format {} is not supported by this binary",
            m.format
        ));
    }
    Ok(m)
}

/// Restores `src` into `data_dir`. The data directory must be empty unless
/// `force`; the caller holds the data-directory lock. Returns
/// the manifest and the database files restored.
pub fn restore(
    src: &Path,
    data_dir: &Path,
    force: bool,
) -> Result<(Manifest, Vec<PathBuf>), String> {
    let m = read_manifest(src)?;
    for d in &m.databases {
        let p = src.join(&d.file);
        let (sha, bytes) = sha256_file(&p)?;
        if sha != d.sha256 || bytes != d.bytes {
            return Err(format!(
                "{}: does not match the manifest (damaged backup?)",
                p.display()
            ));
        }
    }
    if !is_empty_dir(data_dir) {
        if !force {
            return Err(format!(
                "{} is not empty; use --force to replace its contents",
                data_dir.display()
            ));
        }
        for e in fs::read_dir(data_dir)
            .map_err(|e| io(data_dir, e))?
            .filter_map(Result::ok)
        {
            let name = e.file_name().to_string_lossy().into_owned();
            if name == LOCK_FILE {
                continue;
            }
            let p = e.path();
            let ft = e.file_type().map_err(|e| io(&p, e))?;
            let r = if ft.is_dir() {
                fs::remove_dir_all(&p)
            } else {
                fs::remove_file(&p)
            };
            r.map_err(|e| io(&p, e))?;
        }
    }
    let mut restored = vec![];
    for d in &m.databases {
        let tmp = data_dir.join(format!("{}.restoring", d.file));
        fs::copy(src.join(&d.file), &tmp).map_err(|e| io(&tmp, e))?;
        let to = data_dir.join(&d.file);
        fs::rename(&tmp, &to).map_err(|e| io(&to, e))?;
        restored.push(to);
    }
    if m.blobs == "copy" {
        for dir in &m.blob_dirs {
            let mut ignore = vec![];
            copy_tree(&src.join(dir), &data_dir.join(dir), &mut ignore, dir, true)?;
        }
    }
    Ok((m, restored))
}
