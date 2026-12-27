//! The theme file format, free of any UI toolkit: theme-family JSON,
//! `{ "name", "author", "themes": [ { "name", "appearance", "style": { ... } } ] }`.
//! Comments and trailing commas are allowed. The desktop (`themes`) and the
//! mobile bridge (`ffi`) read it through here.

use serde::Deserialize;
use serde_json::{Map, Value};

/// A theme-family file.
#[derive(Debug, Deserialize)]
pub struct Family {
    #[serde(default)]
    pub themes: Vec<RawTheme>,
}

/// One theme of a family, its `style` still untyped.
#[derive(Debug, Deserialize)]
pub struct RawTheme {
    pub name: String,
    pub appearance: Appearance,
    #[serde(default)]
    pub style: Map<String, Value>,
}

/// Whether a theme is light or dark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    Light,
    Dark,
}

/// Parses a theme-family file. Fails only when the file is not valid JSON of
/// this shape; unknown keys are kept for the reader to ignore.
pub fn parse_family(bytes: &[u8]) -> Result<Family, serde_json_lenient::Error> {
    serde_json_lenient::from_slice(bytes)
}

/// The file `bytes` without its themes called `name` (spaces around it
/// ignored) of `appearance`, keeping everything else; `None` when that leaves it
/// no theme. Comments are not kept.
pub fn without_theme(
    bytes: &[u8],
    name: &str,
    appearance: Appearance,
) -> Result<Option<Vec<u8>>, serde_json_lenient::Error> {
    let mut file: serde_json_lenient::Value = serde_json_lenient::from_slice(bytes)?;
    let Some(themes) = file.get_mut("themes").and_then(|t| t.as_array_mut()) else {
        return Ok(None);
    };
    themes.retain(|t| {
        !RawTheme::deserialize(t).is_ok_and(|t| t.name.trim() == name && t.appearance == appearance)
    });
    if themes.is_empty() {
        return Ok(None);
    }
    serde_json_lenient::to_vec(&file).map(Some)
}

/// Parses a colour string (`#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`) into
/// `0xRRGGBBAA`, `None` when it is not a hex colour.
pub fn parse_color(text: &str) -> Option<u32> {
    let digits = text.strip_prefix('#')?;
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(digits, 16).ok();
    match digits.len() {
        3 | 4 => {
            let mut v = 0u32;
            for ch in digits.chars() {
                v = (v << 8) | (ch.to_digit(16)? * 17);
            }
            Some(if digits.len() == 3 {
                (v << 8) | 0xff
            } else {
                v
            })
        }
        6 => Some((value? << 8) | 0xff),
        8 => value,
        _ => None,
    }
}
