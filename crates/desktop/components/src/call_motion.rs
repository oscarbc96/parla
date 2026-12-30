//! What moves in a call (`docs/design/motion.md`): something that just changed
//! is marked for the length of its animation, and the mark goes away with one
//! one-shot timer. A view draws the animation only while the mark is there, so
//! a settled view is the plain one, asks for no frame and cannot replay it.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Context, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, SharedString, Styled as _, Task, Window, div,
};
use themes::metrics::{self, duration_base, duration_fast};

use crate::icon::{Icon, IconName};
use crate::motion;

/// Nothing in this window should move: reduced motion, a frozen harness, or a
/// window nobody is looking at (`cpu.anim`).
pub(crate) fn quiet(window: &Window, cx: &App) -> bool {
    motion::still(cx) || !window.is_window_active()
}

struct Mark<K, D> {
    key: K,
    data: D,
    epoch: usize,
    _expiry: Task<()>,
}

/// The things that are animating right now.
pub(crate) struct Marks<K, D = ()> {
    items: Vec<Mark<K, D>>,
    next: usize,
}

impl<K, D> Default for Marks<K, D> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            next: 0,
        }
    }
}

impl<K: PartialEq + 'static, D: 'static> Marks<K, D> {
    /// Marks `key` for `duration`; `at` finds these marks in the view again
    /// when the time is up.
    pub(crate) fn start<V: 'static>(
        &mut self,
        key: K,
        data: D,
        duration: Duration,
        at: fn(&mut V) -> &mut Self,
        cx: &mut Context<V>,
    ) {
        self.next += 1;
        let epoch = self.next;
        let expiry = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(duration).await;
            this.update(cx, |view, cx| {
                at(view).items.retain(|m| m.epoch != epoch);
                cx.notify();
            })
            .ok();
        });
        self.cancel(&key);
        self.items.push(Mark {
            key,
            data,
            epoch,
            _expiry: expiry,
        });
    }

    fn cancel(&mut self, key: &K) {
        self.items.retain(|m| m.key != *key);
    }

    pub(crate) fn clear(&mut self) {
        self.items.clear();
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The animation of `key`: a number that is new each time it starts (for
    /// the element id) and what was marked.
    pub(crate) fn get(&self, key: &K) -> Option<(usize, &D)> {
        self.items
            .iter()
            .find(|m| m.key == *key)
            .map(|m| (m.epoch, &m.data))
    }

    /// Every mark, oldest first.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (usize, &D)> {
        self.items.iter().map(|m| (m.epoch, &m.data))
    }
}

/// Everyone in a call by their id, with what is drawn of those shown (`None`:
/// behind the "+N").
type People<D> = Vec<(SharedString, Option<D>)>;

/// Who is in a call, to tell who just arrived and who just left.
pub(crate) struct Roster<D> {
    seen: Option<People<D>>,
    /// Arriving: `true` pops in, `false` (your own tile) fades in.
    pub(crate) arrived: Marks<SharedString, bool>,
    /// Leaving: still drawn while it fades out.
    pub(crate) gone: Marks<SharedString, D>,
}

impl<D> Default for Roster<D> {
    fn default() -> Self {
        Self {
            seen: None,
            arrived: Marks::default(),
            gone: Marks::default(),
        }
    }
}

impl<D: Clone + 'static> Roster<D> {
    /// Forgets everyone: the next [`Self::sync`] is a fresh start.
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Takes who is there now. `own` is your id, where you are listed. The
    /// first call only remembers them, except that in a call that has just
    /// `started` your own tile arrives.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sync<V: 'static>(
        &mut self,
        now: People<D>,
        own: Option<&SharedString>,
        started: bool,
        quiet: bool,
        arrived: fn(&mut V) -> &mut Marks<SharedString, bool>,
        gone: fn(&mut V) -> &mut Marks<SharedString, D>,
        cx: &mut Context<V>,
    ) {
        let before = match (self.seen.take(), own.filter(|_| started)) {
            (Some(before), _) => before,
            (None, Some(own)) => now.iter().filter(|(id, _)| id != own).cloned().collect(),
            (None, None) => {
                self.seen = Some(now);
                return;
            }
        };
        if quiet {
            self.arrived.clear();
            self.gone.clear();
            self.seen = Some(now);
            return;
        }
        let has = |list: &People<D>, id: &SharedString| list.iter().any(|(i, _)| i == id);
        for (id, data) in now.iter().filter(|(id, _)| !has(&before, id)) {
            self.gone.cancel(id);
            if data.is_some() {
                let pop = own != Some(id);
                self.arrived
                    .start(id.clone(), pop, duration_base(), arrived, cx);
            }
        }
        for (id, data) in before.iter().filter(|(id, _)| !has(&now, id)) {
            self.arrived.cancel(id);
            if let Some(data) = data {
                self.gone
                    .start(id.clone(), data.clone(), duration_fast(), gone, cx);
            }
        }
        self.seen = Some(now);
    }
}

/// Gives an avatar `size`, for faces that already draw what is in them.
pub(crate) fn resize(face: gpui::Stateful<gpui::Div>, size: Pixels) -> gpui::Stateful<gpui::Div> {
    face.size(size)
}

/// An avatar as it arrives: `face` is the settled avatar of `size`, which
/// `sized` draws at a given size, `ml` its
/// overlap with the one before it. A fading one is found by `fading` in tests.
pub(crate) fn arrive(
    face: gpui::Stateful<gpui::Div>,
    arrival: Option<(usize, &bool)>,
    size: Pixels,
    ml: Pixels,
    fading: String,
    sized: impl Fn(gpui::Stateful<gpui::Div>, Pixels) -> gpui::Stateful<gpui::Div> + 'static,
) -> AnyElement {
    match arrival {
        None => sized(face, size).ml(ml).into_any_element(),
        // A fixed slot, so the pop moves nothing around it.
        Some((epoch, true)) => div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(size)
            .ml(ml)
            .child(
                face.with_animation(("call-pop", epoch), motion::pop(), move |el, t| {
                    sized(el, size * (0.6 + 0.4 * t))
                }),
            )
            .into_any_element(),
        Some((epoch, false)) => div()
            .debug_selector(move || fading)
            .flex_none()
            .ml(ml)
            .child(sized(face, size).with_animation(
                ("call-fade-in", epoch),
                motion::enter(),
                |el, t| el.opacity(t),
            ))
            .into_any_element(),
    }
}

/// An avatar as it leaves.
pub(crate) fn leave(face: gpui::Stateful<gpui::Div>, epoch: usize, ml: Pixels) -> AnyElement {
    face.ml(ml)
        .with_animation(("call-fade-out", epoch), motion::exit(), |el, t| {
            el.opacity(1.0 - t)
        })
        .into_any_element()
}

/// `el` moving in once. It keeps this wrapper, under this one `id`, after the
/// motion is over (`running` is false), so the ids of what is in it do not
/// change and no press or focus is lost. A finished one asks for no frame.
pub(crate) fn once<E: IntoElement + 'static>(
    el: E,
    id: &'static str,
    running: bool,
    animation: Animation,
    apply: impl Fn(E, f32) -> E + 'static,
) -> AnyElement {
    // Over before it starts, should it be mounted again.
    let animation = if running {
        animation
    } else {
        // design: allow not a length of motion, only the shortest animation there is
        Animation::new(Duration::from_nanos(1))
    };
    el.with_animation(
        id,
        animation,
        move |el, t| {
            if running { apply(el, t) } else { el }
        },
    )
    .into_any_element()
}

/// Something that slides down 8 px into its place as it fades in.
pub(crate) fn slide_down(el: gpui::Div, running: bool) -> AnyElement {
    once(el, "call-slide", running, motion::enter(), |el, t| {
        el.relative().top(-metrics::SPACE_4 * (1.0 - t)).opacity(t)
    })
}

/// Which toggle a crossfade belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Toggle {
    Mute,
    Camera,
}

/// The mute and camera icons that are crossfading.
#[derive(Default)]
pub(crate) struct IconFades {
    seen: Option<[Option<bool>; 2]>,
    pub(crate) marks: Marks<u8>,
}

impl IconFades {
    /// Takes the state of both toggles (`None`: not offered). The first call
    /// only remembers them.
    pub(crate) fn sync<V: 'static>(
        &mut self,
        muted: Option<bool>,
        camera: Option<bool>,
        quiet: bool,
        at: fn(&mut V) -> &mut Marks<u8>,
        cx: &mut Context<V>,
    ) {
        let now = [muted, camera];
        let Some(before) = self.seen.replace(now) else {
            return;
        };
        if quiet {
            self.marks.clear();
            return;
        }
        for (i, (was, is)) in before.into_iter().zip(now).enumerate() {
            if was.is_some() && is.is_some() && was != is {
                self.marks.start(i as u8, (), duration_fast(), at, cx);
            }
        }
    }

    pub(crate) fn epoch(&self, toggle: Toggle) -> Option<usize> {
        self.marks.get(&(toggle as u8)).map(|(e, _)| e)
    }
}

/// `to`, crossfading from `from` while `epoch` marks the change. The fading
/// layer is found by `selector` in tests.
pub(crate) fn crossfade(
    selector: &'static str,
    epoch: Option<usize>,
    from: IconName,
    to: IconName,
    size: Pixels,
    color: Hsla,
) -> AnyElement {
    let icon = |name| Icon::new(name).size(size).color(color);
    let Some(epoch) = epoch else {
        return icon(to).into_any_element();
    };
    div()
        .relative()
        .flex_none()
        .size(size)
        .child(
            div()
                .debug_selector(move || selector.to_string())
                .absolute()
                .top_0()
                .left_0()
                .child(icon(from))
                .with_animation(("call-icon-out", epoch), motion::exit(), |el, t| {
                    el.opacity(1.0 - t)
                }),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .child(icon(to))
                .with_animation(("call-icon-in", epoch), motion::fade_in(), |el, t| {
                    el.opacity(t)
                }),
        )
        .into_any_element()
}
