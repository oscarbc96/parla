//! Receiving every video stream on one thread: decode, convert to BGRA and
//! put the newest frame into the window's slot.
//!
//! The thread blocks on one wake-up channel. Pushed frames wait in a bounded
//! queue (64, drop-oldest); a full queue marks the stream as needing an IDR,
//! because the dropped frame left a gap. A hidden tile is not decoded at all
//! and its decoder is dropped; when it is shown again the stream waits for a
//! keyframe and asks for one (at most once per stream per second). There is
//! no timer: the rate limit is checked when a frame arrives. A decoded
//! picture over 1920x1088 pixels is dropped and counted as a decode error.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::VideoError;
use super::codec::{VideoCodecs, VideoDecoder};
use super::frame::I420Frame;
use super::h264;
use crate::frames::{MAX_TILES, TileKey, VideoFrame, VideoFrames};

/// Received frames waiting for the decoder; the oldest goes first.
const RECEIVE_QUEUE: usize = 64;
/// Messages processed per wake, so a flood cannot starve stop.
const MAX_FRAMES_PER_WAKE: usize = 64;
/// A keyframe is asked for at most this often per stream.
const KEYFRAME_INTERVAL: Duration = Duration::from_secs(1);

/// The largest decoded picture that is converted and shown (1080p as H.264
/// codes it, in whole macroblocks). The conversion costs four bytes and one
/// loop pass per pixel, per frame, per tile; a larger picture is dropped.
const MAX_DECODED_PIXELS: u64 = 1920 * 1088;

/// The receiver thread's keyframe request callback.
type KeyframeRequest = Box<dyn FnMut(&TileKey) + Send>;
/// How long dropping a receiver waits for its thread.
const STOP_WITHIN: Duration = Duration::from_secs(1);

/// Counters for logs and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReceiverStats {
    pub frames_decoded: u64,
    pub decode_errors: u64,
    pub keyframes_requested: u64,
    pub frames_dropped: u64,
    /// Decoders alive now (at most [`MAX_TILES`]).
    pub streams: u64,
}

#[derive(Default)]
struct Stats {
    frames_decoded: AtomicU64,
    decode_errors: AtomicU64,
    keyframes_requested: AtomicU64,
    frames_dropped: AtomicU64,
    streams: AtomicU64,
}

enum Message {
    Frame {
        key: TileKey,
        annexb: Vec<u8>,
        contiguous: bool,
    },
    Reset(TileKey),
}

/// The thread's wake-up, shared with every pusher.
#[derive(Clone)]
struct Wake {
    tx: SyncSender<()>,
    pending: Arc<AtomicBool>,
}

impl Wake {
    fn wake(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) {
            match self.tx.try_send(()) {
                Ok(()) => {}
                // One wake-up is already queued.
                Err(TrySendError::Full(_)) => self.pending.store(false, Ordering::Release),
                Err(TrySendError::Disconnected(_)) => {}
            }
        }
    }
}

struct Shared {
    queue: Mutex<VecDeque<Message>>,
    /// Streams whose oldest queued frame was dropped (a gap).
    gaps: Mutex<HashSet<TileKey>>,
    stop: AtomicBool,
    frames: Arc<VideoFrames>,
    need_keyframe: Mutex<KeyframeRequest>,
    stats: Stats,
    wake: Wake,
}

impl Shared {
    fn ask_for_keyframe(&self, key: &TileKey) {
        let mut callback = self
            .need_keyframe
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        (*callback)(key);
    }

    fn enqueue(&self, message: Message) {
        {
            let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
            // A reset per key is enough: an identical one already queued is
            // not queued again.
            if let Message::Reset(key) = &message
                && queue
                    .iter()
                    .any(|m| matches!(m, Message::Reset(k) if k == key))
            {
                drop(queue);
                self.wake.wake();
                return;
            }
            while queue.len() >= RECEIVE_QUEUE {
                // A reset must never be lost to a full queue: drop the oldest
                // frame instead, so a reused key still gets a fresh decoder.
                let Some(index) = queue.iter().position(|m| !matches!(m, Message::Reset(_))) else {
                    break;
                };
                let Some(old) = queue.remove(index) else {
                    break;
                };
                if let Message::Frame { key, .. } = old {
                    self.stats.frames_dropped.fetch_add(1, Ordering::Relaxed);
                    self.gaps
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert(key);
                }
            }
            queue.push_back(message);
        }
        self.wake.wake();
    }

    fn pop(&self) -> Option<Message> {
        self.queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
    }

    fn queue_is_empty(&self) -> bool {
        self.queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
    }
}

/// Receives every incoming stream on one thread.
pub struct VideoReceiver {
    shared: Arc<Shared>,
    exited: Option<Receiver<()>>,
    thread: Option<JoinHandle<()>>,
}

impl VideoReceiver {
    /// `need_keyframe` runs on the receiver thread when a stream cannot be decoded until its next keyframe (first frame is a delta,
    /// a decode error, a gap); at most once per stream per second. Must not block.
    pub fn start(
        codecs: Arc<dyn VideoCodecs>,
        frames: Arc<VideoFrames>,
        need_keyframe: Box<dyn FnMut(&TileKey) + Send>,
    ) -> Result<Self, VideoError> {
        let (tx, rx) = mpsc::sync_channel::<()>(1);
        let wake = Wake {
            tx,
            pending: Arc::new(AtomicBool::new(false)),
        };
        let (exit_tx, exit_rx) = mpsc::sync_channel::<()>(1);
        let shared = Arc::new(Shared {
            queue: Mutex::new(VecDeque::new()),
            gaps: Mutex::new(HashSet::new()),
            stop: AtomicBool::new(false),
            frames,
            need_keyframe: Mutex::new(need_keyframe),
            stats: Stats::default(),
            wake: wake.clone(),
        });
        let thread_shared = shared.clone();
        let thread_wake = wake;
        let thread = std::thread::Builder::new()
            .name("video-receiver".into())
            .spawn(move || {
                run_receiver(codecs, thread_shared, thread_wake, rx);
                let _ = exit_tx.try_send(());
            })
            .map_err(|e| VideoError::Thread(e.to_string()))?;
        Ok(Self {
            shared,
            exited: Some(exit_rx),
            thread: Some(thread),
        })
    }

    /// One whole Annex B frame of `key`'s stream. `contiguous == false` means frames were lost before this one.
    /// Never blocks: a full queue drops the oldest frame of that push and marks the stream as needing a keyframe.
    pub fn push(&self, key: &TileKey, annexb: Vec<u8>, contiguous: bool) {
        self.shared.enqueue(Message::Frame {
            key: key.clone(),
            annexb,
            contiguous,
        });
    }

    /// The stream ended or changed: drop its decoder (the next frame starts fresh and waits for a keyframe).
    pub fn reset(&self, key: &TileKey) {
        self.shared.enqueue(Message::Reset(key.clone()));
    }

    /// A snapshot of the counters.
    pub fn stats(&self) -> ReceiverStats {
        let s = &self.shared.stats;
        ReceiverStats {
            frames_decoded: s.frames_decoded.load(Ordering::Relaxed),
            decode_errors: s.decode_errors.load(Ordering::Relaxed),
            keyframes_requested: s.keyframes_requested.load(Ordering::Relaxed),
            frames_dropped: s.frames_dropped.load(Ordering::Relaxed),
            streams: s.streams.load(Ordering::Relaxed),
        }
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
        self.shared.stop.store(true, Ordering::Release);
        self.shared.wake.wake();
        let exited = match self.exited.take() {
            Some(rx) => !matches!(rx.recv_timeout(limit), Err(mpsc::RecvTimeoutError::Timeout)),
            None => true,
        };
        if exited {
            let _ = thread.join();
        } else {
            tracing::warn!("video receiver did not stop within {limit:?}");
        }
        exited
    }
}

impl Drop for VideoReceiver {
    fn drop(&mut self) {
        self.shutdown(STOP_WITHIN);
    }
}

struct Stream {
    decoder: Box<dyn VideoDecoder>,
    /// Wait for a self-contained keyframe before decoding again.
    needs_keyframe: bool,
    last_request: Option<Instant>,
}

struct Worker {
    shared: Arc<Shared>,
    streams: HashMap<TileKey, Stream>,
    codecs: Arc<dyn VideoCodecs>,
}

impl Worker {
    fn stat(&self) -> &Stats {
        &self.shared.stats
    }

    fn update_stream_count(&self) {
        self.stat()
            .streams
            .store(self.streams.len() as u64, Ordering::Relaxed);
    }

    fn ask_for_keyframe(&mut self, key: &TileKey) {
        let now = Instant::now();
        let Some(stream) = self.streams.get_mut(key) else {
            return;
        };
        let due = stream
            .last_request
            .is_none_or(|last| now.duration_since(last) >= KEYFRAME_INTERVAL);
        if !due {
            return;
        }
        stream.last_request = Some(now);
        self.stat()
            .keyframes_requested
            .fetch_add(1, Ordering::Relaxed);
        self.shared.ask_for_keyframe(key);
    }

    fn reset(&mut self, key: &TileKey) {
        if self.streams.remove(key).is_some() {
            self.update_stream_count();
        }
        self.shared
            .gaps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(key);
    }

    fn frame(&mut self, key: TileKey, annexb: Vec<u8>, contiguous: bool) {
        if !self.shared.frames.wants(&key) {
            if self.streams.remove(&key).is_some() {
                self.update_stream_count();
            }
            self.stat().frames_dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let was_gap = self
            .shared
            .gaps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&key);
        if !self.streams.contains_key(&key) {
            if self.streams.len() >= MAX_TILES {
                self.stat().frames_dropped.fetch_add(1, Ordering::Relaxed);
                return;
            }
            match self.codecs.decoder() {
                Ok(decoder) => {
                    // A fresh stream (or one just shown again) starts at a
                    // keyframe, whatever its first frame turns out to be.
                    self.streams.insert(
                        key.clone(),
                        Stream {
                            decoder,
                            needs_keyframe: true,
                            last_request: None,
                        },
                    );
                    self.update_stream_count();
                }
                Err(_) => {
                    self.stat().decode_errors.fetch_add(1, Ordering::Relaxed);
                    self.stat().frames_dropped.fetch_add(1, Ordering::Relaxed);
                    return;
                }
            }
        }

        let keyframe = h264::is_keyframe(&annexb);
        let mut request = false;
        let mut dropped = false;
        let mut failed = false;
        let mut decoded: Option<I420Frame> = None;
        if let Some(stream) = self.streams.get_mut(&key) {
            if (was_gap || !contiguous) && !keyframe {
                stream.needs_keyframe = true;
            }
            if stream.needs_keyframe {
                if keyframe {
                    stream.needs_keyframe = false;
                } else {
                    dropped = true;
                    request = true;
                }
            }
            if !dropped {
                match stream.decoder.decode(&annexb) {
                    Ok(Some(frame))
                        if u64::from(frame.width) * u64::from(frame.height)
                            > MAX_DECODED_PIXELS =>
                    {
                        // Too large to convert and paint: not shown, and
                        // the deltas that follow are not decoded.
                        failed = true;
                        stream.needs_keyframe = true;
                    }
                    Ok(Some(frame)) => decoded = Some(frame),
                    Ok(None) => {
                        // A keyframe that produced nothing (for example a
                        // missing parameter set) still needs another try.
                        if keyframe {
                            stream.needs_keyframe = true;
                            request = true;
                        }
                    }
                    Err(_) => {
                        failed = true;
                        stream.needs_keyframe = true;
                        request = true;
                    }
                }
            }
        }
        if failed {
            self.stat().decode_errors.fetch_add(1, Ordering::Relaxed);
        }
        if dropped {
            self.stat().frames_dropped.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(frame) = decoded {
            let bgra = frame.to_bgra();
            self.shared.frames.put(
                &key,
                VideoFrame {
                    width: bgra.width,
                    height: bgra.height,
                    bgra: bgra.data,
                },
            );
            self.stat().frames_decoded.fetch_add(1, Ordering::Relaxed);
        }
        if request {
            self.ask_for_keyframe(&key);
        }
    }

    fn message(&mut self, message: Message) {
        match message {
            Message::Frame {
                key,
                annexb,
                contiguous,
            } => self.frame(key, annexb, contiguous),
            Message::Reset(key) => self.reset(&key),
        }
    }
}

fn run_receiver(codecs: Arc<dyn VideoCodecs>, shared: Arc<Shared>, wake: Wake, rx: Receiver<()>) {
    let mut worker = Worker {
        shared,
        streams: HashMap::new(),
        codecs,
    };
    while let Ok(()) = rx.recv() {
        wake.pending.store(false, Ordering::Release);
        for _ in 0..MAX_FRAMES_PER_WAKE {
            let Some(message) = worker.shared.pop() else {
                break;
            };
            worker.message(message);
            if worker.shared.stop.load(Ordering::Acquire) {
                break;
            }
        }
        if worker.shared.stop.load(Ordering::Acquire) {
            break;
        }
        // A backlog re-arms the wake-up rather than spinning.
        if !worker.shared.queue_is_empty() {
            wake.wake();
        }
    }
    worker.streams.clear();
    worker.update_stream_count();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::VideoKind;
    use crate::video::codec::FakeCodecs;
    use crate::video::test_pattern;

    fn key_for(user: &str) -> TileKey {
        TileKey::new(user, VideoKind::Camera)
    }

    /// A keyframe followed by deltas, as one stream sends them.
    fn stream(width: u32, height: u32, count: usize) -> Vec<Vec<u8>> {
        let mut encoder = FakeCodecs
            .encoder(crate::video::EncoderSettings {
                width,
                height,
                fps: 15,
                bitrate_kbps: 600,
            })
            .unwrap();
        (0..count)
            .map(|i| {
                encoder
                    .encode(
                        &test_pattern(width, height, i as u64),
                        i as u64 * 33_333,
                        i == 0,
                    )
                    .unwrap()
                    .unwrap()
                    .data
            })
            .collect()
    }

    struct Harness {
        frames: Arc<VideoFrames>,
        requests: Arc<Mutex<Vec<TileKey>>>,
        receiver: VideoReceiver,
        key: TileKey,
    }

    impl Harness {
        fn new() -> Self {
            Self::with_key(key_for("u_bob"))
        }

        fn with_key(key: TileKey) -> Self {
            Self::with_codecs(key, Arc::new(FakeCodecs))
        }

        fn with_codecs(key: TileKey, codecs: Arc<dyn VideoCodecs>) -> Self {
            let frames = Arc::new(VideoFrames::default());
            let requests = Arc::new(Mutex::new(Vec::new()));
            let seen = requests.clone();
            let receiver = VideoReceiver::start(
                codecs,
                frames.clone(),
                Box::new(move |key| {
                    if let Ok(mut seen) = seen.lock() {
                        seen.push(key.clone());
                    }
                }),
            )
            .unwrap();
            Self {
                frames,
                requests,
                receiver,
                key,
            }
        }

        fn visible(&self) {
            self.frames.set_visible(&self.key, true);
        }

        fn requests(&self) -> usize {
            self.requests.lock().unwrap().len()
        }

        fn wait(&self, mut done: impl FnMut() -> bool) {
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if done() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("condition not reached");
        }
    }

    #[test]
    fn a_visible_tile_decodes_frames_of_the_right_size() {
        let h = Harness::new();
        h.visible();
        for data in stream(320, 180, 4) {
            h.receiver.push(&h.key, data, true);
        }
        h.wait(|| h.receiver.stats().frames_decoded == 4);
        assert!(h.frames.take(&h.key).is_some());
        let stats = h.receiver.stats();
        assert_eq!(stats.frames_decoded, 4);
        assert_eq!(stats.decode_errors, 0);
        assert_eq!(stats.streams, 1);
        assert_eq!(stats.keyframes_requested, 0);
    }

    /// Codecs whose decoder answers every frame with one of a fixed size.
    struct SizedCodecs {
        width: u32,
        height: u32,
    }

    struct SizedDecoder {
        width: u32,
        height: u32,
        calls: Arc<AtomicU64>,
    }

    impl VideoDecoder for SizedDecoder {
        fn decode(&mut self, _annexb: &[u8]) -> Result<Option<I420Frame>, VideoError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            let len = (self.width as usize * self.height as usize * 3) / 2;
            I420Frame::new(self.width, self.height, 0, vec![128; len]).map(Some)
        }
    }

    fn sized_codecs(width: u32, height: u32) -> (Arc<dyn VideoCodecs>, Arc<AtomicU64>) {
        struct Codecs(SizedCodecs, Arc<AtomicU64>);
        impl VideoCodecs for Codecs {
            fn encoder(
                &self,
                settings: crate::video::EncoderSettings,
            ) -> Result<Box<dyn crate::video::VideoEncoder>, VideoError> {
                FakeCodecs.encoder(settings)
            }
            fn decoder(&self) -> Result<Box<dyn VideoDecoder>, VideoError> {
                Ok(Box::new(SizedDecoder {
                    width: self.0.width,
                    height: self.0.height,
                    calls: self.1.clone(),
                }))
            }
        }
        let calls = Arc::new(AtomicU64::new(0));
        (
            Arc::new(Codecs(SizedCodecs { width, height }, calls.clone())),
            calls,
        )
    }

    #[test]
    fn a_decoded_frame_over_the_size_cap_is_dropped_as_a_decode_error() {
        let (codecs, calls) = sized_codecs(4096, 2304);
        let h = Harness::with_codecs(key_for("u_bob"), codecs);
        h.visible();
        let frames = stream(64, 36, 2);
        h.receiver.push(&h.key, frames[0].clone(), true);
        h.wait(|| calls.load(Ordering::Relaxed) == 1);
        h.wait(|| h.receiver.stats().decode_errors == 1);
        let stats = h.receiver.stats();
        assert_eq!(stats.frames_decoded, 0);
        assert_eq!(stats.decode_errors, 1);
        assert_eq!(h.frames.take(&h.key), None);

        // The stream waits for a keyframe: a delta is not decoded.
        h.receiver.push(&h.key, frames[1].clone(), true);
        h.wait(|| h.receiver.stats().frames_dropped == 1);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(h.receiver.stats().frames_decoded, 0);
        assert_eq!(h.frames.take(&h.key), None);
    }

    #[test]
    fn a_decoded_frame_at_the_size_cap_is_shown() {
        let (codecs, _calls) = sized_codecs(1920, 1088);
        let h = Harness::with_codecs(key_for("u_bob"), codecs);
        h.visible();
        h.receiver.push(&h.key, stream(64, 36, 1).remove(0), true);
        h.wait(|| h.receiver.stats().frames_decoded == 1);
        assert_eq!(h.receiver.stats().decode_errors, 0);
        assert!(h.frames.take(&h.key).is_some());
    }

    #[test]
    fn a_hidden_tile_decodes_nothing_and_asks_when_shown() {
        let h = Harness::new();
        let frames = stream(64, 36, 3);
        for data in frames {
            h.receiver.push(&h.key, data, true);
        }
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(h.receiver.stats().frames_decoded, 0);
        assert_eq!(h.receiver.stats().streams, 0);
        assert_eq!(h.receiver.stats().frames_dropped, 3);

        h.visible();
        let delta = stream(64, 36, 2).remove(1);
        h.receiver.push(&h.key, delta, true);
        h.wait(|| h.requests() == 1);
        assert_eq!(h.receiver.stats().frames_decoded, 0);

        // The next keyframe is shown.
        let keyframe = stream(64, 36, 1).remove(0);
        h.receiver.push(&h.key, keyframe, true);
        h.wait(|| h.frames.take(&h.key).is_some());
        assert_eq!(h.receiver.stats().frames_decoded, 1);
    }

    #[test]
    fn a_delta_first_asks_for_a_keyframe() {
        let h = Harness::new();
        h.visible();
        let delta = stream(64, 36, 2).remove(1);
        h.receiver.push(&h.key, delta, true);
        h.wait(|| h.requests() == 1);
        assert_eq!(h.receiver.stats().frames_decoded, 0);
        assert_eq!(h.frames.take(&h.key), None);
    }

    #[test]
    fn a_non_contiguous_frame_asks_for_a_keyframe_and_shows_nothing() {
        let h = Harness::new();
        h.visible();
        let frames = stream(64, 36, 3);
        h.receiver.push(&h.key, frames[0].clone(), true);
        h.wait(|| h.frames.take(&h.key).is_some());
        assert_eq!(h.receiver.stats().frames_decoded, 1);

        h.receiver.push(&h.key, frames[1].clone(), false);
        h.wait(|| h.requests() == 1);
        assert_eq!(h.receiver.stats().frames_decoded, 1);
        h.receiver.push(&h.key, frames[2].clone(), true);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(
            h.receiver.stats().frames_decoded,
            1,
            "deltas wait for a keyframe"
        );

        let keyframe = stream(64, 36, 1).remove(0);
        h.receiver.push(&h.key, keyframe, true);
        h.wait(|| h.receiver.stats().frames_decoded == 2);
    }

    #[test]
    fn keyframe_requests_are_rate_limited() {
        let h = Harness::new();
        h.visible();
        // No keyframe: every delta waits, but the request happens once.
        let frames = stream(64, 36, 9);
        for data in frames.into_iter().skip(1) {
            h.receiver.push(&h.key, data, true);
        }
        h.wait(|| h.requests() >= 1);
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(
            h.requests(),
            1,
            "one request per stream per second, not one per frame"
        );
        assert_eq!(h.receiver.stats().keyframes_requested, 1);
    }

    #[test]
    fn reset_forgets_the_decoder() {
        let h = Harness::new();
        h.visible();
        let frames = stream(64, 36, 2);
        h.receiver.push(&h.key, frames[0].clone(), true);
        h.wait(|| h.frames.take(&h.key).is_some());
        assert_eq!(h.receiver.stats().streams, 1);

        h.receiver.reset(&h.key);
        h.wait(|| h.receiver.stats().streams == 0);

        h.receiver.push(&h.key, frames[1].clone(), true);
        h.wait(|| h.requests() == 1);
        assert_eq!(h.receiver.stats().frames_decoded, 1, "the delta waits");

        let keyframe = stream(64, 36, 1).remove(0);
        h.receiver.push(&h.key, keyframe, true);
        h.wait(|| h.receiver.stats().frames_decoded == 2);
    }

    #[test]
    fn the_number_of_decoders_is_bounded() {
        let h = Harness::new();
        for i in 0..MAX_TILES + 5 {
            h.frames.set_visible(&key_for(&format!("u{i}")), true);
        }
        for i in 0..MAX_TILES + 5 {
            let key = key_for(&format!("u{i}"));
            let keyframe = stream(64, 36, 1).remove(0);
            h.receiver.push(&key, keyframe, true);
        }
        h.wait(|| h.receiver.stats().streams == MAX_TILES as u64);
        std::thread::sleep(Duration::from_millis(100));
        let stats = h.receiver.stats();
        assert!(stats.streams <= MAX_TILES as u64, "{stats:?}");
        assert!(stats.frames_decoded <= MAX_TILES as u64, "{stats:?}");
    }

    #[test]
    fn a_reset_survives_a_full_queue() {
        let (tx, _rx) = mpsc::sync_channel::<()>(1);
        let shared = Arc::new(Shared {
            queue: Mutex::new(VecDeque::new()),
            gaps: Mutex::new(HashSet::new()),
            stop: AtomicBool::new(false),
            frames: Arc::new(VideoFrames::default()),
            need_keyframe: Mutex::new(Box::new(|_| {})),
            stats: Stats::default(),
            wake: Wake {
                tx,
                pending: Arc::new(AtomicBool::new(false)),
            },
        });
        let key = key_for("u_bob");
        let other = key_for("u_carol");
        shared.enqueue(Message::Reset(key.clone()));
        for _ in 0..RECEIVE_QUEUE {
            shared.enqueue(Message::Frame {
                key: other.clone(),
                annexb: vec![1],
                contiguous: true,
            });
        }
        let queue = shared.queue.lock().unwrap();
        assert_eq!(queue.len(), RECEIVE_QUEUE, "the queue stays bounded");
        assert!(
            queue
                .iter()
                .any(|m| matches!(m, Message::Reset(k) if k == &key)),
            "the reset survived the full queue"
        );
        drop(queue);
        // A second reset for the same key is coalesced, not queued again.
        shared.enqueue(Message::Reset(key));
        assert_eq!(shared.queue.lock().unwrap().len(), RECEIVE_QUEUE);
    }

    #[test]
    fn garbage_never_panics() {
        let h = Harness::new();
        h.visible();
        let keyframe = stream(64, 36, 1).remove(0);
        h.receiver.push(&h.key, keyframe, true);
        h.wait(|| h.receiver.stats().frames_decoded == 1);
        for garbage in [
            vec![0u8; 32],
            vec![0xff; 100],
            vec![0, 0, 0, 1, 0x65, 1, 2, 3],
            vec![0, 0, 0, 255, 1, 2, 3],
        ] {
            h.receiver.push(&h.key, garbage, true);
        }
        std::thread::sleep(Duration::from_millis(150));
        assert!(h.receiver.stats().decode_errors > 0);
        // The stream recovers on a keyframe.
        let keyframe = stream(64, 36, 1).remove(0);
        h.receiver.push(&h.key, keyframe, true);
        h.wait(|| h.receiver.stats().frames_decoded >= 2);
    }
}
