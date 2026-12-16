//! Pictures a plugin hands over (`ui.set-image`): decoded once, with the
//! limits of the plugin API and without fetching or reading anything.

use std::io::Cursor;

use image::{ImageFormat, Rgba, RgbaImage};
use media::plugin_image::{Encoding, MAX_SIDE, PluginImageError, decode};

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
fn first_pixel(img: &media::plugin_image::PluginImage) -> [u8; 4] {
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
