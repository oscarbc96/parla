//! The layout sizes a theme file can set.
//!
//! Flat, dotted keys in the theme's `style`, next to the colours: `layout.<name>`
//! and `border.width.<name>` (number, px), as listed in [`KEYS`]. A number out of range is clamped to
//! it, a value of another type is dropped; both are reported as warnings.
//! Every other `layout.*` value is fixed when the app is compiled.
//!
//! As in [`crate::typography`], the applied theme's values live in process-wide
//! atomics, read by [`crate::metrics`] without a context or an allocation.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use gpui::{App, Global, Pixels, px};
use serde_json::{Map, Value};

/// The public layout sizes and border widths, in the order of [`KEYS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    Titlebar,
    Rail,
    Sidebar,
    DetailPanel,
    RowCompact,
    RowCozy,
    BorderHairline,
    BorderStrong,
    BorderQuote,
    BorderAccent,
}

const COUNT: usize = 10;

/// The key, default and allowed range in pixels of each size, in [`Layout`]
/// order. The sidebar and panel ranges are what dragging their edges allows.
const KEYS: [(&str, f32, (f32, f32)); COUNT] = [
    ("layout.titlebar", 44.0, (36.0, 64.0)),
    ("layout.rail", 68.0, (56.0, 96.0)),
    ("layout.sidebar", 264.0, (200.0, 480.0)),
    ("layout.detail-panel", 400.0, (320.0, 640.0)),
    ("layout.row-compact", 28.0, (24.0, 40.0)),
    ("layout.row-cozy", 34.0, (28.0, 48.0)),
    // Never 0: some states show only as a border.
    ("border.width.hairline", 1.0, (1.0, 3.0)),
    ("border.width.strong", 2.0, (1.0, 4.0)),
    ("border.width.quote", 3.0, (1.0, 8.0)),
    ("border.width.accent", 4.0, (1.0, 8.0)),
];

/// What one theme sets; `None` keeps the default.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sizes {
    layout: [Option<f32>; COUNT],
    warnings: Vec<String>,
}

impl Sizes {
    /// The size keys of a theme's `style`.
    pub(crate) fn parse(style: &Map<String, Value>) -> Self {
        let mut out = Self::default();
        for (slot, (key, _, (min, max))) in out.layout.iter_mut().zip(KEYS) {
            let Some(value) = style.get(key) else {
                continue;
            };
            let Some(v) = value.as_f64().map(|v| v as f32) else {
                out.warnings.push(format!("{key}: not a number, ignored"));
                continue;
            };
            let clamped = v.clamp(min, max);
            if clamped != v {
                out.warnings.push(format!(
                    "{key}: {v} is outside {min} to {max}, using {clamped}"
                ));
            }
            *slot = Some(clamped);
        }
        out
    }

    /// The set keys with their value as JSON text, in a fixed order.
    pub(crate) fn entries(&self) -> impl Iterator<Item = (&'static str, String)> + '_ {
        KEYS.iter()
            .zip(&self.layout)
            .filter_map(|((key, ..), v)| v.map(|v| (*key, v.to_string())))
    }

    /// What was wrong with the theme's size keys.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
}

/// No value: the bits of a NaN that no parsed number has.
const UNSET: u32 = u32::MAX;

static LAYOUT: [AtomicU32; COUNT] = [const { AtomicU32::new(UNSET) }; COUNT];

/// The applied theme's size, else the default.
pub(crate) fn layout(step: Layout) -> Pixels {
    let bits = LAYOUT[step as usize].load(Relaxed);
    px(if bits == UNSET {
        KEYS[step as usize].1
    } else {
        f32::from_bits(bits)
    })
}

/// What the last apply installed.
#[derive(Default)]
struct Applied([Option<f32>; COUNT]);

impl Global for Applied {}

/// Makes `sizes` the applied ones; true when a size changed.
pub(crate) fn install(cx: &mut App, sizes: &Sizes) -> bool {
    for (slot, v) in LAYOUT.iter().zip(sizes.layout) {
        slot.store(v.map_or(UNSET, f32::to_bits), Relaxed);
    }
    let last = cx.default_global::<Applied>();
    let changed = last.0 != sizes.layout;
    last.0 = sizes.layout;
    changed
}
