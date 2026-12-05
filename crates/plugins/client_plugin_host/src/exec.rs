//! Runs one local program for a plugin (`exec.run`, spec 7.4), after the
//! host has checked the call against the grant. The app's backend calls
//! [`run_process`] from
//! [`HostBackend::exec_run`](crate::backend::HostBackend::exec_run).
//!
//! No shell and no stdin. The environment is cleared; only `HOME`, `PATH`,
//! `LANG`, `USER` and the `XDG_*` variables are copied from the app's. The
//! working directory is a new empty temporary directory, removed
//! afterwards. The program runs in its own process group, which is killed
//! when the run takes too long, writes too much, or is abandoned.

use std::ffi::OsStr;
#[cfg(unix)]
use std::ffi::OsString;
use std::time::Duration;

use crate::backend::{ApiError, ExecOutput, ExecRequest};

/// Longest one program may run.
pub const EXEC_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest the host waits for the answer to a write confirmation: a little
/// over the two minutes the app's prompt stays open, after which the app
/// answers no by itself. Only a backend that never answers reaches it.
pub const EXEC_CONFIRM_LIMIT: Duration = Duration::from_secs(125);
/// Most bytes of stdout kept; more ends the run with `limit`.
pub const MAX_STDOUT_BYTES: usize = 1 << 20;
/// Most bytes of stderr kept; more ends the run with `limit`.
pub const MAX_STDERR_BYTES: usize = 64 * 1024;

/// The limits of one run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExecLimits {
    pub timeout: Duration,
    pub max_stdout: usize,
    pub max_stderr: usize,
}

impl Default for ExecLimits {
    /// 10 s, 1 MB of stdout, 64 KB of stderr.
    fn default() -> Self {
        Self {
            timeout: EXEC_TIMEOUT,
            max_stdout: MAX_STDOUT_BYTES,
            max_stderr: MAX_STDERR_BYTES,
        }
    }
}

/// Whether the program may see the app's variable `name`.
#[cfg(unix)]
fn env_allowed(name: &str) -> bool {
    matches!(name, "HOME" | "PATH" | "LANG" | "USER") || name.starts_with("XDG_")
}

/// Runs `request.path` with `request.args` and waits for it. Over
/// `limits` the program and its process group are killed and the result is
/// [`ApiError::Limit`]; a program that cannot be started is
/// [`ApiError::Failed`]. Needs a Tokio runtime with IO and time enabled.
/// Unix only for now; elsewhere [`ApiError::Unsupported`].
pub async fn run_process(request: ExecRequest, limits: ExecLimits) -> Result<ExecOutput, ApiError> {
    run_process_with_path(request, limits, None).await
}

/// As [`run_process`], but with the `PATH` the resolver used. A GUI app may
/// add the login shell's tool directories to the one its parent gave it; the
/// child must see the same value, or it cannot find the program's helpers.
pub async fn run_process_with_path(
    request: ExecRequest,
    limits: ExecLimits,
    path: Option<&OsStr>,
) -> Result<ExecOutput, ApiError> {
    #[cfg(unix)]
    {
        let env = std::env::vars_os().filter(|(name, _)| name.to_str().is_some_and(env_allowed));
        let mut env: Vec<_> = env.collect();
        if let Some(path) = path {
            // Replace (or add) the one variable the resolver also used.
            if let Some(entry) = env.iter_mut().find(|(name, _)| name == "PATH") {
                entry.1 = path.to_os_string();
            } else {
                env.push((OsString::from("PATH"), path.to_os_string()));
            }
        }
        unix::run(request, limits, env).await
    }
    #[cfg(not(unix))]
    {
        let _ = (request, limits, path);
        Err(ApiError::Unsupported)
    }
}

#[cfg(unix)]
mod unix {
    use std::ffi::OsString;
    use std::process::Stdio;

    use tokio::io::{AsyncRead, AsyncReadExt};
    use tokio::process::Command;

    use super::*;

    /// Kills the program's process group unless the run ended on its own.
    struct KillGroup(Option<libc::pid_t>);

    impl KillGroup {
        fn kill(&mut self) {
            if let Some(pid) = self.0.take() {
                // SAFETY: `killpg` takes plain integers. `pid` is the id of
                // the child spawned below as the leader of its own group,
                // and it has not been waited for yet, so the id still names
                // that group and no other.
                unsafe {
                    libc::killpg(pid, libc::SIGKILL);
                }
            }
        }
    }

    impl Drop for KillGroup {
        fn drop(&mut self) {
            self.kill();
        }
    }

    /// Why a run was cut short.
    enum Over {
        Stdout,
        Stderr,
        Io,
    }

    /// Reads `pipe` to its end; more than `cap` bytes is `over`.
    async fn read_capped(
        mut pipe: impl AsyncRead + Unpin,
        cap: usize,
        over: Over,
    ) -> Result<Vec<u8>, Over> {
        let mut out = Vec::new();
        let mut chunk = [0u8; 8 * 1024];
        loop {
            match pipe.read(&mut chunk).await {
                Ok(0) => return Ok(out),
                Ok(n) => {
                    if out.len() + n > cap {
                        return Err(over);
                    }
                    out.extend_from_slice(&chunk[..n]);
                }
                Err(_) => return Err(Over::Io),
            }
        }
    }

    pub(super) async fn run(
        request: ExecRequest,
        limits: ExecLimits,
        env: Vec<(OsString, OsString)>,
    ) -> Result<ExecOutput, ApiError> {
        let failed = |what: &str| ApiError::Failed(what.to_owned());
        // Removed when this function returns, however it returns.
        let cwd = tempfile::Builder::new()
            .prefix("parla-exec-")
            .tempdir()
            .map_err(|_| failed("no working directory for the program"))?;
        let mut command = Command::new(&request.path);
        command
            .args(&request.args)
            .env_clear()
            .envs(env)
            .current_dir(cwd.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Its own group, so the programs it starts die with it.
            .process_group(0)
            .kill_on_drop(true);
        // The error text never names the path.
        let mut child = command
            .spawn()
            .map_err(|_| failed("the program could not be started"))?;
        let mut group = KillGroup(child.id().map(|pid| pid as libc::pid_t));
        let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
            return Err(failed("the program's output could not be read"));
        };

        let finished = tokio::time::timeout(limits.timeout, async {
            let (stdout, stderr) = futures::future::try_join(
                read_capped(stdout, limits.max_stdout, Over::Stdout),
                read_capped(stderr, limits.max_stderr, Over::Stderr),
            )
            .await?;
            let status = child.wait().await.map_err(|_| Over::Io)?;
            Ok::<_, Over>((status, stdout, stderr))
        })
        .await;

        let cut_short = match finished {
            Ok(Ok((status, stdout, stderr))) => {
                // Waited for: the id no longer names the group.
                group.0 = None;
                use std::os::unix::process::ExitStatusExt;
                let exit_code = status
                    .code()
                    .or_else(|| status.signal().map(|s| 128 + s))
                    .unwrap_or(-1);
                return Ok(ExecOutput {
                    exit_code,
                    stdout,
                    stderr,
                });
            }
            Ok(Err(Over::Stdout)) => ApiError::Limit("exec stdout".to_owned()),
            Ok(Err(Over::Stderr)) => ApiError::Limit("exec stderr".to_owned()),
            Ok(Err(Over::Io)) => failed("the program's output could not be read"),
            Err(_) => ApiError::Limit("exec time".to_owned()),
        };
        group.kill();
        // Reap it; it was just killed, so this does not wait for long.
        let _ = child.wait().await;
        Err(cut_short)
    }

    #[cfg(test)]
    mod tests {
        use std::path::{Path, PathBuf};
        use std::time::Instant;

        use super::*;

        fn rt() -> tokio::runtime::Runtime {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
        }

        fn request(path: &str, args: &[&str]) -> ExecRequest {
            ExecRequest {
                program: Path::new(path)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                path: PathBuf::from(path),
                args: args.iter().map(|a| (*a).to_owned()).collect(),
            }
        }

        /// `/bin/sh -c <script>`: only these tests use a shell, to make
        /// output and delays.
        fn sh(script: &str) -> ExecRequest {
            request("/bin/sh", &["-c", script])
        }

        fn path_env() -> Vec<(OsString, OsString)> {
            vec![("PATH".into(), "/usr/bin:/bin".into())]
        }

        fn run_sh(script: &str, limits: ExecLimits) -> Result<ExecOutput, ApiError> {
            rt().block_on(run(sh(script), limits, path_env()))
        }

        fn text(bytes: &[u8]) -> String {
            String::from_utf8_lossy(bytes).into_owned()
        }

        #[test]
        fn output_and_exit_code_come_back() {
            let out = rt()
                .block_on(run_process(
                    request("/bin/echo", &["hello", "a b", "$HOME", "*"]),
                    ExecLimits::default(),
                ))
                .unwrap();
            // No shell: nothing is expanded or split.
            assert_eq!(text(&out.stdout), "hello a b $HOME *\n");
            assert_eq!(out.stderr, b"");
            assert_eq!(out.exit_code, 0);

            let out = run_sh("echo out; echo err >&2; exit 3", ExecLimits::default()).unwrap();
            assert_eq!(text(&out.stdout), "out\n");
            assert_eq!(text(&out.stderr), "err\n");
            assert_eq!(out.exit_code, 3);
        }

        #[test]
        fn a_program_killed_by_a_signal_reports_it() {
            let out = run_sh("kill -TERM $$", ExecLimits::default()).unwrap();
            assert_eq!(out.exit_code, 128 + libc::SIGTERM);
        }

        #[test]
        fn stdin_is_closed() {
            // `cat` sees the end of its input at once.
            let out = rt()
                .block_on(run_process(request("/bin/cat", &[]), ExecLimits::default()))
                .unwrap();
            assert_eq!(out.exit_code, 0);
            assert_eq!(out.stdout, b"");
        }

        #[test]
        fn only_the_allowed_variables_are_copied() {
            for name in ["HOME", "PATH", "LANG", "USER", "XDG_CONFIG_HOME"] {
                assert!(env_allowed(name), "{name}");
            }
            for name in [
                "SSH_AUTH_SOCK",
                "TOKEN",
                "LC_ALL",
                "HOMEBREW_PREFIX",
                "XDG",
                "path",
                "DYLD_INSERT_LIBRARIES",
                "LD_PRELOAD",
            ] {
                assert!(!env_allowed(name), "{name}");
            }
        }

        #[test]
        fn the_environment_is_scrubbed() {
            // What the program sees is exactly what `run` was given.
            let env = vec![
                ("PATH".into(), "/usr/bin:/bin".into()),
                ("HOME".into(), "/nonexistent-home".into()),
                ("XDG_CONFIG_HOME".into(), "/nonexistent-config".into()),
            ];
            let out = rt()
                .block_on(run(sh("env | sort"), ExecLimits::default(), env))
                .unwrap();
            let names: Vec<String> = text(&out.stdout)
                .lines()
                .filter_map(|l| l.split_once('=').map(|(name, _)| name.to_owned()))
                // The shell sets these itself.
                .filter(|name| !matches!(name.as_str(), "PWD" | "SHLVL" | "_" | "OLDPWD"))
                .collect();
            assert_eq!(names, ["HOME", "PATH", "XDG_CONFIG_HOME"]);

            // And the public entry point copies only the allowed names from
            // this process (the test runner has many more).
            let out = rt()
                .block_on(run_process(sh("env"), ExecLimits::default()))
                .unwrap();
            for line in text(&out.stdout).lines() {
                let Some((name, _)) = line.split_once('=') else {
                    continue;
                };
                assert!(
                    env_allowed(name) || matches!(name, "PWD" | "SHLVL" | "_" | "OLDPWD"),
                    "the program saw {name}"
                );
            }
            assert!(
                !text(&out.stdout).contains("CARGO"),
                "cargo's variables leaked"
            );
        }

        #[test]
        fn the_working_directory_is_empty_and_removed() {
            let out = run_sh("pwd -P; ls -A | wc -l", ExecLimits::default()).unwrap();
            let stdout = text(&out.stdout);
            let mut lines = stdout.lines();
            let cwd = PathBuf::from(lines.next().unwrap());
            assert_eq!(lines.next().unwrap().trim(), "0", "the directory is empty");
            assert!(cwd.is_absolute(), "{}", cwd.display());
            assert!(
                cwd.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("parla-exec-"),
                "{}",
                cwd.display()
            );
            assert!(!cwd.exists(), "{} is still there", cwd.display());
        }

        #[test]
        fn the_working_directory_is_removed_with_files_in_it() {
            let out = run_sh("pwd -P; echo x > left-behind", ExecLimits::default()).unwrap();
            let cwd = PathBuf::from(text(&out.stdout).trim());
            assert!(!cwd.exists(), "{} is still there", cwd.display());
        }

        #[test]
        fn a_timeout_kills_the_program_and_its_children() {
            let dir = tempfile::tempdir().unwrap();
            let marker = dir.path().join("survived");
            // A child of the shell would write the marker after the timeout
            // if the group were not killed.
            let script = format!("(sleep 1; echo x > '{}') & sleep 30", marker.display());
            let limits = ExecLimits {
                timeout: Duration::from_millis(200),
                ..ExecLimits::default()
            };
            let started = Instant::now();
            let err = run_sh(&script, limits).unwrap_err();
            assert_eq!(err, ApiError::Limit("exec time".to_owned()));
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "the run was not cut short: {:?}",
                started.elapsed()
            );
            std::thread::sleep(Duration::from_millis(1500));
            assert!(!marker.exists(), "a child outlived the timeout");
        }

        #[test]
        fn stdout_is_capped() {
            let limits = ExecLimits {
                max_stdout: 1024,
                ..ExecLimits::default()
            };
            let started = Instant::now();
            // Would write for ever.
            let err = run_sh("while :; do echo aaaaaaaaaaaaaaaa; done", limits).unwrap_err();
            assert_eq!(err, ApiError::Limit("exec stdout".to_owned()));
            assert!(started.elapsed() < Duration::from_secs(5));
            // At the cap is fine.
            let out = run_sh("printf '%01024d' 0", limits).unwrap();
            assert_eq!(out.stdout.len(), 1024);
            let err = run_sh("printf '%01025d' 0", limits).unwrap_err();
            assert_eq!(err, ApiError::Limit("exec stdout".to_owned()));
        }

        #[test]
        fn stderr_is_capped() {
            let limits = ExecLimits {
                max_stderr: 64,
                ..ExecLimits::default()
            };
            let err = run_sh("while :; do echo aaaaaaaaaaaaaaaa >&2; done", limits).unwrap_err();
            assert_eq!(err, ApiError::Limit("exec stderr".to_owned()));
            let out = run_sh("printf '%064d' 0 >&2", limits).unwrap();
            assert_eq!(out.stderr.len(), 64);
        }

        #[test]
        fn the_default_limits_are_the_documented_ones() {
            let limits = ExecLimits::default();
            assert_eq!(limits.timeout, Duration::from_secs(10));
            assert_eq!(limits.max_stdout, 1024 * 1024);
            assert_eq!(limits.max_stderr, 64 * 1024);
        }

        #[test]
        fn a_missing_program_fails_without_naming_the_path() {
            let err = rt()
                .block_on(run_process(
                    request("/nonexistent-dir/nonexistent-program", &[]),
                    ExecLimits::default(),
                ))
                .unwrap_err();
            let ApiError::Failed(why) = &err else {
                panic!("{err:?}");
            };
            assert!(!why.contains("nonexistent"), "{why}");
        }

        #[test]
        fn dropping_the_run_kills_the_program() {
            let dir = tempfile::tempdir().unwrap();
            let marker = dir.path().join("survived");
            let script = format!("sleep 1; echo x > '{}'", marker.display());
            rt().block_on(async {
                let run = run(sh(&script), ExecLimits::default(), path_env());
                // The caller gives up (the guest call hit its deadline).
                let _ = tokio::time::timeout(Duration::from_millis(200), run).await;
            });
            std::thread::sleep(Duration::from_millis(1500));
            assert!(!marker.exists(), "the program outlived its caller");
        }
    }
}
