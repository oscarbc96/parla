//! Where a capture callback hands frames, and the frame-rate gate. Platform
//! neutral: macOS and Windows each deliver their own native frames into it.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use super::{CaptureEvent, CaptureEvents};
use crate::video::{FrameTx, I420Frame};

#[cfg_attr(
    not(any(target_os = "macos", windows, target_os = "linux")),
    allow(dead_code)
)]
/// Where the capture callback hands frames. Shared by the platform's
/// callback (on the capture queue or thread) and the source (on the video
/// thread).
pub(super) struct FrameSlot {
    active: AtomicBool,
    tx: Mutex<Option<FrameTx>>,
    // Read by the macOS and Windows callbacks; Linux sizes from the stream.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub(super) width: u32,
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub(super) height: u32,
    events: CaptureEvents,
    /// Frames the converter refused (wrong size or format).
    pub(super) rejected: AtomicU64,
    /// Fallback clock for a sample without a valid timestamp.
    pub(super) epoch: Instant,
}

#[cfg_attr(
    not(any(target_os = "macos", windows, target_os = "linux")),
    allow(dead_code)
)]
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

    /// True between `attach` and `detach`: frames are wanted.
    pub(super) fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub(super) fn event(&self, event: CaptureEvent) {
        (self.events)(event);
    }

    /// Queues a converted frame. Never blocks beyond the slot's short mutex.
    pub(super) fn send(&self, frame: I420Frame) {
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

/// Drops frames that come sooner than the target frame rate asks for, from
/// the capture timestamps alone (no timer).
pub struct FramePacer {
    /// A frame closer than this to the last delivered one is dropped:
    /// three quarters of the frame interval, so a source one step above the
    /// target rate (60 Hz for 30 fps) still alternates cleanly.
    min_gap_us: u64,
    last_us: Option<u64>,
}

impl FramePacer {
    pub fn new(fps: u32) -> Self {
        Self {
            min_gap_us: 1_000_000 * 3 / 4 / u64::from(fps.max(1)),
            last_us: None,
        }
    }

    /// Forgets the last frame: it was admitted but not delivered, so the next
    /// one is not too soon.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn restart(&mut self) {
        self.last_us = None;
    }

    /// Whether the frame stamped `timestamp_us` is delivered. A timestamp
    /// before the last delivered one (the clock restarted) is delivered and
    /// becomes the new reference.
    pub fn admit(&mut self, timestamp_us: u64) -> bool {
        let pass = match self.last_us {
            Some(last) if timestamp_us >= last => timestamp_us - last >= self.min_gap_us,
            _ => true,
        };
        if pass {
            self.last_us = Some(timestamp_us);
        }
        pass
    }
}
