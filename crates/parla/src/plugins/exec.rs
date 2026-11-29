//! Where a plugin's local program lives (spec 7.4).
//!
//! A path the user gave in `plugins.<id>.exec.<program>` wins. It has to be
//! an absolute path to an executable regular file; a bad one is reported as
//! "not found", never silently replaced by a different binary. Otherwise the
//! program is looked up on the login `PATH`: the app's own `PATH` plus the
//! places a GUI app does not inherit on macOS and Linux. The same value is
//! handed to the child process, so `gh` finds `git` and its helpers.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use plugin_host::install::resolve_on_path;

/// The result of reading a user-given path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UserPath {
    /// The setting is absent.
    None,
    /// The setting names a path that is not an executable regular file.
    Invalid,
    /// The setting names a usable executable (canonicalised).
    Found(PathBuf),
}

impl UserPath {
    pub fn found(&self) -> Option<&Path> {
        match self {
            Self::Found(path) => Some(path),
            _ => None,
        }
    }

    /// Checks a path the user typed with the same rules the resolver uses.
    /// An empty string means no override; a relative path, a directory or a
    /// file without execute permission is invalid and is never written.
    pub fn check(raw: &str) -> Self {
        if raw.is_empty() {
            return Self::None;
        }
        let path = PathBuf::from(raw);
        if !path.is_absolute() {
            return Self::Invalid;
        }
        match executable(&path) {
            Some(path) => Self::Found(path),
            None => Self::Invalid,
        }
    }
}

/// Reads the setting and searches the login `PATH`. Cheap to clone and safe
/// to call from the installer (consent) and from a guest call (host backend):
/// both see the same path unless the user changed the setting meanwhile.
#[derive(Clone, Debug)]
pub struct ExecResolver {
    settings_file: PathBuf,
    /// Tests pin the login `PATH` instead of using the machine's.
    path_override: Option<OsString>,
}

impl ExecResolver {
    pub fn new(settings_file: impl Into<PathBuf>) -> Self {
        Self {
            settings_file: settings_file.into(),
            path_override: None,
        }
    }

    /// Tests only: use this `PATH` in place of the app's.
    pub fn with_path(mut self, path: impl Into<OsString>) -> Self {
        self.path_override = Some(path.into());
        self
    }

    /// The `PATH` used for detection and for the child process.
    pub fn path(&self) -> OsString {
        let base = self
            .path_override
            .clone()
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default();
        let mut dirs: Vec<PathBuf> = std::env::split_paths(&base).collect();
        let mut extra: Vec<PathBuf> = Vec::new();
        if cfg!(any(target_os = "macos", target_os = "linux")) {
            extra.push(PathBuf::from("/opt/homebrew/bin"));
            extra.push(PathBuf::from("/usr/local/bin"));
            if let Some(home) = std::env::var_os("HOME") {
                extra.push(Path::new(&home).join(".local/bin"));
            }
            extra.push(PathBuf::from("/home/linuxbrew/.linuxbrew/bin"));
        }
        for dir in extra {
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        std::env::join_paths(dirs).unwrap_or(base)
    }

    /// What the user asked for, checked as an absolute executable file.
    pub fn user_path(&self, plugin: &str, program: &str) -> UserPath {
        let Some(raw) = read_setting(&self.settings_file, plugin, program) else {
            return UserPath::None;
        };
        UserPath::check(&raw)
    }

    /// The path to grant or to compare with the grant, if there is one.
    pub fn resolve(&self, plugin: &str, program: &str) -> Option<PathBuf> {
        match self.user_path(plugin, program) {
            UserPath::Found(path) => Some(path),
            // A bad user path does not fall back to a different binary.
            UserPath::Invalid => None,
            UserPath::None => resolve_on_path(program, &self.path()),
        }
    }
}

fn executable(path: &Path) -> Option<PathBuf> {
    let canonical = std::fs::canonicalize(path).ok()?;
    let md = std::fs::metadata(&canonical).ok()?;
    if !md.is_file() {
        return None;
    }
    #[cfg(unix)]
    if std::os::unix::fs::PermissionsExt::mode(&md.permissions()) & 0o111 == 0 {
        return None;
    }
    Some(canonical)
}

/// Reads only `plugins.<plugin>.exec.<program>` as a string. The settings
/// store has already validated the file; a hand edit or a read error just
/// means "no override".
fn read_setting(file: &Path, plugin: &str, program: &str) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value
        .get("plugins")?
        .get(plugin)?
        .get("exec")?
        .get(program)?
        .as_str()
        .map(str::to_owned)
}

/// Turns a resolver into the closure the installer takes at consent.
pub fn installer_resolver(resolver: ExecResolver) -> plugin_host::install::ExecResolver {
    Box::new(move |program| resolver.resolve("github-previewer", program))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn temp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn a_user_path_wins_and_a_bad_one_is_not_found() {
        let dir = temp();
        let bin = dir.path().join("gh");
        fs::write(&bin, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let file = dir.path().join("settings.json");
        fs::write(
            &file,
            format!(
                r#"{{"plugins":{{"github-previewer":{{"exec":{{"gh":{:?}}}}}}}}}"#,
                bin.to_string_lossy()
            ),
        )
        .unwrap();
        let resolver = ExecResolver::new(&file).with_path("");
        assert_eq!(
            resolver.resolve("github-previewer", "gh"),
            Some(fs::canonicalize(&bin).unwrap())
        );
        assert_eq!(
            resolver.user_path("github-previewer", "gh"),
            UserPath::Found(fs::canonicalize(&bin).unwrap())
        );
        assert_eq!(resolver.resolve("github-previewer", "other"), None);

        // A relative path, a directory and a non-executable file are all
        // "not found", not a fallback to PATH.
        let not_exec = dir.path().join("not-exec");
        fs::write(&not_exec, "x").unwrap();
        for bad in [
            "./gh",
            not_exec.to_string_lossy().as_ref(),
            dir.path().to_string_lossy().as_ref(),
        ] {
            fs::write(
                &file,
                serde_json::json!({
                    "plugins": {"github-previewer": {"exec": {"gh": bad}}}
                })
                .to_string(),
            )
            .unwrap();
            assert_eq!(
                resolver.resolve("github-previewer", "gh"),
                None,
                "{bad} must not be run"
            );
        }
        fs::write(&file, "{}").unwrap();
        assert_eq!(resolver.user_path("github-previewer", "gh"), UserPath::None);
    }

    #[test]
    fn searches_the_login_path_in_order() {
        let dir = temp();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        fs::create_dir(&first).unwrap();
        fs::create_dir(&second).unwrap();
        for d in [&first, &second] {
            let bin = d.join("gh");
            fs::write(&bin, "x").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let file = dir.path().join("settings.json");
        fs::write(&file, "{}").unwrap();
        let path = std::env::join_paths([&first, &second]).unwrap();
        let resolver = ExecResolver::new(&file).with_path(path.clone());
        assert_eq!(
            resolver.resolve("github-previewer", "gh"),
            Some(fs::canonicalize(first.join("gh")).unwrap())
        );
        let child_path = resolver.path();
        let found: Vec<PathBuf> = std::env::split_paths(&child_path).collect();
        assert_eq!(&found[0], &first);
        assert!(found.iter().any(|p| p == Path::new("/opt/homebrew/bin")));
        assert!(found.iter().any(|p| p == Path::new("/usr/local/bin")));
    }
}
