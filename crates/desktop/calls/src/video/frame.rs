//! Frames: planar I420 from capture and the codec, and pictures for the window.
//!
//! H.264 4:2:0 is 8-bit planar. On macOS the GPU converts it while it paints
//! (`surface`). Elsewhere GPUI paints only BGRA, and [`I420Frame::to_bgra`] is
//! the one conversion in that path.

use super::VideoError;
use crate::frames::VideoFrame;

/// A tightly packed planar I420 frame (8-bit 4:2:0).
///
/// `data` is the luma plane (`width * height` bytes) followed by the two
/// half-size chroma planes, with no row padding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct I420Frame {
    pub width: u32,
    pub height: u32,
    /// Capture clock, microseconds. Monotonic within one stream.
    pub timestamp_us: u64,
    pub data: Vec<u8>,
}

impl I420Frame {
    /// Wraps a packed I420 buffer, checking its size and that both dimensions
    /// are even (H.264 4:2:0 and the BGRA conversion need that).
    pub fn new(
        width: u32,
        height: u32,
        timestamp_us: u64,
        data: Vec<u8>,
    ) -> Result<Self, VideoError> {
        if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            return Err(VideoError::Frame(format!(
                "I420 needs positive even dimensions, got {width}x{height}"
            )));
        }
        let expected = (width as usize * height as usize * 3) / 2;
        if data.len() != expected {
            return Err(VideoError::Frame(format!(
                "I420 {width}x{height} needs {expected} bytes, got {}",
                data.len()
            )));
        }
        Ok(Self {
            width,
            height,
            timestamp_us,
            data,
        })
    }

    /// The luma plane.
    pub fn y(&self) -> &[u8] {
        let len = (self.width * self.height) as usize;
        &self.data[..len]
    }

    /// The U (blue-difference) plane.
    pub fn u(&self) -> &[u8] {
        let y = (self.width * self.height) as usize;
        let len = y / 4;
        &self.data[y..y + len]
    }

    /// The V (red-difference) plane.
    pub fn v(&self) -> &[u8] {
        let y = (self.width * self.height) as usize;
        let len = y / 4;
        &self.data[y + len..y + 2 * len]
    }

    /// Peak signal-to-noise ratio of the luma planes, in dB. Infinite when
    /// the frames are identical; `None` when their sizes differ.
    pub fn psnr(&self, other: &I420Frame) -> Option<f64> {
        if self.width != other.width || self.height != other.height {
            return None;
        }
        let (a, b) = (self.y(), other.y());
        let mse = a
            .iter()
            .zip(b)
            .map(|(&x, &y)| {
                let d = f64::from(x) - f64::from(y);
                d * d
            })
            .sum::<f64>()
            / a.len() as f64;
        if mse == 0.0 {
            Some(f64::INFINITY)
        } else {
            Some(10.0 * (255.0 * 255.0 / mse).log10())
        }
    }

    /// Converts to the BGRA bytes GPUI paints.
    ///
    /// BT.601 limited-range integer coefficients, the range H.264 uses here.
    /// Alpha is always opaque. The chroma terms of a row pair are computed
    /// once into full-width rows, so the pixel loop has no index arithmetic or
    /// bounds checks and compiles to SIMD.
    pub fn to_bgra(&self) -> BgraFrame {
        self.convert([409, 100, 208, 516])
    }

    /// [`to_bgra`](Self::to_bgra) for samples made with the BT.709 matrix.
    #[cfg(target_os = "macos")]
    pub(super) fn bt709_to_bgra(&self) -> BgraFrame {
        self.convert([459, 55, 136, 541])
    }

    /// `[red from V, green from U, green from V, blue from U]`, times 256.
    fn convert(&self, [rv, gu, gv, bu]: [i32; 4]) -> BgraFrame {
        let (w, h) = (self.width as usize, self.height as usize);
        let mut data = vec![0u8; w * h * 4];
        let mut chroma = vec![[0i32; 2]; w * 3 / 2];
        let (red, rest) = chroma.split_at_mut(w / 2);
        let (green, blue) = rest.split_at_mut(w / 2);
        let planes = self
            .u()
            .chunks_exact(w / 2)
            .zip(self.v().chunks_exact(w / 2));
        let rows = self
            .y()
            .chunks_exact(w * 2)
            .zip(data.chunks_exact_mut(w * 8));
        for ((luma, out), (u, v)) in rows.zip(planes) {
            let terms = red.iter_mut().zip(green.iter_mut()).zip(blue.iter_mut());
            for (((r, g), b), (&u, &v)) in terms.zip(u.iter().zip(v)) {
                let d = i32::from(u) - 128;
                let e = i32::from(v) - 128;
                *r = [rv * e + 128; 2];
                *g = [-gu * d - gv * e + 128; 2];
                *b = [bu * d + 128; 2];
            }
            let (red, green, blue) = (
                red.as_flattened(),
                green.as_flattened(),
                blue.as_flattened(),
            );
            for (luma, out) in luma
                .chunks_exact(w)
                .zip(out.as_chunks_mut::<4>().0.chunks_exact_mut(w))
            {
                let terms = red.iter().zip(green).zip(blue);
                for ((out, &y), ((r, g), b)) in out.iter_mut().zip(luma).zip(terms) {
                    let y = 298 * (i32::from(y) - 16);
                    let channel = |term: &i32| ((y + term) >> 8).clamp(0, 255) as u32;
                    *out = (channel(b) | channel(g) << 8 | channel(r) << 16 | 0xff00_0000)
                        .to_le_bytes();
                }
            }
        }
        BgraFrame {
            width: self.width,
            height: self.height,
            timestamp_us: self.timestamp_us,
            data,
        }
    }

    /// [`to_bgra`](Self::to_bgra) keeping every `step`th pixel of every
    /// `step`th row: a cheap downscale for previews.
    pub fn to_bgra_step(&self, step: u32) -> BgraFrame {
        if step <= 1 {
            return self.to_bgra();
        }
        let step = step as usize;
        let (w, h) = (self.width as usize, self.height as usize);
        let (out_w, out_h) = (w / step, h / step);
        let y = self.y();
        let u = self.u();
        let v = self.v();
        let mut data = vec![0u8; out_w * out_h * 4];
        for out_row in 0..out_h {
            let row = out_row * step;
            for out_col in 0..out_w {
                let col = out_col * step;
                let luma = i32::from(y[row * w + col]) - 16;
                let c = (row / 2) * (w / 2) + col / 2;
                let d = i32::from(u[c]) - 128;
                let e = i32::from(v[c]) - 128;
                let r = (298 * luma + 409 * e + 128) >> 8;
                let g = (298 * luma - 100 * d - 208 * e + 128) >> 8;
                let b = (298 * luma + 516 * d + 128) >> 8;
                let out = (out_row * out_w + out_col) * 4;
                data[out] = clamp_u8(b);
                data[out + 1] = clamp_u8(g);
                data[out + 2] = clamp_u8(r);
                data[out + 3] = 255;
            }
        }
        BgraFrame {
            width: out_w as u32,
            height: out_h as u32,
            timestamp_us: self.timestamp_us,
            data,
        }
    }
}

fn clamp_u8(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

/// Makes the window's pictures from I420 frames that no decoder made: the self
/// view. One per stream (on macOS it keeps that stream's buffer pool).
#[derive(Default)]
pub struct Painter {
    #[cfg(target_os = "macos")]
    pool: super::surface::SurfacePool,
}

impl Painter {
    pub fn picture(&mut self, frame: &I420Frame) -> VideoFrame {
        #[cfg(target_os = "macos")]
        match self.pool.picture(frame) {
            Ok(picture) => return picture,
            Err(e) => tracing::debug!("no video surface, converting on the CPU: {e}"),
        }
        frame.to_bgra().into()
    }
}

/// A BGRA frame ready for the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BgraFrame {
    pub width: u32,
    pub height: u32,
    pub timestamp_us: u64,
    /// `width * height * 4` bytes, rows top to bottom, no padding.
    pub data: Vec<u8>,
}

impl From<BgraFrame> for VideoFrame {
    fn from(frame: BgraFrame) -> Self {
        Self::bgra(frame.width, frame.height, frame.data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The BT.601 limited-range conversion as defined, one pixel at a time.
    fn reference(y: u8, u: u8, v: u8) -> [u8; 4] {
        let (y, d, e) = (i32::from(y) - 16, i32::from(u) - 128, i32::from(v) - 128);
        let c = |v: i32| ((v + 128) >> 8).clamp(0, 255) as u8;
        [
            c(298 * y + 516 * d),
            c(298 * y - 100 * d - 208 * e),
            c(298 * y + 409 * e),
            255,
        ]
    }

    #[test]
    fn to_bgra_matches_the_bt601_definition_for_every_sample_mix() {
        // 34 wide: a vector loop and its remainder. Every byte value shows up
        // in every plane, out-of-range ones included.
        let (w, h) = (34usize, 512usize);
        let byte = |i: usize, k: usize| ((i * k) ^ (i >> 8)) as u8;
        let data: Vec<u8> = (0..w * h)
            .map(|i| byte(i, 7))
            .chain((0..w * h / 4).map(|i| byte(i, 13)))
            .chain((0..w * h / 4).map(|i| byte(i, 29)))
            .collect();
        let frame = I420Frame::new(w as u32, h as u32, 9, data).unwrap();
        let out = frame.to_bgra();
        assert_eq!((out.width, out.height, out.timestamp_us), (34, 512, 9));
        for (i, got) in out.data.as_chunks::<4>().0.iter().enumerate() {
            let c = i / w / 2 * (w / 2) + i % w / 2;
            let want = reference(frame.y()[i], frame.u()[c], frame.v()[c]);
            assert_eq!(*got, want, "pixel {i}");
        }
    }
}
