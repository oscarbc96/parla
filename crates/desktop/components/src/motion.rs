//! One way to animate: the reduced-motion check, the presets built from the
//! `motion.*` tokens and the mount/unmount wrapper. The rules and the plan
//! are in `docs/design/motion.md`.
//!
//! `crate::motion(cx)` is the frozen-harness switch alone; views ask
//! [`still`], which also covers reduced motion.

use std::time::Duration;

use gpui::{Animation, App, Div, ElementId, Pixels, Point, Window, div, point, prelude::*};
use gpui_base::{Interpolate, MotionStatus, Presence, Transition, TransitionId};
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

/// Something that appears and must not keep the reader waiting (a tooltip):
/// [`DURATION_FAST`], standard curve.
pub fn fade_in() -> Animation {
    animation(DURATION_FAST, metrics::EASING_STANDARD)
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
    let (duration, curve) = match open {
        true => (DURATION_BASE, metrics::EASING_STANDARD),
        false => (DURATION_FAST, metrics::EASING_EXIT),
    };
    let duration = if still(cx) { Duration::ZERO } else { duration };
    Presence::new(id, open)
        .transition(Transition::new(duration).ease(move |t| metrics::cubic_bezier(curve, t)))
}

/// The side of its anchor a popup sits on. It opens by moving
/// [`metrics::SPACE_2`] away from the anchor; it closes by fading alone.
/// Nothing scales: GPUI cannot scale an element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slide {
    Below,
    Above,
    Left,
    Right,
}

/// A popup's place in its motion, this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupSample {
    pub opacity: f32,
    pub offset: Point<Pixels>,
    /// Closing: draw it, but it must not act (no handlers, no focus).
    pub leaving: bool,
}

impl PopupSample {
    /// Draws `child` at this opacity and offset without moving its siblings,
    /// covered while leaving so nothing in it can be pressed.
    pub fn wrap(self, child: impl IntoElement) -> Div {
        div()
            .relative()
            .left(self.offset.x)
            .top(self.offset.y)
            .opacity(self.opacity)
            .child(child)
            .when(self.leaving, |d| {
                d.child(div().absolute().top_0().left_0().size_full().occlude())
            })
    }
}

fn fast(curve: [f32; 4], cx: &App) -> Transition {
    let duration = if still(cx) {
        Duration::ZERO
    } else {
        DURATION_FAST
    };
    Transition::new(duration).ease(move |t| metrics::cubic_bezier(curve, t))
}

/// A popup that fades and slides in while `open` turns true and fades out
/// after it turns false, both [`DURATION_FAST`]. `None` once there is nothing
/// left to draw. Call it every frame the owner renders.
pub fn popup(
    id: impl Into<ElementId>,
    open: bool,
    slide: Slide,
    window: &mut Window,
    cx: &mut App,
) -> Option<PopupSample> {
    let id = id.into();
    // The share of the slide still to go, as last drawn; `None` while gone.
    let shown = window.use_keyed_state((id.clone(), "shown"), cx, |_, _| None::<f32>);
    let last = *shown.read(cx);
    if !open && last.is_none() {
        return None;
    }
    // A value transition keeps the running policy until it is retargeted, so
    // flipping `open` mid-way goes on from what is on screen.
    let opacity_id = ElementId::from((id.clone(), "popup-opacity"));
    let offset_id = ElementId::from((id, "popup-offset"));
    if last.is_none() {
        // A first sample adopts its target: start from the closed end.
        let policy = fast(metrics::EASING_STANDARD, cx);
        gpui_base::transition_with_status(opacity_id.clone(), 0.0, policy.clone(), window, cx);
        gpui_base::transition_with_status(offset_id.clone(), 1.0, policy, window, cx);
    }
    let (target, curve) = match open {
        true => (1.0, metrics::EASING_STANDARD),
        false => (0.0, metrics::EASING_EXIT),
    };
    let policy = fast(curve, cx);
    let opacity = gpui_base::transition_with_status(opacity_id, target, policy, window, cx);
    // A close only fades: the offset holds where it was.
    let (away, policy) = match last {
        Some(away) if !open => (away, Transition::new(Duration::ZERO)),
        _ => (0.0, fast(metrics::EASING_STANDARD, cx)),
    };
    let away = gpui_base::transition_with_status(offset_id, away, policy, window, cx).value;
    let draws = open
        || matches!(
            opacity.status,
            MotionStatus::Delayed | MotionStatus::Running
        );
    shown.update(cx, |shown, _| *shown = draws.then_some(away));
    if !draws {
        return None;
    }
    let away = metrics::SPACE_2 * away;
    let offset = match slide {
        Slide::Below => point(metrics::SPACE_0, -away),
        Slide::Above => point(metrics::SPACE_0, away),
        Slide::Left => point(away, metrics::SPACE_0),
        Slide::Right => point(-away, metrics::SPACE_0),
    };
    Some(PopupSample {
        opacity: opacity.value,
        offset,
        leaving: !open,
    })
}

/// [`popup`] for an owner that drops `value` to close: keeps the last one (in
/// window state) while it fades out, and lets go of it when done.
pub fn linger<T: Clone + 'static>(
    id: &'static str,
    value: Option<&T>,
    slide: Slide,
    window: &mut Window,
    cx: &mut App,
) -> Option<(T, PopupSample)> {
    let kept = window.use_keyed_state((ElementId::from(id), "kept"), cx, |_, _| None::<T>);
    if let Some(value) = value {
        kept.update(cx, |kept, _| *kept = Some(value.clone()));
    } else if kept.read(cx).is_none() {
        return None;
    }
    let Some(sample) = popup(id, value.is_some(), slide, window, cx) else {
        kept.update(cx, |kept, _| *kept = None);
        return None;
    };
    kept.read(cx).clone().map(|value| (value, sample))
}

/// 0 while off, 1 while on, easing between them on the standard curve.
pub fn toggle(id: &'static str, on: bool, window: &mut Window, cx: &mut App) -> f32 {
    let target = if on { 1.0 } else { 0.0 };
    glide((ElementId::from(id), "toggle"), target, window, cx).0
}

/// `target`, reached over [`DURATION_FAST`] from wherever `id` was last, and
/// whether it is still on the way.
pub fn glide<T: Interpolate + PartialEq + 'static>(
    id: impl Into<ElementId>,
    target: T,
    window: &mut Window,
    cx: &mut App,
) -> (T, bool) {
    let policy = fast(metrics::EASING_STANDARD, cx);
    let motion = gpui_base::transition_with_status(id.into(), target, policy, window, cx);
    let moving = matches!(motion.status, MotionStatus::Delayed | MotionStatus::Running);
    (motion.value, moving)
}
