//! What a sliding pane divider leaves behind it (`docs/design/motion.md`,
//! Pane split): the panes already have their final place, and the bare ground
//! between a pane's edge and the moving line covers the rest of it.

use gpui::prelude::*;
use gpui::{App, Axis, Div, div, px, relative};
use themes::ActiveTheme as _;

/// The ground of one moving line, in shares of the area the panes have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneGround {
    /// The way the line moves.
    pub axis: Axis,
    /// From where to where the line stands, across `axis`.
    pub across: (f32, f32),
    /// Where the line is drawn.
    pub line: f32,
    /// Where it comes to rest: the ground closes there.
    pub rest: f32,
    /// A pane opens: the divider at `rest` is this line, drawn only once.
    pub opening: bool,
}

impl PaneGround {
    /// Goes over the panes, inside the box they share. It takes no presses:
    /// they act on the pane under it.
    pub fn draw(&self, index: usize, cx: &App) -> Div {
        let colors = cx.theme().colors();
        let (start, end) = (self.rest.min(self.line), self.rest.max(self.line));
        let line_last = self.line >= self.rest;
        // The first pixel of a pane that is not at the edge is a divider.
        let after_divider = |at: f32| px(if at > 0.0 { 1.0 } else { 0.0 });
        let lead = if line_last && !self.opening {
            after_divider(start)
        } else {
            px(0.0)
        };
        let tail = px(if line_last { -1.0 } else { 0.0 });
        let side = after_divider(self.across.0);
        let (from, to) = self.across;
        div()
            .debug_selector(move || format!("pane-ground-{index}"))
            .absolute()
            .bg(colors.editor_background)
            .border_color(colors.border)
            .map(|d| match self.axis {
                Axis::Horizontal => d
                    .left(relative(start))
                    .right(relative(1.0 - end))
                    .top(relative(from))
                    .bottom(relative(1.0 - to))
                    .ml(lead)
                    .mr(tail)
                    .mt(side)
                    .map(|d| {
                        if line_last {
                            d.border_r(themes::metrics::border_width_hairline())
                        } else {
                            d.border_l(themes::metrics::border_width_hairline())
                        }
                    }),
                Axis::Vertical => d
                    .top(relative(start))
                    .bottom(relative(1.0 - end))
                    .left(relative(from))
                    .right(relative(1.0 - to))
                    .mt(lead)
                    .mb(tail)
                    .ml(side)
                    .map(|d| {
                        if line_last {
                            d.border_b(themes::metrics::border_width_hairline())
                        } else {
                            d.border_t(themes::metrics::border_width_hairline())
                        }
                    }),
            })
    }
}
