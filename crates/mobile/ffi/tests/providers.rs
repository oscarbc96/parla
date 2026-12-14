use std::collections::HashSet;

use parla_ffi::{ParlaCore, SignInOption, sign_in_selection};

fn core() -> (tempfile::TempDir, std::sync::Arc<ParlaCore>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let core = ParlaCore::new(dir.path().display().to_string()).expect("open core");
    (dir, core)
}

/// Available then planned, the order the screen shows them.
fn all(core: &ParlaCore) -> Vec<SignInOption> {
    let sections = core.sign_in_sections();
    sections
        .available
        .into_iter()
        .chain(sections.planned)
        .collect()
}

#[test]
fn sections_split_available_from_planned_in_order() {
    let (_dir, core) = core();
    let sections = core.sign_in_sections();
    assert!(!sections.available.is_empty());
    assert!(sections.available.iter().all(|o| o.available));
    assert!(!sections.planned.is_empty());
    assert!(sections.planned.iter().all(|o| !o.available));
}

#[test]
fn the_default_is_the_first_available_service() {
    let (_dir, core) = core();
    let sections = core.sign_in_sections();
    assert_eq!(
        sections.default_id.as_deref(),
        Some(sections.available[0].id.as_str())
    );
    assert!(
        !sections
            .planned
            .iter()
            .any(|o| Some(&o.id) == sections.default_id.as_ref())
    );
}

#[test]
fn offers_at_least_one_available_service() {
    let (_dir, core) = core();
    let options = all(&core);
    assert!(options.iter().any(|o| o.available), "{options:?}");
}

#[test]
fn ids_are_unique_and_names_are_not_empty() {
    let (_dir, core) = core();
    let options = all(&core);
    let ids: HashSet<_> = options.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(ids.len(), options.len(), "{options:?}");
    assert!(
        options
            .iter()
            .all(|o| !o.id.is_empty() && !o.name.is_empty())
    );
}

#[test]
fn available_services_come_first_and_only_they_have_capabilities() {
    let (_dir, core) = core();
    let options = all(&core);
    let first_planned = options.iter().position(|o| !o.available).expect("planned");
    assert!(options[first_planned..].iter().all(|o| !o.available));
    for option in &options {
        assert_eq!(
            option.available,
            !option.capabilities.is_empty(),
            "{option:?}"
        );
    }
}

#[test]
fn capability_labels_follow_the_language() {
    let (_dir, core) = core();
    let first = |core: &ParlaCore| all(core).remove(0).capabilities[0].clone();
    assert_eq!(first(&core), "Messages");
    core.set_locale("es".into());
    assert_eq!(first(&core), "Mensajes");
}

#[test]
fn every_option_has_view_ready_text_in_every_locale() {
    let (_dir, core) = core();
    for code in ["en", "es", "ca"] {
        core.set_locale(code.into());
        for option in all(&core) {
            assert!(!option.description.is_empty(), "{code} {option:?}");
            assert!(!option.description.contains("mobile-"), "{code} {option:?}");
            assert!(!option.initials.is_empty(), "{code} {option:?}");
            for label in &option.capabilities {
                assert!(!label.contains("signin-capability"), "{code} {label}");
            }
        }
    }
}

#[test]
fn descriptions_follow_the_language_on_every_call() {
    let (_dir, core) = core();
    let description = |core: &ParlaCore| all(core).remove(0).description;
    let en = description(&core);
    core.set_locale("es".into());
    let es = description(&core);
    core.set_locale("ca".into());
    let ca = description(&core);
    assert!(!en.is_empty() && !es.is_empty() && !ca.is_empty());
    assert_ne!(en, es);
    assert_ne!(es, ca);
    core.set_locale("en".into());
    assert_eq!(description(&core), en);
}

#[test]
fn planned_descriptions_follow_the_language_too() {
    let (_dir, core) = core();
    let planned = |core: &ParlaCore| {
        all(core)
            .into_iter()
            .find(|o| !o.available)
            .expect("planned")
            .description
    };
    let en = planned(&core);
    core.set_locale("es".into());
    assert_ne!(en, planned(&core));
}

#[test]
fn only_an_available_id_is_selectable() {
    let (_dir, core) = core();
    let sections = core.sign_in_sections();
    let first = sections.available[0].id.clone();
    let planned = sections.planned[0].id.clone();
    let other = sections
        .available
        .get(1)
        .map(|o| o.id.clone())
        .unwrap_or_else(|| first.clone());
    assert_eq!(
        sign_in_selection(sections.clone(), Some(first.clone()), other.clone()),
        Some(other)
    );
    assert_eq!(
        sign_in_selection(sections.clone(), Some(first.clone()), planned.clone()),
        Some(first.clone())
    );
    assert_eq!(
        sign_in_selection(sections.clone(), Some(first.clone()), "zzz".into()),
        Some(first)
    );
    assert_eq!(sign_in_selection(sections.clone(), None, planned), None);
    assert_eq!(sign_in_selection(sections, None, "zzz".into()), None);
}
