//! What the server learns about uploaded bytes: the real type from magic
//! numbers, the coarse `kind`, a text preview, image dimensions and
//! thumbnails. Thumbnails run with hard limits, so a small file that declares
//! enormous dimensions cannot exhaust memory.

use std::io::Cursor;

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};

/// Widths a thumbnail may be asked for (`?w=`).
pub const THUMB_WIDTHS: [u32; 4] = [64, 360, 720, 1280];
/// Largest source file that is decoded for a thumbnail.
pub const THUMB_MAX_SOURCE_BYTES: u64 = 16 * 1024 * 1024;
/// Largest source image (width times height) that is decoded.
pub const THUMB_MAX_PIXELS: u64 = 16_000_000;
/// Decoder memory budget.
pub const THUMB_MAX_ALLOC: u64 = 160 * 1024 * 1024;
/// Bytes of the file read to find its dimensions.
pub const DIMENSION_HEAD_BYTES: u64 = 256 * 1024;
/// Length of a text file's preview.
pub const PREVIEW_BYTES: usize = 4096;

/// The type of an upload as the server decides it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sniffed {
    pub mime: String,
    /// `image`, `video`, `audio`, `pdf`, `snippet` or `other`.
    pub kind: &'static str,
}

fn essence(mime: &str) -> String {
    mime.split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

/// Declared text types the server keeps as they are. Anything else textual
/// (HTML, SVG, XML, scripts) is stored as `text/plain`.
const KEEP_TEXT: [&str; 6] = [
    "text/plain",
    "text/csv",
    "text/markdown",
    "text/tab-separated-values",
    "application/json",
    "application/x-ndjson",
];

/// Types a browser could execute: never sent under their own name.
pub fn is_active_content(mime: &str) -> bool {
    let m = essence(mime);
    m.contains("html")
        || m.contains("xml")
        || m.contains("javascript")
        || m.contains("ecmascript")
        || m == "text/css"
        || m.starts_with("application/x-sh")
}

fn kind_of(mime: &str) -> &'static str {
    if mime.starts_with("image/") {
        "image"
    } else if mime.starts_with("video/") {
        "video"
    } else if mime.starts_with("audio/") {
        "audio"
    } else if mime == "application/pdf" {
        "pdf"
    } else if mime.starts_with("text/")
        || mime == "application/json"
        || mime == "application/x-ndjson"
    {
        "snippet"
    } else {
        "other"
    }
}

/// Decides the type from the first bytes. The declared type is only used for
/// plain text, and never when it names something a browser would run.
pub fn sniff(head: &[u8], declared: &str) -> Sniffed {
    if let Some(t) = infer::get(head) {
        let mime = t.mime_type().to_owned();
        if !is_active_content(&mime) {
            let kind = kind_of(&mime);
            return Sniffed { mime, kind };
        }
    }
    let texty = !head.is_empty()
        && !head.contains(&0)
        && (std::str::from_utf8(head).is_ok() || valid_utf8_prefix(head).is_some());
    if texty {
        let d = essence(declared);
        let mime = if KEEP_TEXT.contains(&d.as_str()) {
            d
        } else {
            "text/plain".to_owned()
        };
        let kind = kind_of(&mime);
        return Sniffed { mime, kind };
    }
    Sniffed {
        mime: "application/octet-stream".into(),
        kind: "other",
    }
}

/// The valid UTF-8 part of `head` when the only fault is a character cut off
/// at the end.
fn valid_utf8_prefix(head: &[u8]) -> Option<&str> {
    match std::str::from_utf8(head) {
        Ok(s) => Some(s),
        Err(e) if e.error_len().is_none() => std::str::from_utf8(&head[..e.valid_up_to()]).ok(),
        Err(_) => None,
    }
}

/// The first 4 KB of a text file as text, when it is valid UTF-8.
pub fn preview(head: &[u8]) -> Option<String> {
    let cut = &head[..head.len().min(PREVIEW_BYTES)];
    let s = match std::str::from_utf8(cut) {
        Ok(s) => s,
        Err(e) if e.error_len().is_none() => std::str::from_utf8(&cut[..e.valid_up_to()]).ok()?,
        Err(_) => return None,
    };
    if s.contains('\0') {
        return None;
    }
    Some(s.to_owned())
}

/// True for the formats thumbnails are made from.
pub fn thumbnailable(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    )
}

fn swaps_axes(o: Orientation) -> bool {
    matches!(
        o,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    )
}

fn limits() -> Limits {
    let mut l = Limits::default();
    l.max_alloc = Some(THUMB_MAX_ALLOC);
    l
}

/// Width and height as displayed (EXIF orientation applied), read from the
/// image header only. `None` when the bytes are not a supported image.
pub fn dimensions(head: &[u8]) -> Option<(u32, u32)> {
    let mut reader = ImageReader::new(Cursor::new(head))
        .with_guessed_format()
        .ok()?;
    reader.limits(limits());
    let mut dec = reader.into_decoder().ok()?;
    let (w, h) = dec.dimensions();
    let o = dec.orientation().unwrap_or(Orientation::NoTransforms);
    Some(if swaps_axes(o) { (h, w) } else { (w, h) })
}

#[derive(Debug, thiserror::Error)]
pub enum ThumbError {
    #[error("the image is too large to thumbnail")]
    TooLarge,
    #[error("the image cannot be decoded")]
    Undecodable,
}

#[derive(Debug)]
pub struct Thumb {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub mime: &'static str,
}

/// Decodes `bytes` under the limits, applies the EXIF orientation, scales to
/// `width` (never up) and re-encodes without any metadata.
pub fn thumbnail(bytes: &[u8], width: u32) -> Result<Thumb, ThumbError> {
    if bytes.len() as u64 > THUMB_MAX_SOURCE_BYTES {
        return Err(ThumbError::TooLarge);
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| ThumbError::Undecodable)?;
    reader.limits(limits());
    let format = reader.format().ok_or(ThumbError::Undecodable)?;
    let mut dec = reader.into_decoder().map_err(|_| ThumbError::Undecodable)?;
    let (w, h) = dec.dimensions();
    if u64::from(w) * u64::from(h) > THUMB_MAX_PIXELS {
        return Err(ThumbError::TooLarge);
    }
    let orientation = dec.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(dec).map_err(|_| ThumbError::Undecodable)?;
    img.apply_orientation(orientation);
    let (ow, oh) = (img.width(), img.height());
    if ow > width {
        let nh = ((u64::from(oh) * u64::from(width) + u64::from(ow) / 2) / u64::from(ow)).max(1);
        img = img.resize_exact(width, nh as u32, image::imageops::FilterType::Triangle);
    }
    let (tw, th) = (img.width(), img.height());
    let mut out = Cursor::new(Vec::new());
    let mime = if format == ImageFormat::Jpeg {
        DynamicImage::ImageRgb8(img.to_rgb8())
            .write_to(&mut out, ImageFormat::Jpeg)
            .map_err(|_| ThumbError::Undecodable)?;
        "image/jpeg"
    } else {
        img.write_to(&mut out, ImageFormat::Png)
            .map_err(|_| ThumbError::Undecodable)?;
        "image/png"
    };
    Ok(Thumb {
        bytes: out.into_inner(),
        width: tw,
        height: th,
        mime,
    })
}
