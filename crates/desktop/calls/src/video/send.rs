//! Sending one video stream: a capture source, an encoder and the frames
//! on their way out, on one thread.
//!
//! The thread blocks on a single bounded channel (capture wake-ups, capture
//! failures, stop). Captured frames wait in a three-slot drop-oldest queue,
//! so a slow encoder costs latency, never memory. The thread never polls and
//! has no timer: the source paces it. A screen source sends nothing while the
//! picture is still, so the thread keeps its last frame and encodes it again
//! when a keyframe is forced: a viewer never waits for the picture to change.
//! The screen self preview is rate limited; the one frame it held back is
//! shown when the limit ends (at most one such wait at a time), and the last
//! frame is shown again when a view starts painting the tile.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::capture::{
    self, CameraRequest, CaptureEvent, CaptureEvents, ScreenRequest, ScreenTarget,
};
use super::codec::{EncodedVideo, EncoderSettings, VideoCodecs};
use super::frame::{I420Frame, Painter};
use super::source::{SyntheticSource, VideoSource};
use super::{CAMERA_FPS, CAMERA_KBPS, SCREEN_FPS, SCREEN_KBPS, VideoError};
use crate::frames::{TileKey, VideoFrames, VideoKind};

/// Events queued to the sender thread; capture wake-ups coalesce.
const EVENTS: usize = 8;
/// Captured frames waiting for the encoder; the newest wins.
const SOURCE_QUEUE: usize = 3;
/// Frames encoded per wake, so a flood cannot starve stop.
const MAX_ENCODES_PER_WAKE: usize = 4;
/// The widest self preview of a shared screen.
const SCREEN_PREVIEW_MAX_WIDTH: u32 = 960;
/// The least time between two of those previews (about 5 a second).
const SCREEN_PREVIEW_INTERVAL: Duration = Duration::from_millis(200);
/// How long dropping a sender waits for its thread.
const STOP_WITHIN: Duration = Duration::from_secs(1);

/// Opens the source on the sender's thread (it may block: a permission prompt, a slow camera) and
/// returns it with the size of the frames it delivers. Capture failures after the open go to the events handed in.
pub type VideoOpen =
    Box<dyn FnOnce(CaptureEvents) -> Result<(Box<dyn VideoSource>, u32, u32), VideoError> + Send>;

/// What one sent stream captures and at what rate.
pub struct VideoInput {
    pub open: VideoOpen,
    pub fps: u32,
    pub kbps: u32,
}

impl VideoInput {
    /// A synthetic colour-bar pattern; no device.
    pub fn test_pattern(width: u32, height: u32, fps: u32) -> Self {
        Self {
            open: Box::new(move |_events| {
                Ok((
                    Box::new(SyntheticSource::new(width, height, fps)),
                    width,
                    height,
                ))
            }),
            fps,
            kbps: CAMERA_KBPS,
        }
    }

    /// The system's default camera at the camera profile.
    pub fn default_camera() -> Self {
        Self::camera(None)
    }

    /// The camera called `name` (`calls.camera`) at the camera profile; the
    /// system default for `None` or a camera that is not connected. The
    /// cameras are listed on the opening thread.
    pub fn camera(name: Option<String>) -> Self {
        Self {
            open: Box::new(move |events| {
                let device_id = match name.as_deref() {
                    Some(_) => camera_id_for(name.as_deref(), &capture::list_cameras()?),
                    None => None,
                };
                let request = CameraRequest {
                    device_id,
                    ..CameraRequest::default()
                };
                let mut pending = capture::CameraSource::begin(request, events)?;
                let camera = futures::executor::block_on(pending.wait())?;
                let (width, height) = camera.size();
                Ok((Box::new(camera), width, height))
            }),
            fps: CAMERA_FPS,
            kbps: CAMERA_KBPS,
        }
    }

    /// The main display at the screen profile (where the system has a share
    /// dialog, the person picks a display or a window in it).
    pub fn main_display() -> Self {
        Self::screen_with(None, true, false, None, None)
    }

    /// The display or window the person chose, at the screen profile.
    /// `show_cursor` draws the pointer; `include_own_windows` keeps Parla's
    /// own windows in a display share; `display_points` is the size of the
    /// display a region was drawn on and `display_origin` its top left, for a
    /// system-picked stream to be matched against.
    pub fn screen(
        target: ScreenTarget,
        show_cursor: bool,
        include_own_windows: bool,
        display_points: Option<(u32, u32)>,
        display_origin: Option<(i32, i32)>,
    ) -> Self {
        Self::screen_with(
            Some(target),
            show_cursor,
            include_own_windows,
            display_points,
            display_origin,
        )
    }

    /// `None` shares the main display (else the first one; with a system
    /// dialog, a display picked in it).
    fn screen_with(
        target: Option<ScreenTarget>,
        show_cursor: bool,
        include_own_windows: bool,
        display_points: Option<(u32, u32)>,
        display_origin: Option<(i32, i32)>,
    ) -> Self {
        Self {
            open: Box::new(move |events| {
                let target = match target {
                    Some(t) => t,
                    None if capture::system_picker() => {
                        ScreenTarget::System(capture::SystemPick::Any)
                    }
                    None => {
                        let content =
                            futures::executor::block_on(capture::shareable_content(false))?;
                        let main = capture::main_display_id();
                        let display = content
                            .displays
                            .iter()
                            .find(|d| Some(d.id) == main)
                            .or_else(|| content.displays.first())
                            .ok_or_else(|| VideoError::Source("no display to share".into()))?;
                        ScreenTarget::Display(display.id)
                    }
                };
                let mut request = ScreenRequest::new(target);
                request.show_cursor = show_cursor;
                request.include_own_windows = include_own_windows;
                request.display_points = display_points;
                request.display_origin = display_origin;
                let mut pending = capture::ScreenSource::begin(request, events)?;
                let screen = futures::executor::block_on(pending.wait())?;
                let (width, height) = screen.size();
                Ok((Box::new(screen), width, height))
            }),
            fps: SCREEN_FPS,
            kbps: SCREEN_KBPS,
        }
    }
}

/// The id of the camera called `name` among `cameras`; `None` (the system
/// default) for no name or one that is not connected.
pub fn camera_id_for(name: Option<&str>, cameras: &[capture::CameraDevice]) -> Option<String> {
    let name = name?;
    cameras
        .iter()
        .find(|c| c.name == name)
        .map(|c| c.id.clone())
}

/// What happened to a sent stream, delivered on the sender thread.
#[derive(Debug)]
pub enum SenderEvent {
    /// The source and encoder run; frames follow.
    Started {
        width: u32,
        height: u32,
    },
    Frame(EncodedVideo),
    /// The source or encoder failed or the capture stopped; the thread has ended.
    Failed(VideoError),
}

/// Receives [`SenderEvent`]s. Runs on the sender thread: must not block
/// (`try_send` and return).
pub type SenderOut = Box<dyn FnMut(SenderEvent) + Send>;

enum Event {
    /// A view starts painting the screen preview.
    Repaint,
    Capture,
    /// A keyframe was forced: answer now, with the last frame if no new one
    /// waits.
    Keyframe,
    Failed(VideoError),
    Stop,
}

/// A bounded FIFO that drops its oldest item when full: the right shape for
/// live video, where the newest frame is the useful one.
pub(crate) struct DropOldest<T> {
    items: Mutex<VecDeque<T>>,
    capacity: usize,
}

impl<T> DropOldest<T> {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            items: Mutex::new(VecDeque::with_capacity(capacity)),
            capacity,
        }
    }

    /// Pushes an item, dropping the oldest when full. True when an item was
    /// dropped.
    pub(crate) fn push(&self, item: T) -> bool {
        let mut items = self.items.lock().unwrap_or_else(PoisonError::into_inner);
        let dropped = items.len() >= self.capacity;
        if dropped {
            items.pop_front();
        }
        items.push_back(item);
        dropped
    }

    pub(crate) fn pop(&self) -> Option<T> {
        self.items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

/// A capture source's handle to the sender thread: it queues a frame
/// (drop-oldest) and wakes the thread once per batch. Exactly one producer
/// per stream.
pub struct FrameTx {
    tx: SyncSender<Event>,
    queue: Arc<DropOldest<I420Frame>>,
    pending: Arc<AtomicBool>,
    closed: Arc<AtomicBool>,
}

impl FrameTx {
    /// Queues a frame; false once the sender is gone.
    pub fn send(&self, frame: I420Frame) -> bool {
        if self.closed.load(Ordering::Acquire) {
            return false;
        }
        self.queue.push(frame);
        if !self.pending.swap(true, Ordering::AcqRel) {
            match self.tx.try_send(Event::Capture) {
                Ok(()) => {}
                // A wake-up is already queued; a later frame wakes the thread.
                Err(TrySendError::Full(_)) => self.pending.store(false, Ordering::Release),
                Err(TrySendError::Disconnected(_)) => return false,
            }
        }
        true
    }

    /// Frames waiting for the encoder (never more than three).
    #[cfg(test)]
    pub(crate) fn depth(&self) -> usize {
        self.queue.len()
    }
}

/// Asks a running sender for an IDR; cheap to clone, so a [`SenderOut`] (which
/// is built before the sender exists) can hold one and ask from the sender
/// thread. Requests coalesce. The IDR comes with the next captured frame;
/// [`VideoSender::force_keyframe`] does not wait for one.
#[derive(Clone, Default)]
pub struct KeyframeRequest(Arc<AtomicBool>);

impl KeyframeRequest {
    /// The next encoded frame is an IDR.
    pub fn request(&self) {
        self.0.store(true, Ordering::Release);
    }

    /// Whether a request is pending; clears it.
    #[cfg(test)]
    pub(crate) fn take(&self) -> bool {
        self.0.swap(false, Ordering::AcqRel)
    }
}

/// A running outgoing stream.
pub struct VideoSender {
    tx: SyncSender<Event>,
    stop: Arc<AtomicBool>,
    closed: Arc<AtomicBool>,
    force_keyframe: Arc<AtomicBool>,
    bitrate: Arc<AtomicU32>,
    exited: Option<Receiver<()>>,
    thread: Option<JoinHandle<()>>,
}

impl VideoSender {
    /// Returns at once; `Started` or `Failed` arrives through `out`. `preview`: when given, every captured frame whose tile is wanted
    /// (`frames.wants(key)`) is made a picture ([`Painter`]) and put there before encoding (the self view).
    pub fn start(
        input: VideoInput,
        codecs: Arc<dyn VideoCodecs>,
        preview: Option<(Arc<VideoFrames>, TileKey)>,
        mut out: SenderOut,
    ) -> Result<Self, VideoError> {
        let (tx, rx) = mpsc::sync_channel::<Event>(EVENTS);
        let (exit_tx, exit_rx) = mpsc::sync_channel::<()>(1);
        let queue = Arc::new(DropOldest::<I420Frame>::new(SOURCE_QUEUE));
        let pending = Arc::new(AtomicBool::new(false));
        let closed = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let force_keyframe = Arc::new(AtomicBool::new(false));
        let bitrate = Arc::new(AtomicU32::new(input.kbps.max(1)));

        let frame_tx = FrameTx {
            tx: tx.clone(),
            queue: queue.clone(),
            pending: pending.clone(),
            closed: closed.clone(),
        };
        let events_tx = Arc::new(Mutex::new(tx.clone()));
        let events: CaptureEvents = Arc::new(move |event| {
            let failure = match event {
                CaptureEvent::Disconnected => VideoError::Source("the capture stopped".into()),
                CaptureEvent::OwnWindows => VideoError::OwnWindows,
                CaptureEvent::Failed(message) => {
                    if looks_like_permission(&message) {
                        VideoError::PermissionDenied(message)
                    } else {
                        VideoError::Source(message)
                    }
                }
            };
            if let Ok(sender) = events_tx.lock() {
                let _ = sender.try_send(Event::Failed(failure));
            }
        });

        // A view that starts painting a screen preview asks for the picture.
        if let Some((frames, key)) = &preview
            && key.kind == VideoKind::Screen
        {
            let tx = tx.clone();
            frames.on_repaint(
                key.clone(),
                Box::new(move || {
                    // A full queue drops this; the thread then has a frame
                    // to preview anyway.
                    let _ = tx.try_send(Event::Repaint);
                }),
            );
        }

        let VideoInput { open, fps, kbps } = input;
        let thread_closed = closed.clone();
        let thread_stop = stop.clone();
        let thread_force = force_keyframe.clone();
        let thread_bitrate = bitrate.clone();
        let thread_tx = tx.clone();
        let thread = std::thread::Builder::new()
            .name("video-sender".into())
            .spawn(move || {
                run_sender(Run {
                    open,
                    fps,
                    kbps,
                    codecs,
                    preview: preview.map(|(frames, key)| SelfView {
                        frames,
                        key,
                        painter: Painter::default(),
                        shown: None,
                        due: None,
                    }),
                    frame_tx,
                    queue,
                    pending,
                    rx,
                    tx: thread_tx,
                    force_keyframe: thread_force,
                    bitrate: thread_bitrate,
                    stop: thread_stop,
                    events,
                    out: &mut out,
                });
                thread_closed.store(true, Ordering::Release);
                let _ = exit_tx.try_send(());
            })
            .map_err(|e| VideoError::Thread(e.to_string()))?;

        Ok(Self {
            tx,
            stop,
            closed,
            force_keyframe,
            bitrate,
            exited: Some(exit_rx),
            thread: Some(thread),
        })
    }

    /// A local preview of `input` (the Settings camera preview): the sender's
    /// capture and self-view path into `frames`' own tile, encoding nothing.
    /// `Started` and `Failed` arrive through `out`; dropping it stops the
    /// capture.
    pub fn preview(
        input: VideoInput,
        frames: Arc<VideoFrames>,
        out: SenderOut,
    ) -> Result<Self, VideoError> {
        Self::start(
            input,
            Arc::new(super::codec::PreviewCodecs),
            Some((frames, TileKey::own())),
            out,
        )
    }

    /// A handle that forces keyframes from anywhere, the sender thread
    /// included.
    pub fn keyframe_request(&self) -> KeyframeRequest {
        KeyframeRequest(self.force_keyframe.clone())
    }

    /// Sends an IDR now: the next waiting frame, or the last one again when
    /// the source is still. Before the first frame it does nothing more than
    /// that frame, always an IDR, does. Coalesces.
    pub fn force_keyframe(&self) {
        if !self.force_keyframe.swap(true, Ordering::AcqRel) {
            // A full queue means the thread is about to run anyway, and it
            // reads the flag on every event.
            let _ = self.tx.try_send(Event::Keyframe);
        }
    }

    /// Changes the encoder target from the next frame on.
    pub fn set_bitrate_kbps(&self, kbps: u32) {
        self.bitrate.store(kbps.max(1), Ordering::Release);
    }

    /// Stops the thread and waits for it at most `limit`; false when it had
    /// to be detached. Dropping does the same with 1 s.
    pub fn stop_within(mut self, limit: Duration) -> bool {
        self.shutdown(limit)
    }

    fn shutdown(&mut self, limit: Duration) -> bool {
        let Some(thread) = self.thread.take() else {
            return true;
        };
        self.stop.store(true, Ordering::Release);
        self.closed.store(true, Ordering::Release);
        let _ = self.tx.try_send(Event::Stop);
        let exited = match self.exited.take() {
            Some(rx) => !matches!(rx.recv_timeout(limit), Err(mpsc::RecvTimeoutError::Timeout)),
            None => true,
        };
        if exited {
            let _ = thread.join();
        } else {
            tracing::warn!("video sender did not stop within {limit:?}");
        }
        exited
    }
}

impl Drop for VideoSender {
    fn drop(&mut self) {
        self.shutdown(STOP_WITHIN);
    }
}

fn looks_like_permission(message: &str) -> bool {
    let message = message.to_lowercase();
    message.contains("permission")
        || message.contains("not allowed")
        || message.contains("restricted")
}

struct Run<'a> {
    open: VideoOpen,
    fps: u32,
    kbps: u32,
    codecs: Arc<dyn VideoCodecs>,
    preview: Option<SelfView>,
    frame_tx: FrameTx,
    queue: Arc<DropOldest<I420Frame>>,
    pending: Arc<AtomicBool>,
    rx: Receiver<Event>,
    tx: SyncSender<Event>,
    force_keyframe: Arc<AtomicBool>,
    bitrate: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    events: CaptureEvents,
    out: &'a mut SenderOut,
}

/// The self view of one sender.
struct SelfView {
    frames: Arc<VideoFrames>,
    key: TileKey,
    /// Makes the camera's pictures.
    painter: Painter,
    /// When a screen preview was last put.
    shown: Option<Instant>,
    /// When the frame the rate limit held back is due.
    due: Option<Instant>,
}

impl SelfView {
    /// Puts `frame` in the tile, or notes when to come back for it.
    fn offer(&mut self, frame: &I420Frame) {
        self.due = None;
        if !self.frames.wants(&self.key) {
            return;
        }
        let picture = if self.key.kind == VideoKind::Screen {
            if let Some(at) = self.shown.map(|t| t + SCREEN_PREVIEW_INTERVAL)
                && Instant::now() < at
            {
                self.due = Some(at);
                return;
            }
            self.shown = Some(Instant::now());
            // Small and rare, so the CPU shrinks and converts it in one pass.
            frame
                .to_bgra_step(frame.width.div_ceil(SCREEN_PREVIEW_MAX_WIDTH))
                .into()
        } else {
            self.painter.picture(frame)
        };
        self.frames.put(&self.key, picture);
    }
}

/// The sender thread: open, start, then encode until stop or failure.
fn run_sender(run: Run<'_>) {
    let Run {
        open,
        fps,
        kbps,
        codecs,
        mut preview,
        frame_tx,
        queue,
        pending,
        rx,
        tx,
        force_keyframe,
        bitrate,
        stop,
        events,
        out,
    } = run;

    let (mut source, width, height) = match open(events) {
        Ok(opened) => opened,
        Err(e) => {
            out(SenderEvent::Failed(e));
            return;
        }
    };
    // The open may have outlasted the stop (a permission prompt, a slow
    // device): drop the source unstarted so the camera never lights up.
    if stop.load(Ordering::Acquire) {
        return;
    }
    let settings = EncoderSettings {
        width,
        height,
        fps: fps.max(1),
        bitrate_kbps: kbps.max(1),
    };
    let mut encoder = match codecs.encoder(settings) {
        Ok(encoder) => encoder,
        Err(e) => {
            out(SenderEvent::Failed(e));
            return;
        }
    };
    if let Err(e) = encoder.set_bitrate_kbps(settings.bitrate_kbps) {
        out(SenderEvent::Failed(e));
        return;
    }
    if stop.load(Ordering::Acquire) {
        return;
    }
    if let Err(e) = source.start(frame_tx) {
        out(SenderEvent::Failed(e));
        return;
    }
    out(SenderEvent::Started { width, height });

    let mut first = true;
    let mut last_timestamp = 0u64;
    // The newest encoded frame and when it was encoded.
    let mut last: Option<(I420Frame, Instant)> = None;
    let mut applied_kbps = settings.bitrate_kbps;
    'thread: loop {
        // Blocks without a timer unless a preview frame is held back.
        let event = match preview.as_ref().and_then(|p| p.due) {
            Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) => {
                    if let Some(p) = &mut preview {
                        p.due = None;
                        if let Some((frame, _)) = &last {
                            p.offer(frame);
                        }
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            },
            None => match rx.recv() {
                Ok(event) => event,
                Err(_) => break,
            },
        };
        match event {
            Event::Repaint => {
                if let (Some(p), Some((frame, _))) = (&mut preview, &last) {
                    p.offer(frame);
                }
            }
            Event::Stop => break,
            Event::Failed(e) => {
                out(SenderEvent::Failed(e));
                break;
            }
            event @ (Event::Capture | Event::Keyframe) => {
                if matches!(event, Event::Capture) {
                    // The wake-up is claimed; frames queued from now re-arm it.
                    pending.store(false, Ordering::Release);
                }
                for _ in 0..MAX_ENCODES_PER_WAKE {
                    if stop.load(Ordering::Acquire) {
                        break 'thread;
                    }
                    let frame = match queue.pop() {
                        Some(frame) => frame,
                        None if force_keyframe.load(Ordering::Acquire) => {
                            let Some((mut frame, at)) = last.take() else {
                                break;
                            };
                            frame.timestamp_us =
                                last_timestamp.saturating_add(at.elapsed().as_micros() as u64);
                            frame
                        }
                        None => break,
                    };
                    if let Some(p) = &mut preview {
                        p.offer(&frame);
                    }
                    let wanted_kbps = bitrate.load(Ordering::Acquire).max(1);
                    if wanted_kbps != applied_kbps {
                        if let Err(e) = encoder.set_bitrate_kbps(wanted_kbps) {
                            out(SenderEvent::Failed(e));
                            break 'thread;
                        }
                        applied_kbps = wanted_kbps;
                    }
                    let timestamp = if frame.timestamp_us > last_timestamp {
                        frame.timestamp_us
                    } else {
                        last_timestamp + 1
                    };
                    last_timestamp = timestamp;
                    let keyframe = force_keyframe.swap(false, Ordering::AcqRel) || first;
                    first = false;
                    match encoder.encode(&frame, timestamp, keyframe) {
                        Ok(Some(encoded)) => out(SenderEvent::Frame(encoded)),
                        Ok(None) => {}
                        Err(e) => {
                            out(SenderEvent::Failed(e));
                            break 'thread;
                        }
                    }
                    last = Some((frame, Instant::now()));
                }
                // A backlog re-arms the wake-up instead of spinning.
                if !queue.is_empty() && !pending.swap(true, Ordering::AcqRel) {
                    let _ = tx.try_send(Event::Capture);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    use crate::frames::{FramePixels, VideoFrame};
    use crate::video::codec::FakeCodecs;
    use crate::video::source::test_pattern;

    fn kind_key() -> TileKey {
        TileKey::new("u_bob", VideoKind::Camera)
    }

    /// Receives events until `done` accepts one, with a deadline.
    fn wait_for(
        rx: &Receiver<SenderEvent>,
        mut done: impl FnMut(&SenderEvent) -> bool,
        limit: Duration,
    ) -> Option<SenderEvent> {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(event) => {
                    if done(&event) {
                        return Some(event);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            }
        }
        None
    }

    #[test]
    fn a_test_pattern_sends_a_keyframe_then_frames() {
        let (tx, rx) = mpsc::sync_channel(64);
        let sender = VideoSender::start(
            VideoInput::test_pattern(320, 180, 15),
            Arc::new(FakeCodecs),
            None,
            Box::new(move |event| {
                let _ = tx.try_send(event);
            }),
        )
        .expect("sender starts");
        let started = wait_for(
            &rx,
            |e| matches!(e, SenderEvent::Started { .. }),
            Duration::from_secs(2),
        )
        .expect("started");
        assert!(matches!(
            started,
            SenderEvent::Started {
                width: 320,
                height: 180
            }
        ));
        let mut frames = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(2);
        while frames.len() < 4 && Instant::now() < deadline {
            if let Ok(SenderEvent::Frame(frame)) = rx.recv_timeout(Duration::from_millis(100)) {
                frames.push(frame);
            }
        }
        assert!(frames.len() >= 4, "got {} frames", frames.len());
        assert!(frames[0].keyframe, "the first frame is a keyframe");
        assert!(
            frames
                .windows(2)
                .all(|w| w[1].timestamp_us > w[0].timestamp_us)
        );
        assert!(sender.stop_within(Duration::from_secs(2)));
    }

    #[test]
    fn forcing_a_keyframe_makes_the_next_frame_an_idr() {
        let (tx, rx) = mpsc::sync_channel(64);
        let sender = VideoSender::start(
            VideoInput::test_pattern(160, 90, 15),
            Arc::new(FakeCodecs),
            None,
            Box::new(move |event| {
                let _ = tx.try_send(event);
            }),
        )
        .expect("sender starts");
        wait_for(
            &rx,
            |e| matches!(e, SenderEvent::Frame(_)),
            Duration::from_secs(2),
        )
        .expect("a first frame");
        sender.force_keyframe();
        let mut saw_keyframe = false;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if let Ok(SenderEvent::Frame(frame)) = rx.recv_timeout(Duration::from_millis(100))
                && frame.keyframe
            {
                saw_keyframe = true;
                break;
            }
        }
        assert!(saw_keyframe, "no keyframe after force_keyframe");
        assert!(sender.stop_within(Duration::from_secs(2)));
    }

    /// The pictures region shares deliver: odd rects at 1x, 1.5x and Retina,
    /// the smallest region and one larger than the screen profile.
    fn region_sizes() -> Vec<(u32, u32)> {
        use capture::RegionRect;
        [
            (1.0, (333, 217)),
            (1.5, (333, 217)),
            (2.0, (333, 217)),
            (1.0, (32, 32)),
            (2.0, (35, 701)),
            (2.0, (1439, 899)),
        ]
        .into_iter()
        .map(|(scale, (width, height))| {
            let display = ((1440.0 * scale) as u32, (900.0 * scale) as u32);
            let rect = RegionRect {
                x: 1,
                y: 1,
                width,
                height,
            };
            let max = (crate::video::SCREEN_WIDTH, crate::video::SCREEN_HEIGHT);
            let size = capture::region_crop(display, scale, rect, max)
                .expect("a region of the display")
                .output;
            assert_eq!((size.0 % 2, size.1 % 2), (0, 0), "{size:?}");
            size
        })
        .collect()
    }

    /// Sends one still picture, loses its first keyframe (the call was not
    /// negotiated yet), forces another and returns what a viewer decodes.
    fn late_viewer_of_a_still_region(codecs: Arc<dyn VideoCodecs>, (w, h): (u32, u32)) {
        let limit = Duration::from_secs(120);
        let (tx, rx) = mpsc::sync_channel(64);
        let previews = Arc::new(VideoFrames::default());
        let sender = VideoSender::start(
            crate::video::source::StillSource::input(w, h),
            codecs.clone(),
            Some((previews.clone(), TileKey::own())),
            Box::new(move |event| {
                let _ = tx.try_send(event);
            }),
        )
        .expect("sender starts");
        let Some(SenderEvent::Frame(first)) =
            wait_for(&rx, |e| matches!(e, SenderEvent::Frame(_)), limit)
        else {
            panic!("no first frame at {w}x{h}");
        };
        // The sharer's own tile shows up after the only capture, too.
        previews.set_visible(&TileKey::own(), true);
        sender.force_keyframe();
        let again = wait_for(
            &rx,
            |e| matches!(e, SenderEvent::Frame(_)),
            Duration::from_secs(5),
        );
        let Some(SenderEvent::Frame(again)) = again else {
            panic!("a still {w}x{h} region sent nothing after force_keyframe");
        };
        assert!(again.keyframe);
        assert!(again.timestamp_us > first.timestamp_us);
        let shown = codecs
            .decoder()
            .expect("decoder")
            .decode(&again.data)
            .expect("decodes")
            .expect("a picture from the keyframe alone");
        assert_eq!((shown.width, shown.height), (w, h));
        let preview = previews.take(&TileKey::own()).expect("a preview");
        assert_eq!((preview.width, preview.height), (w, h));
        // One request, one frame: nothing keeps encoding a still picture.
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        assert!(sender.stop_within(Duration::from_secs(2)));
    }

    #[test]
    fn a_still_region_answers_a_forced_keyframe() {
        for size in region_sizes() {
            late_viewer_of_a_still_region(Arc::new(FakeCodecs), size);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_still_region_answers_a_forced_keyframe_with_video_toolbox() {
        let codecs = crate::video::system_codecs(std::path::Path::new(""), false)
            .expect("macOS has a system codec");
        for size in region_sizes() {
            late_viewer_of_a_still_region(codecs.clone(), size);
        }
    }

    #[test]
    fn preview_frames_only_reach_a_visible_tile() {
        let frames = Arc::new(VideoFrames::default());
        let key = TileKey::own();
        let (tx, rx) = mpsc::sync_channel(64);
        let sender = VideoSender::start(
            VideoInput::test_pattern(64, 36, 15),
            Arc::new(FakeCodecs),
            Some((frames.clone(), key.clone())),
            Box::new(move |event| {
                let _ = tx.try_send(event);
            }),
        )
        .expect("sender starts");
        frames.set_visible(&key, true);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut preview = None;
        while Instant::now() < deadline && preview.is_none() {
            preview = frames.take(&key);
            std::thread::sleep(Duration::from_millis(10));
        }
        let preview = preview.expect("a preview frame");
        assert_eq!((preview.width, preview.height), (64, 36));
        #[cfg(target_os = "macos")]
        assert!(
            matches!(preview.pixels, FramePixels::Surface(_)),
            "the GPU converts the self view"
        );

        frames.set_visible(&key, false);
        let _ = frames.take(&key);
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            frames.take(&key).is_none(),
            "a hidden tile receives no preview"
        );
        assert!(sender.stop_within(Duration::from_secs(2)));
        let _ = rx;
    }

    #[test]
    fn a_screen_preview_is_downscaled_and_low_rate() {
        let frames = Arc::new(VideoFrames::default());
        let key = TileKey::own_screen();
        frames.set_visible(&key, true);
        let sender = VideoSender::start(
            VideoInput::test_pattern(2560, 1440, 30),
            Arc::new(FakeCodecs),
            Some((frames.clone(), key.clone())),
            Box::new(|_| {}),
        )
        .expect("sender starts");
        let started = Instant::now();
        let mut previews = Vec::new();
        while started.elapsed() < Duration::from_millis(1000) {
            if let Some(f) = frames.take(&key) {
                previews.push((f.width, f.height, bgra(f).len()));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(sender.stop_within(Duration::from_secs(2)));
        assert!(!previews.is_empty(), "a preview frame");
        for (w, h, len) in &previews {
            assert!(*w <= SCREEN_PREVIEW_MAX_WIDTH, "downscaled: {w}x{h}");
            assert_eq!(*len, (*w * *h * 4) as usize);
        }
        // 30 fps captured, at most about 5 fps shown.
        assert!(previews.len() <= 8, "low rate: {}", previews.len());
    }

    /// Two different pictures at once, then silence: the second one falls
    /// inside the preview's rate limit, as the last frame of a slide change
    /// does.
    struct Burst(Option<FrameTx>);

    impl VideoSource for Burst {
        fn start(&mut self, out: FrameTx) -> Result<(), VideoError> {
            out.send(test_pattern(64, 36, 0));
            out.send(test_pattern(64, 36, 30));
            self.0 = Some(out);
            Ok(())
        }
    }

    fn burst() -> VideoInput {
        VideoInput {
            open: Box::new(|_| Ok((Box::new(Burst(None)), 64, 36))),
            fps: 15,
            kbps: 500,
        }
    }

    /// The bytes of a screen preview, which the CPU shrinks on every platform.
    fn bgra(frame: VideoFrame) -> Vec<u8> {
        match frame.pixels {
            FramePixels::Bgra(bytes) => bytes,
            #[cfg(target_os = "macos")]
            FramePixels::Surface(_) => panic!("a screen preview is BGRA"),
        }
    }

    fn next_preview(frames: &VideoFrames, key: &TileKey, limit: Duration) -> Option<VideoFrame> {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            if let Some(f) = frames.take(key) {
                return Some(f);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    #[test]
    fn a_still_screen_sends_its_trailing_preview() {
        let frames = Arc::new(VideoFrames::default());
        let key = TileKey::own_screen();
        frames.set_visible(&key, true);
        let sender = VideoSender::start(
            burst(),
            Arc::new(FakeCodecs),
            Some((frames.clone(), key.clone())),
            Box::new(|_| {}),
        )
        .expect("sender starts");
        let newest = test_pattern(64, 36, 30).to_bgra_step(1).data;
        let mut shown = None;
        while let Some(f) = next_preview(&frames, &key, Duration::from_millis(600)) {
            shown = Some(f);
        }
        assert_eq!(
            bgra(shown.expect("a preview")),
            newest,
            "the preview ends on the last picture"
        );
        assert!(sender.stop_within(Duration::from_secs(2)));
    }

    #[test]
    fn a_still_screen_is_previewed_again_when_the_tile_is_shown_again() {
        let frames = Arc::new(VideoFrames::default());
        let key = TileKey::own_screen();
        frames.set_visible(&key, true);
        let sender = VideoSender::start(
            crate::video::source::StillSource::input(64, 36),
            Arc::new(FakeCodecs),
            Some((frames.clone(), key.clone())),
            Box::new(|_| {}),
        )
        .expect("sender starts");
        next_preview(&frames, &key, Duration::from_secs(2)).expect("the first preview");

        // Someone else's share ends, or the call window opens again.
        frames.set_visible(&key, false);
        std::thread::sleep(Duration::from_millis(250));
        frames.set_visible(&key, true);
        frames.repaint(&key);
        next_preview(&frames, &key, Duration::from_secs(2)).expect("shown again");

        // Another view takes the visible tile over (the inline stage).
        frames.repaint(&key);
        next_preview(&frames, &key, Duration::from_secs(2)).expect("handed over");
        assert!(
            next_preview(&frames, &key, Duration::from_millis(500)).is_none(),
            "once per request"
        );
        assert!(sender.stop_within(Duration::from_secs(2)));
    }

    #[test]
    fn a_preview_fills_the_self_view_and_encodes_nothing() {
        let frames = Arc::new(VideoFrames::default());
        frames.set_visible(&TileKey::own(), true);
        let (tx, rx) = mpsc::sync_channel(64);
        let preview = VideoSender::preview(
            VideoInput::test_pattern(64, 36, 15),
            frames.clone(),
            Box::new(move |event| {
                let _ = tx.try_send(event);
            }),
        )
        .expect("preview starts");
        assert!(matches!(
            wait_for(
                &rx,
                |e| matches!(e, SenderEvent::Started { .. }),
                Duration::from_secs(2)
            ),
            Some(SenderEvent::Started {
                width: 64,
                height: 36
            })
        ));
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut shown = None;
        while Instant::now() < deadline && shown.is_none() {
            shown = frames.take(&TileKey::own());
            std::thread::sleep(Duration::from_millis(10));
        }
        let shown = shown.expect("a self-view frame");
        assert_eq!((shown.width, shown.height), (64, 36));
        assert!(preview.stop_within(Duration::from_secs(2)));
        assert!(
            !rx.try_iter()
                .any(|e| matches!(e, SenderEvent::Frame(_) | SenderEvent::Failed(_))),
            "a preview sends no encoded frame and does not fail"
        );
    }

    #[test]
    fn a_camera_is_found_by_its_name_else_the_default_opens() {
        let cams = [
            capture::CameraDevice {
                id: "built-in".into(),
                name: "FaceTime HD Camera".into(),
            },
            capture::CameraDevice {
                id: "usb-1".into(),
                name: "USB Camera".into(),
            },
        ];
        assert_eq!(
            camera_id_for(Some("USB Camera"), &cams).as_deref(),
            Some("usb-1")
        );
        assert_eq!(camera_id_for(Some("Unplugged"), &cams), None);
        assert_eq!(camera_id_for(None, &cams), None);
    }

    #[test]
    fn a_failing_open_reports_failed_and_ends_the_thread() {
        let (tx, rx) = mpsc::sync_channel(8);
        let sender = VideoSender::start(
            VideoInput {
                open: Box::new(|_| Err(VideoError::Source("no camera".into()))),
                fps: 15,
                kbps: 600,
            },
            Arc::new(FakeCodecs),
            None,
            Box::new(move |event| {
                let _ = tx.try_send(event);
            }),
        )
        .expect("start returns at once");
        let event = wait_for(
            &rx,
            |e| matches!(e, SenderEvent::Failed(_)),
            Duration::from_secs(2),
        )
        .expect("failed");
        assert!(matches!(event, SenderEvent::Failed(VideoError::Source(_))));
        assert!(sender.stop_within(Duration::from_secs(2)));
    }

    #[test]
    fn stopping_returns_promptly() {
        let (tx, _rx) = mpsc::sync_channel(64);
        let sender = VideoSender::start(
            VideoInput::test_pattern(64, 36, 5),
            Arc::new(FakeCodecs),
            None,
            Box::new(move |event| {
                let _ = tx.try_send(event);
            }),
        )
        .expect("sender starts");
        let started = Instant::now();
        assert!(sender.stop_within(Duration::from_secs(2)));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    /// A codec backend whose encoder sleeps, so the capture queue fills.
    struct SlowCodecs;

    struct SlowEncoder(Box<dyn super::super::codec::VideoEncoder>);

    impl super::super::codec::VideoEncoder for SlowEncoder {
        fn encode(
            &mut self,
            frame: &I420Frame,
            timestamp_us: u64,
            keyframe: bool,
        ) -> Result<Option<EncodedVideo>, VideoError> {
            std::thread::sleep(Duration::from_millis(15));
            self.0.encode(frame, timestamp_us, keyframe)
        }

        fn set_bitrate_kbps(&mut self, kbps: u32) -> Result<(), VideoError> {
            self.0.set_bitrate_kbps(kbps)
        }
    }

    impl VideoCodecs for SlowCodecs {
        fn encoder(
            &self,
            settings: EncoderSettings,
        ) -> Result<Box<dyn super::super::codec::VideoEncoder>, VideoError> {
            Ok(Box::new(SlowEncoder(FakeCodecs.encoder(settings)?)))
        }

        fn decoder(&self) -> Result<Box<dyn super::super::codec::VideoDecoder>, VideoError> {
            FakeCodecs.decoder()
        }
    }

    /// A source that pushes frames as fast as it can and remembers the
    /// deepest the queue ever got.
    struct FloodSource {
        maximum: Arc<AtomicUsize>,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl VideoSource for FloodSource {
        fn start(&mut self, out: FrameTx) -> Result<(), VideoError> {
            let maximum = self.maximum.clone();
            let stop = self.stop.clone();
            self.thread = Some(
                std::thread::Builder::new()
                    .name("flood-source".into())
                    .spawn(move || {
                        let mut index = 0u64;
                        while !stop.load(Ordering::Relaxed) {
                            if !out.send(crate::video::test_pattern(64, 36, index)) {
                                break;
                            }
                            let depth = out.depth();
                            maximum.fetch_max(depth, Ordering::Relaxed);
                            index = index.wrapping_add(1);
                        }
                    })
                    .map_err(|e| VideoError::Thread(e.to_string()))?,
            );
            Ok(())
        }
    }

    impl Drop for FloodSource {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// Records whether `start` ran and signals when it is dropped.
    struct ProbeSource {
        started: Arc<AtomicBool>,
        dropped: mpsc::Sender<()>,
    }

    impl VideoSource for ProbeSource {
        fn start(&mut self, _out: FrameTx) -> Result<(), VideoError> {
            self.started.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    impl Drop for ProbeSource {
        fn drop(&mut self) {
            let _ = self.dropped.send(());
        }
    }

    #[test]
    fn a_sender_stopped_while_opening_never_starts_the_source() {
        let started = Arc::new(AtomicBool::new(false));
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let (dropped_tx, dropped_rx) = mpsc::channel::<()>();
        let (tx, rx) = mpsc::sync_channel(64);
        let opened_started = started.clone();
        let sender = VideoSender::start(
            VideoInput {
                open: Box::new(move |_| {
                    let _ = release_rx.recv();
                    let source = ProbeSource {
                        started: opened_started,
                        dropped: dropped_tx,
                    };
                    Ok((Box::new(source), 64, 36))
                }),
                fps: 15,
                kbps: 600,
            },
            Arc::new(FakeCodecs),
            None,
            Box::new(move |event| {
                let _ = tx.try_send(event);
            }),
        )
        .expect("sender starts");
        // The open is blocked, so the stop gives up and detaches the thread.
        assert!(!sender.stop_within(Duration::from_millis(50)));
        release_tx.send(()).expect("open is waiting");
        dropped_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the opened source is dropped");
        assert!(
            !started.load(Ordering::SeqCst),
            "the source must not start after a stop"
        );
        assert!(
            !std::iter::from_fn(|| rx.try_recv().ok())
                .any(|e| matches!(e, SenderEvent::Started { .. })),
            "no Started event after a stop"
        );
    }

    #[test]
    fn a_flooding_source_never_grows_the_queue_past_three() {
        let maximum = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let opened_maximum = maximum.clone();
        let opened_stop = stop.clone();
        let (tx, rx) = mpsc::sync_channel(64);
        let sender = VideoSender::start(
            VideoInput {
                open: Box::new(move |_| {
                    let source = FloodSource {
                        maximum: opened_maximum.clone(),
                        stop: opened_stop.clone(),
                        thread: None,
                    };
                    Ok((Box::new(source), 64, 36))
                }),
                fps: 15,
                kbps: 600,
            },
            Arc::new(SlowCodecs),
            None,
            Box::new(move |event| {
                let _ = tx.try_send(event);
            }),
        )
        .expect("sender starts");
        wait_for(
            &rx,
            |e| matches!(e, SenderEvent::Frame(_)),
            Duration::from_secs(2),
        )
        .expect("a frame");
        std::thread::sleep(Duration::from_millis(300));
        assert!(sender.stop_within(Duration::from_secs(2)));
        let maximum = maximum.load(Ordering::Relaxed);
        assert!(maximum > 0, "the flood did not outrun the encoder");
        assert!(maximum <= SOURCE_QUEUE, "queue grew to {maximum}");
    }

    #[test]
    fn sender_and_receiver_loop_end_to_end() {
        let frames = Arc::new(VideoFrames::default());
        let key = kind_key();
        frames.set_visible(&key, true);
        let receiver = crate::video::VideoReceiver::start(
            Arc::new(FakeCodecs),
            frames.clone(),
            Box::new(|_| {}),
        )
        .expect("receiver starts");
        let (tx, rx) = mpsc::sync_channel(64);
        let sender = VideoSender::start(
            VideoInput::test_pattern(320, 180, 15),
            Arc::new(FakeCodecs),
            None,
            Box::new(move |event| {
                let _ = tx.try_send(event);
            }),
        )
        .expect("sender starts");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut pushed = 0usize;
        let mut got = None;
        while Instant::now() < deadline && got.is_none() {
            if let Ok(SenderEvent::Frame(frame)) = rx.recv_timeout(Duration::from_millis(100)) {
                receiver.push(&key, frame.data, true);
                pushed += 1;
            }
            got = frames.take(&key);
        }
        let got = got.unwrap_or_else(|| panic!("no decoded frame after {pushed} pushes"));
        assert_eq!((got.width, got.height), (320, 180));
        assert!(sender.stop_within(Duration::from_secs(2)));
        assert!(receiver.stop_within(Duration::from_secs(2)));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn sender_and_receiver_loop_with_video_toolbox() {
        let Some(codecs) = crate::video::system_codecs(std::path::Path::new(""), false) else {
            panic!("macOS has a system codec");
        };
        let frames = Arc::new(VideoFrames::default());
        let key = kind_key();
        frames.set_visible(&key, true);
        let receiver =
            crate::video::VideoReceiver::start(codecs.clone(), frames.clone(), Box::new(|_| {}))
                .expect("receiver starts");
        let (tx, rx) = mpsc::sync_channel(64);
        let sender = VideoSender::start(
            VideoInput::test_pattern(320, 180, 15),
            codecs,
            None,
            Box::new(move |event| {
                let _ = tx.try_send(event);
            }),
        )
        .expect("sender starts");
        // The first system encoder of a process can take tens of seconds
        // to come up inside a virtual machine; the loop ends on the first
        // decoded frame, so the long limit costs nothing elsewhere.
        let deadline = Instant::now() + Duration::from_secs(120);
        let mut got = None;
        while Instant::now() < deadline && got.is_none() {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(SenderEvent::Frame(frame)) => receiver.push(&key, frame.data, true),
                Ok(SenderEvent::Failed(e)) => panic!("sender failed: {e:?}"),
                _ => {}
            }
            got = frames.take(&key);
        }
        let got = got.unwrap_or_else(|| {
            panic!(
                "a decoded VideoToolbox frame; stats {:?} visible {:?}",
                receiver.stats(),
                frames.visible()
            )
        });
        assert_eq!((got.width, got.height), (320, 180));
        assert!(sender.stop_within(Duration::from_secs(2)));
        assert!(receiver.stop_within(Duration::from_secs(2)));
    }
}
