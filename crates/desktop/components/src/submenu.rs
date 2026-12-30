//! Submenus: a select or choice list inside a menu opens beside its row.
//!
//! The rule (docs/design/README.md): the panel's top aligns with the row, it
//! sits to the right of the parent menu and flips to the left without room,
//! and the parent menu's size does not change when it opens. Any menu with a
//! submenu does the same: give the opening row a [`SubmenuAnchor`] probe, then
//! draw [`submenu`] as a child of the menu's root. [`menu_panel`] is the look
//! both the menu and the submenu share.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{AnyElement, App, Bounds, MouseDownEvent, Pixels, Window, canvas, div, prelude::*, px};
use themes::ActiveTheme as _;

use crate::motion::PopupSample;

/// The parent menu panel's padding plus its border: the row's bounds are
/// widened by it on both sides, so the submenu sits beside the menu's edge and
/// not over its padding.
fn menu_inset() -> Pixels {
    themes::metrics::SPACE_3 + themes::metrics::border_width_hairline()
}

/// The window bounds of the row that opens a submenu, recorded while it paints.
#[derive(Clone, Default)]
pub struct SubmenuAnchor(Rc<Cell<Option<Bounds<Pixels>>>>);

impl SubmenuAnchor {
    /// An element to add as a child of the (relatively positioned) row: it
    /// fills the row and records its bounds.
    pub fn probe(&self) -> impl IntoElement {
        let cell = self.0.clone();
        canvas(move |b, _, _| cell.set(Some(b)), |_, _, _, _| {})
            .absolute()
            .top_0()
            .left_0()
            .size_full()
    }

    /// The row's bounds as last painted.
    pub fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.0.get()
    }

    /// Whether a window point is on the row.
    pub fn contains(&self, p: &gpui::Point<Pixels>) -> bool {
        self.bounds().is_some_and(|b| b.contains(p))
    }

    /// The row widened by the parent menu's padding and border.
    fn edge(&self) -> Option<Bounds<Pixels>> {
        let b = self.bounds()?;
        let inset = menu_inset();
        Some(Bounds {
            origin: gpui::point(b.origin.x - inset, b.origin.y),
            size: gpui::size(b.size.width + inset * 2.0, b.size.height),
        })
    }
}

/// A menu panel: the popover look shared by menus and submenus. A `leaving`
/// one is no longer a menu to assistive technology.
pub fn menu_panel(
    id: &'static str,
    leaving: bool,
    children: Vec<AnyElement>,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let colors = cx.theme().colors();
    div()
        .id(id)
        .debug_selector(move || id.into())
        .when(!leaving, |d| d.role(gpui::Role::Menu))
        .occlude()
        // As wide as its longest entry, within the popover sizes.
        .min_w(themes::metrics::LAYOUT_POPOVER_SM)
        .max_w(themes::metrics::LAYOUT_POPOVER_LG)
        .p(themes::metrics::SPACE_3)
        .flex()
        .flex_col()
        .rounded(themes::metrics::radius_lg())
        .border(themes::metrics::border_width_hairline())
        .border_color(colors.border)
        .bg(colors.elevated_surface_background)
        .text_color(colors.text)
        .text_size(themes::metrics::font_size_sm())
        .shadow(crate::controls::shadow(crate::controls::Shadow::Md))
        .children(children)
}

/// A submenu panel floated beside the row `anchor` records, as `sample` draws
/// it. `on_close` runs on a press outside the panel, except on the anchor row itself (its own press
/// toggles the submenu).
pub fn submenu(
    id: &'static str,
    anchor: &SubmenuAnchor,
    children: Vec<AnyElement>,
    sample: PopupSample,
    on_close: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let mut at = gpui::anchored()
        .anchor(gpui::Anchor::TopLeft)
        .snap_to_window_with_margin(themes::metrics::SPACE_4);
    if let Some(edge) = anchor.edge() {
        at = at
            .attach(edge, gpui::Anchor::TopRight)
            .offset(gpui::point(themes::metrics::SPACE_2, px(0.0)));
    }
    let row = anchor.clone();
    let mut panel = menu_panel(id, sample.leaving, children, cx);
    if !sample.leaving {
        panel = panel.on_mouse_down_out(move |e, window, cx| {
            if !row.contains(&e.position) {
                on_close(e, window, cx);
            }
        });
    }
    // A deferred draw does not inherit opacity: the sample carries the
    // parent menu's fade too.
    gpui::deferred(at.child(sample.wrap(panel))).beyond_window()
}
