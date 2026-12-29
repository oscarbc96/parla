use gpui::{TestAppContext, WindowAppearance};
use settings::{Settings, ThemeMode, ThemeSelection};
use themes::color::rgb_to_hsla;
use themes::{ActiveTheme, Appearance, ThemeRegistry};
use themes::{
    DEFAULT_DARK, DEFAULT_LIGHT, SyntaxClass, ThemeWarning, init, load_user_themes, parla_tokens,
    resolve,
};

const SAMPLE: &str = include_str!("fixtures/zed-format-sample.json");
const BUILTIN: &str = include_str!("../../../../assets/themes/parla.json");
const HIGH_CONTRAST: &str = include_str!("../../../../assets/themes/parla-high-contrast.json");

fn selection(mode: ThemeMode) -> ThemeSelection {
    ThemeSelection {
        mode,
        light: DEFAULT_LIGHT.into(),
        dark: DEFAULT_DARK.into(),
    }
}

fn setup(cx: &mut TestAppContext) -> std::sync::Arc<ThemeRegistry> {
    cx.update(|cx| {
        init(cx, &Settings::default());
        ThemeRegistry::global(cx)
    })
}

#[gpui::test]
fn builtins_registered(cx: &mut TestAppContext) {
    let registry = setup(cx);
    for name in [
        "Parla Light",
        "Parla Dark",
        "Parla High Contrast Light",
        "Parla High Contrast Dark",
    ] {
        assert!(registry.get(name).is_ok(), "{name} not registered");
    }
    // The old built-ins were removed.
    for name in ["Paper", "Ember"] {
        assert!(registry.get(name).is_err(), "{name} must not be registered");
    }
}

#[gpui::test]
fn init_activates_a_parla_theme(cx: &mut TestAppContext) {
    setup(cx);
    let name = cx.update(|cx| cx.theme().name.to_string());
    assert!(
        name == "Parla Light" || name == "Parla Dark",
        "active theme was {name}"
    );
}

#[gpui::test]
fn system_mode_follows_appearance(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let sel = selection(ThemeMode::System);
    let (dark, w1) = resolve(&registry, &sel, WindowAppearance::Dark);
    let (light, w2) = resolve(&registry, &sel, WindowAppearance::Light);
    assert_eq!(dark.name.as_ref(), "Parla Dark");
    assert_eq!(light.name.as_ref(), "Parla Light");
    assert!(w1.is_none() && w2.is_none());
}

#[gpui::test]
fn explicit_mode_ignores_system(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let (t, _) = resolve(
        &registry,
        &selection(ThemeMode::Light),
        WindowAppearance::Dark,
    );
    assert_eq!(t.name.as_ref(), "Parla Light");
    let (t, _) = resolve(
        &registry,
        &selection(ThemeMode::Dark),
        WindowAppearance::Light,
    );
    assert_eq!(t.name.as_ref(), "Parla Dark");
}

#[gpui::test]
fn zed_theme_file_loads(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("one.json"), SAMPLE).unwrap();
    let errors = load_user_themes(&registry, dir.path());
    assert!(errors.is_empty(), "{errors:?}");
    assert!(registry.get("Sample Dark").is_ok());
    assert!(registry.get("Sample Light").is_ok());
}

#[gpui::test]
fn parla_tokens_fall_back(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("one.json"), SAMPLE).unwrap();
    load_user_themes(&registry, dir.path());
    let theme = registry.get("Sample Light").unwrap();
    let tokens = parla_tokens(&theme);
    assert_eq!(tokens.sidebar_background, theme.colors().panel_background);
    assert_eq!(tokens.sidebar_text, theme.colors().text);
    assert_eq!(tokens.sidebar_active, theme.colors().element_selected);
    assert_eq!(
        tokens.message_mention_background,
        theme.colors().editor_document_highlight_read_background
    );
    assert_eq!(tokens.presence_active, theme.status().success);
    assert_eq!(tokens.presence_away, theme.status().warning);
    assert_eq!(tokens.avatar_text, gpui::white());
    assert_eq!(tokens.danger_text, gpui::white());
    assert_eq!(tokens.warning_text, gpui::black());
    // The chrome tokens added with the design pass fall back to the sidebar
    // and interface colours.
    let c = theme.colors();
    assert_eq!(tokens.sidebar_rail, tokens.sidebar_background);
    assert_eq!(tokens.sidebar_border, tokens.sidebar_text.opacity(0.1));
    assert_eq!(tokens.sidebar_hover, tokens.sidebar_text.opacity(0.07));
    assert_eq!(tokens.sidebar_muted, tokens.sidebar_text.opacity(0.65));
    assert_eq!(tokens.sidebar_text_strong, tokens.sidebar_text);
    assert_eq!(tokens.signal, c.text_accent);
    assert_eq!(tokens.signal_text, c.text_accent);
    assert_eq!(tokens.signal_soft, c.text_accent.opacity(0.14));
    assert_eq!(tokens.text_subtle, c.text_muted);
    assert_eq!(tokens.mention_text, c.text);
    assert_eq!(tokens.mention_background, c.text_accent.opacity(0.14));
    assert_eq!(tokens.accent_soft_text, c.text);
    assert_eq!(tokens.border_subtle, c.border);
    assert_eq!(tokens.success_soft, theme.status().success.opacity(0.14));
    assert_eq!(tokens.warning_soft, theme.status().warning.opacity(0.14));
    assert_eq!(tokens.danger_soft, theme.status().error.opacity(0.14));
    assert_eq!(tokens.border_control, c.border_strong);
    let parla = registry.get("Parla Light").unwrap();
    assert_eq!(tokens.chart, parla_tokens(&parla).chart);
}

#[gpui::test]
fn parla_object_overrides_tokens(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let light = registry.get("Parla Light").unwrap();
    let tokens = parla_tokens(&light);
    assert_ne!(tokens.sidebar_background, light.colors().panel_background);
    for name in ["Parla Light", "Parla Dark"] {
        let tokens = parla_tokens(&registry.get(name).unwrap());
        assert_eq!(tokens.avatar_text, gpui::white(), "{name}");
        // Parla Dark's count badges carry dark text for contrast on the coral.
        let danger = if name == "Parla Dark" {
            rgb_to_hsla(gpui::rgb(0x16151f))
        } else {
            gpui::white()
        };
        assert_eq!(tokens.danger_text, danger, "{name}");
        assert_eq!(tokens.warning_text, gpui::black(), "{name}");
    }
}

#[gpui::test]
fn unknown_theme_falls_back(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let mut sel = selection(ThemeMode::Light);
    sel.light = "Nope".into();
    let (t, warning) = resolve(&registry, &sel, WindowAppearance::Light);
    assert_eq!(t.name.as_ref(), "Parla Light");
    assert_eq!(warning, Some(ThemeWarning::NotFound("Nope".into())));
}

#[gpui::test]
fn removed_builtin_names_fall_back_to_defaults(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let mut sel = selection(ThemeMode::System);
    sel.light = "Paper".into();
    sel.dark = "Ember".into();
    let (light, w) = resolve(&registry, &sel, WindowAppearance::Light);
    assert_eq!(light.name.as_ref(), "Parla Light");
    assert_eq!(w, Some(ThemeWarning::NotFound("Paper".into())));
    let (dark, w) = resolve(&registry, &sel, WindowAppearance::Dark);
    assert_eq!(dark.name.as_ref(), "Parla Dark");
    assert_eq!(w, Some(ThemeWarning::NotFound("Ember".into())));
}

#[gpui::test]
fn bad_theme_file_reported_not_loaded(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("bad.json"), "{").unwrap();
    std::fs::write(dir.path().join("one.json"), SAMPLE).unwrap();
    let errors = load_user_themes(&registry, dir.path());
    assert_eq!(errors.len(), 1);
    assert!(errors[0].path.ends_with("bad.json"));
    assert!(registry.get("Sample Dark").is_ok());
}

#[gpui::test]
fn user_theme_overrides_builtin_name(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let before = registry.get("Parla Light").unwrap();
    let before_sidebar = parla_tokens(&before).sidebar_background;
    let dir = tempfile::tempdir().unwrap();
    let custom = r##"{"name":"Mine","author":"me","themes":[{"name":"Parla Light","appearance":"light",
        "style":{"background":"#112233ff","parla":{"sidebar_background":"#445566ff"}}}]}"##;
    std::fs::write(dir.path().join("mine.json"), custom).unwrap();
    let errors = load_user_themes(&registry, dir.path());
    assert!(errors.is_empty(), "{errors:?}");
    let after = registry.get("Parla Light").unwrap();
    assert_ne!(before.colors().background, after.colors().background);
    assert_ne!(before_sidebar, parla_tokens(&after).sidebar_background);
}

#[test]
fn defaults_name_builtin_themes() {
    let sel = Settings::default().theme;
    assert_eq!(sel.light, DEFAULT_LIGHT);
    assert_eq!(sel.dark, DEFAULT_DARK);
}

#[test]
fn builtins_avoid_brand_palette() {
    let forbidden = ["3f0e40", "350d36", "4a154b"];
    let lower = format!("{BUILTIN}{HIGH_CONTRAST}").to_lowercase();
    for f in forbidden {
        assert!(
            !lower.contains(f),
            "built-in theme contains forbidden colour #{f}"
        );
    }
}

#[gpui::test]
fn zed_format_file_maps_keys_and_ignores_the_rest(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("sample.json"), SAMPLE).unwrap();
    assert!(load_user_themes(&registry, dir.path()).is_empty());
    let dark = registry.get("Sample Dark").unwrap();
    assert_eq!(dark.appearance, Appearance::Dark);
    let rgb = |hex: u32| rgb_to_hsla(gpui::rgb(hex));
    assert_eq!(dark.colors().background, rgb(0x3b414d));
    assert_eq!(dark.colors().text_accent, rgb(0x74ade8));
    assert_eq!(dark.colors().element_selected, rgb(0x454a56));
    assert_eq!(dark.status().success, rgb(0xa1c181));
    // An unparsable colour is dropped: the warning colour keeps the dark default.
    assert_eq!(dark.status().warning, rgb(0xe0b04a));
    // The `parla` object is kept; a bad entry in it falls back.
    let tokens = parla_tokens(&dark);
    assert_eq!(tokens.sidebar_background, rgb(0x1b1e24));
    assert_eq!(tokens.presence_away, dark.status().warning);
    let light = registry.get("Sample Light").unwrap();
    assert_eq!(light.appearance, Appearance::Light);
    assert_eq!(light.colors().background, rgb(0xdcdcdd));
}

#[gpui::test]
fn logo_tokens_default_per_appearance(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let rgb = |hex: u32| rgb_to_hsla(gpui::rgb(hex));
    // The sample themes set no logo keys: the defaults of their appearance apply.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("one.json"), SAMPLE).unwrap();
    load_user_themes(&registry, dir.path());
    let light = parla_tokens(&registry.get("Sample Light").unwrap()).logo;
    assert_eq!(light.bubble, rgb(0x211e4c));
    assert_eq!(light.rim.a, 0.0);
    assert_eq!(light.accent_1, rgb(0xffa611));
    assert_eq!(light.accent_2, rgb(0xfe6129));
    assert_eq!(light.accent_3, rgb(0xfd3459));
    assert_eq!(light.background, rgb(0xf8f7f5));
    let dark = parla_tokens(&registry.get("Sample Dark").unwrap()).logo;
    assert_eq!(dark.bubble, rgb(0x211f47));
    assert_eq!(dark.rim, rgb(0x3a3a78));
    assert_eq!(dark.accent_1, rgb(0xfea604));
    assert_eq!(dark.background, rgb(0x121215));
}

#[gpui::test]
fn logo_tokens_read_the_parla_object(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let json = r##"{ "name": "L", "author": "t", "themes": [ { "name": "Logo Theme",
        "appearance": "dark", "style": { "parla": {
        "logo.background": "#010203", "logo.bubble": "#040506", "logo.rim": "#070809ff",
        "logo.accent_1": "#0a0b0c", "logo.accent_2": "nope" } } } ] }"##;
    std::fs::write(dir.path().join("l.json"), json).unwrap();
    assert!(load_user_themes(&registry, dir.path()).is_empty());
    let logo = parla_tokens(&registry.get("Logo Theme").unwrap()).logo;
    let rgb = |hex: u32| rgb_to_hsla(gpui::rgb(hex));
    assert_eq!(logo.background, rgb(0x010203));
    assert_eq!(logo.bubble, rgb(0x040506));
    assert_eq!(logo.rim, rgb(0x070809));
    assert_eq!(logo.accent_1, rgb(0x0a0b0c));
    // Unparsable: falls back to the dark default.
    assert_eq!(logo.accent_2, rgb(0xf85e22));
    assert_eq!(logo.accent_3, rgb(0xfd2e57));
}

#[gpui::test]
fn builtin_themes_set_logo_tokens(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let rgb = |hex: u32| rgb_to_hsla(gpui::rgb(hex));
    let light = parla_tokens(&registry.get("Parla Light").unwrap()).logo;
    assert_eq!(light.accent_1, rgb(0xffa611));
    let dark = parla_tokens(&registry.get("Parla Dark").unwrap()).logo;
    assert_eq!(dark.rim, rgb(0x3a3a78));
}

const TOKENS: &str = include_str!("../../../../docs/design/parla.tokens.json");

/// Resolves `{a.b.c}` references in the W3C tokens file down to a hex colour.
fn token_hex(tokens: &serde_json::Value, path: &str) -> u32 {
    let mut value = path.to_string();
    for _ in 0..8 {
        let mut node = tokens;
        for key in value.split('.') {
            node = &node[key];
        }
        let raw = node["$value"].as_str().unwrap_or_else(|| panic!("{value}"));
        if let Some(r) = raw.strip_prefix('{').and_then(|r| r.strip_suffix('}')) {
            value = r.to_string();
            continue;
        }
        let hex = raw.trim_start_matches('#');
        assert_eq!(hex.len(), 6, "{raw} must be opaque");
        return u32::from_str_radix(hex, 16).unwrap();
    }
    panic!("reference loop at {path}");
}

/// Like `token_hex` but keeps an alpha channel: returns `0xRRGGBBAA`.
fn token_rgba(tokens: &serde_json::Value, path: &str) -> u32 {
    let mut value = path.to_string();
    for _ in 0..8 {
        let mut node = tokens;
        for key in value.split('.') {
            node = &node[key];
        }
        let raw = node["$value"].as_str().unwrap_or_else(|| panic!("{value}"));
        if let Some(r) = raw.strip_prefix('{').and_then(|r| r.strip_suffix('}')) {
            value = r.to_string();
            continue;
        }
        let hex = raw.trim_start_matches('#');
        let v = u32::from_str_radix(hex, 16).unwrap();
        return if hex.len() == 6 { (v << 8) | 0xff } else { v };
    }
    panic!("reference loop at {path}");
}

#[gpui::test]
fn brand_themes_match_design_tokens(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let tokens: serde_json::Value = serde_json::from_str(TOKENS).unwrap();
    let rgb = |hex: u32| rgb_to_hsla(gpui::rgb(hex));
    for (name, mode) in [
        ("Parla Light", "light"),
        ("Parla Dark", "dark"),
        ("Parla High Contrast Light", "high-contrast-light"),
        ("Parla High Contrast Dark", "high-contrast-dark"),
    ] {
        let theme = registry.get(name).unwrap();
        let t = |p: &str| rgb(token_hex(&tokens, &format!("theme.{mode}.{p}")));
        assert_eq!(
            parla_tokens(&theme).sidebar_background,
            t("sidebar.bg"),
            "{name} sidebar"
        );
        let tt = parla_tokens(&theme);
        let t = |p: &str| {
            rgb_to_hsla(gpui::rgba(token_rgba(
                &tokens,
                &format!("theme.{mode}.{p}"),
            )))
        };
        for (got, path) in [
            (tt.sidebar_rail, "sidebar.rail"),
            (tt.sidebar_border, "sidebar.border"),
            (tt.sidebar_hover, "sidebar.hover"),
            (tt.sidebar_muted, "sidebar.muted"),
            (tt.sidebar_text_strong, "sidebar.text-strong"),
            (tt.signal, "signal.default"),
            (tt.signal_text, "signal.text"),
            (tt.signal_soft, "signal.soft"),
            (tt.text_subtle, "text.subtle"),
            (tt.mention_text, "mention.text"),
            (tt.mention_background, "mention.bg"),
            (tt.accent_soft_text, "accent.soft-text"),
            (tt.border_subtle, "border.subtle"),
            (tt.success_soft, "status.success-soft"),
            (tt.warning_soft, "status.warning-soft"),
            (tt.danger_soft, "status.danger-soft"),
            (tt.info, "status.info"),
            (tt.info_soft, "status.info-soft"),
            (tt.border_control, "border.control"),
            (tt.bg_sunken, "bg.sunken"),
            (tt.switch_thumb, "switch.thumb"),
            (tt.bg_overlay, "bg.overlay"),
            (tt.bg_broadcast, "bg.broadcast"),
            (tt.bg_skeleton, "bg.skeleton"),
            (tt.code_text, "code.text"),
            (tt.code_border, "code.border"),
            (tt.viewer_bg, "viewer.bg"),
            (tt.viewer_stage, "viewer.stage"),
            (tt.viewer_text, "viewer.text"),
            (tt.viewer_muted, "viewer.muted"),
            (tt.viewer_border, "viewer.border"),
            (tt.viewer_control_hover, "viewer.control-hover"),
            (tt.viewer_nav_bg, "viewer.nav-bg"),
            (tt.viewer_focus, "viewer.focus"),
            (tt.viewer_paper_selection, "viewer.paper-selection"),
            (tt.viewer_paper_focus, "viewer.paper-focus"),
            (tt.selection_background, "selection.background"),
            (tt.code_keyword, "code.keyword"),
            (tt.code_string, "code.string"),
            (tt.code_function, "code.function"),
            (tt.code_comment, "code.comment"),
            (tt.code_number, "code.number"),
            (tt.code_type, "code.type"),
            (tt.chart[0], "chart.1"),
            (tt.chart[1], "chart.2"),
            (tt.chart[2], "chart.3"),
            (tt.chart[3], "chart.4"),
            (tt.chart[4], "chart.5"),
            (tt.chart[5], "chart.6"),
            (tt.chart[6], "chart.7"),
            (tt.chart[7], "chart.8"),
        ] {
            assert_eq!(got, t(path), "{name} {path}");
        }
        assert_eq!(theme.status().info, t("status.info"), "{name} info");
        assert_eq!(
            theme.status().info_soft,
            t("status.info-soft"),
            "{name} info ground"
        );
        assert_eq!(
            theme.colors().scrollbar_thumb,
            t("scrollbar.thumb"),
            "{name} scrollbar thumb"
        );
        assert_eq!(
            theme.colors().scrollbar_thumb_hover,
            t("scrollbar.thumb-hover"),
            "{name} scrollbar thumb hover"
        );
        assert_eq!(theme.colors().text, t("text.default"), "{name} text");
        assert_eq!(theme.colors().background, t("bg.app"), "{name} background");
        assert_eq!(
            theme.colors().element_background,
            t("accent.default"),
            "{name} element"
        );
        assert_eq!(
            theme.colors().border_focused,
            t("border.focus"),
            "{name} focus ring"
        );
        assert_eq!(
            theme.colors().border_strong,
            t("border.strong"),
            "{name} strong border"
        );
        assert_eq!(
            theme.colors().text_on_accent,
            t("accent.text"),
            "{name} text on accent"
        );
    }
}

/// Selected message text and text fields keep every foreground readable. The
/// selection paints over the surface and over a mention's chip; code includes
/// both the six named colours and the classes that fall back to plain text.
#[gpui::test]
fn selected_text_stays_readable_in_every_builtin_theme(cx: &mut TestAppContext) {
    let registry = setup(cx);
    for (name, minimum) in [
        ("Parla Light", 4.5),
        ("Parla Dark", 4.5),
        ("Parla High Contrast Light", 7.0),
        ("Parla High Contrast Dark", 7.0),
    ] {
        let theme = registry.get(name).unwrap();
        let c = theme.colors();
        let t = parla_tokens(&theme);
        let selected = themes::over(t.selection_background, c.surface_background);
        let mention = themes::over(
            t.selection_background,
            themes::over(t.mention_background, c.surface_background),
        );
        for (role, foreground, ground) in [
            ("text", c.text, selected),
            ("muted text", c.text_muted, selected),
            ("subtle text", t.text_subtle, selected),
            ("link", c.text_accent, selected),
            ("mention", t.mention_text, mention),
            ("inline code", t.code_text, selected),
        ] {
            let ratio = themes::contrast(foreground, ground);
            assert!(
                ratio >= minimum,
                "{name}: {role} on selection is {ratio:.2}:1, below {minimum:.1}:1"
            );
        }
        let known = [
            t.code_keyword,
            t.code_string,
            t.code_function,
            t.code_comment,
            t.code_number,
            t.code_type,
        ];
        for class in SyntaxClass::ALL {
            let foreground = t
                .syntax
                .highlight(class, None, known)
                .color
                .unwrap_or(c.text);
            let ratio = themes::contrast(foreground, selected);
            assert!(
                ratio >= minimum,
                "{name}: {} on selection is {ratio:.2}:1, below {minimum:.1}:1",
                class.name()
            );
        }
    }
}

/// Loading placeholders (`bg.skeleton`) stay visible on every ground a pane
/// can have, in every built-in theme (PAR-117: they vanished on the dark
/// thread panel).
#[gpui::test]
fn skeleton_shows_on_every_pane_ground(cx: &mut TestAppContext) {
    let registry = setup(cx);
    for name in [
        "Parla Light",
        "Parla Dark",
        "Parla High Contrast Light",
        "Parla High Contrast Dark",
    ] {
        let theme = registry.get(name).unwrap();
        let c = theme.colors();
        let sk = parla_tokens(&theme).bg_skeleton;
        for (ground, bg) in [
            ("app", c.background),
            ("surface", c.surface_background),
            ("editor", c.editor_background),
        ] {
            let ratio = themes::contrast(sk, bg);
            assert!(ratio >= 1.2, "{name}: skeleton on {ground} is {ratio:.2}:1");
        }
    }
}

#[test]
fn every_builtin_colour_string_parses() {
    fn walk(v: &serde_json::Value, path: &str, bad: &mut Vec<String>) {
        match v {
            serde_json::Value::String(s) if s.starts_with('#') => {
                if !matches!(s.len(), 4 | 5 | 7 | 9)
                    || !s[1..].chars().all(|c| c.is_ascii_hexdigit())
                {
                    bad.push(format!("{path}: {s}"));
                }
            }
            serde_json::Value::Object(m) => m
                .iter()
                .for_each(|(k, v)| walk(v, &format!("{path}.{k}"), bad)),
            serde_json::Value::Array(a) => a
                .iter()
                .enumerate()
                .for_each(|(i, v)| walk(v, &format!("{path}[{i}]"), bad)),
            _ => {}
        }
    }
    let mut bad = Vec::new();
    for file in [BUILTIN, HIGH_CONTRAST] {
        let v: serde_json::Value = serde_json::from_str(file).unwrap();
        walk(&v, "", &mut bad);
    }
    assert!(bad.is_empty(), "unparsable colours: {bad:?}");
}

#[gpui::test]
fn list_has_builtins_then_user_themes_light_first_sorted(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let names = |r: &ThemeRegistry| -> Vec<String> {
        r.list().iter().map(|t| t.name.to_string()).collect()
    };
    assert_eq!(
        names(&registry),
        [
            "Parla Light",
            "Parla Dark",
            "Parla High Contrast Light",
            "Parla High Contrast Dark"
        ]
    );
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("one.json"), SAMPLE).unwrap();
    load_user_themes(&registry, dir.path());
    assert_eq!(
        names(&registry),
        [
            "Parla Light",
            "Parla Dark",
            "Parla High Contrast Light",
            "Parla High Contrast Dark",
            "Sample Light",
            "Sample Dark"
        ]
    );
}

/// A hovered row in a menu or select list (drawn on the raised surface) must
/// look different from the list around it, in every built-in theme.
#[gpui::test]
fn hover_shows_on_the_raised_surface(cx: &mut TestAppContext) {
    let registry = setup(cx);
    for name in [
        "Parla Light",
        "Parla Dark",
        "Parla High Contrast Light",
        "Parla High Contrast Dark",
    ] {
        let c = *registry.get(name).unwrap().colors();
        assert_ne!(
            c.element_hover, c.elevated_surface_background,
            "{name}: hover is invisible on a menu"
        );
        assert_ne!(
            c.element_hover, c.surface_background,
            "{name}: hover is invisible on the surface"
        );
        assert_ne!(
            c.element_hover, c.element_active,
            "{name}: hover equals pressed"
        );
    }
}

/// Loads the single theme in `json` (a theme-family file) as a user theme.
fn load_one(cx: &mut TestAppContext, json: &str, name: &str) -> std::sync::Arc<themes::Theme> {
    let registry = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("one.json"), json).unwrap();
    let errors = load_user_themes(&registry, dir.path());
    assert!(errors.is_empty(), "{errors:?}");
    registry.get(name).unwrap()
}

/// A theme written for another editor has a `syntax` block and no `parla`
/// object: its syntax colours still reach the code tokens.
#[gpui::test]
fn syntax_colours_load_without_a_parla_object(cx: &mut TestAppContext) {
    let theme = load_one(
        cx,
        r##"{ "themes": [ { "name": "Plain Syntax", "appearance": "dark", "style": {
            "syntax": {
                "keyword": { "color": "#ff0000" },
                "string": { "color": "#00ff00" },
                "function": { "color": "#0000ff" },
                "comment": { "color": "#111111" },
                "number": { "color": "#222222" },
                "type": { "color": "#333333" }
            }
        } } ] }"##,
        "Plain Syntax",
    );
    let tokens = parla_tokens(&theme);
    assert_eq!(tokens.code_keyword, hex("#ff0000"));
    assert_eq!(tokens.code_string, hex("#00ff00"));
    assert_eq!(tokens.code_function, hex("#0000ff"));
    assert_eq!(tokens.code_comment, hex("#111111"));
    assert_eq!(tokens.code_number, hex("#222222"));
    assert_eq!(tokens.code_type, hex("#333333"));
}

/// A theme that sets the top-level `info` keys and no `parla.info` gets one
/// informational colour everywhere: the chat token follows `status.info`, not
/// the accent.
#[gpui::test]
fn info_tokens_fall_back_to_the_status_info_colours(cx: &mut TestAppContext) {
    let theme = load_one(
        cx,
        r##"{ "themes": [ { "name": "Plain Info", "appearance": "light", "style": {
            "text.accent": "#aa0000",
            "accent.soft": "#bb0000",
            "info": "#112233",
            "info.background": "#445566"
        } } ] }"##,
        "Plain Info",
    );
    let tokens = parla_tokens(&theme);
    assert_eq!(theme.status().info, hex("#112233"));
    assert_eq!(theme.status().info_soft, hex("#445566"));
    assert_eq!(tokens.info, theme.status().info);
    assert_eq!(tokens.info_soft, theme.status().info_soft);
}

fn hex(text: &str) -> gpui::Hsla {
    themes::parse_color(text).unwrap()
}

#[gpui::test]
fn viewer_colors_put_the_dark_viewer_palette_in_the_shared_controls(cx: &mut TestAppContext) {
    setup(cx);
    let theme = cx.update(|cx| cx.theme().clone());
    let t = parla_tokens(&theme);
    let c = themes::viewer_colors(theme.colors(), &t);
    assert_eq!(c.text, t.viewer_text);
    assert_eq!(c.text_muted, t.viewer_muted);
    assert_eq!(c.element_hover, t.viewer_control_hover);
    assert_eq!(c.border, t.viewer_border);
    assert_eq!(c.border_focused, t.viewer_focus);
    assert_eq!(c.surface_background, t.viewer_bg);
    // Everything else is the theme's own.
    assert_eq!(c.background, theme.colors().background);
}

#[gpui::test]
fn observe_theme_runs_when_the_active_theme_is_replaced(cx: &mut TestAppContext) {
    setup(cx);
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = seen.clone();
    cx.update(|cx| {
        themes::observe_theme(cx, move |cx| {
            log.borrow_mut().push(cx.theme().name.to_string())
        });
        let mut s = Settings::default();
        s.theme.mode = ThemeMode::Dark;
        themes::apply(cx, &s);
    });
    // Observers run when the update's effects flush, so one change per update.
    cx.update(|cx| {
        let mut s = Settings::default();
        s.theme.mode = ThemeMode::Light;
        themes::apply(cx, &s);
    });
    assert_eq!(*seen.borrow(), ["Parla Dark", "Parla Light"]);
}

#[gpui::test]
fn status_error_reads_on_every_ground_in_every_builtin_theme(cx: &mut TestAppContext) {
    let registry = setup(cx);
    for name in [
        "Parla Light",
        "Parla Dark",
        "Parla High Contrast Light",
        "Parla High Contrast Dark",
    ] {
        let theme = registry.get(name).unwrap();
        let error = theme.status().error;
        let c = theme.colors();
        for (ground, bg) in [
            ("background", c.background),
            ("surface_background", c.surface_background),
            ("elevated_surface_background", c.elevated_surface_background),
        ] {
            let ratio = themes::contrast(error, bg);
            assert!(
                ratio >= 4.5,
                "{name}: status.error on {ground} is {ratio:.2}:1"
            );
        }
    }
}

/// The classes a theme file sets beyond the first six.
const MORE_CLASSES: [&str; 7] = [
    "variable",
    "property",
    "operator",
    "punctuation",
    "constant",
    "tag",
    "attribute",
];

fn entry(theme: &themes::Theme, key: &str) -> Option<gpui::Hsla> {
    themes::color_entries(theme)
        .into_iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v)
}

#[gpui::test]
fn every_syntax_class_has_a_key_that_follows_the_text_colour(cx: &mut TestAppContext) {
    let set: Vec<String> = MORE_CLASSES
        .iter()
        .enumerate()
        .map(|(i, class)| format!("\"{class}\": {{ \"color\": \"#{:02x}0000\" }}", i + 1))
        .collect();
    let theme = load_one(
        cx,
        &format!(
            r##"{{ "themes": [ {{ "name": "All Classes", "appearance": "dark", "style": {{
                "syntax": {{ {} }} }} }} ] }}"##,
            set.join(",")
        ),
        "All Classes",
    );
    for (i, class) in MORE_CLASSES.iter().enumerate() {
        let want = hex(&format!("#{:02x}0000", i + 1));
        assert_eq!(entry(&theme, &format!("syntax.{class}")), Some(want));
    }
    let plain = load_one(
        cx,
        r##"{ "themes": [ { "name": "No Classes", "appearance": "dark", "style": {
            "text": "#abcdef" } } ] }"##,
        "No Classes",
    );
    for class in MORE_CLASSES {
        assert_eq!(
            entry(&plain, &format!("syntax.{class}")),
            Some(hex("#abcdef"))
        );
    }
}

/// Saving keeps the styles, and an unset colour that follows the text colour is
/// written only when the theme set it or the user edited it.
#[gpui::test]
fn saving_keeps_syntax_styles_and_leaves_unset_classes_out(cx: &mut TestAppContext) {
    let theme = load_one(
        cx,
        r##"{ "themes": [ { "name": "Styled", "appearance": "light", "style": {
            "syntax": {
                "keyword": { "color": "#ff0000", "font_weight": 700 },
                "comment": { "font_style": "normal" },
                "tag": { "font_style": "italic" },
                "variable": { "color": "#00ff00", "font_weight": 600 }
            } } } ] }"##,
        "Styled",
    );
    let saved = themes::to_family_json(&theme, "Saved", &[("syntax.constant", hex("#0000ff"))]);
    let json: serde_json::Value = serde_json::from_str(&saved).unwrap();
    let syntax = &json["themes"][0]["style"]["syntax"];
    assert_eq!(syntax["keyword"]["font_weight"], 700);
    assert_eq!(syntax["comment"]["font_style"], "normal");
    assert_eq!(syntax["tag"]["font_style"], "italic");
    assert!(syntax["tag"].get("color").is_none(), "{syntax}");
    assert_eq!(syntax["variable"]["color"], "#00ff00");
    assert_eq!(syntax["variable"]["font_weight"], 600);
    assert_eq!(syntax["constant"]["color"], "#0000ff");
    assert!(syntax.get("operator").is_none(), "{syntax}");
    let back = load_one(cx, &saved, "Saved");
    assert_eq!(
        themes::to_family_json(&back, "Saved", &[]),
        saved,
        "a second save writes the same file"
    );
}

/// The built-ins leave `syntax.variable` unset, so identifiers follow `text`
/// when it is edited.
#[gpui::test]
fn identifiers_follow_an_edited_text_colour_on_every_builtin_theme(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let edited = hex("#123456");
    let saved: Vec<(String, String)> = [
        "Parla Light",
        "Parla Dark",
        "Parla High Contrast Light",
        "Parla High Contrast Dark",
    ]
    .iter()
    .map(|name| {
        let theme = registry.get(name).unwrap();
        let copy = format!("{name} Edited");
        let json = themes::to_family_json(&theme, &copy, &[("text", edited)]);
        (copy, json)
    })
    .collect();
    for (name, json) in saved {
        let back = load_one(cx, &json, &name);
        assert_eq!(entry(&back, "syntax.variable"), Some(edited), "{name}");
    }
}
