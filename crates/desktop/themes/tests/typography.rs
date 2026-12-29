//! The typography keys of a theme file: parsing, the order user setting, theme,
//! default, and what a saved copy keeps. Each test runs in its own process
//! (nextest), so the applied theme's sizes do not leak between them.

use gpui::{App, FontWeight, TestAppContext, px};
use settings::{Settings, ThemeMode};
use themes::metrics::*;
use themes::{
    ActiveTheme as _, ExplicitFonts, ThemeRegistry, apply, init, load_user_themes, resolve_fonts,
    set_explicit_fonts, to_family_json, typography_generation,
};

const SET: &str = r#"
    "font.family.ui": "Theme Sans",
    "font.family.mono": "Theme Mono",
    "font.size.xs": 9,
    "font.size.md": 16,
    "font.size.6xl": 80,
    "font.weight.regular": 300,
    "font.weight.bold": 800,
    "line-height.body": 1.7,
    "line-height.message": 1.8,
    "line-height.code": 1.9,
    "line-height.display": 1.3,
    "line-height.heading": 1.4,
    "line-height.tight": 1.45,
    "font.size.unknown": 12
"#;

fn family(style: &str) -> String {
    format!(
        r#"{{ "name": "Typo", "themes": [ {{ "name": "Typo", "appearance": "dark",
             "style": {{ {style} }} }} ] }}"#
    )
}

/// Settings with the theme of `style` chosen, loaded from a theme file.
fn load(cx: &mut App, style: &str) -> Settings {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("typo.json"), family(style)).unwrap();
    init(cx, &Settings::default());
    let registry = ThemeRegistry::global(cx);
    assert!(load_user_themes(&registry, dir.path()).is_empty());
    let mut settings = Settings::default();
    settings.theme.mode = ThemeMode::Dark;
    settings.theme.dark = "Typo".into();
    settings
}

fn assert_defaults() {
    assert_eq!(font_size_xs(), px(12.0));
    assert_eq!(font_size_md(), px(14.0));
    assert_eq!(font_size_6xl(), px(72.0));
    assert_eq!(font_weight_regular(), FontWeight::NORMAL);
    assert_eq!(font_weight_bold(), FontWeight::BOLD);
    assert_eq!(line_height_body(), 1.5);
    assert_eq!(line_height_message(), 1.55);
    assert_eq!(line_height_code(), 1.6);
    assert_eq!(line_height_display(), 1.1);
    assert_eq!(line_height_heading(), 1.2);
    assert_eq!(line_height_tight(), 1.35);
    assert_eq!(text_xs(), gpui::rems(0.75).into());
    assert_eq!(text_sm(), gpui::rems(0.875).into());
    assert_eq!(text_lg(), gpui::rems(1.125).into());
}

#[gpui::test]
fn a_theme_without_the_keys_draws_as_before(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let settings = load(cx, "");
        let generation = typography_generation();
        apply(cx, &settings);
        assert_eq!(typography_generation(), generation);
        assert_defaults();
        let fonts = themes::fonts(cx);
        assert_eq!(fonts.ui, "Inter");
        assert_eq!(fonts.mono, themes::DEFAULT_MONO_FAMILY);
        assert_eq!(fonts.size, 14.0);
    });
}

#[gpui::test]
fn a_theme_applies_its_typography_and_the_next_one_drops_it(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let mut settings = load(cx, SET);
        let generation = typography_generation();
        apply(cx, &settings);
        assert_ne!(typography_generation(), generation);
        assert_eq!(font_size_xs(), px(9.0));
        assert_eq!(font_size_md(), px(16.0));
        assert_eq!(font_size_6xl(), px(80.0));
        assert_eq!(font_size_sm(), px(13.0), "an unset step keeps its value");
        assert_eq!(text_xs(), px(9.0).into());
        assert_eq!(font_weight_regular(), FontWeight(300.0));
        assert_eq!(font_weight_bold(), FontWeight(800.0));
        assert_eq!(line_height_body(), 1.7);
        assert_eq!(line_height_message(), 1.8);
        assert_eq!(line_height_code(), 1.9);
        assert_eq!(line_height_display(), 1.3);
        assert_eq!(line_height_heading(), 1.4);
        assert_eq!(line_height_tight(), 1.45);
        let base = &gpui_base::Theme::global(cx).tokens.typography;
        assert_eq!(base.sans.as_ref(), "Theme Sans");
        assert_eq!(base.mono.as_ref(), "Theme Mono");

        settings.theme.dark = themes::DEFAULT_DARK.into();
        apply(cx, &settings);
        assert_defaults();
    });
}

#[gpui::test]
fn invalid_and_out_of_range_values_are_dropped(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let settings = load(
            cx,
            r#""font.family.ui": 3, "font.family.mono": "  ",
               "font.size.xs": "9px", "font.size.md": 2, "font.size.6xl": 500,
               "font.weight.regular": 50, "font.weight.bold": null,
               "line-height.body": 0.1, "line-height.message": 9,
               "line-height.code": true"#,
        );
        apply(cx, &settings);
        assert_defaults();
        assert_eq!(themes::fonts(cx).ui, "Inter");
        assert_eq!(cx.theme().typography(), &Default::default());
    });
}

#[gpui::test]
fn the_users_font_settings_win_over_the_theme(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let mut settings = load(cx, SET);
        // Set by the user to the default values: still the user's.
        set_explicit_fonts(
            cx,
            ExplicitFonts {
                ui_family: true,
                mono_family: true,
                ui_size: true,
            },
        );
        settings.ui_font_size = 14.0;
        apply(cx, &settings);
        assert_eq!(font_size_md(), px(14.0));
        assert_eq!(font_size_xs(), px(9.0), "the theme keeps the other steps");
        let theme = cx.theme().clone();
        let explicit = themes::explicit_fonts(cx);
        let user = resolve_fonts(Some(&theme), Some(&settings), explicit);
        assert_eq!(user.ui, "Inter");
        assert_eq!(user.mono, themes::DEFAULT_MONO_FAMILY);
        assert_eq!(user.size, 14.0);
        let themed = resolve_fonts(Some(&theme), Some(&settings), ExplicitFonts::default());
        assert_eq!(themed.ui, "Theme Sans");
        assert_eq!(themed.mono, "Theme Mono");
        assert_eq!(themed.size, 16.0);
    });
}

#[gpui::test]
fn a_saved_copy_keeps_the_keys_the_theme_set(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let settings = load(cx, SET);
        apply(cx, &settings);
        let theme = cx.theme().clone();
        let text = to_family_json(&theme, "Copy", &[]);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("copy.json"), text).unwrap();
        let registry = ThemeRegistry::global(cx);
        assert!(load_user_themes(&registry, dir.path()).is_empty());
        let copy = registry.get("Copy").unwrap();
        assert_eq!(copy.typography(), theme.typography());
    });
}

/// Every size step with its default in pixels, as the design docs list them,
/// and its allowed range: `md` has the range of the user's Text size, every
/// other 0.75 to 1.5 times its default, in whole pixels.
const STEPS: [(&str, f32, f32, f32); 17] = [
    ("3xs", 10.0, 8.0, 15.0),
    ("2xs", 11.0, 8.0, 17.0),
    ("xs", 12.0, 9.0, 18.0),
    ("sm", 13.0, 10.0, 20.0),
    ("md", 14.0, 10.0, 24.0),
    ("detail", 14.0, 11.0, 21.0),
    ("lg", 15.0, 11.0, 23.0),
    ("xl", 17.0, 13.0, 26.0),
    ("heading", 18.0, 14.0, 27.0),
    ("2xl", 20.0, 15.0, 30.0),
    ("3xl", 24.0, 18.0, 36.0),
    ("title", 28.0, 21.0, 42.0),
    ("wordmark", 30.0, 23.0, 45.0),
    ("4xl", 32.0, 24.0, 48.0),
    ("display", 40.0, 30.0, 60.0),
    ("5xl", 44.0, 33.0, 66.0),
    ("6xl", 72.0, 54.0, 108.0),
];

/// Every size a view can draw, in pixels at the 16 px rem.
fn drawn_sizes() -> Vec<gpui::Pixels> {
    let rems = [text_xs(), text_sm(), text_lg()].map(|s| s.to_pixels(px(16.0)));
    [
        font_size_3xs(),
        font_size_2xs(),
        font_size_xs(),
        font_size_sm(),
        font_size_md(),
        font_size_lg(),
        font_size_xl(),
        font_size_2xl(),
        font_size_3xl(),
        font_size_title(),
        font_size_wordmark(),
        font_size_4xl(),
        font_size_display(),
        font_size_5xl(),
        font_size_6xl(),
    ]
    .into_iter()
    .chain(rems)
    .collect()
}

#[gpui::test]
fn each_size_step_has_its_own_range(cx: &mut TestAppContext) {
    cx.update(|cx| {
        for (step, _, min, max) in STEPS {
            for (value, kept) in [
                (min, true),
                (max, true),
                (min - 1.0, false),
                (max + 1.0, false),
            ] {
                let settings = load(cx, &format!(r#""font.size.{step}": {value}"#));
                apply(cx, &settings);
                assert_eq!(
                    cx.theme().typography() != &Default::default(),
                    kept,
                    "font.size.{step} = {value}"
                );
            }
        }
    });
}

#[gpui::test]
fn setting_every_key_to_its_default_draws_as_no_key_at_all(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let settings = load(cx, "");
        apply(cx, &settings);
        let sizes = drawn_sizes();

        let mut style: Vec<String> = STEPS
            .iter()
            .map(|(step, size, ..)| format!(r#""font.size.{step}": {size}"#))
            .collect();
        style.push(
            r#""font.family.ui": "Inter", "font.family.mono": "JetBrains Mono",
               "font.weight.regular": 400, "font.weight.medium": 500,
               "font.weight.semibold": 600, "font.weight.bold": 700,
               "line-height.body": 1.5, "line-height.message": 1.55,
               "line-height.code": 1.6, "line-height.display": 1.1,
               "line-height.heading": 1.2, "line-height.tight": 1.35"#
                .to_string(),
        );
        let settings = load(cx, &style.join(","));
        apply(cx, &settings);
        assert_eq!(drawn_sizes(), sizes);
        assert_eq!(font_weight_regular(), FontWeight::NORMAL);
        assert_eq!(font_weight_bold(), FontWeight::BOLD);
        assert_eq!(line_height_body(), 1.5);
        assert_eq!(line_height_code(), 1.6);
        let fonts = themes::fonts(cx);
        assert_eq!(fonts.ui, "Inter");
        assert_eq!(fonts.mono, themes::DEFAULT_MONO_FAMILY);
    });
}

#[gpui::test]
fn the_detail_and_heading_steps_move_only_their_own_text(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let settings = load(cx, r#""font.size.detail": 16, "font.size.heading": 22"#);
        apply(cx, &settings);
        assert_eq!(text_sm(), px(16.0).into());
        assert_eq!(text_lg(), px(22.0).into());
        assert_eq!(font_size_sm(), px(13.0));
        assert_eq!(font_size_lg(), px(15.0));
    });
}
