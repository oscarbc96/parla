//! With `theme.mode` System, the theme follows the OS appearance while Parla
//! runs (macOS switching to dark at sunset), not only at launch.

use gpui::{TestAppContext, WindowAppearance};
use settings::ConfigPaths;
use themes::ActiveTheme as _;

fn init(cx: &mut TestAppContext, settings: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("settings.json"), settings).unwrap();
    cx.update(|cx| parla::init_without_watcher(cx, ConfigPaths::at(dir.path())));
    dir
}

#[gpui::test]
fn system_mode_follows_an_os_appearance_change_live(cx: &mut TestAppContext) {
    let _dir = init(cx, "{}");
    cx.update(|cx| {
        assert_eq!(cx.theme().name.as_ref(), themes::DEFAULT_LIGHT);
        parla::system_appearance_changed(cx, WindowAppearance::Dark);
        assert_eq!(cx.theme().name.as_ref(), themes::DEFAULT_DARK);
        parla::system_appearance_changed(cx, WindowAppearance::VibrantLight);
        assert_eq!(cx.theme().name.as_ref(), themes::DEFAULT_LIGHT);
    });
}

/// A later re-apply (a settings or theme file change) keeps the appearance
/// the OS last reported.
#[gpui::test]
fn a_reload_keeps_the_last_os_appearance(cx: &mut TestAppContext) {
    let dir = init(cx, "{}");
    cx.update(|cx| parla::system_appearance_changed(cx, WindowAppearance::Dark));
    std::fs::write(
        dir.path().join("settings.json"),
        r#"{ "accent_preset": "ember" }"#,
    )
    .unwrap();
    cx.update(|cx| {
        parla::handle_change(cx, settings::ChangedFile::Settings);
        assert_eq!(cx.theme().appearance, themes::Appearance::Dark);
    });
}

/// A fixed mode ignores the OS, and going back to System picks up what the
/// OS reported meanwhile.
#[gpui::test]
fn a_fixed_mode_ignores_the_os_until_system_is_chosen(cx: &mut TestAppContext) {
    let dir = init(cx, r#"{ "theme": { "mode": "light" } }"#);
    cx.update(|cx| {
        parla::system_appearance_changed(cx, WindowAppearance::Dark);
        assert_eq!(cx.theme().name.as_ref(), themes::DEFAULT_LIGHT);
    });
    std::fs::write(dir.path().join("settings.json"), "{}").unwrap();
    cx.update(|cx| {
        parla::handle_change(cx, settings::ChangedFile::Settings);
        assert_eq!(cx.theme().name.as_ref(), themes::DEFAULT_DARK);
    });
}
