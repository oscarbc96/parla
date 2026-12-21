//! Per-user installation of the `parla` command. The link lives in a directory
//! the user owns; installation never elevates and never replaces another file.

use std::io;
use std::path::{Path, PathBuf};

/// Whether the command at an [`Installer`]'s path belongs to this app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallStatus {
    NotInstalled,
    Installed,
    /// Another file or link already uses the command name.
    Occupied,
}

/// One app binary and the command link that launches it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installer {
    exe: PathBuf,
    link: PathBuf,
}

impl Installer {
    /// The running app and the platform's per-user command path.
    pub fn discover() -> io::Result<Self> {
        let exe = std::env::current_exe()?;
        #[cfg(unix)]
        let link = dirs::home_dir()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "home directory not found"))?
            .join(".local")
            .join("bin")
            .join("parla");
        #[cfg(windows)]
        let link = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is not set"))?
            .join("Parla")
            .join("bin")
            .join("parla.exe");
        Ok(Self { exe, link })
    }

    /// An installer for explicit paths, used by the view tests and visual
    /// fixtures so they never touch the user's real command directory.
    pub fn new(exe: impl Into<PathBuf>, link: impl Into<PathBuf>) -> Self {
        Self {
            exe: exe.into(),
            link: link.into(),
        }
    }

    /// The command path shown in Settings and opened by Show path.
    pub fn link(&self) -> &Path {
        &self.link
    }

    pub fn status(&self) -> InstallStatus {
        let Ok(meta) = std::fs::symlink_metadata(&self.link) else {
            return InstallStatus::NotInstalled;
        };
        if meta.file_type().is_symlink()
            && std::fs::read_link(&self.link).is_ok_and(|target| target == self.exe)
        {
            InstallStatus::Installed
        } else {
            InstallStatus::Occupied
        }
    }

    /// Creates the command link. An existing link to this same binary is
    /// already installed; every other existing path is left alone.
    pub fn install(&self) -> io::Result<()> {
        match self.status() {
            InstallStatus::Installed => return Ok(()),
            InstallStatus::Occupied => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} already exists", self.link.display()),
                ));
            }
            InstallStatus::NotInstalled => {}
        }
        let bin = self.link.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "command path has no parent")
        })?;
        std::fs::create_dir_all(bin)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&self.exe, &self.link)?;
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(&self.exe, &self.link)?;
        #[cfg(windows)]
        if let Err(error) = self.add_to_user_path() {
            let _ = std::fs::remove_file(&self.link);
            return Err(error);
        }
        Ok(())
    }

    /// Removes only a link that points at this app. Removing an absent command
    /// is a no-op.
    pub fn uninstall(&self) -> io::Result<()> {
        match self.status() {
            InstallStatus::NotInstalled => {
                #[cfg(windows)]
                self.remove_from_user_path()?;
                return Ok(());
            }
            InstallStatus::Occupied => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!(
                        "{} is not managed by this copy of Parla",
                        self.link.display()
                    ),
                ));
            }
            InstallStatus::Installed => {}
        }
        std::fs::remove_file(&self.link)?;
        #[cfg(windows)]
        self.remove_from_user_path()?;
        Ok(())
    }

    #[cfg(windows)]
    fn add_to_user_path(&self) -> io::Result<()> {
        let old = windows_user_path()?;
        let bin = self.link.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "command path has no parent")
        })?;
        let new = windows_path_with(&old, bin);
        set_windows_user_path(&new)
    }

    #[cfg(windows)]
    fn remove_from_user_path(&self) -> io::Result<()> {
        let old = windows_user_path()?;
        let bin = self.link.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "command path has no parent")
        })?;
        let new = windows_path_without(&old, bin);
        set_windows_user_path(&new)
    }
}

fn windows_entry_matches(entry: &str, bin: &Path) -> bool {
    let bin = bin.to_string_lossy();
    entry
        .trim()
        .trim_matches('"')
        .trim_end_matches(['\\', '/'])
        .eq_ignore_ascii_case(bin.trim_end_matches(['\\', '/']))
}

/// Adds `bin` to a Windows PATH string once. Public for the cross-platform
/// unit test; the running installer calls it only on Windows.
#[doc(hidden)]
pub fn windows_path_with(existing: &str, bin: &Path) -> String {
    if existing
        .split(';')
        .any(|entry| windows_entry_matches(entry, bin))
    {
        return existing.to_string();
    }
    let bin = bin.to_string_lossy();
    if existing.trim().is_empty() {
        bin.into_owned()
    } else {
        format!("{};{bin}", existing.trim_end_matches(';'))
    }
}

/// Removes every entry that names `bin`, leaving all other entries unchanged.
#[doc(hidden)]
pub fn windows_path_without(existing: &str, bin: &Path) -> String {
    existing
        .split(';')
        .filter(|entry| !entry.is_empty() && !windows_entry_matches(entry, bin))
        .collect::<Vec<_>>()
        .join(";")
}

#[cfg(windows)]
fn windows_user_path() -> io::Result<String> {
    let out = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8; [Environment]::GetEnvironmentVariable('Path', 'User')",
        ])
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other("could not read the user PATH"));
    }
    String::from_utf8(out.stdout)
        .map(|s| s.trim_end_matches(['\r', '\n']).to_string())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(windows)]
fn set_windows_user_path(path: &str) -> io::Result<()> {
    let status = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Environment]::SetEnvironmentVariable('Path', $args[0], 'User')",
            path,
        ])
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("could not update the user PATH"))
    }
}
