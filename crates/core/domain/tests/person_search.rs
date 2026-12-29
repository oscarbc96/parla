//! Finding a person by anything known about them.

use std::sync::Arc;

use domain::test_support::member;
use domain::{Member, PersonHit, PersonQuery, PersonTier, Status, person_text};

const NOW: i64 = 1_000;

fn ana() -> Member {
    Member {
        real_name: "Ana Example".into(),
        handle: "aexample7".into(),
        title: Some("Design lead".into()),
        status: Some(Status {
            emoji: None,
            text: "On a train".into(),
            expires: Some(NOW + 1),
        }),
        details: Some("someone@example.com\n+1 (555) 010-0199\nthey/them\nLighthouse team".into()),
        ..member("U0ZZ", "ana")
    }
}

/// The tier and matched field of `q` on `m`.
fn find(m: &Member, q: &str) -> Option<(PersonTier, Option<String>)> {
    let text = person_text(m, None, NOW);
    PersonQuery::new(q)
        .find(&text)
        .map(|PersonHit { tier, field }| (tier, field.map(str::to_string)))
}

fn other(field: &str) -> Option<(PersonTier, Option<String>)> {
    Some((PersonTier::Other, Some(field.into())))
}

#[test]
fn every_name_is_an_exact_match() {
    let m = ana();
    let exact = |f: Option<&str>| Some((PersonTier::Exact, f.map(str::to_string)));
    assert_eq!(find(&m, "ana"), exact(None));
    assert_eq!(find(&m, "Ana Example"), exact(Some("Ana Example")));
    assert_eq!(find(&m, "@AEXAMPLE7"), exact(Some("aexample7")));
}

#[test]
fn every_field_matches_and_is_named() {
    let m = ana();
    assert_eq!(find(&m, "lead"), other("Design lead"));
    assert_eq!(find(&m, "train"), other("On a train"));
    assert_eq!(
        find(&m, "someone@example.com"),
        other("someone@example.com")
    );
    assert_eq!(find(&m, "5550100199"), other("+1 (555) 010-0199"));
    assert_eq!(find(&m, "they/them"), other("they/them"));
    assert_eq!(find(&m, "lighthouse"), other("Lighthouse team"));
    assert_eq!(find(&m, "u0zz"), other("U0ZZ"));
    // Part of an id is no match, nor is a word nobody has.
    assert_eq!(find(&m, "u0z"), None);
    assert_eq!(find(&m, "ana nowhere"), None);
    assert_eq!(find(&m, " "), None);
}

#[test]
fn words_match_in_any_order_and_across_fields() {
    let m = ana();
    assert_eq!(find(&m, "ana design"), other("Design lead"));
    assert_eq!(find(&m, "design ana"), other("Design lead"));
    assert_eq!(
        find(&m, "exam ana"),
        Some((PersonTier::WordPrefix, Some("Ana Example".into())))
    );
}

#[test]
fn an_expired_status_is_not_searched() {
    let mut m = ana();
    m.status.as_mut().unwrap().expires = Some(NOW);
    assert_eq!(find(&m, "train"), None);
}

#[test]
fn accents_and_case_do_not_matter_either_way() {
    let m = member("U1", "Zoë Núñez");
    assert_eq!(find(&m, "ZOE NUNEZ"), Some((PersonTier::Exact, None)));
    // Typed with the accents as separate marks.
    assert_eq!(find(&m, "zoe\u{308}"), Some((PersonTier::NamePrefix, None)));
    let plain = member("U2", "Zoe");
    assert_eq!(find(&plain, "zoë"), Some((PersonTier::Exact, None)));
}

#[test]
fn letters_that_do_not_decompose_match_their_plain_form() {
    for (name, typed) in [
        ("Łukasz", "Lukasz"),
        ("Søren", "Soren"),
        ("Đorđe", "Dorde"),
        ("Işıl", "Isil"),
        ("Ægir", "aegir"),
        ("Œuvre", "oeuvre"),
        ("Groß", "gross"),
    ] {
        let exact = Some((PersonTier::Exact, None));
        assert_eq!(find(&member("U1", name), typed), exact, "{typed}");
        assert_eq!(find(&member("U1", typed), name), exact, "{name}");
    }
}

#[test]
fn the_tiers_rank_exact_then_prefix_then_word_then_the_rest() {
    let mut by: Vec<(PersonTier, &str)> = ["Banana", "Mary Ana", "Anabel", "Ana"]
        .into_iter()
        .map(|n| (find(&member("U1", n), "ana").unwrap().0, n))
        .collect();
    by.sort();
    let names: Vec<_> = by.into_iter().map(|(_, n)| n).collect();
    assert_eq!(names, ["Ana", "Anabel", "Mary Ana", "Banana"]);
}

#[test]
fn a_person_with_only_a_username_is_found() {
    let m = Member {
        real_name: Arc::from(""),
        handle: "solo".into(),
        ..member("U1", "")
    };
    assert_eq!(find(&m, "solo"), Some((PersonTier::Exact, None)));
}
