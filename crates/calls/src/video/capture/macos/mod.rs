//! macOS capture: AVFoundation for cameras, ScreenCaptureKit for screens.
//!
//! Threading: each source is configured on its open thread, then moved to
//! the video thread. The only calls made after that are `startRunning` /
//! `stopRunning` on the camera session's own serial queue and
//! `startCapture` / `stopCapture` on the stream (both asynchronous), plus
//! releasing the objects, which Apple documents as safe from any thread.
//! Frames arrive on a per-source serial dispatch queue and go through
//! [`FrameSlot::deliver`].

mod camera;
mod screen;

pub use camera::{Camera, list_cameras};
pub use screen::{Screen, shareable_content};

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBaseAddressOfPlane,
    CVPixelBufferGetBytesPerRow, CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight,
    CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPixelFormatType, CVPixelBufferGetPlaneCount,
    CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_32BGRA,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, kCVReturnSuccess,
};

use super::convert::{Range, bgra_to_i420, i420_len, nv12_to_i420};
use super::{CaptureEvent, CaptureEvents, Permission, clock_us};
use crate::video::{FrameTx, I420Frame, VideoError};

/// Moves an Objective-C object to another thread.
///
/// SAFETY (of every use): the wrapped objects are AVFoundation and
/// ScreenCaptureKit objects whose remaining calls (start/stop, release) are
/// documented thread-safe; nothing reads or mutates their configuration
/// after the open thread hands them over.
pub(super) struct Sendable<T>(T);

unsafe impl<T> Send for Sendable<T> {}

impl<T> Sendable<T> {
    /// Accessor so closures capture the whole wrapper (edition 2021 closures
    /// would otherwise capture the `!Send` field alone).
    fn get(&self) -> &T {
        &self.0
    }
}

/// Where the capture callback hands frames. Shared by the delegate object
/// (on the capture queue) and the source (on the video thread).
pub(super) struct FrameSlot {
    active: AtomicBool,
    tx: Mutex<Option<FrameTx>>,
    width: u32,
    height: u32,
    events: CaptureEvents,
    /// Frames the converter refused (wrong size or format).
    rejected: AtomicU64,
    /// Fallback clock for a sample without a valid timestamp.
    epoch: Instant,
}

impl FrameSlot {
    pub(super) fn new(width: u32, height: u32, events: CaptureEvents) -> Self {
        Self {
            active: AtomicBool::new(false),
            tx: Mutex::new(None),
            width,
            height,
            events,
            rejected: AtomicU64::new(0),
            epoch: Instant::now(),
        }
    }

    pub(super) fn attach(&self, tx: FrameTx) {
        *self.tx.lock().unwrap_or_else(PoisonError::into_inner) = Some(tx);
        self.active.store(true, Ordering::Release);
    }

    pub(super) fn detach(&self) {
        self.active.store(false, Ordering::Release);
        self.tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }

    pub(super) fn event(&self, event: CaptureEvent) {
        (self.events)(event);
    }

    /// Runs on the capture queue for every sample: converts to I420 into one
    /// new buffer and queues it. Never blocks beyond the slot's short mutex.
    pub(super) fn deliver(&self, sample: &CMSampleBuffer) {
        if !self.active.load(Ordering::Acquire) {
            return;
        }
        // SAFETY: a live sample buffer handed to the delegate for this call.
        let Some(image) = (unsafe { sample.image_buffer() }) else {
            // ScreenCaptureKit sends idle samples without pixels.
            return;
        };
        // SAFETY: as above; a CMTime is plain data.
        let pts = unsafe { sample.presentation_time_stamp() };
        let valid = pts.flags.contains(objc2_core_media::CMTimeFlags::Valid);
        let timestamp_us = valid
            .then(|| clock_us(pts.value, pts.timescale))
            .flatten()
            .unwrap_or_else(|| self.epoch.elapsed().as_micros() as u64);
        let mut data = vec![0u8; i420_len(self.width, self.height)];
        if convert_pixel_buffer(&image, self.width, self.height, &mut data).is_err() {
            self.rejected.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let Ok(frame) = I420Frame::new(self.width, self.height, timestamp_us, data) else {
            return;
        };
        if let Some(tx) = self
            .tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            // False once the pipeline is gone; the source is dropped next.
            let _ = tx.send(frame);
        }
    }
}

/// Unlocks a pixel buffer's base address when dropped.
struct Locked<'a>(&'a CVPixelBuffer);

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        // SAFETY: paired with the successful lock that made this guard.
        unsafe { CVPixelBufferUnlockBaseAddress(self.0, CVPixelBufferLockFlags::ReadOnly) };
    }
}

/// Converts a locked pixel buffer of a supported format (NV12 video or full
/// range, BGRA) into `out`, cropping to `width` x `height`.
fn convert_pixel_buffer(
    buffer: &CVPixelBuffer,
    width: u32,
    height: u32,
    out: &mut [u8],
) -> Result<(), VideoError> {
    if CVPixelBufferGetWidth(buffer) < width as usize
        || CVPixelBufferGetHeight(buffer) < height as usize
    {
        return Err(VideoError::Frame(
            "pixel buffer smaller than the stream".into(),
        ));
    }
    // SAFETY: a live pixel buffer; unlocked by `Locked` below.
    let locked = unsafe { CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) };
    if locked != kCVReturnSuccess {
        return Err(VideoError::Frame("pixel buffer lock failed".into()));
    }
    let _locked = Locked(buffer);
    let format = CVPixelBufferGetPixelFormatType(buffer);
    match format {
        f if f == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
            || f == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange =>
        {
            if CVPixelBufferGetPlaneCount(buffer) < 2 {
                return Err(VideoError::Frame("NV12 without two planes".into()));
            }
            let plane = |i: usize| -> Option<&[u8]> {
                let base = CVPixelBufferGetBaseAddressOfPlane(buffer, i) as *const u8;
                if base.is_null() {
                    return None;
                }
                let len = CVPixelBufferGetBytesPerRowOfPlane(buffer, i)
                    * CVPixelBufferGetHeightOfPlane(buffer, i);
                // SAFETY: the buffer is locked for reading until `_locked`
                // drops, and a plane spans bytes-per-row times its height.
                Some(unsafe { std::slice::from_raw_parts(base, len) })
            };
            let (Some(y), Some(uv)) = (plane(0), plane(1)) else {
                return Err(VideoError::Frame("NV12 plane missing".into()));
            };
            let range = if format == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange {
                Range::Full
            } else {
                Range::Video
            };
            nv12_to_i420(
                y,
                CVPixelBufferGetBytesPerRowOfPlane(buffer, 0),
                uv,
                CVPixelBufferGetBytesPerRowOfPlane(buffer, 1),
                width,
                height,
                range,
                out,
            )
        }
        f if f == kCVPixelFormatType_32BGRA => {
            let base = CVPixelBufferGetBaseAddress(buffer) as *const u8;
            if base.is_null() {
                return Err(VideoError::Frame("BGRA base address missing".into()));
            }
            let stride = CVPixelBufferGetBytesPerRow(buffer);
            // SAFETY: locked for reading; the image spans stride times height.
            let src = unsafe {
                std::slice::from_raw_parts(base, stride * CVPixelBufferGetHeight(buffer))
            };
            bgra_to_i420(src, stride, width, height, out)
        }
        other => Err(VideoError::Frame(format!(
            "unsupported pixel format {other:#010x}"
        ))),
    }
}

pub fn camera_permission() -> Permission {
    camera::permission()
}

pub async fn request_camera_permission() -> Permission {
    camera::request_permission().await
}

pub fn microphone_permission() -> Permission {
    camera::permission_for(camera::Media::Microphone)
}

pub async fn request_microphone_permission() -> Permission {
    camera::request_permission_for(camera::Media::Microphone).await
}

pub fn screen_permission() -> Permission {
    if objc2_core_graphics::CGPreflightScreenCaptureAccess() {
        Permission::Granted
    } else {
        Permission::Denied
    }
}

pub fn request_screen_permission() -> Permission {
    if objc2_core_graphics::CGRequestScreenCaptureAccess() {
        Permission::Granted
    } else {
        Permission::Denied
    }
}

/// The text of an `NSError`.
fn describe(error: &objc2_foundation::NSError) -> String {
    error.localizedDescription().to_string()
}
