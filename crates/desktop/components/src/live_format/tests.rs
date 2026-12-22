#![allow(clippy::single_range_in_vec_init, clippy::type_complexity)]

use super::StyleKind::*;
use super::*;
use domain::{Inline, UserId};

fn st(items: &[(StyleKind, Range<usize>)]) -> Styles {
    Styles::from_spans(items.iter().map(|(k, r)| StyleSpan {
        range: r.clone(),
        kind: *k,
    }))
}

fn mention(range: Range<usize>) -> ComposedSpan {
    ComposedSpan {
        range,
        inline: Inline::User {
            id: UserId("U1".into()),
            label: None,
        },
    }
}

fn set(kinds: &[StyleKind]) -> StyleSet {
    kinds.iter().fold(StyleSet::EMPTY, |s, k| s.with(*k))
}

fn ser(text: &str, styles: &Styles) -> String {
    serialize(text, styles, &[]).0
}

// ---- Styles ----

#[test]
fn ranges_merge_when_touching_or_overlapping() {
    let mut s = Styles::default();
    s.add(0..3, Bold);
    s.add(3..5, Bold);
    s.add(8..9, Bold);
    s.add(4..8, Bold);
    assert_eq!(s.ranges(Bold), &[0..9]);
    s.add(2..2, Bold);
    assert_eq!(s.ranges(Bold), &[0..9], "inline kinds ignore empty ranges");
    s.add(1..4, Italic);
    assert_eq!(s.ranges(Italic), &[1..4], "kinds may overlap");
}

#[test]
fn remove_splits_a_range() {
    let mut s = st(&[(Bold, 0..10)]);
    s.remove(3..6, Bold);
    assert_eq!(s.ranges(Bold), &[0..3, 6..10]);
    s.remove(0..20, Bold);
    assert!(s.is_empty());
}

#[test]
fn covers_needs_one_range_over_everything() {
    let s = st(&[(Bold, 0..3), (Bold, 4..8)]);
    assert!(s.covers(&(1..3), Bold));
    assert!(!s.covers(&(2..5), Bold));
    assert!(!s.covers(&(1..3), Italic));
}

#[test]
fn deleting_shrinks_and_removes_ranges() {
    let mut s = st(&[(Bold, 2..6), (Italic, 3..4), (Strike, 8..10)]);
    s.on_replace(3..4, 0, StyleSet::EMPTY);
    assert_eq!(s.ranges(Bold), &[2..5]);
    assert!(s.ranges(Italic).is_empty());
    assert_eq!(s.ranges(Strike), &[7..9]);
    s.on_replace(0..9, 0, StyleSet::EMPTY);
    assert!(s.is_empty());
}

#[test]
fn inserting_inside_extends_and_at_the_start_shifts() {
    let mut s = st(&[(Bold, 2..6)]);
    s.on_replace(4..4, 2, set(&[Bold]));
    assert_eq!(s.ranges(Bold), &[2..8]);
    s.on_replace(2..2, 1, StyleSet::EMPTY);
    assert_eq!(
        s.ranges(Bold),
        &[3..9],
        "typing at the start edge stays outside"
    );
}

#[test]
fn inserting_at_the_end_extends_only_pending_kinds() {
    let mut s = st(&[(Bold, 2..6), (Italic, 2..6)]);
    s.on_replace(6..6, 1, set(&[Bold]));
    assert_eq!(s.ranges(Bold), &[2..7]);
    assert_eq!(s.ranges(Italic), &[2..6]);
}

#[test]
fn inserted_text_gets_the_pending_kinds() {
    let mut s = Styles::default();
    s.on_replace(3..3, 2, set(&[Bold, Underline]));
    assert_eq!(s.ranges(Bold), &[3..5]);
    assert_eq!(s.ranges(Underline), &[3..5]);
    s.on_replace(5..5, 1, set(&[Bold]));
    assert_eq!(s.ranges(Bold), &[3..6]);
}

#[test]
fn a_replaced_selection_takes_the_pending_kinds() {
    let mut s = st(&[(Bold, 2..6)]);
    s.on_replace(3..5, 1, set(&[Bold]));
    assert_eq!(s.ranges(Bold), &[2..5]);
}

#[test]
fn block_kinds_extend_at_their_end_edge_and_keep_a_newline() {
    let mut s = st(&[(Quote, 0..3)]);
    s.on_replace(3..3, 1, StyleSet::EMPTY);
    assert_eq!(
        s.ranges(Quote),
        &[0..4],
        "a newline at the end keeps the quote"
    );
    let mut s = st(&[(CodeBlock, 0..3)]);
    s.on_replace(1..1, 1, StyleSet::EMPTY);
    assert_eq!(s.ranges(CodeBlock), &[0..4]);
}

#[test]
fn an_empty_block_span_grows_when_typed_into() {
    let mut s = st(&[(Quote, 4..4)]);
    s.on_replace(4..4, 2, StyleSet::EMPTY);
    assert_eq!(s.ranges(Quote), &[4..6]);
}

#[test]
fn deleting_the_newline_between_lines_merges_their_ranges() {
    let mut s = st(&[(Quote, 0..1), (Quote, 2..3)]);
    s.on_replace(1..2, 0, StyleSet::EMPTY);
    assert_eq!(s.ranges(Quote), &[0..2]);
}

#[test]
fn normalize_expands_blocks_to_whole_lines() {
    let text = "ab\ncd\nef";
    let mut s = st(&[(Quote, 1..4)]);
    s.normalize(text);
    assert_eq!(s.ranges(Quote), &[0..5]);
}

#[test]
fn normalize_strips_other_styles_from_code() {
    let text = "abcdef";
    let mut s = st(&[(Code, 1..4), (Bold, 0..6), (Italic, 2..3)]);
    s.normalize(text);
    assert_eq!(s.ranges(Bold), &[0..1, 4..6]);
    assert!(s.ranges(Italic).is_empty());
    assert_eq!(s.ranges(Code), &[1..4]);
    let mut s = st(&[(CodeBlock, 0..3), (Bold, 0..6), (Code, 1..2), (Quote, 0..3)]);
    s.normalize("abc\ndef");
    assert_eq!(s.ranges(Bold), &[3..6]);
    assert!(s.ranges(Code).is_empty());
    assert!(s.ranges(Quote).is_empty());
}

// ---- toggle / pending ----

#[test]
fn toggle_adds_then_removes_on_a_selection() {
    let text = "hello world";
    let mut s = Styles::default();
    let r = toggle(&mut s, text, &[], 0..5, StyleSet::EMPTY, Bold);
    assert!(matches!(r, Toggled::Applied(ref a) if *a == (0..5)));
    assert_eq!(s.ranges(Bold), &[0..5]);
    toggle(&mut s, text, &[], 1..3, StyleSet::EMPTY, Bold);
    assert_eq!(
        s.ranges(Bold),
        &[0..1, 3..5],
        "inside a styled run it removes there"
    );
    toggle(&mut s, text, &[], 0..5, StyleSet::EMPTY, Bold);
    assert_eq!(s.ranges(Bold), &[0..5], "partly styled selection adds");
}

#[test]
fn toggle_with_a_caret_returns_the_pending_set() {
    let mut s = st(&[(Bold, 0..3)]);
    let before = s.clone();
    let r = toggle(&mut s, "abc", &[], 3..3, set(&[Italic]), Bold);
    assert!(matches!(r, Toggled::Pending(p) if p == set(&[Italic, Bold])));
    assert_eq!(s, before);
    let r = toggle(&mut s, "abc", &[], 3..3, set(&[Bold]), Bold);
    assert!(matches!(r, Toggled::Pending(p) if p.is_empty()));
}

#[test]
fn toggle_snaps_out_to_a_mention() {
    let text = "hi @Ana Lopez ok";
    let m = [mention(3..13)];
    let mut s = Styles::default();
    let r = toggle(&mut s, text, &m, 5..8, StyleSet::EMPTY, Bold);
    assert!(matches!(r, Toggled::Applied(ref a) if *a == (3..13)));
    assert_eq!(s.ranges(Bold), &[3..13]);
}

#[test]
fn toggle_code_removes_the_other_inline_styles_there() {
    let text = "hello world";
    let mut s = st(&[(Bold, 0..11)]);
    toggle(&mut s, text, &[], 0..5, StyleSet::EMPTY, Code);
    assert_eq!(s.ranges(Code), &[0..5]);
    assert_eq!(s.ranges(Bold), &[5..11]);
}

#[test]
fn toggle_block_kinds_take_whole_lines() {
    let text = "ab\ncd\nef";
    let mut s = Styles::default();
    toggle(&mut s, text, &[], 1..4, StyleSet::EMPTY, Quote);
    assert_eq!(s.ranges(Quote), &[0..5]);
    toggle(&mut s, text, &[], 3..4, StyleSet::EMPTY, Quote);
    assert_eq!(s.ranges(Quote), &[0..2], "the middle line is unquoted");
}

#[test]
fn toggle_a_block_with_a_caret_takes_its_line() {
    let text = "ab\ncd";
    let mut s = Styles::default();
    let r = toggle(&mut s, text, &[], 4..4, StyleSet::EMPTY, CodeBlock);
    assert!(matches!(r, Toggled::Applied(ref a) if *a == (3..5)));
    assert_eq!(s.ranges(CodeBlock), &[3..5]);
}

#[test]
fn a_selection_ending_after_a_newline_leaves_the_next_line_alone() {
    let text = "ab\ncd";
    let mut s = Styles::default();
    toggle(&mut s, text, &[], 0..3, StyleSet::EMPTY, Quote);
    assert_eq!(s.ranges(Quote), &[0..2]);
}

#[test]
fn pending_follows_the_char_before_the_caret() {
    let text = "ab\ncd";
    let s = st(&[(Bold, 0..2), (Italic, 1..2), (Quote, 0..2)]);
    assert_eq!(pending_at(&s, text, 2), set(&[Bold, Italic]));
    assert_eq!(pending_at(&s, text, 1), set(&[Bold]));
    assert_eq!(pending_at(&s, text, 0), StyleSet::EMPTY);
    assert_eq!(pending_at(&s, text, 3), StyleSet::EMPTY, "line start");
    assert_eq!(pending_at(&s, text, 4), StyleSet::EMPTY);
}

// ---- serialize ----

#[test]
fn serialize_inline_markers() {
    assert_eq!(ser("a b c", &st(&[(Bold, 2..3)])), "a *b* c");
    assert_eq!(ser("abc", &st(&[(Italic, 0..3)])), "_abc_");
    assert_eq!(ser("abc", &st(&[(Strike, 1..2)])), "a~b~c");
    assert_eq!(ser("a b", &st(&[(Code, 2..3)])), "a `b`");
}

#[test]
fn serialize_underline_writes_the_neutral_marker() {
    let m = domain::UNDERLINE_MARK;
    assert_eq!(ser("abc", &st(&[(Underline, 0..3)])), format!("{m}abc{m}"));
    assert_eq!(MARKUP.underline, Some(m));
}

#[test]
fn underline_round_trips() {
    let m = domain::UNDERLINE_MARK;
    let cases: [(&str, Vec<(StyleKind, Range<usize>)>, String); 5] = [
        ("one two", vec![(Underline, 0..3)], format!("{m}one{m} two")),
        (
            "one two",
            vec![(Underline, 0..7), (Bold, 0..3)],
            format!("{m}*one* two{m}"),
        ),
        ("- a b", vec![(Underline, 2..3)], format!("- {m}a{m} b")),
        ("hello", vec![(Underline, 1..4)], format!("h{m}ell{m}o")),
        (
            "a b",
            vec![(Underline, 0..3), (Italic, 2..3)],
            format!("{m}a _b_{m}"),
        ),
    ];
    for (text, items, want_out) in cases {
        let styles = st(&items);
        let (out, _) = serialize(text, &styles, &[]);
        assert_eq!(out, want_out);
        let (o, s, _) = parse(&out, &[]);
        assert_eq!((o.as_str(), &s), (text, &styles), "{out:?}");
    }
}

#[test]
fn serialize_moves_edge_whitespace_outside_the_markers() {
    assert_eq!(ser("a b c", &st(&[(Bold, 1..4)])), "a *b* c");
    assert_eq!(
        ser("a  c", &st(&[(Bold, 1..3)])),
        "a  c",
        "only whitespace: nothing"
    );
}

#[test]
fn serialize_splits_a_range_per_line() {
    assert_eq!(ser("ab\ncd", &st(&[(Bold, 0..5)])), "*ab*\n*cd*");
}

#[test]
fn serialize_orders_markers_at_one_position() {
    // outer opens first and closes last
    assert_eq!(ser("abc", &st(&[(Bold, 0..3), (Italic, 0..2)])), "*_ab_c*");
    assert_eq!(ser("abc", &st(&[(Bold, 0..3), (Italic, 1..3)])), "*a_bc_*");
    // closes before opens
    assert_eq!(ser("ab", &st(&[(Bold, 0..1), (Italic, 1..2)])), "*a*_b_");
}

#[test]
fn serialize_nests_partially_overlapping_ranges() {
    // the later range is split where the earlier one closes
    assert_eq!(
        ser("abcdefgh", &st(&[(Bold, 0..5), (Italic, 3..8)])),
        "*abc_de_*_fgh_"
    );
    let text = "one,two,three";
    let styles = st(&[(Bold, 0..7), (Italic, 4..13)]);
    let out = ser(text, &styles);
    assert_eq!(out, "*one,_two_*_,three_");
    let (o, s, _) = parse(&out, &[]);
    assert_eq!((o.as_str(), &s), (text, &styles));
}

#[test]
fn serialize_quotes_and_code_blocks() {
    assert_eq!(ser("a\nb\nc", &st(&[(Quote, 0..3)])), "> a\n> b\nc");
    assert_eq!(
        ser("a\nb\nc", &st(&[(CodeBlock, 2..3)])),
        "a\n```\nb\n```\nc"
    );
    assert_eq!(ser("x", &st(&[(CodeBlock, 0..1)])), "```\nx\n```");
}

#[test]
fn serialize_does_not_style_inside_a_code_block() {
    assert_eq!(
        ser("a\nb", &st(&[(CodeBlock, 2..3), (Bold, 0..3)])),
        "*a*\n```\nb\n```"
    );
}

#[test]
fn serialize_shifts_mentions() {
    let text = "hi @Ana ok";
    let m = [mention(3..7)];
    let s = st(&[(Bold, 0..2), (Quote, 0..10)]);
    let (out, spans) = serialize(text, &s, &m);
    assert_eq!(out, "> *hi* @Ana ok");
    assert_eq!(&out[spans[0].range.clone()], "@Ana");
    let s = st(&[(Bold, 3..7)]);
    let (out, spans) = serialize(text, &s, &m);
    assert_eq!(out, "hi *@Ana* ok");
    assert_eq!(&out[spans[0].range.clone()], "@Ana");
}

#[test]
fn serialize_range_copies_with_markers() {
    let text = "a bold b";
    let s = st(&[(Bold, 2..6)]);
    assert_eq!(serialize_range(text, &s, &[], 0..8).0, "a *bold* b");
    assert_eq!(serialize_range(text, &s, &[], 2..8).0, "*bold* b");
    assert_eq!(serialize_range(text, &s, &[], 4..8).0, "*ld* b");
    let m = [mention(2..6)];
    let (out, spans) = serialize_range(text, &s, &m, 2..8);
    assert_eq!(out, "*bold* b");
    assert_eq!(&out[spans[0].range.clone()], "bold");
}

// ---- parse ----

fn parsed(t: &str) -> (String, Styles) {
    let (o, s, _) = parse(t, &[]);
    (o, s)
}

#[test]
fn parse_inline_pairs() {
    let (o, s) = parsed("a *b* _c_ ~d~ `e`");
    assert_eq!(o, "a b c d e");
    assert_eq!(s.ranges(Bold), &[2..3]);
    assert_eq!(s.ranges(Italic), &[4..5]);
    assert_eq!(s.ranges(Strike), &[6..7]);
    assert_eq!(s.ranges(Code), &[8..9]);
}

#[test]
fn parse_nested_pairs() {
    let (o, s) = parsed("*a _b_ c*");
    assert_eq!(o, "a b c");
    assert_eq!(s.ranges(Bold), &[0..5]);
    assert_eq!(s.ranges(Italic), &[2..3]);
}

#[test]
fn parse_leaves_non_matching_markers_literal() {
    for t in [
        "snake_case_word",
        "a * b * c",
        "5 * 3 * 2",
        "*a",
        "a*",
        "**",
        "* a*",
        "*a *",
        "ab*cd*ef",
        "multi\nline *a\nb*",
        "`",
        "~~",
    ] {
        let (o, s) = parsed(t);
        assert_eq!(o, t, "{t:?}");
        assert!(s.is_empty(), "{t:?} {s:?}");
    }
}

#[test]
fn parse_code_is_raw() {
    let (o, s) = parsed("`*a*` and `_b_`");
    assert_eq!(o, "*a* and _b_");
    assert_eq!(s.ranges(Code), &[0..3, 8..11]);
    assert!(s.ranges(Bold).is_empty());
    let (o, s) = parsed("*a `*` b*");
    assert_eq!(o, "a * b");
    assert_eq!(s.ranges(Bold), &[0..5]);
    assert_eq!(s.ranges(Code), &[2..3]);
}

#[test]
fn parse_never_splits_or_enters_a_mention() {
    // the `*` inside the label is not a marker
    let t = "hi @A*na* ok";
    let m = [mention(3..9)];
    let (o, s, sp) = parse(t, &m);
    assert_eq!(o, t);
    assert!(s.is_empty());
    assert_eq!(sp, m);
    let t = "*hi @Ana*";
    let m = [mention(4..8)];
    let (o, s, sp) = parse(t, &m);
    assert_eq!(o, "hi @Ana");
    assert_eq!(s.ranges(Bold), &[0..7]);
    assert_eq!(&o[sp[0].range.clone()], "@Ana");
}

#[test]
fn parse_quote_lines() {
    let (o, s) = parsed("> a\n> b\nc\n>d");
    assert_eq!(o, "a\nb\nc\n>d");
    assert_eq!(s.ranges(Quote), &[0..3]);
    // An empty quote line sends nothing, so a lone `> ` stays literal text.
    let (o, s) = parsed("> ");
    assert_eq!(o, "> ");
    assert!(s.is_empty());
}

#[test]
fn parse_code_blocks() {
    let (o, s) = parsed("a\n```\nx *y*\nz\n```\nb");
    assert_eq!(o, "a\nx *y*\nz\nb");
    assert_eq!(s.ranges(CodeBlock), &[2..9]);
    assert!(s.ranges(Bold).is_empty());
    let (o, s) = parsed("```\n\n```");
    assert_eq!(o, "");
    assert_eq!(s.ranges(CodeBlock), &[0..0]);
    for t in ["```\nx", "```\n```", "``` \nx\n```", "x\n```"] {
        let (o, s) = parsed(t);
        assert_eq!((o.as_str(), s.is_empty()), (t, true), "{t:?}");
    }
}

#[test]
fn parse_inline_inside_a_quote() {
    let (o, s) = parsed("> a *b*");
    assert_eq!(o, "a b");
    assert_eq!(s.ranges(Quote), &[0..3]);
    assert_eq!(s.ranges(Bold), &[2..3]);
}

#[test]
fn only_the_offending_line_stays_literal() {
    let bad = "~>_~~b@Ana~";
    let text = format!("{bad}\n*x* y");
    let spans = [mention(6..10)];
    let (o1, s1, sp1) = parse_raw(bad, &spans, &[]);
    assert_ne!(
        serialize(&o1, &s1, &sp1).0,
        bad,
        "the first line alone does not round trip"
    );
    let (o, s, sp) = parse(&text, &spans);
    assert_eq!(o, format!("{bad}\nx y"), "the second line is parsed");
    assert_eq!(s.ranges(Bold), &[bad.len() + 1..bad.len() + 2]);
    assert_eq!(sp, spans);
    let (back, back_sp) = serialize(&o, &s, &sp);
    assert_eq!(
        (back.as_str(), back_sp.as_slice()),
        (text.as_str(), &spans[..])
    );
}

// ---- round trips ----

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize
    }
}

const TOKENS: [&str; 14] = [
    "a", "b", " ", "*", "_", "~", "`", ">", "\n", "```", "> ", "@Ana", "é", "```\n",
];

fn random_text(r: &mut Rng) -> (String, Vec<ComposedSpan>) {
    let mut t = String::new();
    let mut spans = Vec::new();
    for _ in 0..r.next() % 14 {
        let tok = TOKENS[r.next() % TOKENS.len()];
        if tok == "@Ana" {
            spans.push(mention(t.len()..t.len() + tok.len()));
        }
        t.push_str(tok);
    }
    (t, spans)
}

#[test]
fn loading_then_sending_never_changes_a_message() {
    let mut r = Rng(7);
    let mut styled = 0;
    for _ in 0..40_000 {
        let (t, spans) = random_text(&mut r);
        let (o, s, sp) = parse(&t, &spans);
        let (back, back_sp) = serialize(&o, &s, &sp);
        assert_eq!(back, t, "{t:?}");
        assert_eq!(back_sp, spans, "{t:?}");
        styled += usize::from(!s.is_empty());
    }
    assert!(
        styled > 500,
        "the generator must reach styled parses ({styled})"
    );
}

#[test]
fn well_formed_input_survives_parse_of_serialize() {
    let cases: [(&str, Vec<(StyleKind, Range<usize>)>); 9] = [
        ("a b c", vec![(Bold, 2..3)]),
        ("hello world", vec![(Bold, 0..11), (Italic, 6..11)]),
        ("abc", vec![(Bold, 0..3), (Italic, 0..3), (Strike, 0..3)]),
        ("a b", vec![(Code, 2..3)]),
        ("a\nb\nc", vec![(Quote, 0..3), (Bold, 0..1)]),
        ("a\nx y\nc", vec![(CodeBlock, 2..5)]),
        ("one two", vec![(Underline, 0..3)]),
        ("a\n\nb", vec![(Quote, 0..4)]),
        ("x", vec![(CodeBlock, 0..1)]),
    ];
    for (text, items) in cases {
        let styles = st(&items);
        let (out, _) = serialize(text, &styles, &[]);
        let (o, s, _) = parse(&out, &[]);
        let want = styles.clone();
        assert_eq!((o.as_str(), &s), (text, &want), "{out:?}");
    }
}

#[test]
fn random_styled_text_round_trips() {
    let words = ["ab", "cd", "ef", "gh", "ij"];
    let mut r = Rng(99);
    for _ in 0..3000 {
        let mut text = String::new();
        let mut styles = Styles::default();
        let mut spans = Vec::new();
        for line in 0..1 + r.next() % 3 {
            if line > 0 {
                text.push('\n');
            }
            let ls = text.len();
            for w in 0..1 + r.next() % 4 {
                if w > 0 {
                    text.push(' ');
                }
                let ws = text.len();
                if r.next().is_multiple_of(5) {
                    text.push_str("@Ana");
                    spans.push(mention(ws..ws + 4));
                } else {
                    text.push_str(words[r.next() % words.len()]);
                }
                let we = text.len();
                if r.next().is_multiple_of(3) {
                    let kinds = [Bold, Italic, Strike, Code, Underline];
                    styles.add(ws..we, kinds[r.next() % kinds.len()]);
                }
            }
            if r.next().is_multiple_of(4) {
                styles.add(ls..text.len(), Quote);
            }
        }
        let mut canon = styles.clone();
        canon.normalize(&text);
        let (out, osp) = serialize(&text, &canon, &spans);
        let (o, s, sp) = parse(&out, &osp);
        let want = canon.clone();
        assert_eq!(
            (o.as_str(), &s, &sp),
            (text.as_str(), &want, &spans),
            "{out:?}"
        );
    }
}

// ---- conversions ----

fn convert(text: &str, caret: usize, styles: &Styles) -> Option<(String, Styles, usize)> {
    let c = detect_conversion(text, caret, styles, &[])?;
    let (mut t, mut s) = (text.to_string(), styles.clone());
    c.apply(&mut t, &mut s, &mut []);
    Some((t, s, c.caret))
}

#[test]
fn a_typed_closing_marker_converts_the_run() {
    let (t, s, caret) = convert("a *b*", 5, &Styles::default()).unwrap();
    assert_eq!((t.as_str(), caret), ("a b", 3));
    assert_eq!(s.ranges(Bold), &[2..3]);
    let (t, s, _) = convert("_x y_", 5, &Styles::default()).unwrap();
    assert_eq!(t, "x y");
    assert_eq!(s.ranges(Italic), &[0..3]);
    let (t, s, _) = convert("~x~", 3, &Styles::default()).unwrap();
    assert_eq!((t.as_str(), s.ranges(Strike)), ("x", &[0..1][..]));
    let (t, s, _) = convert("`x`", 3, &Styles::default()).unwrap();
    assert_eq!((t.as_str(), s.ranges(Code)), ("x", &[0..1][..]));
}

#[test]
fn conversion_only_looks_at_the_current_line() {
    assert!(convert("*a\nb*", 5, &Styles::default()).is_none());
}

#[test]
fn conversion_follows_the_parse_rules() {
    for (t, caret) in [
        ("* a*", 4),
        ("*a *", 4),
        ("**", 2),
        ("`", 1),
        ("``", 2),
        ("```", 3),
        ("ab*cd*", 6),
        ("*cd*ef", 4),
        ("snake_case_", 11),
        ("no marker", 9),
    ] {
        assert!(convert(t, caret, &Styles::default()).is_none(), "{t:?}");
    }
}

#[test]
fn no_conversion_inside_code() {
    let s = st(&[(Code, 0..5)]);
    assert!(convert("*a b*", 5, &s).is_none());
    let s = st(&[(CodeBlock, 0..5)]);
    assert!(convert("*a b*", 5, &s).is_none());
}

#[test]
fn conversion_in_the_middle_of_a_line_shifts_the_styles() {
    let s = st(&[(Italic, 0..2)]);
    let (t, s, caret) = convert("ab *c* d", 6, &s).unwrap();
    assert_eq!((t.as_str(), caret), ("ab c d", 4));
    assert_eq!(s.ranges(Bold), &[3..4]);
    assert_eq!(s.ranges(Italic), &[0..2]);
}

#[test]
fn a_code_conversion_strips_styles_from_its_content() {
    let s = st(&[(Bold, 1..2)]);
    let (t, s, _) = convert("`b`", 3, &s).unwrap();
    assert_eq!(t, "b");
    assert_eq!(s.ranges(Code), &[0..1]);
    assert!(s.ranges(Bold).is_empty());
}

#[test]
fn quote_conversion() {
    let (t, s, caret) = convert("a\n> ", 4, &Styles::default()).unwrap();
    assert_eq!((t.as_str(), caret), ("a\n", 2));
    assert_eq!(s.ranges(Quote), &[2..2]);
    assert!(
        convert("> a", 2, &Styles::default()).is_none(),
        "not the exact line"
    );
    let s = st(&[(Quote, 0..4)]);
    assert!(convert("a\n> ", 4, &s).is_none(), "already quoted");
    let s = st(&[(CodeBlock, 0..4)]);
    assert!(convert("a\n> ", 4, &s).is_none(), "inside code");
}

#[test]
fn typing_into_the_converted_quote_keeps_it() {
    let (mut t, mut s, caret) = convert("> ", 2, &Styles::default()).unwrap();
    t.insert(caret, 'x');
    s.on_replace(caret..caret, 1, StyleSet::EMPTY);
    assert_eq!(s.ranges(Quote), &[0..1]);
}

#[test]
fn a_fence_line_plus_newline_starts_a_code_block() {
    let (t, s, caret) = convert("a\n```\n", 6, &Styles::default()).unwrap();
    assert_eq!((t.as_str(), caret), ("a\n", 2));
    assert_eq!(s.ranges(CodeBlock), &[2..2]);
    assert!(convert("a\n``\n", 5, &Styles::default()).is_none());
    assert!(convert("a\n```x\n", 7, &Styles::default()).is_none());
}

#[test]
fn a_fence_line_inside_a_block_ends_it() {
    // "code\n```\n" typed inside a block that extended over everything
    let s = st(&[(CodeBlock, 0..9)]);
    let (t, s, caret) = convert("code\n```\n", 9, &s).unwrap();
    assert_eq!((t.as_str(), caret), ("code\n", 5));
    assert_eq!(s.ranges(CodeBlock), &[0..4]);
    // a block holding only the fence goes away
    let s = st(&[(CodeBlock, 0..4)]);
    let (t, s, caret) = convert("```\n", 4, &s).unwrap();
    assert_eq!((t.as_str(), caret), ("", 0));
    assert!(s.is_empty());
}

#[test]
fn undo_data_is_the_raw_text_before_the_conversion() {
    // the caller snapshots before apply; the pure data is just the original text
    let c = detect_conversion("a *b*", 5, &Styles::default(), &[]).unwrap();
    assert_eq!(c.edits.len(), 2);
    assert!(
        c.edits[0].range.start > c.edits[1].range.start,
        "apply order is descending"
    );
}

#[test]
fn plain_text_typed_inside_a_range_splits_it() {
    let mut s = st(&[(Bold, 2..6), (Italic, 2..6)]);
    s.on_replace(4..4, 2, set(&[Italic]));
    assert_eq!(s.ranges(Bold), &[2..4, 6..8]);
    assert_eq!(s.ranges(Italic), &[2..8]);
    // The same at an edge never splits: start shifts, end stays.
    let mut s = st(&[(Bold, 2..6)]);
    s.on_replace(6..6, 1, StyleSet::EMPTY);
    assert_eq!(s.ranges(Bold), &[2..6]);
    // A block kind keeps extending.
    let mut s = st(&[(Quote, 0..5)]);
    s.on_replace(2..2, 1, StyleSet::EMPTY);
    assert_eq!(s.ranges(Quote), &[0..6]);
}

#[test]
fn deleting_the_newline_before_an_empty_block_line_drops_its_range() {
    let mut s = st(&[(Quote, 4..4)]);
    s.on_replace(3..4, 0, StyleSet::EMPTY);
    s.normalize("abc");
    assert!(s.is_empty());
}

#[test]
fn serialize_skips_empty_leading_and_trailing_quote_lines() {
    assert_eq!(ser("a\n", &st(&[(Quote, 0..2)])), "> a\n");
    assert_eq!(ser("\na", &st(&[(Quote, 0..2)])), "\n> a");
    assert_eq!(ser("a\n\nb", &st(&[(Quote, 0..4)])), "> a\n> \n> b");
    assert_eq!(ser("", &st(&[(Quote, 0..0)])), "");
}

#[test]
fn parse_many_failing_lines_is_not_cubic() {
    let text = vec!["x *a**b* y"; 2000].join("\n");
    let t = std::time::Instant::now();
    let (out, _, _) = parse(&text, &[]);
    assert!(
        t.elapsed() < std::time::Duration::from_millis(1500),
        "{:?}",
        t.elapsed()
    );
    assert_eq!(serialize(&out, &parse(&text, &[]).1, &[]).0, text);
}

#[test]
fn a_tagged_fence_makes_a_code_block_with_its_language() {
    let (t, s, caret) = convert("a\n```js\n", 8, &Styles::default()).unwrap();
    assert_eq!((t.as_str(), caret), ("a\n", 2));
    assert_eq!(s.ranges(CodeBlock), &[2..2]);
    assert_eq!(s.language(2), Some("javascript"));
}

#[test]
fn a_tagged_block_round_trips_and_keeps_its_tag_through_edits() {
    let (o, mut s) = parsed("a\n```json\n{}\n```");
    assert_eq!(o, "a\n{}");
    assert_eq!(s.language(2), Some("json"));
    assert_eq!(ser(&o, &s), "a\n```json\n{}\n```");
    s.on_replace(0..0, 1, StyleSet::EMPTY);
    s.normalize("xa\n{}");
    assert_eq!(s.language(3), Some("json"));
    assert_eq!(s.slice(3..5).language(0), Some("json"));
    // Only a canonical tag is a fence, so loading never rewrites the text.
    let (o, s) = parsed("```js\nx\n```");
    assert_eq!(ser(&o, &s), "```js\nx\n```");
}
