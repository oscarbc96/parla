//! Pixel buffers the GPU paints without a copy: full-range BT.601 NV12 backed
//! by an IOSurface, the one YUV layout GPUI's Metal renderer samples.
//!
//! The decoder writes straight into such buffers (`vt`); the self view, which
//! starts as I420, goes through a [`SurfacePool`].

use std::ptr::{self, NonNull};

use super::VideoError;
use super::frame::I420Frame;
use super::vt;
use crate::frames::{FramePixels, VideoFrame};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFType};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth,
    CVPixelBufferPool, kCVPixelBufferHeightKey, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, kCVReturnSuccess,
};

/// A finished picture the GPU can sample.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PixelSurface(CFRetained<CVPixelBuffer>);

// SAFETY: Core Foundation reference counts are atomic, and nothing writes to
// the buffer once it is wrapped: the decoder and the pool only hand out
// buffers nobody else holds.
unsafe impl Send for PixelSurface {}
// SAFETY: as above; every access through a shared reference is a read.
unsafe impl Sync for PixelSurface {}

impl PixelSurface {
    /// `None` when the buffer has a layout the renderer refuses.
    pub(super) fn new(buffer: CFRetained<CVPixelBuffer>) -> Option<Self> {
        (CVPixelBufferGetPixelFormatType(&buffer) == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange)
            .then_some(Self(buffer))
    }

    pub fn into_buffer(self) -> CFRetained<CVPixelBuffer> {
        self.0
    }

    /// Reads the picture back as video-range I420.
    pub fn to_i420(&self) -> Result<I420Frame, VideoError> {
        vt::pixel_buffer_to_i420(&self.0)
    }
}

impl From<PixelSurface> for VideoFrame {
    fn from(surface: PixelSurface) -> Self {
        Self {
            width: CVPixelBufferGetWidth(&surface.0) as u32,
            height: CVPixelBufferGetHeight(&surface.0) as u32,
            pixels: FramePixels::Surface(surface),
        }
    }
}

/// Core Video attributes of a buffer the renderer takes; `size` is for a pool,
/// a decoder knows its own.
pub(super) fn attributes(size: Option<(u32, u32)>) -> CFRetained<CFDictionary<CFType, CFType>> {
    let format = CFNumber::new_i32(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange as i32);
    let io_surface = CFDictionary::<CFType, CFType>::empty();
    // SAFETY: framework constants.
    let (format_key, io_surface_key, metal_key, width_key, height_key) = unsafe {
        (
            kCVPixelBufferPixelFormatTypeKey,
            kCVPixelBufferIOSurfacePropertiesKey,
            kCVPixelBufferMetalCompatibilityKey,
            kCVPixelBufferWidthKey,
            kCVPixelBufferHeightKey,
        )
    };
    let mut keys: Vec<&CFType> = vec![format_key, io_surface_key, metal_key];
    let mut values: Vec<&CFType> = vec![&format, &io_surface, CFBoolean::new(true)];
    let size = size.map(|(w, h)| (CFNumber::new_i32(w as i32), CFNumber::new_i32(h as i32)));
    if let Some((width, height)) = &size {
        keys.extend([width_key as &CFType, height_key as &CFType]);
        values.extend([width as &CFType, height as &CFType]);
    }
    CFDictionary::from_slices(&keys, &values)
}

/// Recycles the buffers of one I420 stream. A buffer returns to the pool when
/// the window lets go of it, so a stream needs only the few in flight.
#[derive(Default)]
pub(super) struct SurfacePool {
    pool: Option<(u32, u32, CFRetained<CVPixelBufferPool>)>,
}

// SAFETY: the pool is thread safe and owned by one video thread at a time.
unsafe impl Send for SurfacePool {}

impl SurfacePool {
    pub fn picture(&mut self, frame: &I420Frame) -> Result<VideoFrame, VideoError> {
        let buffer = self.buffer(frame.width, frame.height)?;
        vt::fill_pixel_buffer(&buffer, frame)?;
        PixelSurface::new(buffer)
            .map(Into::into)
            .ok_or_else(|| VideoError::Frame("the pool made another pixel format".into()))
    }

    fn buffer(&mut self, w: u32, h: u32) -> Result<CFRetained<CVPixelBuffer>, VideoError> {
        let pool = match &self.pool {
            Some((width, height, pool)) if (*width, *height) == (w, h) => pool,
            _ => &self.pool.insert((w, h, new_pool(w, h)?)).2,
        };
        let mut buffer: *mut CVPixelBuffer = ptr::null_mut();
        // SAFETY: a live pool and a valid output pointer.
        let status = unsafe {
            CVPixelBufferPool::create_pixel_buffer(None, pool, NonNull::from(&mut buffer))
        };
        match NonNull::new(buffer) {
            // SAFETY: a fresh +1 pixel buffer from the pool.
            Some(buffer) if status == kCVReturnSuccess => {
                Ok(unsafe { CFRetained::from_raw(buffer) })
            }
            _ => Err(VideoError::Frame(format!("no pooled buffer: {status}"))),
        }
    }
}

fn new_pool(w: u32, h: u32) -> Result<CFRetained<CVPixelBufferPool>, VideoError> {
    let attributes = attributes(Some((w, h)));
    let mut pool: *mut CVPixelBufferPool = ptr::null_mut();
    // SAFETY: a live attribute dictionary and a valid output pointer.
    let status = unsafe {
        CVPixelBufferPool::create(
            None,
            None,
            Some(vt::as_cf_dictionary(&attributes)),
            NonNull::from(&mut pool),
        )
    };
    match NonNull::new(pool) {
        // SAFETY: a fresh +1 pool.
        Some(pool) if status == kCVReturnSuccess => Ok(unsafe { CFRetained::from_raw(pool) }),
        _ => Err(VideoError::Frame(format!("no pixel buffer pool: {status}"))),
    }
}
