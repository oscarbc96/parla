//! Capture sources and a deterministic synthetic pattern.
//!
//! [`capture`](super::capture) implements [`VideoSource`] with AVFoundation
//! for the camera and ScreenCaptureKit for a screen; both hand I420 frames to
//! [`FrameTx`]. The synthetic source here touches no device, so the video
//! threads' tests run anywhere.

use super::VideoError;
use super::frame::I420Frame;
use super::send::FrameTx;

/// A capture device or screen. Started on the video thread; stopped by
/// dropping it. Both camera and screen use this one trait, so the sender does
/// not care which it encodes.
pub trait VideoSource: Send {
    fn start(&mut self, out: FrameTx) -> Result<(), VideoError>;
}

/// The eight SMPTE-ish colour bars in limited-range BT.601 YUV.
const BARS: [(u8, u8, u8); 8] = [
    (235, 128, 128), // white
    (210, 16, 146),  // yellow
    (170, 166, 16),  // cyan
    (145, 54, 34),   // green
    (106, 202, 222), // magenta
    (81, 90, 240),   // red
    (41, 240, 110),  // blue
    (16, 128, 128),  // black
];

/// A deterministic test frame: eight colour bars with a white square that
/// moves one square-width per frame, so inter frames have real motion.
///
/// Dimensions must be positive and even; the same frame index always gives
/// the same bytes, so tests can compute expected PSNR.
pub fn test_pattern(width: u32, height: u32, frame_index: u64) -> I420Frame {
    assert!(
        width >= 2 && height >= 2 && width.is_multiple_of(2) && height.is_multiple_of(2),
        "test pattern needs positive even dimensions, got {width}x{height}"
    );
    let (w, h) = (width as usize, height as usize);
    let mut data = vec![0u8; w * h * 3 / 2];
    for row in 0..h {
        for col in 0..w {
            let (y, _, _) = BARS[col * BARS.len() / w];
            data[row * w + col] = y;
        }
    }
    let (u_start, v_start) = (w * h, w * h + w * h / 4);
    for row in 0..h / 2 {
        for col in 0..w / 2 {
            let (_, u, v) = BARS[(col * 2) * BARS.len() / w];
            data[u_start + row * (w / 2) + col] = u;
            data[v_start + row * (w / 2) + col] = v;
        }
    }
    // A white square, one quarter of the frame high, moving left to right and
    // starting over at the left edge.
    let side = (h / 4).max(2).min(w);
    let steps = (w - side) / side + 1;
    let left = ((frame_index % steps as u64) as usize) * side;
    let top = h / 2 - side / 2;
    for row in top..(top + side).min(h) {
        for col in left..(left + side).min(w) {
            data[row * w + col] = 235;
        }
    }
    let (u_start, v_start) = (w * h, w * h + w * h / 4);
    for row in (top / 2)..((top + side) / 2).min(h / 2) {
        for col in (left / 2)..((left + side) / 2).min(w / 2) {
            data[u_start + row * (w / 2) + col] = 128;
            data[v_start + row * (w / 2) + col] = 128;
        }
    }
    I420Frame::new(width, height, frame_index * 33_333, data).expect("valid pattern")
}

/// A synthetic source that feeds [`test_pattern`] at a steady frame rate.
///
/// This is the only source that owns a clock; a real camera or screen is
/// paced by its device. It stops when dropped (the sender drops the source on
/// its thread as it exits), so no timer outlives the sender.
pub struct SyntheticSource {
    width: u32,
    height: u32,
    fps: u32,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl SyntheticSource {
    pub fn new(width: u32, height: u32, fps: u32) -> Self {
        Self {
            width,
            height,
            fps: fps.max(1),
            stop: Default::default(),
            thread: None,
        }
    }
}

impl VideoSource for SyntheticSource {
    fn start(&mut self, out: FrameTx) -> Result<(), VideoError> {
        let (width, height, fps) = (self.width, self.height, self.fps);
        if width < 2 || height < 2 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            return Err(VideoError::Source(format!(
                "synthetic video needs positive even dimensions, got {width}x{height}"
            )));
        }
        let stop = self.stop.clone();
        self.thread = Some(
            std::thread::Builder::new()
                .name("parla-video-pattern".into())
                .spawn(move || {
                    let interval = std::time::Duration::from_secs_f64(1.0 / f64::from(fps));
                    let mut index = 0u64;
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        if !out.send(test_pattern(width, height, index)) {
                            break;
                        }
                        index = index.wrapping_add(1);
                        std::thread::sleep(interval);
                    }
                })
                .map_err(|e| VideoError::Source(e.to_string()))?,
        );
        Ok(())
    }
}

impl Drop for SyntheticSource {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A screen region nobody touches: one frame on start, then silence, the way
/// ScreenCaptureKit delivers a still picture.
#[cfg(test)]
pub(crate) struct StillSource {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) out: Option<FrameTx>,
}

#[cfg(test)]
impl StillSource {
    pub(crate) fn input(width: u32, height: u32) -> super::VideoInput {
        super::VideoInput {
            open: Box::new(move |_| {
                Ok((
                    Box::new(Self {
                        width,
                        height,
                        out: None,
                    }),
                    width,
                    height,
                ))
            }),
            fps: super::SCREEN_FPS,
            kbps: super::SCREEN_KBPS,
        }
    }
}

#[cfg(test)]
impl VideoSource for StillSource {
    fn start(&mut self, out: FrameTx) -> Result<(), VideoError> {
        out.send(test_pattern(self.width, self.height, 0));
        self.out = Some(out);
        Ok(())
    }
}
