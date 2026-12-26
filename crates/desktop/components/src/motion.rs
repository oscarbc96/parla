//! One way to animate: the reduced-motion check, the presets built from the
//! `motion.*` tokens and the mount/unmount wrapper. The rules and the plan
//! are in `docs/design/motion.md`.
//!
//! `crate::motion(cx)` is the frozen-harness switch alone; views ask
//! [`still`], which also covers reduced motion.

use std::time::Duration;

use gpui::{Animation, App, Window};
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

/// Something that leaves: [`DURATION_FAST`], exit curve.
pub fn exit() -> Animation {
    animation(DURATION_FAST, metrics::EASING_EXIT)
}

/// A pop that overshoots. For scale only, never a size or an offset.
pub fn pop() -> Animation {
    animation(DURATION_BASE, metrics::EASING_POP)
}

/// Mount and unmount of `id`: it enters and leaves with the [`enter`] and
/// [`exit`] timing while `open` changes, and finishes at once when [`still`].
/// Call `.sample(window, cx)` and draw while `should_render()`.
pub fn presence(id: impl Into<TransitionId>, open: bool, cx: &App) -> Presence {
    Presence::new(id, open).transition(timing(open, false, cx))
}

/// How open the thing keyed by `id` is, from 0 to 1, as it follows `open`
/// with [`timing`]. A change of mind mid-way reverses from where it is.
pub fn openness(
    id: impl Into<TransitionId>,
    open: bool,
    snap: bool,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    follow(id, open, timing(open, snap, cx), window, cx)
}

/// [`openness`] with [`enter`]'s timing both ways: a width that collapses and
/// comes back, such as the sidebar's, rather than something that leaves.
pub fn collapse_openness(
    id: impl Into<TransitionId>,
    open: bool,
    snap: bool,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    follow(id, open, timing(true, snap, cx), window, cx)
}

fn follow(
    id: impl Into<TransitionId>,
    open: bool,
    policy: Transition,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let target = if open { 1.0_f32 } else { 0.0 };
    gpui_base::transition(id, target, policy, window, cx)
}

/// The timing of a value that moves, such as how open a panel is, for
/// [`openness`]: [`enter`]'s while it opens, [`exit`]'s while it
/// closes, and none when `snap` (a drag in progress) or [`still`].
fn timing(opening: bool, snap: bool, cx: &App) -> Transition {
    let (duration, curve) = if opening {
        (DURATION_BASE, metrics::EASING_STANDARD)
    } else {
        (DURATION_FAST, metrics::EASING_EXIT)
    };
    let duration = if snap || still(cx) {
        Duration::ZERO
    } else {
        duration
    };
    // The bisection can end a hair short of 1, which would leave a closed
    // panel drawn at almost no width.
    Transition::new(duration).ease(move |t| {
        if t < 1.0 {
            metrics::cubic_bezier(curve, t)
        } else {
            1.0
        }
    })
}
