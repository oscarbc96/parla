//! A theme file sets the accent presets (`accents.*`) and the avatar fill
//! (`parla.avatar_saturation`, `parla.avatar_lightness`), and text on an accent
//! keeps 4.5:1 whatever the file says.

use gpui::{Hsla, TestAppContext};
use settings::{AccentPreset, Settings, ThemeMode};
use themes::color::{hsla_to_rgba, rgb_to_hsla};
use themes::{
    ActiveTheme, ThemeColors, ThemeRegistry, avatar_fill, contrast, init, load_user_themes,
    parla_tokens, parse_color, to_family_json,
};

const PRESETS: [(AccentPreset, &str); 4] = [
    (AccentPreset::Ember, "#2a1a6e"),
    (AccentPreset::Amber, "#0b4f2f"),
    (AccentPreset::Coral, "#5e0b4f"),
    (AccentPreset::Ink, "#003a5c"),
];

fn family(style: &str, appearance: &str) -> String {
    format!(
        r#"{{ "name": "F", "themes": [
            {{ "name": "Mine", "appearance": "{appearance}", "style": {style} }} ] }}"#
    )
}

/// Loads `json` as a user theme and applies it with `preset`.
fn active(cx: &mut TestAppContext, json: &str, preset: AccentPreset) -> (ThemeColors, Hsla) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("mine.json"), json).unwrap();
    cx.update(|cx| {
        init(cx, &Settings::default());
        let errors = load_user_themes(&ThemeRegistry::global(cx), dir.path());
        assert!(errors.is_empty(), "{errors:?}");
        let mut s = Settings::default();
        s.theme.mode = ThemeMode::Light;
        s.theme.light = "Mine".into();
        s.accent_preset = preset;
        themes::apply(cx, &s);
        assert_eq!(cx.theme().name.as_ref(), "Mine");
        let soft_text = parla_tokens(cx.theme()).accent_soft_text;
        (*cx.theme().colors(), soft_text)
    })
}

fn over(top: Hsla, under: Hsla) -> Hsla {
    let (t, u) = (hsla_to_rgba(top), hsla_to_rgba(under));
    let mix = |a: f32, b: f32| ((a * t.a + b * (1.0 - t.a)) * 255.0).round() as u32;
    rgb_to_hsla(gpui::rgba(
        (mix(t.r, u.r) << 24) | (mix(t.g, u.g) << 16) | (mix(t.b, u.b) << 8) | 0xff,
    ))
}

#[gpui::test]
fn a_theme_sets_the_accent_of_each_preset(cx: &mut TestAppContext) {
    let style = r##"{ "accents.ember": "#2a1a6e", "accents.amber": "#0b4f2f",
        "accents.coral": "#5e0b4f", "accents.ink": "#003a5c" }"##;
    let json = family(style, "light");
    for (preset, hex) in PRESETS {
        let want = parse_color(hex).unwrap();
        let (c, _) = active(cx, &json, preset);
        assert_eq!(c.element_background, want, "{preset:?}");
        let swatch = cx.update(|cx| themes::accent_swatch(cx, &Settings::default(), preset));
        assert_eq!(swatch, want, "{preset:?} swatch");
    }
}

#[gpui::test]
fn a_theme_sets_the_text_on_an_accent(cx: &mut TestAppContext) {
    // The Ember fill is dark in a light theme and light in the second file.
    let json = family(
        r##"{ "accents.on_light": "#fff4e0", "accents.on_dark": "#001100" }"##,
        "light",
    );
    let (c, _) = active(cx, &json, AccentPreset::Ember);
    assert_eq!(c.text_on_accent, parse_color("#fff4e0").unwrap());
    let json = family(
        r##"{ "accents.ember": "#ffd400", "accents.on_light": "#fff4e0",
            "accents.on_dark": "#001100" }"##,
        "light",
    );
    let (c, _) = active(cx, &json, AccentPreset::Ember);
    assert_eq!(c.text_on_accent, parse_color("#001100").unwrap());
}

#[gpui::test]
fn a_theme_sets_the_wash_and_the_tint(cx: &mut TestAppContext) {
    let (plain, _) = active(cx, &family("{}", "light"), AccentPreset::Coral);
    let json = family(r#"{ "accents.wash": 0.05, "accents.tint": 0.1 }"#, "light");
    let (c, _) = active(cx, &json, AccentPreset::Coral);
    assert!((c.accent_soft.a - 0.05).abs() < 1e-6, "{}", c.accent_soft.a);
    assert!((plain.accent_soft.a - 0.12).abs() < 1e-6);
    assert_ne!(c.element_selected, plain.element_selected);
}

#[gpui::test]
fn text_on_an_accent_reads_for_any_value(cx: &mut TestAppContext) {
    for appearance in ["light", "dark"] {
        for colour in ["#000000", "#ffffff", "#777777", "#ffd400", "#ff000010"] {
            let style = format!(
                r#"{{ "accents.ember": "{colour}", "accents.on_light": "{colour}",
                    "accents.on_dark": "{colour}", "accents.wash": 9, "accents.tint": 1 }}"#
            );
            let json = family(&style, appearance);
            let (c, soft_text) = active(cx, &json, AccentPreset::Ember);
            let tag = format!("{appearance} {colour}");
            assert!(
                contrast(c.text_on_accent, c.element_background) >= 4.5,
                "{tag}: text on the fill"
            );
            for ground in [
                c.background,
                c.panel_background,
                c.surface_background,
                c.elevated_surface_background,
            ] {
                assert!(contrast(c.text_accent, ground) >= 4.5, "{tag}: accent text");
                let soft = over(c.accent_soft, ground);
                assert!(contrast(soft_text, soft) >= 4.5, "{tag}: soft text");
                assert!(contrast(c.text, soft) >= 4.5, "{tag}: text on the wash");
            }
            assert!(
                contrast(c.text, c.element_selected) >= 4.5,
                "{tag}: selected row"
            );
        }
    }
}

#[gpui::test]
fn a_theme_with_faint_text_keeps_a_visible_selection(cx: &mut TestAppContext) {
    // The theme's own text is under 4.5:1 on its ground: no strength fixes that.
    let json = family(
        r##"{ "text": "#657b83", "background": "#fdf6e3", "panel.background": "#fdf6e3",
            "surface.background": "#fdf6e3", "elevated_surface.background": "#fdf6e3",
            "accents.ember": "#2a1a6e" }"##,
        "light",
    );
    let (c, _) = active(cx, &json, AccentPreset::Ember);
    assert!(c.accent_soft.a > 0.0);
    assert_ne!(c.element_selected, c.panel_background);
}

#[gpui::test]
fn a_theme_sets_the_avatar_fill(cx: &mut TestAppContext) {
    let json = family(
        r#"{ "parla": { "avatar_saturation": 0.8, "avatar_lightness": 0.25 } }"#,
        "light",
    );
    active(cx, &json, AccentPreset::Brand);
    let fill = cx.update(|cx| avatar_fill(0.3, cx.theme()));
    assert_eq!(fill, gpui::hsla(0.3, 0.8, 0.25, 1.0));
}

#[gpui::test]
fn a_fork_keeps_the_accents_and_the_avatar_fill(cx: &mut TestAppContext) {
    let json = family(
        r##"{ "accents.ember": "#2a1a6e", "accents.wash": 0.05,
            "parla": { "avatar_saturation": 0.8 } }"##,
        "light",
    );
    let before = active(cx, &json, AccentPreset::Ember);
    let forked = cx.update(|cx| {
        let theme = ThemeRegistry::global(cx).get("Mine").unwrap();
        to_family_json(&theme, "Mine", &[])
    });
    let after = active(cx, &forked, AccentPreset::Ember);
    assert_eq!(before.0.element_background, after.0.element_background);
    assert_eq!(before.0.accent_soft.a, after.0.accent_soft.a);
    let fill = cx.update(|cx| avatar_fill(0.3, cx.theme()));
    assert_eq!(fill, gpui::hsla(0.3, 0.8, 0.38, 1.0));
}

/// `text` as it looks on `ground`, against that ground.
fn reads(text: Hsla, ground: Hsla) -> f32 {
    contrast(over(text, ground), ground)
}

fn grounds(c: &ThemeColors) -> [Hsla; 4] {
    [
        c.background,
        c.panel_background,
        c.surface_background,
        c.elevated_surface_background,
    ]
}

const FAINT: &str = r##""text": "#657b83", "background": "#fdf6e3", "panel.background": "#fdf6e3",
    "surface.background": "#fdf6e3", "elevated_surface.background": "#fdf6e3""##;

#[gpui::test]
fn faint_text_is_never_read_worse_than_with_the_default_strengths(cx: &mut TestAppContext) {
    let rows = [
        ("#2a1a6e", Some(0.6)),
        ("#268bd2", Some(1.0)),
        ("#657b83", Some(1.0)),
        ("#2a1a6e", None),
    ];
    for (ember, strength) in rows {
        let keys = format!(r#"{FAINT}, "accents.ember": "{ember}""#);
        let (base, _) = active(
            cx,
            &family(&format!("{{ {keys} }}"), "light"),
            AccentPreset::Ember,
        );
        let style = match strength {
            Some(k) => format!(r#"{{ {keys}, "accents.wash": {k}, "accents.tint": {k} }}"#),
            None => format!("{{ {keys} }}"),
        };
        let (c, soft_text) = active(cx, &family(&style, "light"), AccentPreset::Ember);
        let tag = format!("{ember} {strength:?}");
        assert!(c.accent_soft.a <= 0.12 + 1e-6, "{tag}: wash");
        for ground in grounds(&c) {
            let soft = over(c.accent_soft, ground);
            assert!(
                contrast(soft_text, soft) >= 4.5,
                "{tag}: soft text {}",
                contrast(soft_text, soft)
            );
        }
        assert!(
            contrast(c.text, c.element_selected) >= contrast(c.text, base.element_selected),
            "{tag}: selected row"
        );
    }
}

#[gpui::test]
fn the_alpha_of_the_text_counts(cx: &mut TestAppContext) {
    let json = family(
        r##"{ "text": "#000000b3", "accents.ember": "#757575",
            "accents.wash": 1, "accents.tint": 1 }"##,
        "light",
    );
    let (c, _) = active(cx, &json, AccentPreset::Ember);
    for ground in grounds(&c) {
        let soft = over(c.accent_soft, ground);
        assert!(
            reads(c.text, soft) >= 4.5,
            "text on the wash {}",
            reads(c.text, soft)
        );
    }
    let row = reads(c.text, c.element_selected);
    assert!(row >= 4.5, "selected row {row}");
}

#[gpui::test]
fn text_on_the_success_green_reads_with_a_light_accent(cx: &mut TestAppContext) {
    let marks = |cx: &mut TestAppContext, style: &str| {
        let (c, _) = active(cx, &family(style, "light"), AccentPreset::Ember);
        cx.update(|cx| {
            let on = parla_tokens(cx.theme()).on_success;
            (c.text_on_accent, on, cx.theme().status().success)
        })
    };
    let (_, on, success) = marks(cx, r##"{ "accents.ember": "#ffd400" }"##);
    assert!(contrast(on, success) >= 4.5, "{}", contrast(on, success));
    // Without the keys it is the text on the accent, as it always was.
    let (on_accent, on, _) = marks(cx, "{}");
    assert_eq!(on, on_accent);
}

#[gpui::test]
fn bad_strengths_are_clamped_or_dropped(cx: &mut TestAppContext) {
    let (plain, _) = active(cx, &family("{}", "light"), AccentPreset::Coral);
    let json = family(r#"{ "accents.wash": -1, "accents.tint": 0 }"#, "light");
    let (c, _) = active(cx, &json, AccentPreset::Coral);
    // The lowest strength that can be seen.
    assert!((c.accent_soft.a - 0.05).abs() < 1e-6, "{}", c.accent_soft.a);
    assert_ne!(c.element_selected, c.panel_background);
    let json = family(
        r#"{ "accents.wash": "0.5", "accents.tint": null,
            "parla": { "avatar_saturation": "x", "avatar_lightness": -3 } }"#,
        "light",
    );
    let (c, _) = active(cx, &json, AccentPreset::Coral);
    assert_eq!(c.accent_soft.a, plain.accent_soft.a);
    assert_eq!(c.element_selected, plain.element_selected);
    let fill = cx.update(|cx| avatar_fill(0.3, cx.theme()));
    assert_eq!(fill, gpui::hsla(0.3, 0.45, 0.0, 1.0));
}

#[gpui::test]
fn text_just_above_the_limit_stays_readable(cx: &mut TestAppContext) {
    // Legibility wins over the lowest visible strength.
    let json = family(
        r##"{ "text": "#767676", "panel.background": "#ffffff", "accents.ember": "#2a1a6e" }"##,
        "light",
    );
    let (c, _) = active(cx, &json, AccentPreset::Ember);
    assert!(contrast(c.text, c.element_selected) >= 4.5);
}

#[gpui::test]
fn a_saved_copy_holds_the_ten_keys_and_only_those_set(cx: &mut TestAppContext) {
    const KEYS: [&str; 10] = [
        "accents.ember",
        "accents.amber",
        "accents.coral",
        "accents.ink",
        "accents.on_light",
        "accents.on_dark",
        "accents.wash",
        "accents.tint",
        "avatar_saturation",
        "avatar_lightness",
    ];
    let saved = |cx: &mut TestAppContext, style: &str| {
        active(cx, &family(style, "light"), AccentPreset::Brand);
        cx.update(|cx| {
            let theme = ThemeRegistry::global(cx).get("Mine").unwrap();
            to_family_json(&theme, "Mine", &[])
        })
    };
    let all = r##"{ "accents.ember": "#2a1a6e", "accents.amber": "#0b4f2f",
        "accents.coral": "#5e0b4f", "accents.ink": "#003a5c", "accents.on_light": "#fff4e0",
        "accents.on_dark": "#001100", "accents.wash": 0.1, "accents.tint": 0.2,
        "parla": { "avatar_saturation": 0.8, "avatar_lightness": 0.25 } }"##;
    let json = saved(cx, all);
    for key in KEYS {
        assert!(json.contains(&format!("\"{key}\"")), "{key} is missing");
    }
    for preset in PRESETS.map(|(preset, _)| preset) {
        let before = active(cx, &family(all, "light"), preset);
        assert_eq!(before, active(cx, &json, preset), "{preset:?}");
    }
    let plain = saved(cx, "{}");
    for key in KEYS {
        assert!(!plain.contains(&format!("\"{key}\"")), "{key} was written");
    }
}

/// The success text is derived, so it is saved only when a file or an edit
/// sets it.
#[gpui::test]
fn a_success_text_set_by_the_file_or_an_edit_is_saved(cx: &mut TestAppContext) {
    let save = |cx: &mut TestAppContext, style: &str, edits: &[(&str, Hsla)]| {
        active(cx, &family(style, "light"), AccentPreset::Ember);
        cx.update(|cx| {
            let theme = ThemeRegistry::global(cx).get("Mine").unwrap();
            to_family_json(&theme, "Mine", edits)
        })
    };
    let from_file = save(cx, r##"{ "parla": { "on_success": "#112233" } }"##, &[]);
    assert!(
        from_file.contains(r##""on_success": "#112233"##),
        "{from_file}"
    );
    let ink = parse_color("#445566").unwrap();
    let edited = save(cx, "{}", &[("parla.on_success", ink)]);
    assert!(edited.contains(r##""on_success": "#445566"##), "{edited}");
}
