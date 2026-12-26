//! The Settings window's theme editor: the draft model (groups, edits, hex
//! input, contrast, the file it writes) and the page (edit, Reset, Save).

use std::sync::Arc;

use gpui::{Modifiers, TestAppContext, VisualTestContext};
use i18n::LocalePref;
use parla::settings_window::theme_editor::{
    Contrast, GROUPS, ThemeDraft, file_name, parse_hex_input,
};
use parla::settings_window::{Page, SettingsView};
use settings::{ConfigPaths, SettingsStore};
use themes::{Theme, ThemeRegistry};

fn parla_light(cx: &mut TestAppContext) -> Arc<Theme> {
    cx.update(|cx| {
        themes::init_default(cx);
        ThemeRegistry::global(cx)
            .get(themes::DEFAULT_LIGHT)
            .unwrap()
    })
}

fn red() -> gpui::Hsla {
    themes::parse_color("#ff0000").unwrap()
}

#[gpui::test]
fn groups_list_the_board_order_and_every_key_is_a_theme_key(cx: &mut TestAppContext) {
    let theme = parla_light(cx);
    let ids: Vec<&str> = GROUPS.iter().map(|g| g.id).collect();
    assert_eq!(
        ids,
        [
            "surfaces", "text", "accent", "sidebar", "mentions", "presence", "status", "logo"
        ]
    );
    let keys: Vec<&str> = themes::color_entries(&theme)
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    for group in &GROUPS {
        assert!(
            keys.contains(&group.base),
            "{} base {}",
            group.id,
            group.base
        );
        assert!(group.swatches.len() >= 2 && group.swatches.len() <= 4);
        for token in group.tokens {
            assert!(keys.contains(&token.key), "{}", token.key);
        }
        for key in group.swatches {
            assert!(keys.contains(key), "{key}");
        }
    }
}

#[gpui::test]
fn edits_count_and_reset_clears_them(cx: &mut TestAppContext) {
    let theme = parla_light(cx);
    let mut draft = ThemeDraft::new((*theme).clone(), "Parla Light (custom)".into());
    assert_eq!(draft.changed_count(), 0);
    let original = draft.value("parla.sidebar_text");
    draft.set("parla.sidebar_text", red());
    draft.set("parla.sidebar_active", red());
    assert_eq!(draft.changed_count(), 2);
    assert!(draft.is_changed("parla.sidebar_text"));
    assert_eq!(draft.value("parla.sidebar_text"), red());
    // Setting a token back to its base value drops the edit.
    draft.set(
        "parla.sidebar_active",
        theme_value(&theme, "parla.sidebar_active"),
    );
    assert_eq!(draft.changed_count(), 1);
    draft.reset();
    assert_eq!(draft.changed_count(), 0);
    assert_eq!(draft.value("parla.sidebar_text"), original);
}

fn theme_value(theme: &Theme, key: &str) -> gpui::Hsla {
    themes::color_entries(theme)
        .into_iter()
        .find(|(k, _)| *k == key)
        .unwrap()
        .1
}

#[test]
fn hex_input_takes_short_long_and_bare_forms() {
    assert_eq!(parse_hex_input("#ff0000"), Some(red()));
    assert_eq!(parse_hex_input(" FF0000 "), Some(red()));
    assert_eq!(parse_hex_input("#f00"), Some(red()));
    assert!(parse_hex_input("#ff000080").is_some());
    assert_eq!(parse_hex_input("#ff00g0"), None);
    assert_eq!(
        parse_hex_input("#ff00"),
        Some(themes::parse_color("#ff00").unwrap())
    );
    assert_eq!(parse_hex_input("red"), None);
    assert_eq!(parse_hex_input(""), None);
    assert_eq!(parse_hex_input("#12345"), None);
}

#[test]
fn the_file_name_is_a_slug_of_the_theme_name() {
    assert_eq!(file_name("Parla Light (custom)"), "parla-light-custom.json");
    assert_eq!(file_name("  Ünïcode  Theme!! "), "n-code-theme.json");
    assert_eq!(file_name("???"), "theme.json");
}

#[gpui::test]
fn contrast_is_base_pass_or_fail(cx: &mut TestAppContext) {
    let theme = parla_light(cx);
    let mut draft = ThemeDraft::new((*theme).clone(), "X".into());
    let sidebar = GROUPS.iter().find(|g| g.id == "sidebar").unwrap();
    let base = sidebar
        .tokens
        .iter()
        .find(|t| t.key == "parla.sidebar_background")
        .unwrap();
    let text = sidebar
        .tokens
        .iter()
        .find(|t| t.key == "parla.sidebar_text")
        .unwrap();
    assert_eq!(draft.contrast(sidebar, base), Contrast::Base);
    assert!(matches!(draft.contrast(sidebar, text), Contrast::Pass(r) if r >= 4.5));
    // Text the colour of its ground fails at 1:1.
    let bg = draft.value("parla.sidebar_background");
    draft.set("parla.sidebar_text", bg);
    assert!(matches!(draft.contrast(sidebar, text), Contrast::Fail(r) if r < 1.01));
}

#[gpui::test]
fn the_json_is_complete_and_marks_changed_lines(cx: &mut TestAppContext) {
    let theme = parla_light(cx);
    let mut draft = ThemeDraft::new((*theme).clone(), "Mine".into());
    draft.set("parla.info", red());
    let lines = draft.json_lines();
    let changed: Vec<&str> = lines
        .iter()
        .filter(|(_, c)| *c)
        .map(|(l, _)| l.trim())
        .collect();
    // `info` is both a status key and a chat token: only the edited one is marked.
    assert_eq!(changed, ["\"info\": \"#ff0000\","]);
    let dir = tempfile::tempdir().unwrap();
    let path = draft.save(&dir.path().join("themes")).unwrap();
    assert_eq!(path.file_name().unwrap(), "mine.json");
    let registry = ThemeRegistry::default();
    assert!(themes::load_user_themes(&registry, &dir.path().join("themes")).is_empty());
    let saved = registry.get("Mine").unwrap();
    assert_eq!(themes::parla_tokens(&saved).info, red());
    assert_eq!(saved.colors(), theme.colors());
}

// The page.

fn setup(cx: &mut TestAppContext) -> (tempfile::TempDir, ConfigPaths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    let p = paths.clone();
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::init(
            cx,
            &[components::catalog(), parla::catalog()],
            LocalePref::Code("en".parse().unwrap()),
        );
        cx.set_global(SettingsStore::load(p));
        parla::settings_window::install_host(cx);
    });
    (dir, paths)
}

fn click(vcx: &mut VisualTestContext, id: &'static str) {
    let b = vcx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"));
    vcx.simulate_click(b.center(), Modifiers::none());
    vcx.run_until_parked();
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, cx| {
        window.refresh();
        let _ = cx;
    });
    vcx.run_until_parked();
}

#[gpui::test]
fn edit_reset_and_save_a_theme(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let path = paths.settings.clone();
    let (view, vcx) = cx.add_window_view(move |_, _| {
        parla::settings_window::view_on(path, "1.2.3".into(), Page::Appearance)
    });
    vcx.run_until_parked();
    let vcx: &mut VisualTestContext = vcx;
    click(vcx, "settings-theme-edit");
    assert!(view.read_with(vcx, |v: &SettingsView, _| v.theme_editor_open()));
    assert!(vcx.debug_bounds("theme-editor-back").is_some());
    assert!(vcx.debug_bounds("theme-editor-unsaved").is_none());
    // The Sidebar group, then a new hex in its Text field.
    click(vcx, "theme-editor-group-sidebar");
    view.update_in(vcx, |v, _, cx| {
        v.set_theme_editor_hex("parla.sidebar_text", "#ff0000", cx)
    });
    draw(vcx);
    assert!(vcx.debug_bounds("theme-editor-unsaved").is_some());
    let meta = view.read_with(vcx, |v: &SettingsView, cx| v.theme_editor_meta(cx));
    assert!(meta.contains("1 token changed"), "{meta}");
    // An invalid hex shows the error state and is not applied.
    view.update_in(vcx, |v, _, cx| {
        v.set_theme_editor_hex("parla.sidebar_active", "#zz", cx)
    });
    draw(vcx);
    assert!(vcx.debug_bounds("theme-editor-hex-invalid").is_some());
    let meta = view.read_with(vcx, |v: &SettingsView, cx| v.theme_editor_meta(cx));
    assert!(meta.contains("1 token changed"), "{meta}");
    // Reset drops the edits.
    click(vcx, "theme-editor-reset");
    assert!(vcx.debug_bounds("theme-editor-unsaved").is_none());
    assert!(vcx.debug_bounds("theme-editor-hex-invalid").is_none());
    // Edit again and save: the file parses back with the edit and the theme
    // becomes the light one.
    view.update_in(vcx, |v, _, cx| {
        v.set_theme_editor_hex("parla.sidebar_text", "#ff0000", cx)
    });
    draw(vcx);
    click(vcx, "theme-editor-save");
    let file = paths.themes_dir.join("parla-light-custom.json");
    assert!(file.exists(), "{file:?} is written");
    let registry = ThemeRegistry::default();
    assert!(themes::load_user_themes(&registry, &paths.themes_dir).is_empty());
    let saved = registry.get("Parla Light (custom)").unwrap();
    assert_eq!(themes::parla_tokens(&saved).sidebar_text, red());
    let stored = SettingsStore::load(paths.clone()).current().clone();
    assert_eq!(stored.theme.light, "Parla Light (custom)");
    assert!(vcx.debug_bounds("theme-editor-unsaved").is_none());
    // The JSON tab shows the file in place of the preview.
    assert!(vcx.debug_bounds("theme-editor-preview").is_some());
    click(vcx, "theme-editor-tab-json");
    assert!(vcx.debug_bounds("theme-editor-json").is_some());
    assert!(vcx.debug_bounds("theme-editor-preview").is_none());
    // Back returns to Appearance.
    click(vcx, "theme-editor-back");
    assert!(!view.read_with(vcx, |v: &SettingsView, _| v.theme_editor_open()));
    assert!(vcx.debug_bounds("settings-theme-edit").is_some());
}

#[test]
fn the_editor_lists_the_state_colours() {
    let listed: Vec<&str> = GROUPS
        .iter()
        .flat_map(|g| g.tokens.iter().map(|t| t.key))
        .collect();
    for key in [
        "selection_background",
        "scrollbar_thumb",
        "scrollbar_thumb_hover",
        "scrollbar_track",
        "danger_hover",
        "danger_soft_hover",
        "success_hover",
        "link_hover",
        "call_ring_inner",
        "call_ring_outer",
        "on_accent_divider",
        "titlebar_control_background",
        "call_mark_background",
        "clip_thumb_glow",
        "marker",
    ] {
        assert!(listed.contains(&format!("parla.{key}").as_str()), "{key}");
    }
}
