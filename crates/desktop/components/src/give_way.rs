//! A flex item that gives up its width before its neighbours.

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Size, Style, Window, point,
};

/// Builds the narrow form for the width that is left.
type Tight = dyn FnMut(Pixels, &mut App) -> AnyElement;

/// Draws `full` at its own width. In a row that is too tight it shrinks down to
/// `floor` and draws `tight(width)` instead: a cut label, an icon. Flex rows
/// count a text's whole width as its minimum, so `min_w_0` alone cannot do
/// this.
pub(crate) struct GiveWay {
    full: AnyElement,
    tight: Box<Tight>,
    floor: Pixels,
}

impl GiveWay {
    pub(crate) fn new(
        full: impl IntoElement,
        floor: Pixels,
        tight: impl FnMut(Pixels, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            full: full.into_any_element(),
            tight: Box::new(tight),
            floor,
        }
    }
}

impl Element for GiveWay {
    type RequestLayoutState = Pixels;
    type PrepaintState = Option<AnyElement>;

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
    ) -> (LayoutId, Pixels) {
        let max = Size {
            width: AvailableSpace::MaxContent,
            height: AvailableSpace::MaxContent,
        };
        let full = self.full.layout_as_root(max, window, cx);
        let floor = self.floor.min(full.width);
        let id =
            window.request_measured_layout(Style::default(), move |known, available, _, _| Size {
                width: known.width.unwrap_or(match available.width {
                    AvailableSpace::MinContent => floor,
                    AvailableSpace::MaxContent => full.width,
                    AvailableSpace::Definite(w) => w.clamp(floor, full.width),
                }),
                height: full.height,
            });
        (id, full.width)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        full: &mut Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        // Layout rounds to device pixels: half a pixel short is still whole.
        // design: allow a rounding tolerance, not chrome
        if bounds.size.width + gpui::px(0.5) >= *full {
            self.full.prepaint_at(bounds.origin, window, cx);
            return None;
        }
        let mut tight = (self.tight)(bounds.size.width, cx);
        let space = bounds.size.map(AvailableSpace::Definite);
        let drawn = tight.layout_as_root(space, window, cx);
        // Against the right edge, beside what follows.
        let origin = point(bounds.right() - drawn.width, bounds.top());
        tight.prepaint_at(origin, window, cx);
        Some(tight)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Pixels,
        tight: &mut Option<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        match tight {
            Some(tight) => tight.paint(window, cx),
            None => self.full.paint(window, cx),
        }
    }
}
