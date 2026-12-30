//! A view draws the border width the theme file sets.

use components::controls::check_box;
use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, VisualTestContext, Window, div,
};
use themes::ActiveTheme as _;

use crate::common;

struct Unticked;

impl Render for Unticked {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        div().flex().flex_col().items_start().size_full().child(
            check_box("box", false, &colors, colors.border).debug_selector(|| "box".to_string()),
        )
    }
}

/// The top border width, in logical px, drawn at `box`.
fn border(cx: &mut VisualTestContext) -> f32 {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let b = cx.debug_bounds("box").expect("check box drawn");
    let (scale, quads) = cx.update(|w, _| (w.scale_factor(), w.painted_quads()));
    let near = |a: f32, b: gpui::Pixels| (a - b.as_f32() * scale).abs() < 1.0;
    quads
        .iter()
        .filter(|q| {
            near(q.bounds.origin.x.0, b.origin.x)
                && near(q.bounds.origin.y.0, b.origin.y)
                && near(q.bounds.size.width.0, b.size.width)
        })
        .map(|q| q.border_widths.top.0 / scale)
        .reduce(f32::max)
        .expect("the box's quad")
}

#[gpui::test]
fn a_check_box_has_the_hairline_of_the_theme(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_view, vcx) = cx.add_window_view(|_, _| Unticked);
    assert_eq!(border(vcx), 1.0, "an absent key keeps the default");
    vcx.update(|_, cx| common::apply_theme(cx, r#""border.width.hairline": 2"#));
    assert_eq!(border(vcx), 2.0);
    vcx.update(|_, cx| common::apply_theme(cx, r#""radius.sm": 6"#));
    assert_eq!(border(vcx), 1.0, "an absent key keeps the default");
}
