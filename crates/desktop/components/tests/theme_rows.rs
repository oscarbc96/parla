//! A fixed-height menu row is as tall as today, or as the line box its theme
//! text draws when that is taller.

use components::settings_controls::{select_option, tag};
use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, Window, div, px,
};
use themes::ActiveTheme as _;

use crate::common;

struct Rows;

impl Render for Rows {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        div().flex().flex_col().size_full().child(
            select_option("menu-option", "Option", true, &colors)
                .debug_selector(|| "menu-row".to_string()),
        )
    }
}

#[gpui::test]
fn a_menu_row_holds_the_line_box_of_its_text(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_rows, vcx) = cx.add_window_view(|_, _| Rows);
    for (style, height) in [
        (r#""font.size.sm": 10"#, 26.0),
        (r#""font.size.sm": 20"#, 32.0),
        (r#""line-height.body": 3"#, 26.0),
        (r#""line-height.body": 0.8, "font.size.sm": 20"#, 32.0),
    ] {
        vcx.update(|_, cx| common::apply_theme(cx, style));
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        let row = vcx.debug_bounds("menu-row").expect("menu row");
        assert_eq!(row.size.height, px(height), "{style}");
    }
}

struct Tags;

impl Render for Tags {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        div().flex().flex_col().size_full().child(
            tag("READ", colors.element_selected, colors.text).debug_selector(|| "tag".to_string()),
        )
    }
}

#[gpui::test]
fn a_tag_scales_with_its_text(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_tags, vcx) = cx.add_window_view(|_, _| Tags);
    for (style, height) in [
        (r#""font.size.2xs": 8"#, 12.0),
        (r#""font.size.2xs": 17"#, 19.0),
    ] {
        vcx.update(|_, cx| common::apply_theme(cx, style));
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        let tag = vcx.debug_bounds("tag").expect("tag");
        assert_eq!(tag.size.height, px(height), "{style}");
    }
}
