//! The border around the region this person shares: a two-tone frame in a
//! click-through window just outside the captured rectangle, so the crop
//! never sees it. The outer line is the signal colour and the inner hairline
//! the background, so the frame shows on light and dark content alike (the
//! focus colour alone vanishes on white in the Dark theme). Static: it never
//! repaints on its own.

use gpui::{Context, IntoElement, Render, Window, div, prelude::*};
use themes::{ActiveTheme as _, metrics, parla_tokens};

pub struct RegionBorder;

impl Render for RegionBorder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let signal = parla_tokens(theme).signal;
        let background = theme.colors().background;
        // The window is the frame's outer edge; the hairline is its inner edge.
        div()
            .size_full()
            .border(metrics::SPACE_1)
            .border_color(signal)
            .child(
                div()
                    .size_full()
                    .border(metrics::border_width_hairline())
                    .border_color(background),
            )
    }
}
