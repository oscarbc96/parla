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

/// PAR-395: phones keep messages in `MemoryStore`, so the row must not say
/// they are saved or encrypted. Restore that claim when the persistent store
/// lands.
#[test]
fn the_encrypted_row_says_messages_are_only_in_memory() {
    let (_dir, core) = core();
    for (code, memory, claims) in [
        ("en", "in memory", ["encrypted store", "cached"]),
        ("es", "en memoria", ["cifrad", "se guardan"]),
        ("ca", "en memòria", ["xifrat", "es desen"]),
    ] {
        core.set_locale(code.into());
        for platform in [MobilePlatform::Ios, MobilePlatform::Android] {
            let row = &core.welcome_features(platform)[1];
            assert!(row.body.contains(memory), "{code} {row:?}");
            let shown = format!("{} {}", row.title, row.body).to_lowercase();
            for claim in claims {
                assert!(!shown.contains(claim), "{code} {row:?}");
            }
        }
    }
}

/// PAR-395: the iOS loading rows must not say history comes from the phone.
/// Restore the old wording when the persistent store lands.
#[test]
fn the_loading_history_caption_claims_no_history_on_the_phone() {
    let (_dir, core) = core();
    for (code, server, claim) in [
        ("en", "server", "phone"),
        ("es", "servidor", "teléfono"),
        ("ca", "servidor", "telèfon"),
    ] {
        core.set_locale(code.into());
        let text = core
            .localize("mobile-loading-history".into(), Default::default())
            .to_lowercase();
        assert!(text.contains(server), "{code} {text}");
        assert!(!text.contains(claim), "{code} {text}");
    }
}
