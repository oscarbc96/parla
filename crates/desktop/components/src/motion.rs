//! One way to animate: the reduced-motion check, the presets built from the
//! `motion.*` tokens (or the theme's keys) and the mount/unmount wrapper. The rules and the plan
//! are in `docs/design/motion.md`.
//!
//! `crate::motion(cx)` is the frozen-harness switch alone; views ask
//! [`still`], which also covers reduced motion.

use std::time::Duration;

use gpui::{Animation, AnimationExt as _, AnyElement, App, ElementId, IntoElement, Styled, Window};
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
