//! Fixed-height menu and setting rows hold the theme's text at both ends of
//! `font.size.sm`.

use components::settings_controls::{select_option, sound_tile};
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
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                select_option("menu-option", "Option", true, &colors)
                    .debug_selector(|| "menu-row".to_string()),
            )
            // The tile fills a row's width, so it sits in one.
            .child(
                div().flex().child(
                    sound_tile(div().id("sound"), "Chime", false, None, &[1, 2, 3], &colors)
                        .debug_selector(|| "setting-row".to_string()),
                ),
            )
    }
}

#[gpui::test]
fn menu_and_setting_rows_hold_their_text_at_both_size_limits(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_rows, vcx) = cx.add_window_view(|_, _| Rows);
    for (size, menu) in [(10, 26.0), (20, 30.0)] {
        vcx.update(|_, cx| common::apply_theme(cx, &format!(r#""font.size.sm": {size}"#)));
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        let row = vcx.debug_bounds("menu-row").expect("menu row");
        assert_eq!(row.size.height, px(menu), "font.size.sm = {size}");
        let row = vcx.debug_bounds("setting-row").expect("setting row");
        assert_eq!(row.size.height, px(40.0), "font.size.sm = {size}");
    }
}
