//! The shadow and ring keys of a theme file: what a saved copy keeps, what is
//! dropped, and that a change of them alone counts as a change.

use gpui::{App, TestAppContext};
use settings::{Settings, ThemeMode};
use themes::{ThemeRegistry, apply, init, load_user_themes, to_family_json, typography_generation};

const SET: &str = r##"
    "shadow.sm": "none",
    "shadow.md": { "color": "#11223344", "x": 1, "y": 2, "blur": 3, "spread": 4 },
    "shadow.lg": { "color": "#ff0000" },
    "shadow.2xl": { "color": "#000000", "y": 20, "blur": 40, "spread": -8 },
    "ring.width": 4,
    "ring.offset": 2
"##;

/// Settings with the theme of `style` chosen, loaded from a theme file.
fn load(cx: &mut App, style: &str) -> Settings {
    let dir = tempfile::tempdir().unwrap();
    let family = format!(
        r#"{{ "name": "Depth", "themes": [ {{ "name": "Depth", "appearance": "dark",
             "style": {{ {style} }} }} ] }}"#
    );
    std::fs::write(dir.path().join("depth.json"), family).unwrap();
    init(cx, &Settings::default());
    let registry = ThemeRegistry::global(cx);
    assert!(load_user_themes(&registry, dir.path()).is_empty());
    let mut settings = Settings::default();
    settings.theme.mode = ThemeMode::Dark;
    settings.theme.dark = "Depth".into();
    settings
}

fn saved(cx: &mut App, style: &str) -> String {
    load(cx, style);
    let theme = ThemeRegistry::global(cx).get("Depth").unwrap();
    to_family_json("Copy", "me", &theme, &[])
}

#[gpui::test]
fn a_saved_copy_keeps_the_shadow_and_ring_keys(cx: &mut TestAppContext) {
    let json = cx.update(|cx| saved(cx, SET));
    for line in [
        r#""shadow.sm": "none""#,
        r##""shadow.md": {"blur":3.0,"color":"#11223344","spread":4.0,"x":1.0,"y":2.0}"##,
        r##""shadow.lg": {"blur":0.0,"color":"#ff0000","spread":0.0,"x":0.0,"y":0.0}"##,
        r#""shadow.2xl""#,
        r#""ring.width": 4"#,
        r#""ring.offset": 2"#,
    ] {
        assert!(json.contains(line), "{line} missing in {json}");
    }
}

#[gpui::test]
fn invalid_and_out_of_range_values_are_dropped(cx: &mut TestAppContext) {
    let json = cx.update(|cx| {
        saved(
            cx,
            r##""shadow.sm": "soft",
                "shadow.md": { "y": 2 },
                "shadow.lg": { "color": "#000000", "blur": 500 },
                "shadow.2xl": { "color": "#000000", "x": "1" },
                "ring.width": 1,
                "ring.offset": 40"##,
        )
    });
    assert!(!json.contains("shadow."), "{json}");
    assert!(!json.contains("ring."), "{json}");
}

#[gpui::test]
fn a_theme_that_only_changes_depth_counts_as_a_change(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let settings = load(cx, r#""ring.width": 4"#);
        let before = typography_generation();
        apply(cx, &settings);
        assert_ne!(typography_generation(), before);
    });
}
