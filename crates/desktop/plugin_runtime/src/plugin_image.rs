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

/// A PNG the host accepts is at most this many pixels a side.
pub const MAX_PNG_SIDE: u32 = 2048;
/// The largest side of a stored image, in pixels.
pub const MAX_SIDE: u32 = 1024;

/// The deepest element nesting an SVG may have.
pub const MAX_SVG_DEPTH: u32 = 32;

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

/// Scales `(w, h)` down to fit a `side` square; never up.
fn fit(w: u32, h: u32, side: u32) -> (u32, u32) {
    if w <= side && h <= side {
        return (w, h);
    }
    let s = (side as f64 / w as f64).min(side as f64 / h as f64);
    (
        ((w as f64 * s).round() as u32).max(1),
        ((h as f64 * s).round() as u32).max(1),
    )
}

/// Converts RGBA to the BGRA GPUI renders, in place.
fn to_bgra(img: &mut RgbaImage) {
    for p in img.pixels_mut() {
        p.0.swap(0, 2);
    }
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
    let (w, h) = fit(img.width(), img.height(), MAX_SIDE);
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
    // A shallow nesting limit (the default is 1024) keeps a hostile document
    // from costing a deep parse and render.
    let options = usvg::Options {
        max_depth: MAX_SVG_DEPTH,
        ..usvg::Options::default()
    };
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _, _| None),
            resolve_string: Box::new(|_, _, _| None),
        },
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

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = RgbaImage::from_pixel(w, h, Rgba([200, 30, 10, 255]));
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn svg(body: &str) -> Vec<u8> {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="40" height="20" viewBox="0 0 40 20">{body}</svg>"#)
            .into_bytes()
    }

    /// The first pixel as stored: BGRA.
    fn first_pixel(img: &PluginImage) -> [u8; 4] {
        let b = img.image.as_bytes(0).unwrap();
        [b[0], b[1], b[2], b[3]]
    }

    #[test]
    fn a_small_png_decodes_to_bgra() {
        let img = decode(Encoding::Png, &png(4, 3)).unwrap();
        assert_eq!((img.width, img.height), (4, 3));
        assert_eq!(img.bytes, 4 * 3 * 4);
        assert_eq!(first_pixel(&img), [10, 30, 200, 255]);
    }

    #[test]
    fn a_png_over_2048_px_a_side_is_too_large() {
        assert_eq!(
            decode(Encoding::Png, &png(2049, 8)).err(),
            Some(PluginImageError::TooLarge)
        );
        assert_eq!(
            decode(Encoding::Png, &png(8, 2049)).err(),
            Some(PluginImageError::TooLarge)
        );
    }

    #[test]
    fn a_png_between_1024_and_2048_is_kept_at_1024() {
        let img = decode(Encoding::Png, &png(2048, 512)).unwrap();
        assert_eq!((img.width, img.height), (MAX_SIDE, 256));
    }

    #[test]
    fn an_svg_is_drawn_at_its_own_size_and_demultiplied() {
        let img = decode(
            Encoding::Svg,
            // design: allow a test SVG a plugin would send, not app UI
            &svg(r##"<rect width="40" height="20" fill="#c81e0a" fill-opacity="0.5"/>"##),
        )
        .unwrap();
        assert_eq!((img.width, img.height), (40, 20));
        let [b, g, r, a] = first_pixel(&img);
        assert!((126..=129).contains(&a), "alpha {a}");
        // Straight (not premultiplied) colour, within rounding.
        assert!(
            r.abs_diff(200) <= 3 && g.abs_diff(30) <= 3 && b.abs_diff(10) <= 3,
            "{r} {g} {b}"
        );
    }

    #[test]
    fn a_big_svg_is_capped_to_1024_a_side() {
        let big = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4000" height="2000"><rect width="4000" height="2000" fill="red"/></svg>"#;
        let img = decode(Encoding::Svg, big).unwrap();
        assert_eq!((img.width, img.height), (MAX_SIDE, 512));
    }

    #[test]
    fn an_svg_never_draws_external_images_or_text() {
        // A file that exists, a URL and a data URL: none is drawn, none is read,
        // and the picture still decodes. Text has no font to draw with.
        let body = r##"
            <image href="/etc/hosts" width="40" height="20"/>
            <image xlink:href="https://example.invalid/a.png" width="40" height="20"/>
            <image href="data:image/png;base64,iVBORw0KGgo=" width="40" height="20"/>
            <text x="2" y="15" font-size="14" fill="black">Hello</text>"##;
        let img = decode(Encoding::Svg, &svg(body)).unwrap();
        let bytes = img.image.as_bytes(0).unwrap();
        assert!(bytes.iter().all(|b| *b == 0), "nothing was drawn");
    }

    #[test]
    fn garbage_is_invalid() {
        for (enc, bytes) in [
            (Encoding::Png, b"not a png".to_vec()),
            (Encoding::Png, Vec::new()),
            (Encoding::Svg, b"not an svg".to_vec()),
            (Encoding::Svg, vec![0xff, 0xfe, 0x00]),
            // A PNG is not an SVG and the other way round.
            (Encoding::Svg, png(2, 2)),
            (Encoding::Png, svg("")),
        ] {
            assert_eq!(
                decode(enc, &bytes).err(),
                Some(PluginImageError::Invalid),
                "{enc:?}"
            );
        }
    }

    #[test]
    fn a_gzipped_svg_is_refused() {
        // The gzip feature is off: no decompression bomb.
        let gz = [0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0, 0];
        assert_eq!(
            decode(Encoding::Svg, &gz).err(),
            Some(PluginImageError::Invalid)
        );
    }
}
