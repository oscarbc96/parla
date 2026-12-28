//! The rounded ground behind commands, mentions, channels and inline code,
//! shared by the composer and sent messages.

use std::ops::Range;

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, Hsla, InspectorElementId,
    LayoutId, PaintQuad, Pixels, Point, TextLayout, Window, fill, point, px, size,
};
use themes::metrics::{SPACE_1, radius_full};

/// The pill around one row of glyphs (`row` is their line box): a little air
/// either side, and a hairline off the top and bottom so two lines of pills
/// do not touch.
pub fn pill(row: Bounds<Pixels>) -> Bounds<Pixels> {
    Bounds::new(
        row.origin + point(-SPACE_1, px(1.0)),
        size(
            row.size.width + SPACE_1 * 2.0,
            row.size.height - px(1.0) * 2.0,
        ),
    )
}

/// `radius` capped at half the shorter side of a box: `paint_quad` does not
/// clamp an oversized radius as a `div` does, so a theme's radius goes through
/// this before it is painted by hand.
pub fn fitted_radius(radius: Pixels, width: Pixels, height: Pixels) -> Pixels {
    radius.min(width.min(height) / 2.0)
}

/// Fully round ends for `pill`.
pub fn pill_radius(pill: Bounds<Pixels>) -> Pixels {
    fitted_radius(radius_full(), pill.size.width, pill.size.height)
}

/// The quad that paints the pill of `row` in `color`.
pub fn quad(row: Bounds<Pixels>, color: Hsla) -> PaintQuad {
    let bounds = pill(row);
    fill(bounds, color).corner_radii(pill_radius(bounds))
}

/// The line boxes of `range` of `text`, one per row it covers. `position` gives
/// where an index is drawn; at a wrap it is the end of the upper row, so a
/// glyph that starts a row starts at `left`.
pub fn row_rects(
    text: &str,
    range: Range<usize>,
    position: impl Fn(usize) -> Option<Point<Pixels>>,
    left: Pixels,
    line_height: Pixels,
) -> Vec<Bounds<Pixels>> {
    let mut rows: Vec<Bounds<Pixels>> = Vec::new();
    let Some(part) = text.get(range.clone()) else {
        return rows;
    };
    for (i, c) in part.char_indices() {
        let start = range.start + i;
        let (Some(a), Some(b)) = (position(start), position(start + c.len_utf8())) else {
            continue;
        };
        let x = if a.y == b.y { a.x } else { left };
        match rows.last_mut() {
            Some(r) if r.origin.y == b.y => r.size.width = b.x - r.origin.x,
            _ => rows.push(Bounds::new(point(x, b.y), size(b.x - x, line_height))),
        }
    }
    rows
}

/// A text element with pills painted under some of its ranges.
pub(crate) struct ChipText {
    pub text: gpui::SharedString,
    pub layout: TextLayout,
    pub chips: Vec<(Range<usize>, Hsla)>,
    pub child: AnyElement,
}

impl Element for ChipText {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let left = self.layout.bounds().left();
        let line_height = self.layout.line_height();
        for (range, color) in &self.chips {
            let at = |i| self.layout.position_for_index(i);
            for row in row_rects(&self.text, range.clone(), at, left, line_height) {
                window.paint_quad(quad(row, *color));
            }
        }
        self.child.paint(window, cx);
    }
}
