use std::collections::HashMap;

use parla_ffi::ParlaCore;

fn core() -> (tempfile::TempDir, std::sync::Arc<ParlaCore>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let core = ParlaCore::new(dir.path().display().to_string()).expect("open core");
    (dir, core)
}

fn text(core: &ParlaCore, id: &str) -> String {
    core.localize(id.into(), HashMap::new())
}

#[test]
fn english_is_the_default() {
    let (_dir, core) = core();
    assert_eq!(
        text(&core, "mobile-welcome-title"),
        "Your team chat, light on your phone."
    );
}

#[test]
fn spanish_and_catalan_follow_set_locale() {
    let (_dir, core) = core();
    core.set_locale("es".into());
    let es = text(&core, "onboarding-get-started");
    core.set_locale("ca".into());
    let ca = text(&core, "onboarding-get-started");
    core.set_locale("en".into());
    let en = text(&core, "onboarding-get-started");
    assert_eq!(en, "Get started");
    assert_ne!(es, en);
    assert_ne!(ca, en);
    assert_ne!(es, ca);
}

#[test]
fn a_region_tag_negotiates_to_its_language() {
    let (_dir, core) = core();
    core.set_locale("es-ES".into());
    let es = text(&core, "onboarding-get-started");
    core.set_locale("es".into());
    assert_eq!(es, text(&core, "onboarding-get-started"));
    assert_ne!(es, "Get started");
}

#[test]
fn an_unsupported_or_malformed_locale_falls_back_to_english() {
    let (_dir, core) = core();
    core.set_locale("xx".into());
    assert_eq!(text(&core, "onboarding-get-started"), "Get started");
    core.set_locale("not a locale!".into());
    assert_eq!(text(&core, "onboarding-get-started"), "Get started");
}

#[test]
fn a_missing_id_comes_back_as_the_id() {
    let (_dir, core) = core();
    assert_eq!(text(&core, "mobile-no-such-id"), "mobile-no-such-id");
}

#[test]
fn arguments_are_substituted() {
    let (_dir, core) = core();
    let args = HashMap::from([("provider".to_string(), "Acme Chat".to_string())]);
    assert_eq!(
        core.localize("onboarding-continue".into(), args.clone()),
        "Continue with Acme Chat"
    );
    core.set_locale("es".into());
    let es = core.localize("onboarding-continue".into(), args);
    assert!(es.contains("Acme Chat"), "{es}");
    assert!(!es.contains("{"), "{es}");
}

#[test]
fn shared_ids_come_from_the_core_catalog_and_phone_ids_from_the_mobile_one() {
    let (_dir, core) = core();
    assert_eq!(
        text(&core, "onboarding-provider-title"),
        "Choose where you chat"
    );
    assert_eq!(
        text(&core, "mobile-welcome-battery-title"),
        "Light on battery"
    );
}

#[test]
fn a_mobile_id_never_repeats_a_shared_one() {
    let mobile = include_str!("../i18n/en.ftl");
    let core = include_str!("../../../core/i18n/i18n/en.ftl");
    let ids = |s: &str| {
        s.lines()
            .filter_map(|l| {
                l.split_once(" = ")
                    .map(|(id, v)| (id.to_string(), v.to_string()))
            })
            .collect::<Vec<_>>()
    };
    let shared = ids(core);
    for (id, value) in ids(mobile) {
        assert!(
            !shared.iter().any(|(_, v)| *v == value),
            "{id} repeats a shared string"
        );
    }
}

#[test]
fn a_numeric_argument_selects_the_plural_form() {
    let (_dir, core) = core();
    let ago = |count: &str| {
        core.localize(
            "time-minutes-ago".into(),
            HashMap::from([("count".to_string(), count.to_string())]),
        )
    };
    assert_eq!(ago("1"), "1 minute ago");
    assert_eq!(ago("5"), "5 minutes ago");
}

#[test]
fn the_sign_in_again_action_follows_the_language() {
    let (_dir, core) = core();
    assert_eq!(text(&core, "mobile-session-sign-in-again"), "Sign in again");
    core.set_locale("es".into());
    assert_eq!(
        text(&core, "mobile-session-sign-in-again"),
        "Iniciar sesión de nuevo"
    );
    core.set_locale("ca".into());
    assert_eq!(
        text(&core, "mobile-session-sign-in-again"),
        "Torna a iniciar sessió"
    );
}

#[test]
fn the_row_a11y_phrases_are_the_cores_not_the_apps() {
    let (_dir, core) = core();
    for id in [
        "mobile-sidebar-unread",
        "mobile-sidebar-mentions",
        "mobile-sidebar-muted",
        "mobile-sidebar-presence-active",
        "mobile-sidebar-presence-away",
        "mobile-sidebar-live-call",
        "mobile-sidebar-external",
        "mobile-sidebar-selected",
    ] {
        assert_eq!(text(&core, id), id, "{id} is gone from the app catalog");
    }
}
