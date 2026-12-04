//! Where a plugin's local program lives (spec 7.4).
//!
//! A path the user gave in `plugins.<id>.exec.<program>` wins. It has to be
//! an absolute path (a leading `~/` means the home folder) to an executable
//! regular file; a bad one is reported with its reason, never silently
//! replaced by a different binary. Otherwise the program is looked up on the
//! login `PATH`: the app's own `PATH` plus the places a GUI app does not
//! inherit on macOS and Linux (Homebrew, version manager shims such as mise
//! and asdf, Nix, MacPorts, `~/.cargo/bin`, `~/bin`). The same value is
//! handed to the child process, so `gh` finds `git` and its helpers.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub use client_plugin_host::install::ExecPathProblem;
use client_plugin_host::install::{check_executable, resolve_on_path};

/// The result of reading a user-given path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UserPath {
    /// The setting is absent.
    None,
    /// The setting names a path that cannot be run, and why.
    Invalid(ExecPathProblem),
    /// The setting names a usable executable (see
    /// [`check_executable`] for the form).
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
    /// An empty string means no override; `~/` stands for the home folder;
    /// a relative path, a missing file, a directory or a file without
    /// execute permission is invalid and is never written.
    pub fn check(raw: &str) -> Self {
        Self::check_with_home(raw, std::env::var_os("HOME").as_deref())
    }

    /// [`check`](Self::check) with `home` for `~`.
    pub fn check_with_home(raw: &str, home: Option<&std::ffi::OsStr>) -> Self {
        let raw = raw.trim();
        if raw.is_empty() {
            return Self::None;
        }
        let path = match (raw.strip_prefix("~/"), home) {
            (Some(rest), Some(home)) => Path::new(home).join(rest),
            _ if raw == "~" => return Self::Invalid(ExecPathProblem::Directory),
            _ => PathBuf::from(raw),
        };
        match check_executable(&path) {
            Ok(path) => Self::Found(path),
            Err(problem) => Self::Invalid(problem),
        }
    }
}

/// The folders searched after the app's own `PATH`, in order. `var` reads
/// an environment variable (tests pass their own).
pub fn extra_dirs(var: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let mut extra: Vec<PathBuf> = Vec::new();
    if !cfg!(any(target_os = "macos", target_os = "linux")) {
        return extra;
    }
    let set = |name: &str| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let home = set("HOME");
    extra.push(PathBuf::from("/opt/homebrew/bin"));
    extra.push(PathBuf::from("/usr/local/bin"));
    if let Some(home) = &home {
        extra.push(home.join(".local/bin"));
    }
    extra.push(PathBuf::from("/home/linuxbrew/.linuxbrew/bin"));
    // mise: MISE_DATA_DIR, else XDG_DATA_HOME/mise, else ~/.local/share/mise.
    let mise = set("MISE_DATA_DIR")
        .or_else(|| set("XDG_DATA_HOME").map(|d| d.join("mise")))
        .or_else(|| home.as_ref().map(|h| h.join(".local/share/mise")));
    if let Some(mise) = mise {
        extra.push(mise.join("shims"));
    }
    // asdf: ASDF_DATA_DIR, else ~/.asdf.
    if let Some(asdf) = set("ASDF_DATA_DIR").or_else(|| home.as_ref().map(|h| h.join(".asdf"))) {
        extra.push(asdf.join("shims"));
    }
    if let Some(home) = &home {
        extra.push(home.join(".nix-profile/bin"));
    }
    extra.push(PathBuf::from("/run/current-system/sw/bin"));
    extra.push(PathBuf::from("/nix/var/nix/profiles/default/bin"));
    // MacPorts.
    extra.push(PathBuf::from("/opt/local/bin"));
    if let Some(home) = &home {
        extra.push(home.join(".cargo/bin"));
        extra.push(home.join("bin"));
    }
    extra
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

    /// The `PATH` used for detection and for the child process: the app's
    /// own first, then [`extra_dirs`].
    pub fn path(&self) -> OsString {
        let base = self
            .path_override
            .clone()
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default();
        let mut dirs: Vec<PathBuf> = std::env::split_paths(&base).collect();
        for dir in extra_dirs(|name| std::env::var_os(name)) {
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
            UserPath::Invalid(_) => None,
            UserPath::None => resolve_on_path(program, &self.path()),
        }
    }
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
pub fn installer_resolver(resolver: ExecResolver) -> client_plugin_host::install::ExecResolver {
    Box::new(move |program| resolver.resolve("github", program))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn temp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    #[cfg_attr(windows, ignore = "Unix exec bits and login PATH")]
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
                r#"{{"plugins":{{"github":{{"exec":{{"gh":{:?}}}}}}}}}"#,
                bin.to_string_lossy()
            ),
        )
        .unwrap();
        let resolver = ExecResolver::new(&file).with_path("");
        assert_eq!(
            resolver.resolve("github", "gh"),
            Some(fs::canonicalize(&bin).unwrap())
        );
        assert_eq!(
            resolver.user_path("github", "gh"),
            UserPath::Found(fs::canonicalize(&bin).unwrap())
        );
        assert_eq!(resolver.resolve("github", "other"), None);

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
                    "plugins": {"github": {"exec": {"gh": bad}}}
                })
                .to_string(),
            )
            .unwrap();
            assert_eq!(
                resolver.resolve("github", "gh"),
                None,
                "{bad} must not be run"
            );
        }
        fs::write(&file, "{}").unwrap();
        assert_eq!(resolver.user_path("github", "gh"), UserPath::None);
    }

    fn exe(path: &Path, body: &str) {
        fs::write(path, body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    #[cfg_attr(windows, ignore = "Unix exec bits and login PATH")]
    fn a_user_path_says_why_it_is_invalid() {
        let dir = temp();
        let root = fs::canonicalize(dir.path()).unwrap();
        let bin = root.join("gh");
        exe(&bin, "#!/bin/sh\n");
        let not_exec = root.join("plain");
        fs::write(&not_exec, "x").unwrap();
        let home = Some(root.as_os_str());
        let check = |raw: &str| UserPath::check_with_home(raw, home);
        assert_eq!(check(""), UserPath::None);
        assert_eq!(check("  "), UserPath::None);
        assert_eq!(check("gh"), UserPath::Invalid(ExecPathProblem::NotAbsolute));
        assert_eq!(
            check("./gh"),
            UserPath::Invalid(ExecPathProblem::NotAbsolute)
        );
        assert_eq!(
            check(root.join("missing").to_str().unwrap()),
            UserPath::Invalid(ExecPathProblem::NotFound)
        );
        assert_eq!(
            check(root.to_str().unwrap()),
            UserPath::Invalid(ExecPathProblem::Directory)
        );
        assert_eq!(
            check(not_exec.to_str().unwrap()),
            UserPath::Invalid(ExecPathProblem::NotExecutable)
        );
        // `~/` is the home folder; surrounding blanks are ignored.
        assert_eq!(check("~/gh"), UserPath::Found(bin.clone()));
        assert_eq!(check(" ~/gh "), UserPath::Found(bin.clone()));
        assert_eq!(
            UserPath::check_with_home("~/gh", None),
            UserPath::Invalid(ExecPathProblem::NotAbsolute)
        );
    }

    /// A mise shim (`shims/gh` -> the `mise` binary) given as the user path
    /// is kept as the shim: granting `mise` would run the wrong program.
    #[cfg(unix)]
    #[test]
    fn a_user_path_to_a_shim_keeps_the_shim() {
        let dir = temp();
        let root = fs::canonicalize(dir.path()).unwrap();
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("shims")).unwrap();
        exe(&root.join("bin/mise"), "#!/bin/sh\n");
        std::os::unix::fs::symlink(root.join("bin/mise"), root.join("shims/gh")).unwrap();
        let file = root.join("settings.json");
        fs::write(
            &file,
            serde_json::json!({
                "plugins": {"github": {"exec": {"gh": root.join("shims/gh")}}}
            })
            .to_string(),
        )
        .unwrap();
        let resolver = ExecResolver::new(&file).with_path("");
        assert_eq!(
            resolver.resolve("github", "gh"),
            Some(root.join("shims/gh"))
        );
        // And found on the PATH the same way.
        fs::write(&file, "{}").unwrap();
        let resolver = ExecResolver::new(&file).with_path(root.join("shims").into_os_string());
        assert_eq!(
            resolver.resolve("github", "gh"),
            Some(root.join("shims/gh"))
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn version_manager_and_package_folders_are_searched() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| OsString::from(v))
            }
        };
        let dirs = extra_dirs(env(&[("HOME", "/h")]));
        let want: Vec<PathBuf> = [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/h/.local/bin",
            "/home/linuxbrew/.linuxbrew/bin",
            "/h/.local/share/mise/shims",
            "/h/.asdf/shims",
            "/h/.nix-profile/bin",
            "/run/current-system/sw/bin",
            "/nix/var/nix/profiles/default/bin",
            "/opt/local/bin",
            "/h/.cargo/bin",
            "/h/bin",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        assert_eq!(dirs, want);

        // mise's and asdf's own folders win, then XDG_DATA_HOME for mise.
        let dirs = extra_dirs(env(&[
            ("HOME", "/h"),
            ("XDG_DATA_HOME", "/x"),
            ("ASDF_DATA_DIR", "/a"),
        ]));
        assert!(dirs.contains(&PathBuf::from("/x/mise/shims")), "{dirs:?}");
        assert!(dirs.contains(&PathBuf::from("/a/shims")), "{dirs:?}");
        let dirs = extra_dirs(env(&[
            ("HOME", "/h"),
            ("XDG_DATA_HOME", "/x"),
            ("MISE_DATA_DIR", "/m"),
        ]));
        assert!(dirs.contains(&PathBuf::from("/m/shims")), "{dirs:?}");
        assert!(!dirs.contains(&PathBuf::from("/x/mise/shims")), "{dirs:?}");

        // The app's own PATH comes first.
        let resolver = ExecResolver::new("/nonexistent/settings.json").with_path("/first");
        let path = resolver.path();
        let found: Vec<PathBuf> = std::env::split_paths(&path).collect();
        assert_eq!(found[0], PathBuf::from("/first"));
    }

    #[test]
    #[cfg_attr(windows, ignore = "Unix exec bits and login PATH")]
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
            resolver.resolve("github", "gh"),
            Some(fs::canonicalize(first.join("gh")).unwrap())
        );
        let child_path = resolver.path();
        let found: Vec<PathBuf> = std::env::split_paths(&child_path).collect();
        assert_eq!(&found[0], &first);
        assert!(found.iter().any(|p| p == Path::new("/opt/homebrew/bin")));
        assert!(found.iter().any(|p| p == Path::new("/usr/local/bin")));
    }
}
