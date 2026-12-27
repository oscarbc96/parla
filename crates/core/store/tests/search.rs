use store::search::{Term, parse, tokens};

fn term(text: &str, prefix: bool, phrase: bool, negated: bool) -> Term {
    Term {
        text: text.into(),
        prefix,
        phrase,
        negated,
    }
}

#[test]
fn a_query_splits_into_words_prefixes_phrases_and_exclusions() {
    assert_eq!(
        parse("plan dep* \"go live\" -draft -\"old plan\""),
        [
            term("plan", false, false, false),
            term("dep", true, false, false),
            term("go live", false, true, false),
            term("draft", false, false, true),
            term("old plan", false, true, true),
        ]
    );
}

#[test]
fn a_lone_dash_is_a_word_and_empty_terms_are_dropped() {
    assert_eq!(parse("- \"\" *"), [term("-", false, false, false)]);
}

#[test]
fn tokens_are_folded_alphanumeric_runs() {
    let t: Vec<String> = tokens("Well-known Café, v2").collect();
    assert_eq!(t, ["well", "known", "cafe", "v2"]);
}
