//! The real helper process, without a click: it lives as long as its pipe.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Parla quit or crashed, or the call ended: the pipe closes and the icon goes.
/// The same holds for a helper someone opens by hand, which has no pipe.
#[test]
fn the_helper_exits_when_its_pipe_closes() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_parla_call"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    drop(child.stdin.take());
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "{status}");
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    panic!("the helper outlived its pipe");
}
