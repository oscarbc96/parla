//! Audio clips for the composer: the microphone (cpal, as in native calls,
//! mono 48 kHz) into an AAC `.m4a` file. macOS encodes and writes through
//! `AVAssetWriter`; other systems report [`ClipError::Unsupported`].
//!
//! One worker thread per recording owns the microphone stream and the
//! writer. The device callback only copies into a lock-free ring and wakes
//! the worker, which drains it into the writer and reports a level for every
//! [`LEVEL_SAMPLES`] of audio. Nothing polls: the worker sleeps on its
//! channel between wake-ups.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::native::{Ring, SAMPLE_RATE};

#[cfg(target_os = "macos")]
mod m4a;
pub mod mp4;
pub mod opus_file;
#[cfg(test)]
mod tests;
pub mod video;

/// Audio between two level reports: 100 ms.
pub const LEVEL_SAMPLES: usize = SAMPLE_RATE as usize / 10;

/// Longest clip: five minutes.
pub const MAX_CLIP_MS: u64 = 5 * 60 * 1000;

/// Longest microphone test (Settings' input level meter): ten minutes, so a
/// test left on ends by itself.
pub const MAX_MONITOR_MS: u64 = 10 * 60 * 1000;

/// Microphone audio the ring holds while the worker is busy: two seconds.
const RING_SAMPLES: usize = SAMPLE_RATE as usize * 2;

/// Worker messages waiting at most; a wake-up that does not fit is dropped
/// (the audio is already in the ring).
const QUEUE: usize = 16;

/// Quietest level drawn, in dBFS; the meter maps it to 0 and 0 dBFS to 1.
const FLOOR_DB: f32 = -50.0;

/// One level report.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipLevel {
    /// Audio recorded so far.
    pub elapsed_ms: u64,
    /// Loudness of the last step, 0 (silence) to 1 (full scale).
    pub level: f32,
}

/// Why a clip did not record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipError {
    /// Microphone access was refused (or a policy forbids it).
    Denied,
    /// The microphone could not be opened or stopped working.
    Device(String),
    /// The encoder or the file failed.
    Write(String),
    /// This system has no clip encoder.
    Unsupported,
}

/// Where the recorded audio goes: an encoder writing a file.
pub trait ClipWriter {
    /// Appends mono 48 kHz samples.
    fn append(&mut self, pcm: &[f32]) -> Result<(), String>;
    /// Closes the file.
    fn finish(self: Box<Self>) -> Result<(), String>;
    /// Stops without a usable file.
    fn cancel(self: Box<Self>);
}

/// Counts samples, cuts at the length limit and measures the level of each
/// [`LEVEL_SAMPLES`] step.
#[derive(Debug)]
pub struct Meter {
    total: u64,
    max: u64,
    in_step: usize,
    peak: f32,
}

impl Meter {
    pub fn new(max_ms: u64) -> Self {
        Self {
            total: 0,
            max: max_ms * u64::from(SAMPLE_RATE) / 1000,
            in_step: 0,
            peak: 0.0,
        }
    }

    /// Takes `pcm`, calling `on_level` for every completed step; returns how
    /// many of its samples fit under the limit.
    pub fn feed(&mut self, pcm: &[f32], mut on_level: impl FnMut(ClipLevel)) -> usize {
        let room = usize::try_from(self.max.saturating_sub(self.total)).unwrap_or(usize::MAX);
        let kept = pcm.len().min(room);
        for s in &pcm[..kept] {
            self.peak = self.peak.max(s.abs());
            self.in_step += 1;
            self.total += 1;
            if self.in_step == LEVEL_SAMPLES || self.total == self.max {
                on_level(ClipLevel {
                    elapsed_ms: self.elapsed_ms(),
                    level: loudness(self.peak),
                });
                self.in_step = 0;
                self.peak = 0.0;
            }
        }
        kept
    }

    /// The limit is reached.
    pub fn full(&self) -> bool {
        self.total >= self.max
    }

    pub fn elapsed_ms(&self) -> u64 {
        self.total * 1000 / u64::from(SAMPLE_RATE)
    }
}

/// A peak sample on the meter's 0 to 1 scale ([`FLOOR_DB`] to 0 dBFS).
pub fn loudness(peak: f32) -> f32 {
    if peak <= 0.0 {
        return 0.0;
    }
    ((20.0 * peak.log10() - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0)
}

enum Msg {
    /// Audio is waiting in the ring.
    Wake,
    Stop,
    Cancel,
    SourceFailed(String),
    /// One encoded video frame (the video clip's worker; an audio clip never gets one).
    Video(crate::video::EncodedVideo),
}

/// How the microphone hands audio to the worker; allocation-free and
/// lock-free, so the device callback may call it.
pub struct Feed {
    ring: Arc<Ring>,
    tx: SyncSender<Msg>,
    pending: Arc<AtomicBool>,
}

impl Feed {
    pub fn push(&self, pcm: &[f32]) {
        self.ring.push_slice(pcm);
        if !self.pending.swap(true, Ordering::AcqRel)
            && let Err(TrySendError::Full(_)) = self.tx.try_send(Msg::Wake)
        {
            self.pending.store(false, Ordering::Release);
        }
    }

    pub fn fail(&self, why: String) {
        let _ = self.tx.try_send(Msg::SourceFailed(why));
    }

    fn clone_handle(&self) -> Self {
        Self {
            ring: self.ring.clone(),
            tx: self.tx.clone(),
            pending: self.pending.clone(),
        }
    }
}

/// Longest wait for an encoder to take more audio before the chunk fails.
pub const READY_WAIT: Duration = Duration::from_millis(50);

/// Blocks a writer until its encoder says it can take more, without
/// polling: the encoder's readiness notification calls [`Self::signal`].
#[derive(Default)]
pub struct ReadyGate {
    lock: Mutex<()>,
    changed: Condvar,
}

impl ReadyGate {
    /// Waits until `ready()` holds, at most `timeout`; false when it never did.
    /// `ready` is checked under the lock, so a signal between the check and
    /// the wait is not lost.
    pub fn wait_until(&self, ready: impl Fn() -> bool, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if ready() {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            guard = self
                .changed
                .wait_timeout(guard, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Runs `change` (the readiness flip, if the caller owns it) under the
    /// lock and wakes the waiter.
    pub fn signal(&self, change: impl FnOnce()) {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        change();
        self.changed.notify_all();
    }
}

/// Opens the audio source, feeding it into the [`Feed`]; the returned value
/// keeps it running until dropped.
pub type OpenSource = Box<dyn FnOnce(Feed) -> Result<Box<dyn std::any::Any>, ClipError> + Send>;
/// Opens the writer for the file.
pub type OpenWriter = Box<dyn FnOnce(&Path) -> Result<Box<dyn ClipWriter>, ClipError> + Send>;
/// Checks (and asks for) microphone access before anything opens.
pub type Permit = Box<dyn FnOnce() -> Result<(), ClipError> + Send>;

/// How a recording reports: levels while it runs, then the end once (the
/// length of the finished file, or why there is none). A cancelled
/// recording reports no end.
pub struct ClipCallbacks {
    pub on_level: Box<dyn FnMut(ClipLevel) + Send>,
    pub on_end: Box<dyn FnOnce(Result<u64, ClipError>) + Send>,
}

/// A recording in progress. Dropping it cancels a recording that has not
/// ended.
pub struct AudioClip {
    tx: SyncSender<Msg>,
}

impl AudioClip {
    /// Records the microphone called `device` (the system default for
    /// `None`) into `path`, an `.m4a`, asking for microphone access first
    /// when it was never asked.
    pub fn record(path: PathBuf, device: Option<String>, callbacks: ClipCallbacks) -> Self {
        Self::record_with(
            path,
            MAX_CLIP_MS,
            Box::new(permit),
            microphone(device),
            Box::new(open_writer),
            callbacks,
        )
    }

    /// Measures the microphone called `device` (the system default for
    /// `None`) without recording anything: levels only, for Settings' input
    /// level meter. Asks for microphone access first when it was never
    /// asked. Dropping it stops the microphone and reports no end; it ends
    /// by itself after [`MAX_MONITOR_MS`].
    pub fn monitor(device: Option<String>, callbacks: ClipCallbacks) -> Self {
        Self::monitor_with(Box::new(permit), microphone(device), callbacks)
    }

    /// [`Self::monitor`] with its parts supplied (tests feed synthetic audio).
    pub fn monitor_with(permit: Permit, open_source: OpenSource, callbacks: ClipCallbacks) -> Self {
        Self::record_with(
            PathBuf::new(),
            MAX_MONITOR_MS,
            permit,
            open_source,
            Box::new(|_: &Path| Ok(Box::new(Discard) as Box<dyn ClipWriter>)),
            callbacks,
        )
    }

    /// [`Self::record`] with its parts supplied (tests feed synthetic audio
    /// into a fake writer).
    pub fn record_with(
        path: PathBuf,
        max_ms: u64,
        permit: Permit,
        open_source: OpenSource,
        open_writer: OpenWriter,
        callbacks: ClipCallbacks,
    ) -> Self {
        let (tx, rx) = sync_channel(QUEUE);
        let feed = Feed {
            ring: Arc::new(Ring::new(RING_SAMPLES)),
            tx: tx.clone(),
            pending: Arc::new(AtomicBool::new(false)),
        };
        let spawned = std::thread::Builder::new()
            .name("parla-clip".into())
            .spawn(move || {
                let mut callbacks = callbacks;
                let result = run(
                    &path,
                    max_ms,
                    permit,
                    open_source,
                    open_writer,
                    feed,
                    &rx,
                    &mut callbacks.on_level,
                );
                match result {
                    Outcome::Done(r) => (callbacks.on_end)(r),
                    Outcome::Cancelled => {}
                }
            });
        if let Err(e) = spawned {
            tracing::warn!("clip: cannot start the recording thread: {e}");
        }
        Self { tx }
    }

    /// Finishes the file; the end is reported once it is closed.
    pub fn stop(&self) {
        let _ = self.tx.send(Msg::Stop);
    }

    /// Stops and deletes the file; no end is reported.
    pub fn cancel(&self) {
        let _ = self.tx.send(Msg::Cancel);
    }
}

impl Drop for AudioClip {
    fn drop(&mut self) {
        // A worker that already ended has dropped its receiver.
        let _ = self.tx.try_send(Msg::Cancel);
    }
}

/// The microphone called `device` (the system default for `None`), fed
/// into the worker.
fn microphone(device: Option<String>) -> OpenSource {
    Box::new(move |feed| {
        let sink = feed.clone_handle();
        let stream = crate::native::open_input(
            device.as_deref(),
            move |pcm| feed.push(pcm),
            move |e| sink.fail(e),
        )
        .map_err(|e| ClipError::Device(e.to_string()))?;
        Ok(Box::new(stream) as Box<dyn std::any::Any>)
    })
}

/// A monitor's writer: the audio goes nowhere.
struct Discard;

impl ClipWriter for Discard {
    fn append(&mut self, _: &[f32]) -> Result<(), String> {
        Ok(())
    }
    fn finish(self: Box<Self>) -> Result<(), String> {
        Ok(())
    }
    fn cancel(self: Box<Self>) {}
}

enum Outcome {
    Done(Result<u64, ClipError>),
    Cancelled,
}

#[allow(clippy::too_many_arguments)]
fn run(
    path: &Path,
    max_ms: u64,
    permit: Permit,
    open_source: OpenSource,
    open_writer: OpenWriter,
    feed: Feed,
    rx: &Receiver<Msg>,
    on_level: &mut Box<dyn FnMut(ClipLevel) + Send>,
) -> Outcome {
    if let Err(e) = permit() {
        return Outcome::Done(Err(e));
    }
    let mut writer = match open_writer(path) {
        Ok(w) => w,
        Err(e) => return Outcome::Done(Err(e)),
    };
    let ring = feed.ring.clone();
    let pending = feed.pending.clone();
    let source = match open_source(feed) {
        Ok(s) => s,
        Err(e) => {
            writer.cancel();
            let _ = std::fs::remove_file(path);
            return Outcome::Done(Err(e));
        }
    };
    let mut meter = Meter::new(max_ms);
    let mut buf = vec![0.0f32; LEVEL_SAMPLES];
    // Moves what the ring holds into the writer; false once the limit is reached.
    let mut drain = |writer: &mut Box<dyn ClipWriter>| -> Result<bool, ClipError> {
        loop {
            let n = ring.pop_slice(&mut buf);
            if n == 0 {
                return Ok(true);
            }
            let kept = meter.feed(&buf[..n], &mut *on_level);
            writer.append(&buf[..kept]).map_err(ClipError::Write)?;
            if meter.full() {
                return Ok(false);
            }
        }
    };
    let end = loop {
        let msg = rx.recv().unwrap_or(Msg::Cancel);
        match msg {
            Msg::Wake => {
                pending.store(false, Ordering::Release);
                match drain(&mut writer) {
                    Ok(true) => continue,
                    Ok(false) => break Ok(()),
                    Err(e) => break Err(e),
                }
            }
            Msg::Stop => break drain(&mut writer).map(|_| ()),
            Msg::Cancel => {
                drop(source);
                writer.cancel();
                let _ = std::fs::remove_file(path);
                return Outcome::Cancelled;
            }
            Msg::SourceFailed(e) => break Err(ClipError::Device(e)),
            Msg::Video(_) => {}
        }
    };
    drop(source);
    let elapsed = meter.elapsed_ms();
    match end {
        Ok(()) => match writer.finish() {
            Ok(()) => Outcome::Done(Ok(elapsed)),
            Err(e) => {
                let _ = std::fs::remove_file(path);
                Outcome::Done(Err(ClipError::Write(e)))
            }
        },
        Err(e) => {
            writer.cancel();
            let _ = std::fs::remove_file(path);
            Outcome::Done(Err(e))
        }
    }
}

/// Microphone access: granted, asked now (blocking this worker thread until
/// the user answers), or refused.
fn permit() -> Result<(), ClipError> {
    use crate::video::capture::Permission;
    let answer = match crate::video::capture::microphone_permission() {
        Permission::NotDetermined => {
            futures::executor::block_on(crate::video::capture::request_microphone_permission())
        }
        known => known,
    };
    match answer {
        Permission::Granted => Ok(()),
        Permission::Denied | Permission::Restricted => Err(ClipError::Denied),
        // Unsupported: no capture framework (not macOS); the writer says so.
        Permission::NotDetermined | Permission::Unsupported => Ok(()),
    }
}

#[cfg(target_os = "macos")]
fn open_writer(path: &Path) -> Result<Box<dyn ClipWriter>, ClipError> {
    m4a::M4aWriter::create(path)
        .map(|w| Box::new(w) as Box<dyn ClipWriter>)
        .map_err(ClipError::Write)
}

#[cfg(not(target_os = "macos"))]
fn open_writer(_path: &Path) -> Result<Box<dyn ClipWriter>, ClipError> {
    Err(ClipError::Unsupported)
}

/// Writes `pcm` (mono 48 kHz) to an `.m4a` at `path` in one go. For tests
/// and tools; recordings use [`AudioClip`].
pub fn write_m4a(path: &Path, pcm: &[f32]) -> Result<(), ClipError> {
    let mut w = open_writer(path)?;
    w.append(pcm).map_err(ClipError::Write)?;
    w.finish().map_err(ClipError::Write)
}
