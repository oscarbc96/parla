//! Shadows and rings come from the theme: unset keys keep GPUI's presets and
//! the 2 px ring.

use components::controls;
use gpui::{BoxShadow, Styled as _, TestAppContext, div, px};
use themes::ActiveTheme as _;

use crate::common;

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
}

fn floating_shadow() -> Vec<BoxShadow> {
    controls::floating(div())
        .style()
        .box_shadow
        .clone()
        .unwrap_or_default()
}

#[gpui::test]
fn a_panel_shadow_follows_the_theme(cx: &mut TestAppContext) {
    init(cx);
    let preset = div().shadow_lg().style().box_shadow.clone().unwrap();
    assert_eq!(floating_shadow(), preset);

    cx.update(|cx| common::apply_theme(cx, r#""shadow.lg": "none""#));
    assert_eq!(floating_shadow(), []);

    cx.update(|cx| {
        common::apply_theme(
            cx,
            r##""shadow.lg": { "color": "#ff0000", "y": 5, "blur": 7, "spread": 1 }"##,
        )
    });
    let got = floating_shadow();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].color, themes::parse_color("#ff0000").unwrap());
    assert_eq!(
        (got[0].offset.y, got[0].blur_radius, got[0].spread_radius),
        (px(5.0), px(7.0), px(1.0))
    );
}

#[gpui::test]
fn the_small_medium_and_viewer_shadow_steps_follow_the_theme(cx: &mut TestAppContext) {
    init(cx);
    for (step, key, preset) in [
        (
            controls::Shadow::Sm,
            "shadow.sm",
            div().shadow_sm().style().box_shadow.clone().unwrap(),
        ),
        (
            controls::Shadow::Md,
            "shadow.md",
            div().shadow_md().style().box_shadow.clone().unwrap(),
        ),
        (
            controls::Shadow::Xl2,
            "shadow.2xl",
            div().shadow_2xl().style().box_shadow.clone().unwrap(),
        ),
    ] {
        assert_eq!(controls::shadow(step), preset, "{key} default");
        cx.update(|cx| {
            common::apply_theme(
                cx,
                &format!(
                    r##""{key}": {{ "color": "#ff0000", "x": 1, "y": 2, "blur": 3, "spread": 4 }}"##
                ),
            )
        });
        let got = controls::shadow(step);
        assert_eq!(got.len(), 1, "{key}");
        assert_eq!(got[0].color, themes::parse_color("#ff0000").unwrap());
        assert_eq!(
            (
                got[0].offset.x,
                got[0].offset.y,
                got[0].blur_radius,
                got[0].spread_radius,
            ),
            (px(1.0), px(2.0), px(3.0), px(4.0)),
            "{key}"
        );
    }
}

#[gpui::test]
fn the_focus_ring_follows_the_theme(cx: &mut TestAppContext) {
    init(cx);
    let colors = cx.update(|cx| *cx.theme().colors());
    let ring = controls::ring(&colors);
    assert_eq!(ring.len(), 1);
    assert_eq!(ring[0].spread_radius, px(2.0));
    assert!(ring[0].inset);

    cx.update(|cx| common::apply_theme(cx, r#""ring.width": 4"#));
    assert_eq!(controls::ring(&colors)[0].spread_radius, px(4.0));

    // A gap of the background between the frame and the ring.
    cx.update(|cx| common::apply_theme(cx, r#""ring.offset": 2"#));
    let ring = controls::ring(&colors);
    assert_eq!(
        ring.iter().map(|s| s.spread_radius).collect::<Vec<_>>(),
        [px(4.0), px(2.0)]
    );
    assert_eq!(ring[0].color, colors.border_focused);
    assert_eq!(ring[1].color, colors.background);
}

#[gpui::test]
fn high_contrast_themes_keep_a_ring_of_at_least_2_px(cx: &mut TestAppContext) {
    init(cx);
    for name in ["Parla High Contrast Light", "Parla High Contrast Dark"] {
        cx.update(|cx| {
            let mut settings = settings::Settings::default();
            settings.theme.mode = settings::ThemeMode::Dark;
            settings.theme.dark = name.into();
            themes::apply(cx, &settings);
            let colors = *cx.theme().colors();
            let ring = controls::ring(&colors);
            assert!(ring[0].spread_radius >= px(2.0), "{name}");
        });
    }
}
