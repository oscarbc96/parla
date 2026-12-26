//! The guest page's text: catalogs in three locales, locale negotiation, placeholders and plurals.

use std::collections::BTreeSet;

use native_call_guest::strings::{LOCALES, MISSING, Strings, Text, negotiate};

fn ids(source: &str) -> BTreeSet<String> {
    source
        .lines()
        .filter(|l| !l.starts_with([' ', '#', '\t']) && l.contains(" = "))
        .map(|l| l.split(" = ").next().unwrap().trim().to_owned())
        .collect()
}

const EN: &str = include_str!("../i18n/en.ftl");
const ES: &str = include_str!("../i18n/es.ftl");
const CA: &str = include_str!("../i18n/ca.ftl");

#[test]
fn catalogs_have_the_same_keys() {
    let en = ids(EN);
    assert!(!en.is_empty());
    for (code, src) in [("es", ES), ("ca", CA)] {
        let other = ids(src);
        let missing: Vec<_> = en.difference(&other).collect();
        let extra: Vec<_> = other.difference(&en).collect();
        assert!(missing.is_empty(), "{code} lacks {missing:?}");
        assert!(extra.is_empty(), "{code} has extra {extra:?}");
    }
}

#[test]
fn every_text_has_a_key_and_every_key_a_text() {
    let en = ids(EN);
    let from_enum: BTreeSet<String> = Text::ALL.iter().map(|t| t.id().to_owned()).collect();
    assert_eq!(en, from_enum);
}

#[test]
fn every_text_renders_in_every_locale() {
    for code in LOCALES {
        let s = Strings::new(code);
        for t in Text::ALL {
            let out = match t {
                Text::Watching => s.count(*t, 3),
                Text::CantDecrypt | Text::MicMuted => s.name(*t, "Ana"),
                _ => s.get(*t),
            };
            assert!(!out.trim().is_empty(), "{code} {t:?}");
            assert!(!out.contains(MISSING), "{code} {t:?}: {out}");
            assert!(!out.contains(['{', '}']), "{code} {t:?}: {out}");
            assert!(!out.contains('\u{2068}'), "{code} {t:?}: isolation marks");
        }
    }
}

#[test]
fn locales_differ_from_english() {
    let en = Strings::new("en");
    for code in ["es", "ca"] {
        let s = Strings::new(code);
        assert_ne!(s.get(Text::Join), en.get(Text::Join));
        assert_ne!(s.get(Text::Leave), en.get(Text::Leave));
    }
    assert_eq!(en.get(Text::Join), "Join");
}

#[test]
fn placeholders_and_plurals_go_through_fluent() {
    let es = Strings::new("es");
    assert_eq!(es.count(Text::Watching, 1), "1 persona mirando");
    assert_eq!(es.count(Text::Watching, 5), "5 personas mirando");
    let ca = Strings::new("ca");
    assert_eq!(ca.count(Text::Watching, 1), "1 persona mirant");
    assert_eq!(ca.count(Text::Watching, 5), "5 persones mirant");
    assert_eq!(Strings::new("en").count(Text::Watching, 5), "5 watching");
    assert_eq!(
        Strings::new("en").name(Text::CantDecrypt, "Ana"),
        "Can't decrypt Ana's audio and video"
    );
    assert!(es.name(Text::CantDecrypt, "Ana").contains("Ana"));
}

#[test]
fn negotiation_picks_the_closest_locale() {
    assert_eq!(negotiate(&["es-MX"]), "es");
    assert_eq!(negotiate(&["ca-ES"]), "ca");
    assert_eq!(negotiate(&["fr"]), "en");
    assert_eq!(negotiate(&[]), "en");
    assert_eq!(negotiate(&["fr-FR", "ca", "es"]), "ca");
    assert_eq!(negotiate(&["de", "es-ES", "en"]), "es");
    assert_eq!(negotiate(&["en-GB"]), "en");
    assert_eq!(negotiate(&["not a tag", "es"]), "es");
}

#[test]
fn an_unknown_locale_falls_back_to_english() {
    assert_eq!(Strings::new("fr").get(Text::Join), "Join");
}
