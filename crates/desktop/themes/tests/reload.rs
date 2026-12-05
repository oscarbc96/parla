//! Reloading the user themes forgets removed files and restores shadowed built-ins.

use gpui::TestAppContext;
use settings::Settings;
use themes::{ThemeKind, ThemeRegistry, init, load_user_themes};

const SAMPLE: &str = include_str!("fixtures/zed-format-sample.json");

fn setup(cx: &mut TestAppContext) -> std::sync::Arc<ThemeRegistry> {
    cx.update(|cx| {
        init(cx, &Settings::default());
        ThemeRegistry::global(cx)
    })
}

#[gpui::test]
fn removed_user_theme_is_forgotten(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("one.json");
    std::fs::write(&file, SAMPLE).unwrap();
    assert!(load_user_themes(&registry, dir.path()).is_empty());
    assert!(registry.get("Sample Dark").is_ok());
    std::fs::remove_file(&file).unwrap();
    assert!(load_user_themes(&registry, dir.path()).is_empty());
    assert!(registry.get("Sample Dark").is_err());
    assert!(registry.get("Sample Light").is_err());
    assert!(registry.get("Parla Dark").is_ok());
}

#[gpui::test]
fn removed_override_restores_the_builtin(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("override.json");
    std::fs::write(&file, SAMPLE.replace("Sample Dark", "Parla Dark")).unwrap();
    assert!(load_user_themes(&registry, dir.path()).is_empty());
    assert_eq!(registry.get("Parla Dark").unwrap().kind(), ThemeKind::User);
    std::fs::remove_file(&file).unwrap();
    assert!(load_user_themes(&registry, dir.path()).is_empty());
    assert_eq!(registry.get("Parla Dark").unwrap().kind(), ThemeKind::Brand);
}

/// A file saved half-written (bad JSON) keeps its themes' last good copy.
#[gpui::test]
fn a_bad_file_keeps_its_last_good_themes(cx: &mut TestAppContext) {
    let registry = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("one.json");
    std::fs::write(&file, SAMPLE).unwrap();
    assert!(load_user_themes(&registry, dir.path()).is_empty());
    std::fs::write(&file, "{ \"name\": ").unwrap();
    assert_eq!(load_user_themes(&registry, dir.path()).len(), 1);
    assert!(registry.get("Sample Dark").is_ok());
}
