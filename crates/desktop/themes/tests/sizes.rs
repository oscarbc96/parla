//! Bad `layout.*` values warn, and a saved copy keeps the sizes a theme set.
//! Each test runs in its own process (nextest).

use gpui::{App, TestAppContext, px};
use settings::{Settings, ThemeMode};
use themes::metrics::*;
use themes::{
    ActiveTheme as _, ThemeRegistry, apply, init, load_user_themes, to_family_json, value_warnings,
};

/// Loads a theme with `style` from a file and applies it.
fn apply_style(cx: &mut App, style: &str) {
    let dir = tempfile::tempdir().unwrap();
    let family = format!(
        r#"{{ "name": "Sized", "themes": [ {{ "name": "Sized", "appearance": "dark",
             "style": {{ {style} }} }} ] }}"#
    );
    std::fs::write(dir.path().join("sized.json"), family).unwrap();
    init(cx, &Settings::default());
    let registry = ThemeRegistry::global(cx);
    assert!(load_user_themes(&registry, dir.path()).is_empty());
    let mut settings = Settings::default();
    settings.theme.mode = ThemeMode::Dark;
    settings.theme.dark = "Sized".into();
    apply(cx, &settings);
}

#[gpui::test]
fn a_bad_size_is_a_warning(cx: &mut TestAppContext) {
    cx.update(|cx| {
        apply_style(cx, r#""layout.rail": "wide", "layout.sidebar": 9000"#);
        assert_eq!(layout_rail(), px(68.0));
        assert_eq!(layout_sidebar(), px(480.0));
        assert_eq!(
            value_warnings(cx),
            [
                "theme Sized: layout.rail: not a number, ignored",
                "theme Sized: layout.sidebar: 9000 is outside 200 to 480, using 480",
            ]
        );
    });
}

#[gpui::test]
fn a_saved_copy_keeps_the_sizes_the_theme_set(cx: &mut TestAppContext) {
    cx.update(|cx| {
        apply_style(cx, r#""layout.rail": 80, "layout.row-cozy": 40"#);
        let theme = cx.theme().clone();
        let text = to_family_json(&theme, "Copy", &[]);
        assert!(text.contains("layout.rail"), "{text}");
        assert!(!text.contains("layout.sidebar"), "{text}");
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("copy.json"), text).unwrap();
        let registry = ThemeRegistry::global(cx);
        assert!(load_user_themes(&registry, dir.path()).is_empty());
        let copy = registry.get("Copy").unwrap();
        assert_eq!(copy.sizes(), theme.sizes());
    });
}
