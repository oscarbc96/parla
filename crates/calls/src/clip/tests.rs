use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::*;

const WAIT: Duration = Duration::from_secs(10);

#[derive(Default)]
struct WriterLog {
    opened: bool,
    samples: usize,
    finished: bool,
    cancelled: bool,
}

type Shared = Arc<Mutex<WriterLog>>;

struct FakeWriter(Shared);

impl ClipWriter for FakeWriter {
    fn append(&mut self, pcm: &[f32]) -> Result<(), String> {
        self.0.lock().unwrap().samples += pcm.len();
        Ok(())
    }
    fn finish(self: Box<Self>) -> Result<(), String> {
        self.0.lock().unwrap().finished = true;
        Ok(())
    }
    fn cancel(self: Box<Self>) {
        self.0.lock().unwrap().cancelled = true;
    }
}

fn writer(log: &Shared) -> OpenWriter {
    let log = log.clone();
    Box::new(move |_: &Path| {
        log.lock().unwrap().opened = true;
        Ok(Box::new(FakeWriter(log)) as Box<dyn ClipWriter>)
    })
}

/// A source that hands over `ms` of a tone as soon as it opens.
fn tone(ms: u64) -> OpenSource {
    Box::new(move |feed: Feed| {
        let n = (ms * u64::from(SAMPLE_RATE) / 1000) as usize;
        let pcm: Vec<f32> = (0..n).map(|i| ((i as f32) * 0.05).sin() * 0.5).collect();
        for chunk in pcm.chunks(480) {
            feed.push(chunk);
        }
        Ok(Box::new(()) as Box<dyn std::any::Any>)
    })
}

type Ends = mpsc::Receiver<Result<u64, ClipError>>;

fn callbacks() -> (ClipCallbacks, mpsc::Receiver<ClipLevel>, Ends) {
    let (ltx, lrx) = mpsc::channel();
    let (etx, erx) = mpsc::channel();
    (
        ClipCallbacks {
            on_level: Box::new(move |l| {
                let _ = ltx.send(l);
            }),
            on_end: Box::new(move |r| {
                let _ = etx.send(r);
            }),
        },
        lrx,
        erx,
    )
}

fn granted() -> Permit {
    Box::new(|| Ok(()))
}

#[test]
fn the_meter_reports_every_step_and_cuts_at_the_limit() {
    let mut m = Meter::new(250);
    let mut levels = Vec::new();
    let kept = m.feed(&vec![0.5; LEVEL_SAMPLES * 3], |l| levels.push(l));
    assert_eq!(kept, LEVEL_SAMPLES * 2 + LEVEL_SAMPLES / 2);
    assert!(m.full());
    assert_eq!(
        levels.iter().map(|l| l.elapsed_ms).collect::<Vec<_>>(),
        [100, 200, 250]
    );
    assert_eq!(m.feed(&[0.1; 10], |_| panic!("no room")), 0);
}

#[test]
fn loudness_maps_minus_fifty_db_to_zero_and_full_scale_to_one() {
    assert_eq!(loudness(0.0), 0.0);
    assert_eq!(loudness(1.0), 1.0);
    assert!((loudness(0.1) - 0.6).abs() < 0.01);
    assert_eq!(loudness(0.000_1), 0.0);
}

#[test]
fn stop_finishes_the_file_and_reports_its_length() {
    let log = Shared::default();
    let (cb, levels, ends) = callbacks();
    let clip = AudioClip::record_with(
        PathBuf::from("unused.m4a"),
        MAX_CLIP_MS,
        granted(),
        tone(1_500),
        writer(&log),
        cb,
    );
    clip.stop();
    assert_eq!(ends.recv_timeout(WAIT), Ok(Ok(1_500)));
    let log = log.lock().unwrap();
    assert_eq!(log.samples, 72_000);
    assert!(log.finished && !log.cancelled);
    assert_eq!(levels.try_iter().count(), 15);
}

#[test]
fn the_recording_ends_itself_at_the_limit() {
    let log = Shared::default();
    let (cb, _levels, ends) = callbacks();
    let _clip = AudioClip::record_with(
        PathBuf::from("unused.m4a"),
        1_000,
        granted(),
        tone(1_500),
        writer(&log),
        cb,
    );
    assert_eq!(ends.recv_timeout(WAIT), Ok(Ok(1_000)));
    let log = log.lock().unwrap();
    assert_eq!(log.samples, 48_000);
    assert!(log.finished);
}

#[test]
fn a_refused_microphone_opens_nothing() {
    let log = Shared::default();
    let (cb, _levels, ends) = callbacks();
    let _clip = AudioClip::record_with(
        PathBuf::from("unused.m4a"),
        MAX_CLIP_MS,
        Box::new(|| Err(ClipError::Denied)),
        tone(100),
        writer(&log),
        cb,
    );
    assert_eq!(ends.recv_timeout(WAIT), Ok(Err(ClipError::Denied)));
    assert!(!log.lock().unwrap().opened);
}

#[test]
fn cancel_drops_the_file_and_reports_no_end() {
    let dir = std::env::temp_dir().join(format!("parla-clip-cancel-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("take.m4a");
    std::fs::write(&path, b"partial").unwrap();
    let log = Shared::default();
    let (cb, _levels, ends) = callbacks();
    let clip = AudioClip::record_with(
        path.clone(),
        MAX_CLIP_MS,
        granted(),
        tone(500),
        writer(&log),
        cb,
    );
    clip.cancel();
    // The worker ends without a result: its sender is dropped.
    assert_eq!(
        ends.recv_timeout(WAIT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    assert!(log.lock().unwrap().cancelled);
    assert!(!path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_ready_gate_wakes_on_a_signal_without_polling() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let gate = Arc::new(ReadyGate::default());
    let ready = Arc::new(AtomicBool::new(false));
    let (g, r) = (gate.clone(), ready.clone());
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(5));
        g.signal(|| r.store(true, Ordering::SeqCst));
    });
    assert!(gate.wait_until(|| ready.load(Ordering::SeqCst), Duration::from_secs(5)));
    t.join().unwrap();
}

#[test]
fn the_ready_gate_gives_up_at_its_bound() {
    let gate = ReadyGate::default();
    let start = std::time::Instant::now();
    assert!(!gate.wait_until(|| false, READY_WAIT));
    let waited = start.elapsed();
    assert!(waited >= READY_WAIT && waited < Duration::from_secs(2));
}

/// A writer that takes its time on every chunk, or refuses after a while.
struct SlowWriter {
    log: Shared,
    delay: Duration,
    fail_after: Option<usize>,
}

impl ClipWriter for SlowWriter {
    fn append(&mut self, pcm: &[f32]) -> Result<(), String> {
        std::thread::sleep(self.delay);
        let mut log = self.log.lock().unwrap();
        if self.fail_after.is_some_and(|n| log.samples >= n) {
            return Err("fell behind".into());
        }
        log.samples += pcm.len();
        Ok(())
    }
    fn finish(self: Box<Self>) -> Result<(), String> {
        self.log.lock().unwrap().finished = true;
        Ok(())
    }
    fn cancel(self: Box<Self>) {
        self.log.lock().unwrap().cancelled = true;
    }
}

fn slow(log: &Shared, fail_after: Option<usize>) -> OpenWriter {
    let log = log.clone();
    Box::new(move |_: &Path| {
        Ok(Box::new(SlowWriter {
            log,
            delay: Duration::from_millis(20),
            fail_after,
        }) as Box<dyn ClipWriter>)
    })
}

#[test]
fn a_slow_writer_still_gets_every_sample() {
    let log = Shared::default();
    let (cb, _levels, ends) = callbacks();
    let clip = AudioClip::record_with(
        PathBuf::from("unused.m4a"),
        MAX_CLIP_MS,
        granted(),
        tone(1_500),
        slow(&log, None),
        cb,
    );
    clip.stop();
    assert_eq!(ends.recv_timeout(WAIT), Ok(Ok(1_500)));
    let log = log.lock().unwrap();
    assert_eq!(log.samples, 72_000);
    assert!(log.finished);
}

#[test]
fn a_writer_that_falls_behind_fails_cleanly() {
    let dir = std::env::temp_dir().join(format!("parla-clip-slow-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("take.m4a");
    std::fs::write(&path, b"partial").unwrap();
    let log = Shared::default();
    let (cb, _levels, ends) = callbacks();
    let clip = AudioClip::record_with(
        path.clone(),
        MAX_CLIP_MS,
        granted(),
        tone(1_500),
        slow(&log, Some(LEVEL_SAMPLES * 3)),
        cb,
    );
    clip.stop();
    assert!(matches!(
        ends.recv_timeout(WAIT),
        Ok(Err(ClipError::Write(_)))
    ));
    let log = log.lock().unwrap();
    assert!(log.cancelled && !log.finished);
    assert!(!path.exists(), "no half-written file is left");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "macos")]
#[test]
fn write_m4a_makes_an_aac_file() {
    let dir = std::env::temp_dir().join(format!("parla-clip-m4a-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("tone.m4a");
    let pcm: Vec<f32> = (0..SAMPLE_RATE as usize)
        .map(|i| ((i as f32) * 0.0576).sin() * 0.3)
        .collect();
    write_m4a(&path, &pcm).expect("writes");
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.len() > 1_000, "an encoded second of audio");
    assert_eq!(&bytes[4..8], b"ftyp", "an MPEG-4 container");
    assert!(bytes.windows(4).any(|w| w == b"mp4a"), "an AAC track");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_monitor_reports_levels_and_writes_nothing() {
    let (cb, levels, ends) = callbacks();
    let monitor = AudioClip::monitor_with(granted(), tone(1_000), cb);
    let first = levels.recv_timeout(WAIT).expect("a level");
    assert!(first.level > 0.0);
    drop(monitor);
    assert!(
        ends.recv_timeout(Duration::from_millis(300)).is_err(),
        "a stopped monitor reports no end"
    );
}

#[test]
fn a_monitor_with_a_refused_microphone_ends_denied() {
    let (cb, _levels, ends) = callbacks();
    let _monitor = AudioClip::monitor_with(Box::new(|| Err(ClipError::Denied)), tone(1_000), cb);
    assert_eq!(ends.recv_timeout(WAIT), Ok(Err(ClipError::Denied)));
}
