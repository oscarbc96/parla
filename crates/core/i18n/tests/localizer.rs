use i18n::{Arg, LocalePref, LocaleSet, LocalizedText, Localizer, chain};
use unic_langid::LanguageIdentifier;

i18n::namespace!("demo", folder = "tests/fixtures/demo/i18n");

mod split {
    i18n::namespace!("split", folder = "tests/fixtures/catalogs/split/i18n");

    pub fn catalog() -> &'static i18n::Catalog {
        &CATALOG
    }
}

fn id(s: &str) -> LanguageIdentifier {
    s.parse().unwrap()
}

fn loc(codes: &[&str]) -> Localizer {
    Localizer::new(codes.iter().map(|c| id(c)).collect(), &[&CATALOG]).unwrap()
}

fn os(tags: &[&str]) -> Vec<String> {
    tags.iter().map(|s| s.to_string()).collect()
}

#[test]
fn component_files_join_one_catalog() {
    let l = Localizer::new(vec![id("es"), id("en")], &[split::catalog()]).unwrap();
    let mut args = i18n::FluentArgs::new();
    args.set("name", "Ana");
    assert_eq!(
        l.format("split", "a", Some(&args)),
        "Hola",
        "the es composer file is part of the split catalog"
    );
    assert_eq!(
        l.format("split", "missing", None),
        "split.missing",
        "a missing key is still reported by namespace"
    );
}

#[test]
fn falls_back_per_message() {
    let ca_en = loc(&["ca", "en"]);
    assert_eq!(t!(ca_en, "sidebar-only-en-es"), "Only in the source");
    assert_eq!(
        t!(ca_en, "sidebar-only-en"),
        "Only in the source and Spanish"
    );
    let ca_es_en = loc(&["ca", "es", "en"]);
    assert_eq!(
        t!(ca_es_en, "sidebar-only-en"),
        "Solo en el origen y en español"
    );
    assert_eq!(t!(ca_es_en, "sidebar-unreads"), "No llegits");
}

#[test]
fn chain_from_os_list() {
    let set = LocaleSet::embedded();
    let c = |tags: &[&str]| chain(&LocalePref::System, &os(tags), set);
    assert_eq!(c(&["ca-ES", "es-ES"]), vec![id("ca"), id("es"), id("en")]);
    assert_eq!(c(&["fr-FR"]), vec![id("en")]);
    assert_eq!(c(&["es-MX"]), vec![id("es"), id("en")]);
    assert_eq!(c(&[]), vec![id("en")]);
}

#[test]
fn setting_overrides_os() {
    let set = LocaleSet::embedded();
    let c = chain(&LocalePref::Code(id("ca")), &os(&["es-ES"]), set);
    assert_eq!(c, vec![id("ca"), id("en")]);
    let c = chain(&LocalePref::Code(id("en-XA")), &os(&["es-ES"]), set);
    assert_eq!(c, vec![id("en-XA"), id("en")]);
}

#[test]
fn plurals_per_locale() {
    for (code, one, other) in [
        ("en", "1 reply", "2 replies"),
        ("es", "1 respuesta", "2 respuestas"),
        ("ca", "1 resposta", "2 respostes"),
    ] {
        let l = loc(&[code, "en"]);
        assert_eq!(t!(l, "thread-replies", count = 1), one);
        assert_eq!(t!(l, "thread-replies", count = 2), other);
    }
}

#[test]
fn no_isolation_marks() {
    let l = loc(&["es", "en"]);
    let s = t!(l, "greeting", name = "Ana");
    assert_eq!(s, "Hola, Ana");
    assert!(!s.contains(['\u{2068}', '\u{2069}']));
}

#[test]
fn pseudo_is_longer_and_accented() {
    let en = loc(&["en"]);
    let xa = loc(&["en-XA", "en"]);
    for id in ["sidebar-unreads", "sidebar-only-en-es", "sidebar-only-en"] {
        let a = en.format("demo", id, None).into_owned();
        let b = xa.format("demo", id, None).into_owned();
        assert!(
            b.chars().count() * 10 >= a.chars().count() * 14,
            "{id}: {a:?} -> {b:?}"
        );
        assert!(!b.chars().any(|c| c.is_ascii_alphabetic()), "{id}: {b:?}");
        // The padding dots sit inside the closing bracket (the Localised board).
        assert!(b.ends_with(']'), "{id}: {b:?}");
        assert!(!b.contains("]·"), "{id}: dots outside the bracket: {b:?}");
    }
    let s = t!(xa, "greeting", name = "123");
    assert!(s.ends_with("123]") || s.contains("123"), "{s}");
}

#[test]
fn pseudo_keeps_a_hint_separator_between_the_fragments() {
    let xa = loc(&["en-XA", "en"]);
    let s = t!(xa, "key-hint", send = "↵", dot = "·", newline = "⇧↵");
    assert!(
        s.contains("]·"),
        "the separator is outside the bracket: {s:?}"
    );
    assert!(!s.contains("· ]"), "the separator is not padded: {s:?}");
}

#[test]
fn missing_everywhere_returns_id() {
    let l = loc(&["ca", "en"]);
    assert_eq!(l.format("demo", "nope", None), "demo.nope");
    assert_eq!(l.format("other", "nope", None), "other.nope");
}

#[test]
fn localized_text_roundtrip() {
    let l = loc(&["ca", "en"]);
    let t = LocalizedText::new("demo", "thread-replies").with("count", 2);
    assert_eq!(t.args[0].1, Arg::Num(2.0));
    assert_eq!(l.text(&t), "2 respostes");
    assert_eq!(l.text(&t.clone()), l.text(&t));
    assert_eq!(l.locale(), &id("ca"));
}

#[test]
fn fallback_locales_are_parsed_on_their_first_miss() {
    // PAR-122: every catalog is complete in every shipped locale, so the
    // fallback bundles (megabytes of parsed Fluent for the app's catalogs)
    // stay unparsed until a message is missing from the active locale.
    let ca_es_en = loc(&["ca", "es", "en"]);
    assert_eq!(ca_es_en.parsed_bundles("demo"), 1, "only the active locale");
    assert_eq!(t!(ca_es_en, "sidebar-unreads"), "No llegits");
    assert_eq!(
        ca_es_en.parsed_bundles("demo"),
        1,
        "a hit parses nothing more"
    );
    assert_eq!(
        t!(ca_es_en, "sidebar-only-en"),
        "Solo en el origen y en español"
    );
    assert_eq!(
        ca_es_en.parsed_bundles("demo"),
        2,
        "a miss parses the next locale"
    );
    assert_eq!(t!(ca_es_en, "sidebar-only-en-es"), "Only in the source");
    assert_eq!(ca_es_en.parsed_bundles("demo"), 3);
    assert!(ca_es_en.has("demo", "sidebar-only-en-es"));
}

#[test]
fn a_missing_message_parses_every_locale() {
    let l = loc(&["es", "en"]);
    assert_eq!(l.parsed_bundles("demo"), 1);
    assert_eq!(l.format("demo", "nope", None), "demo.nope");
    assert_eq!(
        l.parsed_bundles("demo"),
        2,
        "a missing message tries every locale"
    );
}
