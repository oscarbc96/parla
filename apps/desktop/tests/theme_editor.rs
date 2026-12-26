//! The Settings window's theme editor: the draft model (groups, edits, hex
//! input, contrast, the file it writes) and the page (edit, Reset, Save).

use std::sync::Arc;

use gpui::{Modifiers, TestAppContext, VisualTestContext};
use i18n::LocalePref;
use parla::settings_window::theme_editor::{
    Contrast, GROUPS, ThemeDraft, file_name, parse_hex_input,
};
use parla::settings_window::{Page, SettingsView};
use settings::{AccentPreset, ConfigPaths, SettingsStore};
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

// Saving: an unset state colour keeps following its base colour.

/// Saves `draft` and reads the file back, as the app does on reload.
fn reload(draft: &ThemeDraft) -> Arc<Theme> {
    let dir = tempfile::tempdir().unwrap();
    draft.save(dir.path()).unwrap();
    let registry = ThemeRegistry::default();
    assert!(themes::load_user_themes(&registry, dir.path()).is_empty());
    registry.get(draft.name()).unwrap()
}

#[track_caller]
fn same(got: gpui::Hsla, want: gpui::Hsla) {
    assert_eq!(themes::to_hex(got), themes::to_hex(want));
}

fn colour(hex: &str) -> gpui::Hsla {
    themes::parse_color(hex).unwrap()
}

#[gpui::test]
fn saved_unset_state_colours_follow_an_edited_base_colour(cx: &mut TestAppContext) {
    let theme = parla_light(cx);
    let mut draft = ThemeDraft::new((*theme).clone(), "Mine".into());
    let (error, success) = (colour("#7b1fa2"), colour("#00695c"));
    let (accent, active) = (colour("#ad1457"), colour("#1565c0"));
    draft.set("error", error);
    draft.set("success", success);
    draft.set("text.accent", accent);
    draft.set("parla.presence_active", active);
    let saved = reload(&draft);
    let k = themes::parla_tokens(&saved);
    same(k.danger_hover, error.opacity(0.9));
    same(k.danger_soft_hover, error.opacity(0.24));
    same(k.success_hover, success.opacity(0.9));
    same(k.selection_background, accent.opacity(0.3));
    same(k.link_hover, accent.opacity(0.9));
    same(k.clip_thumb_glow, accent.opacity(0.4));
    same(k.call_ring_inner, active.opacity(0.55));
    same(k.call_ring_outer, active.opacity(0.22));
    same(k.call_mark_background, active.opacity(0.16));
    assert_eq!(k.custom_success_hover(), None);
    assert_eq!(k.custom_danger_hover(), None);
}

#[gpui::test]
fn an_accent_preset_on_a_saved_theme_moves_the_unset_state_colours(cx: &mut TestAppContext) {
    let theme = parla_light(cx);
    let draft = ThemeDraft::new((*theme).clone(), "Mine".into());
    let amber = reload(&draft).with_accent(AccentPreset::Amber);
    let accent = amber.colors().text_accent;
    let k = themes::parla_tokens(&amber);
    same(k.selection_background, accent.opacity(0.3));
    same(k.link_hover, accent.opacity(0.9));
    same(k.clip_thumb_glow, accent.opacity(0.4));
}

#[gpui::test]
fn a_state_colour_the_user_edited_stays(cx: &mut TestAppContext) {
    let theme = parla_light(cx);
    let mut draft = ThemeDraft::new((*theme).clone(), "Mine".into());
    let chosen = colour("#00695c");
    draft.set("parla.link_hover", chosen);
    let saved = reload(&draft);
    // Edit the base colour of the saved file, save again, then apply a preset.
    draft.rebase((*saved).clone());
    draft.set("text.accent", colour("#ad1457"));
    let saved = reload(&draft);
    same(themes::parla_tokens(&saved).link_hover, chosen);
    let amber = saved.with_accent(AccentPreset::Amber);
    same(themes::parla_tokens(&amber).link_hover, chosen);
}

/// The selection and the hover colours have alpha: their ratio is that of the
/// colour as drawn, over the app background.
#[gpui::test]
fn no_built_in_theme_fails_on_a_translucent_state_colour(cx: &mut TestAppContext) {
    parla_light(cx);
    let mut failed = Vec::new();
    for name in [
        themes::DEFAULT_LIGHT,
        themes::DEFAULT_DARK,
        themes::HIGH_CONTRAST_LIGHT,
        themes::HIGH_CONTRAST_DARK,
    ] {
        let theme = cx.update(|cx| ThemeRegistry::global(cx).get(name).unwrap());
        let draft = ThemeDraft::new((*theme).clone(), "X".into());
        for group in &GROUPS {
            for token in group.tokens {
                if ![
                    "parla.selection_background",
                    "parla.success_hover",
                    "parla.danger_hover",
                    "parla.link_hover",
                ]
                .contains(&token.key)
                {
                    continue;
                }
                let pill = draft.contrast(group, token);
                if !matches!(pill, Contrast::Pass(_)) {
                    failed.push((name, token.key, pill));
                }
            }
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}

/// A translucent `text` is composited over the selection before the ratio.
#[gpui::test]
fn selection_contrast_composites_translucent_text(cx: &mut TestAppContext) {
    let theme = parla_light(cx);
    let mut draft = ThemeDraft::new((*theme).clone(), "X".into());
    let text = draft.value("text").opacity(0.6);
    draft.set("text", text);
    let (group, token) = GROUPS
        .iter()
        .flat_map(|g| g.tokens.iter().map(move |t| (g, t)))
        .find(|(_, t)| t.key == "parla.selection_background")
        .unwrap();
    let selection = themes::over(
        draft.value("parla.selection_background"),
        draft.value("background"),
    );
    let drawn = themes::contrast(selection, themes::over(draft.value("text"), selection));
    assert_eq!(draft.contrast(group, token), Contrast::Fail(drawn));
}

/// An unset state colour shows what saving would give, and typing the colour
/// shown before an edit keeps it.
#[gpui::test]
fn unset_state_colours_follow_the_draft(cx: &mut TestAppContext) {
    let theme = parla_light(cx);
    let mut draft = ThemeDraft::new((*theme).clone(), "Mine".into());
    let old = draft.value("parla.danger_hover");
    let error = colour("#7b1fa2");
    draft.set("error", error);
    same(draft.value("parla.danger_hover"), error.opacity(0.9));
    assert_eq!(draft.changed_count(), 1);
    draft.set("parla.danger_hover", old);
    same(draft.value("parla.danger_hover"), old);
    same(themes::parla_tokens(&reload(&draft)).danger_hover, old);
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

#[gpui::test]
fn editing_a_base_colour_updates_the_fields_that_follow_it(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let path = paths.settings.clone();
    let (view, vcx) = cx.add_window_view(move |_, _| {
        parla::settings_window::view_on(path, "1.2.3".into(), Page::Appearance)
    });
    vcx.run_until_parked();
    let vcx: &mut VisualTestContext = vcx;
    click(vcx, "settings-theme-edit");
    click(vcx, "theme-editor-group-status");
    draw(vcx);
    view.update_in(vcx, |v, _, cx| {
        v.set_theme_editor_hex("error", "#7b1fa2", cx)
    });
    draw(vcx);
    let text = view.read_with(vcx, |v: &SettingsView, cx| {
        v.theme_editor_hex_text("parla.danger_hover", cx)
    });
    let want = themes::to_hex(colour("#7b1fa2").opacity(0.9)).to_uppercase();
    assert_eq!(text, Some(want));
    // Refreshing the other fields edits nothing.
    let meta = view.read_with(vcx, |v: &SettingsView, cx| v.theme_editor_meta(cx));
    assert!(meta.contains("1 token changed"), "{meta}");
}
