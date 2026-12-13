use std::collections::HashSet;

use parla_ffi::{MobilePlatform, ParlaCore};

fn core() -> (tempfile::TempDir, std::sync::Arc<ParlaCore>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let core = ParlaCore::new(dir.path().display().to_string()).expect("open core");
    (dir, core)
}

#[test]
fn three_rows_with_neutral_icon_ids_on_both_platforms() {
    let (_dir, core) = core();
    for platform in [MobilePlatform::Ios, MobilePlatform::Android] {
        let rows = core.welcome_features(platform);
        let icons: Vec<_> = rows.iter().map(|r| r.icon.as_str()).collect();
        assert_eq!(icons, ["battery", "encrypted", "workspaces"]);
        let ids: HashSet<_> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids.len(), 3);
    }
}

#[test]
fn the_encrypted_row_names_the_platform_keystore() {
    let (_dir, core) = core();
    let body = |p| core.welcome_features(p)[1].body.clone();
    assert!(body(MobilePlatform::Ios).contains("iOS Keychain"));
    assert!(body(MobilePlatform::Android).contains("Android Keystore"));
    assert!(!body(MobilePlatform::Ios).contains("Android"));
}

#[test]
fn titles_and_bodies_are_localised_and_resolved() {
    let (_dir, core) = core();
    for code in ["en", "es", "ca"] {
        core.set_locale(code.into());
        for platform in [MobilePlatform::Ios, MobilePlatform::Android] {
            for row in core.welcome_features(platform) {
                for text in [&row.title, &row.body] {
                    assert!(!text.is_empty(), "{code} {row:?}");
                    assert!(
                        !text.contains("onboarding-") && !text.contains("mobile-"),
                        "{code} {row:?}"
                    );
                    assert!(!text.contains('{') && !text.contains('$'), "{code} {row:?}");
                }
            }
        }
    }
    core.set_locale("en".into());
    let en = core.welcome_features(MobilePlatform::Ios)[0].title.clone();
    core.set_locale("es".into());
    assert_ne!(en, core.welcome_features(MobilePlatform::Ios)[0].title);
}

#[test]
fn the_encrypted_title_is_the_shared_desktop_wording() {
    let (_dir, core) = core();
    assert_eq!(
        core.welcome_features(MobilePlatform::Ios)[1].title,
        "Encrypted, on your device"
    );
}
