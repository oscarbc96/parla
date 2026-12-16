use std::any::Any;
use std::sync::mpsc;
use std::thread::JoinHandle;

use super::*;
use crate::native::SAMPLE_RATE;
use crate::video::{EncoderSettings, FakeCodecs, VideoEncoder};

const WAIT: Duration = Duration::from_secs(10);

// ---------------------------------------------------------------- fakes

/// Pushes tone into the ring in 20 ms frames until dropped, as many as the
/// wall clock owes: a loaded machine delays the thread but it catches up, as
/// a hardware microphone would, so the audio never drifts behind the video's
/// capture timestamps (which are wall clock too).
struct Tone {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Tone {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn tone() -> OpenSource {
    Box::new(|feed: Feed| {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            let pcm: Vec<f32> = (0..FRAME_SAMPLES)
                .map(|i| ((i as f32) * 0.05).sin() * 0.5)
                .collect();
            let start = std::time::Instant::now();
            let mut pushed = 0u32;
            while !flag.load(Ordering::Relaxed) {
                while start.elapsed() >= Duration::from_millis(20) * pushed {
                    feed.push(&pcm);
                    pushed += 1;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        Ok(Box::new(Tone {
            stop,
            thread: Some(thread),
        }) as Box<dyn Any>)
    })
}

fn parts() -> Parts {
    Parts {
        codecs: Arc::new(FakeCodecs),
        permit: Box::new(|| Ok(())),
        open_audio: tone(),
    }
}

fn opts(dir: &Path) -> VideoClipOptions {
    VideoClipOptions::new(
        dir.join("clip.mp4"),
        ClipSource::Input(VideoInput::test_pattern(160, 90, 30)),
    )
}

/// Codecs whose encoder cannot be made.
struct NoCodecs;

impl VideoCodecs for NoCodecs {
    fn encoder(&self, _: EncoderSettings) -> Result<Box<dyn VideoEncoder>, VideoError> {
        Err(VideoError::Codec("no H.264".into()))
    }
    fn decoder(&self) -> Result<Box<dyn crate::video::VideoDecoder>, VideoError> {
        Err(VideoError::Unsupported("none".into()))
    }
}

fn dir_is_empty(dir: &Path) -> bool {
    std::fs::read_dir(dir).unwrap().next().is_none()
}

// ----------------------------------------------------------- mp4 reading

type Range = std::ops::Range<usize>;

fn be32(buf: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(buf[at..at + 4].try_into().unwrap())
}

fn walk(buf: &[u8], range: Range) -> Vec<([u8; 4], Range)> {
    let mut out = Vec::new();
    let mut pos = range.start;
    while pos < range.end {
        let mut size = be32(buf, pos) as usize;
        let kind: [u8; 4] = buf[pos + 4..pos + 8].try_into().unwrap();
        let mut head = 8;
        if size == 1 {
            size = u64::from_be_bytes(buf[pos + 8..pos + 16].try_into().unwrap()) as usize;
            head = 16;
        }
        assert!(size >= head && pos + size <= range.end, "box {kind:?}");
        out.push((kind, pos + head..pos + size));
        pos += size;
    }
    assert_eq!(pos, range.end, "boxes tile their parent");
    out
}

fn find(buf: &[u8], range: Range, kind: &[u8; 4]) -> Option<Range> {
    walk(buf, range)
        .into_iter()
        .find(|b| &b.0 == kind)
        .map(|b| b.1)
}

struct Mp4 {
    buf: Vec<u8>,
}

struct Track {
    /// Sample count.
    samples: usize,
    /// Per-sample durations in the media timescale.
    deltas: Vec<u32>,
    /// 1-based keyframe numbers (video only).
    sync: Vec<u32>,
    /// Empty-edit duration in ms before the media starts, 0 when none.
    lead_ms: u32,
}

impl Mp4 {
    fn read(path: &Path) -> Self {
        Self {
            buf: std::fs::read(path).unwrap(),
        }
    }

    fn top_level(&self) -> Vec<[u8; 4]> {
        walk(&self.buf, 0..self.buf.len())
            .into_iter()
            .map(|b| b.0)
            .collect()
    }

    fn tracks(&self) -> Vec<Track> {
        let buf = &self.buf;
        let moov = find(buf, 0..buf.len(), b"moov").unwrap();
        walk(buf, moov)
            .into_iter()
            .filter(|b| &b.0 == b"trak")
            .map(|(_, trak)| {
                let stbl = {
                    let mdia = find(buf, trak.clone(), b"mdia").unwrap();
                    let minf = find(buf, mdia, b"minf").unwrap();
                    find(buf, minf, b"stbl").unwrap()
                };
                let stsz = find(buf, stbl.clone(), b"stsz").unwrap();
                let samples = be32(buf, stsz.start + 8) as usize;
                let stts = find(buf, stbl.clone(), b"stts").unwrap();
                let runs = be32(buf, stts.start + 4) as usize;
                let mut deltas = Vec::new();
                for i in 0..runs {
                    let count = be32(buf, stts.start + 8 + i * 8);
                    let delta = be32(buf, stts.start + 12 + i * 8);
                    deltas.extend(std::iter::repeat_n(delta, count as usize));
                }
                let sync = find(buf, stbl, b"stss")
                    .map(|r| {
                        let n = be32(buf, r.start + 4) as usize;
                        (0..n).map(|i| be32(buf, r.start + 8 + i * 4)).collect()
                    })
                    .unwrap_or_default();
                let lead_ms = find(buf, trak.clone(), b"edts")
                    .and_then(|edts| find(buf, edts, b"elst"))
                    .map(|elst| {
                        let n = be32(buf, elst.start + 4) as usize;
                        let first_time = be32(buf, elst.start + 12) as i32;
                        if n > 1 && first_time == -1 {
                            be32(buf, elst.start + 8)
                        } else {
                            0
                        }
                    })
                    .unwrap_or(0);
                Track {
                    samples,
                    deltas,
                    sync,
                    lead_ms,
                }
            })
            .collect()
    }
}

impl Track {
    fn duration_ms(&self, timescale: u64) -> u64 {
        self.deltas.iter().map(|d| u64::from(*d)).sum::<u64>() * 1000 / timescale
    }
}

fn ms(d: Duration) -> u64 {
    d.as_millis() as u64
}

// --------------------------------------------------------------- the clip

#[test]
fn a_run_writes_a_faststart_mp4_with_both_tracks() {
    let dir = tempfile::tempdir().unwrap();
    let mut o = opts(dir.path());
    let (level_tx, level_rx) = mpsc::channel();
    o.on_level = Some(Box::new(move |l| {
        let _ = level_tx.send(l);
    }));
    let clip = VideoClip::start_with(o, parts()).expect("starts");
    // Levels arrive per 100 ms of audio: wait for two, no sleeping.
    let first = level_rx.recv_timeout(WAIT).unwrap();
    let second = level_rx.recv_timeout(WAIT).unwrap();
    assert!(second.elapsed_ms > first.elapsed_ms);
    assert!(clip.level() > 0.0, "the tone is audible");
    assert!(clip.elapsed() >= Duration::from_millis(100));
    assert_eq!(clip.size(), Some((160, 90)));
    assert!(clip.take_preview().is_some(), "a preview frame arrived");
    for _ in 0..8 {
        level_rx.recv_timeout(WAIT).unwrap();
    }
    let done = clip.stop().expect("stops");
    assert_eq!(done.path, dir.path().join("clip.mp4"));

    let mp4 = Mp4::read(&done.path);
    assert_eq!(mp4.top_level(), [*b"ftyp", *b"moov", *b"mdat"], "faststart");
    let tracks = mp4.tracks();
    assert_eq!(tracks.len(), 2);
    let (video, audio) = (&tracks[0], &tracks[1]);
    // A loaded runner paces the test pattern slowly: a few frames prove it.
    assert!(video.samples >= 3, "video samples {}", video.samples);
    assert!(audio.samples >= 40, "audio packets {}", audio.samples);
    assert_eq!(video.sync.first(), Some(&1), "keyframe at the start");
    assert!(video.deltas.iter().all(|d| *d > 0), "pts strictly increase");
    assert_eq!(video.lead_ms, 0, "both tracks start together");
    let v = video.duration_ms(90_000);
    let a = audio.duration_ms(48_000);
    // One clock: video never runs past the sound. A loaded runner may
    // deliver fewer fake camera frames, so the video can end early.
    assert!(
        v > 0 && v <= a + 250,
        "video {v} ms, audio {a} ms, one clock"
    );
    assert!(
        ms(done.duration).abs_diff(a) <= 40,
        "{:?} vs {a}",
        done.duration
    );
    assert!(
        dir_is_empty_but(dir.path(), "clip.mp4"),
        "no temp files left"
    );
}

fn dir_is_empty_but(dir: &Path, keep: &str) -> bool {
    std::fs::read_dir(dir)
        .unwrap()
        .all(|e| e.unwrap().file_name() == keep)
}

/// Codecs whose encoder reports every frame it makes (is it a keyframe?)
/// on a channel, so a test can follow the sender without sleeping.
struct Watched(Mutex<mpsc::Sender<bool>>);

struct WatchedEncoder(Box<dyn VideoEncoder>, mpsc::Sender<bool>);

impl VideoEncoder for WatchedEncoder {
    fn encode(
        &mut self,
        frame: &crate::video::I420Frame,
        timestamp_us: u64,
        keyframe: bool,
    ) -> Result<Option<EncodedVideo>, VideoError> {
        let out = self.0.encode(frame, timestamp_us, keyframe)?;
        if let Some(f) = &out {
            let _ = self.1.send(f.keyframe);
        }
        Ok(out)
    }
    fn set_bitrate_kbps(&mut self, kbps: u32) -> Result<(), VideoError> {
        self.0.set_bitrate_kbps(kbps)
    }
}

impl VideoCodecs for Watched {
    fn encoder(&self, settings: EncoderSettings) -> Result<Box<dyn VideoEncoder>, VideoError> {
        let tx = self.0.lock().unwrap().clone();
        Ok(Box::new(WatchedEncoder(FakeCodecs.encoder(settings)?, tx)))
    }
    fn decoder(&self) -> Result<Box<dyn crate::video::VideoDecoder>, VideoError> {
        FakeCodecs.decoder()
    }
}

#[test]
fn a_slow_writer_drops_frames_and_recovers_with_a_keyframe() {
    let dir = tempfile::tempdir().unwrap();
    let mut o = opts(dir.path());
    let (frame_tx, frame_rx) = mpsc::channel::<bool>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let mut stalled = false;
    // The writer thread stalls on the first level until the test lets go,
    // so the queue of 8 overflows however fast or slow the machine is.
    o.on_level = Some(Box::new(move |_| {
        if !stalled {
            stalled = true;
            release_rx.recv_timeout(WAIT).expect("released");
        }
    }));
    let mut p = parts();
    p.codecs = Arc::new(Watched(Mutex::new(frame_tx)));
    let clip = VideoClip::start_with(o, p).expect("starts");
    while clip.dropped_frames() == 0 {
        frame_rx.recv_timeout(WAIT).expect("frames keep coming");
    }
    // Only frames made after the writer is let go count.
    while frame_rx.try_recv().is_ok() {}
    release_tx.send(()).unwrap();
    while !frame_rx.recv_timeout(WAIT).expect("a recovery keyframe") {}
    for _ in 0..3 {
        frame_rx.recv_timeout(WAIT).expect("frames continue");
    }
    let done = clip.stop().expect("stops");
    let tracks = Mp4::read(&done.path).tracks();
    let video = &tracks[0];
    assert_eq!(video.sync.first(), Some(&1));
    assert!(
        video.sync.len() >= 2,
        "a recovery keyframe follows the gap: {:?}",
        video.sync
    );
    assert!(video.deltas.iter().all(|d| *d > 0));
}

#[test]
fn the_gate_drops_when_full_asks_for_a_keyframe_and_skips_deltas_until_it_comes() {
    let (tx, rx) = sync_channel::<Msg>(2);
    let key = KeyframeRequest::default();
    let cell = Arc::new(OnceLock::new());
    cell.set(key.clone()).ok();
    let shared = Arc::new(Shared {
        level_bits: AtomicU32::new(0),
        elapsed_ms: AtomicU64::new(0),
        drops: AtomicU64::new(0),
        dims: Mutex::new(None),
        failure: Mutex::new(None),
        preview: Arc::new(VideoFrames::default()),
    });
    let mut gate = Gate {
        tx,
        key: cell,
        shared: shared.clone(),
        need_key: false,
        last_key_us: None,
    };
    let frame = |keyframe: bool, ts: u64| EncodedVideo {
        data: vec![0],
        keyframe,
        timestamp_us: ts,
    };
    gate.offer(frame(true, 0));
    gate.offer(frame(false, 33_000));
    assert!(!key.take(), "nothing asked yet");
    gate.offer(frame(false, 66_000));
    assert_eq!(shared.drops.load(Ordering::Relaxed), 1, "queue was full");
    assert!(key.take(), "a keyframe was requested");
    // Room again, but a delta after the gap is useless.
    assert!(matches!(rx.recv().unwrap(), Msg::Video(f) if f.keyframe));
    assert!(matches!(rx.recv().unwrap(), Msg::Video(_)));
    gate.offer(frame(false, 99_000));
    assert_eq!(shared.drops.load(Ordering::Relaxed), 2);
    assert!(rx.try_recv().is_err(), "the delta was not queued");
    assert!(key.take());
    gate.offer(frame(true, 132_000));
    assert!(matches!(rx.recv().unwrap(), Msg::Video(f) if f.keyframe));
    // Two seconds after a keyframe, ask for the next one.
    gate.offer(frame(false, 132_000 + KEYFRAME_EVERY_US - 1));
    assert!(!key.take());
    gate.offer(frame(false, 132_000 + KEYFRAME_EVERY_US));
    assert!(key.take(), "periodic keyframe");
}

#[test]
fn cancel_removes_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let clip = VideoClip::start_with(opts(dir.path()), parts()).expect("starts");
    clip.cancel();
    assert!(dir_is_empty(dir.path()), "nothing left behind");
}

#[test]
fn dropping_a_clip_cancels_it() {
    let dir = tempfile::tempdir().unwrap();
    let clip = VideoClip::start_with(opts(dir.path()), parts()).expect("starts");
    drop(clip);
    // The writer thread removes the files on its own; wait for it by the
    // directory emptying, bounded by a deadline (no sleeping loop in code).
    let deadline = std::time::Instant::now() + WAIT;
    while !dir_is_empty(dir.path()) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(dir_is_empty(dir.path()));
}

#[test]
fn the_length_cap_finishes_the_file_by_itself() {
    let dir = tempfile::tempdir().unwrap();
    let mut o = opts(dir.path());
    o.max_duration = Duration::from_millis(600);
    let (end_tx, end_rx) = mpsc::channel();
    o.on_ended = Some(Box::new(move || {
        let _ = end_tx.send(());
    }));
    let clip = VideoClip::start_with(o, parts()).expect("starts");
    end_rx.recv_timeout(WAIT).expect("ended at the cap");
    let done = clip.stop().expect("the outcome is kept");
    let d = ms(done.duration);
    assert!((600..=640).contains(&d), "duration {d} ms");
    let tracks = Mp4::read(&done.path).tracks();
    assert_eq!(tracks.len(), 2);
    assert!(tracks[0].samples > 0 && tracks[1].samples > 0);
    assert_eq!(
        u64::from(SAMPLE_RATE) * 600 / 1000 / FRAME_SAMPLES as u64,
        30
    );
}

#[test]
fn errors_are_typed_and_leave_no_file() {
    let dir = tempfile::tempdir().unwrap();

    let mut p = parts();
    p.permit = Box::new(|| Err(ClipError::Denied));
    let r = VideoClip::start_with(opts(dir.path()), p);
    assert!(matches!(r, Err(VideoClipError::PermissionDenied)));

    let mut p = parts();
    p.open_audio = Box::new(|_| Err(ClipError::Device("no microphone".into())));
    let r = VideoClip::start_with(opts(dir.path()), p);
    assert!(matches!(r, Err(VideoClipError::NoDevice(_))));

    let mut p = parts();
    p.codecs = Arc::new(NoCodecs);
    let r = VideoClip::start_with(opts(dir.path()), p);
    assert!(matches!(r, Err(VideoClipError::EncoderUnavailable(_))));

    let mut o = opts(dir.path());
    o.source = ClipSource::Input(VideoInput {
        open: Box::new(|_| Err(VideoError::Source("no camera".into()))),
        fps: 30,
        kbps: 500,
    });
    let r = VideoClip::start_with(o, parts());
    assert!(matches!(r, Err(VideoClipError::NoDevice(_))));

    let mut o = opts(dir.path());
    o.source = ClipSource::Input(VideoInput {
        open: Box::new(|_| Err(VideoError::PermissionDenied("camera".into()))),
        fps: 30,
        kbps: 500,
    });
    let r = VideoClip::start_with(o, parts());
    assert!(matches!(r, Err(VideoClipError::PermissionDenied)));

    let mut o = opts(dir.path());
    o.path = dir.path().join("missing").join("clip.mp4");
    let r = VideoClip::start_with(o, parts());
    assert!(matches!(r, Err(VideoClipError::Io(_))));

    assert!(dir_is_empty(dir.path()));
}
