//! The `radius.*` keys of a theme file: what the Base widgets get and what a
//! saved copy keeps. Each test runs in its own process (nextest), so the applied
//! theme's radii do not leak between them.

use gpui::{App, TestAppContext, px};
use settings::{Settings, ThemeMode};
use themes::{
    ActiveTheme as _, ThemeRegistry, apply, init, load_user_themes, to_family_json,
    typography_generation,
};

const SET: &str = r#"
    "radius.xs": 1, "radius.2xs": 2, "radius.sm": 3, "radius.md": 0, "radius.lg": 5,
    "radius.xl": 6, "radius.2xl": 7, "radius.full": 8, "radius.control-lg": 9,
    "radius.chrome": 10, "radius.tile": 11, "radius.avatar": 12, "radius.floating": 13
"#;

/// Settings with the theme of `style` chosen, loaded from a theme file.
fn load(cx: &mut App, style: &str) -> Settings {
    let file = format!(
        r#"{{ "name": "Radii", "themes": [ {{ "name": "Radii", "appearance": "dark",
             "style": {{ {style} }} }} ] }}"#
    );
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("radii.json"), file).unwrap();
    init(cx, &Settings::default());
    let registry = ThemeRegistry::global(cx);
    assert!(load_user_themes(&registry, dir.path()).is_empty());
    let mut settings = Settings::default();
    settings.theme.mode = ThemeMode::Dark;
    settings.theme.dark = "Radii".into();
    settings
}

/// The radii the Base widgets have now.
fn base(cx: &App) -> [gpui::Pixels; 5] {
    let r = gpui_base::Theme::global(cx).tokens.radius;
    [r.sm, r.md, r.lg, r.xl, r.full]
}

#[gpui::test]
fn the_base_widgets_get_the_theme_radii_and_the_next_theme_drops_them(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let mut settings = load(cx, SET);
        apply(cx, &settings);
        assert_eq!(base(cx), [3.0, 0.0, 5.0, 6.0, 8.0].map(px));
        settings.theme.dark = themes::DEFAULT_DARK.into();
        apply(cx, &settings);
        assert_eq!(base(cx), [6.0, 8.0, 12.0, 16.0, 999.0].map(px));
    });
}

#[gpui::test]
fn a_theme_that_only_changes_radius_counts_as_a_change(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let settings = load(cx, r#""radius.lg": 20"#);
        let before = typography_generation();
        apply(cx, &settings);
        assert_ne!(typography_generation(), before);
    });
}

#[gpui::test]
fn a_saved_copy_keeps_the_valid_radius_keys(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let settings = load(
            cx,
            r#""radius.sm": 0, "radius.md": 32, "radius.lg": 33, "radius.xl": -1,
               "radius.xs": "4px", "radius.full": 999, "radius.tile": 1000"#,
        );
        apply(cx, &settings);
        let saved = to_family_json(cx.theme(), "Copy", &[]);
        for kept in [
            r#""radius.sm": 0"#,
            r#""radius.md": 32"#,
            r#""radius.full": 999"#,
        ] {
            assert!(saved.contains(kept), "{kept} missing in {saved}");
        }
        for dropped in ["radius.lg", "radius.xl", "radius.xs", "radius.tile"] {
            assert!(!saved.contains(dropped), "{dropped} kept in {saved}");
        }
    });
}
