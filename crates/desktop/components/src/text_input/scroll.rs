//! The vertical scroll of an input taller than its box: the offset the wheel,
//! the caret and the overlay scrollbar share.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Bounds, Pixels, Point, Size, point, px, size};
use gpui_base::scrollbar::ScrollbarHandle;
use themes::metrics;

/// The last painted geometry and how far down the text is scrolled.
#[derive(Clone, Copy, Default)]
pub(super) struct ScrollState {
    pub y: Pixels,
    pub content_height: Pixels,
    pub viewport: Bounds<Pixels>,
}

impl ScrollState {
    pub fn max(&self) -> Pixels {
        (self.content_height - self.viewport.size.height).max(px(0.0))
    }
}

#[derive(Clone, Default)]
pub(super) struct InputScroll(Rc<Cell<ScrollState>>);

impl InputScroll {
    pub fn get(&self) -> ScrollState {
        self.0.get()
    }

    pub fn set(&self, state: ScrollState) {
        self.0.set(state);
    }

    /// Scrolls to `y`, clamped to the text; whether the offset moved.
    pub fn scroll_to(&self, y: Pixels) -> bool {
        let mut s = self.get();
        let y = y.clamp(px(0.0), s.max());
        let moved = y != s.y;
        s.y = y;
        self.set(s);
        moved
    }
}

/// The scrollbar sits in the inset right of the text, not over it.
impl ScrollbarHandle for InputScroll {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        let v = self.get().viewport;
        Bounds::new(
            v.origin,
            size(v.size.width + metrics::SPACE_5, v.size.height),
        )
    }

    fn offset(&self) -> Point<Pixels> {
        point(px(0.0), -self.get().y)
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.scroll_to(-offset.y);
    }

    fn content_size(&self) -> Size<Pixels> {
        let s = self.get();
        size(
            s.viewport.size.width + metrics::SPACE_5,
            s.content_height.max(s.viewport.size.height),
        )
    }
}
