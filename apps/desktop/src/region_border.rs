//! The border around the region this person shares: a frame in the focus
//! colour in a click-through window just outside the captured rectangle, so
//! the crop never sees it. Static: it never repaints on its own.

use gpui::{Context, IntoElement, Render, Window, div, prelude::*};
use themes::{ActiveTheme as _, metrics};

pub struct RegionBorder;

impl Render for RegionBorder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        div()
            .size_full()
            .border(metrics::SPACE_1)
            .border_color(colors.border_focused)
    }
}
