//! Frames: planar I420 from capture and the codec, and BGRA for the window.
//!
//! H.264 4:2:0 is 8-bit planar. Capture devices and the codec hand over
//! planar I420; GPUI paints BGRA. [`I420Frame::to_bgra`] is the one conversion
//! in that path.

use super::VideoError;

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
    /// Alpha is always opaque.
    pub fn to_bgra(&self) -> BgraFrame {
        self.to_bgra_step(1)
    }

    /// [`to_bgra`](Self::to_bgra) keeping every `step`th pixel of every
    /// `step`th row: a cheap downscale for previews.
    pub fn to_bgra_step(&self, step: u32) -> BgraFrame {
        let step = step.max(1) as usize;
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

/// A BGRA frame ready for the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BgraFrame {
    pub width: u32,
    pub height: u32,
    pub timestamp_us: u64,
    /// `width * height * 4` bytes, rows top to bottom, no padding.
    pub data: Vec<u8>,
}
