//! Pixel buffers the GPU paints without a copy: full-range BT.601 NV12 backed
//! by an IOSurface, the one YUV layout GPUI's Metal renderer samples.
//!
//! A [`SurfacePool`] makes them, from the self view's I420 and from what the
//! decoder delivers. VideoToolbox can write this layout itself, but then its own
//! converter runs inside every decode, and on a busy Mac single frames took
//! hundreds of milliseconds there: the receive queue filled up and lost video.

use std::ptr::{self, NonNull};

use super::VideoError;
use super::capture::convert::Range;
use super::frame::I420Frame;
use super::vt;
use crate::frames::{FramePixels, VideoFrame};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFType};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth,
    CVPixelBufferPool, kCVPixelBufferHeightKey, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, kCVReturnSuccess,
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

/// Core Video attributes of an NV12 buffer the GPU can sample; `size` is for
/// a pool, a decoder knows its own.
pub(super) fn attributes(
    range: Range,
    size: Option<(u32, u32)>,
) -> CFRetained<CFDictionary<CFType, CFType>> {
    let format = match range {
        Range::Full => kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
        Range::Video => kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
    };
    let format = CFNumber::new_i32(format as i32);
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

/// How a picture's luma and chroma were made from red, green and blue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Matrix {
    Bt601,
    Bt709,
}

impl Matrix {
    /// The weights of red and blue in the luma.
    fn weights(self) -> [f32; 2] {
        match self {
            Self::Bt601 => [0.299, 0.114],
            Self::Bt709 => [0.2126, 0.0722],
        }
    }
}

/// The two planes of an NV12 picture (luma, then interleaved chroma), each
/// with its row stride.
pub(super) type Nv12<T> = [(T, usize); 2];

/// Converts NV12 samples to full-range BT.601. Whole rows and plain integer
/// loops, so it compiles to SIMD.
fn repaint(
    from: Nv12<&[u8]>,
    to: Nv12<&mut [u8]>,
    (w, h): (usize, usize),
    range: Range,
    matrix: Matrix,
) {
    /// Fixed point: 12 bits after the point.
    const ONE: f32 = 4096.0;
    const HALF: i32 = 2048;
    let (black, luma_gain, chroma_gain) = match range {
        Range::Full => (0, 1.0, 1.0),
        Range::Video => (16, 255.0 / 219.0, 255.0 / 224.0),
    };
    // What one unit of blue (Cb) and of red (Cr) difference is worth in the
    // three BT.601 samples: through RGB, `[luma, Cb, Cr]` each.
    let share = |cb: f32, cr: f32| {
        let [kr, kb] = matrix.weights();
        let (r, b) = (2.0 * (1.0 - kr) * cr, 2.0 * (1.0 - kb) * cb);
        let g = -(kr * r + kb * b) / (1.0 - kr - kb);
        let [kr, kb] = Matrix::Bt601.weights();
        let y = kr * r + (1.0 - kr - kb) * g + kb * b;
        [
            y,
            (b - y) / (2.0 * (1.0 - kb)),
            (r - y) / (2.0 * (1.0 - kr)),
        ]
        .map(|v| (v * chroma_gain * ONE).round() as i32)
    };
    let ([y_u, u_u, v_u], [y_v, u_v, v_v]) = (share(1.0, 0.0), share(0.0, 1.0));
    let gain = (luma_gain * ONE).round() as i32;

    let [(y_from, y_from_stride), (uv_from, uv_from_stride)] = from;
    let [(y_to, y_to_stride), (uv_to, uv_to_stride)] = to;
    let chroma_w = w.div_ceil(2);
    // What the chroma adds to the luma of a row; nothing when the matrix stays.
    let mut tint = vec![[0i32; 2]; chroma_w];
    let rows = uv_from
        .chunks(uv_from_stride)
        .zip(uv_to.chunks_mut(uv_to_stride))
        .zip(y_from.chunks(y_from_stride * 2))
        .zip(y_to.chunks_mut(y_to_stride * 2))
        .take(h.div_ceil(2));
    for (((uv_from, uv_to), y_from), y_to) in rows {
        let uv_from = uv_from.as_chunks::<2>().0;
        let uv_to = uv_to.as_chunks_mut::<2>().0;
        for ([u, v], to) in uv_from.iter().zip(uv_to).take(chroma_w) {
            let (d, e) = (i32::from(*u) - 128, i32::from(*v) - 128);
            to[0] = (((u_u * d + u_v * e + HALF) >> 12) + 128).clamp(0, 255) as u8;
            to[1] = (((v_u * d + v_v * e + HALF) >> 12) + 128).clamp(0, 255) as u8;
        }
        if matrix != Matrix::Bt601 {
            for ([u, v], tint) in uv_from.iter().zip(&mut tint) {
                let (d, e) = (i32::from(*u) - 128, i32::from(*v) - 128);
                *tint = [y_u * d + y_v * e + HALF; 2];
            }
        } else {
            tint.fill([HALF; 2]);
        }
        let y_rows = y_from
            .chunks(y_from_stride)
            .zip(y_to.chunks_mut(y_to_stride));
        for (y_from, y_to) in y_rows {
            for ((y, to), tint) in y_from.iter().zip(y_to).zip(tint.as_flattened()).take(w) {
                *to = ((gain * (i32::from(*y) - black) + tint) >> 12).clamp(0, 255) as u8;
            }
        }
    }
}

/// Recycles the buffers of one stream. A buffer returns to the pool when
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

    /// A decoded NV12 picture, brought to the renderer's range and matrix.
    pub fn decoded(
        &mut self,
        picture: &CFRetained<CVPixelBuffer>,
        matrix: Matrix,
    ) -> Result<VideoFrame, VideoError> {
        let range = vt::nv12_range(picture)
            .ok_or_else(|| VideoError::Frame("the decoder made another pixel format".into()))?;
        let ready = (range, matrix) == (Range::Full, Matrix::Bt601);
        if let Some(surface) = ready.then(|| PixelSurface::new(picture.clone())).flatten() {
            return Ok(surface.into());
        }
        let (w, h) = (
            CVPixelBufferGetWidth(picture),
            CVPixelBufferGetHeight(picture),
        );
        let buffer = self.buffer(w as u32, h as u32)?;
        vt::with_nv12_planes(picture, &buffer, |from, to| {
            repaint(from, to, (w, h), range, matrix);
        })?;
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
    let attributes = attributes(Range::Full, Some((w, h)));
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The same conversion through RGB, in floating point.
    fn reference([y, u, v]: [u8; 3], range: Range, matrix: Matrix) -> [f32; 3] {
        let (y, scale) = match range {
            Range::Full => (f32::from(y), 1.0),
            Range::Video => ((f32::from(y) - 16.0) * 255.0 / 219.0, 255.0 / 224.0),
        };
        let (cb, cr) = (
            (f32::from(u) - 128.0) * scale,
            (f32::from(v) - 128.0) * scale,
        );
        let [kr, kb] = matrix.weights();
        let r = y + 2.0 * (1.0 - kr) * cr;
        let b = y + 2.0 * (1.0 - kb) * cb;
        let g = (y - kr * r - kb * b) / (1.0 - kr - kb);
        let luma = 0.299 * r + 0.587 * g + 0.114 * b;
        [luma, 128.0 + (b - luma) / 1.772, 128.0 + (r - luma) / 1.402]
    }

    #[test]
    fn decoded_samples_become_full_range_bt601() {
        // An odd size, and rows with room after them on both sides.
        let (w, h) = (39usize, 21usize);
        let sample = |i: usize| (i * 7919 % 251) as u8;
        let y: Vec<u8> = (0..48 * h).map(sample).collect();
        let uv: Vec<u8> = (0..50 * h.div_ceil(2)).map(|i| sample(i + 5)).collect();
        for range in [Range::Full, Range::Video] {
            for matrix in [Matrix::Bt601, Matrix::Bt709] {
                let mut y_out = vec![7u8; 64 * h];
                let mut uv_out = vec![7u8; 42 * h.div_ceil(2)];
                repaint(
                    [(&y, 48), (&uv, 50)],
                    [(&mut y_out, 64), (&mut uv_out, 42)],
                    (w, h),
                    range,
                    matrix,
                );
                for row in 0..h {
                    for col in 0..w {
                        let c = col / 2 * 2;
                        let from = [
                            y[row * 48 + col],
                            uv[row / 2 * 50 + c],
                            uv[row / 2 * 50 + c + 1],
                        ];
                        let got = [
                            y_out[row * 64 + col],
                            uv_out[row / 2 * 42 + c],
                            uv_out[row / 2 * 42 + c + 1],
                        ];
                        for (got, want) in got.iter().zip(reference(from, range, matrix)) {
                            let off = (f32::from(*got) - want.clamp(0.0, 255.0)).abs();
                            assert!(off < 0.75, "{range:?} {matrix:?} {from:?}: {got}, {want}");
                        }
                    }
                }
                // Nothing is written past the picture.
                assert!(y_out.chunks(64).all(|row| row[w..].iter().all(|b| *b == 7)));
                assert!(uv_out.chunks(42).all(|row| row[40..] == [7, 7]));
            }
        }
    }
}
