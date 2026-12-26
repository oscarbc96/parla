//! What the loader of the next visit reads: the active theme's background,
//! text and accent, kept whenever the theme changes.

use std::rc::Rc;

use gpui::TestAppContext;
use parla_web::dom::{MemoryStorage, SettingsStorage};
use parla_web::settings_state::SettingsState;
use settings::ThemeMode;
use themes::ActiveTheme as _;

fn stored(storage: &MemoryStorage) -> serde_json::Value {
    serde_json::from_str(&storage.loader().expect("loader colours")).unwrap()
}

fn hex(colour: gpui::Hsla) -> String {
    let c = themes::color::hsla_to_rgba(colour);
    let byte = |v: f32| (v * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b))
}

fn active(cx: &gpui::App) -> serde_json::Value {
    let colors = cx.theme().colors();
    serde_json::json!({
        "background": hex(colors.background),
        "text": hex(colors.text_muted),
        "accent": hex(colors.element_background),
    })
}

#[gpui::test]
fn the_active_theme_is_kept_for_the_loader(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    let seam: Rc<dyn SettingsStorage> = storage.clone();
    cx.update(|cx| SettingsState::start(cx, seam, &[parla_web::catalog()], None));
    cx.update(|cx| assert_eq!(stored(&storage), active(cx)));
    let first = stored(&storage);

    for mode in [ThemeMode::Dark, ThemeMode::Light] {
        cx.update(|cx| SettingsState::update(cx, |s| s.theme.mode = mode));
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(stored(&storage), active(cx)));
    }
    cx.update(|cx| SettingsState::update(cx, |s| s.theme.mode = ThemeMode::Dark));
    cx.run_until_parked();
    assert_ne!(stored(&storage), first, "a theme change is kept");
}

/// The built-in themes' own loader colours (`docs/design/tokens.css`), so the
/// second visit looks exactly like the first.
#[gpui::test]
fn the_built_in_themes_keep_the_built_in_loader(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    let seam: Rc<dyn SettingsStorage> = storage.clone();
    cx.update(|cx| SettingsState::start(cx, seam, &[parla_web::catalog()], None));
    for (mode, background, text, accent) in [
        (ThemeMode::Light, "#f8f7f5", "#5a5650", "#211e4c"),
        (ThemeMode::Dark, "#121215", "#b4b4c2", "#fe6129"),
    ] {
        cx.update(|cx| SettingsState::update(cx, |s| s.theme.mode = mode));
        cx.run_until_parked();
        assert_eq!(
            stored(&storage),
            serde_json::json!({ "background": background, "text": text, "accent": accent }),
        );
    }
}
