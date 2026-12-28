//! A font the user set in settings.json wins over the theme's; removing it from
//! the file hands it back to the theme.

use gpui::{TestAppContext, px};
use settings::ConfigPaths;

const THEME: &str = r#"{ "name": "Typo", "themes": [ { "name": "Typo", "appearance": "dark",
    "style": { "font.family.mono": "Theme Mono", "font.size.md": 16 } } ] }"#;

const CHOSEN: &str = r#"{ "theme": { "mode": "dark", "dark": "Typo" } }"#;

#[gpui::test]
fn the_users_font_wins_until_it_is_removed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    std::fs::create_dir_all(&paths.themes_dir).unwrap();
    std::fs::write(paths.themes_dir.join("typo.json"), THEME).unwrap();
    std::fs::write(
        &paths.settings,
        r#"{ "theme": { "mode": "dark", "dark": "Typo" },
             "buffer_font_family": "JetBrains Mono", "ui_font_size": 14 }"#,
    )
    .unwrap();
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths.clone());
        assert_eq!(
            components::live_settings::code_font(cx).as_ref(),
            "JetBrains Mono"
        );
        assert_eq!(themes::metrics::font_size_md(), px(14.0));
        assert_eq!(components::live_settings::ui_font(cx).1, px(14.0));
    });
    std::fs::write(&paths.settings, CHOSEN).unwrap();
    cx.update(|cx| parla::handle_change(cx, settings::ChangedFile::Settings));
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(
            components::live_settings::code_font(cx).as_ref(),
            "Theme Mono"
        );
        assert_eq!(themes::metrics::font_size_md(), px(16.0));
        assert_eq!(components::live_settings::ui_font(cx).1, px(16.0));
    });
}
