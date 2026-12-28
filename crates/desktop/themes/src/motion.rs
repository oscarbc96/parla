//! Animation lengths and curves a theme file can set.
//!
//! The keys are flat and dotted, in the theme's `style` next to the colours:
//! `motion.duration.<step>` (number, milliseconds), `motion.easing.<curve>`
//! (`[x1, y1, x2, y2]`, the control points of a cubic Bezier) and
//! `motion.typing-fade` (number, a share of the typing pulse). A value of the
//! wrong type or out of range is dropped, like an unparsable colour. The
//! ranges cap every duration, so no theme can make anyone wait.
//!
//! The applied theme's values live in process-wide atomics, read by
//! [`crate::metrics`] without a context or an allocation. Reduced motion is
//! asked by the views, so it wins over any value here.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Duration;

use serde_json::{Map, Value};

/// Token `motion.duration.fast`.
pub const DURATION_FAST: Duration = Duration::from_millis(120);
/// Token `motion.duration.base`.
pub const DURATION_BASE: Duration = Duration::from_millis(180);
/// Token `motion.duration.slow`.
pub const DURATION_SLOW: Duration = Duration::from_millis(260);
/// Token `motion.duration.feedback`.
pub const DURATION_FEEDBACK: Duration = Duration::from_millis(1500);
/// Token `motion.duration.spinner-delay`.
pub const DURATION_SPINNER_DELAY: Duration = Duration::from_millis(150);
/// Token `motion.duration.spinner-turn`.
pub const DURATION_SPINNER_TURN: Duration = Duration::from_millis(1000);
/// Token `motion.duration.typing-pulse`.
pub const DURATION_TYPING_PULSE: Duration = Duration::from_millis(1200);

/// Token `motion.easing.standard`: the control points of a cubic Bezier.
pub const EASING_STANDARD: [f32; 4] = [0.2, 0.0, 0.0, 1.0];
/// Token `motion.easing.exit`: the control points of a cubic Bezier.
pub const EASING_EXIT: [f32; 4] = [0.4, 0.0, 1.0, 1.0];
/// Token `motion.easing.pop`: ease out with a small overshoot, for scale only.
pub const EASING_POP: [f32; 4] = [0.34, 1.56, 0.64, 1.0];

/// Token `motion.typing-fade`: the share of the typing pulse a dot takes to
/// fade from bright back to rest.
pub const TYPING_FADE: f32 = 0.6;

/// The durations, in the order of [`DURATIONS`].
#[derive(Debug, Clone, Copy)]
pub(crate) enum Step {
    Fast,
    Base,
    Slow,
    Feedback,
    SpinnerDelay,
    SpinnerTurn,
    TypingPulse,
}

/// The curves, in the order of [`EASINGS`].
#[derive(Debug, Clone, Copy)]
pub(crate) enum Curve {
    Standard,
    Exit,
    Pop,
}

const STEPS: usize = 7;
const CURVES: usize = 3;

/// The key, the default and the range in milliseconds a theme may set, in
/// [`Step`] order. A transition someone waits for stays within 240 ms (`slow`,
/// wide travel only, within 400). A loop can only be slowed down: its floor is
/// its default, so a theme never makes it repaint more often (`cpu.anim`). The
/// caret needs no floor: its fade is a fixed number of steps.
const DURATIONS: [(&str, Duration, (u32, u32)); STEPS] = [
    ("motion.duration.fast", DURATION_FAST, (16, 240)),
    ("motion.duration.base", DURATION_BASE, (16, 240)),
    ("motion.duration.slow", DURATION_SLOW, (16, 400)),
    ("motion.duration.feedback", DURATION_FEEDBACK, (500, 4000)),
    (
        "motion.duration.spinner-delay",
        DURATION_SPINNER_DELAY,
        (0, 1000),
    ),
    (
        "motion.duration.spinner-turn",
        DURATION_SPINNER_TURN,
        (1000, 3000),
    ),
    (
        "motion.duration.typing-pulse",
        DURATION_TYPING_PULSE,
        (1200, 3000),
    ),
];

/// The key, the default and the most `y1` and `y2` may be, in [`Curve`] order.
/// Only `pop` (scale) may overshoot, so a size or a position never bounces.
const EASINGS: [(&str, [f32; 4], f32); CURVES] = [
    ("motion.easing.standard", EASING_STANDARD, 1.0),
    ("motion.easing.exit", EASING_EXIT, 1.0),
    ("motion.easing.pop", EASING_POP, 2.0),
];

const FADE_KEY: &str = "motion.typing-fade";
const FADE_RANGE: (f32, f32) = (0.1, 1.0);

/// What one theme sets; `None` keeps the default.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ThemeMotion {
    duration: [Option<u32>; STEPS],
    easing: [Option<[f32; 4]>; CURVES],
    typing_fade: Option<f32>,
}

impl ThemeMotion {
    /// The motion keys of a theme's `style`.
    pub(crate) fn parse(style: &Map<String, Value>) -> Self {
        let number = |v: &Value| v.as_f64().map(|v| v as f32);
        Self {
            duration: DURATIONS.map(|(key, _, (min, max))| {
                let ms = number(style.get(key)?)?;
                (min as f32..=max as f32)
                    .contains(&ms)
                    .then(|| ms.round() as u32)
            }),
            easing: EASINGS.map(|(key, _, most)| {
                let points: Vec<f32> = style
                    .get(key)?
                    .as_array()?
                    .iter()
                    .map(number)
                    .collect::<Option<_>>()?;
                let [x1, y1, x2, y2] = <[f32; 4]>::try_from(points).ok()?;
                let x = |v: f32| (0.0..=1.0).contains(&v);
                let y = |v: f32| (0.0..=most).contains(&v);
                (x(x1) && y(y1) && x(x2) && y(y2)).then_some([x1, y1, x2, y2])
            }),
            typing_fade: style
                .get(FADE_KEY)
                .and_then(number)
                .filter(|v| (FADE_RANGE.0..=FADE_RANGE.1).contains(v)),
        }
    }

    /// The set keys with their value as JSON text, in a fixed order.
    pub(crate) fn entries(&self) -> Vec<(&'static str, String)> {
        let durations = DURATIONS
            .iter()
            .zip(self.duration)
            .filter_map(|(d, v)| v.map(|v| (d.0, v.to_string())));
        let easings = EASINGS.iter().zip(self.easing).filter_map(|(e, v)| {
            v.map(|v| (e.0, format!("[{}]", v.map(|n| n.to_string()).join(","))))
        });
        let fade = self.typing_fade.map(|v| (FADE_KEY, v.to_string()));
        durations.chain(easings).chain(fade).collect()
    }
}

/// No value: bits no parsed duration or number has.
const UNSET: u32 = u32::MAX;

static DURATION: [AtomicU32; STEPS] = [const { AtomicU32::new(UNSET) }; STEPS];
static EASING: [[AtomicU32; 4]; CURVES] = [const { [const { AtomicU32::new(UNSET) }; 4] }; CURVES];
static FADE: AtomicU32 = AtomicU32::new(UNSET);

fn load(slot: &AtomicU32) -> Option<u32> {
    let bits = slot.load(Relaxed);
    (bits != UNSET).then_some(bits)
}

pub(crate) fn duration(step: Step) -> Duration {
    load(&DURATION[step as usize]).map_or(DURATIONS[step as usize].1, |ms| {
        Duration::from_millis(ms.into())
    })
}

pub(crate) fn easing(curve: Curve) -> [f32; 4] {
    let slots = &EASING[curve as usize];
    match load(&slots[0]) {
        None => EASINGS[curve as usize].1,
        Some(_) => std::array::from_fn(|i| f32::from_bits(slots[i].load(Relaxed))),
    }
}

pub(crate) fn typing_fade() -> f32 {
    load(&FADE).map_or(TYPING_FADE, f32::from_bits)
}

/// Makes `m` the applied motion.
pub(crate) fn install(m: &ThemeMotion) {
    for (slot, v) in DURATION.iter().zip(m.duration) {
        slot.store(v.unwrap_or(UNSET), Relaxed);
    }
    for (slots, v) in EASING.iter().zip(m.easing) {
        for (i, slot) in slots.iter().enumerate() {
            slot.store(v.map_or(UNSET, |v| v[i].to_bits()), Relaxed);
        }
    }
    FADE.store(m.typing_fade.map_or(UNSET, f32::to_bits), Relaxed);
}
