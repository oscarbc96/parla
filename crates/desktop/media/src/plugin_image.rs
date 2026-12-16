//! Pictures a plugin made itself (`ui.set-image`): PNG or SVG bytes decoded
//! once, off the UI thread, into the BGRA [`RenderImage`] the `image` node
//! draws. Nothing is fetched and nothing is read from disk.
//!
//! - PNG: at most [`MAX_PNG_SIDE`] px a side (checked from the header before
//!   any pixel is decoded); kept at no more than [`MAX_SIDE`] px a side.
//! - SVG: drawn at its own size, capped to [`MAX_SIDE`] px a side. No fonts
//!   are loaded (text is not drawn), `<image>` elements are ignored (neither
//!   data URLs nor files nor URLs), and there is no resources directory.

use std::io::Cursor;
use std::sync::Arc;

use gpui::RenderImage;
use image::imageops::FilterType;
use image::{DynamicImage, Frame, ImageFormat, ImageReader, Limits, RgbaImage};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;

use super::decode::{fit, to_bgra};

/// A PNG the host accepts is at most this many pixels a side.
pub const MAX_PNG_SIDE: u32 = 2048;
/// The largest side of a stored image, in pixels.
pub const MAX_SIDE: u32 = 1024;

/// How the bytes are encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Png,
    Svg,
}

/// Why the bytes were refused. The text never repeats the bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginImageError {
    /// Not a decodable image of the stated format.
    Invalid,
    /// A PNG larger than [`MAX_PNG_SIDE`] px a side.
    TooLarge,
}

/// A decoded picture and its size in bytes.
pub struct PluginImage {
    pub image: Arc<RenderImage>,
    pub width: u32,
    pub height: u32,
    /// Decoded size in bytes (what the registry budgets).
    pub bytes: usize,
}

/// Decodes `bytes` as `encoding`.
pub fn decode(encoding: Encoding, bytes: &[u8]) -> Result<PluginImage, PluginImageError> {
    let rgba = match encoding {
        Encoding::Png => decode_png(bytes)?,
        Encoding::Svg => decode_svg(bytes)?,
    };
    Ok(finish(rgba))
}

fn finish(mut rgba: RgbaImage) -> PluginImage {
    let (width, height) = rgba.dimensions();
    let bytes = rgba.as_raw().len();
    to_bgra(&mut rgba);
    PluginImage {
        image: Arc::new(RenderImage::new(vec![Frame::new(rgba)])),
        width,
        height,
        bytes,
    }
}

fn decode_png(bytes: &[u8]) -> Result<RgbaImage, PluginImageError> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_PNG_SIDE);
    limits.max_image_height = Some(MAX_PNG_SIDE);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().map_err(|e| match e {
        image::ImageError::Limits(_) => PluginImageError::TooLarge,
        _ => PluginImageError::Invalid,
    })?;
    let (w, h) = fit(img.width(), img.height(), MAX_SIDE, MAX_SIDE);
    let img = if (w, h) != (img.width(), img.height()) {
        img.resize_exact(w, h, FilterType::Triangle)
    } else {
        img
    };
    Ok(DynamicImage::into_rgba8(img))
}

fn decode_svg(bytes: &[u8]) -> Result<RgbaImage, PluginImageError> {
    // The default options have no resources directory; the resolvers load no
    // `<image>` at all, and text has no fonts to draw with.
    let options = usvg::Options::default();
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _, _| None),
            resolve_string: Box::new(|_, _, _| None),
        },
        ..usvg::Resolvers::default()
    };
    let tree = usvg::Tree::from_data(bytes, &options, &resolvers)
        .map_err(|_| PluginImageError::Invalid)?;
    let size = tree.size();
    let (own_w, own_h) = (size.width(), size.height());
    if !(own_w >= 1.0 && own_h >= 1.0 && own_w.is_finite() && own_h.is_finite()) {
        return Err(PluginImageError::Invalid);
    }
    let scale = (MAX_SIDE as f32 / own_w)
        .min(MAX_SIDE as f32 / own_h)
        .min(1.0);
    let w = ((own_w * scale).round() as u32).clamp(1, MAX_SIDE);
    let h = ((own_h * scale).round() as u32).clamp(1, MAX_SIDE);
    let mut pixmap = Pixmap::new(w, h).ok_or(PluginImageError::Invalid)?;
    resvg::render(
        &tree,
        Transform::from_scale(w as f32 / own_w, h as f32 / own_h),
        &mut pixmap.as_mut(),
    );
    let mut raw = Vec::with_capacity(pixmap.pixels().len() * 4);
    for p in pixmap.pixels() {
        let c = p.demultiply();
        raw.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    RgbaImage::from_raw(w, h, raw).ok_or(PluginImageError::Invalid)
}
