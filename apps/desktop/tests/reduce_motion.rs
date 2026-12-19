//! The `reduce_motion` setting (system, on, off) sets both the media motion
//! mode (GIFs) and GPUI's reduce-motion flag (animated emoji), at launch and
//! on every settings reload.

use components::Motion;
use gpui::TestAppContext;
use settings::{ChangedFile, ConfigPaths};

fn init(cx: &mut TestAppContext, settings: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("settings.json"), settings).unwrap();
    cx.update(|cx| parla::init_without_watcher(cx, ConfigPaths::at(dir.path())));
    dir
}

fn state(cx: &mut TestAppContext) -> (Motion, bool) {
    cx.update(|cx| (*cx.global::<Motion>(), cx.reduce_motion()))
}

#[gpui::test]
fn on_freezes_motion_and_gpui_at_launch(cx: &mut TestAppContext) {
    let _dir = init(cx, r#"{ "reduce_motion": "on" }"#);
    assert_eq!(state(cx), (Motion::Frozen, true));
}

#[gpui::test]
fn off_keeps_motion_live_whatever_the_os_says(cx: &mut TestAppContext) {
    let _dir = init(cx, r#"{ "reduce_motion": "off" }"#);
    assert_eq!(state(cx), (Motion::Live, false));
}

#[gpui::test]
fn a_reload_applies_the_new_value(cx: &mut TestAppContext) {
    let dir = init(cx, r#"{ "reduce_motion": "off" }"#);
    assert_eq!(state(cx), (Motion::Live, false));
    std::fs::write(
        dir.path().join("settings.json"),
        r#"{ "reduce_motion": "on" }"#,
    )
    .unwrap();
    cx.update(|cx| parla::handle_change(cx, ChangedFile::Settings));
    assert_eq!(state(cx), (Motion::Frozen, true));
    std::fs::write(
        dir.path().join("settings.json"),
        r#"{ "reduce_motion": "off" }"#,
    )
    .unwrap();
    cx.update(|cx| parla::handle_change(cx, ChangedFile::Settings));
    assert_eq!(state(cx), (Motion::Live, false));
}

#[gpui::test]
fn a_motion_a_harness_installed_wins(cx: &mut TestAppContext) {
    cx.update(|cx| components::set_motion(cx, Motion::Frozen));
    let _dir = init(cx, r#"{ "reduce_motion": "off" }"#);
    assert_eq!(cx.update(|cx| *cx.global::<Motion>()), Motion::Frozen);
}

#[gpui::test]
fn a_harness_live_motion_survives_a_reload_to_on(cx: &mut TestAppContext) {
    cx.update(|cx| components::set_motion(cx, Motion::Live));
    let dir = init(cx, "{}");
    std::fs::write(
        dir.path().join("settings.json"),
        r#"{ "reduce_motion": "on" }"#,
    )
    .unwrap();
    cx.update(|cx| parla::handle_change(cx, ChangedFile::Settings));
    assert_eq!(state(cx), (Motion::Live, false));
}

#[test]
fn gtk_animations_parse() {
    use parla::platform::gtk_animations_setting as get;
    assert_eq!(get(""), None);
    assert_eq!(get("[Settings]\ngtk-theme-name=Adwaita\n"), None);
    assert_eq!(
        get("[Settings]\ngtk-enable-animations=false\n"),
        Some(false)
    );
    assert_eq!(get("[Settings]\ngtk-enable-animations = 0\n"), Some(false));
    assert_eq!(get("[Settings]\ngtk-enable-animations=true\n"), Some(true));
    assert_eq!(
        get("[Other]\ngtk-enable-animations=false\n[Settings]\n"),
        None
    );
}

#[test]
fn linux_prefers_the_portal_then_gtk4_then_gtk3() {
    use parla::platform::linux_reduces_motion as reduces;
    let off = "[Settings]\ngtk-enable-animations=false\n";
    let on = "[Settings]\ngtk-enable-animations=true\n";
    assert!(!reduces(None, None, None), "nothing says: animations on");
    assert!(reduces(Some(false), Some(on), Some(on)), "the portal wins");
    assert!(!reduces(Some(true), Some(off), Some(off)));
    assert!(reduces(None, Some(off), Some(on)), "gtk 4 beats gtk 3");
    assert!(!reduces(None, Some(on), Some(off)));
    assert!(
        reduces(None, Some("[Settings]\n"), Some(off)),
        "gtk 3 is the last word"
    );
}
