//! The colours of the last theme, kept for the loader (`web/boot.js`), which
//! draws before the settings load. IO-free: the page writes the value.

use gpui::{Hsla, WindowAppearance};
use serde_json::json;
use settings::ThemeMode;
use themes::ThemeColors;
use themes::color::hsla_to_rgba;

/// The `localStorage` key; `web/boot.js` reads the same one.
pub const STORAGE_KEY: &str = "parla.web.loader";

/// The JSON text to store: four colours as `#rrggbb` (background, text, muted
/// text for the label, `element.background` for the spinner, so a built-in
/// theme looks as on a first visit) and `scheme`, the browser colour scheme
/// they count for: `light` or `dark` when the theme follows the `system`,
/// `any` with a fixed theme.
pub fn encode(colors: &ThemeColors, mode: ThemeMode, system: WindowAppearance) -> String {
    let scheme = match (mode, system) {
        (ThemeMode::System, WindowAppearance::Dark | WindowAppearance::VibrantDark) => "dark",
        (ThemeMode::System, _) => "light",
        _ => "any",
    };
    json!({
        "background": hex(colors.background),
        "text": hex(colors.text),
        "textMuted": hex(colors.text_muted),
        "accent": hex(colors.element_background),
        "scheme": scheme,
    })
    .to_string()
}

fn hex(colour: Hsla) -> String {
    let c = hsla_to_rgba(colour);
    let byte = |v: f32| (v * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b))
}
