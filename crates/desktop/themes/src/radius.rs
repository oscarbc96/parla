//! Corner radii a theme file can set.
//!
//! The keys are flat and dotted, `radius.<step>` (number, px), in the theme's
//! `style`. A value of the wrong type or out of range is dropped, like the
//! [`crate::typography`] keys. The applied theme's radii live in process-wide
//! atomics, read by [`crate::metrics`] without a context or an allocation.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use serde_json::{Map, Value};

/// The radius steps, in the order of [`KEYS`].
#[derive(Debug, Clone, Copy)]
pub(crate) enum Radius {
    Xs,
    Xs2,
    Sm,
    Md,
    Lg,
    Xl,
    Xl2,
    Full,
    ControlLg,
    Chrome,
    Tile,
    Avatar,
    Floating,
}

const STEPS: usize = 13;

const KEYS: [&str; STEPS] = [
    "radius.xs",
    "radius.2xs",
    "radius.sm",
    "radius.md",
    "radius.lg",
    "radius.xl",
    "radius.2xl",
    "radius.full",
    "radius.control-lg",
    "radius.chrome",
    "radius.tile",
    "radius.avatar",
    "radius.floating",
];

/// What a theme may set a step to, in px: square up to a very round corner.
const MAX: f32 = 32.0;
/// `radius.full` is "as round as the box allows", so it goes up to its default.
const FULL_MAX: f32 = 999.0;

/// What one theme sets; `None` keeps the default.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Radii([Option<f32>; STEPS]);

impl Radii {
    /// The radius keys of a theme's `style`.
    pub(crate) fn parse(style: &Map<String, Value>) -> Self {
        Self(std::array::from_fn(|i| {
            let max = if i == Radius::Full as usize {
                FULL_MAX
            } else {
                MAX
            };
            let v = style.get(KEYS[i])?.as_f64()? as f32;
            (0.0..=max).contains(&v).then_some(v)
        }))
    }

    /// The set keys with their value as JSON text, in a fixed order.
    pub(crate) fn entries(&self) -> impl Iterator<Item = (&'static str, String)> + '_ {
        KEYS.iter()
            .zip(&self.0)
            .filter_map(|(k, v)| v.map(|v| (*k, v.to_string())))
    }
}

/// No value: the bits of a NaN that no parsed number has.
const UNSET: u32 = u32::MAX;

static APPLIED: [AtomicU32; STEPS] = [const { AtomicU32::new(UNSET) }; STEPS];

/// The applied theme's radius for `step`, if it sets one.
pub(crate) fn radius(step: Radius) -> Option<f32> {
    let bits = APPLIED[step as usize].load(Relaxed);
    (bits != UNSET).then(|| f32::from_bits(bits))
}

/// Makes `r` the applied radii; true when a radius changed.
pub(crate) fn install(r: &Radii) -> bool {
    let mut changed = false;
    for (slot, v) in APPLIED.iter().zip(r.0) {
        let next = v.map_or(UNSET, f32::to_bits);
        changed |= slot.swap(next, Relaxed) != next;
    }
    changed
}
