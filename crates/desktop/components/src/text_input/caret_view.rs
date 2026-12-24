//! The caret of a [`super::TextInput`] as a view of its own, so a blink tick
//! rebuilds only this one-quad view and not the input around it. State is the
//! restart time and at most one pending timer, armed while drawing.
//!
//! The text element lays the caret out and hands its bounds over through
//! [`Slot::place`]; this view, drawn right after it, paints the quad there.

use std::{cell::Cell, rc::Rc};

use web_time::Instant;

use gpui::{
    App, AppContext as _, Bounds, ContentMask, Context, Entity, FocusHandle, IntoElement, Pixels,
    Render, Styled as _, Task, WeakEntity, Window, canvas, fill,
};
use themes::ActiveTheme;

use crate::{Motion, caret, motion};

pub(crate) struct Caret {
    focus: FocusHandle,
    /// The last input, focus or activation: the blink restarts from here.
    since: Option<Instant>,
    timer: Option<Task<()>>,
    /// The opacity of the last render.
    opacity: f32,
    renders: usize,
    /// The caret and the text box clipping it, in window coordinates, as the
    /// text element last laid them out.
    at: Rc<Cell<Placed>>,
    /// Where the last paint drew it.
    painted: Rc<Cell<Placed>>,
    /// Restarted, and not drawn since.
    restarted: Rc<Cell<bool>>,
}

/// The caret and the box clipping it, in window coordinates.
pub(crate) type Placed = Option<(Bounds<Pixels>, Bounds<Pixels>)>;

/// The text element's side of the caret: where to paint it, handed over
/// without reading the caret entity, which would make every blink tick
/// rebuild the input too.
#[derive(Clone)]
pub(crate) struct Slot {
    at: Rc<Cell<Placed>>,
    painted: Rc<Cell<Placed>>,
    restarted: Rc<Cell<bool>>,
    caret: WeakEntity<Caret>,
}

impl Slot {
    /// Whether the blink was restarted and the caret not drawn since: the
    /// frame being drawn then shows it solid, and needs no other after it.
    pub(crate) fn restarted(&self) -> bool {
        self.restarted.get()
    }

    /// Records where the caret goes. When this frame replayed the caret's
    /// last paint elsewhere, it is drawn again once the frame is done.
    pub(crate) fn place(&self, at: Placed, cx: &mut App) {
        if self.at.replace(at) == at {
            return;
        }
        let (painted, caret) = (self.painted.clone(), self.caret.clone());
        // A notify while drawing schedules no frame: check after it.
        cx.spawn(async move |cx| {
            if painted.get() != at {
                caret.update(cx, |_, cx| cx.notify()).ok();
            }
        })
        .detach();
    }
}

/// A caret for the input focused by `focus`, and its slot.
pub(crate) fn new(focus: FocusHandle, cx: &mut App) -> (Entity<Caret>, Slot) {
    let (at, painted) = (Rc::<Cell<Placed>>::default(), Rc::<Cell<Placed>>::default());
    let restarted = Rc::<Cell<bool>>::default();
    let caret = cx.new(|_| Caret {
        focus,
        since: None,
        timer: None,
        opacity: 1.0,
        renders: 0,
        at: at.clone(),
        painted: painted.clone(),
        restarted: restarted.clone(),
    });
    let slot = Slot {
        at,
        painted,
        restarted,
        caret: caret.downgrade(),
    };
    (caret, slot)
}

impl Caret {
    /// Shows the caret solid and starts the blink over.
    pub(crate) fn restart(&mut self, cx: &mut Context<Self>) {
        self.since = Some(cx.background_executor().now());
        self.timer = None;
        self.restarted.set(true);
        cx.notify();
    }

    /// Drops the pending timer; the text paints the caret solid meanwhile.
    pub(crate) fn stop(&mut self) {
        self.timer = None;
        self.opacity = 1.0;
    }

    pub(crate) fn opacity(&self) -> f32 {
        self.opacity
    }

    pub(crate) fn timer_armed(&self) -> bool {
        self.timer.is_some()
    }

    pub(crate) fn renders(&self) -> usize {
        self.renders
    }
}

impl Render for Caret {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        self.restarted.set(false);
        let rate = caret::caret_blink(cx);
        // Nothing placed: a selection, or not focused.
        let live = self.at.get().is_some()
            && self.focus.is_focused(window)
            && window.is_window_active()
            && motion(cx) != Motion::Frozen
            && !cx.reduce_motion();
        match rate.filter(|_| live) {
            None => {
                self.opacity = 1.0;
                self.timer = None;
            }
            Some(rate) => {
                let now = cx.background_executor().now();
                let since = *self.since.get_or_insert(now);
                let frame = caret::frame(rate, now.saturating_duration_since(since));
                self.opacity = frame.opacity;
                match frame.next {
                    None => self.timer = None,
                    Some(next) if self.timer.is_none() => {
                        self.timer = Some(cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(next).await;
                            this.update(cx, |this, cx| {
                                this.timer = None;
                                cx.notify();
                            })
                            .ok();
                        }));
                    }
                    Some(_) => {}
                }
            }
        }
        let color = cx.theme().colors().text.opacity(self.opacity);
        let (at, painted) = (self.at.clone(), self.painted.clone());
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                painted.set(at.get());
                if let Some((caret, mask)) = at.get() {
                    window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
                        window.paint_quad(fill(caret, color))
                    });
                }
            },
        )
        .absolute()
        .size_full()
    }
}
