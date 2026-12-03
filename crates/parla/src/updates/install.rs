//! Install a verified update package over the running macOS app bundle.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[cfg(target_os = "macos")]
use std::ffi::OsStr;

/// Runs external installer tools without a shell.
pub trait Runner: Send + Sync {
    /// Runs argv[0] with the rest as arguments; returns exit success, stdout, stderr.
    fn run(&self, argv: &[OsString]) -> io::Result<Output>;
}

pub struct SystemRunner;

impl Runner for SystemRunner {
    fn run(&self, argv: &[OsString]) -> io::Result<Output> {
        let Some((program, args)) = argv.split_first() else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        Command::new(program).args(args).output()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotInstallable {
    NotABundle,
    Translocated,
    OnMountedVolume,
    ReadOnly,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallError {
    Attach,
    MissingApp,
    BadSignature,
    WrongBundleId,
    Copy,
    /// The new app could not be swapped in; the installed app is as it was.
    Swap,
    /// macOS refused the swap (App Management): the user has to allow Parla
    /// to update apps in System Settings first.
    NotAllowed,
    Unsupported,
}

pub const BUNDLE_ID: &str = "com.justparla.parla";

/// The .app bundle that contains `exe` if Parla can replace it.
///
/// The `writable` callback must check whether the current user can write to
/// the supplied path. Both the bundle and its parent must be writable: the
/// new app is staged next to the bundle and swapped in.
#[cfg(target_os = "macos")]
pub fn running_bundle(
    exe: &Path,
    writable: &dyn Fn(&Path) -> bool,
) -> Result<PathBuf, NotInstallable> {
    let macos = exe.parent().ok_or(NotInstallable::NotABundle)?;
    if macos.file_name() != Some(OsStr::new("MacOS")) {
        return Err(NotInstallable::NotABundle);
    }
    let contents = macos.parent().ok_or(NotInstallable::NotABundle)?;
    if contents.file_name() != Some(OsStr::new("Contents")) {
        return Err(NotInstallable::NotABundle);
    }
    let bundle = contents.parent().ok_or(NotInstallable::NotABundle)?;
    if bundle.extension() != Some(OsStr::new("app")) {
        return Err(NotInstallable::NotABundle);
    }
    if exe
        .components()
        .any(|component| component.as_os_str() == OsStr::new("AppTranslocation"))
    {
        return Err(NotInstallable::Translocated);
    }
    if bundle.starts_with("/Volumes") {
        return Err(NotInstallable::OnMountedVolume);
    }
    let parent = bundle.parent().ok_or(NotInstallable::NotABundle)?;
    if !writable(bundle) || !writable(parent) {
        return Err(NotInstallable::ReadOnly);
    }
    Ok(bundle.to_path_buf())
}

#[cfg(not(target_os = "macos"))]
pub fn running_bundle(
    exe: &Path,
    writable: &dyn Fn(&Path) -> bool,
) -> Result<PathBuf, NotInstallable> {
    let _ = (exe, writable);
    Err(NotInstallable::Unsupported)
}

/// Installs an already-verified disk image over `bundle`.
///
/// The installed app is never edited in place. The new app is copied next to
/// it (`Parla.app.new`, same volume), checked with `codesign`, and only then
/// swapped with the installed one in a single atomic exchange (`renamex_np`
/// with `RENAME_SWAP`; two renames with a restore where the filesystem lacks
/// it). Any failure before the swap leaves the installed app untouched and
/// removes the staging copy, so quitting or running out of disk space during
/// the install cannot leave a half-written bundle.
///
/// The image is always detached after a successful attach. A failed detach is
/// logged and does not fail the install. The new app's designated requirement
/// is deliberately not compared with the running app's requirement.
#[cfg(target_os = "macos")]
pub fn install(
    dmg: &Path,
    bundle: &Path,
    mount_dir: &Path,
    runner: &dyn Runner,
) -> Result<(), InstallError> {
    let attach = vec![
        OsString::from("/usr/bin/hdiutil"),
        OsString::from("attach"),
        OsString::from("-nobrowse"),
        OsString::from("-readonly"),
        OsString::from("-noautoopen"),
        OsString::from("-mountpoint"),
        mount_dir.as_os_str().to_owned(),
        dmg.as_os_str().to_owned(),
    ];
    if !succeeded(&attach, runner.run(&attach)) {
        return Err(InstallError::Attach);
    }

    let staged = sibling(bundle, "new");
    let result = stage_from_mount(&staged, mount_dir, runner);
    if !detach(mount_dir, runner) {
        crate::log::warn("update: the disk image did not detach");
    }
    let result = result.and_then(|()| verify(&staged, runner));
    match result {
        Ok(()) => swap(&staged, bundle).inspect_err(|_| remove_dir(&staged)),
        Err(error) => {
            remove_dir(&staged);
            Err(error)
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn install(
    dmg: &Path,
    bundle: &Path,
    mount_dir: &Path,
    runner: &dyn Runner,
) -> Result<(), InstallError> {
    let _ = (dmg, bundle, mount_dir, runner);
    Err(InstallError::Unsupported)
}

/// `<bundle>.<suffix>` next to the bundle, for example `Parla.app.new`.
#[cfg(target_os = "macos")]
fn sibling(bundle: &Path, suffix: &str) -> PathBuf {
    let mut name = bundle.as_os_str().to_owned();
    name.push(".");
    name.push(suffix);
    PathBuf::from(name)
}

#[cfg(target_os = "macos")]
fn remove_dir(path: &Path) {
    let _ = std::fs::remove_dir_all(path);
}

/// Checks the mounted app, then copies it to `staged`.
#[cfg(target_os = "macos")]
fn stage_from_mount(
    staged: &Path,
    mount_dir: &Path,
    runner: &dyn Runner,
) -> Result<(), InstallError> {
    let mounted_app = mount_dir.join("Parla.app");
    if !mounted_app.is_dir() {
        return Err(InstallError::MissingApp);
    }
    verify(&mounted_app, runner)?;

    let identifier = vec![
        OsString::from("/usr/libexec/PlistBuddy"),
        OsString::from("-c"),
        OsString::from("Print :CFBundleIdentifier"),
        mounted_app
            .join("Contents/Info.plist")
            .as_os_str()
            .to_owned(),
    ];
    let output = runner.run(&identifier);
    let found = output
        .as_ref()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    if found.as_deref() != Some(BUNDLE_ID) {
        match found {
            Some(other) => crate::log::warn(&format!(
                "update: install step {} found bundle id {:?}",
                tool(&identifier),
                capped(other.as_bytes())
            )),
            None => {
                succeeded(&identifier, output);
            }
        }
        return Err(InstallError::WrongBundleId);
    }

    // A leftover from an interrupted attempt must not seed this copy.
    remove_dir(staged);
    let copy = vec![
        OsString::from("/usr/bin/rsync"),
        OsString::from("-a"),
        OsString::from("--delete"),
        directory_argument(&mounted_app),
        directory_argument(staged),
    ];
    if !succeeded(&copy, runner.run(&copy)) {
        return Err(InstallError::Copy);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn verify(app: &Path, runner: &dyn Runner) -> Result<(), InstallError> {
    let verify = vec![
        OsString::from("/usr/bin/codesign"),
        OsString::from("--verify"),
        OsString::from("--deep"),
        OsString::from("--strict"),
        app.as_os_str().to_owned(),
    ];
    if succeeded(&verify, runner.run(&verify)) {
        Ok(())
    } else {
        Err(InstallError::BadSignature)
    }
}

/// The renames [`swap`] needs, so tests can make them fail.
pub trait SwapFs {
    /// Atomically exchanges two paths.
    fn exchange(&self, a: &Path, b: &Path) -> io::Result<()>;
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    /// Removes a folder and everything in it, ignoring failure.
    fn remove(&self, path: &Path);
}

/// The real filesystem.
#[cfg(target_os = "macos")]
pub struct SystemFs;

#[cfg(target_os = "macos")]
impl SwapFs for SystemFs {
    fn exchange(&self, a: &Path, b: &Path) -> io::Result<()> {
        exchange(a, b)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }
    fn remove(&self, path: &Path) {
        remove_dir(path);
    }
}

/// Puts `staged` in place of `bundle`. On success `staged` is gone and the
/// old app is removed; on failure `bundle` is as it was.
#[cfg(target_os = "macos")]
pub fn swap(staged: &Path, bundle: &Path) -> Result<(), InstallError> {
    swap_with(staged, bundle, &SystemFs)
}

/// [`swap`] through `fs`. A rename macOS refuses (`EPERM` or `EACCES`) for an
/// app in an Applications folder is App Management: [`InstallError::NotAllowed`].
#[cfg(target_os = "macos")]
pub fn swap_with(staged: &Path, bundle: &Path, fs: &dyn SwapFs) -> Result<(), InstallError> {
    match fs.exchange(staged, bundle) {
        Ok(()) => {
            // `staged` now holds the previous app.
            fs.remove(staged);
            return Ok(());
        }
        Err(e) => crate::log::warn(&format!(
            "update: swap exchange failed for {}: {e}",
            bundle.display()
        )),
    }
    // No atomic exchange here: move the old app aside, then the new one in.
    let old = sibling(bundle, "old");
    fs.remove(&old);
    if let Err(e) = fs.rename(bundle, &old) {
        return Err(swap_failed(bundle, &e));
    }
    if let Err(e) = fs.rename(staged, bundle) {
        let _ = fs.rename(&old, bundle);
        return Err(swap_failed(bundle, &e));
    }
    fs.remove(&old);
    Ok(())
}

/// Logs a failed swap rename and says whether macOS refused it.
#[cfg(target_os = "macos")]
fn swap_failed(bundle: &Path, error: &io::Error) -> InstallError {
    crate::log::warn(&format!(
        "update: swap rename failed for {}: {error}",
        bundle.display()
    ));
    let denied = matches!(error.raw_os_error(), Some(libc::EPERM | libc::EACCES));
    let in_applications = bundle
        .parent()
        .and_then(Path::file_name)
        // `/Applications` or `~/Applications` (compared in lower case).
        .is_some_and(|name| name.eq_ignore_ascii_case("applications"));
    if denied && in_applications {
        InstallError::NotAllowed
    } else {
        InstallError::Swap
    }
}

/// Atomically exchanges two paths (`renamex_np` with `RENAME_SWAP`).
#[cfg(target_os = "macos")]
fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt as _;
    let c = |p: &Path| {
        std::ffi::CString::new(p.as_os_str().as_bytes())
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
    };
    let (a, b) = (c(a)?, c(b)?);
    // SAFETY: both arguments are valid NUL-terminated paths for the call.
    let rc = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "macos")]
fn detach(mount_dir: &Path, runner: &dyn Runner) -> bool {
    let detach = vec![
        OsString::from("/usr/bin/hdiutil"),
        OsString::from("detach"),
        mount_dir.as_os_str().to_owned(),
    ];
    if succeeded(&detach, runner.run(&detach)) {
        return true;
    }

    let force = vec![
        OsString::from("/usr/bin/hdiutil"),
        OsString::from("detach"),
        OsString::from("-force"),
        mount_dir.as_os_str().to_owned(),
    ];
    succeeded(&force, runner.run(&force))
}

#[cfg(target_os = "macos")]
fn directory_argument(path: &Path) -> OsString {
    let mut argument = path.as_os_str().to_owned();
    argument.push("/");
    argument
}

/// The most stderr a failed step logs.
#[cfg(target_os = "macos")]
const MAX_LOGGED_STDERR: usize = 512;

/// Whether the step ran and exited successfully. A failure is logged at
/// WARN with the tool, its exit status and the start of its stderr.
#[cfg(target_os = "macos")]
fn succeeded(argv: &[OsString], result: io::Result<Output>) -> bool {
    match result {
        Ok(output) if output.status.success() => true,
        Ok(output) => {
            crate::log::warn(&format!(
                "update: install step {} {}: {}, stderr {:?}",
                tool(argv),
                step_name(argv),
                output.status,
                capped(&output.stderr)
            ));
            false
        }
        Err(e) => {
            crate::log::warn(&format!(
                "update: install step {} {} did not start: {e}",
                tool(argv),
                step_name(argv)
            ));
            false
        }
    }
}

/// The program a step runs.
#[cfg(target_os = "macos")]
fn tool(argv: &[OsString]) -> String {
    argv.first()
        .map(|t| t.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The first argument (the `hdiutil` verb, a flag otherwise).
#[cfg(target_os = "macos")]
fn step_name(argv: &[OsString]) -> String {
    argv.get(1)
        .map(|t| t.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// At most [`MAX_LOGGED_STDERR`] bytes of `bytes`, trimmed, lossily decoded.
#[cfg(target_os = "macos")]
fn capped(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_LOGGED_STDERR)]);
    text.trim().to_string()
}
