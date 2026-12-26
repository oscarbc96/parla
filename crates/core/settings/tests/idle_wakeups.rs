//! `wake.idle`: a settings watcher with nothing to report must not wake the
//! process. notify's FSEvents thread used to rerun its runloop every 0.5 s to
//! recheck a stop flag, two wakeups a second for an idle app (PAR-138); the
//! vendored copy in `third_party/notify` waits with no timeout.

#![cfg(target_os = "macos")]

use std::{ffi::c_void, thread::sleep, time::Duration};

use settings::*;
use tempfile::TempDir;

/// `struct rusage_info_v0` from `<sys/resource.h>`.
#[repr(C)]
#[derive(Default)]
struct RusageInfoV0 {
    uuid: [u8; 16],
    user_time: u64,
    system_time: u64,
    pkg_idle_wkups: u64,
    interrupt_wkups: u64,
    pageins: u64,
    wired_size: u64,
    resident_size: u64,
    phys_footprint: u64,
    proc_start_abstime: u64,
    proc_exit_abstime: u64,
}

unsafe extern "C" {
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut c_void) -> i32;
}

/// Process wakeups so far, counted like the perf driver's `wakeups_per_s`.
fn wakeups() -> u64 {
    let mut ri = RusageInfoV0::default();
    // SAFETY: the buffer is a valid, correctly sized `rusage_info_v0` for the call.
    let rc = unsafe {
        proc_pid_rusage(
            std::process::id() as i32,
            0,
            (&mut ri as *mut RusageInfoV0).cast(),
        )
    };
    assert_eq!(rc, 0, "proc_pid_rusage failed");
    ri.pkg_idle_wkups + ri.interrupt_wkups
}

#[test]
#[ignore = "perf: timing-sensitive, run by `mise run test:perf`"]
fn idle_settings_watcher_does_not_wake_the_process() {
    let dir = TempDir::new().unwrap();
    let paths = ConfigPaths::at(dir.path());
    paths.ensure_exists().unwrap();
    let _watch = watch(&paths, |_| {}).unwrap();
    // Let the stream start and deliver anything the setup wrote.
    sleep(Duration::from_secs(2));
    let window = Duration::from_secs(10);
    let before = wakeups();
    sleep(window);
    let woke = wakeups() - before;
    // The sleep itself costs one; the old 0.5 s recheck cost about 20 here.
    assert!(
        woke <= 4,
        "an idle settings watcher woke the process {woke} times in {} s",
        window.as_secs()
    );
}

/// With no timeout on the runloop, a stop sent before the watcher's thread
/// enters it must still end the thread: dropping a watcher right after
/// starting it never hangs.
#[test]
fn a_watcher_dropped_right_after_start_stops() {
    let dir = TempDir::new().unwrap();
    let paths = ConfigPaths::at(dir.path());
    paths.ensure_exists().unwrap();
    for _ in 0..50 {
        drop(watch(&paths, |_| {}).unwrap());
    }
}
