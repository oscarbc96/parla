//! Shadows and the focus ring a theme file can set.
//!
//! `shadow.sm|md|lg|2xl` (in the theme's `style`, next to the colours) is
//! `"none"` or `{"color": "#rrggbbaa", "x": 0, "y": 4, "blur": 12,
//! "spread": 0}` (px; only `color` is required). `ring.width` and
//! `ring.offset` are numbers in px. A value of the wrong type or out of range
//! is dropped. Unset keys keep the default.
//!
//! The applied theme's values live in a process-wide lock, read without a
//! context or an allocation.

use std::sync::{PoisonError, RwLock};

use gpui::{App, Global, Hsla};
use serde_json::{Map, Value};

use crate::theme_json::{parse_color, to_hex};

/// The shadow steps, in the order of [`SHADOW_KEYS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shadow {
    Sm,
    Md,
    Lg,
    Xl2,
}

const SHADOW_KEYS: [&str; 4] = ["shadow.sm", "shadow.md", "shadow.lg", "shadow.2xl"];
const RING_WIDTH_KEY: &str = "ring.width";
const RING_OFFSET_KEY: &str = "ring.offset";

/// The focus ring width in px. The least a theme may set, too: the ring must
/// stay visible, above all in high contrast themes.
pub const DEFAULT_RING_WIDTH: f32 = 2.0;

const RING_WIDTH_RANGE: (f32, f32) = (DEFAULT_RING_WIDTH, 6.0);
const RING_OFFSET_RANGE: (f32, f32) = (0.0, 4.0);
const SHADOW_OFFSET_RANGE: (f32, f32) = (-64.0, 64.0);
const SHADOW_BLUR_RANGE: (f32, f32) = (0.0, 128.0);
const SHADOW_SPREAD_RANGE: (f32, f32) = (-64.0, 64.0);

/// One drop shadow a theme sets; lengths in px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowSpec {
    pub color: Hsla,
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub spread: f32,
}

/// What one theme sets; `None` keeps the default. A shadow of `Some(None)` is
/// `"none"`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Depth {
    shadow: [Option<Option<ShadowSpec>>; 4],
    ring_width: Option<f32>,
    ring_offset: Option<f32>,
}

fn number(v: &Value, (min, max): (f32, f32)) -> Option<f32> {
    let v = v.as_f64()? as f32;
    (min..=max).contains(&v).then_some(v)
}

fn parse_shadow(value: &Value) -> Option<Option<ShadowSpec>> {
    if value.as_str() == Some("none") {
        return Some(None);
    }
    let map = value.as_object()?;
    let length = |key: &str, range| map.get(key).map_or(Some(0.0), |v| number(v, range));
    Some(Some(ShadowSpec {
        color: map.get("color")?.as_str().and_then(parse_color)?,
        x: length("x", SHADOW_OFFSET_RANGE)?,
        y: length("y", SHADOW_OFFSET_RANGE)?,
        blur: length("blur", SHADOW_BLUR_RANGE)?,
        spread: length("spread", SHADOW_SPREAD_RANGE)?,
    }))
}

impl Depth {
    const NONE: Self = Self {
        shadow: [None; 4],
        ring_width: None,
        ring_offset: None,
    };

    /// The shadow and ring keys of a theme's `style`.
    pub(crate) fn parse(style: &Map<String, Value>) -> Self {
        let ring = |key, range| style.get(key).and_then(|v| number(v, range));
        Self {
            shadow: SHADOW_KEYS.map(|k| style.get(k).and_then(parse_shadow)),
            ring_width: ring(RING_WIDTH_KEY, RING_WIDTH_RANGE),
            ring_offset: ring(RING_OFFSET_KEY, RING_OFFSET_RANGE),
        }
    }

    /// The set keys with their value as JSON text, in a fixed order.
    pub(crate) fn entries(&self) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        for (key, shadow) in SHADOW_KEYS.iter().zip(self.shadow) {
            let Some(shadow) = shadow else { continue };
            let value = match shadow {
                None => "\"none\"".into(),
                Some(s) => format!(
                    "{{\"color\":\"{}\",\"x\":{:?},\"y\":{:?},\"blur\":{:?},\"spread\":{:?}}}",
                    to_hex(s.color),
                    s.x,
                    s.y,
                    s.blur,
                    s.spread,
                ),
            };
            out.push((*key, value));
        }
        for (key, v) in [
            (RING_WIDTH_KEY, self.ring_width),
            (RING_OFFSET_KEY, self.ring_offset),
        ] {
            if let Some(v) = v {
                out.push((key, v.to_string()));
            }
        }
        out
    }
}

static APPLIED: RwLock<Depth> = RwLock::new(Depth::NONE);

fn applied() -> Depth {
    *APPLIED.read().unwrap_or_else(PoisonError::into_inner)
}

/// The applied theme's shadow for `step`: `None` keeps the default,
/// `Some(None)` is no shadow.
pub fn theme_shadow(step: Shadow) -> Option<Option<ShadowSpec>> {
    applied().shadow[step as usize]
}

/// The focus ring width in px.
pub fn ring_width() -> f32 {
    applied().ring_width.unwrap_or(DEFAULT_RING_WIDTH)
}

/// The gap in px between a focused control's edge and its ring.
pub fn ring_offset() -> f32 {
    applied().ring_offset.unwrap_or(0.0)
}

/// What the last apply installed.
#[derive(Default)]
struct Applied(Depth);

impl Global for Applied {}

/// Installs `depth` as the applied one; true when that changes what a view
/// would draw.
pub(crate) fn install(cx: &mut App, depth: &Depth) -> bool {
    *APPLIED.write().unwrap_or_else(PoisonError::into_inner) = *depth;
    let last = cx.default_global::<Applied>();
    let changed = last.0 != *depth;
    last.0 = *depth;
    changed
}
