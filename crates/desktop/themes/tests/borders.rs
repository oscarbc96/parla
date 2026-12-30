//! The border width keys of a theme file, `border.width.*`: a bad value warns,
//! and a saved copy keeps the widths a theme set.

use gpui::{App, TestAppContext};
use settings::{Settings, ThemeMode};
use themes::{
    ActiveTheme as _, ThemeRegistry, apply, init, load_user_themes, to_family_json,
    typography_generation, value_warnings,
};

/// Loads a theme with `style` from a file and applies it.
fn apply_style(cx: &mut App, style: &str) {
    let dir = tempfile::tempdir().unwrap();
    let family = format!(
        r#"{{ "name": "Lines", "themes": [ {{ "name": "Lines", "appearance": "dark",
             "style": {{ {style} }} }} ] }}"#
    );
    std::fs::write(dir.path().join("lines.json"), family).unwrap();
    init(cx, &Settings::default());
    let registry = ThemeRegistry::global(cx);
    assert!(load_user_themes(&registry, dir.path()).is_empty());
    let mut settings = Settings::default();
    settings.theme.mode = ThemeMode::Dark;
    settings.theme.dark = "Lines".into();
    apply(cx, &settings);
}

#[gpui::test]
fn a_bad_border_width_is_a_warning(cx: &mut TestAppContext) {
    cx.update(|cx| {
        apply_style(
            cx,
            r#""border.width.hairline": "thick", "border.width.strong": 40,
               "border.width.quote": 0, "border.width.accent": null"#,
        );
        assert_eq!(
            value_warnings(cx),
            [
                "theme Lines: border.width.hairline: not a number, ignored",
                "theme Lines: border.width.strong: 40 is outside 1 to 4, using 4",
                "theme Lines: border.width.quote: 0 is outside 1 to 8, using 1",
                "theme Lines: border.width.accent: not a number, ignored",
            ]
        );
    });
}

#[gpui::test]
fn a_saved_copy_keeps_the_border_widths_the_theme_set(cx: &mut TestAppContext) {
    cx.update(|cx| {
        apply_style(
            cx,
            r#""border.width.hairline": 2, "border.width.strong": 3,
               "border.width.quote": 5, "border.width.accent": 6"#,
        );
        let theme = cx.theme().clone();
        let text = to_family_json(&theme, "Copy", &[]);
        let family: serde_json::Value = serde_json::from_str(&text).unwrap();
        let style = &family["themes"][0]["style"];
        for (key, want) in [("hairline", 2), ("strong", 3), ("quote", 5), ("accent", 6)] {
            assert_eq!(
                style[format!("border.width.{key}")],
                want,
                "{key} in {text}"
            );
        }
    });
}

#[gpui::test]
fn a_theme_that_only_changes_a_border_width_counts_as_a_change(cx: &mut TestAppContext) {
    cx.update(|cx| {
        apply_style(cx, "");
        let before = typography_generation();
        apply_style(cx, r#""border.width.hairline": 2"#);
        assert_ne!(typography_generation(), before);
    });
}
