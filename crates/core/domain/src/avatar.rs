//! The colour of a person's (or workspace's) initials avatar, shared by every
//! app: the desktop and the phones draw the same name in the same colour.

/// Saturation of the avatar fill.
pub const AVATAR_SATURATION: f32 = 0.45;
/// Lightness of the avatar fill.
pub const AVATAR_LIGHTNESS: f32 = 0.38;
/// Lightness of the avatar fill in high contrast, so white text reads at 7:1.
pub const AVATAR_LIGHTNESS_HIGH_CONTRAST: f32 = 0.22;

/// A stable hue (0 to 1) for `name`: FNV-1a over its bytes, in whole degrees.
pub fn avatar_hue(name: &str) -> f32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in name.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    (h % 360) as f32 / 360.0
}

/// The avatar fill of `name` as opaque `0xAARRGGBB`.
pub fn avatar_argb(name: &str, high_contrast: bool) -> u32 {
    let (h, s) = (avatar_hue(name), AVATAR_SATURATION);
    let l = if high_contrast {
        AVATAR_LIGHTNESS_HIGH_CONTRAST
    } else {
        AVATAR_LIGHTNESS
    };
    // HSL to RGB, in the order of operations GPUI uses, so rounding agrees.
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h * 6.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (cm, xm) = (c + m, x + m);
    let (r, g, b) = match (h * 6.0).floor() as u8 {
        0 | 6 => (cm, xm, m),
        1 => (xm, cm, m),
        2 => (m, cm, xm),
        3 => (m, xm, cm),
        4 => (xm, m, cm),
        _ => (cm, m, xm),
    };
    let byte = |v: f32| u32::from((v.clamp(0.0, 1.0) * 255.0).round() as u8);
    0xFF00_0000 | byte(r) << 16 | byte(g) << 8 | byte(b)
}
