//! Where an extraction runs.
//!
//! The parsers read untrusted files, and a parser bug can exhaust memory,
//! overflow the stack or spin, none of which can be caught inside the process.
//! So the server binary runs every extraction in a short-lived child process
//! of itself (the hidden `extract-child` subcommand): a header line with the
//! file's name and type and then the file go in on stdin (nothing about the
//! file is on the command line, where other users could read it), the result
//! comes back as one bounded JSON document on stdout, the child limits its own
//! address space, CPU time, file size and descriptors, leaves the session of
//! the server and (on Linux, where the kernel allows) gives up every file and
//! network right before it looks at a byte, and the parent kills it when the
//! wall-clock budget is spent or, where the system does not limit the address
//! space, when its resident memory passes a cap. A non-zero exit, a crash
//! signal, a timeout or output that does not parse all end as "not indexable";
//! a stop signal (the service manager stopping the unit) or a process that is
//! shutting down does not: the file is tried again later.
//!
//! The child is a crash boundary first. It runs as the server's own user, so
//! where the sandbox is not available (see `extract::sandbox`) it could still
//! open files that user can open.
//!
//! Library users and the test harness have no binary to re-run: they keep the
//! [`InProcess`] extractor (a worker thread, one at a time, abandoned when it
//! overruns). A production binary that cannot run itself again uses
//! [`InProcessText`], which never parses a PDF or a zipped file. All sit
//! behind the [`Extractor`] trait.

use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::process::{ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Semaphore;

use crate::{Extracted, MAX_INPUT_BYTES, Skip, extract};

/// Wall-clock budget of one extraction.
pub const BUDGET: Duration = Duration::from_secs(20);
/// The name of the hidden subcommand the child runs.
pub const CHILD_CMD: &str = "extract-child";
/// Bytes the parent reads back from the child; more is a failure.
pub const MAX_CHILD_OUTPUT: u64 = 1024 * 1024;
/// Address space the child may use (Linux; elsewhere the kill is the limit).
pub const CHILD_ADDRESS_SPACE: u64 = 2 * 1024 * 1024 * 1024;
/// CPU seconds the child may use before the system stops it.
pub const CHILD_CPU_SECONDS: u64 = 25;
/// Open descriptors the child may hold: standard input, output and error,
/// and a few spare.
pub const CHILD_FILES: u64 = 8;
/// Resident memory above which the parent kills a child, where the system
/// does not enforce [`CHILD_ADDRESS_SPACE`] (macOS).
pub const CHILD_RSS_CAP: u64 = 1024 * 1024 * 1024;
/// How often the parent looks at the resident memory of a running child.
const RSS_CHECK_EVERY: Duration = Duration::from_millis(250);
/// The largest header line the child accepts on stdin.
const MAX_HEADER: u64 = 8 * 1024;

static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

/// Tells the extractors that the process is shutting down: a child that ends
/// badly now is not the file's fault.
pub fn set_shutting_down(on: bool) {
    SHUTTING_DOWN.store(on, Ordering::SeqCst);
}

/// The wanted limit, lowered to what the hard limit allows.
#[doc(hidden)]
pub fn clamp_limit(wanted: u64, hard: Option<u64>) -> u64 {
    hard.map_or(wanted, |h| wanted.min(h))
}

/// Runs one extraction. The result is the file's text or the reason it is not
/// indexable; [`Skip::Retry`] means the extractor could not be used now (the
/// job is tried again later).
pub trait Extractor: Send + Sync + 'static {
    fn extract(
        &self,
        bytes: Vec<u8>,
        mime: String,
        name: String,
    ) -> BoxFuture<'static, Result<Extracted, Skip>>;
}

// ------------------------------------------------------------- in process

/// Test hook: runs on the extraction thread, for the file of that name, with
/// its own budget.
#[doc(hidden)]
#[derive(Clone)]
pub struct TestHook {
    pub name: String,
    pub budget: Duration,
    pub run: Arc<dyn Fn() + Send + Sync>,
}

static HOOK: Mutex<Option<TestHook>> = Mutex::new(None);

#[doc(hidden)]
pub fn set_test_hook(h: Option<TestHook>) {
    *HOOK.lock().unwrap_or_else(PoisonError::into_inner) = h;
}

fn hook_for(name: &str) -> Option<TestHook> {
    HOOK.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .filter(|h| h.name == name)
}

/// At most one in-process extraction runs in the process.
static PERMIT: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(1)));

/// Extraction on the blocking pool under a wall-clock budget. A runaway
/// parser cannot be killed, so it keeps the permit until it ends by itself:
/// the job that started it gives up after the budget (not indexable) and the
/// next one finds the permit taken and is retried later. A panic is caught
/// and counts as "not indexable".
#[derive(Default)]
pub struct InProcess;

impl Extractor for InProcess {
    fn extract(
        &self,
        bytes: Vec<u8>,
        mime: String,
        name: String,
    ) -> BoxFuture<'static, Result<Extracted, Skip>> {
        Box::pin(async move {
            let hook = hook_for(&name);
            let budget = hook.as_ref().map_or(BUDGET, |h| h.budget);
            let Ok(permit) = PERMIT.clone().try_acquire_owned() else {
                return Err(Skip::Retry);
            };
            let stop = Arc::new(AtomicBool::new(false));
            let stop2 = stop.clone();
            let deadline = Instant::now() + budget;
            let work = tokio::task::spawn_blocking(move || {
                let _permit = permit; // released when the thread ends, however it ends
                std::panic::catch_unwind(AssertUnwindSafe(|| {
                    if let Some(h) = &hook {
                        (h.run)();
                    }
                    extract(&bytes, &mime, &name, &|| {
                        stop2.load(Ordering::Relaxed) || Instant::now() > deadline
                    })
                }))
            });
            match tokio::time::timeout(budget, work).await {
                Err(_) => {
                    stop.store(true, Ordering::Relaxed);
                    Err(Skip::Stopped)
                }
                Ok(Ok(Ok(r))) => r,
                // A panic or a thread that did not finish normally.
                Ok(_) => Err(Skip::Crashed),
            }
        })
    }
}

/// The extractor of a production binary that cannot run itself again: plain
/// text only. A PDF or a zipped office file is never parsed in the server's
/// own process.
#[derive(Default)]
pub struct InProcessText;

impl Extractor for InProcessText {
    fn extract(
        &self,
        bytes: Vec<u8>,
        mime: String,
        name: String,
    ) -> BoxFuture<'static, Result<Extracted, Skip>> {
        let head = &bytes[..bytes.len().min(1024)];
        if head.windows(5).any(|w| w == b"%PDF-") || bytes.starts_with(b"PK\x03\x04") {
            return Box::pin(async { Err(Skip::Unsupported) });
        }
        InProcess.extract(bytes, mime, name)
    }
}

// ---------------------------------------------------------- child process

/// How a child ended, for tests and logs.
#[doc(hidden)]
#[derive(Debug)]
pub enum ChildEnd {
    /// Exit 0 and a result document.
    Done(Result<Extracted, Skip>),
    /// Exit 0 but the output was not a result document.
    BadOutput,
    /// More output than [`MAX_CHILD_OUTPUT`] (the child was killed).
    TooMuchOutput,
    /// A non-zero exit code.
    Exit(i32),
    /// Ended by a signal (out of memory abort, stack overflow, CPU limit).
    Signal(i32),
    /// The budget was spent and the child was killed. `pid` is the process
    /// that was killed.
    Timeout { pid: Option<u32> },
    /// The child held more resident memory than allowed (where the system
    /// does not enforce an address-space limit) and was killed.
    OverMemory,
    /// The child could not be started.
    Spawn(String),
}

/// Extraction in a child process of the server binary.
pub struct ChildProcess {
    exe: PathBuf,
    budget: Duration,
    env: Vec<(String, String)>,
    /// Resident memory the parent allows; watched where the system does not
    /// limit the address space (or when a test set it).
    rss_cap: Option<u64>,
}

impl ChildProcess {
    /// Runs `exe` (the server binary, as `std::env::current_exe` reports it).
    pub fn new(exe: PathBuf) -> Self {
        Self {
            exe,
            budget: BUDGET,
            env: Vec::new(),
            rss_cap: (!cfg!(target_os = "linux")).then_some(CHILD_RSS_CAP),
        }
    }

    /// The server binary this process is running, when it can be found. On
    /// Linux that is the process's own image (`/proc/self/exe`), which still
    /// works after the file was replaced by an upgrade.
    pub fn current() -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            let own = PathBuf::from("/proc/self/exe");
            if own.exists() {
                return Some(Self::new(own));
            }
        }
        let exe = std::env::current_exe().ok()?;
        exe.is_file().then(|| Self::new(exe))
    }

    #[doc(hidden)]
    #[must_use]
    pub fn with_budget(mut self, budget: Duration) -> Self {
        self.budget = budget;
        self
    }

    /// Resident memory above which the parent kills a child (where the
    /// system does not enforce an address-space limit).
    #[doc(hidden)]
    #[must_use]
    pub fn with_rss_cap(mut self, bytes: u64) -> Self {
        self.rss_cap = Some(bytes);
        self
    }

    /// Variables given to the child (it starts with an empty environment).
    #[doc(hidden)]
    #[must_use]
    pub fn with_env(mut self, k: &str, v: &str) -> Self {
        self.env.push((k.to_owned(), v.to_owned()));
        self
    }

    /// Runs the child and reports how it ended.
    #[doc(hidden)]
    pub async fn run(&self, bytes: &[u8], mime: &str, name: &str) -> ChildEnd {
        let mut cmd = tokio::process::Command::new(&self.exe);
        cmd.arg(CHILD_CMD)
            .env_clear()
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .current_dir(if cfg!(unix) { "/" } else { "." })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return ChildEnd::Spawn(e.to_string()),
        };
        let pid = child.id();
        // However this ends (done, timed out, dropped), whatever the child
        // started in its session goes with it.
        let group = GroupKill::new(pid);
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return ChildEnd::Spawn("no pipes".into());
        };
        let header = format!(
            "{}\n",
            json!({ "mime": clip(mime, 255), "name": clip(name, 255) })
        );
        let work = async {
            let feed = async move {
                // The child may stop reading (it refused the input): not an error.
                let _ = stdin.write_all(header.as_bytes()).await;
                let _ = stdin.write_all(bytes).await;
                let _ = stdin.shutdown().await;
            };
            let read = async move {
                let mut out = Vec::new();
                let _ = stdout
                    .take(MAX_CHILD_OUTPUT + 1)
                    .read_to_end(&mut out)
                    .await;
                out
            };
            let (_, out) = tokio::join!(feed, read);
            if out.len() as u64 > MAX_CHILD_OUTPUT {
                return (None, out);
            }
            // The leader has written its result: whatever it left in its
            // group goes before the leader is reaped.
            group.kill_after_leader_exits().await;
            let status = child.wait().await.ok();
            group.mark_reaped();
            (status, out)
        };
        // Where the system does not limit the address space the parent looks
        // at the child's resident memory, for as long as the child lives.
        let cap = self.rss_cap;
        let watch = async {
            let (Some(pid), Some(cap)) = (pid, cap) else {
                return std::future::pending::<()>().await;
            };
            loop {
                tokio::time::sleep(RSS_CHECK_EVERY).await;
                if group_resident_bytes(pid).is_some_and(|r| r > cap) {
                    return;
                }
            }
        };
        let race = async {
            tokio::select! {
                r = work => Some(r),
                () = watch => None,
            }
        };
        let (status, out) = match tokio::time::timeout(self.budget, race).await {
            Ok(Some(r)) => r,
            Ok(None) => {
                group.kill();
                let _ = child.kill().await;
                group.mark_reaped();
                return ChildEnd::OverMemory;
            }
            Err(_) => {
                group.kill();
                let _ = child.kill().await;
                group.mark_reaped();
                return ChildEnd::Timeout { pid };
            }
        };
        if out.len() as u64 > MAX_CHILD_OUTPUT {
            group.kill();
            let _ = child.kill().await;
            group.mark_reaped();
            return ChildEnd::TooMuchOutput;
        }
        let Some(status) = status else {
            return ChildEnd::Spawn("wait failed".into());
        };
        if !status.success() {
            #[cfg(unix)]
            {
                use std::os::unix::process::ExitStatusExt;
                if let Some(sig) = status.signal() {
                    return ChildEnd::Signal(sig);
                }
            }
            return ChildEnd::Exit(status.code().unwrap_or(-1));
        }
        match parse_output(&out) {
            Some(r) => {
                note_sandbox(&out);
                ChildEnd::Done(r)
            }
            None => ChildEnd::BadOutput,
        }
    }
}

/// Memory a process holds, where the system can tell: on macOS the physical
/// footprint, which counts compressed and swapped pages too (the resident
/// size does not, so a child could hold gigabytes the watcher never saw).
#[cfg(target_os = "macos")]
fn resident_bytes(pid: u32) -> Option<u64> {
    let pid = i32::try_from(pid).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
    // SAFETY: `info` is a writable buffer of the size the flavour asks for;
    // the call fills it and returns zero, or fails and leaves it unused.
    let rc = unsafe {
        libc::proc_pid_rusage(
            pid,
            libc::RUSAGE_INFO_V2,
            info.as_mut_ptr().cast::<libc::rusage_info_t>(),
        )
    };
    if rc == 0 {
        // SAFETY: the call succeeded, so it wrote the whole structure.
        return Some(unsafe { info.assume_init() }.ri_phys_footprint);
    }
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::zeroed();
    let size = i32::try_from(std::mem::size_of::<libc::proc_taskinfo>()).ok()?;
    // SAFETY: `info` is a writable buffer of `size` bytes; the call fills it
    // or returns less than `size`.
    let got = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    // SAFETY: the call wrote the whole structure when it returned `size`.
    (got == size).then(|| unsafe { info.assume_init() }.pti_resident_size)
}

/// The memory of every process in the child's group (the child leads its own
/// session, so its pid names the group): forked workers count together.
#[cfg(target_os = "macos")]
fn group_resident_bytes(leader: u32) -> Option<u64> {
    let pgrp = i32::try_from(leader).ok()?;
    let mut pids = [0 as libc::pid_t; 1024];
    let size = i32::try_from(std::mem::size_of_val(&pids)).ok()?;
    // SAFETY: `pids` is a writable buffer of `size` bytes; the call fills
    // it from the front, and fails with a value below zero.
    let got = unsafe { libc::proc_listpgrppids(pgrp, pids.as_mut_ptr().cast(), size) };
    if got < 0 {
        return resident_bytes(leader);
    }
    // What the call returns is a count of pids on some systems and a count of
    // bytes on others: the unused tail stays zero, so read until it.
    let n = pids.iter().take_while(|p| **p > 0).count();
    let mut total = 0u64;
    let mut any = false;
    for p in pids.iter().take(n).filter(|p| **p > 0) {
        if let Some(r) = u32::try_from(*p).ok().and_then(resident_bytes) {
            total = total.saturating_add(r);
            any = true;
        }
    }
    // A listing that fails or comes back empty falls back to the leader.
    if any {
        Some(total)
    } else {
        resident_bytes(leader)
    }
}

#[cfg(not(target_os = "macos"))]
fn group_resident_bytes(_leader: u32) -> Option<u64> {
    None
}

/// The memory the watcher measures for `pid`, where the system can tell.
#[doc(hidden)]
pub fn watched_memory(pid: u32) -> Option<u64> {
    resident_bytes(pid)
}

#[cfg(not(target_os = "macos"))]
fn resident_bytes(_pid: u32) -> Option<u64> {
    None
}

/// Says once, on the server's standard error, that the child ran without the
/// sandbox (the child reports how far it got in its result document).
fn note_sandbox(out: &[u8]) {
    static WARNED: AtomicBool = AtomicBool::new(false);
    let Ok(v) = serde_json::from_slice::<Value>(out) else {
        return;
    };
    if cfg!(target_os = "linux")
        && v["sandbox"].as_str() == Some(crate::sandbox::UNAVAILABLE)
        && !WARNED.swap(true, Ordering::Relaxed)
    {
        eprintln!(
            "parla-server: warning: this kernel offers no Landlock sandbox; files are read for text by a child process that can still open any file the server's user can"
        );
    }
}

/// SIGHUP, SIGINT and SIGTERM: a request to stop, not a fault of the file.
const STOP_SIGNALS: [i32; 3] = [1, 2, 15];

fn clip(s: &str, max: usize) -> &str {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

impl Extractor for ChildProcess {
    fn extract(
        &self,
        bytes: Vec<u8>,
        mime: String,
        name: String,
    ) -> BoxFuture<'static, Result<Extracted, Skip>> {
        let this = Self {
            exe: self.exe.clone(),
            budget: self.budget,
            env: self.env.clone(),
            rss_cap: self.rss_cap,
        };
        Box::pin(async move {
            match this.run(&bytes, &mime, &name).await {
                ChildEnd::Done(r) => r,
                ChildEnd::Timeout { .. } => Err(Skip::Stopped),
                // The child could not be started at all: not the file's fault.
                ChildEnd::Spawn(_) => Err(Skip::Retry),
                // A stop signal is the service manager (or a terminal) ending
                // the unit, not the file.
                ChildEnd::Signal(s) if STOP_SIGNALS.contains(&s) => Err(Skip::Retry),
                // Whatever the child ended with while the process is shutting
                // down is not held against the file.
                _ if SHUTTING_DOWN.load(Ordering::SeqCst) => Err(Skip::Retry),
                ChildEnd::OverMemory
                | ChildEnd::BadOutput
                | ChildEnd::TooMuchOutput
                | ChildEnd::Exit(_)
                | ChildEnd::Signal(_) => Err(Skip::Crashed),
            }
        })
    }
}

fn skip_name(s: Skip) -> &'static str {
    match s {
        Skip::Unsupported => "unsupported",
        Skip::TooLarge => "too_large",
        Skip::Encrypted => "encrypted",
        Skip::Malformed => "malformed",
        Skip::Bomb => "bomb",
        Skip::Stopped => "stopped",
        Skip::Crashed | Skip::Retry => "crashed",
    }
}

fn skip_of(n: &str) -> Skip {
    match n {
        "unsupported" => Skip::Unsupported,
        "too_large" => Skip::TooLarge,
        "encrypted" => Skip::Encrypted,
        "malformed" => Skip::Malformed,
        "bomb" => Skip::Bomb,
        "stopped" => Skip::Stopped,
        _ => Skip::Crashed,
    }
}

fn parse_output(out: &[u8]) -> Option<Result<Extracted, Skip>> {
    let v: Value = serde_json::from_slice(out).ok()?;
    if let Some(s) = v["skip"].as_str() {
        return Some(Err(skip_of(s)));
    }
    let text = v["text"].as_str()?.to_owned();
    let pages = match &v["pages"] {
        Value::Null => None,
        p => Some(u32::try_from(p.as_u64()?).ok()?),
    };
    Some(Ok(Extracted { text, pages }))
}

// ------------------------------------------------------------ the child

/// How far the child's sandbox is in force.
static SANDBOX: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// Sets the child's resource limits, each lowered to the hard limit the
/// process already has (a limit that cannot be had in full is had in part).
/// A limit the system does not support is skipped: the parent's kill still
/// ends the child.
#[cfg(unix)]
fn limit_resources() {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    let set = |r: Resource, v: u64| {
        let v = clamp_limit(v, getrlimit(r).maximum);
        let _ = setrlimit(
            r,
            Rlimit {
                current: Some(v),
                maximum: Some(v),
            },
        );
    };
    set(Resource::Core, 0);
    set(Resource::Fsize, 0);
    set(Resource::Nofile, CHILD_FILES);
    set(Resource::Cpu, CHILD_CPU_SECONDS);
    set(Resource::As, CHILD_ADDRESS_SPACE);
    // Where the platform honours it (Linux does; macOS mostly does not) the
    // data segment is limited as well.
    set(Resource::Data, CHILD_ADDRESS_SPACE);
}

#[cfg(not(unix))]
fn limit_resources() {}

/// Kills the whole process group of the child when dropped. The child makes
/// itself a session leader (`new_session`), so its group holds the children
/// it forked; `kill_on_drop` alone reaches only the direct child. (A process
/// limit does not help here: `RLIMIT_NPROC` counts per user, not per child.)
struct GroupKill {
    #[cfg(unix)]
    pgid: Option<rustix::process::Pid>,
    /// The group has not been signalled yet.
    live: AtomicBool,
    /// The leader was reaped: its id may name another process's group now.
    reaped: AtomicBool,
}

impl GroupKill {
    #[cfg(unix)]
    fn new(pid: Option<u32>) -> Self {
        Self {
            pgid: pid
                .and_then(|p| i32::try_from(p).ok())
                .and_then(rustix::process::Pid::from_raw),
            live: AtomicBool::new(true),
            reaped: AtomicBool::new(false),
        }
    }

    #[cfg(not(unix))]
    fn new(_pid: Option<u32>) -> Self {
        Self {
            live: AtomicBool::new(true),
            reaped: AtomicBool::new(false),
        }
    }

    /// Records that the leader was reaped: the group is never signalled
    /// after this.
    fn mark_reaped(&self) {
        self.reaped.store(true, Ordering::SeqCst);
    }

    /// Kills the group, once, and only while its leader still holds the id
    /// (an unreaped leader, even a dead one, keeps the group id from being
    /// handed to anyone else).
    fn kill(&self) {
        if !self.live.swap(false, Ordering::SeqCst) {
            return;
        }
        if self.reaped.load(Ordering::SeqCst) {
            return;
        }
        #[cfg(unix)]
        if let Some(p) = self.pgid {
            // ESRCH when the group is already empty: nothing to do.
            let _ = rustix::process::kill_process_group(p, rustix::process::Signal::KILL);
        }
    }

    /// Waits until the leader has exited without reaping it, then kills what
    /// it left in its group; the caller reaps the leader afterwards. When the
    /// wait itself fails (anything but an interrupt, or the blocking task
    /// ended) the leader may be alive: the group is left alone, and the end of
    /// the run kills it if need be.
    async fn kill_after_leader_exits(&self) {
        #[cfg(unix)]
        if let Some(p) = self.pgid {
            let waited = tokio::task::spawn_blocking(move || {
                use rustix::process::{WaitId, WaitIdOptions, waitid};
                wait_retrying_interrupts(|| {
                    waitid(
                        WaitId::Pid(p),
                        WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
                    )
                    .map(|_| ())
                })
            })
            .await;
            if !matches!(waited, Ok(true)) {
                return;
            }
        }
        self.kill();
    }
}

/// Runs a wait until it is not interrupted: true when it succeeded, false on
/// any other error.
#[cfg(unix)]
fn wait_retrying_interrupts(mut wait: impl FnMut() -> rustix::io::Result<()>) -> bool {
    loop {
        match wait() {
            Ok(()) => return true,
            Err(rustix::io::Errno::INTR) => {}
            Err(_) => return false,
        }
    }
}

#[cfg(all(test, unix))]
mod wait_tests {
    use super::wait_retrying_interrupts;
    use rustix::io::Errno;

    #[test]
    fn an_interrupted_wait_is_retried_and_another_error_stops_it() {
        let mut calls = 0;
        assert!(wait_retrying_interrupts(|| {
            calls += 1;
            if calls < 3 { Err(Errno::INTR) } else { Ok(()) }
        }));
        assert_eq!(calls, 3);
        assert!(!wait_retrying_interrupts(|| Err(Errno::CHILD)));
    }
}

impl Drop for GroupKill {
    fn drop(&mut self) {
        // Only reached with the group still live when the run was dropped
        // before it finished; the leader is then not yet reaped.
        self.kill();
    }
}

/// Leaves the session (and so the process group) of the server: a signal
/// sent to the group, or the end of the terminal, does not reach the child.
#[cfg(unix)]
fn new_session() {
    let _ = rustix::process::setsid();
}

#[cfg(not(unix))]
fn new_session() {}

/// Faults a test can ask the child to run into, by the `PARLA_EXTRACT_FAULT`
/// variable. Only in builds with debug assertions: a release binary has no
/// such code, and the variable is only ever set by the parent's own code.
#[cfg(debug_assertions)]
fn fault() {
    use std::io::Write as _;
    let Ok(kind) = std::env::var("PARLA_EXTRACT_FAULT") else {
        return;
    };
    match kind.as_str() {
        // Address space past the limit, untouched: the allocator fails (and
        // aborts) where the limit holds, and nothing is used where it does not.
        #[cfg(not(target_os = "linux"))]
        "alloc" => std::process::exit(1),
        #[cfg(target_os = "linux")]
        "alloc" => {
            let mut held: Vec<Vec<u8>> = Vec::new();
            for _ in 0..(3 * CHILD_ADDRESS_SPACE / (64 * 1024 * 1024)) {
                held.push(vec![0u8; 64 * 1024 * 1024]);
            }
            std::process::exit(0);
        }
        "spin" => loop {
            std::hint::spin_loop();
        },
        "hang" => loop {
            std::thread::sleep(Duration::from_secs(3600));
        },
        "abort" => std::process::abort(),
        "sigsegv" => {
            // A real invalid access: the runtime swallows a SIGSEGV that is
            // merely sent, but not one the hardware raised.
            // SAFETY: deliberately invalid, to make the process crash.
            unsafe { std::ptr::null_mut::<u8>().write_volatile(1) };
            std::thread::sleep(Duration::from_secs(3600));
        }
        "sigterm" | "sigint" | "sighup" | "sigkill" | "sigxcpu" => {
            use rustix::process::{Signal, getpid, kill_process};
            let sig = match kind.as_str() {
                "sigterm" => Signal::TERM,
                "sigint" => Signal::INT,
                "sighup" => Signal::HUP,
                "sigkill" => Signal::KILL,
                _ => Signal::XCPU,
            };
            let _ = kill_process(getpid(), sig);
            std::thread::sleep(Duration::from_secs(3600));
        }
        "touch" => {
            // Resident memory the system does not limit.
            let mut held: Vec<Vec<u8>> = Vec::new();
            for _ in 0..8 {
                held.push(vec![1u8; 64 * 1024 * 1024]);
            }
            std::thread::sleep(Duration::from_secs(3600));
        }
        "inspect" => {
            use rustix::process::{Resource, getpid, getrlimit, getsid};
            let probe = std::env::var("PARLA_PROBE_FILE")
                .ok()
                .map(|p| std::fs::read(p).is_ok());
            let doc = json!({
                "args": std::env::args().collect::<Vec<_>>(),
                "cwd": std::env::current_dir().ok().map(|p| p.display().to_string()),
                "nofile": getrlimit(Resource::Nofile).current,
                "session_leader": getsid(None).ok() == Some(getpid()),
                "sandbox": SANDBOX.get().copied().unwrap_or("none"),
                "probe_readable": probe,
            });
            print!("{}", json!({ "text": doc.to_string(), "pages": null }));
            std::process::exit(0);
        }
        "exit3" => std::process::exit(3),
        // Starts a process that outlives it in its group, reports its pid as
        // the text, and ends at once.
        "orphan" => {
            // Forked, not spawned: the sandbox may deny executing a program.
            // SAFETY: the grandchild only closes descriptors and sleeps.
            let pid = unsafe { libc::fork() };
            if pid == 0 {
                unsafe {
                    libc::close(0);
                    libc::close(1);
                    libc::close(2);
                    libc::sleep(3600);
                    libc::_exit(0);
                }
            }
            print!(
                "{}",
                json!({ "text": pid.max(0).to_string(), "pages": null })
            );
            std::process::exit(0);
        }
        // Forks workers that each hold a share of memory: only the sum of
        // the group is over the cap. Reports nothing; the parent must stop it.
        #[cfg(target_os = "macos")]
        "forkhog" => {
            for _ in 0..4 {
                // SAFETY: the child only allocates, touches the memory and
                // sleeps; it uses nothing the fork left half-initialised.
                if unsafe { libc::fork() } == 0 {
                    let held = vec![1u8; 48 * 1024 * 1024];
                    std::thread::sleep(Duration::from_secs(3600));
                    drop(held);
                    std::process::exit(0);
                }
            }
            std::thread::sleep(Duration::from_secs(3600));
        }
        "flood" => {
            let chunk = vec![b'x'; 64 * 1024];
            let mut out = std::io::stdout();
            for _ in 0..64 {
                let _ = out.write_all(&chunk);
            }
            let _ = out.flush();
            std::thread::sleep(Duration::from_secs(3600));
        }
        "garbage" => {
            print!("not json");
            std::process::exit(0);
        }
        _ => {}
    }
}

#[cfg(not(debug_assertions))]
fn fault() {}

/// The child side: `extract-child`, a header line (`{"mime":..,"name":..}`)
/// and then the file on stdin.
pub fn child_main(_args: &[String]) -> ExitCode {
    limit_resources();
    new_session();
    let _ = SANDBOX.set(crate::sandbox::enter());
    let mut bytes = Vec::new();
    let (mime, name) = {
        use std::io::{BufRead as _, Read as _};
        let mut stdin = std::io::BufReader::new(std::io::stdin().lock());
        let mut line = Vec::new();
        if (&mut stdin)
            .take(MAX_HEADER)
            .read_until(b'\n', &mut line)
            .is_err()
        {
            return ExitCode::from(2);
        }
        let Ok(h) = serde_json::from_slice::<Value>(&line) else {
            return ExitCode::from(2);
        };
        let text = |k: &str| h[k].as_str().unwrap_or_default().to_owned();
        let (mime, name) = (text("mime"), text("name"));
        if (&mut stdin)
            .take(MAX_INPUT_BYTES + 1)
            .read_to_end(&mut bytes)
            .is_err()
        {
            return ExitCode::from(2);
        }
        (mime, name)
    };
    fault();
    let deadline = Instant::now() + BUDGET;
    let r = extract(&bytes, &mime, &name, &|| Instant::now() > deadline);
    let sandbox = SANDBOX
        .get()
        .copied()
        .unwrap_or(crate::sandbox::UNAVAILABLE);
    let doc = match r {
        Ok(x) => json!({ "text": x.text, "pages": x.pages, "sandbox": sandbox }),
        Err(s) => json!({ "skip": skip_name(s), "sandbox": sandbox }),
    };
    use std::io::Write as _;
    let mut out = std::io::stdout().lock();
    if out.write_all(doc.to_string().as_bytes()).is_err() || out.flush().is_err() {
        return ExitCode::from(2);
    }
    ExitCode::SUCCESS
}
