use parla_web::a11y_pref::{ENABLED, STORAGE_KEY, remembered};

#[test]
fn only_the_enabled_value_is_remembered() {
    assert!(remembered(Some(ENABLED)));
    assert!(!remembered(None));
    assert!(!remembered(Some("")));
    assert!(!remembered(Some("off")));
    assert!(!remembered(Some("true")));
}

#[test]
fn the_key_is_not_the_settings_key() {
    assert_ne!(STORAGE_KEY, parla_web::web_settings::STORAGE_KEY);
}
