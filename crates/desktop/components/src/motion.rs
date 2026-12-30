//! One way to animate: the reduced-motion check, the presets built from the
//! `motion.*` tokens (or the theme's keys) and the mount/unmount wrapper. The rules and the plan
//! are in `docs/design/motion.md`.
//!
//! `crate::motion(cx)` is the frozen-harness switch alone; views ask
//! [`still`], which also covers reduced motion.

use std::cell::RefCell;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Div, ElementId, Feedback, IntoElement, Pixels,
    Point, Styled, Window, div, point, prelude::*,
};
use gpui_base::{Interpolate, MotionStatus, Presence, Transition, TransitionId};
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

/// Something that appears and must not keep the reader waiting (a tooltip):
/// [`duration_fast`](metrics::duration_fast), standard curve.
pub fn fade_in() -> Animation {
    animation(duration_fast(), metrics::easing_standard())
}

/// Something that leaves: [`duration_fast`](metrics::duration_fast), exit curve.
pub fn exit() -> Animation {
    animation(duration_fast(), metrics::easing_exit())
}

/// A pop that overshoots. For scale only, never a size or an offset (the one
/// exception, a call avatar in a fixed slot, is in `docs/design/motion.md`).
pub fn pop() -> Animation {
    animation(duration_base(), metrics::easing_pop())
}

/// Press and hover feedback: [`duration_fast`], standard curve, held [`still`].
pub fn feedback() -> Feedback {
    Feedback {
        duration: duration_fast(),
        ease: |t| metrics::cubic_bezier(metrics::easing_standard(), t),
        still,
    }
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
        (duration_base(), metrics::easing_standard())
    } else {
        (duration_fast(), metrics::easing_exit())
    };
    let duration = if snap || still(cx) {
        Duration::ZERO
    } else {
        duration
    };
    // A `Transition` boxes its curve and every frame asks for one, so the last
    // of each direction is kept: a redraw with nothing moving allocates none.
    type Kept = Option<(Duration, [f32; 4], Transition)>;
    thread_local!(static KEPT: RefCell<[Kept; 2]> = const { RefCell::new([None, None]) });
    KEPT.with_borrow_mut(|kept| {
        let kept = &mut kept[usize::from(opening)];
        match kept {
            Some((d, c, transition)) if *d == duration && *c == curve => transition.clone(),
            _ => {
                // The bisection can end a hair short of 1, which would leave a
                // closed panel drawn at almost no width.
                let transition = Transition::new(duration).ease(move |t| {
                    if t < 1.0 {
                        metrics::cubic_bezier(curve, t)
                    } else {
                        1.0
                    }
                });
                *kept = Some((duration, curve, transition.clone()));
                transition
            }
        }
    })
}

/// The share of its size a popup opens from.
const POPUP_SCALE: f32 = 0.96;

/// The side of its anchor a popup sits on. It opens by moving
/// [`metrics::SPACE_2`] away from the anchor and growing from 0.96 of its size
/// about the edge next to it; it closes by fading alone.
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
    /// The share of its size it is painted at, and the point of it that stays
    /// put, as a fraction of its bounds.
    pub scale: f32,
    pub origin: Point<f32>,
    /// Closing: draw it, but it must not act (no handlers, no focus).
    pub leaving: bool,
}

impl PopupSample {
    /// The same motion without the scale, for a wide list under a text field:
    /// the rows being read only fade and rise.
    pub fn flat(self) -> Self {
        Self { scale: 1.0, ..self }
    }

    /// Draws `child` at this opacity, offset and scale without moving its
    /// siblings, covered while leaving so nothing in it can be pressed.
    pub fn wrap(self, child: impl IntoElement) -> Div {
        div()
            .relative()
            .left(self.offset.x)
            .top(self.offset.y)
            .opacity(self.opacity)
            .scale(self.scale, self.origin)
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
        duration_fast()
    };
    Transition::new(duration).ease(move |t| metrics::cubic_bezier(curve, t))
}

/// A popup that fades, slides and grows in while `open` turns true and fades out
/// after it turns false, both [`duration_fast`](metrics::duration_fast). `None` once there is nothing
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
        let policy = fast(metrics::easing_standard(), cx);
        gpui_base::transition_with_status(opacity_id.clone(), 0.0, policy.clone(), window, cx);
        gpui_base::transition_with_status(offset_id.clone(), 1.0, policy, window, cx);
    }
    let (target, curve) = match open {
        true => (1.0, metrics::easing_standard()),
        false => (0.0, metrics::easing_exit()),
    };
    let policy = fast(curve, cx);
    let opacity = gpui_base::transition_with_status(opacity_id, target, policy, window, cx);
    // A close only fades: the offset and the scale hold where they were.
    let (away, policy) = match last {
        Some(away) if !open => (away, Transition::new(Duration::ZERO)),
        _ => (0.0, fast(metrics::easing_standard(), cx)),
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
    let scale = 1.0 - (1.0 - POPUP_SCALE) * away;
    let away = metrics::SPACE_2 * away;
    let (offset, origin) = match slide {
        Slide::Below => (point(metrics::SPACE_0, -away), point(0.5, 0.0)),
        Slide::Above => (point(metrics::SPACE_0, away), point(0.5, 1.0)),
        Slide::Left => (point(away, metrics::SPACE_0), point(1.0, 0.5)),
        Slide::Right => (point(-away, metrics::SPACE_0), point(0.0, 0.5)),
    };
    Some(PopupSample {
        opacity: opacity.value,
        offset,
        scale,
        origin,
        leaving: !open,
    })
}

/// [`popup`] for an owner that drops `value` to close: keeps the last one (in
/// window state) while it fades out, and lets go of it when done.
pub fn linger<T: Clone + 'static>(
    id: impl Into<ElementId>,
    value: Option<&T>,
    slide: Slide,
    window: &mut Window,
    cx: &mut App,
) -> Option<(T, PopupSample)> {
    let id = id.into();
    let kept = window.use_keyed_state((id.clone(), "kept"), cx, |_, _| None::<T>);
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
pub fn toggle(id: impl Into<ElementId>, on: bool, window: &mut Window, cx: &mut App) -> f32 {
    let target = if on { 1.0 } else { 0.0 };
    glide((id.into(), "toggle"), target, window, cx).0
}

/// `target`, reached over [`duration_fast`](metrics::duration_fast) from wherever `id` was last, and
/// whether it is still on the way.
pub fn glide<T: Interpolate + PartialEq + 'static>(
    id: impl Into<ElementId>,
    target: T,
    window: &mut Window,
    cx: &mut App,
) -> (T, bool) {
    let policy = fast(metrics::easing_standard(), cx);
    let motion = gpui_base::transition_with_status(id.into(), target, policy, window, cx);
    let moving = matches!(motion.status, MotionStatus::Delayed | MotionStatus::Running);
    (motion.value, moving)
}

/// The hello of an empty view: `el` fades in with a 4 px rise over [`enter`],
/// once per mount of `id` (drawing it again does not replay it), and is in
/// place at once when [`still`].
pub fn hello<E>(id: impl Into<ElementId>, el: E, cx: &App) -> AnyElement
where
    E: IntoElement + Styled + 'static,
{
    if still(cx) {
        return el.into_any_element();
    }
    el.with_animation(id, enter(), |el, t| {
        if t >= 1.0 {
            el
        } else {
            el.top(metrics::SPACE_2 * (1.0 - t)).opacity(t)
        }
    })
    .into_any_element()
}

/// The opacity of the content at `key`, which a skeleton may stand in for.
/// Call it on every frame, with `loading` while the skeleton shows. Content
/// that replaces a skeleton goes from 0 to 1 over [`duration_fast`](metrics::duration_fast); content
/// that was there on the first frame, or that is [`still`], is 1.
pub fn handoff(key: impl Into<ElementId>, loading: bool, window: &mut Window, cx: &mut App) -> f32 {
    let key = key.into();
    // (a skeleton shows, how many skeletons have shown)
    let state = window.use_keyed_state(key.clone(), cx, |_, _| (false, 0usize));
    let (was_loading, mut loads) = *state.read(cx);
    if loading != was_loading {
        loads += usize::from(loading);
        state.update(cx, |s, _| *s = (loading, loads));
    }
    if loads == 0 || still(cx) {
        return 1.0;
    }
    let id = ElementId::NamedChild(key.into(), format!("load-{loads}").into());
    let curve = metrics::easing_standard();
    let sample = Presence::new(id, !loading)
        .transition(Transition::new(duration_fast()).ease(move |t| metrics::cubic_bezier(curve, t)))
        .sample(window, cx);
    if loading { 1.0 } else { sample.progress }
}
