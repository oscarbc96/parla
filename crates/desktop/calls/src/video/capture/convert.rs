//! Pure pixel and format helpers for capture: NV12 and BGRA to packed I420,
//! the closest camera format, and the screen output size. No platform code,
//! so the tests run anywhere.
//!
//! Every converter writes into a caller-owned buffer of exactly
//! [`i420_len`] bytes, so the capture callback allocates one frame buffer and
//! nothing else. The output size is even (H.264 4:2:0 and the I420 layout
//! need that); a source one pixel wider or taller loses its last column or
//! row.

use crate::video::{I420Frame, VideoError};

/// How the luma and chroma of a YCbCr source are scaled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    /// Studio swing (Y 16..=235, C 16..=240), what the encoder takes.
    Video,
    /// Full swing (0..=255); rescaled to video range on the way.
    Full,
}

/// Packed I420 bytes for an even `width` x `height` frame.
pub fn i420_len(width: u32, height: u32) -> usize {
    width as usize * height as usize * 3 / 2
}

/// The largest even size not above `width` x `height`.
pub fn even_size(width: u32, height: u32) -> (u32, u32) {
    (width & !1, height & !1)
}

/// Fits `width` x `height` inside `max_width` x `max_height`, keeping the
/// aspect ratio and never scaling up; the result is even and at least 2x2.
pub fn fit_within(width: u32, height: u32, max_width: u32, max_height: u32) -> (u32, u32) {
    let (w, h) = (u64::from(width), u64::from(height));
    let (mw, mh) = (u64::from(max_width.max(2)), u64::from(max_height.max(2)));
    let (out_w, out_h) = if w == 0 || h == 0 {
        (2, 2)
    } else if w <= mw && h <= mh {
        (w, h)
    } else if w * mh > h * mw {
        // Wider than the box: the width limits.
        (mw, h * mw / w)
    } else {
        (w * mh / h, mh)
    };
    let even = |v: u64| ((v as u32) & !1).max(2);
    (even(out_w), even(out_h))
}

/// One capture format a device offers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FormatCandidate {
    pub width: u32,
    pub height: u32,
    pub min_fps: f64,
    pub max_fps: f64,
}

/// Picks the format closest to the request: one that reaches `fps` first,
/// then the smallest size distance, then the larger frame (a downscale
/// keeps detail an upscale cannot). `None` for an empty list.
pub fn choose_format(
    candidates: &[FormatCandidate],
    width: u32,
    height: u32,
    fps: u32,
) -> Option<usize> {
    // A camera that advertises 29.97 runs a "30 fps" call.
    let reaches = |c: &FormatCandidate| c.max_fps >= f64::from(fps) - 0.5;
    let distance = |c: &FormatCandidate| width.abs_diff(c.width) + height.abs_diff(c.height);
    let area = |c: &FormatCandidate| u64::from(c.width) * u64::from(c.height);
    candidates
        .iter()
        .enumerate()
        .min_by_key(|(_, c)| (!reaches(c), distance(c), std::cmp::Reverse(area(c))))
        .map(|(i, _)| i)
}

/// Converts biplanar 4:2:0 (NV12: a Y plane, then interleaved Cb/Cr) into
/// packed I420 of the even `width` x `height`.
#[allow(clippy::too_many_arguments)]
pub fn nv12_to_i420(
    y: &[u8],
    y_stride: usize,
    uv: &[u8],
    uv_stride: usize,
    width: u32,
    height: u32,
    range: Range,
    out: &mut [u8],
) -> Result<(), VideoError> {
    let (w, h) = check_output(width, height, out.len())?;
    if y_stride < w || uv_stride < w {
        return Err(VideoError::Frame(format!(
            "NV12 strides {y_stride}/{uv_stride} are narrower than {w}"
        )));
    }
    if y.len() < (h - 1) * y_stride + w || uv.len() < (h / 2 - 1) * uv_stride + w {
        return Err(VideoError::Frame(format!(
            "NV12 planes of {} and {} bytes are short for {w}x{h}",
            y.len(),
            uv.len()
        )));
    }
    let (luma, chroma) = out.split_at_mut(w * h);
    let (u_out, v_out) = chroma.split_at_mut(w * h / 4);
    match range {
        Range::Video => {
            for row in 0..h {
                luma[row * w..(row + 1) * w]
                    .copy_from_slice(&y[row * y_stride..row * y_stride + w]);
            }
            deinterleave(uv, uv_stride, w, h, u_out, v_out, |c| c);
        }
        Range::Full => {
            // Two 256-entry tables on the stack: no allocation, one lookup a
            // sample.
            let mut y_lut = [0u8; 256];
            let mut c_lut = [0u8; 256];
            for i in 0..256 {
                let v = i as f32;
                y_lut[i] = (16.0 + v * 219.0 / 255.0).round() as u8;
                c_lut[i] = (128.0 + (v - 128.0) * 224.0 / 255.0).round() as u8;
            }
            for row in 0..h {
                let src = &y[row * y_stride..row * y_stride + w];
                for (d, &s) in luma[row * w..(row + 1) * w].iter_mut().zip(src) {
                    *d = y_lut[usize::from(s)];
                }
            }
            deinterleave(uv, uv_stride, w, h, u_out, v_out, |c| c_lut[usize::from(c)]);
        }
    }
    Ok(())
}

/// Writes a packed video-range I420 frame as biplanar NV12 with row strides,
/// widened to full range when `range` asks for it. Plain integer arithmetic
/// rather than tables, so it compiles to SIMD.
pub fn i420_to_nv12(
    frame: &I420Frame,
    range: Range,
    y: &mut [u8],
    y_stride: usize,
    uv: &mut [u8],
    uv_stride: usize,
) -> Result<(), VideoError> {
    let (w, h) = (frame.width as usize, frame.height as usize);
    let short = |plane: &[u8], stride: usize, rows: usize| {
        stride < w || plane.len() < (rows - 1) * stride + w
    };
    if short(y, y_stride, h) || short(uv, uv_stride, h / 2) {
        return Err(VideoError::Frame(format!(
            "NV12 planes of {} and {} bytes are short for {w}x{h}",
            y.len(),
            uv.len()
        )));
    }
    // 16.16 fixed point: 255/219 and 255/224. The chroma factor is rounded down
    // so the one tie (16, exactly 0.5) goes up, as rounding does.
    let luma = |v: u8| (((i32::from(v) - 16) * 76_309 + 32_768) >> 16).clamp(0, 255) as u8;
    let chroma = |v: u8| (((i32::from(v) - 128) * 74_605 + 8_421_376) >> 16).clamp(0, 255) as u8;
    for (dst, src) in y.chunks_mut(y_stride).zip(frame.y().chunks_exact(w)) {
        match range {
            Range::Video => dst[..w].copy_from_slice(src),
            Range::Full => dst[..w]
                .iter_mut()
                .zip(src)
                .for_each(|(d, &s)| *d = luma(s)),
        }
    }
    let rows = frame
        .u()
        .chunks_exact(w / 2)
        .zip(frame.v().chunks_exact(w / 2));
    for (dst, (u, v)) in uv.chunks_mut(uv_stride).zip(rows) {
        let pairs = dst[..w]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(u.iter().zip(v));
        match range {
            Range::Video => pairs.for_each(|(d, (&u, &v))| *d = [u, v]),
            Range::Full => pairs.for_each(|(d, (&u, &v))| *d = [chroma(u), chroma(v)]),
        }
    }
    Ok(())
}

/// Copies planar 4:2:0 (I420, video range) with its row strides into packed
/// I420 of the even `width` x `height`. A source one pixel wider or taller
/// loses its last column or row.
#[allow(clippy::too_many_arguments)]
pub fn i420_copy(
    y: &[u8],
    y_stride: usize,
    u: &[u8],
    u_stride: usize,
    v: &[u8],
    v_stride: usize,
    width: u32,
    height: u32,
    out: &mut [u8],
) -> Result<(), VideoError> {
    let (w, h) = check_output(width, height, out.len())?;
    let cw = w / 2;
    if y_stride < w || u_stride < cw || v_stride < cw {
        return Err(VideoError::Frame(format!(
            "I420 strides {y_stride}/{u_stride}/{v_stride} are narrower than {w}"
        )));
    }
    let short = |plane: &[u8], stride: usize, rows: usize, row: usize| {
        plane.len() < (rows - 1) * stride + row
    };
    if short(y, y_stride, h, w) || short(u, u_stride, h / 2, cw) || short(v, v_stride, h / 2, cw) {
        return Err(VideoError::Frame(format!(
            "I420 planes of {}, {} and {} bytes are short for {w}x{h}",
            y.len(),
            u.len(),
            v.len()
        )));
    }
    let (luma, chroma) = out.split_at_mut(w * h);
    let (u_out, v_out) = chroma.split_at_mut(w * h / 4);
    for row in 0..h {
        luma[row * w..(row + 1) * w].copy_from_slice(&y[row * y_stride..row * y_stride + w]);
    }
    for row in 0..h / 2 {
        u_out[row * cw..(row + 1) * cw].copy_from_slice(&u[row * u_stride..row * u_stride + cw]);
        v_out[row * cw..(row + 1) * cw].copy_from_slice(&v[row * v_stride..row * v_stride + cw]);
    }
    Ok(())
}

/// Converts packed 4:2:2 (YUY2: Y0 U Y1 V per pixel pair, video range) into
/// packed I420 of the even `width` x `height`. Each chroma sample is the
/// rounded mean of the two rows it covers.
pub fn yuy2_to_i420(
    src: &[u8],
    stride: usize,
    width: u32,
    height: u32,
    out: &mut [u8],
) -> Result<(), VideoError> {
    let (w, h) = check_output(width, height, out.len())?;
    if stride < w * 2 || src.len() < (h - 1) * stride + w * 2 {
        return Err(VideoError::Frame(format!(
            "YUY2 of {} bytes with stride {stride} is short for {w}x{h}",
            src.len()
        )));
    }
    let (luma, chroma) = out.split_at_mut(w * h);
    let (u_out, v_out) = chroma.split_at_mut(w * h / 4);
    let cw = w / 2;
    for row in 0..h {
        let line = &src[row * stride..row * stride + w * 2];
        let dst = &mut luma[row * w..(row + 1) * w];
        for (pair, d) in line
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst.as_chunks_mut::<2>().0)
        {
            d[0] = pair[0];
            d[1] = pair[2];
        }
    }
    for row in 0..h / 2 {
        let top = &src[2 * row * stride..2 * row * stride + w * 2];
        let bottom = &src[(2 * row + 1) * stride..(2 * row + 1) * stride + w * 2];
        for col in 0..cw {
            let (t, b) = (&top[col * 4..col * 4 + 4], &bottom[col * 4..col * 4 + 4]);
            u_out[row * cw + col] = (u16::from(t[1]) + u16::from(b[1])).div_ceil(2) as u8;
            v_out[row * cw + col] = (u16::from(t[3]) + u16::from(b[3])).div_ceil(2) as u8;
        }
    }
    Ok(())
}

fn deinterleave(
    uv: &[u8],
    uv_stride: usize,
    w: usize,
    h: usize,
    u_out: &mut [u8],
    v_out: &mut [u8],
    map: impl Fn(u8) -> u8,
) {
    let cw = w / 2;
    for row in 0..h / 2 {
        let src = &uv[row * uv_stride..row * uv_stride + w];
        let u_row = &mut u_out[row * cw..(row + 1) * cw];
        let v_row = &mut v_out[row * cw..(row + 1) * cw];
        for ((pair, u), v) in src.as_chunks::<2>().0.iter().zip(u_row).zip(v_row) {
            *u = map(pair[0]);
            *v = map(pair[1]);
        }
    }
}

/// Checks an output size; returns it as `usize`.
fn check_output(width: u32, height: u32, out_len: usize) -> Result<(usize, usize), VideoError> {
    if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
        return Err(VideoError::Frame(format!(
            "I420 needs positive even dimensions, got {width}x{height}"
        )));
    }
    if out_len != i420_len(width, height) {
        return Err(VideoError::Frame(format!(
            "I420 {width}x{height} needs {} bytes, got {out_len}",
            i420_len(width, height)
        )));
    }
    Ok((width as usize, height as usize))
}

/// The byte order of a 32-bit screen pixel; the fourth byte (alpha or
/// padding) is ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelOrder {
    /// Bytes B, G, R, x (BGRA and BGRx, Windows and macOS captures).
    Bgrx,
    /// Bytes R, G, B, x (RGBA and RGBx).
    Rgbx,
}

/// The byte positions of red and blue within a pixel of [`PixelOrder::Bgrx`].
const BGRX: (usize, usize) = (2, 0);
/// The byte positions of red and blue within a pixel of [`PixelOrder::Rgbx`].
const RGBX: (usize, usize) = (0, 2);

/// Converts 32-bit BGRA (byte order B, G, R, A) into packed I420 of the even
/// `width` x `height`, BT.601 limited range; chroma is the mean of each 2x2
/// block. Alpha is ignored.
pub fn bgra_to_i420(
    src: &[u8],
    stride: usize,
    width: u32,
    height: u32,
    out: &mut [u8],
) -> Result<(), VideoError> {
    rgb32_to_i420::<{ BGRX.0 }, { BGRX.1 }>(src, stride, width, height, out)
}

/// The conversion with the red and blue byte positions as constants, so each
/// byte order compiles to its own loop (no per-pixel lookup on the hot path).
fn rgb32_to_i420<const RI: usize, const BI: usize>(
    src: &[u8],
    stride: usize,
    width: u32,
    height: u32,
    out: &mut [u8],
) -> Result<(), VideoError> {
    let (ri, bi) = (RI, BI);
    let (w, h) = check_output(width, height, out.len())?;
    if stride < w * 4 || src.len() < (h - 1) * stride + w * 4 {
        return Err(VideoError::Frame(format!(
            "BGRA of {} bytes with stride {stride} is short for {w}x{h}",
            src.len()
        )));
    }
    let (luma, chroma) = out.split_at_mut(w * h);
    let (u_out, v_out) = chroma.split_at_mut(w * h / 4);
    let cw = w / 2;
    for row in (0..h).step_by(2) {
        let top = &src[row * stride..row * stride + w * 4];
        let bottom = &src[(row + 1) * stride..(row + 1) * stride + w * 4];
        for col in 0..cw {
            let (mut r_sum, mut g_sum, mut b_sum) = (0i32, 0i32, 0i32);
            for (line, dy) in [(top, 0), (bottom, 1)] {
                for dx in 0..2 {
                    let px = &line[(col * 2 + dx) * 4..(col * 2 + dx) * 4 + 4];
                    let (b, g, r) = (i32::from(px[bi]), i32::from(px[1]), i32::from(px[ri]));
                    luma[(row + dy) * w + col * 2 + dx] =
                        (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16) as u8;
                    r_sum += r;
                    g_sum += g;
                    b_sum += b;
                }
            }
            let (r, g, b) = ((r_sum + 2) >> 2, (g_sum + 2) >> 2, (b_sum + 2) >> 2);
            let c = (row / 2) * cw + col;
            u_out[c] = (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128) as u8;
            v_out[c] = (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128) as u8;
        }
    }
    Ok(())
}

/// Crops `crop` (`x, y, width, height`, in pixels) out of 32-bit BGRA and
/// writes it as packed I420 of the even `out_w` x `out_h`: the content is
/// fitted inside that box with its aspect kept (never scaled up), reduced by
/// area averaging (each output pixel is the rounded mean of the source box it
/// covers), centred, and the rest is black (Y 16, U and V 128).
///
/// With a crop the size of the output this is [`bgra_to_i420`] on the crop.
/// Allocation-free: everything is written into `out`.
pub fn crop_scale_bgra_to_i420(
    src: &[u8],
    stride: usize,
    crop: (u32, u32, u32, u32),
    out_w: u32,
    out_h: u32,
    out: &mut [u8],
) -> Result<(), VideoError> {
    crop_scale_rgb32::<{ BGRX.0 }, { BGRX.1 }>(src, stride, crop, out_w, out_h, out)
}

/// [`crop_scale_bgra_to_i420`] for either byte order of a 32-bit pixel.
pub fn crop_scale_rgb32_to_i420(
    src: &[u8],
    stride: usize,
    order: PixelOrder,
    crop: (u32, u32, u32, u32),
    out_w: u32,
    out_h: u32,
    out: &mut [u8],
) -> Result<(), VideoError> {
    match order {
        PixelOrder::Bgrx => {
            crop_scale_rgb32::<{ BGRX.0 }, { BGRX.1 }>(src, stride, crop, out_w, out_h, out)
        }
        PixelOrder::Rgbx => {
            crop_scale_rgb32::<{ RGBX.0 }, { RGBX.1 }>(src, stride, crop, out_w, out_h, out)
        }
    }
}

fn crop_scale_rgb32<const RI: usize, const BI: usize>(
    src: &[u8],
    stride: usize,
    crop: (u32, u32, u32, u32),
    out_w: u32,
    out_h: u32,
    out: &mut [u8],
) -> Result<(), VideoError> {
    let (ri, bi) = (RI, BI);
    let (w, h) = check_output(out_w, out_h, out.len())?;
    let (cx, cy, cw, ch) = (
        crop.0 as usize,
        crop.1 as usize,
        crop.2 as usize,
        crop.3 as usize,
    );
    if cw == 0 || ch == 0 {
        return Err(VideoError::Frame("empty crop".into()));
    }
    if stride < (cx + cw) * 4 || src.len() < (cy + ch - 1) * stride + (cx + cw) * 4 {
        return Err(VideoError::Frame(format!(
            "crop {cw}x{ch} at {cx},{cy} is outside a BGRA of {} bytes with stride {stride}",
            src.len()
        )));
    }
    let crop_src = &src[cy * stride + cx * 4..];
    if cw == w && ch == h {
        return rgb32_to_i420::<RI, BI>(crop_src, stride, out_w, out_h, out);
    }
    let (dw, dh) = fit_within(crop.2, crop.3, out_w, out_h);
    let (dw, dh) = (dw as usize, dh as usize);
    // Even offsets keep the content's 2x2 chroma blocks on the output's.
    let (ox, oy) = (((w - dw) / 2) & !1, ((h - dh) / 2) & !1);
    let (luma, chroma) = out.split_at_mut(w * h);
    let (u_out, v_out) = chroma.split_at_mut(w * h / 4);
    luma.fill(16);
    u_out.fill(128);
    v_out.fill(128);

    // The source box of output pixel (x, y): [x*cw/dw, (x+1)*cw/dw), at least one.
    let span = |i: usize, n: usize, total: usize| {
        let lo = i * total / n;
        (lo, ((i + 1) * total / n).max(lo + 1))
    };
    let mean = |dx: usize, dy: usize| -> (i32, i32, i32) {
        let (x0, x1) = span(dx, dw, cw);
        let (y0, y1) = span(dy, dh, ch);
        let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
        for sy in y0..y1 {
            let row = &crop_src[sy * stride + x0 * 4..sy * stride + x1 * 4];
            for px in row.as_chunks::<4>().0 {
                b += u32::from(px[bi]);
                g += u32::from(px[1]);
                r += u32::from(px[ri]);
            }
        }
        let n = ((x1 - x0) * (y1 - y0)) as u32;
        (
            ((r + n / 2) / n) as i32,
            ((g + n / 2) / n) as i32,
            ((b + n / 2) / n) as i32,
        )
    };
    let cw_out = w / 2;
    for by in (0..dh).step_by(2) {
        for bx in (0..dw).step_by(2) {
            let (mut r_sum, mut g_sum, mut b_sum) = (0i32, 0i32, 0i32);
            for dy in 0..2 {
                for dx in 0..2 {
                    let (r, g, b) = mean(bx + dx, by + dy);
                    luma[(oy + by + dy) * w + ox + bx + dx] =
                        (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16) as u8;
                    r_sum += r;
                    g_sum += g;
                    b_sum += b;
                }
            }
            let (r, g, b) = ((r_sum + 2) >> 2, (g_sum + 2) >> 2, (b_sum + 2) >> 2);
            let c = ((oy + by) / 2) * cw_out + (ox + bx) / 2;
            u_out[c] = (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128) as u8;
            v_out[c] = (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128) as u8;
        }
    }
    Ok(())
}
