//! The `motion.*` keys of a theme file: parsing, the caps, and what a saved
//! copy keeps. Each test runs in its own process (nextest), so the applied
//! theme's motion does not leak between them.

use std::time::Duration;

use gpui::{App, TestAppContext};
use settings::{AccentPreset, Settings, ThemeMode};
use themes::metrics::*;
use themes::{ActiveTheme as _, ThemeRegistry, apply, init, load_user_themes, to_family_json};

const SET: &str = r#"
    "motion.duration.fast": 40,
    "motion.duration.base": 240,
    "motion.duration.slow": 400,
    "motion.duration.feedback": 3000,
    "motion.duration.spinner-delay": 0,
    "motion.duration.spinner-turn": 1600,
    "motion.duration.typing-pulse": 2000,
    "motion.easing.standard": [0, 0, 1, 1],
    "motion.easing.exit": [0.5, 0, 0.5, 1],
    "motion.easing.pop": [0.3, 2, 0.6, 1],
    "motion.typing-fade": 1
"#;

/// Settings with a theme of `style` chosen, loaded from a theme file.
fn load(cx: &mut App, style: &str) -> Settings {
    let dir = tempfile::tempdir().unwrap();
    let file = format!(
        r#"{{ "name": "Move", "themes": [ {{ "name": "Move", "appearance": "dark",
             "style": {{ {style} }} }} ] }}"#
    );
    std::fs::write(dir.path().join("move.json"), file).unwrap();
    init(cx, &Settings::default());
    let registry = ThemeRegistry::global(cx);
    assert!(load_user_themes(&registry, dir.path()).is_empty());
    let mut settings = Settings::default();
    settings.theme.mode = ThemeMode::Dark;
    settings.theme.dark = "Move".into();
    settings
}

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

fn assert_defaults() {
    assert_eq!(duration_fast(), ms(120));
    assert_eq!(duration_base(), ms(180));
    assert_eq!(duration_slow(), ms(260));
    assert_eq!(duration_feedback(), ms(1500));
    assert_eq!(duration_spinner_delay(), ms(150));
    assert_eq!(duration_spinner_turn(), ms(1000));
    assert_eq!(duration_typing_pulse(), ms(1200));
    assert_eq!(easing_standard(), [0.2, 0.0, 0.0, 1.0]);
    assert_eq!(easing_exit(), [0.4, 0.0, 1.0, 1.0]);
    assert_eq!(easing_pop(), [0.34, 1.56, 0.64, 1.0]);
    assert_eq!(typing_fade(), 0.6);
}

fn assert_set() {
    assert_eq!(duration_fast(), ms(40));
    assert_eq!(duration_base(), ms(240));
    assert_eq!(duration_slow(), ms(400));
    assert_eq!(duration_feedback(), ms(3000));
    assert_eq!(duration_spinner_delay(), ms(0));
    assert_eq!(duration_spinner_turn(), ms(1600));
    assert_eq!(duration_typing_pulse(), ms(2000));
    assert_eq!(easing_standard(), [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(easing_exit(), [0.5, 0.0, 0.5, 1.0]);
    assert_eq!(easing_pop(), [0.3, 2.0, 0.6, 1.0]);
    assert_eq!(typing_fade(), 1.0);
}

#[gpui::test]
fn a_theme_without_the_keys_moves_as_before(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let settings = load(cx, "");
        apply(cx, &settings);
        assert_defaults();
    });
}

#[gpui::test]
fn a_theme_applies_its_motion_and_the_next_one_drops_it(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let mut settings = load(cx, SET);
        apply(cx, &settings);
        assert_set();
        settings.theme.dark = themes::DEFAULT_DARK.into();
        apply(cx, &settings);
        assert_defaults();
    });
}

#[gpui::test]
fn an_accent_preset_keeps_the_motion(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let mut settings = load(cx, SET);
        settings.accent_preset = AccentPreset::ALL
            .into_iter()
            .find(|p| *p != AccentPreset::Brand)
            .unwrap();
        apply(cx, &settings);
        assert_set();
    });
}

/// Durations are capped so no transition can hold anyone up, and a curve may
/// only overshoot where it is scale (`pop`).
#[gpui::test]
fn values_past_the_caps_or_of_the_wrong_type_are_dropped(cx: &mut TestAppContext) {
    cx.update(|cx| {
        for style in [
            r#""motion.duration.fast": 241, "motion.duration.base": 5000,
               "motion.duration.slow": 401, "motion.duration.feedback": 4001,
               "motion.duration.spinner-delay": 1001,
               "motion.duration.spinner-turn": 100,
               "motion.duration.typing-pulse": 3001,
               "motion.easing.standard": [0, -0.1, 1, 1],
               "motion.easing.exit": [0, 0, 1, 1.5],
               "motion.easing.pop": [1.2, 0, 1, 1],
               "motion.typing-fade": 0"#,
            r#""motion.duration.fast": 0, "motion.duration.base": "200ms",
               "motion.duration.slow": -1, "motion.duration.feedback": null,
               "motion.duration.spinner-delay": true,
               "motion.duration.spinner-turn": [1000],
               "motion.duration.typing-pulse": 0,
               "motion.easing.standard": [0, 0, 1],
               "motion.easing.exit": "linear",
               "motion.easing.pop": [0, 0, "1", 1],
               "motion.typing-fade": 1.5"#,
        ] {
            let settings = load(cx, style);
            apply(cx, &settings);
            assert_defaults();
        }
    });
}

#[gpui::test]
fn a_saved_copy_keeps_the_motion_keys(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let settings = load(cx, SET);
        apply(cx, &settings);
        let saved = to_family_json(cx.theme(), "Copy", &[]);
        for line in [
            r#""motion.duration.fast": 40"#,
            r#""motion.duration.typing-pulse": 2000"#,
            r#""motion.easing.pop": [0.3,2,0.6,1]"#,
            r#""motion.typing-fade": 1"#,
        ] {
            assert!(saved.contains(line), "{line} in {saved}");
        }
    });
}

/// The two loops draw no more frames a second than they do by default, so a
/// theme can only slow them down (`cpu.anim` in perf_budget.toml).
#[gpui::test]
fn a_loop_can_only_be_slowed_down(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let at = load(
            cx,
            r#""motion.duration.spinner-turn": 1000,
               "motion.duration.typing-pulse": 1200"#,
        );
        apply(cx, &at);
        assert_defaults();
        let below = load(
            cx,
            r#""motion.duration.spinner-turn": 999,
               "motion.duration.typing-pulse": 1199"#,
        );
        apply(cx, &below);
        assert_defaults();
    });
}
