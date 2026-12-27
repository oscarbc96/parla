//! Decoding to GPUI's BGRA `RenderImage`, downscaled to the display size.

use std::io::Cursor;
use std::sync::Arc;

use gpui::RenderImage;
use image::imageops::FilterType;
use image::{DynamicImage, Frame, ImageFormat, ImageReader, Limits, RgbaImage};

use super::MediaError;

/// A decoded image plus what the cache needs to account for it.
pub struct Decoded {
    pub image: Arc<RenderImage>,
    /// Decoded size in bytes.
    pub bytes: usize,
    /// The source is a GIF (an [`super::Animation`] may be built from it).
    pub gif: bool,
}

pub(crate) fn limits() -> Limits {
    let mut l = Limits::default();
    l.max_image_width = Some(16_384);
    l.max_image_height = Some(16_384);
    l.max_alloc = Some(256 * 1024 * 1024);
    l
}

/// Scales `(w, h)` down to fit `(tw, th)`; never up. `0` targets mean no limit.
pub(crate) fn fit(w: u32, h: u32, tw: u32, th: u32) -> (u32, u32) {
    if tw == 0 || th == 0 || (w <= tw && h <= th) {
        return (w, h);
    }
    let s = (tw as f64 / w as f64).min(th as f64 / h as f64);
    (
        ((w as f64 * s).round() as u32).max(1),
        ((h as f64 * s).round() as u32).max(1),
    )
}

/// How many source rows of a `w` x `h` picture a preview filling a `tw` x
/// `th` box keeps: the top, at the box's aspect. A picture under `min_w` source
/// pixels wide is not filled (`0`: nothing is), so it keeps every row and
/// [`fit`] shrinks it whole. Cropping first keeps a very tall picture as wide as
/// the box while its decoded pixels stay within `tw` x `th`.
pub(crate) fn top_rows(w: u32, h: u32, tw: u32, th: u32, min_w: u32) -> u32 {
    if min_w == 0 || tw == 0 || w < min_w {
        return h;
    }
    let rows = (w as u64 * th as u64 / tw as u64).max(1);
    h.min(u32::try_from(rows).unwrap_or(h))
}

/// Crops `img` to its [`top_rows`] and scales it to [`fit`] the box.
pub(crate) fn scaled(img: DynamicImage, tw: u32, th: u32, min_w: u32) -> DynamicImage {
    let rows = top_rows(img.width(), img.height(), tw, th, min_w);
    let img = if rows < img.height() {
        img.crop_imm(0, 0, img.width(), rows)
    } else {
        img
    };
    let (w, h) = fit(img.width(), img.height(), tw, th);
    if (w, h) != (img.width(), img.height()) {
        img.resize_exact(w, h, FilterType::Triangle)
    } else {
        img
    }
}

/// Converts RGBA to the BGRA GPUI renders, in place.
pub(crate) fn to_bgra(img: &mut RgbaImage) {
    for p in img.pixels_mut() {
        p.0.swap(0, 2);
    }
}

pub(crate) fn render_frame(img: DynamicImage, tw: u32, th: u32) -> (RenderImage, usize) {
    render_scaled(scaled(img, tw, th, 0))
}

fn render_scaled(img: DynamicImage) -> (RenderImage, usize) {
    let mut rgba = img.into_rgba8();
    to_bgra(&mut rgba);
    let bytes = rgba.as_raw().len();
    (RenderImage::new(vec![Frame::new(rgba)]), bytes)
}

/// Decodes `bytes` (PNG, JPEG, GIF first frame, WebP) at no more than
/// `target_w` x `target_h` device pixels.
pub fn decode(bytes: &[u8], target_w: u32, target_h: u32) -> Result<Decoded, MediaError> {
    decode_top(bytes, target_w, target_h, 0)
}

/// [`decode`] for a preview that fills the box's width (see [`top_rows`]).
pub(crate) fn decode_top(
    bytes: &[u8],
    target_w: u32,
    target_h: u32,
    min_w: u32,
) -> Result<Decoded, MediaError> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| MediaError::Decode)?;
    reader.limits(limits());
    // A one-frame GIF is a still image: it takes the plain path and never
    // schedules animation wakes.
    let gif = reader.format() == Some(ImageFormat::Gif) && gif_has_second_frame(bytes);
    let img = reader.decode().map_err(|_| MediaError::Decode)?;
    let (image, bytes) = render_scaled(scaled(img, target_w, target_h, min_w));
    Ok(Decoded {
        image: Arc::new(image),
        bytes,
        gif,
    })
}

fn gif_has_second_frame(bytes: &[u8]) -> bool {
    use image::AnimationDecoder;
    let Ok(mut dec) = image::codecs::gif::GifDecoder::new(Cursor::new(bytes)) else {
        return true;
    };
    let _ = image::ImageDecoder::set_limits(&mut dec, limits());
    dec.into_frames().take(2).count() > 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(w: u32, h: u32) -> (u32, u32) {
        let img = scaled(DynamicImage::new_rgba8(w, h), 720, 960, 360);
        (img.width(), img.height())
    }

    #[test]
    fn a_filled_preview_is_bounded_by_its_box_however_tall_the_source() {
        assert_eq!(filled(1000, 5000), (720, 960));
        assert_eq!(filled(1000, 16_000), (720, 960));
        // Under the box's device width but over its logical width: cropped,
        // not stretched by the decode.
        assert_eq!(filled(443, 5000), (443, 590));
        // Too narrow to fill: the whole picture, shrunk into the box.
        assert_eq!(filled(300, 200), (300, 200));
        assert_eq!(filled(300, 3000), (96, 960));
    }
}
