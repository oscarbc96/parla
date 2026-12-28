//! The `layout.*` sizes a theme file can set reach the models and rows that
//! use them.

use components::density::row_height;
use components::sidebar_resize::{PanelWidth, SidebarWidth};
use gpui::{TestAppContext, px};
use settings::Density;

use crate::common;

#[gpui::test]
fn rows_and_panes_follow_the_themes_layout_sizes(cx: &mut TestAppContext) {
    cx.update(|cx| {
        common::apply_theme(
            cx,
            r#""layout.row-compact": 36, "layout.row-cozy": 44,
               "layout.sidebar": 320, "layout.detail-panel": 500"#,
        );
        assert_eq!(row_height(Density::Compact), px(36.0));
        assert_eq!(row_height(Density::Cozy), px(44.0));
        assert_eq!(SidebarWidth::default().chosen(), px(320.0));
        assert_eq!(PanelWidth::default().chosen(), px(500.0));
    });
}

#[gpui::test]
fn an_absent_layout_key_keeps_the_default(cx: &mut TestAppContext) {
    cx.update(|cx| {
        common::apply_theme(cx, r#""layout.row-cozy": 44"#);
        assert_eq!(row_height(Density::Compact), px(28.0));
        assert_eq!(row_height(Density::Cozy), px(44.0));
        assert_eq!(SidebarWidth::default().chosen(), px(264.0));
        assert_eq!(PanelWidth::default().chosen(), px(400.0));
    });
}

#[gpui::test]
fn a_layout_size_out_of_range_is_clamped(cx: &mut TestAppContext) {
    cx.update(|cx| {
        common::apply_theme(cx, r#""layout.row-compact": 500, "layout.sidebar": 1"#);
        assert_eq!(row_height(Density::Compact), px(40.0));
        assert_eq!(SidebarWidth::default().chosen(), px(200.0));
    });
}

#[gpui::test]
fn a_width_the_user_set_wins_over_the_theme(cx: &mut TestAppContext) {
    cx.update(|cx| {
        common::apply_theme(cx, r#""layout.sidebar": 320"#);
        let mut width = SidebarWidth::restore(250.0, false);
        assert_eq!(width.chosen(), px(250.0));
        width.reset();
        assert_eq!(width.chosen(), px(320.0));
    });
}
