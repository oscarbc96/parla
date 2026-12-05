//! What the app needs to install an update itself: a verified download, the
//! running bundle and the install step. Only macOS builds that carry the
//! update public key and run from a writable `Parla.app` have one.

use std::path::{Path, PathBuf};

use super::download::Downloader;
use super::install::{self, InstallError, NotInstallable};
use super::package;

/// Installs a verified disk image over the running bundle.
pub type InstallFn = dyn Fn(&Path) -> Result<(), InstallError> + Send + Sync;

pub struct SelfUpdate {
    pub downloader: Downloader,
    /// The base64 minisign public key the download is checked against.
    pub public_key: String,
    /// The `Parla.app` that `App::restart` relaunches.
    pub bundle: PathBuf,
    pub install: Box<InstallFn>,
}

/// Why this build cannot install updates itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unavailable {
    /// The build carries no update public key (a local build).
    NoPublicKey,
    /// The running executable could not be found.
    NoExecutable,
    /// The app is not somewhere Parla can replace it.
    Bundle(NotInstallable),
}

/// The public key and the bundle to replace, or why there are none. Every
/// reason is logged (a missing key at INFO, the rest at WARN), so
/// `parla.log` says why only Download shows.
pub fn locate(
    public_key: Option<&str>,
    exe: Option<&Path>,
    writable: &dyn Fn(&Path) -> bool,
) -> Result<(String, PathBuf), Unavailable> {
    let found = match (public_key, exe) {
        (None, _) => Err(Unavailable::NoPublicKey),
        (Some(_), None) => Err(Unavailable::NoExecutable),
        (Some(key), Some(exe)) => install::running_bundle(exe, writable)
            .map(|bundle| (key.to_string(), bundle))
            .map_err(Unavailable::Bundle),
    };
    match &found {
        Ok((_, bundle)) => crate::log::info(&format!(
            "update: self-update available for {}",
            bundle.display()
        )),
        // A local build has no key: not worth a warning on every start.
        Err(Unavailable::NoPublicKey) => {
            crate::log::info("update: self-update unavailable: NoPublicKey")
        }
        Err(reason) => crate::log::warn(&format!("update: self-update unavailable: {reason:?}")),
    }
    found
}

impl SelfUpdate {
    /// What this build needs to update itself, or why it cannot: macOS, the
    /// public key compiled in, and a writable, non-translocated `Parla.app`.
    pub fn detect(current: &semver::Version) -> Result<Self, Unavailable> {
        let exe = std::env::current_exe().ok();
        let (public_key, bundle) = locate(package::update_public_key(), exe.as_deref(), &writable)?;
        let dir = settings::paths::cache_dir().join("updates");
        let target = bundle.clone();
        let cache = dir.clone();
        Ok(Self {
            downloader: Downloader::new(dir, current),
            public_key,
            bundle,
            install: Box::new(move |dmg| {
                // A new mount point per attempt: a retry never reuses a folder
                // an earlier, failed attempt may still have mounted.
                clean_stale_mounts(&cache);
                let mount = unique_mount_dir(&cache);
                let _ = std::fs::create_dir_all(&mount);
                let result = install::install(dmg, &target, &mount, &install::SystemRunner);
                let _ = std::fs::remove_dir(&mount);
                let _ = std::fs::remove_file(dmg);
                result
            }),
        })
    }
}

/// `<cache>/mount-<pid>-<n>`, not used by any earlier attempt of this run.
fn unique_mount_dir(cache: &Path) -> PathBuf {
    static ATTEMPT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = ATTEMPT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    cache.join(format!("mount-{}-{n}", std::process::id()))
}

/// Removes empty `mount-*` folders earlier runs left behind. A folder that is
/// still a mount point is busy and stays.
fn clean_stale_mounts(cache: &Path) {
    let Ok(entries) = std::fs::read_dir(cache) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with("mount-") {
            let _ = std::fs::remove_dir(entry.path());
        }
    }
}

#[cfg(target_os = "macos")]
fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt as _;
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `c` is a valid NUL-terminated path for the call.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(not(target_os = "macos"))]
fn writable(_path: &Path) -> bool {
    false
}
