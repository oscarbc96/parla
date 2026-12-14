//! The own photo: what an image file is (format and pixel size, read from its
//! header, no decode) and the centred square crop Slack's `users.setPhoto` takes.

/// The largest photo file accepted, in bytes.
pub(crate) const MAX_PHOTO_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    Png,
    Jpeg,
    Gif,
}

impl Format {
    pub(crate) fn mime(self) -> &'static str {
        match self {
            Format::Png => "image/png",
            Format::Jpeg => "image/jpeg",
            Format::Gif => "image/gif",
        }
    }

    pub(crate) fn extension(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Jpeg => "jpg",
            Format::Gif => "gif",
        }
    }
}

/// The format and pixel size of a PNG, JPEG or GIF, from its header; `None`
/// for anything else or a truncated header.
pub(crate) fn sniff(b: &[u8]) -> Option<(Format, u32, u32)> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") && b.len() >= 24 && &b[12..16] == b"IHDR" {
        let w = u32::from_be_bytes(b[16..20].try_into().ok()?);
        let h = u32::from_be_bytes(b[20..24].try_into().ok()?);
        return Some((Format::Png, w, h));
    }
    if (b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a")) && b.len() >= 10 {
        let w = u32::from(u16::from_le_bytes([b[6], b[7]]));
        let h = u32::from(u16::from_le_bytes([b[8], b[9]]));
        return Some((Format::Gif, w, h));
    }
    if b.starts_with(&[0xFF, 0xD8]) {
        return jpeg_size(b).map(|(w, h)| (Format::Jpeg, w, h));
    }
    None
}

/// Walks the JPEG segments to the first start-of-frame marker.
fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    while i + 4 <= b.len() {
        if b[i] != 0xFF {
            return None;
        }
        let marker = b[i + 1];
        // Fill bytes and stand-alone markers carry no length.
        if marker == 0xFF {
            i += 1;
            continue;
        }
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            i += 2;
            continue;
        }
        let len = usize::from(u16::from_be_bytes([b[i + 2], b[i + 3]]));
        let sof = matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF);
        if sof {
            let s = b.get(i + 5..i + 9)?;
            let h = u32::from(u16::from_be_bytes([s[0], s[1]]));
            let w = u32::from(u16::from_be_bytes([s[2], s[3]]));
            return Some((w, h));
        }
        if len < 2 {
            return None;
        }
        i += 2 + len;
    }
    None
}

/// The centred square of an image: (x, y, side) in pixels.
pub(crate) fn centre_square(width: u32, height: u32) -> (u32, u32, u32) {
    let w = width.min(height);
    ((width - w) / 2, (height - w) / 2, w)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        b.extend(w.to_be_bytes());
        b.extend(h.to_be_bytes());
        b
    }

    #[test]
    fn crop_is_the_centred_square() {
        assert_eq!(centre_square(512, 512), (0, 0, 512));
        assert_eq!(centre_square(800, 600), (100, 0, 600));
        assert_eq!(centre_square(600, 801), (0, 100, 600));
        assert_eq!(centre_square(1, 1), (0, 0, 1));
    }

    #[test]
    fn sniffs_png_gif_and_jpeg_sizes() {
        assert_eq!(sniff(&png(640, 480)), Some((Format::Png, 640, 480)));
        let mut gif = b"GIF89a".to_vec();
        gif.extend([0x20, 0x03, 0x58, 0x02]);
        assert_eq!(sniff(&gif), Some((Format::Gif, 800, 600)));
        // SOI, an APP0 segment of length 4, then SOF0 (height 300, width 400).
        let jpg = [
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x01,
            0x2C, 0x01, 0x90,
        ];
        assert_eq!(sniff(&jpg), Some((Format::Jpeg, 400, 300)));
    }

    #[test]
    fn rejects_other_and_truncated_data() {
        assert_eq!(sniff(b"hello"), None);
        assert_eq!(sniff(&png(1, 1)[..20]), None);
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xC0]), None);
    }
}
