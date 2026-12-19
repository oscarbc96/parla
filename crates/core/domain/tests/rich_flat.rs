//! The flattened rich-text tree (for phone bridges without recursive types)
//! and the inline suffix both hosts append to an edited message.

use std::sync::Arc;

use domain::rich_view::{Flat, FlatKind, Node, Role, TextNode, append_suffix, flatten};
use domain::{ImageRef, Style};

fn text(s: &str) -> TextNode {
    let mut t = TextNode::default();
    t.push(s, Style::default(), None);
    t
}

fn kinds(flat: &[Flat]) -> Vec<&FlatKind> {
    flat.iter().map(|f| &f.kind).collect()
}

#[test]
fn quotes_and_cards_count_separately_and_a_card_has_its_own_colour() {
    let flat = flatten(vec![
        Node::Text(text("top")),
        Node::Quote(vec![
            Node::Text(text("q")),
            Node::Quote(vec![Node::Divider]),
        ]),
        Node::Card {
            color: Some(0x112233),
            children: vec![
                Node::CardTitle(text("t")),
                Node::Quote(vec![Node::Text(text("inner"))]),
            ],
        },
    ]);
    let got: Vec<(u8, u8, Option<u32>)> = flat.iter().map(|f| (f.quote, f.card, f.color)).collect();
    assert_eq!(
        got,
        vec![
            (0, 0, None),
            (1, 0, None),
            (2, 0, None),
            (0, 1, Some(0x112233)),
            (1, 1, Some(0x112233)),
        ]
    );
    assert!(matches!(flat[2].kind, FlatKind::Divider));
}

#[test]
fn lists_checks_and_tables_become_one_entry_per_item() {
    let flat = flatten(vec![
        Node::List {
            indent: 1,
            items: vec![("1.".into(), text("a")), ("2.".into(), text("b"))],
        },
        Node::Check {
            indent: 0,
            checked: true,
            items: vec![text("x"), text("y")],
        },
        Node::Table {
            header: true,
            rows: vec![vec![text("h1"), text("h2")], vec![text("c1"), text("c2")]],
        },
    ]);
    assert_eq!(flat.len(), 6);
    let FlatKind::ListItem {
        marker,
        indent,
        text,
    } = &flat[1].kind
    else {
        panic!("a list item");
    };
    assert_eq!(
        (marker.as_str(), *indent, text.text.as_str()),
        ("2.", 1, "b")
    );
    let FlatKind::CheckItem { checked, .. } = &flat[2].kind else {
        panic!("a check item");
    };
    assert!(*checked);
    assert!(
        matches!(&flat[4].kind, FlatKind::TableRow { header: true, cells } if cells.len() == 2)
    );
    assert!(matches!(
        &flat[5].kind,
        FlatKind::TableRow { header: false, .. }
    ));
}

#[test]
fn sections_are_their_text_then_their_fields_and_actions_are_dropped() {
    let flat = flatten(vec![
        Node::Section {
            text: vec![Node::Text(text("body"))],
            fields: vec![text("f1"), text("f2")],
            accessory: None,
        },
        Node::Actions(vec![]),
        Node::Fields(vec![(text("k"), text("v"))]),
        Node::Fallback("?".into()),
    ]);
    let k = kinds(&flat);
    assert_eq!(k.len(), 5);
    assert!(matches!(k[0], FlatKind::Text(t) if t.text == "body"));
    assert!(matches!(k[2], FlatKind::Text(t) if t.text == "f2"));
    assert!(
        matches!(k[3], FlatKind::Field { label, value } if label.text == "k" && value.text == "v")
    );
    assert!(matches!(k[4], FlatKind::Fallback(s) if s == "?"));
}

#[test]
fn a_context_is_one_line_keeping_its_spans() {
    let mut a = TextNode::default();
    a.push("one", Style::default(), Some(Role::Code));
    let flat = flatten(vec![Node::Context(vec![
        Node::Text(a),
        Node::Text(text("two")),
    ])]);
    assert_eq!(flat.len(), 1);
    let FlatKind::Context(t) = &flat[0].kind else {
        panic!("a context line");
    };
    assert_eq!(t.text, "one two");
    assert_eq!(t.spans.len(), 1);
    assert_eq!(&t.text[t.spans[0].range.clone()], "one");
}

#[test]
fn code_keeps_its_language() {
    let flat = flatten(vec![Node::Code {
        lang: Some(Arc::from("rs")),
        text: Arc::from("let x = 1;"),
    }]);
    assert!(matches!(&flat[0].kind, FlatKind::Code { lang: Some(l), .. } if &**l == "rs"));
}

#[test]
fn an_inline_suffix_follows_the_last_text_run() {
    let mut nodes = vec![Node::Text(text("Done"))];
    append_suffix(&mut nodes, "(edited)");
    let Node::Text(t) = &nodes[0] else {
        panic!("still one text node");
    };
    assert_eq!(t.text, "Done (edited)");
    let last = t.spans.last().expect("the suffix is a span");
    assert_eq!(&t.text[last.range.clone()], "(edited)");
    assert_eq!(last.role, Some(Role::Subtle));
}

#[test]
fn a_suffix_after_a_block_gets_its_own_line() {
    let mut nodes = vec![Node::Code {
        lang: None,
        text: "let x = 1;".into(),
    }];
    append_suffix(&mut nodes, "(edited)");
    assert_eq!(nodes.len(), 2);
    let Node::Text(t) = &nodes[1] else {
        panic!("a text node holds the mark");
    };
    assert_eq!(t.text, "(edited)");
    assert_eq!(t.spans[0].role, Some(Role::Subtle));
}

fn web(u: &str) -> ImageRef {
    ImageRef::Web(u.into())
}

#[test]
fn images_keep_their_source_also_as_a_section_accessory() {
    let flat = flatten(vec![
        Node::Image {
            source: web("a"),
            alt: "A".into(),
        },
        Node::Section {
            text: vec![],
            fields: vec![],
            accessory: Some(Box::new(Node::Image {
                source: web("b"),
                alt: "B".into(),
            })),
        },
    ]);
    assert_eq!(flat.len(), 2);
    assert!(
        matches!(&flat[0].kind, FlatKind::Image { source, alt } if *source == web("a") && alt == "A")
    );
    assert!(matches!(&flat[1].kind, FlatKind::Image { source, .. } if *source == web("b")));
}

#[test]
fn a_nested_card_without_colour_does_not_inherit_the_outer_one() {
    let flat = flatten(vec![Node::Card {
        color: Some(0xff0000),
        children: vec![Node::Card {
            color: None,
            children: vec![Node::Divider],
        }],
    }]);
    assert_eq!((flat[0].card, flat[0].color), (2, None));
}

#[test]
fn context_spans_shift_past_a_multibyte_prefix_and_empty_parts_add_no_gap() {
    let mut b = TextNode::default();
    b.push("b", Style::default(), Some(Role::Code));
    let flat = flatten(vec![Node::Context(vec![
        Node::Text(text("né")),
        Node::Image {
            source: web("x"),
            alt: String::new(),
        },
        Node::Text(b),
    ])]);
    let FlatKind::Context(t) = &flat[0].kind else {
        panic!("a context line");
    };
    assert_eq!(t.text, "né b");
    assert_eq!(&t.text[t.spans[0].range.clone()], "b");
}
