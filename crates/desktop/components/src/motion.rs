//! One way to animate: the reduced-motion check, the presets built from the
//! `motion.*` tokens (or the theme's keys) and the mount/unmount wrapper. The rules and the plan
//! are in `docs/design/motion.md`.
//!
//! `crate::motion(cx)` is the frozen-harness switch alone; views ask
//! [`still`], which also covers reduced motion.

use std::time::Duration;

use gpui::{Animation, App};
use gpui_base::{Presence, Transition, TransitionId};
use themes::metrics::{self, duration_base, duration_fast};

/// Whether motion holds still: a frozen harness (screenshots, baselines) or
/// reduced motion (the setting or the OS). Spatial motion then finishes at once.
pub fn still(cx: &App) -> bool {
    cx.reduce_motion() || crate::motion(cx) == crate::Motion::Frozen
}

fn animation(duration: Duration, curve: [f32; 4]) -> Animation {
    Animation::new(duration).with_easing(move |t| metrics::cubic_bezier(curve, t))
}

/// Something that appears: [`duration_base`](metrics::duration_base), standard curve.
pub fn enter() -> Animation {
    animation(duration_base(), metrics::easing_standard())
}

/// Something that leaves: [`duration_fast`](metrics::duration_fast), exit curve.
pub fn exit() -> Animation {
    animation(duration_fast(), metrics::easing_exit())
}

/// A pop that overshoots. For scale only, never a size or an offset.
pub fn pop() -> Animation {
    animation(duration_base(), metrics::easing_pop())
}

/// Mount and unmount of `id`: it enters and leaves with the [`enter`] and
/// [`exit`] timing while `open` changes, and finishes at once when [`still`].
/// Call `.sample(window, cx)` and draw while `should_render()`.
pub fn presence(id: impl Into<TransitionId>, open: bool, cx: &App) -> Presence {
    let (duration, curve) = match open {
        true => (duration_base(), metrics::easing_standard()),
        false => (duration_fast(), metrics::easing_exit()),
    };
    let duration = if still(cx) { Duration::ZERO } else { duration };
    Presence::new(id, open)
        .transition(Transition::new(duration).ease(move |t| metrics::cubic_bezier(curve, t)))
}
