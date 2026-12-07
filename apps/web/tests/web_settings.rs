//! The browser's settings: one versioned JSON value that reads back what was
//! written and shrugs off anything else.

use parla_web::dom::{MemoryStorage, SettingsStorage};
use parla_web::web_settings::{Loaded, STORAGE_KEY, VERSION, WebSettings, settings_changed};
use settings::{DesktopNotifications, LocaleSetting, ThemeMode};

fn changed() -> WebSettings {
    let mut s = WebSettings {
        locale: LocaleSetting::Code("ca".into()),
        ..WebSettings::default()
    };
    s.theme.mode = ThemeMode::Dark;
    s.theme.dark = "Parla High Contrast Dark".into();
    s.notifications.desktop = DesktopNotifications::None;
    s.notifications.show_preview = false;
    s
}

#[test]
fn what_is_written_reads_back() {
    let (read, how) = WebSettings::decode(Some(&changed().encode()));
    assert_eq!(how, Loaded::Stored);
    assert_eq!(read, changed());
}

#[test]
fn the_value_is_versioned_and_holds_no_secrets() {
    let v: serde_json::Value = serde_json::from_str(&changed().encode()).unwrap();
    assert_eq!(v["version"], VERSION);
    let keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["locale", "notifications", "theme", "version"]);
}

#[test]
fn nothing_stored_is_the_defaults() {
    let (read, how) = WebSettings::decode(None);
    assert_eq!(how, Loaded::Missing);
    assert_eq!(read, WebSettings::default());
}

#[test]
fn text_that_is_not_json_is_the_defaults() {
    for raw in ["", "{", "not json", "[1,2]", "null", "42"] {
        let (read, how) = WebSettings::decode(Some(raw));
        assert_eq!(how, Loaded::Corrupt, "{raw:?}");
        assert_eq!(read, WebSettings::default(), "{raw:?}");
    }
}

#[test]
fn another_version_is_the_defaults() {
    let mut v: serde_json::Value = serde_json::from_str(&changed().encode()).unwrap();
    v["version"] = serde_json::json!(VERSION + 1);
    let (read, how) = WebSettings::decode(Some(&v.to_string()));
    assert_eq!(how, Loaded::Version(VERSION + 1));
    assert_eq!(read, WebSettings::default());
    let (_, how) = WebSettings::decode(Some(r#"{"locale":"es"}"#));
    assert_eq!(how, Loaded::Corrupt, "no version at all");
}

#[test]
fn a_bad_field_loses_only_itself() {
    let raw = serde_json::json!({
        "version": VERSION,
        "locale": "klingon",
        "theme": {"mode": "dark", "dark": 7, "light": "Parla Light"},
        "notifications": {"desktop": "all", "show_preview": "yes"},
    });
    let (read, how) = WebSettings::decode(Some(&raw.to_string()));
    assert_eq!(how, Loaded::Stored);
    let d = WebSettings::default();
    assert_eq!(read.locale, d.locale);
    assert_eq!(read.theme.mode, ThemeMode::Dark);
    assert_eq!(read.theme.dark, d.theme.dark);
    assert_eq!(read.notifications.desktop, DesktopNotifications::All);
    assert_eq!(
        read.notifications.show_preview,
        d.notifications.show_preview
    );
}

#[test]
fn unknown_keys_are_ignored() {
    let raw = serde_json::json!({"version": VERSION, "locale": "es", "extra": {"a": 1}});
    let (read, how) = WebSettings::decode(Some(&raw.to_string()));
    assert_eq!(how, Loaded::Stored);
    assert_eq!(read.locale, LocaleSetting::Code("es".into()));
}

#[test]
fn it_merges_onto_the_app_settings() {
    let s = changed().to_settings();
    assert_eq!(s.locale, LocaleSetting::Code("ca".into()));
    assert_eq!(s.theme.mode, ThemeMode::Dark);
    assert_eq!(s.notifications.desktop, DesktopNotifications::None);
    // What the browser does not keep stays at the default.
    assert_eq!(s.ui_font_size, settings::Settings::default().ui_font_size);
}

#[test]
fn memory_storage_keeps_the_value_under_one_key() {
    let m = MemoryStorage::default();
    assert_eq!(m.read(), None);
    assert!(m.write("x"));
    assert_eq!(m.read().as_deref(), Some("x"));
    assert_eq!(m.key(), STORAGE_KEY);
}

#[test]
fn a_storage_that_throws_reads_nothing_and_refuses_writes() {
    let m = MemoryStorage::unavailable();
    assert!(!m.write("x"));
    assert_eq!(m.read(), None);
}

#[test]
fn only_this_browsers_settings_key_counts_as_a_change() {
    // The page's own local storage, our key or a clear.
    assert!(settings_changed(true, Some(STORAGE_KEY)));
    assert!(settings_changed(true, None), "cleared");
    // Another key, or session storage: not ours.
    assert!(!settings_changed(true, Some("other")));
    assert!(!settings_changed(false, Some(STORAGE_KEY)));
    assert!(!settings_changed(false, None));
}
