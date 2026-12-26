//! The colours of the last theme, kept for the loader (`web/boot.js`), which
//! draws before the settings load. IO-free: the page writes the value.

use gpui::Hsla;
use serde_json::json;
use themes::ThemeColors;
use themes::color::hsla_to_rgba;

/// The `localStorage` key; `web/boot.js` reads the same one.
pub const STORAGE_KEY: &str = "parla.web.loader";

/// The JSON text to store: background, text and accent as `#rrggbb`.
pub fn encode(colors: &ThemeColors) -> String {
    json!({
        "background": hex(colors.background),
        "text": hex(colors.text),
        "accent": hex(colors.text_accent),
    })
    .to_string()
}

fn hex(colour: Hsla) -> String {
    let c = hsla_to_rgba(colour);
    let byte = |v: f32| (v * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b))
}
