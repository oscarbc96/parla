//! The slide of a pane that opens or closes (`docs/design/motion.md`, Pane
//! split). Only the drawing moves: the tree, the focus, the hit areas and the
//! panes' sizes are final from the first frame, and a [`PaneGround`] covers
//! what the moving line has not reached, so no text wraps again on the way. A
//! closed pane is gone at once; the line runs over the ground it leaves.
//!
//! Only [`slide_open`](RootView::slide_open) and
//! [`slide_closed`](RootView::slide_closed) start one. Whatever else moves a
//! divider or a pane (a drag, a resize, a zoom, a swap, a workspace that
//! goes) ends them. A close under zoom starts none: the others just come back.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use components::motion;
use components::pane_ground::PaneGround;
use gpui::{AnyElement, App, Context, IntoElement, Pixels, Styled as _, Window, canvas};
use gpui::{ParentElement as _, div, px};
use themes::metrics as m;

use super::RootView;
use crate::split::{Axis, Node, PaneId, Rect, Rects};

/// One line on its way, in the pixels of the area the panes share.
#[derive(Clone, Copy)]
struct Slide {
    axis: Axis,
    /// The line's two ends, across `axis`.
    across: (f32, f32),
    from: f32,
    to: f32,
    opening: bool,
    started: Instant,
}

impl Slide {
    /// Where the line is drawn; `None` once it is there.
    fn line(&self, now: Instant) -> Option<f32> {
        let (elapsed, all) = (now.duration_since(self.started), m::duration_slow());
        if elapsed >= all {
            return None;
        }
        let t = elapsed.as_secs_f32() / all.as_secs_f32();
        let done = m::cubic_bezier(m::easing_standard(), t);
        Some(self.from + (self.to - self.from) * done)
    }

    /// The same line: along `axis`, resting at `to`, with these ends.
    fn is(&self, axis: Axis, to: f32, across: (f32, f32)) -> bool {
        self.axis == axis
            && near(self.to, to)
            && near(self.across.0, across.0)
            && near(self.across.1, across.1)
    }

    /// The panes right after the divider this one opens still fill its length.
    fn fits(&self, rects: &Rects) -> bool {
        let behind: f32 = rects
            .values()
            .map(|r| (along(self.axis, r).0, across(self.axis, r)))
            .filter(|(start, _)| near(*start, self.to))
            .filter(|(_, (a, b))| *a > self.across.0 - 1.0 && *b < self.across.1 + 1.0)
            .map(|(_, (a, b))| b - a)
            .sum();
        near(behind, self.across.1 - self.across.0)
    }
}

/// The lines on their way.
#[derive(Default)]
pub(super) struct Slides {
    /// The area they were measured in: in another one they are over.
    area: Option<Rect>,
    lines: Vec<Slide>,
    /// How tall the panes were last drawn, less than the area under a banner.
    height: Rc<Cell<Pixels>>,
}

impl Slides {
    /// The panes are where they belong.
    pub(super) fn end(&mut self) {
        self.lines.clear();
    }

    /// Takes out the line `f` picks and says where it is drawn.
    fn take(&mut self, now: Instant, f: impl Fn(&Slide) -> bool) -> Option<f32> {
        let at = self.lines.iter().position(f)?;
        self.lines.remove(at).line(now)
    }
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1.0
}

/// The start and end of `r` along `axis`.
fn along(axis: Axis, r: &Rect) -> (f32, f32) {
    match axis {
        Axis::Row => (r.x, r.x + r.width),
        Axis::Column => (r.y, r.y + r.height),
    }
}

fn across(axis: Axis, r: &Rect) -> (f32, f32) {
    match axis {
        Axis::Row => along(Axis::Column, r),
        Axis::Column => along(Axis::Row, r),
    }
}

/// The axis of the split `id` is a direct half of, and whether it is the first.
fn half(node: &Node, id: PaneId) -> Option<(Axis, bool)> {
    let Node::Split {
        axis,
        first,
        second,
        ..
    } = node
    else {
        return None;
    };
    let is = |n: &Node| matches!(n, Node::Leaf(leaf) if *leaf == id);
    if is(first) || is(second) {
        return Some((*axis, is(first)));
    }
    half(first, id).or_else(|| half(second, id))
}

impl RootView {
    /// Pane `id` was just split off along `axis`: it grows from the divider.
    pub(super) fn slide_open(&mut self, id: PaneId, axis: Axis, window: &Window, cx: &App) {
        self.end_stale_slides(window, cx);
        if motion::still(cx) || self.aggregate.is_some() {
            return;
        }
        let rects = self.pane_rects(window, cx);
        let Some(rect) = rects.get(&id) else {
            return;
        };
        let now = cx.background_executor().now();
        let ((start, end), across) = (along(axis, rect), across(axis, rect));
        // A pane still closing there turns around.
        let from = self
            .slides
            .take(now, |s| !s.opening && s.is(axis, end, across));
        self.slides.lines.push(Slide {
            axis,
            across,
            from: from.unwrap_or(end),
            to: start,
            opening: true,
            started: now,
        });
    }

    /// Runs `close` and, when that took pane `id` away, lets its divider slide
    /// over the place it had.
    pub(super) fn slide_closed(
        &mut self,
        id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
        close: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>),
    ) {
        self.end_stale_slides(window, cx);
        // Under a zoom the panes are not where the tree has them.
        let zoomed = self.tree.zoomed().is_some();
        let was = half(self.tree.root(), id).zip(self.pane_rects(window, cx).get(&id).copied());
        close(self, window, cx);
        let Some(((axis, first), rect)) = was.filter(|_| !self.panes.contains_key(&id)) else {
            return;
        };
        let _ = zoomed;
        if motion::still(cx) || self.aggregate.is_some() {
            self.slides.end();
            return;
        }
        let now = cx.background_executor().now();
        let ((start, end), across) = (along(axis, &rect), across(axis, &rect));
        let (divider, to) = if first { (end, start) } else { (start, end) };
        // The divider may still be on its way there.
        let from = self
            .slides
            .take(now, |s| s.opening && s.is(axis, divider, across));
        let rects = self.pane_rects(window, cx);
        self.slides.lines.retain(|s| !s.opening || s.fits(&rects));
        self.slides.lines.push(Slide {
            axis,
            across,
            from: from.unwrap_or(divider),
            to,
            opening: false,
            started: now,
        });
    }

    /// Whether a slide is kept, arrived or not: unlike what is drawn, no clock
    /// changes it (a test hook).
    #[doc(hidden)]
    pub fn slide_kept(&self) -> bool {
        !self.slides.lines.is_empty()
    }

    /// Drops the lines that arrived, and all of them when the panes no longer
    /// share the area they started in.
    pub(super) fn end_stale_slides(&mut self, window: &Window, cx: &App) {
        if self.slides.lines.is_empty() {
            self.slides.area = None;
        }
        let area = self.panes_area(window, cx);
        if self.slides.area.replace(area) != Some(area) {
            self.slides.end();
        }
        let now = cx.background_executor().now();
        self.slides.lines.retain(|s| s.line(now).is_some());
    }

    /// The area the lines move in; `None` when the panes are in their place.
    fn slides_area(&self, window: &Window, cx: &App) -> Option<Rect> {
        let area = self.slides.area.filter(|_| !self.slides.lines.is_empty())?;
        // Another area (a resize, the sidebar): the panes are in their place.
        (!motion::still(cx) && area == self.panes_area(window, cx)).then_some(area)
    }

    /// Whether [`pane_grounds`](Self::pane_grounds) draws any this frame.
    fn pane_grounds_shown(&self, window: &Window, cx: &App) -> bool {
        let now = cx.background_executor().now();
        self.slides_area(window, cx).is_some()
            && self.slides.lines.iter().any(|s| s.line(now).is_some())
    }

    /// The grounds over the panes this frame, and the next frame while there
    /// are any.
    pub(super) fn pane_grounds(&self, window: &Window, cx: &App) -> Vec<AnyElement> {
        let Some(area) = self.slides_area(window, cx) else {
            return Vec::new();
        };
        let now = cx.background_executor().now();
        let grounds: Vec<_> = self
            .slides
            .lines
            .iter()
            .filter_map(|s| Some((s, s.line(now)?)))
            .enumerate()
            .map(|(i, (s, line))| {
                let (length, breadth, axis) = match s.axis {
                    Axis::Row => (area.width, area.height, gpui::Axis::Horizontal),
                    Axis::Column => (area.height, area.width, gpui::Axis::Vertical),
                };
                let ground = PaneGround {
                    axis,
                    across: (s.across.0 / breadth, s.across.1 / breadth),
                    line: line / length,
                    rest: s.to / length,
                    opening: s.opening,
                };
                ground.draw(i, cx).into_any_element()
            })
            .collect();
        if !grounds.is_empty() {
            window.request_animation_frame();
        }
        grounds
    }

    /// Notes how tall the panes are, for [`last_pane_grounds`](Self::last_pane_grounds).
    pub(super) fn measure_panes(&self) -> AnyElement {
        let height = self.slides.height.clone();
        canvas(
            move |bounds, _, _| height.set(bounds.size.height),
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
        .into_any_element()
    }

    /// [`pane_grounds`](Self::pane_grounds) when the window is back to one
    /// pane, which is drawn without a grid: over it and its side panel, and
    /// below the banners the panes were under.
    pub(super) fn last_pane_grounds(&self, window: &Window, cx: &App) -> Option<AnyElement> {
        if self.is_split() || self.aggregate.is_some() || self.slides.lines.is_empty() {
            return None;
        }
        Some(
            div()
                .absolute()
                .left(px(0.0))
                .right(px(0.0))
                .bottom(px(0.0))
                .h(self.slides.height.get())
                .children(self.pane_grounds(window, cx))
                .into_any_element(),
        )
    }

    /// Keeps `toasts` over the grounds, which are drawn after the panes: they
    /// are painted last while a line moves. An open dialog stays above both,
    /// so under one they keep their place.
    pub(super) fn over_pane_grounds(
        &self,
        toasts: impl IntoElement,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let dialog = self.overlay_open() || self.profile_editor.is_some() || self.forward.is_some();
        if !dialog && self.pane_grounds_shown(window, cx) {
            gpui::deferred(toasts).into_any_element()
        } else {
            toasts.into_any_element()
        }
    }
}
