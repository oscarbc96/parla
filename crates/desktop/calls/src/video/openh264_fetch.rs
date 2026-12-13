//! Cisco's prebuilt OpenH264 library: which build to fetch, how to check
//! and install it.
//!
//! Parla never bundles or builds OpenH264. Cisco covers the H.264 royalties
//! only for the binary it distributes, and only when the product downloads
//! it on the user's computer, so on Linux the app fetches the pinned build
//! from Cisco once and keeps it in `<data_dir>/codecs/`. Everything here is
//! pure and IO-light so it is tested with fake bytes: the HTTP request is
//! injected by the app ([`ensure`]), and the codec itself lives in `openh264`
//! (Linux only).

use std::collections::HashMap;
use std::fs;
use std::future::Future;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use sha2::{Digest, Sha256};

/// Where Cisco publishes its binaries.
pub const BASE_URL: &str = "https://ciscobinary.openh264.org/";

/// The attribution Cisco's licence requires wherever the codec is offered.
pub const CISCO_NOTICE: &str = "OpenH264 Video Codec provided by Cisco Systems, Inc.";

/// The longest library we accept once decompressed (the real ones are under 2 MiB).
const MAX_LIBRARY_BYTES: u64 = 8 * 1024 * 1024;

/// One pinned Cisco build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Blob {
    /// The file name of the compressed download, also its path under [`BASE_URL`].
    pub archive: &'static str,
    /// The file name of the extracted library, as stored in the codec directory.
    pub library: &'static str,
    /// SHA-256 (lowercase hex) of the compressed download.
    pub archive_sha256: &'static str,
    /// SHA-256 (lowercase hex) of the extracted library.
    pub library_sha256: &'static str,
}

/// Cisco OpenH264 2.7.0 for x86_64 Linux.
pub const LINUX_X86_64: Blob = Blob {
    archive: "libopenh264-2.7.0-linux64.8.so.bz2",
    library: "libopenh264-2.7.0-linux64.8.so",
    archive_sha256: "44ad0dd2c5af2bac84d26f89f2eb4e268708b8739323d15d33837f7221ce4980",
    library_sha256: "1522f873a482923c5ec018a4415e1866898197528828c50f90fd300c94620df3",
};

/// Cisco OpenH264 2.7.0 for aarch64 Linux.
pub const LINUX_AARCH64: Blob = Blob {
    archive: "libopenh264-2.7.0-linux-arm64.8.so.bz2",
    library: "libopenh264-2.7.0-linux-arm64.8.so",
    archive_sha256: "74c7a1d02003d80daf2b4bc7bbb02f73e5548debd4c158b495e1f83d80ebd136",
    library_sha256: "9ac664b0154fd0868491c2a904397b8a05779874c0603b8b1f16ad15de1ffd82",
};

/// Why a library could not be fetched or installed.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum FetchError {
    #[error("no Cisco OpenH264 build for this architecture")]
    UnsupportedArch,
    #[error("download: {0}")]
    Download(String),
    #[error("the download does not match its pinned checksum")]
    ArchiveHash,
    #[error("the download is not valid bzip2 data")]
    Decompress,
    #[error("the extracted library does not match its pinned checksum")]
    LibraryHash,
    #[error("write: {0}")]
    Write(String),
}

/// The pinned build for a CPU architecture name (`std::env::consts::ARCH`).
pub fn blob_for_arch(arch: &str) -> Option<&'static Blob> {
    match arch {
        "x86_64" => Some(&LINUX_X86_64),
        "aarch64" => Some(&LINUX_AARCH64),
        _ => None,
    }
}

/// The pinned build for this computer.
pub fn blob_for_host() -> Option<&'static Blob> {
    blob_for_arch(std::env::consts::ARCH)
}

/// The download URL of a build.
pub fn url(blob: &Blob) -> String {
    format!("{BASE_URL}{}", blob.archive)
}

/// Where the extracted library lives inside the codec directory.
pub fn library_path(dir: &Path, blob: &Blob) -> PathBuf {
    dir.join(blob.library)
}

fn hex_sha256(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

/// Checks the compressed download against its pinned checksum.
pub fn verify_archive(blob: &Blob, bytes: &[u8]) -> Result<(), FetchError> {
    if hex_sha256(bytes) == blob.archive_sha256 {
        Ok(())
    } else {
        Err(FetchError::ArchiveHash)
    }
}

/// Checks the extracted library against its pinned checksum.
pub fn verify_library(blob: &Blob, bytes: &[u8]) -> Result<(), FetchError> {
    if hex_sha256(bytes) == blob.library_sha256 {
        Ok(())
    } else {
        Err(FetchError::LibraryHash)
    }
}

/// Decompresses bzip2 data, refusing more than [`MAX_LIBRARY_BYTES`] of output.
pub fn decompress(archive: &[u8]) -> Result<Vec<u8>, FetchError> {
    let mut out = Vec::new();
    bzip2::read::BzDecoder::new(archive)
        .take(MAX_LIBRARY_BYTES + 1)
        .read_to_end(&mut out)
        .map_err(|_| FetchError::Decompress)?;
    if out.is_empty() || out.len() as u64 > MAX_LIBRARY_BYTES {
        return Err(FetchError::Decompress);
    }
    Ok(out)
}

/// Verifies and decompresses a download into the library bytes.
pub fn unpack(blob: &Blob, archive: &[u8]) -> Result<Vec<u8>, FetchError> {
    verify_archive(blob, archive)?;
    let library = decompress(archive)?;
    verify_library(blob, &library)?;
    Ok(library)
}

/// Writes `bytes` to `path` atomically: a temporary file next to it (mode
/// 0644 on Unix), synced, then renamed over the target. A failure leaves no
/// partial file behind.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), FetchError> {
    let write_err = |e: std::io::Error| FetchError::Write(e.to_string());
    let dir = path
        .parent()
        .ok_or_else(|| FetchError::Write("no directory".into()))?;
    fs::create_dir_all(dir).map_err(write_err)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = dir.join(format!(".{name}.{}.part", std::process::id()));
    let result = (|| {
        let mut file = fs::File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(fs::Permissions::from_mode(0o644))?;
        }
        drop(file);
        fs::rename(&temp, path)
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&temp);
        return Err(write_err(e));
    }
    Ok(())
}

/// Verifies a download and installs it into `dir`; returns the library path.
pub fn install(blob: &Blob, dir: &Path, archive: &[u8]) -> Result<PathBuf, FetchError> {
    let library = unpack(blob, archive)?;
    let path = library_path(dir, blob);
    write_atomic(&path, &library)?;
    Ok(path)
}

/// Whether `dir` holds the pinned library, intact.
pub fn is_installed(blob: &Blob, dir: &Path) -> bool {
    fs::read(library_path(dir, blob)).is_ok_and(|bytes| verify_library(blob, &bytes).is_ok())
}

/// A library file that passed [`is_installed`], and what it looked like then.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Seen {
    len: u64,
    modified: Option<SystemTime>,
}

/// Verified files this process has seen, by path. At most a few entries: one
/// per codec directory in use.
static VERIFIED: Mutex<Option<HashMap<PathBuf, Seen>>> = Mutex::new(None);
const VERIFIED_MAX: usize = 8;

/// The path of `blob`'s library in `dir` when it is installed and intact.
///
/// The file is hashed once per process: the verdict is remembered with the
/// file's size and modification time, and a later call only stats the file.
/// A file that changed (or vanished) is checked again. Codec threads call
/// this at every call join, so they never re-read or re-hash a good library.
pub fn verified_library(blob: &Blob, dir: &Path) -> Option<PathBuf> {
    let path = library_path(dir, blob);
    let meta = fs::metadata(&path).ok()?;
    let now = Seen {
        len: meta.len(),
        modified: meta.modified().ok(),
    };
    let mut guard = VERIFIED.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    if map.get(&path) == Some(&now) {
        return Some(path);
    }
    map.remove(&path);
    if !is_installed(blob, dir) {
        return None;
    }
    if map.len() >= VERIFIED_MAX {
        map.clear();
    }
    map.insert(path.clone(), now);
    Some(path)
}

/// The library to load for a call: `Some` only when the setting is on and
/// `dir` holds the pinned library for this computer, intact ([`verified_library`]).
pub fn usable_library(enabled: bool, dir: &Path) -> Option<PathBuf> {
    if !enabled {
        return None;
    }
    verified_library(blob_for_host()?, dir)
}

/// Removes temporary download files an earlier run left behind (a crash or a
/// power cut between writing and renaming).
pub fn sweep_partials(blob: &Blob, dir: &Path) {
    let prefix = format!(".{}.", blob.library);
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(&prefix) && name.ends_with(".part") {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Deletes the installed library (the setting was turned off). A missing file is fine.
pub fn remove(blob: &Blob, dir: &Path) {
    let _ = fs::remove_file(library_path(dir, blob));
}

/// Downloads and installs the library unless `dir` already has it intact.
///
/// `get` fetches a URL's bytes; the app supplies it over its HTTP client.
/// One attempt, no retry: the caller logs a failure and tries again at the
/// next start or when the setting is turned on again.
pub async fn ensure<F, Fut>(blob: &Blob, dir: &Path, get: F) -> Result<PathBuf, FetchError>
where
    F: FnOnce(String) -> Fut,
    Fut: Future<Output = Result<Vec<u8>, String>>,
{
    if is_installed(blob, dir) {
        return Ok(library_path(dir, blob));
    }
    sweep_partials(blob, dir);
    let archive = get(url(blob)).await.map_err(FetchError::Download)?;
    install(blob, dir, &archive)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A blob whose pins match `library`, and its compressed download.
    fn fake(library: &[u8]) -> (Blob, Vec<u8>) {
        let mut encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::default());
        encoder.write_all(library).unwrap();
        let archive = encoder.finish().unwrap();
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        let blob = Blob {
            archive: "fake.so.bz2",
            library: "fake.so",
            archive_sha256: leak(hex_sha256(&archive)),
            library_sha256: leak(hex_sha256(library)),
        };
        (blob, archive)
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .map(|rd| {
                rd.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    #[test]
    fn each_arch_has_its_cisco_url() {
        let x86 = blob_for_arch("x86_64").unwrap();
        assert_eq!(
            url(x86),
            "https://ciscobinary.openh264.org/libopenh264-2.7.0-linux64.8.so.bz2"
        );
        let arm = blob_for_arch("aarch64").unwrap();
        assert_eq!(
            url(arm),
            "https://ciscobinary.openh264.org/libopenh264-2.7.0-linux-arm64.8.so.bz2"
        );
        assert!(blob_for_arch("riscv64").is_none());
    }

    #[test]
    fn pins_are_sha256_hex() {
        for blob in [LINUX_X86_64, LINUX_AARCH64] {
            for pin in [blob.archive_sha256, blob.library_sha256] {
                assert_eq!(pin.len(), 64);
                assert!(
                    pin.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                );
            }
        }
        // The library pins are the hashes Cisco lists for 2.7.0.
        assert_eq!(
            LINUX_X86_64.library_sha256,
            "1522f873a482923c5ec018a4415e1866898197528828c50f90fd300c94620df3"
        );
    }

    #[test]
    fn a_good_download_installs_and_leaves_one_file() {
        let (blob, archive) = fake(b"pretend this is a shared library");
        let dir = tempfile::tempdir().unwrap();
        let codecs = dir.path().join("codecs");
        let path = install(&blob, &codecs, &archive).unwrap();
        assert_eq!(path, library_path(&codecs, &blob));
        assert_eq!(
            fs::read(&path).unwrap(),
            b"pretend this is a shared library"
        );
        assert_eq!(files(&codecs), vec!["fake.so".to_string()]);
        assert!(is_installed(&blob, &codecs));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o644
            );
        }
    }

    #[test]
    fn a_wrong_archive_hash_is_rejected_and_writes_nothing() {
        let (blob, archive) = fake(b"library");
        let mut tampered = archive.clone();
        *tampered.last_mut().unwrap() ^= 1;
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            install(&blob, dir.path(), &tampered),
            Err(FetchError::ArchiveHash)
        );
        assert!(files(dir.path()).is_empty());
    }

    #[test]
    fn a_wrong_library_hash_is_rejected_and_writes_nothing() {
        let (blob, archive) = fake(b"library");
        let other = Blob {
            library_sha256: LINUX_X86_64.library_sha256,
            ..blob
        };
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            install(&other, dir.path(), &archive),
            Err(FetchError::LibraryHash)
        );
        assert!(files(dir.path()).is_empty());
    }

    #[test]
    fn bad_bzip2_is_rejected() {
        let junk = b"this is not bzip2 at all".to_vec();
        let blob = Blob {
            archive_sha256: Box::leak(hex_sha256(&junk).into_boxed_str()),
            ..LINUX_X86_64
        };
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            install(&blob, dir.path(), &junk),
            Err(FetchError::Decompress)
        );
        assert!(files(dir.path()).is_empty());
        assert_eq!(decompress(&[]), Err(FetchError::Decompress));
    }

    #[test]
    fn a_decompression_bomb_is_refused() {
        let big = vec![0u8; (MAX_LIBRARY_BYTES + 1) as usize];
        let (_, archive) = fake(&big);
        assert_eq!(decompress(&archive), Err(FetchError::Decompress));
    }

    #[test]
    fn a_failed_write_leaves_no_partial_file() {
        let dir = tempfile::tempdir().unwrap();
        // The target is a directory, so the final rename fails.
        let target = dir.path().join("lib.so");
        fs::create_dir(&target).unwrap();
        assert!(write_atomic(&target, b"bytes").is_err());
        assert_eq!(files(dir.path()), vec!["lib.so".to_string()]);
    }

    #[test]
    fn a_damaged_installed_file_is_not_installed() {
        let (blob, archive) = fake(b"library");
        let dir = tempfile::tempdir().unwrap();
        install(&blob, dir.path(), &archive).unwrap();
        fs::write(library_path(dir.path(), &blob), b"corrupt").unwrap();
        assert!(!is_installed(&blob, dir.path()));
        remove(&blob, dir.path());
        assert!(files(dir.path()).is_empty());
        remove(&blob, dir.path());
    }

    #[test]
    fn a_verified_library_is_not_hashed_again_until_it_changes() {
        let (blob, archive) = fake(b"library bytes");
        let dir = tempfile::tempdir().unwrap();
        let path = install(&blob, dir.path(), &archive).unwrap();
        assert_eq!(verified_library(&blob, dir.path()), Some(path.clone()));
        // Same size and time but different bytes: the cached verdict stands
        // (only a stat is done), which is how the hash is skipped.
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        fs::write(&path, b"LIBRARY BYTES").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert_eq!(verified_library(&blob, dir.path()), Some(path.clone()));
        // A different size is looked at again, and fails.
        fs::write(&path, b"short").unwrap();
        assert_eq!(verified_library(&blob, dir.path()), None);
        // A deleted file is gone.
        fs::remove_file(&path).unwrap();
        assert_eq!(verified_library(&blob, dir.path()), None);
    }

    #[test]
    fn stale_partial_downloads_are_swept_before_a_fetch() {
        let (blob, archive) = fake(b"library");
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".fake.so.4242.part"), b"half").unwrap();
        fs::write(dir.path().join("keep.txt"), b"x").unwrap();
        let archive2 = archive.clone();
        futures::executor::block_on(ensure(
            &blob,
            dir.path(),
            move |_| async move { Ok(archive2) },
        ))
        .unwrap();
        assert_eq!(
            files(dir.path()),
            vec!["fake.so".to_string(), "keep.txt".to_string()]
        );
    }

    #[test]
    fn nothing_is_usable_when_the_setting_is_off_or_the_file_missing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(usable_library(true, dir.path()), None);
        assert_eq!(usable_library(false, dir.path()), None);
        if let Some(blob) = blob_for_host() {
            fs::write(library_path(dir.path(), blob), b"not the library").unwrap();
            assert_eq!(
                usable_library(true, dir.path()),
                None,
                "a bad file is not used"
            );
        }
    }

    #[test]
    fn ensure_downloads_once_and_skips_an_intact_install() {
        let (blob, archive) = fake(b"library bytes");
        let dir = tempfile::tempdir().unwrap();
        let calls = std::cell::Cell::new(0);
        let get = |url: String| {
            calls.set(calls.get() + 1);
            assert_eq!(url, "https://ciscobinary.openh264.org/fake.so.bz2");
            let archive = archive.clone();
            async move { Ok(archive) }
        };
        let path = futures::executor::block_on(ensure(&blob, dir.path(), get)).unwrap();
        assert_eq!(calls.get(), 1);
        let again = futures::executor::block_on(ensure(&blob, dir.path(), |_| async {
            Err::<Vec<u8>, _>("must not be called".into())
        }))
        .unwrap();
        assert_eq!(path, again);
    }

    #[test]
    fn ensure_reports_a_failed_download() {
        let (blob, _) = fake(b"library bytes");
        let dir = tempfile::tempdir().unwrap();
        let err = futures::executor::block_on(ensure(&blob, dir.path(), |_| async {
            Err::<Vec<u8>, _>("offline".to_string())
        }))
        .unwrap_err();
        assert_eq!(err, FetchError::Download("offline".into()));
        assert!(files(dir.path()).is_empty());
    }
}
