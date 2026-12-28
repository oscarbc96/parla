//! Video clips for the composer: the camera or a screen, with the
//! microphone, into one faststart `.mp4` (H.264 and Opus, through the
//! [`mp4`](super::mp4) muxer).
//!
//! The video side is the call send path: a [`VideoSender`] with the system
//! H.264 encoder hands every encoded frame to [`Gate`], which offers it to
//! the writer thread through a bounded queue ([`QUEUE`] messages shared with
//! the microphone wake-ups). A full queue drops the frame, counts it and asks
//! the encoder for a keyframe; the deltas that follow the gap are dropped
//! too, because they would reference the lost picture. A keyframe is also
//! requested every [`KEYFRAME_EVERY_US`] of capture time (no timer: the
//! frames' own timestamps count it).
//!
//! The audio is the master clock. The microphone opens first and its ring is
//! drained and discarded until the first video keyframe reaches the writer;
//! that instant is time zero for both tracks (first audio sample 0, first
//! video pts 0). Later video pts are the capture-timestamp deltas from that
//! keyframe, forced strictly increasing. Nothing polls: the writer thread
//! sleeps on its channel, and nothing grows: the muxer keeps compact tables
//! and the preview is one slot.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use futures::channel::mpsc as fmpsc;

use super::mp4::{self, Mp4Writer, OpusTrack, VideoTrack};
use super::opus_file::FileEncoder;
use super::{
    ClipError, ClipLevel, Feed, MAX_CLIP_MS, Meter, Msg, OpenSource, Permit, RING_SAMPLES,
};
use crate::frames::{TileKey, VideoFrame, VideoFrames};
use crate::native::{FRAME_SAMPLES, Ring};
use crate::video::capture::ScreenTarget;
use crate::video::{
    EncodedVideo, KeyframeRequest, SenderEvent, SenderOut, VideoCodecs, VideoError, VideoInput,
    VideoSender, system_codecs,
};

#[cfg(test)]
mod tests;

/// Messages (encoded frames and microphone wake-ups) waiting for the writer.
pub const QUEUE: usize = 8;

/// Capture time between forced keyframes: 2 s.
pub const KEYFRAME_EVERY_US: u64 = 2_000_000;

/// How long stopping waits for the capture thread.
const STOP_WITHIN: Duration = Duration::from_secs(1);

/// What a clip records.
pub enum ClipSource {
    /// The camera called so (`calls.camera`); the system default for `None`.
    Camera(Option<String>),
    /// A screen: the display, window or region given, or the main display.
    Screen(Option<ScreenTarget>),
    /// Any prepared input (tests use the synthetic test pattern).
    Input(VideoInput),
}

impl ClipSource {
    fn input(self) -> VideoInput {
        match self {
            Self::Camera(name) => VideoInput::camera(name),
            Self::Screen(Some(target)) => VideoInput::screen(target, true, false, None, None),
            Self::Screen(None) => VideoInput::main_display(),
            Self::Input(input) => input,
        }
    }
}

/// How a clip records.
pub struct VideoClipOptions {
    /// The finished file; it appears only when the clip is complete.
    pub path: PathBuf,
    pub source: ClipSource,
    /// The microphone called so; the system default for `None`.
    pub microphone: Option<String>,
    /// Longest clip; reaching it finishes the file by itself.
    pub max_duration: Duration,
    /// Where the Linux H.264 library lives (see [`system_codecs`]).
    pub codec_dir: PathBuf,
    /// The `calls.openh264` setting (Linux).
    pub openh264: bool,
    /// Called every [`super::LEVEL_SAMPLES`] of recorded audio, on the writer thread.
    pub on_level: Option<Box<dyn FnMut(ClipLevel) + Send>>,
    /// Called once when the clip ends by itself (the length cap or a
    /// failure), on the writer thread; [`VideoClip::stop`] then returns the
    /// outcome.
    pub on_ended: Option<Box<dyn FnOnce() + Send>>,
}

impl VideoClipOptions {
    pub fn new(path: PathBuf, source: ClipSource) -> Self {
        Self {
            path,
            source,
            microphone: None,
            max_duration: Duration::from_millis(MAX_CLIP_MS),
            codec_dir: PathBuf::new(),
            openh264: false,
            on_level: None,
            on_ended: None,
        }
    }
}

/// Why a video clip did not record.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VideoClipError {
    /// Camera, screen or microphone access was refused (or a policy forbids it).
    #[error("permission denied")]
    PermissionDenied,
    /// No camera, screen or microphone could be opened, or it stopped.
    #[error("no device: {0}")]
    NoDevice(String),
    /// This system has no H.264 encoder (or the Opus encoder failed).
    #[error("encoder unavailable: {0}")]
    EncoderUnavailable(String),
    /// The person dismissed the system's share dialog: not a failure.
    #[error("cancelled")]
    Cancelled,
    /// The file could not be written, or nothing was recorded.
    #[error("io: {0}")]
    Io(String),
}

impl From<VideoError> for VideoClipError {
    fn from(e: VideoError) -> Self {
        match e {
            VideoError::PermissionDenied(_) => Self::PermissionDenied,
            VideoError::Source(m) => Self::NoDevice(m),
            e @ VideoError::OwnWindows => Self::NoDevice(e.to_string()),
            VideoError::Cancelled => Self::Cancelled,
            VideoError::Codec(m) | VideoError::Unsupported(m) | VideoError::Gpu(m) => {
                Self::EncoderUnavailable(m)
            }
            VideoError::Frame(m) | VideoError::Thread(m) => Self::Io(m),
        }
    }
}

impl From<ClipError> for VideoClipError {
    fn from(e: ClipError) -> Self {
        match e {
            ClipError::Denied => Self::PermissionDenied,
            ClipError::Device(m) => Self::NoDevice(m),
            ClipError::Write(m) => Self::Io(m),
            ClipError::Unsupported => Self::NoDevice("no microphone support".into()),
        }
    }
}

fn io(e: impl std::fmt::Display) -> VideoClipError {
    VideoClipError::Io(e.to_string())
}

/// A finished clip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedVideo {
    pub path: PathBuf,
    /// Length of the audio track (the master clock).
    pub duration: Duration,
}

/// What a clip needs from the system; tests supply fakes.
pub struct Parts {
    pub codecs: Arc<dyn VideoCodecs>,
    pub permit: Permit,
    pub open_audio: OpenSource,
}

/// State shared between the clip, the writer thread and the sender thread.
struct Shared {
    level_bits: AtomicU32,
    elapsed_ms: AtomicU64,
    drops: AtomicU64,
    dims: Mutex<Option<(u32, u32)>>,
    failure: Mutex<Option<VideoClipError>>,
    preview: Arc<VideoFrames>,
}

/// Producer side of the bounded queue: drop and keyframe policy.
struct Gate {
    tx: SyncSender<Msg>,
    key: Arc<OnceLock<KeyframeRequest>>,
    shared: Arc<Shared>,
    /// A frame was lost: deltas are useless until the next keyframe.
    need_key: bool,
    last_key_us: Option<u64>,
}

impl Gate {
    fn request_key(&self) {
        if let Some(key) = self.key.get() {
            key.request();
        }
    }

    fn offer(&mut self, frame: EncodedVideo) {
        if self.need_key && !frame.keyframe {
            self.shared.drops.fetch_add(1, Ordering::Relaxed);
            self.request_key();
            return;
        }
        if frame.keyframe {
            self.need_key = false;
            self.last_key_us = Some(frame.timestamp_us);
        } else if self
            .last_key_us
            .is_some_and(|k| frame.timestamp_us.saturating_sub(k) >= KEYFRAME_EVERY_US)
        {
            self.request_key();
        }
        match self.tx.try_send(Msg::Video(frame)) {
            Ok(()) | Err(TrySendError::Disconnected(_)) => {}
            Err(TrySendError::Full(_)) => {
                self.shared.drops.fetch_add(1, Ordering::Relaxed);
                self.need_key = true;
                self.request_key();
            }
        }
    }
}

/// A recording in progress. Dropping it cancels.
pub struct VideoClip {
    tx: SyncSender<Msg>,
    shared: Arc<Shared>,
    sender: Option<VideoSender>,
    thread: Option<JoinHandle<()>>,
    result: Receiver<Result<RecordedVideo, VideoClipError>>,
}

impl VideoClip {
    /// Starts recording with the system's codecs and microphone. Returns
    /// once the capture runs, or with why it cannot; this can wait for a
    /// permission prompt or a share dialog, so call it off the UI thread.
    pub fn start(opts: VideoClipOptions) -> Result<Self, VideoClipError> {
        let codecs = system_codecs(&opts.codec_dir, opts.openh264).ok_or_else(|| {
            VideoClipError::EncoderUnavailable("no H.264 encoder on this system".into())
        })?;
        let open_audio = super::microphone(opts.microphone.clone());
        Self::start_with(
            opts,
            Parts {
                codecs,
                permit: Box::new(super::permit),
                open_audio,
            },
        )
    }

    /// [`Self::start`] with its parts supplied.
    pub fn start_with(opts: VideoClipOptions, parts: Parts) -> Result<Self, VideoClipError> {
        let VideoClipOptions {
            path,
            source,
            max_duration,
            on_level,
            on_ended,
            ..
        } = opts;
        let raw = raw_path(&path);
        let file = File::create(&raw).map_err(io)?;
        let encoder = match FileEncoder::new() {
            Ok(e) => e,
            Err(e) => {
                let _ = std::fs::remove_file(&raw);
                return Err(VideoClipError::EncoderUnavailable(e.to_string()));
            }
        };
        let preview = Arc::new(VideoFrames::default());
        preview.set_visible(&TileKey::own(), true);
        let shared = Arc::new(Shared {
            level_bits: AtomicU32::new(0),
            elapsed_ms: AtomicU64::new(0),
            drops: AtomicU64::new(0),
            dims: Mutex::new(None),
            failure: Mutex::new(None),
            preview: preview.clone(),
        });

        let (tx, rx) = sync_channel::<Msg>(QUEUE);
        let feed = Feed {
            ring: Arc::new(Ring::new(RING_SAMPLES)),
            tx: tx.clone(),
            pending: Arc::new(AtomicBool::new(false)),
        };
        let (result_tx, result_rx) = sync_channel(1);
        let (ready_tx, ready_rx) = sync_channel::<Result<(), VideoClipError>>(1);
        let worker = Worker {
            rx,
            feed,
            raw: raw.clone(),
            dst: path,
            file,
            encoder,
            meter: Meter::new(u64::try_from(max_duration.as_millis()).unwrap_or(u64::MAX)),
            shared: shared.clone(),
            on_level,
            on_ended,
            result: result_tx,
            ready: ready_tx,
            permit: parts.permit,
            open_audio: parts.open_audio,
        };
        let thread = std::thread::Builder::new()
            .name("parla-video-clip".into())
            .spawn(move || worker.run())
            .map_err(|e| {
                let _ = std::fs::remove_file(&raw);
                io(e)
            })?;
        let mut clip = Self {
            tx: tx.clone(),
            shared: shared.clone(),
            sender: None,
            thread: Some(thread),
            result: result_rx,
        };
        match ready_rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                clip.cancel_quietly();
                return Err(e);
            }
            Err(_) => {
                clip.cancel_quietly();
                return Err(io("the recorder stopped"));
            }
        }

        let (started_tx, started_rx) = sync_channel::<Result<(), VideoClipError>>(1);
        let key = Arc::new(OnceLock::new());
        let mut gate = Gate {
            tx: tx.clone(),
            key: key.clone(),
            shared: shared.clone(),
            need_key: false,
            last_key_us: None,
        };
        let mut started = false;
        let out_shared = shared.clone();
        let out: SenderOut = Box::new(move |event| match event {
            SenderEvent::Started { width, height } => {
                *out_shared
                    .dims
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = Some((width, height));
                started = true;
                let _ = started_tx.try_send(Ok(()));
            }
            SenderEvent::Frame(frame) => gate.offer(frame),
            SenderEvent::Failed(e) => {
                let e = VideoClipError::from(e);
                if started {
                    let why = e.to_string();
                    *out_shared
                        .failure
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner) = Some(e);
                    let _ = tx.try_send(Msg::SourceFailed(why));
                } else {
                    let _ = started_tx.try_send(Err(e));
                }
            }
        });
        let sender = match VideoSender::start(
            source.input(),
            parts.codecs,
            Some((preview, TileKey::own())),
            out,
        ) {
            Ok(s) => s,
            Err(e) => {
                clip.cancel_quietly();
                return Err(e.into());
            }
        };
        let _ = key.set(sender.keyframe_request());
        clip.sender = Some(sender);
        match started_rx.recv() {
            Ok(Ok(())) => Ok(clip),
            Ok(Err(e)) => {
                clip.cancel_quietly();
                Err(e)
            }
            Err(_) => {
                clip.cancel_quietly();
                Err(VideoClipError::NoDevice("the capture stopped".into()))
            }
        }
    }

    /// Loudness of the last 100 ms, 0 to 1.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.shared.level_bits.load(Ordering::Relaxed))
    }

    /// Audio recorded so far (zero until the first video keyframe).
    pub fn elapsed(&self) -> Duration {
        Duration::from_millis(self.shared.elapsed_ms.load(Ordering::Relaxed))
    }

    /// Encoded frames dropped because the writer fell behind.
    pub fn dropped_frames(&self) -> u64 {
        self.shared.drops.load(Ordering::Relaxed)
    }

    /// Size of the captured frames.
    pub fn size(&self) -> Option<(u32, u32)> {
        *self
            .shared
            .dims
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the newest captured frame, if one arrived since the last take
    /// (one slot, never a queue).
    pub fn take_preview(&self) -> Option<VideoFrame> {
        self.shared.preview.take(&TileKey::own())
    }

    /// Wake-ups for new preview frames: one item per batch, no polling. A
    /// later call replaces the earlier receiver.
    pub fn subscribe_preview(&self) -> fmpsc::Receiver<()> {
        self.shared.preview.begin_read();
        self.shared.preview.subscribe()
    }

    /// Ends the recording, finishes the file (faststart) and returns it.
    pub fn stop(mut self) -> Result<RecordedVideo, VideoClipError> {
        if let Some(sender) = self.sender.take() {
            sender.stop_within(STOP_WITHIN);
        }
        // A worker that already ended has dropped its receiver.
        let _ = self.tx.send(Msg::Stop);
        let result = self
            .result
            .recv()
            .unwrap_or_else(|_| Err(io("the recorder stopped")));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        result
    }

    /// Ends the recording and deletes the file.
    pub fn cancel(mut self) {
        self.cancel_quietly();
    }

    fn cancel_quietly(&mut self) {
        drop(self.sender.take());
        let _ = self.tx.send(Msg::Cancel);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for VideoClip {
    fn drop(&mut self) {
        if self.thread.is_some() {
            drop(self.sender.take());
            let _ = self.tx.try_send(Msg::Cancel);
        }
    }
}

/// The file the muxer writes before faststart moves it into place.
fn raw_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".rec");
    path.with_file_name(name)
}

enum End {
    Stopped,
    /// The length cap.
    Capped,
    Cancel,
    Fail(VideoClipError),
}

struct Worker {
    rx: Receiver<Msg>,
    feed: Feed,
    raw: PathBuf,
    dst: PathBuf,
    file: File,
    encoder: FileEncoder,
    meter: Meter,
    shared: Arc<Shared>,
    on_level: Option<Box<dyn FnMut(ClipLevel) + Send>>,
    on_ended: Option<Box<dyn FnOnce() + Send>>,
    result: SyncSender<Result<RecordedVideo, VideoClipError>>,
    ready: SyncSender<Result<(), VideoClipError>>,
    permit: Permit,
    open_audio: OpenSource,
}

impl Worker {
    fn run(self) {
        let Self {
            rx,
            feed,
            raw,
            dst,
            file,
            encoder,
            meter,
            shared,
            mut on_level,
            on_ended,
            result,
            ready,
            permit,
            open_audio,
        } = self;
        let cleanup = |raw: &Path| {
            let _ = std::fs::remove_file(raw);
        };
        if let Err(e) = permit() {
            cleanup(&raw);
            let _ = ready.try_send(Err(e.into()));
            return;
        }
        let ring = feed.ring.clone();
        let pending = feed.pending.clone();
        let source = match open_audio(feed) {
            Ok(s) => s,
            Err(e) => {
                cleanup(&raw);
                let _ = ready.try_send(Err(e.into()));
                return;
            }
        };
        let _ = ready.try_send(Ok(()));

        let mut rec = Recording {
            ring,
            buf: vec![0.0; super::LEVEL_SAMPLES],
            shared: shared.clone(),
            file: Some(file),
            mp4: None,
            encoder,
            frame: [0.0; FRAME_SAMPLES],
            filled: 0,
            meter,
            ts0: 0,
            last_pts: None,
            samples: 0,
        };
        let mut sink = |level: ClipLevel| {
            shared
                .level_bits
                .store(level.level.to_bits(), Ordering::Relaxed);
            shared.elapsed_ms.store(level.elapsed_ms, Ordering::Relaxed);
            if let Some(f) = on_level.as_mut() {
                f(level);
            }
        };
        let end = loop {
            let Ok(msg) = rx.recv() else {
                break End::Cancel;
            };
            let step = match msg {
                Msg::Wake => {
                    pending.store(false, Ordering::Release);
                    rec.audio(&mut sink)
                        .map(|capped| capped.then_some(End::Capped))
                }
                Msg::Video(frame) => rec.video(&frame).map(|()| None),
                Msg::Stop => rec.audio(&mut sink).map(|_| Some(End::Stopped)),
                Msg::Cancel => break End::Cancel,
                Msg::SourceFailed(why) => {
                    let failure = shared
                        .failure
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .take();
                    break End::Fail(failure.unwrap_or(VideoClipError::NoDevice(why)));
                }
            };
            match step {
                Ok(None) => {}
                Ok(Some(end)) => break end,
                Err(e) => break End::Fail(e),
            }
        };
        drop(source);
        let by_itself = !matches!(end, End::Stopped);
        match end {
            End::Cancel => {
                drop(rec);
                cleanup(&raw);
                let _ = std::fs::remove_file(&dst);
                return;
            }
            End::Stopped | End::Capped => {
                let outcome = rec.finish(&raw, &dst);
                if outcome.is_err() {
                    cleanup(&raw);
                }
                let _ = result.try_send(outcome);
            }
            End::Fail(e) => {
                drop(rec);
                cleanup(&raw);
                let _ = result.try_send(Err(e));
            }
        }
        if by_itself && let Some(f) = on_ended {
            f();
        }
    }
}

/// What the writer is recording: audio into Opus packets, video into samples.
struct Recording {
    ring: Arc<Ring>,
    buf: Vec<f32>,
    shared: Arc<Shared>,
    /// The output until the first keyframe makes the writer.
    file: Option<File>,
    mp4: Option<Mp4Writer<File>>,
    encoder: FileEncoder,
    frame: [f32; FRAME_SAMPLES],
    filled: usize,
    meter: Meter,
    /// Capture timestamp of the first keyframe: video time zero.
    ts0: u64,
    last_pts: Option<u64>,
    /// Opus samples written.
    samples: u64,
}

impl Recording {
    /// Moves the microphone's ring into the file (or throws it away before
    /// the clock starts). True when the length cap is reached.
    fn audio(&mut self, sink: &mut impl FnMut(ClipLevel)) -> Result<bool, VideoClipError> {
        let mut buf = std::mem::take(&mut self.buf);
        let result = self.drain(&mut buf, sink);
        self.buf = buf;
        result
    }

    fn drain(
        &mut self,
        buf: &mut [f32],
        sink: &mut impl FnMut(ClipLevel),
    ) -> Result<bool, VideoClipError> {
        loop {
            let n = self.ring.pop_slice(buf);
            if n == 0 {
                return Ok(false);
            }
            if self.mp4.is_none() {
                continue;
            }
            let kept = self.meter.feed(&buf[..n], &mut *sink);
            self.push_pcm(&buf[..kept])?;
            if self.meter.full() {
                return Ok(true);
            }
        }
    }

    fn push_pcm(&mut self, pcm: &[f32]) -> Result<(), VideoClipError> {
        let mut rest = pcm;
        while !rest.is_empty() {
            let take = (FRAME_SAMPLES - self.filled).min(rest.len());
            self.frame[self.filled..self.filled + take].copy_from_slice(&rest[..take]);
            self.filled += take;
            rest = &rest[take..];
            if self.filled == FRAME_SAMPLES {
                self.flush_frame()?;
            }
        }
        Ok(())
    }

    fn flush_frame(&mut self) -> Result<(), VideoClipError> {
        let packet = self.encoder.encode(&self.frame).map_err(io)?;
        let mp4 = self.mp4.as_mut().ok_or_else(|| io("no writer"))?;
        mp4.audio(&packet, FRAME_SAMPLES as u32).map_err(io)?;
        self.samples += FRAME_SAMPLES as u64;
        self.filled = 0;
        Ok(())
    }

    /// Starts both clocks at the first keyframe.
    fn begin(&mut self, ts: u64) -> Result<(), VideoClipError> {
        let (width, height) = (*self
            .shared
            .dims
            .lock()
            .unwrap_or_else(PoisonError::into_inner))
        .ok_or_else(|| io("the video size is unknown"))?;
        let size = |v: u32| u16::try_from(v).map_err(|_| io("the video is too large"));
        let file = self.file.take().ok_or_else(|| io("no output file"))?;
        let mp4 = Mp4Writer::new(
            file,
            Some(VideoTrack {
                width: size(width)?,
                height: size(height)?,
            }),
            OpusTrack {
                pre_skip: self.encoder.pre_skip(),
            },
        )
        .map_err(io)?;
        // Audio before this instant is not part of the clip.
        let mut buf = std::mem::take(&mut self.buf);
        while self.ring.pop_slice(&mut buf) > 0 {}
        self.buf = buf;
        self.mp4 = Some(mp4);
        self.ts0 = ts;
        Ok(())
    }

    fn video(&mut self, frame: &EncodedVideo) -> Result<(), VideoClipError> {
        if self.mp4.is_none() {
            if !frame.keyframe {
                return Ok(());
            }
            self.begin(frame.timestamp_us)?;
        }
        let mut pts = frame.timestamp_us.saturating_sub(self.ts0) * 9 / 100;
        if let Some(last) = self.last_pts
            && pts <= last
        {
            pts = last + 1;
        }
        let mp4 = self.mp4.as_mut().ok_or_else(|| io("no writer"))?;
        mp4.video(&frame.data, pts, frame.keyframe).map_err(io)?;
        self.last_pts = Some(pts);
        Ok(())
    }

    /// Closes the muxer and moves `raw` to `dst` with `moov` first.
    fn finish(mut self, raw: &Path, dst: &Path) -> Result<RecordedVideo, VideoClipError> {
        if self.filled > 0 {
            self.frame[self.filled..].fill(0.0);
            self.flush_frame()?;
        }
        let writer = self.mp4.take().ok_or_else(|| io("no video was recorded"))?;
        let file = writer.finish().map_err(io)?;
        file.sync_all().map_err(io)?;
        drop(file);
        mp4::faststart(raw, dst).map_err(io)?;
        let _ = std::fs::remove_file(raw);
        Ok(RecordedVideo {
            path: dst.to_path_buf(),
            duration: Duration::from_micros(self.samples * 1_000_000 / 48_000),
        })
    }
}
