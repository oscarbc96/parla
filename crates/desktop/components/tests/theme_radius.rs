//! A view draws the corner radius the theme file sets.

use components::controls::check_box;
use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, VisualTestContext, Window, div,
};
use themes::ActiveTheme as _;

use crate::common;

struct Ticked;

impl Render for Ticked {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        div()
            .flex()
            .flex_col()
            .items_start()
            .size_full()
            .child(check_box(true, &colors, colors.border).debug_selector(|| "box".to_string()))
    }
}

/// The top left corner radius, in logical px, of the box drawn at `box`.
fn corner(cx: &mut VisualTestContext) -> f32 {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let b = cx.debug_bounds("box").expect("check box drawn");
    let (scale, quads) = cx.update(|w, _| (w.scale_factor(), w.painted_quads()));
    // A box is painted as several quads over its bounds (a square one as plain
    // strips without border widths): the radius is the largest among them.
    let near = |a: f32, b: gpui::Pixels| (a - b.as_f32() * scale).abs() < 1.0;
    let radius = quads
        .iter()
        .filter(|q| {
            near(q.bounds.origin.x.0, b.origin.x)
                && near(q.bounds.origin.y.0, b.origin.y)
                && near(q.bounds.size.width.0, b.size.width)
        })
        .map(|q| q.corner_radii.top_left.0 / scale)
        .reduce(f32::max);
    radius.expect("the box's quad")
}

#[gpui::test]
fn a_check_box_has_the_radius_of_the_theme(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_view, vcx) = cx.add_window_view(|_, _| Ticked);
    assert_eq!(corner(vcx), 6.0);
    for (style, radius) in [(r#""radius.sm": 0"#, 0.0), (r#""radius.sm": 9"#, 9.0)] {
        vcx.update(|_, cx| common::apply_theme(cx, style));
        assert_eq!(corner(vcx), radius, "{style}");
    }
}
