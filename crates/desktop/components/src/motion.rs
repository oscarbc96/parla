//! One way to animate: the reduced-motion check, the presets built from the
//! `motion.*` tokens and the mount/unmount wrapper. The rules and the plan
//! are in `docs/design/motion.md`.
//!
//! `crate::motion(cx)` is the frozen-harness switch alone; views ask
//! [`still`], which also covers reduced motion.

use std::time::Duration;

use gpui::{Animation, App};
use gpui_base::{Presence, Transition, TransitionId};
use themes::metrics::{self, DURATION_BASE, DURATION_FAST};

/// Whether motion holds still: a frozen harness (screenshots, baselines) or
/// reduced motion (the setting or the OS). Spatial motion then finishes at once.
pub fn still(cx: &App) -> bool {
    cx.reduce_motion() || crate::motion(cx) == crate::Motion::Frozen
}

fn animation(duration: Duration, curve: [f32; 4]) -> Animation {
    Animation::new(duration).with_easing(move |t| metrics::cubic_bezier(curve, t))
}

/// Something that appears: [`DURATION_BASE`], standard curve.
pub fn enter() -> Animation {
    animation(DURATION_BASE, metrics::EASING_STANDARD)
}

/// A small thing that appears, such as a new icon: [`DURATION_FAST`],
/// standard curve.
pub fn appear() -> Animation {
    animation(DURATION_FAST, metrics::EASING_STANDARD)
}

/// Something that leaves: [`DURATION_FAST`], exit curve.
pub fn exit() -> Animation {
    animation(DURATION_FAST, metrics::EASING_EXIT)
}

/// A pop that overshoots. For scale only, never a size or an offset (the one
/// exception, a call avatar in a fixed slot, is in `docs/design/motion.md`).
pub fn pop() -> Animation {
    animation(DURATION_BASE, metrics::EASING_POP)
}

/// Mount and unmount of `id`: it enters and leaves with the [`enter`] and
/// [`exit`] timing while `open` changes, and finishes at once when [`still`].
/// Call `.sample(window, cx)` and draw while `should_render()`.
pub fn presence(id: impl Into<TransitionId>, open: bool, cx: &App) -> Presence {
    let (duration, curve) = match open {
        true => (DURATION_BASE, metrics::EASING_STANDARD),
        false => (DURATION_FAST, metrics::EASING_EXIT),
    };
    let duration = if still(cx) { Duration::ZERO } else { duration };
    Presence::new(id, open)
        .transition(Transition::new(duration).ease(move |t| metrics::cubic_bezier(curve, t)))
}
