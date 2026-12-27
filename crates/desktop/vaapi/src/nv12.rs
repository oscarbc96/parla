//! I420 into an NV12 surface image, with the padding up to the coded size.

use crate::engine::I420;
use crate::error::Error;

/// Where the planes of a mapped NV12 `VAImage` are (`pitches` and `offsets` from the image).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Nv12Layout {
    pub pitch_y: usize,
    pub pitch_uv: usize,
    pub offset_y: usize,
    pub offset_uv: usize,
}

/// Copy `frame` into `dst`. The frame is `frame.width` x `frame.height`; the surface is
/// `coded_width` x `coded_height`, and the extra columns and rows repeat the last pixel.
pub fn copy_i420_to_nv12(
    dst: &mut [u8],
    layout: &Nv12Layout,
    frame: &I420<'_>,
    coded_width: usize,
    coded_height: usize,
) -> Result<(), Error> {
    let (w, h) = (frame.width, frame.height);
    let (cw, ch) = (w / 2, h / 2);
    if w == 0
        || h == 0
        || coded_width < w
        || coded_height < h
        || !coded_width.is_multiple_of(2)
        || !coded_height.is_multiple_of(2)
    {
        return Err(Error::InvalidInput(
            "frame and surface sizes do not fit".into(),
        ));
    }
    let src_ok = |data: &[u8], stride: usize, pw: usize, ph: usize| {
        stride >= pw && data.len() >= stride * (ph - 1) + pw
    };
    if !src_ok(frame.y, frame.strides.0, w, h)
        || !src_ok(frame.u, frame.strides.1, cw, ch)
        || !src_ok(frame.v, frame.strides.2, cw, ch)
    {
        return Err(Error::InvalidInput("a source plane is too small".into()));
    }
    let luma_end = layout.offset_y + layout.pitch_y * (coded_height - 1) + coded_width;
    let chroma_end = layout.offset_uv + layout.pitch_uv * (coded_height / 2 - 1) + coded_width;
    if layout.pitch_y < coded_width
        || layout.pitch_uv < coded_width
        || dst.len() < luma_end.max(chroma_end)
    {
        return Err(Error::Unsupported(
            "the surface image is smaller than the coded size".into(),
        ));
    }
    for r in 0..coded_height {
        let src = &frame.y[r.min(h - 1) * frame.strides.0..][..w];
        let dst_row = &mut dst[layout.offset_y + r * layout.pitch_y..][..coded_width];
        dst_row[..w].copy_from_slice(src);
        dst_row[w..].fill(src[w - 1]);
    }
    for r in 0..coded_height / 2 {
        let sr = r.min(ch - 1);
        let u = &frame.u[sr * frame.strides.1..][..cw];
        let v = &frame.v[sr * frame.strides.2..][..cw];
        let dst_row = &mut dst[layout.offset_uv + r * layout.pitch_uv..][..coded_width];
        for c in 0..coded_width / 2 {
            let sc = c.min(cw - 1);
            dst_row[2 * c] = u[sc];
            dst_row[2 * c + 1] = v[sc];
        }
    }
    Ok(())
}
